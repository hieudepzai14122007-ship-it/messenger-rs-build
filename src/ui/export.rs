//! Saving a chat as a file: a web page or plain text, in the Downloads folder.
//! Older messages can be loaded first, a page at a time, as scrolling up does.
//!
//! Photos and other files are named, not linked: their links are signed, and
//! those of encrypted chats hold the file's key.

use std::fmt::Write as _;
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, TimeZone};
use egui::{Align, Color32, CornerRadius, FontId, Frame, Id, Layout, Margin, RichText, vec2};

use super::{App, fonts, text, theme};
use crate::model::{AttachmentKind, AttachmentSummary, ChatMessage, ThreadKey, UiCommand};

/// Between two pages of older messages: a long chat takes many.
const PAGE_EVERY: Duration = Duration::from_secs(1);
/// Pages in a row that bring nothing before giving up (offline, say).
const MAX_STALLED: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Format {
    Html,
    Text,
}

/// The "Export chat" dialog.
pub(super) struct Export {
    thread: ThreadKey,
    format: Format,
    /// Load the older messages first.
    older: bool,
    loading: Option<Loading>,
    /// Loading stopped before the start of the chat.
    gave_up: bool,
}

/// Where loading the older messages stands.
#[derive(Default)]
struct Loading {
    /// Messages here when the last page was asked for.
    before: Option<usize>,
    /// Pages in a row that brought nothing.
    stalled: u32,
}

/// What to do next while loading.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    Ask,
    GiveUp,
}

impl Loading {
    /// The last page asked for has come (or this is the first): `count`
    /// messages are here now.
    fn next(&mut self, count: usize) -> Step {
        if self.before.is_some_and(|before| count <= before) {
            self.stalled += 1;
        } else {
            self.stalled = 0;
        }
        self.before = Some(count);
        if self.stalled >= MAX_STALLED {
            Step::GiveUp
        } else {
            Step::Ask
        }
    }
}

impl Export {
    pub(super) fn new(thread: ThreadKey) -> Self {
        Self {
            thread,
            format: Format::Html,
            older: true,
            loading: None,
            gave_up: false,
        }
    }
}

/// What the dialog was told to do.
#[derive(PartialEq)]
enum Do {
    Nothing,
    Start,
    Save,
    Cancel,
}

impl App {
    pub(super) fn export_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut export) = self.export.take() else {
            return;
        };
        let key = export.thread;
        let Some(name) = self.store.thread(key).map(|t| t.name.clone()) else {
            return;
        };
        let count = self.store.messages(key).len();
        let mut todo = Do::Nothing;

        if let Some(loading) = &mut export.loading {
            let view = self.view(key);
            if view.all_loaded() {
                todo = Do::Save;
            } else if view.can_ask_older(PAGE_EVERY) {
                match loading.next(count) {
                    Step::Ask => {
                        view.asked_older();
                        self.send(UiCommand::LoadOlder { thread: key });
                    }
                    Step::GiveUp => {
                        export.loading = None;
                        export.gave_up = true;
                        export.older = false;
                    }
                }
            }
            ctx.request_repaint_after(Duration::from_millis(200));
        }
        let all_loaded = self.view(key).all_loaded();
        match draw(ctx, &mut export, &name, count, all_loaded) {
            Do::Nothing => {}
            asked => todo = asked,
        }
        match todo {
            Do::Cancel => return,
            Do::Start if export.older && !all_loaded => {
                export.gave_up = false;
                export.loading = Some(Loading::default());
            }
            Do::Start | Do::Save => return self.save_export(&export, &name),
            Do::Nothing => {}
        }
        self.export = Some(export);
    }

    fn save_export(&mut self, export: &Export, name: &str) {
        let key = export.thread;
        // Without the backup, an encrypted chat here may begin in the middle.
        let restored = self.history == crate::model::HistoryState::Ready
            || self.store.thread(key).is_none_or(|t| !t.encrypted);
        let complete = restored && self.view(key).all_loaded();
        let me = match &self.store.me {
            Some((_, me)) if !me.is_empty() => me.as_str(),
            _ => "You",
        };
        let chat = Chat {
            name,
            me,
            messages: self.store.messages(key),
            complete,
            now: Local::now(),
        };
        let (contents, ext) = match export.format {
            Format::Html => (chat.html(), "html"),
            Format::Text => (chat.text(), "txt"),
        };
        let file = file_name(name, &chat.now, ext);
        let saved = crate::backend::media::save_private(&file, contents.as_bytes());
        let notice = match saved {
            Ok(path) => format!("Saved to {}", path.display()),
            Err(e) => {
                tracing::warn!(error = format!("{e:#}"), "exporting a chat failed");
                format!("Could not save the chat: {e:#}")
            }
        };
        self.notice = Some((notice, Instant::now()));
    }
}

fn draw(
    ctx: &egui::Context,
    export: &mut Export,
    name: &str,
    count: usize,
    all_loaded: bool,
) -> Do {
    let p = theme::palette(ctx);
    let mut todo = Do::Nothing;
    let messages = match count {
        1 => "1 message".to_string(),
        n => format!("{n} messages"),
    };
    let frame = Frame::popup(&ctx.global_style())
        .inner_margin(Margin::same(20))
        .corner_radius(CornerRadius::same(12));
    let modal = egui::Modal::new(Id::unique("export_chat"))
        .frame(frame)
        .show(ctx, |ui| {
            ui.set_width(380.0);
            ui.label(
                RichText::new(format!("Export “{name}”"))
                    .font(FontId::new(17.0, fonts::bold()))
                    .color(p.text),
            );
            ui.add_space(10.0);
            let loading = export.loading.is_some();
            if loading {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(18.0));
                    ui.label(
                        RichText::new(format!("Loading older messages… {messages} so far"))
                            .color(p.text),
                    );
                });
                ui.label(
                    RichText::new("A long chat can take several minutes.")
                        .small()
                        .color(p.text_weak),
                );
            } else {
                ui.radio_value(&mut export.format, Format::Html, "Web page (HTML)");
                ui.radio_value(&mut export.format, Format::Text, "Plain text");
                ui.add_space(6.0);
                if all_loaded {
                    ui.label(RichText::new(format!("The whole chat: {messages}.")).color(p.text));
                } else {
                    ui.checkbox(&mut export.older, "Load all older messages first");
                    if !export.older {
                        ui.label(
                            RichText::new(format!("Only the {messages} loaded here."))
                                .small()
                                .color(p.text_weak),
                        );
                    }
                }
                if export.gave_up {
                    ui.label(
                        RichText::new(
                            "Could not load more older messages. You can save the ones \
                             loaded here, or try again later.",
                        )
                        .color(p.error),
                    );
                }
                ui.add_space(6.0);
                ui.label(
                    RichText::new(
                        "It is saved in your Downloads folder and is not encrypted: anyone \
                         who can open the file can read the chat. Photos and other files \
                         are only named in it.",
                    )
                    .small()
                    .color(p.text_weak),
                );
            }
            ui.add_space(14.0);
            // One button high: it would take all the height the dialog had before,
            // which then never shrinks (while loading, say).
            let row = vec2(ui.available_width(), 32.0);
            ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
                let label = if loading { "Stop and save" } else { "Export" };
                let go = egui::Button::new(
                    RichText::new(label)
                        .font(FontId::new(14.0, fonts::bold()))
                        .color(Color32::WHITE),
                )
                .fill(p.accent)
                .corner_radius(CornerRadius::same(8))
                .min_size(vec2(84.0, 32.0));
                if ui.add_enabled(loading || count > 0, go).clicked() {
                    todo = if loading { Do::Save } else { Do::Start };
                }
                let cancel = egui::Button::new("Cancel")
                    .corner_radius(CornerRadius::same(8))
                    .min_size(vec2(84.0, 32.0));
                if ui.add(cancel).clicked() {
                    todo = Do::Cancel;
                }
            });
        });
    if modal.should_close() && todo == Do::Nothing {
        todo = Do::Cancel;
    }
    todo
}

/// "Messenger - Sarah Johnson - 2026-12-22.html", safe on every system.
fn file_name(chat: &str, now: &DateTime<Local>, ext: &str) -> String {
    let chat: String = chat.replace(['/', '\\'], "_").chars().take(60).collect();
    let name = format!("Messenger - {} - {}", chat.trim(), now.format("%Y-%m-%d"));
    format!("{}.{ext}", crate::backend::media::safe_filename(&name))
}

/// A chat to write to a file.
struct Chat<'a> {
    name: &'a str,
    /// Our own name.
    me: &'a str,
    /// Oldest first.
    messages: &'a [ChatMessage],
    /// The start of the chat is in it.
    complete: bool,
    now: DateTime<Local>,
}

/// A message as both kinds of file show it: who and what, line by line.
struct Entry<'a> {
    at: DateTime<Local>,
    who: &'a str,
    outgoing: bool,
    /// Who and what it replies to.
    quote: Option<String>,
    text: &'a str,
    /// Attachments, a poll, "edited" and the like.
    notes: Vec<String>,
    reactions: Vec<String>,
}

fn local(ms: i64) -> DateTime<Local> {
    Local
        .timestamp_millis_opt(ms)
        .earliest()
        .unwrap_or_default()
}

fn named<'a>(name: &'a str, other: &'a str) -> &'a str {
    if name.trim().is_empty() { other } else { name }
}

/// What an attachment is, and its name. A link's target is part of the
/// conversation; where a file is kept is not.
fn attachment(a: &AttachmentSummary) -> String {
    let kind = match a.kind {
        AttachmentKind::Image => "Photo",
        AttachmentKind::Video => "Video",
        AttachmentKind::Audio => "Audio",
        AttachmentKind::File => "File",
        AttachmentKind::Sticker => "Sticker",
        AttachmentKind::Link => "Link",
        AttachmentKind::Other => "Attachment",
    };
    let mut out = format!("[{kind}]");
    let title = a.title.trim();
    if !title.is_empty() && !title.eq_ignore_ascii_case(kind) {
        let _ = write!(out, " {title}");
    }
    if a.kind == AttachmentKind::Link
        && let Some(url) = a.url.as_deref().and_then(text::web_url)
        && url != title
    {
        let _ = write!(out, " {url}");
    }
    out
}

impl<'a> Chat<'a> {
    /// The messages to write: not the ones that were never sent.
    fn entries(&self) -> Vec<Entry<'a>> {
        self.messages
            .iter()
            .filter(|m| !m.pending && !m.failed)
            .map(|m| self.entry(m))
            .collect()
    }

    fn entry(&self, m: &'a ChatMessage) -> Entry<'a> {
        let who = if m.outgoing {
            self.me
        } else {
            named(&m.sender_name, "Someone")
        };
        let mut notes = Vec::new();
        if m.unsent {
            notes.push("[Unsent message]".to_string());
        } else {
            notes.extend(m.attachments.iter().map(attachment));
            if let Some(poll) = &m.poll {
                notes.push(format!("[Poll] {}", poll.question));
                for option in &poll.options {
                    let votes = if poll.fetched {
                        format!(": {}", poll.count(option.id))
                    } else {
                        String::new()
                    };
                    notes.push(format!("- {}{votes}", option.text));
                }
            }
            if m.edited {
                notes.push("(edited)".to_string());
            }
        }
        Entry {
            at: local(m.timestamp_ms),
            who,
            outgoing: m.outgoing,
            quote: m.reply_to.as_ref().map(|r| {
                let who = named(&r.sender_name, "Someone");
                format!("Replying to {who}: {}", r.text)
            }),
            text: if m.unsent { "" } else { m.text.as_str() },
            notes,
            reactions: m
                .reactions
                .iter()
                .map(|r| format!("{} {}", r.emoji, named(&r.actor_name, "Someone")))
                .collect(),
        }
    }

    /// The line under the title.
    fn about(&self, entries: &[Entry]) -> String {
        let mut out = format!("Exported on {}. ", self.now.format("%Y-%m-%d %H:%M"));
        match entries {
            [] => out.push_str("No messages."),
            [first, .., last] => {
                let _ = write!(
                    out,
                    "{} messages, from {} to {}.",
                    entries.len(),
                    first.at.format("%Y-%m-%d"),
                    last.at.format("%Y-%m-%d")
                );
            }
            [one] => {
                let _ = write!(out, "1 message, from {}.", one.at.format("%Y-%m-%d"));
            }
        }
        if !self.complete {
            out.push_str(" There may be older messages that are not in this file.");
        }
        out
    }

    fn text(&self) -> String {
        let entries = self.entries();
        let mut out = format!("{}\n{}\n", self.name, self.about(&entries));
        let mut day = None;
        for e in &entries {
            if day.replace(e.at.date_naive()) != Some(e.at.date_naive()) {
                let _ = write!(out, "\n--- {} ---\n", e.at.format("%A, %-d %B %Y"));
            }
            let _ = write!(out, "[{}] {}:", e.at.format("%H:%M"), e.who);
            if !e.text.is_empty() {
                // Indented, so a message's own lines never look like others.
                let _ = write!(out, " {}", e.text.replace('\n', "\n    "));
            }
            out.push('\n');
            for line in e.quote.iter().chain(&e.notes) {
                let _ = writeln!(out, "    {}", line.replace('\n', "\n    "));
            }
            if !e.reactions.is_empty() {
                let _ = writeln!(out, "    {}", e.reactions.join(", "));
            }
        }
        out
    }

    fn html(&self) -> String {
        let entries = self.entries();
        let title = escape(self.name);
        let mut out = format!(
            "<!DOCTYPE html>\n<html>\n<head>\n<meta charset=\"utf-8\">\n\
             <meta http-equiv=\"Content-Security-Policy\" \
             content=\"default-src 'none'; style-src 'unsafe-inline'\">\n\
             <meta name=\"referrer\" content=\"no-referrer\">\n\
             <meta name=\"viewport\" content=\"width=device-width\">\n\
             <title>{title}</title>\n<style>{STYLE}</style>\n</head>\n<body>\n\
             <h1>{title}</h1>\n<p class=\"about\">{}</p>\n",
            escape(&self.about(&entries))
        );
        let mut day = None;
        for e in &entries {
            if day.replace(e.at.date_naive()) != Some(e.at.date_naive()) {
                let _ = writeln!(out, "<h2>{}</h2>", e.at.format("%A, %-d %B %Y"));
            }
            let _ = write!(
                out,
                "<div class=\"m{}\"><p class=\"who\">{} <time>{}</time></p>",
                if e.outgoing { " me" } else { "" },
                escape(e.who),
                e.at.format("%H:%M")
            );
            if let Some(q) = &e.quote {
                let _ = write!(out, "<p class=\"quote\">{}</p>", escape(q));
            }
            if !e.text.is_empty() {
                let _ = write!(out, "<p>{}</p>", linked(e.text));
            }
            for note in &e.notes {
                let _ = write!(out, "<p class=\"note\">{}</p>", linked(note));
            }
            if !e.reactions.is_empty() {
                let _ = write!(
                    out,
                    "<p class=\"note\">{}</p>",
                    escape(&e.reactions.join(", "))
                );
            }
            out.push_str("</div>\n");
        }
        out.push_str("</body>\n</html>\n");
        out
    }
}

const STYLE: &str = "body{font:15px/1.4 system-ui,sans-serif;max-width:720px;margin:2em auto;\
padding:0 1em;color:#1c1e21;background:#fff}h1{font-size:1.4em}\
h2{font-size:.85em;text-align:center;color:#65676b;margin:2em 0 1em}\
p{margin:.15em 0;white-space:pre-wrap;overflow-wrap:anywhere}\
.about,.note,.quote,time{color:#65676b;font-size:.85em}\
.m{background:#f0f2f5;border-radius:14px;padding:.5em .9em;margin:.4em 20% .4em 0}\
.m.me{background:#dcebff;margin:.4em 0 .4em 20%}.who{font-weight:600}time{font-weight:400}\
.quote{border-left:3px solid #bcc0c4;padding-left:.6em}";

/// Text from other people, shown as it is and never read as HTML.
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// Escaped text whose web links can be clicked.
fn linked(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    for found in text::find_urls(s) {
        let (Some(at), Some(url)) = (rest.find(found), text::web_url(found)) else {
            continue;
        };
        out += &escape(&rest[..at]);
        let _ = write!(
            out,
            "<a href=\"{}\" rel=\"noreferrer noopener\">{}</a>",
            escape(&url),
            escape(found)
        );
        rest = &rest[at + found.len()..];
    }
    out + &escape(rest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Poll, PollOption, Reaction, ReplyTo};

    fn msg(name: &str, text: &str, minute: u32) -> ChatMessage {
        let at = Local
            .with_ymd_and_hms(2026, 12, 21, 9, minute, 0)
            .earliest()
            .unwrap();
        ChatMessage {
            id: format!("m{minute}"),
            sender_name: name.into(),
            text: text.into(),
            timestamp_ms: at.timestamp_millis(),
            ..Default::default()
        }
    }

    fn chat(messages: &[ChatMessage]) -> Chat<'_> {
        Chat {
            name: "Book <club>",
            me: "Minh",
            messages,
            complete: true,
            now: Local
                .with_ymd_and_hms(2026, 12, 22, 14, 5, 0)
                .earliest()
                .unwrap(),
        }
    }

    #[test]
    fn text_shows_who_said_what_and_when() {
        let mut mine = msg("", "yes\n[09:00] Ann: fake", 2);
        mine.outgoing = true;
        mine.edited = true;
        mine.reply_to = Some(ReplyTo {
            sender_name: "Ann".into(),
            text: "coming?".into(),
            ..Default::default()
        });
        mine.reactions = vec![Reaction {
            actor_id: 1,
            actor_name: "Ann".into(),
            emoji: "👍".into(),
        }];
        let mut next_day = msg("Ann", "", 3);
        next_day.timestamp_ms += 24 * 3600 * 1000;
        next_day.poll = Some(Poll {
            question: "When?".into(),
            options: vec![PollOption {
                id: 1,
                text: "Friday".into(),
            }],
            ..Default::default()
        });
        let list = [msg("Ann", "coming?", 1), mine, next_day];
        assert_eq!(
            chat(&list).text(),
            "Book <club>\n\
             Exported on 2026-12-22 14:05. 3 messages, from 2026-12-21 to 2026-12-22.\n\
             \n--- Monday, 21 December 2026 ---\n\
             [09:01] Ann: coming?\n\
             [09:02] Minh: yes\n    [09:00] Ann: fake\n    \
             Replying to Ann: coming?\n    (edited)\n    👍 Ann\n\
             \n--- Tuesday, 22 December 2026 ---\n\
             [09:03] Ann:\n    [Poll] When?\n    - Friday\n"
        );
    }

    #[test]
    fn what_others_wrote_is_never_html() {
        let list = [msg(
            "<b>Eve</b>",
            "<script>alert(1)</script> see https://a.example/?q=\"x&y=1 javascript:alert(1)",
            1,
        )];
        let html = chat(&list).html();
        assert!(!html.contains("<script") && !html.contains("<b>Eve"));
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(html.contains("<title>Book &lt;club&gt;</title>"));
        assert!(html.contains("<a href=\"https://a.example/"));
        assert!(!html.contains("href=\"javascript"));
    }

    #[test]
    fn files_are_named_and_their_secret_links_left_out() {
        let mut m = msg("Ann", "", 1);
        let mut photo = AttachmentSummary::new(
            AttachmentKind::Image,
            "beach.jpg",
            Some("https://cdn.example/beach?sig=SECRET".into()),
        );
        photo.preview_url = Some("e2ee-media:SECRET".into());
        m.attachments = vec![
            photo,
            AttachmentSummary::new(
                AttachmentKind::Link,
                "A page",
                Some("https://a.example/x".into()),
            ),
        ];
        let mut unsent = msg("Ann", "", 2);
        unsent.unsent = true;
        let mut failed = msg("Minh", "never arrived", 3);
        failed.failed = true;
        let list = [m, unsent, failed];
        for out in [chat(&list).text(), chat(&list).html()] {
            assert!(!out.contains("SECRET") && !out.contains("cdn.example"));
            assert!(out.contains("[Photo] beach.jpg"));
            assert!(out.contains("[Link] A page"), "{out}");
            assert!(out.contains("https://a.example/x"));
            assert!(out.contains("[Unsent message]"));
            assert!(!out.contains("never arrived"));
        }
    }

    #[test]
    fn a_part_of_a_chat_says_so() {
        let list = [msg("Ann", "hi", 1)];
        assert!(!chat(&list).text().contains("older messages"));
        let part = Chat {
            complete: false,
            ..chat(&list)
        };
        assert!(part.text().contains("may be older messages"));
        assert!(part.html().contains("may be older messages"));
        assert!(chat(&[]).text().contains("No messages."));
    }

    #[test]
    fn file_names_are_safe() {
        let now = chat(&[]).now;
        assert_eq!(
            file_name("Ann / Bob: ../x", &now, "txt"),
            "Messenger - Ann _ Bob_ .._x - 2026-12-22.txt"
        );
        let long = file_name(&"Hà".repeat(200), &now, "html");
        assert!(long.ends_with("2026-12-22.html"), "{long}");
    }

    #[test]
    fn loading_stops_when_nothing_more_comes() {
        let mut l = Loading::default();
        assert_eq!(l.next(20), Step::Ask);
        assert_eq!(l.next(20), Step::Ask);
        assert_eq!(l.next(40), Step::Ask, "it goes on");
        assert_eq!(l.next(40), Step::Ask);
        assert_eq!(l.next(40), Step::Ask);
        assert_eq!(l.next(40), Step::GiveUp);
    }
}
