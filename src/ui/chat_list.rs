//! Left panel: search box and the list of chats.

use egui::text::LayoutJob;
use egui::{
    Align, CornerRadius, FontId, Frame, Key, KeyboardShortcut, Layout, Margin, Modifiers, RichText,
    Sense, TextEdit, TextFormat, pos2, vec2,
};

use super::chats::{RowAction, chat_menu};
use super::{App, fonts, list_filter, text, theme, widgets};
use crate::desktop::prefs::ChatFilter;

const ROW_HEIGHT: f32 = 68.0;
const AVATAR_RADIUS: f32 = 24.0;

impl App {
    pub(super) fn chat_list_ui(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui.ctx());
        let now = text::now_ms();
        // Relative times ("5m") change: repaint once a minute, nothing more.
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs(60));

        let covered = self.chats_covered(ui.ctx());
        let mut open_first = false;
        Frame::new()
            .inner_margin(Margin {
                left: 16,
                right: 16,
                top: 14,
                bottom: 8,
            })
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    // The gear sits in the window's top-left corner, ahead of
                    // the title.
                    self.settings_button(ui);
                    ui.label(
                        RichText::new("Chats")
                            .font(FontId::new(22.0, fonts::bold()))
                            .color(p.text),
                    );
                    let unread = self.store.unread_count();
                    if unread > 0 {
                        ui.label(super::weak(format!("{unread} unread"), ui.ctx()));
                        let mark = widgets::icon_button(
                            ui,
                            24.0,
                            widgets::double_check_icon,
                            p.text_weak,
                            true,
                        );
                        if mark.on_hover_text("Mark all as read").clicked() {
                            self.mark_all_read();
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        self.new_chat_button(ui);
                    });
                });
                if !covered
                    && ui.input_mut(|i| {
                        i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::N))
                    })
                {
                    self.new_chat = Some(super::new_chat::NewChat::default());
                }
                ui.add_space(6.0);
                // Ctrl+F searches the open chat (if it can be searched); Ctrl+K
                // always finds a chat.
                let chat_open = self
                    .selected
                    .is_some_and(|k| self.store.thread(k).is_some());
                let focus_search = !covered
                    && ui.input_mut(|i| {
                        (!chat_open
                            && i.consume_shortcut(&KeyboardShortcut::new(
                                Modifiers::COMMAND,
                                Key::F,
                            )))
                            || i.consume_shortcut(&KeyboardShortcut::new(
                                Modifiers::COMMAND,
                                Key::K,
                            ))
                    });
                let response = ui.add(
                    TextEdit::singleline(&mut self.search)
                        .id(super::keys::chat_search_id())
                        .hint_text("Search chats")
                        .frame(
                            Frame::new()
                                .fill(p.field_bg)
                                .corner_radius(CornerRadius::same(18))
                                .inner_margin(Margin::symmetric(14, 8)),
                        )
                        .desired_width(f32::INFINITY),
                );
                if focus_search {
                    response.request_focus();
                }
                // Esc already took the focus away by now.
                if (response.has_focus() || response.lost_focus())
                    && ui.input(|i| i.key_pressed(Key::Escape))
                {
                    self.search.clear();
                }
                ui.add_space(8.0);
                self.filter_tabs(ui, &p);
                // Enter opens the first chat found.
                if response.lost_focus()
                    && ui.input(|i| i.key_pressed(Key::Enter))
                    && !self.search.trim().is_empty()
                {
                    open_first = true;
                }
            });

        let query = text::fold(self.search.trim());
        let sorted: Vec<_> = self.store.sorted_keys().to_vec();
        let keys = list_filter::visible(
            &sorted,
            |k| self.store.thread(k),
            &list_filter::Want {
                filter: self.desktop.prefs.chat_filter,
                query: &query,
                pinned: &self.desktop.prefs.pinned,
                keep: self.selected,
            },
        );

        let mut open_first_message = false;
        let nav = if open_first {
            Some(super::keys::Nav::Nth(0))
        } else if covered {
            None
        } else {
            ui.input_mut(super::keys::take_nav)
        };
        if let Some(key) = nav.and_then(|nav| super::keys::target(&keys, self.selected, nav)) {
            if open_first {
                self.search.clear();
            }
            self.select_thread(key);
            self.scroll_list_to = Some(key);
        } else if open_first && keys.is_empty() {
            // No chat by that name: Enter opens the newest message found.
            open_first_message = true;
        }

        // Messages of every chat that contain the words typed.
        let hits = super::search_all::find(
            self.store
                .thread_keys()
                .map(|k| (k, self.store.messages(k))),
            &query.chars().collect::<Vec<_>>(),
            super::search_all::MAX_HITS,
        );
        if open_first_message && let Some(hit) = hits.first() {
            let (thread, id) = (hit.thread, hit.id.clone());
            self.search.clear();
            self.select_thread(thread);
            self.view(thread).jump_to(id);
            self.scroll_list_to = Some(thread);
        }

        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .id_salt("chat_list_scroll")
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if keys.is_empty() && hits.is_empty() {
                    ui.add_space(24.0);
                    ui.vertical_centered(|ui| {
                        let msg = if !query.is_empty() {
                            format!("No chats match “{}”", self.search.trim())
                        } else if self.desktop.prefs.chat_filter != ChatFilter::All {
                            match self.desktop.prefs.chat_filter {
                                ChatFilter::Unread => "No unread chats",
                                ChatFilter::Groups => "No group chats",
                                _ => "No message requests",
                            }
                            .to_string()
                        } else if query.is_empty() {
                            "No chats yet".to_string()
                        } else {
                            format!("No chats match “{}”", self.search.trim())
                        };
                        ui.label(super::weak(msg, ui.ctx()));
                    });
                }
                for key in keys {
                    let top = ui.cursor().top();
                    if let Some(action) = self.chat_row(ui, key, now, &p) {
                        self.row_action(key, action);
                    }
                    if self.scroll_list_to == Some(key) {
                        self.scroll_list_to = None;
                        let x = ui.max_rect().x_range();
                        let rect = egui::Rect::from_x_y_ranges(x, top..=ui.cursor().top());
                        ui.scroll_to_rect(rect, None);
                    }
                }
                self.message_hits_ui(ui, &hits, now);
                ui.add_space(8.0);
            });
    }

    /// One chat in the list: what was done to it (a click opens it; a right
    /// click opens its menu).
    fn chat_row(
        &self,
        ui: &mut egui::Ui,
        key: i64,
        now: i64,
        p: &theme::Palette,
    ) -> Option<RowAction> {
        let t = self.store.thread(key)?;
        let selected = self.selected == Some(key);
        let unread = t.unread && !selected;
        let muted = t.is_muted(now);
        let pinned = self.desktop.prefs.pinned.contains(&key);
        let width = ui.available_width();
        let (rect, response) = ui.allocate_exact_size(vec2(width, ROW_HEIGHT), Sense::click());
        let mut action = response.clicked().then_some(RowAction::Open);
        response.context_menu(|ui| {
            if let Some(picked) = chat_menu(ui, t, unread, pinned, now) {
                action = Some(picked);
            }
        });
        if !ui.is_rect_visible(rect) {
            return action;
        }
        let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);

        let painter = ui.painter_at(rect);
        let bg_rect = rect.shrink2(vec2(8.0, 2.0));
        if selected {
            painter.rect_filled(bg_rect, CornerRadius::same(10), p.row_selected);
        } else if response.hovered() {
            painter.rect_filled(bg_rect, CornerRadius::same(10), p.row_hover);
        }

        let avatar_center = pos2(bg_rect.left() + 10.0 + AVATAR_RADIUS, rect.center().y);
        widgets::avatar(
            &painter,
            avatar_center,
            AVATAR_RADIUS,
            &t.name,
            t.key,
            t.picture_url.as_deref(),
        );
        if self.desktop.prefs.show_active
            && self.store.presence_in(t).is_some_and(|a| a.active_now(now))
        {
            let ring = if selected {
                p.row_selected
            } else if response.hovered() {
                p.row_hover
            } else {
                p.sidebar_bg
            };
            widgets::active_dot(&painter, avatar_center, AVATAR_RADIUS, ring, p.ok);
        }

        let text_left = avatar_center.x + AVATAR_RADIUS + 12.0;
        let right = bg_rect.right() - 12.0;

        // Right column: time and unread dot.
        let time = text::relative_short(now, t.last_activity_ms);
        let time_font = if unread {
            FontId::new(12.0, fonts::bold())
        } else {
            FontId::proportional(12.0)
        };
        let time_color = if unread { p.accent } else { p.text_weak };
        let time_galley = widgets::one_line(ui, &time, time_font, time_color, 60.0);
        let line1_y = rect.center().y - 10.0;
        let line2_y = rect.center().y + 10.0;
        let time_pos = pos2(
            right - time_galley.size().x,
            line1_y - time_galley.size().y / 2.0,
        );
        let time_w = time_galley.size().x;
        painter.galley(time_pos, time_galley, time_color);
        if unread {
            // Grey for a muted chat, as Messenger does.
            let dot = if muted { p.text_weak } else { p.accent };
            painter.circle_filled(pos2(right - 5.0, line2_y), 5.0, dot);
        }
        let pin_w = if pinned { 16.0 } else { 0.0 };
        if pinned {
            let x = right - if unread { 22.0 } else { 6.0 };
            widgets::pin_icon(&painter, pos2(x, line2_y), 12.0, p.text_weak);
        }

        // Name (+ lock for E2EE chats).
        let name_font = if unread {
            FontId::new(15.0, fonts::bold())
        } else {
            FontId::proportional(15.0)
        };
        let lock_w = if t.encrypted { 16.0 } else { 0.0 };
        let muted_w = if muted { 18.0 } else { 0.0 };
        let name_max = (right - time_w - 10.0 - text_left - lock_w - muted_w).max(10.0);
        let name_galley = widgets::one_line(ui, &t.name, name_font, p.text, name_max);
        let name_size = name_galley.size();
        painter.galley(
            pos2(text_left, line1_y - name_size.y / 2.0),
            name_galley,
            p.text,
        );
        if t.encrypted {
            widgets::lock_icon(
                &painter,
                pos2(text_left + name_size.x + 9.0, line1_y),
                11.0,
                p.text_weak,
            );
        }
        if muted {
            widgets::muted_icon(
                &painter,
                pos2(text_left + name_size.x + lock_w + 10.0, line1_y),
                12.0,
                p.text_weak,
            );
        }

        // Snippet.
        let (snippet_font, snippet_color) = if unread {
            (FontId::new(13.5, fonts::bold()), p.text)
        } else {
            (FontId::proportional(13.5), p.text_weak)
        };
        let snippet_max = (right - text_left - pin_w - if unread { 18.0 } else { 0.0 }).max(10.0);
        let draft = (!selected).then(|| self.draft_of(key)).flatten();
        let snippet = match draft {
            Some(draft) => draft_line(ui, draft, p, snippet_max),
            None => widgets::one_line(ui, &t.snippet, snippet_font, snippet_color, snippet_max),
        };
        let snippet_h = snippet.size().y;
        painter.galley(
            pos2(text_left, line2_y - snippet_h / 2.0),
            snippet,
            snippet_color,
        );

        action
    }
}

/// "Draft: <its first line>", on one line, for a chat with text not sent yet.
fn draft_line(
    ui: &egui::Ui,
    draft: &str,
    p: &theme::Palette,
    max_width: f32,
) -> std::sync::Arc<egui::Galley> {
    let first = draft.trim().lines().next().unwrap_or_default();
    let mut job = LayoutJob::default();
    job.append(
        "Draft: ",
        0.0,
        TextFormat::simple(FontId::new(13.5, fonts::bold()), p.error),
    );
    job.append(
        first,
        0.0,
        TextFormat::simple(FontId::proportional(13.5), p.text_weak),
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(max_width.max(1.0));
    ui.painter().layout_job(job)
}

impl App {
    /// The filter tabs under the search: All, Unread, Groups, and Requests when
    /// there are any.
    fn filter_tabs(&mut self, ui: &mut egui::Ui, p: &theme::Palette) {
        let requests = self.store.request_count();
        let current = self.desktop.prefs.chat_filter;
        let mut tabs = vec![
            (ChatFilter::All, "All".to_string()),
            (ChatFilter::Unread, "Unread".to_string()),
            (ChatFilter::Groups, "Groups".to_string()),
        ];
        if requests > 0 || current == ChatFilter::Requests {
            tabs.push((ChatFilter::Requests, format!("Requests ({requests})")));
        }
        let mut picked = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            for (filter, label) in &tabs {
                let on = *filter == current;
                let (fill, color) = if on {
                    (p.row_selected, p.accent)
                } else {
                    (p.field_bg, p.text)
                };
                let button = egui::Button::new(
                    RichText::new(label.as_str())
                        .font(FontId::new(13.0, fonts::bold()))
                        .color(color),
                )
                .fill(fill)
                .stroke(egui::Stroke::NONE)
                .corner_radius(CornerRadius::same(14))
                .min_size(vec2(0.0, 26.0));
                if ui
                    .add(button)
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    picked = Some(*filter);
                }
            }
        });
        if let Some(filter) = picked
            && filter != current
        {
            self.desktop.prefs.chat_filter = filter;
            self.desktop.save_prefs();
        }
    }

    /// Mark every unread chat read (message requests stay as they are).
    pub(super) fn mark_all_read(&mut self) {
        let unread: Vec<_> = self
            .store
            .threads()
            .filter(|t| t.unread && !t.request)
            .map(|t| t.key)
            .collect();
        for thread in unread {
            self.send(crate::model::UiCommand::MarkRead { thread });
        }
    }
}
