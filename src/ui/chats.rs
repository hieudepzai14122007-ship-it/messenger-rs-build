//! What can be done to a whole chat from the list: the right-click menu (mark
//! read or unread, mute, block, delete), the "delete this chat?" and "block
//! them?" questions, and keeping drafts.

use egui::{Id, RichText};

use super::{App, theme};
use crate::model::{ThreadKey, ThreadSummary, UiCommand};

const MINUTE_MS: i64 = 60_000;

/// The mute choices: label and length (`None`: until unmuted).
pub(super) const MUTE_FOR: [(&str, Option<i64>); 5] = [
    ("For 15 minutes", Some(15 * MINUTE_MS)),
    ("For 1 hour", Some(60 * MINUTE_MS)),
    ("For 8 hours", Some(8 * 60 * MINUTE_MS)),
    ("For 24 hours", Some(24 * 60 * MINUTE_MS)),
    ("Until I turn it back on", None),
];

/// What was picked for a chat in the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RowAction {
    Open,
    MarkRead,
    MarkUnread,
    /// Until this time (ms since the epoch), -1 until unmuted, 0 to unmute.
    Mute(i64),
    AskDelete,
    /// Pin it to the top of the list, or unpin it.
    TogglePin,
    /// Block the person in a one-to-one chat, after asking.
    AskBlock,
    Unblock,
}

/// The mute that `length` from now means (`None`: until unmuted).
pub(super) fn mute_until(now_ms: i64, length: Option<i64>) -> i64 {
    length.map_or(-1, |l| now_ms + l)
}

/// The right-click menu of a chat in the list. `shown_unread`: the row shows
/// it as unread (the open chat never does).
pub(super) fn chat_menu(
    ui: &mut egui::Ui,
    t: &ThreadSummary,
    shown_unread: bool,
    pinned: bool,
    now_ms: i64,
) -> Option<RowAction> {
    let mut action = None;
    if ui.button("Open").clicked() {
        action = Some(RowAction::Open);
        ui.close();
    }
    if !t.request {
        let label = if pinned { "Unpin chat" } else { "Pin chat" };
        if ui
            .button(label)
            .on_hover_text("Kept on this computer.")
            .clicked()
        {
            action = Some(RowAction::TogglePin);
            ui.close();
        }
    }
    if shown_unread {
        if ui.button("Mark as read").clicked() {
            action = Some(RowAction::MarkRead);
            ui.close();
        }
    } else if ui
        .button("Mark as unread")
        .on_hover_text("Kept on this computer: Messenger has no way to share it.")
        .clicked()
    {
        action = Some(RowAction::MarkUnread);
        ui.close();
    }
    ui.separator();
    if t.is_muted(now_ms) {
        if ui.button("Unmute notifications").clicked() {
            action = Some(RowAction::Mute(0));
            ui.close();
        }
    } else {
        ui.menu_button("Mute notifications", |ui| {
            for (label, length) in MUTE_FOR {
                if ui.button(label).clicked() {
                    action = Some(RowAction::Mute(mute_until(now_ms, length)));
                    ui.close();
                }
            }
        });
    }
    ui.separator();
    if !t.is_group {
        if t.blocked {
            if ui.button("Unblock").clicked() {
                action = Some(RowAction::Unblock);
                ui.close();
            }
        } else if ui.button("Block…").clicked() {
            action = Some(RowAction::AskBlock);
            ui.close();
        }
    }
    let delete =
        egui::Button::new(RichText::new("Delete chat…").color(theme::palette(ui.ctx()).error));
    if ui.add(delete).clicked() {
        action = Some(RowAction::AskDelete);
        ui.close();
    }
    action
}

impl App {
    pub(super) fn row_action(&mut self, key: ThreadKey, action: RowAction) {
        match action {
            RowAction::Open => self.select_thread(key),
            RowAction::MarkRead => self.send(UiCommand::MarkRead { thread: key }),
            RowAction::MarkUnread => {
                // The open chat shows as read: close it, so the mark shows
                // (and switching away does not read it again).
                if self.selected == Some(key) {
                    self.stop_typing(key);
                    self.selected = None;
                }
                self.send(UiCommand::MarkUnread { thread: key });
            }
            RowAction::Mute(until_ms) => self.send(UiCommand::Mute {
                thread: key,
                until_ms,
            }),
            RowAction::AskDelete => self.confirm_delete = Some(key),
            RowAction::AskBlock => self.confirm_block = Some(key),
            RowAction::Unblock => self.send(UiCommand::SetBlocked {
                thread: key,
                blocked: false,
            }),
            RowAction::TogglePin => {
                if super::list_filter::toggle_pin(&mut self.desktop.prefs.pinned, key) {
                    self.desktop.save_prefs();
                } else {
                    let msg = format!("You can pin up to {} chats.", super::list_filter::MAX_PINS);
                    self.notice = Some((msg, std::time::Instant::now()));
                }
            }
        }
    }

    /// "Delete this chat?" before deleting it.
    pub(super) fn delete_dialog(&mut self, ctx: &egui::Context) {
        let Some(key) = self.confirm_delete else {
            return;
        };
        let Some(title) = self.store.thread(key).map(|t| {
            if t.is_group {
                format!("Delete “{}”?", t.name)
            } else {
                format!("Delete your chat with {}?", t.name)
            }
        }) else {
            self.confirm_delete = None;
            return;
        };
        let q = super::group::Question {
            title: &title,
            body: "It is deleted from your Messenger account, on every device. \
                   The others in it keep their copy. This can't be undone.",
            action: "Delete",
        };
        let answer = super::group::ask(ctx, Id::unique(("delete_chat", key)), &q);
        if let Some(yes) = answer {
            self.confirm_delete = None;
            if yes {
                self.send(UiCommand::DeleteThread { thread: key });
                if super::list_filter::unpin(&mut self.desktop.prefs.pinned, key) {
                    self.desktop.save_prefs();
                }
            }
        }
    }

    /// "Block …?" before blocking the person in a one-to-one chat.
    pub(super) fn block_dialog(&mut self, ctx: &egui::Context) {
        let Some(key) = self.confirm_block else {
            return;
        };
        let Some(name) = self
            .store
            .thread(key)
            .filter(|t| !t.is_group)
            .map(|t| t.name.clone())
        else {
            self.confirm_block = None;
            return;
        };
        let title = format!("Block {name}?");
        let q = super::group::Question {
            title: &title,
            body: "You won't be able to message or call each other on Messenger. \
                   They aren't told that you blocked them. You can unblock them later.",
            action: "Block",
        };
        if let Some(yes) = super::group::ask(ctx, Id::unique(("block", key)), &q) {
            self.confirm_block = None;
            if yes {
                self.send(UiCommand::SetBlocked {
                    thread: key,
                    blocked: true,
                });
            }
        }
    }

    /// In place of the message box when we blocked the person: no one can
    /// write, and Unblock is right here.
    pub(super) fn blocked_bar(&mut self, ui: &mut egui::Ui, thread: &ThreadSummary) {
        let p = theme::palette(ui.ctx());
        let mut unblock = false;
        egui::Frame::new()
            .fill(p.field_bg)
            .corner_radius(egui::CornerRadius::same(12))
            .inner_margin(egui::Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    // The text wraps in the room the button leaves.
                    let text_width = (ui.available_width() - 84.0 - 12.0).max(80.0);
                    ui.vertical(|ui| {
                        ui.set_max_width(text_width);
                        ui.label(
                            RichText::new(format!("You blocked {}", thread.name))
                                .strong()
                                .color(p.text),
                        );
                        ui.label(
                            RichText::new("You can't message or call each other in this chat.")
                                .small()
                                .color(p.text_weak),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let button =
                            egui::Button::new(RichText::new("Unblock").strong().color(p.on_accent))
                                .fill(p.accent)
                                .corner_radius(egui::CornerRadius::same(8))
                                .min_size(egui::vec2(84.0, 32.0));
                        unblock = ui.add(button).clicked();
                    });
                });
            });
        if unblock {
            self.send(UiCommand::SetBlocked {
                thread: thread.key,
                blocked: false,
            });
        }
    }

    /// Above the message box of a message request: who it is from, and
    /// Accept or Delete. Replying accepts it too.
    pub(super) fn request_bar(&mut self, ui: &mut egui::Ui, thread: &ThreadSummary) {
        let p = theme::palette(ui.ctx());
        let mut accept = false;
        let mut delete = false;
        egui::Frame::new()
            .fill(p.field_bg)
            .corner_radius(egui::CornerRadius::same(12))
            .inner_margin(egui::Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(format!("{} wants to message you", thread.name))
                                .strong()
                                .color(p.text),
                        );
                        ui.label(
                            RichText::new(
                                "They won't know you've seen it until you accept. \
                                 Replying accepts it too.",
                            )
                            .small()
                            .color(p.text_weak),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let size = egui::vec2(84.0, 32.0);
                        let ok =
                            egui::Button::new(RichText::new("Accept").strong().color(p.on_accent))
                                .fill(p.accent)
                                .corner_radius(egui::CornerRadius::same(8))
                                .min_size(size);
                        accept = ui.add(ok).clicked();
                        let no = egui::Button::new(RichText::new("Delete").color(p.error))
                            .corner_radius(egui::CornerRadius::same(8))
                            .min_size(size);
                        delete = ui.add(no).clicked();
                    });
                });
            });
        ui.add_space(6.0);
        if accept {
            self.send(UiCommand::AcceptRequest { thread: thread.key });
        }
        if delete {
            self.confirm_delete = Some(thread.key);
        }
    }

    /// Tell the backend about drafts that changed, so they are kept with the
    /// cache.
    pub(super) fn sync_drafts(&mut self) {
        let changed: Vec<(ThreadKey, String)> = self
            .views
            .iter_mut()
            .filter_map(|(key, view)| view.take_draft_change().map(|text| (*key, text)))
            .collect();
        for (thread, text) in changed {
            self.send(UiCommand::SetDraft { thread, text });
        }
    }

    /// Drafts kept from the last run go back into their chats.
    pub(super) fn restore_drafts(&mut self, drafts: Vec<(ThreadKey, String)>) {
        for (key, text) in drafts {
            self.view(key).restore_draft(text);
        }
    }

    /// The draft shown in the list for a chat that is not open.
    pub(super) fn draft_of(&self, key: ThreadKey) -> Option<&str> {
        self.views
            .get(&key)
            .map(|v| v.kept_draft())
            .filter(|d| !d.trim().is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mute_lengths_count_from_now_and_forever_is_minus_one() {
        assert_eq!(mute_until(1_000, Some(60 * MINUTE_MS)), 1_000 + 3_600_000);
        assert_eq!(mute_until(1_000, None), -1);
        let summary = ThreadSummary {
            key: 1,
            name: String::new(),
            snippet: String::new(),
            last_activity_ms: 0,
            unread: false,
            is_group: false,
            encrypted: false,
            picture_url: None,
            muted_until_ms: mute_until(1_000, Some(MINUTE_MS)),
            request: false,
            read_watermark_ms: 0,
            blocked: false,
        };
        assert!(summary.is_muted(1_000));
        assert!(!summary.is_muted(1_000 + MINUTE_MS));
    }
}
