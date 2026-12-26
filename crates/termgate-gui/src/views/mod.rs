use eframe::egui::{self, Align2, RichText, Stroke, vec2};

use crate::theme::*;

pub mod groups;
pub mod host_form;
pub mod hosts;
pub mod panel;
pub mod password;
pub mod settings;
pub mod sftp_preview;
pub(crate) mod syntax;
pub mod terminal;

/// Right-aligned popup sidebar matching the transfer list style.
/// `body` fills the area between the header and the bottom `footer`; the footer
/// is laid out bottom-up and pinned to the bottom edge of the sidebar.
/// Returns `true` when the sidebar should close.
pub fn sidebar(
    ctx: &egui::Context,
    id: &str,
    title: &str,
    close_hover: &str,
    width: f32,
    allow_outside_close: bool,
    body: impl FnOnce(&mut egui::Ui),
    footer: impl FnOnce(&mut egui::Ui),
) -> bool {
    let screen = ctx.input(|input| input.content_rect());
    let width = scaled(width).min((screen.width() - 24.0).max(240.0));
    let height = (screen.height() - 20.0).max(120.0);
    let mut close = false;
    let sidebar = egui::Area::new(egui::Id::unique(id))
        .order(egui::Order::Foreground)
        .anchor(Align2::RIGHT_TOP, vec2(0.0, 0.0))
        .show(ctx, |ui| {
            egui::Frame::default()
                .fill(ui_panel())
                .stroke(Stroke::new(1.0, ui_border()))
                .inner_margin(egui::Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width(width);
                    ui.set_min_height(height);
                    let content_rect =
                        egui::Rect::from_min_size(ui.cursor().min, vec2(width, height));
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(title)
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
                                    .on_hover_text(close_hover)
                                    .clicked()
                                {
                                    close = true;
                                }
                            },
                        );
                    });
                    ui.separator();
                    let body_top = ui.cursor().top();
                    let footer_height = scaled(48.0);
                    let footer_rect = egui::Rect::from_min_max(
                        egui::pos2(content_rect.left(), content_rect.bottom() - footer_height),
                        content_rect.max,
                    );
                    let body_rect = egui::Rect::from_min_max(
                        egui::pos2(content_rect.left(), body_top),
                        egui::pos2(content_rect.right(), footer_rect.top()),
                    );
                    let mut body_ui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(body_rect)
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                    );
                    body(&mut body_ui);
                    let mut footer_ui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(footer_rect)
                            .layout(egui::Layout::bottom_up(egui::Align::Min)),
                    );
                    footer(&mut footer_ui);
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
    close
}
