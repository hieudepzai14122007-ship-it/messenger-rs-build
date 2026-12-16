//! Wire formats of the four Signal messages WhatsApp exchanges: SignalMessage
//! ("msg"), PreKeySignalMessage ("pkmsg"), SenderKeyMessage ("skmsg") and
//! SenderKeyDistributionMessage (inside the decrypted payload).
//!
//! Ported from `protocol/` and `serialize/ProtoBufferSerializer.go` of
//! libsignal-protocol-go (GPL-3.0). Every message starts with a version byte
//! (message version in the high nibble, current version in the low one: 0x33);
//! a SignalMessage ends with an 8-byte truncated HMAC, a SenderKeyMessage with
//! a 64-byte XEdDSA signature. MACs and signatures are checked over the bytes
//! as received, so a sender encoding its protobuf differently still verifies.

use prost::Message;

use super::Error;
use super::curve::{
    PublicKey, calculate_signature, deserialize_public_key, serialize_public_key, verify_signature,
};
use super::proto;
use super::ratchet::hmac_sha256;

/// The only protocol version WhatsApp speaks.
pub const CURRENT_VERSION: u8 = 3;
/// Messages at or below this version predate the current protocol.
const UNSUPPORTED_VERSION: u8 = 1;
/// Length of the truncated HMAC-SHA256 at the end of a SignalMessage.
pub const MAC_LENGTH: usize = 8;
/// Length of the XEdDSA signature at the end of a SenderKeyMessage.
pub const SIGNATURE_LENGTH: usize = 64;

/// The leading byte: message version high, current version low.
fn version_byte(version: u8) -> u8 {
    (version << 4) | CURRENT_VERSION
}

/// Reads and checks the version from the leading byte.
fn parse_version(byte: u8, what: &str) -> Result<u8, Error> {
    let version = byte >> 4;
    if version <= UNSUPPORTED_VERSION {
        return Err(Error::LegacyMessage);
    }
    if version > CURRENT_VERSION {
        return Err(Error::InvalidMessage(format!(
            "unknown {what} version {version}"
        )));
    }
    Ok(version)
}

fn decode_error(what: &str) -> impl Fn(prost::DecodeError) -> Error + '_ {
    move |err| Error::InvalidMessage(format!("bad {what}: {err}"))
}

fn incomplete(what: &str) -> Error {
    Error::InvalidMessage(format!("incomplete {what}"))
}

/// The MAC of a SignalMessage: HMAC-SHA256 over sender identity (33 bytes),
/// receiver identity (33 bytes) and the serialized message without its MAC,
/// truncated to 8 bytes. Versions before 3 did not cover the identities.
pub(crate) fn compute_mac(
    version: u8,
    sender_identity: &PublicKey,
    receiver_identity: &PublicKey,
    mac_key: &[u8; 32],
    serialized: &[u8],
) -> [u8; MAC_LENGTH] {
    let sender = serialize_public_key(sender_identity);
    let receiver = serialize_public_key(receiver_identity);
    let full = if version >= 3 {
        hmac_sha256(mac_key, &[&sender, &receiver, serialized])
    } else {
        hmac_sha256(mac_key, &[serialized])
    };
    let mut mac = [0u8; MAC_LENGTH];
    mac.copy_from_slice(&full[..MAC_LENGTH]);
    mac
}

/// A double ratchet message ("msg").
#[derive(Clone, Debug)]
pub struct SignalMessage {
    pub version: u8,
    pub ratchet_key: PublicKey,
    pub counter: u32,
    pub previous_counter: u32,
    pub ciphertext: Vec<u8>,
    serialized: Vec<u8>,
}

impl SignalMessage {
    /// Builds and MACs a message (`protocol.NewSignalMessage`).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        version: u8,
        mac_key: &[u8; 32],
        ratchet_key: PublicKey,
        counter: u32,
        previous_counter: u32,
        ciphertext: Vec<u8>,
        sender_identity: &PublicKey,
        receiver_identity: &PublicKey,
    ) -> Self {
        let body = proto::SignalMessage {
            ratchet_key: Some(serialize_public_key(&ratchet_key).to_vec()),
            counter: Some(counter),
            previous_counter: Some(previous_counter),
            ciphertext: Some(ciphertext.clone()),
        };
        let mut serialized = Vec::with_capacity(1 + body.encoded_len() + MAC_LENGTH);
        serialized.push(version_byte(version));
        body.encode(&mut serialized)
            .expect("a Vec grows to fit the message");
        let mac = compute_mac(
            version,
            sender_identity,
            receiver_identity,
            mac_key,
            &serialized,
        );
        serialized.extend_from_slice(&mac);
        Self {
            version,
            ratchet_key,
            counter,
            previous_counter,
            ciphertext,
            serialized,
        }
    }

    /// Parses a received message; the MAC is checked later, once the keys are
    /// known.
    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() < 1 + MAC_LENGTH {
            return Err(Error::InvalidMessage("signal message too short".into()));
        }
        let version = parse_version(bytes[0], "signal message")?;
        let body = proto::SignalMessage::decode(&bytes[1..bytes.len() - MAC_LENGTH])
            .map_err(decode_error("signal message"))?;
        let (Some(ratchet_key), Some(ciphertext)) = (body.ratchet_key, body.ciphertext) else {
            return Err(incomplete("signal message"));
        };
        Ok(Self {
            version,
            ratchet_key: deserialize_public_key(&ratchet_key)?,
            counter: body.counter.unwrap_or(0),
            previous_counter: body.previous_counter.unwrap_or(0),
            ciphertext,
            serialized: bytes.to_vec(),
        })
    }

    /// The bytes sent on the wire.
    pub fn serialized(&self) -> &[u8] {
        &self.serialized
    }

    /// Checks the MAC against the bytes as received.
    pub(crate) fn verify_mac(
        &self,
        sender_identity: &PublicKey,
        receiver_identity: &PublicKey,
        mac_key: &[u8; 32],
    ) -> bool {
        let split = self.serialized.len() - MAC_LENGTH;
        let ours = compute_mac(
            self.version,
            sender_identity,
            receiver_identity,
            mac_key,
            &self.serialized[..split],
        );
        // Constant-time comparison: fold the differences together.
        ours.iter()
            .zip(&self.serialized[split..])
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
    }
}

/// A message that also starts a session ("pkmsg"): the X3DH parameters
/// around a SignalMessage.
#[derive(Clone, Debug)]
pub struct PreKeySignalMessage {
    pub version: u8,
    pub registration_id: u32,
    pub pre_key_id: Option<u32>,
    pub signed_pre_key_id: u32,
    pub base_key: PublicKey,
    pub identity_key: PublicKey,
    pub message: SignalMessage,
    serialized: Vec<u8>,
}

impl PreKeySignalMessage {
    pub(crate) fn new(
        version: u8,
        registration_id: u32,
        pre_key_id: Option<u32>,
        signed_pre_key_id: u32,
        base_key: PublicKey,
        identity_key: PublicKey,
        message: SignalMessage,
    ) -> Self {
        let body = proto::PreKeySignalMessage {
            registration_id: Some(registration_id),
            pre_key_id,
            signed_pre_key_id: Some(signed_pre_key_id),
            kyber_pre_key_id: None,
            base_key: Some(serialize_public_key(&base_key).to_vec()),
            identity_key: Some(serialize_public_key(&identity_key).to_vec()),
            message: Some(message.serialized().to_vec()),
            kyber_ciphertext: None,
        };
        let mut serialized = Vec::with_capacity(1 + body.encoded_len());
        serialized.push(version_byte(version));
        body.encode(&mut serialized)
            .expect("a Vec grows to fit the message");
        Self {
            version,
            registration_id,
            pre_key_id,
            signed_pre_key_id,
            base_key,
            identity_key,
            message,
            serialized,
        }
    }

    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() < 2 {
            return Err(Error::InvalidMessage("prekey message too short".into()));
        }
        let version = parse_version(bytes[0], "prekey message")?;
        let body = proto::PreKeySignalMessage::decode(&bytes[1..])
            .map_err(decode_error("prekey message"))?;
        let (Some(base_key), Some(identity_key), Some(message)) =
            (body.base_key, body.identity_key, body.message)
        else {
            return Err(incomplete("prekey message"));
        };
        Ok(Self {
            version,
            registration_id: body.registration_id.unwrap_or(0),
            pre_key_id: body.pre_key_id,
            signed_pre_key_id: body.signed_pre_key_id.unwrap_or(0),
            base_key: deserialize_public_key(&base_key)?,
            identity_key: deserialize_public_key(&identity_key)?,
            message: SignalMessage::parse(&message)?,
            serialized: bytes.to_vec(),
        })
    }

    pub fn serialized(&self) -> &[u8] {
        &self.serialized
    }
}

/// A group message ("skmsg"), signed by the sender's signing key.
#[derive(Clone, Debug)]
pub struct SenderKeyMessage {
    pub version: u8,
    pub key_id: u32,
    pub iteration: u32,
    pub ciphertext: Vec<u8>,
    serialized: Vec<u8>,
}

impl SenderKeyMessage {
    /// Builds and signs a message (`protocol.NewSenderKeyMessage`).
    pub(crate) fn new(
        key_id: u32,
        iteration: u32,
        ciphertext: Vec<u8>,
        signing_key: &[u8; 32],
    ) -> Self {
        let body = proto::SenderKeyMessage {
            id: Some(key_id),
            iteration: Some(iteration),
            ciphertext: Some(ciphertext.clone()),
        };
        let mut serialized = Vec::with_capacity(1 + body.encoded_len() + SIGNATURE_LENGTH);
        serialized.push(version_byte(CURRENT_VERSION));
        body.encode(&mut serialized)
            .expect("a Vec grows to fit the message");
        let signature = calculate_signature(signing_key, &serialized);
        serialized.extend_from_slice(&signature);
        Self {
            version: CURRENT_VERSION,
            key_id,
            iteration,
            ciphertext,
            serialized,
        }
    }

    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() < 1 + SIGNATURE_LENGTH {
            return Err(Error::InvalidMessage("sender key message too short".into()));
        }
        let version = parse_version(bytes[0], "sender key message")?;
        let body = proto::SenderKeyMessage::decode(&bytes[1..bytes.len() - SIGNATURE_LENGTH])
            .map_err(decode_error("sender key message"))?;
        let Some(ciphertext) = body.ciphertext else {
            return Err(incomplete("sender key message"));
        };
        Ok(Self {
            version,
            key_id: body.id.unwrap_or(0),
            iteration: body.iteration.unwrap_or(0),
            ciphertext,
            serialized: bytes.to_vec(),
        })
    }

    pub fn serialized(&self) -> &[u8] {
        &self.serialized
    }

    /// Checks the signature over the bytes as received.
    pub(crate) fn verify_signature(&self, signing_key: &PublicKey) -> bool {
        let split = self.serialized.len() - SIGNATURE_LENGTH;
        let mut signature = [0u8; SIGNATURE_LENGTH];
        signature.copy_from_slice(&self.serialized[split..]);
        verify_signature(signing_key, &self.serialized[..split], &signature)
    }
}

/// Hands a sender key chain to the other members of a group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SenderKeyDistributionMessage {
    pub version: u8,
    pub id: u32,
    pub iteration: u32,
    /// The chain key seed; 32 bytes in practice, but like Go any length is
    /// accepted since it is only used as an HMAC key.
    pub chain_key: Vec<u8>,
    pub signing_key: PublicKey,
}

impl SenderKeyDistributionMessage {
    pub fn serialize(&self) -> Vec<u8> {
        let body = proto::SenderKeyDistributionMessage {
            id: Some(self.id),
            iteration: Some(self.iteration),
            chain_key: Some(self.chain_key.clone()),
            signing_key: Some(serialize_public_key(&self.signing_key).to_vec()),
        };
        let mut serialized = Vec::with_capacity(1 + body.encoded_len());
        // Go always writes the current version here, whatever was parsed.
        serialized.push(version_byte(CURRENT_VERSION));
        body.encode(&mut serialized)
            .expect("a Vec grows to fit the message");
        serialized
    }

    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() < 2 {
            return Err(Error::InvalidMessage(
                "sender key distribution message too short".into(),
            ));
        }
        let version = parse_version(bytes[0], "sender key distribution message")?;
        let body = proto::SenderKeyDistributionMessage::decode(&bytes[1..])
            .map_err(decode_error("sender key distribution message"))?;
        let (Some(chain_key), Some(signing_key)) = (body.chain_key, body.signing_key) else {
            return Err(incomplete("sender key distribution message"));
        };
        Ok(Self {
            version,
            id: body.id.unwrap_or(0),
            iteration: body.iteration.unwrap_or(0),
            chain_key,
            signing_key: deserialize_public_key(&signing_key)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::e2ee::signal::curve::KeyPair;

    #[test]
    fn signal_message_layout() {
        let sender = KeyPair::generate();
        let receiver = KeyPair::generate();
        let ratchet = KeyPair::generate();
        let mac_key = [5u8; 32];
        let message = SignalMessage::new(
            3,
            &mac_key,
            ratchet.public,
            7,
            2,
            vec![1; 32],
            &sender.public,
            &receiver.public,
        );
        let bytes = message.serialized();
        assert_eq!(bytes[0], 0x33);
        let parsed = SignalMessage::parse(bytes).unwrap();
        assert_eq!(parsed.version, 3);
        assert_eq!(parsed.ratchet_key, ratchet.public);
        assert_eq!(parsed.counter, 7);
        assert_eq!(parsed.previous_counter, 2);
        assert_eq!(parsed.ciphertext, vec![1; 32]);
        assert!(parsed.verify_mac(&sender.public, &receiver.public, &mac_key));
        // Identities swapped, or another key: no match.
        assert!(!parsed.verify_mac(&receiver.public, &sender.public, &mac_key));
        assert!(!parsed.verify_mac(&sender.public, &receiver.public, &[6; 32]));
    }

    /// Port of Go's `TestSignalMessageMacCoversUnknownFields`: the MAC is
    /// checked over the bytes received, including fields we do not know, not
    /// over a re-encoding.
    #[test]
    fn mac_covers_unknown_fields() {
        let sender = KeyPair::generate();
        let receiver = KeyPair::generate();
        let mut body = proto::SignalMessage {
            ratchet_key: Some(serialize_public_key(&sender.public).to_vec()),
            counter: Some(0),
            previous_counter: Some(0),
            ciphertext: Some(vec![0; 32]),
        }
        .encode_to_vec();
        // Field 7, varint 1.
        body.extend_from_slice(&[7 << 3, 1]);
        let mut serialized = vec![0x33];
        serialized.extend_from_slice(&body);
        let mac_key = [0u8; 32];
        let mac = hmac_sha256(
            &mac_key,
            &[
                &serialize_public_key(&sender.public),
                &serialize_public_key(&receiver.public),
                &serialized,
            ],
        );
        serialized.extend_from_slice(&mac[..MAC_LENGTH]);

        let message = SignalMessage::parse(&serialized).unwrap();
        assert!(message.verify_mac(&sender.public, &receiver.public, &mac_key));
    }

    /// Same for group signatures: another encoder's bytes still verify.
    #[test]
    fn signature_covers_received_bytes() {
        let signing = KeyPair::generate();
        let mut signed = vec![0x33];
        // Fields out of order (ciphertext first), plus an unknown field 9.
        signed.extend_from_slice(&[3 << 3 | 2, 16]);
        signed.extend_from_slice(&[0xAB; 16]);
        signed.extend_from_slice(&[1 << 3, 42, 2 << 3, 7, 9 << 3, 1]);
        let signature = calculate_signature(&signing.private, &signed);
        let mut bytes = signed.clone();
        bytes.extend_from_slice(&signature);

        let message = SenderKeyMessage::parse(&bytes).unwrap();
        assert_eq!((message.key_id, message.iteration), (42, 7));
        assert_eq!(message.ciphertext, vec![0xAB; 16]);
        assert!(message.verify_signature(&signing.public));
    }

    #[test]
    fn malformed_messages_are_errors() {
        let inputs: Vec<Vec<u8>> = vec![
            vec![],
            vec![0x33],
            vec![0x33; 8],
            vec![0x33; 9],
            vec![0x13; 40],
            vec![0x43; 40],
            vec![0x33, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
            (0..200u8).collect(),
        ];
        for input in &inputs {
            assert!(SignalMessage::parse(input).is_err());
            assert!(PreKeySignalMessage::parse(input).is_err());
            assert!(SenderKeyMessage::parse(input).is_err());
            assert!(SenderKeyDistributionMessage::parse(input).is_err());
        }
        assert!(matches!(
            SignalMessage::parse(&[0x13; 40]),
            Err(Error::LegacyMessage)
        ));
    }

    #[test]
    fn sender_key_messages_round_trip() {
        let signing = KeyPair::generate();
        let message = SenderKeyMessage::new(99, 4, vec![2; 16], &signing.private);
        let bytes = message.serialized();
        assert_eq!(bytes[0], 0x33);
        let parsed = SenderKeyMessage::parse(bytes).unwrap();
        assert_eq!((parsed.key_id, parsed.iteration), (99, 4));
        assert!(parsed.verify_signature(&signing.public));
        assert!(!parsed.verify_signature(&KeyPair::generate().public));

        let distribution = SenderKeyDistributionMessage {
            version: 3,
            id: 99,
            iteration: 4,
            chain_key: vec![8; 32],
            signing_key: signing.public,
        };
        let bytes = distribution.serialize();
        assert_eq!(bytes[0], 0x33);
        assert_eq!(
            SenderKeyDistributionMessage::parse(&bytes).unwrap(),
            distribution
        );
    }
}
