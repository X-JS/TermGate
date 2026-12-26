use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eframe::egui::{self, Align2, FontId, Frame, Margin, RichText, Stroke, vec2};
use termgate_core::model::{Host, HostId, HostStatus, Tunnel, TunnelStatus};
use termgate_core::runtime::{self, Command, CoreHandle, Event};
use termgate_core::sftp::{TransferSummary, normalize_remote_path};
use termgate_core::ssh;
use termgate_core::update::{UpdateCheckOutcome, UpdateRelease};

use crate::i18n::host_status_label;
use crate::mock::LogLevel;
use crate::state::{
    AppState, HostMonitorState, RightTab, SftpConnectionState, SftpDirCache, SftpDirState,
    SftpOpTarget, SftpPreviewState, SftpRequestKind, SftpRequestRoute, TransferKind,
    TransferStatus, UiSettings, status_color,
};
use crate::theme::*;
use crate::views;

pub struct TermGateApp {
    state: AppState,
    core: CoreHandle,
    host_form: Option<views::host_form::HostForm>,
    group_manager: views::groups::GroupManager,
    password_prompt: Option<views::password::PasswordPrompt>,
    pending_connect: Option<HostId>,
    pending_connect_host: Option<Host>,
    pending_delete: Option<HostId>,
    pending_close_tab: Option<u64>,
    settings_open: bool,
    settings_draft: Option<UiSettings>,
    reconnects: HashMap<u64, ReconnectPlan>,
    toast: Option<Toast>,
    update: UpdateUiState,
    update_dialog_open: bool,
    monitor_host: Option<HostId>,
    monitor_tab: Option<u64>,
    hidden_to_tray: bool,
    background: bool,
    tray: crate::tray::TrayIcon,
    exiting: bool,
    exit_close_sent: bool,
    clock: std::time::Instant,
    egui_time_base: f64,
}

#[derive(Clone, Debug)]
enum UpdateUiState {
    Idle,
    Checking {
        request_id: u64,
        manual: bool,
        from_dialog: bool,
    },
    Available(UpdateRelease),
    UpToDate {
        current: String,
        latest: String,
    },
    CheckFailed(String),
    Downloading {
        request_id: u64,
        release: UpdateRelease,
        downloaded: u64,
        total: u64,
    },
    DownloadFailed {
        release: UpdateRelease,
        message: String,
    },
    Downloaded {
        path: PathBuf,
    },
}

enum UpdateDialogAction {
    Check,
    Download,
    Dismiss,
    CancelDownload,
    InstallAndExit,
    OpenLocation,
}

struct Toast {
    text: String,
    created: f64,
}

#[derive(Clone)]
struct ReconnectPlan {
    host_id: HostId,
    attempts: u32,
    /// None while a reconnect attempt is in flight.
    due: Option<f64>,
}

fn log_scoped(
    state: &mut AppState,
    host_id: Option<HostId>,
    level: LogLevel,
    message: impl Into<String>,
) {
    match host_id {
        Some(host_id) => state.log_host(host_id, level, message),
        None => state.log(level, message),
    }
}

impl TermGateApp {
    #[allow(clippy::new_without_default)]
    pub fn new(ctx: &egui::Context) -> Self {
        let waker_ctx = ctx.clone();
        let core = CoreHandle::start(
            runtime::default_data_dir(),
            Arc::new(move || waker_ctx.request_repaint()),
        );
        let state = AppState::load();
        let tray = crate::tray::TrayIcon::new(ctx, state.settings.language.is_zh());
        let clock = std::time::Instant::now();
        let egui_time_base = ctx.input(|input| input.time);
        let mut app = Self {
            state,
            core,
            host_form: None,
            group_manager: views::groups::GroupManager::default(),
            password_prompt: None,
            pending_connect: None,
            pending_connect_host: None,
            pending_delete: None,
            pending_close_tab: None,
            settings_open: false,
            settings_draft: None,
            reconnects: HashMap::new(),
            toast: None,
            update: UpdateUiState::Idle,
            update_dialog_open: false,
            monitor_host: None,
            monitor_tab: None,
            hidden_to_tray: false,
            background: false,
            tray,
            exiting: false,
            exit_close_sent: false,
            clock,
            egui_time_base,
        };
        if let Some(release) = app.state.cached_update_release.clone() {
            if termgate_core::update::is_newer(&release.version, env!("CARGO_PKG_VERSION")) {
                app.update = UpdateUiState::Available(release);
            } else {
                app.state.cached_update_release = None;
                let _ = app.state.save();
            }
        }
        let now = chrono::Utc::now().timestamp();
        if app.state.settings.check_updates
            && now.saturating_sub(app.state.last_update_check) >= 86_400
        {
            let request_id = app.state.next_update_request();
            app.state.last_update_check = now;
            let _ = app.state.save();
            app.core.send(Command::UpdateCheck { request_id });
            app.update = UpdateUiState::Checking {
                request_id,
                manual: false,
                from_dialog: false,
            };
        }
        crate::theme::apply_font_size(ctx, app.state.settings.font_size);
        crate::theme::apply_theme(ctx, app.state.settings.theme);
        let lang = app.state.settings.language;
        if let Some(error) = app.state.vault_error.clone() {
            if lang.is_zh() {
                app.notify(ctx, format!("系统钥匙串不可用，密码不会加密保存：{error}"));
            } else {
                app.notify(
                    ctx,
                    format!("OS keychain unavailable; passwords will not be saved: {error}"),
                );
            }
        }
        if app.state.recovered_from_backup {
            app.notify(
                ctx,
                lang.text(
                    "主数据库缺失，已从 termgate.db.bak 恢复",
                    "Main database was missing; restored from termgate.db.bak",
                ),
            );
        }
        app
    }

    fn now(&self) -> f64 {
        self.egui_time_base + self.clock.elapsed().as_secs_f64()
    }

    fn notify(&mut self, _ctx: &egui::Context, text: impl Into<String>) {
        self.toast = Some(Toast {
            text: text.into(),
            created: self.now(),
        });
    }

    fn resolved_jumps(&self, host: &Host) -> Vec<Host> {
        ssh::resolve_proxy_jumps(host, &self.state.hosts)
    }

    /// Start or stop resource monitoring for the host shown in the info tab.
    ///
    /// Hosts with a connected terminal session are monitored automatically and
    /// reuse that connection. Other hosts can be monitored on demand from the
    /// info panel, which opens a dedicated monitor connection.
    fn sync_monitor_target(&mut self) {
        if self.background {
            self.pause_monitor();
            return;
        }
        let view_host = if self.state.right_open && self.state.right_tab == RightTab::Info {
            self.state.panel_host().map(|host| host.id)
        } else {
            None
        };
        if let Some(current) = self.monitor_host {
            let host_changed = view_host != Some(current);
            let tab_closed = self.monitor_tab.is_some_and(|tab_id| {
                self.state
                    .tabs
                    .iter()
                    .find(|tab| tab.id == tab_id)
                    .is_none_or(|tab| tab.status != HostStatus::Connected)
            });
            if host_changed || tab_closed {
                self.core.send(Command::MonitorStop { host_id: current });
                self.monitor_host = None;
                self.monitor_tab = None;
                self.state.monitor.remove(&current);
            }
        }
        if self.monitor_host.is_none()
            && let Some(host_id) = view_host
            && let Some(tab_id) = self
                .state
                .tabs
                .iter()
                .find(|tab| tab.host_id == host_id && tab.status == HostStatus::Connected)
                .map(|tab| tab.id)
        {
            self.monitor_host = Some(host_id);
            self.monitor_tab = Some(tab_id);
            self.start_monitor(host_id, Some(tab_id));
        }
    }

    fn start_monitor(&mut self, host_id: HostId, tab_id: Option<u64>) {
        let Some(host) = self
            .state
            .hosts
            .iter()
            .find(|host| host.id == host_id)
            .cloned()
        else {
            return;
        };
        let tab_id = tab_id.filter(|tab_id| {
            self.state
                .tabs
                .iter()
                .any(|tab| tab.id == *tab_id && tab.status == HostStatus::Connected)
        });
        let jumps = self.resolved_jumps(&host);
        self.state
            .monitor
            .insert(host_id, HostMonitorState::default());
        self.core.send(Command::MonitorStart {
            host_id,
            host,
            jumps,
            tab_id,
            interval_secs: self.state.settings.monitor_interval,
        });
    }

    /// Stop sampling while the window is hidden in the tray or minimized.
    fn pause_monitor(&mut self) {
        if let Some(host_id) = self.monitor_host.take() {
            self.core.send(Command::MonitorStop { host_id });
            self.monitor_tab = None;
        }
    }

    fn set_background(&mut self, background: bool) {
        if self.background == background {
            return;
        }
        self.background = background;
        if background {
            self.pause_monitor();
        }
    }

    /// Retry sampling for the currently monitored host shown in the info panel.
    fn retry_monitor(&mut self, host_id: HostId) {
        if self.monitor_host == Some(host_id) {
            self.start_monitor(host_id, self.monitor_tab);
        }
    }

    fn apply_settings_draft(&mut self, ctx: &egui::Context, draft: UiSettings) {
        let previous_interval = self.state.settings.monitor_interval;
        let font_size = draft.font_size;
        let theme = draft.theme;
        self.state.settings = draft;
        crate::theme::apply_font_size(ctx, font_size);
        crate::theme::apply_theme(ctx, theme);
        let _ = self.state.save();
        if self.state.settings.monitor_interval != previous_interval
            && let Some(host_id) = self.monitor_host
        {
            self.start_monitor(host_id, self.monitor_tab);
        }
    }

    fn start_update_check(&mut self, manual: bool) {
        let now = chrono::Utc::now().timestamp();
        let request_id = self.state.next_update_request();
        let from_dialog = self.update_dialog_open;
        self.state.last_update_check = now;
        let _ = self.state.save();
        self.update = UpdateUiState::Checking {
            request_id,
            manual,
            from_dialog,
        };
        if manual {
            self.update_dialog_open = true;
        }
        self.core.send(Command::UpdateCheck { request_id });
    }

    fn update_check_modal_active(&self) -> bool {
        self.update_dialog_open
            && matches!(self.update, UpdateUiState::Checking { manual: true, .. })
    }

    fn cancel_update_check(&mut self) {
        if let UpdateUiState::Checking { request_id, .. } = self.update {
            self.core.send(Command::UpdateCancel { request_id });
            self.update = UpdateUiState::Idle;
        }
        self.update_dialog_open = false;
    }

    fn start_update_download(&mut self, release: UpdateRelease) {
        let request_id = self.state.next_update_request();
        let total = release
            .asset
            .as_ref()
            .and_then(|asset| asset.size)
            .unwrap_or(0);
        self.update = UpdateUiState::Downloading {
            request_id,
            release: release.clone(),
            downloaded: 0,
            total,
        };
        self.core.send(Command::UpdateDownload {
            request_id,
            release,
        });
    }

    fn connect_host(&mut self, host_id: HostId) {
        let Some(host) = self
            .state
            .hosts
            .iter()
            .find(|host| host.id == host_id)
            .cloned()
        else {
            return;
        };
        self.state.select_host(host_id);
        if matches!(host.status, HostStatus::Connecting | HostStatus::Connected)
            && let Some(tab) = self
                .state
                .tabs
                .iter()
                .find(|tab| tab.host_id == host_id)
                .map(|tab| tab.id)
        {
            self.state.activate_tab(tab);
            return;
        }
        if host.auth == termgate_core::model::AuthKind::Password
            && host.password.as_deref().is_none_or(str::is_empty)
        {
            self.pending_connect = Some(host_id);
            self.pending_connect_host = None;
            self.password_prompt = Some(views::password::PasswordPrompt::new(host_id, host.alias));
            return;
        }
        self.start_connect_with_host(host);
    }

    fn connect_once(&mut self, host: Host) {
        if host.auth == termgate_core::model::AuthKind::Password
            && host.password.as_deref().is_none_or(str::is_empty)
        {
            let host_id = host.id;
            let alias = host.alias.clone();
            self.pending_connect = Some(host_id);
            self.pending_connect_host = Some(host);
            self.password_prompt = Some(views::password::PasswordPrompt::new(host_id, alias));
            return;
        }
        self.start_connect_with_host(host);
    }

    fn start_connect_with_host(&mut self, host: Host) {
        let host_id = host.id;
        let Some(tab_id) = self.state.open_host(host_id) else {
            return;
        };
        self.reconnects.remove(&tab_id);
        if let Some(tab) = self.state.tabs.iter_mut().find(|tab| tab.id == tab_id) {
            tab.status = HostStatus::Connecting;
            tab.title = host.alias.clone();
        }
        if let Some(entry) = self.state.hosts.iter_mut().find(|host| host.id == host_id) {
            entry.status = HostStatus::Connecting;
        }
        let lang = self.state.settings.language;
        self.state.log_host(
            host_id,
            LogLevel::Info,
            if lang.is_zh() {
                format!("正在连接 {} ({})", host.alias, host.endpoint())
            } else {
                format!("Connecting to {} ({})", host.alias, host.endpoint())
            },
        );
        self.state.terminals.insert(
            tab_id,
            crate::state::TerminalBuffer::with_scrollback(100, 30, self.state.settings.scrollback),
        );
        let jumps = self.resolved_jumps(&host);
        self.core.send(Command::Connect {
            tab_id,
            host,
            jumps,
        });
    }

    fn request_close_tab(&mut self, tab_id: u64) {
        let Some(status) = self
            .state
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| tab.status)
        else {
            return;
        };
        if close_tab_requires_confirmation(status) {
            self.pending_close_tab = Some(tab_id);
        } else {
            self.close_tab_now(tab_id);
        }
    }

    fn close_tab_now(&mut self, tab_id: u64) {
        let Some(host_id) = self
            .state
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| tab.host_id)
        else {
            if self.pending_close_tab == Some(tab_id) {
                self.pending_close_tab = None;
            }
            return;
        };
        if self.pending_close_tab == Some(tab_id) {
            self.pending_close_tab = None;
        }
        self.reconnects.remove(&tab_id);
        self.state.close_tab(tab_id);
        if !self.state.host_has_tabs(host_id) {
            self.set_host_status(host_id, HostStatus::Disconnected);
        }
        self.core.send(Command::CloseTab { tab_id });
    }

    fn close_tab_confirmation(&mut self, ctx: &egui::Context) {
        let Some(tab_id) = self.pending_close_tab else {
            return;
        };
        let Some((title, host_id)) = self
            .state
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| (tab.title.clone(), tab.host_id))
        else {
            self.pending_close_tab = None;
            return;
        };
        let alias = self
            .state
            .hosts
            .iter()
            .find(|host| host.id == host_id)
            .map(|host| host.alias.clone())
            .unwrap_or_else(|| title.clone());
        let lang = self.state.settings.language;
        let mut confirm = false;
        let mut cancel = false;
        egui::Window::new(lang.text("关闭标签", "Close tab"))
            .collapsible(false)
            .resizable(false)
            .default_width(scaled(380.0))
            .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.add_space(2.0);
                ui.label(
                    RichText::new(if lang.is_zh() {
                        format!("确定关闭标签 {alias}？")
                    } else {
                        format!("Close tab {alias}?")
                    })
                    .size(scaled(12.5))
                    .color(ui_text()),
                );
                ui.label(
                    RichText::new(lang.text(
                        "关闭标签将断开 SSH 连接。",
                        "Closing this tab will disconnect the SSH connection.",
                    ))
                    .size(scaled(10.0))
                    .color(ui_muted()),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_sized(
                                [108.0, 28.0],
                                egui::Button::new(
                                    RichText::new(lang.text("关闭并断开", "Close & disconnect"))
                                        .size(scaled(11.0))
                                        .color(ui_text()),
                                )
                                .fill(ui_red().gamma_multiply(0.75)),
                            )
                            .clicked()
                        {
                            confirm = true;
                        }
                        if ui
                            .add_sized(
                                [80.0, 28.0],
                                egui::Button::new(
                                    RichText::new(lang.text("取消", "Cancel")).size(scaled(11.0)),
                                ),
                            )
                            .clicked()
                        {
                            cancel = true;
                        }
                    });
                });
            });
        if confirm {
            self.close_tab_now(tab_id);
        } else if cancel {
            self.pending_close_tab = None;
        }
    }

    fn disconnect_host(&mut self, host_id: HostId) {
        let lang = self.state.settings.language;
        let marker = lang.text(
            "\r\n── 连接已关闭 ──\r\n",
            "\r\n── Connection closed ──\r\n",
        );
        let tab_ids: Vec<u64> = self
            .state
            .tabs
            .iter()
            .filter(|tab| tab.host_id == host_id)
            .map(|tab| tab.id)
            .collect();
        for tab_id in tab_ids {
            self.reconnects.remove(&tab_id);
            if let Some(tab) = self.state.tabs.iter_mut().find(|tab| tab.id == tab_id) {
                tab.status = HostStatus::Disconnected;
            }
            if let Some(buffer) = self.state.terminals.get_mut(&tab_id) {
                buffer.feed(marker.as_bytes());
            }
            // Close the SSH session but keep the tab so the side panel can
            // still show host info, tunnels, and logs.
            self.core.send(Command::CloseTab { tab_id });
        }
        self.set_host_status(host_id, HostStatus::Disconnected);
        let alias = self
            .state
            .hosts
            .iter()
            .find(|host| host.id == host_id)
            .map(|host| host.alias.clone())
            .unwrap_or_default();
        self.state.log_host(
            host_id,
            LogLevel::Info,
            if lang.is_zh() {
                format!("已断开 {alias}")
            } else {
                format!("Disconnected from {alias}")
            },
        );
    }

    fn delete_host(&mut self, host_id: HostId) {
        let alias = self
            .state
            .hosts
            .iter()
            .find(|host| host.id == host_id)
            .map(|host| host.alias.clone())
            .unwrap_or_default();
        let tunnel_ids: Vec<u64> = self
            .state
            .tunnels
            .iter()
            .filter(|tunnel| tunnel.host_id == host_id)
            .map(|tunnel| tunnel.id)
            .collect();
        for tunnel_id in &tunnel_ids {
            self.core.send(Command::TunnelStop { id: *tunnel_id });
        }
        let lang = self.state.settings.language;
        self.state.log_host(
            host_id,
            LogLevel::Info,
            if lang.is_zh() {
                format!("已删除主机 {alias}")
            } else {
                format!("Deleted host {alias}")
            },
        );
        let (tab_ids, _) = self.state.remove_host(host_id);
        for tab_id in tab_ids {
            self.reconnects.remove(&tab_id);
            self.core.send(Command::CloseTab { tab_id });
        }
        self.core.send(Command::SftpDisconnect { host_id });
        let _ = self.state.save();
    }

    fn delete_confirmation(&mut self, ctx: &egui::Context) {
        let Some(host_id) = self.pending_delete else {
            return;
        };
        let Some(alias) = self
            .state
            .hosts
            .iter()
            .find(|host| host.id == host_id)
            .map(|host| host.alias.clone())
        else {
            self.pending_delete = None;
            return;
        };
        let lang = self.state.settings.language;
        let running_tunnels = self.state.running_tunnel_count(host_id);
        let mut confirm = false;
        let mut cancel = false;
        egui::Window::new(lang.text("删除主机", "Delete host"))
            .collapsible(false)
            .resizable(false)
            .default_width(scaled(380.0))
            .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.add_space(2.0);
                ui.label(
                    RichText::new(if lang.is_zh() {
                        format!("确定删除主机 {alias}？")
                    } else {
                        format!("Delete host {alias}?")
                    })
                    .size(scaled(12.5))
                    .color(ui_text()),
                );
                let (description, color) = if running_tunnels > 0 {
                    (
                        if lang.is_zh() {
                            format!(
                                "该主机有 {running_tunnels} 条隧道正在运行。确认后将先停止这些隧道，再随主机一并删除。"
                            )
                        } else {
                            format!(
                                "This host has {running_tunnels} running tunnel(s). Confirming will stop them first and then delete them with the host."
                            )
                        },
                        ui_yellow(),
                    )
                } else {
                    (
                        lang.text(
                            "该主机的终端标签和隧道会被关闭，主机配置会从 SQLite 删除。",
                            "Its terminal tabs and tunnels will be closed, and the host will be removed from SQLite.",
                        )
                        .to_owned(),
                        ui_muted(),
                    )
                };
                ui.label(
                    RichText::new(description)
                        .size(scaled(10.0))
                        .color(color),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_sized(
                                [80.0, 28.0],
                                egui::Button::new(
                                    RichText::new(lang.text("删除", "Delete"))
                                        .size(scaled(11.5))
                                        .color(ui_text()),
                                )
                                .fill(ui_red().gamma_multiply(0.75)),
                            )
                            .clicked()
                        {
                            confirm = true;
                        }
                        if ui
                            .add_sized(
                                [80.0, 28.0],
                                egui::Button::new(
                                    RichText::new(lang.text("取消", "Cancel")).size(scaled(11.0)),
                                ),
                            )
                            .clicked()
                        {
                            cancel = true;
                        }
                    });
                });
            });
        if confirm {
            self.delete_host(host_id);
            self.pending_delete = None;
            self.notify(
                ctx,
                if self.state.settings.language.is_zh() {
                    format!("已删除主机 {alias}")
                } else {
                    format!("Deleted host {alias}")
                },
            );
        } else if cancel {
            self.pending_delete = None;
        }
    }

    fn group_manager_dialog(&mut self, ctx: &egui::Context, allow_outside_close: bool) {
        if !self.group_manager.open {
            return;
        }
        let mut counts: HashMap<String, usize> = HashMap::new();
        for host in &self.state.hosts {
            *counts.entry(host.group.clone()).or_insert(0) += 1;
        }
        let lang = self.state.settings.language;
        let action = views::groups::show(
            ctx,
            &mut self.group_manager,
            &self.state.groups,
            &counts,
            lang,
            allow_outside_close,
        );
        match action {
            Some(views::groups::Action::Add(name)) => {
                self.state.ensure_group(&name);
                let _ = self.state.save();
            }
            Some(views::groups::Action::Edit { from, name, order }) => {
                if let Err(error) = self.state.edit_group(&from, &name, order, lang) {
                    self.group_manager.error = Some(error);
                } else {
                    self.group_manager.edit = None;
                    self.group_manager.error = None;
                }
            }
            Some(views::groups::Action::Delete(name)) => match self.state.delete_group(&name, lang)
            {
                Ok(()) => {
                    self.group_manager.delete = None;
                    self.group_manager.error = None;
                    self.notify(
                        ctx,
                        if lang.is_zh() {
                            format!("已删除分组 {name}")
                        } else {
                            format!("Deleted group {name}")
                        },
                    );
                }
                Err(error) => {
                    self.group_manager.delete = None;
                    self.group_manager.error = Some(error);
                }
            },
            None => {}
        }
    }

    fn set_host_status(&mut self, host_id: HostId, status: HostStatus) {
        if let Some(host) = self.state.hosts.iter_mut().find(|host| host.id == host_id) {
            host.status = status;
        }
    }

    fn handle_events(&mut self, ctx: &egui::Context) {
        let lang = self.state.settings.language;
        while let Some(event) = self.core.try_recv() {
            match event {
                Event::Connected { tab_id } => {
                    let host_id =
                        self.state
                            .tabs
                            .iter_mut()
                            .find(|tab| tab.id == tab_id)
                            .map(|tab| {
                                tab.status = HostStatus::Connected;
                                tab.host_id
                            });
                    if let Some(host_id) = host_id {
                        let reconnected = self.reconnects.remove(&tab_id).is_some();
                        self.set_host_status(host_id, HostStatus::Connected);
                        self.state.remember_secrets(host_id);
                        if let Some(host) = self.state.hosts.iter().find(|host| host.id == host_id)
                        {
                            let alias = host.alias.clone();
                            let endpoint = host.endpoint();
                            self.state.log_host(
                                host_id,
                                LogLevel::Info,
                                if lang.is_zh() {
                                    if reconnected {
                                        format!("已重新连接 {alias} ({endpoint})")
                                    } else {
                                        format!("已连接 {alias} ({endpoint})")
                                    }
                                } else if reconnected {
                                    format!("Reconnected to {alias} ({endpoint})")
                                } else {
                                    format!("Connected to {alias} ({endpoint})")
                                },
                            );
                        }
                    }
                }
                Event::Output { tab_id, bytes } => {
                    if let Some(buffer) = self.state.terminals.get_mut(&tab_id) {
                        buffer.feed(&bytes);
                    }
                }
                Event::Closed { tab_id, error } => {
                    let error = error.map(|error| crate::i18n::backend_error(lang, &error));
                    let had_error = error.is_some();
                    let previous = self
                        .state
                        .tabs
                        .iter()
                        .find(|tab| tab.id == tab_id)
                        .map(|tab| (tab.host_id, tab.status));
                    if let Some(tab) = self.state.tabs.iter_mut().find(|tab| tab.id == tab_id) {
                        tab.status = if error.is_some() {
                            HostStatus::Error
                        } else {
                            HostStatus::Disconnected
                        };
                    }
                    if let Some((host_id, _)) = previous {
                        self.set_host_status(
                            host_id,
                            if error.is_some() {
                                HostStatus::Error
                            } else {
                                HostStatus::Disconnected
                            },
                        );
                        if let Some(host) = self.state.hosts.iter().find(|host| host.id == host_id)
                        {
                            let alias = host.alias.clone();
                            if let Some(error) = &error {
                                self.state.log_host(
                                    host_id,
                                    LogLevel::Error,
                                    if lang.is_zh() {
                                        format!("{alias} 连接断开：{error}")
                                    } else {
                                        format!("{alias} disconnected: {error}")
                                    },
                                );
                            } else {
                                self.state.log_host(
                                    host_id,
                                    LogLevel::Warn,
                                    if lang.is_zh() {
                                        format!("{alias} 会话已关闭")
                                    } else {
                                        format!("{alias} session closed")
                                    },
                                );
                            }
                        }
                    }
                    if let Some(error) = error {
                        self.notify(ctx, error);
                    }
                    if let Some((host_id, previous_status)) = previous {
                        let reconnecting = self.reconnects.contains_key(&tab_id);
                        if self.state.settings.auto_reconnect
                            && had_error
                            && (previous_status == HostStatus::Connected || reconnecting)
                        {
                            self.schedule_reconnect(ctx, tab_id, host_id);
                        } else {
                            self.reconnects.remove(&tab_id);
                        }
                    } else {
                        self.reconnects.remove(&tab_id);
                    }
                }
                Event::TunnelState {
                    id,
                    status,
                    local_port,
                    error,
                } => {
                    if let Some(tunnel) =
                        self.state.tunnels.iter_mut().find(|tunnel| tunnel.id == id)
                    {
                        tunnel.status = status;
                        if local_port > 0 {
                            tunnel.local_port = local_port;
                        }
                    }
                    let error = error.map(|error| crate::i18n::backend_error(lang, &error));
                    let tunnel_log_host = self.state.tunnel_log_host(id);
                    let label = self
                        .state
                        .tunnels
                        .iter()
                        .find(|tunnel| tunnel.id == id)
                        .map(tunnel_label)
                        .or_else(|| {
                            self.state
                                .retired_tunnel(id)
                                .map(|info| tunnel_label(&info.tunnel))
                        })
                        .unwrap_or_else(|| format!("#{id}"));
                    let log_tunnel = |state: &mut AppState, level: LogLevel, message: String| {
                        match &tunnel_log_host {
                            Some((host_id, alias)) => {
                                state.log_host_with_alias(*host_id, alias.clone(), level, message)
                            }
                            None => state.log(level, message),
                        }
                    };
                    match status {
                        TunnelStatus::Forwarding => log_tunnel(
                            &mut self.state,
                            LogLevel::Info,
                            if lang.is_zh() {
                                format!("隧道已启动：{label}")
                            } else {
                                format!("Tunnel started: {label}")
                            },
                        ),
                        TunnelStatus::Failed => {
                            let detail = error.clone().unwrap_or_default();
                            log_tunnel(
                                &mut self.state,
                                LogLevel::Error,
                                if lang.is_zh() {
                                    format!("隧道启动失败：{label}：{detail}")
                                } else {
                                    format!("Tunnel failed: {label}: {detail}")
                                },
                            );
                        }
                        TunnelStatus::Stopped => log_tunnel(
                            &mut self.state,
                            LogLevel::Info,
                            if lang.is_zh() {
                                format!("隧道已停止：{label}")
                            } else {
                                format!("Tunnel stopped: {label}")
                            },
                        ),
                        TunnelStatus::Disconnected => log_tunnel(
                            &mut self.state,
                            LogLevel::Warn,
                            if lang.is_zh() {
                                format!("隧道已断开：{label}")
                            } else {
                                format!("Tunnel disconnected: {label}")
                            },
                        ),
                    }
                    if matches!(
                        status,
                        TunnelStatus::Stopped | TunnelStatus::Failed | TunnelStatus::Disconnected
                    ) {
                        self.state.clear_retired_tunnel(id);
                    }
                    if let Some(error) = error {
                        self.notify(ctx, error);
                    }
                }
                Event::SftpSession {
                    host_id,
                    connected,
                    error,
                } => {
                    let error = error.map(|error| crate::i18n::backend_error(lang, &error));
                    if connected {
                        let state = self.state.sftp_host_state_mut(host_id);
                        state.connection = SftpConnectionState::Connected;
                        state.error = None;
                    } else {
                        let state = self.state.sftp_host_state_mut(host_id);
                        state.connection = SftpConnectionState::Disconnected;
                        state.loading = false;
                        if let Some(error) = error
                            && state.error.as_deref() != Some(error.as_str())
                        {
                            state.error = Some(error.clone());
                            self.state.log_host(
                                host_id,
                                LogLevel::Error,
                                if lang.is_zh() {
                                    format!("SFTP 连接失败或已断开：{error}")
                                } else {
                                    format!("SFTP connection failed or closed: {error}")
                                },
                            );
                        }
                    }
                }
                Event::SftpListing {
                    request_id,
                    host_id,
                    path,
                    entries,
                    error,
                } => {
                    let Some(route) = self
                        .state
                        .take_sftp_listing_route(request_id, host_id, &path)
                    else {
                        continue;
                    };
                    let now = self.now();
                    let error = error.map(|error| crate::i18n::backend_error(lang, &error));
                    match route.kind {
                        SftpRequestKind::Current => {
                            if let Some(error) = error {
                                let already_logged = self
                                    .state
                                    .sftp_host_state(host_id)
                                    .and_then(|state| state.error.as_deref())
                                    == Some(error.as_str());
                                if !already_logged {
                                    self.state.log_host(
                                        host_id,
                                        LogLevel::Error,
                                        if lang.is_zh() {
                                            format!("读取远端目录失败：{error}")
                                        } else {
                                            format!("Failed to list remote directory: {error}")
                                        },
                                    );
                                }
                                let state = self.state.sftp_host_state_mut(host_id);
                                state.loading = false;
                                if state.error.as_deref() != Some(error.as_str()) {
                                    state.error = Some(error.clone());
                                }
                                self.state.sftp_cache.insert(
                                    (host_id, path.clone()),
                                    SftpDirCache {
                                        entries: Vec::new(),
                                        loaded_at: now,
                                        state: SftpDirState::Error(error),
                                    },
                                );
                            } else {
                                let state = self.state.sftp_host_state_mut(host_id);
                                state.connection = SftpConnectionState::Connected;
                                state.loading = false;
                                state.path = path.clone();
                                state.path_input = path.clone();
                                state.entries = entries.clone();
                                state.error = None;
                                self.state.sftp_cache.insert(
                                    (host_id, path),
                                    SftpDirCache {
                                        entries,
                                        loaded_at: now,
                                        state: SftpDirState::Ready,
                                    },
                                );
                            }
                        }
                        SftpRequestKind::Expand => {
                            let cache = if let Some(error) = error {
                                self.state.log_host(
                                    host_id,
                                    LogLevel::Error,
                                    if lang.is_zh() {
                                        format!("读取远端目录失败：{error}")
                                    } else {
                                        format!("Failed to list remote directory: {error}")
                                    },
                                );
                                SftpDirCache {
                                    entries: Vec::new(),
                                    loaded_at: now,
                                    state: SftpDirState::Error(error),
                                }
                            } else {
                                SftpDirCache {
                                    entries,
                                    loaded_at: now,
                                    state: SftpDirState::Ready,
                                }
                            };
                            self.state.sftp_cache.insert((host_id, path), cache);
                        }
                    }
                }
                Event::SftpText {
                    request_id,
                    host_id,
                    path,
                    result,
                } => {
                    let matches = self.state.sftp_preview.as_ref().is_some_and(|preview| {
                        preview.request_id == request_id
                            && preview.host_id == host_id
                            && preview.path == path
                    });
                    if !matches {
                        continue;
                    }
                    let next_state = match result {
                        Ok(preview) => SftpPreviewState::Ready {
                            content: preview.content,
                            truncated: preview.truncated,
                            size: preview.size,
                        },
                        Err(error) => {
                            let error = crate::i18n::backend_error(lang, &error);
                            self.state.log_host(
                                host_id,
                                LogLevel::Error,
                                if lang.is_zh() {
                                    format!("读取文件失败 {path}：{error}")
                                } else {
                                    format!("Failed to read file {path}: {error}")
                                },
                            );
                            SftpPreviewState::Error(error)
                        }
                    };
                    if let Some(preview) = self.state.sftp_preview.as_mut()
                        && preview.request_id == request_id
                    {
                        preview.state = next_state;
                    }
                }
                Event::SftpOpDone { request_id, error } => {
                    let target = self.state.sftp_op_targets.remove(&request_id);
                    let host_id = target
                        .as_ref()
                        .map(|target| target.host_id)
                        .or_else(|| self.state.panel_host().map(|host| host.id));
                    if let Some(error) = error {
                        let error = crate::i18n::backend_error(lang, &error);
                        log_scoped(
                            &mut self.state,
                            host_id,
                            LogLevel::Error,
                            if lang.is_zh() {
                                format!("SFTP 操作失败：{error}")
                            } else {
                                format!("SFTP operation failed: {error}")
                            },
                        );
                        if let Some(host_id) = host_id {
                            let state = self.state.sftp_host_state_mut(host_id);
                            state.error = Some(error.clone());
                            state.loading = false;
                        }
                        self.notify(ctx, error);
                    } else {
                        if let Some(target) = target {
                            self.state
                                .sftp_invalidate_path(target.host_id, &target.path);
                            if let Some(new_path) = target.new_path {
                                self.state.sftp_invalidate_path(target.host_id, &new_path);
                            }
                            if self.state.sftp_is_connected(target.host_id) {
                                self.sftp_list_for_host(target.host_id);
                            }
                        } else {
                            self.sftp_list_active();
                        }
                    }
                }
                Event::SftpProgress {
                    transfer_id,
                    file,
                    transferred,
                    total,
                } => {
                    if let Some(transfer) = self
                        .state
                        .sftp_transfers
                        .iter_mut()
                        .find(|transfer| transfer.id == transfer_id)
                    {
                        transfer.file = file;
                        transfer.transferred = transferred;
                        transfer.total = total;
                        transfer.status = crate::state::TransferStatus::Running;
                    }
                }
                Event::SftpDone {
                    transfer_id,
                    error,
                    summary,
                } => {
                    let upload_target = self.state.sftp_upload_targets.remove(&transfer_id);
                    let Some(transfer_index) = self
                        .state
                        .sftp_transfers
                        .iter()
                        .position(|transfer| transfer.id == transfer_id)
                    else {
                        continue;
                    };
                    let host_id = Some(self.state.sftp_transfers[transfer_index].host_id);
                    let file = self.state.sftp_transfers[transfer_index].file.clone();
                    let error = error.map(|error| crate::i18n::backend_error(lang, &error));
                    let failed = summary
                        .as_ref()
                        .map(|summary: &TransferSummary| summary.failed.clone())
                        .unwrap_or_default();
                    let skipped = summary.as_ref().map(|summary| summary.skipped).unwrap_or(0);
                    let files = summary.as_ref().map(|summary| summary.files).unwrap_or(0);
                    let transfer_error = error
                        .clone()
                        .or_else(|| (!failed.is_empty()).then(|| failed.join("; ")));
                    if let Some(transfer) = self.state.sftp_transfers.get_mut(transfer_index) {
                        transfer.status = if transfer_error.is_some() {
                            TransferStatus::Failed
                        } else {
                            TransferStatus::Done
                        };
                        transfer.error = transfer_error;
                    }
                    if let Some(error) = error {
                        log_scoped(
                            &mut self.state,
                            host_id,
                            LogLevel::Error,
                            if lang.is_zh() {
                                format!("传输失败 {file}：{error}")
                            } else {
                                format!("Transfer failed for {file}: {error}")
                            },
                        );
                        self.notify(ctx, error);
                    } else if !failed.is_empty() {
                        let detail = failed.join("; ");
                        log_scoped(
                            &mut self.state,
                            host_id,
                            LogLevel::Error,
                            if lang.is_zh() {
                                format!("传输完成但有 {} 个文件失败：{detail}", failed.len())
                            } else {
                                format!(
                                    "Transfer finished with {} failed file(s): {detail}",
                                    failed.len()
                                )
                            },
                        );
                        self.notify(
                            ctx,
                            if lang.is_zh() {
                                format!("部分文件传输失败：{detail}")
                            } else {
                                format!("Some files failed to transfer: {detail}")
                            },
                        );
                    } else {
                        let mut message = if lang.is_zh() {
                            if files > 1 {
                                format!("传输完成：{file}（{files} 个文件）")
                            } else {
                                format!("传输完成：{file}")
                            }
                        } else if files > 1 {
                            format!("Transfer complete: {file} ({files} files)")
                        } else {
                            format!("Transfer complete: {file}")
                        };
                        if skipped > 0 {
                            if lang.is_zh() {
                                message.push_str(&format!("，跳过 {skipped} 个已存在项"));
                            } else {
                                message.push_str(&format!(", skipped {skipped} existing item(s)"));
                            }
                        }
                        log_scoped(&mut self.state, host_id, LogLevel::Info, message.clone());
                        if skipped > 0 {
                            self.notify(ctx, message);
                        }
                        if let Some((host_id, remote)) = upload_target {
                            self.state.sftp_invalidate_path(host_id, &remote);
                        }
                        if let Some(host_id) = host_id
                            && self.state.sftp_is_connected(host_id)
                        {
                            self.sftp_list_for_host(host_id);
                        }
                    }
                }
                Event::ShutdownDone => {}
                Event::MonitorSample { host_id, result } => {
                    if self.monitor_host != Some(host_id) {
                        continue;
                    }
                    let entry = self.state.monitor.entry(host_id).or_default();
                    match result {
                        Ok(sample) => {
                            entry.sample = Some(sample);
                            entry.error = None;
                        }
                        Err(error) => {
                            entry.error = Some(crate::i18n::backend_error(lang, &error));
                        }
                    }
                }
                Event::UpdateChecked { request_id, result } => {
                    let Some((manual, from_dialog)) = (match &self.update {
                        UpdateUiState::Checking {
                            request_id: current,
                            manual,
                            from_dialog,
                        } if *current == request_id => Some((*manual, *from_dialog)),
                        _ => None,
                    }) else {
                        continue;
                    };
                    match result {
                        Ok(UpdateCheckOutcome::Available(release)) => {
                            let version = release.version.clone();
                            self.state.cached_update_release = Some(release.clone());
                            let _ = self.state.save();
                            self.update = UpdateUiState::Available(release);
                            if manual {
                                self.update_dialog_open = true;
                            }
                            let message = if lang.is_zh() {
                                format!("发现新版本 v{version}")
                            } else {
                                format!("New version v{version} available")
                            };
                            self.state.log(LogLevel::Info, message.clone());
                            self.notify(ctx, message);
                        }
                        Ok(UpdateCheckOutcome::UpToDate { current, latest }) => {
                            self.state.cached_update_release = None;
                            let _ = self.state.save();
                            if manual && !from_dialog {
                                self.update_dialog_open = false;
                            }
                            if manual {
                                let message = if lang.is_zh() {
                                    format!("已是最新版本（TermGate {current}）")
                                } else {
                                    format!("TermGate {current} is up to date")
                                };
                                self.state.log(LogLevel::Info, message.clone());
                                self.notify(ctx, message);
                            }
                            self.update = UpdateUiState::UpToDate { current, latest };
                        }
                        Err(error) => {
                            let message = crate::i18n::backend_error(lang, &error);
                            self.state.log(
                                LogLevel::Error,
                                if lang.is_zh() {
                                    format!("检查更新失败：{message}")
                                } else {
                                    format!("Update check failed: {message}")
                                },
                            );
                            if manual && !from_dialog {
                                self.update_dialog_open = false;
                            }
                            if manual {
                                self.notify(ctx, message.clone());
                            }
                            self.update = UpdateUiState::CheckFailed(message);
                        }
                    }
                }
                Event::UpdateDownloadProgress {
                    request_id,
                    downloaded,
                    total,
                } => {
                    if let UpdateUiState::Downloading {
                        request_id: current,
                        downloaded: current_downloaded,
                        total: current_total,
                        ..
                    } = &mut self.update
                        && *current == request_id
                    {
                        *current_downloaded = downloaded;
                        *current_total = total;
                    }
                }
                Event::UpdateDownloaded {
                    request_id,
                    result,
                    cancelled,
                } => {
                    let Some(release) = (match &self.update {
                        UpdateUiState::Downloading {
                            request_id: current,
                            release,
                            ..
                        } if *current == request_id => Some(release.clone()),
                        _ => None,
                    }) else {
                        continue;
                    };
                    if cancelled {
                        self.update = UpdateUiState::Available(release);
                        self.notify(
                            ctx,
                            lang.text("已取消下载更新", "Update download cancelled"),
                        );
                    } else {
                        match result {
                            Ok(path) => {
                                let message = lang
                                    .text(
                                        "更新包已下载并通过 SHA-256 校验",
                                        "Update downloaded and verified with SHA-256",
                                    )
                                    .to_owned();
                                self.state.log(LogLevel::Info, message.clone());
                                self.notify(ctx, message);
                                if !cfg!(target_os = "windows") {
                                    open_update_artifact(&path);
                                }
                                self.update = UpdateUiState::Downloaded { path };
                            }
                            Err(error) => {
                                let message = crate::i18n::backend_error(lang, &error);
                                self.state.log(
                                    LogLevel::Error,
                                    if lang.is_zh() {
                                        format!("下载更新失败：{message}")
                                    } else {
                                        format!("Update download failed: {message}")
                                    },
                                );
                                self.notify(ctx, message.clone());
                                self.update = UpdateUiState::DownloadFailed { release, message };
                            }
                        }
                    }
                }
                Event::Error { message } => {
                    let message = crate::i18n::backend_error(lang, &message);
                    self.state.log(LogLevel::Error, message.clone());
                    self.notify(ctx, message);
                }
            }
        }
    }

    fn schedule_reconnect(&mut self, ctx: &egui::Context, tab_id: u64, host_id: HostId) {
        if !self.state.settings.auto_reconnect {
            return;
        }
        let attempts = self.reconnects.get(&tab_id).map_or(0, |plan| plan.attempts) + 1;
        let delay = reconnect_delay(attempts);
        let now = self.now();
        self.reconnects.insert(
            tab_id,
            ReconnectPlan {
                host_id,
                attempts,
                due: Some(now + delay),
            },
        );
        if let Some(tab) = self.state.tabs.iter_mut().find(|tab| tab.id == tab_id) {
            tab.status = HostStatus::Connecting;
        }
        self.set_host_status(host_id, HostStatus::Connecting);
        let lang = self.state.settings.language;
        let alias = self
            .state
            .hosts
            .iter()
            .find(|host| host.id == host_id)
            .map(|host| host.alias.clone())
            .unwrap_or_default();
        self.state.log_host(
            host_id,
            LogLevel::Warn,
            if lang.is_zh() {
                format!(
                    "{alias} 连接断开，{} 秒后自动重连（第 {} 次）",
                    delay as u32, attempts
                )
            } else {
                format!(
                    "{alias} disconnected; reconnecting in {}s (attempt {})",
                    delay as u32, attempts
                )
            },
        );
        if let Some(buffer) = self.state.terminals.get_mut(&tab_id) {
            let message = if lang.is_zh() {
                format!(
                    "\r\n── 连接断开，{} 秒后自动重连（第 {} 次）──\r\n",
                    delay as u32, attempts
                )
            } else {
                format!(
                    "\r\n── Disconnected; reconnecting in {}s (attempt {}) ──\r\n",
                    delay as u32, attempts
                )
            };
            buffer.feed(message.as_bytes());
        }
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(delay));
    }

    fn process_reconnects(&mut self, ctx: &egui::Context) {
        if !self.state.settings.auto_reconnect {
            let plans: Vec<(u64, bool)> = self
                .reconnects
                .drain()
                .map(|(tab_id, plan)| (tab_id, plan.due.is_none()))
                .collect();
            for (tab_id, in_flight) in plans {
                if in_flight {
                    self.core.send(Command::CloseTab { tab_id });
                }
                if let Some(tab) = self.state.tabs.iter_mut().find(|tab| tab.id == tab_id) {
                    tab.status = HostStatus::Disconnected;
                    let host_id = tab.host_id;
                    self.set_host_status(host_id, HostStatus::Disconnected);
                }
            }
            return;
        }

        let now = self.now();
        let due: Vec<(u64, HostId)> = self
            .reconnects
            .iter()
            .filter_map(|(tab_id, plan)| {
                plan.due
                    .filter(|due| *due <= now)
                    .map(|_| (*tab_id, plan.host_id))
            })
            .collect();
        for (tab_id, host_id) in due {
            if !self.state.tabs.iter().any(|tab| tab.id == tab_id) {
                self.reconnects.remove(&tab_id);
                continue;
            }
            let Some(host) = self
                .state
                .hosts
                .iter()
                .find(|host| host.id == host_id)
                .cloned()
            else {
                self.reconnects.remove(&tab_id);
                continue;
            };
            if host.auth == termgate_core::model::AuthKind::Password
                && host.password.as_deref().is_none_or(str::is_empty)
            {
                self.reconnects.remove(&tab_id);
                if let Some(tab) = self.state.tabs.iter_mut().find(|tab| tab.id == tab_id) {
                    tab.status = HostStatus::Error;
                }
                self.set_host_status(host_id, HostStatus::Error);
                let message = self.state.settings.language.text(
                    "自动重连失败：没有可用密码",
                    "Auto reconnect failed: no saved password",
                );
                self.state.log_host(host_id, LogLevel::Error, message);
                self.notify(ctx, message);
                continue;
            }
            let attempts = self.reconnects.get(&tab_id).map_or(0, |plan| plan.attempts);
            if let Some(plan) = self.reconnects.get_mut(&tab_id) {
                plan.due = None;
            }
            if let Some(tab) = self.state.tabs.iter_mut().find(|tab| tab.id == tab_id) {
                tab.status = HostStatus::Connecting;
            }
            self.set_host_status(host_id, HostStatus::Connecting);
            let lang = self.state.settings.language;
            let alias = host.alias.clone();
            self.state.log_host(
                host_id,
                LogLevel::Info,
                if lang.is_zh() {
                    format!("正在重连 {alias}（第 {attempts} 次）")
                } else {
                    format!("Reconnecting to {alias} (attempt {attempts})")
                },
            );
            let jumps = self.resolved_jumps(&host);
            self.core.send(Command::Connect {
                tab_id,
                host,
                jumps,
            });
        }

        if let Some(next) = self
            .reconnects
            .values()
            .filter_map(|plan| plan.due)
            .min_by(f64::total_cmp)
        {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64((next - now).max(0.0)));
        }
    }

    fn sync_sftp_expanded(&mut self) {
        let Some(host_id) = self.state.panel_host().map(|host| host.id) else {
            return;
        };
        if !self.state.sftp_is_connected(host_id) {
            return;
        }
        let now = self.now();
        let paths: Vec<String> = self
            .state
            .sftp_expanded
            .iter()
            .filter(|(host, _)| *host == host_id)
            .map(|(_, path)| path.clone())
            .collect();
        for path in paths {
            let needs_reload = match self.state.sftp_cache.get(&(host_id, path.clone())) {
                None => true,
                Some(cache) => cache.state == SftpDirState::Ready && !cache.is_fresh(now),
            };
            if needs_reload {
                self.ensure_sftp_dir(host_id, path, now);
            }
        }
    }

    fn ensure_sftp_dir(&mut self, host_id: HostId, path: String, now: f64) {
        let fresh = self
            .state
            .sftp_cache
            .get(&(host_id, path.clone()))
            .is_some_and(|cache| cache.is_fresh(now));
        if fresh {
            return;
        }
        if matches!(
            self.state.sftp_cache.get(&(host_id, path.clone())),
            Some(cache) if cache.state == SftpDirState::Loading
        ) {
            return;
        }
        let lang = self.state.settings.language;
        let host = self
            .state
            .hosts
            .iter()
            .find(|host| host.id == host_id)
            .cloned();
        let Some(host) = host else {
            return;
        };
        let missing_password = host.auth == termgate_core::model::AuthKind::Password
            && host.password.as_deref().is_none_or(str::is_empty);
        if missing_password {
            let error = lang
                .text(
                    "需要先输入密码才能使用 SFTP",
                    "A password is required before using SFTP",
                )
                .to_owned();
            self.state.sftp_cache.insert(
                (host_id, path),
                SftpDirCache {
                    entries: Vec::new(),
                    loaded_at: now,
                    state: SftpDirState::Error(error),
                },
            );
            return;
        }
        self.state.sftp_cache.insert(
            (host_id, path.clone()),
            SftpDirCache {
                entries: Vec::new(),
                loaded_at: now,
                state: SftpDirState::Loading,
            },
        );
        self.state.sftp_requests.retain(|_, route| {
            !(route.host_id == host_id
                && route.kind == SftpRequestKind::Expand
                && route.path == path)
        });
        let request_id = self.state.next_sftp_request();
        self.state.sftp_requests.insert(
            request_id,
            SftpRequestRoute {
                host_id,
                path: path.clone(),
                kind: SftpRequestKind::Expand,
            },
        );
        self.core.send(Command::SftpList {
            request_id,
            host,
            path,
        });
    }

    fn sftp_host(&mut self, ctx: &egui::Context) -> Option<Host> {
        let host = self.state.panel_host()?.clone();
        if host.auth == termgate_core::model::AuthKind::Password
            && host.password.as_deref().is_none_or(str::is_empty)
        {
            self.notify(
                ctx,
                self.state.settings.language.text(
                    "请先在终端连接并输入密码，再使用 SFTP",
                    "Connect in the terminal and enter the password before using SFTP",
                ),
            );
            return None;
        }
        Some(host)
    }

    fn sftp_list(&mut self, host_id: HostId, path: String) {
        let Some(host) = self
            .state
            .hosts
            .iter()
            .find(|host| host.id == host_id)
            .cloned()
        else {
            return;
        };
        if host.auth == termgate_core::model::AuthKind::Password
            && host.password.as_deref().is_none_or(str::is_empty)
        {
            let error = self
                .state
                .settings
                .language
                .text(
                    "需要先输入密码才能使用 SFTP",
                    "A password is required before using SFTP",
                )
                .to_owned();
            let state = self.state.sftp_host_state_mut(host_id);
            state.loading = false;
            state.error = Some(error);
            return;
        }
        {
            let state = self.state.sftp_host_state_mut(host_id);
            state.loading = true;
            state.error = None;
        }
        self.state.sftp_requests.retain(|_, route| {
            !(route.host_id == host_id && route.kind == SftpRequestKind::Current)
        });
        let request_id = self.state.next_sftp_request();
        self.state.sftp_requests.insert(
            request_id,
            SftpRequestRoute {
                host_id,
                path: path.clone(),
                kind: SftpRequestKind::Current,
            },
        );
        self.core.send(Command::SftpList {
            request_id,
            host,
            path,
        });
    }

    fn sftp_list_for_host(&mut self, host_id: HostId) {
        let Some(path) = self
            .state
            .sftp_host_state(host_id)
            .map(|state| state.path.clone())
        else {
            return;
        };
        self.sftp_list(host_id, path);
    }

    fn sftp_list_active(&mut self) {
        if let Some(host_id) = self.state.panel_host().map(|host| host.id) {
            self.sftp_list_for_host(host_id);
        }
    }

    fn clear_sftp_expansion(&mut self, host_id: HostId) {
        self.state
            .sftp_expanded
            .retain(|(host, _)| *host != host_id);
        self.state.sftp_requests.retain(|_, route| {
            !(route.host_id == host_id && route.kind == SftpRequestKind::Expand)
        });
    }

    fn navigate_sftp_to(&mut self, host_id: HostId, raw_path: &str) {
        let trimmed = raw_path.trim();
        if trimmed.is_empty() {
            return;
        }
        let candidate = if trimmed.starts_with('/') {
            trimmed.to_owned()
        } else {
            format!("/{trimmed}")
        };
        let path = match normalize_remote_path(&candidate) {
            Ok(path) => path,
            Err(error) => {
                self.state.sftp_host_state_mut(host_id).error = Some(error.to_string());
                return;
            }
        };
        let current = self
            .state
            .sftp_host_state(host_id)
            .map(|state| state.path.clone())
            .unwrap_or_else(|| "/".into());
        if path == current {
            let state = self.state.sftp_host_state_mut(host_id);
            state.path_input = path;
            state.selected = None;
            state.dialog = None;
            return;
        }
        self.clear_sftp_expansion(host_id);
        self.state.sftp_navigate_to(host_id, path);
        self.sftp_list_for_host(host_id);
    }

    fn apply_sftp(&mut self, action: views::panel::SftpAction, ctx: &egui::Context) {
        use views::panel::SftpAction;

        match action {
            SftpAction::Connect => {
                let Some(host) = self.sftp_host(ctx) else {
                    return;
                };
                let host_id = host.id;
                self.state.sftp_disconnect_host(host_id);
                self.state.sftp_reset_for_connect(host_id);
                self.state.sftp_requests.retain(|_, route| {
                    !(route.host_id == host_id && route.kind == SftpRequestKind::Current)
                });
                let request_id = self.state.next_sftp_request();
                self.state.sftp_requests.insert(
                    request_id,
                    SftpRequestRoute {
                        host_id,
                        path: "/".into(),
                        kind: SftpRequestKind::Current,
                    },
                );
                let jumps = self.resolved_jumps(&host);
                let lang = self.state.settings.language;
                let alias = host.alias.clone();
                self.state.log_host(
                    host_id,
                    LogLevel::Info,
                    if lang.is_zh() {
                        format!("正在打开 SFTP 会话：{alias}")
                    } else {
                        format!("Opening SFTP session: {alias}")
                    },
                );
                self.core.send(Command::SftpOpen {
                    request_id,
                    host,
                    jumps,
                    path: "/".into(),
                });
            }
            SftpAction::Disconnect => {
                let Some(host) = self.state.panel_host().cloned() else {
                    return;
                };
                let host_id = host.id;
                self.core.send(Command::SftpDisconnect { host_id });
                self.state.sftp_disconnect_host(host_id);
                let lang = self.state.settings.language;
                self.state.log_host(
                    host_id,
                    LogLevel::Info,
                    if lang.is_zh() {
                        format!("已断开 SFTP 连接：{}", host.alias)
                    } else {
                        format!("Disconnected SFTP session: {}", host.alias)
                    },
                );
            }
            SftpAction::Refresh => {
                let now = self.now();
                if let Some(host_id) = self.state.panel_host().map(|host| host.id) {
                    if let Some(path) = self
                        .state
                        .sftp_host_state(host_id)
                        .map(|state| state.path.clone())
                    {
                        self.state.sftp_prune_expired_expanded(host_id, now);
                        self.state.sftp_cache.remove(&(host_id, path));
                    }
                    self.sftp_list_for_host(host_id);
                }
            }
            SftpAction::Back => {
                let Some(host_id) = self.state.panel_host().map(|host| host.id) else {
                    return;
                };
                if self.state.sftp_go_back(host_id).is_some() {
                    self.clear_sftp_expansion(host_id);
                    self.sftp_list_for_host(host_id);
                }
            }
            SftpAction::Forward => {
                let Some(host_id) = self.state.panel_host().map(|host| host.id) else {
                    return;
                };
                if self.state.sftp_go_forward(host_id).is_some() {
                    self.clear_sftp_expansion(host_id);
                    self.sftp_list_for_host(host_id);
                }
            }
            SftpAction::Navigate(path) => {
                let Some(host_id) = self.state.panel_host().map(|host| host.id) else {
                    return;
                };
                self.navigate_sftp_to(host_id, &path);
            }
            SftpAction::ToggleExpand { path } => {
                let Some(host_id) = self.state.panel_host().map(|host| host.id) else {
                    return;
                };
                let key = (host_id, path.clone());
                if self.state.sftp_expanded.contains(&key) {
                    self.state.sftp_collapse(host_id, &path);
                } else {
                    self.state.sftp_expanded.insert(key);
                    let now = self.now();
                    self.ensure_sftp_dir(host_id, path, now);
                }
            }
            SftpAction::Upload { local, remote } => {
                let Some(host) = self.sftp_host(ctx) else {
                    return;
                };
                if !self.state.sftp_is_connected(host.id) {
                    return;
                }
                let file = local
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| remote.clone());
                let transfer_id =
                    self.state
                        .add_transfer(TransferKind::Upload, file, host.id, local.clone());
                self.state.transfer_list_open = true;
                self.state
                    .sftp_upload_targets
                    .insert(transfer_id, (host.id, remote.clone()));
                self.core.send(Command::SftpUpload {
                    transfer_id,
                    host,
                    local,
                    remote,
                });
            }
            SftpAction::Download { remote, local } => {
                let Some(host) = self.sftp_host(ctx) else {
                    return;
                };
                if !self.state.sftp_is_connected(host.id) {
                    return;
                }
                let transfer_id = self.state.add_transfer(
                    TransferKind::Download,
                    remote.clone(),
                    host.id,
                    local.clone(),
                );
                self.state.transfer_list_open = true;
                self.core.send(Command::SftpDownload {
                    transfer_id,
                    host,
                    remote,
                    local,
                });
            }
            SftpAction::Mkdir(path) => {
                let Some(host) = self.sftp_host(ctx) else {
                    return;
                };
                if !self.state.sftp_is_connected(host.id) {
                    return;
                }
                let request_id = self.state.next_sftp_request();
                self.state.sftp_host_state_mut(host.id).loading = true;
                self.state.sftp_op_targets.insert(
                    request_id,
                    SftpOpTarget {
                        host_id: host.id,
                        path: path.clone(),
                        new_path: None,
                    },
                );
                self.core.send(Command::SftpMkdir {
                    request_id,
                    host,
                    path,
                });
            }
            SftpAction::Delete { path, is_dir } => {
                let Some(host) = self.sftp_host(ctx) else {
                    return;
                };
                if !self.state.sftp_is_connected(host.id) {
                    return;
                }
                let request_id = self.state.next_sftp_request();
                self.state.sftp_host_state_mut(host.id).loading = true;
                self.state.sftp_op_targets.insert(
                    request_id,
                    SftpOpTarget {
                        host_id: host.id,
                        path: path.clone(),
                        new_path: None,
                    },
                );
                self.core.send(Command::SftpRemove {
                    request_id,
                    host,
                    path,
                    is_dir,
                });
            }
            SftpAction::Rename { old, new } => {
                let Some(host) = self.sftp_host(ctx) else {
                    return;
                };
                if !self.state.sftp_is_connected(host.id) {
                    return;
                }
                let request_id = self.state.next_sftp_request();
                self.state.sftp_host_state_mut(host.id).loading = true;
                self.state.sftp_op_targets.insert(
                    request_id,
                    SftpOpTarget {
                        host_id: host.id,
                        path: old.clone(),
                        new_path: Some(new.clone()),
                    },
                );
                self.core.send(Command::SftpRename {
                    request_id,
                    host,
                    old,
                    new,
                });
            }
            SftpAction::Cancel(transfer_id) => {
                self.core.send(Command::SftpCancel { transfer_id });
            }
            SftpAction::Preview { path, name } => {
                let Some(host) = self.sftp_host(ctx) else {
                    return;
                };
                if !self.state.sftp_is_connected(host.id) {
                    return;
                }
                let host_id = host.id;
                let request_id = self.state.open_sftp_preview(host_id, path.clone(), name);
                self.core.send(Command::SftpReadText {
                    request_id,
                    host,
                    path,
                });
            }
        }
    }

    fn apply_panel_action(&mut self, action: views::panel::Action, ctx: &egui::Context) {
        if let Some(host_id) = action.retry_monitor {
            self.retry_monitor(host_id);
        }
        if let Some(id) = action.start
            && let Some(tunnel) = self
                .state
                .tunnels
                .iter()
                .find(|tunnel| tunnel.id == id)
                .cloned()
            && let Some(host) = self
                .state
                .hosts
                .iter()
                .find(|host| host.id == tunnel.host_id)
                .cloned()
        {
            let label = tunnel_label(&tunnel);
            let lang = self.state.settings.language;
            self.state.log_host(
                tunnel.host_id,
                LogLevel::Info,
                if lang.is_zh() {
                    format!("正在启动隧道：{label}")
                } else {
                    format!("Starting tunnel: {label}")
                },
            );
            self.core.send(Command::TunnelStart {
                jumps: self.resolved_jumps(&host),
                host,
                tunnel,
            });
            self.notify(
                ctx,
                self.state
                    .settings
                    .language
                    .text("正在建立隧道…", "Establishing tunnel…"),
            );
        }
        if let Some(id) = action.stop {
            self.core.send(Command::TunnelStop { id });
        }
        if let Some(id) = action.delete
            && let Some(index) = self.state.tunnels.iter().position(|tunnel| tunnel.id == id)
        {
            if self.state.tunnels[index].status == TunnelStatus::Forwarding {
                self.notify(
                    ctx,
                    self.state
                        .settings
                        .language
                        .text("请先停止隧道再删除", "Stop the tunnel before deleting"),
                );
            } else {
                let label = tunnel_label(&self.state.tunnels[index]);
                let host_id = self.state.tunnels[index].host_id;
                let lang = self.state.settings.language;
                self.state.tunnels.remove(index);
                let _ = self.state.save();
                self.state.log_host(
                    host_id,
                    LogLevel::Info,
                    if lang.is_zh() {
                        format!("已删除隧道：{label}")
                    } else {
                        format!("Deleted tunnel: {label}")
                    },
                );
                self.notify(
                    ctx,
                    self.state
                        .settings
                        .language
                        .text("已删除隧道定义", "Deleted tunnel definition"),
                );
            }
        }
        if let Some(id) = action.edit_tunnel {
            self.state.begin_edit_tunnel(id);
        }
        if let Some(sftp) = action.sftp {
            self.apply_sftp(sftp, ctx);
        }
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        let lang = self.state.settings.language;
        egui::Panel::top("topbar")
            .exact_size(scaled(60.0))
            .frame(
                Frame::default()
                    .fill(ui_panel())
                    .inner_margin(Margin::symmetric(scaled(16.0) as i8, scaled(10.0) as i8)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("◆").size(scaled(18.0)).color(ui_accent()));
                    ui.vertical(|ui| {
                        ui.add_space(2.0);
                        let title_font = FontId::proportional(scaled(16.5));
                        let title_ascent = font_ascent(ui, &title_font);
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::TOP), |ui| {
                            ui.label(
                                RichText::new("TermGate")
                                    .font(title_font)
                                    .strong()
                                    .color(ui_text()),
                            );
                            ui.add_space(18.0);
                            ui.separator();
                            ui.add_space(10.0);

                            if let Some(host) = self.state.active_host() {
                                let alias_font = FontId::proportional(scaled(12.0));
                                baseline_label(
                                    ui,
                                    title_ascent,
                                    &alias_font,
                                    RichText::new(&host.alias)
                                        .font(alias_font.clone())
                                        .color(ui_text()),
                                );
                                let chevron_font = FontId::proportional(scaled(12.0));
                                baseline_label(
                                    ui,
                                    title_ascent,
                                    &chevron_font,
                                    RichText::new("›")
                                        .font(chevron_font.clone())
                                        .color(ui_faint()),
                                );
                                let endpoint_font = FontId::monospace(scaled(10.5));
                                baseline_label(
                                    ui,
                                    title_ascent,
                                    &endpoint_font,
                                    RichText::new(host.endpoint())
                                        .font(endpoint_font.clone())
                                        .color(ui_muted()),
                                );
                                let status_font = FontId::proportional(scaled(10.0));
                                baseline_label(
                                    ui,
                                    title_ascent,
                                    &status_font,
                                    RichText::new(host_status_label(lang, host.status))
                                        .font(status_font.clone())
                                        .color(status_color(host.status)),
                                );
                            } else {
                                let font = FontId::proportional(scaled(11.0));
                                baseline_label(
                                    ui,
                                    title_ascent,
                                    &font,
                                    RichText::new(lang.text("未选择会话", "No session selected"))
                                        .font(font.clone())
                                        .color(ui_faint()),
                                );
                            }
                        });
                        ui.label(
                            RichText::new("SSH WORKSPACE")
                                .size(scaled(8.5))
                                .color(ui_faint())
                                .extra_letter_spacing(1.4),
                        );
                    });

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_sized(
                                [scaled(64.0), scaled(30.0)],
                                egui::Button::new(
                                    RichText::new(lang.text("设置", "Settings")).size(scaled(11.5)),
                                ),
                            )
                            .clicked()
                        {
                            if self.settings_draft.is_none() {
                                self.settings_draft = Some(self.state.settings.clone());
                            }
                            self.settings_open = true;
                        }
                        let transfers_open = self.state.transfer_list_open;
                        let transfers_text =
                            RichText::new(lang.text("传输", "Transfers")).size(scaled(11.5));
                        let mut transfers_button = egui::Button::new(transfers_text);
                        if transfers_open {
                            transfers_button = transfers_button.fill(ui_accent_soft());
                        }
                        if ui
                            .add_sized([scaled(64.0), scaled(30.0)], transfers_button)
                            .on_hover_text(
                                lang.text("查看上传与下载记录", "View upload and download history"),
                            )
                            .clicked()
                        {
                            self.state.transfer_list_open = !transfers_open;
                        }
                        if ui
                            .add_sized(
                                [scaled(64.0), scaled(30.0)],
                                egui::Button::new(
                                    RichText::new(lang.text("分组", "Groups")).size(scaled(11.5)),
                                ),
                            )
                            .clicked()
                        {
                            self.group_manager.open = true;
                        }
                        let logs_open = self.state.logs_open;
                        let logs_text = RichText::new(lang.text("日志", "Logs")).size(scaled(11.5));
                        let mut logs_button = egui::Button::new(logs_text);
                        if logs_open {
                            logs_button = logs_button.fill(ui_accent_soft());
                        }
                        if ui
                            .add_sized([scaled(64.0), scaled(30.0)], logs_button)
                            .clicked()
                        {
                            self.state.logs_open = !logs_open;
                        }
                        if let Some(release) = self.state.cached_update_release.clone() {
                            let label = if lang.is_zh() {
                                format!("更新 v{}", release.version)
                            } else {
                                format!("Update v{}", release.version)
                            };
                            if ui
                                .add_sized(
                                    [scaled(96.0), scaled(30.0)],
                                    egui::Button::new(
                                        RichText::new(label).size(scaled(11.0)).color(ui_text()),
                                    )
                                    .fill(ui_accent_soft())
                                    .stroke(Stroke::new(1.0, ui_accent().gamma_multiply(0.5))),
                                )
                                .on_hover_text(lang.text(
                                    "发现新版本，点击查看更新",
                                    "New version available; click to open updates",
                                ))
                                .clicked()
                            {
                                self.update_dialog_open = true;
                            }
                        }
                    });
                });
            });
    }

    fn left_panel(&mut self, ui: &mut egui::Ui) {
        let lang = self.state.settings.language;
        if !self.state.left_open {
            egui::Panel::left("hosts-rail")
                .exact_size(scaled(34.0))
                .frame(
                    Frame::default()
                        .fill(ui_panel())
                        .inner_margin(Margin::symmetric(4, 8)),
                )
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.add_space(2.0);
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("»").size(scaled(15.0)).color(ui_muted()),
                                )
                                .frame(false),
                            )
                            .on_hover_text(lang.text("展开主机面板", "Show host panel"))
                            .clicked()
                        {
                            self.state.left_open = true;
                        }
                    });
                });
            return;
        }
        egui::Panel::left("hosts-panel")
            .resizable(true)
            .default_size(scaled(272.0))
            .min_size(scaled(230.0))
            .max_size(scaled(360.0))
            .frame(
                Frame::default()
                    .fill(ui_panel())
                    .inner_margin(Margin::symmetric(12, 10)),
            )
            .show(ui, |ui| {
                let action = views::hosts::show(ui, &mut self.state);
                if action.new_host {
                    self.host_form =
                        Some(views::host_form::HostForm::new(self.state.groups.clone()));
                }
                if let Some(host_id) = action.select_host {
                    self.state.select_host(host_id);
                }
                if let Some(host_id) = action.open_host {
                    self.connect_host(host_id);
                }
                if let Some(host_id) = action.disconnect_host {
                    self.disconnect_host(host_id);
                }
                if let Some(host_id) = action.edit_host
                    && let Some(host) = self.state.hosts.iter().find(|host| host.id == host_id)
                {
                    self.host_form = Some(views::host_form::HostForm::from_host(
                        host,
                        self.state.groups.clone(),
                    ));
                }
                if let Some(host_id) = action.delete_host {
                    self.pending_delete = Some(host_id);
                }
            });
    }

    fn right_panel(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let lang = self.state.settings.language;
        if !self.state.right_open {
            egui::Panel::right("session-rail")
                .exact_size(scaled(34.0))
                .frame(
                    Frame::default()
                        .fill(ui_panel())
                        .inner_margin(Margin::symmetric(4, 8)),
                )
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.add_space(2.0);
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("«").size(scaled(15.0)).color(ui_muted()),
                                )
                                .frame(false),
                            )
                            .on_hover_text(lang.text("展开会话面板", "Show session panel"))
                            .clicked()
                        {
                            self.state.right_open = true;
                        }
                    });
                });
            return;
        }
        let action = egui::Panel::right("session-panel")
            .resizable(true)
            .default_size(scaled(348.0))
            .min_size(scaled(300.0))
            .max_size(scaled(500.0))
            .frame(
                Frame::default()
                    .fill(ui_panel())
                    .inner_margin(Margin::symmetric(12, 10)),
            )
            .show(ui, |ui| views::panel::show(ui, &mut self.state))
            .inner;
        self.apply_panel_action(action, ctx);
    }

    fn central(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(
                Frame::default()
                    .fill(ui_bg())
                    .inner_margin(Margin::symmetric(14, 12)),
            )
            .show(ui, |ui| {
                let action = views::terminal::show(ui, &mut self.state);
                if let Some(tab_id) = action.close_tab {
                    self.request_close_tab(tab_id);
                }
                if let Some((tab_id, bytes)) = action.input {
                    self.core.send(Command::Input { tab_id, bytes });
                }
                if let Some((tab_id, cols, rows)) = action.resize {
                    self.core.send(Command::Resize { tab_id, cols, rows });
                }
                if action.new_host {
                    self.host_form = Some(views::host_form::HostForm::new_with_hosts(
                        self.state.groups.clone(),
                        self.state.hosts.clone(),
                    ));
                }
            });
    }

    fn transfer_sidebar(&mut self, ctx: &egui::Context, allow_outside_close: bool) {
        if !self.state.transfer_list_open {
            return;
        }
        let lang = self.state.settings.language;
        let transfers = self.state.sftp_transfers.clone();
        let hosts = self.state.hosts.clone();
        let screen = ctx.input(|input| input.content_rect());
        let width = scaled(380.0).min((screen.width() - 24.0).max(240.0));
        let mut close = false;
        let mut clear_all = false;
        let mut delete_id = None;
        let mut open_path: Option<PathBuf> = None;

        let sidebar = egui::Area::new(egui::Id::unique("transfer-list-sidebar"))
            .order(egui::Order::Foreground)
            .anchor(Align2::RIGHT_TOP, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                Frame::default()
                    .fill(ui_panel())
                    .stroke(Stroke::new(1.0, ui_border()))
                    .inner_margin(Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        ui.set_width(width);
                        ui.set_min_height((screen.height() - 20.0).max(120.0));
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(lang.text("传输列表", "Transfers"))
                                    .size(scaled(12.5))
                                    .strong()
                                    .color(ui_text()),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("»")
                                                    .size(scaled(14.0))
                                                    .color(ui_faint()),
                                            )
                                            .frame(false),
                                        )
                                        .on_hover_text(
                                            lang.text("关闭传输列表", "Close transfer list"),
                                        )
                                        .clicked()
                                    {
                                        close = true;
                                    }
                                    if !transfers.is_empty()
                                        && ui
                                            .button(
                                                RichText::new(lang.text("清除全部", "Clear all"))
                                                    .size(scaled(9.5))
                                                    .color(ui_red()),
                                            )
                                            .clicked()
                                    {
                                        clear_all = true;
                                    }
                                },
                            );
                        });
                        ui.separator();

                        if transfers.is_empty() {
                            ui.add_space(28.0);
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new(lang.text(
                                        "暂无上传或下载记录",
                                        "No upload or download history yet",
                                    ))
                                    .size(scaled(11.0))
                                    .color(ui_faint()),
                                );
                            });
                            return;
                        }

                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .max_height((screen.height() - 90.0).max(160.0))
                            .show(ui, |ui| {
                                for transfer in transfers.iter().rev() {
                                    let host_alias = hosts
                                        .iter()
                                        .find(|host| host.id == transfer.host_id)
                                        .map(|host| host.alias.clone())
                                        .unwrap_or_default();
                                    Frame::default()
                                        .fill(ui_panel_2())
                                        .stroke(Stroke::new(1.0, ui_border()))
                                        .corner_radius(6.0)
                                        .inner_margin(Margin::symmetric(10, 8))
                                        .outer_margin(Margin::symmetric(0, 3))
                                        .show(ui, |ui| {
                                            let (arrow, kind_label, arrow_color) = match transfer
                                                .kind
                                            {
                                                TransferKind::Upload => {
                                                    ("↑", lang.text("上传", "Upload"), ui_yellow())
                                                }
                                                TransferKind::Download => (
                                                    "↓",
                                                    lang.text("下载", "Download"),
                                                    ui_accent(),
                                                ),
                                            };
                                            ui.horizontal(|ui| {
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        let (status_text, status_color) =
                                                            match transfer.status {
                                                                TransferStatus::Running => {
                                                                    let percent =
                                                                        if transfer.total > 0 {
                                                                            ((transfer.transferred
                                                                                as f64
                                                                                / transfer.total
                                                                                    as f64)
                                                                                * 100.0)
                                                                                .clamp(0.0, 100.0)
                                                                                .floor()
                                                                                as u32
                                                                        } else {
                                                                            0
                                                                        };
                                                                    (
                                                                        format!("{percent}%"),
                                                                        ui_accent(),
                                                                    )
                                                                }
                                                                TransferStatus::Done => {
                                                                    let text = match transfer.kind {
                                                                        TransferKind::Upload => {
                                                                            lang.text(
                                                                                "上传成功",
                                                                                "Upload complete",
                                                                            )
                                                                        }
                                                                        TransferKind::Download => {
                                                                            lang.text(
                                                                                "下载成功",
                                                                                "Download complete",
                                                                            )
                                                                        }
                                                                    };
                                                                    (text.to_owned(), ui_green())
                                                                }
                                                                TransferStatus::Failed => {
                                                                    let text = match transfer.kind {
                                                                        TransferKind::Upload => {
                                                                            lang.text(
                                                                                "上传失败",
                                                                                "Upload failed",
                                                                            )
                                                                        }
                                                                        TransferKind::Download => {
                                                                            lang.text(
                                                                                "下载失败",
                                                                                "Download failed",
                                                                            )
                                                                        }
                                                                    };
                                                                    (text.to_owned(), ui_red())
                                                                }
                                                            };
                                                        ui.label(
                                                            RichText::new(status_text)
                                                                .size(scaled(9.5))
                                                                .color(status_color),
                                                        );
                                                        ui.with_layout(
                                                            egui::Layout::left_to_right(
                                                                egui::Align::Center,
                                                            ),
                                                            |ui| {
                                                                ui.label(
                                                                    RichText::new(arrow)
                                                                        .size(scaled(12.0))
                                                                        .color(arrow_color),
                                                                );
                                                                ui.label(
                                                                    RichText::new(kind_label)
                                                                        .size(scaled(9.0))
                                                                        .color(ui_faint()),
                                                                );
                                                                ui.add(
                                                                    egui::Label::new(
                                                                        RichText::new(
                                                                            transfer.display_name(),
                                                                        )
                                                                        .size(scaled(11.0))
                                                                        .strong()
                                                                        .color(ui_text()),
                                                                    )
                                                                    .truncate(),
                                                                );
                                                            },
                                                        );
                                                    },
                                                );
                                            });
                                            ui.horizontal(|ui| {
                                                if !host_alias.is_empty() {
                                                    ui.label(
                                                        RichText::new(format!("{host_alias} ·"))
                                                            .size(scaled(9.5))
                                                            .color(ui_muted()),
                                                    );
                                                }
                                                let location =
                                                    transfer.local_path.display().to_string();
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(location.clone())
                                                            .size(scaled(9.5))
                                                            .color(ui_faint()),
                                                    )
                                                    .truncate(),
                                                )
                                                .on_hover_text(location);
                                            });
                                            if let Some(error) = &transfer.error {
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(error.as_str())
                                                            .size(scaled(9.5))
                                                            .color(ui_red()),
                                                    )
                                                    .truncate(),
                                                )
                                                .on_hover_text(error);
                                            }
                                            ui.horizontal(|ui| {
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        if ui
                                                            .button(
                                                                RichText::new(
                                                                    lang.text("删除", "Delete"),
                                                                )
                                                                .size(scaled(9.5))
                                                                .color(ui_red()),
                                                            )
                                                            .clicked()
                                                        {
                                                            delete_id = Some(transfer.id);
                                                        }
                                                        if ui
                                                            .button(
                                                                RichText::new(lang.text(
                                                                    "打开位置",
                                                                    "Open location",
                                                                ))
                                                                .size(scaled(9.5)),
                                                            )
                                                            .clicked()
                                                        {
                                                            open_path =
                                                                Some(transfer.local_path.clone());
                                                        }
                                                    },
                                                );
                                            });
                                        });
                                }
                            });
                    });
            });

        if allow_outside_close
            && ctx.input(|input| {
                input.pointer.any_click()
                    && input
                        .pointer
                        .interact_pos()
                        .is_some_and(|pos| !sidebar.response.rect.contains(pos))
            })
        {
            close = true;
        }
        if close {
            self.state.transfer_list_open = false;
        }
        if clear_all {
            for transfer in self.state.clear_transfers() {
                if transfer.status == TransferStatus::Running {
                    self.core.send(Command::SftpCancel {
                        transfer_id: transfer.id,
                    });
                }
                if transfer.kind == TransferKind::Upload {
                    self.state.sftp_upload_targets.remove(&transfer.id);
                }
            }
        }
        if let Some(id) = delete_id {
            let running =
                self.state.sftp_transfers.iter().any(|transfer| {
                    transfer.id == id && transfer.status == TransferStatus::Running
                });
            if running {
                self.core.send(Command::SftpCancel { transfer_id: id });
            }
            if let Some(removed) = self.state.remove_transfer(id)
                && removed.kind == TransferKind::Upload
            {
                self.state.sftp_upload_targets.remove(&id);
            }
        }
        if let Some(path) = open_path {
            reveal_in_explorer(&path);
        }
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        let lang = self.state.settings.language;
        egui::Panel::bottom("statusbar")
            .exact_size(scaled(27.0))
            .frame(
                Frame::default()
                    .fill(ui_panel())
                    .inner_margin(Margin::symmetric(14, 4)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if let Some(host) = self.state.active_host() {
                        ui.label(
                            RichText::new("●")
                                .size(scaled(8.0))
                                .color(status_color(host.status)),
                        );
                        ui.label(
                            RichText::new(format!(
                                "{}  {}",
                                host_status_label(lang, host.status),
                                host.alias
                            ))
                            .size(scaled(10.0))
                            .color(ui_muted()),
                        );
                        ui.add_space(12.0);
                        ui.label(
                            RichText::new(if lang.is_zh() {
                                format!("{} 个标签", self.state.tabs.len())
                            } else {
                                format!(
                                    "{} {}",
                                    self.state.tabs.len(),
                                    if self.state.tabs.len() == 1 {
                                        "tab"
                                    } else {
                                        "tabs"
                                    }
                                )
                            })
                            .size(scaled(10.0))
                            .color(ui_faint()),
                        );
                    } else {
                        ui.label(
                            RichText::new(lang.text("就绪", "Ready"))
                                .size(scaled(10.0))
                                .color(ui_faint()),
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!(
                                "TermGate {} · egui 0.38",
                                env!("CARGO_PKG_VERSION")
                            ))
                            .size(scaled(9.5))
                            .color(ui_faint()),
                        );
                        ui.label(RichText::new("UTF-8").size(scaled(9.5)).color(ui_faint()));
                        ui.label(
                            RichText::new("xterm-256color")
                                .size(scaled(9.5))
                                .color(ui_faint()),
                        );
                    });
                });
            });
    }

    fn log_panel(&mut self, ui: &mut egui::Ui) {
        if !self.state.logs_open {
            return;
        }
        egui::Panel::bottom("log-panel")
            .resizable(true)
            .default_size(scaled(180.0))
            .min_size(scaled(80.0))
            .max_size(scaled(420.0))
            .frame(
                Frame::default()
                    .fill(ui_panel())
                    .inner_margin(Margin::symmetric(14, 8)),
            )
            .show(ui, |ui| views::panel::all_logs(ui, &mut self.state));
    }

    fn dialogs(
        &mut self,
        ctx: &egui::Context,
        settings_was_open: bool,
        groups_was_open: bool,
        preview_was_open: bool,
    ) {
        let lang = self.state.settings.language;
        let action = self
            .host_form
            .as_mut()
            .and_then(|form| form.show(ctx, lang));
        if let Some(action) = action {
            match action {
                views::host_form::Action::Save(mut host) => {
                    if host.id == 0 {
                        host.id = self.state.next_host_id();
                    }
                    let alias = host.alias.clone();
                    let host_id = host.id;
                    self.state.upsert_host(host);
                    let _ = self.state.save();
                    self.state.remember_secrets(host_id);
                    self.notify(
                        ctx,
                        if lang.is_zh() {
                            format!("已保存主机 {alias}")
                        } else {
                            format!("Saved host {alias}")
                        },
                    );
                }
                views::host_form::Action::Connect(host) => {
                    self.pending_connect = None;
                    self.pending_connect_host = None;
                    self.connect_once(host);
                }
                views::host_form::Action::Cancel => {}
            }
            self.host_form = None;
        }

        let password_action = self
            .password_prompt
            .as_mut()
            .and_then(|prompt| prompt.show(ctx, lang));
        if let Some(action) = password_action {
            match action {
                views::password::Action::Submit(host_id, password) => {
                    self.password_prompt = None;
                    self.pending_connect = None;
                    if let Some(mut host) = self.pending_connect_host.take() {
                        host.password = Some(password);
                        self.start_connect_with_host(host);
                    } else {
                        if let Some(host) =
                            self.state.hosts.iter_mut().find(|host| host.id == host_id)
                        {
                            host.password = Some(password);
                        }
                        self.connect_host(host_id);
                    }
                }
                views::password::Action::Cancel => {
                    self.password_prompt = None;
                    self.pending_connect = None;
                    self.pending_connect_host = None;
                }
            }
        }

        self.delete_confirmation(ctx);
        self.close_tab_confirmation(ctx);
        self.group_manager_dialog(ctx, groups_was_open);

        if self.settings_open {
            if self.settings_draft.is_none() {
                self.settings_draft = Some(self.state.settings.clone());
            }
            let action = {
                let draft = self
                    .settings_draft
                    .as_mut()
                    .expect("settings draft initialized above");
                views::settings::show(ctx, &mut self.settings_open, draft, lang, settings_was_open)
            };
            match action {
                views::settings::Action::Apply => {
                    if let Some(draft) = self.settings_draft.take() {
                        self.apply_settings_draft(ctx, draft);
                    }
                    self.settings_open = false;
                }
                views::settings::Action::ApplyOnly => {
                    if let Some(draft) = self.settings_draft.as_ref().cloned() {
                        self.apply_settings_draft(ctx, draft);
                    }
                }
                views::settings::Action::Cancel => {
                    self.settings_draft = None;
                    self.settings_open = false;
                }
                views::settings::Action::CheckUpdates => {
                    self.start_update_check(true);
                }
                views::settings::Action::None => {
                    if !self.settings_open {
                        self.settings_draft = None;
                    }
                }
            }
        }

        self.update_dialog(ctx);
        views::sftp_preview::show(ctx, &mut self.state, preview_was_open);

        if let Some(toast) = &self.toast {
            let now = self.now();
            if now - toast.created > 3.2 {
                self.toast = None;
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(120));
                egui::Area::new(egui::Id::unique("toast-area"))
                    .order(egui::Order::Foreground)
                    .anchor(Align2::RIGHT_BOTTOM, vec2(-22.0, -44.0))
                    .show(ctx, |ui| {
                        Frame::default()
                            .fill(ui_panel_2())
                            .stroke(Stroke::new(1.0, ui_border()))
                            .corner_radius(8.0)
                            .inner_margin(Margin::symmetric(14, 9))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(&toast.text)
                                        .size(scaled(11.5))
                                        .color(ui_text()),
                                );
                            });
                    });
            }
        }
    }

    fn update_dialog(&mut self, ctx: &egui::Context) {
        if !self.update_dialog_open {
            return;
        }
        let lang = self.state.settings.language;
        if matches!(self.update, UpdateUiState::Checking { manual: true, .. }) {
            self.update_check_progress_modal(ctx, lang);
            return;
        }
        let mut open = true;
        let mut action: Option<UpdateDialogAction> = None;
        egui::Window::new(lang.text("软件更新", "Software update"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(scaled(460.0))
            .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.add_space(2.0);
                match &self.update {
                    UpdateUiState::Idle => {
                        ui.label(
                            RichText::new(lang.text(
                                "尚未检查更新",
                                "No update check has been run yet",
                            ))
                            .size(scaled(11.5))
                            .color(ui_muted()),
                        );
                        ui.add_space(8.0);
                        if ui
                            .add_sized(
                                [scaled(110.0), scaled(28.0)],
                                egui::Button::new(
                                    RichText::new(lang.text("检查更新", "Check for updates"))
                                        .size(scaled(11.0)),
                                )
                                .fill(ui_accent_soft()),
                            )
                            .clicked()
                        {
                            action = Some(UpdateDialogAction::Check);
                        }
                    }
                    UpdateUiState::Checking { .. } => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(
                                RichText::new(lang.text(
                                    "正在检查更新…",
                                    "Checking for updates…",
                                ))
                                .size(scaled(11.5))
                                .color(ui_muted()),
                            );
                        });
                    }
                    UpdateUiState::Available(release) => {
                        ui.label(
                            RichText::new(if lang.is_zh() {
                                format!(
                                    "发现新版本 v{}（当前 v{}）",
                                    release.version,
                                    env!("CARGO_PKG_VERSION")
                                )
                            } else {
                                format!(
                                    "New version v{} (current v{})",
                                    release.version,
                                    env!("CARGO_PKG_VERSION")
                                )
                            })
                            .size(scaled(12.5))
                            .color(ui_text()),
                        );
                        match &release.asset {
                            Some(asset) => {
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new(if lang.is_zh() {
                                        format!("安装包：{}", asset.name)
                                    } else {
                                        format!("Installer: {}", asset.name)
                                    })
                                    .size(scaled(10.5))
                                    .color(ui_muted()),
                                );
                                if release.checksums_url.is_none() {
                                    ui.label(
                                        RichText::new(lang.text(
                                            "缺少校验文件，无法下载安装",
                                            "Checksum file is missing; download is disabled",
                                        ))
                                        .size(scaled(10.0))
                                        .color(ui_red()),
                                    );
                                } else if cfg!(target_os = "windows") {
                                    ui.label(
                                        RichText::new(lang.text(
                                            "下载并校验 SHA-256 后，将退出应用并启动安装程序。",
                                            "After download and SHA-256 verification, the app exits and launches the installer.",
                                        ))
                                        .size(scaled(10.0))
                                        .color(ui_faint()),
                                    );
                                } else {
                                    ui.label(
                                        RichText::new(lang.text(
                                            "下载并校验 SHA-256 后，将打开安装包/所在目录，请手动完成安装。",
                                            "After download and SHA-256 verification, the installer or its folder opens for manual installation.",
                                        ))
                                        .size(scaled(10.0))
                                        .color(ui_faint()),
                                    );
                                }
                            }
                            None => {
                                ui.label(
                                    RichText::new(lang.text(
                                        "当前平台没有可用的安装包",
                                        "No installer package for this platform",
                                    ))
                                    .size(scaled(10.5))
                                    .color(ui_red()),
                                );
                            }
                        }
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(lang.text("升级内容：", "What's new:"))
                                .size(scaled(11.0))
                                .color(ui_text()),
                        );
                        ui.add_space(2.0);
                        if release.notes.trim().is_empty() {
                            ui.label(
                                RichText::new(lang.text(
                                    "暂无升级说明",
                                    "No release notes",
                                ))
                                .size(scaled(10.0))
                                .color(ui_faint()),
                            );
                        } else {
                            egui::ScrollArea::vertical()
                                .max_height(scaled(150.0))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(release.notes.trim())
                                            .size(scaled(10.0))
                                            .color(ui_muted()),
                                    );
                                });
                        }
                        ui.add_space(8.0);
                        let can_download =
                            release.asset.is_some() && release.checksums_url.is_some();
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(
                                    can_download,
                                    egui::Button::new(
                                        RichText::new(lang.text(
                                            "立即升级",
                                            "Upgrade now",
                                        ))
                                        .size(scaled(11.5))
                                        .color(ui_text()),
                                    )
                                    .fill(ui_accent_soft()),
                                )
                                .clicked()
                            {
                                action = Some(UpdateDialogAction::Download);
                            }
                            if ui
                                .add_sized(
                                    [scaled(80.0), scaled(28.0)],
                                    egui::Button::new(
                                        RichText::new(lang.text("稍后", "Later"))
                                            .size(scaled(11.0)),
                                    ),
                                )
                                .clicked()
                            {
                                action = Some(UpdateDialogAction::Dismiss);
                            }
                        });
                    }
                    UpdateUiState::UpToDate { current, latest } => {
                        ui.label(
                            RichText::new(if lang.is_zh() {
                                format!(
                                    "已是最新版本（TermGate {current}，最新 v{latest}）"
                                )
                            } else {
                                format!("TermGate {current} is up to date (latest v{latest})")
                            })
                            .size(scaled(11.5))
                            .color(ui_green()),
                        );
                        ui.add_space(8.0);
                        if ui
                            .add_sized(
                                [scaled(100.0), scaled(28.0)],
                                egui::Button::new(
                                    RichText::new(lang.text("检查更新", "Check for updates"))
                                        .size(scaled(11.0)),
                                ),
                            )
                            .clicked()
                        {
                            action = Some(UpdateDialogAction::Check);
                        }
                    }
                    UpdateUiState::CheckFailed(message) => {
                        ui.label(
                            RichText::new(message)
                                .size(scaled(11.0))
                                .color(ui_red()),
                        );
                        ui.add_space(8.0);
                        if ui
                            .add_sized(
                                [scaled(100.0), scaled(28.0)],
                                egui::Button::new(
                                    RichText::new(lang.text("重试", "Retry")).size(scaled(11.0)),
                                ),
                            )
                            .clicked()
                        {
                            action = Some(UpdateDialogAction::Check);
                        }
                    }
                    UpdateUiState::Downloading {
                        downloaded, total, ..
                    } => {
                        let fraction = if *total > 0 {
                            (*downloaded as f32 / *total as f32).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        ui.label(
                            RichText::new(if lang.is_zh() {
                                format!(
                                    "正在下载更新：{} / {}",
                                    human_update_size(*downloaded),
                                    human_update_size(*total)
                                )
                            } else {
                                format!(
                                    "Downloading update: {} / {}",
                                    human_update_size(*downloaded),
                                    human_update_size(*total)
                                )
                            })
                            .size(scaled(11.0))
                            .color(ui_muted()),
                        );
                        ui.add(egui::ProgressBar::new(fraction).show_percentage());
                        ui.add_space(8.0);
                        if ui
                            .add_sized(
                                [scaled(86.0), scaled(28.0)],
                                egui::Button::new(
                                    RichText::new(lang.text("取消", "Cancel")).size(scaled(11.0)),
                                ),
                            )
                            .clicked()
                        {
                            action = Some(UpdateDialogAction::CancelDownload);
                        }
                    }
                    UpdateUiState::DownloadFailed { message, .. } => {
                        ui.label(RichText::new(message).size(scaled(11.0)).color(ui_red()));
                        ui.add_space(8.0);
                        if ui
                            .add_sized(
                                [scaled(120.0), scaled(28.0)],
                                egui::Button::new(
                                    RichText::new(lang.text("重试下载", "Retry download"))
                                        .size(scaled(11.0))
                                        .color(ui_text()),
                                )
                                .fill(ui_accent_soft()),
                            )
                            .clicked()
                        {
                            action = Some(UpdateDialogAction::Download);
                        }
                    }
                    UpdateUiState::Downloaded { path } => {
                        if cfg!(target_os = "windows") {
                            ui.label(
                                RichText::new(lang.text(
                                    "更新包已下载并通过 SHA-256 校验。点击「安装并退出」将关闭应用并启动安装程序。",
                                    "The update was downloaded and verified. Click \"Install and exit\" to close the app and launch the installer.",
                                ))
                                .size(scaled(11.0))
                                .color(ui_text()),
                            );
                        } else {
                            ui.label(
                                RichText::new(lang.text(
                                    "更新包已下载并通过 SHA-256 校验，已打开安装包/所在目录；请手动完成安装。",
                                    "The update was downloaded and verified; the installer or its folder has been opened. Finish installation manually.",
                                ))
                                .size(scaled(11.0))
                                .color(ui_text()),
                            );
                        }
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(path.display().to_string())
                                .size(scaled(9.5))
                                .color(ui_faint()),
                        );
                        ui.add_space(8.0);
                        if cfg!(target_os = "windows") {
                            if ui
                                .add_sized(
                                    [scaled(120.0), scaled(30.0)],
                                    egui::Button::new(
                                        RichText::new(lang.text(
                                            "安装并退出",
                                            "Install and exit",
                                        ))
                                        .size(scaled(11.5))
                                        .color(ui_text()),
                                    )
                                    .fill(ui_accent_soft()),
                                )
                                .clicked()
                            {
                                action = Some(UpdateDialogAction::InstallAndExit);
                            }
                        } else if ui
                            .add_sized(
                                [scaled(140.0), scaled(30.0)],
                                egui::Button::new(
                                    RichText::new(lang.text(
                                        "打开安装包/位置",
                                        "Open installer / folder",
                                    ))
                                    .size(scaled(11.5))
                                    .color(ui_text()),
                                )
                                .fill(ui_accent_soft()),
                            )
                            .clicked()
                        {
                            action = Some(UpdateDialogAction::OpenLocation);
                        }
                    }
                }
            });
        if !open {
            self.update_dialog_open = false;
        }
        match action {
            Some(UpdateDialogAction::Check) => self.start_update_check(true),
            Some(UpdateDialogAction::Download) => match self.update.clone() {
                UpdateUiState::Available(release)
                | UpdateUiState::DownloadFailed { release, .. } => {
                    self.start_update_download(release);
                }
                _ => {}
            },
            Some(UpdateDialogAction::Dismiss) => {
                self.update_dialog_open = false;
            }
            Some(UpdateDialogAction::CancelDownload) => {
                if let UpdateUiState::Downloading { request_id, .. } = self.update {
                    self.core.send(Command::UpdateCancel { request_id });
                }
            }
            Some(UpdateDialogAction::InstallAndExit) => {
                if let UpdateUiState::Downloaded { path } = self.update.clone() {
                    match launch_installer_after_exit(&path) {
                        Ok(()) => {
                            let _ = self.state.save();
                            self.update_dialog_open = false;
                            self.exiting = true;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        Err(error) => {
                            self.state.log(
                                LogLevel::Error,
                                if lang.is_zh() {
                                    format!("启动安装程序失败：{error}")
                                } else {
                                    format!("Failed to launch installer: {error}")
                                },
                            );
                            self.notify(ctx, error);
                        }
                    }
                }
            }
            Some(UpdateDialogAction::OpenLocation) => {
                if let UpdateUiState::Downloaded { path } = self.update.clone() {
                    open_update_artifact(&path);
                }
            }
            None => {}
        }
    }

    fn update_check_progress_modal(&mut self, ctx: &egui::Context, lang: crate::i18n::Language) {
        let mut close_clicked = false;
        let modal = egui::Modal::new(egui::Id::unique("update-check-progress-modal"))
            .frame(
                Frame::default()
                    .fill(ui_panel_2())
                    .stroke(Stroke::new(1.0, ui_border()))
                    .corner_radius(10.0)
                    .inner_margin(Margin::symmetric(20, 16)),
            )
            .show(ctx, |ui| {
                ui.set_width(scaled(300.0));
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(lang.text("检查更新", "Checking for updates"))
                            .size(scaled(13.0))
                            .color(ui_text()),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .button(RichText::new("✕").size(scaled(12.0)).color(ui_muted()))
                            .clicked()
                        {
                            close_clicked = true;
                        }
                    });
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(
                        RichText::new(lang.text("正在检查更新…", "Checking for updates…"))
                            .size(scaled(11.5))
                            .color(ui_muted()),
                    );
                });
                ui.add_space(12.0);
                if ui
                    .add_sized(
                        [scaled(84.0), scaled(28.0)],
                        egui::Button::new(
                            RichText::new(lang.text("取消", "Cancel")).size(scaled(11.0)),
                        ),
                    )
                    .clicked()
                {
                    close_clicked = true;
                }
            });
        if close_clicked || modal.should_close() {
            self.cancel_update_check();
            self.notify(ctx, lang.text("已取消检查更新", "Update check cancelled"));
        }
    }
}

fn human_update_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

fn reveal_in_explorer(path: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        if path.is_dir() {
            let _ = std::process::Command::new("explorer.exe").arg(path).spawn();
        } else if path.is_file() {
            let mut command = std::process::Command::new("explorer.exe");
            command.raw_arg(format!("/select,\"{}\"", path.display()));
            let _ = command.spawn();
        } else if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty() && parent.is_dir())
        {
            let _ = std::process::Command::new("explorer.exe")
                .arg(parent)
                .spawn();
        }
    }
    #[cfg(target_os = "macos")]
    {
        let target = if path.is_dir() {
            path
        } else {
            path.parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .unwrap_or(path)
        };
        let _ = std::process::Command::new("open").arg(target).spawn();
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        let target = if path.is_dir() {
            path
        } else {
            path.parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .unwrap_or(path)
        };
        let _ = std::process::Command::new("xdg-open").arg(target).spawn();
    }
}

fn open_update_artifact(path: &Path) {
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(path).spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let target = path.parent().unwrap_or(path);
        let _ = std::process::Command::new("xdg-open").arg(target).spawn();
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = path;
    }
}

#[cfg(windows)]
fn installer_launcher_script(pid: u32, path: &Path) -> String {
    let installer = path
        .display()
        .to_string()
        .replace('%', "%%")
        .replace('"', "");
    format!(
        "@echo off\r\n\
         setlocal\r\n\
         set \"TG_PID={pid}\"\r\n\
         set \"TG_TRIES=0\"\r\n\
         :wait\r\n\
         tasklist /FI \"PID eq %TG_PID%\" /NH 2>nul | find \".exe\" >nul\r\n\
         if errorlevel 1 goto launch\r\n\
         set /a TG_TRIES+=1\r\n\
         if %TG_TRIES% GEQ 60 goto launch\r\n\
         ping -n 2 127.0.0.1 >nul\r\n\
         goto wait\r\n\
         :launch\r\n\
         start \"\" \"{installer}\"\r\n"
    )
}

#[cfg(windows)]
fn launch_installer_after_exit(path: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

    let dir = std::env::temp_dir().join("termgate-updates");
    std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    let script_path = dir.join("launch-installer.cmd");
    std::fs::write(
        &script_path,
        installer_launcher_script(std::process::id(), path),
    )
    .map_err(|error| error.to_string())?;
    let cmd = std::env::var_os("ComSpec").unwrap_or_else(|| "cmd.exe".into());
    std::process::Command::new(cmd)
        .current_dir(&dir)
        .args(["/C", "launch-installer.cmd"])
        .creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP)
        .spawn()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[cfg(not(windows))]
fn launch_installer_after_exit(path: &Path) -> Result<(), String> {
    open_update_artifact(path);
    Ok(())
}

fn font_ascent(ui: &egui::Ui, font: &FontId) -> f32 {
    let galley = ui
        .painter()
        .layout_no_wrap("W".to_owned(), font.clone(), egui::Color32::WHITE);
    galley
        .rows
        .first()
        .and_then(|row| row.glyphs.first().map(|glyph| row.pos.y + glyph.pos.y))
        .unwrap_or_else(|| galley.size().y * 0.8)
}

fn baseline_label(ui: &mut egui::Ui, baseline_ascent: f32, font: &FontId, text: egui::RichText) {
    let pad = (baseline_ascent - font_ascent(ui, font)).max(0.0);
    ui.vertical(|ui| {
        ui.add_space(pad);
        ui.label(text);
    });
}

fn tunnel_label(tunnel: &Tunnel) -> String {
    if tunnel.name.trim().is_empty() {
        format!(
            "127.0.0.1:{} → {}:{}",
            tunnel.local_port, tunnel.remote_host, tunnel.remote_port
        )
    } else {
        tunnel.name.trim().to_owned()
    }
}

fn close_tab_requires_confirmation(status: HostStatus) -> bool {
    matches!(status, HostStatus::Connecting | HostStatus::Connected)
}

fn reconnect_delay(attempts: u32) -> f64 {
    match attempts {
        0 | 1 => 2.0,
        2 => 5.0,
        3 => 10.0,
        _ => 30.0,
    }
}

impl eframe::App for TermGateApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.tray.set_zh(self.state.settings.language.is_zh());
        if self.tray.take_exit_request() {
            self.exiting = true;
        }
        if self.tray.take_show_request() {
            self.hidden_to_tray = false;
            self.set_background(false);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            ctx.request_repaint();
        }
        if self.exiting {
            if !self.exit_close_sent {
                self.exit_close_sent = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                ctx.request_repaint();
            }
            return;
        }
        if self.tray.supported() && ctx.input(|input| input.viewport().close_requested()) {
            self.hidden_to_tray = true;
            self.set_background(true);
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            return;
        }
        let minimized = ctx
            .input(|input| input.viewport().minimized.unwrap_or(false));
        self.set_background(self.hidden_to_tray || minimized);

        self.handle_events(ctx);
        self.process_reconnects(ctx);
        self.sync_sftp_expanded();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let transfer_list_was_open = self.state.transfer_list_open;
        let settings_was_open = self.settings_open;
        let groups_was_open = self.group_manager.open;
        let preview_was_open = self.state.sftp_preview.is_some();
        let update_modal_active = self.update_check_modal_active();

        if !update_modal_active {
            if ctx.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::N)) {
                self.host_form = Some(views::host_form::HostForm::new(self.state.groups.clone()));
            }
            if ctx.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::G)) {
                self.group_manager.open = true;
            }
        }

        self.top_bar(ui);
        self.status_bar(ui);
        self.log_panel(ui);
        self.left_panel(ui);
        self.right_panel(ui, &ctx);
        self.central(ui);
        self.transfer_sidebar(&ctx, transfer_list_was_open);
        self.dialogs(&ctx, settings_was_open, groups_was_open, preview_was_open);
        self.sync_monitor_target();
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.tray.remove();
        self.core.shutdown();
    }
}

#[allow(dead_code)]
fn _host(_: Host) {}

#[cfg(test)]
mod tests {
    use super::{close_tab_requires_confirmation, reconnect_delay};
    use termgate_core::model::HostStatus;

    #[test]
    fn reconnect_uses_backoff() {
        assert_eq!(reconnect_delay(1), 2.0);
        assert_eq!(reconnect_delay(2), 5.0);
        assert_eq!(reconnect_delay(3), 10.0);
        assert_eq!(reconnect_delay(4), 30.0);
        assert_eq!(reconnect_delay(99), 30.0);
    }

    #[test]
    fn close_confirmation_only_for_active_connections() {
        assert!(close_tab_requires_confirmation(HostStatus::Connected));
        assert!(close_tab_requires_confirmation(HostStatus::Connecting));
        assert!(!close_tab_requires_confirmation(HostStatus::Disconnected));
        assert!(!close_tab_requires_confirmation(HostStatus::Error));
    }
}
