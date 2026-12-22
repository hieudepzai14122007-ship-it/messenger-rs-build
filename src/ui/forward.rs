//! "Forward": send a message again in other chats. The dialog lists the chats
//! (with a search field); each has its own Send button, which turns into "Sent".

use egui::{
    Align, CornerRadius, FontId, Frame, Id, Margin, RichText, ScrollArea, Sense, TextEdit, pos2,
    vec2,
};

use super::{App, fonts, text, theme, widgets};
use crate::model::{ThreadKey, UiCommand};

const ROW_HEIGHT: f32 = 52.0;
const AVATAR_RADIUS: f32 = 18.0;

/// The open "Forward" dialog.
pub(super) struct Forward {
    /// The chat the message is in, and its id.
    from: ThreadKey,
    message_id: String,
    /// A line about the message ("Photo", its text…).
    preview: String,
    query: String,
    /// Chats it was sent to.
    sent: Vec<ThreadKey>,
    focused: bool,
}

impl Forward {
    pub(super) fn new(from: ThreadKey, message_id: String, preview: String) -> Self {
        Self {
            from,
            message_id,
            preview,
            query: String::new(),
            sent: Vec::new(),
            focused: false,
        }
    }
}

/// The chats offered, in list order: those whose name matches `query` (folded).
pub(super) fn offered(
    keys: &[ThreadKey],
    name_of: impl Fn(ThreadKey) -> Option<String>,
    query: &str,
) -> Vec<ThreadKey> {
    keys.iter()
        .copied()
        .filter(|k| name_of(*k).is_some_and(|n| query.is_empty() || text::fold(&n).contains(query)))
        .collect()
}

impl App {
    pub(super) fn forward_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.forward.take() else {
            return;
        };
        let p = theme::palette(ctx);
        let query = text::fold(dialog.query.trim());
        let keys = self.store.sorted_keys().to_vec();
        let chats = offered(
            &keys,
            |k| {
                // Found by nickname and by own name.
                let t = self.store.thread(k)?;
                let real = t.real_name.as_deref().unwrap_or_default();
                Some(format!("{}\n{real}", t.name))
            },
            &query,
        );

        let mut send_to = None;
        let mut close = false;
        let frame = Frame::popup(&ctx.global_style())
            .inner_margin(Margin::same(20))
            .corner_radius(CornerRadius::same(12));
        let list_height = (ctx.content_rect().height() - 260.0).clamp(120.0, 380.0);
        let modal = egui::Modal::new(Id::unique("forward"))
            .frame(frame)
            .show(ctx, |ui| {
                ui.set_width(400.0);
                ui.label(
                    RichText::new("Forward")
                        .font(FontId::new(17.0, fonts::bold()))
                        .color(p.text),
                );
                ui.add_space(6.0);
                // The message, one line.
                Frame::new()
                    .fill(p.field_bg)
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        let max = ui.available_width();
                        let line = dialog.preview.lines().next().unwrap_or_default();
                        let galley = widgets::one_line(
                            ui,
                            line,
                            FontId::proportional(13.5),
                            p.text_weak,
                            max,
                        );
                        ui.label(galley);
                    });
                ui.add_space(10.0);
                let field = ui.add(
                    TextEdit::singleline(&mut dialog.query)
                        .hint_text("Search chats")
                        .frame(
                            Frame::new()
                                .fill(p.field_bg)
                                .corner_radius(CornerRadius::same(18))
                                .inner_margin(Margin::symmetric(14, 8)),
                        )
                        .desired_width(f32::INFINITY),
                );
                if !dialog.focused {
                    field.request_focus();
                    dialog.focused = true;
                }
                // Enter sends to the first chat found.
                if field.lost_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
                    && !query.is_empty()
                {
                    send_to = chats.first().copied().filter(|k| !dialog.sent.contains(k));
                    // Ready for the next chat.
                    dialog.query.clear();
                    dialog.focused = false;
                }
                ui.add_space(8.0);
                ScrollArea::vertical()
                    .max_height(list_height)
                    .min_scrolled_height(list_height)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        if chats.is_empty() {
                            ui.add_space(8.0);
                            ui.label(RichText::new("No chats found.").color(p.text_weak));
                        }
                        for &key in &chats {
                            let Some(t) = self.store.thread(key) else {
                                continue;
                            };
                            let sent = dialog.sent.contains(&key);
                            if chat_row(ui, &p, t, sent) {
                                send_to = Some(key);
                            }
                        }
                    });
                ui.add_space(14.0);
                let row = vec2(ui.available_width(), 32.0);
                ui.allocate_ui_with_layout(row, egui::Layout::right_to_left(Align::Center), |ui| {
                    let label = if dialog.sent.is_empty() {
                        "Cancel"
                    } else {
                        "Done"
                    };
                    let done = egui::Button::new(label)
                        .corner_radius(CornerRadius::same(8))
                        .min_size(vec2(84.0, 32.0));
                    if ui.add(done).clicked() {
                        close = true;
                    }
                });
            });
        if modal.should_close() {
            close = true;
        }
        if let Some(to) = send_to {
            dialog.sent.push(to);
            self.send(UiCommand::Forward {
                from: dialog.from,
                message_id: dialog.message_id.clone(),
                to,
            });
        }
        if !close {
            self.forward = Some(dialog);
        } else if !dialog.sent.is_empty() {
            let n = dialog.sent.len();
            let msg = if n == 1 {
                "Forwarded.".to_string()
            } else {
                format!("Forwarded to {n} chats.")
            };
            self.notice = Some((msg, std::time::Instant::now()));
        }
    }
}

/// One chat: avatar, name and a Send button (or "Sent"). True when Send is clicked.
fn chat_row(
    ui: &mut egui::Ui,
    p: &theme::Palette,
    t: &crate::model::ThreadSummary,
    sent: bool,
) -> bool {
    let (name, seed) = (t.name.as_str(), t.key);
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, ROW_HEIGHT), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return false;
    }
    let painter = ui.painter_at(rect);
    let avatar = pos2(rect.left() + 8.0 + AVATAR_RADIUS, rect.center().y);
    widgets::avatar(
        &painter,
        avatar,
        AVATAR_RADIUS,
        name,
        seed,
        t.picture_url.as_deref(),
    );
    let button_w = 74.0;
    let left = avatar.x + AVATAR_RADIUS + 12.0;
    let max = (rect.right() - button_w - 16.0 - left).max(10.0);
    let galley = widgets::one_line(ui, name, FontId::proportional(15.0), p.text, max);
    let y = rect.center().y - galley.size().y / 2.0;
    painter.galley(pos2(left, y), galley, p.text);

    let button_rect = egui::Rect::from_center_size(
        pos2(rect.right() - 8.0 - button_w / 2.0, rect.center().y),
        vec2(button_w, 30.0),
    );
    let (label, fill, color) = if sent {
        ("Sent", p.field_bg, p.text_weak)
    } else {
        ("Send", p.accent, p.on_accent)
    };
    let button = egui::Button::new(
        RichText::new(label)
            .font(FontId::new(13.5, fonts::bold()))
            .color(color),
    )
    .fill(fill)
    .corner_radius(CornerRadius::same(15));
    let resp = ui.put(button_rect, button);
    !sent
        && resp
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offers_named_chats_matching_the_query_in_order() {
        let names = |k: ThreadKey| match k {
            1 => Some("Nguyễn Thị Hằng".to_string()),
            2 => Some("Book club".to_string()),
            3 => Some("Hằng's team".to_string()),
            _ => None,
        };
        let keys = [3, 1, 2, 4];
        assert_eq!(offered(&keys, names, ""), vec![3, 1, 2]);
        // Folded: no accents, any case.
        assert_eq!(offered(&keys, names, &text::fold("hang")), vec![3, 1]);
        assert_eq!(offered(&keys, names, "zzz"), Vec::<ThreadKey>::new());
    }
}
