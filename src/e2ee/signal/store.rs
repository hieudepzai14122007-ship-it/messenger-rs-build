//! Where Signal keeps its keys and sessions, and an in-memory implementation.
//!
//! Ported from `state/store/` and `groups/state/store/` of
//! libsignal-protocol-go (GPL-3.0), merged into one synchronous trait: the
//! caller decides how and when records reach the disk.

use std::collections::HashMap;

use super::curve::PublicKey;
use super::group::SenderKeyRecord;
use super::keys::{
    IdentityKeyPair, PreKeyRecord, ProtocolAddress, SenderKeyName, SignedPreKeyRecord,
};
use super::state::SessionRecord;

/// Storage for one local device. Records are handed over by value; the
/// operations store them back only when they succeed, so a failed decryption
/// never corrupts a session.
pub trait SignalStore {
    fn identity_key_pair(&self) -> IdentityKeyPair;
    fn local_registration_id(&self) -> u32;
    /// Whether `identity` may be used for `address`. Trust on first use: a
    /// device we never saw is trusted, a known device must keep its key.
    fn is_trusted_identity(&self, address: &ProtocolAddress, identity: &PublicKey) -> bool;
    fn save_identity(&mut self, address: &ProtocolAddress, identity: &PublicKey);
    fn load_session(&self, address: &ProtocolAddress) -> Option<SessionRecord>;
    fn store_session(&mut self, address: &ProtocolAddress, record: &SessionRecord);
    fn load_pre_key(&self, id: u32) -> Option<PreKeyRecord>;
    fn remove_pre_key(&mut self, id: u32);
    fn load_signed_pre_key(&self, id: u32) -> Option<SignedPreKeyRecord>;
    fn load_sender_key(&self, name: &SenderKeyName) -> Option<SenderKeyRecord>;
    fn store_sender_key(&mut self, name: &SenderKeyName, record: &SenderKeyRecord);
}

/// A [`SignalStore`] in memory. Sessions and sender keys are kept serialized,
/// like a database would keep them, so every use goes through the record
/// formats.
pub struct InMemoryStore {
    identity: IdentityKeyPair,
    registration_id: u32,
    identities: HashMap<ProtocolAddress, PublicKey>,
    sessions: HashMap<ProtocolAddress, Vec<u8>>,
    pre_keys: HashMap<u32, PreKeyRecord>,
    signed_pre_keys: HashMap<u32, SignedPreKeyRecord>,
    sender_keys: HashMap<SenderKeyName, Vec<u8>>,
}

impl InMemoryStore {
    pub fn new(identity: IdentityKeyPair, registration_id: u32) -> Self {
        Self {
            identity,
            registration_id,
            identities: HashMap::new(),
            sessions: HashMap::new(),
            pre_keys: HashMap::new(),
            signed_pre_keys: HashMap::new(),
            sender_keys: HashMap::new(),
        }
    }

    pub fn add_pre_key(&mut self, record: PreKeyRecord) {
        self.pre_keys.insert(record.id, record);
    }

    pub fn add_signed_pre_key(&mut self, record: SignedPreKeyRecord) {
        self.signed_pre_keys.insert(record.id, record);
    }

    pub fn has_pre_key(&self, id: u32) -> bool {
        self.pre_keys.contains_key(&id)
    }

    /// The identity key last saved for `address`.
    pub fn identity(&self, address: &ProtocolAddress) -> Option<PublicKey> {
        self.identities.get(address).copied()
    }

    /// Forgets the identity of `address`, so a changed key is accepted next
    /// time (what whatsmeow's `clearUntrustedIdentity` does).
    pub fn forget_identity(&mut self, address: &ProtocolAddress) {
        self.identities.remove(address);
    }

    pub fn delete_session(&mut self, address: &ProtocolAddress) {
        self.sessions.remove(address);
    }
}

impl SignalStore for InMemoryStore {
    fn identity_key_pair(&self) -> IdentityKeyPair {
        self.identity.clone()
    }

    fn local_registration_id(&self) -> u32 {
        self.registration_id
    }

    fn is_trusted_identity(&self, address: &ProtocolAddress, identity: &PublicKey) -> bool {
        self.identities
            .get(address)
            .is_none_or(|known| known == identity)
    }

    fn save_identity(&mut self, address: &ProtocolAddress, identity: &PublicKey) {
        self.identities.insert(address.clone(), *identity);
    }

    fn load_session(&self, address: &ProtocolAddress) -> Option<SessionRecord> {
        let bytes = self.sessions.get(address)?;
        // Only records this store serialized are in it, so this cannot fail
        // short of a bug; a broken record reads as no session.
        SessionRecord::deserialize(bytes).ok()
    }

    fn store_session(&mut self, address: &ProtocolAddress, record: &SessionRecord) {
        self.sessions.insert(address.clone(), record.serialize());
    }

    fn load_pre_key(&self, id: u32) -> Option<PreKeyRecord> {
        self.pre_keys.get(&id).cloned()
    }

    fn remove_pre_key(&mut self, id: u32) {
        self.pre_keys.remove(&id);
    }

    fn load_signed_pre_key(&self, id: u32) -> Option<SignedPreKeyRecord> {
        self.signed_pre_keys.get(&id).cloned()
    }

    fn load_sender_key(&self, name: &SenderKeyName) -> Option<SenderKeyRecord> {
        let bytes = self.sender_keys.get(name)?;
        SenderKeyRecord::deserialize(bytes).ok()
    }

    fn store_sender_key(&mut self, name: &SenderKeyName, record: &SenderKeyRecord) {
        self.sender_keys.insert(name.clone(), record.serialize());
    }
}
