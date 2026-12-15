//! Small text helpers: search folding, initials, URL detection, time formatting.

use chrono::{DateTime, Datelike as _, Local, TimeZone as _};

/// Lowercase and strip Vietnamese (and common Latin) diacritics, so "hang" finds "Hằng"
/// and "duc" finds "Đức".
pub fn fold(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(base_letter)
        .collect()
}

/// One character folded like [`fold`], keeping a one-to-one mapping with the original.
pub fn fold_char(c: char) -> char {
    base_letter(c.to_lowercase().next().unwrap_or(c))
}

/// Where `query` (already folded, see [`fold_char`]) occurs in `text`, as byte ranges
/// of `text`, ignoring case and diacritics. Matches do not overlap.
pub fn find_folded(text: &str, query: &[char]) -> Vec<std::ops::Range<usize>> {
    if query.is_empty() {
        return Vec::new();
    }
    let chars: Vec<(usize, char)> = text
        .char_indices()
        .map(|(i, c)| (i, fold_char(c)))
        .collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i + query.len() <= chars.len() {
        if chars[i..i + query.len()]
            .iter()
            .zip(query)
            .all(|((_, c), q)| c == q)
        {
            let start = chars[i].0;
            let end = chars
                .get(i + query.len())
                .map_or(text.len(), |(b, _)| *b);
            out.push(start..end);
            i += query.len();
        } else {
            i += 1;
        }
    }
    out
}

fn base_letter(c: char) -> char {
    const GROUPS: &[(char, &str)] = &[
        ('a', "àáạảãâầấậẩẫăằắặẳẵäå"),
        ('e', "èéẹẻẽêềếệểễë"),
        ('i', "ìíịỉĩïî"),
        ('o', "òóọỏõôồốộổỗơờớợởỡöø"),
        ('u', "ùúụủũưừứựửữüû"),
        ('y', "ỳýỵỷỹÿ"),
        ('d', "đ"),
        ('c', "ç"),
        ('n', "ñ"),
    ];
    if c.is_ascii() {
        return c;
    }
    GROUPS
        .iter()
        .find(|(_, set)| set.contains(c))
        .map_or(c, |(base, _)| *base)
}

/// Up to two letters for an avatar: first letters of the first and last words.
pub fn initials(name: &str) -> String {
    let words: Vec<&str> = name
        .split_whitespace()
        .filter(|w| w.chars().next().is_some_and(char::is_alphanumeric))
        .collect();
    let first = |w: &str| {
        w.chars()
            .next()
            .map(|c| c.to_uppercase().collect::<String>())
    };
    match words.as_slice() {
        [] => "?".into(),
        [only] => first(only).unwrap_or_default(),
        [a, .., b] => first(a).unwrap_or_default() + &first(b).unwrap_or_default(),
    }
}

/// `http(s)://` links in a message, trailing punctuation trimmed.
pub fn find_urls(text: &str) -> Vec<&str> {
    text.split_whitespace()
        .filter(|w| w.starts_with("https://") || w.starts_with("http://"))
        .map(|w| w.trim_end_matches(['.', ',', ')', '!', '?', ';', ':', '"', '\'']))
        .filter(|w| w.len() > "https://".len())
        .collect()
}

/// Short age for the chat list, Messenger style: "now", "5m", "3h", "2d", "1w", "1y".
pub fn relative_short(now_ms: i64, ts_ms: i64) -> String {
    let secs = (now_ms - ts_ms).max(0) / 1000;
    let mins = secs / 60;
    let hours = mins / 60;
    let days = hours / 24;
    if mins < 1 {
        "now".into()
    } else if hours < 1 {
        format!("{mins}m")
    } else if days < 1 {
        format!("{hours}h")
    } else if days < 7 {
        format!("{days}d")
    } else if days < 365 {
        format!("{}w", days / 7)
    } else {
        format!("{}y", days / 365)
    }
}

fn local(ts_ms: i64) -> Option<DateTime<Local>> {
    Local.timestamp_millis_opt(ts_ms).single()
}

/// Label for the time separators between messages: "14:05", "Yesterday 09:12",
/// "Mon 18:30", "12 Mar, 10:00", "12 Mar 2024, 10:00".
pub fn separator_label(now_ms: i64, ts_ms: i64) -> String {
    let (Some(now), Some(t)) = (local(now_ms), local(ts_ms)) else {
        return String::new();
    };
    let days_ago = now
        .date_naive()
        .signed_duration_since(t.date_naive())
        .num_days();
    let hm = t.format("%H:%M");
    if days_ago <= 0 {
        hm.to_string()
    } else if days_ago == 1 {
        format!("Yesterday {hm}")
    } else if days_ago < 7 {
        format!("{} {hm}", t.format("%a"))
    } else if t.year() == now.year() {
        format!("{}, {hm}", t.format("%-d %b"))
    } else {
        format!("{}, {hm}", t.format("%-d %b %Y"))
    }
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folding_strips_vietnamese_marks() {
        assert_eq!(fold("Nguyễn Thị Hằng"), "nguyen thi hang");
        let q: Vec<char> = "hang".chars().collect();
        let t = "Chị Hằng ơi, HANG xong chưa";
        let found = find_folded(t, &q);
        assert_eq!(found.len(), 2);
        assert_eq!(&t[found[0].clone()], "Hằng");
        assert_eq!(&t[found[1].clone()], "HANG");
        assert!(find_folded(t, &[]).is_empty());
        assert_eq!(find_folded("aaaa", &['a', 'a']), vec![0..2, 2..4]);
        assert_eq!(fold("Trần Văn Đức"), "tran van duc");
        assert_eq!(fold("Lớp 12A1"), "lop 12a1");
        assert!(fold("Gia đình 🏠").contains("dinh"));
    }

    #[test]
    fn initials_of_names() {
        assert_eq!(initials("Nguyễn Thị Hằng"), "NH");
        assert_eq!(initials("Mẹ"), "M");
        assert_eq!(initials("đức"), "Đ");
        assert_eq!(initials("Gia đình 🏠"), "GĐ");
        assert_eq!(initials("  "), "?");
    }

    #[test]
    fn urls() {
        assert_eq!(
            find_urls("see https://example.com/a, and http://x.org."),
            ["https://example.com/a", "http://x.org"]
        );
        assert!(find_urls("no links https:// here").is_empty());
    }

    #[test]
    fn relative() {
        let now = 1_000_000_000_000;
        assert_eq!(relative_short(now, now - 10_000), "now");
        assert_eq!(relative_short(now, now - 5 * 60_000), "5m");
        assert_eq!(relative_short(now, now - 3 * 3_600_000), "3h");
        assert_eq!(relative_short(now, now - 2 * 86_400_000), "2d");
        assert_eq!(relative_short(now, now - 15 * 86_400_000), "2w");
        assert_eq!(relative_short(now, now + 5_000), "now");
    }
}
