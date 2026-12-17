//! Async command/event bridge between the UI and SSH/tunnel services.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{Mutex, mpsc};

use tokio_util::sync::CancellationToken;

use crate::model::{Host, Tunnel, TunnelStatus};
use crate::sftp::{self, RemoteEntry};
use crate::ssh::{self, PtyEvent, PtyHandle, SshConnection};
use crate::tunnel::{self, RunningTunnel};
use crate::update::{self, UpdateCheckOutcome, UpdateRelease};

pub type Waker = Arc<dyn Fn() + Send + Sync>;

#[derive(Debug)]
pub enum Command {
    Connect {
        tab_id: u64,
        host: Host,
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
        tunnel: Tunnel,
    },
    TunnelStop {
        id: u64,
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
    SftpProgress {
        transfer_id: u64,
        file: String,
        transferred: u64,
        total: u64,
    },
    SftpDone {
        transfer_id: u64,
        error: Option<String>,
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
    let sftp_cancels: Arc<Mutex<HashMap<u64, CancellationToken>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let update_cancels: Arc<Mutex<HashMap<u64, CancellationToken>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let timeout = Duration::from_secs(30);

    while let Some(command) = commands.recv().await {
        match command {
            Command::Connect { tab_id, host } => {
                let sink = sink.clone();
                let known_hosts = known_hosts.clone();
                let sessions = sessions.clone();
                let connects = connects.clone();
                let connections = connections.clone();
                let task = tokio::spawn(async move {
                    let connection = match ssh::connect(&host, known_hosts, timeout).await {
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
            Command::TunnelStart { host, tunnel } => {
                let id = tunnel.id;
                let local_port = tunnel.local_port;
                match tunnel::start(&host, &tunnel, known_hosts.clone(), timeout).await {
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
            Command::SftpList {
                request_id,
                host,
                path,
            } => {
                let sink = sink.clone();
                let known_hosts = known_hosts.clone();
                tokio::spawn(async move {
                    let (entries, error) =
                        match sftp::list(&host, &path, known_hosts, timeout).await {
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
                });
            }
            Command::SftpMkdir {
                request_id,
                host,
                path,
            } => {
                let sink = sink.clone();
                let known_hosts = known_hosts.clone();
                tokio::spawn(async move {
                    let result = sftp::create_dir(&host, &path, known_hosts, timeout).await;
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
                let known_hosts = known_hosts.clone();
                tokio::spawn(async move {
                    let result = sftp::remove(&host, &path, is_dir, known_hosts, timeout).await;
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
                let known_hosts = known_hosts.clone();
                tokio::spawn(async move {
                    let result = sftp::rename(&host, &old, &new, known_hosts, timeout).await;
                    sink.send(Event::SftpOpDone {
                        request_id,
                        error: result.err().map(|error| error.to_string()),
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
                let known_hosts = known_hosts.clone();
                let cancels = sftp_cancels.clone();
                let token = CancellationToken::new();
                cancels.lock().await.insert(transfer_id, token.clone());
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
                    let result = sftp::upload(
                        &host,
                        local,
                        &remote,
                        known_hosts,
                        timeout,
                        progress_tx,
                        token,
                    )
                    .await;
                    let _ = progress_task.await;
                    cancels.lock().await.remove(&transfer_id);
                    sink.send(Event::SftpDone {
                        transfer_id,
                        error: result.err().map(|error| error.to_string()),
                    });
                });
            }
            Command::SftpDownload {
                transfer_id,
                host,
                remote,
                local,
            } => {
                let sink = sink.clone();
                let known_hosts = known_hosts.clone();
                let cancels = sftp_cancels.clone();
                let token = CancellationToken::new();
                cancels.lock().await.insert(transfer_id, token.clone());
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
                    let result = sftp::download(
                        &host,
                        &remote,
                        local,
                        known_hosts,
                        timeout,
                        progress_tx,
                        token,
                    )
                    .await;
                    let _ = progress_task.await;
                    cancels.lock().await.remove(&transfer_id);
                    sink.send(Event::SftpDone {
                        transfer_id,
                        error: result.err().map(|error| error.to_string()),
                    });
                });
            }
            Command::SftpCancel { transfer_id } => {
                if let Some(token) = sftp_cancels.lock().await.get(&transfer_id) {
                    token.cancel();
                }
            }
            Command::UpdateCheck { request_id } => {
                let sink = sink.clone();
                tokio::spawn(async move {
                    let result = update::check_latest(env!("CARGO_PKG_VERSION"))
                        .await
                        .map_err(|error| error.to_string());
                    sink.send(Event::UpdateChecked { request_id, result });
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
