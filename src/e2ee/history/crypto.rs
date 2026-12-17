//! Building blocks of Messenger's encrypted backup ("Labyrinth"): the
//! HChaCha20 + AES-GCM envelope most of its secrets are sealed in, its key
//! fingerprints, and the X25519 envelope of epoch keys.
//!
//! Ported from mautrix-meta's `pkg/messagix/securehistory` (`archive.go`,
//! `epochs.go`; AGPL-3.0).

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes128Gcm, Aes256Gcm};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use hkdf::Hkdf;
use sha2::Sha256;

use super::HistoryError;
use crate::e2ee::signal as curve;

/// HKDF-SHA256 of `ikm`; `salt` `None` is the all-zero salt (Go's nil salt).
pub(super) fn hkdf_sha256(ikm: &[u8], salt: Option<&[u8]>, info: &[u8], len: usize) -> Vec<u8> {
    let mut out = vec![0u8; len];
    Hkdf::<Sha256>::new(salt, ikm)
        .expand(info, &mut out)
        .expect("HKDF-SHA256 output length is small");
    out
}

/// HChaCha20 (draft-irtf-cfrg-xchacha, section 2.2): a subkey from a key and
/// a 16-byte nonce.
pub(super) fn hchacha20(key: &[u8; 32], nonce: &[u8; 16]) -> [u8; 32] {
    let word = |b: &[u8], i: usize| {
        u32::from_le_bytes([b[4 * i], b[4 * i + 1], b[4 * i + 2], b[4 * i + 3]])
    };
    let mut s = [0u32; 16];
    s[..4].copy_from_slice(&[0x6170_7865, 0x3320_646e, 0x7962_2d32, 0x6b20_6574]);
    for i in 0..8 {
        s[4 + i] = word(key, i);
    }
    for i in 0..4 {
        s[12 + i] = word(nonce, i);
    }
    fn quarter(s: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
        s[a] = s[a].wrapping_add(s[b]);
        s[d] = (s[d] ^ s[a]).rotate_left(16);
        s[c] = s[c].wrapping_add(s[d]);
        s[b] = (s[b] ^ s[c]).rotate_left(12);
        s[a] = s[a].wrapping_add(s[b]);
        s[d] = (s[d] ^ s[a]).rotate_left(8);
        s[c] = s[c].wrapping_add(s[d]);
        s[b] = (s[b] ^ s[c]).rotate_left(7);
    }
    for _ in 0..10 {
        quarter(&mut s, 0, 4, 8, 12);
        quarter(&mut s, 1, 5, 9, 13);
        quarter(&mut s, 2, 6, 10, 14);
        quarter(&mut s, 3, 7, 11, 15);
        quarter(&mut s, 0, 5, 10, 15);
        quarter(&mut s, 1, 6, 11, 12);
        quarter(&mut s, 2, 7, 8, 13);
        quarter(&mut s, 3, 4, 9, 14);
    }
    let mut out = [0u8; 32];
    for (i, w) in s[..4].iter().chain(&s[12..]).enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&w.to_le_bytes());
    }
    out
}

fn key32(key: &[u8]) -> Result<[u8; 32], HistoryError> {
    key.try_into()
        .map_err(|_| HistoryError::Crypto("key is not 32 bytes"))
}

/// AES-256-GCM open.
pub(super) fn open_gcm256(
    key: &[u8; 32],
    nonce: &[u8],
    ciphertext: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>, HistoryError> {
    let nonce: [u8; 12] = nonce
        .try_into()
        .map_err(|_| HistoryError::Crypto("bad nonce"))?;
    Aes256Gcm::new(key.into())
        .decrypt(
            &nonce.into(),
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        .map_err(|_| HistoryError::Crypto("decryption failed"))
}

/// AES-128-GCM open with the first 16 bytes of a 64-byte key (the recovery payload).
pub(super) fn open_gcm128(
    key: &[u8],
    nonce: &[u8],
    ciphertext: &[u8],
) -> Result<Vec<u8>, HistoryError> {
    if key.len() != 64 || nonce.len() != 12 {
        return Err(HistoryError::Crypto(
            "invalid recovery payload key or nonce",
        ));
    }
    let k: [u8; 16] = key[..16].try_into().expect("16 bytes");
    let n: [u8; 12] = nonce.try_into().expect("12 bytes");
    Aes128Gcm::new(&k.into())
        .decrypt(&n.into(), ciphertext)
        .map_err(|_| HistoryError::Crypto("recovery payload does not decrypt"))
}

/// MX `decryptData`: `nonce16 | gcm nonce12 | AES-256-GCM(HChaCha20(key, nonce16))`,
/// whose plaintext starts with its big-endian u32 length (padding follows).
pub(super) fn decrypt_data(
    key: &[u8],
    ciphertext: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>, HistoryError> {
    if ciphertext.len() < 44 {
        return Err(HistoryError::Crypto("ciphertext is too short"));
    }
    let nonce: [u8; 16] = ciphertext[..16].try_into().expect("16 bytes");
    let sub = hchacha20(&key32(key)?, &nonce);
    let plain = open_gcm256(&sub, &ciphertext[16..28], &ciphertext[28..], aad)?;
    if plain.len() < 4 {
        return Err(HistoryError::Crypto(
            "plaintext is missing its length prefix",
        ));
    }
    let len = u32::from_be_bytes(plain[..4].try_into().expect("4 bytes")) as usize;
    if len > plain.len() - 4 {
        return Err(HistoryError::Crypto("length prefix exceeds plaintext"));
    }
    Ok(plain[4..4 + len].to_vec())
}

/// The inverse of [`decrypt_data`] (for tests).
#[cfg(test)]
pub(super) fn encrypt_data(key: &[u8], plaintext: &[u8], aad: &[u8]) -> Vec<u8> {
    let mut nonce = [0u8; 28];
    rand::fill(&mut nonce);
    let sub = hchacha20(&key32(key).unwrap(), nonce[..16].try_into().unwrap());
    let mut body = (plaintext.len() as u32).to_be_bytes().to_vec();
    body.extend_from_slice(plaintext);
    body.extend_from_slice(&[0u8; 7]);
    let n: [u8; 12] = nonce[16..].try_into().unwrap();
    let ct = Aes256Gcm::new((&sub).into())
        .encrypt(&n.into(), Payload { msg: &body, aad })
        .unwrap();
    [&nonce[..], &ct].concat()
}

/// MX `matchesFingerprint`: an 18-byte HKDF fingerprint of a key, base64.
pub(super) fn fingerprint(key: &[u8], name: &str) -> String {
    STANDARD.encode(hkdf_sha256(
        key,
        None,
        format!("meb/debug/fingerprint/{name}").as_bytes(),
        18,
    ))
}

/// X25519 that refuses an all-zero result, like Go's `crypto/ecdh`.
pub(super) fn x25519(private: &[u8], public: &[u8]) -> Result<[u8; 32], HistoryError> {
    let private = key32(private)?;
    let public = key32(public)?;
    let shared = curve::calculate_agreement(&public, &private);
    if shared == [0u8; 32] {
        return Err(HistoryError::Crypto("X25519 gave the all-zero value"));
    }
    Ok(shared)
}

/// X25519 public key of a private key.
pub(super) fn x25519_public(private: &[u8; 32]) -> [u8; 32] {
    curve25519_dalek::MontgomeryPoint::mul_base_clamped(*private).to_bytes()
}

/// MX `decryptPublic`: the epoch-key envelope, `1 | ephemeral key | AES-GCM`,
/// keyed by two X25519 agreements of the recipient's key.
pub(super) fn decrypt_public(
    public_key: &[u8],
    private_key: &[u8],
    sender_key: &[u8],
    psk: &[u8],
    aad: &[u8],
    ciphertext: &[u8],
) -> Result<Vec<u8>, HistoryError> {
    if ciphertext.len() < 49 || ciphertext[0] != 1 || public_key.len() != 32 || psk.len() > 32 {
        return Err(HistoryError::Crypto(
            "invalid or unsupported backup public-key envelope",
        ));
    }
    let ephemeral = &ciphertext[1..33];
    let shared = x25519(private_key, sender_key)?;
    let fresh = x25519(private_key, ephemeral)?;
    let secret = [shared, fresh].concat();
    let inner_aad = [&[1u8][..], sender_key, public_key, ephemeral, aad].concat();
    let key: [u8; 32] = hkdf_sha256(&secret, Some(psk), &inner_aad, 32)
        .try_into()
        .expect("32 bytes");
    open_gcm256(&key, &[0u8; 12], &ciphertext[33..], &inner_aad)
}

/// The inverse of [`decrypt_public`] (for tests): `sender_private` is the
/// sender's auth key, `recipient` the storage public key.
#[cfg(test)]
pub(super) fn encrypt_public(
    recipient: &[u8; 32],
    sender_private: &[u8; 32],
    psk: &[u8],
    aad: &[u8],
    plaintext: &[u8],
) -> Vec<u8> {
    let mut eph = [0u8; 32];
    rand::fill(&mut eph);
    let eph_pub = x25519_public(&eph);
    let sender_pub = x25519_public(sender_private);
    let shared = x25519(sender_private, recipient).unwrap();
    let fresh = x25519(&eph, recipient).unwrap();
    let secret = [shared, fresh].concat();
    let inner_aad = [&[1u8][..], &sender_pub, recipient, &eph_pub, aad].concat();
    let key: [u8; 32] = hkdf_sha256(&secret, Some(psk), &inner_aad, 32)
        .try_into()
        .unwrap();
    let ct = Aes256Gcm::new((&key).into())
        .encrypt(
            &[0u8; 12].into(),
            Payload {
                msg: plaintext,
                aad: &inner_aad,
            },
        )
        .unwrap();
    [&[1u8][..], &eph_pub, &ct].concat()
}

/// Go's `base64.StdEncoding.Decode` of a secret stored as base64 text.
pub(super) fn base64_value(value: &[u8]) -> Result<Vec<u8>, HistoryError> {
    STANDARD
        .decode(value)
        .map_err(|_| HistoryError::Crypto("secret is not base64"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn hchacha20_matches_the_xchacha_draft() {
        let key: [u8; 32] = (0u8..32).collect::<Vec<_>>().try_into().unwrap();
        let nonce: [u8; 16] = unhex("000000090000004a0000000031415927")
            .try_into()
            .unwrap();
        assert_eq!(
            hchacha20(&key, &nonce).to_vec(),
            unhex("82413b4227b27bfed30e42508a877d73a0f9e4d58a74a853c12ec41326d3ecdc")
        );
    }

    #[test]
    fn data_envelope_round_trips_and_checks_its_aad() {
        let key = [7u8; 32];
        let sealed = encrypt_data(&key, b"secret", b"aad");
        assert_eq!(decrypt_data(&key, &sealed, b"aad").unwrap(), b"secret");
        assert!(decrypt_data(&key, &sealed, b"other").is_err());
        assert!(decrypt_data(&key, &sealed[..40], b"aad").is_err());
    }

    #[test]
    fn public_envelope_round_trips() {
        let storage = [3u8; 32];
        let storage_pub = x25519_public(&storage);
        let auth = [9u8; 32];
        let sealed = encrypt_public(&storage_pub, &auth, &[5u8; 32], b"epoch__6", b"entropy");
        let out = decrypt_public(
            &storage_pub,
            &storage,
            &x25519_public(&auth),
            &[5u8; 32],
            b"epoch__6",
            &sealed,
        )
        .unwrap();
        assert_eq!(out, b"entropy");
        assert!(
            decrypt_public(
                &storage_pub,
                &storage,
                &x25519_public(&auth),
                &[6u8; 32],
                b"epoch__6",
                &sealed
            )
            .is_err()
        );
    }
}
