//! Pairwise sessions: X3DH setup from a prekey bundle or a prekey message,
//! then double ratchet encryption and decryption.
//!
//! Ported from `session/Session.go` (SessionBuilder) and
//! `session/SessionCipher.go` of libsignal-protocol-go (GPL-3.0). Each
//! decryption attempt works on a copy of a session state and only keeps it if
//! the message decrypts, so a forged or corrupted message leaves no trace.

use super::Error;
use super::curve::{KeyPair, PublicKey, serialize_public_key, verify_signature};
use super::keys::{LAST_RESORT_PRE_KEY_ID, PreKeyBundle, ProtocolAddress};
use super::protocol::{CURRENT_VERSION, PreKeySignalMessage, SignalMessage};
use super::ratchet::{
    ChainKey, MessageKeys, aes_cbc_decrypt, aes_cbc_encrypt, calculate_receiver_session,
    calculate_sender_session, create_chain,
};
use super::state::{PendingPreKey, SenderChain, SessionRecord, SessionState};
use super::store::SignalStore;

/// How far ahead of the chain a message may be (`maxFutureMessages`).
pub const MAX_FUTURE_MESSAGES: u32 = 2000;

/// An encrypted pairwise message, by its WhatsApp `enc` type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ciphertext {
    /// A SignalMessage, sent as `type="msg"`.
    Whisper(Vec<u8>),
    /// A PreKeySignalMessage, sent as `type="pkmsg"` until the other side
    /// answers.
    PreKey(Vec<u8>),
}

impl Ciphertext {
    /// The `type` attribute of the `enc` node.
    pub fn enc_type(&self) -> &'static str {
        match self {
            Ciphertext::Whisper(_) => "msg",
            Ciphertext::PreKey(_) => "pkmsg",
        }
    }

    pub fn bytes(&self) -> &[u8] {
        match self {
            Ciphertext::Whisper(bytes) | Ciphertext::PreKey(bytes) => bytes,
        }
    }

    pub fn into_bytes(self) -> Vec<u8> {
        match self {
            Ciphertext::Whisper(bytes) | Ciphertext::PreKey(bytes) => bytes,
        }
    }
}

/// Starts a session with a device from the prekey bundle the server gave us
/// (`SessionBuilder.ProcessBundle`). The current session, if any, is archived;
/// messages are then sent as PreKeySignalMessages until the device answers.
pub fn process_prekey_bundle(
    store: &mut impl SignalStore,
    address: &ProtocolAddress,
    bundle: &PreKeyBundle,
) -> Result<(), Error> {
    if !store.is_trusted_identity(address, &bundle.identity_key) {
        return Err(Error::UntrustedIdentity(address.to_string()));
    }
    // The signature covers the public key with its type byte.
    let signed = serialize_public_key(&bundle.signed_pre_key);
    if !verify_signature(
        &bundle.identity_key,
        &signed,
        &bundle.signed_pre_key_signature,
    ) {
        return Err(Error::InvalidSignature);
    }

    let mut record = store.load_session(address).unwrap_or_default();
    let identity = store.identity_key_pair().key_pair();
    let base_key = KeyPair::generate();
    let (root_key, receiver_chain_key) = calculate_sender_session(
        &identity,
        &base_key,
        &bundle.identity_key,
        &bundle.signed_pre_key,
        bundle.pre_key.as_ref().map(|(_, key)| key),
    );
    // Their signed prekey doubles as their first ratchet key: ratchet once
    // right away so our first message already has a fresh sending chain.
    let sending_ratchet_key = KeyPair::generate();
    let (root_key, sending_chain_key) =
        create_chain(&root_key, &bundle.signed_pre_key, &sending_ratchet_key);

    let mut state = SessionState {
        version: CURRENT_VERSION,
        local_identity: identity.public,
        remote_identity: bundle.identity_key,
        root_key,
        previous_counter: 0,
        sender_chain: Some(SenderChain {
            ratchet_key: sending_ratchet_key,
            chain_key: sending_chain_key,
        }),
        receiver_chains: Vec::new(),
        pending_pre_key: Some(PendingPreKey {
            pre_key_id: bundle.pre_key.map(|(id, _)| id),
            signed_pre_key_id: bundle.signed_pre_key_id,
            base_key: base_key.public,
        }),
        remote_registration_id: bundle.registration_id,
        local_registration_id: store.local_registration_id(),
        needs_refresh: false,
        alice_base_key: Some(base_key.public),
    };
    state.add_receiver_chain(bundle.signed_pre_key, receiver_chain_key);
    record.promote_state(state);

    store.store_session(address, &record);
    store.save_identity(address, &bundle.identity_key);
    Ok(())
}

/// Encrypts `plaintext` for a device we have a session with
/// (`SessionCipher.Encrypt`). The caller adds WhatsApp's padding beforehand.
pub fn encrypt(
    store: &mut impl SignalStore,
    address: &ProtocolAddress,
    plaintext: &[u8],
) -> Result<Ciphertext, Error> {
    let mut record = store.load_session(address).ok_or(Error::NoSession)?;
    let state = record.current.as_mut().ok_or(Error::NoSession)?;
    let sender_chain = state.sender_chain.as_mut().ok_or(Error::NoSession)?;

    let chain_key = sender_chain.chain_key.clone();
    let keys = chain_key.message_keys();
    let ciphertext = aes_cbc_encrypt(&keys.cipher_key, &keys.iv, plaintext);
    let message = SignalMessage::new(
        state.version,
        &keys.mac_key,
        sender_chain.ratchet_key.public,
        chain_key.index,
        state.previous_counter,
        ciphertext,
        &state.local_identity,
        &state.remote_identity,
    );
    sender_chain.chain_key = chain_key.next();

    let ciphertext = match &state.pending_pre_key {
        None => Ciphertext::Whisper(message.serialized().to_vec()),
        Some(pending) => Ciphertext::PreKey(
            PreKeySignalMessage::new(
                state.version,
                state.local_registration_id,
                pending.pre_key_id,
                pending.signed_pre_key_id,
                pending.base_key,
                state.local_identity,
                message,
            )
            .serialized()
            .to_vec(),
        ),
    };

    let remote_identity = state.remote_identity;
    if !store.is_trusted_identity(address, &remote_identity) {
        return Err(Error::UntrustedIdentity(address.to_string()));
    }
    store.save_identity(address, &remote_identity);
    store.store_session(address, &record);
    Ok(ciphertext)
}

/// Decrypts a SignalMessage ("msg") from a device we have a session with
/// (`SessionCipher.Decrypt`).
pub fn decrypt_whisper(
    store: &mut impl SignalStore,
    address: &ProtocolAddress,
    message: &[u8],
) -> Result<Vec<u8>, Error> {
    let message = SignalMessage::parse(message)?;
    let mut record = store.load_session(address).ok_or(Error::NoSession)?;
    let plaintext = decrypt_with_record(&mut record, &message)?;

    // The session that decrypted is current now.
    let remote_identity = record.remote_identity_key().ok_or(Error::NoSession)?;
    if !store.is_trusted_identity(address, &remote_identity) {
        return Err(Error::UntrustedIdentity(address.to_string()));
    }
    store.save_identity(address, &remote_identity);
    store.store_session(address, &record);
    Ok(plaintext)
}

/// Decrypts a PreKeySignalMessage ("pkmsg"), setting up the session it starts
/// unless we already did (`SessionCipher.DecryptMessage`). The one-time
/// prekey it used is removed from the store.
pub fn decrypt_prekey(
    store: &mut impl SignalStore,
    address: &ProtocolAddress,
    message: &[u8],
) -> Result<Vec<u8>, Error> {
    let message = PreKeySignalMessage::parse(message)?;
    let mut record = store.load_session(address).unwrap_or_default();

    if !store.is_trusted_identity(address, &message.identity_key) {
        return Err(Error::UntrustedIdentity(address.to_string()));
    }
    let used_pre_key = process_prekey_message(store, &mut record, &message)?;
    let plaintext = decrypt_with_record(&mut record, &message.message)?;
    // Go saves the identity before the inner message is known to decrypt, so a
    // forged prekey message (its identity key is not authenticated by itself)
    // could pin a wrong key for a new contact. Saved only once it decrypts.
    store.save_identity(address, &message.identity_key);
    store.store_session(address, &record);
    if let Some(id) = used_pre_key {
        store.remove_pre_key(id);
    }
    Ok(plaintext)
}

/// Sets up the session a prekey message starts (`SessionBuilder.processV3`).
/// Returns the one-time prekey to delete once the message decrypts.
fn process_prekey_message(
    store: &impl SignalStore,
    record: &mut SessionRecord,
    message: &PreKeySignalMessage,
) -> Result<Option<u32>, Error> {
    // The same message again (the other side keeps sending prekey messages
    // until we answer): the session exists, just decrypt.
    if record.has_session_state(message.version, &message.base_key) {
        return Ok(None);
    }

    let signed_pre_key = store
        .load_signed_pre_key(message.signed_pre_key_id)
        .ok_or(Error::NoSignedPreKey(message.signed_pre_key_id))?;
    let one_time_pre_key = match message.pre_key_id {
        Some(id) => Some(store.load_pre_key(id).ok_or(Error::NoPreKey(id))?),
        None => None,
    };
    let identity = store.identity_key_pair().key_pair();
    let (root_key, chain_key) = calculate_receiver_session(
        &identity,
        &signed_pre_key.key_pair,
        one_time_pre_key.as_ref().map(|k| &k.key_pair),
        &message.identity_key,
        &message.base_key,
    );

    record.promote_state(SessionState {
        version: CURRENT_VERSION,
        local_identity: identity.public,
        remote_identity: message.identity_key,
        root_key,
        previous_counter: 0,
        // Our signed prekey is our first ratchet key.
        sender_chain: Some(SenderChain {
            ratchet_key: signed_pre_key.key_pair,
            chain_key,
        }),
        receiver_chains: Vec::new(),
        pending_pre_key: None,
        remote_registration_id: message.registration_id,
        local_registration_id: store.local_registration_id(),
        needs_refresh: false,
        alice_base_key: Some(message.base_key),
    });

    // The last resort prekey is shared by everyone and never deleted.
    Ok(message
        .pre_key_id
        .filter(|&id| id != LAST_RESORT_PRE_KEY_ID))
}

/// Tries the current session, then the archived ones; a session that
/// decrypts becomes current (`SessionCipher.DecryptWithRecord`).
fn decrypt_with_record(
    record: &mut SessionRecord,
    message: &SignalMessage,
) -> Result<Vec<u8>, Error> {
    let mut first_error = None;
    if let Some(current) = &record.current {
        let mut state = current.clone();
        match decrypt_with_state(&mut state, message) {
            Ok(plaintext) => {
                record.current = Some(state);
                return Ok(plaintext);
            }
            // A replay is final: it was decrypted once already.
            Err(Error::DuplicateMessage) => return Err(Error::DuplicateMessage),
            Err(err) => first_error = Some(err),
        }
    }
    for index in 0..record.previous.len() {
        let mut state = record.previous[index].clone();
        match decrypt_with_state(&mut state, message) {
            Ok(plaintext) => {
                record.previous.remove(index);
                record.promote_state(state);
                return Ok(plaintext);
            }
            Err(Error::DuplicateMessage) => return Err(Error::DuplicateMessage),
            Err(_) => continue,
        }
    }
    // The current session's reason is the telling one (bad MAC, too far in the
    // future, ...); with no usable session at all there is nothing to try.
    Err(first_error.unwrap_or(Error::NoSession))
}

/// Decrypts with one session state, advancing its ratchet
/// (`SessionCipher.DecryptWithState`).
fn decrypt_with_state(state: &mut SessionState, message: &SignalMessage) -> Result<Vec<u8>, Error> {
    if state.sender_chain.is_none() {
        return Err(Error::NoSession);
    }
    if message.version != state.version {
        return Err(Error::InvalidMessage(format!(
            "message version {} in a version {} session",
            message.version, state.version
        )));
    }
    let chain_key = get_or_create_chain_key(state, &message.ratchet_key)?;
    let keys = get_or_create_message_keys(state, &message.ratchet_key, chain_key, message.counter)?;
    if !message.verify_mac(&state.remote_identity, &state.local_identity, &keys.mac_key) {
        return Err(Error::InvalidMac);
    }
    let plaintext = aes_cbc_decrypt(&keys.cipher_key, &keys.iv, &message.ciphertext)?;
    // They answered on this session: stop sending prekey messages.
    state.pending_pre_key = None;
    Ok(plaintext)
}

/// The receiving chain for their ratchet key, ratcheting (and starting a new
/// sending chain) the first time we see the key.
fn get_or_create_chain_key(
    state: &mut SessionState,
    their_ratchet_key: &PublicKey,
) -> Result<ChainKey, Error> {
    if let Some(chain) = state.receiver_chain(their_ratchet_key) {
        return Ok(chain.chain_key.clone());
    }
    let sender_chain = state.sender_chain.as_ref().ok_or(Error::NoSession)?;
    let (root_key, receiver_chain_key) = create_chain(
        &state.root_key,
        their_ratchet_key,
        &sender_chain.ratchet_key,
    );
    // Go writes max(index - 1, 0) on unsigned integers, which wraps to
    // 0xFFFFFFFF when nothing was sent; the intent (and every other libsignal)
    // is 0. Receivers ignore the field either way.
    let previous_counter = sender_chain.chain_key.index.saturating_sub(1);

    let our_new_ratchet_key = KeyPair::generate();
    let (root_key, sender_chain_key) =
        create_chain(&root_key, their_ratchet_key, &our_new_ratchet_key);
    state.previous_counter = previous_counter;
    state.root_key = root_key;
    state.add_receiver_chain(*their_ratchet_key, receiver_chain_key.clone());
    state.sender_chain = Some(SenderChain {
        ratchet_key: our_new_ratchet_key,
        chain_key: sender_chain_key,
    });
    Ok(receiver_chain_key)
}

/// The keys for message `counter` on a receiving chain: a skipped message's
/// stored keys, or the chain advanced to `counter`, keeping the keys it skips.
fn get_or_create_message_keys(
    state: &mut SessionState,
    their_ratchet_key: &PublicKey,
    chain_key: ChainKey,
    counter: u32,
) -> Result<MessageKeys, Error> {
    if chain_key.index > counter {
        return state
            .remove_message_keys(their_ratchet_key, counter)
            .ok_or(Error::DuplicateMessage);
    }
    if counter - chain_key.index > MAX_FUTURE_MESSAGES {
        return Err(Error::TooFarIntoFuture);
    }
    let mut chain_key = chain_key;
    while chain_key.index < counter {
        state.set_message_keys(their_ratchet_key, chain_key.message_keys());
        chain_key = chain_key.next();
    }
    state.set_receiver_chain_key(their_ratchet_key, chain_key.next());
    Ok(chain_key.message_keys())
}
