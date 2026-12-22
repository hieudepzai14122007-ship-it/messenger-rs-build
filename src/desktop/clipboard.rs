//! Files copied in Windows Explorer. It puts them on the clipboard as a list of
//! files, with no text or picture beside it, and egui then has nothing to paste
//! and says nothing: neither a paste nor the key press comes through. The
//! release of the key does, so that is what tells of such a paste.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use egui::{Event, Key};

/// How long after Ctrl was let go the release of V still belongs to it.
const LET_GO: Duration = Duration::from_millis(600);

/// Follows the paste keys to notice a paste that brought nothing.
#[derive(Default)]
pub struct PasteWatch {
    /// A paste key pressed as a usual key (typing "v").
    typed: Option<Key>,
    /// The paste brought text or a picture.
    pasted: bool,
    /// When Ctrl or Shift was last seen held.
    held: Option<Instant>,
}

impl PasteWatch {
    /// Take the events of a frame. True when the paste keys were pressed and
    /// nothing was pasted. `held`: Ctrl or Shift is down.
    pub fn empty_paste(&mut self, events: &[Event], held: bool, now: Instant) -> bool {
        let mut empty = false;
        for e in events {
            match e {
                Event::Paste(_) | Event::PasteImage(_) => self.pasted = true,
                // Pressed somewhere else, maybe: not ours to follow.
                Event::WindowFocused(_) => *self = Self::default(),
                Event::Key {
                    key: key @ (Key::V | Key::Insert | Key::Paste),
                    pressed,
                    ..
                } => {
                    if *pressed {
                        self.typed = Some(*key);
                        continue;
                    }
                    let typed = self.typed.take() == Some(*key);
                    let pasted = std::mem::take(&mut self.pasted);
                    let shortcut = *key == Key::Paste
                        || held
                        || self.held.is_some_and(|t| now.duration_since(t) < LET_GO);
                    empty |= shortcut && !typed && !pasted;
                }
                _ => {}
            }
        }
        if held {
            self.held = Some(now);
        }
        empty
    }
}

/// The files on the clipboard (only Windows needs this: elsewhere they come as
/// text).
pub fn copied_files() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        arboard::Clipboard::new()
            .and_then(|mut c| c.get().file_list())
            .unwrap_or_default()
    }
    #[cfg(not(windows))]
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(key: Key, pressed: bool) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn a_paste_that_brought_nothing_is_noticed() {
        let now = Instant::now();
        let mut w = PasteWatch::default();
        // Ctrl+V with files on the clipboard: only the release of V comes.
        assert!(!w.empty_paste(&[], true, now));
        assert!(w.empty_paste(&[key(Key::V, false)], true, now));
        // Ctrl let go just before V.
        assert!(!w.empty_paste(&[], true, now));
        assert!(w.empty_paste(&[key(Key::V, false)], false, now + LET_GO / 2));
        // Once.
        assert!(!w.empty_paste(&[], false, now + LET_GO / 2));
    }

    #[test]
    fn other_pastes_and_typing_are_not() {
        let now = Instant::now();
        let mut w = PasteWatch::default();
        // Text came: it is not pasted a second time as files.
        assert!(!w.empty_paste(&[Event::Paste("hi".into())], true, now));
        assert!(!w.empty_paste(&[key(Key::V, false)], true, now));
        // "V" with Shift, and a plain "v" long after Ctrl.
        assert!(!w.empty_paste(&[key(Key::V, true), key(Key::V, false)], true, now));
        let later = now + LET_GO * 2;
        assert!(!w.empty_paste(&[key(Key::V, false)], false, later));
        // The window was entered with the keys already down.
        assert!(!w.empty_paste(&[], true, later));
        let entered = [Event::WindowFocused(true), key(Key::V, false)];
        assert!(!w.empty_paste(&entered, false, later));
        // Another key.
        assert!(!w.empty_paste(&[key(Key::C, false)], true, later));
    }
}
