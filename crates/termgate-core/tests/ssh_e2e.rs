use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use russh::server::{Auth, Msg, Server as _, Session};
use russh::{Channel, ChannelId, Pty};
use termgate_core::model::{AuthKind, Host, Tunnel};
use termgate_core::runtime::{Command, CoreHandle, Event};
use termgate_core::ssh::{self, PtyEvent};
use termgate_core::tunnel;

#[derive(Clone)]
struct TestServer {
    direct_tcpip: Arc<AtomicUsize>,
    probe_calls: Arc<AtomicUsize>,
    forwarded_channels: std::collections::HashSet<ChannelId>,
}

impl russh::server::Server for TestServer {
    type Handler = Self;

    fn new_client(&mut self, _: Option<SocketAddr>) -> Self {
        Self {
            direct_tcpip: self.direct_tcpip.clone(),
            probe_calls: self.probe_calls.clone(),
            forwarded_channels: std::collections::HashSet::new(),
        }
    }
}

impl russh::server::Handler for TestServer {
    type Error = russh::Error;

    async fn auth_password(&mut self, _user: &str, password: &str) -> Result<Auth, Self::Error> {
        Ok(if password == "pw" {
            Auth::Accept
        } else {
            Auth::reject()
        })
    }

    async fn channel_open_session(
        &mut self,
        _channel: Channel<Msg>,
        reply: russh::server::ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        _term: &str,
        _col_width: u32,
        _row_height: u32,
        _pix_width: u32,
        _pix_height: u32,
        _modes: &[(Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let _ = session.channel_success(channel);
        Ok(())
    }

    async fn exec_request(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let command = String::from_utf8_lossy(data);
        let _ = session.channel_success(channel);
        if command.contains("__TG_CPU__") {
            let call = self.probe_calls.fetch_add(1, Ordering::SeqCst) + 1;
            let user = 100 * call;
            let idle = 50 * call + 50;
            let output = format!(
                "__TG_CPU__\ncpu  {user} 0 0 {idle}\n__TG_MEM__\nMemTotal: 2048000 kB\nMemAvailable: 1024000 kB\nSwapTotal: 1024000 kB\nSwapFree: 512000 kB\n__TG_DF__\nFilesystem 1024-blocks Used Available Capacity Mounted on\n/dev/sda1 104857600 20971520 78643200 22% /\n"
            );
            let _ = session.data(channel, output.into_bytes());
            let _ = session.exit_status_request(channel, 0);
        } else if command == "fail" {
            let _ = session.extended_data(channel, 1, b"boom".to_vec());
            let _ = session.exit_status_request(channel, 2);
        } else {
            let _ = session.data(channel, b"ok\n".to_vec());
            let _ = session.exit_status_request(channel, 0);
        }
        let _ = session.eof(channel);
        let _ = session.close(channel);
        Ok(())
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let _ = session.channel_success(channel);
        session.data(channel, b"fake-shell$ ".to_vec())?;
        Ok(())
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if !self.forwarded_channels.contains(&channel) {
            session.data(channel, data.to_vec())?;
        }
        Ok(())
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host_to_connect: &str,
        port_to_connect: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: russh::server::ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        let target = format!("{host_to_connect}:{port_to_connect}");
        self.forwarded_channels.insert(channel.id());
        match tokio::net::TcpStream::connect(&target).await {
            Ok(mut stream) => {
                self.direct_tcpip.fetch_add(1, Ordering::SeqCst);
                reply.accept().await;
                tokio::spawn(async move {
                    let mut channel_stream = channel.into_stream();
                    let _ = tokio::io::copy_bidirectional(&mut stream, &mut channel_stream).await;
                });
            }
            Err(_) => {
                reply.accept().await;
                tokio::spawn(async move {
                    let mut channel = channel;
                    while let Some(msg) = channel.wait().await {
                        match msg {
                            russh::ChannelMsg::Data { data } => {
                                let _ = channel.data_bytes(data).await;
                            }
                            russh::ChannelMsg::Eof | russh::ChannelMsg::Close => break,
                            _ => {}
                        }
                    }
                });
            }
        }
        Ok(())
    }
}

async fn start_counted_server() -> (u16, Arc<AtomicUsize>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let config = russh::server::Config {
        inactivity_timeout: Some(Duration::from_secs(60)),
        auth_rejection_time: Duration::from_millis(10),
        auth_rejection_time_initial: Some(Duration::ZERO),
        keys: vec![
            russh::keys::PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519)
                .unwrap(),
        ],
        ..Default::default()
    };
    let direct_tcpip = Arc::new(AtomicUsize::new(0));
    let mut server = TestServer {
        direct_tcpip: direct_tcpip.clone(),
        probe_calls: Arc::new(AtomicUsize::new(0)),
        forwarded_channels: std::collections::HashSet::new(),
    };
    tokio::spawn(async move {
        let running = server.run_on_socket(Arc::new(config), &listener);
        let _ = running.await;
    });
    (port, direct_tcpip)
}

async fn start_server() -> u16 {
    start_counted_server().await.0
}

fn known_hosts_path() -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "termgate-known-hosts-{}-{:?}.txt",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_file(&path);
    path
}

fn test_host(port: u16) -> Host {
    Host {
        host: "127.0.0.1".into(),
        port,
        username: "tester".into(),
        auth: AuthKind::Password,
        password: Some("pw".into()),
        ..Host::default()
    }
}

#[tokio::test]
async fn password_auth_and_pty_echo() {
    let port = start_server().await;
    let connection = ssh::connect(
        &test_host(port),
        &[],
        known_hosts_path(),
        Duration::from_secs(5),
    )
    .await
    .expect("connect");
    let mut pty = connection.open_pty(80, 24).await.expect("pty");
    pty.send(b"hello\r".to_vec());

    let mut output = Vec::new();
    for _ in 0..20 {
        match tokio::time::timeout(Duration::from_secs(2), pty.next_event()).await {
            Ok(Some(PtyEvent::Data(bytes))) => {
                output.extend_from_slice(&bytes);
                if String::from_utf8_lossy(&output).contains("hello") {
                    break;
                }
            }
            Ok(Some(PtyEvent::Closed(_))) | Ok(None) => break,
            Err(_) => break,
        }
    }
    assert!(
        String::from_utf8_lossy(&output).contains("hello"),
        "pty output was {:?}",
        String::from_utf8_lossy(&output)
    );
}

#[tokio::test]
async fn disconnect_closes_pty_session() {
    let port = start_server().await;
    let connection = ssh::connect(
        &test_host(port),
        &[],
        known_hosts_path(),
        Duration::from_secs(5),
    )
    .await
    .expect("connect");
    let mut pty = connection.open_pty(80, 24).await.expect("pty");
    connection.disconnect().await;
    let closed = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(event) = pty.next_event().await {
            if matches!(event, PtyEvent::Closed(_)) {
                return true;
            }
        }
        true
    })
    .await
    .unwrap_or(false);
    assert!(closed, "pty should close after explicit SSH DISCONNECT");
}

#[test]
fn core_handle_close_tab_closes_session_and_emits_closed() {
    use std::time::Instant;

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let port = rt.block_on(start_server());
    let data_dir = std::env::temp_dir().join(format!(
        "termgate-runtime-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&data_dir);
    let core = CoreHandle::start(data_dir.clone(), Arc::new(|| {}));
    let mut host = test_host(port);
    host.id = 1;
    core.send(Command::Connect {
        tab_id: 1,
        host,
        jumps: Vec::new(),
    });

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut connected = false;
    while Instant::now() < deadline && !connected {
        while let Some(event) = core.try_recv() {
            match event {
                Event::Connected { tab_id: 1 } => {
                    connected = true;
                    break;
                }
                Event::Closed {
                    tab_id: 1,
                    error: Some(error),
                } => panic!("connect failed: {error}"),
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(connected, "expected Connected event");

    core.send(Command::CloseTab { tab_id: 1 });
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut closed = false;
    while Instant::now() < deadline && !closed {
        while let Some(event) = core.try_recv() {
            if matches!(event, Event::Closed { tab_id: 1, .. }) {
                closed = true;
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(closed, "expected Closed event after CloseTab");
    drop(core);
    drop(rt);
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[tokio::test]
async fn wrong_password_is_rejected() {
    let port = start_server().await;
    let mut host = test_host(port);
    host.password = Some("wrong".into());
    let result = ssh::connect(&host, &[], known_hosts_path(), Duration::from_secs(5)).await;
    let error = result.err().expect("expected authentication error");
    assert!(error.to_string().contains("认证失败"), "{error}");
}

#[tokio::test]
async fn local_tunnel_forwards_bytes() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let port = start_server().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let local_port = listener.local_addr().unwrap().port();
    drop(listener);

    let echo = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let remote_port = echo.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = echo.accept().await {
            tokio::spawn(async move {
                let mut buffer = [0u8; 1024];
                while let Ok(read) = stream.read(&mut buffer).await {
                    if read == 0 {
                        break;
                    }
                    if stream.write_all(&buffer[..read]).await.is_err() {
                        break;
                    }
                }
            });
        }
    });

    let definition = Tunnel {
        id: 1,
        host_id: 1,
        name: "test".into(),
        local_port,
        remote_host: "127.0.0.1".into(),
        remote_port,
        status: termgate_core::model::TunnelStatus::Stopped,
    };
    let running = tunnel::start(
        &test_host(port),
        &[],
        &definition,
        known_hosts_path(),
        Duration::from_secs(5),
    )
    .await
    .expect("tunnel");

    let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", local_port))
        .await
        .expect("connect tunnel");
    socket.write_all(b"ping").await.unwrap();
    let mut buffer = [0u8; 4];
    tokio::time::timeout(Duration::from_secs(2), socket.read_exact(&mut buffer))
        .await
        .expect("read timeout")
        .expect("read");
    assert_eq!(&buffer, b"ping");
    running.stop();
}

async fn read_pty_echo(pty: &mut termgate_core::ssh::PtySession, needle: &str) -> bool {
    let mut output = Vec::new();
    for _ in 0..20 {
        match tokio::time::timeout(Duration::from_secs(2), pty.next_event()).await {
            Ok(Some(PtyEvent::Data(bytes))) => {
                output.extend_from_slice(&bytes);
                if String::from_utf8_lossy(&output).contains(needle) {
                    return true;
                }
            }
            Ok(Some(PtyEvent::Closed(_))) | Ok(None) => break,
            Err(_) => break,
        }
    }
    false
}

#[tokio::test]
async fn proxy_jump_chain_connects_through_intermediate_hops() {
    let (first_port, first_hops) = start_counted_server().await;
    let (second_port, second_hops) = start_counted_server().await;
    let (target_port, target_hops) = start_counted_server().await;

    let mut bastion = test_host(first_port);
    bastion.alias = "bastion".into();
    let mut target = test_host(target_port);
    target.proxy_jump = vec!["bastion".into(), format!("127.0.0.1:{second_port}")];
    let jumps = ssh::resolve_proxy_jumps(&target, &[bastion]);
    assert_eq!(jumps.len(), 2);

    let connection = ssh::connect(&target, &jumps, known_hosts_path(), Duration::from_secs(5))
        .await
        .expect("connect through two jumps");
    let mut pty = connection.open_pty(80, 24).await.expect("pty");
    pty.send(b"chain-ok\r".to_vec());
    assert!(read_pty_echo(&mut pty, "chain-ok").await, "echo via chain");
    assert_eq!(first_hops.load(Ordering::SeqCst), 1);
    assert_eq!(second_hops.load(Ordering::SeqCst), 1);
    assert_eq!(target_hops.load(Ordering::SeqCst), 0);
    connection.disconnect().await;
}

#[tokio::test]
async fn proxy_jump_loop_is_rejected() {
    let (port, _) = start_counted_server().await;
    let mut target = test_host(port);
    target.proxy_jump = vec![format!("127.0.0.1:{port}")];
    let jumps = ssh::resolve_proxy_jumps(&target, &[]);
    let error = ssh::connect(&target, &jumps, known_hosts_path(), Duration::from_secs(5))
        .await
        .err()
        .expect("loop should fail");
    assert!(error.to_string().contains("跳板链路存在循环"), "{error}");
}

#[tokio::test]
async fn proxy_jump_auth_failure_names_failed_hop() {
    let (jump_port, _) = start_counted_server().await;
    let (target_port, _) = start_counted_server().await;
    let mut bastion = test_host(jump_port);
    bastion.alias = "bastion".into();
    bastion.password = Some("wrong".into());
    let mut target = test_host(target_port);
    target.proxy_jump = vec!["bastion".into()];
    let jumps = ssh::resolve_proxy_jumps(&target, &[bastion]);
    let error = ssh::connect(&target, &jumps, known_hosts_path(), Duration::from_secs(5))
        .await
        .err()
        .expect("jump auth should fail");
    let text = error.to_string();
    assert!(text.contains("跳板 bastion ("), "{text}");
    assert!(text.contains("失败"), "{text}");
}

#[test]
fn core_sftp_without_session_reports_not_connected() {
    use std::time::Instant;

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let data_dir = std::env::temp_dir().join(format!(
        "termgate-runtime-sftp-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&data_dir);
    let core = CoreHandle::start(data_dir.clone(), Arc::new(|| {}));
    let mut host = Host {
        id: 7,
        alias: "ghost".into(),
        ..test_host(1)
    };
    host.id = 7;
    core.send(Command::SftpList {
        request_id: 1,
        host: host.clone(),
        path: "/".into(),
    });
    core.send(Command::SftpDisconnect { host_id: 7 });

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut listing_error = None;
    let mut session_disconnects = 0;
    while Instant::now() < deadline {
        while let Some(event) = core.try_recv() {
            match event {
                Event::SftpListing {
                    host_id: 7,
                    error: Some(error),
                    ..
                } => listing_error = Some(error),
                Event::SftpSession {
                    host_id: 7,
                    connected: false,
                    ..
                } => session_disconnects += 1,
                _ => {}
            }
        }
        if listing_error.is_some() && session_disconnects >= 2 {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(listing_error.as_deref(), Some("SFTP 错误: 未连接"));
    assert_eq!(session_disconnects, 2);
    drop(core);
    drop(rt);
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[tokio::test]
async fn exec_command_returns_stderr_for_failed_commands() {
    let port = start_server().await;
    let connection = ssh::connect(
        &test_host(port),
        &[],
        known_hosts_path(),
        Duration::from_secs(5),
    )
    .await
    .expect("connect");
    let output = connection
        .exec_command("echo hi", Duration::from_secs(5))
        .await
        .expect("exec");
    assert_eq!(output, "ok\n");
    let error = connection
        .exec_command("fail", Duration::from_secs(5))
        .await
        .expect_err("failed command");
    let message = error.to_string();
    assert!(message.contains("退出码 2"), "{message}");
    assert!(message.contains("boom"), "{message}");
}

#[tokio::test]
async fn exec_command_runs_remote_monitor_probe() {
    let port = start_server().await;
    let connection = ssh::connect(
        &test_host(port),
        &[],
        known_hosts_path(),
        Duration::from_secs(5),
    )
    .await
    .expect("connect");
    let output = connection
        .exec_command(
            termgate_core::monitor::PROBE_COMMAND,
            Duration::from_secs(5),
        )
        .await
        .expect("probe");
    let snapshot = termgate_core::monitor::parse_probe(&output).expect("snapshot");
    assert_eq!(snapshot.mem_total, 2048000 * 1024);
    assert_eq!(snapshot.disks.len(), 1);
}

#[test]
fn runtime_monitor_emits_samples_until_stopped() {
    use std::time::Instant;

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let port = rt.block_on(start_server());
    let data_dir = std::env::temp_dir().join(format!(
        "termgate-runtime-monitor-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&data_dir);
    let core = CoreHandle::start(data_dir.clone(), Arc::new(|| {}));
    let mut host = test_host(port);
    host.id = 7;
    core.send(Command::MonitorStart {
        host_id: 7,
        host,
        jumps: Vec::new(),
        tab_id: None,
        interval_secs: 10,
    });

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut sample = None;
    while Instant::now() < deadline && sample.is_none() {
        while let Some(event) = core.try_recv() {
            if let Event::MonitorSample { host_id: 7, result } = event {
                match result {
                    Ok(value) => sample = Some(value),
                    Err(error) => panic!("monitor failed: {error}"),
                }
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let sample = sample.expect("expected MonitorSample");
    assert_eq!(sample.mem_total, 2048000 * 1024);
    assert_eq!(sample.swap_total, 1024000 * 1024);
    assert!(
        sample.cpu_percent.is_some(),
        "first sample should include CPU usage"
    );
    assert_eq!(sample.disks.len(), 1);

    core.send(Command::MonitorStop { host_id: 7 });
    core.send(Command::Shutdown);
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut done = false;
    while Instant::now() < deadline && !done {
        while let Some(event) = core.try_recv() {
            if matches!(event, Event::ShutdownDone) {
                done = true;
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(done, "expected ShutdownDone event");
    drop(core);
    drop(rt);
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn core_shutdown_disconnects_and_emits_done() {
    use std::time::Instant;

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let port = rt.block_on(start_server());
    let data_dir = std::env::temp_dir().join(format!(
        "termgate-runtime-shutdown-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&data_dir);
    let core = CoreHandle::start(data_dir.clone(), Arc::new(|| {}));
    for tab_id in 1..=2u64 {
        core.send(Command::Connect {
            tab_id,
            host: test_host(port),
            jumps: Vec::new(),
        });
    }

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut connected = 0;
    while Instant::now() < deadline && connected < 2 {
        while let Some(event) = core.try_recv() {
            if let Event::Connected { .. } = event {
                connected += 1;
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(connected, 2, "expected both tabs connected");

    let started = Instant::now();
    core.send(Command::Shutdown);
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut done = false;
    while Instant::now() < deadline && !done {
        while let Some(event) = core.try_recv() {
            if matches!(event, Event::ShutdownDone) {
                done = true;
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let elapsed = started.elapsed();
    assert!(done, "expected ShutdownDone event");
    assert!(
        elapsed < Duration::from_millis(2500),
        "shutdown took {elapsed:?}"
    );
    drop(core);
    drop(rt);
    let _ = std::fs::remove_dir_all(&data_dir);
}
