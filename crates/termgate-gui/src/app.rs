use std::collections::HashMap;
use std::sync::Arc;

use eframe::egui::{self, Align2, FontId, Frame, Margin, RichText, Stroke, vec2};
use termgate_core::model::{Host, HostId, HostStatus, Tunnel, TunnelStatus};
use termgate_core::runtime::{self, Command, CoreHandle, Event};

use crate::i18n::host_status_label;
use crate::mock::LogLevel;
use crate::state::{AppState, UiSettings, status_color};
use crate::theme::*;
use crate::views;

pub struct TermGateApp {
    state: AppState,
    core: CoreHandle,
    host_form: Option<views::host_form::HostForm>,
    group_manager: views::groups::GroupManager,
    password_prompt: Option<views::password::PasswordPrompt>,
    pending_connect: Option<HostId>,
    pending_delete: Option<HostId>,
    settings_open: bool,
    settings_draft: Option<UiSettings>,
    reconnects: HashMap<u64, ReconnectPlan>,
    toast: Option<Toast>,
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
        let mut app = Self {
            state: AppState::load(),
            core,
            host_form: None,
            group_manager: views::groups::GroupManager::default(),
            password_prompt: None,
            pending_connect: None,
            pending_delete: None,
            settings_open: false,
            settings_draft: None,
            reconnects: HashMap::new(),
            toast: None,
        };
        crate::theme::apply_font_size(ctx, app.state.settings.font_size);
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

    fn notify(&mut self, ctx: &egui::Context, text: impl Into<String>) {
        self.toast = Some(Toast {
            text: text.into(),
            created: ctx.input(|input| input.time),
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
        if host.auth == termgate_core::model::AuthKind::Password
            && host.password.as_deref().is_none_or(str::is_empty)
        {
            self.pending_connect = Some(host_id);
            self.password_prompt = Some(views::password::PasswordPrompt::new(host_id, host.alias));
            return;
        }
        self.start_connect(host_id);
    }

    fn start_connect(&mut self, host_id: HostId) {
        let Some(tab_id) = self.state.open_host(host_id) else {
            return;
        };
        self.reconnects.remove(&tab_id);
        let Some(host) = self
            .state
            .hosts
            .iter()
            .find(|host| host.id == host_id)
            .cloned()
        else {
            return;
        };
        if let Some(tab) = self.state.tabs.iter_mut().find(|tab| tab.id == tab_id) {
            tab.status = HostStatus::Connecting;
        }
        if let Some(host) = self.state.hosts.iter_mut().find(|host| host.id == host_id) {
            host.status = HostStatus::Connecting;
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
        self.state
            .terminals
            .insert(tab_id, crate::state::TerminalBuffer::new(100, 30));
        self.core.send(Command::Connect { tab_id, host });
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
                    .color(TEXT),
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
                        YELLOW,
                    )
                } else {
                    (
                        lang.text(
                            "该主机的终端标签和隧道会被关闭，主机配置会从 SQLite 删除。",
                            "Its terminal tabs and tunnels will be closed, and the host will be removed from SQLite.",
                        )
                        .to_owned(),
                        MUTED,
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
                                        .color(TEXT),
                                )
                                .fill(RED.gamma_multiply(0.75)),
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

    fn group_manager_dialog(&mut self, ctx: &egui::Context) {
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
            Some(views::groups::Action::Delete(name)) => match self.state.delete_group(&name, lang) {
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
                    let log_tunnel =
                        |state: &mut AppState, level: LogLevel, message: String| {
                            match &tunnel_log_host {
                                Some((host_id, alias)) => state.log_host_with_alias(
                                    *host_id,
                                    alias.clone(),
                                    level,
                                    message,
                                ),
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
                        TunnelStatus::Stopped
                            | TunnelStatus::Failed
                            | TunnelStatus::Disconnected
                    ) {
                        self.state.clear_retired_tunnel(id);
                    }
                    if let Some(error) = error {
                        self.notify(ctx, error);
                    }
                }
                Event::SftpListing {
                    request_id,
                    host_id,
                    path,
                    entries,
                    error,
                } => {
                    if request_id == self.state.sftp_last_request
                        && self.state.active_host().map(|host| host.id) == Some(host_id)
                    {
                        self.state.sftp_loading = false;
                        if error.is_none() {
                            self.state.sftp_entries = entries;
                            self.state.sftp_path = path;
                        }
                        if let Some(error) = &error {
                            let error = crate::i18n::backend_error(lang, error);
                            self.state.log_host(
                                host_id,
                                LogLevel::Error,
                                if lang.is_zh() {
                                    format!("读取远端目录失败：{error}")
                                } else {
                                    format!("Failed to list remote directory: {error}")
                                },
                            );
                            self.state.sftp_error = Some(error);
                        } else {
                            self.state.sftp_error = None;
                        }
                    }
                }
                Event::SftpOpDone { request_id, error } => {
                    let _ = request_id;
                    let host_id = self
                        .state
                        .sftp_host
                        .or_else(|| self.state.active_host().map(|host| host.id));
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
                        self.state.sftp_error = Some(error.clone());
                        self.notify(ctx, error);
                    } else {
                        self.sftp_list_active();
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
                Event::SftpDone { transfer_id, error } => {
                    let host_id = self
                        .state
                        .sftp_transfers
                        .iter()
                        .find(|transfer| transfer.id == transfer_id)
                        .map(|transfer| transfer.host_id);
                    let file = self
                        .state
                        .sftp_transfers
                        .iter()
                        .find(|transfer| transfer.id == transfer_id)
                        .map(|transfer| transfer.file.clone())
                        .unwrap_or_default();
                    if let Some(transfer) = self
                        .state
                        .sftp_transfers
                        .iter_mut()
                        .find(|transfer| transfer.id == transfer_id)
                    {
                        transfer.status = if error.is_some() {
                            crate::state::TransferStatus::Failed
                        } else {
                            crate::state::TransferStatus::Done
                        };
                        transfer.error = error
                            .as_deref()
                            .map(|error| crate::i18n::backend_error(lang, error));
                    }
                    if let Some(error) = error {
                        let error = crate::i18n::backend_error(lang, &error);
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
                    } else {
                        log_scoped(
                            &mut self.state,
                            host_id,
                            LogLevel::Info,
                            if lang.is_zh() {
                                format!("传输完成：{file}")
                            } else {
                                format!("Transfer complete: {file}")
                            },
                        );
                        self.sftp_list_active();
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
        let now = ctx.input(|input| input.time);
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

        let now = ctx.input(|input| input.time);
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
            self.core.send(Command::Connect { tab_id, host });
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

    fn sync_sftp(&mut self) {
        let active = self.state.active_host().map(|host| host.id);
        if self.state.sftp_host.is_some() && self.state.sftp_host != active {
            self.state.sftp_host = None;
            self.state.sftp_path = "/".into();
            self.state.sftp_entries.clear();
            self.state.sftp_selected = None;
            self.state.sftp_confirm_delete = None;
            self.state.sftp_error = None;
            self.state.sftp_loading = false;
        }
    }

    fn sftp_host(&mut self, ctx: &egui::Context) -> Option<Host> {
        let host = self.state.active_host()?.clone();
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
        let request_id = self.state.next_sftp_request();
        self.state.sftp_loading = true;
        self.state.sftp_error = None;
        self.state.sftp_host = Some(host_id);
        let Some(host) = self
            .state
            .hosts
            .iter()
            .find(|host| host.id == host_id)
            .cloned()
        else {
            self.state.sftp_loading = false;
            return;
        };
        if host.auth == termgate_core::model::AuthKind::Password
            && host.password.as_deref().is_none_or(str::is_empty)
        {
            self.state.sftp_loading = false;
            self.state.sftp_error = Some(
                self.state
                    .settings
                    .language
                    .text(
                        "需要先输入密码才能使用 SFTP",
                        "A password is required before using SFTP",
                    )
                    .into(),
            );
            return;
        }
        self.core.send(Command::SftpList {
            request_id,
            host,
            path,
        });
    }

    fn sftp_list_active(&mut self) {
        let Some(host_id) = self.state.active_host().map(|host| host.id) else {
            return;
        };
        let path = self.state.sftp_path.clone();
        self.sftp_list(host_id, path);
    }

    fn apply_sftp(&mut self, action: views::panel::SftpAction, ctx: &egui::Context) {
        use views::panel::SftpAction;

        match action {
            SftpAction::Connect => {
                let Some(host) = self.sftp_host(ctx) else {
                    return;
                };
                self.state.sftp_host = Some(host.id);
                self.state.sftp_path = "/".into();
                self.state.sftp_entries.clear();
                self.state.sftp_selected = None;
                self.state.sftp_error = None;
                let lang = self.state.settings.language;
                let alias = host.alias.clone();
                self.state.log_host(
                    host.id,
                    LogLevel::Info,
                    if lang.is_zh() {
                        format!("正在打开 SFTP 会话：{alias}")
                    } else {
                        format!("Opening SFTP session: {alias}")
                    },
                );
                self.sftp_list(host.id, "/".into());
            }
            SftpAction::Refresh => self.sftp_list_active(),
            SftpAction::Navigate(path) => {
                self.state.sftp_path = path;
                self.state.sftp_selected = None;
                self.state.sftp_confirm_delete = None;
                self.sftp_list_active();
            }
            SftpAction::Upload { local, remote } => {
                let Some(host) = self.sftp_host(ctx) else {
                    return;
                };
                let file = local
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| remote.clone());
                let transfer_id = self.state.add_transfer(file, host.id);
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
                let transfer_id = self.state.add_transfer(remote.clone(), host.id);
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
                let request_id = self.state.next_sftp_request();
                self.state.sftp_loading = true;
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
                let request_id = self.state.next_sftp_request();
                self.state.sftp_loading = true;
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
                let request_id = self.state.next_sftp_request();
                self.state.sftp_loading = true;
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
        }
    }

    fn apply_panel_action(&mut self, action: views::panel::Action, ctx: &egui::Context) {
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
            self.core.send(Command::TunnelStart { host, tunnel });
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
                    .fill(PANEL)
                    .inner_margin(Margin::symmetric(scaled(16.0) as i8, scaled(10.0) as i8)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("◆").size(scaled(18.0)).color(ACCENT));
                    ui.vertical(|ui| {
                        ui.add_space(2.0);
                        let title_font = FontId::proportional(scaled(16.5));
                        let title_ascent = font_ascent(ui, &title_font);
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::TOP), |ui| {
                            ui.label(
                                RichText::new("TermGate")
                                    .font(title_font)
                                    .strong()
                                    .color(TEXT),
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
                                        .color(TEXT),
                                );
                                let chevron_font = FontId::proportional(scaled(12.0));
                                baseline_label(
                                    ui,
                                    title_ascent,
                                    &chevron_font,
                                    RichText::new("›").font(chevron_font.clone()).color(FAINT),
                                );
                                let endpoint_font = FontId::monospace(scaled(10.5));
                                baseline_label(
                                    ui,
                                    title_ascent,
                                    &endpoint_font,
                                    RichText::new(host.endpoint())
                                        .font(endpoint_font.clone())
                                        .color(MUTED),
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
                                        .color(FAINT),
                                );
                            }
                        });
                        ui.label(
                            RichText::new("SSH WORKSPACE")
                                .size(scaled(8.5))
                                .color(FAINT)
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
                        if ui
                            .add_sized(
                                [scaled(84.0), scaled(30.0)],
                                egui::Button::new(
                                    RichText::new(lang.text("分组管理", "Groups"))
                                        .size(scaled(11.5)),
                                ),
                            )
                            .clicked()
                        {
                            self.group_manager.open = true;
                        }
                        let logs_open = self.state.logs_open;
                        let logs_text =
                            RichText::new(lang.text("日志", "Logs")).size(scaled(11.5));
                        let mut logs_button = egui::Button::new(logs_text);
                        if logs_open {
                            logs_button = logs_button.fill(ACCENT_SOFT);
                        }
                        if ui
                            .add_sized([scaled(64.0), scaled(30.0)], logs_button)
                            .clicked()
                        {
                            self.state.logs_open = !logs_open;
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
                        .fill(PANEL)
                        .inner_margin(Margin::symmetric(4, 8)),
                )
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.add_space(2.0);
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("»").size(scaled(15.0)).color(MUTED),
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
                    .fill(PANEL)
                    .inner_margin(Margin::symmetric(12, 10)),
            )
            .show(ui, |ui| {
                let action = views::hosts::show(ui, &mut self.state);
                if action.new_host {
                    self.host_form =
                        Some(views::host_form::HostForm::new(self.state.groups.clone()));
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
                        .fill(PANEL)
                        .inner_margin(Margin::symmetric(4, 8)),
                )
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.add_space(2.0);
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("«").size(scaled(15.0)).color(MUTED),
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
                    .fill(PANEL)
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
                    .fill(BG)
                    .inner_margin(Margin::symmetric(14, 12)),
            )
            .show(ui, |ui| {
                let action = views::terminal::show(ui, &mut self.state);
                if let Some(tab_id) = action.close_tab {
                    self.reconnects.remove(&tab_id);
                    self.state.close_tab(tab_id);
                    self.core.send(Command::CloseTab { tab_id });
                }
                if let Some((tab_id, bytes)) = action.input {
                    self.core.send(Command::Input { tab_id, bytes });
                }
                if let Some((tab_id, cols, rows)) = action.resize {
                    self.core.send(Command::Resize { tab_id, cols, rows });
                }
                if action.new_host {
                    if let Some(host) = self
                        .state
                        .hosts
                        .iter()
                        .find(|host| !self.state.tabs.iter().any(|tab| tab.host_id == host.id))
                    {
                        let host_id = host.id;
                        self.connect_host(host_id);
                    } else {
                        self.host_form =
                            Some(views::host_form::HostForm::new(self.state.groups.clone()));
                    }
                }
            });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        let lang = self.state.settings.language;
        egui::Panel::bottom("statusbar")
            .exact_size(scaled(27.0))
            .frame(
                Frame::default()
                    .fill(PANEL)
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
                            .color(MUTED),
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
                            .color(FAINT),
                        );
                    } else {
                        ui.label(
                            RichText::new(lang.text("就绪", "Ready"))
                                .size(scaled(10.0))
                                .color(FAINT),
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new("TermGate 0.1.0 · egui 0.38")
                                .size(scaled(9.5))
                                .color(FAINT),
                        );
                        ui.label(RichText::new("UTF-8").size(scaled(9.5)).color(FAINT));
                        ui.label(
                            RichText::new("xterm-256color")
                                .size(scaled(9.5))
                                .color(FAINT),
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
                    .fill(PANEL)
                    .inner_margin(Margin::symmetric(14, 8)),
            )
            .show(ui, |ui| views::panel::all_logs(ui, &mut self.state));
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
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
                    if let Some(host) = self.state.hosts.iter_mut().find(|host| host.id == host_id)
                    {
                        host.password = Some(password);
                    }
                    self.password_prompt = None;
                    self.pending_connect = None;
                    self.start_connect(host_id);
                }
                views::password::Action::Cancel => {
                    self.password_prompt = None;
                    self.pending_connect = None;
                }
            }
        }

        self.delete_confirmation(ctx);
        self.group_manager_dialog(ctx);

        if self.settings_open {
            if self.settings_draft.is_none() {
                self.settings_draft = Some(self.state.settings.clone());
            }
            let action = {
                let draft = self
                    .settings_draft
                    .as_mut()
                    .expect("settings draft initialized above");
                views::settings::show(ctx, &mut self.settings_open, draft, lang)
            };
            match action {
                views::settings::Action::Apply => {
                    if let Some(draft) = self.settings_draft.take() {
                        let font_size = draft.font_size;
                        self.state.settings = draft;
                        crate::theme::apply_font_size(ctx, font_size);
                        let _ = self.state.save();
                    }
                    self.settings_open = false;
                }
                views::settings::Action::Cancel => {
                    self.settings_draft = None;
                    self.settings_open = false;
                }
                views::settings::Action::None => {
                    if !self.settings_open {
                        self.settings_draft = None;
                    }
                }
            }
        }

        if let Some(toast) = &self.toast {
            let now = ctx.input(|input| input.time);
            if now - toast.created > 3.2 {
                self.toast = None;
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(120));
                egui::Area::new(egui::Id::unique("toast-area"))
                    .order(egui::Order::Foreground)
                    .anchor(Align2::RIGHT_BOTTOM, vec2(-22.0, -44.0))
                    .show(ctx, |ui| {
                        Frame::default()
                            .fill(PANEL_2)
                            .stroke(Stroke::new(1.0, BORDER))
                            .corner_radius(8.0)
                            .inner_margin(Margin::symmetric(14, 9))
                            .show(ui, |ui| {
                                ui.label(RichText::new(&toast.text).size(scaled(11.5)).color(TEXT));
                            });
                    });
            }
        }
    }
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

fn reconnect_delay(attempts: u32) -> f64 {
    match attempts {
        0 | 1 => 2.0,
        2 => 5.0,
        3 => 10.0,
        _ => 30.0,
    }
}

impl eframe::App for TermGateApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        self.handle_events(&ctx);
        self.process_reconnects(&ctx);
        self.sync_sftp();

        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::N)) {
            self.host_form = Some(views::host_form::HostForm::new(self.state.groups.clone()));
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::G)) {
            self.group_manager.open = true;
        }

        self.top_bar(ui);
        self.status_bar(ui);
        self.log_panel(ui);
        self.left_panel(ui);
        self.right_panel(ui, &ctx);
        self.central(ui);
        self.dialogs(&ctx);
    }
}

#[allow(dead_code)]
fn _host(_: Host) {}

#[cfg(test)]
mod tests {
    use super::reconnect_delay;

    #[test]
    fn reconnect_uses_backoff() {
        assert_eq!(reconnect_delay(1), 2.0);
        assert_eq!(reconnect_delay(2), 5.0);
        assert_eq!(reconnect_delay(3), 10.0);
        assert_eq!(reconnect_delay(4), 30.0);
        assert_eq!(reconnect_delay(99), 30.0);
    }
}
