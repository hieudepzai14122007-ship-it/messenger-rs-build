//! Reactions: the quick emoji set, the pill under a message and the emoji picker.

use egui::{Align2, CornerRadius, FontId, Id, Rect, Response, Sense, Stroke, Ui, pos2, vec2};

use super::{theme, widgets};
use crate::model::Reaction;

/// Messenger's default reactions (love, haha, wow, sad, angry, like), without
/// variation selectors, the way Messenger stores them.
pub const QUICK: [&str; 6] = [
    "\u{2764}",
    "\u{1f606}",
    "\u{1f62e}",
    "\u{1f622}",
    "\u{1f620}",
    "\u{1f44d}",
];

/// What each quick reaction is called (tooltips).
const QUICK_NAMES: [&str; 6] = ["Love", "Haha", "Wow", "Sad", "Angry", "Like"];

/// One emoji and the people who reacted with it.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub emoji: String,
    pub names: Vec<String>,
}

/// An emoji as drawn: variation selectors make some fonts show a box.
pub fn display(emoji: &str) -> String {
    emoji
        .chars()
        .filter(|c| !matches!(c, '\u{fe0e}' | '\u{fe0f}'))
        .collect()
}

/// The bundled emoji font has no colours: tint the usual reactions the way
/// Messenger colours them (red love, blue like, yellow faces, orange angry).
pub fn tint(emoji: &str, default: egui::Color32) -> egui::Color32 {
    use egui::Color32;
    match display(emoji).as_str() {
        "\u{2764}" | "\u{1f496}" | "\u{1f495}" | "\u{1f60d}" | "\u{1f970}" => {
            Color32::from_rgb(0xF3, 0x3E, 0x58)
        }
        "\u{1f44d}" => Color32::from_rgb(0x20, 0x78, 0xF4),
        "\u{1f620}" | "\u{1f621}" => Color32::from_rgb(0xE9, 0x71, 0x0F),
        "\u{1f606}" | "\u{1f602}" | "\u{1f62e}" | "\u{1f622}" | "\u{1f62d}" => {
            Color32::from_rgb(0xE0, 0x9B, 0x00)
        }
        _ => default,
    }
}

/// Reactions grouped by emoji, the most used first (ties: first reacted first).
pub fn groups(reactions: &[Reaction]) -> Vec<Group> {
    let mut out: Vec<Group> = Vec::new();
    for r in reactions {
        let emoji = display(&r.emoji);
        let name = if r.actor_name.is_empty() {
            "Someone".to_string()
        } else {
            r.actor_name.clone()
        };
        match out.iter_mut().find(|g| g.emoji == emoji) {
            Some(g) => g.names.push(name),
            None => out.push(Group {
                emoji,
                names: vec![name],
            }),
        }
    }
    // Stable: equal counts keep their order.
    out.sort_by_key(|g| std::cmp::Reverse(g.names.len()));
    out
}

const PILL_H: f32 = 20.0;
const PILL_EMOJI: f32 = 13.0;
/// Most different emoji shown in one pill.
const PILL_MAX: usize = 3;

/// Size of the pill for these groups.
pub fn pill_size(ui: &Ui, groups: &[Group]) -> egui::Vec2 {
    let total: usize = groups.iter().map(|g| g.names.len()).sum();
    let emoji_w = groups.len().min(PILL_MAX) as f32 * (PILL_EMOJI + 3.0);
    let count_w = if total > 1 {
        widgets::one_line(
            ui,
            &total.to_string(),
            FontId::proportional(11.5),
            egui::Color32::WHITE,
            60.0,
        )
        .size()
        .x + 3.0
    } else {
        0.0
    };
    vec2(emoji_w + count_w + 10.0, PILL_H)
}

/// Paint the pill; hovering lists who reacted with what.
pub fn pill(ui: &mut Ui, rect: Rect, id: Id, groups: &[Group], mine: bool) -> Response {
    let p = theme::palette(ui.ctx());
    let resp = ui.interact(rect, id, Sense::hover());
    let painter = ui.painter();
    // A ring in the background colour cuts the pill out of the bubble under it.
    painter.rect(
        rect,
        CornerRadius::same(10),
        p.field_bg,
        Stroke::new(2.0, p.bg),
        egui::StrokeKind::Outside,
    );
    if mine {
        painter.rect_stroke(
            rect.shrink(0.5),
            CornerRadius::same(10),
            Stroke::new(1.0, p.accent.gamma_multiply(0.7)),
            egui::StrokeKind::Inside,
        );
    }
    let mut x = rect.left() + 5.0;
    for g in groups.iter().take(PILL_MAX) {
        painter.text(
            pos2(x + PILL_EMOJI / 2.0, rect.center().y),
            Align2::CENTER_CENTER,
            &g.emoji,
            FontId::proportional(PILL_EMOJI),
            tint(&g.emoji, p.text),
        );
        x += PILL_EMOJI + 3.0;
    }
    let total: usize = groups.iter().map(|g| g.names.len()).sum();
    if total > 1 {
        painter.text(
            pos2(x, rect.center().y),
            Align2::LEFT_CENTER,
            total.to_string(),
            FontId::proportional(11.5),
            p.text_weak,
        );
    }
    resp.on_hover_ui(|ui| {
        for g in groups {
            ui.label(format!("{}  {}", g.emoji, g.names.join(", ")));
        }
    })
}

/// The row of quick reactions. `current` is our reaction (shown selected; picking it
/// again removes it). Returns the emoji to send ("" to remove).
pub fn picker(ui: &mut Ui, current: Option<&str>) -> Option<String> {
    let p = theme::palette(ui.ctx());
    let current = current.map(display);
    let mut chosen = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        for (emoji, name) in QUICK.iter().zip(QUICK_NAMES) {
            let (rect, resp) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::click());
            let selected = current.as_deref() == Some(*emoji);
            let hovered = resp.hovered();
            if selected {
                ui.painter()
                    .circle_filled(rect.center(), 17.0, p.accent.gamma_multiply(0.25));
            } else if hovered {
                ui.painter().circle_filled(rect.center(), 17.0, p.row_hover);
            }
            let size = if hovered { 25.0 } else { 22.0 };
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                *emoji,
                FontId::proportional(size),
                tint(emoji, p.text),
            );
            let tip = if selected {
                format!("{name} (click to remove)")
            } else {
                name.to_string()
            };
            if resp
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(tip)
                .clicked()
            {
                chosen = Some(if selected {
                    String::new()
                } else {
                    (*emoji).to_string()
                });
            }
        }
    });
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(id: i64, name: &str, emoji: &str) -> Reaction {
        Reaction {
            actor_id: id,
            actor_name: name.into(),
            emoji: emoji.into(),
        }
    }

    #[test]
    fn grouped_by_emoji_most_used_first() {
        let g = groups(&[
            r(1, "Ann", "\u{1f606}"),
            r(2, "Bob", "\u{2764}\u{fe0f}"),
            r(3, "", "\u{2764}"),
        ]);
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].emoji, "\u{2764}");
        assert_eq!(g[0].names, ["Bob", "Someone"]);
        assert_eq!(g[1].names, ["Ann"]);
        assert!(groups(&[]).is_empty());
    }
}
