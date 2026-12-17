use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use russh::server::{Auth, Msg, Server as _, Session};
use russh::{Channel, ChannelId, Pty};
use termgate_core::model::{AuthKind, Host, Tunnel};
use termgate_core::runtime::{Command, CoreHandle, Event};
use termgate_core::ssh::{self, PtyEvent};
use termgate_core::tunnel;

struct TestServer;

impl russh::server::Server for TestServer {
    type Handler = Self;

    fn new_client(&mut self, _: Option<SocketAddr>) -> Self {
        Self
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
        session.data(channel, data.to_vec())?;
        Ok(())
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        _channel: Channel<Msg>,
        _host_to_connect: &str,
        _port_to_connect: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: russh::server::ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }
}

async fn start_server() -> u16 {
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
    tokio::spawn(async move {
        let mut server = TestServer;
        let running = server.run_on_socket(Arc::new(config), &listener);
        let _ = running.await;
    });
    port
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
    let connection = ssh::connect(&test_host(port), known_hosts_path(), Duration::from_secs(5))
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
    let connection = ssh::connect(&test_host(port), known_hosts_path(), Duration::from_secs(5))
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
    core.send(Command::Connect { tab_id: 1, host });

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
    let result = ssh::connect(&host, known_hosts_path(), Duration::from_secs(5)).await;
    let error = result.err().expect("expected authentication error");
    assert!(error.to_string().contains("认证失败"), "{error}");
}

#[tokio::test]
async fn local_tunnel_forwards_bytes() {
    let port = start_server().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let local_port = listener.local_addr().unwrap().port();
    drop(listener);

    let definition = Tunnel {
        id: 1,
        host_id: 1,
        name: "test".into(),
        local_port,
        remote_host: "127.0.0.1".into(),
        remote_port: 7000,
        status: termgate_core::model::TunnelStatus::Stopped,
    };
    let running = tunnel::start(
        &test_host(port),
        &definition,
        known_hosts_path(),
        Duration::from_secs(5),
    )
    .await
    .expect("tunnel");

    let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", local_port))
        .await
        .expect("connect tunnel");
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    socket.write_all(b"ping").await.unwrap();
    let mut buffer = [0u8; 4];
    tokio::time::timeout(Duration::from_secs(2), socket.read_exact(&mut buffer))
        .await
        .expect("read timeout")
        .expect("read");
    assert_eq!(&buffer, b"ping");
    running.stop();
}
