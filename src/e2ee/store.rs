//! Everything this device must remember for encrypted chats: its keys, its
//! device number, and the Signal state of every conversation (sessions,
//! contacts' identity keys, one-time prekeys, group sender keys).
//!
//! Losing it means losing the ability to read new messages until the device
//! registers again, so the backend saves it after every change, as JSON in
//! the per-user data folder, readable only by the user (like the cookies).
//! Records are kept as the Signal code serializes them; byte fields are base64.

use std::collections::{BTreeMap, BTreeSet};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Bump when the layout changes in a way old files cannot be read with.
pub const STORE_VERSION: u32 = 1;

/// Byte strings as base64 in JSON.
mod b64 {
    use super::*;

    pub fn serialize<S: Serializer>(v: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&B64.encode(v))
    }

    pub fn deserialize<'de, D: Deserializer<'de>, T: TryFrom<Vec<u8>>>(
        d: D,
    ) -> Result<T, D::Error> {
        let s = String::deserialize(d)?;
        let bytes = B64.decode(s).map_err(serde::de::Error::custom)?;
        T::try_from(bytes).map_err(|_| serde::de::Error::custom("wrong length"))
    }
}

/// A map whose values are byte strings, as base64 in JSON.
mod b64_map {
    use super::*;

    pub fn serialize<K: Serialize + Ord, S: Serializer>(
        m: &BTreeMap<K, Vec<u8>>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        let enc: BTreeMap<&K, String> = m.iter().map(|(k, v)| (k, B64.encode(v))).collect();
        enc.serialize(s)
    }

    pub fn deserialize<'de, K: Deserialize<'de> + Ord, D: Deserializer<'de>>(
        d: D,
    ) -> Result<BTreeMap<K, Vec<u8>>, D::Error> {
        let enc = BTreeMap::<K, String>::deserialize(d)?;
        enc.into_iter()
            .map(|(k, v)| Ok((k, B64.decode(v).map_err(serde::de::Error::custom)?)))
            .collect()
    }
}

/// The long-term keys made once per install.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceKeys {
    /// Private key proving this device to the chat server during the handshake.
    #[serde(with = "b64")]
    pub noise_private: [u8; 32],
    /// The Signal identity: contacts see the public half as this device.
    #[serde(with = "b64")]
    pub identity_private: [u8; 32],
    #[serde(with = "b64")]
    pub identity_public: [u8; 32],
    pub registration_id: u32,
    pub signed_pre_key_id: u32,
    #[serde(with = "b64")]
    pub signed_pre_key_private: [u8; 32],
    #[serde(with = "b64")]
    pub signed_pre_key_public: [u8; 32],
    #[serde(with = "b64")]
    pub signed_pre_key_signature: [u8; 64],
    /// Random per install; the registration server keys the device on it.
    pub device_uuid: String,
}

impl std::fmt::Debug for DeviceKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceKeys")
            .field("registration_id", &self.registration_id)
            .field("device_uuid", &self.device_uuid)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceStore {
    pub version: u32,
    /// The Facebook account these keys belong to; another login starts over.
    pub fbid: String,
    pub keys: DeviceKeys,
    /// Our device number, once registered: the JID is `fbid.N@msgr`.
    pub wa_device_id: Option<u16>,
    /// The next one-time prekey id to generate (ids wrap within 24 bits).
    pub next_pre_key_id: u32,
    /// Prekeys up to this id have been uploaded.
    pub uploaded_pre_key_id: u32,
    /// One-time prekeys not used yet: id -> serialized record.
    #[serde(with = "b64_map")]
    pub pre_keys: BTreeMap<u32, Vec<u8>>,
    /// The ones handed to a single device in a retry receipt: never uploaded.
    #[serde(default)]
    pub given_pre_keys: BTreeSet<u32>,
    /// Signal sessions: "user:device" address -> serialized record.
    #[serde(with = "b64_map")]
    pub sessions: BTreeMap<String, Vec<u8>>,
    /// Contacts' identity keys, trusted on first use: address -> 32-byte key.
    #[serde(with = "b64_map")]
    pub identities: BTreeMap<String, Vec<u8>>,
    /// Group sender keys: "group\nuser:device" -> serialized record.
    #[serde(with = "b64_map")]
    pub sender_keys: BTreeMap<String, Vec<u8>>,
}

impl std::fmt::Debug for DeviceStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceStore")
            .field("fbid", &self.fbid)
            .field("wa_device_id", &self.wa_device_id)
            .field("pre_keys", &self.pre_keys.len())
            .field("sessions", &self.sessions.len())
            .field("sender_keys", &self.sender_keys.len())
            .finish_non_exhaustive()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("unreadable encrypted chat keys: {0}")]
    Parse(#[from] serde_json::Error),
    #[error("encrypted chat keys were saved by a newer version of the app")]
    Version,
}

/// Prekey ids are sent as three bytes, so they stay below 2^24 (and above 0).
pub const MAX_PRE_KEY_ID: u32 = 0xff_ffff;

impl DeviceStore {
    pub fn new(fbid: &str, keys: DeviceKeys) -> Self {
        Self {
            version: STORE_VERSION,
            fbid: fbid.to_owned(),
            keys,
            wa_device_id: None,
            next_pre_key_id: 1,
            uploaded_pre_key_id: 0,
            pre_keys: BTreeMap::new(),
            given_pre_keys: BTreeSet::new(),
            sessions: BTreeMap::new(),
            identities: BTreeMap::new(),
            sender_keys: BTreeMap::new(),
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("the device store always serializes")
    }

    pub fn from_json(s: &str) -> Result<Self, StoreError> {
        let store: Self = serde_json::from_str(s)?;
        if store.version > STORE_VERSION {
            return Err(StoreError::Version);
        }
        Ok(store)
    }

    /// Take the next prekey id, wrapping back to 1 after 2^24 - 1.
    pub fn take_pre_key_id(&mut self) -> u32 {
        let id = self.next_pre_key_id;
        self.next_pre_key_id = if id >= MAX_PRE_KEY_ID { 1 } else { id + 1 };
        id
    }

    /// Prekeys generated but not uploaded yet, oldest first.
    pub fn pending_pre_key_ids(&self) -> Vec<u32> {
        self.pre_keys
            .keys()
            .copied()
            .filter(|&id| id > self.uploaded_pre_key_id && !self.given_pre_keys.contains(&id))
            .collect()
    }

    pub fn uploaded_pre_key_count(&self) -> usize {
        self.pre_keys
            .keys()
            .filter(|&&id| id <= self.uploaded_pre_key_id && !self.given_pre_keys.contains(&id))
            .count()
    }

    pub fn sender_key_id(group: &str, sender: &str) -> String {
        format!("{group}\n{sender}")
    }

    /// Forget every session and identity of one user (all their devices),
    /// e.g. after the server says their identity changed.
    pub fn forget_user(&mut self, user: &str) {
        let prefix = format!("{user}:");
        self.sessions.retain(|k, _| !k.starts_with(&prefix));
        self.identities.retain(|k, _| !k.starts_with(&prefix));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys() -> DeviceKeys {
        DeviceKeys {
            noise_private: [1; 32],
            identity_private: [2; 32],
            identity_public: [3; 32],
            registration_id: 42,
            signed_pre_key_id: 1,
            signed_pre_key_private: [4; 32],
            signed_pre_key_public: [5; 32],
            signed_pre_key_signature: [6; 64],
            device_uuid: "uuid".into(),
        }
    }

    #[test]
    fn json_round_trip() {
        let mut s = DeviceStore::new("100001", keys());
        s.wa_device_id = Some(17);
        s.pre_keys.insert(5, vec![9, 9]);
        s.sessions.insert("100002:0".into(), vec![1, 2, 3]);
        s.identities.insert("100002:0".into(), vec![7; 32]);
        s.sender_keys
            .insert(DeviceStore::sender_key_id("55@g.us", "100002:3"), vec![8]);
        let json = s.to_json();
        assert!(!json.contains("[1,1,1"), "bytes are base64, not arrays");
        assert_eq!(DeviceStore::from_json(&json).unwrap(), s);
        // Secrets stay out of logs.
        let debug = format!("{s:?}");
        assert!(!debug.contains("AQEB"), "{debug}");
    }

    #[test]
    fn reads_files_from_before_given_pre_keys() {
        let s = DeviceStore::new("1", keys());
        let old = s.to_json().replace("\"given_pre_keys\":[],", "");
        assert!(!old.contains("given_pre_keys"));
        assert_eq!(DeviceStore::from_json(&old).unwrap(), s);
    }

    #[test]
    fn rejects_newer_versions_and_bad_lengths() {
        let mut s = DeviceStore::new("1", keys());
        s.version = STORE_VERSION + 1;
        assert!(matches!(
            DeviceStore::from_json(&s.to_json()),
            Err(StoreError::Version)
        ));
        let bad = DeviceStore::new("1", keys())
            .to_json()
            .replace(&B64.encode([1u8; 32]), &B64.encode([1u8; 31]));
        assert!(matches!(
            DeviceStore::from_json(&bad),
            Err(StoreError::Parse(_))
        ));
    }

    #[test]
    fn pre_key_ids_wrap_and_track_uploads() {
        let mut s = DeviceStore::new("1", keys());
        assert_eq!(s.take_pre_key_id(), 1);
        s.next_pre_key_id = MAX_PRE_KEY_ID;
        assert_eq!(s.take_pre_key_id(), MAX_PRE_KEY_ID);
        assert_eq!(s.take_pre_key_id(), 1);

        for id in 1..=5 {
            s.pre_keys.insert(id, vec![]);
        }
        s.uploaded_pre_key_id = 3;
        assert_eq!(s.pending_pre_key_ids(), [4, 5]);
        assert_eq!(s.uploaded_pre_key_count(), 3);
    }

    #[test]
    fn forgetting_a_user_keeps_others() {
        let mut s = DeviceStore::new("1", keys());
        for addr in ["100:0", "100:5", "1000:0"] {
            s.sessions.insert(addr.into(), vec![]);
            s.identities.insert(addr.into(), vec![]);
        }
        s.forget_user("100");
        assert_eq!(s.sessions.keys().collect::<Vec<_>>(), ["1000:0"]);
        assert_eq!(s.identities.len(), 1);
    }
}
