use termgate_core::model::{AuthKind, HostStatus, TunnelStatus};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Language {
    #[default]
    English,
    Chinese,
}

impl Language {
    pub const ALL: [Self; 2] = [Self::English, Self::Chinese];

    pub fn code(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::Chinese => "zh",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "en" => Some(Self::English),
            "zh" => Some(Self::Chinese),
            _ => None,
        }
    }

    pub fn native_name(self) -> &'static str {
        match self {
            Self::English => "English",
            Self::Chinese => "中文",
        }
    }

    pub fn is_zh(self) -> bool {
        self == Self::Chinese
    }

    /// Pick the Chinese or English variant of a static string.
    pub fn text(self, zh: &'static str, en: &'static str) -> &'static str {
        if self.is_zh() { zh } else { en }
    }
}

pub const UNGROUPED: &str = "未分组";

pub fn group_label(lang: Language, group: &str) -> &str {
    if group == UNGROUPED {
        lang.text(UNGROUPED, "Ungrouped")
    } else {
        group
    }
}

pub fn auth_label(lang: Language, auth: AuthKind) -> &'static str {
    match auth {
        AuthKind::Password => lang.text("密码", "Password"),
        AuthKind::Key => lang.text("私钥", "Private key"),
        AuthKind::Agent => "SSH Agent",
    }
}

pub fn host_status_label(lang: Language, status: HostStatus) -> &'static str {
    match status {
        HostStatus::Connected => lang.text("已连接", "Connected"),
        HostStatus::Connecting => lang.text("连接中", "Connecting"),
        HostStatus::Disconnected => lang.text("未连接", "Disconnected"),
        HostStatus::Error => lang.text("错误", "Error"),
    }
}

/// Localize the most common backend error prefixes. Core errors are written in
/// Chinese today, so English mode needs a small translation layer.
pub fn backend_error(lang: Language, message: &str) -> String {
    if lang.is_zh() {
        return message.to_owned();
    }
    if let Some(rest) = message.strip_prefix("本地端口 ") {
        return format!(
            "Local port {}",
            rest.replace("已被占用", "is already in use")
        );
    }
    if let Some(rest) = message.strip_prefix("跳板链路存在循环: ") {
        return format!("ProxyJump chain contains a loop: {rest}");
    }
    if let Some(rest) = message.strip_prefix("跳板 ") {
        if let Some(hop) = rest.strip_suffix(" 连接超时") {
            return format!("Jump host {hop} timed out");
        }
        if let Some((hop, detail)) = rest.split_once(" 失败: ") {
            return format!("Jump host {hop} failed: {detail}");
        }
        return format!("Jump host {rest}");
    }
    for (zh, en) in [
        ("SFTP 会话已断开", "SFTP session disconnected"),
        ("SFTP 未连接", "SFTP is not connected"),
        ("未连接", "Not connected"),
        ("连接已断开", "Connection closed"),
        (
            "主机密钥已变更，连接已阻止: ",
            "Host key changed; connection blocked: ",
        ),
        ("无法解析主机名或地址: ", "Cannot resolve host or address: "),
        (
            "当前平台没有可用的 SSH Agent",
            "No SSH Agent available on this platform",
        ),
        ("Agent 中没有可用密钥", "No keys available in the SSH Agent"),
        ("Agent 签名被拒绝", "SSH Agent signature rejected"),
        ("Agent 认证失败", "SSH Agent authentication failed"),
        ("认证被拒绝", "Authentication rejected"),
        ("连接被拒绝: ", "Connection refused: "),
        ("认证失败: ", "Authentication failed: "),
        ("私钥口令错误: ", "Key passphrase error: "),
        ("私钥加载失败: ", "Failed to load private key: "),
        ("私钥错误: ", "Private key error: "),
        ("SSH Agent 不可用: ", "SSH Agent unavailable: "),
        ("SSH Agent 错误: ", "SSH Agent error: "),
        ("SSH 连接失败: ", "SSH connection failed: "),
        ("SSH 协议错误: ", "SSH protocol error: "),
        ("SFTP 错误: ", "SFTP error: "),
        ("读取文件错误: ", "File read error: "),
        ("文件不是文本，无法预览", "File is not text and cannot be previewed"),
        ("远程路径必须是绝对路径", "Remote path must be absolute"),
        ("操作已取消", "Operation cancelled"),
        ("本地端口无效", "Invalid local port"),
        ("连接超时", "Connection timed out"),
        ("更新操作已取消", "Update cancelled"),
        ("更新请求失败: ", "Update request failed: "),
        ("解析更新信息失败: ", "Failed to parse update info: "),
        ("无法解析版本号: ", "Invalid version: "),
        (
            "当前平台没有可用的安装包",
            "No installer package for this platform",
        ),
        (
            "校验文件缺失或不包含 ",
            "Checksum file missing or has no entry for ",
        ),
        ("SHA-256 校验失败", "SHA-256 checksum verification failed"),
        ("更新地址必须使用 HTTPS", "Update URL must use HTTPS"),
        ("文件操作失败: ", "File operation failed: "),
        ("远端命令执行失败: ", "Remote command failed: "),
        (
            "远端系统不支持资源监控",
            "Remote host does not support resource monitoring (Linux only)",
        ),
        (
            "无法解析远端监控输出",
            "Failed to parse remote monitor output",
        ),
    ] {
        if let Some(rest) = message.strip_prefix(zh) {
            return format!("{en}{rest}");
        }
    }
    message.to_owned()
}

pub fn tunnel_status_label(lang: Language, status: TunnelStatus) -> &'static str {
    match status {
        TunnelStatus::Forwarding => lang.text("转发中", "Forwarding"),
        TunnelStatus::Stopped => lang.text("已停止", "Stopped"),
        TunnelStatus::Disconnected => lang.text("已断开", "Disconnected"),
        TunnelStatus::Failed => lang.text("失败", "Failed"),
    }
}
