use termgate_core::model::{AuthKind, Host, HostId, HostStatus, SessionTab, Tunnel, TunnelStatus};

use crate::i18n::Language;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

#[derive(Clone, Debug)]
pub struct LogEntry {
    pub time: String,
    pub level: LogLevel,
    pub host_id: Option<HostId>,
    pub host_alias: Option<String>,
    pub message: String,
}

pub fn hosts(lang: Language) -> Vec<Host> {
    let mut hosts = vec![
        host(
            1,
            "web-01",
            "10.0.12.21",
            22,
            "deploy",
            AuthKind::Key,
            lang.text("生产环境", "Production"),
            vec!["nginx", "web"],
            lang.text("主站前端节点", "Primary web node"),
            vec!["bastion"],
            HostStatus::Disconnected,
        ),
        host(
            2,
            "db-01",
            "10.0.12.31",
            22,
            "ops",
            AuthKind::Password,
            lang.text("生产环境", "Production"),
            vec!["mysql", "primary"],
            lang.text("主数据库", "Primary database"),
            vec!["bastion"],
            HostStatus::Disconnected,
        ),
        host(
            3,
            "cache-01",
            "10.0.12.32",
            22,
            "ops",
            AuthKind::Key,
            lang.text("生产环境", "Production"),
            vec!["redis"],
            lang.text("缓存节点", "Cache node"),
            vec!["bastion"],
            HostStatus::Disconnected,
        ),
        host(
            4,
            "bastion",
            "192.168.1.10",
            22,
            "ops",
            AuthKind::Agent,
            lang.text("基础设施", "Infrastructure"),
            vec!["jump"],
            lang.text("跳板机", "Bastion host"),
            vec![],
            HostStatus::Disconnected,
        ),
        host(
            5,
            "dev-box",
            "10.0.0.8",
            2222,
            "ming",
            AuthKind::Key,
            lang.text("开发环境", "Development"),
            vec!["dev", "docker"],
            lang.text("本地开发机", "Local development box"),
            vec![],
            HostStatus::Disconnected,
        ),
    ];
    if let Ok(port) = std::env::var("TERMGATE_DEMO_SSH")
        && let Ok(port) = port.parse::<u16>()
    {
        let mut demo = host(
            99,
            "local-sshd",
            "127.0.0.1",
            port,
            "tester",
            AuthKind::Password,
            lang.text("测试", "Test"),
            vec!["local"],
            lang.text("本地测试 SSH 服务", "Local test SSH server"),
            vec![],
            HostStatus::Disconnected,
        );
        demo.password = Some("pw".into());
        hosts.push(demo);
    }
    hosts
}

#[allow(clippy::too_many_arguments)]
fn host(
    id: u64,
    alias: &str,
    address: &str,
    port: u16,
    username: &str,
    auth: AuthKind,
    group: &str,
    tags: Vec<&str>,
    description: &str,
    proxy_jump: Vec<&str>,
    status: HostStatus,
) -> Host {
    Host {
        id,
        alias: alias.into(),
        host: address.into(),
        port,
        username: username.into(),
        auth,
        key_path: (auth == AuthKind::Key).then(|| "~/.ssh/id_ed25519".into()),
        group: group.into(),
        tags: tags.into_iter().map(str::to_owned).collect(),
        description: description.into(),
        proxy_jump: proxy_jump.into_iter().map(str::to_owned).collect(),
        status,
        ..Host::default()
    }
}

pub fn tabs() -> Vec<SessionTab> {
    vec![
        SessionTab {
            id: 1,
            host_id: 1,
            title: "web-01".into(),
            status: HostStatus::Disconnected,
        },
        SessionTab {
            id: 2,
            host_id: 2,
            title: "db-01".into(),
            status: HostStatus::Disconnected,
        },
    ]
}

pub fn tunnels() -> Vec<Tunnel> {
    vec![
        Tunnel {
            id: 1,
            host_id: 2,
            name: "MySQL".into(),
            local_port: 13306,
            remote_host: "127.0.0.1".into(),
            remote_port: 3306,
            status: TunnelStatus::Stopped,
        },
        Tunnel {
            id: 2,
            host_id: 3,
            name: "Redis".into(),
            local_port: 16379,
            remote_host: "127.0.0.1".into(),
            remote_port: 6379,
            status: TunnelStatus::Stopped,
        },
        Tunnel {
            id: 3,
            host_id: 1,
            name: "Web".into(),
            local_port: 18080,
            remote_host: "127.0.0.1".into(),
            remote_port: 8080,
            status: TunnelStatus::Stopped,
        },
    ]
}

pub fn demo_terminal(host: &Host) -> String {
    if host.alias == "db-01" {
        format!(
            "$ ssh {0}@{1} -p {2}\r\nWelcome to Ubuntu 24.04.1 LTS\r\n\r\n$ mysql -u root -p\r\nEnter password: ********\r\nmysql> show databases;\r\n+--------------------+\r\n| Database           |\r\n+--------------------+\r\n| information_schema |\r\n| mysql              |\r\n| app_production     |\r\n+--------------------+\r\n\r\nmysql> ",
            host.username, host.host, host.port
        )
    } else {
        format!(
            "$ ssh {0}@{1} -p {2}\r\nWelcome to Ubuntu 24.04.1 LTS (GNU/Linux 6.8.0-45-generic x86_64)\r\nLast login: Mon Dec 14 09:12:03 2026 from 192.168.1.20\r\n\r\n$ ls -la\r\ntotal 28\r\ndrwxr-xr-x  4 deploy deploy 4096 Dec 14 09:10 .\r\ndrwxr-xr-x 12 root   root   4096 Dec 10 17:02 ..\r\ndrwxr-xr-x  6 deploy deploy 4096 Dec 14 09:10 app\r\ndrwxr-xr-x  2 deploy deploy 4096 Dec 14 09:08 logs\r\n-rw-r--r--  1 deploy deploy 2841 Dec 13 18:22 nginx.conf\r\n\r\n$ systemctl status nginx --no-pager\r\n● nginx.service - A high performance web server\r\n     Loaded: loaded (/lib/systemd/system/nginx.service; enabled)\r\n     Active: active (running) since Mon 2026-12-14 09:12:04 CST\r\n\r\n$ ",
            host.username, host.host, host.port
        )
    }
}
