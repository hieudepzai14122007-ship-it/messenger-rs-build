//! End-to-end tests of the Signal port: two or three devices with their own
//! stores talk through the public API, the way two WhatsApp clients would.
//!
//! The scenarios follow the session and group tests of
//! libsignal-protocol-go (GPL-3.0), the code this module is ported from, plus
//! the edge cases Go leaves untested (malformed input, bounded key caches).

use super::*;

/// One device: its store and the keys it would upload to the server.
struct Device {
    store: InMemoryStore,
    address: ProtocolAddress,
    identity: IdentityKeyPair,
    registration_id: u32,
    signed_pre_key: SignedPreKeyRecord,
    next_pre_key_id: u32,
}

impl Device {
    fn new(name: &str) -> Self {
        let identity = IdentityKeyPair::generate();
        let registration_id = generate_registration_id();
        let mut store = InMemoryStore::new(identity.clone(), registration_id);
        let signed_pre_key = SignedPreKeyRecord::generate(&identity, 1);
        store.add_signed_pre_key(signed_pre_key.clone());
        Self {
            store,
            address: ProtocolAddress::new(name, 1),
            identity,
            registration_id,
            signed_pre_key,
            next_pre_key_id: 1,
        }
    }

    /// What the server would return for this device, consuming a one-time
    /// prekey when `one_time` is set.
    fn bundle(&mut self, one_time: bool) -> PreKeyBundle {
        let pre_key = one_time.then(|| {
            let record = PreKeyRecord::generate(self.next_pre_key_id);
            self.next_pre_key_id += 1;
            self.store.add_pre_key(record.clone());
            (record.id, record.key_pair.public)
        });
        PreKeyBundle {
            registration_id: self.registration_id,
            device_id: self.address.device_id,
            pre_key,
            signed_pre_key_id: self.signed_pre_key.id,
            signed_pre_key: self.signed_pre_key.key_pair.public,
            signed_pre_key_signature: self.signed_pre_key.signature,
            identity_key: self.identity.public,
        }
    }

    fn send(&mut self, to: &Device, plaintext: &[u8]) -> Ciphertext {
        encrypt(&mut self.store, &to.address, plaintext).expect("encrypt")
    }

    fn receive(&mut self, from: &Device, ciphertext: &Ciphertext) -> Result<Vec<u8>, Error> {
        match ciphertext {
            Ciphertext::Whisper(bytes) => decrypt_whisper(&mut self.store, &from.address, bytes),
            Ciphertext::PreKey(bytes) => decrypt_prekey(&mut self.store, &from.address, bytes),
        }
    }

    fn session(&self, with: &Device) -> SessionRecord {
        self.store.load_session(&with.address).expect("session")
    }

    /// Exchanges one message each way so both sides send plain "msg" after.
    fn handshake(&mut self, other: &mut Device, one_time: bool) {
        let bundle = other.bundle(one_time);
        process_prekey_bundle(&mut self.store, &other.address, &bundle).unwrap();
        let hello = self.send(other, b"hello");
        assert!(matches!(hello, Ciphertext::PreKey(_)));
        assert_eq!(other.receive(self, &hello).unwrap(), b"hello");
        let reply = other.send(self, b"hi");
        assert!(matches!(reply, Ciphertext::Whisper(_)));
        assert_eq!(self.receive(other, &reply).unwrap(), b"hi");
    }
}

fn text(i: usize) -> Vec<u8> {
    format!("message number {i}").into_bytes().repeat(1 + i % 5)
}

fn check_session_setup(one_time: bool) {
    let mut alice = Device::new("alice");
    let mut bob = Device::new("bob");
    let bundle = bob.bundle(one_time);
    process_prekey_bundle(&mut alice.store, &bob.address, &bundle).unwrap();

    let record = alice.session(&bob);
    assert!(record.has_current_session());
    assert!(record.has_unacknowledged_pre_key_message());
    assert_eq!(record.remote_registration_id(), Some(bob.registration_id));
    assert_eq!(record.remote_identity_key(), Some(bob.identity.public));
    assert_eq!(
        alice.store.identity(&bob.address),
        Some(bob.identity.public)
    );

    // Until Bob answers, every message is a prekey message.
    let first: Vec<Ciphertext> = (0..3).map(|i| alice.send(&bob, &text(i))).collect();
    assert!(first.iter().all(|c| matches!(c, Ciphertext::PreKey(_))));
    assert_eq!(first[0].enc_type(), "pkmsg");

    for (i, ciphertext) in first.iter().enumerate() {
        assert_eq!(bob.receive(&alice, ciphertext).unwrap(), text(i));
        if one_time {
            // The one-time prekey is used up by the first message.
            assert!(!bob.store.has_pre_key(1));
        }
    }
    let record = bob.session(&alice);
    assert!(record.has_current_session());
    assert!(!record.has_unacknowledged_pre_key_message());
    assert_eq!(record.remote_registration_id(), Some(alice.registration_id));
    assert_eq!(record.local_registration_id(), Some(bob.registration_id));
    assert_eq!(record.session_version(), Some(3));
    assert_eq!(
        bob.store.identity(&alice.address),
        Some(alice.identity.public)
    );

    // Bob never sends prekey messages.
    let reply = bob.send(&alice, b"reply");
    assert!(matches!(reply, Ciphertext::Whisper(_)));
    assert_eq!(reply.enc_type(), "msg");
    assert_eq!(alice.receive(&bob, &reply).unwrap(), b"reply");

    // Alice heard back: plain messages from now on.
    assert!(!alice.session(&bob).has_unacknowledged_pre_key_message());
    let next = alice.send(&bob, b"next");
    assert!(matches!(next, Ciphertext::Whisper(_)));
    assert_eq!(bob.receive(&alice, &next).unwrap(), b"next");
}

#[test]
fn session_with_one_time_pre_key() {
    check_session_setup(true);
}

#[test]
fn session_without_one_time_pre_key() {
    check_session_setup(false);
}

#[test]
fn long_conversation_both_directions() {
    let mut alice = Device::new("alice");
    let mut bob = Device::new("bob");
    alice.handshake(&mut bob, true);

    let mut n = 0;
    for round in 0..60 {
        // Bursts of different lengths, so some turns ratchet and some do not.
        for _ in 0..(round % 4) {
            let c = alice.send(&bob, &text(n));
            assert!(matches!(c, Ciphertext::Whisper(_)));
            assert_eq!(bob.receive(&alice, &c).unwrap(), text(n));
            n += 1;
        }
        for _ in 0..(round % 3) {
            let c = bob.send(&alice, &text(n));
            assert_eq!(alice.receive(&bob, &c).unwrap(), text(n));
            n += 1;
        }
    }
    assert!(n > 100);
    // Ratcheting never piles up states or chains.
    let record = alice.session(&bob);
    assert_eq!(record.previous_session_count(), 0);
    assert!(record.current.as_ref().unwrap().receiver_chains.len() <= MAX_RECEIVER_CHAINS);
}

#[test]
fn out_of_order_delivery_and_skipped_keys() {
    let mut alice = Device::new("alice");
    let mut bob = Device::new("bob");
    alice.handshake(&mut bob, true);

    // Ten messages on one chain, delivered in a scrambled order.
    let batch: Vec<Ciphertext> = (0..10).map(|i| alice.send(&bob, &text(i))).collect();
    for i in [9, 3, 0, 7, 1, 8, 2, 6, 4, 5] {
        assert_eq!(bob.receive(&alice, &batch[i]).unwrap(), text(i));
    }

    // Messages straddling ratchet steps: Alice's old chain arrives after her
    // new one, and Bob keeps answering in between.
    let old_chain: Vec<Ciphertext> = (10..14).map(|i| alice.send(&bob, &text(i))).collect();
    assert_eq!(bob.receive(&alice, &old_chain[1]).unwrap(), text(11));
    let reply = bob.send(&alice, b"ratchet");
    assert_eq!(alice.receive(&bob, &reply).unwrap(), b"ratchet");
    let new_chain: Vec<Ciphertext> = (14..17).map(|i| alice.send(&bob, &text(i))).collect();
    assert_eq!(bob.receive(&alice, &new_chain[2]).unwrap(), text(16));
    assert_eq!(bob.receive(&alice, &old_chain[3]).unwrap(), text(13));
    assert_eq!(bob.receive(&alice, &new_chain[0]).unwrap(), text(14));
    assert_eq!(bob.receive(&alice, &old_chain[0]).unwrap(), text(10));
    assert_eq!(bob.receive(&alice, &old_chain[2]).unwrap(), text(12));
    assert_eq!(bob.receive(&alice, &new_chain[1]).unwrap(), text(15));

    // Nothing left over.
    let record = bob.session(&alice);
    let state = record.current.as_ref().unwrap();
    assert!(
        state
            .receiver_chains
            .iter()
            .all(|c| c.message_keys.is_empty())
    );
}

#[test]
fn duplicate_messages_are_rejected() {
    let mut alice = Device::new("alice");
    let mut bob = Device::new("bob");

    // A replayed prekey message: the session exists, the key is spent.
    let bundle = bob.bundle(true);
    process_prekey_bundle(&mut alice.store, &bob.address, &bundle).unwrap();
    let hello = alice.send(&bob, b"hello");
    assert_eq!(bob.receive(&alice, &hello).unwrap(), b"hello");
    assert!(matches!(
        bob.receive(&alice, &hello),
        Err(Error::DuplicateMessage)
    ));

    let reply = bob.send(&alice, b"hi");
    assert_eq!(alice.receive(&bob, &reply).unwrap(), b"hi");
    assert!(matches!(
        alice.receive(&bob, &reply),
        Err(Error::DuplicateMessage)
    ));

    // A replayed skipped message.
    let a = alice.send(&bob, b"a");
    let b = alice.send(&bob, b"b");
    assert_eq!(bob.receive(&alice, &b).unwrap(), b"b");
    assert_eq!(bob.receive(&alice, &a).unwrap(), b"a");
    assert!(matches!(
        bob.receive(&alice, &a),
        Err(Error::DuplicateMessage)
    ));
    assert!(matches!(
        bob.receive(&alice, &b),
        Err(Error::DuplicateMessage)
    ));

    // Still working afterwards.
    let c = alice.send(&bob, b"c");
    assert_eq!(bob.receive(&alice, &c).unwrap(), b"c");
}

#[test]
fn tampered_messages_are_rejected_without_side_effects() {
    let mut alice = Device::new("alice");
    let mut bob = Device::new("bob");
    let bundle = bob.bundle(true);
    process_prekey_bundle(&mut alice.store, &bob.address, &bundle).unwrap();

    // A prekey message whose inner MAC is broken sets up nothing and keeps
    // the one-time prekey.
    let hello = alice.send(&bob, b"hello").into_bytes();
    let bad = {
        use prost::Message as _;
        let mut body = proto::PreKeySignalMessage::decode(&hello[1..]).unwrap();
        let inner = body.message.as_mut().unwrap();
        *inner.last_mut().unwrap() ^= 1;
        let mut bad = vec![hello[0]];
        body.encode(&mut bad).unwrap();
        bad
    };
    assert!(matches!(
        decrypt_prekey(&mut bob.store, &alice.address, &bad),
        Err(Error::InvalidMac)
    ));
    assert!(bob.store.has_pre_key(1));
    assert!(bob.store.load_session(&alice.address).is_none());
    assert_eq!(bob.store.identity(&alice.address), None);

    // Nor does a forged identity key get pinned for this new contact.
    let forged = {
        use prost::Message as _;
        let mut body = proto::PreKeySignalMessage::decode(&hello[1..]).unwrap();
        let mallory = IdentityKeyPair::generate();
        body.identity_key = Some(serialize_public_key(&mallory.public).to_vec());
        let mut forged = vec![hello[0]];
        body.encode(&mut forged).unwrap();
        forged
    };
    assert!(matches!(
        decrypt_prekey(&mut bob.store, &alice.address, &forged),
        Err(Error::InvalidMac)
    ));
    assert_eq!(bob.store.identity(&alice.address), None);

    assert_eq!(
        decrypt_prekey(&mut bob.store, &alice.address, &hello).unwrap(),
        b"hello"
    );
    assert_eq!(
        bob.store.identity(&alice.address),
        Some(alice.identity.public)
    );

    let reply = bob.send(&alice, b"hi");
    assert_eq!(alice.receive(&bob, &reply).unwrap(), b"hi");

    let message = alice.send(&bob, b"secret").into_bytes();
    let before = bob.session(&alice).serialize();
    // Wrong MAC, changed ciphertext, changed counter: all fail on the MAC.
    for position in [message.len() - 1, message.len() - 12, 5] {
        let mut bad = message.clone();
        bad[position] ^= 0x40;
        let result = decrypt_whisper(&mut bob.store, &alice.address, &bad);
        assert!(result.is_err(), "byte {position}");
    }
    let mut bad = message.clone();
    *bad.last_mut().unwrap() ^= 1;
    assert!(matches!(
        decrypt_whisper(&mut bob.store, &alice.address, &bad),
        Err(Error::InvalidMac)
    ));
    // The session did not move.
    assert_eq!(bob.session(&alice).serialize(), before);
    assert_eq!(
        decrypt_whisper(&mut bob.store, &alice.address, &message).unwrap(),
        b"secret"
    );
}

#[test]
fn records_round_trip_mid_conversation() {
    let mut alice = Device::new("alice");
    let mut bob = Device::new("bob");
    alice.handshake(&mut bob, true);

    // Leave skipped keys behind on Bob's side and a pending ratchet on Alice's.
    let pending: Vec<Ciphertext> = (0..6).map(|i| alice.send(&bob, &text(i))).collect();
    assert_eq!(bob.receive(&alice, &pending[5]).unwrap(), text(5));
    let reply = bob.send(&alice, b"between");
    assert_eq!(alice.receive(&bob, &reply).unwrap(), b"between");

    fn round_trip(device: &mut Device, other: &ProtocolAddress) {
        let record = device.store.load_session(other).unwrap();
        let bytes = record.serialize();
        let restored = SessionRecord::deserialize(&bytes).unwrap();
        assert_eq!(restored.serialize(), bytes);
        assert!(restored.has_current_session());
        device.store.store_session(other, &restored);
    }
    round_trip(&mut alice, &bob.address);
    round_trip(&mut bob, &alice.address);
    let bob_state = bob.session(&alice);
    let skipped: usize = bob_state
        .current
        .as_ref()
        .unwrap()
        .receiver_chains
        .iter()
        .map(|c| c.message_keys.len())
        .sum();
    assert_eq!(skipped, 5);

    // Late messages still decrypt from the restored skipped keys, and the
    // conversation goes on.
    for i in (0..5).rev() {
        assert_eq!(bob.receive(&alice, &pending[i]).unwrap(), text(i));
    }
    for i in 0..10 {
        let c = bob.send(&alice, &text(i));
        assert_eq!(alice.receive(&bob, &c).unwrap(), text(i));
        let c = alice.send(&bob, &text(i + 10));
        assert_eq!(bob.receive(&alice, &c).unwrap(), text(i + 10));
    }

    // Garbage and truncated records are errors, not panics.
    let bytes = alice.session(&bob).serialize();
    for len in 0..bytes.len() {
        let _ = SessionRecord::deserialize(&bytes[..len]);
    }
    assert!(SessionRecord::deserialize(&[0x0A, 0x05, 0x01]).is_err());
    assert!(
        !SessionRecord::deserialize(&[])
            .unwrap()
            .has_current_session()
    );
}

#[test]
fn new_bundle_archives_the_old_session() {
    let mut alice = Device::new("alice");
    let mut bob = Device::new("bob");
    alice.handshake(&mut bob, true);

    // A message on the old session gets stuck in transit while Alice starts
    // over from a new bundle.
    let late = alice.send(&bob, b"late");
    let bundle = bob.bundle(true);
    process_prekey_bundle(&mut alice.store, &bob.address, &bundle).unwrap();
    assert_eq!(alice.session(&bob).previous_session_count(), 1);
    let fresh = alice.send(&bob, b"fresh");
    assert!(matches!(fresh, Ciphertext::PreKey(_)));

    assert_eq!(bob.receive(&alice, &fresh).unwrap(), b"fresh");
    assert_eq!(bob.session(&alice).previous_session_count(), 1);
    // The archived session still decrypts the late message, and wins.
    assert_eq!(bob.receive(&alice, &late).unwrap(), b"late");
    assert_eq!(bob.session(&alice).previous_session_count(), 1);

    // Both sides settle on whichever session the other used last.
    for i in 0..5 {
        let c = bob.send(&alice, &text(i));
        assert_eq!(alice.receive(&bob, &c).unwrap(), text(i));
        let c = alice.send(&bob, &text(i + 5));
        assert_eq!(bob.receive(&alice, &c).unwrap(), text(i + 5));
    }

    // The archive is bounded.
    for _ in 0..(MAX_ARCHIVED_STATES + 5) {
        let bundle = bob.bundle(false);
        process_prekey_bundle(&mut alice.store, &bob.address, &bundle).unwrap();
    }
    assert_eq!(
        alice.session(&bob).previous_session_count(),
        MAX_ARCHIVED_STATES
    );
    let again = alice.send(&bob, b"again");
    assert_eq!(bob.receive(&alice, &again).unwrap(), b"again");
}

#[test]
fn identity_changes_are_untrusted() {
    let mut alice = Device::new("alice");
    let mut bob = Device::new("bob");
    alice.handshake(&mut bob, true);

    // Bob reinstalls: same address, new identity.
    let mut new_bob = Device::new("bob");
    let bundle = new_bob.bundle(true);
    assert!(matches!(
        process_prekey_bundle(&mut alice.store, &new_bob.address, &bundle),
        Err(Error::UntrustedIdentity(address)) if address == "bob:1"
    ));
    // Nothing changed on Alice's side.
    let c = alice.send(&bob, b"still old bob");
    assert_eq!(bob.receive(&alice, &c).unwrap(), b"still old bob");

    // The new Bob writes first: Alice refuses his prekey message too.
    let alice_bundle = alice.bundle(true);
    process_prekey_bundle(&mut new_bob.store, &alice.address, &alice_bundle).unwrap();
    let hello = new_bob.send(&alice, b"it's me");
    let before = alice.session(&new_bob).serialize();
    assert!(matches!(
        alice.receive(&new_bob, &hello),
        Err(Error::UntrustedIdentity(_))
    ));
    assert_eq!(alice.session(&new_bob).serialize(), before);
    assert!(alice.store.has_pre_key(1));

    // Once the user accepts the change, it goes through.
    alice.store.forget_identity(&new_bob.address);
    assert_eq!(alice.receive(&new_bob, &hello).unwrap(), b"it's me");
    assert_eq!(
        alice.store.identity(&new_bob.address),
        Some(new_bob.identity.public)
    );
    let c = alice.send(&new_bob, b"welcome back");
    assert_eq!(new_bob.receive(&alice, &c).unwrap(), b"welcome back");

    // Sending also checks the identity.
    alice.store.forget_identity(&new_bob.address);
    alice
        .store
        .save_identity(&new_bob.address, &bob.identity.public);
    assert!(matches!(
        encrypt(&mut alice.store, &new_bob.address, b"x"),
        Err(Error::UntrustedIdentity(_))
    ));
}

#[test]
fn bundles_with_bad_signatures_are_rejected() {
    let mut alice = Device::new("alice");
    let mut bob = Device::new("bob");
    let mut bundle = bob.bundle(true);
    bundle.signed_pre_key_signature[10] ^= 1;
    assert!(matches!(
        process_prekey_bundle(&mut alice.store, &bob.address, &bundle),
        Err(Error::InvalidSignature)
    ));
    // Signed by someone else.
    let mut bundle = bob.bundle(true);
    bundle.identity_key = IdentityKeyPair::generate().public;
    assert!(matches!(
        process_prekey_bundle(&mut alice.store, &bob.address, &bundle),
        Err(Error::InvalidSignature)
    ));
    assert!(alice.store.load_session(&bob.address).is_none());
    assert!(matches!(
        encrypt(&mut alice.store, &bob.address, b"x"),
        Err(Error::NoSession)
    ));
}

#[test]
fn missing_pre_keys_and_sessions() {
    let mut alice = Device::new("alice");
    let mut bob = Device::new("bob");

    // No session yet.
    let mut carol = Device::new("carol");
    carol.handshake(&mut bob, false);
    let stray = carol.send(&bob, b"for bob");
    assert!(matches!(
        alice.receive(&carol, &stray),
        Err(Error::NoSession)
    ));

    // The one-time prekey was already used by someone else.
    let bundle = bob.bundle(true);
    bob.store.remove_pre_key(bundle.pre_key.unwrap().0);
    process_prekey_bundle(&mut alice.store, &bob.address, &bundle).unwrap();
    let hello = alice.send(&bob, b"hello");
    assert!(matches!(
        bob.receive(&alice, &hello),
        Err(Error::NoPreKey(_))
    ));

    // A signed prekey Bob no longer has.
    let mut bundle = bob.bundle(false);
    let old = SignedPreKeyRecord::generate(&bob.identity, 99);
    bundle.signed_pre_key_id = old.id;
    bundle.signed_pre_key = old.key_pair.public;
    bundle.signed_pre_key_signature = old.signature;
    process_prekey_bundle(&mut alice.store, &bob.address, &bundle).unwrap();
    let hello = alice.send(&bob, b"hello");
    assert!(matches!(
        bob.receive(&alice, &hello),
        Err(Error::NoSignedPreKey(99))
    ));
}

#[test]
fn messages_too_far_ahead_are_rejected() {
    let mut alice = Device::new("alice");
    let mut bob = Device::new("bob");
    alice.handshake(&mut bob, true);

    let first = alice.send(&bob, b"0");
    assert_eq!(bob.receive(&alice, &first).unwrap(), b"0");
    // Bob's chain now expects counter 1. Counters 1..=2002 follow.
    let ahead: Vec<Ciphertext> = (1..=2002).map(|i| alice.send(&bob, &text(i))).collect();
    // 2002 is 2001 past the chain: refused, and nothing changes.
    assert!(matches!(
        bob.receive(&alice, &ahead[2001]),
        Err(Error::TooFarIntoFuture)
    ));
    // 2001 is exactly 2000 past: accepted, keeping the 2000 skipped keys.
    assert_eq!(bob.receive(&alice, &ahead[2000]).unwrap(), text(2001));
    for i in [1, 1000, 2000] {
        assert_eq!(bob.receive(&alice, &ahead[i - 1]).unwrap(), text(i));
    }
    assert_eq!(bob.receive(&alice, &ahead[2001]).unwrap(), text(2002));
}

#[test]
fn skipped_keys_are_bounded() {
    let mut alice = Device::new("alice");
    let mut bob = Device::new("bob");
    alice.handshake(&mut bob, true);

    // Two jumps of 1500 skipped messages: the oldest skipped keys go.
    let mut sent = Vec::new();
    for i in 0..3002 {
        sent.push(alice.send(&bob, &text(i)));
    }
    assert_eq!(bob.receive(&alice, &sent[1500]).unwrap(), text(1500));
    assert_eq!(bob.receive(&alice, &sent[3001]).unwrap(), text(3001));
    let record = bob.session(&alice);
    let chain = record
        .current
        .as_ref()
        .unwrap()
        .receiver_chains
        .last()
        .unwrap();
    assert_eq!(chain.message_keys.len(), MAX_MESSAGE_KEYS);
    // Message 0 lost its key; it now reads as already seen.
    assert!(matches!(
        bob.receive(&alice, &sent[0]),
        Err(Error::DuplicateMessage)
    ));
    assert_eq!(bob.receive(&alice, &sent[1001]).unwrap(), text(1001));
}

#[test]
fn malformed_input_never_panics() {
    let mut alice = Device::new("alice");
    let mut bob = Device::new("bob");
    let bundle = bob.bundle(true);
    process_prekey_bundle(&mut alice.store, &bob.address, &bundle).unwrap();
    let prekey_message = alice.send(&bob, b"hello").into_bytes();

    let mut carol = Device::new("carol");
    carol.handshake(&mut bob, true);
    let whisper = carol.send(&bob, b"hi").into_bytes();

    let group = SenderKeyName::new("group@g.us", carol.address.clone());
    let skdm = group::create_distribution_message(&mut carol.store, &group).unwrap();
    group::process_distribution_message(&mut bob.store, &group, &skdm).unwrap();
    let skmsg = group::encrypt(&mut carol.store, &group, b"group hi").unwrap();

    let mut inputs: Vec<Vec<u8>> = Vec::new();
    for valid in [&prekey_message, &whisper, &skdm, &skmsg] {
        for len in 0..valid.len() {
            inputs.push(valid[..len].to_vec());
        }
        for position in 0..valid.len() {
            for flip in [0x01, 0x80, 0xFF] {
                let mut bad = valid.clone();
                bad[position] ^= flip;
                inputs.push(bad);
            }
        }
    }
    for len in [0, 1, 2, 8, 9, 33, 64, 65, 66, 100, 500] {
        let mut random = vec![0u8; len];
        rand::fill(random.as_mut_slice());
        inputs.push(random.clone());
        if !random.is_empty() {
            random[0] = 0x33;
            inputs.push(random);
        }
    }

    for input in &inputs {
        let _ = decrypt_prekey(&mut bob.store, &alice.address, input);
        let _ = decrypt_whisper(&mut bob.store, &carol.address, input);
        let _ = decrypt_prekey(&mut bob.store, &carol.address, input);
        let _ = group::decrypt(&mut bob.store, &group, input);
        let _ = group::process_distribution_message(
            &mut bob.store,
            &SenderKeyName::new("junk", carol.address.clone()),
            input,
        );
        let _ = SessionRecord::deserialize(input);
        let _ = SenderKeyRecord::deserialize(input);
        let _ = PreKeyRecord::deserialize(input);
        let _ = SignedPreKeyRecord::deserialize(input);
    }

    // The real messages are untouched by all that. (The registration id of a
    // prekey message is not authenticated, so a variant with another one may
    // have set up the session already, making the original a replay.)
    let result = decrypt_prekey(&mut bob.store, &alice.address, &prekey_message);
    assert!(
        matches!(&result, Ok(plaintext) if plaintext == b"hello")
            || matches!(result, Err(Error::DuplicateMessage)),
        "{result:?}"
    );
    assert_eq!(
        decrypt_whisper(&mut bob.store, &carol.address, &whisper).unwrap(),
        b"hi"
    );
    assert_eq!(
        group::decrypt(&mut bob.store, &group, &skmsg).unwrap(),
        b"group hi"
    );
}

/// Recomputes a SignalMessage MAC from the documented formula with only HMAC
/// (HKDF written out by hand), and checks the byte layout: version 0x33, keys
/// with the 0x05 prefix, 8-byte MAC at the end.
#[test]
fn wire_format_of_pairwise_messages() {
    use hmac::{Hmac, KeyInit, Mac};
    use prost::Message as _;
    use sha2::Sha256;

    fn hmac(key: &[u8], data: &[&[u8]]) -> Vec<u8> {
        let mut mac = Hmac::<Sha256>::new_from_slice(key).unwrap();
        for part in data {
            mac.update(part);
        }
        mac.finalize().into_bytes().to_vec()
    }
    /// RFC 5869 with SHA-256 and an all-zero salt.
    fn hkdf(ikm: &[u8], info: &[u8], len: usize) -> Vec<u8> {
        let prk = hmac(&[0u8; 32], &[ikm]);
        let mut okm = Vec::new();
        let mut block = Vec::new();
        let mut counter = 1u8;
        while okm.len() < len {
            block = hmac(&prk, &[&block, info, &[counter]]);
            okm.extend_from_slice(&block);
            counter += 1;
        }
        okm.truncate(len);
        okm
    }

    let mut alice = Device::new("alice");
    let mut bob = Device::new("bob");
    let bundle = bob.bundle(true);
    process_prekey_bundle(&mut alice.store, &bob.address, &bundle).unwrap();

    // The prekey message wrapper.
    let record = alice.session(&bob);
    let state = record.current.as_ref().unwrap();
    let base_key = state.pending_pre_key.as_ref().unwrap().base_key;
    let hello = alice.send(&bob, b"hello").into_bytes();
    assert_eq!(hello[0], 0x33);
    let body = proto::PreKeySignalMessage::decode(&hello[1..]).unwrap();
    assert_eq!(body.registration_id, Some(alice.registration_id));
    assert_eq!(body.pre_key_id, Some(bundle.pre_key.unwrap().0));
    assert_eq!(body.signed_pre_key_id, Some(bundle.signed_pre_key_id));
    let identity = body.identity_key.unwrap();
    assert_eq!(identity.len(), 33);
    assert_eq!(identity[0], 0x05);
    assert_eq!(identity[1..], alice.identity.public);
    let base = body.base_key.unwrap();
    assert_eq!(base[0], 0x05);
    assert_eq!(base[1..], base_key);
    assert_eq!(body.message.unwrap()[0], 0x33);

    assert_eq!(
        decrypt_prekey(&mut bob.store, &alice.address, &hello).unwrap(),
        b"hello"
    );
    let reply = bob.send(&alice, b"reply");
    assert_eq!(alice.receive(&bob, &reply).unwrap(), b"reply");

    // A plain message, checked against the chain key it was made with.
    let record = alice.session(&bob);
    let sender_chain = record
        .current
        .as_ref()
        .unwrap()
        .sender_chain
        .clone()
        .unwrap();
    let plaintext = b"the quick brown fox jumps over the lazy dog";
    let message = alice.send(&bob, plaintext);
    let Ciphertext::Whisper(bytes) = &message else {
        panic!("expected a plain message");
    };
    assert_eq!(bytes[0], 0x33, "version byte (3 << 4) | 3");
    let (signed, mac) = bytes.split_at(bytes.len() - 8);
    let body = proto::SignalMessage::decode(&signed[1..]).unwrap();
    let ratchet = body.ratchet_key.unwrap();
    assert_eq!(ratchet.len(), 33);
    assert_eq!(ratchet[0], 0x05);
    assert_eq!(ratchet[1..], sender_chain.ratchet_key.public);
    assert_eq!(body.counter, Some(sender_chain.chain_key.index));
    assert!(body.previous_counter.is_some());

    let keys = hkdf(
        &hmac(&sender_chain.chain_key.key, &[&[0x01]]),
        b"WhisperMessageKeys",
        80,
    );
    let (cipher_key, mac_key, iv) = (&keys[..32], &keys[32..64], &keys[64..]);
    let mut alice_identity = vec![0x05];
    alice_identity.extend_from_slice(&alice.identity.public);
    let mut bob_identity = vec![0x05];
    bob_identity.extend_from_slice(&bob.identity.public);
    let expected = hmac(mac_key, &[&alice_identity, &bob_identity, signed]);
    assert_eq!(mac, &expected[..8]);

    // And the body is AES-256-CBC of the plaintext with PKCS#7 padding.
    use cbc::cipher::{BlockModeDecrypt, KeyIvInit, block_padding::Pkcs7};
    let decrypted = cbc::Decryptor::<aes::Aes256>::new_from_slices(cipher_key, iv)
        .unwrap()
        .decrypt_padded_vec::<Pkcs7>(&body.ciphertext.unwrap())
        .unwrap();
    assert_eq!(decrypted, plaintext);
    assert_eq!(bob.receive(&alice, &message).unwrap(), plaintext);
}

#[test]
fn wire_format_of_group_messages() {
    let mut alice = Device::new("alice");
    let name = SenderKeyName::new("123@g.us", alice.address.clone());
    let skdm = group::create_distribution_message(&mut alice.store, &name).unwrap();
    assert_eq!(skdm[0], 0x33);
    let parsed = protocol::SenderKeyDistributionMessage::parse(&skdm).unwrap();
    assert_eq!(parsed.iteration, 0);
    assert_eq!(parsed.chain_key.len(), 32);
    let body = {
        use prost::Message as _;
        proto::SenderKeyDistributionMessage::decode(&skdm[1..]).unwrap()
    };
    let signing = body.signing_key.unwrap();
    assert_eq!(signing.len(), 33);
    assert_eq!(signing[0], 0x05);

    let message = group::encrypt(&mut alice.store, &name, b"hello group").unwrap();
    assert_eq!(message[0], 0x33);
    let (signed, signature) = message.split_at(message.len() - 64);
    assert!(verify_signature(
        &parsed.signing_key,
        signed,
        signature.try_into().unwrap()
    ));
    // The same distribution message again: same chain, now one step further.
    let again = group::create_distribution_message(&mut alice.store, &name).unwrap();
    let again = protocol::SenderKeyDistributionMessage::parse(&again).unwrap();
    assert_eq!(again.id, parsed.id);
    assert_eq!(again.iteration, 1);
}

#[test]
fn group_messages_between_three_members() {
    let mut alice = Device::new("alice");
    let mut bob = Device::new("bob");
    let mut carol = Device::new("carol");
    let group_id = "120363000000000000@g.us";
    let from_alice = SenderKeyName::new(group_id, alice.address.clone());
    let from_bob = SenderKeyName::new(group_id, bob.address.clone());

    // No sender key yet.
    assert!(matches!(
        group::encrypt(&mut alice.store, &from_alice, b"x"),
        Err(Error::NoSenderKey)
    ));

    let skdm = group::create_distribution_message(&mut alice.store, &from_alice).unwrap();
    group::process_distribution_message(&mut bob.store, &from_alice, &skdm).unwrap();
    group::process_distribution_message(&mut carol.store, &from_alice, &skdm).unwrap();

    let messages: Vec<Vec<u8>> = (0..40)
        .map(|i| group::encrypt(&mut alice.store, &from_alice, &text(i)).unwrap())
        .collect();
    // Bob in order, Carol in reverse.
    for (i, message) in messages.iter().enumerate() {
        assert_eq!(
            group::decrypt(&mut bob.store, &from_alice, message).unwrap(),
            text(i)
        );
    }
    for (i, message) in messages.iter().enumerate().rev() {
        assert_eq!(
            group::decrypt(&mut carol.store, &from_alice, message).unwrap(),
            text(i)
        );
    }
    // Replays.
    assert!(matches!(
        group::decrypt(&mut bob.store, &from_alice, &messages[3]),
        Err(Error::DuplicateMessage)
    ));
    assert!(matches!(
        group::decrypt(&mut carol.store, &from_alice, &messages[39]),
        Err(Error::DuplicateMessage)
    ));

    // Bob's own key, for Alice and Carol; Carol has none for Bob yet.
    let bob_skdm = group::create_distribution_message(&mut bob.store, &from_bob).unwrap();
    let from_bob_message = group::encrypt(&mut bob.store, &from_bob, b"bob here").unwrap();
    assert!(matches!(
        group::decrypt(&mut carol.store, &from_bob, &from_bob_message),
        Err(Error::NoSenderKey)
    ));
    group::process_distribution_message(&mut alice.store, &from_bob, &bob_skdm).unwrap();
    group::process_distribution_message(&mut carol.store, &from_bob, &bob_skdm).unwrap();
    assert_eq!(
        group::decrypt(&mut alice.store, &from_bob, &from_bob_message).unwrap(),
        b"bob here"
    );
    assert_eq!(
        group::decrypt(&mut carol.store, &from_bob, &from_bob_message).unwrap(),
        b"bob here"
    );

    // Tampering breaks the signature and changes nothing.
    let next = group::encrypt(&mut alice.store, &from_alice, b"signed").unwrap();
    for position in [0, 3, next.len() - 70, next.len() - 1] {
        let mut bad = next.clone();
        bad[position] ^= 0x04;
        assert!(group::decrypt(&mut bob.store, &from_alice, &bad).is_err());
    }
    let mut bad = next.clone();
    bad[next.len() - 70] ^= 0x04;
    assert!(matches!(
        group::decrypt(&mut bob.store, &from_alice, &bad),
        Err(Error::InvalidSignature)
    ));
    assert_eq!(
        group::decrypt(&mut bob.store, &from_alice, &next).unwrap(),
        b"signed"
    );
}

#[test]
fn group_messages_too_far_ahead_and_records() {
    let mut alice = Device::new("alice");
    let mut bob = Device::new("bob");
    let name = SenderKeyName::new("g", alice.address.clone());
    let skdm = group::create_distribution_message(&mut alice.store, &name).unwrap();
    group::process_distribution_message(&mut bob.store, &name, &skdm).unwrap();

    let first = group::encrypt(&mut alice.store, &name, b"first").unwrap();
    assert_eq!(
        group::decrypt(&mut bob.store, &name, &first).unwrap(),
        b"first"
    );

    // Jump Alice's chain ahead cheaply (HMAC steps only) instead of
    // encrypting thousands of messages.
    let jump = |alice: &mut Device, steps: u32| {
        let mut record = alice.store.load_sender_key(&name).unwrap();
        for _ in 0..steps {
            record.states[0].chain_key = record.states[0].chain_key.next();
        }
        alice.store.store_sender_key(&name, &record);
    };
    // Bob expects iteration 1; 1 + 2001 is one too far.
    jump(&mut alice, 2001);
    let too_far = group::encrypt(&mut alice.store, &name, b"too far").unwrap();
    assert!(matches!(
        group::decrypt(&mut bob.store, &name, &too_far),
        Err(Error::TooFarIntoFuture)
    ));

    // Exactly 2000 ahead is fine; the skipped keys are kept.
    let mut alice_restart = Device::new("alice");
    let name2 = SenderKeyName::new("g2", alice_restart.address.clone());
    let skdm = group::create_distribution_message(&mut alice_restart.store, &name2).unwrap();
    group::process_distribution_message(&mut bob.store, &name2, &skdm).unwrap();
    let early = group::encrypt(&mut alice_restart.store, &name2, b"early").unwrap();
    let mut record = alice_restart.store.load_sender_key(&name2).unwrap();
    for _ in 0..1999 {
        record.states[0].chain_key = record.states[0].chain_key.next();
    }
    alice_restart.store.store_sender_key(&name2, &record);
    let late = group::encrypt(&mut alice_restart.store, &name2, b"late").unwrap();
    assert_eq!(
        group::decrypt(&mut bob.store, &name2, &late).unwrap(),
        b"late"
    );

    // Round trip of the receiving record with 2000 skipped keys in it.
    let record = bob.store.load_sender_key(&name2).unwrap();
    let bytes = record.serialize();
    let restored = SenderKeyRecord::deserialize(&bytes).unwrap();
    assert_eq!(restored, record);
    assert_eq!(restored.serialize(), bytes);
    assert_eq!(restored.states[0].message_keys.len(), 2000);
    bob.store.store_sender_key(&name2, &restored);
    assert_eq!(
        group::decrypt(&mut bob.store, &name2, &early).unwrap(),
        b"early"
    );

    // At most five chains per sender: rotating six times forgets the first.
    let mut carol = Device::new("carol");
    let name3 = SenderKeyName::new("g3", carol.address.clone());
    let mut first_messages = Vec::new();
    for _ in 0..(group::MAX_STATES + 1) {
        carol
            .store
            .store_sender_key(&name3, &SenderKeyRecord::new());
        let skdm = group::create_distribution_message(&mut carol.store, &name3).unwrap();
        group::process_distribution_message(&mut bob.store, &name3, &skdm).unwrap();
        first_messages.push(group::encrypt(&mut carol.store, &name3, b"chain").unwrap());
    }
    assert!(matches!(
        group::decrypt(&mut bob.store, &name3, &first_messages[0]),
        Err(Error::NoSenderKeyState(_))
    ));
    for message in &first_messages[1..] {
        assert_eq!(
            group::decrypt(&mut bob.store, &name3, message).unwrap(),
            b"chain"
        );
    }
    let record = bob.store.load_sender_key(&name3).unwrap();
    assert_eq!(record.states.len(), group::MAX_STATES);
}

/// What answering a retry receipt does: the device that could not decrypt
/// sends fresh keys, the sender starts the session over with them (trusting
/// a reinstalled device's new identity) and the message gets through.
#[test]
fn a_device_that_lost_its_session_reads_the_message_sent_again() {
    let mut alice = Device::new("alice");
    let mut bob = Device::new("bob");
    alice.handshake(&mut bob, true);

    // Bob's app lost its session (same identity): Alice's next message is
    // unreadable to him.
    let mut fresh_bob = Device::new("bob");
    fresh_bob.identity = bob.identity.clone();
    fresh_bob.store = InMemoryStore::new(bob.identity.clone(), fresh_bob.registration_id);
    fresh_bob.signed_pre_key = SignedPreKeyRecord::generate(&bob.identity, 2);
    fresh_bob
        .store
        .add_signed_pre_key(fresh_bob.signed_pre_key.clone());
    let lost = alice.send(&fresh_bob, b"hello?");
    assert!(fresh_bob.receive(&alice, &lost).is_err());

    // His retry receipt carries a bundle: Alice starts over and sends again.
    let keys = fresh_bob.bundle(true);
    process_prekey_bundle(&mut alice.store, &fresh_bob.address, &keys).unwrap();
    let again = alice.send(&fresh_bob, b"hello?");
    assert!(matches!(again, Ciphertext::PreKey(_)));
    assert_eq!(fresh_bob.receive(&alice, &again).unwrap(), b"hello?");

    // Bob reinstalls (new identity): Alice trusts the new key and resends.
    let mut new_bob = Device::new("bob");
    let keys = new_bob.bundle(true);
    assert!(matches!(
        process_prekey_bundle(&mut alice.store, &new_bob.address, &keys),
        Err(Error::UntrustedIdentity(_))
    ));
    alice.store.forget_identity(&new_bob.address);
    process_prekey_bundle(&mut alice.store, &new_bob.address, &keys).unwrap();
    let again = alice.send(&new_bob, b"hello again");
    assert_eq!(new_bob.receive(&alice, &again).unwrap(), b"hello again");
}
