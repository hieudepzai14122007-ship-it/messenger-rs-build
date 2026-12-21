//! Messages found by the chat list's search field: under the chats whose name
//! matches, the messages of every chat that contain the words typed. Only what is
//! on this computer is searched (the messages loaded or kept in the cache), so
//! nothing is sent anywhere.

use std::ops::Range;

use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{CornerRadius, FontId, RichText, Sense, pos2, vec2};

use super::{App, fonts, text, theme, widgets};
use crate::model::{ChatMessage, ThreadKey};

/// Most messages listed.
pub const MAX_HITS: usize = 40;
/// Shortest query that searches messages (one letter would match nearly all).
pub const MIN_QUERY: usize = 2;
const ROW_HEIGHT: f32 = 64.0;
const AVATAR_RADIUS: f32 = 22.0;
/// Characters of text kept before the match in the excerpt.
const CONTEXT_BEFORE: usize = 18;

/// One message found.
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub thread: ThreadKey,
    pub id: String,
    pub timestamp_ms: i64,
    pub sender: String,
    /// The text around the match, and where the match is in it (bytes).
    pub excerpt: String,
    pub matched: Range<usize>,
}

/// The messages of `chats` whose text contains `query` (folded, see
/// [`text::fold_char`]), newest first, at most `limit`.
pub fn find<'a>(
    chats: impl Iterator<Item = (ThreadKey, &'a [ChatMessage])>,
    query: &[char],
    limit: usize,
) -> Vec<Hit> {
    if query.len() < MIN_QUERY {
        return Vec::new();
    }
    let mut hits: Vec<Hit> = chats
        .flat_map(|(thread, msgs)| {
            msgs.iter().filter(|m| !m.unsent).filter_map(move |m| {
                let first = text::find_folded(&m.text, query).into_iter().next()?;
                let (excerpt, matched) = excerpt(&m.text, first);
                Some(Hit {
                    thread,
                    id: m.id.clone(),
                    timestamp_ms: m.timestamp_ms,
                    sender: if m.outgoing {
                        "You".to_string()
                    } else {
                        m.sender_name.clone()
                    },
                    excerpt,
                    matched,
                })
            })
        })
        .collect();
    hits.sort_by_key(|h| std::cmp::Reverse(h.timestamp_ms));
    hits.truncate(limit);
    hits
}

/// The text from a little before `matched` on one line ("…" when cut), and where
/// the match is in it.
fn excerpt(full: &str, matched: Range<usize>) -> (String, Range<usize>) {
    let flat = |s: &str| s.replace(['\n', '\r'], " ");
    let start = full[..matched.start]
        .char_indices()
        .rev()
        .nth(CONTEXT_BEFORE - 1)
        .map(|(i, _)| i);
    let (prefix, from) = match start {
        // Start the excerpt at a word when there is one close by.
        Some(i) => {
            let at = full[i..matched.start]
                .find(' ')
                .map_or(i, |s| i + s + 1)
                .min(matched.start);
            ("…", at)
        }
        None => ("", 0),
    };
    let before = flat(&full[from..matched.start]);
    let found = flat(&full[matched.clone()]);
    let after = flat(&full[matched.end..]);
    let begin = prefix.len() + before.len();
    let out = format!("{prefix}{before}{found}{after}");
    (out, begin..begin + found.len())
}

impl App {
    /// The "Messages" section of the chat list while searching (nothing when no
    /// message was found).
    pub(super) fn message_hits_ui(&mut self, ui: &mut egui::Ui, hits: &[Hit], now: i64) {
        if hits.is_empty() {
            return;
        }
        let p = theme::palette(ui.ctx());
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            ui.label(
                RichText::new("Messages")
                    .font(FontId::new(13.0, fonts::bold()))
                    .color(p.text_weak),
            );
        });
        ui.add_space(4.0);
        let mut open = None;
        for hit in hits {
            if self.hit_row(ui, &p, hit, now) {
                open = Some((hit.thread, hit.id.clone()));
            }
        }
        if let Some((thread, id)) = open {
            self.select_thread(thread);
            self.view(thread).jump_to(id);
        }
    }

    /// One message found: the chat's picture and name, when, who said it and the
    /// words around the match. True when clicked.
    fn hit_row(&self, ui: &mut egui::Ui, p: &theme::Palette, hit: &Hit, now: i64) -> bool {
        let width = ui.available_width();
        let (rect, resp) = ui.allocate_exact_size(vec2(width, ROW_HEIGHT), Sense::click());
        if !ui.is_rect_visible(rect) {
            return resp.clicked();
        }
        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        let painter = ui.painter_at(rect);
        let bg = rect.shrink2(vec2(8.0, 2.0));
        if resp.hovered() {
            painter.rect_filled(bg, CornerRadius::same(10), p.row_hover);
        }
        let thread = self.store.thread(hit.thread);
        let name = thread.map_or_else(String::new, |t| t.name.clone());
        let picture = thread.and_then(|t| t.picture_url.as_deref());
        let avatar = pos2(bg.left() + 10.0 + AVATAR_RADIUS, rect.center().y);
        widgets::avatar(&painter, avatar, AVATAR_RADIUS, &name, hit.thread, picture);
        let left = avatar.x + AVATAR_RADIUS + 12.0;
        let right = bg.right() - 12.0;

        let time = text::relative_short(now, hit.timestamp_ms);
        let time_g = widgets::one_line(ui, &time, FontId::proportional(12.0), p.text_weak, 60.0);
        let line1 = rect.center().y - 10.0;
        let line2 = rect.center().y + 10.0;
        let time_w = time_g.size().x;
        painter.galley(
            pos2(right - time_w, line1 - time_g.size().y / 2.0),
            time_g,
            p.text_weak,
        );
        let name_g = widgets::one_line(
            ui,
            &name,
            FontId::proportional(15.0),
            p.text,
            (right - time_w - 10.0 - left).max(10.0),
        );
        painter.galley(pos2(left, line1 - name_g.size().y / 2.0), name_g, p.text);

        // "Sender: …words *match* words…", the match in bold on a tint.
        let font = FontId::proportional(13.0);
        let mut job = LayoutJob::default();
        let plain = TextFormat::simple(font.clone(), p.text_weak);
        if !hit.sender.is_empty() {
            job.append(&format!("{}: ", hit.sender), 0.0, plain.clone());
        }
        let (a, b) = (hit.matched.start, hit.matched.end);
        job.append(&hit.excerpt[..a], 0.0, plain.clone());
        job.append(
            &hit.excerpt[a..b],
            0.0,
            TextFormat {
                font_id: FontId::new(13.0, fonts::bold()),
                color: p.text,
                background: p.accent.gamma_multiply(0.18),
                ..Default::default()
            },
        );
        job.append(&hit.excerpt[b..], 0.0, plain);
        job.wrap = TextWrapping::truncate_at_width((right - left).max(10.0));
        let g = ui.painter().layout_job(job);
        painter.galley(pos2(left, line2 - g.size().y / 2.0), g, p.text_weak);
        resp.clicked()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(id: &str, ts: i64, text: &str) -> ChatMessage {
        ChatMessage {
            id: id.into(),
            timestamp_ms: ts,
            text: text.into(),
            sender_name: "Hằng".into(),
            ..Default::default()
        }
    }

    fn q(s: &str) -> Vec<char> {
        s.chars().map(text::fold_char).collect()
    }

    #[test]
    fn finds_in_every_chat_newest_first() {
        let a = vec![m("a1", 10, "Đi ăn phở không?"), m("a2", 30, "nothing")];
        let b = vec![
            m("b1", 20, "Phở bò ngon lắm"),
            ChatMessage {
                unsent: true,
                ..m("b2", 40, "phở")
            },
        ];
        let chats = [(1, a.as_slice()), (2, b.as_slice())];
        let hits = find(chats.iter().map(|(k, v)| (*k, *v)), &q("pho"), 10);
        let ids: Vec<_> = hits.iter().map(|h| (h.thread, h.id.as_str())).collect();
        assert_eq!(ids, [(2, "b1"), (1, "a1")]);
        assert_eq!(&hits[1].excerpt[hits[1].matched.clone()], "phở");
        assert_eq!(hits[1].sender, "Hằng");
        // The limit, and queries too short to search.
        assert_eq!(
            find(chats.iter().map(|(k, v)| (*k, *v)), &q("pho"), 1).len(),
            1
        );
        assert!(find(chats.iter().map(|(k, v)| (*k, *v)), &q("p"), 10).is_empty());
    }

    #[test]
    fn excerpt_starts_near_the_match_on_one_line() {
        let text = "The quick brown fox jumps over the lazy dog\nand then the cat sleeps";
        let start = text.find("cat").unwrap();
        let (e, r) = excerpt(text, start..start + 3);
        assert!(e.starts_with('…'));
        assert!(!e.contains('\n'));
        assert_eq!(&e[r], "cat");
        assert!(e.len() < text.len());
        // A match near the start keeps the whole beginning.
        let (e, r) = excerpt("hi phở", 3..8);
        assert_eq!(e, "hi phở");
        assert_eq!(&e[r], "phở");
    }
}
