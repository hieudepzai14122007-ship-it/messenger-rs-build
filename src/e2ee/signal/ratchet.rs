//! Key derivation of the double ratchet: X3DH master secret, root keys, chain
//! keys and message keys, plus the AES-256-CBC used on message bodies.
//!
//! Ported from `kdf/`, `keys/` (chain, root, message, session), `ratchet/` and
//! `cipher/` of libsignal-protocol-go (GPL-3.0). The HKDF info strings
//! ("WhisperText", "WhisperRatchet", "WhisperMessageKeys") and the HMAC seeds
//! (0x01 for message keys, 0x02 for the next chain key) are the protocol.

use aes::Aes256;
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit};
use hkdf::Hkdf;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

use super::Error;
use super::curve::{KeyPair, PublicKey, calculate_agreement};

type HmacSha256 = Hmac<Sha256>;

/// HMAC seed that derives a message key from a chain key.
const MESSAGE_KEY_SEED: u8 = 0x01;
/// HMAC seed that derives the next chain key.
const CHAIN_KEY_SEED: u8 = 0x02;

/// HKDF-SHA256. A `None` salt is the all-zero salt, as in Go's `hkdf.New`.
pub(crate) fn derive_secrets<const N: usize>(
    input: &[u8],
    salt: Option<&[u8]>,
    info: &[u8],
) -> [u8; N] {
    let mut out = [0u8; N];
    // At most 255 × 32 bytes can be expanded; every caller asks for ≤ 80.
    Hkdf::<Sha256>::new(salt, input)
        .expand(info, &mut out)
        .expect("HKDF output length is a small constant");
    out
}

/// HMAC-SHA256 of `data` with `key` (any key length is valid).
pub(crate) fn hmac_sha256(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC takes keys of any length");
    for part in parts {
        mac.update(part);
    }
    mac.finalize().into_bytes().into()
}

/// The symmetric keys of one message.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct MessageKeys {
    pub cipher_key: [u8; 32],
    pub mac_key: [u8; 32],
    pub iv: [u8; 16],
    pub index: u32,
}

/// A chain key and its position in the chain.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ChainKey {
    pub key: [u8; 32],
    pub index: u32,
}

impl ChainKey {
    /// The chain key one step further.
    pub fn next(&self) -> ChainKey {
        ChainKey {
            key: hmac_sha256(&self.key, &[&[CHAIN_KEY_SEED]]),
            // Wraps like Go's uint32 instead of panicking; unreachable in
            // practice since a message can only skip 2000 steps ahead.
            index: self.index.wrapping_add(1),
        }
    }

    /// The keys of the message at this chain position: 80 bytes of HKDF split
    /// into cipher key, MAC key and IV.
    pub fn message_keys(&self) -> MessageKeys {
        let input = hmac_sha256(&self.key, &[&[MESSAGE_KEY_SEED]]);
        let okm: [u8; 80] = derive_secrets(&input, None, b"WhisperMessageKeys");
        let mut keys = MessageKeys {
            cipher_key: [0; 32],
            mac_key: [0; 32],
            iv: [0; 16],
            index: self.index,
        };
        keys.cipher_key.copy_from_slice(&okm[..32]);
        keys.mac_key.copy_from_slice(&okm[32..64]);
        keys.iv.copy_from_slice(&okm[64..]);
        keys
    }
}

/// Splits 64 bytes of key material into a root key and a fresh chain key.
fn split_root_and_chain(okm: [u8; 64]) -> ([u8; 32], ChainKey) {
    let mut root = [0u8; 32];
    let mut chain = [0u8; 32];
    root.copy_from_slice(&okm[..32]);
    chain.copy_from_slice(&okm[32..]);
    (
        root,
        ChainKey {
            key: chain,
            index: 0,
        },
    )
}

/// One DH ratchet step: the new root key and chain key from their ratchet
/// public key and our ratchet key pair.
pub(crate) fn create_chain(
    root_key: &[u8; 32],
    their_ratchet_key: &PublicKey,
    our_ratchet_key: &KeyPair,
) -> ([u8; 32], ChainKey) {
    let shared = calculate_agreement(their_ratchet_key, &our_ratchet_key.private);
    split_root_and_chain(derive_secrets(&shared, Some(root_key), b"WhisperRatchet"))
}

/// The root and chain keys of a new session from the X3DH secrets.
///
/// `agreements` are the DH outputs in protocol order; 32 bytes of 0xFF come
/// first ("discontinuity" bytes, for compatibility with XEdDSA keys).
fn derive_session(agreements: &[[u8; 32]]) -> ([u8; 32], ChainKey) {
    let mut master = Vec::with_capacity(32 * (agreements.len() + 1));
    master.extend_from_slice(&[0xFF; 32]);
    for agreement in agreements {
        master.extend_from_slice(agreement);
    }
    split_root_and_chain(derive_secrets(&master, None, b"WhisperText"))
}

/// X3DH from the side that fetched a prekey bundle ("Alice").
pub(crate) fn calculate_sender_session(
    our_identity: &KeyPair,
    our_base_key: &KeyPair,
    their_identity: &PublicKey,
    their_signed_pre_key: &PublicKey,
    their_one_time_pre_key: Option<&PublicKey>,
) -> ([u8; 32], ChainKey) {
    let mut agreements = vec![
        calculate_agreement(their_signed_pre_key, &our_identity.private),
        calculate_agreement(their_identity, &our_base_key.private),
        calculate_agreement(their_signed_pre_key, &our_base_key.private),
    ];
    if let Some(one_time) = their_one_time_pre_key {
        agreements.push(calculate_agreement(one_time, &our_base_key.private));
    }
    derive_session(&agreements)
}

/// X3DH from the side that received a prekey message ("Bob").
pub(crate) fn calculate_receiver_session(
    our_identity: &KeyPair,
    our_signed_pre_key: &KeyPair,
    our_one_time_pre_key: Option<&KeyPair>,
    their_identity: &PublicKey,
    their_base_key: &PublicKey,
) -> ([u8; 32], ChainKey) {
    let mut agreements = vec![
        calculate_agreement(their_identity, &our_signed_pre_key.private),
        calculate_agreement(their_base_key, &our_identity.private),
        calculate_agreement(their_base_key, &our_signed_pre_key.private),
    ];
    if let Some(one_time) = our_one_time_pre_key {
        agreements.push(calculate_agreement(their_base_key, &one_time.private));
    }
    derive_session(&agreements)
}

/// AES-256-CBC with PKCS#7 padding.
pub(crate) fn aes_cbc_encrypt(key: &[u8; 32], iv: &[u8; 16], plaintext: &[u8]) -> Vec<u8> {
    cbc::Encryptor::<Aes256>::new(key.into(), iv.into()).encrypt_padded_vec::<Pkcs7>(plaintext)
}

/// AES-256-CBC with PKCS#7 padding; fails on a length that is not a whole
/// number of blocks or on bad padding.
pub(crate) fn aes_cbc_decrypt(
    key: &[u8; 32],
    iv: &[u8; 16],
    ciphertext: &[u8],
) -> Result<Vec<u8>, Error> {
    if ciphertext.is_empty() {
        return Err(Error::InvalidMessage("empty ciphertext".into()));
    }
    cbc::Decryptor::<Aes256>::new(key.into(), iv.into())
        .decrypt_padded_vec::<Pkcs7>(ciphertext)
        .map_err(|_| Error::InvalidMessage("bad ciphertext length or padding".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hkdf_matches_rfc5869_case_1() {
        let ikm = [0x0b; 22];
        let salt: Vec<u8> = (0x00..=0x0c).collect();
        let info: Vec<u8> = (0xf0..=0xf9).collect();
        let okm: [u8; 42] = derive_secrets(&ikm, Some(&salt), &info);
        assert_eq!(
            super::super::curve::hex(&okm),
            "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865"
        );
    }

    #[test]
    fn chain_keys_step_and_split() {
        let chain = ChainKey {
            key: [7; 32],
            index: 4,
        };
        let next = chain.next();
        assert_eq!(next.index, 5);
        assert_eq!(next.key, hmac_sha256(&[7; 32], &[&[2]]));
        let keys = chain.message_keys();
        assert_eq!(keys.index, 4);
        let okm: [u8; 80] =
            derive_secrets(&hmac_sha256(&[7; 32], &[&[1]]), None, b"WhisperMessageKeys");
        assert_eq!(keys.cipher_key, okm[..32]);
        assert_eq!(keys.mac_key, okm[32..64]);
        assert_eq!(keys.iv, okm[64..]);
    }

    #[test]
    fn x3dh_both_sides_agree() {
        let alice_identity = KeyPair::generate();
        let alice_base = KeyPair::generate();
        let bob_identity = KeyPair::generate();
        let bob_signed = KeyPair::generate();
        let bob_one_time = KeyPair::generate();
        for one_time in [false, true] {
            let alice = calculate_sender_session(
                &alice_identity,
                &alice_base,
                &bob_identity.public,
                &bob_signed.public,
                one_time.then_some(&bob_one_time.public),
            );
            let bob = calculate_receiver_session(
                &bob_identity,
                &bob_signed,
                one_time.then_some(&bob_one_time),
                &alice_identity.public,
                &alice_base.public,
            );
            assert!(alice == bob);
        }
    }

    #[test]
    fn cbc_round_trip_and_bad_input() {
        let key = [3u8; 32];
        let iv = [9u8; 16];
        for len in [0, 1, 15, 16, 17, 100] {
            let plaintext = vec![0xAB; len];
            let ciphertext = aes_cbc_encrypt(&key, &iv, &plaintext);
            assert_eq!(ciphertext.len(), (len / 16 + 1) * 16);
            assert_eq!(aes_cbc_decrypt(&key, &iv, &ciphertext).unwrap(), plaintext);
            assert!(aes_cbc_decrypt(&key, &iv, &ciphertext[1..]).is_err());
        }
        assert!(aes_cbc_decrypt(&key, &iv, &[]).is_err());
    }
}
