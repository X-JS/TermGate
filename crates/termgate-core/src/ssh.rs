//! Russh-backed SSH connection, PTY session, and authentication.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, anyhow};
use russh::client::{self, Handle};
use russh::keys::agent::client::AgentClient;
use russh::keys::known_hosts::{check_known_hosts_path, learn_known_hosts_path};
use russh::keys::{PrivateKeyWithHashAlg, PublicKeyOrCertificate, load_secret_key};
use russh::{ChannelMsg, ChannelReadHalf, ChannelWriteHalf, Disconnect, Pty};
use thiserror::Error;
use tokio::sync::mpsc;

use crate::model::{AuthKind, Host};

#[derive(Debug, Error)]
pub enum SshError {
    #[error("连接超时")]
    Timeout,
    #[error("无法解析主机名或地址: {0}")]
    Dns(String),
    #[error("连接被拒绝: {0}")]
    Refused(String),
    #[error("主机密钥已变更，连接已阻止: {0}")]
    HostKeyChanged(String),
    #[error("认证失败: {0}")]
    Auth(String),
    #[error("私钥错误: {0}")]
    Key(String),
    #[error("SSH Agent 不可用: {0}")]
    Agent(String),
    #[error("SSH 连接失败: {0}")]
    Connect(String),
    #[error("SSH 协议错误: {0}")]
    Protocol(String),
}

impl From<russh::Error> for SshError {
    fn from(error: russh::Error) -> Self {
        Self::Protocol(error.to_string())
    }
}

impl From<anyhow::Error> for SshError {
    fn from(error: anyhow::Error) -> Self {
        Self::Connect(error.to_string())
    }
}

struct ClientHandler {
    host: String,
    port: u16,
    known_hosts: PathBuf,
}

impl client::Handler for ClientHandler {
    type Error = anyhow::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let key = server_public_key.public_key();
        match check_known_hosts_path(&self.host, self.port, &key, &self.known_hosts) {
            Ok(true) => Ok(true),
            Ok(false) => {
                learn_known_hosts_path(&self.host, self.port, &key, &self.known_hosts)
                    .context("记录主机指纹失败")?;
                Ok(true)
            }
            Err(russh::keys::Error::KeyChanged { line }) => Err(anyhow!(
                "主机密钥已变更（known_hosts 第 {line} 行），已阻止连接；请确认后手动删除旧记录"
            )),
            Err(error) => Err(error.into()),
        }
    }
}

pub struct SshConnection {
    handle: Arc<Handle<ClientHandler>>,
    pub host: String,
    pub port: u16,
}

impl SshConnection {
    pub async fn open_pty(&self, cols: u16, rows: u16) -> Result<PtySession, SshError> {
        let channel = self
            .handle
            .channel_open_session()
            .await
            .map_err(SshError::from)?;
        channel
            .request_pty(
                true,
                "xterm-256color",
                cols.max(1) as u32,
                rows.max(1) as u32,
                0,
                0,
                &[(Pty::TTY_OP_ISPEED, 38400), (Pty::TTY_OP_OSPEED, 38400)],
            )
            .await
            .map_err(SshError::from)?;
        channel.request_shell(true).await.map_err(SshError::from)?;
        Ok(PtySession::start(channel))
    }

    pub async fn open_sftp(&self) -> Result<russh_sftp::client::SftpSession, SshError> {
        let channel = self
            .handle
            .channel_open_session()
            .await
            .map_err(SshError::from)?;
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(SshError::from)?;
        russh_sftp::client::SftpSession::new(channel.into_stream())
            .await
            .map_err(|error| SshError::Protocol(error.to_string()))
    }

    pub async fn open_direct_tcpip(
        &self,
        remote_host: &str,
        remote_port: u16,
    ) -> Result<russh::Channel<russh::client::Msg>, SshError> {
        self.handle
            .channel_open_direct_tcpip(remote_host, remote_port as u32, "127.0.0.1", 0)
            .await
            .map_err(SshError::from)
    }

    pub async fn disconnect(&self) {
        let _ = self
            .handle
            .disconnect(Disconnect::ByApplication, "", "zh-CN")
            .await;
    }
}

#[derive(Debug)]
enum PtyCommand {
    Data(Vec<u8>),
    Resize(u16, u16),
    Close,
}

#[derive(Debug)]
pub enum PtyEvent {
    Data(Vec<u8>),
    Closed(Option<String>),
}

pub struct PtySession {
    commands: mpsc::UnboundedSender<PtyCommand>,
    events: mpsc::UnboundedReceiver<PtyEvent>,
}

#[derive(Clone)]
pub struct PtyHandle {
    commands: mpsc::UnboundedSender<PtyCommand>,
}

impl PtyHandle {
    pub fn send(&self, bytes: Vec<u8>) {
        let _ = self.commands.send(PtyCommand::Data(bytes));
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        let _ = self.commands.send(PtyCommand::Resize(cols, rows));
    }

    pub fn close(&self) {
        let _ = self.commands.send(PtyCommand::Close);
    }
}

impl PtySession {
    fn start(channel: russh::Channel<russh::client::Msg>) -> Self {
        let (read_half, write_half) = channel.split();
        let (command_tx, mut command_rx) = mpsc::unbounded_channel();
        let (event_tx, event_rx) = mpsc::unbounded_channel();

        tokio::spawn(async move {
            let result = pty_loop(read_half, write_half, &mut command_rx, &event_tx).await;
            let _ = event_tx.send(PtyEvent::Closed(
                result.err().map(|error| error.to_string()),
            ));
        });

        Self {
            commands: command_tx,
            events: event_rx,
        }
    }

    pub fn handle(&self) -> PtyHandle {
        PtyHandle {
            commands: self.commands.clone(),
        }
    }

    pub fn send(&self, bytes: Vec<u8>) {
        let _ = self.commands.send(PtyCommand::Data(bytes));
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        let _ = self.commands.send(PtyCommand::Resize(cols, rows));
    }

    pub fn close(&self) {
        let _ = self.commands.send(PtyCommand::Close);
    }

    pub async fn next_event(&mut self) -> Option<PtyEvent> {
        self.events.recv().await
    }
}

async fn pty_loop(
    mut read_half: ChannelReadHalf,
    write_half: ChannelWriteHalf<russh::client::Msg>,
    commands: &mut mpsc::UnboundedReceiver<PtyCommand>,
    events: &mpsc::UnboundedSender<PtyEvent>,
) -> anyhow::Result<()> {
    loop {
        tokio::select! {
            command = commands.recv() => {
                match command {
                    Some(PtyCommand::Data(bytes)) => write_half.data_bytes(bytes).await?,
                    Some(PtyCommand::Resize(cols, rows)) => {
                        write_half.window_change(cols as u32, rows as u32, 0, 0).await?;
                    }
                    Some(PtyCommand::Close) | None => {
                        let _ = write_half.eof().await;
                        let _ = write_half.close().await;
                        break;
                    }
                }
            }
            message = read_half.wait() => {
                match message {
                    Some(ChannelMsg::Data { data }) => {
                        let _ = events.send(PtyEvent::Data(data.to_vec()));
                    }
                    Some(ChannelMsg::ExtendedData { data, .. }) => {
                        let _ = events.send(PtyEvent::Data(data.to_vec()));
                    }
                    Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) => break,
                    None => return Err(anyhow::anyhow!("SSH session ended unexpectedly")),
                    _ => {}
                }
            }
        }
    }
    Ok(())
}

pub async fn connect(
    host: &Host,
    known_hosts: PathBuf,
    timeout: Duration,
) -> Result<SshConnection, SshError> {
    if let Some(parent) = known_hosts.parent() {
        let _ = std::fs::create_dir_all(parent);
    }

    let config = Arc::new(client::Config {
        inactivity_timeout: None,
        keepalive_interval: Some(Duration::from_secs(15)),
        keepalive_max: 3,
        ..Default::default()
    });
    let handler = ClientHandler {
        host: host.host.clone(),
        port: host.port,
        known_hosts,
    };

    let target = format!("{}:{}", host.host, host.port);
    let connect = client::connect(config, (host.host.as_str(), host.port), handler);
    let mut session = match tokio::time::timeout(timeout, connect).await {
        Err(_) => return Err(SshError::Timeout),
        Ok(Err(error)) => return Err(map_connect_error(&target, &error)),
        Ok(Ok(session)) => session,
    };

    authenticate(&mut session, host).await?;

    Ok(SshConnection {
        handle: Arc::new(session),
        host: host.host.clone(),
        port: host.port,
    })
}

fn map_connect_error(target: &str, error: &anyhow::Error) -> SshError {
    let text = error.to_string();
    let lower = text.to_lowercase();
    if lower.contains("refused") || lower.contains("actively refused") {
        SshError::Refused(target.into())
    } else if lower.contains("dns")
        || lower.contains("resolve")
        || lower.contains("name or service")
    {
        SshError::Dns(target.into())
    } else if lower.contains("timed out") || lower.contains("timeout") {
        SshError::Timeout
    } else if lower.contains("host key") || lower.contains("key changed") {
        SshError::HostKeyChanged(text)
    } else {
        SshError::Connect(text)
    }
}

async fn authenticate(session: &mut Handle<ClientHandler>, host: &Host) -> Result<(), SshError> {
    match host.auth {
        AuthKind::Password => {
            let password = host
                .password
                .as_deref()
                .ok_or_else(|| SshError::Auth("需要输入密码".into()))?;
            let result = session
                .authenticate_password(&host.username, password)
                .await
                .map_err(SshError::from)?;
            if result.success() {
                return Ok(());
            }
            authenticate_keyboard_interactive(session, &host.username, Some(password)).await
        }
        AuthKind::Key => {
            let key_path = host
                .key_path
                .as_deref()
                .ok_or_else(|| SshError::Key("未配置私钥路径".into()))?;
            let path = expand_tilde(key_path);
            let key = load_secret_key(&path, host.passphrase.as_deref())
                .map_err(|error| SshError::Key(error.to_string()))?;
            let hash = session
                .best_supported_rsa_hash()
                .await
                .map_err(SshError::from)?
                .flatten();
            let result = session
                .authenticate_publickey(
                    &host.username,
                    PrivateKeyWithHashAlg::new(Arc::new(key), hash),
                )
                .await
                .map_err(SshError::from)?;
            if result.success() {
                Ok(())
            } else {
                Err(SshError::Auth("私钥认证被服务器拒绝".into()))
            }
        }
        AuthKind::Agent => authenticate_agent(session, host).await,
    }
}

async fn authenticate_keyboard_interactive(
    session: &mut Handle<ClientHandler>,
    user: &str,
    password: Option<&str>,
) -> Result<(), SshError> {
    use russh::client::KeyboardInteractiveAuthResponse;

    let mut response = session
        .authenticate_keyboard_interactive_start(user, None)
        .await
        .map_err(SshError::from)?;
    loop {
        match response {
            KeyboardInteractiveAuthResponse::Success => return Ok(()),
            KeyboardInteractiveAuthResponse::Failure { .. } => {
                return Err(SshError::Auth("交互式认证被拒绝".into()));
            }
            KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => {
                let Some(password) = password else {
                    return Err(SshError::Auth(
                        "服务器要求交互式认证，需要密码或验证码".into(),
                    ));
                };
                if prompts.len() != 1 {
                    return Err(SshError::Auth(format!(
                        "服务器要求 {} 个交互输入，当前版本只支持单密码提示",
                        prompts.len()
                    )));
                }
                response = session
                    .authenticate_keyboard_interactive_respond(vec![password.to_owned()])
                    .await
                    .map_err(SshError::from)?;
            }
        }
    }
}

async fn authenticate_agent(
    session: &mut Handle<ClientHandler>,
    host: &Host,
) -> Result<(), SshError> {
    let configured = host.agent_path.as_deref();

    #[cfg(unix)]
    {
        let mut agent = match configured {
            Some(path) if !path.trim().is_empty() => AgentClient::connect_uds(path)
                .await
                .map_err(|error| SshError::Agent(error.to_string()))?,
            _ => AgentClient::connect_env()
                .await
                .map_err(|error| SshError::Agent(error.to_string()))?,
        };
        return try_agent_keys(session, host, &mut agent).await;
    }

    #[cfg(windows)]
    {
        use tokio::net::windows::named_pipe::ClientOptions;

        let pipe_name = configured
            .filter(|path| !path.trim().is_empty())
            .unwrap_or(r"\\.\pipe\openssh-ssh-agent");
        let stream = ClientOptions::new()
            .open(pipe_name)
            .map_err(|error| SshError::Agent(format!("{pipe_name}: {error}")))?;
        let mut agent = AgentClient::connect(stream);
        return try_agent_keys(session, host, &mut agent).await;
    }

    #[allow(unreachable_code)]
    Err(SshError::Agent("当前平台没有可用的 SSH Agent".into()))
}

async fn try_agent_keys<S>(
    session: &mut Handle<ClientHandler>,
    host: &Host,
    agent: &mut AgentClient<S>,
) -> Result<(), SshError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send,
{
    let identities = agent
        .request_identities()
        .await
        .map_err(|error| SshError::Agent(error.to_string()))?;
    if identities.is_empty() {
        return Err(SshError::Agent("Agent 中没有可用身份".into()));
    }
    let mut last_error = None;
    for identity in identities {
        let key = identity.public_key().into_owned();
        let hash = session
            .best_supported_rsa_hash()
            .await
            .map_err(SshError::from)?
            .flatten();
        match session
            .authenticate_publickey_with(&host.username, key, hash, agent)
            .await
        {
            Ok(result) if result.success() => return Ok(()),
            Ok(_) => last_error = Some("Agent 身份被拒绝".to_owned()),
            Err(error) => last_error = Some(error.to_string()),
        }
    }
    Err(SshError::Agent(
        last_error.unwrap_or_else(|| "Agent 认证失败".into()),
    ))
}

fn expand_tilde(path: &str) -> PathBuf {
    let path = path.trim();
    if let Some(rest) = path.strip_prefix("~/")
        && let Some(home) = directories::BaseDirs::new()
    {
        return home.home_dir().join(rest);
    }
    PathBuf::from(path)
}
