//! The Signal protocol as WhatsApp (and Messenger's encrypted chats) use it.
//!
//! A port of libsignal-protocol-go (GPL-3.0), tulir's fork used by whatsmeow,
//! keeping its wire formats and behaviour: Curve25519 keys and XEdDSA
//! signatures, X3DH session setup from prekey bundles, the double ratchet for
//! pairwise messages ("msg" / "pkmsg") and sender keys for groups ("skmsg").
//! Records persist as the LocalStorageProtocol.proto structures.
//!
//! Everything is synchronous over a [`SignalStore`]; the caller owns storage
//! and WhatsApp's plaintext padding. Decryption never panics on malformed
//! input and never changes stored state unless the message decrypts.

mod curve;
pub mod group;
mod keys;
mod proto;
pub mod protocol;
mod ratchet;

/// Shared with the encryption of photos and files.
pub(crate) use ratchet::{aes_cbc_decrypt, aes_cbc_encrypt, derive_secrets, hmac_sha256};
mod session;
mod state;
mod store;

#[cfg(test)]
mod tests;

// The client does not use the whole API yet; the re-exports are its surface.
#[allow(unused_imports)]
pub use curve::{
    DJB_TYPE, KeyPair, PublicKey, calculate_agreement, calculate_signature, deserialize_public_key,
    public_key_from_bytes, public_key_from_raw, serialize_public_key, verify_signature,
};
#[allow(unused_imports)]
pub use group::SenderKeyRecord;
#[allow(unused_imports)]
pub use keys::{
    IdentityKeyPair, LAST_RESORT_PRE_KEY_ID, PreKeyBundle, PreKeyRecord, ProtocolAddress,
    SenderKeyName, SignedPreKeyRecord, generate_registration_id,
};
#[allow(unused_imports)]
pub use session::{
    Ciphertext, MAX_FUTURE_MESSAGES, decrypt_prekey, decrypt_whisper, encrypt,
    process_prekey_bundle,
};
#[allow(unused_imports)]
pub use state::{MAX_ARCHIVED_STATES, MAX_MESSAGE_KEYS, MAX_RECEIVER_CHAINS, SessionRecord};
#[allow(unused_imports)]
pub use store::{InMemoryStore, SignalStore};

/// Why a Signal operation failed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// No session with this device (or none that is set up): fetch a prekey
    /// bundle, or ask the sender to retry.
    #[error("no session")]
    NoSession,
    #[error("invalid message: {0}")]
    InvalidMessage(String),
    #[error("invalid key: {0}")]
    InvalidKey(String),
    /// The message MAC does not match: forged, corrupted, or for a session we
    /// do not have.
    #[error("bad message MAC")]
    InvalidMac,
    /// Already decrypted once (its key was used and deleted).
    #[error("duplicate message")]
    DuplicateMessage,
    /// The device's identity key changed; the payload is the address.
    #[error("untrusted identity for {0}")]
    UntrustedIdentity(String),
    /// No sender key at all for this group member: ask for a retry, the
    /// sender will include its distribution message.
    #[error("no sender key")]
    NoSenderKey,
    /// Sender keys for this member, but not the chain (key id) the message
    /// uses, e.g. one rotated out of the last five.
    #[error("no sender key state for key id {0}")]
    NoSenderKeyState(u32),
    /// A signed prekey or group message signature does not verify.
    #[error("invalid signature")]
    InvalidSignature,
    /// A message from before protocol version 2.
    #[error("legacy message version")]
    LegacyMessage,
    /// The message counter is more than 2000 ahead of the chain.
    #[error("message too far into the future")]
    TooFarIntoFuture,
    /// The prekey message used a one-time prekey we do not have (anymore).
    #[error("no prekey with id {0}")]
    NoPreKey(u32),
    #[error("no signed prekey with id {0}")]
    NoSignedPreKey(u32),
    /// A stored record does not parse.
    #[error("invalid record: {0}")]
    InvalidRecord(String),
}
