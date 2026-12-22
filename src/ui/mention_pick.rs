//! Typing "@" in a group chat: the members to mention, and the mentions of a
//! message about to be sent.

use super::info::Member;
use super::text;
use crate::model::Mention;

/// Most people listed at once.
pub const MAX_SHOWN: usize = 6;
/// Longest "@query" looked at (a name can have spaces).
const MAX_QUERY_CHARS: usize = 30;

/// The "@query" being typed just before `cursor` (a char index): where the "@" is
/// and what follows it. The "@" must start the text or follow a space, as in
/// "hi @lan".
pub fn typing_query(text: &str, cursor: usize) -> Option<(usize, String)> {
    let chars: Vec<char> = text.chars().collect();
    let cursor = cursor.min(chars.len());
    let from = cursor.saturating_sub(MAX_QUERY_CHARS + 1);
    let at = (from..cursor).rev().find(|&i| chars[i] == '@')?;
    if at > 0 && !chars[at - 1].is_whitespace() {
        return None;
    }
    let query: String = chars[at + 1..cursor].iter().collect();
    if query.contains('\n') || query.starts_with(' ') || query.contains("  ") {
        return None;
    }
    Some((at, query))
}

/// `query` is, or goes on after, a name already picked ("@Lan Anh "): it is
/// complete, so the list must not open again and take the Enter that sends.
pub fn is_picked(query: &str, picks: &[(String, i64)]) -> bool {
    picks
        .iter()
        .any(|(name, _)| matches!(query.strip_prefix(name.as_str()), Some(r) if r.starts_with(' ')))
}

/// The members matching `query` (any word of their name starts with it, or the
/// whole name does), not us, at most [`MAX_SHOWN`].
pub fn candidates<'a>(members: &'a [Member], query: &str) -> Vec<&'a Member> {
    let q = text::fold(query.trim());
    members
        .iter()
        .filter(|m| m.id != 0)
        .filter(|m| {
            q.is_empty()
                || [Some(&m.name), m.nickname.as_ref()]
                    .into_iter()
                    .flatten()
                    .map(|n| text::fold(n))
                    .any(|n| n.starts_with(&q) || n.split(' ').any(|w| w.starts_with(&q)))
        })
        .take(MAX_SHOWN)
        .collect()
}

/// The mentions in `text` of the people picked while typing it: each "@Name"
/// still there (a mention edited away is dropped).
pub fn collect(text: &str, picks: &[(String, i64)]) -> Vec<Mention> {
    let mut out: Vec<Mention> = Vec::new();
    // Longest names first: "@Lan Anh" is Lan Anh, not Lan.
    let mut picks: Vec<&(String, i64)> = picks.iter().collect();
    picks.sort_by_key(|(name, _)| std::cmp::Reverse(name.chars().count()));
    for (name, id) in picks {
        let needle = format!("@{name}");
        let len = needle.chars().count();
        for (byte, _) in text.match_indices(&needle) {
            let start = text[..byte].chars().count();
            // Not part of a longer word ("@Lanh" is not "@Lan").
            let next = text[byte + needle.len()..].chars().next();
            if next.is_some_and(char::is_alphanumeric) {
                continue;
            }
            if out
                .iter()
                .any(|m| start < m.start + m.len && m.start < start + len)
            {
                continue;
            }
            out.push(Mention {
                start,
                len,
                user_id: *id,
            });
        }
    }
    out.sort_by_key(|m| m.start);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(name: &str, id: i64) -> Member {
        Member {
            name: name.into(),
            id,
            picture: None,
            admin: false,
            nickname: None,
        }
    }

    #[test]
    fn finds_the_query_being_typed() {
        assert_eq!(typing_query("@", 1), Some((0, String::new())));
        assert_eq!(typing_query("hi @la", 6), Some((3, "la".into())));
        assert_eq!(typing_query("hi @Lê Ho", 9), Some((3, "Lê Ho".into())));
        // Cursor before the end.
        assert_eq!(typing_query("hi @la there", 6), Some((3, "la".into())));
        // An email address, a line break, or no "@".
        assert_eq!(typing_query("me@x", 4), None);
        assert_eq!(typing_query("@a\nb", 4), None);
        assert_eq!(typing_query("hello", 5), None);
        assert_eq!(typing_query("@ x", 3), None);
    }

    #[test]
    fn candidates_match_any_word() {
        let members = [
            member("You", 0),
            member("Nguyễn Văn An", 1),
            member("Anna Smith", 2),
            member("Bob", 3),
        ];
        let names =
            |q: &str| -> Vec<i64> { candidates(&members, q).iter().map(|m| m.id).collect() };
        assert_eq!(names(""), [1, 2, 3]);
        assert_eq!(names("an"), [1, 2]);
        assert_eq!(names("van"), [1]);
        assert_eq!(names("smi"), [2]);
        assert_eq!(names("zz"), Vec::<i64>::new());

        // By nickname too.
        let bob = Member {
            nickname: Some("Sếp".into()),
            ..member("Bob", 3)
        };
        assert_eq!(candidates(&[bob], "sep").len(), 1);
    }

    #[test]
    fn collects_mentions_still_in_the_text() {
        let picks = [("Lan".to_string(), 1), ("Đức Anh".to_string(), 2)];
        let got = collect("@Lan và @Đức Anh ơi, @Lanh", &picks);
        assert_eq!(
            got,
            [
                Mention {
                    start: 0,
                    len: 4,
                    user_id: 1
                },
                Mention {
                    start: 8,
                    len: 8,
                    user_id: 2
                }
            ]
        );
        assert!(collect("@La", &picks).is_empty());
    }

    #[test]
    fn a_picked_name_is_complete() {
        let picks = [("Lan Anh".to_string(), 2)];
        assert!(is_picked("Lan Anh ", &picks) && is_picked("Lan Anh ơi", &picks));
        // Deleted back into the name, or another one: the list helps again.
        for query in ["", "Lan ", "Lan Anh", "Lan Anhh "] {
            assert!(!is_picked(query, &picks), "{query}");
        }
        assert!(!is_picked("Lan Anh ", &[]));
    }

    #[test]
    fn a_name_that_starts_another_does_not_take_its_mention() {
        let picks = [("Lan".to_string(), 1), ("Lan Anh".to_string(), 2)];
        let who = |text: &str| -> Vec<(usize, i64)> {
            collect(text, &picks)
                .iter()
                .map(|m| (m.start, m.user_id))
                .collect()
        };
        assert_eq!(who("@Lan Anh ơi"), [(0, 2)]);
        assert_eq!(who("@Lan và @Lan Anh"), [(0, 1), (8, 2)]);
    }
}
