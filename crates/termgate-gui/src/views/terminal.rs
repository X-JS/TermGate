use eframe::egui::{
    self, Align2, Color32, FontId, Frame, Margin, Rect, RichText, Sense, Stroke, pos2, vec2,
};
use termgate_core::model::{Host, HostStatus};

use crate::state::{AppState, status_color};
use crate::theme::*;

const CURSOR_BLINK_HZ: f64 = 1.6;
const CURSOR_REPAINT_INTERVAL: std::time::Duration = std::time::Duration::from_millis(300);

fn cursor_visible(status: HostStatus, remote_hidden: bool, time: f64) -> bool {
    status == HostStatus::Connected
        && !remote_hidden
        && ((time * CURSOR_BLINK_HZ) as i64).rem_euclid(2) == 0
}

#[derive(Default)]
pub struct Action {
    pub new_host: bool,
    pub close_tab: Option<u64>,
    pub input: Option<(u64, Vec<u8>)>,
    pub resize: Option<(u64, u16, u16)>,
}

pub fn show(ui: &mut egui::Ui, state: &mut AppState) -> Action {
    let lang = state.settings.language;
    let mut action = Action::default();

    ui.horizontal(|ui| {
        let tabs = state.tabs.clone();
        for tab in tabs {
            let active = state.active_tab == Some(tab.id);
            let frame = Frame::default()
                .fill(if active {
                    ui_panel_2()
                } else {
                    Color32::TRANSPARENT
                })
                .corner_radius(7.0)
                .inner_margin(Margin::symmetric(9, 5));
            let inner = frame.show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("●")
                            .size(scaled(9.0))
                            .color(status_color(tab.status)),
                    );
                    let label = RichText::new(&tab.title)
                        .size(scaled(12.0))
                        .color(if active { ui_text() } else { ui_muted() });
                    if ui.add(egui::Button::new(label).frame(false)).clicked() {
                        state.activate_tab(tab.id);
                    }
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("×").size(scaled(12.0)).color(ui_faint()),
                            )
                            .frame(false),
                        )
                        .clicked()
                    {
                        action.close_tab = Some(tab.id);
                    }
                });
            });
            if active {
                ui.painter().rect_stroke(
                    inner.response.rect,
                    7.0,
                    Stroke::new(1.0, ui_accent().gamma_multiply(0.35)),
                    egui::StrokeKind::Inside,
                );
            }
            ui.add_space(2.0);
        }

        if ui
            .add(
                egui::Button::new(RichText::new("＋").size(scaled(14.0)).color(ui_muted()))
                    .frame(false),
            )
            .on_hover_text(lang.text("新建标签", "New tab"))
            .clicked()
        {
            action.new_host = true;
        }
    });

    ui.add_space(6.0);

    let font_size = state.settings.terminal_font_size;
    let tab_id = state.active_tab;
    let host = state.active_host().cloned();
    match (tab_id, host) {
        (Some(tab_id), Some(host)) => {
            if let Some(buffer) = state.terminals.get_mut(&tab_id) {
                terminal_for(ui, &host, buffer, tab_id, font_size, lang, &mut action);
            }
        }
        _ => empty_state(ui, lang),
    }

    action
}

fn terminal_for(
    ui: &mut egui::Ui,
    host: &Host,
    buffer: &mut crate::state::TerminalBuffer,
    tab_id: u64,
    font_size: f32,
    lang: crate::i18n::Language,
    action: &mut Action,
) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("●  {}", host.alias))
                .size(scaled(11.5))
                .color(status_color(host.status)),
        );
        ui.label(
            RichText::new(host.endpoint())
                .size(scaled(10.5))
                .color(ui_faint()),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                RichText::new(format!("{} × {}", buffer.cols, buffer.rows))
                    .size(scaled(10.0))
                    .color(ui_faint()),
            );
            ui.label(
                RichText::new(lang.text(
                    "Ctrl+V 粘贴 · Ctrl+C 中断",
                    "Ctrl+V paste · Ctrl+C interrupt",
                ))
                .size(scaled(9.5))
                .color(ui_faint()),
            );
        });
    });
    ui.add_space(4.0);

    let font = FontId::monospace(font_size);
    let sample = ui
        .painter()
        .layout_no_wrap("W".to_owned(), font.clone(), Color32::WHITE);
    let metrics = sample.size();
    let cell_w = metrics.x.max(1.0);
    let row_h = metrics.y.max(1.0);
    // Center the visible glyph ink (not the full line box) within the cell.
    let ink_center_y = if sample.mesh_bounds.is_positive() {
        sample.mesh_bounds.center().y
    } else {
        row_h * 0.5
    };
    let cell_h = (font_size * 1.55).max(row_h);

    let size = vec2(ui.available_width(), ui.available_height().max(180.0));
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 10.0, ui_term_bg());
    painter.rect_stroke(
        rect,
        10.0,
        Stroke::new(1.0, ui_border()),
        egui::StrokeKind::Inside,
    );

    let inner = rect.shrink2(vec2(12.0, 10.0));
    let cols = ((inner.width() / cell_w).floor() as u16).max(1);
    let rows = ((inner.height() / cell_h).floor() as u16).max(1);
    buffer.resize(cols, rows);
    if buffer.last_sent != (cols, rows) {
        buffer.last_sent = (cols, rows);
        action.resize = Some((tab_id, cols, rows));
    }

    let scroll_delta = if response.hovered() {
        ui.input_mut(|input| {
            let delta = input.smooth_scroll_delta.y;
            if delta != 0.0 {
                input.smooth_scroll_delta.y = 0.0;
            }
            delta
        })
    } else {
        0.0
    };
    if scroll_delta != 0.0 {
        buffer.scroll_by_pixels(scroll_delta, cell_h);
    }

    if response.clicked() {
        ui.memory_mut(|memory| memory.request_focus(response.id));
    }
    let focused = ui.memory(|memory| memory.has_focus(response.id));
    if focused {
        // Keep Tab, arrows and Escape inside the terminal instead of using
        // them for egui focus navigation.
        ui.memory_mut(|memory| {
            memory.set_focus_lock_filter(
                response.id,
                egui::EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            );
        });
        let events = ui.input(|input| input.events.clone());
        let mut bytes = Vec::new();
        for event in events {
            if let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = &event
            {
                if modifiers.shift && !modifiers.ctrl {
                    match key {
                        egui::Key::PageUp => {
                            buffer.scroll_by_rows(rows as isize);
                            continue;
                        }
                        egui::Key::PageDown => {
                            buffer.scroll_by_rows(-(rows as isize));
                            continue;
                        }
                        egui::Key::Home => {
                            buffer.scroll_to_top();
                            continue;
                        }
                        egui::Key::End => {
                            buffer.scroll_to_bottom();
                            continue;
                        }
                        _ => {}
                    }
                }
            }
            encode_event(&event, &mut bytes);
        }
        if !bytes.is_empty() {
            buffer.scroll_to_bottom();
            action.input = Some((tab_id, bytes));
        }
    }

    let screen = buffer.parser.screen();
    let scroll_offset = screen.scrollback();
    let scrollback_len = screen.scrollback_len();
    for row in 0..rows {
        for col in 0..cols {
            let Some(cell) = screen.cell(row, col) else {
                continue;
            };
            let fg = map_color(cell.fgcolor(), ui_term_text());
            let bg = map_color(cell.bgcolor(), ui_term_bg());
            let cell_rect = Rect::from_min_size(
                pos2(
                    inner.left() + col as f32 * cell_w,
                    inner.top() + row as f32 * cell_h,
                ),
                vec2(cell_w, cell_h),
            );
            if bg != ui_term_bg() {
                painter.rect_filled(cell_rect, 0.0, bg);
            }
            let contents = cell.contents();
            if !contents.is_empty() {
                painter.text(
                    pos2(cell_rect.left(), cell_rect.center().y - ink_center_y),
                    Align2::LEFT_TOP,
                    contents,
                    font.clone(),
                    fg,
                );
            }
        }
    }

    let (cursor_row, cursor_col) = screen.cursor_position();
    let time = ui.ctx().input(|input| input.time);
    let remote_hidden = screen.hide_cursor();
    if host.status == HostStatus::Connected && !remote_hidden {
        ui.ctx().request_repaint_after(CURSOR_REPAINT_INTERVAL);
    }
    if scroll_offset == 0
        && cursor_visible(host.status, remote_hidden, time)
        && cursor_row < rows
        && cursor_col < cols
    {
        let center = pos2(
            inner.left() + (cursor_col as f32 + 0.5) * cell_w,
            inner.top() + (cursor_row as f32 + 0.5) * cell_h,
        );
        let cursor = Rect::from_center_size(center, vec2(cell_w, row_h.min(cell_h - 2.0).max(1.0)));
        painter.rect_filled(cursor, 1.0, ui_accent().gamma_multiply(0.8));
    }

    painter.text(
        pos2(rect.right() - 12.0, rect.bottom() - 10.0),
        Align2::RIGHT_BOTTOM,
        "UTF-8 · xterm-256color",
        FontId::monospace(scaled(9.0)),
        ui_faint(),
    );
    if scroll_offset > 0 {
        painter.text(
            pos2(rect.right() - 12.0, rect.top() + 10.0),
            Align2::RIGHT_TOP,
            format!("↑ {scroll_offset} / {scrollback_len}"),
            FontId::monospace(scaled(9.5)),
            ui_muted(),
        );
    }

    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
    }
}

fn encode_event(event: &egui::Event, bytes: &mut Vec<u8>) {
    match event {
        egui::Event::Text(text) => bytes.extend_from_slice(text.as_bytes()),
        egui::Event::Paste(text) => bytes.extend_from_slice(text.as_bytes()),
        // egui-winit translates Ctrl+C/Ctrl+X into clipboard events before the
        // terminal sees the key press; keep the classic terminal bytes.
        egui::Event::Copy => bytes.push(0x03),
        egui::Event::Cut => bytes.push(0x18),
        egui::Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } => {
            if modifiers.ctrl && modifiers.shift {
                return;
            }
            if modifiers.ctrl {
                if let Some(byte) = ctrl_byte(*key) {
                    bytes.push(byte);
                }
                return;
            }
            let sequence: Option<&[u8]> = match key {
                egui::Key::Enter => Some(b"\r"),
                egui::Key::Backspace => Some(b"\x7f"),
                egui::Key::Tab => Some(b"\t"),
                egui::Key::Escape => Some(b"\x1b"),
                egui::Key::ArrowUp => Some(b"\x1b[A"),
                egui::Key::ArrowDown => Some(b"\x1b[B"),
                egui::Key::ArrowRight => Some(b"\x1b[C"),
                egui::Key::ArrowLeft => Some(b"\x1b[D"),
                egui::Key::Home => Some(b"\x1b[H"),
                egui::Key::End => Some(b"\x1b[F"),
                egui::Key::Delete => Some(b"\x1b[3~"),
                egui::Key::PageUp => Some(b"\x1b[5~"),
                egui::Key::PageDown => Some(b"\x1b[6~"),
                egui::Key::Insert => Some(b"\x1b[2~"),
                egui::Key::F1 => Some(b"\x1bOP"),
                egui::Key::F2 => Some(b"\x1bOQ"),
                egui::Key::F3 => Some(b"\x1bOR"),
                egui::Key::F4 => Some(b"\x1bOS"),
                egui::Key::F5 => Some(b"\x1b[15~"),
                egui::Key::F6 => Some(b"\x1b[17~"),
                egui::Key::F7 => Some(b"\x1b[18~"),
                egui::Key::F8 => Some(b"\x1b[19~"),
                egui::Key::F9 => Some(b"\x1b[20~"),
                egui::Key::F10 => Some(b"\x1b[21~"),
                egui::Key::F11 => Some(b"\x1b[23~"),
                egui::Key::F12 => Some(b"\x1b[24~"),
                _ => None,
            };
            if let Some(sequence) = sequence {
                bytes.extend_from_slice(sequence);
            }
        }
        _ => {}
    }
}

fn ctrl_byte(key: egui::Key) -> Option<u8> {
    Some(match key {
        egui::Key::A => 0x01,
        egui::Key::B => 0x02,
        egui::Key::C => 0x03,
        egui::Key::D => 0x04,
        egui::Key::E => 0x05,
        egui::Key::F => 0x06,
        egui::Key::G => 0x07,
        egui::Key::H => 0x08,
        egui::Key::I => 0x09,
        egui::Key::J => 0x0a,
        egui::Key::K => 0x0b,
        egui::Key::L => 0x0c,
        egui::Key::M => 0x0d,
        egui::Key::N => 0x0e,
        egui::Key::O => 0x0f,
        egui::Key::P => 0x10,
        egui::Key::Q => 0x11,
        egui::Key::R => 0x12,
        egui::Key::S => 0x13,
        egui::Key::T => 0x14,
        egui::Key::U => 0x15,
        egui::Key::V => 0x16,
        egui::Key::W => 0x17,
        egui::Key::X => 0x18,
        egui::Key::Y => 0x19,
        egui::Key::Z => 0x1a,
        _ => return None,
    })
}

fn map_color(color: vt100::Color, default: Color32) -> Color32 {
    if crate::theme::is_light() {
        match color {
            // ANSI white/bright-white are unreadable on a light background.
            vt100::Color::Idx(7) => return Color32::from_rgb(110, 118, 129),
            vt100::Color::Idx(15) => return Color32::from_rgb(45, 55, 65),
            _ => {}
        }
    }
    match color {
        vt100::Color::Default => default,
        vt100::Color::Idx(index) => match index {
            0 => Color32::from_rgb(0, 0, 0),
            1 => Color32::from_rgb(205, 49, 49),
            2 => Color32::from_rgb(13, 188, 121),
            3 => Color32::from_rgb(229, 229, 16),
            4 => Color32::from_rgb(36, 114, 200),
            5 => Color32::from_rgb(188, 63, 188),
            6 => Color32::from_rgb(17, 168, 205),
            7 => Color32::from_rgb(229, 229, 229),
            8 => Color32::from_rgb(102, 102, 102),
            9 => Color32::from_rgb(241, 76, 76),
            10 => Color32::from_rgb(35, 209, 139),
            11 => Color32::from_rgb(245, 245, 67),
            12 => Color32::from_rgb(59, 142, 234),
            13 => Color32::from_rgb(214, 112, 214),
            14 => Color32::from_rgb(41, 184, 219),
            15 => Color32::from_rgb(255, 255, 255),
            _ => Color32::from_rgb(
                40 + index.wrapping_mul(37),
                60 + index.wrapping_mul(53),
                80 + index.wrapping_mul(29),
            ),
        },
        vt100::Color::Rgb(r, g, b) => Color32::from_rgb(r, g, b),
    }
}

fn empty_state(ui: &mut egui::Ui, lang: crate::i18n::Language) {
    let size = vec2(ui.available_width(), ui.available_height().max(240.0));
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 10.0, ui_term_bg());
    painter.rect_stroke(
        rect,
        10.0,
        Stroke::new(1.0, ui_border()),
        egui::StrokeKind::Inside,
    );

    painter.text(
        rect.center() - vec2(0.0, 26.0),
        Align2::CENTER_CENTER,
        "TermGate",
        FontId::proportional(scaled(34.0)),
        ui_text(),
    );
    painter.text(
        rect.center() + vec2(0.0, 14.0),
        Align2::CENTER_CENTER,
        lang.text(
            "双击左侧主机发起 SSH 连接",
            "Double-click a host on the left to start a session",
        ),
        FontId::proportional(scaled(13.0)),
        ui_muted(),
    );
    painter.text(
        rect.center() + vec2(0.0, 40.0),
        Align2::CENTER_CENTER,
        lang.text(
            "单击主机查看会话面板   ·   Ctrl+N 新建主机",
            "Click a host for the session panel   ·   Ctrl+N new host",
        ),
        FontId::proportional(scaled(10.5)),
        ui_faint(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_c_stays_a_terminal_interrupt() {
        let mut bytes = Vec::new();
        encode_event(&egui::Event::Copy, &mut bytes);
        assert_eq!(bytes, vec![0x03]);
    }

    #[test]
    fn pasted_text_is_forwarded_to_the_pty() {
        let mut bytes = Vec::new();
        encode_event(&egui::Event::Paste("ls -la".into()), &mut bytes);
        assert_eq!(bytes, b"ls -la");
    }

    #[test]
    fn cursor_blinks_only_while_connected_and_visible() {
        let even = 0.0;
        let odd = 0.7;
        assert!(cursor_visible(HostStatus::Connected, false, even));
        assert!(!cursor_visible(HostStatus::Connected, false, odd));
        for status in [
            HostStatus::Connecting,
            HostStatus::Disconnected,
            HostStatus::Error,
        ] {
            assert!(!cursor_visible(status, false, even));
            assert!(!cursor_visible(status, false, odd));
        }
        assert!(!cursor_visible(HostStatus::Connected, true, even));
        assert!(!cursor_visible(HostStatus::Connected, true, odd));
    }
}
