//! The backup's "virtual device" (opened with the recovery code), its chain of
//! epoch keys, and joining this computer to the backup as a device.
//!
//! Ported from mautrix-meta's `securehistory/device.go`, `epochs.go` and
//! `enrollment.go`.

use std::collections::BTreeMap;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use curve25519_dalek::Scalar;
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::Sha256;

use super::crypto::{base64_value, decrypt_data, decrypt_public, fingerprint, hkdf_sha256};
use super::{ADD_DEVICE, FETCH_VIRTUAL_DEVICE, HistoryError, b64, request};
use crate::e2ee::signal::{self as curve, KeyPair};
use crate::proto::http::HttpClient;

/// One epoch of the backup: messages of a period are encrypted with keys
/// derived from its root key.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Epoch {
    pub id: String,
    /// A small decimal number, as ASCII digits.
    #[serde(with = "b64")]
    pub anon_id: Vec<u8>,
    #[serde(with = "b64")]
    pub root_key: Vec<u8>,
}

impl std::fmt::Debug for Epoch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Epoch")
            .field("id", &self.id)
            .field("anon_id", &String::from_utf8_lossy(&self.anon_id))
            .finish_non_exhaustive()
    }
}

/// This computer as a device of the backup (MX `Device`): what it needs to
/// ask for and decrypt archived messages. Secret: kept only in the sealed
/// `e2ee` folder.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub backup_id: String,
    #[serde(with = "b64")]
    pub storage_public_key: Vec<u8>,
    #[serde(with = "b64")]
    pub storage_private_key: Vec<u8>,
    #[serde(with = "b64")]
    pub mailbox_root_key: Vec<u8>,
    #[serde(with = "b64")]
    pub ocmf_client_state: Vec<u8>,
    pub epochs: BTreeMap<String, Epoch>,
}

impl std::fmt::Debug for Device {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Device")
            .field("id", &self.id)
            .field("backup_id", &self.backup_id)
            .field("epochs", &self.epochs.len())
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct EncryptedSecrets {
    #[serde(default, rename = "encrypted_epoch_anon_id", with = "b64")]
    pub epoch_anon_id: Vec<u8>,
    #[serde(default, rename = "encrypted_epoch_root_key", with = "b64")]
    pub epoch_root_key: Vec<u8>,
    #[serde(default, rename = "encrypted_epoch_storage_private_key", with = "b64")]
    pub epoch_storage_private_key: Vec<u8>,
    #[serde(default, rename = "encrypted_mailbox_root_key_blob", with = "b64")]
    pub mailbox_root_key: Vec<u8>,
    #[serde(default, rename = "encrypted_ocmf_client_state", with = "b64")]
    pub ocmf_client_state: Vec<u8>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct EpochData {
    #[serde(default, rename = "epoch_anon_id", with = "b64")]
    pub anon_id: Vec<u8>,
    #[serde(default, rename = "epoch_root_key", with = "b64")]
    pub root_key: Vec<u8>,
}

/// MX `SyncEpoch`: an epoch as the server lists it.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct SyncEpoch {
    #[serde(default, rename = "epoch_id", deserialize_with = "super::string")]
    pub id: String,
    #[serde(default, rename = "epoch_anon_id", deserialize_with = "super::string")]
    pub anon_id: String,
    #[serde(default, rename = "epoch_auth_public_key", with = "b64")]
    pub auth_public_key: Vec<u8>,
    #[serde(default, rename = "encrypted_epoch_key", with = "b64")]
    pub encrypted_key: Vec<u8>,
    #[serde(default, rename = "next_epoch_id", deserialize_with = "super::string")]
    pub next_id: String,
    #[serde(default, rename = "prev_epoch_id", deserialize_with = "super::string")]
    pub previous_id: String,
    #[serde(default, rename = "epoch_data_v2")]
    pub encrypted_data: Option<EpochData>,
}

/// MX `VirtualDeviceInfo`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct VirtualDeviceInfo {
    #[serde(default, rename = "encrypted_secret_values")]
    pub secrets: Option<EncryptedSecrets>,
    #[serde(default, rename = "epoch_id", deserialize_with = "super::string")]
    pub epoch_id: String,
    #[serde(default, rename = "epoch_storage_public_key", with = "b64")]
    pub epoch_storage_public_key: Vec<u8>,
    #[serde(default, rename = "last_epoch_id", deserialize_with = "super::string")]
    pub last_epoch_id: String,
    #[serde(default, rename = "sync_epochs")]
    pub epochs: Option<Vec<SyncEpoch>>,
}

/// The backup's own device, opened with the recovery code.
pub struct VirtualDevice {
    pub id: Vec<u8>,
    blob_key: Vec<u8>,
    pub info: VirtualDeviceInfo,
}

#[derive(Debug, Default, Deserialize)]
struct VirtualDeviceResponse {
    #[serde(default)]
    ok: Option<bool>,
    #[serde(default)]
    error: Option<CodeOnly>,
    #[serde(default)]
    data: Option<VirtualDeviceInfo>,
}

#[derive(Debug, Default, Deserialize)]
struct CodeOnly {
    #[serde(default, deserialize_with = "super::string")]
    code: String,
}

pub(super) fn valid_anon_id(id: &[u8]) -> bool {
    !id.is_empty() && id.len() <= 11 && id.iter().all(u8::is_ascii_digit)
}

/// MX `deriveEpochKey`.
pub(super) fn derive_epoch_key(
    epoch: &Epoch,
    name: &str,
    size: usize,
) -> Result<Vec<u8>, HistoryError> {
    if epoch.root_key.len() != 32 || !valid_anon_id(&epoch.anon_id) {
        return Err(HistoryError::Crypto("invalid Messenger backup epoch"));
    }
    let info = format!("{name}_{}", STANDARD.encode(&epoch.anon_id));
    Ok(hkdf_sha256(&epoch.root_key, None, info.as_bytes(), size))
}

/// MX `deriveVirtualDevice`: the virtual device's id and blob key.
pub(super) fn derive_virtual_device(
    code: &[u8],
    user_id: &str,
) -> Result<(Vec<u8>, Vec<u8>), HistoryError> {
    if code.len() != 40 || (code[0] != b'1' && code[0] != b'2') || user_id.is_empty() {
        return Err(HistoryError::protocol(
            "invalid Messenger recovery code or account",
        ));
    }
    let (secret_len, id_len) = if code[0] == b'1' { (35, 8) } else { (34, 16) };
    let info = format!(
        "BackupRecoveryCode_v{}_{}_{user_id}",
        code[0] as char, code[1] as char
    );
    let derived = hkdf_sha256(&code[2..2 + secret_len], None, info.as_bytes(), id_len + 32);
    Ok((derived[..id_len].to_vec(), derived[id_len..].to_vec()))
}

/// MX `GetVirtualDevice`.
pub async fn get_virtual_device(
    http: &HttpClient,
    backup: &super::vesta::Backup,
    user_id: i64,
    code: &[u8],
) -> Result<VirtualDevice, HistoryError> {
    if backup.id.is_empty() {
        return Err(HistoryError::NoBackup);
    }
    let owner = if backup.delegator_id.is_empty() {
        if user_id <= 0 {
            return Err(HistoryError::protocol("invalid Messenger recovery account"));
        }
        user_id.to_string()
    } else {
        backup.delegator_id.clone()
    };
    let (id, blob_key) = derive_virtual_device(code, &owner)?;
    let response: Option<VirtualDeviceResponse> = request(
        http,
        &FETCH_VIRTUAL_DEVICE,
        "fetch_virtual_device_info_for_device_addition_v2",
        &json!({ "request_uuid": owner, "virtual_device_id": STANDARD.encode(&id) }),
        false,
    )
    .await?;
    match response {
        Some(VirtualDeviceResponse {
            ok: Some(true),
            data: Some(info),
            ..
        }) => Ok(VirtualDevice { id, blob_key, info }),
        Some(VirtualDeviceResponse { error: Some(e), .. }) => Err(HistoryError::protocol(format!(
            "backup device query failed: {}",
            e.code
        ))),
        _ => Err(HistoryError::protocol("backup device query failed")),
    }
}

/// MX `deriveNextEpoch`.
fn derive_next_epoch(
    current: &Epoch,
    next: &SyncEpoch,
    public_key: &[u8],
    private_key: &[u8],
    psk_fingerprint: &str,
) -> Result<Epoch, HistoryError> {
    if !valid_anon_id(next.anon_id.as_bytes()) || current.root_key.len() != 32 {
        return Err(HistoryError::Crypto(
            "invalid Messenger backup forward epoch",
        ));
    }
    let info = format!(
        "epoch_chaining_{}_{}",
        String::from_utf8_lossy(&current.anon_id),
        current.id
    );
    let chain = hkdf_sha256(&current.root_key, None, info.as_bytes(), 64);
    if !psk_fingerprint.is_empty()
        && fingerprint(&chain[32..], "MEBCryptoPreSharedKey") != psk_fingerprint
    {
        return Err(HistoryError::Crypto(
            "backup epoch PSK fingerprint mismatch",
        ));
    }
    let entropy = decrypt_public(
        public_key,
        private_key,
        &next.auth_public_key,
        &chain[32..],
        format!("epoch__{}", next.anon_id).as_bytes(),
        &next.encrypted_key,
    )?;
    Ok(Epoch {
        id: next.id.clone(),
        anon_id: next.anon_id.as_bytes().to_vec(),
        root_key: hkdf_sha256(&entropy, Some(&chain[..32]), b"epoch_root_key", 32),
    })
}

/// MX `decryptEpochValue`.
fn decrypt_epoch_value(key: &[u8], ciphertext: &[u8]) -> Result<Vec<u8>, HistoryError> {
    base64_value(&decrypt_data(key, ciphertext, b"epoch_data_metadata")?)
}

impl VirtualDevice {
    /// MX `decryptSecret`.
    fn decrypt_secret(&self, ciphertext: &[u8], name: &str) -> Result<Vec<u8>, HistoryError> {
        for aad in [
            format!("virtual_device:{name}"),
            "secret_values_metadata".to_string(),
        ] {
            if let Ok(value) = decrypt_data(&self.blob_key, ciphertext, aad.as_bytes())
                && let Ok(decoded) = base64_value(&value)
            {
                return Ok(decoded);
            }
        }
        Err(HistoryError::protocol(format!(
            "failed to decrypt Messenger backup {name}"
        )))
    }

    fn secrets(&self) -> Result<&EncryptedSecrets, HistoryError> {
        self.info
            .secrets
            .as_ref()
            .ok_or_else(|| HistoryError::protocol("missing Messenger backup secrets"))
    }

    /// MX `DeriveEpochs`: every epoch reachable from the virtual device's.
    pub fn derive_epochs(&self) -> Result<BTreeMap<String, Epoch>, HistoryError> {
        let info = &self.info;
        let secrets = self.secrets()?;
        if info.epoch_id.is_empty() || info.last_epoch_id.is_empty() {
            return Err(HistoryError::protocol(
                "missing Messenger backup epoch metadata",
            ));
        }
        let anon_id = self.decrypt_secret(&secrets.epoch_anon_id, "epoch_anon_id")?;
        if !valid_anon_id(&anon_id) {
            return Err(HistoryError::protocol(
                "invalid Messenger backup epoch anonymous ID",
            ));
        }
        let root_key = self.decrypt_secret(&secrets.epoch_root_key, "epoch_root_key")?;
        if root_key.len() != 32 {
            return Err(HistoryError::protocol(
                "invalid Messenger backup epoch root key",
            ));
        }
        let server: BTreeMap<&str, &SyncEpoch> = info
            .epochs
            .iter()
            .flatten()
            .map(|e| (e.id.as_str(), e))
            .collect();
        let base = Epoch {
            id: info.epoch_id.clone(),
            anon_id,
            root_key,
        };
        let mut epochs = BTreeMap::from([(base.id.clone(), base.clone())]);
        if base.id != info.last_epoch_id {
            let private_key = self.decrypt_secret(
                &secrets.epoch_storage_private_key,
                "epoch_storage_private_key",
            )?;
            let mut current = base.clone();
            while current.id != info.last_epoch_id {
                let next_id = match server.get(current.id.as_str()) {
                    Some(s) if !s.next_id.is_empty() => s.next_id.clone(),
                    _ => {
                        return Err(HistoryError::protocol(
                            "missing Messenger backup forward epoch edge",
                        ));
                    }
                };
                if epochs.contains_key(&next_id) {
                    return Err(HistoryError::protocol(
                        "cycle in Messenger backup epoch chain",
                    ));
                }
                let next = server.get(next_id.as_str()).ok_or_else(|| {
                    HistoryError::protocol("missing Messenger backup forward epoch")
                })?;
                current = derive_next_epoch(
                    &current,
                    next,
                    &info.epoch_storage_public_key,
                    &private_key,
                    "",
                )?;
                epochs.insert(current.id.clone(), current.clone());
            }
        }
        let mut current = base;
        while let Some(s) = server
            .get(current.id.as_str())
            .filter(|s| !s.previous_id.is_empty())
        {
            if epochs.contains_key(&s.previous_id) {
                return Err(HistoryError::protocol(
                    "cycle in Messenger backup epoch chain",
                ));
            }
            let (Some(previous), Some(data)) = (
                server.get(s.previous_id.as_str()),
                s.encrypted_data.as_ref(),
            ) else {
                return Err(HistoryError::protocol(
                    "missing or unsupported Messenger backup epoch edge",
                ));
            };
            let key = derive_epoch_key(&current, "epoch_data_storage", 32)?;
            let anon_id = decrypt_epoch_value(&key, &data.anon_id)?;
            let root_key = decrypt_epoch_value(&key, &data.root_key)?;
            if !valid_anon_id(&anon_id) || root_key.len() != 32 {
                return Err(HistoryError::protocol(
                    "invalid recovered Messenger backup epoch",
                ));
            }
            current = Epoch {
                id: previous.id.clone(),
                anon_id,
                root_key,
            };
            epochs.insert(current.id.clone(), current.clone());
        }
        Ok(epochs)
    }

    /// MX `PrepareDevice`: new keys for this computer, and what to tell the
    /// server about them. `registration_id` is the web session id and
    /// `armadillo` this computer's encrypted-chat identity key pair.
    pub fn prepare_device(
        &self,
        backup_id: &str,
        registration_id: &str,
        armadillo: &KeyPair,
        epochs: BTreeMap<String, Epoch>,
    ) -> Result<Enrollment, HistoryError> {
        let secrets = self.secrets()?;
        if backup_id.is_empty() || registration_id.is_empty() {
            return Err(HistoryError::protocol(
                "missing Messenger backup or connected device identity",
            ));
        }
        let epoch = epochs
            .get(&self.info.last_epoch_id)
            .filter(|e| valid_anon_id(&e.anon_id) && e.root_key.len() == 32)
            .cloned()
            .ok_or_else(|| HistoryError::protocol("missing latest Messenger backup epoch"))?;
        let mailbox_root_key =
            self.decrypt_secret(&secrets.mailbox_root_key, "mailbox_root_key")?;
        let ocmf = self.decrypt_secret(&secrets.ocmf_client_state, "ocmf_client_state")?;
        let (ocmf_client_state, token) = evolve_ocmf(&ocmf)?;
        let device_key = KeyPair::generate();
        let storage_key = KeyPair::generate();
        let auth_key = KeyPair::generate();
        let public_key = [&[255u8, 1][..], &device_key.public].concat();
        let device_epoch_key = derive_epoch_key(&epoch, "epoch_devices", 32)?;
        let mut mac = Hmac::<Sha256>::new_from_slice(&device_epoch_key).expect("any key length");
        mac.update(&public_key);
        let root_fingerprint = hkdf_sha256(
            &epoch.root_key,
            None,
            b"meb/debug/fingerprint/MEBEpochRootKey",
            18,
        );
        let info = DeviceInfo {
            backup_id: backup_id.to_string(),
            base_epoch_id: epoch.id.clone(),
            device_epoch_hmac: mac.finalize().into_bytes().to_vec(),
            device_public_key: public_key.clone(),
            device_registration_id: registration_id.to_string(),
            epoch_storage_pubkey: storage_key.public.to_vec(),
            epoch_storage_pubkey_sig: sign_device_key(&device_key, b'0', &storage_key.public),
            epoch_auth_pubkey: auth_key.public.to_vec(),
            epoch_auth_pubkey_sig: sign_device_key(&device_key, b'1', &auth_key.public),
            epoch_root_key_fingerprint: root_fingerprint,
            ocmf_rotation_token: token,
            virtual_device_id: self.id.clone(),
            armadillo_public_key: armadillo.public.to_vec(),
            armadillo_key_signature: sign_device_key(&device_key, b'3', &armadillo.public),
            labyrinth_key_signature: curve::calculate_signature(&armadillo.private, &public_key)
                .to_vec(),
            occam_only_eligible: true,
            trace_id: uuid::Uuid::new_v4().to_string(),
        };
        Ok(Enrollment {
            device: Device {
                id: String::new(),
                backup_id: backup_id.to_string(),
                storage_public_key: storage_key.public.to_vec(),
                storage_private_key: storage_key.private.to_vec(),
                mailbox_root_key,
                ocmf_client_state,
                epochs,
            },
            info,
        })
    }
}

/// MX `signDeviceKey`.
fn sign_device_key(key: &KeyPair, domain: u8, message: &[u8]) -> Vec<u8> {
    let signed = [&[domain][..], message].concat();
    [
        &[255u8, 3][..],
        &curve::calculate_signature(&key.private, &signed),
    ]
    .concat()
}

/// MX `evolveOCMF`: the state times a random factor, and the factor's inverse
/// for the server.
fn evolve_ocmf(state: &[u8]) -> Result<(Vec<u8>, Vec<u8>), HistoryError> {
    let bad = || HistoryError::protocol("invalid Messenger backup OCMF state");
    let bytes: [u8; 32] = state.try_into().map_err(|_| bad())?;
    let current = Option::<Scalar>::from(Scalar::from_canonical_bytes(bytes)).ok_or_else(bad)?;
    if current == Scalar::ZERO {
        return Err(bad());
    }
    let factor = loop {
        let mut wide = [0u8; 64];
        rand::fill(&mut wide);
        let f = Scalar::from_bytes_mod_order_wide(&wide);
        if f != Scalar::ZERO {
            break f;
        }
    };
    Ok((
        (current * factor).to_bytes().to_vec(),
        factor.invert().to_bytes().to_vec(),
    ))
}

/// MX `DeviceInfo`: sent to the server to join the backup. Field order and
/// names are those of the Go struct.
#[derive(Debug, Clone, Serialize)]
pub struct DeviceInfo {
    pub backup_id: String,
    pub base_epoch_id: String,
    #[serde(with = "b64")]
    pub device_epoch_hmac: Vec<u8>,
    #[serde(with = "b64")]
    pub device_public_key: Vec<u8>,
    pub device_registration_id: String,
    #[serde(with = "b64")]
    pub epoch_storage_pubkey: Vec<u8>,
    #[serde(with = "b64")]
    pub epoch_storage_pubkey_sig: Vec<u8>,
    #[serde(with = "b64")]
    pub epoch_auth_pubkey: Vec<u8>,
    #[serde(with = "b64")]
    pub epoch_auth_pubkey_sig: Vec<u8>,
    #[serde(with = "b64")]
    pub epoch_root_key_fingerprint: Vec<u8>,
    #[serde(with = "b64")]
    pub ocmf_rotation_token: Vec<u8>,
    #[serde(with = "b64")]
    pub virtual_device_id: Vec<u8>,
    #[serde(with = "b64")]
    pub armadillo_public_key: Vec<u8>,
    #[serde(with = "b64")]
    pub armadillo_key_signature: Vec<u8>,
    #[serde(with = "b64")]
    pub labyrinth_key_signature: Vec<u8>,
    pub occam_only_eligible: bool,
    pub trace_id: String,
}

/// A device ready to join, and the request that joins it.
pub struct Enrollment {
    pub device: Device,
    pub info: DeviceInfo,
}

#[derive(Debug, Default, Deserialize)]
struct AddDeviceResponse {
    #[serde(default, deserialize_with = "super::string")]
    device_id: String,
    #[serde(default, deserialize_with = "super::string")]
    code: String,
}

/// MX `AddDevice`: join the backup; the device with its server id.
pub async fn add_device(http: &HttpClient, enrollment: Enrollment) -> Result<Device, HistoryError> {
    let variables = json!({
        "input": {
            "device_info": enrollment.info,
            "family_device_id": "",
            "ls_device_id": "",
            "request_uuid": enrollment.info.trace_id,
        }
    });
    let response: Option<AddDeviceResponse> =
        request(http, &ADD_DEVICE, "xfb_eb_add_device", &variables, true).await?;
    let response =
        response.ok_or_else(|| HistoryError::protocol("backup enrollment returned no result"))?;
    if !response.code.is_empty() {
        return Err(HistoryError::Enrollment(response.code));
    }
    if response.device_id.is_empty() {
        return Err(HistoryError::protocol(
            "backup enrollment returned no device ID",
        ));
    }
    Ok(Device {
        id: response.device_id,
        ..enrollment.device
    })
}

// ---- Epochs that arrive with archived messages ----

#[derive(Debug, Clone, Default, Deserialize)]
pub struct EpochRef {
    #[serde(default, rename = "epoch_id", deserialize_with = "super::string")]
    pub id: String,
    /// The anonymous id in base64.
    #[serde(default, rename = "epoch_anon_id", deserialize_with = "super::string")]
    pub anon_id: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct EpochForwardEdge {
    #[serde(default, with = "b64")]
    pub auth_public_key: Vec<u8>,
    #[serde(default, with = "b64")]
    pub encrypted_entropy: Vec<u8>,
    #[serde(default, rename = "epoch_storage_public_key", with = "b64")]
    pub storage_public_key: Vec<u8>,
    #[serde(default, deserialize_with = "super::string")]
    pub psk_fingerprint: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct EpochEdge {
    #[serde(default, rename = "from_epoch")]
    pub from: EpochRef,
    #[serde(default, rename = "to_epoch")]
    pub to: EpochRef,
    #[serde(default, rename = "backward_edge", with = "b64")]
    pub backward: Vec<u8>,
    #[serde(default, rename = "forward_edge")]
    pub forward: Option<EpochForwardEdge>,
    #[serde(
        default,
        rename = "from_epoch_fingerprint",
        deserialize_with = "super::string"
    )]
    pub from_fingerprint: String,
    #[serde(
        default,
        rename = "to_epoch_fingerprint",
        deserialize_with = "super::string"
    )]
    pub to_fingerprint: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct EpochDerivationSet {
    #[serde(default, rename = "epoch_edges")]
    pub edges: Option<Vec<EpochEdge>>,
}

impl Device {
    /// MX `WithEpochs`: the device with the epochs `set` leads to added.
    ///
    /// Every edge is checked as in MX, but unlike MX one bad edge does not
    /// throw away the others: edges are applied in rounds until none adds
    /// anything (so a chain listed out of order still works), and the errors
    /// of the edges that never applied are returned beside the device.
    pub fn with_epochs(&self, set: &EpochDerivationSet) -> (Device, Vec<HistoryError>) {
        let mut updated = self.clone();
        let mut pending: Vec<&EpochEdge> = set.edges.iter().flatten().collect();
        loop {
            let mut errors = Vec::new();
            let before = pending.len();
            pending.retain(|edge| match updated.apply_edge(edge) {
                Ok(()) => false,
                Err(e) => {
                    errors.push(e);
                    true
                }
            });
            if pending.is_empty() || pending.len() == before {
                return (updated, errors);
            }
        }
    }

    fn apply_edge(&mut self, edge: &EpochEdge) -> Result<(), HistoryError> {
        let source = self
            .epochs
            .get(&edge.from.id)
            .filter(|s| {
                STANDARD.encode(&s.anon_id) == edge.from.anon_id
                    && fingerprint(&s.root_key, "MEBEpochRootKey") == edge.from_fingerprint
            })
            .cloned()
            .ok_or(HistoryError::Crypto("backup epoch source mismatch"))?;
        let anon = STANDARD
            .decode(&edge.to.anon_id)
            .ok()
            .filter(|a| valid_anon_id(a) && !edge.to.id.is_empty())
            .ok_or(HistoryError::Crypto(
                "invalid Messenger backup epoch destination",
            ))?;
        let sequence = |a: &[u8]| -> Result<u64, HistoryError> {
            std::str::from_utf8(a)
                .ok()
                .and_then(|s| s.parse().ok())
                .ok_or(HistoryError::Crypto("invalid epoch number"))
        };
        let (from, to) = (sequence(&source.anon_id)?, sequence(&anon)?);
        let target = if let Some(forward) = &edge.forward {
            if to != from + 1
                || self.storage_public_key != forward.storage_public_key
                || forward.psk_fingerprint.is_empty()
            {
                return Err(HistoryError::Crypto("backup forward epoch mismatch"));
            }
            let next = SyncEpoch {
                id: edge.to.id.clone(),
                anon_id: String::from_utf8(anon).expect("digits"),
                auth_public_key: forward.auth_public_key.clone(),
                encrypted_key: forward.encrypted_entropy.clone(),
                ..Default::default()
            };
            derive_next_epoch(
                &source,
                &next,
                &self.storage_public_key,
                &self.storage_private_key,
                &forward.psk_fingerprint,
            )?
        } else {
            if from != to + 1 || edge.backward.is_empty() {
                return Err(HistoryError::Crypto("backup backward epoch mismatch"));
            }
            let key = derive_epoch_key(&source, "epoch_data_storage", 32)?;
            Epoch {
                id: edge.to.id.clone(),
                anon_id: anon,
                root_key: decrypt_epoch_value(&key, &edge.backward)?,
            }
        };
        if target.root_key.len() != 32
            || fingerprint(&target.root_key, "MEBEpochRootKey") != edge.to_fingerprint
        {
            return Err(HistoryError::Crypto(
                "backup epoch destination fingerprint mismatch",
            ));
        }
        self.epochs.insert(target.id.clone(), target);
        Ok(())
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::e2ee::history::crypto::{encrypt_data, encrypt_public, x25519_public};

    pub(crate) fn epoch(id: &str, anon: &str, key: u8) -> Epoch {
        Epoch {
            id: id.into(),
            anon_id: anon.as_bytes().to_vec(),
            root_key: vec![key; 32],
        }
    }

    fn sealed_b64(key: &[u8], value: &[u8], aad: &str) -> Vec<u8> {
        encrypt_data(key, STANDARD.encode(value).as_bytes(), aad.as_bytes())
    }

    /// A backup with epochs 1000 <- 1001 (the virtual device's) -> 1002 (the last).
    fn virtual_device() -> (VirtualDevice, [u8; 32]) {
        let blob_key = vec![4u8; 32];
        let storage = [8u8; 32];
        let auth = [9u8; 32];
        let base = epoch("1001", "5", 1);
        let old = epoch("1000", "4", 2);
        let chain = hkdf_sha256(&base.root_key, None, b"epoch_chaining_5_1001", 64);
        let entropy = [6u8; 32];
        let forward = encrypt_public(
            &x25519_public(&storage),
            &auth,
            &chain[32..],
            b"epoch__6",
            &entropy,
        );
        let back_key = derive_epoch_key(&base, "epoch_data_storage", 32).unwrap();
        let json = json!({
            "encrypted_secret_values": {
                "encrypted_epoch_anon_id": STANDARD.encode(sealed_b64(&blob_key, b"5", "virtual_device:epoch_anon_id")),
                "encrypted_epoch_root_key": STANDARD.encode(sealed_b64(&blob_key, &base.root_key, "secret_values_metadata")),
                "encrypted_epoch_storage_private_key": STANDARD.encode(sealed_b64(&blob_key, &storage, "virtual_device:epoch_storage_private_key")),
                "encrypted_mailbox_root_key_blob": STANDARD.encode(sealed_b64(&blob_key, &[7u8; 32], "virtual_device:mailbox_root_key")),
                "encrypted_ocmf_client_state": STANDARD.encode(sealed_b64(&blob_key, Scalar::from(5u64).as_bytes(), "virtual_device:ocmf_client_state")),
                "encrypted_orf_client_state_v2": null,
            },
            "epoch_id": "1001",
            "epoch_storage_public_key": STANDARD.encode(x25519_public(&storage)),
            "last_epoch_id": "1002",
            "sync_epochs": [
                {"epoch_id": "1001", "epoch_anon_id": "5", "prev_epoch_id": "1000", "next_epoch_id": "1002",
                 "epoch_data_v2": {
                    "epoch_anon_id": STANDARD.encode(sealed_b64(&back_key, b"4", "epoch_data_metadata")),
                    "epoch_root_key": STANDARD.encode(sealed_b64(&back_key, &old.root_key, "epoch_data_metadata")),
                 }},
                {"epoch_id": "1002", "epoch_anon_id": "6", "prev_epoch_id": "1001", "next_epoch_id": null,
                 "epoch_auth_public_key": STANDARD.encode(x25519_public(&auth)),
                 "encrypted_epoch_key": STANDARD.encode(&forward)},
                {"epoch_id": "1000", "epoch_anon_id": "4", "prev_epoch_id": null},
            ],
        });
        let info: VirtualDeviceInfo = serde_json::from_value(json).unwrap();
        (
            VirtualDevice {
                id: vec![1; 16],
                blob_key,
                info,
            },
            entropy,
        )
    }

    #[test]
    fn epochs_are_derived_both_ways() {
        let (vd, entropy) = virtual_device();
        let epochs = vd.derive_epochs().unwrap();
        assert_eq!(epochs.len(), 3);
        assert_eq!(epochs["1000"], epoch("1000", "4", 2));
        let chain = hkdf_sha256(&[1u8; 32], None, b"epoch_chaining_5_1001", 64);
        let expected = hkdf_sha256(&entropy, Some(&chain[..32]), b"epoch_root_key", 32);
        assert_eq!(epochs["1002"].root_key, expected);
        assert_eq!(epochs["1002"].anon_id, b"6");
    }

    #[test]
    fn device_is_prepared_with_signed_keys() {
        let (vd, _) = virtual_device();
        let epochs = vd.derive_epochs().unwrap();
        let armadillo = KeyPair::generate();
        let enrollment = vd.prepare_device("b1", "sess", &armadillo, epochs).unwrap();
        let info = &enrollment.info;
        assert_eq!(info.base_epoch_id, "1002");
        assert_eq!(enrollment.device.mailbox_root_key, vec![7u8; 32]);
        // The rotation token undoes the evolution of the OCMF state.
        let state = Scalar::from_canonical_bytes(
            enrollment
                .device
                .ocmf_client_state
                .clone()
                .try_into()
                .unwrap(),
        )
        .unwrap();
        let token =
            Scalar::from_canonical_bytes(info.ocmf_rotation_token.clone().try_into().unwrap())
                .unwrap();
        assert_eq!(state * token, Scalar::from(5u64));
        let device_pub: [u8; 32] = info.device_public_key[2..].try_into().unwrap();
        let sig: [u8; 64] = info.epoch_storage_pubkey_sig[2..].try_into().unwrap();
        assert!(curve::verify_signature(
            &device_pub,
            &[&b"0"[..], &info.epoch_storage_pubkey].concat(),
            &sig
        ));
        let lab: [u8; 64] = info.labyrinth_key_signature.clone().try_into().unwrap();
        assert!(curve::verify_signature(
            &armadillo.public,
            &info.device_public_key,
            &lab
        ));
        let json = serde_json::to_value(info).unwrap();
        assert!(json["device_public_key"].is_string());
        assert_eq!(json["occam_only_eligible"], true);
    }

    #[test]
    fn recovery_code_derivation_depends_on_version() {
        let code = b"2A3456789012345678901234567890123456789X";
        let (id, key) = derive_virtual_device(code, "100").unwrap();
        assert_eq!((id.len(), key.len()), (16, 32));
        let mut v1 = *code;
        v1[0] = b'1';
        assert_eq!(derive_virtual_device(&v1, "100").unwrap().0.len(), 8);
        assert!(derive_virtual_device(&code[..39], "100").is_err());
    }

    #[test]
    fn edges_add_epochs_after_checking_fingerprints() {
        let storage = KeyPair::generate();
        let auth = [11u8; 32];
        let current = epoch("1002", "6", 3);
        let mut device = Device {
            id: "d".into(),
            storage_public_key: storage.public.to_vec(),
            storage_private_key: storage.private.to_vec(),
            epochs: BTreeMap::from([("1002".into(), current.clone())]),
            ..Default::default()
        };
        let chain = hkdf_sha256(&current.root_key, None, b"epoch_chaining_6_1002", 64);
        let entropy = [12u8; 32];
        let next_root = hkdf_sha256(&entropy, Some(&chain[..32]), b"epoch_root_key", 32);
        let back_key = derive_epoch_key(&current, "epoch_data_storage", 32).unwrap();
        let older = epoch("1001", "5", 13);
        let set: EpochDerivationSet = serde_json::from_value(json!({"epoch_edges": [
            {"from_epoch": {"epoch_id": "1002", "epoch_anon_id": STANDARD.encode("6")},
             "to_epoch": {"epoch_id": "1003", "epoch_anon_id": STANDARD.encode("7")},
             "forward_edge": {
                "auth_public_key": STANDARD.encode(x25519_public(&auth)),
                "encrypted_entropy": STANDARD.encode(encrypt_public(&storage.public, &auth, &chain[32..], b"epoch__7", &entropy)),
                "epoch_storage_public_key": STANDARD.encode(storage.public),
                "psk_fingerprint": fingerprint(&chain[32..], "MEBCryptoPreSharedKey"),
             },
             "from_epoch_fingerprint": fingerprint(&current.root_key, "MEBEpochRootKey"),
             "to_epoch_fingerprint": fingerprint(&next_root, "MEBEpochRootKey")},
            {"from_epoch": {"epoch_id": "1002", "epoch_anon_id": STANDARD.encode("6")},
             "to_epoch": {"epoch_id": "1001", "epoch_anon_id": STANDARD.encode("5")},
             "backward_edge": STANDARD.encode(sealed_b64(&back_key, &older.root_key, "epoch_data_metadata")),
             "forward_edge": null,
             "from_epoch_fingerprint": fingerprint(&current.root_key, "MEBEpochRootKey"),
             "to_epoch_fingerprint": fingerprint(&older.root_key, "MEBEpochRootKey")},
        ]}))
        .unwrap();
        let (updated, errors) = device.with_epochs(&set);
        assert!(errors.is_empty());
        assert_eq!(updated.epochs["1003"].root_key, next_root);
        assert_eq!(updated.epochs["1001"], older);
        // A wrong fingerprint leaves that epoch out; the good edge still applies.
        let mut bad = set.clone();
        bad.edges.as_mut().unwrap()[1].to_fingerprint = "x".into();
        let (partial, errors) = device.with_epochs(&bad);
        assert_eq!(errors.len(), 1);
        assert!(partial.epochs.contains_key("1003"));
        assert!(!partial.epochs.contains_key("1001"));
        // An edge listed before the one it starts from still applies.
        let back_from_1003 =
            derive_epoch_key(&updated.epochs["1003"], "epoch_data_storage", 32).unwrap();
        let newest_back = epoch("1000", "4", 21);
        let mut chained = set.clone();
        chained.edges.as_mut().unwrap().insert(
            0,
            serde_json::from_value(json!({
                "from_epoch": {"epoch_id": "1003", "epoch_anon_id": STANDARD.encode("7")},
                "to_epoch": {"epoch_id": "1000", "epoch_anon_id": STANDARD.encode("6")},
                "backward_edge": STANDARD.encode(sealed_b64(&back_from_1003, &newest_back.root_key, "epoch_data_metadata")),
                "from_epoch_fingerprint": fingerprint(&next_root, "MEBEpochRootKey"),
                "to_epoch_fingerprint": fingerprint(&newest_back.root_key, "MEBEpochRootKey"),
            }))
            .unwrap(),
        );
        let (all, errors) = device.with_epochs(&chained);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(all.epochs["1000"].root_key, newest_back.root_key);
        // Without the epoch they start from, nothing applies.
        device.epochs.clear();
        let (same, errors) = device.with_epochs(&set);
        assert_eq!(errors.len(), 2);
        assert!(same.epochs.is_empty());
    }
}
