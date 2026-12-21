//! Spell check in the message box: red wavy lines under misspelled words and a
//! right-click menu with suggestions, "Add to dictionary" and "Ignore".

use std::ops::Range;

use egui::{Color32, Galley, Painter, Pos2, Shape, Stroke, pos2};

use crate::spell::{self, Langs, Speller};

/// A misspelled word that was right-clicked: where it is in the draft and what
/// could replace it.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Target {
    pub range: Range<usize>,
    pub word: String,
    pub suggestions: Vec<String>,
}

/// What the right-click menu asked for.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Action {
    Replace(String),
    Add,
    Ignore,
    /// Turn spell check on or off.
    Toggle,
}

/// The draft's "@Name" mentions (the names picked from the "@" list), which are
/// not checked.
pub(super) fn mention_ranges(draft: &str, picks: &[(String, i64)]) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    for (name, _) in picks {
        let tag = format!("@{name}");
        out.extend(draft.match_indices(&tag).map(|(at, m)| at..at + m.len()));
    }
    out
}

/// The misspelled words of `draft`. The word the text cursor (a byte offset) is
/// at the end of is still being typed, so it is left alone.
pub(super) fn misspelled(
    speller: &mut Speller,
    draft: &str,
    cursor: Option<usize>,
    langs: Langs,
    personal: &[String],
    skip: &[Range<usize>],
) -> Vec<Range<usize>> {
    spell::words(draft, skip)
        .into_iter()
        .filter(|r| Some(r.end) != cursor)
        .filter(|r| !speller.is_right(&draft[r.clone()], langs, personal))
        .collect()
}

/// The byte offset of char index `chars` in `text`.
pub(super) fn byte_of(text: &str, chars: usize) -> usize {
    text.char_indices()
        .nth(chars)
        .map_or(text.len(), |(b, _)| b)
}

/// The misspelled word at byte offset `at`, if any.
pub(super) fn word_at(bad: &[Range<usize>], at: usize) -> Option<Range<usize>> {
    bad.iter().find(|r| r.start <= at && at <= r.end).cloned()
}

/// Draws a wavy line under each range of `text` as laid out in `galley`, which
/// sits at `origin` on the screen.
pub(super) fn underline(
    painter: &Painter,
    galley: &Galley,
    origin: Pos2,
    text: &str,
    bad: &[Range<usize>],
    color: Color32,
) {
    let stroke = Stroke::new(1.0, color);
    for r in bad {
        let first = text[..r.start].chars().count();
        let count = text[r.clone()].chars().count();
        for (x0, x1, y) in row_spans(galley, first, first + count) {
            let points = wave(origin.x + x0, origin.x + x1, origin.y + y);
            painter.add(Shape::line(points, stroke));
        }
    }
}

/// The parts of chars `from..to` on each row of `galley`: (left, right, baseline).
fn row_spans(galley: &Galley, from: usize, to: usize) -> Vec<(f32, f32, f32)> {
    use egui::text::CCursor;
    let mut spans: Vec<(f32, f32, f32)> = Vec::new();
    for i in from..to {
        let a = galley.pos_from_cursor(CCursor::new(i));
        let b = galley.pos_from_cursor(CCursor::new(i + 1));
        if (a.min.y - b.min.y).abs() > 0.5 {
            continue;
        }
        match spans.last_mut() {
            Some(s) if (s.2 - a.max.y).abs() < 0.5 && (s.1 - a.min.x).abs() < 0.5 => s.1 = b.min.x,
            _ => spans.push((a.min.x, b.min.x, a.max.y)),
        }
    }
    spans
}

/// A zigzag from `x0` to `x1` just under `y`.
fn wave(x0: f32, x1: f32, y: f32) -> Vec<Pos2> {
    const STEP: f32 = 2.0;
    const HEIGHT: f32 = 1.5;
    let mut points = Vec::new();
    let mut x = x0;
    let mut up = false;
    while x < x1 {
        points.push(pos2(x, y + if up { 0.0 } else { HEIGHT }));
        up = !up;
        x += STEP;
    }
    points.push(pos2(x1, y + if up { 0.0 } else { HEIGHT }));
    points
}

/// The message box's right-click menu: for a misspelled word its suggestions,
/// "Add to dictionary" and "Ignore"; always "Check spelling" to turn it on or off.
pub(super) fn menu(
    ui: &mut egui::Ui,
    target: Option<&Target>,
    on: bool,
    weak: Color32,
) -> Option<Action> {
    let mut action = None;
    if let Some(target) = target {
        if target.suggestions.is_empty() {
            ui.label(egui::RichText::new("No suggestions").color(weak));
        }
        for s in &target.suggestions {
            if ui.button(egui::RichText::new(s).strong()).clicked() {
                action = Some(Action::Replace(s.clone()));
            }
        }
        ui.separator();
        if ui.button("Add to dictionary").clicked() {
            action = Some(Action::Add);
        }
        if ui.button("Ignore").clicked() {
            action = Some(Action::Ignore);
        }
        ui.separator();
    }
    let mut checked = on;
    if ui.checkbox(&mut checked, "Check spelling").clicked() {
        action = Some(Action::Toggle);
    }
    if action.is_some() {
        ui.close();
    }
    action
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mention_ranges_cover_the_picked_names() {
        let draft = "hi @Trần Hằng and @Trần Hằng";
        let r = mention_ranges(draft, &[("Trần Hằng".into(), 1)]);
        assert_eq!(r.len(), 2);
        assert!(r.iter().all(|r| &draft[r.clone()] == "@Trần Hằng"));
    }

    #[test]
    fn finds_the_word_under_a_byte_offset() {
        let bad = [3..8, 10..12];
        assert_eq!(word_at(&bad, 5), Some(3..8));
        assert_eq!(word_at(&bad, 8), Some(3..8));
        assert_eq!(word_at(&bad, 9), None);
    }

    #[test]
    fn byte_of_counts_chars() {
        assert_eq!(byte_of("ộa", 1), "ộ".len());
        assert_eq!(byte_of("ab", 5), 2);
    }

    #[test]
    fn flags_misspelled_words_but_not_the_one_being_typed() {
        let mut s = Speller::loaded();
        let langs = Langs {
            english: true,
            vietnamese: true,
        };
        let draft = "helllo bạn, how ar";
        let bad = misspelled(&mut s, draft, Some(draft.len()), langs, &[], &[]);
        assert_eq!(bad, vec![0..6]);
        let bad = misspelled(&mut s, draft, None, langs, &[], &[]);
        assert_eq!(bad.len(), 2);
        let bad = misspelled(&mut s, draft, None, langs, &["Helllo".into()], &[]);
        assert_eq!(bad.len(), 1);
    }

    #[test]
    fn wave_spans_the_word() {
        let w = wave(10.0, 20.0, 5.0);
        assert_eq!(w.first().unwrap().x, 10.0);
        assert_eq!(w.last().unwrap().x, 20.0);
        assert!(w.iter().all(|p| p.y >= 5.0 && p.y <= 6.5));
    }
}
