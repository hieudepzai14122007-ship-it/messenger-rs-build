//! Is there a backup, and the PIN login ("Vesta") that unlocks its recovery
//! code. Ported from mautrix-meta's `securehistory/vesta.go` and `roots.go`.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use prost::Message;
use serde::Deserialize;
use serde_json::{Value, json};

use super::opaque::Login;
use super::{
    FETCH_BACKUP_IDS, HistoryError, VESTA_BEGIN, VESTA_FINISH, VESTA_INIT, b64url, crypto, request,
};
use crate::proto::http::HttpClient;

/// The keys that sign the HSMs' keys (MX `vestaTrustRoots`): RSA public keys,
/// DER SubjectPublicKeyInfo in base64.
const TRUST_ROOTS: [&str; 4] = [
    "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",
];

/// MX `Backup`: the account's backup and where its HSM half lives.
#[derive(Debug, Clone, Default, Deserialize, serde::Serialize, PartialEq)]
pub struct Backup {
    #[serde(default, deserialize_with = "super::string")]
    pub id: String,
    #[serde(
        default,
        rename = "encryption_management_delegator_id",
        deserialize_with = "super::string"
    )]
    pub delegator_id: String,
    #[serde(default, rename = "virtual_devices")]
    pub devices: Option<Vec<BackupDevice>>,
}

#[derive(Debug, Clone, Default, Deserialize, serde::Serialize, PartialEq)]
pub struct BackupDevice {
    #[serde(default, rename = "device_type", deserialize_with = "super::string")]
    pub kind: String,
    #[serde(
        default,
        rename = "client_generated_id",
        deserialize_with = "super::string"
    )]
    pub client_id: String,
}

impl Backup {
    /// The id of the HSM device, the last one listed.
    fn vesta_id(&self) -> Option<&str> {
        self.devices
            .iter()
            .flatten()
            .filter(|d| d.kind == "HSM")
            .map(|d| d.client_id.as_str())
            .next_back()
            .filter(|id| !id.is_empty())
    }
}

#[derive(Debug, Default, Deserialize)]
struct Init {
    #[serde(
        default,
        rename = "base64url_encoded_island_rsa_pub",
        deserialize_with = "b64url::deserialize"
    )]
    rsa_key: Vec<u8>,
    #[serde(
        default,
        rename = "base64url_encoded_island_rsa_pub_signature",
        deserialize_with = "b64url::deserialize"
    )]
    rsa_signature: Vec<u8>,
    #[serde(
        default,
        rename = "base64url_encoded_island_ed25519_pub",
        deserialize_with = "b64url::deserialize"
    )]
    ed25519_key: Vec<u8>,
    #[serde(
        default,
        rename = "base64url_encoded_island_ed25519_pub_signature",
        deserialize_with = "b64url::deserialize"
    )]
    ed25519_signature: Vec<u8>,
    #[serde(default, rename = "is_registered")]
    registered: Option<bool>,
    #[serde(default)]
    attempts_remaining: Option<i64>,
}

#[derive(Debug, Default, Deserialize)]
struct Begin {
    #[serde(
        default,
        rename = "base64url_encoded_opaque_l2",
        deserialize_with = "b64url::deserialize"
    )]
    l2: Vec<u8>,
    #[serde(
        default,
        rename = "base64url_encoded_opaque_l2_sig",
        deserialize_with = "b64url::deserialize"
    )]
    signature: Vec<u8>,
}

#[derive(Debug, Default, Deserialize)]
struct Finish {
    #[serde(default, rename = "__typename", deserialize_with = "super::string")]
    kind: String,
    #[serde(
        default,
        rename = "base64url_encoded_login_payload",
        deserialize_with = "b64url::deserialize"
    )]
    payload: Vec<u8>,
    #[serde(default, rename = "login_success")]
    success: Option<bool>,
    #[serde(
        default,
        rename = "vesta_error_code",
        deserialize_with = "super::string"
    )]
    error_code: String,
    #[serde(default)]
    attempts_remaining: Option<i64>,
}

/// `vesta.LoginPayload`.
#[derive(Clone, PartialEq, prost::Message)]
struct LoginPayload {
    #[prost(bytes = "vec", optional, tag = "1")]
    backup_key_data_encrypted: Option<Vec<u8>>,
    #[prost(bytes = "vec", optional, tag = "2")]
    rk_nonce: Option<Vec<u8>>,
}

/// `vesta.WaBackupKeyData`.
#[derive(Clone, PartialEq, prost::Message)]
struct BackupKeyData {
    #[prost(bytes = "vec", optional, tag = "1")]
    aes_k: Option<Vec<u8>>,
    #[prost(bytes = "vec", optional, tag = "2")]
    k_nonce: Option<Vec<u8>>,
}

/// The [`HistoryError::Recovery`] code of a PIN this computer found wrong
/// itself (its OPAQUE envelope did not open). Other codes are the HSM's own
/// refusals and do not mean the PIN is wrong.
pub const WRONG_PIN: &str = "incorrect recovery PIN";

/// MX `GetBackup`. [`HistoryError::NoBackup`] when the account has none.
pub async fn get_backup(http: &HttpClient) -> Result<Backup, HistoryError> {
    let backup: Option<Backup> =
        request(http, &FETCH_BACKUP_IDS, "xfb_backup", &json!({}), false).await?;
    match backup {
        Some(b) if !b.id.is_empty() && b.vesta_id().is_some() => Ok(b),
        _ => Err(HistoryError::NoBackup),
    }
}

/// MX `RecoverPIN`: log in to the HSM with the PIN and get the 40-byte
/// recovery code. A wrong PIN is [`HistoryError::Recovery`] with the attempts left.
pub async fn recover_pin(
    http: &HttpClient,
    backup: &Backup,
    pin: &str,
) -> Result<Vec<u8>, HistoryError> {
    let vesta_id = backup.vesta_id().ok_or(HistoryError::NoBackup)?;
    let mut variables = serde_json::Map::new();
    variables.insert("fbid".into(), json!(vesta_id));
    variables.insert("product_use_case".into(), json!("MSGR_ENC_BACKUP"));
    variables.insert("vesta_client_api_version".into(), json!(6));
    let init: Option<Init> = request(
        http,
        &VESTA_INIT,
        "fbid_based_auth_layer_vesta_login_init",
        &json!({ "request": Value::Object(variables.clone()) }),
        false,
    )
    .await?;
    let init = match init {
        Some(i) if i.registered == Some(true) => i,
        _ => return Err(HistoryError::NoBackup),
    };
    if init.attempts_remaining == Some(0) {
        return Err(HistoryError::Recovery {
            code: "no attempts remaining".into(),
            attempts_remaining: Some(0),
        });
    }
    if !verify_hsm_key(&init.rsa_key, &init.rsa_signature)
        || !verify_hsm_key(&init.ed25519_key, &init.ed25519_signature)
        || init.ed25519_key.len() != 32
    {
        return Err(HistoryError::protocol(
            "invalid Messenger recovery server signature",
        ));
    }
    let login = Login::begin(pin)?;
    variables.insert("vesta_client_protocol_version".into(), json!(1));
    variables.insert(
        "base64url_encoded_opaque_l1".into(),
        json!(b64url::encode(login.message())),
    );
    let begin: Option<Begin> = request(
        http,
        &VESTA_BEGIN,
        "fbid_based_auth_layer_vesta_begin_login",
        &json!({ "input": Value::Object(variables.clone()) }),
        false,
    )
    .await?;
    let begin =
        begin.ok_or_else(|| HistoryError::protocol("missing Messenger recovery response"))?;
    let signed = [&[2u8][..], &begin.l2].concat();
    let ed = ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, &init.ed25519_key);
    if ed.verify(&signed, &begin.signature).is_err() {
        return Err(HistoryError::protocol(
            "invalid Messenger recovery response signature",
        ));
    }
    let result = match login.finish(&begin.l2) {
        Ok(r) => r,
        Err(HistoryError::WrongPin) => {
            return Err(HistoryError::Recovery {
                code: WRONG_PIN.into(),
                attempts_remaining: init.attempts_remaining.map(|n| (n - 1).max(0)),
            });
        }
        Err(e) => return Err(e),
    };
    variables.remove("base64url_encoded_opaque_l1");
    variables.insert(
        "base64url_encoded_opaque_l3".into(),
        json!(b64url::encode(&result.message)),
    );
    let finish: Option<Finish> = request(
        http,
        &VESTA_FINISH,
        "fbid_based_auth_layer_vesta_finish_login_v2",
        &json!({ "input": Value::Object(variables) }),
        false,
    )
    .await?;
    let finish =
        finish.ok_or_else(|| HistoryError::protocol("missing Messenger recovery result"))?;
    if finish.kind == "XFBVestaError" || finish.success != Some(true) {
        return Err(HistoryError::Recovery {
            code: finish.error_code,
            attempts_remaining: finish.attempts_remaining,
        });
    }
    unpack_login_payload(&finish.payload, &result.session_key, &result.export_key)
}

/// MX `unpackLoginPayload`: the recovery code, sealed for this login's
/// session key, then for the PIN's export key.
fn unpack_login_payload(
    payload: &[u8],
    session_key: &[u8],
    export_key: &[u8],
) -> Result<Vec<u8>, HistoryError> {
    let outer = LoginPayload::decode(payload)
        .map_err(|e| HistoryError::protocol(format!("invalid recovery payload: {e}")))?;
    let plain = crypto::open_gcm128(
        session_key,
        outer.rk_nonce.as_deref().unwrap_or_default(),
        outer
            .backup_key_data_encrypted
            .as_deref()
            .unwrap_or_default(),
    )?;
    let inner = BackupKeyData::decode(plain.as_slice())
        .map_err(|e| HistoryError::protocol(format!("invalid recovery key data: {e}")))?;
    crypto::open_gcm128(
        export_key,
        inner.k_nonce.as_deref().unwrap_or_default(),
        inner.aes_k.as_deref().unwrap_or_default(),
    )
}

/// The value and length of the DER element at the start of `der`.
fn der_element(der: &[u8], tag: u8) -> Option<(&[u8], &[u8])> {
    let (&t, rest) = der.split_first()?;
    if t != tag {
        return None;
    }
    let (&first, mut rest) = rest.split_first()?;
    let len = if first < 0x80 {
        first as usize
    } else {
        let n = (first & 0x7F) as usize;
        if n == 0 || n > 4 || rest.len() < n {
            return None;
        }
        let len = rest[..n]
            .iter()
            .fold(0usize, |acc, &b| (acc << 8) | b as usize);
        rest = &rest[n..];
        len
    };
    (rest.len() >= len).then(|| rest.split_at(len))
}

/// The PKCS#1 `RSAPublicKey` inside an RSA SubjectPublicKeyInfo.
fn rsa_public_key(spki: &[u8]) -> Option<&[u8]> {
    let (body, _) = der_element(spki, 0x30)?;
    let (_algorithm, rest) = der_element(body, 0x30)?;
    let (bits, _) = der_element(rest, 0x03)?;
    bits.strip_prefix(&[0])
}

/// MX `verifyHSMKey`: an RSA PKCS#1 v1.5 SHA-256 signature by a trust root.
fn verify_hsm_key(key: &[u8], signature: &[u8]) -> bool {
    TRUST_ROOTS.iter().any(|root| {
        let Ok(der) = STANDARD.decode(root) else {
            return false;
        };
        let Some(public) = rsa_public_key(&der) else {
            return false;
        };
        ring::signature::UnparsedPublicKey::new(
            &ring::signature::RSA_PKCS1_2048_8192_SHA256,
            public,
        )
        .verify(key, signature)
        .is_ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes_gcm::aead::{Aead, KeyInit};

    #[test]
    fn trust_roots_parse_as_rsa_keys() {
        for root in TRUST_ROOTS {
            let der = STANDARD.decode(root).unwrap();
            let key = rsa_public_key(&der).unwrap();
            assert_eq!(key[0], 0x30);
        }
        assert!(!verify_hsm_key(b"key", &[0u8; 384]));
    }

    #[test]
    fn backup_ids_are_read_like_go() {
        let backup: Backup = serde_json::from_str(
            r#"{"id":"77","encryption_management_delegator_id":null,
                "virtual_devices":[{"device_type":"HSM","client_generated_id":"h1"},
                                   {"device_type":"OTHER","client_generated_id":"x"}]}"#,
        )
        .unwrap();
        assert_eq!(backup.vesta_id(), Some("h1"));
        assert_eq!(backup.delegator_id, "");
        let none: Backup = serde_json::from_str(r#"{"id":"77","virtual_devices":null}"#).unwrap();
        assert_eq!(none.vesta_id(), None);
    }

    #[test]
    fn login_payload_unpacks_to_the_recovery_code() {
        let session = [1u8; 64];
        let export = [2u8; 64];
        let code = b"2A3456789012345678901234567890123456789X".to_vec();
        let seal = |key: &[u8; 64], nonce: [u8; 12], data: &[u8]| {
            let k: [u8; 16] = key[..16].try_into().unwrap();
            aes_gcm::Aes128Gcm::new(&k.into())
                .encrypt(&nonce.into(), data)
                .unwrap()
        };
        let inner = BackupKeyData {
            aes_k: Some(seal(&export, [3; 12], &code)),
            k_nonce: Some(vec![3; 12]),
        };
        let outer = LoginPayload {
            backup_key_data_encrypted: Some(seal(&session, [4; 12], &inner.encode_to_vec())),
            rk_nonce: Some(vec![4; 12]),
        };
        assert_eq!(
            unpack_login_payload(&outer.encode_to_vec(), &session, &export).unwrap(),
            code
        );
        assert!(unpack_login_payload(&outer.encode_to_vec(), &export, &session).is_err());
    }
}
