//! @mentions in message text.
//!
//! The app keeps a mention as a range of characters of the text and the id of the
//! person (or, for "@everyone", of the chat). Messenger counts in UTF-16 code units
//! (mautrix-meta `socket.MentionData`, `textfmt.NewUTF16String`); encrypted chats
//! write `@<id>@msgr` in the text and list those JIDs (`waCommon.MessageText.MentionedJID`,
//! as mautrix-meta's `convertPill` and `WhatsAppTextToMatrix` do).

use crate::model::Mention;
use crate::proto::socket::MentionData;

/// `socket.MentionTypePerson`.
pub const TYPE_PERSON: &str = "p";
/// `socket.MentionTypeThread`: everyone in the chat (the id is the chat's).
pub const TYPE_THREAD: &str = "t";
/// `types.MessengerServer`: the server part of a Messenger user's JID.
const MESSENGER_SERVER: &str = "msgr";

/// The character index at `units` UTF-16 code units into `text`, if that falls
/// on a character boundary within it.
fn char_at_utf16(text: &str, units: usize) -> Option<usize> {
    let mut seen = 0;
    for (i, c) in text.chars().enumerate() {
        if seen == units {
            return Some(i);
        }
        seen += c.len_utf16();
        if seen > units {
            return None;
        }
    }
    (seen == units).then(|| text.chars().count())
}

/// UTF-16 code units in the first `chars` characters of `text`.
fn utf16_len(text: &str, chars: usize) -> usize {
    text.chars().take(chars).map(char::len_utf16).sum()
}

/// The mentions a Lightspeed message row lists (comma-separated columns), in the
/// order they appear. `thread` is the chat (the id of an "@everyone" mention).
/// Anything that does not add up (lengths differ, a range outside the text) gives
/// no mentions rather than wrong ones.
pub fn parse(
    text: &str,
    ids: &str,
    offsets: &str,
    lengths: &str,
    types: &str,
    thread: i64,
) -> Vec<Mention> {
    if ids.is_empty() {
        return Vec::new();
    }
    fn split(s: &str) -> Vec<&str> {
        s.split(',').map(str::trim).collect()
    }
    let (ids, offsets, lengths, types) = (split(ids), split(offsets), split(lengths), split(types));
    if ids.len() != offsets.len() || ids.len() != lengths.len() || ids.len() != types.len() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(ids.len());
    for i in 0..ids.len() {
        let (Ok(id), Ok(offset), Ok(length)) = (
            ids[i].parse::<i64>(),
            offsets[i].parse::<usize>(),
            lengths[i].parse::<usize>(),
        ) else {
            return Vec::new();
        };
        let (Some(start), Some(end)) = (
            char_at_utf16(text, offset),
            char_at_utf16(text, offset + length),
        ) else {
            return Vec::new();
        };
        if end <= start {
            continue;
        }
        out.push(Mention {
            start,
            len: end - start,
            user_id: if types[i] == TYPE_THREAD { thread } else { id },
        });
    }
    out.sort_by_key(|m| m.start);
    out
}

/// The `mention_data` to send with `text` (`Mentions.ToData`), or `None` without
/// mentions. Mentions that do not fit the text are left out.
pub fn to_data(text: &str, mentions: &[Mention]) -> Option<MentionData> {
    let chars = text.chars().count();
    let mut ok: Vec<&Mention> = mentions
        .iter()
        .filter(|m| m.len > 0 && m.start + m.len <= chars)
        .collect();
    if ok.is_empty() {
        return None;
    }
    ok.sort_by_key(|m| m.start);
    let join =
        |f: &dyn Fn(&Mention) -> String| ok.iter().map(|m| f(m)).collect::<Vec<_>>().join(",");
    Some(MentionData {
        mention_ids: join(&|m| m.user_id.to_string()),
        mention_offsets: join(&|m| utf16_len(text, m.start).to_string()),
        mention_lengths: join(&|m| {
            (utf16_len(text, m.start + m.len) - utf16_len(text, m.start)).to_string()
        }),
        mention_types: join(&|_| TYPE_PERSON.to_string()),
    })
}

/// A Messenger user's JID in encrypted chats: `<id>@msgr`.
pub fn jid_of(user_id: i64) -> String {
    format!("{user_id}@{MESSENGER_SERVER}")
}

/// The user id of a `<id>@msgr` JID.
fn user_of_jid(jid: &str) -> Option<i64> {
    jid.strip_suffix(MESSENGER_SERVER)?
        .strip_suffix('@')?
        .parse()
        .ok()
}

/// Character range of `text[..byte]`.
fn chars_before(text: &str, byte: usize) -> usize {
    text[..byte].chars().count()
}

/// An encrypted message's text, with `@<id>@msgr` written for each mentioned JID:
/// the text with `@<id>` there instead (named later by [`name`]) and the mentions.
pub fn from_encrypted(text: &str, jids: &[String]) -> (String, Vec<Mention>) {
    let mut text = text.to_string();
    let mut out = Vec::new();
    for jid in jids {
        let Some(id) = user_of_jid(jid) else { continue };
        let needle = format!("@{jid}");
        let short = format!("@{id}");
        let mut from = 0;
        while let Some(pos) = text[from..].find(&needle).map(|p| p + from) {
            text.replace_range(pos..pos + needle.len(), &short);
            // Earlier mentions after this one move left.
            let start = chars_before(&text, pos);
            let removed = needle.chars().count() - short.chars().count();
            for m in &mut out {
                let m: &mut Mention = m;
                if m.start > start {
                    m.start -= removed;
                }
            }
            out.push(Mention {
                start,
                len: short.chars().count(),
                user_id: id,
            });
            from = pos + short.len();
        }
    }
    out.sort_by_key(|m| m.start);
    (text, out)
}

/// The text to send to an encrypted chat: each mention written `@<id>@msgr`, and
/// the JIDs to list.
pub fn to_encrypted(text: &str, mentions: &[Mention]) -> (String, Vec<String>) {
    let chars: Vec<char> = text.chars().collect();
    let mut sorted: Vec<&Mention> = mentions
        .iter()
        .filter(|m| m.len > 0 && m.start + m.len <= chars.len())
        .collect();
    sorted.sort_by_key(|m| m.start);
    let mut out = String::with_capacity(text.len());
    let mut jids = Vec::new();
    let mut at = 0;
    for m in sorted {
        if m.start < at {
            continue;
        }
        out.extend(&chars[at..m.start]);
        let jid = jid_of(m.user_id);
        out.push('@');
        out.push_str(&jid);
        if !jids.contains(&jid) {
            jids.push(jid);
        }
        at = m.start + m.len;
    }
    out.extend(&chars[at..]);
    (out, jids)
}

/// Write the names of people mentioned as `@<id>` (see [`from_encrypted`]):
/// `@<id>` becomes `@Name` where `name_of` knows them.
pub fn name(text: &mut String, mentions: &mut [Mention], name_of: impl Fn(i64) -> Option<String>) {
    mentions.sort_by_key(|m| m.start);
    for i in 0..mentions.len() {
        let m = mentions[i].clone();
        let Some(range) = byte_range(text, &m) else {
            continue;
        };
        if text[range.clone()] != format!("@{}", m.user_id) {
            continue;
        }
        let Some(name) = name_of(m.user_id).filter(|n| !n.trim().is_empty()) else {
            continue;
        };
        let new = format!("@{}", name.trim());
        let new_len = new.chars().count();
        text.replace_range(range, &new);
        for later in mentions.iter_mut().skip(i + 1) {
            later.start = later.start + new_len - m.len;
        }
        mentions[i].len = new_len;
    }
}

/// The mentions of `old` that `new` (an edit of it) still has: each one's
/// text ("@Lan") found again in `new`, in order. Messenger's edits carry no
/// mention data, so a mention whose name was edited away is dropped.
pub fn carry_over(old: &str, new: &str, mentions: &[Mention]) -> Vec<Mention> {
    let mut sorted: Vec<&Mention> = mentions.iter().collect();
    sorted.sort_by_key(|m| m.start);
    let mut out = Vec::new();
    let mut from = 0; // byte offset in `new`
    for m in sorted {
        let Some(range) = byte_range(old, m) else {
            continue;
        };
        let tag = &old[range];
        if tag.is_empty() {
            continue;
        }
        let Some(at) = new[from..].find(tag).map(|p| p + from) else {
            continue;
        };
        out.push(Mention {
            start: chars_before(new, at),
            len: m.len,
            user_id: m.user_id,
        });
        from = at + tag.len();
    }
    out
}

/// The byte range of a mention in `text`, if it fits.
pub fn byte_range(text: &str, m: &Mention) -> Option<std::ops::Range<usize>> {
    let mut idx = text.char_indices().map(|(b, _)| b).chain([text.len()]);
    let start = idx.nth(m.start)?;
    let end = if m.len == 0 {
        start
    } else {
        idx.nth(m.len - 1)?
    };
    Some(start..end)
}

/// Does the message mention `me` (by name, or everyone in the chat)?
pub fn mentions_me(mentions: &[Mention], me: i64, thread: i64) -> bool {
    mentions
        .iter()
        .any(|m| (me != 0 && m.user_id == me) || m.user_id == thread)
}

#[cfg(test)]
mod tests {
    #[test]
    fn edits_keep_the_mentions_still_in_the_text() {
        let m = |start, len, user_id| Mention {
            start,
            len,
            user_id,
        };
        let old = "@Lan see you at 5, @Bảo too";
        let mentions = [m(0, 4, 7), m(19, 4, 8)];
        // Both names stay, moved.
        assert_eq!(
            carry_over(old, "Hi @Lan, see you at 6, @Bảo too", &mentions),
            [m(3, 4, 7), m(23, 4, 8)]
        );
        // One edited away.
        assert_eq!(
            carry_over(old, "see you at 6, @Bảo", &mentions),
            [m(14, 4, 8)]
        );
        // None left: the bubble shows no stale bold range.
        assert!(carry_over(old, "Meeting moved to 6pm", &mentions).is_empty());
    }

    use super::*;

    fn m(start: usize, len: usize, user_id: i64) -> Mention {
        Mention {
            start,
            len,
            user_id,
        }
    }

    #[test]
    fn parses_utf16_ranges() {
        // "😀" is two UTF-16 units but one char.
        let text = "😀 hi @Lan and @Đức!";
        let got = parse(text, "10,20", "6,15", "4,4", "p,p", 99);
        assert_eq!(got, [m(5, 4, 10), m(14, 4, 20)]);
        let r = byte_range(text, &got[1]).unwrap();
        assert_eq!(&text[r], "@Đức");
        // Sorted by place; "@everyone" is the chat's id.
        let got = parse("@everyone @Lan", "5,10", "10,0", "4,9", "p,t", 99);
        assert_eq!(got, [m(0, 9, 99), m(10, 4, 5)]);
    }

    #[test]
    fn bad_mention_data_gives_none() {
        assert!(parse("hi", "", "", "", "", 1).is_empty());
        assert!(parse("hi @a", "1,2", "3", "2", "p", 1).is_empty());
        assert!(parse("hi @a", "x", "3", "2", "p", 1).is_empty());
        assert!(parse("hi @a", "1", "3", "9", "p", 1).is_empty());
        // Inside a surrogate pair.
        assert!(parse("😀", "1", "1", "1", "p", 1).is_empty());
    }

    #[test]
    fn builds_mention_data_like_mautrix() {
        let text = "😀 @Lan và @Đức ơi";
        let data = to_data(text, &[m(10, 4, 20), m(2, 4, 10)]).unwrap();
        assert_eq!(data.mention_ids, "10,20");
        assert_eq!(data.mention_offsets, "3,11");
        assert_eq!(data.mention_lengths, "4,4");
        assert_eq!(data.mention_types, "p,p");
        assert!(to_data(text, &[]).is_none());
        assert!(to_data("hi", &[m(1, 5, 1)]).is_none());
        // Round trip.
        let back = parse(
            text,
            &data.mention_ids,
            &data.mention_offsets,
            &data.mention_lengths,
            &data.mention_types,
            0,
        );
        assert_eq!(back, [m(2, 4, 10), m(10, 4, 20)]);
    }

    #[test]
    fn encrypted_form_round_trips() {
        let mentions = [m(3, 4, 10), m(12, 4, 20)];
        let text = "hi @Lan and @Đức";
        let (wire, jids) = to_encrypted(text, &mentions);
        assert_eq!(wire, "hi @10@msgr and @20@msgr");
        assert_eq!(jids, ["10@msgr", "20@msgr"]);
        let (mut back, mut found) = from_encrypted(&wire, &jids);
        assert_eq!(back, "hi @10 and @20");
        assert_eq!(found, [m(3, 3, 10), m(11, 3, 20)]);
        name(&mut back, &mut found, |id| match id {
            10 => Some("Lan".into()),
            20 => Some("Đức".into()),
            _ => None,
        });
        assert_eq!(back, text);
        assert_eq!(found, mentions);
        // Unknown people keep their placeholder; bad JIDs are skipped.
        let (mut t, mut f) = from_encrypted("@5@msgr hey", &["5@msgr".into(), "x@s".into()]);
        name(&mut t, &mut f, |_| None);
        assert_eq!((t.as_str(), f), ("@5 hey", vec![m(0, 2, 5)]));
    }

    #[test]
    fn mentions_of_me() {
        assert!(mentions_me(&[m(0, 2, 7)], 7, 1));
        assert!(mentions_me(&[m(0, 2, 1)], 7, 1));
        assert!(!mentions_me(&[m(0, 2, 8)], 7, 1));
        assert!(!mentions_me(&[m(0, 2, 0)], 0, 1));
    }
}
