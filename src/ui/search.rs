//! Search inside a chat: Ctrl+F opens a bar above the messages; matches are found in
//! the loaded messages (ignoring case and Vietnamese diacritics), highlighted, and
//! stepped through from the newest.

use egui::{CornerRadius, Frame, Id, Key, Margin, RichText, TextEdit};

use super::{text, theme, widgets};
use crate::model::ChatMessage;

#[derive(Default)]
pub struct Search {
    pub query: String,
    /// Index in `matches` of the selected match (0 = newest).
    pub current: usize,
    /// Ids of the matching messages, newest first (refreshed every frame).
    pub matches: Vec<String>,
    /// Focus the text field on the next frame.
    pub focus: bool,
    /// The query the selection was made for (a new query selects the newest match).
    last_query: String,
    /// "Search older" was asked for: select the next older match once it loads.
    older_requested: bool,
}

/// What the search bar asks for.
pub enum BarAction {
    None,
    Close,
    /// Show this message (scroll to it).
    Show(String),
    /// No (more) matches in what is loaded: load older messages.
    LoadOlder,
}

impl Search {
    pub fn opened() -> Self {
        Self {
            focus: true,
            ..Self::default()
        }
    }

    /// The query, folded for matching; empty when there is nothing to look for.
    pub fn folded(&self) -> Vec<char> {
        self.query
            .trim()
            .chars()
            .filter(|c| !text::is_combining(*c))
            .map(text::fold_char)
            .collect()
    }

    /// Find the matches in `msgs` (oldest first). Returns true when the selection
    /// moved to a new message that should be shown.
    pub fn refresh(&mut self, msgs: &[ChatMessage]) -> bool {
        let q = self.folded();
        let before = self.selected().map(str::to_owned);
        self.matches = if q.is_empty() {
            Vec::new()
        } else {
            msgs.iter()
                .rev()
                .filter(|m| !m.unsent && !text::find_folded(&m.text, &q).is_empty())
                .map(|m| m.id.clone())
                .collect()
        };
        if self.query != self.last_query {
            self.last_query = self.query.clone();
            self.current = 0;
            self.older_requested = false;
        } else if let Some(id) = &before {
            // Keep the same message selected when older ones are added.
            if let Some(i) = self.matches.iter().position(|m| m == id) {
                self.current = i;
            }
            // Older messages came in after "Search older": go on to the next match.
            if self.older_requested && self.current + 1 < self.matches.len() {
                self.current += 1;
                self.older_requested = false;
            }
        } else if !self.matches.is_empty() {
            self.older_requested = false;
        }
        self.current = self.current.min(self.matches.len().saturating_sub(1));
        let after = self.selected().map(str::to_owned);
        after.is_some() && after != before
    }

    pub fn selected(&self) -> Option<&str> {
        self.matches.get(self.current).map(String::as_str)
    }
}

/// The bar: field, "3 of 12", older/newer, close.
pub fn bar(ui: &mut egui::Ui, s: &mut Search, key: i64, can_load_older: bool) -> BarAction {
    let p = theme::palette(ui.ctx());
    let mut action = BarAction::None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let field_w = (ui.available_width() - 250.0).clamp(120.0, 420.0);
        let resp = ui.add(
            TextEdit::singleline(&mut s.query)
                .id(Id::unique(("chat_search", key)))
                .hint_text("Search in this chat")
                .desired_width(field_w)
                .frame(
                    Frame::new()
                        .fill(p.field_bg)
                        .corner_radius(CornerRadius::same(14))
                        .inner_margin(Margin::symmetric(12, 6)),
                ),
        );
        if std::mem::take(&mut s.focus) {
            resp.request_focus();
        }
        let (enter, shift, esc) = ui.input(|i| {
            (
                i.key_pressed(Key::Enter),
                i.modifiers.shift,
                i.key_pressed(Key::Escape),
            )
        });
        // Enter keeps the focus in the field (egui drops it on Enter).
        let submitted = resp.lost_focus() && enter;
        if submitted {
            resp.request_focus();
        }
        if esc && (resp.has_focus() || resp.lost_focus()) {
            action = BarAction::Close;
        }

        let n = s.matches.len();
        let has_query = !s.query.trim().is_empty();
        let label = match (has_query, n) {
            (false, _) => String::new(),
            (true, 0) => "No results".to_string(),
            (true, n) => format!("{} of {n}", s.current + 1),
        };
        ui.label(RichText::new(label).color(p.text_weak).small());

        // Enter at the oldest match loaded looks further back.
        let was_at_end = n == 0 || s.current + 1 >= n;
        let older_enabled = n > 0 && s.current + 1 < n;
        let newer_enabled = n > 0 && s.current > 0;
        let older = nav_button(ui, true, "Older match (Enter)", older_enabled);
        let newer = nav_button(ui, false, "Newer match (Shift+Enter)", newer_enabled);
        let go_older = older || (submitted && !shift && older_enabled);
        let go_newer = newer || (submitted && shift && newer_enabled);
        if go_older {
            s.current += 1;
            s.older_requested = false;
        } else if go_newer {
            s.current -= 1;
            s.older_requested = false;
        }
        if (go_older || go_newer)
            && let Some(id) = s.selected()
        {
            action = BarAction::Show(id.to_owned());
        }
        // At the oldest match (or none): offer to look further back.
        let at_end = n == 0 || s.current + 1 >= n;
        if has_query && at_end && can_load_older {
            let more = ui
                .add(egui::Button::new(RichText::new("Search older").small()).frame(false))
                .on_hover_text("Load older messages and keep searching");
            if more.clicked() || (submitted && !shift && was_at_end) {
                s.older_requested = true;
                action = BarAction::LoadOlder;
            }
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let close = widgets::icon_button(ui, 26.0, widgets::close_icon, p.text_weak, true)
                .on_hover_text("Close search (Esc)");
            if close.clicked() {
                action = BarAction::Close;
            }
        });
    });
    action
}

fn nav_button(ui: &mut egui::Ui, up: bool, tip: &str, enabled: bool) -> bool {
    let p = theme::palette(ui.ctx());
    let color = if enabled {
        p.text
    } else {
        p.text_weak.gamma_multiply(0.5)
    };
    let icon = if up {
        widgets::chevron_up_icon
    } else {
        widgets::chevron_down_icon
    };
    let resp = widgets::icon_button(ui, 26.0, icon, color, enabled);
    enabled && resp.on_hover_text(tip).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(id: &str, text: &str, ts: i64) -> ChatMessage {
        ChatMessage {
            id: id.into(),
            text: text.into(),
            timestamp_ms: ts,
            ..Default::default()
        }
    }

    #[test]
    fn newest_match_first_and_selection_survives_older_pages() {
        let mut s = Search::opened();
        s.query = "hang".into();
        let mut msgs = vec![m("a", "Hằng ơi", 1), m("b", "no", 2), m("c", "HANG", 3)];
        assert!(s.refresh(&msgs));
        assert_eq!(s.matches, ["c", "a"]);
        assert_eq!(s.selected(), Some("c"));
        s.current = 1;
        // Older messages arrive: "a" stays selected.
        msgs.insert(0, m("z", "hằng nữa", 0));
        assert!(!s.refresh(&msgs));
        assert_eq!(s.matches, ["c", "a", "z"]);
        assert_eq!(s.selected(), Some("a"));
        // A new query starts again from the newest.
        s.query = "no".into();
        assert!(s.refresh(&msgs));
        assert_eq!(s.selected(), Some("b"));
        // Typed with separate accents, as some keyboards do.
        s.query = "h\u{103}\u{300}ng".into();
        assert!(s.refresh(&msgs));
        assert_eq!(s.matches, ["c", "a", "z"]);
        s.query = "  ".into();
        s.refresh(&msgs);
        assert!(s.matches.is_empty() && s.selected().is_none());
    }

    #[test]
    fn search_older_moves_on_once_older_matches_load() {
        let mut s = Search::opened();
        s.query = "pho".into();
        let mut msgs = vec![m("a", "phở", 1), m("b", "no", 2)];
        assert!(s.refresh(&msgs));
        assert_eq!(s.selected(), Some("a"));
        s.older_requested = true;
        // A page with no match: keep waiting.
        msgs.insert(0, m("y", "nothing", 0));
        assert!(!s.refresh(&msgs));
        assert!(s.older_requested);
        // A page with one: it is selected.
        msgs.insert(0, m("x", "Phố cổ", -1));
        assert!(s.refresh(&msgs));
        assert_eq!(s.selected(), Some("x"));
        assert!(!s.older_requested);
    }
}
