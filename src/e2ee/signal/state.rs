//! Session state and session records: what one device knows about its
//! double ratchet with another device, and the archive of older sessions.
//!
//! Ported from `state/record/` (SessionRecord, SessionState, ChainState,
//! PendingPreKeyState) of libsignal-protocol-go (GPL-3.0). The Go code
//! persists these as JSON; here they persist as the `SessionStructure` /
//! `RecordStructure` protobufs of LocalStorageProtocol.proto, like the other
//! libsignal implementations.

use prost::Message;

use super::Error;
use super::curve::{KeyPair, PublicKey, deserialize_public_key, serialize_public_key};
use super::keys::{record_error, required};
use super::proto::{self, session_structure};
use super::ratchet::{ChainKey, MessageKeys};

/// Skipped message keys kept per receiving chain (`maxMessageKeys`).
pub const MAX_MESSAGE_KEYS: usize = 2000;
/// Receiving chains kept per session state (`maxReceiverChains`).
pub const MAX_RECEIVER_CHAINS: usize = 5;
/// Archived session states kept per record (`archivedStatesMaxLength`).
pub const MAX_ARCHIVED_STATES: usize = 40;

/// Our sending chain: our current ratchet key pair and chain key.
#[derive(Clone)]
pub(crate) struct SenderChain {
    pub ratchet_key: KeyPair,
    pub chain_key: ChainKey,
}

/// A receiving chain: their ratchet key, the chain key, and the keys of
/// messages skipped on this chain.
#[derive(Clone)]
pub(crate) struct ReceiverChain {
    pub ratchet_key: PublicKey,
    pub chain_key: ChainKey,
    pub message_keys: Vec<MessageKeys>,
}

/// What we keep sending in a PreKeySignalMessage until the other side
/// answers ("unacknowledged prekey message").
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PendingPreKey {
    pub pre_key_id: Option<u32>,
    pub signed_pre_key_id: u32,
    pub base_key: PublicKey,
}

/// One double ratchet session with a device.
#[derive(Clone)]
pub(crate) struct SessionState {
    pub version: u8,
    pub local_identity: PublicKey,
    pub remote_identity: PublicKey,
    pub root_key: [u8; 32],
    pub previous_counter: u32,
    /// Missing only in a record written by another implementation for a
    /// session that was never set up.
    pub sender_chain: Option<SenderChain>,
    pub receiver_chains: Vec<ReceiverChain>,
    pub pending_pre_key: Option<PendingPreKey>,
    pub remote_registration_id: u32,
    pub local_registration_id: u32,
    pub needs_refresh: bool,
    /// The base key of whoever started the session: identifies the session
    /// when the same PreKeySignalMessage arrives again.
    pub alice_base_key: Option<PublicKey>,
}

impl SessionState {
    pub fn receiver_chain(&self, ratchet_key: &PublicKey) -> Option<&ReceiverChain> {
        self.receiver_chains
            .iter()
            .find(|c| &c.ratchet_key == ratchet_key)
    }

    pub fn receiver_chain_mut(&mut self, ratchet_key: &PublicKey) -> Option<&mut ReceiverChain> {
        self.receiver_chains
            .iter_mut()
            .find(|c| &c.ratchet_key == ratchet_key)
    }

    /// Adds a receiving chain, dropping the oldest beyond the limit.
    pub fn add_receiver_chain(&mut self, ratchet_key: PublicKey, chain_key: ChainKey) {
        self.receiver_chains.push(ReceiverChain {
            ratchet_key,
            chain_key,
            message_keys: Vec::new(),
        });
        if self.receiver_chains.len() > MAX_RECEIVER_CHAINS {
            self.receiver_chains.remove(0);
        }
    }

    /// Keeps the keys of a skipped message, dropping the oldest beyond the
    /// limit.
    pub fn set_message_keys(&mut self, ratchet_key: &PublicKey, keys: MessageKeys) {
        if let Some(chain) = self.receiver_chain_mut(ratchet_key) {
            chain.message_keys.push(keys);
            if chain.message_keys.len() > MAX_MESSAGE_KEYS {
                chain.message_keys.remove(0);
            }
        }
    }

    /// Takes the keys of a skipped message out, if we still have them.
    pub fn remove_message_keys(
        &mut self,
        ratchet_key: &PublicKey,
        counter: u32,
    ) -> Option<MessageKeys> {
        let chain = self.receiver_chain_mut(ratchet_key)?;
        let position = chain.message_keys.iter().position(|k| k.index == counter)?;
        Some(chain.message_keys.remove(position))
    }

    pub fn set_receiver_chain_key(&mut self, ratchet_key: &PublicKey, chain_key: ChainKey) {
        if let Some(chain) = self.receiver_chain_mut(ratchet_key) {
            chain.chain_key = chain_key;
        }
    }

    fn to_proto(&self) -> proto::SessionStructure {
        proto::SessionStructure {
            session_version: Some(u32::from(self.version)),
            local_identity_public: Some(serialize_public_key(&self.local_identity).to_vec()),
            remote_identity_public: Some(serialize_public_key(&self.remote_identity).to_vec()),
            root_key: Some(self.root_key.to_vec()),
            previous_counter: Some(self.previous_counter),
            sender_chain: self
                .sender_chain
                .as_ref()
                .map(|chain| session_structure::Chain {
                    sender_ratchet_key: Some(chain.ratchet_key.serialized_public().to_vec()),
                    sender_ratchet_key_private: Some(chain.ratchet_key.private.to_vec()),
                    chain_key: Some(chain_key_to_proto(&chain.chain_key)),
                    message_keys: Vec::new(),
                }),
            receiver_chains: self
                .receiver_chains
                .iter()
                .map(|chain| session_structure::Chain {
                    sender_ratchet_key: Some(serialize_public_key(&chain.ratchet_key).to_vec()),
                    sender_ratchet_key_private: None,
                    chain_key: Some(chain_key_to_proto(&chain.chain_key)),
                    message_keys: chain
                        .message_keys
                        .iter()
                        .map(|keys| session_structure::chain::MessageKey {
                            index: Some(keys.index),
                            cipher_key: Some(keys.cipher_key.to_vec()),
                            mac_key: Some(keys.mac_key.to_vec()),
                            iv: Some(keys.iv.to_vec()),
                        })
                        .collect(),
                })
                .collect(),
            pending_key_exchange: None,
            pending_pre_key: self.pending_pre_key.as_ref().map(|pending| {
                session_structure::PendingPreKey {
                    pre_key_id: pending.pre_key_id,
                    // The .proto field is int32; the bits are kept as they are.
                    signed_pre_key_id: Some(pending.signed_pre_key_id as i32),
                    base_key: Some(serialize_public_key(&pending.base_key).to_vec()),
                }
            }),
            remote_registration_id: Some(self.remote_registration_id),
            local_registration_id: Some(self.local_registration_id),
            needs_refresh: Some(self.needs_refresh),
            alice_base_key: self
                .alice_base_key
                .map(|key| serialize_public_key(&key).to_vec()),
        }
    }

    fn from_proto(structure: proto::SessionStructure) -> Result<Self, Error> {
        let sender_chain = match structure.sender_chain {
            None => None,
            Some(chain) => {
                let public = deserialize_public_key(&required(
                    chain.sender_ratchet_key,
                    "sender ratchet key",
                )?)?;
                let private = bytes32(
                    required(
                        chain.sender_ratchet_key_private,
                        "sender ratchet private key",
                    )?,
                    "sender ratchet private key",
                )?;
                Some(SenderChain {
                    ratchet_key: KeyPair { private, public },
                    chain_key: chain_key_from_proto(chain.chain_key)?,
                })
            }
        };
        let receiver_chains = structure
            .receiver_chains
            .into_iter()
            .map(|chain| {
                Ok(ReceiverChain {
                    ratchet_key: deserialize_public_key(&required(
                        chain.sender_ratchet_key,
                        "receiver ratchet key",
                    )?)?,
                    chain_key: chain_key_from_proto(chain.chain_key)?,
                    message_keys: chain
                        .message_keys
                        .into_iter()
                        .map(|keys| {
                            Ok(MessageKeys {
                                cipher_key: bytes32(
                                    required(keys.cipher_key, "cipher key")?,
                                    "cipher key",
                                )?,
                                mac_key: bytes32(required(keys.mac_key, "mac key")?, "mac key")?,
                                iv: required(keys.iv, "iv")?.try_into().map_err(|_| {
                                    Error::InvalidRecord("iv is not 16 bytes".into())
                                })?,
                                index: keys.index.unwrap_or(0),
                            })
                        })
                        .collect::<Result<_, Error>>()?,
                })
            })
            .collect::<Result<_, Error>>()?;
        let pending_pre_key = match structure.pending_pre_key {
            None => None,
            Some(pending) => Some(PendingPreKey {
                pre_key_id: pending.pre_key_id,
                signed_pre_key_id: pending.signed_pre_key_id.unwrap_or(0) as u32,
                base_key: deserialize_public_key(&required(pending.base_key, "pending base key")?)?,
            }),
        };
        let version = structure.session_version.unwrap_or(0);
        Ok(Self {
            version: u8::try_from(version)
                .map_err(|_| Error::InvalidRecord(format!("session version {version}")))?,
            local_identity: deserialize_public_key(&required(
                structure.local_identity_public,
                "local identity",
            )?)?,
            remote_identity: deserialize_public_key(&required(
                structure.remote_identity_public,
                "remote identity",
            )?)?,
            root_key: bytes32(required(structure.root_key, "root key")?, "root key")?,
            previous_counter: structure.previous_counter.unwrap_or(0),
            sender_chain,
            receiver_chains,
            pending_pre_key,
            remote_registration_id: structure.remote_registration_id.unwrap_or(0),
            local_registration_id: structure.local_registration_id.unwrap_or(0),
            needs_refresh: structure.needs_refresh.unwrap_or(false),
            alice_base_key: structure
                .alice_base_key
                .map(|key| deserialize_public_key(&key))
                .transpose()?,
        })
    }
}

fn bytes32(bytes: Vec<u8>, what: &str) -> Result<[u8; 32], Error> {
    bytes
        .try_into()
        .map_err(|_| Error::InvalidRecord(format!("{what} is not 32 bytes")))
}

fn chain_key_to_proto(chain_key: &ChainKey) -> session_structure::chain::ChainKey {
    session_structure::chain::ChainKey {
        index: Some(chain_key.index),
        key: Some(chain_key.key.to_vec()),
    }
}

fn chain_key_from_proto(
    chain_key: Option<session_structure::chain::ChainKey>,
) -> Result<ChainKey, Error> {
    let chain_key = required(chain_key, "chain key")?;
    Ok(ChainKey {
        key: bytes32(required(chain_key.key, "chain key")?, "chain key")?,
        index: chain_key.index.unwrap_or(0),
    })
}

/// Everything we know about the sessions with one device: the current session
/// and up to 40 archived ones, which still decrypt late messages.
#[derive(Clone, Default)]
pub struct SessionRecord {
    pub(crate) current: Option<SessionState>,
    pub(crate) previous: Vec<SessionState>,
}

impl SessionRecord {
    /// An empty record ("fresh" in Go).
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether there is a set-up session to encrypt with.
    pub fn has_current_session(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|state| state.sender_chain.is_some())
    }

    /// The registration id of the remote device in the current session.
    pub fn remote_registration_id(&self) -> Option<u32> {
        self.current.as_ref().map(|s| s.remote_registration_id)
    }

    /// Our registration id as recorded in the current session.
    pub fn local_registration_id(&self) -> Option<u32> {
        self.current.as_ref().map(|s| s.local_registration_id)
    }

    /// The identity key of the remote device in the current session.
    pub fn remote_identity_key(&self) -> Option<PublicKey> {
        self.current.as_ref().map(|s| s.remote_identity)
    }

    /// The protocol version of the current session.
    pub fn session_version(&self) -> Option<u8> {
        self.current.as_ref().map(|s| s.version)
    }

    /// Number of archived session states.
    pub fn previous_session_count(&self) -> usize {
        self.previous.len()
    }

    /// Whether the current session still sends PreKeySignalMessages.
    pub fn has_unacknowledged_pre_key_message(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|s| s.pending_pre_key.is_some())
    }

    /// Whether a session started with `base_key` exists, current or archived.
    pub(crate) fn has_session_state(&self, version: u8, base_key: &PublicKey) -> bool {
        self.current
            .iter()
            .chain(&self.previous)
            .any(|s| s.version == version && s.alice_base_key.as_ref() == Some(base_key))
    }

    /// Makes `state` current, archiving the current one first.
    pub(crate) fn promote_state(&mut self, state: SessionState) {
        self.archive_current_state();
        self.current = Some(state);
    }

    /// Moves the current session (if any) to the front of the archive. The
    /// next message to this device will need a new session.
    pub fn archive_current_state(&mut self) {
        if let Some(current) = self.current.take() {
            self.previous.insert(0, current);
            self.previous.truncate(MAX_ARCHIVED_STATES);
        }
    }

    /// `RecordStructure` bytes, for storage.
    pub fn serialize(&self) -> Vec<u8> {
        proto::RecordStructure {
            current_session: self.current.as_ref().map(SessionState::to_proto),
            previous_sessions: self.previous.iter().map(SessionState::to_proto).collect(),
        }
        .encode_to_vec()
    }

    pub fn deserialize(bytes: &[u8]) -> Result<Self, Error> {
        let structure = proto::RecordStructure::decode(bytes).map_err(record_error)?;
        let current = match structure.current_session {
            // Other libsignals write an empty current session for a fresh
            // record: that is no session.
            Some(session) if session != proto::SessionStructure::default() => {
                Some(SessionState::from_proto(session)?)
            }
            _ => None,
        };
        let previous = structure
            .previous_sessions
            .into_iter()
            .map(SessionState::from_proto)
            .collect::<Result<_, Error>>()?;
        Ok(Self { current, previous })
    }
}

impl std::fmt::Debug for SessionRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionRecord")
            .field("has_current_session", &self.has_current_session())
            .field("previous_sessions", &self.previous.len())
            .finish()
    }
}
