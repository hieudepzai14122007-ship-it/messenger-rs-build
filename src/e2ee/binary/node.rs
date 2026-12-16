// Ported from whatsmeow's binary/node.go (Go), Copyright (c) 2021 Tulir Asokan.
// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0.
// If a copy of the MPL was not distributed with this file, You can obtain one at
// http://mozilla.org/MPL/2.0/.

//! Stanzas as XML-like elements (whatsmeow `binary.Node`), ported from whatsmeow (MPL-2.0).

use std::collections::BTreeMap;
use std::fmt;

use super::jid::{Jid, parse_uint};

/// An attribute value. The encoding only knows strings and JIDs; numbers and booleans are
/// sent as their decimal / `true` / `false` text, like whatsmeow's encoder does.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Str(String),
    Jid(Jid),
}

impl Value {
    /// The string, if this is a string value.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            Value::Jid(_) => None,
        }
    }

    /// The JID, if this is a JID value.
    pub fn as_jid(&self) -> Option<&Jid> {
        match self {
            Value::Jid(jid) => Some(jid),
            Value::Str(_) => None,
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Str(s) => f.write_str(s),
            Value::Jid(jid) => fmt::Display::fmt(jid, f),
        }
    }
}

impl From<&str> for Value {
    fn from(s: &str) -> Self {
        Value::Str(s.to_owned())
    }
}

impl From<String> for Value {
    fn from(s: String) -> Self {
        Value::Str(s)
    }
}

impl From<&String> for Value {
    fn from(s: &String) -> Self {
        Value::Str(s.clone())
    }
}

impl From<Jid> for Value {
    fn from(jid: Jid) -> Self {
        Value::Jid(jid)
    }
}

impl From<&Jid> for Value {
    fn from(jid: &Jid) -> Self {
        Value::Jid(jid.clone())
    }
}

macro_rules! value_from_display {
    ($($t:ty),*) => {$(
        impl From<$t> for Value {
            fn from(v: $t) -> Self {
                Value::Str(v.to_string())
            }
        }
    )*};
}

value_from_display!(i64, u64, i32, u32, u16, u8, usize, bool);

/// What an element holds between its tags.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Content {
    #[default]
    None,
    Nodes(Vec<Node>),
    /// Raw bytes. Content the server sends as a token, packed string or JID is decoded to its
    /// text here, since callers read it as bytes either way.
    Bytes(Vec<u8>),
}

/// One element: a tag, attributes, and child elements or bytes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Node {
    pub tag: String,
    pub attrs: BTreeMap<String, Value>,
    pub content: Content,
}

impl Node {
    pub fn new(tag: impl Into<String>) -> Self {
        Self {
            tag: tag.into(),
            ..Self::default()
        }
    }

    /// Set an attribute. Empty string values are left out when encoding, like whatsmeow.
    pub fn attr(mut self, key: impl Into<String>, value: impl Into<Value>) -> Self {
        self.attrs.insert(key.into(), value.into());
        self
    }

    pub fn children(mut self, nodes: Vec<Node>) -> Self {
        self.content = Content::Nodes(nodes);
        self
    }

    pub fn bytes(mut self, data: impl Into<Vec<u8>>) -> Self {
        self.content = Content::Bytes(data.into());
        self
    }

    /// Child elements; empty when the content is bytes or nothing.
    pub fn get_children(&self) -> &[Node] {
        match &self.content {
            Content::Nodes(nodes) => nodes,
            _ => &[],
        }
    }

    /// First child with this tag.
    pub fn child(&self, tag: &str) -> Option<&Node> {
        self.get_children().iter().find(|n| n.tag == tag)
    }

    /// Descend through the first child with each tag in turn (whatsmeow
    /// `GetOptionalChildByTag`): `node.child_path(&["a", "b"])` is `<a><b>` inside `node`.
    pub fn child_path(&self, tags: &[&str]) -> Option<&Node> {
        tags.iter().try_fold(self, |node, tag| node.child(tag))
    }

    pub fn children_by_tag<'a>(&'a self, tag: &'a str) -> impl Iterator<Item = &'a Node> {
        self.get_children().iter().filter(move |n| n.tag == tag)
    }

    pub fn content_bytes(&self) -> Option<&[u8]> {
        match &self.content {
            Content::Bytes(bytes) => Some(bytes),
            _ => None,
        }
    }

    /// A string attribute; `None` if missing or if the value is a JID.
    pub fn attr_str(&self, key: &str) -> Option<&str> {
        self.attrs.get(key)?.as_str()
    }

    /// A JID attribute, or a string attribute that parses as a non-empty JID.
    pub fn attr_jid(&self, key: &str) -> Option<Jid> {
        match self.attrs.get(key)? {
            Value::Jid(jid) => Some(jid.clone()),
            Value::Str(s) => s.parse::<Jid>().ok().filter(|jid| !jid.is_empty()),
        }
    }

    /// An unsigned decimal attribute (Go `strconv.ParseUint`).
    pub fn attr_u64(&self, key: &str) -> Option<u64> {
        parse_uint(self.attr_str(key)?)
    }

    /// A signed decimal attribute (Go `strconv.ParseInt`).
    pub fn attr_i64(&self, key: &str) -> Option<i64> {
        self.attr_str(key)?.parse().ok()
    }

    /// A boolean attribute, with the spellings Go's `strconv.ParseBool` accepts.
    pub fn attr_bool(&self, key: &str) -> Option<bool> {
        parse_bool(self.attr_str(key)?)
    }
}

/// Go `strconv.ParseBool`.
pub(crate) fn parse_bool(s: &str) -> Option<bool> {
    match s {
        "1" | "t" | "T" | "TRUE" | "true" | "True" => Some(true),
        "0" | "f" | "F" | "FALSE" | "false" | "False" => Some(false),
        _ => None,
    }
}

impl fmt::Display for Node {
    /// The XML debug view, see [`Node::to_xml`].
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_xml())
    }
}
