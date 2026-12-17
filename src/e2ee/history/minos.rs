//! "Minos", the newer format of archived messages: a message encryption key
//! (MEK) per batch, sealed for each epoch's mailbox key with a hybrid
//! X25519 + ML-KEM-768 HPKE, and messages sealed with the MEK.
//!
//! Ported from mautrix-meta's `securehistory/minos.go` and `minos_cipher.go`.

use aes::Aes256;
use aes::cipher::BlockCipherEncrypt;
use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes128Gcm, Aes256Gcm};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use ml_kem::kem::Decapsulate;
use ml_kem::{KeyExport, MlKem768};
use serde::Deserialize;
use serde_json::Value;
use sha2::Sha256;

use super::crypto::{hkdf_sha256, x25519, x25519_public};
use super::device::{Device, Epoch};
use super::{HistoryError, b64};
use crate::e2ee::signal as curve;

type DecapsulationKey = ml_kem::DecapsulationKey<MlKem768>;

const KDF_SALT: [u8; 32] = [
    0x62, 0xb9, 0x88, 0x19, 0xba, 0xde, 0x10, 0x74, 0xe9, 0x0f, 0x97, 0x2d, 0x80, 0x88, 0x21, 0x0b,
    0xcb, 0xf8, 0x62, 0x29, 0xb0, 0xd1, 0x19, 0x0f, 0xb0, 0x96, 0x6a, 0x43, 0xb1, 0x43, 0x91, 0xf3,
];
const KEM_SUITE: &[u8] = b"KEM\x00\x20";
const HPKE_SUITE: &[u8] = b"HPKE\x00\x02\x00\x01\x00\x02";
/// 1 + X25519 key + ML-KEM-768 ciphertext.
const HPKE_HEADER: usize = 1121;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn kdf(root: &[u8], info: &str, len: usize) -> Vec<u8> {
    hkdf_sha256(root, Some(&KDF_SALT), info.as_bytes(), len)
}

fn hpke_extract(suite: &[u8], salt: &[u8], label: &str, input: &[u8]) -> Vec<u8> {
    let mut h = <Hmac<Sha256> as KeyInit>::new_from_slice(salt).expect("any key length");
    h.update(b"HPKE-v1");
    h.update(suite);
    h.update(label.as_bytes());
    h.update(input);
    h.finalize().into_bytes().to_vec()
}

fn hpke_expand(suite: &[u8], key: &[u8], label: &str, info: &[u8], len: u16) -> Vec<u8> {
    let context = [
        &len.to_be_bytes()[..],
        b"HPKE-v1",
        suite,
        label.as_bytes(),
        info,
    ]
    .concat();
    let mut out = vec![0u8; len as usize];
    Hkdf::<Sha256>::from_prk(key)
        .expect("a SHA-256 PRK")
        .expand(&context, &mut out)
        .expect("short output");
    out
}

/// MX `minosMailboxKeys`: the X25519 and ML-KEM keys of an epoch's mailbox.
fn mailbox_keys(epoch: &Epoch) -> Result<([u8; 32], DecapsulationKey), HistoryError> {
    let number: u64 = std::str::from_utf8(&epoch.anon_id)
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|_| epoch.root_key.len() == 32)
        .ok_or(HistoryError::Crypto("invalid Minos epoch"))?;
    let seed = kdf(
        &epoch.root_key,
        &format!("minos.kdf.export_root_key.encryption_keypair:epoch_number={number}"),
        32,
    );
    let prk = hpke_extract(KEM_SUITE, &[], "dkp_prk", &seed);
    let x: [u8; 32] = hpke_expand(KEM_SUITE, &prk, "sk", &[], 32)
        .try_into()
        .expect("32 bytes");
    let d = hkdf_sha256(&seed, None, b"mlkem768.derive_keypair.d", 32);
    let z = hkdf_sha256(&seed, None, b"mlkem768.derive_keypair.z", 32);
    let kem_seed: [u8; 64] = [d, z].concat().try_into().expect("64 bytes");
    Ok((x, DecapsulationKey::from_seed(kem_seed.into())))
}

/// MX `minosOpenHPKE`.
fn open_hpke(
    sk: &[u8; 32],
    kem: &DecapsulationKey,
    auth_pk: &[u8],
    ciphertext: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>, HistoryError> {
    if auth_pk.len() != 33 || auth_pk[0] != 3 || ciphertext.len() < 1137 || ciphertext[0] != 3 {
        return Err(HistoryError::Crypto("invalid Minos HPKE envelope"));
    }
    let ephemeral = &ciphertext[1..33];
    let auth = &auth_pk[1..];
    let dh = [x25519(sk, ephemeral)?, x25519(sk, auth)?].concat();
    let kem_context = [ephemeral, &x25519_public(sk), auth].concat();
    let eae_prk = hpke_extract(KEM_SUITE, &[], "eae_prk", &dh);
    let dh_secret = hpke_expand(KEM_SUITE, &eae_prk, "shared_secret", &kem_context, 32);
    let kem_ciphertext = &ciphertext[33..HPKE_HEADER];
    let encapsulated = kem_ciphertext
        .try_into()
        .map_err(|_| HistoryError::Crypto("invalid ML-KEM ciphertext"))?;
    let kem_secret = kem.decapsulate(encapsulated);
    let combined = [
        &dh_secret[..],
        kem_secret.as_slice(),
        ephemeral,
        kem_ciphertext,
        kem.encapsulation_key().to_bytes().as_slice(),
    ]
    .concat();
    let shared = hkdf_sha256(&combined, None, b"hawk_final", 32);
    let context = [
        &[2u8][..],
        &hpke_extract(HPKE_SUITE, &[], "psk_id_hash", &[]),
        &hpke_extract(HPKE_SUITE, &[], "info_hash", &[]),
    ]
    .concat();
    let secret = hpke_extract(HPKE_SUITE, &shared, "secret", &[]);
    let key: [u8; 32] = hpke_expand(HPKE_SUITE, &secret, "key", &context, 32)
        .try_into()
        .expect("32");
    let nonce: [u8; 12] = hpke_expand(HPKE_SUITE, &secret, "base_nonce", &context, 12)
        .try_into()
        .expect("12");
    Aes256Gcm::new((&key).into())
        .decrypt(
            &nonce.into(),
            Payload {
                msg: &ciphertext[HPKE_HEADER..],
                aad,
            },
        )
        .map_err(|_| HistoryError::Crypto("Minos HPKE does not decrypt"))
}

/// MX `minosVerifySignature`: XEdDSA with a `4`-prefixed key and signature.
fn verify_signature(
    public_key: &[u8],
    signature: &[u8],
    message: &[u8],
) -> Result<(), HistoryError> {
    if public_key.len() != 33 || public_key[0] != 4 || signature.len() != 65 || signature[0] != 4 {
        return Err(HistoryError::Crypto(
            "invalid Minos signing key or signature",
        ));
    }
    // Go first checks the key is not of low order.
    x25519(&[0u8; 32], &public_key[1..])
        .map_err(|_| HistoryError::Crypto("invalid Minos signing public key"))?;
    let key: [u8; 32] = public_key[1..].try_into().expect("32");
    let sig: [u8; 64] = signature[1..].try_into().expect("64");
    if curve::verify_signature(&key, message, &sig) {
        Ok(())
    } else {
        Err(HistoryError::Crypto("invalid Minos signature"))
    }
}

/// MX `MinosKeyEntry` and friends: an MEK as the server sends it.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct KeyEntry {
    #[serde(default, deserialize_with = "super::string")]
    pub id: String,
    #[serde(default)]
    pub keys: Option<KeyData>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct KeyData {
    #[serde(default)]
    pub mek_info: Option<MekInfo>,
    #[serde(default)]
    pub recipient_info: Option<RecipientInfo>,
    #[serde(default, rename = "mek_creator_info")]
    pub creator_info: Option<CreatorInfo>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct MekInfo {
    #[serde(default, rename = "mek_id", with = "b64")]
    pub id: Vec<u8>,
    #[serde(default, with = "b64")]
    pub roster_hash: Vec<u8>,
    #[serde(default, rename = "encrypted_mek", with = "b64")]
    pub encrypted: Vec<u8>,
    #[serde(
        default,
        rename = "mek_encryption_version",
        deserialize_with = "super::int"
    )]
    pub encryption_version: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RecipientInfo {
    #[serde(default, rename = "epoch_fbid", deserialize_with = "super::string")]
    pub epoch_id: String,
    #[serde(default, rename = "epoch_anon_id", with = "b64")]
    pub epoch_anon: Vec<u8>,
    #[serde(default, with = "b64")]
    pub epoch_head: Vec<u8>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct CreatorInfo {
    #[serde(default, rename = "minos_keys")]
    pub minos: Option<MinosKeys>,
    #[serde(default, rename = "transport_keys")]
    pub transport: Option<TransportKeys>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct MinosKeys {
    #[serde(default, rename = "sender_auth_pk", with = "b64")]
    pub auth_public_key: Vec<u8>,
    #[serde(default, rename = "sender_epoch_head", with = "b64")]
    pub epoch_head: Vec<u8>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct TransportKeys {
    #[serde(default, rename = "ephm_hpke_pk", with = "b64")]
    pub ephemeral_public_key: Vec<u8>,
    #[serde(default, rename = "ephm_signature", with = "b64")]
    pub signature: Vec<u8>,
}

/// MX `MinosProtobuf`: a message (or reaction, edit…) in the Minos format.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Stanza {
    #[serde(default, deserialize_with = "super::string")]
    pub actor_token: String,
    #[serde(default, rename = "encrypted_protobuf", with = "b64")]
    pub encrypted: Vec<u8>,
    #[serde(default, rename = "mek_fbid", deserialize_with = "super::string")]
    pub mek_fbid: String,
    #[serde(default, rename = "mek_id", with = "b64")]
    pub mek_id: Vec<u8>,
    #[serde(
        default,
        rename = "protobuf_timestamp",
        deserialize_with = "super::int_string"
    )]
    pub timestamp: i64,
    #[serde(default, rename = "transport_sender_signing_pk", with = "b64")]
    pub transport_signing_pk: Vec<u8>,
    #[serde(default, rename = "transport_sender_message_signature", with = "b64")]
    pub signature: Vec<u8>,
    #[serde(
        default,
        rename = "message_encryption_version",
        deserialize_with = "super::int"
    )]
    pub encryption_version: i64,
    #[serde(
        default,
        rename = "message_metadata_version",
        deserialize_with = "super::int"
    )]
    pub metadata_version: i64,
    #[serde(default)]
    pub server_origin_content_type: Option<Value>,
    #[serde(default, deserialize_with = "super::string")]
    pub supplemental_key: String,
    #[serde(
        default,
        rename = "supplemental_otid",
        deserialize_with = "super::string"
    )]
    pub supplemental_id: String,
}

/// MX `decryptMinosMEK`.
pub(super) fn decrypt_mek(
    device: &Device,
    entry: &KeyEntry,
    transport_signing_pk: &[u8],
) -> Result<Vec<u8>, HistoryError> {
    let incomplete = HistoryError::Crypto("incomplete Minos MEK");
    let keys = entry
        .keys
        .as_ref()
        .ok_or(HistoryError::Crypto("incomplete Minos MEK"))?;
    let (Some(mek), Some(recipient), Some(creator)) =
        (&keys.mek_info, &keys.recipient_info, &keys.creator_info)
    else {
        return Err(incomplete);
    };
    if mek.id.len() != 12
        || mek.roster_hash.len() != 32
        || !(1..=2).contains(&mek.encryption_version)
    {
        return Err(HistoryError::Crypto("invalid Minos MEK metadata"));
    }
    let epoch = device
        .epochs
        .get(&recipient.epoch_id)
        .filter(|e| e.anon_id == recipient.epoch_anon)
        .ok_or(HistoryError::Crypto("missing Minos recipient epoch"))?;
    let (suffix, recipient_context) = if mek.encryption_version == 2 {
        if recipient.epoch_head.len() != 32 {
            return Err(HistoryError::Crypto("missing Minos recipient epoch head"));
        }
        (
            "_v2",
            format!(";recipient_epoch={}", hex(&recipient.epoch_head)),
        )
    } else {
        ("", String::new())
    };
    let (auth_pk, aad) = match (&creator.minos, &creator.transport) {
        (Some(minos), None) => {
            if minos.epoch_head.len() != 32 {
                return Err(HistoryError::Crypto("invalid Minos sender epoch head"));
            }
            let aad = format!(
                "minos.hpke.mek_distribution_from_minos{suffix}:mek_id={}{recipient_context};recipient_roster_hash={};sender_epoch={}",
                hex(&mek.id),
                hex(&mek.roster_hash),
                hex(&minos.epoch_head)
            );
            (minos.auth_public_key.clone(), aad)
        }
        (None, Some(transport)) => {
            let auth = &transport.ephemeral_public_key;
            let signed = |kind: &str| {
                format!(
                    "minos.structured_signature.mek_distribution{kind}:ephemeral_auth_pubkey={};mek_id={}",
                    hex(auth),
                    hex(&mek.id)
                )
            };
            verify_signature(
                transport_signing_pk,
                &transport.signature,
                signed(".ephemeral_auth").as_bytes(),
            )
            .or_else(|_| {
                verify_signature(
                    transport_signing_pk,
                    &transport.signature,
                    signed("").as_bytes(),
                )
            })
            .map_err(|_| HistoryError::Crypto("invalid Minos transport MEK signature"))?;
            let aad = format!(
                "minos.hpke.mek_distribution_from_transport{suffix}:mek_id={}{recipient_context};recipient_roster_hash={};sender_transport_pubkey={}",
                hex(&mek.id),
                hex(&mek.roster_hash),
                hex(transport_signing_pk)
            );
            (auth.clone(), aad)
        }
        _ => return Err(HistoryError::Crypto("unsupported Minos MEK sender")),
    };
    let (sk, kem) = mailbox_keys(epoch)?;
    open_hpke(&sk, &kem, &auth_pk, &mek.encrypted, aad.as_bytes())
}

/// What a Minos message is bound to.
pub(super) struct Metadata<'a> {
    pub mek_id: &'a [u8],
    pub message_id: &'a str,
    pub thread_id: &'a [u8],
    pub timestamp: u64,
}

/// MX `decryptMinosMessage`.
pub(super) fn decrypt_message(
    meta: &Metadata<'_>,
    stanza: &Stanza,
    mek: &[u8],
) -> Result<Vec<u8>, HistoryError> {
    if mek.is_empty() || !((mek[0] == 1 && mek.len() == 17) || (mek[0] == 2 && mek.len() == 33)) {
        return Err(HistoryError::Crypto("invalid Minos message encryption key"));
    }
    if stanza.encryption_version != 1 && stanza.encryption_version != 2 {
        return Err(HistoryError::Crypto(
            "unsupported Minos message encryption version",
        ));
    }
    verify_signature(
        &stanza.transport_signing_pk,
        &stanza.signature,
        &[
            &b"minos.unstructured_signature.message:"[..],
            &stanza.encrypted,
        ]
        .concat(),
    )?;
    let (mek_id, id, thread, ts) = (
        hex(meta.mek_id),
        meta.message_id,
        hex(meta.thread_id),
        meta.timestamp,
    );
    let (info, aad) = if stanza.encryption_version == 2 {
        (
            format!(
                "minos.kdf.mek.single_message_key:;message_id={id};thread_id={thread};timestamp={ts}"
            ),
            format!(
                "minos.symmetric_enc.message_v2:mek_id={mek_id};message_id={id};sender_transport_pk={};thread_id={thread};timestamp={ts}",
                hex(&stanza.transport_signing_pk)
            ),
        )
    } else {
        (
            "minos.kdf.mek.sender_key".to_string(),
            format!(
                "minos.symmetric_enc.message:mek_id={mek_id};message_id={id};thread_id={thread};timestamp={ts}"
            ),
        )
    };
    let key = kdf(mek, &info, mek.len() - 1);
    if mek[0] == 2 {
        return decrypt_dndk(&key, &stanza.encrypted, aad.as_bytes());
    }
    if stanza.encrypted.len() < 28 {
        return Err(HistoryError::Crypto(
            "invalid Minos AES-GCM ciphertext length",
        ));
    }
    let k: [u8; 16] = key.try_into().expect("16 bytes");
    let nonce: [u8; 12] = stanza.encrypted[..12].try_into().expect("12");
    Aes128Gcm::new(&k.into())
        .decrypt(
            &nonce.into(),
            Payload {
                msg: &stanza.encrypted[12..],
                aad: aad.as_bytes(),
            },
        )
        .map_err(|_| HistoryError::Crypto("Minos message does not decrypt"))
}

/// The five AES blocks DNDK derives its key and commitment from.
fn dndk_keys(key: &[u8], prefix: &[u8]) -> ([u8; 32], [u8; 32]) {
    let cipher = Aes256::new_from_slice(key).expect("32-byte key");
    let mut blocks = [[0u8; 16]; 5];
    for (i, block) in blocks.iter_mut().enumerate() {
        block[..15].copy_from_slice(&prefix[..15]);
        block[15] = 224 + i as u8;
        cipher.encrypt_block(block.into());
    }
    let mut derived = [0u8; 32];
    let mut commitment = [0u8; 32];
    for i in 0..16 {
        derived[i] = blocks[0][i] ^ blocks[1][i];
        derived[i + 16] = blocks[0][i] ^ blocks[2][i];
        commitment[i] = blocks[0][i] ^ blocks[3][i];
        commitment[i + 16] = blocks[0][i] ^ blocks[4][i];
    }
    (derived, commitment)
}

/// MX `minosDecryptDNDK`: AES-GCM with a derived nonce key and key commitment.
fn decrypt_dndk(key: &[u8], ciphertext: &[u8], aad: &[u8]) -> Result<Vec<u8>, HistoryError> {
    if key.len() != 32 || ciphertext.len() < 72 {
        return Err(HistoryError::Crypto(
            "invalid Minos DNDK key or ciphertext length",
        ));
    }
    let (derived, commitment) = dndk_keys(key, ciphertext);
    let tail = &ciphertext[ciphertext.len() - 32..];
    if commitment
        .iter()
        .zip(tail)
        .fold(0u8, |a, (x, y)| a | (x ^ y))
        != 0
    {
        return Err(HistoryError::Crypto("Minos DNDK key commitment mismatch"));
    }
    let mut nonce = [0u8; 12];
    nonce[..9].copy_from_slice(&ciphertext[15..24]);
    Aes256Gcm::new((&derived).into())
        .decrypt(
            &nonce.into(),
            Payload {
                msg: &ciphertext[24..ciphertext.len() - 32],
                aad,
            },
        )
        .map_err(|_| HistoryError::Crypto("Minos message does not decrypt"))
}

/// Encryption counterparts, from MX `minos_send.go`, to test the above.
#[cfg(test)]
pub(super) mod seal {
    use super::*;
    use ml_kem::EncapsulationKey;

    pub fn encrypt_dndk(key: &[u8], plaintext: &[u8], aad: &[u8]) -> Vec<u8> {
        let mut prefix = [0u8; 24];
        rand::fill(&mut prefix[..]);
        let (derived, commitment) = dndk_keys(key, &prefix);
        let mut nonce = [0u8; 12];
        nonce[..9].copy_from_slice(&prefix[15..24]);
        let ct = Aes256Gcm::new((&derived).into())
            .encrypt(
                &nonce.into(),
                Payload {
                    msg: plaintext,
                    aad,
                },
            )
            .unwrap();
        [&prefix[..], &ct, &commitment].concat()
    }

    /// The mailbox public key of an epoch: `3 | X25519 | ML-KEM`.
    pub fn mailbox_public(epoch: &Epoch) -> Vec<u8> {
        let (sk, kem) = mailbox_keys(epoch).unwrap();
        [
            &[3u8][..],
            &x25519_public(&sk),
            kem.encapsulation_key().to_bytes().as_slice(),
        ]
        .concat()
    }

    pub fn seal_hpke(
        recipient: &[u8],
        auth_sk: &[u8; 32],
        plaintext: &[u8],
        aad: &[u8],
    ) -> Vec<u8> {
        let rk = &recipient[1..33];
        let ek = EncapsulationKey::<MlKem768>::new(recipient[33..].try_into().unwrap()).unwrap();
        let mut eph = [0u8; 32];
        rand::fill(&mut eph);
        let eph_pub = x25519_public(&eph);
        let dh = [x25519(&eph, rk).unwrap(), x25519(auth_sk, rk).unwrap()].concat();
        let ctx = [&eph_pub[..], rk, &x25519_public(auth_sk)].concat();
        let prk = hpke_extract(KEM_SUITE, &[], "eae_prk", &dh);
        let dh_secret = hpke_expand(KEM_SUITE, &prk, "shared_secret", &ctx, 32);
        let mut m = [0u8; 32];
        rand::fill(&mut m);
        let (kem_ct, kem_secret) = ek.encapsulate_deterministic(&m.into());
        let combined = [
            &dh_secret[..],
            kem_secret.as_slice(),
            &eph_pub,
            kem_ct.as_slice(),
            &recipient[33..],
        ]
        .concat();
        let shared = hkdf_sha256(&combined, None, b"hawk_final", 32);
        let context = [
            &[2u8][..],
            &hpke_extract(HPKE_SUITE, &[], "psk_id_hash", &[]),
            &hpke_extract(HPKE_SUITE, &[], "info_hash", &[]),
        ]
        .concat();
        let secret = hpke_extract(HPKE_SUITE, &shared, "secret", &[]);
        let key: [u8; 32] = hpke_expand(HPKE_SUITE, &secret, "key", &context, 32)
            .try_into()
            .unwrap();
        let nonce: [u8; 12] = hpke_expand(HPKE_SUITE, &secret, "base_nonce", &context, 12)
            .try_into()
            .unwrap();
        let ct = Aes256Gcm::new((&key).into())
            .encrypt(
                &nonce.into(),
                Payload {
                    msg: plaintext,
                    aad,
                },
            )
            .unwrap();
        [&[3u8][..], &eph_pub, kem_ct.as_slice(), &ct].concat()
    }

    pub fn sign(private: &[u8; 32], message: &[u8]) -> Vec<u8> {
        [&[4u8][..], &curve::calculate_signature(private, message)].concat()
    }

    pub fn mek_id(mek: &[u8], roster_hash: &[u8]) -> Vec<u8> {
        kdf(
            mek,
            &format!(
                "minos.kdf.mek.mek_id:recipient_roster_hash={}",
                hex(roster_hash)
            ),
            12,
        )
    }

    /// MX `EncryptMinosMessage` (version 2).
    pub fn encrypt_message(
        mek: &[u8],
        mek_id: &[u8],
        message_id: &str,
        thread_id: &str,
        timestamp: u64,
        signing_pk: &[u8],
        plaintext: &[u8],
    ) -> Vec<u8> {
        let key = kdf(
            mek,
            &format!(
                "minos.kdf.mek.single_message_key:;message_id={message_id};thread_id={};timestamp={timestamp}",
                hex(thread_id.as_bytes())
            ),
            mek.len() - 1,
        );
        let aad = format!(
            "minos.symmetric_enc.message_v2:mek_id={};message_id={message_id};sender_transport_pk={};thread_id={};timestamp={timestamp}",
            hex(mek_id),
            hex(signing_pk),
            hex(thread_id.as_bytes())
        );
        encrypt_dndk(&key, plaintext, aad.as_bytes())
    }

    pub fn hex_of(b: &[u8]) -> String {
        hex(b)
    }
}

#[cfg(test)]
mod tests {
    use super::seal::*;
    use super::*;
    use crate::e2ee::history::device::tests::epoch;
    use crate::e2ee::signal::KeyPair;

    #[test]
    fn dndk_round_trips_and_commits_to_its_key() {
        let key = [5u8; 32];
        let ct = encrypt_dndk(&key, b"hello", b"aad");
        assert_eq!(decrypt_dndk(&key, &ct, b"aad").unwrap(), b"hello");
        assert!(decrypt_dndk(&[6u8; 32], &ct, b"aad").is_err());
        assert!(decrypt_dndk(&key, &ct, b"other").is_err());
    }

    #[test]
    fn mek_from_transport_opens_and_decrypts_a_message() {
        let ep = epoch("1002", "6", 3);
        let device = Device {
            epochs: [("1002".to_string(), ep.clone())].into(),
            ..Default::default()
        };
        let identity = KeyPair::generate();
        let signing_pk = [&[4u8][..], &identity.public].concat();
        let mek: Vec<u8> = [&[2u8][..], &[9u8; 32]].concat();
        let head = [1u8; 32];
        let roster = [2u8; 32];
        let id = mek_id(&mek, &roster);
        let auth = [7u8; 32];
        let auth_pk = [&[3u8][..], &x25519_public(&auth)].concat();
        let aad = format!(
            "minos.hpke.mek_distribution_from_transport_v2:mek_id={};recipient_epoch={};recipient_roster_hash={};sender_transport_pubkey={}",
            hex(&id),
            hex(&head),
            hex(&roster),
            hex(&signing_pk)
        );
        let sealed = seal_hpke(&mailbox_public(&ep), &auth, &mek, aad.as_bytes());
        let signature = sign(
            &identity.private,
            format!("minos.structured_signature.mek_distribution.ephemeral_auth:ephemeral_auth_pubkey={};mek_id={}", hex(&auth_pk), hex(&id)).as_bytes(),
        );
        let entry = KeyEntry {
            id: "m1".into(),
            keys: Some(KeyData {
                mek_info: Some(MekInfo {
                    id: id.clone(),
                    roster_hash: roster.to_vec(),
                    encrypted: sealed,
                    encryption_version: 2,
                }),
                recipient_info: Some(RecipientInfo {
                    epoch_id: "1002".into(),
                    epoch_anon: b"6".to_vec(),
                    epoch_head: head.to_vec(),
                }),
                creator_info: Some(CreatorInfo {
                    minos: None,
                    transport: Some(TransportKeys {
                        ephemeral_public_key: auth_pk,
                        signature,
                    }),
                }),
            }),
        };
        assert_eq!(decrypt_mek(&device, &entry, &signing_pk).unwrap(), mek);
        assert!(
            decrypt_mek(
                &device,
                &entry,
                &[&[4u8][..], &KeyPair::generate().public].concat()
            )
            .is_err()
        );

        let ct = encrypt_message(
            &mek,
            &id,
            "7300000000000000000",
            "1:2",
            1700000000000,
            &signing_pk,
            b"payload",
        );
        let stanza = Stanza {
            encrypted: ct.clone(),
            signature: sign(
                &identity.private,
                &[&b"minos.unstructured_signature.message:"[..], &ct].concat(),
            ),
            transport_signing_pk: signing_pk,
            encryption_version: 2,
            ..Default::default()
        };
        let meta = Metadata {
            mek_id: &id,
            message_id: "7300000000000000000",
            thread_id: b"1:2",
            timestamp: 1700000000000,
        };
        assert_eq!(decrypt_message(&meta, &stanza, &mek).unwrap(), b"payload");
        let other = Metadata {
            timestamp: 1,
            ..meta
        };
        assert!(decrypt_message(&other, &stanza, &mek).is_err());
    }
}
