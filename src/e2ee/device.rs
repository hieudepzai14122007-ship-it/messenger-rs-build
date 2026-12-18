//! Making a new device's keys, and the [`DeviceStore`] as the Signal code's store.

use super::signal::{
    self, IdentityKeyPair, KeyPair, PreKeyRecord, ProtocolAddress, PublicKey, SenderKeyName,
    SenderKeyRecord, SessionRecord, SignalStore, SignedPreKeyRecord,
};
use super::store::{DeviceKeys, DeviceStore};

/// One signed prekey per device, made with it; its id is always 1.
const SIGNED_PRE_KEY_ID: u32 = 1;

impl DeviceKeys {
    /// Fresh keys for a new install (whatsmeow `NewDevice`).
    pub fn generate() -> Self {
        let mut noise_private = [0u8; 32];
        rand::fill(&mut noise_private);
        let identity = IdentityKeyPair::generate();
        let signed = SignedPreKeyRecord::generate(&identity, SIGNED_PRE_KEY_ID);
        Self {
            noise_private,
            identity_private: identity.private,
            identity_public: identity.public,
            registration_id: signal::generate_registration_id(),
            signed_pre_key_id: signed.id,
            signed_pre_key_private: signed.key_pair.private,
            signed_pre_key_public: signed.key_pair.public,
            signed_pre_key_signature: signed.signature,
            device_uuid: uuid::Uuid::new_v4().to_string(),
        }
    }

    pub fn identity(&self) -> IdentityKeyPair {
        IdentityKeyPair {
            public: self.identity_public,
            private: self.identity_private,
        }
    }
}

impl DeviceStore {
    /// Make sure `count` prekeys wait for upload; returns them as `(id, public key)`.
    pub fn pre_keys_to_upload(&mut self, count: usize) -> Vec<(u32, [u8; 32])> {
        let mut pending: Vec<(u32, [u8; 32])> = self
            .pending_pre_key_ids()
            .into_iter()
            .filter_map(|id| {
                let record = PreKeyRecord::deserialize(self.pre_keys.get(&id)?).ok()?;
                Some((id, record.key_pair.public))
            })
            .take(count)
            .collect();
        while pending.len() < count {
            let id = self.take_pre_key_id();
            let record = PreKeyRecord::generate(id);
            self.pre_keys.insert(id, record.serialize());
            pending.push((id, record.key_pair.public));
        }
        pending
    }

    /// After a successful upload: these are now on the server.
    pub fn mark_uploaded(&mut self, uploaded: &[(u32, [u8; 32])]) {
        if let Some(max) = uploaded.iter().map(|(id, _)| *id).max() {
            self.uploaded_pre_key_id = self.uploaded_pre_key_id.max(max);
        }
    }

    pub fn has_session(&self, address: &ProtocolAddress) -> bool {
        self.sessions.contains_key(&address.to_string())
    }

    /// Forget a device's identity key, to accept the new one it presents
    /// (reinstalled app) instead of refusing its keys (whatsmeow
    /// `clearUntrustedIdentity`).
    pub fn forget_identity(&mut self, address: &ProtocolAddress) {
        self.identities.remove(&address.to_string());
    }
}

impl SignalStore for DeviceStore {
    fn identity_key_pair(&self) -> IdentityKeyPair {
        self.keys.identity()
    }

    fn local_registration_id(&self) -> u32 {
        self.keys.registration_id
    }

    /// Trust on first use, then only the same key (libsignal-go's behaviour).
    fn is_trusted_identity(&self, address: &ProtocolAddress, identity: &PublicKey) -> bool {
        match self.identities.get(&address.to_string()) {
            None => true,
            Some(known) => known.as_slice() == identity.as_slice(),
        }
    }

    fn save_identity(&mut self, address: &ProtocolAddress, identity: &PublicKey) {
        self.identities
            .insert(address.to_string(), identity.to_vec());
    }

    fn load_session(&self, address: &ProtocolAddress) -> Option<SessionRecord> {
        SessionRecord::deserialize(self.sessions.get(&address.to_string())?).ok()
    }

    fn store_session(&mut self, address: &ProtocolAddress, record: &SessionRecord) {
        self.sessions
            .insert(address.to_string(), record.serialize());
    }

    fn load_pre_key(&self, id: u32) -> Option<PreKeyRecord> {
        PreKeyRecord::deserialize(self.pre_keys.get(&id)?).ok()
    }

    fn remove_pre_key(&mut self, id: u32) {
        self.pre_keys.remove(&id);
    }

    fn load_signed_pre_key(&self, id: u32) -> Option<SignedPreKeyRecord> {
        (id == self.keys.signed_pre_key_id).then(|| SignedPreKeyRecord {
            id,
            key_pair: KeyPair::from_private(self.keys.signed_pre_key_private),
            signature: self.keys.signed_pre_key_signature,
            timestamp: 0,
        })
    }

    fn load_sender_key(&self, name: &SenderKeyName) -> Option<SenderKeyRecord> {
        let id = DeviceStore::sender_key_id(&name.group_id, &name.sender.to_string());
        SenderKeyRecord::deserialize(self.sender_keys.get(&id)?).ok()
    }

    fn store_sender_key(&mut self, name: &SenderKeyName, record: &SenderKeyRecord) {
        let id = DeviceStore::sender_key_id(&name.group_id, &name.sender.to_string());
        self.sender_keys.insert(id, record.serialize());
    }
}

/// The store, except that sessions are not kept: for prekey messages the
/// sender marks `state="false"` (whatsmeow `sessionlessSignalStore`).
pub struct Sessionless<'a>(pub &'a mut DeviceStore);

impl SignalStore for Sessionless<'_> {
    fn identity_key_pair(&self) -> IdentityKeyPair {
        self.0.identity_key_pair()
    }

    fn local_registration_id(&self) -> u32 {
        self.0.local_registration_id()
    }

    fn is_trusted_identity(&self, address: &ProtocolAddress, identity: &PublicKey) -> bool {
        self.0.is_trusted_identity(address, identity)
    }

    fn save_identity(&mut self, address: &ProtocolAddress, identity: &PublicKey) {
        self.0.save_identity(address, identity);
    }

    fn load_session(&self, address: &ProtocolAddress) -> Option<SessionRecord> {
        self.0.load_session(address)
    }

    fn store_session(&mut self, _: &ProtocolAddress, _: &SessionRecord) {}

    fn load_pre_key(&self, id: u32) -> Option<PreKeyRecord> {
        self.0.load_pre_key(id)
    }

    fn remove_pre_key(&mut self, id: u32) {
        self.0.remove_pre_key(id);
    }

    fn load_signed_pre_key(&self, id: u32) -> Option<SignedPreKeyRecord> {
        self.0.load_signed_pre_key(id)
    }

    fn load_sender_key(&self, name: &SenderKeyName) -> Option<SenderKeyRecord> {
        self.0.load_sender_key(name)
    }

    fn store_sender_key(&mut self, name: &SenderKeyName, record: &SenderKeyRecord) {
        self.0.store_sender_key(name, record);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::e2ee::signal::{
        Ciphertext, PreKeyBundle, decrypt_prekey, decrypt_whisper, encrypt, process_prekey_bundle,
        verify_signature,
    };

    #[test]
    fn generated_keys_are_consistent() {
        let keys = DeviceKeys::generate();
        let mut serialized = vec![signal::DJB_TYPE];
        serialized.extend_from_slice(&keys.signed_pre_key_public);
        assert!(verify_signature(
            &keys.identity_public,
            &serialized,
            &keys.signed_pre_key_signature
        ));
        assert_eq!(
            KeyPair::from_private(keys.identity_private).public,
            keys.identity_public
        );
        assert_ne!(keys.noise_private, [0; 32]);
        assert!(uuid::Uuid::parse_str(&keys.device_uuid).is_ok());
    }

    #[test]
    fn pre_keys_are_generated_once_and_tracked() {
        let mut s = DeviceStore::new("1", DeviceKeys::generate());
        let first = s.pre_keys_to_upload(3);
        assert_eq!(first.iter().map(|k| k.0).collect::<Vec<_>>(), [1, 2, 3]);
        // Not uploaded yet: the same keys come back.
        assert_eq!(s.pre_keys_to_upload(3), first);
        s.mark_uploaded(&first);
        let next = s.pre_keys_to_upload(2);
        assert_eq!(next.iter().map(|k| k.0).collect::<Vec<_>>(), [4, 5]);
        assert_eq!(s.uploaded_pre_key_count(), 3);
    }

    /// Two devices backed by DeviceStore talk through a JSON round trip of
    /// each store after every step, as the app persists them.
    #[test]
    fn sessions_survive_persistence() {
        let mut alice = DeviceStore::new("100", DeviceKeys::generate());
        let mut bob = DeviceStore::new("200", DeviceKeys::generate());
        let (pre_id, pre_pub) = bob.pre_keys_to_upload(1)[0];
        let bob_addr = ProtocolAddress::new("200", 0);
        let alice_addr = ProtocolAddress::new("100", 7);
        let bundle = PreKeyBundle {
            registration_id: bob.keys.registration_id,
            device_id: 0,
            pre_key: Some((pre_id, pre_pub)),
            signed_pre_key_id: bob.keys.signed_pre_key_id,
            signed_pre_key: bob.keys.signed_pre_key_public,
            signed_pre_key_signature: bob.keys.signed_pre_key_signature,
            identity_key: bob.keys.identity_public,
        };
        process_prekey_bundle(&mut alice, &bob_addr, &bundle).unwrap();
        let reload = |s: &DeviceStore| DeviceStore::from_json(&s.to_json()).unwrap();
        alice = reload(&alice);

        let Ciphertext::PreKey(first) = encrypt(&mut alice, &bob_addr, b"hi bob").unwrap() else {
            panic!("first message must carry the prekey")
        };
        assert_eq!(
            decrypt_prekey(&mut bob, &alice_addr, &first).unwrap(),
            b"hi bob"
        );
        assert!(
            !bob.pre_keys.contains_key(&pre_id),
            "one-time prekey is used up"
        );
        bob = reload(&bob);

        let reply = encrypt(&mut bob, &alice_addr, b"hi alice").unwrap();
        alice = reload(&alice);
        assert_eq!(
            decrypt_whisper(&mut alice, &bob_addr, reply.bytes()).unwrap(),
            b"hi alice"
        );
        let Ciphertext::Whisper(next) = encrypt(&mut alice, &bob_addr, b"again").unwrap() else {
            panic!("after a reply, plain messages")
        };
        bob = reload(&bob);
        assert_eq!(
            decrypt_whisper(&mut bob, &alice_addr, &next).unwrap(),
            b"again"
        );
        assert!(bob.has_session(&alice_addr));
    }
}
