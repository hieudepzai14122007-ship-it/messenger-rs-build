//! Polls: the card a poll shows as in the chat (vote by clicking an option),
//! and the "Create a poll" dialog of group chats.

use std::sync::Arc;

use egui::{
    Align, Color32, CornerRadius, FontId, Frame, Galley, Id, Margin, Rect, RichText, Sense, Stroke,
    TextEdit, pos2, vec2,
};

use super::{App, fonts, theme, widgets};
use crate::model::{POLL_TEXT_MAX, Poll, ThreadKey, UiCommand, poll_problem};

const CARD_MAX_W: f32 = 340.0;
const PAD: f32 = 12.0;
const ROW_H: f32 = 40.0;
const ROW_GAP: f32 = 6.0;
/// Options a new poll starts with, and the most it can have here.
const START_OPTIONS: usize = 2;
const MAX_OPTIONS: usize = 10;
/// The dialog's width, which every field takes.
const DIALOG_W: f32 = 380.0;

/// A poll card, laid out.
pub(super) struct Card {
    pub size: egui::Vec2,
    question: Arc<Galley>,
    options: Vec<Arc<Galley>>,
}

/// How many people voted, for the line under the question.
fn voters_line(poll: &Poll) -> String {
    if !poll.fetched {
        return "Loading the votes…".into();
    }
    match poll
        .votes
        .values()
        .filter(|v| !v.options.is_empty())
        .count()
    {
        0 => "No votes yet".into(),
        1 => "1 person voted".into(),
        n => format!("{n} people voted"),
    }
}

pub(super) fn layout(ui: &egui::Ui, poll: &Poll, max_w: f32, p: &theme::Palette) -> Card {
    let w = max_w.min(CARD_MAX_W);
    let question = widgets::wrapped(
        ui,
        &poll.question,
        FontId::new(15.0, fonts::bold()),
        p.text,
        w - PAD * 2.0,
    );
    // Room for the tick at the left and the count at the right.
    let text_w = w - PAD * 2.0 - 34.0 - 40.0;
    let options: Vec<Arc<Galley>> = poll
        .options
        .iter()
        .map(|o| widgets::one_line(ui, &o.text, FontId::proportional(14.0), p.text, text_w))
        .collect();
    let rows = options.len() as f32;
    let h = PAD + question.size().y + 4.0 + 16.0 + 10.0 + rows * (ROW_H + ROW_GAP) - ROW_GAP + PAD;
    Card {
        size: vec2(w, h),
        question,
        options,
    }
}

/// Who the poll's people are, for the tooltips.
pub(super) struct Look<'a> {
    pub me: i64,
    pub name_of: &'a dyn Fn(i64) -> String,
    pub faded: bool,
}

/// Paint the card in `rect`. Returns our new choices when an option was
/// clicked (it is chosen, or unchosen if it was).
pub(super) fn paint(
    ui: &mut egui::Ui,
    rect: Rect,
    card: &Card,
    poll: &Poll,
    look: &Look,
    id: Id,
    p: &theme::Palette,
) -> Option<Vec<i64>> {
    let painter = ui.painter_at(rect);
    let fill = if look.faded {
        p.bubble_in.gamma_multiply(0.6)
    } else {
        p.bubble_in
    };
    painter.rect_filled(rect, CornerRadius::same(18), fill);
    let mut y = rect.top() + PAD;
    let left = rect.left() + PAD;
    painter.galley(pos2(left, y), card.question.clone(), p.text);
    y += card.question.size().y + 4.0;
    painter.text(
        pos2(left, y),
        egui::Align2::LEFT_TOP,
        voters_line(poll),
        FontId::proportional(12.5),
        p.text_weak,
    );
    y += 16.0 + 10.0;

    let mine = poll.choices_of(look.me);
    let most = poll
        .options
        .iter()
        .map(|o| poll.count(o.id))
        .max()
        .unwrap_or(0)
        .max(1);
    let mut picked = None;
    for (i, (option, galley)) in poll.options.iter().zip(&card.options).enumerate() {
        let row = Rect::from_min_size(pos2(left, y), vec2(rect.width() - PAD * 2.0, ROW_H));
        y += ROW_H + ROW_GAP;
        let sense = if poll.fetched {
            Sense::click()
        } else {
            Sense::hover()
        };
        let resp = ui.interact(row, id.with(i), sense);
        let chosen = mine.contains(&option.id);
        let count = poll.count(option.id);
        // The row, with its share of the votes as a bar.
        painter.rect_filled(row, CornerRadius::same(10), p.bg);
        if count > 0 {
            let share = count as f32 / most as f32;
            let bar = Rect::from_min_size(row.min, vec2(row.width() * share, row.height()));
            painter.rect_filled(bar, CornerRadius::same(10), p.accent.gamma_multiply(0.18));
        }
        let border = if chosen || resp.hovered() {
            p.accent
        } else {
            p.separator
        };
        painter.rect_stroke(
            row,
            CornerRadius::same(10),
            Stroke::new(1.0, border),
            egui::StrokeKind::Inside,
        );
        // A tick in a circle: filled when it is one of ours.
        let c = pos2(row.left() + 17.0, row.center().y);
        if chosen {
            painter.circle_filled(c, 9.0, p.accent);
            widgets::check_mark(&painter, c, 9.0, Color32::WHITE);
        } else {
            painter.circle_stroke(c, 8.5, Stroke::new(1.5, p.text_weak));
        }
        let ty = row.center().y - galley.size().y / 2.0;
        painter.galley(pos2(row.left() + 34.0, ty), galley.clone(), p.text);
        if count > 0 {
            painter.text(
                pos2(row.right() - 12.0, row.center().y),
                egui::Align2::RIGHT_CENTER,
                count.to_string(),
                FontId::new(13.5, fonts::bold()),
                p.text_weak,
            );
        }
        let resp = if poll.fetched {
            resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        } else {
            resp
        };
        let voters = poll.voters(option.id);
        let resp = if voters.is_empty() {
            resp
        } else {
            let names: Vec<String> = voters
                .iter()
                .map(|&v| {
                    if v == look.me {
                        "You".to_string()
                    } else {
                        (look.name_of)(v)
                    }
                })
                .collect();
            resp.on_hover_text(names.join("\n"))
        };
        if resp.clicked() {
            picked = Some(toggle(mine, option.id));
        }
    }
    picked
}

/// Our choices after clicking `option`: added, or taken away if chosen.
fn toggle(mine: &[i64], option: i64) -> Vec<i64> {
    let mut out: Vec<i64> = mine.iter().copied().filter(|&o| o != option).collect();
    if out.len() == mine.len() {
        out.push(option);
    }
    out.sort_unstable();
    out
}

/// Three bars of rising height (a poll), `size` points across.
pub(super) fn poll_icon(painter: &egui::Painter, c: egui::Pos2, size: f32, color: Color32) {
    let r = size / 2.0;
    let w = size * 0.2;
    let bottom = c.y + r * 0.8;
    for (i, h) in [0.55, 1.0, 0.75].into_iter().enumerate() {
        let x = c.x - r * 0.75 + i as f32 * (w + size * 0.12);
        let bar = Rect::from_min_max(pos2(x, bottom - size * 0.8 * h), pos2(x + w, bottom));
        painter.rect_filled(bar, CornerRadius::same(1), color);
    }
}

/// The "Create a poll" dialog, while it is open.
pub(super) struct PollDraft {
    thread: ThreadKey,
    question: String,
    options: Vec<String>,
    focused: bool,
    /// Enter was pressed in a field: the option to type in next.
    focus_option: Option<usize>,
}

impl PollDraft {
    pub(super) fn new(thread: ThreadKey) -> Self {
        Self {
            thread,
            question: String::new(),
            options: vec![String::new(); START_OPTIONS],
            focused: false,
            focus_option: None,
        }
    }

    /// Once the last option is typed in, a blank one is offered after it.
    fn grow(&mut self) {
        if self.options.len() < MAX_OPTIONS
            && self.options.last().is_some_and(|o| !o.trim().is_empty())
        {
            self.options.push(String::new());
        }
    }
}

/// A text field in the dialog's style.
fn field<'a>(text: &'a mut String, hint: &'a str, p: &theme::Palette) -> TextEdit<'a> {
    TextEdit::singleline(text)
        .hint_text(hint)
        .char_limit(POLL_TEXT_MAX)
        .frame(
            Frame::new()
                .fill(p.field_bg)
                .corner_radius(CornerRadius::same(18))
                .inner_margin(Margin::symmetric(14, 8)),
        )
        .desired_width(f32::INFINITY)
}

impl App {
    pub(super) fn poll_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut draft) = self.poll_draft.take() else {
            return;
        };
        let p = theme::palette(ctx);
        let problem = poll_problem(&draft.question, &draft.options);
        let mut create = false;
        let mut close = false;
        let frame = Frame::popup(&ctx.global_style())
            .inner_margin(Margin::same(20))
            .corner_radius(CornerRadius::same(12));
        let modal = egui::Modal::new(Id::unique(("poll", draft.thread)))
            .frame(frame)
            .show(ctx, |ui| {
                ui.set_width(DIALOG_W);
                ui.label(
                    RichText::new("Create a poll")
                        .font(FontId::new(17.0, fonts::bold()))
                        .color(p.text),
                );
                ui.add_space(10.0);
                let q = ui.add(field(&mut draft.question, "Ask a question", &p));
                if !draft.focused {
                    q.request_focus();
                    draft.focused = true;
                }
                let enter = |r: &egui::Response| {
                    r.lost_focus() && r.ctx.input(|i| i.key_pressed(egui::Key::Enter))
                };
                let mut next = enter(&q).then_some(0);
                ui.add_space(12.0);
                ui.label(
                    RichText::new("Options")
                        .font(FontId::new(12.5, fonts::bold()))
                        .color(p.text_weak),
                );
                ui.add_space(4.0);
                let mut remove = None;
                let removable = draft.options.len() > START_OPTIONS;
                let focus = draft.focus_option.take();
                for (i, option) in draft.options.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        let width = if removable { DIALOG_W - 30.0 } else { DIALOG_W };
                        let resp = ui.add_sized(
                            vec2(width, 34.0),
                            field(option, &format!("Option {}", i + 1), &p),
                        );
                        if focus == Some(i) {
                            resp.request_focus();
                        }
                        if enter(&resp) {
                            next = Some(i + 1);
                        }
                        if removable
                            && widgets::icon_button(
                                ui,
                                24.0,
                                widgets::close_icon,
                                p.text_weak,
                                true,
                            )
                            .on_hover_text("Remove this option")
                            .clicked()
                        {
                            remove = Some(i);
                        }
                    });
                    ui.add_space(4.0);
                }
                if let Some(i) = remove {
                    draft.options.remove(i);
                }
                draft.grow();
                draft.focus_option = next;
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Everyone in the chat can vote for one option or more.")
                        .small()
                        .color(p.text_weak),
                );
                ui.add_space(14.0);
                let row = vec2(ui.available_width(), 32.0);
                ui.allocate_ui_with_layout(row, egui::Layout::right_to_left(Align::Center), |ui| {
                    let button = egui::Button::new(
                        RichText::new("Create")
                            .font(FontId::new(14.0, fonts::bold()))
                            .color(Color32::WHITE),
                    )
                    .fill(p.accent)
                    .corner_radius(CornerRadius::same(8))
                    .min_size(vec2(84.0, 32.0));
                    let resp = ui.add_enabled(problem.is_none(), button);
                    let resp = match problem {
                        Some(why) => resp.on_disabled_hover_text(why),
                        None => resp,
                    };
                    if resp.clicked() {
                        create = true;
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
        if create {
            self.send(UiCommand::CreatePoll {
                thread: draft.thread,
                question: draft.question,
                options: draft.options,
            });
        } else if !close {
            self.poll_draft = Some(draft);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{PollOption, PollVote};

    #[test]
    fn clicking_an_option_chooses_it_or_takes_it_back() {
        assert_eq!(toggle(&[], 2), [2]);
        assert_eq!(toggle(&[1, 3], 2), [1, 2, 3]);
        assert_eq!(toggle(&[1, 2, 3], 2), [1, 3]);
    }

    #[test]
    fn the_line_under_the_question() {
        let mut poll = Poll {
            options: vec![PollOption {
                id: 1,
                text: "A".into(),
            }],
            ..Poll::default()
        };
        assert_eq!(voters_line(&poll), "Loading the votes…");
        poll.fetched = true;
        assert_eq!(voters_line(&poll), "No votes yet");
        let vote = |o: Vec<i64>| PollVote {
            options: o,
            timestamp_ms: 0,
        };
        poll.votes.insert(5, vote(vec![1]));
        assert_eq!(voters_line(&poll), "1 person voted");
        poll.votes.insert(6, vote(vec![1]));
        poll.votes.insert(7, vote(vec![]));
        assert_eq!(voters_line(&poll), "2 people voted");
    }

    #[test]
    fn a_new_poll_offers_a_blank_option_once_the_last_is_typed() {
        let mut d = PollDraft::new(1);
        assert_eq!(d.options.len(), 2);
        d.grow();
        assert_eq!(d.options.len(), 2);
        d.options[1] = "B".into();
        d.grow();
        assert_eq!(d.options.len(), 3);
        d.options = vec!["x".into(); MAX_OPTIONS];
        d.grow();
        assert_eq!(d.options.len(), MAX_OPTIONS);
    }
}
