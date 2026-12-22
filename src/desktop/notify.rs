//! New-message notifications: which messages deserve one ([`Filter`]), and
//! showing it with the system's notifications ([`show`]).
//!
//! Message text goes only to the system's notification service on this
//! computer, and is never logged.

use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

use crate::model::{AttachmentKind, ChatMessage, ThreadKey, ThreadSummary};

use super::{DesktopEvent, Events};

/// A notification to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alert {
    pub thread: ThreadKey,
    pub title: String,
    pub body: String,
}

/// What the filter needs to know about the moment.
#[derive(Debug, Clone, Copy)]
pub struct Situation {
    /// Notifications are turned on.
    pub enabled: bool,
    /// Show who wrote and what (otherwise only "New message").
    pub preview: bool,
    /// The user is looking at this chat right now (window focused, chat open).
    pub looking: bool,
    /// Now, in ms since the epoch.
    pub now_ms: i64,
    /// Our user id (an @mention of us gets through a mute).
    pub me: i64,
}

/// Messages older than the app's start, minus this, never notify: they are
/// history being loaded, not news. Leaves room for a clock a little off.
const START_SLACK_MS: i64 = 30_000;
/// At most this many notifications per `BURST_WINDOW`: a flood (say, after the
/// computer wakes up) is not turned into a wall of popups.
const BURST_MAX: usize = 4;
const BURST_WINDOW: Duration = Duration::from_secs(10);
/// Message ids remembered, so an edit or a reload never notifies twice.
const REMEMBERED: usize = 4096;
/// Longest notification text, in characters.
const MAX_BODY_CHARS: usize = 180;

/// Decides which incoming messages get a notification.
pub struct Filter {
    started_ms: i64,
    seen: HashSet<String>,
    seen_order: VecDeque<String>,
    recent: VecDeque<Instant>,
}

impl Filter {
    pub fn new(started_ms: i64) -> Self {
        Self {
            started_ms,
            seen: HashSet::new(),
            seen_order: VecDeque::new(),
            recent: VecDeque::new(),
        }
    }

    /// Messages just upserted into a chat (`thread`, when known), before the UI
    /// stores them; `known` says whether the UI already has a message (an
    /// undecryptable placeholder doesn't count). Returns
    /// the notification to show, if any: one per batch, for its newest new
    /// message.
    pub fn check(
        &mut self,
        thread: Option<&ThreadSummary>,
        messages: &[ChatMessage],
        known: impl Fn(&str) -> bool,
        now: Situation,
    ) -> Option<Alert> {
        let mut fresh: Vec<&ChatMessage> = Vec::new();
        for m in messages {
            // An encrypted message not decrypted yet: its retry, under the same
            // id, is the one to notify about.
            if m.text == crate::backend::UNDECRYPTABLE_TEXT {
                continue;
            }
            let first_time = !known(&m.id) && self.remember(&m.id);
            if first_time
                && !m.outgoing
                && !m.pending
                && !m.unsent
                && m.timestamp_ms >= self.started_ms - START_SLACK_MS
            {
                fresh.push(m);
            }
        }
        let newest = fresh.iter().max_by_key(|m| m.timestamp_ms)?;
        // Muted, unless someone @mentions us (as Messenger does). Message requests
        // never notify.
        let mentioned = fresh
            .iter()
            .any(|m| crate::mentions::mentions_me(&m.mentions, now.me, m.thread));
        let muted = thread.is_some_and(|t| t.is_muted(now.now_ms)) && !mentioned;
        if !now.enabled || now.looking || muted || thread.is_some_and(|t| t.request) {
            return None;
        }
        if !self.allow_burst(Instant::now()) {
            tracing::debug!("too many notifications at once: skipping one");
            return None;
        }
        Some(alert_for(thread, newest, fresh.len(), now.preview))
    }

    /// Remembers a message id; false when it was already known.
    fn remember(&mut self, id: &str) -> bool {
        if id.is_empty() || !self.seen.insert(id.to_string()) {
            return false;
        }
        self.seen_order.push_back(id.to_string());
        if self.seen_order.len() > REMEMBERED
            && let Some(old) = self.seen_order.pop_front()
        {
            self.seen.remove(&old);
        }
        true
    }

    fn allow_burst(&mut self, now: Instant) -> bool {
        while self
            .recent
            .front()
            .is_some_and(|t| now.duration_since(*t) >= BURST_WINDOW)
        {
            self.recent.pop_front();
        }
        if self.recent.len() >= BURST_MAX {
            return false;
        }
        self.recent.push_back(now);
        true
    }
}

fn alert_for(
    thread: Option<&ThreadSummary>,
    m: &ChatMessage,
    count: usize,
    preview: bool,
) -> Alert {
    if !preview {
        return Alert {
            thread: m.thread,
            title: super::APP_NAME.to_string(),
            body: if count > 1 {
                format!("{count} new messages")
            } else {
                "New message".to_string()
            },
        };
    }
    let sender = if m.sender_name.trim().is_empty() {
        "Someone"
    } else {
        m.sender_name.trim()
    };
    let content = content_of(m);
    // A description stands alone as "Sent a photo"; the person's own text is
    // shown as they wrote it.
    let alone = if m.text.trim().is_empty() {
        capitalized(content.clone())
    } else {
        content.clone()
    };
    let (mut title, body) = match thread {
        Some(t) if t.is_group && !t.name.trim().is_empty() => {
            (t.name.trim().to_string(), format!("{sender}: {content}"))
        }
        Some(t) if !t.name.trim().is_empty() => (t.name.trim().to_string(), alone),
        _ => (sender.to_string(), alone),
    };
    if count > 1 {
        title = format!("{title} ({count} new messages)");
    }
    Alert {
        thread: m.thread,
        title,
        body: truncate(&body, MAX_BODY_CHARS),
    }
}

/// The message's text, or what it sent when it has none ("sent a photo").
fn content_of(m: &ChatMessage) -> String {
    let text = m.text.trim();
    if !text.is_empty() {
        return text.to_string();
    }
    match m.attachments.first().map(|a| a.kind) {
        Some(AttachmentKind::Image) if m.attachments.len() > 1 => "sent photos",
        Some(AttachmentKind::Image) => "sent a photo",
        Some(AttachmentKind::Video) => "sent a video",
        Some(AttachmentKind::Audio) => "sent a voice message",
        Some(AttachmentKind::Sticker) => "sent a sticker",
        Some(AttachmentKind::File) => "sent a file",
        Some(AttachmentKind::Link) => "sent a link",
        Some(AttachmentKind::Other) | None => "sent a message",
    }
    .to_string()
}

/// "sent a photo" -> "Sent a photo", for a body that does not start with a name.
fn capitalized(s: String) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(first) if first.is_lowercase() => first.to_uppercase().chain(c).collect(),
        _ => s,
    }
}

fn truncate(s: &str, max_chars: usize) -> String {
    // One line is enough for a popup.
    let flat: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max_chars {
        return flat;
    }
    let mut out: String = flat.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

/// Shows a notification. Clicking it opens the chat (Linux, Windows, macOS).
/// Failures are logged and otherwise ignored.
pub fn show(alert: Alert, events: &Events) {
    platform::show(alert, events.clone());
}

/// Call once at startup, before the first notification.
pub fn init() {
    platform::init();
}

#[cfg(all(unix, not(target_os = "macos")))]
mod platform {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    use notify_rust::{Hint, Notification, Timeout};

    use super::*;

    pub fn init() {}

    /// The notification shown for each chat: a newer message replaces it
    /// rather than stacking up. Also whether a thread waits for its click.
    fn shown() -> &'static Mutex<HashMap<ThreadKey, (u32, bool)>> {
        static SHOWN: OnceLock<Mutex<HashMap<ThreadKey, (u32, bool)>>> = OnceLock::new();
        SHOWN.get_or_init(Default::default)
    }

    pub fn show(alert: Alert, events: Events) {
        // D-Bus calls block: keep them off the UI thread.
        let spawned = std::thread::Builder::new()
            .name("notification".into())
            .spawn(move || show_blocking(alert, events));
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "could not show a notification");
        }
    }

    fn show_blocking(alert: Alert, events: Events) {
        let thread = alert.thread;
        let previous = shown().lock().ok().and_then(|s| s.get(&thread).copied());
        let mut n = Notification::new();
        n.appname(crate::desktop::APP_NAME)
            .summary(&alert.title)
            // The body may be read as markup: show the text as it is.
            .body(&escape_markup(&alert.body))
            .icon("internet-group-chat")
            .hint(Hint::Category("im.received".into()))
            .hint(Hint::DesktopEntry("messenger-native".into()))
            .action("default", "Open")
            // notify-rust can't read an inline reply: this opens the chat,
            // ready to type.
            .action("reply", "Reply")
            .timeout(Timeout::Default);
        if let Some((id, _)) = previous {
            n.id(id);
        }
        let handle = match n.show() {
            Ok(h) => h,
            Err(e) => {
                tracing::warn!(error = %e, "could not show a notification");
                return;
            }
        };
        let id = handle.id();
        // One thread per shown notification waits for its click; a notification
        // that replaced an older one is already waited for.
        let waiting = previous.is_some_and(|(old, waiting)| old == id && waiting);
        if let Ok(mut s) = shown().lock() {
            s.insert(thread, (id, true));
        }
        if waiting {
            return;
        }
        handle.wait_for_action(|action| {
            if matches!(action, "default" | "Open" | "reply") {
                events.send(DesktopEvent::OpenThread(thread));
            }
        });
        if let Ok(mut s) = shown().lock()
            && s.get(&thread).is_some_and(|(shown_id, _)| *shown_id == id)
        {
            s.remove(&thread);
        }
    }

    fn escape_markup(s: &str) -> String {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    }
}

#[cfg(windows)]
mod platform {
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::Foundation::{IReference, TypedEventHandler};
    use windows::UI::Notifications::{
        ToastActivatedEventArgs, ToastNotification, ToastNotificationManager,
    };
    use windows::core::{HSTRING, IInspectable, Interface};

    use super::*;

    pub fn init() {}

    pub fn show(alert: Alert, events: Events) {
        if let Err(e) = show_toast(&alert, events) {
            tracing::warn!(error = %e, "could not show a notification");
        }
    }

    fn show_toast(alert: &Alert, events: Events) -> windows::core::Result<()> {
        let thread = alert.thread;
        let doc = XmlDocument::new()?;
        doc.LoadXml(&HSTRING::from(super::toast_xml(&alert.title, &alert.body)))?;
        let toast = ToastNotification::CreateToastNotification(&doc)?;
        toast.Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(
            move |_, args| {
                let event = args
                    .as_ref()
                    .and_then(|a| a.cast::<ToastActivatedEventArgs>().ok())
                    .and_then(|a| reply_text(&a))
                    .map_or(DesktopEvent::OpenThread(thread), |text| {
                        DesktopEvent::Reply { thread, text }
                    });
                events.send(event);
                Ok(())
            },
        ))?;
        let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(
            crate::desktop::badge::APP_USER_MODEL_ID,
        ))?;
        notifier.Show(&toast)
    }

    /// The text typed in the reply box, when "Send" was pressed.
    fn reply_text(args: &ToastActivatedEventArgs) -> Option<String> {
        if args.Arguments().ok()? != super::REPLY_ARGUMENT {
            return None;
        }
        let input = args
            .UserInput()
            .ok()?
            .Lookup(&HSTRING::from(super::REPLY_INPUT))
            .ok()?;
        let text = input.cast::<IReference<HSTRING>>().ok()?.Value().ok()?;
        let text = text.to_string_lossy();
        (!text.trim().is_empty()).then_some(text)
    }
}

/// The reply box's id and the "Send" button's argument in a Windows toast.
#[cfg(any(windows, test))]
const REPLY_INPUT: &str = "reply";
#[cfg(any(windows, test))]
const REPLY_ARGUMENT: &str = "reply";

/// A Windows toast: the title, the text, Messenger's sound, and a reply box
/// with a Send button. Clicking the toast itself opens the chat.
#[cfg(any(windows, test))]
fn toast_xml(title: &str, body: &str) -> String {
    format!(
        "<toast launch=\"open\" activationType=\"foreground\">\
         <visual><binding template=\"ToastGeneric\">\
         <text hint-maxLines=\"1\">{}</text><text>{}</text>\
         </binding></visual>\
         <audio src=\"ms-winsoundevent:Notification.IM\"/>\
         <actions>\
         <input id=\"{REPLY_INPUT}\" type=\"text\" placeHolderContent=\"Reply\"/>\
         <action content=\"Send\" arguments=\"{REPLY_ARGUMENT}\" \
         hint-inputId=\"{REPLY_INPUT}\" activationType=\"foreground\"/>\
         </actions></toast>",
        escape_xml(title),
        escape_xml(body)
    )
}

#[cfg(any(windows, test))]
fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // Not allowed in XML 1.0: a stray control character would make
            // the whole toast fail to load.
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(target_os = "macos")]
mod platform {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use mac_notification_sys::{MainButton, Notification, NotificationResponse};

    use super::*;

    /// Threads waiting for a click on a notification; past this, new ones are
    /// shown without waiting (clicking them still brings the app forward).
    /// Notifications left in Notification Center count too, so leave plenty of
    /// room (a waiting thread costs next to nothing).
    const MAX_WAITING: usize = 64;
    static WAITING: AtomicUsize = AtomicUsize::new(0);

    pub fn init() {
        // Inside "Messenger Native.app" the notifications are the app's own;
        // a bare binary has no bundle, and macOS then shows them as Finder's.
        let in_bundle = std::env::current_exe()
            .is_ok_and(|p| p.to_string_lossy().contains(".app/Contents/MacOS/"));
        let bundle = if in_bundle {
            crate::desktop::badge::BUNDLE_ID.to_string()
        } else {
            mac_notification_sys::get_bundle_identifier_or_default("Finder")
        };
        if let Err(e) = mac_notification_sys::set_application(&bundle) {
            tracing::debug!(error = %e, "notification sender");
        }
    }

    pub fn show(alert: Alert, events: Events) {
        let spawned = std::thread::Builder::new()
            .name("notification".into())
            .spawn(move || {
                let wait = WAITING.fetch_add(1, Ordering::SeqCst) < MAX_WAITING;
                let mut n = Notification::new();
                n.title(&alert.title)
                    .message(&alert.body)
                    .default_sound()
                    .wait_for_click(wait);
                // A reply box waits for its answer: only while within the limit.
                if wait {
                    n.main_button(MainButton::Response("Reply"));
                }
                let result = n.send();
                WAITING.fetch_sub(1, Ordering::SeqCst);
                match result {
                    Ok(NotificationResponse::Click) => {
                        events.send(DesktopEvent::OpenThread(alert.thread));
                    }
                    Ok(NotificationResponse::Reply(text)) if !text.trim().is_empty() => {
                        events.send(DesktopEvent::Reply {
                            thread: alert.thread,
                            text,
                        });
                    }
                    Ok(_) => {}
                    Err(e) => tracing::warn!(error = %e, "could not show a notification"),
                }
            });
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "could not show a notification");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::AttachmentSummary;

    const START: i64 = 1_700_000_000_000;

    fn thread(group: bool, muted_until_ms: i64) -> ThreadSummary {
        ThreadSummary {
            key: 7,
            name: if group { "Team".into() } else { "Lan".into() },
            snippet: String::new(),
            last_activity_ms: START,
            unread: true,
            is_group: group,
            encrypted: false,
            picture_url: None,
            muted_until_ms,
            request: false,
            read_watermark_ms: 0,
            blocked: false,
            real_name: None,
        }
    }

    fn msg(id: &str, ts: i64, text: &str) -> ChatMessage {
        ChatMessage {
            id: id.into(),
            thread: 7,
            sender_id: 2,
            sender_name: "Lan".into(),
            text: text.into(),
            timestamp_ms: ts,
            ..Default::default()
        }
    }

    fn now() -> Situation {
        Situation {
            enabled: true,
            preview: true,
            looking: false,
            now_ms: START + 60_000,
            me: 42,
        }
    }

    #[test]
    fn a_new_message_notifies_once() {
        let mut f = Filter::new(START);
        let t = thread(false, 0);
        let m = msg("m1", START + 1000, "hello");
        let a = f.check(Some(&t), std::slice::from_ref(&m), |_| false, now());
        assert_eq!(
            a,
            Some(Alert {
                thread: 7,
                title: "Lan".into(),
                body: "hello".into()
            })
        );
        // The same message again (an edit, a reload): nothing.
        assert_eq!(f.check(Some(&t), &[m], |_| false, now()), None);
    }

    #[test]
    fn history_own_unsent_and_known_messages_do_not_notify() {
        let mut f = Filter::new(START);
        let t = thread(false, 0);
        let old = msg("old", START - 3_600_000, "from yesterday");
        let mut mine = msg("mine", START + 1000, "me");
        mine.outgoing = true;
        let mut gone = msg("gone", START + 1000, "");
        gone.unsent = true;
        let known = msg("known", START + 1000, "already shown");
        let batch = [old, mine, gone, known];
        assert_eq!(f.check(Some(&t), &batch, |id| id == "known", now()), None);
    }

    #[test]
    fn off_muted_or_looking_does_not_notify_but_still_remembers() {
        let mut f = Filter::new(START);
        let off = Situation {
            enabled: false,
            ..now()
        };
        let looking = Situation {
            looking: true,
            ..now()
        };
        let t = thread(false, 0);
        assert_eq!(
            f.check(Some(&t), &[msg("a", START + 1, "x")], |_| false, off),
            None
        );
        assert_eq!(
            f.check(Some(&t), &[msg("b", START + 1, "x")], |_| false, looking),
            None
        );
        for muted in [-1, START + 3_600_000] {
            let t = thread(false, muted);
            let id = format!("m{muted}");
            assert_eq!(
                f.check(Some(&t), &[msg(&id, START + 1, "x")], |_| false, now()),
                None
            );
        }
        // An @mention of us gets through a mute; one of someone else does not.
        let t = thread(true, -1);
        let mention = |id: &str, who| ChatMessage {
            mentions: vec![crate::model::Mention {
                start: 0,
                len: 3,
                user_id: who,
            }],
            ..msg(id, START + 1, "@Me hi")
        };
        assert_eq!(
            f.check(Some(&t), &[mention("n1", 9)], |_| false, now()),
            None
        );
        assert!(
            f.check(Some(&t), &[mention("n2", 42)], |_| false, now())
                .is_some()
        );
        // Message requests never notify.
        let t = ThreadSummary {
            request: true,
            ..thread(false, 0)
        };
        assert_eq!(
            f.check(Some(&t), &[msg("r1", START + 1, "x")], |_| false, now()),
            None
        );
        // A mute that ran out notifies again.
        let t = thread(false, START);
        assert!(
            f.check(Some(&t), &[msg("c", START + 1, "x")], |_| false, now())
                .is_some()
        );
        // Turning notifications on later does not bring back "a".
        assert_eq!(
            f.check(Some(&t), &[msg("a", START + 1, "x")], |_| false, now()),
            None
        );
    }

    #[test]
    fn an_undecryptable_placeholder_waits_for_its_decrypted_version() {
        let mut f = Filter::new(START);
        let t = thread(false, 0);
        let placeholder = msg("e1", START + 1, crate::backend::UNDECRYPTABLE_TEXT);
        assert_eq!(f.check(Some(&t), &[placeholder], |_| false, now()), None);
        let decrypted = msg("e1", START + 1, "the real text");
        let a = f.check(Some(&t), &[decrypted], |_| false, now()).unwrap();
        assert_eq!(a.body, "the real text");
    }

    #[test]
    fn groups_name_the_sender_and_batches_count() {
        let mut f = Filter::new(START);
        let t = thread(true, 0);
        let batch = [msg("1", START + 1, "first"), msg("2", START + 2, "second")];
        let a = f.check(Some(&t), &batch, |_| false, now()).unwrap();
        assert_eq!(a.title, "Team (2 new messages)");
        assert_eq!(a.body, "Lan: second");
    }

    #[test]
    fn without_preview_nothing_personal_is_shown() {
        let mut f = Filter::new(START);
        let t = thread(true, 0);
        let s = Situation {
            preview: false,
            ..now()
        };
        let a = f
            .check(Some(&t), &[msg("1", START + 1, "secret")], |_| false, s)
            .unwrap();
        assert_eq!(a.title, crate::desktop::APP_NAME);
        assert_eq!(a.body, "New message");
    }

    #[test]
    fn attachments_and_long_text_are_described_on_one_line() {
        let mut m = msg("p", START + 1, "");
        m.attachments = vec![AttachmentSummary::new(AttachmentKind::Image, "Photo", None)];
        assert_eq!(content_of(&m), "sent a photo");
        let mut f = Filter::new(START);
        let one = f.check(
            Some(&thread(false, 0)),
            std::slice::from_ref(&m),
            |_| false,
            now(),
        );
        assert_eq!(one.unwrap().body, "Sent a photo");
        m.id = "p2".into();
        let group = f.check(Some(&thread(true, 0)), &[m], |_| false, now());
        assert_eq!(group.unwrap().body, "Lan: sent a photo");
        let long = "a\nb ".repeat(200);
        let t = truncate(&long, 10);
        assert_eq!(t.chars().count(), 10);
        assert!(t.starts_with("a b a b") && t.ends_with('…'));
    }

    #[test]
    fn a_flood_is_cut_short() {
        let mut f = Filter::new(START);
        let shown = (0..10)
            .filter(|i| {
                let t = ThreadSummary {
                    key: *i,
                    ..thread(false, 0)
                };
                let m = ChatMessage {
                    thread: *i,
                    ..msg(&format!("f{i}"), START + 1, "x")
                };
                f.check(Some(&t), &[m], |_| false, now()).is_some()
            })
            .count();
        assert_eq!(shown, BURST_MAX);
    }

    #[test]
    fn toast_xml_escapes_the_text_and_has_a_reply_box() {
        let xml = toast_xml("Lan & Đức", "<b>hi</b> \"you\" it's\u{1}");
        assert!(xml.contains("<text hint-maxLines=\"1\">Lan &amp; Đức</text>"));
        assert!(xml.contains("<text>&lt;b&gt;hi&lt;/b&gt; &quot;you&quot; it&apos;s</text>"));
        assert!(xml.contains("<input id=\"reply\" type=\"text\""));
        assert!(xml.contains("arguments=\"reply\" hint-inputId=\"reply\""));
        // Every tag opened is closed.
        assert_eq!(xml.matches("<text").count(), xml.matches("</text>").count());
    }
}
