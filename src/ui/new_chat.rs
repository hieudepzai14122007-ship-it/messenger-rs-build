//! "New message": the pencil button next to the chat list's title, and the
//! dialog that finds a chat or a person to write to. The same dialog makes
//! a new group, and adds people to a group from its details panel.

use std::time::{Duration, Instant};

use egui::{
    Align, CornerRadius, FontId, Frame, Id, Margin, RichText, ScrollArea, Sense, TextEdit, pos2,
    vec2,
};

use super::{App, fonts, text, theme, widgets};
use crate::model::{Person, ThreadKey, UiCommand};

/// Wait this long after the last keystroke before asking Messenger.
const SEARCH_DELAY: Duration = Duration::from_millis(350);
/// Chats from the list shown above the people found.
const MAX_CHATS: usize = 5;
const ROW_HEIGHT: f32 = 52.0;
const AVATAR_RADIUS: f32 = 18.0;
/// People besides you that a new group needs.
const GROUP_MIN: usize = 2;

/// The open "New message" dialog.
#[derive(Default)]
pub(super) struct NewChat {
    query: String,
    /// When `query` last changed.
    changed_at: Option<Instant>,
    /// The query last sent to Messenger.
    asked: String,
    /// The answer to `asked`; `None` while waiting.
    found: Option<Result<Vec<Person>, String>>,
    focused: bool,
    /// Adding people to this group, rather than starting a chat.
    add_to: Option<ThreadKey>,
    /// Making a new group, rather than starting a chat.
    group: bool,
    /// The new group's name; may stay empty.
    name: String,
    /// The people picked to add, in the order picked.
    chosen: Vec<Person>,
}

impl NewChat {
    /// The dialog that adds people to the group `thread`.
    pub(super) fn add_people(thread: ThreadKey) -> Self {
        Self {
            add_to: Some(thread),
            ..Self::default()
        }
    }

    /// Picks several people: adding to a group or making one.
    fn picks_many(&self) -> bool {
        self.add_to.is_some() || self.group
    }

    /// Whether what was picked can be acted on.
    fn ready(&self) -> bool {
        let least = if self.group { GROUP_MIN } else { 1 };
        self.chosen.len() >= least
    }

    /// Switches "New message" to making a group, keeping what was typed.
    fn switch_to_group(&mut self) {
        self.group = true;
        self.focused = false;
    }

    /// Picks someone to add, or unpicks them.
    fn toggle(&mut self, person: &Person) {
        match self.chosen.iter().position(|c| c.id == person.id) {
            Some(i) => {
                self.chosen.remove(i);
            }
            None => self.chosen.push(person.clone()),
        }
    }

    /// Messenger answered: keep it if it is for the latest query.
    pub(super) fn answer(&mut self, query: &str, people: Result<Vec<Person>, String>) {
        if query == self.asked {
            self.found = Some(people);
        }
    }

    /// The answer to what is typed now; `None` while waiting for it.
    fn current(&self) -> Option<&Result<Vec<Person>, String>> {
        (self.query.trim() == self.asked)
            .then_some(self.found.as_ref())
            .flatten()
    }

    /// The query to send now, if the typing has paused on a new one.
    fn due_query(&mut self, now: Instant) -> Option<String> {
        let q = self.query.trim();
        if q.is_empty() || q == self.asked {
            return None;
        }
        if self
            .changed_at
            .is_some_and(|at| now.duration_since(at) < SEARCH_DELAY)
        {
            return None;
        }
        self.asked = q.to_string();
        self.found = None;
        Some(self.asked.clone())
    }
}

/// What was picked in the dialog.
enum Pick {
    Chat(ThreadKey),
    Person(Person),
    /// Add the chosen people to the group, or make the group.
    Add,
    /// Switch to making a group.
    Group,
}

impl App {
    /// The pencil button that opens "New message".
    pub(super) fn new_chat_button(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui.ctx());
        let size = 30.0;
        let (rect, resp) = ui.allocate_exact_size(vec2(size, size), Sense::click());
        if resp.hovered() {
            let hover = ui.visuals().widgets.hovered.weak_bg_fill;
            ui.painter().circle_filled(rect.center(), size / 2.0, hover);
        }
        widgets::compose_icon(ui.painter(), rect.center(), size * 0.55, p.text_weak);
        if resp
            .on_hover_text("New message (Ctrl+N)")
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            self.new_chat = Some(NewChat::default());
        }
    }

    pub(super) fn new_chat_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.new_chat.take() else {
            return;
        };
        let now = Instant::now();
        if let Some(query) = dialog.due_query(now) {
            self.send(UiCommand::SearchPeople { query });
        } else if let Some(at) = dialog.changed_at
            && dialog.query.trim() != dialog.asked
        {
            ctx.request_repaint_after(SEARCH_DELAY.saturating_sub(now.duration_since(at)));
        }

        let p = theme::palette(ctx);
        let query = text::fold(dialog.query.trim());
        let adding = dialog.add_to.is_some();
        let grouping = dialog.group;
        let multi = dialog.picks_many();
        // People already in the group are not offered again.
        let members: Vec<i64> = dialog.add_to.map_or_else(Vec::new, |k| {
            self.store.receipts(k).iter().map(|r| r.user_id).collect()
        });
        // Chats already in the list whose name matches.
        let chats: Vec<ThreadKey> = if query.is_empty() || multi {
            Vec::new()
        } else {
            let keys = self.store.sorted_keys().to_vec();
            keys.into_iter()
                .filter(|k| {
                    self.store
                        .thread(*k)
                        .is_some_and(|t| super::list_filter::name_matches(t, &query))
                })
                .take(MAX_CHATS)
                .collect()
        };

        let mut pick = None;
        let mut close = false;
        let frame = Frame::popup(&ctx.global_style())
            .inner_margin(Margin::same(20))
            .corner_radius(CornerRadius::same(12));
        let list_height = (ctx.content_rect().height() - 220.0).clamp(120.0, 360.0);
        let modal = egui::Modal::new(Id::unique("new_chat"))
            .frame(frame)
            .show(ctx, |ui| {
                ui.set_width(380.0);
                let title = if adding {
                    "Add people"
                } else if grouping {
                    "New group"
                } else {
                    "New message"
                };
                ui.label(
                    RichText::new(title)
                        .font(FontId::new(17.0, fonts::bold()))
                        .color(p.text),
                );
                if multi && !dialog.chosen.is_empty() {
                    ui.add_space(4.0);
                    let names: Vec<&str> = dialog.chosen.iter().map(|c| c.name.as_str()).collect();
                    let lead = if adding { "Adding" } else { "With" };
                    ui.label(
                        RichText::new(format!("{lead}: {}", names.join(", ")))
                            .color(p.text_weak)
                            .small(),
                    );
                }
                ui.add_space(10.0);
                if grouping {
                    ui.add(
                        TextEdit::singleline(&mut dialog.name)
                            .hint_text("Group name (optional)")
                            .char_limit(100)
                            .frame(
                                Frame::new()
                                    .fill(p.field_bg)
                                    .corner_radius(CornerRadius::same(18))
                                    .inner_margin(Margin::symmetric(14, 8)),
                            )
                            .desired_width(f32::INFINITY),
                    );
                    ui.add_space(8.0);
                }
                let placeholder = if multi {
                    "Type a name"
                } else {
                    "To: type a name"
                };
                let field = ui.add(
                    TextEdit::singleline(&mut dialog.query)
                        .hint_text(placeholder)
                        .frame(
                            Frame::new()
                                .fill(p.field_bg)
                                .corner_radius(CornerRadius::same(18))
                                .inner_margin(Margin::symmetric(14, 8)),
                        )
                        .desired_width(f32::INFINITY),
                );
                if !dialog.focused {
                    field.request_focus();
                    dialog.focused = true;
                }
                if field.changed() {
                    dialog.changed_at = Some(now);
                }
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.add_space(10.0);

                ScrollArea::vertical()
                    .max_height(list_height)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        if !multi && query.is_empty() && group_row(ui, &p) {
                            pick = Some(Pick::Group);
                        }
                        if query.is_empty() {
                            let text = if adding {
                                "Type a name to find someone to add."
                            } else if grouping {
                                "Type a name to find people for the group."
                            } else {
                                "Type a name to find a chat or someone to write to."
                            };
                            hint(ui, &p, text);
                            return;
                        }
                        if !chats.is_empty() {
                            section(ui, &p, "Chats");
                            for &key in &chats {
                                let Some(t) = self.store.thread(key) else {
                                    continue;
                                };
                                let detail = if t.is_group { "Group" } else { "" };
                                if person_row(
                                    ui,
                                    &p,
                                    &t.name,
                                    detail,
                                    t.key,
                                    t.picture_url.as_deref(),
                                    false,
                                ) {
                                    pick = Some(Pick::Chat(key));
                                }
                            }
                            ui.add_space(8.0);
                        }
                        section(ui, &p, "People on Messenger");
                        match dialog.current() {
                            None => {
                                ui.horizontal(|ui| {
                                    ui.add(egui::Spinner::new().size(14.0));
                                    ui.label(RichText::new("Searching…").color(p.text_weak));
                                });
                            }
                            Some(Err(e)) => hint(ui, &p, e),
                            Some(Ok(people)) => {
                                // People whose chat is listed above are not listed twice.
                                let new: Vec<&Person> = people
                                    .iter()
                                    .filter(|x| !chats.contains(&x.id) && !members.contains(&x.id))
                                    .collect();
                                if new.is_empty() {
                                    hint(ui, &p, "No one else found.");
                                }
                                for person in new {
                                    let chosen = dialog.chosen.iter().any(|c| c.id == person.id);
                                    if person_row(
                                        ui,
                                        &p,
                                        &person.name,
                                        &person.detail,
                                        person.id,
                                        person.picture_url.as_deref(),
                                        chosen,
                                    ) {
                                        pick = Some(Pick::Person(person.clone()));
                                    }
                                }
                            }
                        }
                    });
                // Picking several: Enter acts on the people picked.
                if enter && multi && pick.is_none() && dialog.ready() {
                    pick = Some(Pick::Add);
                }
                // Enter opens the first chat, or else the first person found.
                if enter && !multi && pick.is_none() {
                    pick =
                        chats
                            .first()
                            .map(|&k| Pick::Chat(k))
                            .or_else(|| match dialog.current() {
                                Some(Ok(people)) => people.first().cloned().map(Pick::Person),
                                _ => None,
                            });
                    // Nothing to open yet: the field takes the focus back.
                    dialog.focused = pick.is_some();
                }
                ui.add_space(14.0);
                // One row high: a right-to-left layout would take all the
                // height left, so the dialog would never shrink as results go.
                let row = vec2(ui.available_width(), 32.0);
                ui.allocate_ui_with_layout(row, egui::Layout::right_to_left(Align::Center), |ui| {
                    if multi {
                        let label = match (grouping, dialog.chosen.len()) {
                            (true, _) => "Create".to_string(),
                            (false, 0 | 1) => "Add".to_string(),
                            (false, n) => format!("Add {n}"),
                        };
                        let add = egui::Button::new(
                            RichText::new(label)
                                .font(FontId::new(14.0, fonts::bold()))
                                .color(egui::Color32::WHITE),
                        )
                        .fill(p.accent)
                        .corner_radius(CornerRadius::same(8))
                        .min_size(vec2(84.0, 32.0));
                        let add = ui.add_enabled(dialog.ready(), add);
                        let add = if grouping {
                            add.on_disabled_hover_text("Pick at least two people.")
                        } else {
                            add
                        };
                        if add.clicked() {
                            pick = Some(Pick::Add);
                        }
                    }
                    let cancel = egui::Button::new("Cancel")
                        .corner_radius(CornerRadius::same(8))
                        .min_size(vec2(84.0, 32.0));
                    if ui.add(cancel).clicked() {
                        close = true;
                    }
                });
            });
        if modal.should_close() {
            close = true;
        }
        match pick {
            Some(Pick::Person(person)) if multi => {
                dialog.toggle(&person);
                self.new_chat = Some(dialog);
            }
            Some(Pick::Group) => {
                dialog.switch_to_group();
                self.new_chat = Some(dialog);
            }
            Some(Pick::Add) => {
                if let Some(thread) = dialog.add_to {
                    let people = dialog.chosen.iter().map(|c| c.id).collect();
                    self.send(UiCommand::AddMembers { thread, people });
                } else if grouping {
                    self.send(UiCommand::CreateGroup {
                        people: dialog.chosen,
                        name: dialog.name.trim().to_string(),
                    });
                }
            }
            Some(Pick::Chat(key)) => {
                self.search.clear();
                self.select_thread(key);
            }
            Some(Pick::Person(person)) => self.send(UiCommand::StartChat { person }),
            None if !close => self.new_chat = Some(dialog),
            None => {}
        }
    }

    /// The chat asked for is in the list: open it.
    pub(super) fn chat_started(&mut self, key: ThreadKey) {
        self.search.clear();
        self.select_thread(key);
    }
}

fn section(ui: &mut egui::Ui, p: &theme::Palette, title: &str) {
    ui.label(
        RichText::new(title)
            .font(FontId::new(12.5, fonts::bold()))
            .color(p.text_weak),
    );
    ui.add_space(4.0);
}

/// "Create a group", at the top of "New message". True when clicked.
fn group_row(ui: &mut egui::Ui, p: &theme::Palette) -> bool {
    let width = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(width, ROW_HEIGHT), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        let painter = ui.painter_at(rect);
        if resp.hovered() {
            painter.rect_filled(rect, CornerRadius::same(10), p.row_hover);
        }
        let c = pos2(rect.left() + 8.0 + AVATAR_RADIUS, rect.center().y);
        painter.circle_filled(c, AVATAR_RADIUS, p.accent);
        widgets::people_icon(&painter, c, AVATAR_RADIUS * 1.25, egui::Color32::WHITE);
        let left = c.x + AVATAR_RADIUS + 12.0;
        let galley = widgets::one_line(
            ui,
            "Create a group",
            FontId::new(15.0, fonts::bold()),
            p.text,
            (rect.right() - left).max(10.0),
        );
        let y = rect.center().y - galley.size().y / 2.0;
        painter.galley(pos2(left, y), galley, p.text);
    }
    ui.add_space(8.0);
    resp.clicked()
}

fn hint(ui: &mut egui::Ui, p: &theme::Palette, text: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(text).color(p.text_weak));
    ui.add_space(4.0);
}

/// One chat or person: avatar, name, a line about them. True when clicked.
fn person_row(
    ui: &mut egui::Ui,
    p: &theme::Palette,
    name: &str,
    detail: &str,
    seed: i64,
    picture: Option<&str>,
    chosen: bool,
) -> bool {
    let width = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(width, ROW_HEIGHT), Sense::click());
    if !ui.is_rect_visible(rect) {
        return resp.clicked();
    }
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let painter = ui.painter_at(rect);
    if chosen {
        painter.rect_filled(rect, CornerRadius::same(10), p.row_selected);
    } else if resp.hovered() {
        painter.rect_filled(rect, CornerRadius::same(10), p.row_hover);
    }
    // A picked person (adding to a group): a check at the right.
    let right = if chosen {
        let c = pos2(rect.right() - 20.0, rect.center().y);
        painter.circle_filled(c, 10.0, p.accent);
        widgets::check_mark(&painter, c, 10.0, egui::Color32::WHITE);
        rect.right() - 36.0
    } else {
        rect.right() - 8.0
    };
    let avatar = pos2(rect.left() + 8.0 + AVATAR_RADIUS, rect.center().y);
    widgets::avatar(&painter, avatar, AVATAR_RADIUS, name, seed, picture);
    let left = avatar.x + AVATAR_RADIUS + 12.0;
    let max = (right - left).max(10.0);
    let name_galley = widgets::one_line(ui, name, FontId::proportional(15.0), p.text, max);
    if detail.is_empty() {
        let y = rect.center().y - name_galley.size().y / 2.0;
        painter.galley(pos2(left, y), name_galley, p.text);
    } else {
        let y = rect.center().y - 9.0 - name_galley.size().y / 2.0;
        painter.galley(pos2(left, y), name_galley, p.text);
        let detail_galley =
            widgets::one_line(ui, detail, FontId::proportional(12.5), p.text_weak, max);
        let y = rect.center().y + 9.0 - detail_galley.size().y / 2.0;
        painter.galley(pos2(left, y), detail_galley, p.text_weak);
    }
    resp.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(id: i64) -> Person {
        Person {
            id,
            name: format!("P{id}"),
            picture_url: None,
            detail: String::new(),
        }
    }

    #[test]
    fn a_new_group_needs_two_people_and_keeps_the_search() {
        let mut d = NewChat {
            query: "lan".into(),
            focused: true,
            ..Default::default()
        };
        assert!(!d.picks_many());
        d.switch_to_group();
        assert!(d.picks_many());
        assert_eq!(d.query, "lan");
        assert!(!d.focused, "the field takes the focus again");
        assert!(!d.ready());
        d.toggle(&person(1));
        assert!(!d.ready(), "one person is a chat, not a group");
        d.toggle(&person(2));
        assert!(d.ready());
        d.toggle(&person(1));
        assert!(!d.ready());
        assert_eq!(d.chosen.iter().map(|c| c.id).collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn adding_to_a_group_needs_one_person() {
        let mut d = NewChat::add_people(5);
        assert!(d.picks_many() && !d.ready());
        d.toggle(&person(1));
        assert!(d.ready());
    }

    #[test]
    fn a_search_goes_out_once_the_typing_pauses_and_only_once() {
        let start = Instant::now();
        let mut d = NewChat {
            query: "minh".into(),
            changed_at: Some(start),
            ..Default::default()
        };
        assert_eq!(d.due_query(start + Duration::from_millis(100)), None);
        let later = start + SEARCH_DELAY;
        assert_eq!(d.due_query(later).as_deref(), Some("minh"));
        assert_eq!(d.due_query(later), None);

        // An answer for an older query is dropped; one for this query is kept.
        d.answer("min", Ok(Vec::new()));
        assert!(d.found.is_none());
        d.answer("minh", Ok(Vec::new()));
        assert!(matches!(d.found, Some(Ok(_))));

        // Typing on: the people of the last query are not the ones asked for now.
        assert!(d.current().is_some());
        d.query = "minh thu".into();
        assert!(d.current().is_none());

        // Clearing the field sends nothing.
        d.query = "  ".into();
        assert_eq!(d.due_query(later + SEARCH_DELAY), None);
    }
}
