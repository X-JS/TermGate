use eframe::egui::{self, FontId, RichText, ScrollArea, TextWrapMode};
use termgate_core::sftp::PREVIEW_MAX_BYTES;

use crate::state::{AppState, SftpPreviewState};
use crate::theme::*;
use crate::views::panel::human_size;
use crate::views::syntax::{self, HighlightColors};

pub fn show(ctx: &egui::Context, state: &mut AppState, allow_outside_close: bool) {
    let Some(preview) = state.sftp_preview.as_ref() else {
        return;
    };
    let lang = state.settings.language;
    let title = if lang.is_zh() {
        format!("文本预览 · {}", preview.name)
    } else {
        format!("Text preview · {}", preview.name)
    };
    let mut close_clicked = false;
    let close = crate::views::sidebar(
        ctx,
        "sftp-preview-sidebar",
        &title,
        lang.text("关闭预览", "Close preview"),
        560.0,
        allow_outside_close,
        |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(&preview.path)
                        .size(scaled(10.0))
                        .color(ui_faint()),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(lang.text("只读预览", "Read-only preview"))
                            .size(scaled(9.5))
                            .color(ui_faint()),
                    );
                });
            });
            ui.add_space(4.0);
            match &preview.state {
                SftpPreviewState::Loading => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(
                            RichText::new(lang.text("正在读取文件…", "Reading file…"))
                                .size(scaled(11.0))
                                .color(ui_muted()),
                        );
                    });
                }
                SftpPreviewState::Error(error) => {
                    ui.label(RichText::new(error).size(scaled(11.0)).color(ui_red()));
                }
                SftpPreviewState::Ready {
                    content,
                    truncated,
                    size,
                } => {
                    if *truncated {
                        ui.label(
                            RichText::new(if lang.is_zh() {
                                format!(
                                    "文件共 {}，仅显示前 {} KB",
                                    human_size(*size),
                                    PREVIEW_MAX_BYTES / 1024
                                )
                            } else {
                                format!(
                                    "File is {}; showing the first {} KB",
                                    human_size(*size),
                                    PREVIEW_MAX_BYTES / 1024
                                )
                            })
                            .size(scaled(10.0))
                            .color(ui_yellow()),
                        );
                        ui.add_space(2.0);
                    }
                    if content.is_empty() {
                        ui.label(
                            RichText::new(lang.text("文件为空", "File is empty"))
                                .size(scaled(11.0))
                                .color(ui_faint()),
                        );
                    } else {
                        let language = syntax::language_for_path(&preview.path);
                        let colors = HighlightColors {
                            text: ui_text(),
                            keyword: ui_accent(),
                            string: ui_green(),
                            comment: ui_faint(),
                            number: ui_yellow(),
                            variable: ui_red(),
                            property: ui_accent(),
                            operator: ui_muted(),
                        };
                        let job = syntax::highlight_job(
                            content,
                            language,
                            FontId::monospace(scaled(11.0)),
                            &colors,
                        );
                        let max_height = ui.available_height().max(scaled(120.0));
                        ScrollArea::both()
                            .id_salt("sftp-preview-scroll")
                            .auto_shrink([false, false])
                            .max_height(max_height)
                            .show(ui, |ui| {
                                ui.add(
                                    egui::Label::new(job)
                                        .selectable(true)
                                        .wrap_mode(TextWrapMode::Extend),
                                );
                            });
                    }
                }
            }
        },
        |ui| {
            ui.add_space(2.0);
            ui.separator();
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui
                    .add_sized(
                        [scaled(82.0), scaled(28.0)],
                        egui::Button::new(
                            RichText::new(lang.text("关闭", "Close")).size(scaled(11.0)),
                        ),
                    )
                    .clicked()
                {
                    close_clicked = true;
                }
            });
        },
    );
    if close || close_clicked {
        state.close_sftp_preview();
    }
}
