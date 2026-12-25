use std::collections::HashMap;

use eframe::egui::{self, RichText};

use crate::i18n::{Language, group_label};
use crate::theme::*;

#[derive(Default)]
pub struct GroupManager {
    pub open: bool,
    pub draft: String,
    pub edit: Option<String>,
    pub edit_name: String,
    pub edit_order: usize,
    pub delete: Option<String>,
    pub error: Option<String>,
}

impl GroupManager {
    pub fn request_delete(&mut self, group: &str, count: usize, lang: Language) {
        if count > 0 {
            self.delete = None;
            self.error = Some(
                lang.text(
                    "分组中存在主机成员，不能删除分组",
                    "This group still contains hosts and cannot be deleted",
                )
                .to_owned(),
            );
        } else {
            self.error = None;
            self.delete = Some(group.to_owned());
        }
    }

    pub fn cancel_delete(&mut self) {
        self.delete = None;
        self.error = None;
    }

    pub fn reset_delete_state(&mut self) {
        self.delete = None;
        self.error = None;
    }
}

pub enum Action {
    Add(String),
    Edit {
        from: String,
        name: String,
        order: usize,
    },
    Delete(String),
}

pub fn show(
    ctx: &egui::Context,
    manager: &mut GroupManager,
    groups: &[String],
    counts: &HashMap<String, usize>,
    lang: Language,
    allow_outside_close: bool,
) -> Option<Action> {
    let mut open = manager.open;
    let mut close = false;
    let mut action = None;

    let sidebar_close = crate::views::sidebar(
        ctx,
        "group-manager-sidebar",
        lang.text("分组管理", "Group management"),
        lang.text("关闭分组管理", "Close group management"),
        440.0,
        allow_outside_close,
        |ui| {
            ui.add_space(2.0);
            ui.label(
                RichText::new(lang.text(
                    "分组仅影响主机列表展示，只能删除不包含主机的空分组。",
                    "Groups only affect the host list; only empty groups can be deleted.",
                ))
                .size(scaled(9.5))
                .color(ui_faint()),
            );
            ui.add_space(8.0);

            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut manager.draft)
                        .hint_text(lang.text("新分组名称", "New group name"))
                        .desired_width(ui.available_width() - 92.0),
                );
                if ui
                    .add_sized(
                        [84.0, 28.0],
                        egui::Button::new(
                            RichText::new(lang.text("新建", "Create"))
                                .size(scaled(11.5))
                                .color(ui_text()),
                        )
                        .fill(ui_accent_soft()),
                    )
                    .clicked()
                {
                    let name = manager.draft.trim().to_owned();
                    if name.is_empty() {
                        manager.error = Some(
                            lang.text("分组名不能为空", "Group name cannot be empty")
                                .into(),
                        );
                    } else if groups.iter().any(|group| group == &name) {
                        manager.error = Some(
                            lang.text("分组名已存在", "Group name already exists")
                                .into(),
                        );
                    } else {
                        manager.error = None;
                        manager.draft.clear();
                        action = Some(Action::Add(name));
                    }
                }
            });

            if let Some(error) = &manager.error {
                ui.add_space(4.0);
                ui.label(RichText::new(error).size(scaled(10.0)).color(ui_red()));
            }
            ui.add_space(6.0);
            ui.separator();
            ui.add_space(4.0);

            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .max_height(ui.available_height().max(scaled(120.0)))
                .show(ui, |ui| {
            for (index, group) in groups.iter().enumerate() {
                let count = counts.get(group).copied().unwrap_or(0);
                let display = group_label(lang, group);
                ui.horizontal(|ui| {
                    let deleting = manager.delete.as_deref() == Some(group.as_str());

                    if deleting {
                        ui.label(
                            RichText::new(if lang.is_zh() {
                                format!("删除分组「{display}」？")
                            } else {
                                format!("Delete group \"{display}\"?")
                            })
                            .size(scaled(10.5))
                            .color(ui_yellow()),
                        );
                        if ui
                            .button(
                                RichText::new(lang.text("确认", "Confirm"))
                                    .size(scaled(10.5))
                                    .color(ui_red()),
                            )
                            .clicked()
                        {
                            action = Some(Action::Delete(group.clone()));
                        }
                        if ui
                            .button(RichText::new(lang.text("取消", "Cancel")).size(scaled(10.5)))
                            .clicked()
                        {
                            manager.cancel_delete();
                        }
                    } else {
                        ui.label(
                            RichText::new(format!("{}.  {display}", index + 1))
                                .size(scaled(11.5))
                                .color(ui_text()),
                        );
                        ui.label(
                            RichText::new(if lang.is_zh() {
                                format!("{count} 台主机")
                            } else {
                                format!("{count} hosts")
                            })
                            .size(scaled(9.5))
                            .color(ui_faint()),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(lang.text("删除", "Delete"))
                                            .size(scaled(9.5))
                                            .color(ui_faint()),
                                    )
                                    .frame(false),
                                )
                                .clicked()
                            {
                                manager.request_delete(group, count, lang);
                            }
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(lang.text("编辑", "Edit")).size(scaled(9.5)),
                                    )
                                    .frame(false),
                                )
                                .clicked()
                            {
                                manager.edit = Some(group.clone());
                                manager.edit_name = group.clone();
                                manager.edit_order = index + 1;
                                manager.error = None;
                            }
                        });
                    }
                });
                ui.add_space(2.0);
            }
                });
        },
        |ui| {
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_sized(
                                [82.0, 28.0],
                                egui::Button::new(
                                    RichText::new(lang.text("关闭", "Close")).size(scaled(11.0)),
                                ),
                            )
                            .clicked()
                        {
                            close = true;
                        }
                    });
                });
                ui.separator();
        },
    );
    if sidebar_close {
        close = true;
    }

    if close {
        open = false;
    }
    if !open {
        manager.reset_delete_state();
    }
    manager.open = open;

    if let Some(from) = manager.edit.clone() {
        let mut edit_open = true;
        let mut save = false;
        let mut cancel = false;
        egui::Window::new(lang.text("编辑分组", "Edit group"))
            .open(&mut edit_open)
            .collapsible(false)
            .resizable(false)
            .default_width(scaled(340.0))
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.add_space(2.0);
                egui::Grid::new("group-edit-grid")
                    .num_columns(2)
                    .spacing([10.0, 8.0])
                    .min_col_width(80.0)
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(lang.text("分组名", "Group name"))
                                .size(scaled(11.0))
                                .color(ui_muted()),
                        );
                        ui.add(
                            egui::TextEdit::singleline(&mut manager.edit_name).desired_width(210.0),
                        );
                        ui.end_row();

                        ui.label(
                            RichText::new(lang.text("排序", "Order"))
                                .size(scaled(11.0))
                                .color(ui_muted()),
                        );
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::DragValue::new(&mut manager.edit_order)
                                    .range(1..=groups.len().max(1)),
                            );
                            ui.label(
                                RichText::new(
                                    lang.text("数字越小越靠前", "Lower numbers appear first"),
                                )
                                .size(scaled(9.5))
                                .color(ui_faint()),
                            );
                        });
                        ui.end_row();
                    });

                if let Some(error) = &manager.error {
                    ui.add_space(4.0);
                    ui.label(RichText::new(error).size(scaled(10.0)).color(ui_red()));
                }

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_sized(
                                [80.0, 28.0],
                                egui::Button::new(
                                    RichText::new(lang.text("保存", "Save"))
                                        .size(scaled(11.5))
                                        .color(ui_text()),
                                )
                                .fill(ui_accent_soft()),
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

        if save {
            let name = manager.edit_name.trim().to_owned();
            if name.is_empty() {
                manager.error = Some(
                    lang.text("分组名不能为空", "Group name cannot be empty")
                        .into(),
                );
            } else if name != from && groups.iter().any(|group| group == &name) {
                manager.error = Some(
                    lang.text("分组名已存在", "Group name already exists")
                        .into(),
                );
            } else {
                manager.error = None;
                action = Some(Action::Edit {
                    from,
                    name,
                    order: manager.edit_order,
                });
            }
        } else if cancel || !edit_open {
            manager.edit = None;
            manager.error = None;
        }
    }

    action
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_delete_rejects_non_empty_group_and_clears_pending_delete() {
        let mut manager = GroupManager {
            delete: Some("Empty".into()),
            ..Default::default()
        };
        manager.request_delete("Production", 2, Language::English);
        assert!(manager.delete.is_none());
        assert!(
            manager
                .error
                .as_deref()
                .unwrap()
                .contains("cannot be deleted")
        );
    }

    #[test]
    fn request_delete_accepts_empty_group_and_clears_error() {
        let mut manager = GroupManager {
            error: Some("old".into()),
            ..Default::default()
        };
        manager.request_delete("Empty", 0, Language::English);
        assert_eq!(manager.delete.as_deref(), Some("Empty"));
        assert!(manager.error.is_none());
    }

    #[test]
    fn cancel_and_reset_clear_delete_and_error() {
        let mut manager = GroupManager {
            delete: Some("Empty".into()),
            error: Some("err".into()),
            ..Default::default()
        };
        manager.cancel_delete();
        assert!(manager.delete.is_none());
        assert!(manager.error.is_none());
        manager.delete = Some("Empty".into());
        manager.error = Some("err".into());
        manager.reset_delete_state();
        assert!(manager.delete.is_none());
        assert!(manager.error.is_none());
    }
}
