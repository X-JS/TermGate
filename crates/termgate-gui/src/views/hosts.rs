use std::collections::BTreeMap;

use eframe::egui::{
    self, Align2, Color32, FontId, Rect, RichText, ScrollArea, Sense, Stroke, pos2, vec2,
};
use termgate_core::model::{Host, HostId, HostStatus};

use crate::i18n::{Language, group_label};
use crate::state::{AppState, status_color};
use crate::theme::*;

#[derive(Default)]
pub struct Action {
    pub new_host: bool,
    pub open_host: Option<HostId>,
    pub disconnect_host: Option<HostId>,
    pub edit_host: Option<HostId>,
    pub delete_host: Option<HostId>,
}

pub fn show(ui: &mut egui::Ui, state: &mut AppState) -> Action {
    let mut action = Action::default();
    let lang = state.settings.language;

    ui.horizontal(|ui| {
        ui.label(
            RichText::new(lang.text("主机", "Hosts"))
                .size(scaled(12.0))
                .strong()
                .color(MUTED),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add(
                    egui::Button::new(RichText::new("«").size(scaled(14.0)).color(FAINT))
                        .frame(false),
                )
                .on_hover_text(lang.text("隐藏主机面板", "Hide host panel"))
                .clicked()
            {
                state.left_open = false;
            }
            ui.label(
                RichText::new(format!("{}", state.hosts.len()))
                    .size(scaled(10.0))
                    .color(FAINT),
            );
        });
    });
    ui.add_space(4.0);

    ui.add(
        egui::TextEdit::singleline(&mut state.search)
            .hint_text(lang.text("搜索主机、地址、标签…", "Search hosts, addresses, tags…"))
            .desired_width(f32::INFINITY)
            .margin(vec2(8.0, 6.0)),
    );
    ui.add_space(6.0);

    if ui
        .add_sized(
            [ui.available_width(), 31.0],
            egui::Button::new(
                RichText::new(lang.text("＋  新建主机", "＋  New host"))
                    .size(scaled(12.5))
                    .color(TEXT),
            )
            .fill(ACCENT_SOFT)
            .stroke(Stroke::new(1.0, ACCENT.gamma_multiply(0.45))),
        )
        .clicked()
    {
        action.new_host = true;
    }
    ui.add_space(8.0);

    let needle = state.search.trim().to_lowercase();
    let mut by_group: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (index, host) in state.hosts.iter().enumerate() {
        if !needle.is_empty()
            && !host.alias.to_lowercase().contains(&needle)
            && !host.host.to_lowercase().contains(&needle)
            && !host.username.to_lowercase().contains(&needle)
            && !host
                .tags
                .iter()
                .any(|tag| tag.to_lowercase().contains(&needle))
        {
            continue;
        }
        by_group.entry(host.group.clone()).or_default().push(index);
    }
    // Follow the user-defined group order, then show any unknown groups last.
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    for group in &state.groups {
        if let Some(indices) = by_group.remove(group) {
            groups.push((group.clone(), indices));
        }
    }
    groups.extend(by_group);

    let active_host = state.active_host().map(|host| host.id);
    let mut clicked = None;
    let list_height = (ui.available_height() - 8.0).max(120.0);

    ScrollArea::vertical()
        .auto_shrink([false, false])
        .max_height(list_height)
        .show(ui, |ui| {
            if groups.is_empty() {
                ui.add_space(24.0);
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new(lang.text("没有匹配的主机", "No matching hosts"))
                            .size(scaled(12.0))
                            .color(FAINT),
                    );
                });
                return;
            }

            for (group, indices) in groups {
                egui::CollapsingHeader::new(
                    RichText::new(format!(
                        "{}  ·  {}",
                        group_label(lang, &group),
                        indices.len()
                    ))
                    .size(scaled(10.5))
                    .color(FAINT),
                )
                .id_salt(format!("host-group-{group}"))
                .default_open(true)
                .show(ui, |ui| {
                    ui.add_space(2.0);
                    for index in indices {
                        let host = &state.hosts[index];
                        if host_row(ui, host, active_host == Some(host.id), lang, &mut action) {
                            clicked = Some(host.id);
                        }
                    }
                    ui.add_space(4.0);
                });
            }
        });

    if let Some(host_id) = clicked {
        action.open_host = Some(host_id);
    }

    action
}

fn host_row(
    ui: &mut egui::Ui,
    host: &Host,
    active: bool,
    lang: Language,
    action: &mut Action,
) -> bool {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, scaled(54.0)), Sense::click());
    let painter = ui.painter();

    let bg = if active {
        ACCENT_SOFT
    } else if response.hovered() {
        HOVER
    } else {
        Color32::TRANSPARENT
    };
    painter.rect_filled(rect, 8.0, bg);
    if active {
        painter.rect_filled(
            Rect::from_min_size(rect.min, vec2(3.0, rect.height())),
            1.5,
            ACCENT,
        );
    }

    let dot = pos2(rect.left() + scaled(17.0), rect.top() + scaled(18.0));
    painter.circle_filled(dot, scaled(4.0), status_color(host.status));

    painter.text(
        pos2(rect.left() + scaled(29.0), rect.top() + scaled(8.0)),
        Align2::LEFT_TOP,
        &host.alias,
        FontId::proportional(scaled(13.5)),
        text_color(active),
    );
    painter.text(
        pos2(rect.left() + scaled(29.0), rect.top() + scaled(28.0)),
        Align2::LEFT_TOP,
        host.endpoint(),
        FontId::monospace(scaled(10.5)),
        MUTED,
    );

    if let Some(tag) = host.tags.first() {
        painter.text(
            pos2(rect.right() - scaled(10.0), rect.top() + scaled(10.0)),
            Align2::RIGHT_TOP,
            tag,
            FontId::proportional(scaled(9.5)),
            FAINT,
        );
    }

    response.context_menu(|ui| {
        let running = matches!(host.status, HostStatus::Connected | HostStatus::Connecting);
        if running {
            if ui.button(lang.text("关闭", "Close")).clicked() {
                action.disconnect_host = Some(host.id);
                ui.close();
            }
        } else if ui.button(lang.text("连接", "Connect")).clicked() {
            action.open_host = Some(host.id);
            ui.close();
        }
        if ui.button(lang.text("编辑", "Edit")).clicked() {
            action.edit_host = Some(host.id);
            ui.close();
        }
        ui.separator();
        if ui
            .button(RichText::new(lang.text("删除", "Delete")).color(RED))
            .clicked()
        {
            action.delete_host = Some(host.id);
            ui.close();
        }
    });

    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let clicked = response.clicked();
    response.on_hover_text(lang.text("右键：编辑 / 删除", "Right-click: edit / delete"));
    clicked
}

fn text_color(active: bool) -> Color32 {
    if active { ACCENT } else { TEXT }
}
