use eframe::egui::{self, RichText};
use termgate_core::model::HostId;

use crate::i18n::Language;
use crate::theme::*;

pub enum Action {
    Submit(HostId, String),
    Cancel,
}

pub struct PasswordPrompt {
    host_id: HostId,
    alias: String,
    password: String,
    focus: bool,
}

impl PasswordPrompt {
    pub fn new(host_id: HostId, alias: impl Into<String>) -> Self {
        Self {
            host_id,
            alias: alias.into(),
            password: String::new(),
            focus: true,
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, lang: Language) -> Option<Action> {
        let mut action = None;
        egui::Window::new(lang.text("需要密码", "Password required"))
            .collapsible(false)
            .resizable(false)
            .default_width(scaled(400.0))
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.add_space(2.0);
                ui.label(
                    RichText::new(if lang.is_zh() {
                        format!("主机 {} 没有保存密码", self.alias)
                    } else {
                        format!("No saved password for {}", self.alias)
                    })
                        .size(scaled(11.5))
                        .color(ui_muted()),
                );
                ui.label(
                    RichText::new(lang.text(
                        "连接成功后会用系统钥匙串主密钥加密保存，不会写入日志。",
                        "Saved encrypted with the OS keychain after a successful connection. Never written to logs.",
                    ))
                        .size(scaled(9.5))
                        .color(ui_faint()),
                );
                ui.add_space(6.0);
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.password)
                        .password(true)
                        .hint_text(lang.text("SSH 密码", "SSH password"))
                        .desired_width(f32::INFINITY),
                );
                if self.focus {
                    response.request_focus();
                    self.focus = false;
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_sized(
                                [80.0, 28.0],
                                egui::Button::new(
                                    RichText::new(lang.text("连接", "Connect"))
                                        .size(scaled(11.5))
                                        .color(ui_text()),
                                )
                                    .fill(ui_accent_soft()),
                            )
                            .clicked()
                        {
                            action = Some(Action::Submit(self.host_id, self.password.clone()));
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
                            action = Some(Action::Cancel);
                        }
                    });
                });
            });
        action
    }
}
