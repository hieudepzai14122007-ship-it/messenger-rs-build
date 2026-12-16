// Ported from whatsmeow's binary/attrs.go (Go), Copyright (c) 2021 Tulir Asokan.
// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0.
// If a copy of the MPL was not distributed with this file, You can obtain one at
// http://mozilla.org/MPL/2.0/.

//! Reading many attributes and checking for errors once (whatsmeow `AttrUtility`), ported
//! from whatsmeow (MPL-2.0).
//!
//! Getters return a value straight away and record what went wrong, so stanza handlers read
//! every attribute they need, then check [`AttrGetter::ok`] once. Unlike [`Node::attr_jid`],
//! JID getters here want a JID value, as whatsmeow does.

use std::collections::BTreeMap;
use std::fmt;

use chrono::{DateTime, Utc};

use super::jid::{Jid, parse_uint};
use super::node::{Node, Value, parse_bool};

/// One problem found by an [`AttrGetter`]. Messages follow whatsmeow.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AttrError {
    #[error("didn't find required attribute '{0}'")]
    Missing(String),
    #[error("didn't find required JID attribute '{0}'")]
    MissingJid(String),
    #[error("expected attribute '{0}' to be string, but was JID")]
    NotString(String),
    #[error("expected attribute '{0}' to be JID, but was string")]
    NotJid(String),
    #[error("failed to parse int in attribute '{0}'")]
    Int(String),
    #[error("failed to parse uint in attribute '{0}'")]
    Uint(String),
    #[error("failed to parse bool in attribute '{0}'")]
    Bool(String),
}

/// Everything an [`AttrGetter`] recorded (whatsmeow `ErrorList`).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub struct AttrErrors(pub Vec<AttrError>);

impl fmt::Display for AttrErrors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[")?;
        for (i, error) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str(" ")?;
            }
            write!(f, "{error}")?;
        }
        f.write_str("]")
    }
}

/// See the module docs. Get one with [`Node::attr_getter`].
pub struct AttrGetter<'a> {
    pub attrs: &'a BTreeMap<String, Value>,
    pub errors: Vec<AttrError>,
}

impl Node {
    pub fn attr_getter(&self) -> AttrGetter<'_> {
        AttrGetter {
            attrs: &self.attrs,
            errors: Vec::new(),
        }
    }
}

impl<'a> AttrGetter<'a> {
    /// The JID under `key`. A missing attribute is an error only when `require`; a string
    /// is always one.
    pub fn get_jid(&mut self, key: &str, require: bool) -> Option<Jid> {
        match self.attrs.get(key) {
            None => {
                if require {
                    self.errors.push(AttrError::MissingJid(key.to_owned()));
                }
                None
            }
            Some(Value::Jid(jid)) => Some(jid.clone()),
            Some(Value::Str(_)) => {
                self.errors.push(AttrError::NotJid(key.to_owned()));
                None
            }
        }
    }

    pub fn optional_jid(&mut self, key: &str) -> Option<Jid> {
        self.get_jid(key, false)
    }

    pub fn optional_jid_or_empty(&mut self, key: &str) -> Jid {
        self.get_jid(key, false).unwrap_or_default()
    }

    /// Required: records an error and returns an empty JID when missing.
    pub fn jid(&mut self, key: &str) -> Jid {
        self.get_jid(key, true).unwrap_or_default()
    }

    /// The string under `key`. A missing attribute is an error only when `require`; a JID
    /// is always one.
    pub fn get_string(&mut self, key: &str, require: bool) -> Option<&'a str> {
        let attrs: &'a BTreeMap<String, Value> = self.attrs;
        match attrs.get(key) {
            None => {
                if require {
                    self.errors.push(AttrError::Missing(key.to_owned()));
                }
                None
            }
            Some(Value::Str(s)) => Some(s),
            Some(Value::Jid(_)) => {
                self.errors.push(AttrError::NotString(key.to_owned()));
                None
            }
        }
    }

    pub fn get_i64(&mut self, key: &str, require: bool) -> Option<i64> {
        let s = self.get_string(key, require)?;
        let parsed = s.parse().ok();
        if parsed.is_none() {
            self.errors.push(AttrError::Int(key.to_owned()));
        }
        parsed
    }

    pub fn get_u64(&mut self, key: &str, require: bool) -> Option<u64> {
        let parsed = parse_uint(self.get_string(key, require)?);
        if parsed.is_none() {
            self.errors.push(AttrError::Uint(key.to_owned()));
        }
        parsed
    }

    pub fn get_bool(&mut self, key: &str, require: bool) -> Option<bool> {
        let parsed = parse_bool(self.get_string(key, require)?);
        if parsed.is_none() {
            self.errors.push(AttrError::Bool(key.to_owned()));
        }
        parsed
    }

    /// Unix seconds; 0 means "no time" and gives `None` without an error.
    pub fn get_unix_time(&mut self, key: &str, require: bool) -> Option<DateTime<Utc>> {
        match self.get_i64(key, require)? {
            0 => None,
            secs => DateTime::from_timestamp(secs, 0),
        }
    }

    /// Unix milliseconds; 0 means "no time" and gives `None` without an error.
    pub fn get_unix_milli(&mut self, key: &str, require: bool) -> Option<DateTime<Utc>> {
        match self.get_i64(key, require)? {
            0 => None,
            millis => DateTime::from_timestamp_millis(millis),
        }
    }

    pub fn optional_string(&mut self, key: &str) -> &'a str {
        self.get_string(key, false).unwrap_or_default()
    }

    pub fn string(&mut self, key: &str) -> &'a str {
        self.get_string(key, true).unwrap_or_default()
    }

    pub fn optional_i64(&mut self, key: &str) -> i64 {
        self.get_i64(key, false).unwrap_or_default()
    }

    pub fn i64(&mut self, key: &str) -> i64 {
        self.get_i64(key, true).unwrap_or_default()
    }

    pub fn u64(&mut self, key: &str) -> u64 {
        self.get_u64(key, true).unwrap_or_default()
    }

    pub fn optional_bool(&mut self, key: &str) -> bool {
        self.get_bool(key, false).unwrap_or_default()
    }

    pub fn bool(&mut self, key: &str) -> bool {
        self.get_bool(key, true).unwrap_or_default()
    }

    pub fn optional_unix_time(&mut self, key: &str) -> Option<DateTime<Utc>> {
        self.get_unix_time(key, false)
    }

    pub fn unix_time(&mut self, key: &str) -> Option<DateTime<Utc>> {
        self.get_unix_time(key, true)
    }

    pub fn optional_unix_milli(&mut self, key: &str) -> Option<DateTime<Utc>> {
        self.get_unix_milli(key, false)
    }

    pub fn unix_milli(&mut self, key: &str) -> Option<DateTime<Utc>> {
        self.get_unix_milli(key, true)
    }

    /// No getter recorded an error.
    pub fn ok(&self) -> bool {
        self.errors.is_empty()
    }

    /// The recorded errors, if any.
    pub fn error(&self) -> Result<(), AttrErrors> {
        if self.ok() {
            Ok(())
        } else {
            Err(AttrErrors(self.errors.clone()))
        }
    }
}
