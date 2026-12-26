//! Async command/event bridge between the UI and SSH/tunnel services.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use russh_sftp::client::SftpSession;
use tokio::sync::{Mutex, mpsc};
use tokio_util::sync::CancellationToken;

use crate::model::{Host, HostId, Tunnel, TunnelStatus};
use crate::monitor::{self, CpuTicks, MonitorSample, ProbeSnapshot};
use crate::sftp::{self, RemoteEntry, SftpError, TextPreview, TransferSummary};
use crate::ssh::{self, PtyEvent, PtyHandle, SshConnection, SshError};
use crate::tunnel::{self, RunningTunnel};
use crate::update::{self, UpdateCheckOutcome, UpdateRelease};

pub type Waker = Arc<dyn Fn() + Send + Sync>;

const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug)]
pub enum Command {
    Connect {
        tab_id: u64,
        host: Host,
        jumps: Vec<Host>,
    },
    Input {
        tab_id: u64,
        bytes: Vec<u8>,
    },
    Resize {
        tab_id: u64,
        cols: u16,
        rows: u16,
    },
    CloseTab {
        tab_id: u64,
    },
    TunnelStart {
        host: Host,
        jumps: Vec<Host>,
        tunnel: Tunnel,
    },
    TunnelStop {
        id: u64,
    },
    SftpOpen {
        request_id: u64,
        host: Host,
        jumps: Vec<Host>,
        path: String,
    },
    SftpList {
        request_id: u64,
        host: Host,
        path: String,
    },
    SftpMkdir {
        request_id: u64,
        host: Host,
        path: String,
    },
    SftpRemove {
        request_id: u64,
        host: Host,
        path: String,
        is_dir: bool,
    },
    SftpRename {
        request_id: u64,
        host: Host,
        old: String,
        new: String,
    },
    SftpReadText {
        request_id: u64,
        host: Host,
        path: String,
    },
    SftpUpload {
        transfer_id: u64,
        host: Host,
        local: PathBuf,
        remote: String,
    },
    SftpDownload {
        transfer_id: u64,
        host: Host,
        remote: String,
        local: PathBuf,
    },
    SftpCancel {
        transfer_id: u64,
    },
    SftpDisconnect {
        host_id: HostId,
    },
    MonitorStart {
        host_id: HostId,
        host: Host,
        jumps: Vec<Host>,
        /// Connected terminal tab for the same host, reused for probing.
        tab_id: Option<u64>,
        /// Sampling interval configured in the settings page.
        interval_secs: u32,
    },
    MonitorStop {
        host_id: HostId,
    },
    UpdateCheck {
        request_id: u64,
    },
    UpdateDownload {
        request_id: u64,
        release: UpdateRelease,
    },
    UpdateCancel {
        request_id: u64,
    },
    Shutdown,
}

#[derive(Debug)]
pub enum Event {
    Connected {
        tab_id: u64,
    },
    Output {
        tab_id: u64,
        bytes: Vec<u8>,
    },
    Closed {
        tab_id: u64,
        error: Option<String>,
    },
    TunnelState {
        id: u64,
        status: TunnelStatus,
        local_port: u16,
        error: Option<String>,
    },
    SftpSession {
        host_id: HostId,
        connected: bool,
        error: Option<String>,
    },
    SftpListing {
        request_id: u64,
        host_id: u64,
        path: String,
        entries: Vec<RemoteEntry>,
        error: Option<String>,
    },
    SftpOpDone {
        request_id: u64,
        error: Option<String>,
    },
    SftpText {
        request_id: u64,
        host_id: HostId,
        path: String,
        result: Result<TextPreview, String>,
    },
    SftpProgress {
        transfer_id: u64,
        file: String,
        transferred: u64,
        total: u64,
    },
    SftpDone {
        transfer_id: u64,
        error: Option<String>,
        summary: Option<TransferSummary>,
    },
    MonitorSample {
        host_id: HostId,
        result: Result<MonitorSample, String>,
    },
    UpdateChecked {
        request_id: u64,
        result: Result<UpdateCheckOutcome, String>,
    },
    UpdateDownloadProgress {
        request_id: u64,
        downloaded: u64,
        total: u64,
    },
    UpdateDownloaded {
        request_id: u64,
        result: Result<PathBuf, String>,
        cancelled: bool,
    },
    ShutdownDone,
    Error {
        message: String,
    },
}

#[derive(Clone)]
struct EventSink {
    tx: std::sync::mpsc::Sender<Event>,
    waker: Waker,
}

impl EventSink {
    fn send(&self, event: Event) {
        let _ = self.tx.send(event);
        (self.waker)();
    }
}

pub struct CoreHandle {
    tx: mpsc::UnboundedSender<Command>,
    rx: std::sync::mpsc::Receiver<Event>,
    _runtime: tokio::runtime::Runtime,
}

impl CoreHandle {
    pub fn start(data_dir: PathBuf, waker: Waker) -> Self {
        let (command_tx, command_rx) = mpsc::unbounded_channel();
        let (event_tx, event_rx) = std::sync::mpsc::channel();
        let sink = EventSink {
            tx: event_tx,
            waker,
        };
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("tokio runtime");
        let _ = std::fs::create_dir_all(&data_dir);
        runtime.spawn(dispatch(command_rx, sink, data_dir));
        Self {
            tx: command_tx,
            rx: event_rx,
            _runtime: runtime,
        }
    }

    pub fn send(&self, command: Command) {
        let _ = self.tx.send(command);
    }

    pub fn try_recv(&self) -> Option<Event> {
        self.rx.try_recv().ok()
    }

    /// Ask the core to disconnect every session and wait briefly for it.
    pub fn shutdown(&self) {
        if self.tx.send(Command::Shutdown).is_err() {
            return;
        }
        let deadline = std::time::Instant::now() + SHUTDOWN_TIMEOUT + Duration::from_millis(500);
        while std::time::Instant::now() < deadline {
            match self.rx.try_recv() {
                Ok(Event::ShutdownDone) => return,
                Ok(_) => {}
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
            }
        }
    }
}

impl Drop for CoreHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

type SftpSessions = Arc<Mutex<HashMap<HostId, SftpEntry>>>;
type SftpLocks = Arc<Mutex<HashMap<HostId, Arc<Mutex<()>>>>>;
type TabConnections = Arc<Mutex<HashMap<u64, Arc<SshConnection>>>>;
type MonitorConnections = Arc<Mutex<HashMap<HostId, Arc<SshConnection>>>>;

/// Shared handles used by a background host monitor task.
#[derive(Clone)]
struct MonitorShared {
    known_hosts: PathBuf,
    connections: TabConnections,
    monitor_connections: MonitorConnections,
    timeout: Duration,
}

#[derive(Clone)]
struct SftpEntry {
    connection: Arc<SshConnection>,
    sftp: Arc<SftpSession>,
}

async fn host_sftp_lock(locks: &SftpLocks, host_id: HostId) -> Arc<Mutex<()>> {
    let mut map = locks.lock().await;
    map.entry(host_id)
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

async fn open_sftp_session(
    host: &Host,
    jumps: &[Host],
    known_hosts: &Path,
    timeout: Duration,
    sessions: &SftpSessions,
    locks: &SftpLocks,
) -> Result<SftpEntry, SftpError> {
    let lock = host_sftp_lock(locks, host.id).await;
    let _guard = lock.lock().await;
    if let Some(entry) = sessions.lock().await.get(&host.id).cloned() {
        if !entry.connection.is_closed() {
            return Ok(entry);
        }
        sessions.lock().await.remove(&host.id);
    }
    let connection = Arc::new(ssh::connect(host, jumps, known_hosts.to_path_buf(), timeout).await?);
    let sftp = Arc::new(connection.open_sftp().await?);
    let entry = SftpEntry { connection, sftp };
    sessions.lock().await.insert(host.id, entry.clone());
    Ok(entry)
}

async fn existing_sftp_session(
    host_id: HostId,
    sessions: &SftpSessions,
) -> Result<SftpEntry, SftpError> {
    let entry = sessions.lock().await.get(&host_id).cloned();
    match entry {
        None => Err(SftpError::Sftp("未连接".into())),
        Some(entry) if entry.connection.is_closed() => {
            let mut guard = sessions.lock().await;
            if guard
                .get(&host_id)
                .is_some_and(|current| Arc::ptr_eq(&current.sftp, &entry.sftp))
            {
                guard.remove(&host_id);
            }
            Err(SftpError::Sftp("连接已断开".into()))
        }
        Some(entry) => Ok(entry),
    }
}

async fn cleanup_closed_session(
    host_id: HostId,
    entry: &SftpEntry,
    sessions: &SftpSessions,
    sink: &EventSink,
) -> bool {
    if !entry.connection.is_closed() {
        return false;
    }
    let mut guard = sessions.lock().await;
    if guard
        .get(&host_id)
        .is_some_and(|current| Arc::ptr_eq(&current.sftp, &entry.sftp))
    {
        guard.remove(&host_id);
    }
    drop(guard);
    sink.send(Event::SftpSession {
        host_id,
        connected: false,
        error: Some("SFTP 会话已断开".into()),
    });
    true
}

async fn monitor_connection(
    host: &Host,
    jumps: &[Host],
    tab_id: Option<u64>,
    shared: &MonitorShared,
) -> Result<Arc<SshConnection>, String> {
    if let Some(tab_id) = tab_id {
        let reused = shared.connections.lock().await.get(&tab_id).cloned();
        if let Some(connection) = reused
            && !connection.is_closed()
        {
            return Ok(connection);
        }
    }
    if let Some(connection) = shared
        .monitor_connections
        .lock()
        .await
        .get(&host.id)
        .cloned()
    {
        if !connection.is_closed() {
            return Ok(connection);
        }
        shared.monitor_connections.lock().await.remove(&host.id);
    }
    let connection = ssh::connect(host, jumps, shared.known_hosts.clone(), shared.timeout)
        .await
        .map_err(|error| error.to_string())?;
    let connection = Arc::new(connection);
    shared
        .monitor_connections
        .lock()
        .await
        .insert(host.id, connection.clone());
    Ok(connection)
}

async fn probe_once(
    host: &Host,
    jumps: &[Host],
    tab_id: Option<u64>,
    shared: &MonitorShared,
) -> Result<ProbeSnapshot, String> {
    let connection = monitor_connection(host, jumps, tab_id, shared).await?;
    match connection
        .exec_command(monitor::PROBE_COMMAND, monitor::PROBE_TIMEOUT)
        .await
    {
        Ok(output) => monitor::parse_probe(&output),
        Err(SshError::Command(_)) => Err(monitor::UNSUPPORTED_ERROR.to_owned()),
        Err(error) => Err(error.to_string()),
    }
}

async fn next_monitor_sample(
    host: &Host,
    jumps: &[Host],
    tab_id: Option<u64>,
    shared: &MonitorShared,
    previous_cpu: &mut Option<CpuTicks>,
) -> Result<MonitorSample, String> {
    let mut snapshot = probe_once(host, jumps, tab_id, shared).await?;
    let mut percent = None;
    match (previous_cpu.as_ref(), snapshot.cpu) {
        (Some(previous), Some(current)) => {
            percent = monitor::cpu_percent(previous, &current);
        }
        (None, Some(previous)) => {
            // Take a quick second reading so the first sample already carries a
            // meaningful CPU percentage instead of "sampling...".
            tokio::time::sleep(Duration::from_millis(400)).await;
            if let Ok(second) = probe_once(host, jumps, tab_id, shared).await {
                if let Some(current) = second.cpu.as_ref() {
                    percent = monitor::cpu_percent(&previous, current);
                }
                snapshot = second;
            }
        }
        _ => {}
    }
    *previous_cpu = snapshot.cpu;
    Ok(monitor::build_sample(snapshot, percent))
}

#[allow(clippy::too_many_arguments)]
async fn run_monitor(
    host_id: HostId,
    host: Host,
    jumps: Vec<Host>,
    tab_id: Option<u64>,
    interval_secs: u32,
    shared: MonitorShared,
    token: CancellationToken,
    sink: EventSink,
) {
    let mut previous_cpu = None;
    let mut ticker = tokio::time::interval(monitor::interval_from_secs(interval_secs));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    ticker.tick().await;
    loop {
        let result = tokio::select! {
            biased;
            _ = token.cancelled() => break,
            result = next_monitor_sample(&host, &jumps, tab_id, &shared, &mut previous_cpu) => result,
        };
        if token.is_cancelled() {
            break;
        }
        sink.send(Event::MonitorSample { host_id, result });
        tokio::select! {
            biased;
            _ = token.cancelled() => break,
            _ = ticker.tick() => {}
        }
    }
}

async fn dispatch(
    mut commands: mpsc::UnboundedReceiver<Command>,
    sink: EventSink,
    data_dir: PathBuf,
) {
    let known_hosts = data_dir.join("known_hosts");
    let sessions: Arc<Mutex<HashMap<u64, PtyHandle>>> = Arc::new(Mutex::new(HashMap::new()));
    let connects: Arc<Mutex<HashMap<u64, tokio::task::AbortHandle>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let connections: Arc<Mutex<HashMap<u64, Arc<SshConnection>>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let tunnels: Arc<Mutex<HashMap<u64, RunningTunnel>>> = Arc::new(Mutex::new(HashMap::new()));
    let sftp_cancels: Arc<Mutex<HashMap<u64, (HostId, CancellationToken)>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let sftp_sessions: SftpSessions = Arc::new(Mutex::new(HashMap::new()));
    let sftp_locks: SftpLocks = Arc::new(Mutex::new(HashMap::new()));
    let monitor_cancels: Arc<Mutex<HashMap<HostId, CancellationToken>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let monitor_connections: MonitorConnections = Arc::new(Mutex::new(HashMap::new()));
    let update_cancels: Arc<Mutex<HashMap<u64, CancellationToken>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let timeout = Duration::from_secs(30);

    while let Some(command) = commands.recv().await {
        match command {
            Command::Connect {
                tab_id,
                host,
                jumps,
            } => {
                let sink = sink.clone();
                let known_hosts = known_hosts.clone();
                let sessions = sessions.clone();
                let connects = connects.clone();
                let connections = connections.clone();
                let task = tokio::spawn(async move {
                    let connection = match ssh::connect(&host, &jumps, known_hosts, timeout).await {
                        Ok(connection) => Arc::new(connection),
                        Err(error) => {
                            sink.send(Event::Closed {
                                tab_id,
                                error: Some(error.to_string()),
                            });
                            return;
                        }
                    };
                    connections.lock().await.insert(tab_id, connection.clone());
                    let mut pty = match connection.open_pty(100, 30).await {
                        Ok(pty) => pty,
                        Err(error) => {
                            connections.lock().await.remove(&tab_id);
                            sink.send(Event::Closed {
                                tab_id,
                                error: Some(error.to_string()),
                            });
                            return;
                        }
                    };
                    let handle = pty.handle();
                    sessions.lock().await.insert(tab_id, handle);
                    sink.send(Event::Connected { tab_id });
                    while let Some(event) = pty.next_event().await {
                        match event {
                            PtyEvent::Data(bytes) => sink.send(Event::Output { tab_id, bytes }),
                            PtyEvent::Closed(error) => {
                                sessions.lock().await.remove(&tab_id);
                                sink.send(Event::Closed { tab_id, error });
                                break;
                            }
                        }
                    }
                    sessions.lock().await.remove(&tab_id);
                    connections.lock().await.remove(&tab_id);
                });
                if let Some(previous) = connects.lock().await.insert(tab_id, task.abort_handle()) {
                    previous.abort();
                }
            }
            Command::Input { tab_id, bytes } => {
                if let Some(handle) = sessions.lock().await.get(&tab_id) {
                    handle.send(bytes);
                }
            }
            Command::Resize { tab_id, cols, rows } => {
                if let Some(handle) = sessions.lock().await.get(&tab_id) {
                    handle.resize(cols, rows);
                }
            }
            Command::CloseTab { tab_id } => {
                // Send an explicit SSH DISCONNECT in a detached task so the
                // dispatch loop never waits on the network. Taking the Arc out
                // first keeps it alive even if the connect task is aborted.
                if let Some(connection) = connections.lock().await.remove(&tab_id) {
                    tokio::spawn(async move {
                        let _ =
                            tokio::time::timeout(Duration::from_secs(2), connection.disconnect())
                                .await;
                    });
                }
                // Close an established PTY first; its task will observe the
                // close, emit Event::Closed, and clean up on its own. Only an
                // in-flight connection (no PTY yet) is aborted.
                if let Some(handle) = sessions.lock().await.remove(&tab_id) {
                    handle.close();
                    connects.lock().await.remove(&tab_id);
                } else if let Some(task) = connects.lock().await.remove(&tab_id) {
                    task.abort();
                }
            }
            Command::TunnelStart {
                host,
                jumps,
                tunnel,
            } => {
                let id = tunnel.id;
                let local_port = tunnel.local_port;
                match tunnel::start(&host, &jumps, &tunnel, known_hosts.clone(), timeout).await {
                    Ok(running) => {
                        let actual_port = running.local_port;
                        tunnels.lock().await.insert(id, running);
                        sink.send(Event::TunnelState {
                            id,
                            status: TunnelStatus::Forwarding,
                            local_port: actual_port,
                            error: None,
                        });
                    }
                    Err(error) => {
                        sink.send(Event::TunnelState {
                            id,
                            status: TunnelStatus::Failed,
                            local_port,
                            error: Some(error.to_string()),
                        });
                    }
                }
            }
            Command::TunnelStop { id } => {
                if let Some(running) = tunnels.lock().await.remove(&id) {
                    running.stop();
                    sink.send(Event::TunnelState {
                        id,
                        status: TunnelStatus::Stopped,
                        local_port: 0,
                        error: None,
                    });
                }
            }
            Command::SftpOpen {
                request_id,
                host,
                jumps,
                path,
            } => {
                let sink = sink.clone();
                let known_hosts = known_hosts.clone();
                let sessions = sftp_sessions.clone();
                let locks = sftp_locks.clone();
                tokio::spawn(async move {
                    let entry = match open_sftp_session(
                        &host,
                        &jumps,
                        &known_hosts,
                        timeout,
                        &sessions,
                        &locks,
                    )
                    .await
                    {
                        Ok(entry) => entry,
                        Err(error) => {
                            let text = error.to_string();
                            sink.send(Event::SftpSession {
                                host_id: host.id,
                                connected: false,
                                error: Some(text.clone()),
                            });
                            sink.send(Event::SftpListing {
                                request_id,
                                host_id: host.id,
                                path,
                                entries: Vec::new(),
                                error: Some(text),
                            });
                            return;
                        }
                    };
                    sink.send(Event::SftpSession {
                        host_id: host.id,
                        connected: true,
                        error: None,
                    });
                    let (entries, error) = match sftp::list(&entry.sftp, &path).await {
                        Ok(entries) => (entries, None),
                        Err(error) => (Vec::new(), Some(error.to_string())),
                    };
                    sink.send(Event::SftpListing {
                        request_id,
                        host_id: host.id,
                        path,
                        entries,
                        error,
                    });
                    cleanup_closed_session(host.id, &entry, &sessions, &sink).await;
                });
            }
            Command::SftpList {
                request_id,
                host,
                path,
            } => {
                let sink = sink.clone();
                let sessions = sftp_sessions.clone();
                tokio::spawn(async move {
                    let (entries, error) = match existing_sftp_session(host.id, &sessions).await {
                        Ok(entry) => match sftp::list(&entry.sftp, &path).await {
                            Ok(entries) => {
                                cleanup_closed_session(host.id, &entry, &sessions, &sink).await;
                                (entries, None)
                            }
                            Err(error) => {
                                cleanup_closed_session(host.id, &entry, &sessions, &sink).await;
                                (Vec::new(), Some(error.to_string()))
                            }
                        },
                        Err(error) => {
                            let text = error.to_string();
                            sink.send(Event::SftpSession {
                                host_id: host.id,
                                connected: false,
                                error: Some(text.clone()),
                            });
                            (Vec::new(), Some(text))
                        }
                    };
                    sink.send(Event::SftpListing {
                        request_id,
                        host_id: host.id,
                        path,
                        entries,
                        error,
                    });
                });
            }
            Command::SftpMkdir {
                request_id,
                host,
                path,
            } => {
                let sink = sink.clone();
                let sessions = sftp_sessions.clone();
                tokio::spawn(async move {
                    let result = match existing_sftp_session(host.id, &sessions).await {
                        Ok(entry) => {
                            let result = sftp::create_dir(&entry.sftp, &path).await;
                            if result.is_err() {
                                cleanup_closed_session(host.id, &entry, &sessions, &sink).await;
                            }
                            result
                        }
                        Err(error) => Err(error),
                    };
                    sink.send(Event::SftpOpDone {
                        request_id,
                        error: result.err().map(|error| error.to_string()),
                    });
                });
            }
            Command::SftpRemove {
                request_id,
                host,
                path,
                is_dir,
            } => {
                let sink = sink.clone();
                let sessions = sftp_sessions.clone();
                tokio::spawn(async move {
                    let result = match existing_sftp_session(host.id, &sessions).await {
                        Ok(entry) => {
                            let result = sftp::remove(&entry.sftp, &path, is_dir).await;
                            if result.is_err() {
                                cleanup_closed_session(host.id, &entry, &sessions, &sink).await;
                            }
                            result
                        }
                        Err(error) => Err(error),
                    };
                    sink.send(Event::SftpOpDone {
                        request_id,
                        error: result.err().map(|error| error.to_string()),
                    });
                });
            }
            Command::SftpRename {
                request_id,
                host,
                old,
                new,
            } => {
                let sink = sink.clone();
                let sessions = sftp_sessions.clone();
                tokio::spawn(async move {
                    let result = match existing_sftp_session(host.id, &sessions).await {
                        Ok(entry) => {
                            let result = sftp::rename(&entry.sftp, &old, &new).await;
                            if result.is_err() {
                                cleanup_closed_session(host.id, &entry, &sessions, &sink).await;
                            }
                            result
                        }
                        Err(error) => Err(error),
                    };
                    sink.send(Event::SftpOpDone {
                        request_id,
                        error: result.err().map(|error| error.to_string()),
                    });
                });
            }
            Command::SftpReadText {
                request_id,
                host,
                path,
            } => {
                let sink = sink.clone();
                let sessions = sftp_sessions.clone();
                tokio::spawn(async move {
                    let host_id = host.id;
                    let result = match existing_sftp_session(host_id, &sessions).await {
                        Ok(entry) => {
                            let result =
                                sftp::read_text(&entry.sftp, &path, sftp::PREVIEW_MAX_BYTES).await;
                            if result.is_err() {
                                cleanup_closed_session(host_id, &entry, &sessions, &sink).await;
                            }
                            result.map_err(|error| error.to_string())
                        }
                        Err(error) => {
                            let text = error.to_string();
                            sink.send(Event::SftpSession {
                                host_id,
                                connected: false,
                                error: Some(text.clone()),
                            });
                            Err(text)
                        }
                    };
                    sink.send(Event::SftpText {
                        request_id,
                        host_id,
                        path,
                        result,
                    });
                });
            }
            Command::SftpUpload {
                transfer_id,
                host,
                local,
                remote,
            } => {
                let sink = sink.clone();
                let sessions = sftp_sessions.clone();
                let cancels = sftp_cancels.clone();
                let token = CancellationToken::new();
                cancels
                    .lock()
                    .await
                    .insert(transfer_id, (host.id, token.clone()));
                tokio::spawn(async move {
                    let (progress_tx, mut progress_rx) =
                        mpsc::unbounded_channel::<crate::sftp::TransferProgress>();
                    let progress_sink = sink.clone();
                    let progress_task = tokio::spawn(async move {
                        while let Some(progress) = progress_rx.recv().await {
                            progress_sink.send(Event::SftpProgress {
                                transfer_id,
                                file: progress.file,
                                transferred: progress.transferred,
                                total: progress.total,
                            });
                        }
                    });
                    let result = match existing_sftp_session(host.id, &sessions).await {
                        Ok(entry) => {
                            let result =
                                sftp::upload(&entry.sftp, local, &remote, progress_tx, token).await;
                            if result.is_err() {
                                cleanup_closed_session(host.id, &entry, &sessions, &sink).await;
                            }
                            result
                        }
                        Err(error) => {
                            drop(progress_tx);
                            Err(error)
                        }
                    };
                    let _ = progress_task.await;
                    cancels.lock().await.remove(&transfer_id);
                    match result {
                        Ok(summary) => sink.send(Event::SftpDone {
                            transfer_id,
                            error: None,
                            summary: Some(summary),
                        }),
                        Err(error) => sink.send(Event::SftpDone {
                            transfer_id,
                            error: Some(error.to_string()),
                            summary: None,
                        }),
                    }
                });
            }
            Command::SftpDownload {
                transfer_id,
                host,
                remote,
                local,
            } => {
                let sink = sink.clone();
                let sessions = sftp_sessions.clone();
                let cancels = sftp_cancels.clone();
                let token = CancellationToken::new();
                cancels
                    .lock()
                    .await
                    .insert(transfer_id, (host.id, token.clone()));
                tokio::spawn(async move {
                    let (progress_tx, mut progress_rx) =
                        mpsc::unbounded_channel::<crate::sftp::TransferProgress>();
                    let progress_sink = sink.clone();
                    let progress_task = tokio::spawn(async move {
                        while let Some(progress) = progress_rx.recv().await {
                            progress_sink.send(Event::SftpProgress {
                                transfer_id,
                                file: progress.file,
                                transferred: progress.transferred,
                                total: progress.total,
                            });
                        }
                    });
                    let result = match existing_sftp_session(host.id, &sessions).await {
                        Ok(entry) => {
                            let result =
                                sftp::download(&entry.sftp, &remote, local, progress_tx, token)
                                    .await;
                            if result.is_err() {
                                cleanup_closed_session(host.id, &entry, &sessions, &sink).await;
                            }
                            result
                        }
                        Err(error) => {
                            drop(progress_tx);
                            Err(error)
                        }
                    };
                    let _ = progress_task.await;
                    cancels.lock().await.remove(&transfer_id);
                    match result {
                        Ok(summary) => sink.send(Event::SftpDone {
                            transfer_id,
                            error: None,
                            summary: Some(summary),
                        }),
                        Err(error) => sink.send(Event::SftpDone {
                            transfer_id,
                            error: Some(error.to_string()),
                            summary: None,
                        }),
                    }
                });
            }
            Command::SftpCancel { transfer_id } => {
                if let Some((_, token)) = sftp_cancels.lock().await.get(&transfer_id) {
                    token.cancel();
                }
            }
            Command::SftpDisconnect { host_id } => {
                let entry = sftp_sessions.lock().await.remove(&host_id);
                {
                    let cancels = sftp_cancels.lock().await;
                    for (host, token) in cancels.values() {
                        if *host == host_id {
                            token.cancel();
                        }
                    }
                }
                if let Some(entry) = entry {
                    tokio::spawn(async move {
                        let _ = tokio::join!(
                            tokio::time::timeout(SHUTDOWN_TIMEOUT, entry.connection.disconnect()),
                            tokio::time::timeout(Duration::from_millis(500), entry.sftp.close()),
                        );
                    });
                }
                sink.send(Event::SftpSession {
                    host_id,
                    connected: false,
                    error: None,
                });
            }
            Command::MonitorStart {
                host_id,
                host,
                jumps,
                tab_id,
                interval_secs,
            } => {
                let token = CancellationToken::new();
                if let Some(previous) = monitor_cancels.lock().await.insert(host_id, token.clone())
                {
                    previous.cancel();
                }
                if let Some(connection) = monitor_connections.lock().await.remove(&host_id) {
                    tokio::spawn(async move {
                        let _ =
                            tokio::time::timeout(SHUTDOWN_TIMEOUT, connection.disconnect()).await;
                    });
                }
                let shared = MonitorShared {
                    known_hosts: known_hosts.clone(),
                    connections: connections.clone(),
                    monitor_connections: monitor_connections.clone(),
                    timeout,
                };
                let sink = sink.clone();
                let cancels = monitor_cancels.clone();
                let monitor_connections_task = monitor_connections.clone();
                tokio::spawn(async move {
                    run_monitor(
                        host_id,
                        host,
                        jumps,
                        tab_id,
                        interval_secs,
                        shared,
                        token,
                        sink,
                    )
                    .await;
                    let cleanup = {
                        let guard = cancels.lock().await;
                        guard.get(&host_id).is_none_or(|token| token.is_cancelled())
                    };
                    if cleanup
                        && let Some(connection) =
                            monitor_connections_task.lock().await.remove(&host_id)
                    {
                        let _ =
                            tokio::time::timeout(SHUTDOWN_TIMEOUT, connection.disconnect()).await;
                    }
                });
            }
            Command::MonitorStop { host_id } => {
                if let Some(token) = monitor_cancels.lock().await.remove(&host_id) {
                    token.cancel();
                }
                if let Some(connection) = monitor_connections.lock().await.remove(&host_id) {
                    tokio::spawn(async move {
                        let _ =
                            tokio::time::timeout(SHUTDOWN_TIMEOUT, connection.disconnect()).await;
                    });
                }
            }
            Command::UpdateCheck { request_id } => {
                let sink = sink.clone();
                let cancels = update_cancels.clone();
                let token = CancellationToken::new();
                cancels.lock().await.insert(request_id, token.clone());
                tokio::spawn(async move {
                    let result = tokio::select! {
                        biased;
                        _ = token.cancelled() => None,
                        result = update::check_latest(env!("CARGO_PKG_VERSION")) => {
                            Some(result.map_err(|error| error.to_string()))
                        }
                    };
                    cancels.lock().await.remove(&request_id);
                    if let Some(result) = result
                        && !token.is_cancelled()
                    {
                        sink.send(Event::UpdateChecked { request_id, result });
                    }
                });
            }
            Command::UpdateDownload {
                request_id,
                release,
            } => {
                let sink = sink.clone();
                let cancels = update_cancels.clone();
                let token = CancellationToken::new();
                cancels.lock().await.insert(request_id, token.clone());
                tokio::spawn(async move {
                    let progress_sink = sink.clone();
                    let result =
                        update::download_and_verify(&release, token, |downloaded, total| {
                            progress_sink.send(Event::UpdateDownloadProgress {
                                request_id,
                                downloaded,
                                total,
                            });
                        })
                        .await;
                    cancels.lock().await.remove(&request_id);
                    let cancelled = matches!(result, Err(update::UpdateError::Cancelled));
                    sink.send(Event::UpdateDownloaded {
                        request_id,
                        result: result.map_err(|error| error.to_string()),
                        cancelled,
                    });
                });
            }
            Command::UpdateCancel { request_id } => {
                if let Some(token) = update_cancels.lock().await.get(&request_id) {
                    token.cancel();
                }
            }
            Command::Shutdown => {
                for (_, task) in connects.lock().await.drain() {
                    task.abort();
                }
                for (_, (_, token)) in sftp_cancels.lock().await.drain() {
                    token.cancel();
                }
                for (_, token) in monitor_cancels.lock().await.drain() {
                    token.cancel();
                }
                for (_, token) in update_cancels.lock().await.drain() {
                    token.cancel();
                }
                for (_, running) in tunnels.lock().await.drain() {
                    running.stop();
                }
                let mut tasks = Vec::new();
                for (_, entry) in sftp_sessions.lock().await.drain() {
                    tasks.push(tokio::spawn(async move {
                        let _ = tokio::join!(
                            tokio::time::timeout(SHUTDOWN_TIMEOUT, entry.connection.disconnect()),
                            tokio::time::timeout(Duration::from_millis(500), entry.sftp.close()),
                        );
                    }));
                }
                for (_, connection) in connections.lock().await.drain() {
                    tasks.push(tokio::spawn(async move {
                        let _ =
                            tokio::time::timeout(SHUTDOWN_TIMEOUT, connection.disconnect()).await;
                    }));
                }
                for (_, connection) in monitor_connections.lock().await.drain() {
                    tasks.push(tokio::spawn(async move {
                        let _ =
                            tokio::time::timeout(SHUTDOWN_TIMEOUT, connection.disconnect()).await;
                    }));
                }
                for task in tasks {
                    let _ = task.await;
                }
                sink.send(Event::ShutdownDone);
                break;
            }
        }
    }

    let mut tunnels = tunnels.lock().await;
    for (_, running) in tunnels.drain() {
        running.stop();
    }
}

pub fn default_data_dir() -> PathBuf {
    if let Some(path) = std::env::var_os("TERMGATE_DATA_DIR") {
        return PathBuf::from(path);
    }
    directories::ProjectDirs::from("", "", "TermGate")
        .map(|dirs| dirs.data_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from(".termgate"))
}
