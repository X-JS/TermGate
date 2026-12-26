use std::path::PathBuf;

use eframe::egui::{self, RichText, ScrollArea, vec2};
use termgate_core::model::{Host, HostId, Tunnel, TunnelStatus};
use termgate_core::sftp::RemoteEntry;

use crate::i18n::{Language, auth_label, group_label, host_status_label, tunnel_status_label};
use crate::mock::{LogEntry, LogLevel};
use crate::state::{AppState, RightTab, SftpDialog, SftpDirState, sftp_parent_path};
use crate::theme::*;

#[derive(Default)]
pub struct Action {
    pub start: Option<u64>,
    pub stop: Option<u64>,
    pub delete: Option<u64>,
    pub edit_tunnel: Option<u64>,
    pub sftp: Option<SftpAction>,
    pub retry_monitor: Option<HostId>,
}

pub enum SftpAction {
    Connect,
    Disconnect,
    Refresh,
    Back,
    Forward,
    Navigate(String),
    ToggleExpand { path: String },
    Preview { path: String, name: String },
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
        RightTab::Info => info(ui, host.as_ref(), state, &mut action),
    }
    action
}

#[derive(Clone, Copy)]
enum ToolbarIcon {
    Back,
    Forward,
    Up,
    Refresh,
    UploadFile,
    UploadFolder,
    NewFolder,
    Disconnect,
}

fn toolbar_icon_button(
    ui: &mut egui::Ui,
    icon: ToolbarIcon,
    tooltip: &str,
    enabled: bool,
) -> egui::Response {
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(24.0, 24.0), sense);
    if enabled && response.hovered() {
        ui.painter().rect_filled(rect, 6.0, ui_panel_2());
    }
    let color = if !enabled {
        ui_faint().gamma_multiply(0.45)
    } else if response.hovered() {
        ui_text()
    } else {
        ui_muted()
    };
    paint_toolbar_icon(ui.painter(), icon, rect.center(), color, 1.6);
    response.on_hover_text(tooltip)
}

fn circle_icon_button(
    ui: &mut egui::Ui,
    icon: ToolbarIcon,
    tooltip: &str,
    idle_color: egui::Color32,
    hover_color: egui::Color32,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(24.0, 24.0), egui::Sense::click());
    let center = rect.center();
    let hovered = response.hovered();
    if hovered {
        ui.painter().circle_filled(center, 10.5, ui_panel_2());
    }
    let color = if hovered { hover_color } else { idle_color };
    ui.painter()
        .circle_stroke(center, 10.5, egui::Stroke::new(1.2, color));
    paint_toolbar_icon(ui.painter(), icon, center, color, 1.4);
    response.on_hover_text(tooltip)
}

fn paint_toolbar_icon(
    painter: &egui::Painter,
    icon: ToolbarIcon,
    center: egui::Pos2,
    color: egui::Color32,
    width: f32,
) {
    let stroke = egui::Stroke::new(width, color);
    let p = |dx: f32, dy: f32| egui::pos2(center.x + dx, center.y + dy);
    match icon {
        ToolbarIcon::Back => {
            painter.line_segment([p(5.0, 0.0), p(-5.0, 0.0)], stroke);
            painter.line_segment([p(-5.0, 0.0), p(-1.0, -4.0)], stroke);
            painter.line_segment([p(-5.0, 0.0), p(-1.0, 4.0)], stroke);
        }
        ToolbarIcon::Forward => {
            painter.line_segment([p(-5.0, 0.0), p(5.0, 0.0)], stroke);
            painter.line_segment([p(5.0, 0.0), p(1.0, -4.0)], stroke);
            painter.line_segment([p(5.0, 0.0), p(1.0, 4.0)], stroke);
        }
        ToolbarIcon::Up => {
            painter.line_segment([p(0.0, 5.5), p(0.0, -5.5)], stroke);
            painter.line_segment([p(0.0, -5.5), p(-4.0, -1.5)], stroke);
            painter.line_segment([p(0.0, -5.5), p(4.0, -1.5)], stroke);
        }
        ToolbarIcon::Refresh => {
            let radius = 5.5;
            let start = -0.4_f32;
            let sweep = 4.9_f32;
            let points: Vec<egui::Pos2> = (0..=36)
                .map(|index| {
                    let angle = start + sweep * (index as f32 / 36.0);
                    center + vec2(angle.cos(), angle.sin()) * radius
                })
                .collect();
            painter.add(egui::Shape::line(points, stroke));
            let end = start + sweep;
            let radial = vec2(end.cos(), end.sin());
            let tangent = vec2(-end.sin(), end.cos());
            let base = center + radial * radius;
            let tip = base + tangent * 4.0;
            let half_base = radial * 3.6;
            painter.add(egui::Shape::convex_polygon(
                vec![tip, base + half_base, base - half_base],
                color,
                egui::Stroke::NONE,
            ));
        }
        ToolbarIcon::UploadFile => {
            painter.add(egui::Shape::closed_line(
                vec![
                    p(-3.2, -5.2),
                    p(1.2, -5.2),
                    p(3.2, -3.2),
                    p(3.2, 5.2),
                    p(-3.2, 5.2),
                ],
                stroke,
            ));
            painter.line_segment([p(1.2, -5.2), p(1.2, -3.2)], stroke);
            painter.line_segment([p(1.2, -3.2), p(3.2, -3.2)], stroke);
            painter.line_segment([p(0.0, 3.0), p(0.0, -0.8)], stroke);
            painter.line_segment([p(0.0, -0.8), p(-2.0, 1.2)], stroke);
            painter.line_segment([p(0.0, -0.8), p(2.0, 1.2)], stroke);
        }
        ToolbarIcon::UploadFolder => {
            paint_folder_outline(painter, &p, stroke);
            painter.line_segment([p(0.0, 3.4), p(0.0, -0.2)], stroke);
            painter.line_segment([p(0.0, -0.2), p(-1.8, 1.6)], stroke);
            painter.line_segment([p(0.0, -0.2), p(1.8, 1.6)], stroke);
        }
        ToolbarIcon::NewFolder => {
            paint_folder_outline(painter, &p, stroke);
            painter.line_segment([p(-2.0, 1.5), p(2.0, 1.5)], stroke);
            painter.line_segment([p(0.0, -0.5), p(0.0, 3.5)], stroke);
        }
        ToolbarIcon::Disconnect => {
            let radius = 5.2;
            let gap = 0.65_f32;
            let start = -std::f32::consts::FRAC_PI_2 + gap;
            let end = -std::f32::consts::FRAC_PI_2 - gap + std::f32::consts::TAU;
            let points: Vec<egui::Pos2> = (0..=32)
                .map(|index| {
                    let angle = start + (end - start) * (index as f32 / 32.0);
                    center + vec2(angle.cos(), angle.sin()) * radius
                })
                .collect();
            painter.add(egui::Shape::line(points, stroke));
            painter.line_segment([p(0.0, -5.8), p(0.0, -0.4)], stroke);
        }
    }
}

fn paint_folder_outline(
    painter: &egui::Painter,
    p: &impl Fn(f32, f32) -> egui::Pos2,
    stroke: egui::Stroke,
) {
    painter.add(egui::Shape::closed_line(
        vec![
            p(-5.2, 4.6),
            p(5.2, 4.6),
            p(5.2, -1.2),
            p(-1.4, -1.2),
            p(-2.4, -2.8),
            p(-5.2, -2.8),
        ],
        stroke,
    ));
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
    let host_id = host.id;
    let connection = state
        .sftp_host_state(host_id)
        .map(|state| state.connection)
        .unwrap_or_default();
    if connection != crate::state::SftpConnectionState::Connected {
        ui.add_space(28.0);
        ui.vertical_centered(|ui| {
            if connection == crate::state::SftpConnectionState::Connecting {
                ui.spinner();
                ui.add_space(6.0);
                ui.label(
                    RichText::new(lang.text("正在连接 SFTP…", "Connecting SFTP…"))
                        .size(scaled(11.5))
                        .color(ui_muted()),
                );
                return;
            }
            ui.label(
                RichText::new(lang.text("SFTP 未连接", "SFTP not connected"))
                    .size(scaled(12.0))
                    .color(ui_muted()),
            );
            if let Some(error) = state
                .sftp_host_state(host_id)
                .and_then(|state| state.error.clone())
            {
                ui.add_space(4.0);
                ui.label(RichText::new(error).size(scaled(10.0)).color(ui_red()));
            }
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

    let snapshot = state.sftp_host_state(host_id).cloned().unwrap_or_default();
    let path = snapshot.path.clone();
    let mut path_input = snapshot.path_input.clone();
    let entries = snapshot.entries.clone();
    let mut selected = snapshot.selected.clone();
    let loading = snapshot.loading;
    let error = snapshot.error.clone();
    let mut dialog = snapshot.dialog.clone();
    let can_back = !snapshot.back.is_empty();
    let can_forward = !snapshot.forward.is_empty();

    if ui.input(|input| input.key_pressed(egui::Key::F5)) {
        action.sftp = Some(SftpAction::Refresh);
    }

    ui.add_space(4.0);
    let row_height = 28.0;
    let row_width = ui.available_width();
    let (row_rect, _) = ui.allocate_exact_size(vec2(row_width, row_height), egui::Sense::hover());
    let icon_size = 24.0;
    let spacing = 4.0;
    let left_width = icon_size * 3.0 + spacing * 2.0;
    let left_rect = egui::Rect::from_min_size(row_rect.min, vec2(left_width, row_height));
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(left_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing.x = spacing;
            if toolbar_icon_button(ui, ToolbarIcon::Back, lang.text("后退", "Back"), can_back)
                .clicked()
            {
                action.sftp = Some(SftpAction::Back);
            }
            if toolbar_icon_button(
                ui,
                ToolbarIcon::Forward,
                lang.text("前进", "Forward"),
                can_forward,
            )
            .clicked()
            {
                action.sftp = Some(SftpAction::Forward);
            }
            if toolbar_icon_button(
                ui,
                ToolbarIcon::Up,
                lang.text("上级目录", "Parent directory"),
                true,
            )
            .clicked()
            {
                let parent = parent_remote(&path);
                if parent != path {
                    action.sftp = Some(SftpAction::Navigate(parent));
                }
            }
        },
    );
    let input_left = row_rect.left() + left_width + spacing;
    let input_right = row_rect.right() - icon_size - spacing;
    let input_width = (input_right - input_left).max(80.0);
    let input_rect = egui::Rect::from_min_size(
        egui::pos2(input_left, row_rect.top()),
        vec2(input_width, row_height),
    );
    let input_id = ui.make_persistent_id(("sftp-path-input", host_id));
    let text_rect = input_rect.translate(vec2(0.0, 0.5));
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(text_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
        |ui| {
            let focused = ui.memory(|memory| memory.has_focus(input_id));
            let hovered = ui.rect_contains_pointer(input_rect);
            let (fill, stroke, corner) = {
                let visuals = ui.visuals();
                (
                    visuals.text_edit_bg_color(),
                    if focused {
                        visuals.selection.stroke
                    } else if hovered {
                        visuals.widgets.hovered.bg_stroke
                    } else {
                        visuals.widgets.inactive.bg_stroke
                    },
                    visuals.widgets.inactive.corner_radius,
                )
            };
            ui.painter()
                .rect(input_rect, corner, fill, stroke, egui::StrokeKind::Inside);
            let response = ui.add(
                egui::TextEdit::singleline(&mut path_input)
                    .id(input_id)
                    .desired_width(input_width)
                    .min_size(vec2(input_width, row_height))
                    .font(egui::FontId::monospace(scaled(11.0)))
                    .frame(egui::Frame::new().inner_margin(egui::Margin {
                        left: 6,
                        right: 6,
                        top: 5,
                        bottom: 2,
                    }))
                    .align(egui::Align2::LEFT_CENTER),
            );
            if (response.lost_focus() || response.has_focus())
                && ui.input(|input| input.key_pressed(egui::Key::Enter))
            {
                action.sftp = Some(SftpAction::Navigate(path_input.clone()));
            }
        },
    );
    let refresh_rect = egui::Rect::from_min_size(
        egui::pos2(row_rect.right() - icon_size, row_rect.top()),
        vec2(icon_size, row_height),
    );
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(refresh_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
        |ui| {
            if toolbar_icon_button(ui, ToolbarIcon::Refresh, lang.text("刷新", "Refresh"), true)
                .clicked()
            {
                action.sftp = Some(SftpAction::Refresh);
            }
        },
    );

    ui.add_space(4.0);
    ui.horizontal(|ui| {
        if circle_icon_button(
            ui,
            ToolbarIcon::UploadFile,
            lang.text("上传文件", "Upload file"),
            ui_muted(),
            ui_text(),
        )
        .clicked()
            && let Some(local) = rfd::FileDialog::new().pick_file()
            && let Some(file_name) = local.file_name()
        {
            let remote = join_remote(&path, &file_name.to_string_lossy());
            action.sftp = Some(SftpAction::Upload { local, remote });
        }
        if circle_icon_button(
            ui,
            ToolbarIcon::UploadFolder,
            lang.text("上传目录", "Upload folder"),
            ui_muted(),
            ui_text(),
        )
        .clicked()
            && let Some(local) = rfd::FileDialog::new().pick_folder()
            && let Some(file_name) = local.file_name()
        {
            let remote = join_remote(&path, &file_name.to_string_lossy());
            action.sftp = Some(SftpAction::Upload { local, remote });
        }
        if circle_icon_button(
            ui,
            ToolbarIcon::NewFolder,
            lang.text("新建目录", "New folder"),
            ui_muted(),
            ui_text(),
        )
        .clicked()
        {
            dialog = Some(SftpDialog::NewFolder {
                name: String::new(),
            });
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if circle_icon_button(
                ui,
                ToolbarIcon::Disconnect,
                lang.text("关闭该主机的 SFTP 会话", "Close this host's SFTP session"),
                ui_red(),
                ui_red(),
            )
            .clicked()
            {
                action.sftp = Some(SftpAction::Disconnect);
            }
        });
    });

    ui.add_space(2.0);

    if loading {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(
                RichText::new(lang.text("读取远端目录…", "Reading remote directory…"))
                    .size(scaled(10.0))
                    .color(ui_muted()),
            );
        });
    }
    if let Some(error) = &error {
        ui.label(RichText::new(error).size(scaled(10.0)).color(ui_red()));
    }

    ui.add_space(4.0);
    let size_col = scaled(58.0);
    let mtime_col = scaled(66.0);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(lang.text("名称", "Name"))
                .size(scaled(9.5))
                .color(ui_faint()),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            sftp_column_label(ui, lang.text("修改时间", "Modified"), mtime_col, ui_faint());
            sftp_column_label(ui, lang.text("大小", "Size"), size_col, ui_faint());
        });
    });
    ui.separator();

    let now = ui.ctx().input(|input| input.time);
    let mut rows = Vec::new();
    build_sftp_rows(state, host_id, &entries, 0, now, &mut rows);
    let mut context_download: Option<(String, bool, String)> = None;
    ScrollArea::vertical()
        .auto_shrink([false, false])
        .max_height(ui.available_height().max(80.0))
        .show(ui, |ui| {
            for row in rows {
                let depth = row.depth;
                let expanded = row.expanded;
                match row.kind {
                    SftpTreeKind::Parent => {
                        ui.push_id(("sftp-parent", host_id), |ui| {
                            let response = ui
                                .horizontal(|ui| {
                                    ui.add_sized(
                                        [16.0, 16.0],
                                        egui::Label::new(
                                            RichText::new("▸").size(scaled(11.0)).color(ui_muted()),
                                        ),
                                    );
                                    let response = ui.selectable_label(
                                        false,
                                        RichText::new("..").size(scaled(11.0)).color(ui_text()),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            sftp_column_label(ui, "—", mtime_col, ui_faint());
                                            sftp_column_label(ui, "—", size_col, ui_faint());
                                        },
                                    );
                                    response
                                })
                                .inner;
                            if response.double_clicked() {
                                let parent = parent_remote(&path);
                                if parent != path {
                                    action.sftp = Some(SftpAction::Navigate(parent));
                                }
                            }
                            response.on_hover_text(lang.text(
                                "双击返回上级目录",
                                "Double-click to go to the parent directory",
                            ));
                        });
                    }
                    SftpTreeKind::Entry(entry) => {
                        let is_selected = selected.as_deref() == Some(entry.path.as_str());
                        ui.push_id(("sftp-entry", entry.path.clone()), |ui| {
                            let row_response = ui.horizontal(|ui| {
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
                                                    if expanded { ui_accent() } else { ui_muted() },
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
                                let spacing = ui.spacing().item_spacing.x;
                                let reserved = mtime_col
                                    + size_col
                                    + spacing * 2.0
                                    + ui.spacing().button_padding.x * 2.0;
                                let max_name_width =
                                    (ui.available_width() - reserved).max(scaled(24.0));
                                let display_name =
                                    truncate_file_name(ui, &entry.name, 11.0, max_name_width);
                                let label = RichText::new(display_name)
                                    .size(scaled(11.0))
                                    .color(if entry.is_dir { ui_text() } else { ui_muted() });
                                let response = ui.selectable_label(is_selected, label);
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        sftp_column_label(ui, &entry.mtime, mtime_col, ui_faint());
                                        let size = if entry.is_dir {
                                            "—".to_owned()
                                        } else {
                                            human_size(entry.size)
                                        };
                                        sftp_column_label(ui, &size, size_col, ui_faint());
                                    },
                                );
                                response
                            });
                            let response = row_response.inner;
                            if response.clicked() {
                                selected = Some(entry.path.clone());
                            }
                            if row_response.response.container_secondary_clicked() {
                                selected = Some(entry.path.clone());
                            }
                            if response.double_clicked() {
                                if entry.is_dir {
                                    action.sftp = Some(SftpAction::Navigate(entry.path.clone()));
                                } else {
                                    action.sftp = Some(SftpAction::Preview {
                                        path: entry.path.clone(),
                                        name: entry.name.clone(),
                                    });
                                }
                            }
                            response.on_hover_text(format!("{}  ·  {}", entry.mode, entry.name));
                            row_response.response.container_context_menu(|ui| {
                                if ui
                                    .button(
                                        RichText::new(lang.text("下载", "Download"))
                                            .size(scaled(10.0)),
                                    )
                                    .clicked()
                                {
                                    context_download = Some((
                                        entry.path.clone(),
                                        entry.is_dir,
                                        entry.name.clone(),
                                    ));
                                    ui.close();
                                }
                                ui.separator();
                                if ui
                                    .button(
                                        RichText::new(lang.text("重命名", "Rename"))
                                            .size(scaled(10.0)),
                                    )
                                    .clicked()
                                {
                                    dialog = Some(SftpDialog::Rename {
                                        path: entry.path.clone(),
                                        name: entry.name.clone(),
                                    });
                                    ui.close();
                                }
                                if ui
                                    .button(
                                        RichText::new(lang.text("删除", "Delete"))
                                            .size(scaled(10.0))
                                            .color(ui_red()),
                                    )
                                    .clicked()
                                {
                                    dialog = Some(SftpDialog::Delete {
                                        path: entry.path.clone(),
                                        is_dir: entry.is_dir,
                                    });
                                    ui.close();
                                }
                            });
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
            if entries.is_empty() && !loading && error.is_none() {
                sftp_message_row(
                    ui,
                    0,
                    lang.text("目录为空", "Directory is empty"),
                    ui_faint(),
                );
            }
        });

    if let Some((remote_path, is_dir, entry_name)) = context_download {
        if is_dir {
            if let Some(parent) = rfd::FileDialog::new().pick_folder() {
                let local = parent.join(&entry_name);
                action.sftp = Some(SftpAction::Download {
                    remote: remote_path,
                    local,
                });
            }
        } else if let Some(file_name) = remote_path.rsplit('/').next()
            && let Some(local) = rfd::FileDialog::new().set_file_name(file_name).save_file()
        {
            action.sftp = Some(SftpAction::Download {
                remote: remote_path,
                local,
            });
        }
    }

    sftp_dialogs(ui.ctx(), lang, &path, &mut dialog, action);

    {
        let host_state = state.sftp_host_state_mut(host_id);
        host_state.path_input = path_input;
        host_state.selected = selected;
        host_state.dialog = dialog;
    }
}

fn sftp_dialogs(
    ctx: &egui::Context,
    lang: Language,
    current_path: &str,
    dialog: &mut Option<SftpDialog>,
    action: &mut Action,
) {
    let Some(active) = dialog.as_mut() else {
        return;
    };
    let mut open = true;
    let mut submit = false;
    let mut cancel = false;
    let mut pending: Option<SftpAction> = None;

    match active {
        SftpDialog::NewFolder { name } => {
            egui::Window::new(
                RichText::new(lang.text("新建目录", "New folder")).size(scaled(13.0)),
            )
            .collapsible(false)
            .resizable(false)
            .default_width(scaled(360.0))
            .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(if lang.is_zh() {
                        format!("在 {current_path} 下新建目录")
                    } else {
                        format!("Create a folder in {current_path}")
                    })
                    .size(scaled(11.0))
                    .color(ui_muted()),
                );
                ui.add_space(6.0);
                let response = ui.add(
                    egui::TextEdit::singleline(name)
                        .hint_text(lang.text("目录名称", "Folder name"))
                        .desired_width(scaled(300.0)),
                );
                if response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                    submit = true;
                }
                let ready = !name.trim().is_empty();
                sftp_dialog_buttons(
                    ui,
                    lang,
                    lang.text("创建", "Create"),
                    ui_text(),
                    ready,
                    &mut submit,
                    &mut cancel,
                );
            });
            if submit && !name.trim().is_empty() {
                pending = Some(SftpAction::Mkdir(join_remote(current_path, name.trim())));
            }
        }
        SftpDialog::Rename { path, name } => {
            let old = path.clone();
            let old_name = old.rsplit('/').next().unwrap_or(old.as_str()).to_owned();
            egui::Window::new(RichText::new(lang.text("重命名", "Rename")).size(scaled(13.0)))
                .collapsible(false)
                .resizable(false)
                .default_width(scaled(360.0))
                .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.label(
                        RichText::new(if lang.is_zh() {
                            format!("将 {old_name} 重命名为：")
                        } else {
                            format!("Rename {old_name} to:")
                        })
                        .size(scaled(11.0))
                        .color(ui_muted()),
                    );
                    ui.add_space(6.0);
                    let response = ui.add(
                        egui::TextEdit::singleline(name)
                            .hint_text(lang.text("新名称", "New name"))
                            .desired_width(scaled(300.0)),
                    );
                    if response.lost_focus()
                        && ui.input(|input| input.key_pressed(egui::Key::Enter))
                    {
                        submit = true;
                    }
                    let ready = !name.trim().is_empty();
                    sftp_dialog_buttons(
                        ui,
                        lang,
                        lang.text("保存", "Save"),
                        ui_text(),
                        ready,
                        &mut submit,
                        &mut cancel,
                    );
                });
            if submit && !name.trim().is_empty() {
                let parent = sftp_parent_path(&old);
                let new = join_remote(&parent, name.trim());
                if new != old {
                    pending = Some(SftpAction::Rename { old, new });
                }
            }
        }
        SftpDialog::Delete { path, is_dir } => {
            let file_name = path.rsplit('/').next().unwrap_or(path.as_str()).to_owned();
            let is_dir = *is_dir;
            egui::Window::new(RichText::new(lang.text("删除", "Delete")).size(scaled(13.0)))
                .collapsible(false)
                .resizable(false)
                .default_width(scaled(360.0))
                .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.label(
                        RichText::new(if lang.is_zh() {
                            if is_dir {
                                format!("确认删除目录 {file_name} 及其全部内容？")
                            } else {
                                format!("确认删除文件 {file_name}？")
                            }
                        } else if is_dir {
                            format!("Delete folder {file_name} and all its contents?")
                        } else {
                            format!("Delete file {file_name}?")
                        })
                        .size(scaled(11.0))
                        .color(ui_yellow()),
                    );
                    sftp_dialog_buttons(
                        ui,
                        lang,
                        lang.text("删除", "Delete"),
                        ui_red(),
                        true,
                        &mut submit,
                        &mut cancel,
                    );
                });
            if submit {
                pending = Some(SftpAction::Delete {
                    path: path.clone(),
                    is_dir,
                });
            }
        }
    }

    if !open || cancel {
        *dialog = None;
    } else if let Some(next) = pending {
        action.sftp = Some(next);
        *dialog = None;
    }
}

fn sftp_dialog_buttons(
    ui: &mut egui::Ui,
    lang: Language,
    submit_label: &str,
    submit_color: egui::Color32,
    enabled: bool,
    submit: &mut bool,
    cancel: &mut bool,
) {
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add_enabled(
                    enabled,
                    egui::Button::new(
                        RichText::new(submit_label)
                            .size(scaled(11.5))
                            .color(submit_color),
                    )
                    .fill(ui_accent_soft())
                    .min_size(vec2(80.0, 28.0)),
                )
                .clicked()
            {
                *submit = true;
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
                *cancel = true;
            }
        });
    });
}

enum SftpTreeKind {
    Parent,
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
    if depth == 0 {
        rows.push(SftpTreeRow {
            depth: 0,
            expanded: false,
            kind: SftpTreeKind::Parent,
        });
    }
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

fn sftp_column_label(ui: &mut egui::Ui, text: &str, width: f32, color: egui::Color32) {
    let height = scaled(14.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), egui::Sense::hover());
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
        |ui| {
            ui.add(
                egui::Label::new(RichText::new(text).size(scaled(9.5)).color(color))
                    .selectable(false),
            );
        },
    );
}

fn truncate_file_name(ui: &egui::Ui, name: &str, font_size: f32, max_width: f32) -> String {
    let font = egui::FontId::proportional(scaled(font_size));
    truncate_file_name_with(name, max_width, |text| {
        ui.painter()
            .layout_no_wrap(text.to_owned(), font.clone(), egui::Color32::WHITE)
            .rect
            .width()
    })
}

fn truncate_file_name_with(name: &str, max_width: f32, measure: impl Fn(&str) -> f32) -> String {
    if measure(name) <= max_width {
        return name.to_owned();
    }
    let (stem, extension) = match name.rfind('.') {
        Some(index) if index > 0 => (&name[..index], &name[index..]),
        _ => (name, ""),
    };
    let stem_chars: Vec<char> = stem.chars().collect();
    let mut keep_total = stem_chars.len().saturating_sub(1);
    loop {
        let head_len = keep_total.div_ceil(2);
        let tail_len = keep_total / 2;
        let mut candidate = String::new();
        candidate.extend(stem_chars[..head_len].iter().copied());
        candidate.push_str("...");
        candidate.extend(stem_chars[stem_chars.len() - tail_len..].iter().copied());
        candidate.push_str(extension);
        if measure(&candidate) <= max_width {
            return candidate;
        }
        if keep_total == 0 {
            break;
        }
        keep_total -= 1;
    }
    let mut end = name.len();
    while end > 0 {
        let text = format!("{}...", &name[..end]);
        if measure(&text) <= max_width {
            return text;
        }
        end = name[..end]
            .char_indices()
            .next_back()
            .map(|(index, _)| index)
            .unwrap_or(0);
    }
    "...".to_owned()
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
                    ui.add(
                        egui::TextEdit::singleline(&mut draft.local_port)
                            .hint_text(lang.text("例如 13306", "e.g. 13306"))
                            .desired_width(scaled(210.0)),
                    );
                    ui.end_row();
                    ui.label(
                        RichText::new(lang.text("远端地址", "Remote host"))
                            .size(scaled(13.0))
                            .color(ui_muted()),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut draft.remote_host)
                            .hint_text(lang.text("例如 127.0.0.1", "e.g. 127.0.0.1"))
                            .desired_width(scaled(210.0)),
                    );
                    ui.end_row();
                    ui.label(
                        RichText::new(lang.text("远端端口", "Remote port"))
                            .size(scaled(13.0))
                            .color(ui_muted()),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut draft.remote_port)
                            .hint_text(lang.text("例如 3306", "e.g. 3306"))
                            .desired_width(scaled(210.0)),
                    );
                    ui.end_row();
                });
            ui.label(
                RichText::new(lang.text(
                    "远端地址留空时，默认连接服务器自身 127.0.0.1",
                    "Leave remote host blank to use the server itself (127.0.0.1)",
                ))
                .size(scaled(9.5))
                .color(ui_faint()),
            );
            let draft = &state.tunnel_draft;
            let local_port = parse_tunnel_port(&draft.local_port);
            let remote_port = parse_tunnel_port(&draft.remote_port);
            let ports_valid = local_port.is_some() && remote_port.is_some();
            let invalid_port_input = (!draft.local_port.trim().is_empty() && local_port.is_none())
                || (!draft.remote_port.trim().is_empty() && remote_port.is_none());
            if invalid_port_input {
                ui.label(
                    RichText::new(lang.text(
                        "端口需为 1-65535 的数字",
                        "Port must be a number between 1 and 65535",
                    ))
                    .size(scaled(10.0))
                    .color(ui_red()),
                );
            }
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
                            !editing_running && ports_valid,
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
        let draft = state.tunnel_draft.clone();
        let local_port = parse_tunnel_port(&draft.local_port);
        let remote_port = parse_tunnel_port(&draft.remote_port);
        if let (Some(local_port), Some(remote_port)) = (local_port, remote_port)
            && state.hosts.iter().any(|host| host.id == host_id)
        {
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
                    tunnel.local_port = local_port;
                    tunnel.remote_host = remote_host.clone();
                    tunnel.remote_port = remote_port;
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
                log_label = Some(display(&name, local_port, &remote_host, remote_port));
                state.tunnels.push(Tunnel {
                    id,
                    host_id,
                    name,
                    local_port,
                    remote_host,
                    remote_port,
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

fn parse_tunnel_port(value: &str) -> Option<u16> {
    value.trim().parse::<u16>().ok().filter(|port| *port >= 1)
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

fn info(ui: &mut egui::Ui, host: Option<&Host>, state: &AppState, action: &mut Action) {
    let lang = state.settings.language;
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
        ui.add_space(10.0);
        monitor_section(ui, host, state, action);
    });
}

fn monitor_section(ui: &mut egui::Ui, host: &Host, state: &AppState, action: &mut Action) {
    let lang = state.settings.language;
    let entry = state.monitor.get(&host.id);
    let sample = entry.and_then(|entry| entry.sample.as_ref());

    ui.separator();
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(lang.text("资源监控", "Resource monitor"))
                .size(scaled(10.0))
                .color(ui_faint()),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                RichText::new(if lang.is_zh() {
                    format!("每 {} 秒刷新", state.settings.monitor_interval)
                } else {
                    format!("Refreshes every {}s", state.settings.monitor_interval)
                })
                .size(scaled(9.5))
                .color(ui_faint()),
            );
        });
    });
    ui.add_space(4.0);

    if let Some(error) = entry.and_then(|entry| entry.error.as_ref()) {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(error).size(scaled(10.0)).color(ui_red()));
            if ui
                .add(
                    egui::Button::new(RichText::new(lang.text("重试", "Retry")).size(scaled(10.0)))
                        .frame(false),
                )
                .on_hover_text(lang.text("立即重新采集", "Sample again now"))
                .clicked()
            {
                action.retry_monitor = Some(host.id);
            }
        });
        ui.add_space(4.0);
    }

    let cpu = sample.and_then(|sample| sample.cpu_percent).unwrap_or(0.0);
    let mem_used = sample.map(|sample| sample.mem_used).unwrap_or(0);
    let mem_total = sample.map(|sample| sample.mem_total).unwrap_or(0);
    let swap_used = sample.map(|sample| sample.swap_used).unwrap_or(0);
    let swap_total = sample.map(|sample| sample.swap_total).unwrap_or(0);
    let (disk_used, disk_total) = sample
        .and_then(|sample| {
            sample
                .disks
                .iter()
                .find(|disk| disk.mount == "/")
                .or_else(|| sample.disks.iter().max_by_key(|disk| disk.total))
        })
        .map(|disk| (disk.used, disk.total))
        .unwrap_or((0, 0));

    let gap = ui.spacing().item_spacing.x;
    let cell_width = ((ui.available_width() - gap) / 2.0).max(scaled(110.0));
    ui.add_space(2.0);
    ui.horizontal(|ui| {
        gauge_cell(
            ui,
            cell_width,
            cpu / 100.0,
            ui_yellow(),
            &format!("{cpu:.0}%"),
            "CPU",
            "100%",
        );
        gauge_cell(
            ui,
            cell_width,
            ratio(mem_used, mem_total),
            ui_accent(),
            &human_size(mem_used),
            lang.text("内存", "Memory"),
            &human_size(mem_total),
        );
    });
    ui.add_space(2.0);
    ui.horizontal(|ui| {
        gauge_cell(
            ui,
            cell_width,
            ratio(swap_used, swap_total),
            ui_red(),
            &human_size(swap_used),
            "Swap",
            &human_size(swap_total),
        );
        gauge_cell(
            ui,
            cell_width,
            ratio(disk_used, disk_total),
            ui_green(),
            &human_size(disk_used),
            lang.text("存储", "Storage"),
            &human_size(disk_total),
        );
    });
}

fn gauge_cell(
    ui: &mut egui::Ui,
    cell_width: f32,
    fraction: f32,
    color: egui::Color32,
    value: &str,
    label: &str,
    total: &str,
) {
    let diameter = (cell_width * 0.72).clamp(72.0, 112.0);
    let cell_height = diameter + scaled(28.0);
    ui.allocate_ui_with_layout(
        vec2(cell_width, cell_height),
        egui::Layout::top_down(egui::Align::Center),
        |ui| {
            let (rect, _) =
                ui.allocate_exact_size(vec2(diameter, diameter), egui::Sense::hover());
            let center = rect.center();
            let outer = diameter * 0.5;
            let thickness = (diameter * 0.115).clamp(6.0, 12.0);
            let inner = outer - thickness;
            let painter = ui.painter().clone();
            ring_arc(
                &painter,
                center,
                inner,
                outer,
                0.0,
                std::f32::consts::TAU,
                ui_border(),
            );
            let fraction = fraction.clamp(0.0, 1.0);
            if fraction > 0.0 {
                ring_arc(
                    &painter,
                    center,
                    inner,
                    outer,
                    -std::f32::consts::FRAC_PI_2,
                    fraction * std::f32::consts::TAU,
                    color,
                );
            }
            painter.text(
                center - vec2(0.0, scaled(7.0)),
                egui::Align2::CENTER_CENTER,
                value,
                egui::FontId::proportional(scaled(11.5)),
                ui_text(),
            );
            painter.text(
                center + vec2(0.0, scaled(8.0)),
                egui::Align2::CENTER_CENTER,
                label,
                egui::FontId::proportional(scaled(10.0)),
                color,
            );
            ui.add_space(6.0);
            ui.label(RichText::new(total).size(scaled(10.5)).color(ui_text()));
        },
    );
}

fn ring_arc(
    painter: &egui::Painter,
    center: egui::Pos2,
    inner: f32,
    outer: f32,
    start: f32,
    sweep: f32,
    color: egui::Color32,
) {
    if sweep <= 0.0 {
        return;
    }
    let segments = ((sweep / std::f32::consts::TAU * 80.0).ceil() as usize).max(2);
    let mut mesh = egui::Mesh::default();
    for index in 0..=segments {
        let angle = start + sweep * index as f32 / segments as f32;
        let direction = vec2(angle.cos(), angle.sin());
        mesh.colored_vertex(center + direction * inner, color);
        mesh.colored_vertex(center + direction * outer, color);
        if index > 0 {
            let base = (index as u32 - 1) * 2;
            mesh.add_triangle(base, base + 1, base + 2);
            mesh.add_triangle(base + 1, base + 2, base + 3);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}

fn ratio(used: u64, total: u64) -> f32 {
    if total == 0 {
        0.0
    } else {
        (used as f32 / total as f32).clamp(0.0, 1.0)
    }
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

pub(crate) fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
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
    fn sftp_rows_render_parent_first_and_expanded_children() {
        let mut state = AppState::demo();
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
        assert_eq!(rows.len(), 3);
        assert!(matches!(rows[0].kind, SftpTreeKind::Parent));
        assert_eq!(rows[1].depth, 0);
        assert!(rows[1].expanded);
        assert!(matches!(
            &rows[2].kind,
            SftpTreeKind::Entry(entry) if entry.name == "file.txt"
        ));
        assert_eq!(rows[2].depth, 1);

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
        assert_eq!(rows.len(), 3);
        assert!(matches!(rows[2].kind, SftpTreeKind::Loading));

        state.sftp_expanded.remove(&(1, "/a".into()));
        let mut rows = Vec::new();
        build_sftp_rows(&state, 1, &entries, 0, 10.0, &mut rows);
        assert_eq!(rows.len(), 2);
        assert!(matches!(rows[0].kind, SftpTreeKind::Parent));
        assert!(matches!(
            &rows[1].kind,
            SftpTreeKind::Entry(entry) if entry.path == "/a"
        ));
    }

    #[test]
    fn sftp_rows_show_parent_for_empty_directory() {
        let state = AppState::demo();
        let mut rows = Vec::new();
        build_sftp_rows(&state, 1, &[], 0, 1.0, &mut rows);
        assert_eq!(rows.len(), 1);
        assert!(matches!(rows[0].kind, SftpTreeKind::Parent));
    }

    #[test]
    fn sftp_rows_show_cached_empty_and_error_states() {
        let mut state = AppState::demo();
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

    #[test]
    fn long_file_names_truncate_and_keep_extension() {
        let measure = |text: &str| text.chars().count() as f32 * 10.0;
        let name = "35752e4b78d94558ac0d247566cbbab5e0f4fKbTq.png";
        let shown = truncate_file_name_with(name, 140.0, measure);
        assert_eq!(shown, "3575...bTq.png");
        assert!(!shown.contains(' '));
        assert!(measure(&shown) <= 140.0);

        assert_eq!(
            truncate_file_name_with("short.txt", 140.0, measure),
            "short.txt"
        );

        let no_ext = truncate_file_name_with("abcdefghijklmnopqrstuvwxyz", 80.0, measure);
        assert!(no_ext.contains("..."));
        assert!(no_ext.starts_with('a'));
        assert!(no_ext.ends_with('z'));
        assert!(measure(&no_ext) <= 80.0);
    }
}
