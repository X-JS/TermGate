//! Pure host/session data shared by the core and the UI.

use std::fmt;

use serde::{Deserialize, Serialize};

pub type HostId = u64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuthKind {
    #[default]
    Password,
    Key,
    Agent,
}

impl AuthKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Password => "密码",
            Self::Key => "私钥",
            Self::Agent => "SSH Agent",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::Key => "key",
            Self::Agent => "agent",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "password" => Some(Self::Password),
            "key" => Some(Self::Key),
            "agent" => Some(Self::Agent),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HostStatus {
    Connected,
    Connecting,
    #[default]
    Disconnected,
    Error,
}

impl HostStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Connected => "已连接",
            Self::Connecting => "连接中",
            Self::Disconnected => "未连接",
            Self::Error => "错误",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Host {
    pub id: HostId,
    pub alias: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth: AuthKind,
    #[serde(default)]
    pub key_path: Option<String>,
    #[serde(default)]
    pub agent_path: Option<String>,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub proxy_jump: Vec<String>,
    /// Session-only password; never serialized.
    #[serde(skip)]
    pub password: Option<String>,
    /// Session-only key passphrase; never serialized.
    #[serde(skip)]
    pub passphrase: Option<String>,
    #[serde(skip)]
    pub status: HostStatus,
}

impl Default for Host {
    fn default() -> Self {
        Self {
            id: 0,
            alias: String::new(),
            host: String::new(),
            port: 22,
            username: String::new(),
            auth: AuthKind::Password,
            key_path: None,
            agent_path: None,
            group: "未分组".into(),
            tags: Vec::new(),
            description: String::new(),
            proxy_jump: Vec::new(),
            password: None,
            passphrase: None,
            status: HostStatus::Disconnected,
        }
    }
}

impl Host {
    pub fn endpoint(&self) -> String {
        format!("{}@{}:{}", self.username, self.host, self.port)
    }
}

#[derive(Clone, Debug, Default)]
pub struct SessionTab {
    pub id: u64,
    pub host_id: HostId,
    pub title: String,
    pub status: HostStatus,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TunnelStatus {
    Forwarding,
    #[default]
    Stopped,
    Disconnected,
    Failed,
}

impl TunnelStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Forwarding => "转发中",
            Self::Stopped => "已停止",
            Self::Disconnected => "已断开",
            Self::Failed => "失败",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Tunnel {
    pub id: u64,
    pub host_id: HostId,
    #[serde(default)]
    pub name: String,
    pub local_port: u16,
    pub remote_host: String,
    pub remote_port: u16,
    #[serde(skip)]
    pub status: TunnelStatus,
}

impl fmt::Display for Tunnel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "127.0.0.1:{} → {}:{}",
            self.local_port, self.remote_host, self.remote_port
        )
    }
}
