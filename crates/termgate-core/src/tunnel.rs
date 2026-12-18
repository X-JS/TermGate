//! Local port-forwarding tunnels over an SSH connection.

use std::sync::Arc;
use std::time::Duration;

use thiserror::Error;
use tokio::net::TcpListener;
use tokio::sync::Notify;

use crate::model::{Host, Tunnel};
use crate::ssh::{self, SshError};

#[derive(Debug, Error)]
pub enum TunnelError {
    #[error("本地端口无效")]
    InvalidPort,
    #[error("本地端口 {0} 已被占用")]
    PortInUse(u16),
    #[error("隧道启动失败: {0}")]
    Start(String),
}

impl From<SshError> for TunnelError {
    fn from(error: SshError) -> Self {
        Self::Start(error.to_string())
    }
}

pub struct RunningTunnel {
    pub local_port: u16,
    stop: Arc<Notify>,
    task: tokio::task::JoinHandle<()>,
}

impl RunningTunnel {
    pub fn stop(self) {
        self.stop.notify_waiters();
        self.task.abort();
    }
}

pub async fn start(
    host: &Host,
    jumps: &[Host],
    tunnel: &Tunnel,
    known_hosts: std::path::PathBuf,
    connect_timeout: Duration,
) -> Result<RunningTunnel, TunnelError> {
    if tunnel.local_port == 0 || tunnel.remote_port == 0 {
        return Err(TunnelError::InvalidPort);
    }

    let connection = Arc::new(
        ssh::connect(host, jumps, known_hosts, connect_timeout)
            .await
            .map_err(TunnelError::from)?,
    );
    let listener = TcpListener::bind(("127.0.0.1", tunnel.local_port))
        .await
        .map_err(|_| TunnelError::PortInUse(tunnel.local_port))?;
    let local_port = listener
        .local_addr()
        .map_err(|error| TunnelError::Start(error.to_string()))?
        .port();

    let stop = Arc::new(Notify::new());
    let stop_signal = stop.clone();
    let remote_host = tunnel.remote_host.clone();
    let remote_port = tunnel.remote_port;
    let task = tokio::spawn(async move {
        loop {
            let socket = tokio::select! {
                _ = stop_signal.notified() => break,
                accepted = listener.accept() => match accepted {
                    Ok((socket, _)) => socket,
                    Err(_) => break,
                },
            };
            let connection = connection.clone();
            let remote_host = remote_host.clone();
            tokio::spawn(async move {
                match connection
                    .open_direct_tcpip(&remote_host, remote_port)
                    .await
                {
                    Ok(channel) => {
                        let mut stream = channel.into_stream();
                        let mut socket = socket;
                        let _ = tokio::io::copy_bidirectional(&mut socket, &mut stream).await;
                    }
                    Err(_) => drop(socket),
                }
            });
        }
    });

    Ok(RunningTunnel {
        local_port,
        stop,
        task,
    })
}
