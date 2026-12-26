use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use termgate_core::model::{Host, HostId, HostStatus, SessionTab, Tunnel, TunnelStatus};
use termgate_core::monitor::MonitorSample;
use termgate_core::secret::SecretVault;
use termgate_core::sftp::RemoteEntry;
use termgate_core::store::Store;
use termgate_core::update::UpdateRelease;

use crate::i18n::{Language, UNGROUPED};
use crate::mock::{self, LogEntry, LogLevel};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RightTab {
    Sftp,
    Tunnels,
    Logs,
    #[default]
    Info,
}

impl RightTab {
    pub const ALL: [Self; 4] = [Self::Info, Self::Logs, Self::Tunnels, Self::Sftp];

    pub fn label(self, lang: Language) -> &'static str {
        match self {
            Self::Sftp => "SFTP",
            Self::Tunnels => lang.text("隧道", "Tunnels"),
            Self::Logs => lang.text("日志", "Logs"),
            Self::Info => lang.text("信息", "Info"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct UiSettings {
    pub language: Language,
    pub theme: crate::theme::Theme,
    /// Global UI font size. theme::scaled derives all interface sizes from it.
    pub font_size: f32,
    /// SSH terminal cell font size, independent from the UI font size.
    pub terminal_font_size: f32,
    pub scrollback: usize,
    pub connect_timeout: u32,
    pub keepalive: u32,
    /// Resource monitor sampling interval in seconds.
    pub monitor_interval: u32,
    pub auto_reconnect: bool,
    pub download_dir: String,
    pub osc52: bool,
    pub check_updates: bool,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            language: Language::default(),
            theme: crate::theme::Theme::default(),
            font_size: 13.0,
            terminal_font_size: 13.0,
            scrollback: 10_000,
            connect_timeout: 30,
            keepalive: 15,
            monitor_interval: termgate_core::monitor::DEFAULT_INTERVAL_SECS,
            auto_reconnect: false,
            download_dir: default_download_dir(),
            osc52: false,
            check_updates: true,
        }
    }
}

#[derive(Clone, Debug)]
pub struct TunnelDraft {
    pub name: String,
    pub local_port: String,
    pub remote_host: String,
    pub remote_port: String,
}

impl Default for TunnelDraft {
    fn default() -> Self {
        Self {
            name: String::new(),
            local_port: String::new(),
            remote_host: String::new(),
            remote_port: String::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferKind {
    Upload,
    Download,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferStatus {
    Running,
    Done,
    Failed,
}

#[derive(Clone, Debug)]
pub struct SftpTransfer {
    pub id: u64,
    pub host_id: HostId,
    pub kind: TransferKind,
    pub file: String,
    pub local_path: PathBuf,
    pub transferred: u64,
    pub total: u64,
    pub status: TransferStatus,
    pub error: Option<String>,
}

impl SftpTransfer {
    /// Root display name chosen by the user (local file/folder name).
    pub fn display_name(&self) -> String {
        if let Some(name) = self.local_path.file_name() {
            return name.to_string_lossy().into_owned();
        }
        let trimmed = self.file.trim_end_matches(['/', '\\']);
        if trimmed.is_empty() {
            self.file.clone()
        } else {
            trimmed
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or(trimmed)
                .to_owned()
        }
    }
}

pub const SFTP_CACHE_TTL: f64 = 60.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SftpDirState {
    Loading,
    Ready,
    Error(String),
}

#[derive(Clone, Debug)]
pub struct SftpDirCache {
    pub entries: Vec<RemoteEntry>,
    pub loaded_at: f64,
    pub state: SftpDirState,
}

impl SftpDirCache {
    pub fn is_fresh(&self, now: f64) -> bool {
        self.state == SftpDirState::Ready && now - self.loaded_at < SFTP_CACHE_TTL
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SftpConnectionState {
    #[default]
    Disconnected,
    Connecting,
    Connected,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SftpDialog {
    NewFolder { name: String },
    Rename { path: String, name: String },
    Delete { path: String, is_dir: bool },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SftpPreviewState {
    Loading,
    Ready {
        content: String,
        truncated: bool,
        size: u64,
    },
    Error(String),
}

#[derive(Clone, Debug)]
pub struct SftpPreview {
    pub host_id: HostId,
    pub path: String,
    pub name: String,
    pub request_id: u64,
    pub state: SftpPreviewState,
}

#[derive(Clone, Debug)]
pub struct SftpHostState {
    pub connection: SftpConnectionState,
    pub path: String,
    /// Editable text currently shown in the address bar; synced to `path`
    /// after navigation.
    pub path_input: String,
    pub entries: Vec<RemoteEntry>,
    pub selected: Option<String>,
    pub loading: bool,
    pub error: Option<String>,
    pub dialog: Option<SftpDialog>,
    pub back: Vec<String>,
    pub forward: Vec<String>,
}

impl Default for SftpHostState {
    fn default() -> Self {
        Self {
            connection: SftpConnectionState::Disconnected,
            path: "/".into(),
            path_input: "/".into(),
            entries: Vec::new(),
            selected: None,
            loading: false,
            error: None,
            dialog: None,
            back: Vec::new(),
            forward: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SftpRequestKind {
    Current,
    Expand,
}

#[derive(Clone, Debug)]
pub struct SftpRequestRoute {
    pub host_id: HostId,
    pub path: String,
    pub kind: SftpRequestKind,
}

#[derive(Clone, Debug)]
pub struct SftpOpTarget {
    pub host_id: HostId,
    pub path: String,
    pub new_path: Option<String>,
}

#[derive(Clone, Debug)]
pub struct RetiredTunnel {
    pub host_id: HostId,
    pub host_alias: String,
    pub tunnel: Tunnel,
}

pub struct TerminalBuffer {
    pub parser: vt100::Parser,
    pub cols: u16,
    pub rows: u16,
    pub last_sent: (u16, u16),
    scroll_accum: f32,
}

impl TerminalBuffer {
    pub fn new(cols: u16, rows: u16) -> Self {
        Self::with_scrollback(cols, rows, 10_000)
    }

    pub fn with_scrollback(cols: u16, rows: u16, scrollback: usize) -> Self {
        Self {
            parser: vt100::Parser::new(
                std::num::NonZeroU16::new(rows.max(1)).expect("rows"),
                std::num::NonZeroU16::new(cols.max(1)).expect("cols"),
                scrollback.max(1),
            ),
            cols,
            rows,
            last_sent: (cols, rows),
            scroll_accum: 0.0,
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.process(bytes);
    }

    pub fn scroll_by_rows(&mut self, rows: isize) {
        if rows == 0 {
            return;
        }
        let screen = self.parser.screen_mut();
        let current = screen.scrollback();
        let max = screen.scrollback_len();
        let next = if rows > 0 {
            current.saturating_add(rows as usize).min(max)
        } else {
            current.saturating_sub(rows.unsigned_abs())
        };
        screen.set_scrollback(next);
        if next != current {
            self.scroll_accum = 0.0;
        }
    }

    pub fn scroll_by_pixels(&mut self, delta_y: f32, row_height: f32) {
        if delta_y == 0.0 || row_height <= 0.0 {
            return;
        }
        self.scroll_accum += delta_y;
        let rows = (self.scroll_accum / row_height).trunc() as isize;
        if rows != 0 {
            self.scroll_accum -= rows as f32 * row_height;
            self.scroll_by_rows(rows);
        }
    }

    pub fn scroll_to_top(&mut self) {
        let max = self.parser.screen().scrollback_len();
        self.parser.screen_mut().set_scrollback(max);
        self.scroll_accum = 0.0;
    }

    pub fn scroll_to_bottom(&mut self) {
        self.parser.screen_mut().set_scrollback(0);
        self.scroll_accum = 0.0;
    }

    pub fn scrollback(&self) -> usize {
        self.parser.screen().scrollback()
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        if (cols, rows) != (self.cols, self.rows) {
            self.cols = cols;
            self.rows = rows;
            self.parser.set_size(
                std::num::NonZeroU16::new(rows.max(1)).expect("rows"),
                std::num::NonZeroU16::new(cols.max(1)).expect("cols"),
            );
        }
    }
}

pub struct AppState {
    pub persist: bool,
    pub hosts: Vec<Host>,
    pub groups: Vec<String>,
    pub tabs: Vec<SessionTab>,
    pub active_tab: Option<u64>,
    pub selected_host: Option<HostId>,
    pub next_tab_id: u64,
    pub search: String,
    pub left_open: bool,
    pub right_tab: RightTab,
    pub right_open: bool,
    pub logs_open: bool,
    pub settings: UiSettings,
    pub tunnels: Vec<Tunnel>,
    pub retired_tunnels: HashMap<u64, RetiredTunnel>,
    pub tunnel_draft: TunnelDraft,
    pub tunnel_dialog: Option<HostId>,
    pub tunnel_edit: Option<u64>,
    pub terminals: HashMap<u64, TerminalBuffer>,
    pub sftp_hosts: HashMap<HostId, SftpHostState>,
    pub sftp_request_seq: u64,
    pub sftp_last_request: u64,
    pub sftp_requests: HashMap<u64, SftpRequestRoute>,
    pub sftp_cache: HashMap<(HostId, String), SftpDirCache>,
    pub sftp_expanded: HashSet<(HostId, String)>,
    pub sftp_op_targets: HashMap<u64, SftpOpTarget>,
    pub sftp_upload_targets: HashMap<u64, (HostId, String)>,
    pub sftp_preview: Option<SftpPreview>,
    pub sftp_transfers: Vec<SftpTransfer>,
    pub sftp_transfer_seq: u64,
    pub transfer_list_open: bool,
    pub update_request_seq: u64,
    pub last_update_check: i64,
    pub cached_update_release: Option<UpdateRelease>,
    pub logs: Vec<LogEntry>,
    pub monitor: HashMap<HostId, HostMonitorState>,
    // Master key used to encrypt credentials in SQLite. None when the OS
    // keychain is unavailable; credentials then stay memory-only.
    pub vault: Option<SecretVault>,
    pub vault_error: Option<String>,
    pub recovered_from_backup: bool,
}

/// Latest resource monitor sample and status for one host.
#[derive(Clone, Default)]
pub struct HostMonitorState {
    pub sample: Option<MonitorSample>,
    pub error: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct PersistedState {
    hosts: Vec<Host>,
    tunnels: Vec<Tunnel>,
}

pub fn data_dir() -> PathBuf {
    if let Some(path) = std::env::var_os("TERMGATE_DATA_DIR") {
        return PathBuf::from(path);
    }
    directories::ProjectDirs::from("", "", "TermGate")
        .map(|dirs| dirs.data_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from(".termgate"))
}

pub fn database_path() -> PathBuf {
    data_dir().join("termgate.db")
}

fn default_download_dir() -> String {
    directories::UserDirs::new()
        .and_then(|dirs| dirs.download_dir().map(|path| path.display().to_string()))
        .unwrap_or_else(|| ".".into())
}

fn settings_from_store(store: Option<&Store>) -> UiSettings {
    let mut settings = UiSettings::default();
    let Some(store) = store else {
        return settings;
    };
    let get = |key: &str| store.load_setting(key).ok().flatten();

    if let Some(language) = get("language").and_then(|value| Language::parse(&value)) {
        settings.language = language;
    }
    if let Some(theme) = get("theme").and_then(|value| crate::theme::Theme::parse(&value)) {
        settings.theme = theme;
    }
    if let Some(size) = get("font_size").and_then(|value| value.parse::<f32>().ok()) {
        settings.font_size = size.clamp(10.0, 24.0);
    }
    // Older databases only know the shared UI size; keep that look until the
    // terminal size is set explicitly.
    settings.terminal_font_size = get("terminal_font_size")
        .and_then(|value| value.parse::<f32>().ok())
        .unwrap_or(settings.font_size)
        .clamp(9.0, 28.0);
    if let Some(value) = get("auto_reconnect") {
        settings.auto_reconnect = value == "1" || value == "true";
    }
    if let Some(value) = get("download_dir").filter(|value| !value.trim().is_empty()) {
        settings.download_dir = value;
    }
    if let Some(value) = get("osc52") {
        settings.osc52 = value == "1" || value == "true";
    }
    if let Some(value) = get("check_updates") {
        settings.check_updates = value == "1" || value == "true";
    }
    if let Some(value) = get("scrollback").and_then(|value| value.parse::<usize>().ok()) {
        settings.scrollback = value.clamp(1_000, 100_000);
    }
    if let Some(value) = get("connect_timeout").and_then(|value| value.parse::<u32>().ok()) {
        settings.connect_timeout = value.clamp(1, 600);
    }
    if let Some(value) = get("keepalive").and_then(|value| value.parse::<u32>().ok()) {
        settings.keepalive = value.clamp(1, 120);
    }
    if let Some(value) = get("monitor_interval").and_then(|value| value.parse::<u32>().ok()) {
        settings.monitor_interval = value.clamp(
            termgate_core::monitor::MIN_INTERVAL_SECS,
            termgate_core::monitor::MAX_INTERVAL_SECS,
        );
    }
    settings
}

pub fn legacy_state_path() -> PathBuf {
    data_dir().join("state.json")
}

impl AppState {
    pub fn load() -> Self {
        let db_path = database_path();
        let mut recovered_from_backup = false;
        if !db_path.exists() {
            let backup = db_path.with_extension("db.bak");
            if backup.exists() && std::fs::copy(&backup, &db_path).is_ok() {
                recovered_from_backup = true;
            }
        }
        let db_existed = db_path.exists();
        let legacy = legacy_state_path();
        if !db_existed && !legacy.exists() {
            let mut state = Self::empty_with_lang(Language::default());
            state.persist = true;
            state.restore_secrets();
            return state;
        }
        let mut store = Store::open(&db_path).ok();
        let settings = settings_from_store(store.as_ref());
        let last_update_check = store
            .as_ref()
            .and_then(|store| store.load_setting("last_update_check").ok().flatten())
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let cached_update_release = store
            .as_ref()
            .and_then(|store| store.load_setting("last_update_release").ok().flatten())
            .filter(|value| !value.trim().is_empty())
            .and_then(|value| serde_json::from_str::<UpdateRelease>(&value).ok())
            .filter(|release| {
                termgate_core::update::is_newer(&release.version, env!("CARGO_PKG_VERSION"))
            });
        let language = settings.language;
        let mut hosts = store
            .as_ref()
            .and_then(|store| store.load_hosts().ok())
            .unwrap_or_default();
        let mut tunnels = store
            .as_ref()
            .and_then(|store| store.load_tunnels().ok())
            .unwrap_or_default();
        let groups = store
            .as_ref()
            .and_then(|store| store.load_groups().ok())
            .unwrap_or_default();

        // One-time migration from the previous JSON state file.
        if !db_existed
            && hosts.is_empty()
            && tunnels.is_empty()
            && let Ok(text) = std::fs::read_to_string(&legacy)
            && let Ok(saved) = serde_json::from_str::<PersistedState>(&text)
        {
            hosts = saved.hosts;
            tunnels = saved.tunnels;
            if let Some(store) = store.as_mut() {
                let groups = derive_groups(&hosts);
                let _ = store.replace_all(&hosts, &tunnels, &groups);
            }
            let _ = std::fs::rename(&legacy, legacy.with_extension("json.migrated"));
        }

        if !db_existed && hosts.is_empty() && tunnels.is_empty() {
            drop(store);
            let _ = std::fs::remove_file(&db_path);
            let mut state = Self::empty_with_lang(language);
            state.settings = settings;
            state.last_update_check = last_update_check;
            state.cached_update_release = cached_update_release;
            state.persist = true;
            state.restore_secrets();
            return state;
        }

        let mut state = Self::empty_with_lang(language);
        state.settings = settings;
        state.last_update_check = last_update_check;
        state.cached_update_release = cached_update_release;
        if db_existed || !hosts.is_empty() || !tunnels.is_empty() {
            state.hosts = hosts;
            for host in &mut state.hosts {
                host.status = HostStatus::Disconnected;
            }
            state.groups = if groups.is_empty() {
                derive_groups(&state.hosts)
            } else {
                groups
            };
            state.tunnels = tunnels;
            for tunnel in &mut state.tunnels {
                tunnel.status = TunnelStatus::Stopped;
            }
            state.tabs.clear();
            state.active_tab = None;
            state.terminals.clear();
            state.next_tab_id = 1;
        }
        state.persist = true;
        state.recovered_from_backup = recovered_from_backup;
        state.restore_secrets();
        state
    }

    /// Load the keychain master key and decrypt any saved host credentials.
    fn restore_secrets(&mut self) {
        match SecretVault::from_keyring() {
            Ok(vault) => self.vault = Some(vault),
            Err(error) => {
                self.vault_error = Some(error.to_string());
                return;
            }
        }
        if !database_path().exists() {
            return;
        }
        let Ok(store) = Store::open(database_path()) else {
            return;
        };
        let Ok(secrets) = store.load_secrets() else {
            return;
        };
        let Some(vault) = self.vault.as_ref() else {
            return;
        };
        for (host_id, kind, ciphertext) in secrets {
            let Ok(value) = vault.decrypt(&secret_context(host_id, &kind), &ciphertext) else {
                continue;
            };
            if let Some(host) = self.hosts.iter_mut().find(|host| host.id == host_id) {
                match kind.as_str() {
                    "password" => host.password = Some(value),
                    "passphrase" => host.passphrase = Some(value),
                    _ => {}
                }
            }
        }
    }

    /// Encrypt the host's current credentials with the keychain master key.
    /// Empty or missing values remove the saved secret instead.
    pub fn remember_secrets(&mut self, host_id: HostId) {
        if !self.persist {
            return;
        }
        let Some(vault) = self.vault.as_ref() else {
            return;
        };
        let Some(host) = self.hosts.iter().find(|host| host.id == host_id) else {
            return;
        };
        let Ok(store) = Store::open(database_path()) else {
            return;
        };
        let password = host.password.as_deref().filter(|value| !value.is_empty());
        let passphrase = host.passphrase.as_deref().filter(|value| !value.is_empty());
        write_secret(vault, &store, host.id, "password", password);
        write_secret(vault, &store, host.id, "passphrase", passphrase);
    }

    pub fn save(&self) -> Result<(), String> {
        if !self.persist {
            return Ok(());
        }
        let path = database_path();
        let mut store = Store::open(&path).map_err(|error| error.to_string())?;
        store
            .replace_all(&self.hosts, &self.tunnels, &self.groups)
            .map_err(|error| error.to_string())?;
        store
            .save_setting("language", self.settings.language.code())
            .map_err(|error| error.to_string())?;
        store
            .save_setting("theme", self.settings.theme.code())
            .map_err(|error| error.to_string())?;
        store
            .save_setting(
                "auto_reconnect",
                if self.settings.auto_reconnect {
                    "1"
                } else {
                    "0"
                },
            )
            .map_err(|error| error.to_string())?;
        store
            .save_setting("font_size", &self.settings.font_size.to_string())
            .map_err(|error| error.to_string())?;
        store
            .save_setting(
                "terminal_font_size",
                &self.settings.terminal_font_size.to_string(),
            )
            .map_err(|error| error.to_string())?;
        store
            .save_setting("download_dir", &self.settings.download_dir)
            .map_err(|error| error.to_string())?;
        store
            .save_setting("osc52", if self.settings.osc52 { "1" } else { "0" })
            .map_err(|error| error.to_string())?;
        store
            .save_setting(
                "check_updates",
                if self.settings.check_updates {
                    "1"
                } else {
                    "0"
                },
            )
            .map_err(|error| error.to_string())?;
        store
            .save_setting("last_update_check", &self.last_update_check.to_string())
            .map_err(|error| error.to_string())?;
        let release_json = self
            .cached_update_release
            .as_ref()
            .and_then(|release| serde_json::to_string(release).ok())
            .unwrap_or_default();
        store
            .save_setting("last_update_release", &release_json)
            .map_err(|error| error.to_string())?;
        store
            .save_setting("scrollback", &self.settings.scrollback.to_string())
            .map_err(|error| error.to_string())?;
        store
            .save_setting(
                "connect_timeout",
                &self.settings.connect_timeout.to_string(),
            )
            .map_err(|error| error.to_string())?;
        store
            .save_setting("keepalive", &self.settings.keepalive.to_string())
            .map_err(|error| error.to_string())?;
        store
            .save_setting(
                "monitor_interval",
                &self.settings.monitor_interval.to_string(),
            )
            .map_err(|error| error.to_string())?;
        // Keep a snapshot so an accidentally deleted database can be restored.
        let _ = store.backup_to(path.with_extension("db.bak"));
        Ok(())
    }

    pub fn empty_with_lang(language: Language) -> Self {
        Self {
            persist: false,
            hosts: Vec::new(),
            groups: derive_groups(&[]),
            tabs: Vec::new(),
            active_tab: None,
            selected_host: None,
            next_tab_id: 1,
            search: String::new(),
            left_open: true,
            right_tab: RightTab::Info,
            right_open: true,
            logs_open: false,
            settings: UiSettings {
                language,
                ..UiSettings::default()
            },
            tunnels: Vec::new(),
            retired_tunnels: HashMap::new(),
            tunnel_draft: TunnelDraft::default(),
            tunnel_dialog: None,
            tunnel_edit: None,
            terminals: HashMap::new(),
            sftp_hosts: HashMap::new(),
            sftp_request_seq: 0,
            sftp_last_request: 0,
            sftp_requests: HashMap::new(),
            sftp_cache: HashMap::new(),
            sftp_expanded: HashSet::new(),
            sftp_op_targets: HashMap::new(),
            sftp_upload_targets: HashMap::new(),
            sftp_preview: None,
            sftp_transfers: Vec::new(),
            sftp_transfer_seq: 0,
            transfer_list_open: false,
            update_request_seq: 0,
            last_update_check: 0,
            cached_update_release: None,
            logs: Vec::new(),
            monitor: HashMap::new(),
            vault: None,
            vault_error: None,
            recovered_from_backup: false,
        }
    }

    pub fn demo() -> Self {
        Self::demo_with_lang(Language::default())
    }

    pub fn demo_with_lang(language: Language) -> Self {
        let hosts = mock::hosts(language);
        let groups = derive_groups(&hosts);
        let tabs = mock::tabs();
        let active_tab = tabs.first().map(|tab| tab.id);
        let mut terminals = HashMap::new();
        for tab in &tabs {
            let mut buffer = TerminalBuffer::new(100, 30);
            if let Some(host) = hosts.iter().find(|host| host.id == tab.host_id) {
                buffer.feed(mock::demo_terminal(host).as_bytes());
            }
            terminals.insert(tab.id, buffer);
        }
        let mut state = Self::empty_with_lang(language);
        state.hosts = hosts;
        state.groups = groups;
        state.tabs = tabs;
        state.active_tab = active_tab;
        state.next_tab_id = 3;
        state.terminals = terminals;
        state.tunnels = mock::tunnels();
        state
    }

    pub fn open_new_tunnel(&mut self, host_id: HostId) {
        self.tunnel_dialog = Some(host_id);
        self.tunnel_edit = None;
        self.tunnel_draft = TunnelDraft::default();
    }

    pub fn begin_edit_tunnel(&mut self, tunnel_id: u64) {
        let Some(tunnel) = self.tunnels.iter().find(|tunnel| tunnel.id == tunnel_id) else {
            return;
        };
        self.tunnel_dialog = Some(tunnel.host_id);
        self.tunnel_edit = Some(tunnel.id);
        self.tunnel_draft = TunnelDraft {
            name: tunnel.name.clone(),
            local_port: tunnel.local_port.to_string(),
            remote_host: tunnel.remote_host.clone(),
            remote_port: tunnel.remote_port.to_string(),
        };
    }

    fn push_log(
        &mut self,
        level: LogLevel,
        host_id: Option<HostId>,
        host_alias: Option<String>,
        message: impl Into<String>,
    ) {
        const MAX_LOGS: usize = 500;
        self.logs.push(LogEntry {
            time: chrono::Local::now()
                .format("[%Y-%m-%d %H:%M:%S]")
                .to_string(),
            level,
            host_id,
            host_alias,
            message: message.into(),
        });
        if self.logs.len() > MAX_LOGS {
            let overflow = self.logs.len() - MAX_LOGS;
            self.logs.drain(..overflow);
        }
    }

    pub fn log(&mut self, level: LogLevel, message: impl Into<String>) {
        self.push_log(level, None, None, message);
    }

    pub fn log_host(&mut self, host_id: HostId, level: LogLevel, message: impl Into<String>) {
        let alias = self
            .hosts
            .iter()
            .find(|host| host.id == host_id)
            .map(|host| host.alias.clone())
            .unwrap_or_default();
        self.log_host_with_alias(host_id, alias, level, message);
    }

    pub fn log_host_with_alias(
        &mut self,
        host_id: HostId,
        host_alias: impl Into<String>,
        level: LogLevel,
        message: impl Into<String>,
    ) {
        self.push_log(level, Some(host_id), Some(host_alias.into()), message);
    }

    pub fn retired_tunnel(&self, tunnel_id: u64) -> Option<&RetiredTunnel> {
        self.retired_tunnels.get(&tunnel_id)
    }

    pub fn tunnel_log_host(&self, tunnel_id: u64) -> Option<(HostId, String)> {
        if let Some(tunnel) = self.tunnels.iter().find(|tunnel| tunnel.id == tunnel_id) {
            let alias = self
                .hosts
                .iter()
                .find(|host| host.id == tunnel.host_id)
                .map(|host| host.alias.clone())
                .unwrap_or_default();
            return Some((tunnel.host_id, alias));
        }
        self.retired_tunnels
            .get(&tunnel_id)
            .map(|info| (info.host_id, info.host_alias.clone()))
    }

    pub fn clear_retired_tunnel(&mut self, tunnel_id: u64) {
        self.retired_tunnels.remove(&tunnel_id);
    }

    pub fn clear_host_logs(&mut self, host_id: HostId) {
        self.logs.retain(|entry| entry.host_id != Some(host_id));
    }

    pub fn clear_all_logs(&mut self) {
        self.logs.clear();
    }

    pub fn logs_for_host(&self, host_id: HostId) -> Vec<&LogEntry> {
        self.logs
            .iter()
            .filter(|entry| entry.host_id == Some(host_id))
            .collect()
    }

    pub fn clear_active_logs(&mut self) {
        if let Some(host_id) = self.panel_host().map(|host| host.id) {
            self.clear_host_logs(host_id);
        }
    }

    pub fn active_tab(&self) -> Option<&SessionTab> {
        self.active_tab
            .and_then(|id| self.tabs.iter().find(|tab| tab.id == id))
    }

    pub fn active_host(&self) -> Option<&Host> {
        self.active_tab()
            .and_then(|tab| self.hosts.iter().find(|host| host.id == tab.host_id))
    }

    /// Host shown in the session panel: the most recently clicked host, or the
    /// host of the active terminal tab when nothing else was selected.
    pub fn panel_host(&self) -> Option<&Host> {
        self.selected_host
            .and_then(|host_id| self.hosts.iter().find(|host| host.id == host_id))
            .or_else(|| self.active_host())
    }

    /// Single-clicking a host loads its session panel without connecting.
    /// When the host already has an open terminal tab, switch to it.
    pub fn select_host(&mut self, host_id: HostId) {
        if self.hosts.iter().any(|host| host.id == host_id) {
            self.selected_host = Some(host_id);
            self.right_open = true;
            if let Some(tab) = self.tabs.iter().find(|tab| tab.host_id == host_id) {
                self.active_tab = Some(tab.id);
            }
        }
    }

    pub fn activate_tab(&mut self, tab_id: u64) {
        let Some(host_id) = self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| tab.host_id)
        else {
            return;
        };
        self.active_tab = Some(tab_id);
        self.selected_host = Some(host_id);
    }

    pub fn open_host(&mut self, host_id: HostId) -> Option<u64> {
        if let Some(tab) = self.tabs.iter().find(|tab| tab.host_id == host_id) {
            self.active_tab = Some(tab.id);
            self.selected_host = Some(host_id);
            return Some(tab.id);
        }
        let host = self.hosts.iter().find(|host| host.id == host_id)?;
        let tab = SessionTab {
            id: self.next_tab_id,
            host_id,
            title: host.alias.clone(),
            status: HostStatus::Connecting,
        };
        self.next_tab_id += 1;
        let tab_id = tab.id;
        self.active_tab = Some(tab_id);
        self.selected_host = Some(host_id);
        self.tabs.push(tab);
        self.terminals.insert(
            tab_id,
            TerminalBuffer::with_scrollback(100, 30, self.settings.scrollback),
        );
        Some(tab_id)
    }

    pub fn host_has_tabs(&self, host_id: HostId) -> bool {
        self.tabs.iter().any(|tab| tab.host_id == host_id)
    }

    pub fn sftp_host_state(&self, host_id: HostId) -> Option<&SftpHostState> {
        self.sftp_hosts.get(&host_id)
    }

    pub fn sftp_host_state_mut(&mut self, host_id: HostId) -> &mut SftpHostState {
        self.sftp_hosts.entry(host_id).or_default()
    }

    pub fn sftp_is_connected(&self, host_id: HostId) -> bool {
        self.sftp_hosts
            .get(&host_id)
            .is_some_and(|state| state.connection == SftpConnectionState::Connected)
    }

    pub fn sftp_reset_for_connect(&mut self, host_id: HostId) {
        let state = self.sftp_hosts.entry(host_id).or_default();
        *state = SftpHostState {
            connection: SftpConnectionState::Connecting,
            loading: true,
            ..SftpHostState::default()
        };
    }

    /// Navigate to `path`, recording the previous directory in the back
    /// history and clearing forward history.
    pub fn sftp_navigate_to(&mut self, host_id: HostId, path: String) {
        let state = self.sftp_hosts.entry(host_id).or_default();
        if state.path != path {
            state.back.push(state.path.clone());
            state.forward.clear();
            state.path = path.clone();
        }
        state.path_input = path;
        state.selected = None;
        state.dialog = None;
    }

    pub fn sftp_go_back(&mut self, host_id: HostId) -> Option<String> {
        let state = self.sftp_hosts.get_mut(&host_id)?;
        let target = state.back.pop()?;
        state.forward.push(state.path.clone());
        state.path = target.clone();
        state.path_input = target.clone();
        state.selected = None;
        state.dialog = None;
        Some(target)
    }

    pub fn sftp_go_forward(&mut self, host_id: HostId) -> Option<String> {
        let state = self.sftp_hosts.get_mut(&host_id)?;
        let target = state.forward.pop()?;
        state.back.push(state.path.clone());
        state.path = target.clone();
        state.path_input = target.clone();
        state.selected = None;
        state.dialog = None;
        Some(target)
    }

    pub fn sftp_disconnect_host(&mut self, host_id: HostId) {
        self.sftp_hosts.remove(&host_id);
        self.sftp_invalidate_host(host_id);
    }

    pub fn sftp_collapse(&mut self, host_id: HostId, path: &str) {
        let keys: Vec<(HostId, String)> = self
            .sftp_expanded
            .iter()
            .filter(|(host, candidate)| *host == host_id && path_within(candidate, path))
            .cloned()
            .collect();
        for key in keys {
            self.sftp_expanded.remove(&key);
        }
    }

    pub fn sftp_invalidate_subtree(&mut self, host_id: HostId, path: &str) {
        let cache_keys: Vec<(HostId, String)> = self
            .sftp_cache
            .keys()
            .filter(|(host, candidate)| *host == host_id && path_within(candidate, path))
            .cloned()
            .collect();
        for key in cache_keys {
            self.sftp_cache.remove(&key);
        }
        let expanded_keys: Vec<(HostId, String)> = self
            .sftp_expanded
            .iter()
            .filter(|(host, candidate)| *host == host_id && path_within(candidate, path))
            .cloned()
            .collect();
        for key in expanded_keys {
            self.sftp_expanded.remove(&key);
        }
    }

    /// Drop the parent directory listing plus any cached subtree rooted at
    /// `path` (used after mkdir/delete/rename/upload).
    pub fn sftp_invalidate_path(&mut self, host_id: HostId, path: &str) {
        let parent = sftp_parent_path(path);
        self.sftp_cache.remove(&(host_id, parent));
        self.sftp_invalidate_subtree(host_id, path);
    }

    pub fn sftp_invalidate_host(&mut self, host_id: HostId) {
        self.sftp_cache.retain(|(host, _), _| *host != host_id);
        self.sftp_expanded.retain(|(host, _)| *host != host_id);
        self.sftp_requests
            .retain(|_, route| route.host_id != host_id);
        self.sftp_op_targets
            .retain(|_, target| target.host_id != host_id);
        self.sftp_upload_targets
            .retain(|_, (host, _)| *host != host_id);
        if self
            .sftp_preview
            .as_ref()
            .is_some_and(|preview| preview.host_id == host_id)
        {
            self.sftp_preview = None;
        }
    }

    /// Open a loading text preview for `path` and return its request id.
    pub fn open_sftp_preview(&mut self, host_id: HostId, path: String, name: String) -> u64 {
        let request_id = self.next_sftp_request();
        self.sftp_preview = Some(SftpPreview {
            host_id,
            path,
            name,
            request_id,
            state: SftpPreviewState::Loading,
        });
        request_id
    }

    pub fn close_sftp_preview(&mut self) {
        self.sftp_preview = None;
    }

    pub fn sftp_prune_expired_expanded(&mut self, host_id: HostId, now: f64) {
        let expired: Vec<(HostId, String)> = self
            .sftp_expanded
            .iter()
            .filter(|(host, path)| {
                *host == host_id
                    && !self
                        .sftp_cache
                        .get(&(*host, (*path).clone()))
                        .is_some_and(|cache| cache.is_fresh(now))
            })
            .cloned()
            .collect();
        for key in expired {
            self.sftp_expanded.remove(&key);
        }
    }

    pub fn take_sftp_listing_route(
        &mut self,
        request_id: u64,
        host_id: HostId,
        path: &str,
    ) -> Option<SftpRequestRoute> {
        let route = self.sftp_requests.remove(&request_id)?;
        if route.host_id != host_id || route.path != path {
            return None;
        }
        Some(route)
    }

    pub fn sftp_entry_by_path(&self, host_id: HostId, path: &str) -> Option<RemoteEntry> {
        if let Some(state) = self.sftp_hosts.get(&host_id)
            && let Some(entry) = state.entries.iter().find(|entry| entry.path == path)
        {
            return Some(entry.clone());
        }
        for ((host, _), cache) in &self.sftp_cache {
            if *host == host_id
                && let Some(entry) = cache.entries.iter().find(|entry| entry.path == path)
            {
                return Some(entry.clone());
            }
        }
        None
    }

    pub fn close_tab(&mut self, tab_id: u64) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == tab_id) else {
            return;
        };
        let closed_host = self.tabs[index].host_id;
        self.tabs.remove(index);
        self.terminals.remove(&tab_id);
        if self.active_tab == Some(tab_id) {
            self.active_tab = self
                .tabs
                .get(index.saturating_sub(1))
                .or_else(|| self.tabs.first())
                .map(|tab| tab.id);
            if self.selected_host == Some(closed_host) {
                self.selected_host = self.active_tab().map(|tab| tab.host_id);
            }
        }
    }

    /// Remove a host, its tabs, terminals, and tunnel definitions.
    /// Returns the tab ids and tunnel ids the runtime must close/stop.
    pub fn remove_host(&mut self, host_id: HostId) -> (Vec<u64>, Vec<u64>) {
        let tab_ids: Vec<u64> = self
            .tabs
            .iter()
            .filter(|tab| tab.host_id == host_id)
            .map(|tab| tab.id)
            .collect();
        for tab_id in &tab_ids {
            self.close_tab(*tab_id);
        }
        let host_alias = self
            .hosts
            .iter()
            .find(|host| host.id == host_id)
            .map(|host| host.alias.clone())
            .unwrap_or_default();
        let retired: Vec<RetiredTunnel> = self
            .tunnels
            .iter()
            .filter(|tunnel| tunnel.host_id == host_id && tunnel.status != TunnelStatus::Stopped)
            .map(|tunnel| RetiredTunnel {
                host_id,
                host_alias: host_alias.clone(),
                tunnel: tunnel.clone(),
            })
            .collect();
        for info in retired {
            self.retired_tunnels.insert(info.tunnel.id, info);
        }
        let tunnel_ids: Vec<u64> = self
            .tunnels
            .iter()
            .filter(|tunnel| tunnel.host_id == host_id)
            .map(|tunnel| tunnel.id)
            .collect();
        self.tunnels.retain(|tunnel| tunnel.host_id != host_id);
        self.sftp_disconnect_host(host_id);
        self.hosts.retain(|host| host.id != host_id);
        if self.selected_host == Some(host_id) {
            self.selected_host = self.active_tab().map(|tab| tab.host_id);
        }
        (tab_ids, tunnel_ids)
    }

    pub fn ensure_group(&mut self, group: &str) {
        let group = group.trim();
        if group.is_empty() {
            return;
        }
        if !self.groups.iter().any(|existing| existing == group) {
            self.groups.push(group.to_owned());
        }
    }

    /// Rename a group and move it to the 1-based position `order`.
    pub fn edit_group(
        &mut self,
        old: &str,
        new: &str,
        order: usize,
        lang: Language,
    ) -> Result<(), String> {
        let new = new.trim();
        if new.is_empty() {
            return Err(lang
                .text("分组名不能为空", "Group name cannot be empty")
                .into());
        }
        if new != old && self.groups.iter().any(|group| group == new) {
            return Err(lang
                .text("分组名已存在", "Group name already exists")
                .into());
        }
        if let Some(index) = self.groups.iter().position(|group| group == old) {
            self.groups.remove(index);
        }
        for host in &mut self.hosts {
            if host.group == old {
                host.group = new.to_owned();
            }
        }
        let target = order.saturating_sub(1).min(self.groups.len());
        self.groups.insert(target, new.to_owned());
        self.save()
    }

    pub fn rename_group(&mut self, old: &str, new: &str, lang: Language) -> Result<(), String> {
        let order = self
            .groups
            .iter()
            .position(|group| group == old)
            .map_or(1, |index| index + 1);
        self.edit_group(old, new, order, lang)
    }

    pub fn delete_group(&mut self, group: &str, lang: Language) -> Result<(), String> {
        if self.hosts.iter().any(|host| host.group == group) {
            return Err(lang
                .text(
                    "分组中存在主机成员，不能删除分组",
                    "This group still contains hosts and cannot be deleted",
                )
                .to_owned());
        }
        self.groups.retain(|existing| existing != group);
        if self.hosts.iter().any(|host| host.group == UNGROUPED) {
            self.ensure_group(UNGROUPED);
        }
        let _ = self.save();
        Ok(())
    }

    pub fn upsert_host(&mut self, host: Host) {
        self.ensure_group(&host.group);
        if let Some(existing) = self.hosts.iter_mut().find(|entry| entry.id == host.id) {
            *existing = host;
        } else {
            self.hosts.push(host);
        }
    }

    pub fn next_host_id(&self) -> u64 {
        self.hosts.iter().map(|host| host.id).max().unwrap_or(0) + 1
    }

    pub fn next_sftp_request(&mut self) -> u64 {
        self.sftp_request_seq += 1;
        self.sftp_last_request = self.sftp_request_seq;
        self.sftp_request_seq
    }

    pub fn next_update_request(&mut self) -> u64 {
        self.update_request_seq += 1;
        self.update_request_seq
    }

    pub fn next_transfer_id(&mut self) -> u64 {
        self.sftp_transfer_seq += 1;
        self.sftp_transfer_seq
    }

    pub fn add_transfer(
        &mut self,
        kind: TransferKind,
        file: String,
        host_id: HostId,
        local_path: PathBuf,
    ) -> u64 {
        let id = self.next_transfer_id();
        self.sftp_transfers.push(SftpTransfer {
            id,
            host_id,
            kind,
            file,
            local_path,
            transferred: 0,
            total: 0,
            status: TransferStatus::Running,
            error: None,
        });
        id
    }

    pub fn remove_transfer(&mut self, id: u64) -> Option<SftpTransfer> {
        let index = self.sftp_transfers.iter().position(|t| t.id == id)?;
        Some(self.sftp_transfers.remove(index))
    }

    pub fn clear_transfers(&mut self) -> Vec<SftpTransfer> {
        std::mem::take(&mut self.sftp_transfers)
    }

    pub fn active_host_tunnels(&self) -> Vec<&Tunnel> {
        let Some(host) = self.panel_host() else {
            return vec![];
        };
        self.tunnels
            .iter()
            .filter(|tunnel| tunnel.host_id == host.id)
            .collect()
    }

    pub fn running_tunnel_count(&self, host_id: HostId) -> usize {
        self.tunnels
            .iter()
            .filter(|tunnel| tunnel.host_id == host_id && tunnel.status == TunnelStatus::Forwarding)
            .count()
    }
}

pub fn path_within(path: &str, base: &str) -> bool {
    if base == "/" {
        return path.starts_with('/');
    }
    let base = base.trim_end_matches('/');
    path == base || (path.starts_with(base) && path.as_bytes().get(base.len()) == Some(&b'/'))
}

pub fn sftp_parent_path(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return "/".into();
    }
    match trimmed.rfind('/') {
        Some(0) | None => "/".into(),
        Some(index) => trimmed[..index].to_string(),
    }
}

pub fn derive_groups(hosts: &[Host]) -> Vec<String> {
    let mut groups: Vec<String> = Vec::new();
    for host in hosts {
        let group = host.group.trim();
        if !group.is_empty() && !groups.iter().any(|existing| existing == group) {
            groups.push(group.to_owned());
        }
    }
    if groups.is_empty() {
        groups.push(UNGROUPED.into());
    }
    groups
}

fn secret_context(host_id: HostId, kind: &str) -> String {
    format!("termgate:host:{host_id}:{kind}")
}

fn write_secret(
    vault: &SecretVault,
    store: &Store,
    host_id: HostId,
    kind: &str,
    value: Option<&str>,
) {
    let result = match value {
        Some(value) => vault
            .encrypt(&secret_context(host_id, kind), value)
            .map_err(|error| error.to_string())
            .and_then(|blob| {
                store
                    .save_secret(host_id, kind, &blob)
                    .map_err(|error| error.to_string())
            }),
        None => store
            .delete_secret(host_id, kind)
            .map_err(|error| error.to_string()),
    };
    let _ = result;
}

pub fn status_color(status: HostStatus) -> eframe::egui::Color32 {
    use crate::theme;
    match status {
        HostStatus::Connected => theme::ui_green(),
        HostStatus::Connecting => theme::ui_accent(),
        HostStatus::Disconnected => theme::ui_faint(),
        HostStatus::Error => theme::ui_red(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persisted_state_never_contains_passwords() {
        let mut state = AppState::demo();
        state.hosts[0].password = Some("super-secret".into());
        let saved = PersistedState {
            hosts: state.hosts.clone(),
            tunnels: state.tunnels.clone(),
        };
        let text = serde_json::to_string(&saved).unwrap();
        assert!(!text.contains("super-secret"));
        let back: PersistedState = serde_json::from_str(&text).unwrap();
        assert_eq!(back.hosts.len(), state.hosts.len());
        assert_eq!(back.tunnels.len(), state.tunnels.len());
        assert!(back.hosts[0].password.is_none());
    }

    fn buffer_with_lines(rows: u16, scrollback: usize, lines: usize) -> TerminalBuffer {
        let mut buffer = TerminalBuffer::with_scrollback(40, rows, scrollback);
        for i in 0..lines {
            buffer.feed(format!("line{i:02}\r\n").as_bytes());
        }
        buffer
    }

    #[test]
    fn terminal_scrollback_shows_older_output() {
        let mut buffer = buffer_with_lines(5, 100, 30);
        assert!(buffer.parser.screen().scrollback_len() >= 25);
        assert!(buffer.parser.screen().contents().contains("line29"));

        buffer.scroll_to_top();
        let top = buffer.parser.screen().contents();
        assert!(top.contains("line00"));
        assert!(!top.contains("line29"));

        buffer.scroll_by_rows(-2);
        assert_eq!(
            buffer.scrollback(),
            buffer.parser.screen().scrollback_len() - 2
        );

        buffer.scroll_to_bottom();
        assert_eq!(buffer.scrollback(), 0);
        assert!(buffer.parser.screen().contents().contains("line29"));
    }

    #[test]
    fn terminal_scroll_accumulates_pixel_delta_into_rows() {
        let mut buffer = buffer_with_lines(5, 100, 30);
        buffer.scroll_by_pixels(10.0, 10.0);
        assert_eq!(buffer.scrollback(), 1);
        buffer.scroll_by_pixels(5.0, 10.0);
        assert_eq!(buffer.scrollback(), 1);
        buffer.scroll_by_pixels(5.0, 10.0);
        assert_eq!(buffer.scrollback(), 2);
        buffer.scroll_by_pixels(-1000.0, 10.0);
        assert_eq!(buffer.scrollback(), 0);
    }

    #[test]
    fn terminal_scrollback_capacity_uses_configured_limit() {
        let mut buffer = buffer_with_lines(5, 7, 30);
        assert_eq!(buffer.parser.screen().scrollback_len(), 7);
    }
}
