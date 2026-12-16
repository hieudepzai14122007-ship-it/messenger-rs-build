//! Long-lived keys and addresses: identity key pair, one-time and signed
//! prekeys, prekey bundles, registration ids, and who a session belongs to.
//!
//! Ported from `keys/identity`, `keys/prekey`, `state/record` (PreKeyRecord,
//! SignedPreKeyRecord), `protocol` (addresses) and `util/keyhelper` of
//! libsignal-protocol-go (GPL-3.0). Records persist as the
//! `LocalStorageProtocol.proto` structures.

use std::fmt;

use prost::Message;

use super::Error;
use super::curve::{
    KeyPair, PublicKey, calculate_signature, deserialize_public_key, serialize_public_key,
};
use super::proto;

/// Id of the "last resort" prekey, never deleted after use (`medium.MaxValue`).
pub const LAST_RESORT_PRE_KEY_ID: u32 = 0xFF_FFFF;

/// Our long-term identity key pair.
#[derive(Clone, PartialEq, Eq)]
pub struct IdentityKeyPair {
    pub public: [u8; 32],
    pub private: [u8; 32],
}

impl IdentityKeyPair {
    /// A new random identity; generated once per device.
    pub fn generate() -> Self {
        KeyPair::generate().into()
    }

    /// The identity of an existing private key (clamped first).
    pub fn from_private(private: [u8; 32]) -> Self {
        KeyPair::from_private(private).into()
    }

    pub fn key_pair(&self) -> KeyPair {
        KeyPair {
            private: self.private,
            public: self.public,
        }
    }

    /// `IdentityKeyPairStructure` bytes (public key with its type byte).
    pub fn serialize(&self) -> Vec<u8> {
        proto::IdentityKeyPairStructure {
            public_key: Some(serialize_public_key(&self.public).to_vec()),
            private_key: Some(self.private.to_vec()),
        }
        .encode_to_vec()
    }

    pub fn deserialize(bytes: &[u8]) -> Result<Self, Error> {
        let structure = proto::IdentityKeyPairStructure::decode(bytes).map_err(record_error)?;
        Ok(Self {
            public: deserialize_public_key(&required(structure.public_key, "public key")?)?,
            private: private_key(structure.private_key)?,
        })
    }
}

impl From<KeyPair> for IdentityKeyPair {
    fn from(pair: KeyPair) -> Self {
        Self {
            public: pair.public,
            private: pair.private,
        }
    }
}

impl fmt::Debug for IdentityKeyPair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IdentityKeyPair")
            .field("public", &super::curve::hex(&self.public))
            .finish_non_exhaustive()
    }
}

/// A random registration id, as `keyhelper.GenerateRegistrationID` (and
/// whatsmeow) make it: any 32-bit value.
pub fn generate_registration_id() -> u32 {
    rand::random()
}

/// A one-time prekey.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreKeyRecord {
    pub id: u32,
    pub key_pair: KeyPair,
}

impl PreKeyRecord {
    pub fn generate(id: u32) -> Self {
        Self {
            id,
            key_pair: KeyPair::generate(),
        }
    }

    /// `PreKeyRecordStructure` bytes.
    pub fn serialize(&self) -> Vec<u8> {
        proto::PreKeyRecordStructure {
            id: Some(self.id),
            public_key: Some(self.key_pair.serialized_public().to_vec()),
            private_key: Some(self.key_pair.private.to_vec()),
        }
        .encode_to_vec()
    }

    pub fn deserialize(bytes: &[u8]) -> Result<Self, Error> {
        let structure = proto::PreKeyRecordStructure::decode(bytes).map_err(record_error)?;
        Ok(Self {
            id: required(structure.id, "prekey id")?,
            key_pair: KeyPair {
                public: deserialize_public_key(&required(structure.public_key, "public key")?)?,
                private: private_key(structure.private_key)?,
            },
        })
    }
}

/// The medium-term prekey, signed by the identity key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedPreKeyRecord {
    pub id: u32,
    pub key_pair: KeyPair,
    /// XEdDSA signature of the 33-byte serialized public key.
    pub signature: [u8; 64],
    /// Unix seconds, as Go's `keyhelper.GenerateSignedPreKey` stores it.
    pub timestamp: u64,
}

impl SignedPreKeyRecord {
    /// A new signed prekey, signed with `identity`.
    pub fn generate(identity: &IdentityKeyPair, id: u32) -> Self {
        let key_pair = KeyPair::generate();
        let signature = calculate_signature(&identity.private, &key_pair.serialized_public());
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        Self {
            id,
            key_pair,
            signature,
            timestamp,
        }
    }

    /// `SignedPreKeyRecordStructure` bytes.
    pub fn serialize(&self) -> Vec<u8> {
        proto::SignedPreKeyRecordStructure {
            id: Some(self.id),
            public_key: Some(self.key_pair.serialized_public().to_vec()),
            private_key: Some(self.key_pair.private.to_vec()),
            signature: Some(self.signature.to_vec()),
            timestamp: Some(self.timestamp),
        }
        .encode_to_vec()
    }

    pub fn deserialize(bytes: &[u8]) -> Result<Self, Error> {
        let structure = proto::SignedPreKeyRecordStructure::decode(bytes).map_err(record_error)?;
        let signature = required(structure.signature, "signature")?;
        Ok(Self {
            id: required(structure.id, "signed prekey id")?,
            key_pair: KeyPair {
                public: deserialize_public_key(&required(structure.public_key, "public key")?)?,
                private: private_key(structure.private_key)?,
            },
            signature: signature
                .try_into()
                .map_err(|_| Error::InvalidRecord("signature is not 64 bytes".into()))?,
            timestamp: structure.timestamp.unwrap_or(0),
        })
    }
}

/// What the server hands out to start a session with one device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreKeyBundle {
    pub registration_id: u32,
    pub device_id: u32,
    /// A one-time prekey, when the device still had one.
    pub pre_key: Option<(u32, PublicKey)>,
    pub signed_pre_key_id: u32,
    pub signed_pre_key: PublicKey,
    pub signed_pre_key_signature: [u8; 64],
    pub identity_key: PublicKey,
}

/// One device of one user: Signal sessions are per address.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ProtocolAddress {
    pub name: String,
    pub device_id: u32,
}

impl ProtocolAddress {
    pub fn new(name: impl Into<String>, device_id: u32) -> Self {
        Self {
            name: name.into(),
            device_id,
        }
    }
}

/// "name:device", the key whatsmeow stores sessions and identities under.
impl fmt::Display for ProtocolAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.name, self.device_id)
    }
}

/// One sender in one group: sender keys are per (group, sender device).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SenderKeyName {
    pub group_id: String,
    pub sender: ProtocolAddress,
}

impl SenderKeyName {
    pub fn new(group_id: impl Into<String>, sender: ProtocolAddress) -> Self {
        Self {
            group_id: group_id.into(),
            sender,
        }
    }
}

pub(crate) fn record_error(err: prost::DecodeError) -> Error {
    Error::InvalidRecord(err.to_string())
}

pub(crate) fn required<T>(value: Option<T>, what: &str) -> Result<T, Error> {
    value.ok_or_else(|| Error::InvalidRecord(format!("missing {what}")))
}

pub(crate) fn private_key(bytes: Option<Vec<u8>>) -> Result<[u8; 32], Error> {
    required(bytes, "private key")?
        .try_into()
        .map_err(|_| Error::InvalidRecord("private key is not 32 bytes".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::e2ee::signal::curve::verify_signature;

    #[test]
    fn address_display_like_go() {
        let address = ProtocolAddress::new("12345_1", 7);
        assert_eq!(address.to_string(), "12345_1:7");
    }

    #[test]
    fn signed_pre_key_signs_serialized_public_key() {
        let identity = IdentityKeyPair::generate();
        let signed = SignedPreKeyRecord::generate(&identity, 1);
        let mut serialized = vec![0x05];
        serialized.extend_from_slice(&signed.key_pair.public);
        assert!(verify_signature(
            &identity.public,
            &serialized,
            &signed.signature
        ));
        // Not over the raw 32 bytes.
        assert!(!verify_signature(
            &identity.public,
            &signed.key_pair.public,
            &signed.signature
        ));
    }

    #[test]
    fn records_round_trip() {
        let identity = IdentityKeyPair::generate();
        assert_eq!(
            IdentityKeyPair::deserialize(&identity.serialize()).unwrap(),
            identity
        );
        let pre_key = PreKeyRecord::generate(42);
        assert_eq!(
            PreKeyRecord::deserialize(&pre_key.serialize()).unwrap(),
            pre_key
        );
        let signed = SignedPreKeyRecord::generate(&identity, 3);
        assert_eq!(
            SignedPreKeyRecord::deserialize(&signed.serialize()).unwrap(),
            signed
        );
        assert!(PreKeyRecord::deserialize(&[0xFF, 0x01]).is_err());
        assert!(SignedPreKeyRecord::deserialize(&[]).is_err());
    }
}
