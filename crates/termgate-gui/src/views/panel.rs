use std::path::PathBuf;

use eframe::egui::{self, RichText, ScrollArea, vec2};
use termgate_core::model::{Host, HostId, Tunnel, TunnelStatus};
use termgate_core::sftp::RemoteEntry;

use crate::i18n::{Language, auth_label, group_label, host_status_label, tunnel_status_label};
use crate::mock::{LogEntry, LogLevel};
use crate::state::{AppState, RightTab, SftpDirState, TransferStatus, sftp_parent_path};
use crate::theme::*;

#[derive(Default)]
pub struct Action {
    pub start: Option<u64>,
    pub stop: Option<u64>,
    pub delete: Option<u64>,
    pub edit_tunnel: Option<u64>,
    pub sftp: Option<SftpAction>,
}

pub enum SftpAction {
    Connect,
    Refresh,
    Navigate(String),
    ToggleExpand { path: String },
    Upload { local: PathBuf, remote: String },
    Download { remote: String, local: PathBuf },
    Mkdir(String),
    Delete { path: String, is_dir: bool },
    Rename { old: String, new: String },
    Cancel(u64),
}

pub fn show(ui: &mut egui::Ui, state: &mut AppState) -> Action {
    let mut action = Action::default();
    let host = state.panel_host().cloned();
    let lang = state.settings.language;

    ui.horizontal(|ui| {
        ui.label(
            RichText::new(lang.text("会话面板", "Session panel"))
                .size(scaled(11.0))
                .strong()
                .color(ui_muted()),
        );
        if let Some(host) = &host {
            ui.label(
                RichText::new(&host.alias)
                    .size(scaled(10.5))
                    .color(ui_accent()),
            );
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add(
                    egui::Button::new(RichText::new("»").size(scaled(14.0)).color(ui_faint()))
                        .frame(false),
                )
                .on_hover_text(lang.text("隐藏会话面板", "Hide session panel"))
                .clicked()
            {
                state.right_open = false;
            }
        });
    });
    ui.add_space(4.0);

    ui.horizontal(|ui| {
        for tab in RightTab::ALL {
            let selected = state.right_tab == tab;
            let text = RichText::new(tab.label(lang))
                .size(scaled(11.5))
                .color(if selected { ui_text() } else { ui_faint() });
            if ui
                .add(egui::Button::new(text).frame(false).fill(if selected {
                    ui_accent_soft()
                } else {
                    egui::Color32::TRANSPARENT
                }))
                .clicked()
            {
                state.right_tab = tab;
            }
        }
    });
    ui.separator();

    match state.right_tab {
        RightTab::Sftp => sftp(ui, state, host.as_ref(), &mut action),
        RightTab::Tunnels => tunnels(ui, state, host.as_ref(), &mut action),
        RightTab::Logs => logs(ui, state),
        RightTab::Info => info(ui, host.as_ref(), lang),
    }
    action
}

fn refresh_button(ui: &mut egui::Ui, lang: Language) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(24.0, 24.0), egui::Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, 6.0, ui_panel_2());
    }
    let color = if response.hovered() {
        ui_text()
    } else {
        ui_muted()
    };
    let stroke = egui::Stroke::new(1.5, color);
    let center = rect.center();
    let radius = 6.0;
    let start = -0.55_f32;
    let sweep = 4.9_f32;
    let points: Vec<egui::Pos2> = (0..=32)
        .map(|index| {
            let angle = start + sweep * (index as f32 / 32.0);
            center + vec2(angle.cos(), angle.sin()) * radius
        })
        .collect();
    ui.painter().add(egui::Shape::line(points, stroke));

    let end = start + sweep;
    let tip = center + vec2(end.cos(), end.sin()) * radius;
    let tangent = vec2(-end.sin(), end.cos());
    let normal = vec2(end.cos(), end.sin());
    let back = tip - tangent * 4.0;
    ui.painter()
        .line_segment([back + normal * 3.0, tip], stroke);
    ui.painter()
        .line_segment([back - normal * 3.0, tip], stroke);

    response.on_hover_text(lang.text("刷新", "Refresh"))
}

fn sftp(ui: &mut egui::Ui, state: &mut AppState, host: Option<&Host>, action: &mut Action) {
    let lang = state.settings.language;
    let Some(host) = host else {
        empty(
            ui,
            lang.text(
                "在左侧单击主机后查看远端文件",
                "Click a host on the left to browse remote files",
            ),
        );
        return;
    };

    if state.sftp_host != Some(host.id) {
        ui.add_space(28.0);
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new(lang.text("SFTP 未连接", "SFTP not connected"))
                    .size(scaled(12.0))
                    .color(ui_muted()),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new(lang.text(
                    "SFTP 不会自动连接；手动连接后才建立文件传输会话。",
                    "SFTP does not connect automatically; click connect to open a file transfer session.",
                ))
                .size(scaled(9.5))
                .color(ui_faint()),
            );
            ui.add_space(10.0);
            if ui
                .add_sized(
                    [110.0, 30.0],
                    egui::Button::new(
                        RichText::new(lang.text("连接 SFTP", "Connect SFTP"))
                            .size(scaled(11.5))
                            .color(ui_text()),
                    )
                    .fill(ui_accent_soft()),
                )
                .clicked()
            {
                action.sftp = Some(SftpAction::Connect);
            }
        });
        return;
    }

    ui.add_space(4.0);
    ui.horizontal(|ui| {
        if ui
            .add(egui::Button::new(RichText::new("..").size(scaled(12.0))).frame(false))
            .on_hover_text(lang.text("上级目录", "Parent directory"))
            .clicked()
        {
            action.sftp = Some(SftpAction::Navigate(parent_remote(&state.sftp_path)));
        }
        ui.add(
            egui::TextEdit::singleline(&mut state.sftp_path)
                .desired_width(ui.available_width() - 32.0)
                .font(egui::FontId::monospace(scaled(11.0)))
                .margin(vec2(6.0, 4.0)),
        );
        if refresh_button(ui, lang).clicked() {
            action.sftp = Some(SftpAction::Refresh);
        }
    });

    ui.add_space(4.0);
    ui.horizontal(|ui| {
        if ui
            .button(RichText::new(lang.text("上传文件", "Upload file")).size(scaled(10.5)))
            .clicked()
            && let Some(local) = rfd::FileDialog::new().pick_file()
            && let Some(name) = local.file_name()
        {
            let remote = join_remote(&state.sftp_path, &name.to_string_lossy());
            action.sftp = Some(SftpAction::Upload { local, remote });
        }
        if ui
            .button(RichText::new(lang.text("上传目录", "Upload folder")).size(scaled(10.5)))
            .clicked()
            && let Some(local) = rfd::FileDialog::new().pick_folder()
            && let Some(name) = local.file_name()
        {
            let remote = join_remote(&state.sftp_path, &name.to_string_lossy());
            action.sftp = Some(SftpAction::Upload { local, remote });
        }
        if ui
            .button(RichText::new(lang.text("下载", "Download")).size(scaled(10.5)))
            .clicked()
            && let Some(selected) = state.sftp_selected.clone()
            && let Some(entry) = state.sftp_entry_by_path(host.id, &selected)
            && !entry.is_dir
            && let Some(name) = selected.rsplit('/').next()
            && let Some(local) = rfd::FileDialog::new().set_file_name(name).save_file()
        {
            action.sftp = Some(SftpAction::Download {
                remote: selected,
                local,
            });
        }
    });

    ui.add_space(2.0);
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut state.sftp_name)
                .hint_text(lang.text("名称", "Name"))
                .desired_width(100.0),
        );
        if ui
            .button(RichText::new(lang.text("新建目录", "New folder")).size(scaled(10.5)))
            .clicked()
            && !state.sftp_name.trim().is_empty()
        {
            action.sftp = Some(SftpAction::Mkdir(join_remote(
                &state.sftp_path,
                state.sftp_name.trim(),
            )));
            state.sftp_name.clear();
        }
        if ui
            .button(RichText::new(lang.text("重命名", "Rename")).size(scaled(10.5)))
            .clicked()
            && let Some(selected) = state.sftp_selected.clone()
            && !state.sftp_name.trim().is_empty()
        {
            let parent = sftp_parent_path(&selected);
            action.sftp = Some(SftpAction::Rename {
                old: selected,
                new: join_remote(&parent, state.sftp_name.trim()),
            });
            state.sftp_name.clear();
        }
        if ui
            .button(
                RichText::new(lang.text("删除", "Delete"))
                    .size(scaled(10.5))
                    .color(ui_faint()),
            )
            .clicked()
            && let Some(selected) = state.sftp_selected.clone()
            && let Some(entry) = state.sftp_entry_by_path(host.id, &selected)
        {
            state.sftp_confirm_delete = Some((selected, entry.is_dir));
        }
    });

    if let Some((path, is_dir)) = state.sftp_confirm_delete.clone() {
        ui.horizontal(|ui| {
            let name = path.rsplit('/').next().unwrap_or(&path);
            ui.label(
                RichText::new(if lang.is_zh() {
                    format!("确认删除 {name}？")
                } else {
                    format!("Delete {name}?")
                })
                .size(scaled(10.0))
                .color(ui_yellow()),
            );
            if ui
                .button(
                    RichText::new(lang.text("确认", "Confirm"))
                        .size(scaled(10.0))
                        .color(ui_red()),
                )
                .clicked()
            {
                action.sftp = Some(SftpAction::Delete { path, is_dir });
                state.sftp_confirm_delete = None;
            }
            if ui
                .button(RichText::new(lang.text("取消", "Cancel")).size(scaled(10.0)))
                .clicked()
            {
                state.sftp_confirm_delete = None;
            }
        });
    }

    if state.sftp_loading {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(
                RichText::new(lang.text("读取远端目录…", "Reading remote directory…"))
                    .size(scaled(10.0))
                    .color(ui_muted()),
            );
        });
    }
    if let Some(error) = &state.sftp_error {
        ui.label(RichText::new(error).size(scaled(10.0)).color(ui_red()));
    }

    ui.add_space(4.0);
    egui::Grid::new("sftp-head")
        .num_columns(3)
        .spacing([8.0, 4.0])
        .show(ui, |ui| {
            ui.label(
                RichText::new(lang.text("名称", "Name"))
                    .size(scaled(9.5))
                    .color(ui_faint()),
            );
            ui.label(
                RichText::new(lang.text("大小", "Size"))
                    .size(scaled(9.5))
                    .color(ui_faint()),
            );
            ui.label(
                RichText::new(lang.text("修改时间", "Modified"))
                    .size(scaled(9.5))
                    .color(ui_faint()),
            );
            ui.end_row();
        });
    ui.separator();

    let entries = state.sftp_entries.clone();
    let host_id = host.id;
    let now = ui.ctx().input(|input| input.time);
    let mut rows = Vec::new();
    build_sftp_rows(state, host_id, &entries, 0, now, &mut rows);
    ScrollArea::vertical()
        .auto_shrink([false, false])
        .max_height((ui.available_height() - 96.0).max(100.0))
        .show(ui, |ui| {
            if rows.is_empty() && !state.sftp_loading {
                ui.add_space(8.0);
                ui.label(
                    RichText::new(lang.text("目录为空", "Directory is empty"))
                        .size(scaled(10.5))
                        .color(ui_faint()),
                );
            }
            for row in rows {
                let depth = row.depth;
                let expanded = row.expanded;
                match row.kind {
                    SftpTreeKind::Entry(entry) => {
                        let selected = state.sftp_selected.as_deref() == Some(entry.path.as_str());
                        ui.push_id(("sftp-entry", entry.path.clone()), |ui| {
                            let response = ui
                                .horizontal(|ui| {
                                    let indent = depth as f32 * 14.0;
                                    if indent > 0.0 {
                                        ui.add_space(indent);
                                    }
                                    if entry.is_dir {
                                        let icon = if expanded { "▾" } else { "▸" };
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new(icon).size(scaled(11.0)).color(
                                                        if expanded {
                                                            ui_accent()
                                                        } else {
                                                            ui_muted()
                                                        },
                                                    ),
                                                )
                                                .frame(false)
                                                .min_size(vec2(16.0, 16.0)),
                                            )
                                            .on_hover_text(lang.text(
                                                if expanded {
                                                    "收起目录"
                                                } else {
                                                    "展开目录"
                                                },
                                                if expanded {
                                                    "Collapse folder"
                                                } else {
                                                    "Expand folder"
                                                },
                                            ))
                                            .clicked()
                                        {
                                            action.sftp = Some(SftpAction::ToggleExpand {
                                                path: entry.path.clone(),
                                            });
                                        }
                                    } else {
                                        ui.add_space(16.0);
                                        ui.label(
                                            RichText::new("·").size(scaled(11.0)).color(ui_faint()),
                                        );
                                    }
                                    let label = RichText::new(&entry.name)
                                        .size(scaled(11.0))
                                        .color(if entry.is_dir { ui_text() } else { ui_muted() });
                                    let response = ui.selectable_label(selected, label);
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.label(
                                                RichText::new(&entry.mtime)
                                                    .size(scaled(9.5))
                                                    .color(ui_faint()),
                                            );
                                            ui.label(
                                                RichText::new(if entry.is_dir {
                                                    "—".to_owned()
                                                } else {
                                                    human_size(entry.size)
                                                })
                                                .size(scaled(9.5))
                                                .color(ui_faint()),
                                            );
                                        },
                                    );
                                    response
                                })
                                .inner;
                            if response.clicked() {
                                state.sftp_selected = Some(entry.path.clone());
                            }
                            if response.double_clicked() && entry.is_dir {
                                action.sftp = Some(SftpAction::Navigate(entry.path.clone()));
                            }
                            response.on_hover_text(format!("{}  ·  {}", entry.mode, entry.name));
                        });
                    }
                    SftpTreeKind::Loading => {
                        sftp_message_row(ui, depth, lang.text("加载中…", "Loading…"), ui_muted());
                    }
                    SftpTreeKind::Error(error) => {
                        sftp_message_row(ui, depth, &error, ui_red());
                    }
                    SftpTreeKind::Empty => {
                        sftp_message_row(
                            ui,
                            depth,
                            lang.text("目录为空", "Directory is empty"),
                            ui_faint(),
                        );
                    }
                }
            }
        });

    if !state.sftp_transfers.is_empty() {
        ui.add_space(4.0);
        ui.separator();
        for transfer in &state.sftp_transfers {
            let fraction = if transfer.total > 0 {
                transfer.transferred as f32 / transfer.total as f32
            } else {
                0.0
            };
            ui.horizontal(|ui| {
                let name = transfer
                    .file
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or(&transfer.file);
                ui.label(RichText::new(name).size(scaled(9.5)).color(ui_muted()));
                ui.add(
                    egui::ProgressBar::new(fraction)
                        .desired_width(130.0)
                        .show_percentage(),
                );
                match transfer.status {
                    TransferStatus::Running => {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(lang.text("取消", "Cancel")).size(scaled(9.0)),
                                )
                                .frame(false),
                            )
                            .clicked()
                        {
                            action.sftp = Some(SftpAction::Cancel(transfer.id));
                        }
                    }
                    TransferStatus::Done => {
                        ui.label(
                            RichText::new(lang.text("完成", "Done"))
                                .size(scaled(9.5))
                                .color(ui_green()),
                        );
                    }
                    TransferStatus::Failed => {
                        ui.label(
                            RichText::new(lang.text("失败", "Failed"))
                                .size(scaled(9.5))
                                .color(ui_red()),
                        );
                    }
                }
            });
        }
    }
}

enum SftpTreeKind {
    Entry(RemoteEntry),
    Loading,
    Error(String),
    Empty,
}

struct SftpTreeRow {
    depth: usize,
    expanded: bool,
    kind: SftpTreeKind,
}

fn build_sftp_rows(
    state: &AppState,
    host_id: HostId,
    entries: &[RemoteEntry],
    depth: usize,
    now: f64,
    rows: &mut Vec<SftpTreeRow>,
) {
    for entry in entries {
        let expanded = entry.is_dir && state.sftp_expanded.contains(&(host_id, entry.path.clone()));
        rows.push(SftpTreeRow {
            depth,
            expanded,
            kind: SftpTreeKind::Entry(entry.clone()),
        });
        if !expanded {
            continue;
        }
        match state.sftp_cache.get(&(host_id, entry.path.clone())) {
            Some(cache) => match &cache.state {
                SftpDirState::Ready if cache.is_fresh(now) => {
                    if cache.entries.is_empty() {
                        rows.push(SftpTreeRow {
                            depth: depth + 1,
                            expanded: false,
                            kind: SftpTreeKind::Empty,
                        });
                    } else {
                        build_sftp_rows(state, host_id, &cache.entries, depth + 1, now, rows);
                    }
                }
                SftpDirState::Ready | SftpDirState::Loading => {
                    rows.push(SftpTreeRow {
                        depth: depth + 1,
                        expanded: false,
                        kind: SftpTreeKind::Loading,
                    });
                }
                SftpDirState::Error(error) => {
                    rows.push(SftpTreeRow {
                        depth: depth + 1,
                        expanded: false,
                        kind: SftpTreeKind::Error(error.clone()),
                    });
                }
            },
            None => rows.push(SftpTreeRow {
                depth: depth + 1,
                expanded: false,
                kind: SftpTreeKind::Loading,
            }),
        }
    }
}

fn sftp_message_row(ui: &mut egui::Ui, depth: usize, text: &str, color: egui::Color32) {
    ui.horizontal(|ui| {
        let indent = depth as f32 * 14.0;
        if indent > 0.0 {
            ui.add_space(indent);
        }
        ui.add_space(16.0);
        ui.label(RichText::new(text).size(scaled(10.0)).color(color));
    });
}

fn join_remote(base: &str, name: &str) -> String {
    if base == "/" || base.is_empty() {
        format!("/{name}")
    } else {
        format!(
            "{}/{}",
            base.trim_end_matches('/'),
            name.trim_start_matches('/')
        )
    }
}

fn parent_remote(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return "/".into();
    }
    match trimmed.rfind('/') {
        Some(0) | None => "/".into(),
        Some(index) => trimmed[..index].to_string(),
    }
}

fn tunnels(ui: &mut egui::Ui, state: &mut AppState, host: Option<&Host>, action: &mut Action) {
    let lang = state.settings.language;
    let Some(host) = host else {
        empty(
            ui,
            lang.text(
                "在左侧单击主机后管理隧道",
                "Click a host on the left to manage tunnels",
            ),
        );
        return;
    };
    let host_id = host.id;

    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(if lang.is_zh() {
                format!("{} 的本地转发", host.alias)
            } else {
                format!("Local forwards for {}", host.alias)
            })
            .size(scaled(10.5))
            .color(ui_muted()),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                RichText::new(lang.text(
                    "保存后重启仍保留，需手动启动",
                    "Saved across restarts; start manually",
                ))
                .size(scaled(9.5))
                .color(ui_faint()),
            );
        });
    });
    ui.add_space(4.0);

    let indices: Vec<usize> = state
        .tunnels
        .iter()
        .enumerate()
        .filter(|(_, tunnel)| tunnel.host_id == host_id)
        .map(|(index, _)| index)
        .collect();

    if indices.is_empty() {
        ui.add_space(10.0);
        ui.label(
            RichText::new(lang.text("还没有隧道定义", "No tunnel definitions yet"))
                .size(scaled(11.0))
                .color(ui_faint()),
        );
    }

    for index in indices {
        let tunnel = &mut state.tunnels[index];
        tunnel_row(ui, tunnel, index, lang, action);
    }

    ui.add_space(8.0);
    ui.separator();
    ui.add_space(4.0);
    if ui
        .add_sized(
            [ui.available_width(), 28.0],
            egui::Button::new(
                RichText::new(lang.text("添加隧道", "Add tunnel")).size(scaled(11.5)),
            )
            .fill(ui_accent_soft()),
        )
        .clicked()
    {
        state.open_new_tunnel(host_id);
    }
    tunnel_dialog(ui.ctx(), state);
}

fn tunnel_dialog(ctx: &egui::Context, state: &mut AppState) {
    let Some(host_id) = state.tunnel_dialog else {
        return;
    };
    let lang = state.settings.language;
    let editing = state.tunnel_edit;
    let editing_running = editing.is_some_and(|id| {
        state
            .tunnels
            .iter()
            .any(|tunnel| tunnel.id == id && tunnel.status == TunnelStatus::Forwarding)
    });
    let alias = state
        .hosts
        .iter()
        .find(|host| host.id == host_id)
        .map(|host| host.alias.clone())
        .unwrap_or_default();
    let title = if editing.is_some() {
        lang.text("编辑隧道", "Edit tunnel")
    } else {
        lang.text("添加隧道", "Add tunnel")
    };
    let mut open = true;
    let mut save = false;
    let mut cancel = false;

    egui::Window::new(egui::RichText::new(title).size(scaled(13.0)))
        .collapsible(false)
        .resizable(false)
        .default_width(scaled(400.0))
        .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .open(&mut open)
        .show(ctx, |ui| {
            let intro = if editing.is_some() {
                if lang.is_zh() {
                    format!("编辑 {alias} 的本地端口转发")
                } else {
                    format!("Edit the local forward for {alias}")
                }
            } else if lang.is_zh() {
                format!("为 {alias} 创建本地端口转发")
            } else {
                format!("Create a local forward for {alias}")
            };
            ui.label(RichText::new(intro).size(scaled(13.0)).color(ui_muted()));
            if editing_running {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        lang.text("请先停止隧道再编辑", "Stop the tunnel before editing"),
                    )
                    .size(scaled(10.0))
                    .color(ui_red()),
                );
            }
            ui.add_space(6.0);
            let draft = &mut state.tunnel_draft;
            egui::Grid::new("tunnel-dialog-grid")
                .num_columns(2)
                .spacing([8.0, 6.0])
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(lang.text("隧道名称", "Tunnel name"))
                            .size(scaled(13.0))
                            .color(ui_muted()),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut draft.name)
                            .hint_text(lang.text("可选，例如 数据库", "Optional, e.g. Database"))
                            .desired_width(scaled(210.0)),
                    );
                    ui.end_row();
                    ui.label(
                        RichText::new(lang.text("本地端口", "Local port"))
                            .size(scaled(13.0))
                            .color(ui_muted()),
                    );
                    ui.add(egui::DragValue::new(&mut draft.local_port).range(1..=65535));
                    ui.end_row();
                    ui.label(
                        RichText::new(lang.text("远端地址", "Remote host"))
                            .size(scaled(13.0))
                            .color(ui_muted()),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut draft.remote_host)
                            .hint_text(lang.text(
                                "默认 127.0.0.1（服务器自身）",
                                "Default 127.0.0.1 (the server itself)",
                            ))
                            .desired_width(scaled(240.0)),
                    );
                    ui.end_row();
                    ui.label(
                        RichText::new(lang.text("远端端口", "Remote port"))
                            .size(scaled(13.0))
                            .color(ui_muted()),
                    );
                    ui.add(egui::DragValue::new(&mut draft.remote_port).range(1..=65535));
                    ui.end_row();
                });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let submit = if editing.is_some() {
                        lang.text("保存", "Save")
                    } else {
                        lang.text("添加", "Add")
                    };
                    if ui
                        .add_enabled(
                            !editing_running,
                            egui::Button::new(
                                RichText::new(submit).size(scaled(11.5)).color(ui_text()),
                            )
                            .fill(ui_accent_soft())
                            .min_size(vec2(80.0, 28.0)),
                        )
                        .clicked()
                    {
                        save = true;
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

    if save && !editing_running {
        if state.hosts.iter().any(|host| host.id == host_id) {
            let draft = state.tunnel_draft.clone();
            let remote_host = if draft.remote_host.trim().is_empty() {
                "127.0.0.1".to_owned()
            } else {
                draft.remote_host.trim().to_owned()
            };
            let display = |name: &str, local: u16, host: &str, remote: u16| {
                if name.trim().is_empty() {
                    format!("127.0.0.1:{local} → {host}:{remote}")
                } else {
                    name.trim().to_owned()
                }
            };
            let mut log_label = None;
            let editing_now = editing.is_some();
            if let Some(tunnel_id) = editing {
                if let Some(tunnel) = state
                    .tunnels
                    .iter_mut()
                    .find(|tunnel| tunnel.id == tunnel_id)
                {
                    tunnel.name = draft.name.trim().to_owned();
                    tunnel.local_port = draft.local_port;
                    tunnel.remote_host = remote_host.clone();
                    tunnel.remote_port = draft.remote_port;
                    log_label = Some(display(
                        &tunnel.name,
                        tunnel.local_port,
                        &tunnel.remote_host,
                        tunnel.remote_port,
                    ));
                }
            } else {
                let id = state
                    .tunnels
                    .iter()
                    .map(|tunnel| tunnel.id)
                    .max()
                    .unwrap_or(0)
                    + 1;
                let name = draft.name.trim().to_owned();
                log_label = Some(display(
                    &name,
                    draft.local_port,
                    &remote_host,
                    draft.remote_port,
                ));
                state.tunnels.push(Tunnel {
                    id,
                    host_id,
                    name,
                    local_port: draft.local_port,
                    remote_host,
                    remote_port: draft.remote_port,
                    status: TunnelStatus::Stopped,
                });
            }
            let _ = state.save();
            if let Some(label) = log_label {
                let lang = state.settings.language;
                state.log_host(
                    host_id,
                    LogLevel::Info,
                    if lang.is_zh() {
                        if editing_now {
                            format!("已更新隧道：{label}")
                        } else {
                            format!("已添加隧道：{label}")
                        }
                    } else if editing_now {
                        format!("Updated tunnel: {label}")
                    } else {
                        format!("Added tunnel: {label}")
                    },
                );
            }
        }
        state.tunnel_dialog = None;
        state.tunnel_edit = None;
    } else if cancel || !open {
        state.tunnel_dialog = None;
        state.tunnel_edit = None;
    }
}

fn tunnel_row(
    ui: &mut egui::Ui,
    tunnel: &mut Tunnel,
    _index: usize,
    lang: Language,
    action: &mut Action,
) {
    let color = match tunnel.status {
        TunnelStatus::Forwarding => ui_green(),
        TunnelStatus::Stopped => ui_faint(),
        TunnelStatus::Disconnected => ui_yellow(),
        TunnelStatus::Failed => ui_red(),
    };
    let endpoint = format!(
        "{} → {}:{}",
        tunnel.local_port, tunnel.remote_host, tunnel.remote_port
    );
    ui.horizontal(|ui| {
        ui.label(RichText::new("●").size(scaled(8.0)).color(color));
        if tunnel.name.trim().is_empty() {
            ui.label(RichText::new(endpoint).size(scaled(10.5)).color(ui_text()));
        } else {
            ui.label(
                RichText::new(tunnel.name.trim())
                    .size(scaled(10.5))
                    .strong()
                    .color(ui_text()),
            );
            ui.label(
                RichText::new(format!("·  {endpoint}"))
                    .size(scaled(9.5))
                    .color(ui_muted()),
            );
        }
    });
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        let toggle = if tunnel.status == TunnelStatus::Forwarding {
            lang.text("停止", "Stop")
        } else {
            lang.text("启动", "Start")
        };
        if ui
            .add_sized(
                [72.0, 24.0],
                egui::Button::new(RichText::new(toggle).size(scaled(10.5))).fill(
                    if tunnel.status == TunnelStatus::Forwarding {
                        ui_panel_2()
                    } else {
                        ui_accent_soft()
                    },
                ),
            )
            .clicked()
        {
            if tunnel.status == TunnelStatus::Forwarding {
                action.stop = Some(tunnel.id);
            } else {
                action.start = Some(tunnel.id);
            }
        }
        let can_edit = tunnel.status != TunnelStatus::Forwarding;
        let edit = ui.add_enabled(
            can_edit,
            egui::Button::new(RichText::new(lang.text("编辑", "Edit")).size(scaled(10.0)))
                .min_size(vec2(52.0, 24.0)),
        );
        let edit = if can_edit {
            edit
        } else {
            edit.on_disabled_hover_text(
                lang.text("请先停止隧道再编辑", "Stop the tunnel before editing"),
            )
        };
        if edit.clicked() {
            action.edit_tunnel = Some(tunnel.id);
        }
        let can_delete = tunnel.status != TunnelStatus::Forwarding;
        let delete = ui.add_enabled(
            can_delete,
            egui::Button::new(
                RichText::new(lang.text("删除", "Delete"))
                    .size(scaled(10.0))
                    .color(ui_faint()),
            )
            .min_size(vec2(scaled(56.0), scaled(24.0))),
        );
        let delete = if can_delete {
            delete
        } else {
            delete.on_disabled_hover_text(
                lang.text("请先停止隧道再删除", "Stop the tunnel before deleting"),
            )
        };
        if delete.clicked() {
            action.delete = Some(tunnel.id);
        }
        ui.label(
            RichText::new(tunnel_status_label(lang, tunnel.status))
                .size(scaled(9.5))
                .color(color),
        );
    });
}

fn logs(ui: &mut egui::Ui, state: &mut AppState) {
    let lang = state.settings.language;
    let has_active_host = state.panel_host().is_some();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(lang.text("当前会话日志", "Session log"))
                .size(scaled(10.5))
                .color(ui_muted()),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if has_active_host
                && ui
                    .add(
                        egui::Button::new(
                            RichText::new(lang.text("清空", "Clear")).size(scaled(10.0)),
                        )
                        .frame(false),
                    )
                    .clicked()
            {
                state.clear_active_logs();
            }
        });
    });
    ui.add_space(4.0);
    let entries = state
        .panel_host()
        .map(|host| host.id)
        .map(|host_id| state.logs_for_host(host_id))
        .unwrap_or_default();
    log_entries(ui, lang, &entries);
}

pub fn all_logs(ui: &mut egui::Ui, state: &mut AppState) {
    let lang = state.settings.language;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(lang.text("全部日志", "All logs"))
                .size(scaled(10.5))
                .color(ui_muted()),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add(
                    egui::Button::new(RichText::new(lang.text("清空", "Clear")).size(scaled(10.0)))
                        .frame(false),
                )
                .clicked()
            {
                state.clear_all_logs();
            }
        });
    });
    ui.add_space(4.0);
    let entries: Vec<&LogEntry> = state.logs.iter().collect();
    log_entries(ui, lang, &entries);
}

fn log_entries(ui: &mut egui::Ui, lang: Language, entries: &[&LogEntry]) {
    ScrollArea::vertical()
        .auto_shrink([false, false])
        .stick_to_bottom(true)
        .show(ui, |ui| {
            if entries.is_empty() {
                ui.label(
                    RichText::new(lang.text("暂无日志", "No logs yet"))
                        .size(scaled(10.5))
                        .color(ui_faint()),
                );
            }
            for entry in entries {
                ui.horizontal_wrapped(|ui| {
                    ui.add(egui::Label::new(log_layout_job(entry)).wrap());
                });
            }
        });
}

fn log_layout_job(entry: &LogEntry) -> egui::text::LayoutJob {
    let font_id = egui::FontId::proportional(scaled(10.5));
    let mut job = egui::text::LayoutJob::default();
    job.append(
        &entry.time,
        0.0,
        egui::text::TextFormat {
            font_id: font_id.clone(),
            color: ui_faint(),
            ..Default::default()
        },
    );
    if let Some(alias) = entry
        .host_alias
        .as_deref()
        .filter(|alias| !alias.is_empty())
    {
        job.append(
            &format!(" [{alias}]"),
            scaled(5.0),
            egui::text::TextFormat {
                font_id: font_id.clone(),
                color: ui_accent(),
                ..Default::default()
            },
        );
    }
    let color = match entry.level {
        LogLevel::Info => ui_muted(),
        LogLevel::Warn => ui_yellow(),
        LogLevel::Error => ui_red(),
    };
    job.append(
        &format!(" {}", entry.message),
        scaled(5.0),
        egui::text::TextFormat {
            font_id,
            color,
            ..Default::default()
        },
    );
    job
}

fn info(ui: &mut egui::Ui, host: Option<&Host>, lang: Language) {
    let Some(host) = host else {
        empty(
            ui,
            lang.text(
                "在左侧单击主机后查看主机信息",
                "Click a host on the left to view host information",
            ),
        );
        return;
    };
    ScrollArea::vertical().show(ui, |ui| {
        egui::Grid::new("host-info")
            .num_columns(2)
            .spacing([12.0, 7.0])
            .show(ui, |ui| {
                info_row(ui, lang.text("别名", "Alias"), &host.alias);
                info_row(
                    ui,
                    lang.text("地址", "Address"),
                    &format!("{}:{}", host.host, host.port),
                );
                info_row(ui, lang.text("用户", "User"), &host.username);
                info_row(ui, lang.text("认证", "Auth"), auth_label(lang, host.auth));
                info_row(
                    ui,
                    lang.text("分组", "Group"),
                    group_label(lang, &host.group),
                );
                info_row(ui, lang.text("标签", "Tags"), &host.tags.join(", "));
                info_row(ui, lang.text("描述", "Description"), &host.description);
                ui.label(
                    RichText::new(lang.text("状态", "Status"))
                        .size(scaled(10.0))
                        .color(ui_faint()),
                );
                ui.label(
                    RichText::new(host_status_label(lang, host.status))
                        .size(scaled(10.5))
                        .color(crate::state::status_color(host.status)),
                );
                ui.end_row();
            });
    });
}

fn info_row(ui: &mut egui::Ui, key: &str, value: &str) {
    ui.label(RichText::new(key).size(scaled(10.0)).color(ui_faint()));
    ui.label(RichText::new(value).size(scaled(10.5)).color(ui_text()));
    ui.end_row();
}

fn empty(ui: &mut egui::Ui, text: &str) {
    ui.add_space(24.0);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(text).size(scaled(11.0)).color(ui_faint()));
    });
}

fn human_size(bytes: u64) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::{LogEntry, LogLevel};
    use crate::state::{SFTP_CACHE_TTL, SftpDirCache};

    fn entry(host_alias: Option<&str>) -> LogEntry {
        LogEntry {
            time: "2026-12-17 14:40:27".into(),
            level: LogLevel::Info,
            host_id: host_alias.map(|_| 1),
            host_alias: host_alias.map(str::to_owned),
            message: "Connected".into(),
        }
    }

    #[test]
    fn log_layout_job_renders_host_tag_in_single_job() {
        let job = log_layout_job(&entry(Some("web-01")));
        assert_eq!(job.text, "2026-12-17 14:40:27 [web-01] Connected");
        assert_eq!(job.sections.len(), 3);
    }

    #[test]
    fn log_layout_job_omits_missing_host_tag() {
        let job = log_layout_job(&entry(None));
        assert_eq!(job.text, "2026-12-17 14:40:27 Connected");
        assert_eq!(job.sections.len(), 2);
    }

    #[test]
    fn log_layout_job_uses_uniform_font() {
        let job = log_layout_job(&entry(Some("web-01")));
        let expected = egui::FontId::proportional(scaled(10.5));
        assert!(
            job.sections
                .iter()
                .all(|section| section.format.font_id == expected)
        );
    }

    #[test]
    fn log_time_width_is_stable_across_digits() {
        let ctx = egui::Context::default();
        let font_id = egui::FontId::proportional(scaled(10.5));
        let width = |text: &str| {
            ctx.fonts_mut(|fonts| {
                fonts
                    .layout_no_wrap(text.to_owned(), font_id.clone(), egui::Color32::WHITE)
                    .rect
                    .width()
            })
        };
        assert!((width("2026-12-17 14:40:27") - width("2026-12-17 14:43:38")).abs() < 0.01);
    }

    fn sftp_entry(path: &str, is_dir: bool) -> RemoteEntry {
        RemoteEntry {
            name: path.rsplit('/').next().unwrap_or(path).to_owned(),
            path: path.to_owned(),
            is_dir,
            size: 0,
            mode: if is_dir { "d755" } else { "-644" }.into(),
            mtime: "—".into(),
        }
    }

    #[test]
    fn sftp_rows_render_expanded_children_and_collapse_parents() {
        let mut state = AppState::demo();
        state.sftp_host = Some(1);
        state.sftp_path = "/".into();
        let entries = vec![sftp_entry("/a", true)];
        state.sftp_cache.insert(
            (1, "/a".into()),
            SftpDirCache {
                entries: vec![sftp_entry("/a/file.txt", false)],
                loaded_at: 5.0,
                state: SftpDirState::Ready,
            },
        );
        state.sftp_expanded.insert((1, "/a".into()));

        let mut rows = Vec::new();
        build_sftp_rows(&state, 1, &entries, 0, 10.0, &mut rows);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].depth, 0);
        assert!(rows[0].expanded);
        assert!(matches!(
            &rows[1].kind,
            SftpTreeKind::Entry(entry) if entry.name == "file.txt"
        ));
        assert_eq!(rows[1].depth, 1);

        // Expired cache renders a loading row instead of stale entries.
        let mut rows = Vec::new();
        build_sftp_rows(
            &state,
            1,
            &entries,
            0,
            5.0 + SFTP_CACHE_TTL + 1.0,
            &mut rows,
        );
        assert_eq!(rows.len(), 2);
        assert!(matches!(rows[1].kind, SftpTreeKind::Loading));

        state.sftp_expanded.remove(&(1, "/a".into()));
        let mut rows = Vec::new();
        build_sftp_rows(&state, 1, &entries, 0, 10.0, &mut rows);
        assert_eq!(rows.len(), 1);
        assert!(matches!(
            &rows[0].kind,
            SftpTreeKind::Entry(entry) if entry.path == "/a"
        ));
    }

    #[test]
    fn sftp_rows_show_cached_empty_and_error_states() {
        let mut state = AppState::demo();
        state.sftp_host = Some(1);
        let entries = vec![
            sftp_entry("/empty", true),
            sftp_entry("/bad", true),
            sftp_entry("/pending", true),
        ];
        state.sftp_expanded.insert((1, "/empty".into()));
        state.sftp_expanded.insert((1, "/bad".into()));
        state.sftp_expanded.insert((1, "/pending".into()));
        state.sftp_cache.insert(
            (1, "/empty".into()),
            SftpDirCache {
                entries: Vec::new(),
                loaded_at: 1.0,
                state: SftpDirState::Ready,
            },
        );
        state.sftp_cache.insert(
            (1, "/bad".into()),
            SftpDirCache {
                entries: Vec::new(),
                loaded_at: 1.0,
                state: SftpDirState::Error("boom".into()),
            },
        );
        let mut rows = Vec::new();
        build_sftp_rows(&state, 1, &entries, 0, 2.0, &mut rows);
        assert!(
            rows.iter()
                .any(|row| matches!(&row.kind, SftpTreeKind::Empty))
        );
        assert!(
            rows.iter()
                .any(|row| matches!(&row.kind, SftpTreeKind::Error(error) if error == "boom"))
        );
        assert!(
            rows.iter()
                .any(|row| matches!(&row.kind, SftpTreeKind::Loading))
        );
    }
}
