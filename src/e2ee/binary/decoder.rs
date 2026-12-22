// Ported from whatsmeow's binary/decoder.go (Go), Copyright (c) 2021 Tulir Asokan.
// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0.
// If a copy of the MPL was not distributed with this file, You can obtain one at
// http://mozilla.org/MPL/2.0/.

//! Bytes to node, ported from whatsmeow's `binary/decoder.go` (MPL-2.0).
//!
//! The input comes from the server, so where whatsmeow would panic (a type assertion on a
//! malformed JID, an odd-length packed string with no bytes) this returns an error, and
//! nesting is capped so a hostile frame can't exhaust the stack.

use std::collections::BTreeMap;

use super::Error;
use super::jid::{INTEROP_SERVER, Jid, MESSENGER_SERVER};
use super::node::{Content, Node, Value};
use super::tokens::{
    AD_JID, BINARY_8, BINARY_20, BINARY_32, DICTIONARY_0, DICTIONARY_3, FB_JID, HEX_8, INTEROP_JID,
    JID_PAIR, LIST_8, LIST_16, LIST_EMPTY, NIBBLE_8, double_token, single_token,
};

/// Deepest nesting accepted, counting lists and JIDs. Real stanzas stay under 10 levels.
pub const MAX_DEPTH: usize = 128;

/// Anything the encoding can hold where a value is expected (whatsmeow's `any`).
enum Item {
    Empty,
    List(Vec<Node>),
    Str(String),
    Bytes(Vec<u8>),
    Jid(Jid),
}

pub(super) struct Decoder<'a> {
    data: &'a [u8],
    index: usize,
}

impl<'a> Decoder<'a> {
    pub(super) fn new(data: &'a [u8]) -> Self {
        Self { data, index: 0 }
    }

    pub(super) fn remaining(&self) -> usize {
        self.data.len() - self.index
    }

    fn read_raw(&mut self, length: usize) -> Result<&'a [u8], Error> {
        if length > self.remaining() {
            return Err(Error::Eof);
        }
        let raw = &self.data[self.index..self.index + length];
        self.index += length;
        Ok(raw)
    }

    fn read_byte(&mut self) -> Result<u8, Error> {
        Ok(self.read_raw(1)?[0])
    }

    fn read_int16(&mut self) -> Result<u16, Error> {
        let b = self.read_raw(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }

    /// Only the low nibble of the first byte counts, like whatsmeow.
    fn read_int20(&mut self) -> Result<usize, Error> {
        let b = self.read_raw(3)?;
        Ok(usize::from(b[0] & 0x0f) << 16 | usize::from(b[1]) << 8 | usize::from(b[2]))
    }

    fn read_int32(&mut self) -> Result<usize, Error> {
        let b = self.read_raw(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize)
    }

    fn read_packed8(&mut self, tag: u8) -> Result<String, Error> {
        let start = self.read_byte()?;
        let bytes = self.read_raw(usize::from(start & 0x7f))?;
        let mut out = String::with_capacity(bytes.len() * 2);
        for &b in bytes {
            out.push(unpack_byte(tag, b >> 4)?);
            out.push(unpack_byte(tag, b & 0x0f)?);
        }
        // Odd length: the last character is padding. whatsmeow slices out of bounds (and
        // panics) when the flag comes with no bytes at all.
        if start & 0x80 != 0 && out.pop().is_none() {
            return Err(Error::InvalidPacked { tag, value: start });
        }
        Ok(out)
    }

    fn read_list_size(&mut self, tag: u8) -> Result<usize, Error> {
        match tag {
            LIST_EMPTY => Ok(0),
            LIST_8 => Ok(self.read_byte()?.into()),
            LIST_16 => Ok(self.read_int16()?.into()),
            _ => Err(Error::InvalidListTag {
                tag,
                position: self.index,
            }),
        }
    }

    /// whatsmeow `read`: raw bytes become a `Str` when `as_string` (tags, attributes, JID
    /// parts) and stay `Bytes` otherwise (content).
    fn read(&mut self, as_string: bool, depth: usize) -> Result<Item, Error> {
        if depth > MAX_DEPTH {
            return Err(Error::TooDeep);
        }
        let tag = self.read_byte()?;
        match tag {
            LIST_EMPTY => Ok(Item::Empty),
            LIST_8 | LIST_16 => Ok(Item::List(self.read_list(tag, depth)?)),
            BINARY_8 => {
                let length = self.read_byte()?.into();
                self.read_bytes_or_string(length, as_string)
            }
            BINARY_20 => {
                let length = self.read_int20()?;
                self.read_bytes_or_string(length, as_string)
            }
            BINARY_32 => {
                let length = self.read_int32()?;
                self.read_bytes_or_string(length, as_string)
            }
            DICTIONARY_0..=DICTIONARY_3 => {
                let dict = usize::from(tag - DICTIONARY_0);
                let index = usize::from(self.read_byte()?);
                double_token(dict, index)
                    .map(|token| Item::Str(token.to_owned()))
                    .ok_or(Error::InvalidDoubleToken { dict, index })
            }
            FB_JID => self.read_fb_jid(depth),
            INTEROP_JID => self.read_interop_jid(depth),
            JID_PAIR => self.read_jid_pair(depth),
            AD_JID => self.read_ad_jid(depth),
            NIBBLE_8 | HEX_8 => Ok(Item::Str(self.read_packed8(tag)?)),
            _ => single_token(tag)
                .map(|token| Item::Str(token.to_owned()))
                .ok_or(Error::InvalidToken {
                    tag,
                    position: self.index,
                }),
        }
    }

    fn read_bytes_or_string(&mut self, length: usize, as_string: bool) -> Result<Item, Error> {
        let raw = self.read_raw(length)?;
        if as_string {
            let s = std::str::from_utf8(raw).map_err(|_| Error::InvalidUtf8)?;
            Ok(Item::Str(s.to_owned()))
        } else {
            Ok(Item::Bytes(raw.to_vec()))
        }
    }

    /// A user or server inside a JID: a string, or nothing.
    fn read_jid_part(&mut self, depth: usize) -> Result<Option<String>, Error> {
        match self.read(true, depth + 1)? {
            Item::Empty => Ok(None),
            Item::Str(s) => Ok(Some(s)),
            _ => Err(Error::InvalidJidType("JID part is not a string".into())),
        }
    }

    fn read_user(&mut self, depth: usize) -> Result<String, Error> {
        self.read_jid_part(depth)?
            .ok_or_else(|| Error::InvalidJidType("missing user".into()))
    }

    fn read_jid_pair(&mut self, depth: usize) -> Result<Item, Error> {
        let user = self.read_jid_part(depth)?;
        let server = self
            .read_jid_part(depth)?
            .ok_or_else(|| Error::InvalidJidType("missing server".into()))?;
        Ok(Item::Jid(Jid::new(user.unwrap_or_default(), server)))
    }

    fn read_interop_jid(&mut self, depth: usize) -> Result<Item, Error> {
        let user = self.read_user(depth)?;
        let device = self.read_int16()?;
        let integrator = self.read_int16()?;
        let server = self.read_jid_part(depth)?;
        expect_server(server.as_deref(), INTEROP_SERVER)?;
        Ok(Item::Jid(Jid {
            device,
            integrator,
            ..Jid::new(user, INTEROP_SERVER)
        }))
    }

    fn read_fb_jid(&mut self, depth: usize) -> Result<Item, Error> {
        let user = self.read_user(depth)?;
        let device = self.read_int16()?;
        let server = self.read_jid_part(depth)?;
        expect_server(server.as_deref(), MESSENGER_SERVER)?;
        Ok(Item::Jid(Jid {
            device,
            ..Jid::new(user, MESSENGER_SERVER)
        }))
    }

    fn read_ad_jid(&mut self, depth: usize) -> Result<Item, Error> {
        let agent = self.read_byte()?;
        let device = self.read_byte()?;
        let user = self.read_user(depth)?;
        Ok(Item::Jid(Jid::new_ad(user, agent, device.into())))
    }

    fn read_attributes(
        &mut self,
        count: usize,
        depth: usize,
    ) -> Result<BTreeMap<String, Value>, Error> {
        let mut attrs = BTreeMap::new();
        for _ in 0..count {
            let Item::Str(key) = self.read(true, depth)? else {
                return Err(Error::NonStringKey {
                    position: self.index,
                });
            };
            match self.read(true, depth)? {
                // whatsmeow stores a nil that no getter accepts; absent is the closest.
                Item::Empty => {
                    attrs.remove(&key);
                }
                Item::Str(s) => {
                    attrs.insert(key, Value::Str(s));
                }
                Item::Jid(jid) => {
                    attrs.insert(key, Value::Jid(jid));
                }
                Item::List(_) | Item::Bytes(_) => return Err(Error::InvalidAttrValue { key }),
            }
        }
        Ok(attrs)
    }

    fn read_list(&mut self, tag: u8, depth: usize) -> Result<Vec<Node>, Error> {
        let size = self.read_list_size(tag)?;
        // A node takes at least two bytes, so a size beyond the input is a lie.
        let mut nodes = Vec::with_capacity(size.min(self.remaining() / 2));
        for _ in 0..size {
            nodes.push(self.read_node(depth + 1)?);
        }
        Ok(nodes)
    }

    pub(super) fn read_node(&mut self, depth: usize) -> Result<Node, Error> {
        let size_tag = self.read_byte()?;
        let list_size = self.read_list_size(size_tag)?;
        let tag = match self.read(true, depth)? {
            Item::Str(tag) => tag,
            _ => String::new(),
        };
        if list_size == 0 || tag.is_empty() {
            return Err(Error::InvalidNode);
        }
        let attrs = self.read_attributes((list_size - 1) >> 1, depth)?;
        let content = if list_size % 2 == 1 {
            Content::None
        } else {
            match self.read(false, depth)? {
                Item::Empty => Content::None,
                Item::List(nodes) => Content::Nodes(nodes),
                Item::Bytes(bytes) => Content::Bytes(bytes),
                // Tokens, packed strings and JIDs as content: keep their text.
                Item::Str(s) => Content::Bytes(s.into_bytes()),
                Item::Jid(jid) => Content::Bytes(jid.to_string().into_bytes()),
            }
        };
        Ok(Node {
            tag,
            attrs,
            content,
        })
    }
}

fn expect_server(server: Option<&str>, expected: &str) -> Result<(), Error> {
    if server == Some(expected) {
        Ok(())
    } else {
        Err(Error::InvalidJidType(format!(
            "expected {expected:?}, got {:?}",
            server.unwrap_or_default()
        )))
    }
}

fn unpack_byte(tag: u8, value: u8) -> Result<char, Error> {
    let c = match (tag, value) {
        (_, 0..=9) => b'0' + value,
        (NIBBLE_8, 10) => b'-',
        (NIBBLE_8, 11) => b'.',
        (NIBBLE_8, 12) => b':',
        // Pads odd-length strings (the caller drops it); kept like whatsmeow elsewhere.
        (NIBBLE_8, 15) => 0,
        (HEX_8, 10..=15) => b'A' + value - 10,
        _ => return Err(Error::InvalidPacked { tag, value }),
    };
    Ok(char::from(c))
}
