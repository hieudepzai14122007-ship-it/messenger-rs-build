//! Group messaging with sender keys: each member hands its own chain key and
//! signing key to the others (SenderKeyDistributionMessage, sent inside a
//! pairwise message), then encrypts each group message once ("skmsg").
//!
//! Ported from `groups/` (GroupCipher, GroupSessionBuilder, ratchet, state) of
//! libsignal-protocol-go (GPL-3.0). Sender key chains only ratchet forward
//! with HMAC; there is no DH step, so a member who learns the chain key can
//! read everything after it until the sender rotates its key.

use prost::Message;

use super::Error;
use super::curve::{KeyPair, PublicKey, deserialize_public_key, serialize_public_key};
use super::keys::{SenderKeyName, record_error, required};
use super::proto::{self, sender_key_state_structure};
use super::protocol::{CURRENT_VERSION, SenderKeyDistributionMessage, SenderKeyMessage};
use super::ratchet::{aes_cbc_decrypt, aes_cbc_encrypt, derive_secrets, hmac_sha256};
use super::store::SignalStore;

/// Sender key states kept per record (`maxStates`).
pub const MAX_STATES: usize = 5;
/// Skipped message keys kept per state (`maxMessageKeys`).
pub const MAX_MESSAGE_KEYS: usize = 2000;
/// How far ahead of the chain a message may be.
pub const MAX_FUTURE_MESSAGES: u32 = 2000;

/// HMAC seeds, as for pairwise chains.
const MESSAGE_KEY_SEED: u8 = 0x01;
const CHAIN_KEY_SEED: u8 = 0x02;

/// A position in a sender's chain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SenderChainKey {
    pub iteration: u32,
    /// 32 bytes when we made it; whatever the distribution message carried
    /// otherwise (it is only an HMAC key).
    pub seed: Vec<u8>,
}

impl SenderChainKey {
    fn message_key(&self) -> SenderMessageKey {
        SenderMessageKey {
            iteration: self.iteration,
            seed: hmac_sha256(&self.seed, &[&[MESSAGE_KEY_SEED]]).to_vec(),
        }
    }

    pub fn next(&self) -> SenderChainKey {
        SenderChainKey {
            // Wraps like Go's uint32 rather than panicking.
            iteration: self.iteration.wrapping_add(1),
            seed: hmac_sha256(&self.seed, &[&[CHAIN_KEY_SEED]]).to_vec(),
        }
    }
}

/// The key of one group message, kept as its seed; the IV and AES key are
/// HKDF("WhisperGroup") of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SenderMessageKey {
    iteration: u32,
    seed: Vec<u8>,
}

impl SenderMessageKey {
    /// (IV, cipher key).
    fn derive(&self) -> ([u8; 16], [u8; 32]) {
        let okm: [u8; 48] = derive_secrets(&self.seed, None, b"WhisperGroup");
        let mut iv = [0u8; 16];
        let mut cipher_key = [0u8; 32];
        iv.copy_from_slice(&okm[..16]);
        cipher_key.copy_from_slice(&okm[16..]);
        (iv, cipher_key)
    }
}

/// One sender key chain: ours (with the private signing key) or another
/// member's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SenderKeyState {
    pub key_id: u32,
    pub chain_key: SenderChainKey,
    pub signing_public: PublicKey,
    pub signing_private: Option<[u8; 32]>,
    pub message_keys: Vec<SenderMessageKey>,
}

impl SenderKeyState {
    fn add_message_key(&mut self, key: SenderMessageKey) {
        self.message_keys.push(key);
        if self.message_keys.len() > MAX_MESSAGE_KEYS {
            self.message_keys.remove(0);
        }
    }

    fn remove_message_key(&mut self, iteration: u32) -> Option<SenderMessageKey> {
        let position = self
            .message_keys
            .iter()
            .position(|k| k.iteration == iteration)?;
        Some(self.message_keys.remove(position))
    }

    /// The key for message `iteration`, advancing the chain past it
    /// (`GroupCipher.getSenderKey`).
    fn message_key_for(&mut self, iteration: u32) -> Result<SenderMessageKey, Error> {
        if self.chain_key.iteration > iteration {
            return self
                .remove_message_key(iteration)
                .ok_or(Error::DuplicateMessage);
        }
        if iteration - self.chain_key.iteration > MAX_FUTURE_MESSAGES {
            return Err(Error::TooFarIntoFuture);
        }
        let mut chain_key = self.chain_key.clone();
        while chain_key.iteration < iteration {
            self.add_message_key(chain_key.message_key());
            chain_key = chain_key.next();
        }
        self.chain_key = chain_key.next();
        Ok(chain_key.message_key())
    }

    fn to_proto(&self) -> proto::SenderKeyStateStructure {
        proto::SenderKeyStateStructure {
            sender_key_id: Some(self.key_id),
            sender_chain_key: Some(sender_key_state_structure::SenderChainKey {
                iteration: Some(self.chain_key.iteration),
                seed: Some(self.chain_key.seed.clone()),
            }),
            sender_signing_key: Some(sender_key_state_structure::SenderSigningKey {
                public: Some(serialize_public_key(&self.signing_public).to_vec()),
                private: self.signing_private.map(|key| key.to_vec()),
            }),
            sender_message_keys: self
                .message_keys
                .iter()
                .map(|key| sender_key_state_structure::SenderMessageKey {
                    iteration: Some(key.iteration),
                    seed: Some(key.seed.clone()),
                })
                .collect(),
        }
    }

    fn from_proto(structure: proto::SenderKeyStateStructure) -> Result<Self, Error> {
        let chain_key = required(structure.sender_chain_key, "sender chain key")?;
        let signing_key = required(structure.sender_signing_key, "sender signing key")?;
        let signing_private =
            match signing_key.private {
                None => None,
                Some(private) => Some(<[u8; 32]>::try_from(private).map_err(|_| {
                    Error::InvalidRecord("signing private key is not 32 bytes".into())
                })?),
            };
        Ok(Self {
            key_id: structure.sender_key_id.unwrap_or(0),
            chain_key: SenderChainKey {
                iteration: chain_key.iteration.unwrap_or(0),
                seed: required(chain_key.seed, "sender chain seed")?,
            },
            signing_public: deserialize_public_key(&required(
                signing_key.public,
                "signing public key",
            )?)?,
            signing_private,
            message_keys: structure
                .sender_message_keys
                .into_iter()
                .map(|key| {
                    Ok(SenderMessageKey {
                        iteration: key.iteration.unwrap_or(0),
                        seed: required(key.seed, "sender message seed")?,
                    })
                })
                .collect::<Result<_, Error>>()?,
        })
    }
}

/// The sender key chains of one (group, sender) pair, newest first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SenderKeyRecord {
    pub(crate) states: Vec<SenderKeyState>,
}

impl SenderKeyRecord {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.states.is_empty()
    }

    fn state_by_id(&mut self, key_id: u32) -> Option<&mut SenderKeyState> {
        self.states.iter_mut().find(|s| s.key_id == key_id)
    }

    /// Adds another member's chain in front, dropping the oldest beyond the
    /// limit. Like Go, an already known key id is not replaced: the newest
    /// copy wins lookups.
    fn add_state(&mut self, state: SenderKeyState) {
        self.states.insert(0, state);
        self.states.truncate(MAX_STATES);
    }

    /// `SenderKeyRecordStructure` bytes, for storage.
    pub fn serialize(&self) -> Vec<u8> {
        proto::SenderKeyRecordStructure {
            sender_key_states: self.states.iter().map(SenderKeyState::to_proto).collect(),
        }
        .encode_to_vec()
    }

    pub fn deserialize(bytes: &[u8]) -> Result<Self, Error> {
        let structure = proto::SenderKeyRecordStructure::decode(bytes).map_err(record_error)?;
        Ok(Self {
            states: structure
                .sender_key_states
                .into_iter()
                .map(SenderKeyState::from_proto)
                .collect::<Result<_, Error>>()?,
        })
    }
}

/// Our distribution message for a group (`GroupSessionBuilder.Create`),
/// creating our sender key first if we have none. Send it to every member
/// device inside a pairwise message before the first group message.
pub fn create_distribution_message(
    store: &mut impl SignalStore,
    name: &SenderKeyName,
) -> Result<Vec<u8>, Error> {
    let record = match store.load_sender_key(name) {
        Some(record) if !record.is_empty() => record,
        _ => {
            let mut seed = vec![0u8; 32];
            rand::fill(seed.as_mut_slice());
            let signing = KeyPair::generate();
            let record = SenderKeyRecord {
                states: vec![SenderKeyState {
                    // Go draws any u32; 31 bits keep the id positive for
                    // clients that read it as a signed int.
                    key_id: rand::random::<u32>() >> 1,
                    chain_key: SenderChainKey { iteration: 0, seed },
                    signing_public: signing.public,
                    signing_private: Some(signing.private),
                    message_keys: Vec::new(),
                }],
            };
            store.store_sender_key(name, &record);
            record
        }
    };
    let state = &record.states[0];
    Ok(SenderKeyDistributionMessage {
        version: CURRENT_VERSION,
        id: state.key_id,
        iteration: state.chain_key.iteration,
        chain_key: state.chain_key.seed.clone(),
        signing_key: state.signing_public,
    }
    .serialize())
}

/// Stores a member's sender key from its distribution message
/// (`GroupSessionBuilder.Process`).
pub fn process_distribution_message(
    store: &mut impl SignalStore,
    name: &SenderKeyName,
    skdm: &[u8],
) -> Result<(), Error> {
    let message = SenderKeyDistributionMessage::parse(skdm)?;
    let mut record = store.load_sender_key(name).unwrap_or_default();
    record.add_state(SenderKeyState {
        key_id: message.id,
        chain_key: SenderChainKey {
            iteration: message.iteration,
            seed: message.chain_key,
        },
        signing_public: message.signing_key,
        signing_private: None,
        message_keys: Vec::new(),
    });
    store.store_sender_key(name, &record);
    Ok(())
}

/// Encrypts a group message with our sender key (`GroupCipher.Encrypt`);
/// `name` is the group and our own address. The caller adds WhatsApp's
/// padding beforehand.
pub fn encrypt(
    store: &mut impl SignalStore,
    name: &SenderKeyName,
    plaintext: &[u8],
) -> Result<Vec<u8>, Error> {
    let mut record = store.load_sender_key(name).ok_or(Error::NoSenderKey)?;
    let state = record.states.first_mut().ok_or(Error::NoSenderKey)?;
    let signing_private = state
        .signing_private
        .ok_or_else(|| Error::InvalidKey("no private signing key for this sender key".into()))?;

    let key = state.chain_key.message_key();
    let (iv, cipher_key) = key.derive();
    let ciphertext = aes_cbc_encrypt(&cipher_key, &iv, plaintext);
    let message = SenderKeyMessage::new(state.key_id, key.iteration, ciphertext, &signing_private);
    state.chain_key = state.chain_key.next();

    store.store_sender_key(name, &record);
    Ok(message.serialized().to_vec())
}

/// Decrypts a group message ("skmsg") from the sender in `name`
/// (`GroupCipher.Decrypt`).
pub fn decrypt(
    store: &mut impl SignalStore,
    name: &SenderKeyName,
    message: &[u8],
) -> Result<Vec<u8>, Error> {
    let message = SenderKeyMessage::parse(message)?;
    let mut record = store
        .load_sender_key(name)
        .filter(|record| !record.is_empty())
        .ok_or(Error::NoSenderKey)?;
    let state = record
        .state_by_id(message.key_id)
        .ok_or(Error::NoSenderKeyState(message.key_id))?;
    if !message.verify_signature(&state.signing_public) {
        return Err(Error::InvalidSignature);
    }
    let key = state.message_key_for(message.iteration)?;
    let (iv, cipher_key) = key.derive();
    let plaintext = aes_cbc_decrypt(&cipher_key, &iv, &message.ciphertext)?;
    store.store_sender_key(name, &record);
    Ok(plaintext)
}
