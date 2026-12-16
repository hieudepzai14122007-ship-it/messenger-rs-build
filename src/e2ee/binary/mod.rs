// Ported from whatsmeow's binary package (Go), Copyright (c) 2021 Tulir Asokan.
// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0.
// If a copy of the MPL was not distributed with this file, You can obtain one at
// http://mozilla.org/MPL/2.0/.

//! WhatsApp's binary XML encoding of stanzas, ported from whatsmeow's `binary` package and
//! `types/jid.go` (MPL-2.0).
//!
//! Every stanza on the encrypted-chat socket is an XML-like [`Node`] encoded compactly:
//! common strings as dictionary tokens, digits and hex packed two per byte, JIDs in a few
//! dedicated forms. A frame starts with a flag byte whose bit `0x02` marks a zlib-compressed
//! payload. [`marshal`] and [`unmarshal`] produce and read whole frames.

mod attrs;
mod decoder;
mod encoder;
mod jid;
mod node;
pub mod tokens;
mod xml;

#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::io::Read;

#[allow(unused_imports)]
pub use attrs::*;
pub use decoder::MAX_DEPTH;
#[allow(unused_imports)]
pub use jid::*;
pub use node::*;
#[allow(unused_imports)]
pub use tokens::DICT_VERSION;
#[allow(unused_imports)]
pub use xml::MAX_BYTES_TO_PRINT_AS_HEX;

/// Largest payload a compressed frame may inflate to. Frames are at most 16 MiB on the wire;
/// the cap stops a small zlib bomb from taking all memory.
pub const MAX_INFLATED_LEN: usize = 64 << 20;

/// Why a frame couldn't be decoded. Messages follow whatsmeow where it has one.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("empty frame")]
    EmptyFrame,
    #[error("failed to decompress frame: {0}")]
    Decompress(#[source] std::io::Error),
    #[error("decompressed frame is larger than {MAX_INFLATED_LEN} bytes")]
    TooLarge,
    #[error("unexpected end of data")]
    Eof,
    #[error("{0} leftover bytes after decoding")]
    LeftoverBytes(usize),
    #[error("invalid token with tag {tag} at position {position}")]
    InvalidToken { tag: u8, position: usize },
    #[error("index out of double byte token bounds {dict}-{index}")]
    InvalidDoubleToken { dict: usize, index: usize },
    #[error("readListSize with unknown tag {tag} at position {position}")]
    InvalidListTag { tag: u8, position: usize },
    #[error("invalid packed value {value} for tag {tag}")]
    InvalidPacked { tag: u8, value: u8 },
    #[error("invalid node")]
    InvalidNode,
    #[error("non-string key at position {position}")]
    NonStringKey { position: usize },
    #[error("attribute '{key}' is a list")]
    InvalidAttrValue { key: String },
    #[error("invalid JID type: {0}")]
    InvalidJidType(String),
    #[error("string is not valid UTF-8")]
    InvalidUtf8,
    #[error("nodes nested deeper than {MAX_DEPTH} levels")]
    TooDeep,
}

/// Encode a node as a frame (whatsmeow `Marshal`): a 0 flag byte (not compressed), then the
/// node.
///
/// Attributes go out in key order; whatsmeow's order is random, the server doesn't care.
/// Attributes whose value is an empty string are left out.
///
/// # Panics
///
/// If a byte content is 2 GiB or larger, like whatsmeow.
pub fn marshal(node: &Node) -> Vec<u8> {
    let mut encoder = encoder::Encoder::new();
    encoder.write_node(node);
    encoder.into_bytes()
}

/// Decode a frame (whatsmeow `Unpack` then `Unmarshal`): flag byte, optional zlib, exactly
/// one node and no trailing bytes.
pub fn unmarshal(frame: &[u8]) -> Result<Node, Error> {
    decode(&unpack(frame)?)
}

/// The node bytes of a frame (whatsmeow `Unpack`): without the flag byte, inflated when the
/// flag says so.
pub fn unpack(frame: &[u8]) -> Result<Cow<'_, [u8]>, Error> {
    let (&flag, data) = frame.split_first().ok_or(Error::EmptyFrame)?;
    if flag & 0x02 == 0 {
        return Ok(Cow::Borrowed(data));
    }
    inflate(data, MAX_INFLATED_LEN).map(Cow::Owned)
}

fn inflate(data: &[u8], limit: usize) -> Result<Vec<u8>, Error> {
    let mut inflated = Vec::new();
    flate2::read::ZlibDecoder::new(data)
        .take(limit as u64 + 1)
        .read_to_end(&mut inflated)
        .map_err(Error::Decompress)?;
    if inflated.len() > limit {
        return Err(Error::TooLarge);
    }
    Ok(inflated)
}

/// Decode node bytes without the flag byte (whatsmeow `Unmarshal`).
pub fn decode(data: &[u8]) -> Result<Node, Error> {
    let mut decoder = decoder::Decoder::new(data);
    let node = decoder.read_node(0)?;
    match decoder.remaining() {
        0 => Ok(node),
        leftover => Err(Error::LeftoverBytes(leftover)),
    }
}
