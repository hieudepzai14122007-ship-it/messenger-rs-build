// Ported from whatsmeow's types/jid.go (Go), Copyright (c) 2021 Tulir Asokan.
// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0.
// If a copy of the MPL was not distributed with this file, You can obtain one at
// http://mozilla.org/MPL/2.0/.

//! WhatsApp JIDs (`user.agent:device@server`), ported from whatsmeow's `types/jid.go`
//! (MPL-2.0).
//!
//! Messenger accounts appear as `<fbid>:<device>@msgr`; WhatsApp users as
//! `<phone>@s.whatsapp.net` or, by their hidden id, `<lid>@lid`.

use std::fmt;
use std::str::FromStr;

/// Regular WhatsApp users (phone numbers).
pub const DEFAULT_USER_SERVER: &str = "s.whatsapp.net";
pub const GROUP_SERVER: &str = "g.us";
pub const LEGACY_USER_SERVER: &str = "c.us";
pub const BROADCAST_SERVER: &str = "broadcast";
/// Users by their LID (hidden identity) instead of their phone number.
pub const HIDDEN_USER_SERVER: &str = "lid";
/// Messenger accounts (Facebook ids).
pub const MESSENGER_SERVER: &str = "msgr";
pub const INTEROP_SERVER: &str = "interop";
pub const NEWSLETTER_SERVER: &str = "newsletter";
pub const HOSTED_SERVER: &str = "hosted";
pub const HOSTED_LID_SERVER: &str = "hosted.lid";
pub const BOT_SERVER: &str = "bot";

// Device JIDs on the wire carry a "domain" byte in the agent slot; these values select the
// server instead of being a real agent.
pub const WHATSAPP_DOMAIN: u8 = 0;
pub const LID_DOMAIN: u8 = 1;
pub const HOSTED_DOMAIN: u8 = 128;
pub const HOSTED_LID_DOMAIN: u8 = 129;

/// A WhatsApp address: a user, group or server, optionally down to one device.
///
/// Regular JIDs are `user@server`; device ("AD") JIDs add an agent and a device number.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Jid {
    pub user: String,
    pub raw_agent: u8,
    pub device: u16,
    pub integrator: u16,
    pub server: String,
}

impl Jid {
    /// A regular `user@server` JID (whatsmeow `NewJID`).
    pub fn new(user: impl Into<String>, server: impl Into<String>) -> Self {
        Self {
            user: user.into(),
            server: server.into(),
            ..Self::default()
        }
    }

    /// A device JID as the binary encoding carries it (whatsmeow `NewADJID`): some agent
    /// values are really a domain that picks the server.
    pub fn new_ad(user: impl Into<String>, agent: u8, device: u16) -> Self {
        let (server, agent) = match agent {
            LID_DOMAIN => (HIDDEN_USER_SERVER, 0),
            HOSTED_DOMAIN => (HOSTED_SERVER, 0),
            HOSTED_LID_DOMAIN => (HOSTED_LID_SERVER, 0),
            _ => (DEFAULT_USER_SERVER, agent),
        };
        Self {
            user: user.into(),
            raw_agent: agent,
            device,
            integrator: 0,
            server: server.to_owned(),
        }
    }

    /// The agent (domain) byte sent on the wire: implied by the server for user servers.
    pub fn actual_agent(&self) -> u8 {
        match self.server.as_str() {
            DEFAULT_USER_SERVER => WHATSAPP_DOMAIN,
            HIDDEN_USER_SERVER => LID_DOMAIN,
            HOSTED_SERVER => HOSTED_DOMAIN,
            HOSTED_LID_SERVER => HOSTED_LID_DOMAIN,
            _ => self.raw_agent,
        }
    }

    /// The same JID without agent and device: the user rather than one of their devices.
    pub fn to_non_ad(&self) -> Jid {
        Jid {
            user: self.user.clone(),
            raw_agent: 0,
            device: 0,
            integrator: self.integrator,
            server: self.server.clone(),
        }
    }

    /// Every valid JID has a server.
    pub fn is_empty(&self) -> bool {
        self.server.is_empty()
    }

    /// Name of the Signal address for this JID; the device is the address' device id.
    pub fn signal_address_user(&self) -> String {
        match self.actual_agent() {
            0 => self.user.clone(),
            agent => format!("{}_{agent}", self.user),
        }
    }

    /// The user part as a number; `None` for groups and other non-numeric users.
    pub fn user_int(&self) -> Option<u64> {
        parse_uint(&self.user)
    }

    /// `user.agent:device@server`, with agent and device even when zero.
    pub fn ad_string(&self) -> String {
        format!(
            "{}.{}:{}@{}",
            self.user, self.raw_agent, self.device, self.server
        )
    }

    /// A broadcast list, but not the status broadcast.
    pub fn is_broadcast_list(&self) -> bool {
        self.server == BROADCAST_SERVER && self.user != "status"
    }

    /// Meta AI and other bots.
    pub fn is_bot(&self) -> bool {
        self.server == BOT_SERVER
            || (self.server == DEFAULT_USER_SERVER && self.device == 0 && is_bot_user(&self.user))
    }
}

/// whatsmeow's `^1313555\d{4}$|^131655500\d{2}$`.
fn is_bot_user(user: &str) -> bool {
    let digits_after = |prefix: &str, count: usize| {
        user.strip_prefix(prefix)
            .is_some_and(|rest| rest.len() == count && rest.bytes().all(|b| b.is_ascii_digit()))
    };
    digits_after("1313555", 4) || digits_after("131655500", 2)
}

/// Go `strconv.ParseUint(s, 10, 64)`: unlike Rust's parser it takes no `+` sign.
pub(crate) fn parse_uint(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

impl fmt::Display for Jid {
    /// whatsmeow `JID.String()`; the output parses back with [`Jid::from_str`].
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.server.is_empty() {
            Ok(())
        } else if self.raw_agent > 0 {
            write!(
                f,
                "{}.{}:{}@{}",
                self.user, self.raw_agent, self.device, self.server
            )
        } else if self.device > 0 {
            write!(f, "{}:{}@{}", self.user, self.device, self.server)
        } else if !self.user.is_empty() {
            write!(f, "{}@{}", self.user, self.server)
        } else {
            f.write_str(&self.server)
        }
    }
}

/// Why a string isn't a JID. Messages follow whatsmeow.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParseJidError {
    #[error("unexpected number of dots in JID")]
    Dots,
    #[error("unexpected number of colons in JID")]
    Colons,
    #[error("failed to parse device from JID: {0}")]
    Number(#[from] std::num::ParseIntError),
}

impl FromStr for Jid {
    type Err = ParseJidError;

    /// whatsmeow `ParseJID`, quirks included: text after a second `@` is ignored, and
    /// agent and device wrap around like Go's integer conversions.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let mut parts = s.split('@');
        let user = parts.next().unwrap_or_default();
        let Some(server) = parts.next() else {
            return Ok(Jid::new("", s));
        };
        let mut jid = Jid::new(user, server);
        if user.contains('.') {
            let Some((user, ad)) = user.split_once('.').filter(|(_, ad)| !ad.contains('.')) else {
                return Err(ParseJidError::Dots);
            };
            jid.user = user.to_owned();
            let mut ad_parts = ad.split(':');
            let agent = ad_parts.next().unwrap_or_default();
            let device = ad_parts.next();
            if ad_parts.next().is_some() {
                return Err(ParseJidError::Colons);
            }
            jid.raw_agent = go_atoi(agent)? as u8;
            if let Some(device) = device {
                jid.device = go_atoi(device)? as u16;
            }
        } else if user.contains(':') {
            let Some((user, device)) = user.split_once(':').filter(|(_, d)| !d.contains(':'))
            else {
                return Err(ParseJidError::Colons);
            };
            jid.user = user.to_owned();
            jid.device = go_atoi(device)? as u16;
        }
        Ok(jid)
    }
}

/// Go `strconv.Atoi` on 64-bit: optional sign, decimal digits, `int64` range. Callers
/// truncate the result like Go's `uint8(...)`/`uint16(...)` conversions.
fn go_atoi(s: &str) -> Result<i64, std::num::ParseIntError> {
    s.parse()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Jid {
        s.parse().unwrap_or_else(|e| panic!("parse {s:?}: {e}"))
    }

    #[test]
    fn display_matches_whatsmeow() {
        assert_eq!(Jid::default().to_string(), "");
        assert_eq!(Jid::new("", "s.whatsapp.net").to_string(), "s.whatsapp.net");
        assert_eq!(
            Jid::new("123", "s.whatsapp.net").to_string(),
            "123@s.whatsapp.net"
        );
        assert_eq!(Jid::new_ad("123", 0, 5).to_string(), "123:5@s.whatsapp.net");
        assert_eq!(
            Jid::new_ad("123", 7, 5).to_string(),
            "123.7:5@s.whatsapp.net"
        );
        assert_eq!(
            Jid::new_ad("123", 7, 0).to_string(),
            "123.7:0@s.whatsapp.net"
        );
        assert_eq!(Jid::new_ad("456", LID_DOMAIN, 2).to_string(), "456:2@lid");
        let fb = Jid {
            device: 3,
            ..Jid::new("100012345", MESSENGER_SERVER)
        };
        assert_eq!(fb.to_string(), "100012345:3@msgr");
        // The integrator isn't part of the string form.
        let interop = Jid {
            device: 1,
            integrator: 9,
            ..Jid::new("42", INTEROP_SERVER)
        };
        assert_eq!(interop.to_string(), "42:1@interop");
        // No server: empty, whatever else is set.
        assert_eq!(Jid::new("123", "").to_string(), "");
    }

    #[test]
    fn parse_matches_whatsmeow() {
        assert_eq!(parse(""), Jid::default());
        assert_eq!(parse("s.whatsapp.net"), Jid::new("", "s.whatsapp.net"));
        assert_eq!(
            parse("123@s.whatsapp.net"),
            Jid::new("123", "s.whatsapp.net")
        );
        assert_eq!(parse("@g.us"), Jid::new("", "g.us"));
        assert_eq!(parse("123:5@s.whatsapp.net"), Jid::new_ad("123", 0, 5));
        assert_eq!(
            parse("123.7:5@s.whatsapp.net"),
            Jid {
                raw_agent: 7,
                device: 5,
                ..Jid::new("123", "s.whatsapp.net")
            }
        );
        assert_eq!(
            parse("123.7@s.whatsapp.net"),
            Jid {
                raw_agent: 7,
                ..Jid::new("123", "s.whatsapp.net")
            }
        );
        assert_eq!(parse("456:2@lid"), Jid::new_ad("456", LID_DOMAIN, 2));
        assert_eq!(
            parse("100012345:3@msgr"),
            Jid {
                device: 3,
                ..Jid::new("100012345", "msgr")
            }
        );
        assert_eq!(
            parse("120363012345678901@g.us"),
            Jid::new("120363012345678901", "g.us")
        );
        assert_eq!(parse("status@broadcast"), Jid::new("status", "broadcast"));
        // Go ignores everything after a second '@'.
        assert_eq!(parse("a@b@c"), Jid::new("a", "b"));
        // Go's uint8/uint16 conversions wrap.
        assert_eq!(parse("1.257:65537@x").raw_agent, 1);
        assert_eq!(parse("1.257:65537@x").device, 1);
        assert_eq!(parse("1:-1@x").device, u16::MAX);
        assert_eq!(parse("1:+4@x").device, 4);
    }

    #[test]
    fn parse_errors() {
        assert_eq!("1.2.3@x".parse::<Jid>(), Err(ParseJidError::Dots));
        assert_eq!("1.2:3:4@x".parse::<Jid>(), Err(ParseJidError::Colons));
        assert_eq!("1:2:3@x".parse::<Jid>(), Err(ParseJidError::Colons));
        assert!(matches!(
            "1.a@x".parse::<Jid>(),
            Err(ParseJidError::Number(_))
        ));
        assert!(matches!(
            "1:@x".parse::<Jid>(),
            Err(ParseJidError::Number(_))
        ));
        assert!(matches!(
            "1:99999999999999999999@x".parse::<Jid>(),
            Err(ParseJidError::Number(_))
        ));
    }

    #[test]
    fn display_parse_round_trip() {
        for s in [
            "123@s.whatsapp.net",
            "123:5@s.whatsapp.net",
            "123.7:5@s.whatsapp.net",
            "456:2@lid",
            "100012345:3@msgr",
            "100012345@msgr",
            "42:1@interop",
            "120363012345678901@g.us",
            "g.us",
            "13135550002@s.whatsapp.net",
        ] {
            assert_eq!(parse(s).to_string(), s);
        }
    }

    #[test]
    fn ad_jids_and_agents() {
        let lid = Jid::new_ad("456", LID_DOMAIN, 2);
        assert_eq!(lid.server, HIDDEN_USER_SERVER);
        assert_eq!(lid.raw_agent, 0);
        assert_eq!(lid.actual_agent(), LID_DOMAIN);
        assert_eq!(lid.signal_address_user(), "456_1");
        assert_eq!(lid.to_non_ad(), Jid::new("456", "lid"));

        let hosted = Jid::new_ad("789", HOSTED_DOMAIN, 0);
        assert_eq!(hosted.server, HOSTED_SERVER);
        assert_eq!(hosted.signal_address_user(), "789_128");
        assert_eq!(
            Jid::new_ad("789", HOSTED_LID_DOMAIN, 1).server,
            HOSTED_LID_SERVER
        );

        let phone = Jid::new_ad("123", WHATSAPP_DOMAIN, 4);
        assert_eq!(phone.signal_address_user(), "123");
        assert_eq!(phone.ad_string(), "123.0:4@s.whatsapp.net");

        let fb = Jid {
            device: 3,
            ..Jid::new("100012345", MESSENGER_SERVER)
        };
        assert_eq!(fb.actual_agent(), 0);
        assert_eq!(fb.signal_address_user(), "100012345");
        assert_eq!(fb.user_int(), Some(100_012_345));
    }

    #[test]
    fn helpers() {
        assert!(Jid::default().is_empty());
        assert!(!Jid::new("", "g.us").is_empty());
        assert_eq!(Jid::new("+12", "x").user_int(), None);
        assert_eq!(Jid::new("", "x").user_int(), None);
        assert_eq!(Jid::new("120363-1", "g.us").user_int(), None);
        assert!(Jid::new("friends", BROADCAST_SERVER).is_broadcast_list());
        assert!(!Jid::new("status", BROADCAST_SERVER).is_broadcast_list());
        assert!(Jid::new("13135550002", DEFAULT_USER_SERVER).is_bot());
        assert!(Jid::new("13165550012", DEFAULT_USER_SERVER).is_bot());
        assert!(!Jid::new("131355500021", DEFAULT_USER_SERVER).is_bot());
        assert!(!Jid::new_ad("13135550002", 0, 1).is_bot());
        assert!(Jid::new("867051314767696", BOT_SERVER).is_bot());
    }
}
