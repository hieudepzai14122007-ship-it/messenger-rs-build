//! The chat details panel, at the right of an open chat (the "i" button, or a click
//! on the chat's picture or name): who is in it, the photos, files and links shared
//! in the messages loaded so far, and buttons to mute, search and delete it.

use egui::{
    Align, CornerRadius, FontId, Frame, Layout, Margin, RichText, ScrollArea, Sense, Stroke, pos2,
    vec2,
};

use super::chats::RowAction;
use super::media::{self, Lookup};
use super::{App, fonts, text, theme, widgets};
use crate::model::{
    AttachmentKind, AttachmentSummary, ChatMessage, ReadReceipt, ThreadKey, ThreadSummary,
    UiCommand,
};

pub(super) const PANEL_WIDTH: f32 = 290.0;
/// Photos and videos shown at first; "Show more" adds this many again.
const MEDIA_STEP: usize = 9;
const FILES_SHOWN: usize = 8;
const LINKS_SHOWN: usize = 8;

/// What the messages loaded so far share, newest first.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Shared {
    /// Photos and videos.
    pub media: Vec<AttachmentSummary>,
    /// Documents and other files (voice messages are left out).
    pub files: Vec<AttachmentSummary>,
    /// (title, url) of links: link attachments and links typed in messages, each once.
    pub links: Vec<(String, String)>,
}

/// Collects what `messages` (oldest first, as the store keeps them) share.
pub(super) fn shared(messages: &[ChatMessage]) -> Shared {
    let mut out = Shared::default();
    for m in messages.iter().rev().filter(|m| !m.unsent) {
        for a in &m.attachments {
            match a.kind {
                AttachmentKind::Image | AttachmentKind::Video if media::is_visual(a) => {
                    out.media.push(a.clone());
                }
                AttachmentKind::File => out.files.push(a.clone()),
                AttachmentKind::Link => {
                    if let Some(url) = a.url.as_deref().filter(|u| !u.is_empty()) {
                        add_link(&mut out.links, &a.title, url);
                    }
                }
                _ => {}
            }
        }
        for url in text::find_urls(&m.text) {
            add_link(&mut out.links, "", url);
        }
    }
    out
}

fn add_link(links: &mut Vec<(String, String)>, title: &str, url: &str) {
    if links.iter().any(|(_, u)| u == url) {
        return;
    }
    let title = if title.trim().is_empty() {
        url.to_string()
    } else {
        title.trim().to_string()
    };
    links.push((title, url.to_string()));
}

/// Someone in a group chat.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Member {
    pub name: String,
    /// What they are called in this chat, when that is not their name.
    pub nickname: Option<String>,
    pub id: i64,
    pub picture: Option<String>,
    pub admin: bool,
}

/// The people in a chat: us first (id 0), then the others by name. `admins`
/// are user ids, and `me` is ours.
pub(super) fn members<'a>(
    receipts: &[ReadReceipt],
    admins: &[i64],
    me: i64,
    nickname: impl Fn(i64) -> Option<&'a str>,
) -> Vec<Member> {
    let mut people: Vec<Member> = receipts
        .iter()
        .map(|r| {
            let name = if r.name.is_empty() {
                "Someone".to_string()
            } else {
                r.name.clone()
            };
            Member {
                name,
                nickname: nickname(r.user_id).map(Into::into),
                id: r.user_id,
                picture: r.picture_url.clone(),
                admin: admins.contains(&r.user_id),
            }
        })
        .collect();
    people.sort_by_key(|m| text::fold(m.nickname.as_ref().unwrap_or(&m.name)));
    people.insert(
        0,
        Member {
            name: "You".to_string(),
            nickname: nickname(me).filter(|_| me != 0).map(Into::into),
            id: 0,
            picture: None,
            admin: me != 0 && admins.contains(&me),
        },
    );
    people
}

/// "example.com" for a link (what is shown under its title).
fn domain(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    host.strip_prefix("www.").unwrap_or(host)
}

/// What a click in the panel asks for.
enum Click {
    Row(RowAction),
    Search,
    Close,
    View(AttachmentSummary),
    Open {
        url: String,
        filename: String,
        save: bool,
    },
    Link(String),
    MoreMedia,
    StartRename,
    Rename(String),
    CancelRename,
    AddPeople,
    AskRemove(Member),
    AskAdmin(Member, bool),
    PickPhoto,
    AskRemovePhoto,
    Export,
    AskLeave,
}

impl App {
    /// The details panel of the open chat `key`, when it is shown. Drawn before the
    /// conversation, so it takes its place at the right. `covers`: there is no
    /// room for both, so it takes the conversation's place.
    pub(super) fn info_panel(&mut self, ui: &mut egui::Ui, key: ThreadKey, covers: bool) {
        if !self.info_open {
            return;
        }
        let Some(thread) = self.store.thread(key).cloned() else {
            return;
        };
        let p = theme::palette(ui.ctx());
        let now = text::now_ms();
        let shared = shared(self.store.messages(key));
        let manage = super::group::can_manage(&thread);
        let me = self.store.me.as_ref().map_or(0, |(id, _)| *id);
        let members = thread
            .is_group
            .then(|| {
                let nickname = |id| self.store.nickname(key, id);
                members(
                    self.store.receipts(key),
                    self.store.admins(key),
                    me,
                    nickname,
                )
            })
            .filter(|m| m.len() > 1 || manage);
        // Only admins may add or remove others.
        let admin = manage && members.as_ref().is_some_and(|m| m[0].admin);
        let mut renaming = self
            .group_rename
            .take()
            .filter(|(k, _)| *k == key && manage)
            .map(|(_, typed)| typed);
        let mut click = None;
        let media_shown = self.info_media_shown.max(MEDIA_STEP);

        egui::Panel::right("chat_info")
            .resizable(false)
            .exact_size(if covers {
                ui.available_width()
            } else {
                PANEL_WIDTH
            })
            .frame(
                Frame::new()
                    .fill(p.bg)
                    .stroke(Stroke::new(1.0, p.separator))
                    .inner_margin(Margin::symmetric(16, 12)),
            )
            .show(ui, |ui| {
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    let (rect, resp) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::click());
                    if resp.hovered() {
                        ui.painter().circle_filled(rect.center(), 14.0, p.row_hover);
                    }
                    widgets::close_icon(ui.painter(), rect.center(), 14.0, p.text_weak);
                    if resp
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text("Hide chat details")
                        .clicked()
                    {
                        click = Some(Click::Close);
                    }
                });
                ScrollArea::vertical()
                    .id_salt(("chat_info_scroll", key))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.vertical_centered(|ui| {
                            let sense = if manage {
                                Sense::click()
                            } else {
                                Sense::hover()
                            };
                            let (rect, photo) = ui.allocate_exact_size(vec2(72.0, 72.0), sense);
                            widgets::avatar(
                                ui.painter(),
                                rect.center(),
                                36.0,
                                &thread.name,
                                thread.key,
                                thread.picture_url.as_deref(),
                            );
                            if manage && let Some(c) = photo_menu(ui, &photo, &thread) {
                                click = Some(c);
                            }
                            ui.add_space(6.0);
                            if let Some(typed) = &mut renaming {
                                if let Some(c) = rename_field(ui, &p, key, typed) {
                                    click = Some(c);
                                }
                            } else {
                                let name = ui.add(
                                    egui::Label::new(
                                        RichText::new(&thread.name)
                                            .font(FontId::new(17.0, fonts::bold()))
                                            .color(p.text),
                                    )
                                    .sense(if manage {
                                        Sense::click()
                                    } else {
                                        Sense::hover()
                                    }),
                                );
                                if manage
                                    && name
                                        .on_hover_cursor(egui::CursorIcon::Text)
                                        .on_hover_text("Rename the group")
                                        .clicked()
                                {
                                    click = Some(Click::StartRename);
                                }
                            }
                            if let Some(name) = &thread.real_name {
                                ui.label(RichText::new(name).color(p.text_weak));
                            }
                            let kind = if thread.encrypted {
                                "End-to-end encrypted"
                            } else if thread.is_group {
                                "Group chat"
                            } else {
                                "Messenger"
                            };
                            ui.label(RichText::new(kind).color(p.text_weak).small());
                            if thread.is_muted(now) {
                                ui.label(
                                    RichText::new("Notifications muted")
                                        .color(p.text_weak)
                                        .small(),
                                );
                            }
                        });
                        ui.add_space(12.0);
                        if let Some(c) = buttons(ui, &p, thread.is_muted(now), now) {
                            click = Some(c);
                        }

                        if let Some(members) = &members {
                            section(ui, &p, &format!("Members · {}", members.len()));
                            if manage && add_row(ui, &p).clicked() {
                                click = Some(Click::AddPeople);
                            }
                            for m in members {
                                // We are not removed from here: "Leave group" is.
                                let removable = manage && m.id != 0;
                                if let Some(c) = member_row(ui, &p, m, removable, admin) {
                                    click = Some(c);
                                }
                            }
                        }

                        section(ui, &p, "Photos and videos");
                        if shared.media.is_empty() {
                            empty(ui, &p, "None in the messages loaded so far.");
                        } else {
                            if let Some(c) = self.media_grid(
                                ui,
                                &p,
                                &shared.media[..shared.media.len().min(media_shown)],
                            ) {
                                click = Some(c);
                            }
                            if shared.media.len() > media_shown && ui.link("Show more").clicked() {
                                click = Some(Click::MoreMedia);
                            }
                        }

                        section(ui, &p, "Files");
                        if shared.files.is_empty() {
                            empty(ui, &p, "None in the messages loaded so far.");
                        }
                        for a in shared.files.iter().take(FILES_SHOWN) {
                            let name = if a.title.is_empty() {
                                "File"
                            } else {
                                a.title.as_str()
                            };
                            let resp = line_row(ui, &p, name, "Save to Downloads");
                            if resp.clicked()
                                && let Some(url) = &a.url
                            {
                                click = Some(Click::Open {
                                    url: url.clone(),
                                    filename: a.title.clone(),
                                    save: true,
                                });
                            }
                        }

                        section(ui, &p, "Links");
                        if shared.links.is_empty() {
                            empty(ui, &p, "None in the messages loaded so far.");
                        }
                        for (title, url) in shared.links.iter().take(LINKS_SHOWN) {
                            let resp = line_row(ui, &p, title, domain(url));
                            if resp.on_hover_text(url).clicked() {
                                click = Some(Click::Link(url.clone()));
                            }
                        }
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(
                                "Scroll up in the chat to load older messages and see more here.",
                            )
                            .color(p.text_weak)
                            .small(),
                        );
                        ui.add_space(14.0);
                        let export =
                            egui::Button::new(RichText::new("Export chat…").color(p.accent))
                                .frame(false);
                        if ui
                            .add(export)
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text("Save this chat as a file")
                            .clicked()
                        {
                            click = Some(Click::Export);
                        }
                        if manage {
                            ui.add_space(14.0);
                            let leave =
                                egui::Button::new(RichText::new("Leave group").color(p.error))
                                    .frame(false);
                            if ui
                                .add(leave)
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                click = Some(Click::AskLeave);
                            }
                        }
                        if !thread.is_group {
                            ui.add_space(14.0);
                            let (label, action, color) = if thread.blocked {
                                ("Unblock", RowAction::Unblock, p.accent)
                            } else {
                                ("Block", RowAction::AskBlock, p.error)
                            };
                            let block =
                                egui::Button::new(RichText::new(label).color(color)).frame(false);
                            if ui
                                .add(block)
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                click = Some(Click::Row(action));
                            }
                        }
                    });
            });

        // Still typing a name: kept for the next frame.
        if !matches!(click, Some(Click::Rename(_) | Click::CancelRename))
            && let Some(typed) = renaming
        {
            self.group_rename = Some((key, typed));
        }
        match click {
            None => {}
            Some(Click::StartRename) => self.group_rename = Some((key, thread.name.clone())),
            Some(Click::Rename(typed)) => self.rename_group(key, &typed),
            Some(Click::CancelRename) => {}
            Some(Click::AddPeople) => {
                self.new_chat = Some(super::new_chat::NewChat::add_people(key));
            }
            Some(Click::AskRemove(m)) => {
                self.group_confirm = Some(super::group::Confirm::Remove {
                    thread: key,
                    user_id: m.id,
                    name: m.name,
                });
            }
            Some(Click::AskAdmin(m, admin)) => {
                self.group_confirm = Some(super::group::Confirm::Admin {
                    thread: key,
                    user_id: m.id,
                    name: m.name,
                    admin,
                });
            }
            Some(Click::Export) => self.export = Some(super::export::Export::new(key)),
            Some(Click::PickPhoto) => self.pick_group_photo(key),
            Some(Click::AskRemovePhoto) => {
                self.group_confirm = Some(super::group::Confirm::RemovePhoto(key));
            }
            Some(Click::AskLeave) => self.group_confirm = Some(super::group::Confirm::Leave(key)),
            Some(Click::Close) => self.info_open = false,
            Some(Click::Search) => {
                if covers {
                    self.info_open = false;
                }
                self.view(key).open_search();
            }
            Some(Click::Row(action)) => self.row_action(key, action),
            Some(Click::View(a)) => self.viewer = Some(a),
            Some(Click::Open {
                url,
                filename,
                save,
            }) => {
                let what = if save { "Saving…" } else { "Opening…" };
                self.notice = Some((what.to_string(), std::time::Instant::now()));
                self.send(UiCommand::OpenMedia {
                    url,
                    filename,
                    save,
                });
            }
            Some(Click::Link(url)) => {
                if let Some(url) = text::web_url(&url) {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                }
            }
            Some(Click::MoreMedia) => self.info_media_shown = media_shown + MEDIA_STEP,
        }
    }

    /// Square thumbnails, three a row. A photo opens in the viewer, a video in
    /// the system's player.
    fn media_grid(
        &mut self,
        ui: &mut egui::Ui,
        p: &theme::Palette,
        items: &[AttachmentSummary],
    ) -> Option<Click> {
        let gap = 4.0;
        let side = ((ui.available_width() - 2.0 * gap) / 3.0).floor();
        let mut click = None;
        for row in items.chunks(3) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for a in row {
                    let (rect, resp) = ui.allocate_exact_size(vec2(side, side), Sense::click());
                    if !ui.is_rect_visible(rect) {
                        continue;
                    }
                    let rounding = CornerRadius::same(6);
                    let texture = media::thumb_key(a).and_then(|k| match self.media.get(&k) {
                        Lookup::Ready(t) => Some(t.clone()),
                        _ => None,
                    });
                    match texture {
                        Some(t) => {
                            // Cropped to a square from the middle.
                            let size = t.resolution_vec2();
                            let (w, h) = (size.x.max(1.0), size.y.max(1.0));
                            let uv = if w > h {
                                let d = (1.0 - h / w) / 2.0;
                                egui::Rect::from_min_max(pos2(d, 0.0), pos2(1.0 - d, 1.0))
                            } else {
                                let d = (1.0 - w / h) / 2.0;
                                egui::Rect::from_min_max(pos2(0.0, d), pos2(1.0, 1.0 - d))
                            };
                            egui::Image::from_texture(&t)
                                .uv(uv)
                                .corner_radius(rounding)
                                .paint_at(ui, rect);
                        }
                        None => {
                            ui.painter().rect_filled(rect, rounding, p.field_bg);
                        }
                    }
                    if a.kind == AttachmentKind::Video {
                        let c = rect.center();
                        ui.painter()
                            .circle_filled(c, 13.0, egui::Color32::from_black_alpha(150));
                        let r = 6.0;
                        ui.painter().add(egui::Shape::convex_polygon(
                            vec![
                                c + vec2(-r * 0.6, -r),
                                c + vec2(r, 0.0),
                                c + vec2(-r * 0.6, r),
                            ],
                            egui::Color32::WHITE,
                            Stroke::NONE,
                        ));
                    }
                    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                    if resp.hovered() {
                        ui.painter().rect_filled(
                            rect,
                            rounding,
                            egui::Color32::from_white_alpha(25),
                        );
                    }
                    if resp.clicked() {
                        click = match (a.kind, &a.url) {
                            (AttachmentKind::Video, Some(url)) => Some(Click::Open {
                                url: url.clone(),
                                filename: a.title.clone(),
                                save: false,
                            }),
                            (AttachmentKind::Video, None) => None,
                            _ => Some(Click::View(a.clone())),
                        };
                    }
                }
            });
            ui.add_space(gap);
        }
        click
    }
}

/// Mute (or unmute), search and delete, as round buttons with a label under each.
fn buttons(ui: &mut egui::Ui, p: &theme::Palette, muted: bool, now: i64) -> Option<Click> {
    let mut click = None;
    let width = ui.available_width();
    let each = 72.0;
    ui.horizontal(|ui| {
        ui.add_space(((width - 3.0 * each) / 2.0).max(0.0));
        ui.spacing_mut().item_spacing.x = 0.0;
        let button = |ui: &mut egui::Ui, label: &str, icon: widgets::IconFn| {
            let (rect, resp) = ui.allocate_exact_size(vec2(each, 58.0), Sense::click());
            let c = pos2(rect.center().x, rect.top() + 18.0);
            let fill = if resp.hovered() {
                p.row_hover
            } else {
                p.field_bg
            };
            ui.painter().circle_filled(c, 18.0, fill);
            icon(ui.painter(), c, 16.0, p.text);
            ui.painter().text(
                pos2(rect.center().x, rect.bottom() - 8.0),
                egui::Align2::CENTER_CENTER,
                label,
                FontId::proportional(12.0),
                p.text_weak,
            );
            resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        };
        let mute = button(
            ui,
            if muted { "Unmute" } else { "Mute" },
            widgets::muted_icon,
        );
        if muted {
            if mute.clicked() {
                click = Some(Click::Row(RowAction::Mute(0)));
            }
        } else {
            egui::Popup::menu(&mute).show(|ui| {
                for (label, length) in super::chats::MUTE_FOR {
                    if ui.button(label).clicked() {
                        click = Some(Click::Row(RowAction::Mute(super::chats::mute_until(
                            now, length,
                        ))));
                        ui.close();
                    }
                }
            });
        }
        if button(ui, "Search", widgets::search_icon).clicked() {
            click = Some(Click::Search);
        }
        if button(ui, "Delete", widgets::trash_icon).clicked() {
            click = Some(Click::Row(RowAction::AskDelete));
        }
    });
    click
}

fn section(ui: &mut egui::Ui, p: &theme::Palette, title: &str) {
    ui.add_space(14.0);
    ui.label(
        RichText::new(title)
            .font(FontId::new(13.0, fonts::bold()))
            .color(p.text),
    );
    ui.add_space(6.0);
}

fn empty(ui: &mut egui::Ui, p: &theme::Palette, text: &str) {
    ui.label(RichText::new(text).color(p.text_weak).small());
}

/// The name being typed for a group: Enter keeps it, Esc (or a click
/// elsewhere) cancels it.
fn rename_field(
    ui: &mut egui::Ui,
    p: &theme::Palette,
    key: ThreadKey,
    typed: &mut String,
) -> Option<Click> {
    let id = egui::Id::unique(("group_name", key));
    let field = ui.add(
        egui::TextEdit::singleline(typed)
            .id(id)
            .char_limit(super::group::MAX_NAME_CHARS)
            .align(egui::Align2::CENTER_CENTER)
            .font(FontId::new(16.0, fonts::bold()))
            .frame(
                Frame::new()
                    .fill(p.field_bg)
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(8, 4)),
            )
            .desired_width(ui.available_width() - 8.0),
    );
    if !field.has_focus() && !field.lost_focus() && !ui.memory(|m| m.had_focus_last_frame(id)) {
        field.request_focus();
    }
    ui.label(
        RichText::new("Enter to save, Esc to cancel")
            .color(p.text_weak)
            .small(),
    );
    if field.lost_focus() {
        let (enter, escape) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::Enter),
                i.key_pressed(egui::Key::Escape),
            )
        });
        return Some(if enter && !escape {
            Click::Rename(typed.clone())
        } else {
            Click::CancelRename
        });
    }
    None
}

/// "Add people", in line with the members: a round "+" and the words.
fn add_row(ui: &mut egui::Ui, p: &theme::Palette) -> egui::Response {
    let width = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 36.0), Sense::click());
    if ui.is_rect_visible(rect) {
        if resp.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(8), p.row_hover);
        }
        let c = pos2(rect.left() + 14.0, rect.center().y);
        ui.painter().circle_filled(c, 14.0, p.field_bg);
        let stroke = Stroke::new(1.8, p.text);
        ui.painter()
            .line_segment([c - vec2(6.0, 0.0), c + vec2(6.0, 0.0)], stroke);
        ui.painter()
            .line_segment([c - vec2(0.0, 6.0), c + vec2(0.0, 6.0)], stroke);
        let left = c.x + 22.0;
        let galley = widgets::one_line(
            ui,
            "Add people",
            FontId::proportional(14.0),
            p.text,
            rect.right() - left,
        );
        let y = rect.center().y - galley.size().y / 2.0;
        ui.painter().galley(pos2(left, y), galley, p.text);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// What a click on a group's photo offers: a new one, or none.
fn photo_menu(ui: &egui::Ui, photo: &egui::Response, thread: &ThreadSummary) -> Option<Click> {
    let c = photo.rect.center();
    if photo.hovered() || photo.has_focus() {
        ui.painter()
            .circle_filled(c, 36.0, egui::Color32::from_black_alpha(130));
        ui.painter().text(
            c,
            egui::Align2::CENTER_CENTER,
            "Change",
            FontId::new(13.0, fonts::bold()),
            egui::Color32::WHITE,
        );
    }
    let photo = photo
        .clone()
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if thread.picture_url.is_none() {
        return photo.clicked().then_some(Click::PickPhoto);
    }
    let mut click = None;
    egui::Popup::menu(&photo).show(|ui| {
        if ui.button("Change photo…").clicked() {
            click = Some(Click::PickPhoto);
            ui.close();
        }
        if ui.button("Remove photo").clicked() {
            click = Some(Click::AskRemovePhoto);
            ui.close();
        }
    });
    click
}

/// A member of the group. When `removable`, a "…" button shows on hover, with
/// a menu to remove them and, if we are an `admin`, to make them one too.
fn member_row(
    ui: &mut egui::Ui,
    p: &theme::Palette,
    member: &Member,
    removable: bool,
    admin: bool,
) -> Option<Click> {
    let (name, seed) = (member.name.as_str(), member.id);
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 36.0), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return None;
    }
    let mut click = None;
    // Clear of the scroll bar.
    let mut right = rect.right() - 12.0;
    let id = egui::Id::unique(("member_menu", member.id));
    let open = egui::Popup::is_id_open(ui.ctx(), id.with("popup"));
    if removable && (open || ui.rect_contains_pointer(rect)) {
        let b = egui::Rect::from_center_size(
            pos2(rect.right() - 24.0, rect.center().y),
            vec2(24.0, 24.0),
        );
        let button = ui
            .interact(b, id, Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if open || button.hovered() {
            ui.painter().circle_filled(b.center(), 12.0, p.row_hover);
        }
        widgets::dots_icon(ui.painter(), b.center(), 14.0, p.text_weak);
        egui::Popup::menu(&button).show(|ui| {
            if admin {
                let label = if member.admin {
                    "Remove as admin"
                } else {
                    "Make admin"
                };
                if ui.button(label).clicked() {
                    click = Some(Click::AskAdmin(member.clone(), !member.admin));
                    ui.close();
                }
            }
            if ui.button("Remove from the group").clicked() {
                click = Some(Click::AskRemove(member.clone()));
                ui.close();
            }
        });
        right = b.left() - 4.0;
    }
    if member.admin {
        let galley = widgets::one_line(
            ui,
            "Admin",
            FontId::proportional(12.0),
            p.text_weak,
            width / 3.0,
        );
        let at = pos2(
            right - galley.size().x - 2.0,
            rect.center().y - galley.size().y / 2.0,
        );
        right = at.x - 6.0;
        ui.painter().galley(at, galley, p.text_weak);
    }
    let c = pos2(rect.left() + 14.0, rect.center().y);
    widgets::avatar(ui.painter(), c, 14.0, name, seed, member.picture.as_deref());
    let left = c.x + 22.0;
    let title = member.nickname.as_deref().unwrap_or(name);
    let galley = widgets::one_line(ui, title, FontId::proportional(14.0), p.text, right - left);
    let height = galley.size().y;
    // Their own name under a nickname.
    let under = member.nickname.is_some().then(|| {
        let font = FontId::proportional(11.5);
        widgets::one_line(ui, name, font, p.text_weak, right - left)
    });
    let total = height + under.as_ref().map_or(0.0, |g| g.size().y);
    let y = rect.center().y - total / 2.0;
    ui.painter().galley(pos2(left, y), galley, p.text);
    if let Some(under) = under {
        ui.painter()
            .galley(pos2(left, y + height), under, p.text_weak);
    }
    click
}

/// A file or link: its name on one line and a weaker line under it.
fn line_row(ui: &mut egui::Ui, p: &theme::Palette, title: &str, detail: &str) -> egui::Response {
    let width = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 42.0), Sense::click());
    if ui.is_rect_visible(rect) {
        if resp.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(8), p.row_hover);
        }
        let left = rect.left() + 8.0;
        let max = rect.right() - 8.0 - left;
        let t = widgets::one_line(ui, title, FontId::proportional(14.0), p.text, max);
        let d = widgets::one_line(ui, detail, FontId::proportional(12.0), p.text_weak, max);
        ui.painter().galley(pos2(left, rect.top() + 4.0), t, p.text);
        ui.painter()
            .galley(pos2(left, rect.bottom() - 18.0), d, p.text_weak);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(id: &str, text: &str, attachments: Vec<AttachmentSummary>) -> ChatMessage {
        ChatMessage {
            id: id.into(),
            text: text.into(),
            attachments,
            ..Default::default()
        }
    }

    fn image(url: &str) -> AttachmentSummary {
        AttachmentSummary {
            preview_url: Some(url.into()),
            ..AttachmentSummary::new(AttachmentKind::Image, "Photo", Some(url.into()))
        }
    }

    #[test]
    fn shared_items_newest_first_links_once() {
        let messages = vec![
            msg(
                "1",
                "old https://a.example/x",
                vec![image("https://cdn/1.jpg")],
            ),
            msg(
                "2",
                "",
                vec![
                    AttachmentSummary::new(
                        AttachmentKind::File,
                        "plan.pdf",
                        Some("https://cdn/f".into()),
                    ),
                    AttachmentSummary::new(
                        AttachmentKind::Link,
                        "A page",
                        Some("https://a.example/x".into()),
                    ),
                ],
            ),
            msg("3", "new", vec![image("https://cdn/3.jpg")]),
            ChatMessage {
                unsent: true,
                ..msg(
                    "4",
                    "gone https://b.example",
                    vec![image("https://cdn/4.jpg")],
                )
            },
        ];
        let s = shared(&messages);
        let urls: Vec<_> = s.media.iter().filter_map(|a| a.url.as_deref()).collect();
        assert_eq!(urls, ["https://cdn/3.jpg", "https://cdn/1.jpg"]);
        assert_eq!(s.files.len(), 1);
        // The link attachment (newer) gives the title; the same URL typed earlier is not repeated.
        assert_eq!(
            s.links,
            vec![("A page".to_string(), "https://a.example/x".to_string())]
        );
    }

    #[test]
    fn members_start_with_us_then_by_name() {
        let r = |id, name: &str| ReadReceipt {
            user_id: id,
            name: name.into(),
            watermark_ms: 0,
            picture_url: None,
        };
        let names = |rs: &[ReadReceipt]| -> Vec<String> {
            members(rs, &[], 100, |_| None)
                .into_iter()
                .map(|m| m.name)
                .collect()
        };
        assert_eq!(
            names(&[r(1, "Zoe"), r(2, "Ánh"), r(3, "")]),
            ["You", "Ánh", "Someone", "Zoe"]
        );
        assert_eq!(
            members(&[r(7, "Zoe")], &[], 100, |_| None)
                .iter()
                .map(|m| (m.name.as_str(), m.id))
                .collect::<Vec<_>>(),
            [("You", 0), ("Zoe", 7)]
        );
        assert_eq!(names(&[]), ["You"]);

        // Listed by nickname, with their own name kept.
        let nickname = |id| [(1, "Boss"), (100, "Chief")].iter().find(|x| x.0 == id);
        let shown: Vec<(String, Option<String>)> =
            members(&[r(2, "Cat"), r(1, "Zoe")], &[], 100, |id| {
                nickname(id).map(|x| x.1)
            })
            .into_iter()
            .map(|m| (m.name, m.nickname))
            .collect();
        assert_eq!(
            shown,
            [
                ("You".into(), Some("Chief".into())),
                ("Zoe".into(), Some("Boss".into())),
                ("Cat".into(), None),
            ]
        );

        let admins = |admins: &[i64], me| -> Vec<bool> {
            members(&[r(7, "Zoe"), r(8, "Ann")], admins, me, |_| None)
                .iter()
                .map(|m| m.admin)
                .collect()
        };
        // Us, Ann, Zoe.
        assert_eq!(admins(&[7, 100], 100), [true, false, true]);
        assert_eq!(admins(&[8], 100), [false, true, false]);
        // Not known yet who we are.
        assert_eq!(admins(&[0], 0), [false, false, false]);
    }

    #[test]
    fn domains() {
        assert_eq!(domain("https://www.example.com/a?b"), "example.com");
        assert_eq!(domain("http://rust-lang.org"), "rust-lang.org");
        assert_eq!(domain("example.org/path"), "example.org");
    }
}
