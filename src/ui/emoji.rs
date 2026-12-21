//! The emoji picker next to the message box: categories, a search field and the
//! emoji used lately in this session. Its last tab holds stickers
//! ([`super::stickers`]).
//!
//! The emoji list comes from the `emojis` crate (Unicode CLDR data). Only emoji the
//! bundled fonts can draw as one glyph are offered: egui does not shape text, so
//! flags, keycaps and joined sequences (family, profession…) would show as pieces.

use std::sync::Arc;

use egui::{Align2, FontId, Id, Key, RichText, Sense, TextEdit, Ui, vec2};

use super::stickers::{self, Need, Shelf};
use super::{reactions, text, theme};
use crate::model::Sticker;

/// One emoji the picker offers.
#[derive(Debug, Clone)]
pub struct Entry {
    /// The emoji as inserted, without variation selectors.
    pub emoji: String,
    /// The CLDR name ("grinning face"), for search and the hover line.
    pub name: &'static str,
    /// GitHub shortcodes ("grinning"), also searched.
    pub shortcodes: Vec<&'static str>,
    pub group: emojis::Group,
}

/// The tabs, each with the emoji that stands for it.
const TABS: [(emojis::Group, &str, &str); 8] = [
    (emojis::Group::SmileysAndEmotion, "\u{1f600}", "Smileys"),
    (emojis::Group::PeopleAndBody, "\u{1f44b}", "People"),
    (
        emojis::Group::AnimalsAndNature,
        "\u{1f436}",
        "Animals and nature",
    ),
    (emojis::Group::FoodAndDrink, "\u{1f354}", "Food and drink"),
    (emojis::Group::Activities, "\u{26bd}", "Activities"),
    (
        emojis::Group::TravelAndPlaces,
        "\u{1f697}",
        "Travel and places",
    ),
    (emojis::Group::Objects, "\u{1f4a1}", "Objects"),
    (emojis::Group::Symbols, "\u{2764}", "Symbols"),
];

/// The Stickers tab's icon.
const STICKERS_ICON: &str = "\u{1f431}";

/// How many recently picked emoji are remembered.
const RECENT_MAX: usize = 24;
const COLUMNS: usize = 9;
const CELL: f32 = 34.0;

/// The picker's state, kept in egui's memory while the app runs.
#[derive(Debug, Clone, Default)]
struct State {
    search: String,
    /// `None`: recently used (or Smileys when nothing was picked yet).
    tab: Option<emojis::Group>,
    recent: Vec<String>,
    /// The Stickers tab is open.
    stickers: bool,
    /// The sticker pack shown (`None`: the recent ones).
    pack: Option<String>,
}

/// What the picker answered.
pub enum Picked {
    Emoji(String),
    Sticker(Sticker),
    /// The Stickers tab needs this loaded.
    Need(Need),
}

/// The stickers the picker can offer (none in an encrypted chat).
pub struct StickerSource<'a> {
    pub shelf: &'a Shelf,
    pub recent: &'a [Sticker],
}

/// Every emoji from `all` the fonts can draw as a single glyph.
fn drawable(
    all: impl Iterator<Item = &'static emojis::Emoji>,
    mut has_glyph: impl FnMut(char) -> bool,
) -> Vec<Entry> {
    all.filter(|e| e.group() != emojis::Group::Flags)
        .filter_map(|e| {
            let emoji = reactions::display(e.as_str());
            let mut chars = emoji.chars();
            let c = chars.next()?;
            if chars.next().is_some() || !has_glyph(c) {
                return None;
            }
            Some(Entry {
                emoji,
                name: e.name(),
                shortcodes: e.shortcodes().collect(),
                group: e.group(),
            })
        })
        .collect()
}

/// The offered emoji, worked out once (the fonts do not change while the app runs).
fn catalog(ctx: &egui::Context) -> Arc<Vec<Entry>> {
    let id = Id::unique("emoji_catalog");
    if let Some(list) = ctx.data(|d| d.get_temp::<Arc<Vec<Entry>>>(id)) {
        return list;
    }
    let font = FontId::proportional(20.0);
    let list = Arc::new(ctx.fonts_mut(|f| drawable(emojis::iter(), |c| f.has_glyph(&font, c))));
    ctx.data_mut(|d| d.insert_temp(id, list.clone()));
    list
}

/// Does `entry` match every word of `query` (already folded)?
fn matches(entry: &Entry, words: &[String]) -> bool {
    let name = text::fold(entry.name);
    words.iter().all(|w| {
        name.split(|c: char| !c.is_alphanumeric())
            .any(|part| part.starts_with(w.as_str()))
            || entry.shortcodes.iter().any(|s| s.contains(w.as_str()))
    })
}

/// The emoji shown for a search, best first: names that start with the query come
/// before names that only contain a word starting with it.
pub fn search<'a>(list: &'a [Entry], query: &str) -> Vec<&'a Entry> {
    let query = text::fold(query.trim());
    let words: Vec<String> = query.split_whitespace().map(str::to_string).collect();
    if words.is_empty() {
        return Vec::new();
    }
    let mut hits: Vec<&Entry> = list.iter().filter(|e| matches(e, &words)).collect();
    hits.sort_by_key(|e| !text::fold(e.name).starts_with(&query));
    hits
}

/// Puts `emoji` first in `recent`, without repeats, keeping at most [`RECENT_MAX`].
fn remember(recent: &mut Vec<String>, emoji: &str) {
    recent.retain(|e| e != emoji);
    recent.insert(0, emoji.to_string());
    recent.truncate(RECENT_MAX);
}

/// Replaces the characters `start..end` of `text` (char indices, in any order) with
/// `insert`. Returns the char index just after the inserted text.
pub fn replace_chars(text: &mut String, start: usize, end: usize, insert: &str) -> usize {
    let (start, end) = (start.min(end), start.max(end));
    let byte = |i: usize| text.char_indices().nth(i).map_or(text.len(), |(b, _)| b);
    let (from, to) = (byte(start), byte(end));
    text.replace_range(from..to, insert);
    start + insert.chars().count()
}

/// The picker's contents. Returns the emoji the user clicked, if any. `opened`: the
/// picker has just been opened, so the search starts empty and takes the keyboard.
/// Esc closes it (egui's popup).
pub fn picker(ui: &mut Ui, opened: bool, sticker_source: Option<StickerSource>) -> Option<Picked> {
    let p = theme::palette(ui.ctx());
    let id = Id::unique("emoji_picker");
    let mut state: State = ui.ctx().data(|d| d.get_temp(id)).unwrap_or_default();
    if opened {
        state.search.clear();
    }
    if sticker_source.is_none() {
        state.stickers = false;
    }
    let list = catalog(ui.ctx());
    let mut chosen = None;
    let width = COLUMNS as f32 * CELL;
    ui.set_width(width);

    let field = if state.stickers {
        None
    } else {
        let field = ui.add(
            TextEdit::singleline(&mut state.search)
                .hint_text("Search emoji")
                .desired_width(width),
        );
        if opened {
            field.request_focus();
        }
        Some(field)
    };
    let searching = !state.stickers && !state.search.trim().is_empty();

    if !searching {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let tabs = TABS.len() + 1 + usize::from(sticker_source.is_some());
            let tab_w = width / tabs as f32;
            let mut tab = |ui: &mut Ui, group: Option<emojis::Group>, icon: &str, name: &str| {
                let (rect, resp) = ui.allocate_exact_size(vec2(tab_w, 30.0), Sense::click());
                // The Stickers tab is the one with no group and the sticker icon.
                let is_stickers = icon == STICKERS_ICON;
                let selected = if is_stickers {
                    state.stickers
                } else {
                    !state.stickers && state.tab == group
                };
                if selected {
                    ui.painter().rect_filled(
                        egui::Rect::from_min_size(
                            rect.left_bottom() - vec2(0.0, 2.0),
                            vec2(tab_w, 2.0),
                        ),
                        0.0,
                        p.accent,
                    );
                } else if resp.hovered() {
                    ui.painter().rect_filled(rect, 6.0, p.row_hover);
                }
                let color = if selected { p.accent } else { p.text_weak };
                ui.painter().text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    icon,
                    FontId::proportional(17.0),
                    color,
                );
                if resp.on_hover_text(name).clicked() {
                    state.stickers = is_stickers;
                    if !is_stickers {
                        state.tab = group;
                    }
                }
            };
            tab(ui, None, "\u{1f552}", "Recently used");
            for (group, icon, name) in TABS {
                tab(ui, Some(group), icon, name);
            }
            if sticker_source.is_some() {
                tab(ui, None, STICKERS_ICON, "Stickers");
            }
        });
    }

    if state.stickers
        && let Some(source) = &sticker_source
    {
        let result = stickers::tab(
            ui,
            width,
            CELL * 7.0 - 26.0,
            source.shelf,
            source.recent,
            &mut state.pack,
        );
        ui.label(
            RichText::new("Click a sticker to send it")
                .size(12.0)
                .color(p.text_weak),
        );
        ui.ctx().data_mut(|d| d.insert_temp(id, state));
        return match (result.picked, result.need) {
            (Some(s), _) => {
                // A sticker is sent at once: the picker's job is done.
                ui.close();
                Some(Picked::Sticker(s))
            }
            (None, Some(need)) => Some(Picked::Need(need)),
            (None, None) => None,
        };
    }

    let shown: Vec<&Entry> = if searching {
        search(&list, &state.search)
    } else {
        match state.tab {
            Some(group) => list.iter().filter(|e| e.group == group).collect(),
            None if state.recent.is_empty() => list
                .iter()
                .filter(|e| e.group == emojis::Group::SmileysAndEmotion)
                .collect(),
            None => state
                .recent
                .iter()
                .filter_map(|r| list.iter().find(|e| &e.emoji == r))
                .collect(),
        }
    };

    let mut hovered: Option<&Entry> = None;
    egui::ScrollArea::vertical()
        .id_salt(("emoji_grid", state.tab, searching))
        .max_height(CELL * 7.0)
        .min_scrolled_height(CELL * 7.0)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if shown.is_empty() {
                ui.add_space(20.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("No emoji found").color(p.text_weak))
                });
                return;
            }
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            for row in shown.chunks(COLUMNS) {
                ui.horizontal(|ui| {
                    for e in row {
                        let (rect, resp) = ui.allocate_exact_size(vec2(CELL, CELL), Sense::click());
                        if resp.hovered() {
                            ui.painter().rect_filled(rect.shrink(1.0), 8.0, p.row_hover);
                            hovered = Some(e);
                        }
                        ui.painter().text(
                            rect.center(),
                            Align2::CENTER_CENTER,
                            &e.emoji,
                            FontId::proportional(22.0),
                            reactions::tint(&e.emoji, p.text),
                        );
                        if resp
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            chosen = Some(e.emoji.clone());
                        }
                    }
                });
            }
        });

    // The name of the emoji under the mouse, or a hint.
    let line = match hovered {
        Some(e) => format!("{}  {}", e.emoji, e.name),
        None if searching => format!("{} found", shown.len()),
        None => "Click an emoji to add it".to_string(),
    };
    ui.label(RichText::new(line).size(12.0).color(p.text_weak));

    // Enter picks the first search hit.
    if searching
        && field
            .as_ref()
            .is_some_and(|f| f.has_focus() || f.lost_focus())
        && ui.input(|i| i.key_pressed(Key::Enter))
    {
        chosen = shown.first().map(|e| e.emoji.clone());
    }
    if let Some(e) = &chosen {
        remember(&mut state.recent, e);
        // A click on the grid takes the keyboard from the search field: give it back,
        // so typing goes on searching.
        if let Some(f) = &field {
            f.request_focus();
        }
    }
    ui.ctx().data_mut(|d| d.insert_temp(id, state));
    chosen.map(Picked::Emoji)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list() -> Vec<Entry> {
        drawable(emojis::iter(), |_| true)
    }

    #[test]
    fn only_single_glyph_emoji_without_flags() {
        let list = list();
        assert!(list.len() > 1000);
        assert!(list.iter().all(|e| e.emoji.chars().count() == 1));
        assert!(list.iter().all(|e| e.group != emojis::Group::Flags));
        // Variation selectors are dropped: the red heart is offered as U+2764 alone.
        assert!(list.iter().any(|e| e.emoji == "\u{2764}"));
        // Fonts decide: nothing is offered when nothing can be drawn.
        assert!(drawable(emojis::iter(), |_| false).is_empty());
    }

    #[test]
    fn search_by_name_and_shortcode() {
        let list = list();
        let hits = search(&list, "grin");
        assert_eq!(hits[0].emoji, "\u{1f600}");
        assert!(
            search(&list, "thumbs up")
                .iter()
                .any(|e| e.emoji == "\u{1f44d}")
        );
        // Shortcodes and case.
        assert!(search(&list, "JOY").iter().any(|e| e.emoji == "\u{1f602}"));
        assert!(search(&list, "   ").is_empty());
        assert!(search(&list, "zzzzqq").is_empty());
    }

    #[test]
    fn recent_moves_to_front_without_repeats() {
        let mut recent = Vec::new();
        for e in ["a", "b", "a"] {
            remember(&mut recent, e);
        }
        assert_eq!(recent, ["a", "b"]);
        for i in 0..40 {
            remember(&mut recent, &i.to_string());
        }
        assert_eq!(recent.len(), RECENT_MAX);
        assert_eq!(recent[0], "39");
    }

    #[test]
    fn replaces_selection_by_char_index() {
        let mut t = "héllo".to_string();
        assert_eq!(replace_chars(&mut t, 1, 1, "\u{1f600}"), 2);
        assert_eq!(t, "h\u{1f600}éllo");
        let mut t = "abcdef".to_string();
        // A selection made right to left.
        assert_eq!(replace_chars(&mut t, 4, 1, "X"), 2);
        assert_eq!(t, "aXef");
        let mut t = "ab".to_string();
        assert_eq!(replace_chars(&mut t, 2, 2, "!"), 3);
        assert_eq!(t, "ab!");
    }
}
