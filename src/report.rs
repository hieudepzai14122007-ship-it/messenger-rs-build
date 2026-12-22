//! The text of "Report a problem": what the app is, how it is doing, and the
//! warnings and errors in its log. The user sends it to someone else, so it is
//! made by keeping what is known to be harmless, not by looking for secrets:
//! only some lines, only some fields, and every word that could be a name, a
//! link, an id, a token or a path is left out.

use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// What stands for something left out.
const HIDDEN: &str = "<…>";
/// How much of the end of the log is read.
const LOG_TAIL: u64 = 1024 * 1024;
/// The newest entries kept.
const MAX_ENTRIES: usize = 150;
const MAX_LINE: usize = 400;

/// Log lines below a warning that help to read the others: where they come from
/// and how they start.
const CONTEXT: [(&str, &str); 3] = [
    ("messenger_native", "starting"),
    ("messenger_native::ui", "connection state"),
    ("messenger_native::ui", "encrypted chats"),
];

/// Fields whose value may be shown (scrubbed like the rest). The value of any
/// other field is left out: chats, people, files, devices…
const FIELDS: [&str; 17] = [
    "attempt",
    "at",
    "backoff",
    "build",
    "code",
    "duration",
    "error",
    "error_code",
    "graphql_method",
    "kind",
    "line",
    "method",
    "mode",
    "reason",
    "state",
    "status",
    "version",
];

/// Leaves out of text whatever may be private. Knows the names of the people
/// and chats of the account.
pub struct Scrubber {
    names: HashSet<String>,
}

impl Scrubber {
    pub fn new<'a>(names: impl IntoIterator<Item = &'a str>) -> Self {
        let names = names
            .into_iter()
            .flat_map(str::split_whitespace)
            .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
            .filter(|w| w.chars().count() > 1)
            .map(str::to_lowercase)
            .collect();
        Self { names }
    }

    pub fn scrub(&self, text: &str) -> String {
        let text = hide_paths(&hide_quoted(text));
        let mut out: Vec<String> = Vec::new();
        let mut before = "";
        for word in text.split_whitespace() {
            let shown = if word.split(HIDDEN).all(|w| self.is_harmless(w, before)) {
                word.to_string()
            } else {
                HIDDEN.to_string()
            };
            before = word;
            // One mark for several words in a row.
            if shown != HIDDEN || out.last().is_none_or(|w| w != HIDDEN) {
                out.push(shown);
            }
        }
        out.join(" ")
    }

    fn is_harmless(&self, word: &str, before: &str) -> bool {
        let core = word.trim_matches(|c: char| !c.is_alphanumeric());
        // "(os error 10054)" says what went wrong.
        if before.ends_with("error") && core.len() <= 6 && core.parse::<u32>().is_ok() {
            return true;
        }
        let digits = longest_run(core, |c| c.is_ascii_digit());
        let letters = core.chars().any(|c| c.is_ascii_alphabetic());
        let link = word.contains("://") || core.starts_with("www.");
        let address = core.parse::<std::net::SocketAddr>().is_ok()
            || word
                .trim_matches(['(', ')', '[', ']', ',', ';', '.'])
                .parse::<std::net::IpAddr>()
                .is_ok();
        let token = core.len() >= 32
            || (core.len() >= 16 && letters && core.chars().any(|c| c.is_ascii_digit()));
        !(link
            || address
            || token
            || digits >= 5
            || word.contains(['@', '=', '%', '\\'])
            || word.chars().any(|c| c.is_alphabetic() && !c.is_ascii())
            || core
                .split(|c: char| !c.is_alphanumeric())
                .any(|w| self.names.contains(&w.to_lowercase())))
    }

    /// One log line, if it belongs in the report: its time, and the rest.
    fn line(&self, line: &str) -> Option<(String, String)> {
        let (time, rest) = line.split_once(' ')?;
        // "2026-01-02T03:04:05.678901Z"
        let (date, clock) = time.strip_suffix('Z')?.split_once('T')?;
        let clock = clock.get(..8)?;
        let harmless = |s: &str| s.chars().all(|c| c.is_ascii_digit() || "-:".contains(c));
        if !harmless(date) || !harmless(clock) {
            return None;
        }
        let (level, rest) = rest.trim_start().split_once(' ')?;
        let (target, rest) = rest.split_once(": ")?;
        if !target
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ':')
        {
            return None;
        }
        let wanted = match level {
            "WARN" | "ERROR" => true,
            "INFO" | "DEBUG" => CONTEXT
                .iter()
                .any(|(from, start)| target == *from && rest.starts_with(start)),
            _ => false,
        };
        if !wanted {
            return None;
        }
        let (message, fields) = split_fields(rest);
        let mut out = format!(
            "{level} {}: {}",
            target.trim_start_matches("messenger_native::"),
            self.scrub(message)
        );
        for (key, value) in fields {
            let value = if FIELDS.contains(&key) {
                self.scrub(&unquote(value))
            } else {
                HIDDEN.to_string()
            };
            out.push_str(&format!(" {key}={value}"));
        }
        if out.chars().count() > MAX_LINE {
            out = out.chars().take(MAX_LINE).collect::<String>() + "…";
        }
        Some((format!("{date} {clock}"), out))
    }

    /// The part of a log worth sending, oldest first.
    pub fn log(&self, log: &str) -> String {
        let mut entries: Vec<(String, String, usize)> = Vec::new();
        for (time, text) in log.lines().filter_map(|l| self.line(l)) {
            match entries.last_mut() {
                Some((_, last, times)) if *last == text => *times += 1,
                _ => entries.push((time, text, 1)),
            }
        }
        let skip = entries.len().saturating_sub(MAX_ENTRIES);
        let mut out = String::new();
        for (time, text, times) in entries.drain(skip..) {
            out.push_str(&format!("{time} {text}"));
            if times > 1 {
                out.push_str(&format!(" ({times} times)"));
            }
            out.push('\n');
        }
        out
    }
}

/// The length in chars of the longest run of `wanted` characters.
fn longest_run(s: &str, wanted: impl Fn(char) -> bool) -> usize {
    s.split(|c| !wanted(c)).map(str::len).max().unwrap_or(0)
}

/// Leaves out what is quoted: names, file names, pieces of what was received.
/// An apostrophe ("couldn't") is not a quote. An open quote runs to the end.
fn hide_quoted(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    let mut before = ' ';
    while let Some(c) = rest.chars().next() {
        rest = &rest[c.len_utf8()..];
        let close = match c {
            '"' => Some('"'),
            '`' => Some('`'),
            '“' => Some('”'),
            '‘' => Some('’'),
            '«' => Some('»'),
            '\'' if !before.is_alphanumeric() => Some('\''),
            _ => None,
        };
        before = c;
        let Some(close) = close else {
            out.push(c);
            continue;
        };
        out.push_str(HIDDEN);
        before = close;
        // Its end is one a word does not go on after ('Sarah's' ends last), and
        // that is not escaped.
        let end = rest.char_indices().find(|&(i, e)| {
            let after = rest[i + e.len_utf8()..].chars().next();
            e == close && !rest[..i].ends_with('\\') && !after.is_some_and(char::is_alphanumeric)
        });
        rest = end.map_or("", |(i, e)| &rest[i + e.len_utf8()..]);
    }
    out
}

/// Leaves out paths of files, which name the user. A path can have spaces, so
/// it goes on to the next ": " (what went wrong with it) or the end.
fn hide_paths(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    let mut start = true;
    while let Some(c) = rest.chars().next() {
        if start && is_path(rest) {
            out.push_str(HIDDEN);
            rest = rest.find(": ").map_or("", |i| &rest[i..]);
            start = false;
            continue;
        }
        start = !c.is_alphanumeric() && !matches!(c, '/' | '\\' | ':' | '.' | '_' | '-' | '>');
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

fn is_path(s: &str) -> bool {
    let b = s.as_bytes();
    let drive = b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':';
    s.starts_with("~/")
        || s.starts_with("~\\")
        || s.starts_with("\\\\")
        || s.starts_with("file:")
        || (b[0] == b'/' && b.len() > 1 && !b[1].is_ascii_whitespace())
        || (drive && matches!(b[2], b'\\' | b'/'))
}

/// A log line's message and its `key=value` fields, as `tracing` writes them.
fn split_fields(line: &str) -> (&str, Vec<(&str, &str)>) {
    // Where each field starts, and where its value does.
    let mut starts: Vec<(usize, usize)> = Vec::new();
    let mut quoted = false;
    let mut escaped = false;
    let mut word = 0;
    for (i, c) in line.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            _ if quoted => {}
            ' ' => word = i + 1,
            '=' if is_key(&line[word..i]) && starts.last().is_none_or(|s| s.0 != word) => {
                starts.push((word, i + 1));
            }
            _ => {}
        }
    }
    let message = &line[..starts.first().map_or(line.len(), |s| s.0)];
    let fields = starts
        .iter()
        .enumerate()
        .map(|(n, &(key, value))| {
            let end = starts.get(n + 1).map_or(line.len(), |s| s.0);
            (&line[key..value - 1], line[value..end].trim())
        })
        .collect();
    (message.trim(), fields)
}

fn is_key(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_lowercase())
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// The text of a value logged in quotes.
fn unquote(value: &str) -> String {
    let Some(inner) = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')) else {
        return value.to_string();
    };
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match (c, c == '\\') {
            (_, true) => match chars.next() {
                Some('n' | 'r' | 't') => out.push(' '),
                Some(e) => out.push(e),
                None => {}
            },
            (c, _) => out.push(c),
        }
    }
    out
}

/// The end of the log, with the end of the one before it when this one has
/// just begun.
pub fn read_log(path: &Path) -> String {
    let now = tail(path, LOG_TAIL);
    if now.len() as u64 >= LOG_TAIL / 4 {
        return now;
    }
    tail(&path.with_extension("log.old"), LOG_TAIL / 2) + &now
}

fn tail(path: &Path, max: u64) -> String {
    let read = || -> std::io::Result<String> {
        let mut file = std::fs::File::open(path)?;
        let len = file.metadata()?.len();
        file.seek(SeekFrom::Start(len.saturating_sub(max)))?;
        let mut bytes = Vec::new();
        file.take(max).read_to_end(&mut bytes)?;
        let mut text = String::from_utf8_lossy(&bytes).into_owned();
        if len > max {
            // The first line is cut.
            text.drain(..text.find('\n').map_or(text.len(), |i| i + 1));
        }
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        Ok(text)
    };
    read().unwrap_or_default()
}

/// The system this runs on: "Ubuntu 24.04 LTS, linux x86_64".
pub fn system() -> String {
    let name = std::fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|s| {
            let line = s.lines().find_map(|l| l.strip_prefix("PRETTY_NAME="))?;
            Some(format!("{}, ", line.trim_matches('"')))
        })
        .unwrap_or_default();
    format!("{name}{} {}", std::env::consts::OS, std::env::consts::ARCH)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scrubber() -> Scrubber {
        Scrubber::new(["Sarah Johnson", "Trần Văn Đức", "Team Rust"])
    }

    #[test]
    fn what_went_wrong_stays() {
        let s = scrubber();
        for text in [
            "could not decode the audio",
            "HTTP status 503 Service Unavailable",
            "connection reset by peer (os error 10054)",
            "the server didn't answer within 30s, trying again",
            "server error 429: rate-limited",
        ] {
            assert_eq!(s.scrub(text), text);
        }
    }

    #[test]
    fn whatever_may_be_private_goes() {
        let s = scrubber();
        for (text, shown) in [
            (
                "reading /home/hieu/My Photos/a b.jpg: not found",
                "reading <…>: not found",
            ),
            (
                r"writing C:\Users\Hieu Le\x.log: denied",
                "writing <…>: denied",
            ),
            (
                "no answer from https://x.fbcdn.net/v?oh=1",
                "no answer from <…>",
            ),
            (
                "unknown field `text`, expected `id`",
                "unknown field <…>, expected <…>",
            ),
            (
                "invalid type: string \"see you at 8\"",
                "invalid type: string <…>",
            ),
            ("'don't tell' is not json", "<…> is not json"),
            ("chat 100004411223344 is gone", "chat <…> is gone"),
            ("sent by 1234@msgr", "sent by <…>"),
            ("mail me@example.com", "mail <…>"),
            ("token EAABsbCS1iHgBAKqTz9 expired", "token <…> expired"),
            ("header c_user=12; refused", "header <…> refused"),
            ("no route to 192.168.1.20", "no route to <…>"),
            ("no route to 192.168.1.20:443", "no route to <…>"),
            ("Sarah Johnson left", "<…> left"),
            ("could not add sarah: no", "could not add <…> no"),
            ("Mẹ gọi con", "<…> con"),
            ("an open \"quote runs on", "an open <…>"),
            ("Sarah\"x\" left", "<…> left"),
        ] {
            assert_eq!(s.scrub(text), shown, "{text}");
        }
    }

    #[test]
    fn only_harmless_lines_and_fields_of_the_log_stay() {
        let log = r#"
2026-12-22T07:21:10.896758Z  INFO messenger_native: logging to /home/hieu/.local/share/x.log
2026-12-22T07:21:10.896893Z  INFO messenger_native: starting version="0.1.0" build=105 mode=Real
2026-12-22T07:21:11.053181Z DEBUG messenger_native::ui: connection state state=Connected
2026-12-22T07:21:12.414975Z  INFO messenger_native::ui: notice=Saved to /home/hieu/Sarah.html
2026-12-22T07:21:13.047378Z DEBUG messenger_native::backend: command text="hi mum"
2026-12-22T07:21:14.000000Z  WARN messenger_native::backend: send failed thread=100001 error="Could not send \"hi mum\" (HTTP 500)" name=Sarah J
2026-12-22T07:21:15.000000Z  WARN messenger_native::backend: send failed thread=100002 error="Could not send \"hello\" (HTTP 500)" name=Bob
hi mum, a line of its own
2026-12-22T07:21:16.000000Z ERROR hi mum
2026-12-22T07:21:17.000000Z TRACE messenger_native::proto: payload secret
"#;
        assert_eq!(
            scrubber().log(log),
            "2026-12-22 07:21:10 INFO messenger_native: starting version=0.1.0 build=105 mode=Real\n\
             2026-12-22 07:21:11 DEBUG ui: connection state state=Connected\n\
             2026-12-22 07:21:14 WARN backend: send failed thread=<…> \
             error=Could not send <…> (HTTP 500) name=<…> (2 times)\n"
        );
    }

    #[test]
    fn the_newest_entries_are_kept() {
        let log: String = (0..MAX_ENTRIES + 5)
            .map(|i| {
                format!("2026-12-22T07:21:10.8Z  WARN messenger_native::ui: failed attempt={i}\n")
            })
            .collect();
        let out = scrubber().log(&log);
        assert_eq!(out.lines().count(), MAX_ENTRIES);
        assert!(out.lines().next().unwrap().ends_with("attempt=5"));
    }

    #[test]
    fn a_young_log_goes_on_from_the_old_one() {
        let dir = std::env::temp_dir().join(format!("mn-report-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("m.log");
        assert_eq!(read_log(&path), "");
        std::fs::write(&path, "new\n").unwrap();
        std::fs::write(dir.join("m.log.old"), "old").unwrap();
        assert_eq!(read_log(&path), "old\nnew\n");
        assert_eq!(tail(&path, 2), "", "a cut line is left out");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
