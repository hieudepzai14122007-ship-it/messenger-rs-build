//! Messenger web protocol, ported from mautrix-meta's `pkg/messagix` (AGPL-3.0).

pub mod client;
pub mod socket;
pub mod stickers;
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

/// serde `deserialize_with` for server JSON: `null` becomes the default, like Go's `encoding/json`
/// (`#[serde(default)]` alone only covers a missing key).
pub(crate) fn null_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de> + Default,
{
    Ok(<Option<T> as serde::Deserialize>::deserialize(d)?.unwrap_or_default())
}
