// Ported from whatsmeow's binary/xml.go (Go), Copyright (c) 2021 Tulir Asokan.
// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0.
// If a copy of the MPL was not distributed with this file, You can obtain one at
// http://mozilla.org/MPL/2.0/.

//! XML view of a node for logs, ported from whatsmeow's `binary/xml.go` (MPL-2.0).
//!
//! Single line (whatsmeow's default, `IndentXML = false`), attributes sorted, nothing
//! escaped. Binary content is shown as text when printable, else as hex, else as a length.
//! Credentials whatsmeow hides stay hidden.

use std::fmt::Write as _;

use super::node::{Content, Node};

/// Longer binary content shows only its length.
pub const MAX_BYTES_TO_PRINT_AS_HEX: usize = 128;

const REDACTED: &str = "[redacted]";

/// Attributes not printed, by element tag.
fn redacted_attr(tag: &str, key: &str) -> bool {
    matches!((tag, key), ("media_conn", "auth" | "ip_token"))
}

/// Child elements whose content is not printed, by parent tag.
fn redacted_child(tag: &str, child: &str) -> bool {
    matches!(
        (tag, child),
        ("relay", "token" | "auth_token" | "key" | "hbh_key")
    )
}

impl Node {
    /// One-line XML for debug logs (whatsmeow `Node.String`). Not real XML: values aren't
    /// escaped.
    pub fn to_xml(&self) -> String {
        let mut out = String::new();
        self.write_xml(&mut out, false);
        out
    }

    fn write_xml(&self, out: &mut String, redact_content: bool) {
        let _ = write!(out, "<{}", self.tag);
        self.write_attributes(out);
        let start = out.len();
        out.push('>');
        let has_content = if redact_content {
            out.push_str(REDACTED);
            true
        } else {
            self.write_content(out)
        };
        if has_content {
            let _ = write!(out, "</{}>", self.tag);
        } else {
            out.truncate(start);
            out.push_str("/>");
        }
    }

    fn write_attributes(&self, out: &mut String) {
        // whatsmeow sorts the formatted `key="value"` strings, not the keys.
        let mut attrs: Vec<String> = self
            .attrs
            .iter()
            .map(|(key, value)| {
                if redacted_attr(&self.tag, key) {
                    format!("{key}=\"{REDACTED}\"")
                } else {
                    format!("{key}=\"{value}\"")
                }
            })
            .collect();
        attrs.sort();
        for attr in attrs {
            out.push(' ');
            out.push_str(&attr);
        }
    }

    /// Whether there was anything to show: an element with no children or no content is
    /// self-closing, but empty bytes still print an (empty) hex string, like whatsmeow.
    fn write_content(&self, out: &mut String) -> bool {
        match &self.content {
            Content::None => false,
            Content::Nodes(nodes) => {
                for child in nodes {
                    child.write_xml(out, redacted_child(&self.tag, &child.tag));
                }
                !nodes.is_empty()
            }
            Content::Bytes(bytes) => {
                match printable(bytes) {
                    Some(text) => out.push_str(text),
                    None if bytes.len() > MAX_BYTES_TO_PRINT_AS_HEX => {
                        let _ = write!(out, "<!-- {} bytes -->", bytes.len());
                    }
                    None => {
                        for b in bytes {
                            let _ = write!(out, "{b:02x}");
                        }
                    }
                }
                true
            }
        }
    }
}

/// Non-empty UTF-8 where every character is printable (Go `unicode.IsPrint`: graphic
/// characters and the ASCII space). Without Unicode category tables this treats controls,
/// whitespace other than the space, the common format characters and private use as not
/// printable, which covers what shows up in stanzas.
fn printable(bytes: &[u8]) -> Option<&str> {
    let text = std::str::from_utf8(bytes).ok()?;
    let is_print = |c: char| {
        c == ' '
            || !(c.is_control()
                || c.is_whitespace()
                || is_format(c)
                || matches!(c, '\u{e000}'..='\u{f8ff}' | '\u{f0000}'..='\u{10ffff}'))
    };
    (!text.is_empty() && text.chars().all(is_print)).then_some(text)
}

/// Unicode category Cf (format characters).
fn is_format(c: char) -> bool {
    matches!(
        c,
        '\u{ad}'
            | '\u{600}'..='\u{605}'
            | '\u{61c}'
            | '\u{6dd}'
            | '\u{70f}'
            | '\u{890}'..='\u{891}'
            | '\u{8e2}'
            | '\u{180e}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206f}'
            | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{110bd}'
            | '\u{110cd}'
            | '\u{13430}'..='\u{1343f}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0001}'
            | '\u{e0020}'..='\u{e007f}'
    )
}
