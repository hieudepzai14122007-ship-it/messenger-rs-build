//! End-to-end encrypted chats.
//!
//! Messenger's encrypted chats run on WhatsApp's multi-device stack: a Noise
//! handshake on `web-chat-e2ee.facebook.com`, stanzas in WhatsApp's binary XML
//! encoding, and Signal sessions per device. Ported from whatsmeow (MPL-2.0) and
//! libsignal-protocol-go (GPL-3.0), the libraries mautrix-meta uses for this.

// Pieces land one by one before the client uses them.
#![allow(dead_code)]

pub mod binary;
pub mod client;
pub mod convert;
pub mod device;
pub mod history;
pub mod media;
pub mod noise;
pub mod pb;
pub mod register;
pub mod signal;
pub mod socket;
pub mod stanza;
pub mod store;
