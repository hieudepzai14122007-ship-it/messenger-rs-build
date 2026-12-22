//! Which chats the list shows, and in what order: the filter tabs (All, Unread,
//! Groups, Requests), the name search, and pinned chats first.

use crate::desktop::prefs::ChatFilter;
use crate::model::{ThreadKey, ThreadSummary};

/// Most chats that can be pinned (as in Messenger).
pub const MAX_PINS: usize = 10;

/// What the list is asked to show.
pub struct Want<'a> {
    pub filter: ChatFilter,
    /// The name search, folded (empty: none).
    pub query: &'a str,
    pub pinned: &'a [ThreadKey],
    /// A chat kept in view whatever the filter (the open one, so it does not
    /// vanish from "Unread" the moment it is read).
    pub keep: Option<ThreadKey>,
}

/// Does the chat belong under `filter`? Message requests only show under Requests.
pub fn matches(t: &ThreadSummary, filter: ChatFilter) -> bool {
    match filter {
        ChatFilter::Requests => t.request,
        _ if t.request => false,
        ChatFilter::All => true,
        ChatFilter::Unread => t.unread,
        ChatFilter::Groups => t.is_group,
    }
}

/// Whether the name shown or the person's own name contains `query` (folded).
pub fn name_matches(t: &ThreadSummary, query: &str) -> bool {
    [Some(&t.name), t.real_name.as_ref()]
        .into_iter()
        .flatten()
        .any(|n| super::text::fold(n).contains(query))
}

/// The chats to list: `sorted` (newest first) filtered, with the pinned ones on top
/// in pin order (not among requests).
pub fn visible<'a>(
    sorted: &[ThreadKey],
    thread: impl Fn(ThreadKey) -> Option<&'a ThreadSummary>,
    want: &Want,
) -> Vec<ThreadKey> {
    let shown = |k: ThreadKey| {
        thread(k).is_some_and(|t| {
            (matches(t, want.filter) || (want.keep == Some(k) && !t.request))
                && (want.query.is_empty() || name_matches(t, want.query))
        })
    };
    let pins: &[ThreadKey] = if want.filter == ChatFilter::Requests {
        &[]
    } else {
        want.pinned
    };
    let mut out: Vec<ThreadKey> = pins.iter().copied().filter(|&k| shown(k)).collect();
    out.extend(
        sorted
            .iter()
            .copied()
            .filter(|k| !pins.contains(k) && shown(*k)),
    );
    out
}

/// Pin `key` (on top of the others) or unpin it. False when the pin limit is reached.
pub fn toggle_pin(pinned: &mut Vec<ThreadKey>, key: ThreadKey) -> bool {
    if let Some(i) = pinned.iter().position(|&k| k == key) {
        pinned.remove(i);
        true
    } else if pinned.len() >= MAX_PINS {
        false
    } else {
        pinned.insert(0, key);
        true
    }
}

/// Unpins `key` (its chat left the list). True if it was pinned.
pub fn unpin(pinned: &mut Vec<ThreadKey>, key: ThreadKey) -> bool {
    let before = pinned.len();
    pinned.retain(|&k| k != key);
    pinned.len() != before
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(key: i64, name: &str, unread: bool, group: bool, request: bool) -> ThreadSummary {
        ThreadSummary {
            key,
            name: name.into(),
            snippet: String::new(),
            last_activity_ms: 0,
            unread,
            is_group: group,
            encrypted: false,
            picture_url: None,
            muted_until_ms: 0,
            request,
            read_watermark_ms: 0,
            blocked: false,
            real_name: None,
        }
    }

    fn list(threads: &[ThreadSummary], want: &Want) -> Vec<i64> {
        let sorted: Vec<i64> = threads.iter().map(|t| t.key).collect();
        visible(&sorted, |k| threads.iter().find(|t| t.key == k), want)
    }

    fn want(filter: ChatFilter) -> Want<'static> {
        Want {
            filter,
            query: "",
            pinned: &[],
            keep: None,
        }
    }

    #[test]
    fn filters() {
        let threads = [
            t(1, "Ann", true, false, false),
            t(2, "Team", false, true, false),
            t(3, "Stranger", true, false, true),
            t(4, "Bob", false, false, false),
        ];
        assert_eq!(list(&threads, &want(ChatFilter::All)), [1, 2, 4]);
        assert_eq!(list(&threads, &want(ChatFilter::Unread)), [1]);
        assert_eq!(list(&threads, &want(ChatFilter::Groups)), [2]);
        assert_eq!(list(&threads, &want(ChatFilter::Requests)), [3]);
        // The open chat stays under Unread once read, but a request never leaks.
        let keep = |k| Want {
            keep: Some(k),
            ..want(ChatFilter::Unread)
        };
        assert_eq!(list(&threads, &keep(4)), [1, 4]);
        assert_eq!(list(&threads, &keep(3)), [1]);
        let q = Want {
            query: "an",
            ..want(ChatFilter::All)
        };
        assert_eq!(list(&threads, &q), [1]);
    }

    #[test]
    fn pinned_come_first_in_pin_order() {
        let threads = [
            t(1, "A", false, false, false),
            t(2, "B", false, true, false),
            t(3, "C", false, false, false),
            t(4, "D", false, false, true),
        ];
        let pinned = [3, 2, 99, 4];
        let w = Want {
            pinned: &pinned,
            ..want(ChatFilter::All)
        };
        assert_eq!(list(&threads, &w), [3, 2, 1]);
        let w = Want {
            pinned: &pinned,
            ..want(ChatFilter::Groups)
        };
        assert_eq!(list(&threads, &w), [2]);
        let w = Want {
            pinned: &pinned,
            ..want(ChatFilter::Requests)
        };
        assert_eq!(list(&threads, &w), [4]);
    }

    #[test]
    fn pin_limit_and_unpin() {
        let mut pinned = Vec::new();
        for k in 0..MAX_PINS as i64 {
            assert!(toggle_pin(&mut pinned, k));
        }
        assert_eq!(pinned[0], MAX_PINS as i64 - 1);
        assert!(!toggle_pin(&mut pinned, 100));
        assert!(toggle_pin(&mut pinned, 3));
        assert!(!pinned.contains(&3));
        assert!(toggle_pin(&mut pinned, 100));
        assert_eq!(pinned[0], 100);
        // A chat that leaves the list frees its place.
        assert!(unpin(&mut pinned, 100));
        assert!(!unpin(&mut pinned, 100));
        assert!(toggle_pin(&mut pinned, 101));
    }
}
