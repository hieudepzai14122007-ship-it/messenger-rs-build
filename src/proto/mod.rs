//! Messenger web protocol, ported from mautrix-meta's `pkg/messagix` (AGPL-3.0).

pub mod client;
pub mod socket;
pub mod sync;

// Ported modules keep the whole protocol surface of the Go original, so later stages
// (media, encrypted chats) can use it; not every item is used yet.
#[allow(unused_imports)]
pub mod dgw;
pub mod http;
#[allow(dead_code, unused_imports)]
pub mod lightspeed;
#[allow(dead_code, unused_imports)]
pub mod table;
