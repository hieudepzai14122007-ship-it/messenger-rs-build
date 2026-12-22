//! Desktop integration: new-message notifications, the tray icon (notification
//! area on Windows, menu bar on macOS, StatusNotifierItem on Linux), the unread
//! badge, running in the background, starting with the computer, and making a
//! second copy of the app show the first one instead.
//!
//! Everything here is driven from the UI's `App::logic`, which eframe keeps
//! calling while the window is hidden, so it works with the window closed to
//! the tray.

pub mod autostart;
pub mod badge;
pub mod clipboard;
pub mod icon;
pub mod instance;
pub mod notify;
pub mod prefs;
pub mod tray;
#[cfg(windows)]
mod winreg;

use std::sync::mpsc::{Receiver, Sender, channel};

use crate::model::ThreadKey;

/// Shown in notifications, the tray and the autostart entry.
pub const APP_NAME: &str = "Messenger Native";

/// What the tray, a clicked notification or a second copy of the app ask the
/// window to do.
#[derive(Clone, PartialEq, Eq)]
pub enum DesktopEvent {
    /// Bring the window back (from the tray, or minimized) and focus it.
    Show,
    /// Show the window with this chat open (a notification was clicked).
    OpenThread(ThreadKey),
    /// Send this text to a chat, typed in a notification's reply box, and
    /// mark the chat read. The window stays as it is. (Linux notifications
    /// have no reply box.)
    #[cfg_attr(all(unix, not(target_os = "macos")), allow(dead_code))]
    Reply { thread: ThreadKey, text: String },
    /// Turn new-message notifications on if off, off if on (the tray's check
    /// item; the UI then puts the check mark in step).
    ToggleNotifications,
    /// Mark every unread chat read (the tray's menu).
    MarkAllRead,
    /// Quit for real, even when closing only hides the window.
    Quit,
}

/// Events are logged: a reply's text must not be.
impl std::fmt::Debug for DesktopEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Show => f.write_str("Show"),
            Self::OpenThread(thread) => f.debug_tuple("OpenThread").field(thread).finish(),
            Self::Reply { thread, .. } => f
                .debug_struct("Reply")
                .field("thread", thread)
                .finish_non_exhaustive(),
            Self::ToggleNotifications => f.write_str("ToggleNotifications"),
            Self::MarkAllRead => f.write_str("MarkAllRead"),
            Self::Quit => f.write_str("Quit"),
        }
    }
}

/// Sends `DesktopEvent`s to the UI from any thread and wakes it up, even while
/// the window is hidden.
#[derive(Clone)]
pub struct Events {
    tx: Sender<DesktopEvent>,
    ctx: egui::Context,
}

impl Events {
    pub fn new(ctx: egui::Context) -> (Self, Receiver<DesktopEvent>) {
        let (tx, rx) = channel();
        (Self { tx, ctx }, rx)
    }

    /// Runs the UI's logic soon, to look at shared state again.
    pub fn wake(&self) {
        self.ctx.request_repaint();
    }

    pub fn send(&self, event: DesktopEvent) {
        tracing::debug!(?event, "desktop event");
        if self.tx.send(event).is_ok() {
            self.ctx.request_repaint();
        }
    }
}

/// Can this platform hide the window and show it again later? Wayland cannot
/// (a client may not hide or raise its own window): there the window is
/// minimized instead.
pub fn can_hide_window() -> bool {
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        // eframe picks Wayland whenever a Wayland display is there.
        std::env::var_os("WAYLAND_DISPLAY").is_none_or(|d| d.is_empty())
    }
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_is_logged_without_its_text() {
        let reply = DesktopEvent::Reply {
            thread: 7,
            text: "see you at eight".into(),
        };
        let logged = format!("{reply:?}");
        assert!(logged.contains("Reply") && logged.contains('7'), "{logged}");
        assert!(!logged.contains("eight"), "{logged}");
    }
}
