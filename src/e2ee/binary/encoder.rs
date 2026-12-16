// Ported from whatsmeow's binary/encoder.go (Go), Copyright (c) 2021 Tulir Asokan.
// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0.
// If a copy of the MPL was not distributed with this file, You can obtain one at
// http://mozilla.org/MPL/2.0/.

//! Node to bytes, ported from whatsmeow's `binary/encoder.go` (MPL-2.0).
//!
//! A node is a list: tag, then key/value pairs, then the content if any; the list size says
//! which parts are present. Strings take the shortest form available: a token, a packed
//! number or hex string, else raw bytes. Integers are big endian.

use super::jid::{
    DEFAULT_USER_SERVER, HIDDEN_USER_SERVER, HOSTED_LID_SERVER, HOSTED_SERVER, INTEROP_SERVER, Jid,
    MESSENGER_SERVER,
};
use super::node::{Content, Node, Value};
use super::tokens::{
    AD_JID, BINARY_8, BINARY_20, BINARY_32, DICTIONARY_0, FB_JID, HEX_8, INTEROP_JID, JID_PAIR,
    LIST_8, LIST_16, LIST_EMPTY, NIBBLE_8, PACKED_MAX, index_of_double_token,
    index_of_single_token,
};

pub(super) struct Encoder {
    data: Vec<u8>,
}

impl Encoder {
    /// Starts with the frame's flag byte: 0, not compressed.
    pub(super) fn new() -> Self {
        Self { data: vec![0] }
    }

    pub(super) fn into_bytes(self) -> Vec<u8> {
        self.data
    }

    fn push(&mut self, b: u8) {
        self.data.push(b);
    }

    /// Low 16 bits, like Go's `pushInt16` (which never checks the range).
    fn push_int16(&mut self, value: usize) {
        self.data
            .extend_from_slice(&[(value >> 8) as u8, value as u8]);
    }

    fn push_int20(&mut self, value: usize) {
        self.data.extend_from_slice(&[
            ((value >> 16) & 0x0f) as u8,
            (value >> 8) as u8,
            value as u8,
        ]);
    }

    fn push_int32(&mut self, value: usize) {
        self.data.extend_from_slice(&(value as u32).to_be_bytes());
    }

    fn write_byte_length(&mut self, length: usize) {
        if length < 1 << 8 {
            self.push(BINARY_8);
            self.push(length as u8);
        } else if length < 1 << 20 {
            self.push(BINARY_20);
            self.push_int20(length);
        } else if length < i32::MAX as usize {
            self.push(BINARY_32);
            self.push_int32(length);
        } else {
            // whatsmeow panics too; no stanza comes near 2 GiB.
            panic!("length is too large: {length}");
        }
    }

    pub(super) fn write_node(&mut self, node: &Node) {
        // whatsmeow's special case, kept for byte-exactness.
        if node.tag == "0" {
            self.push(LIST_8);
            self.push(LIST_EMPTY);
            return;
        }
        let attrs = node.attrs.iter().filter(|(_, v)| !is_empty_str(v));
        let has_content = usize::from(!matches!(node.content, Content::None));
        self.write_list_start(2 * attrs.clone().count() + 1 + has_content);
        self.write_string(&node.tag);
        for (key, value) in attrs {
            self.write_string(key);
            self.write_value(value);
        }
        match &node.content {
            Content::None => {}
            Content::Nodes(nodes) => {
                self.write_list_start(nodes.len());
                for child in nodes {
                    self.write_node(child);
                }
            }
            Content::Bytes(bytes) => {
                self.write_byte_length(bytes.len());
                self.data.extend_from_slice(bytes);
            }
        }
    }

    fn write_value(&mut self, value: &Value) {
        match value {
            Value::Str(s) => self.write_string(s),
            Value::Jid(jid) => self.write_jid(jid),
        }
    }

    fn write_string(&mut self, s: &str) {
        if let Some(index) = index_of_single_token(s) {
            self.push(index);
        } else if let Some((dict, index)) = index_of_double_token(s) {
            self.push(DICTIONARY_0 + dict);
            self.push(index);
        } else if validate_nibble(s) {
            // Also taken by the empty string, which becomes NIBBLE_8 with length 0.
            self.write_packed(s, NIBBLE_8);
        } else if validate_hex(s) {
            self.write_packed(s, HEX_8);
        } else {
            self.write_byte_length(s.len());
            self.data.extend_from_slice(s.as_bytes());
        }
    }

    fn write_jid(&mut self, jid: &Jid) {
        let server = jid.server.as_str();
        let user_server = server == DEFAULT_USER_SERVER || server == HIDDEN_USER_SERVER;
        if (user_server && jid.device > 0) || server == HOSTED_SERVER || server == HOSTED_LID_SERVER
        {
            self.push(AD_JID);
            self.push(jid.actual_agent());
            // One byte on the wire; whatsmeow truncates larger devices the same way.
            self.push(jid.device as u8);
            self.write_string(&jid.user);
        } else if server == MESSENGER_SERVER {
            self.push(FB_JID);
            self.write_string(&jid.user);
            self.push_int16(jid.device.into());
            self.write_string(server);
        } else if server == INTEROP_SERVER {
            self.push(INTEROP_JID);
            self.write_string(&jid.user);
            self.push_int16(jid.device.into());
            self.push_int16(jid.integrator.into());
            self.write_string(server);
        } else {
            self.push(JID_PAIR);
            if jid.user.is_empty() {
                self.push(LIST_EMPTY);
            } else {
                self.write_string(&jid.user);
            }
            self.write_string(server);
        }
    }

    fn write_list_start(&mut self, size: usize) {
        if size == 0 {
            self.push(LIST_EMPTY);
        } else if size < 1 << 8 {
            self.push(LIST_8);
            self.push(size as u8);
        } else {
            self.push(LIST_16);
            self.push_int16(size);
        }
    }

    /// Two characters per byte, high nibble first. The length byte counts bytes, with the
    /// top bit set when the last byte holds only one character (its low nibble is 15).
    fn write_packed(&mut self, s: &str, tag: u8) {
        let pack = if tag == NIBBLE_8 {
            pack_nibble
        } else {
            pack_hex
        };
        let bytes = s.as_bytes();
        self.push(tag);
        let mut length = bytes.len().div_ceil(2) as u8;
        if !bytes.len().is_multiple_of(2) {
            length |= 0x80;
        }
        self.push(length);
        for pair in bytes.chunks(2) {
            let low = pair.get(1).copied().unwrap_or(0);
            self.push(pack(pair[0]) << 4 | pack(low));
        }
    }
}

/// Empty string attributes are omitted, like whatsmeow. An empty JID is still sent.
fn is_empty_str(value: &Value) -> bool {
    matches!(value, Value::Str(s) if s.is_empty())
}

fn validate_nibble(s: &str) -> bool {
    s.len() <= PACKED_MAX
        && s.bytes()
            .all(|c| c.is_ascii_digit() || c == b'-' || c == b'.')
}

fn validate_hex(s: &str) -> bool {
    s.len() <= PACKED_MAX
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'A'..=b'F').contains(&c))
}

/// Only called on strings that passed [`validate_nibble`], plus the 0 padding.
fn pack_nibble(c: u8) -> u8 {
    match c {
        b'0'..=b'9' => c - b'0',
        b'-' => 10,
        b'.' => 11,
        _ => 15,
    }
}

/// Only called on strings that passed [`validate_hex`], plus the 0 padding.
fn pack_hex(c: u8) -> u8 {
    match c {
        b'0'..=b'9' => c - b'0',
        b'A'..=b'F' => 10 + c - b'A',
        _ => 15,
    }
}
