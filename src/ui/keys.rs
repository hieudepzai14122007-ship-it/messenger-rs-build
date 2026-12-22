//! Keyboard shortcuts for moving between chats:
//! Alt+↑ / Alt+↓ (and Ctrl+Tab / Ctrl+Shift+Tab) open the chat above or below,
//! Ctrl+1 … Ctrl+9 open the chat at that place in the list, and Esc closes the
//! open chat when there is nothing else for it to close.

use egui::{Id, InputState, Key, KeyboardShortcut, Modifiers};

use super::App;
use crate::model::ThreadKey;

/// A move in the chat list asked for from the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nav {
    /// By this many rows (negative: up).
    Step(i32),
    /// To the row at this index (0 = top).
    Nth(usize),
}

const NUMBERS: [Key; 9] = [
    Key::Num1,
    Key::Num2,
    Key::Num3,
    Key::Num4,
    Key::Num5,
    Key::Num6,
    Key::Num7,
    Key::Num8,
    Key::Num9,
];

/// The "Search chats" field.
pub fn chat_search_id() -> Id {
    Id::unique("chat_search")
}

/// Takes a chat-list shortcut out of this frame's input, if there is one.
pub fn take_nav(i: &mut InputState) -> Option<Nav> {
    let shortcut = |m, k| KeyboardShortcut::new(m, k);
    // Shift first: a shortcut without it also matches the key with Shift held.
    if i.consume_shortcut(&shortcut(Modifiers::CTRL | Modifiers::SHIFT, Key::Tab))
        || i.consume_shortcut(&shortcut(Modifiers::ALT, Key::ArrowUp))
    {
        return Some(Nav::Step(-1));
    }
    if i.consume_shortcut(&shortcut(Modifiers::ALT, Key::ArrowDown))
        || i.consume_shortcut(&shortcut(Modifiers::CTRL, Key::Tab))
    {
        return Some(Nav::Step(1));
    }
    NUMBERS
        .iter()
        .position(|k| i.consume_shortcut(&shortcut(Modifiers::COMMAND, *k)))
        .map(Nav::Nth)
}

/// The chat a move lands on in `keys` (the list as shown), or `None` to stay.
/// With no chat open (or one not in the list, filtered out), a step down opens the
/// first chat and a step up the last one.
pub fn target(keys: &[ThreadKey], current: Option<ThreadKey>, nav: Nav) -> Option<ThreadKey> {
    match nav {
        Nav::Nth(n) => keys.get(n).copied(),
        Nav::Step(step) => {
            let here = current.and_then(|c| keys.iter().position(|k| *k == c));
            let next = match here {
                Some(i) => i as i64 + i64::from(step),
                None if step > 0 => 0,
                None => keys.len() as i64 - 1,
            };
            usize::try_from(next)
                .ok()
                .and_then(|i| keys.get(i).copied())
        }
    }
}

/// With nothing open, does Esc belong to the open chat, rather than to another
/// text field? Esc takes the focus away before anything is drawn, so "Search
/// chats" is known by having had it: there Esc clears the search.
fn esc_is_for_chat(ctx: &egui::Context, key: ThreadKey) -> bool {
    ctx.memory(|m| match m.focused() {
        _ if m.had_focus_last_frame(chat_search_id()) => false,
        None => true,
        Some(id) => id == Id::unique(("composer", key)),
    })
}

impl App {
    /// Should this frame's Esc close the open chat? Asked before anything is drawn,
    /// so menus and dialogs are seen as they were when the key was pressed. Esc
    /// first closes whatever else is open: a menu, a dialog, the photo viewer, a
    /// recording, the reply or edit banner, the search bar; and it belongs to any
    /// other text field that has the keyboard.
    pub(super) fn esc_closes_chat(&self, ctx: &egui::Context) -> bool {
        let Some(key) = self.selected else {
            return false;
        };
        if !ctx.input(|i| i.key_pressed(Key::Escape) && i.modifiers.is_none()) {
            return false;
        }
        let busy = egui::Popup::is_any_open(ctx)
            || ctx.memory(|m| m.top_modal_layer().is_some())
            || self.viewer.is_some()
            || self.desktop.settings_open
            || self.new_chat.is_some()
            || self.forward.is_some()
            || self.confirm_delete.is_some()
            || self.confirm_block.is_some()
            || self.poll_draft.is_some()
            || self.group_confirm.is_some()
            || self.group_rename.is_some()
            || self.confirm_logout
            || self.voice.recording.is_some()
            || self.views.get(&key).is_some_and(|v| v.has_banner_or_bar());
        if busy {
            return false;
        }
        esc_is_for_chat(ctx, key)
    }

    /// A dialog or the photo viewer covers the chats: their shortcuts must not
    /// act behind it.
    pub(super) fn chats_covered(&self, ctx: &egui::Context) -> bool {
        self.viewer.is_some() || ctx.memory(|m| m.top_modal_layer().is_some())
    }

    /// Closes the open chat (its draft stays).
    pub(super) fn close_chat(&mut self) {
        self.leave_chat();
        self.ctx.memory_mut(|m| {
            if let Some(id) = m.focused() {
                m.surrender_focus(id);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEYS: [ThreadKey; 3] = [10, 20, 30];

    #[test]
    fn steps_stay_inside_the_list() {
        assert_eq!(target(&KEYS, Some(20), Nav::Step(1)), Some(30));
        assert_eq!(target(&KEYS, Some(20), Nav::Step(-1)), Some(10));
        assert_eq!(target(&KEYS, Some(30), Nav::Step(1)), None);
        assert_eq!(target(&KEYS, Some(10), Nav::Step(-1)), None);
    }

    #[test]
    fn from_nothing_down_is_first_and_up_is_last() {
        assert_eq!(target(&KEYS, None, Nav::Step(1)), Some(10));
        assert_eq!(target(&KEYS, None, Nav::Step(-1)), Some(30));
        // The open chat is filtered out of the list.
        assert_eq!(target(&KEYS, Some(99), Nav::Step(1)), Some(10));
        assert_eq!(target(&[], None, Nav::Step(1)), None);
        assert_eq!(target(&[], None, Nav::Step(-1)), None);
    }

    #[test]
    fn numbers_pick_by_place() {
        assert_eq!(target(&KEYS, None, Nav::Nth(0)), Some(10));
        assert_eq!(target(&KEYS, Some(10), Nav::Nth(2)), Some(30));
        assert_eq!(target(&KEYS, None, Nav::Nth(5)), None);
    }

    #[test]
    fn esc_in_the_chat_search_is_known_after_the_focus_is_gone() {
        let ctx = egui::Context::default();
        let mut text = String::new();
        let mut frame = |events: Vec<egui::Event>, want: bool| {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut seen = None;
            let mut out = ctx.run_ui(input, |ui| {
                seen.get_or_insert(esc_is_for_chat(ui.ctx(), 7));
                let r = ui.add(egui::TextEdit::singleline(&mut text).id(chat_search_id()));
                if want {
                    r.request_focus();
                }
            });
            // Nothing draws here.
            out.textures_delta.clear();
            seen.unwrap()
        };
        let esc = || {
            vec![egui::Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }]
        };
        frame(Vec::new(), true);
        frame(Vec::new(), false);
        assert!(!frame(esc(), false), "it clears the search");
        frame(Vec::new(), false);
        assert!(frame(esc(), false), "the next one closes the chat");
    }

    #[test]
    fn shortcuts_are_read_from_input() {
        let press = |key, modifiers| {
            let mut i = InputState::default();
            i.modifiers = modifiers;
            i.events.push(egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            });
            take_nav(&mut i)
        };
        assert_eq!(press(Key::ArrowDown, Modifiers::ALT), Some(Nav::Step(1)));
        assert_eq!(press(Key::ArrowUp, Modifiers::ALT), Some(Nav::Step(-1)));
        assert_eq!(press(Key::Tab, Modifiers::CTRL), Some(Nav::Step(1)));
        assert_eq!(
            press(Key::Tab, Modifiers::CTRL | Modifiers::SHIFT),
            Some(Nav::Step(-1))
        );
        assert_eq!(press(Key::Num3, Modifiers::COMMAND), Some(Nav::Nth(2)));
        assert_eq!(press(Key::ArrowDown, Modifiers::NONE), None);
        assert_eq!(press(Key::Num3, Modifiers::NONE), None);
    }
}
