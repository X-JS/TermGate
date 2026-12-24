use eframe::egui::{self, RichText};

use crate::i18n::Language;
use crate::state::UiSettings;
use crate::theme::*;

pub enum Action {
    None,
    Apply,
    ApplyOnly,
    Cancel,
    CheckUpdates,
}

pub fn show(
    ctx: &egui::Context,
    open: &mut bool,
    settings: &mut UiSettings,
    lang: Language,
) -> Action {
    let mut is_open = *open;
    let mut apply = false;
    let mut apply_only = false;
    let mut cancel = false;
    let mut check_updates = false;
    egui::Window::new(lang.text("设置", "Settings"))
        .open(&mut is_open)
        .collapsible(false)
        .resizable(true)
        .default_width(scaled(520.0))
        .min_width(scaled(520.0))
        .max_width(scaled(520.0))
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .show(ctx, |ui| {
            ui.add_space(2.0);
            egui::CollapsingHeader::new(RichText::new(lang.text("通用", "General")).size(scaled(12.0)).strong())
                .default_open(true)
                .show(ui, |ui| {
                    egui::Grid::new("settings-general")
                        .num_columns(2)
                        .spacing([16.0, 8.0])
                        .min_col_width(scaled(110.0))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(lang.text("语言", "Language"))
                                    .size(scaled(11.0))
                                    .color(ui_muted()),
                            );
                            egui::ComboBox::from_id_salt("language-select")
                                .selected_text(settings.language.native_name())
                                .show_ui(ui, |ui| {
                                    for language in Language::ALL {
                                        ui.selectable_value(
                                            &mut settings.language,
                                            language,
                                            language.native_name(),
                                        );
                                    }
                                });
                            ui.end_row();

                            ui.label(
                                RichText::new(lang.text("版本", "Version"))
                                    .size(scaled(11.0))
                                    .color(ui_muted()),
                            );
                            ui.label(
                                RichText::new(format!(
                                    "TermGate {}",
                                    env!("CARGO_PKG_VERSION")
                                ))
                                .size(scaled(11.0))
                                .color(ui_faint()),
                            );
                            ui.end_row();

                            ui.label(
                                RichText::new(lang.text("更新", "Updates"))
                                    .size(scaled(11.0))
                                    .color(ui_muted()),
                            );
                            ui.checkbox(
                                &mut settings.check_updates,
                                RichText::new(lang.text(
                                    "启动时检查更新",
                                    "Check for updates on startup",
                                ))
                                .size(scaled(10.5)),
                            );
                            ui.end_row();

                            ui.label("");
                            ui.horizontal(|ui| {
                                if ui
                                    .add_sized(
                                        [scaled(110.0), scaled(26.0)],
                                        egui::Button::new(
                                            RichText::new(lang.text(
                                                "检查更新",
                                                "Check for updates",
                                            ))
                                            .size(scaled(10.5)),
                                        ),
                                    )
                                    .clicked()
                                {
                                    check_updates = true;
                                }
                                ui.label(
                                    RichText::new(lang.text(
                                        "自动检查每 24 小时最多一次",
                                        "Auto check at most once per 24h",
                                    ))
                                    .size(scaled(9.5))
                                    .color(ui_faint()),
                                );
                            });
                            ui.end_row();
                        });
                });

            egui::CollapsingHeader::new(RichText::new(lang.text("终端", "Terminal")).size(scaled(12.0)).strong())
                .default_open(true)
                .show(ui, |ui| {
                    egui::Grid::new("settings-terminal")
                        .num_columns(2)
                        .spacing([16.0, 8.0])
                        .min_col_width(scaled(110.0))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(lang.text("界面字号", "Interface font size"))
                                    .size(scaled(11.0))
                                    .color(ui_muted()),
                            );
                            ui.add(
                                egui::Slider::new(&mut settings.font_size, 10.0..=24.0)
                                    .suffix(" pt"),
                            );
                            ui.end_row();
                            ui.label(
                                RichText::new(lang.text("终端字号", "Terminal font size"))
                                    .size(scaled(11.0))
                                    .color(ui_muted()),
                            );
                            ui.add(
                                egui::Slider::new(&mut settings.terminal_font_size, 9.0..=28.0)
                                    .suffix(" pt"),
                            );
                            ui.end_row();
                            ui.label(
                                RichText::new(lang.text("滚动缓冲", "Scrollback"))
                                    .size(scaled(11.0))
                                    .color(ui_muted()),
                            );
                            ui.add(
                                egui::DragValue::new(&mut settings.scrollback)
                                    .range(1_000..=100_000)
                                    .suffix(lang.text(" 行", " lines")),
                            );
                            ui.end_row();
                            ui.label(
                                RichText::new(lang.text("主题", "Theme"))
                                    .size(scaled(11.0))
                                    .color(ui_muted()),
                            );
                            egui::ComboBox::from_id_salt("theme-select")
                                .selected_text(settings.theme.label(lang))
                                .show_ui(ui, |ui| {
                                    for theme in Theme::ALL {
                                        ui.selectable_value(
                                            &mut settings.theme,
                                            theme,
                                            theme.label(lang),
                                        );
                                    }
                                });
                            ui.end_row();
                        });
                });

            egui::CollapsingHeader::new(
                RichText::new(lang.text("连接", "Connection")).size(scaled(12.0)).strong(),
            )
            .default_open(true)
            .show(ui, |ui| {
                egui::Grid::new("settings-connection")
                    .num_columns(2)
                    .spacing([16.0, 8.0])
                    .min_col_width(scaled(110.0))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(lang.text("连接超时", "Connect timeout"))
                                .size(scaled(11.0))
                                .color(ui_muted()),
                        );
                        ui.add(
                            egui::DragValue::new(&mut settings.connect_timeout)
                                .range(1..=600)
                                .suffix(lang.text(" 秒", " s")),
                        );
                        ui.end_row();
                        ui.label(
                            RichText::new("Keepalive").size(scaled(11.0)).color(ui_muted()),
                        );
                        ui.add(
                            egui::DragValue::new(&mut settings.keepalive)
                                .range(1..=120)
                                .suffix(lang.text(" 秒", " s")),
                        );
                        ui.end_row();
                        ui.label(
                            RichText::new(lang.text("自动重连", "Auto reconnect"))
                                .size(scaled(11.0))
                                .color(ui_muted()),
                        );
                        ui.checkbox(
                            &mut settings.auto_reconnect,
                            RichText::new(lang.text(
                                "断开后自动重试",
                                "Retry after disconnect",
                            ))
                            .size(scaled(10.5)),
                        );
                        ui.end_row();
                    });
            });

            egui::CollapsingHeader::new(
                RichText::new(lang.text("文件与安全", "Files & security"))
                    .size(scaled(12.0))
                    .strong(),
            )
            .default_open(true)
            .show(ui, |ui| {
                ui.label(
                    RichText::new(lang.text("默认下载目录", "Default download directory"))
                        .size(scaled(11.0))
                        .color(ui_muted()),
                );
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut settings.download_dir)
                            .desired_width(scaled(350.0)),
                    );
                    if ui
                        .add_sized(
                            [scaled(84.0), scaled(26.0)],
                            egui::Button::new(
                                RichText::new(lang.text("浏览…", "Browse…")).size(scaled(10.5)),
                            ),
                        )
                        .clicked()
                        && let Some(directory) = rfd::FileDialog::new()
                            .set_directory(&settings.download_dir)
                            .pick_folder()
                    {
                        settings.download_dir = directory.to_string_lossy().into_owned();
                    }
                });
                ui.add_space(4.0);
                ui.checkbox(
                    &mut settings.osc52,
                    RichText::new(lang.text(
                        "允许远端通过 OSC 52 写入剪贴板",
                        "Allow remote OSC 52 clipboard writes",
                    ))
                    .size(scaled(10.5)),
                );
                ui.label(
                    RichText::new(lang.text(
                        "默认关闭；开启后远端程序可以读取/覆盖本机剪贴板",
                        "Off by default; when enabled, remote programs can read or overwrite the local clipboard",
                    ))
                    .size(scaled(9.5))
                    .color(ui_faint()),
                );
            });

            ui.add_space(8.0);
            ui.separator();
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_sized(
                            [86.0, 30.0],
                            egui::Button::new(
                                RichText::new(lang.text("完成", "Done")).size(scaled(12.0)).color(ui_text()),
                            )
                            .fill(ui_accent_soft()),
                        )
                        .clicked()
                    {
                        apply = true;
                    }
                    if ui
                        .add_sized(
                            [86.0, 30.0],
                            egui::Button::new(
                                RichText::new(lang.text("应用", "Apply")).size(scaled(11.0)),
                            ),
                        )
                        .clicked()
                    {
                        apply_only = true;
                    }
                    if ui
                        .add_sized(
                            [86.0, 30.0],
                            egui::Button::new(RichText::new(lang.text(
                                "恢复默认",
                                "Restore defaults",
                            ))
                            .size(scaled(11.0))),
                        )
                        .clicked()
                    {
                        *settings = UiSettings::default();
                    }
                    if ui
                        .add_sized(
                            [86.0, 30.0],
                            egui::Button::new(RichText::new(lang.text("取消", "Cancel")).size(scaled(11.0))),
                        )
                        .clicked()
                    {
                        cancel = true;
                    }
                });
            });
        });
    *open = is_open;
    if apply {
        Action::Apply
    } else if cancel || !is_open {
        Action::Cancel
    } else if apply_only {
        Action::ApplyOnly
    } else if check_updates {
        Action::CheckUpdates
    } else {
        Action::None
    }
}
