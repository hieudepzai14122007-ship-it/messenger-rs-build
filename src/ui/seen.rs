//! Marking the open chat read while the user looks at it, so the others see
//! "Seen" when a message is read and not only once the chat is left.

use super::App;
use crate::model::{ThreadKey, ThreadSummary, UiCommand};

/// The open chat has something to mark read. `told`: the chat and its last
/// activity when we last marked one, so that each new message is marked once,
/// also when the mark could not be made (offline).
fn to_mark(
    chat: &ThreadSummary,
    looking: bool,
    newest_shown: bool,
    told: Option<(ThreadKey, i64)>,
) -> bool {
    chat.unread && looking && newest_shown && told != Some((chat.key, chat.last_activity_ms))
}

impl App {
    /// After the chat is drawn: what came in is read if the window has the
    /// focus, nothing covers the chat, and it is scrolled to the bottom.
    pub(super) fn mark_seen(&mut self, ctx: &eframe::egui::Context) {
        let Some(key) = self.selected else {
            return;
        };
        let Some(chat) = self.store.thread(key) else {
            return;
        };
        let looking = self.window_focused() && !self.chats_covered(ctx);
        let newest_shown = self.views.get(&key).is_some_and(|v| v.shows_newest());
        if to_mark(chat, looking, newest_shown, self.seen_told) {
            self.seen_told = Some((key, chat.last_activity_ms));
            tracing::debug!(thread = key, "the open chat was seen");
            self.send(UiCommand::MarkRead { thread: key });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(unread: bool, last_activity_ms: i64) -> ThreadSummary {
        ThreadSummary {
            key: 1,
            name: String::new(),
            snippet: String::new(),
            last_activity_ms,
            unread,
            is_group: false,
            encrypted: false,
            picture_url: None,
            muted_until_ms: 0,
            request: false,
            read_watermark_ms: 0,
            blocked: false,
            real_name: None,
        }
    }

    #[test]
    fn only_what_the_user_sees_is_marked() {
        let new = chat(true, 10);
        assert!(to_mark(&new, true, true, None));
        assert!(!to_mark(&new, false, true, None), "not looking");
        assert!(!to_mark(&new, true, false, None), "scrolled up");
        assert!(!to_mark(&chat(false, 10), true, true, None), "read");
    }

    #[test]
    fn each_message_is_marked_once() {
        assert!(!to_mark(&chat(true, 10), true, true, Some((1, 10))));
        assert!(to_mark(&chat(true, 11), true, true, Some((1, 10))));
        assert!(to_mark(&chat(true, 10), true, true, Some((2, 10))));
    }
}
