//! Changing a group chat from its details panel: rename it, add people,
//! remove someone, leave it. What changed comes back from Messenger through
//! the sync. Encrypted groups use WhatsApp's group protocol, which is not
//! ported, so these are not offered for them.

use egui::{Align, Color32, CornerRadius, FontId, Frame, Id, Margin, RichText, vec2};

use super::{App, fonts, theme};
use crate::model::{ThreadKey, ThreadSummary, UiCommand};

/// Longest group name sent, in characters (a long paste is cut).
pub(super) const MAX_NAME_CHARS: usize = 250;

/// A group change waiting for the user to say yes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Confirm {
    Remove {
        thread: ThreadKey,
        user_id: i64,
        name: String,
    },
    Leave(ThreadKey),
    /// Make them an admin (`admin`), or no longer one.
    Admin {
        thread: ThreadKey,
        user_id: i64,
        name: String,
        admin: bool,
    },
    RemovePhoto(ThreadKey),
}

/// The group can be changed from here.
pub(super) fn can_manage(t: &ThreadSummary) -> bool {
    t.is_group && !t.encrypted && !t.request
}

/// The name typed for a group, ready to send: trimmed, on one line, not too
/// long. `None` when there is nothing to change.
pub(super) fn new_name(typed: &str, current: &str) -> Option<String> {
    let flat = typed.split_whitespace().collect::<Vec<_>>().join(" ");
    let name: String = flat.chars().take(MAX_NAME_CHARS).collect();
    (!name.is_empty() && name != current).then_some(name)
}

/// What a confirm dialog says: title, explanation and the button.
pub(super) struct Question<'a> {
    pub title: &'a str,
    pub body: &'a str,
    pub action: &'a str,
    /// It takes something away: a red button.
    pub danger: bool,
}

/// A yes-or-no dialog. `Some(true)`: yes,
/// `Some(false)`: cancelled (also by Esc or a click outside).
pub(super) fn ask(ctx: &egui::Context, id: Id, q: &Question) -> Option<bool> {
    let p = theme::palette(ctx);
    let mut answer = None;
    let frame = Frame::popup(&ctx.global_style())
        .inner_margin(Margin::same(20))
        .corner_radius(CornerRadius::same(12));
    let modal = egui::Modal::new(id).frame(frame).show(ctx, |ui| {
        ui.set_width(360.0);
        ui.label(
            RichText::new(q.title)
                .font(FontId::new(17.0, fonts::bold()))
                .color(p.text),
        );
        ui.add_space(6.0);
        ui.label(RichText::new(q.body).color(p.text_weak));
        ui.add_space(14.0);
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            let yes = egui::Button::new(
                RichText::new(q.action)
                    .font(FontId::new(14.0, fonts::bold()))
                    .color(Color32::WHITE),
            )
            .fill(if q.danger { p.error } else { p.accent })
            .corner_radius(CornerRadius::same(8))
            .min_size(vec2(84.0, 32.0));
            if ui.add(yes).clicked() {
                answer = Some(true);
            }
            let cancel = egui::Button::new("Cancel")
                .corner_radius(CornerRadius::same(8))
                .min_size(vec2(84.0, 32.0));
            if ui.add(cancel).clicked() {
                answer = Some(false);
            }
        });
    });
    if modal.should_close() && answer.is_none() {
        answer = Some(false);
    }
    answer
}

impl App {
    /// "Remove … from the group?" or "Leave the group?", when asked.
    pub(super) fn group_dialog(&mut self, ctx: &egui::Context) {
        let Some(confirm) = self.group_confirm.clone() else {
            return;
        };
        let thread = match &confirm {
            Confirm::Remove { thread, .. }
            | Confirm::Admin { thread, .. }
            | Confirm::Leave(thread)
            | Confirm::RemovePhoto(thread) => *thread,
        };
        let Some(group) = self.store.thread(thread).map(|t| t.name.clone()) else {
            self.group_confirm = None;
            return;
        };
        let (title, body, action) = match &confirm {
            Confirm::Remove { name, .. } => (
                format!("Remove {name} from the group?"),
                format!("{name} will no longer see new messages in “{group}”."),
                "Remove",
            ),
            Confirm::Leave(_) => (
                format!("Leave “{group}”?"),
                "You'll stop getting its messages, and it leaves your chat list.".to_string(),
                "Leave",
            ),
            Confirm::Admin {
                name, admin: true, ..
            } => (
                format!("Make {name} an admin?"),
                format!(
                    "{name} will be able to remove people from “{group}”, and to add or \
                     remove admins."
                ),
                "Make admin",
            ),
            Confirm::Admin { name, .. } => (
                format!("Remove {name} as an admin?"),
                format!("{name} stays in “{group}”."),
                "Remove",
            ),
            Confirm::RemovePhoto(_) => (
                "Remove the group's photo?".to_string(),
                format!("Everyone in “{group}” will see it without one."),
                "Remove",
            ),
        };
        let q = Question {
            title: &title,
            body: &body,
            action,
            danger: !matches!(confirm, Confirm::Admin { admin: true, .. }),
        };
        let Some(yes) = ask(ctx, Id::unique(("group_confirm", thread)), &q) else {
            return;
        };
        self.group_confirm = None;
        if !yes {
            return;
        }
        match confirm {
            Confirm::Remove {
                thread, user_id, ..
            } => self.send(UiCommand::RemoveMember { thread, user_id }),
            Confirm::Admin {
                thread,
                user_id,
                admin,
                ..
            } => self.send(UiCommand::SetAdmin {
                thread,
                user_id,
                admin,
            }),
            Confirm::RemovePhoto(thread) => self.send(UiCommand::SetGroupPhoto {
                thread,
                photo: None,
            }),
            Confirm::Leave(thread) => {
                self.send(UiCommand::LeaveGroup { thread });
                self.notice = Some(("Leaving the group…".into(), std::time::Instant::now()));
            }
        }
    }

    /// Ask for a picture, and make it the group's photo.
    pub(super) fn pick_group_photo(&mut self, thread: ThreadKey) {
        let photo = rfd::FileDialog::new()
            .set_title("Choose the group's photo")
            .add_filter("Photos", &["jpg", "jpeg", "png", "webp"])
            .pick_file();
        if photo.is_some() {
            self.send(UiCommand::SetGroupPhoto { thread, photo });
            self.notice = Some((
                "Changing the group's photo…".into(),
                std::time::Instant::now(),
            ));
        }
    }

    /// Send the name typed in the details panel, if it changed.
    pub(super) fn rename_group(&mut self, thread: ThreadKey, typed: &str) {
        let Some(current) = self.store.thread(thread).map(|t| t.name.clone()) else {
            return;
        };
        if let Some(name) = new_name(typed, &current) {
            self.send(UiCommand::RenameGroup { thread, name });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_name_is_trimmed_flat_and_only_sent_when_it_changed() {
        assert_eq!(
            new_name("  Book   club \n", "Old"),
            Some("Book club".into())
        );
        assert_eq!(new_name("Old", "Old"), None);
        assert_eq!(new_name("   ", "Old"), None);
        let long = "a".repeat(MAX_NAME_CHARS + 10);
        assert_eq!(
            new_name(&long, "Old").map(|n| n.chars().count()),
            Some(MAX_NAME_CHARS)
        );
    }

    #[test]
    fn only_plain_groups_are_managed() {
        let mut t = ThreadSummary {
            key: 1,
            name: "G".into(),
            snippet: String::new(),
            last_activity_ms: 0,
            unread: false,
            is_group: true,
            encrypted: false,
            picture_url: None,
            muted_until_ms: 0,
            request: false,
            read_watermark_ms: 0,
            blocked: false,
            real_name: None,
        };
        assert!(can_manage(&t));
        t.encrypted = true;
        assert!(!can_manage(&t));
        t.encrypted = false;
        t.request = true;
        assert!(!can_manage(&t));
        t.request = false;
        t.is_group = false;
        assert!(!can_manage(&t));
    }
}
