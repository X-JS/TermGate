use eframe::egui::{self, RichText, vec2};
use termgate_core::model::{AuthKind, Host, HostId, HostStatus};

use crate::i18n::{Language, UNGROUPED, auth_label, group_label};
use crate::theme::*;

#[allow(clippy::large_enum_variant)]
pub enum Action {
    Save(Host),
    Cancel,
}

pub struct HostForm {
    pub editing: Option<HostId>,
    pub alias: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth: AuthKind,
    pub password: String,
    pub passphrase: String,
    pub key_path: String,
    pub agent_path: String,
    pub group: String,
    pub groups: Vec<String>,
    pub tags: String,
    pub proxy_jump: String,
    pub description: String,
    pub error: Option<String>,
}

impl HostForm {
    pub fn new(groups: Vec<String>) -> Self {
        let group = UNGROUPED.to_owned();
        let mut groups = groups;
        if !groups.contains(&group) {
            groups.push(group.clone());
        }
        Self {
            editing: None,
            alias: String::new(),
            host: String::new(),
            port: 22,
            username: String::new(),
            auth: AuthKind::Password,
            password: String::new(),
            passphrase: String::new(),
            key_path: "~/.ssh/id_ed25519".into(),
            agent_path: String::new(),
            group,
            groups,
            tags: String::new(),
            proxy_jump: String::new(),
            description: String::new(),
            error: None,
        }
    }

    #[allow(dead_code)]
    pub fn from_host(host: &Host, groups: Vec<String>) -> Self {
        let mut groups = groups;
        if !groups.contains(&host.group) {
            groups.push(host.group.clone());
        }
        Self {
            editing: Some(host.id),
            alias: host.alias.clone(),
            host: host.host.clone(),
            port: host.port,
            username: host.username.clone(),
            auth: host.auth,
            password: host.password.clone().unwrap_or_default(),
            passphrase: host.passphrase.clone().unwrap_or_default(),
            key_path: host.key_path.clone().unwrap_or_default(),
            agent_path: host.agent_path.clone().unwrap_or_default(),
            group: host.group.clone(),
            groups,
            tags: host.tags.join(", "),
            proxy_jump: host.proxy_jump.join(", "),
            description: host.description.clone(),
            error: None,
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, lang: Language) -> Option<Action> {
        let mut open = true;
        let mut action = None;

        egui::Window::new(if self.editing.is_some() {
            lang.text("编辑主机", "Edit host")
        } else {
            lang.text("新建主机", "New host")
        })
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .default_width(scaled(540.0))
        .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .show(ctx, |ui| {
            ui.add_space(2.0);
            egui::Grid::new("host-form-grid")
                .num_columns(2)
                .spacing([14.0, 8.0])
                .min_col_width(scaled(88.0))
                .show(ui, |ui| {
                    field_label(ui, lang.text("别名", "Alias"));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.alias)
                            .hint_text(lang.text("例如 web-01", "e.g. web-01"))
                            .desired_width(380.0),
                    );
                    ui.end_row();

                    field_label(ui, lang.text("地址", "Address"));
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.host)
                                .hint_text(lang.text(
                                    "10.0.0.5 或 example.com",
                                    "10.0.0.5 or example.com",
                                ))
                                .desired_width(280.0),
                        );
                        ui.label(
                            RichText::new(lang.text("端口", "Port"))
                                .size(scaled(10.0))
                                .color(FAINT),
                        );
                        ui.add(egui::DragValue::new(&mut self.port).range(1..=65535));
                    });
                    ui.end_row();

                    field_label(ui, lang.text("用户", "User"));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.username)
                            .hint_text("deploy")
                            .desired_width(220.0),
                    );
                    ui.end_row();

                    field_label(ui, lang.text("认证", "Auth"));
                    egui::ComboBox::from_id_salt("auth-kind")
                        .selected_text(auth_label(lang, self.auth))
                        .width(160.0)
                        .show_ui(ui, |ui| {
                            for kind in [AuthKind::Password, AuthKind::Key, AuthKind::Agent] {
                                ui.selectable_value(
                                    &mut self.auth,
                                    kind,
                                    auth_label(lang, kind),
                                );
                            }
                        });
                    ui.end_row();

                    match self.auth {
                        AuthKind::Password => {
                            field_label(ui, lang.text("密码", "Password"));
                            ui.add(
                                egui::TextEdit::singleline(&mut self.password)
                                    .password(true)
                                    .hint_text(lang.text("保存后加密存储", "Encrypted at rest"))
                                    .desired_width(220.0),
                            );
                            ui.end_row();
                        }
                        AuthKind::Key => {
                            field_label(ui, lang.text("私钥", "Private key"));
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.key_path)
                                        .desired_width(300.0),
                                );
                                if ui.button(lang.text("浏览…", "Browse…")).clicked() {}
                            });
                            ui.end_row();

                            field_label(ui, lang.text("私钥口令", "Key passphrase"));
                            ui.add(
                                egui::TextEdit::singleline(&mut self.passphrase)
                                    .password(true)
                                    .hint_text(lang.text(
                                        "没有口令可留空，保存后加密存储",
                                        "Leave empty if none; encrypted at rest",
                                    ))
                                    .desired_width(300.0),
                            );
                            ui.end_row();
                        }
                        AuthKind::Agent => {
                            field_label(ui, "Agent");
                            ui.add(
                                egui::TextEdit::singleline(&mut self.agent_path)
                                    .hint_text(lang.text(
                                        "留空自动检测 SSH_AUTH_SOCK / OpenSSH 命名管道",
                                        "Leave empty to auto-detect SSH_AUTH_SOCK / OpenSSH named pipe",
                                    ))
                                    .desired_width(380.0),
                            );
                            ui.end_row();
                        }
                    }

                    field_label(ui, lang.text("分组", "Group"));
                    egui::ComboBox::from_id_salt("host-group")
                        .selected_text(group_label(lang, &self.group))
                        .width(220.0)
                        .show_ui(ui, |ui| {
                            for group in &self.groups {
                                ui.selectable_value(
                                    &mut self.group,
                                    group.clone(),
                                    group_label(lang, group),
                                );
                            }
                        });
                    ui.end_row();

                    field_label(ui, lang.text("标签", "Tags"));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.tags)
                            .hint_text(lang.text(
                                "web, nginx（逗号分隔）",
                                "web, nginx (comma separated)",
                            ))
                            .desired_width(380.0),
                    );
                    ui.end_row();

                    field_label(ui, lang.text("描述", "Description"));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.description)
                            .hint_text(lang.text("备注", "Notes"))
                            .desired_width(380.0),
                    );
                    ui.end_row();
                });

            if let Some(error) = &self.error {
                ui.add_space(4.0);
                ui.label(RichText::new(error).size(scaled(11.0)).color(RED));
            }

            ui.add_space(8.0);
            ui.separator();
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_sized(
                            [86.0, 30.0],
                            egui::Button::new(
                                RichText::new(lang.text("保存", "Save"))
                                    .size(scaled(12.0))
                                    .color(TEXT),
                            )
                            .fill(ACCENT_SOFT)
                            .stroke(egui::Stroke::new(1.0, ACCENT.gamma_multiply(0.55))),
                        )
                        .clicked()
                    {
                        match self.build(lang) {
                            Ok(host) => {
                                action = Some(Action::Save(host));
                            }
                            Err(error) => self.error = Some(error),
                        }
                    }
                    if ui
                        .add_sized(
                            [86.0, 30.0],
                            egui::Button::new(
                                RichText::new(lang.text("取消", "Cancel")).size(scaled(12.0)),
                            ),
                        )
                        .clicked()
                    {
                        action = Some(Action::Cancel);
                    }
                    ui.label(
                        RichText::new(lang.text(
                            "密码和私钥不会写入日志",
                            "Passwords and keys are never written to logs",
                        ))
                        .size(scaled(9.5))
                        .color(FAINT),
                    );
                });
            });
        });

        if action.is_some() {
            open = false;
        }
        if !open && action.is_none() {
            action = Some(Action::Cancel);
        }
        action
    }

    fn build(&self, lang: Language) -> Result<Host, String> {
        let alias = self.alias.trim();
        if alias.is_empty() {
            return Err(lang.text("别名不能为空", "Alias cannot be empty").into());
        }
        if !alias
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
        {
            return Err(lang
                .text(
                    "别名只能包含字母、数字、点、下划线和连字符",
                    "Alias may only contain letters, digits, dots, underscores, and hyphens",
                )
                .into());
        }
        let host = self.host.trim();
        if host.is_empty() {
            return Err(lang.text("地址不能为空", "Address cannot be empty").into());
        }
        let username = self.username.trim();
        if username.is_empty() {
            return Err(lang.text("用户不能为空", "User cannot be empty").into());
        }
        if self.auth == AuthKind::Password && self.password.is_empty() {
            return Err(lang
                .text(
                    "密码认证需要填写密码",
                    "Password authentication requires a password",
                )
                .into());
        }
        if self.auth == AuthKind::Key && self.key_path.trim().is_empty() {
            return Err(lang
                .text(
                    "私钥认证需要填写私钥路径",
                    "Key authentication requires a private key path",
                )
                .into());
        }

        Ok(Host {
            id: self.editing.unwrap_or(0),
            alias: alias.to_owned(),
            host: host.to_owned(),
            port: self.port,
            username: username.to_owned(),
            auth: self.auth,
            key_path: (self.auth == AuthKind::Key)
                .then(|| self.key_path.trim().to_owned())
                .filter(|path| !path.is_empty()),
            agent_path: (self.auth == AuthKind::Agent)
                .then(|| self.agent_path.trim().to_owned())
                .filter(|path| !path.is_empty()),
            password: (self.auth == AuthKind::Password)
                .then(|| self.password.clone())
                .filter(|password| !password.is_empty()),
            passphrase: (self.auth == AuthKind::Key)
                .then(|| self.passphrase.clone())
                .filter(|passphrase| !passphrase.is_empty()),
            group: if self.group.trim().is_empty() {
                UNGROUPED.into()
            } else {
                self.group.trim().to_owned()
            },
            tags: self
                .tags
                .split(',')
                .map(str::trim)
                .filter(|tag| !tag.is_empty())
                .map(str::to_owned)
                .collect(),
            description: self.description.trim().to_owned(),
            proxy_jump: self
                .proxy_jump
                .split(',')
                .map(str::trim)
                .filter(|jump| !jump.is_empty())
                .map(str::to_owned)
                .collect(),
            status: HostStatus::Disconnected,
        })
    }
}

impl Default for HostForm {
    fn default() -> Self {
        Self::new(Vec::new())
    }
}

fn field_label(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(scaled(11.0)).color(MUTED));
}
