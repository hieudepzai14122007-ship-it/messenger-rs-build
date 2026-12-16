//! The Noise layer under encrypted chats: the `Noise_XX_25519_AESGCM_SHA256`
//! handshake WhatsApp's servers speak, the length-prefixed frames it is carried
//! in, and the transport keys that encrypt every frame after it.
//!
//! Ported from whatsmeow (`socket/noisehandshake.go`, `socket/framesocket.go`,
//! `socket/noisesocket.go`, `handshake.go`; MPL-2.0). The code here is pure:
//! [`super::socket`] moves the bytes.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use curve25519_dalek::MontgomeryPoint;
use hkdf::Hkdf;
use prost::Message;
use sha2::{Digest, Sha256};

use super::pb::{cert, wa6};

/// The protocol name, already 32 bytes long, so it is used as the first hash as is.
pub const NOISE_START_PATTERN: &[u8; 32] = b"Noise_XX_25519_AESGCM_SHA256\0\0\0\0";
/// Sent once before the first frame: "WA", protocol magic 6, binary dictionary version 3.
pub const CONN_HEADER: [u8; 4] = [b'W', b'A', 6, 3];
/// Frames carry a 3-byte length, so they stay below 16 MiB.
pub const FRAME_MAX_SIZE: usize = 1 << 24;

/// The key that signs the intermediate certificate of every chat server.
const WA_CERT_PUB_KEY: [u8; 32] = [
    0x14, 0x23, 0x75, 0x57, 0x4d, 0x0a, 0x58, 0x71, 0x66, 0xaa, 0xe7, 0x1e, 0xbe, 0x51, 0x64, 0x37,
    0xc4, 0xa2, 0x8b, 0x73, 0xe3, 0x69, 0x5c, 0x6c, 0xe1, 0xf7, 0xf9, 0x54, 0x5d, 0xa8, 0xee, 0x6b,
];
const WA_CERT_ISSUER_SERIAL: u32 = 0;

#[derive(Debug, thiserror::Error)]
pub enum NoiseError {
    #[error("frame too large ({0} bytes)")]
    FrameTooLarge(usize),
    #[error("could not decrypt a noise message")]
    Decrypt,
    #[error("the server's public key is invalid")]
    BadKey,
    #[error("malformed handshake message: {0}")]
    Malformed(String),
    #[error("server certificate rejected: {0}")]
    Certificate(String),
}

/// X25519 with the checks Go's `curve25519.X25519` makes: a peer key of low
/// order gives an all-zero secret, which is refused.
pub fn x25519(private: &[u8; 32], public: &[u8; 32]) -> Result<[u8; 32], NoiseError> {
    let shared = MontgomeryPoint(*public).mul_clamped(*private).to_bytes();
    if shared == [0; 32] {
        return Err(NoiseError::BadKey);
    }
    Ok(shared)
}

/// The public half of an X25519 private key.
pub fn x25519_public(private: &[u8; 32]) -> [u8; 32] {
    MontgomeryPoint::mul_base_clamped(*private).to_bytes()
}

/// AES-GCM nonce: 8 zero bytes, then the message counter big-endian.
fn nonce(counter: u32) -> Nonce<aes_gcm::aead::consts::U12> {
    let mut iv = [0u8; 12];
    iv[8..].copy_from_slice(&counter.to_be_bytes());
    iv.into()
}

fn cipher(key: &[u8; 32]) -> Aes256Gcm {
    Aes256Gcm::new(key.into())
}

/// HKDF-SHA256 of `data` with `salt`, 64 bytes split into two keys.
fn extract_and_expand(salt: &[u8; 32], data: &[u8]) -> ([u8; 32], [u8; 32]) {
    let mut okm = [0u8; 64];
    Hkdf::<Sha256>::new(Some(salt), data)
        .expand(&[], &mut okm)
        .expect("64 bytes is a valid HKDF-SHA256 length");
    let (write, read) = okm.split_at(32);
    (write.try_into().unwrap(), read.try_into().unwrap())
}

/// Symmetric state of the handshake: a running hash of everything sent and
/// received, a chaining key ("salt") and the current AES-GCM key.
pub struct NoiseHandshake {
    hash: [u8; 32],
    salt: [u8; 32],
    key: Aes256Gcm,
    counter: u32,
}

impl NoiseHandshake {
    pub fn start(header: &[u8]) -> Self {
        let mut nh = Self {
            hash: *NOISE_START_PATTERN,
            salt: *NOISE_START_PATTERN,
            key: cipher(NOISE_START_PATTERN),
            counter: 0,
        };
        nh.authenticate(header);
        nh
    }

    pub fn authenticate(&mut self, data: &[u8]) {
        let mut h = Sha256::new();
        h.update(self.hash);
        h.update(data);
        self.hash = h.finalize().into();
    }

    fn next_nonce(&mut self) -> Nonce<aes_gcm::aead::consts::U12> {
        let n = nonce(self.counter);
        self.counter = self.counter.wrapping_add(1);
        n
    }

    /// Encrypt with the running hash as associated data, then hash the ciphertext in.
    pub fn encrypt(&mut self, plaintext: &[u8]) -> Vec<u8> {
        let nonce = self.next_nonce();
        let aad = self.hash;
        let ciphertext = self
            .key
            .encrypt(
                &nonce,
                Payload {
                    msg: plaintext,
                    aad: &aad,
                },
            )
            .expect("AES-GCM encryption of a handshake message cannot fail");
        self.authenticate(&ciphertext);
        ciphertext
    }

    pub fn decrypt(&mut self, ciphertext: &[u8]) -> Result<Vec<u8>, NoiseError> {
        let nonce = self.next_nonce();
        let aad = self.hash;
        let plaintext = self
            .key
            .decrypt(
                &nonce,
                Payload {
                    msg: ciphertext,
                    aad: &aad,
                },
            )
            .map_err(|_| NoiseError::Decrypt)?;
        self.authenticate(ciphertext);
        Ok(plaintext)
    }

    pub fn mix_shared_secret(
        &mut self,
        private: &[u8; 32],
        public: &[u8; 32],
    ) -> Result<(), NoiseError> {
        let secret = x25519(private, public)?;
        self.mix_into_key(&secret);
        Ok(())
    }

    pub fn mix_into_key(&mut self, data: &[u8]) {
        self.counter = 0;
        let (write, read) = extract_and_expand(&self.salt, data);
        self.salt = write;
        self.key = cipher(&read);
    }

    /// Split into the two transport keys: the first is ours to write with.
    pub fn finish(self) -> Transport {
        let (write, read) = extract_and_expand(&self.salt, &[]);
        Transport {
            write: CipherState::new(&write),
            read: CipherState::new(&read),
        }
    }

    /// The handshake hash, for tests that check both sides agree.
    #[cfg(test)]
    fn hash(&self) -> [u8; 32] {
        self.hash
    }
}

/// One direction of the transport: a key and a frame counter. The nonce is
/// the count, so frames must be decrypted in the order they were sent.
pub struct CipherState {
    key: Aes256Gcm,
    counter: u32,
}

impl CipherState {
    fn new(key: &[u8; 32]) -> Self {
        Self {
            key: cipher(key),
            counter: 0,
        }
    }

    pub fn seal(&mut self, plaintext: &[u8]) -> Vec<u8> {
        let ciphertext = self
            .key
            .encrypt(&nonce(self.counter), plaintext)
            .expect("AES-GCM encryption of a frame cannot fail");
        self.counter = self.counter.wrapping_add(1);
        ciphertext
    }

    /// Decrypt the next frame. The counter moves on even when a frame fails,
    /// like whatsmeow, so one bad frame does not break every later one.
    pub fn open(&mut self, ciphertext: &[u8]) -> Result<Vec<u8>, NoiseError> {
        let result = self.key.decrypt(&nonce(self.counter), ciphertext);
        self.counter = self.counter.wrapping_add(1);
        result.map_err(|_| NoiseError::Decrypt)
    }
}

/// Keys for frames after the handshake, one per direction.
pub struct Transport {
    pub write: CipherState,
    pub read: CipherState,
}

/// Prefix a frame with its 3-byte big-endian length (and the connection
/// header before the very first frame).
pub fn encode_frame(header: Option<&[u8]>, data: &[u8]) -> Result<Vec<u8>, NoiseError> {
    if data.len() >= FRAME_MAX_SIZE {
        return Err(NoiseError::FrameTooLarge(data.len()));
    }
    let header = header.unwrap_or_default();
    let mut out = Vec::with_capacity(header.len() + 3 + data.len());
    out.extend_from_slice(header);
    out.extend_from_slice(&(data.len() as u32).to_be_bytes()[1..]);
    out.extend_from_slice(data);
    Ok(out)
}

/// Splits the websocket's binary messages back into frames. A frame may span
/// several websocket messages and one message may hold several frames.
#[derive(Default)]
pub struct FrameDecoder {
    buf: Vec<u8>,
}

impl FrameDecoder {
    pub fn push(&mut self, data: &[u8]) -> Vec<Vec<u8>> {
        self.buf.extend_from_slice(data);
        let mut frames = Vec::new();
        let mut start = 0;
        while self.buf.len() - start >= 3 {
            let b = &self.buf[start..];
            let len = (usize::from(b[0]) << 16) | (usize::from(b[1]) << 8) | usize::from(b[2]);
            if b.len() - 3 < len {
                break;
            }
            frames.push(b[3..3 + len].to_vec());
            start += 3 + len;
        }
        self.buf.drain(..start);
        frames
    }
}

/// Our side of the handshake: an ephemeral key pair made for this connection
/// and the device's long-term noise key.
pub struct ClientHandshake {
    nh: NoiseHandshake,
    ephemeral_private: [u8; 32],
}

/// What the server's hello taught us, and the message that completes the handshake.
pub struct HandshakeResult {
    /// The `ClientFinish` message to send as the second frame.
    pub finish_message: Vec<u8>,
    pub transport: Transport,
}

/// Signature check for the certificate chain: `(public key, message, signature)`.
/// XEdDSA over Curve25519; passed in so this module does not depend on the
/// Signal code and tests can substitute their own scheme.
pub type VerifyFn<'a> = &'a (dyn Fn(&[u8; 32], &[u8], &[u8; 64]) -> bool + Sync);

impl ClientHandshake {
    /// Start the handshake; returns the state and the `ClientHello` message to send.
    pub fn new(ephemeral_private: [u8; 32]) -> (Self, Vec<u8>) {
        let ephemeral_public = x25519_public(&ephemeral_private);
        let mut nh = NoiseHandshake::start(&CONN_HEADER);
        nh.authenticate(&ephemeral_public);
        let hello = wa6::HandshakeMessage {
            client_hello: Some(wa6::ClientHello {
                ephemeral: Some(ephemeral_public.to_vec()),
                ..Default::default()
            }),
            ..Default::default()
        }
        .encode_to_vec();
        (
            Self {
                nh,
                ephemeral_private,
            },
            hello,
        )
    }

    /// Process the server's hello, check its certificate, prove our static key
    /// and send the login payload. `now` is Unix time in seconds.
    pub fn finish(
        mut self,
        server_hello: &[u8],
        static_private: &[u8; 32],
        client_payload: &[u8],
        verify: VerifyFn<'_>,
        now: u64,
    ) -> Result<HandshakeResult, NoiseError> {
        let msg = wa6::HandshakeMessage::decode(server_hello)
            .map_err(|e| NoiseError::Malformed(e.to_string()))?;
        let hello = msg
            .server_hello
            .ok_or_else(|| NoiseError::Malformed("no server hello".into()))?;
        let (Some(ephemeral), Some(static_ct), Some(cert_ct)) =
            (hello.ephemeral, hello.r#static, hello.payload)
        else {
            return Err(NoiseError::Malformed(
                "missing parts of the server hello".into(),
            ));
        };
        let server_ephemeral: [u8; 32] = ephemeral
            .as_slice()
            .try_into()
            .map_err(|_| NoiseError::Malformed("server ephemeral key is not 32 bytes".into()))?;

        let nh = &mut self.nh;
        nh.authenticate(&server_ephemeral);
        nh.mix_shared_secret(&self.ephemeral_private, &server_ephemeral)?;

        let server_static: [u8; 32] = nh
            .decrypt(&static_ct)?
            .as_slice()
            .try_into()
            .map_err(|_| NoiseError::Malformed("server static key is not 32 bytes".into()))?;
        nh.mix_shared_secret(&self.ephemeral_private, &server_static)?;

        let cert = nh.decrypt(&cert_ct)?;
        verify_server_cert(&cert, &server_static, verify, now)?;

        let encrypted_static = nh.encrypt(&x25519_public(static_private));
        nh.mix_shared_secret(static_private, &server_ephemeral)?;
        let encrypted_payload = nh.encrypt(client_payload);

        let finish_message = wa6::HandshakeMessage {
            client_finish: Some(wa6::ClientFinish {
                r#static: Some(encrypted_static),
                payload: Some(encrypted_payload),
            }),
            ..Default::default()
        }
        .encode_to_vec();
        Ok(HandshakeResult {
            finish_message,
            transport: self.nh.finish(),
        })
    }
}

fn details_of(
    c: Option<&cert::NoiseCertificate>,
    name: &str,
) -> Result<(Vec<u8>, [u8; 64]), NoiseError> {
    let c = c.ok_or_else(|| NoiseError::Certificate(format!("no {name} certificate")))?;
    let (Some(details), Some(signature)) = (&c.details, &c.signature) else {
        return Err(NoiseError::Certificate(format!(
            "{name} certificate is incomplete"
        )));
    };
    let signature = signature
        .as_slice()
        .try_into()
        .map_err(|_| NoiseError::Certificate(format!("{name} signature is not 64 bytes")))?;
    Ok((details.clone(), signature))
}

fn check_validity(d: &cert::Details, name: &str, now: u64) -> Result<(), NoiseError> {
    if now < d.not_before.unwrap_or(0) {
        return Err(NoiseError::Certificate(format!(
            "{name} certificate is not valid yet"
        )));
    }
    if now > d.not_after.unwrap_or(0) {
        return Err(NoiseError::Certificate(format!(
            "{name} certificate expired"
        )));
    }
    Ok(())
}

/// The server proves its static key with a two-certificate chain rooted in a
/// key built into every client: root signs intermediate, intermediate signs
/// leaf, and the leaf names the static key the server just used.
pub fn verify_server_cert(
    chain: &[u8],
    server_static: &[u8; 32],
    verify: VerifyFn<'_>,
    now: u64,
) -> Result<(), NoiseError> {
    let chain =
        cert::CertChain::decode(chain).map_err(|e| NoiseError::Certificate(e.to_string()))?;
    let (inter_raw, inter_sig) = details_of(chain.intermediate.as_ref(), "intermediate")?;
    let (leaf_raw, leaf_sig) = details_of(chain.leaf.as_ref(), "leaf")?;

    if !verify(&WA_CERT_PUB_KEY, &inter_raw, &inter_sig) {
        return Err(NoiseError::Certificate("bad intermediate signature".into()));
    }
    let inter = cert::Details::decode(&inter_raw[..])
        .map_err(|e| NoiseError::Certificate(e.to_string()))?;
    if inter.issuer_serial.unwrap_or(0) != WA_CERT_ISSUER_SERIAL {
        return Err(NoiseError::Certificate(
            "unexpected intermediate issuer".into(),
        ));
    }
    let inter_key: [u8; 32] = inter
        .key
        .as_deref()
        .unwrap_or_default()
        .try_into()
        .map_err(|_| NoiseError::Certificate("intermediate key is not 32 bytes".into()))?;
    if !verify(&inter_key, &leaf_raw, &leaf_sig) {
        return Err(NoiseError::Certificate("bad leaf signature".into()));
    }
    check_validity(&inter, "intermediate", now)?;

    let leaf =
        cert::Details::decode(&leaf_raw[..]).map_err(|e| NoiseError::Certificate(e.to_string()))?;
    if leaf.issuer_serial.unwrap_or(0) != inter.serial.unwrap_or(0) {
        return Err(NoiseError::Certificate(
            "leaf was not issued by the intermediate".into(),
        ));
    }
    if leaf.key.as_deref() != Some(&server_static[..]) {
        return Err(NoiseError::Certificate(
            "leaf key is not the server's static key".into(),
        ));
    }
    check_validity(&leaf, "leaf", now)
}

/// A server-side counterpart for tests here and in [`super::socket`].
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// A stand-in signature scheme for the chain tests: SHA-256(key || message), twice.
    pub fn fake_sign(key: &[u8; 32], msg: &[u8]) -> [u8; 64] {
        let h: [u8; 32] = Sha256::new()
            .chain_update(key)
            .chain_update(msg)
            .finalize()
            .into();
        let mut sig = [0u8; 64];
        sig[..32].copy_from_slice(&h);
        sig[32..].copy_from_slice(&h);
        sig
    }

    pub fn fake_verify(key: &[u8; 32], msg: &[u8], sig: &[u8; 64]) -> bool {
        fake_sign(key, msg) == *sig
    }

    pub const NOW: u64 = 1_800_000_000;

    pub fn chain_for(server_static: &[u8; 32], now: u64) -> Vec<u8> {
        let inter_key = [9u8; 32];
        let inter = cert::Details {
            serial: Some(77),
            issuer_serial: Some(0),
            key: Some(inter_key.to_vec()),
            not_before: Some(now - 10),
            not_after: Some(now + 10),
        }
        .encode_to_vec();
        let leaf = cert::Details {
            serial: Some(78),
            issuer_serial: Some(77),
            key: Some(server_static.to_vec()),
            not_before: Some(now - 10),
            not_after: Some(now + 10),
        }
        .encode_to_vec();
        cert::CertChain {
            intermediate: Some(cert::NoiseCertificate {
                signature: Some(fake_sign(&WA_CERT_PUB_KEY, &inter).to_vec()),
                details: Some(inter),
            }),
            leaf: Some(cert::NoiseCertificate {
                signature: Some(fake_sign(&inter_key, &leaf).to_vec()),
                details: Some(leaf),
            }),
        }
        .encode_to_vec()
    }

    /// The responder half of XX, written from the Noise spec, so the client is
    /// checked against an independent implementation rather than itself.
    pub struct Server {
        nh: NoiseHandshake,
        ephemeral: [u8; 32],
    }

    impl Server {
        pub fn hello(client_hello: &[u8], now: u64) -> (Self, Vec<u8>) {
            let ephemeral = [0x41; 32];
            let static_key = [0x42; 32];
            let hello = wa6::HandshakeMessage::decode(client_hello).unwrap();
            let client_eph: [u8; 32] = hello
                .client_hello
                .unwrap()
                .ephemeral
                .unwrap()
                .try_into()
                .unwrap();
            let mut nh = NoiseHandshake::start(&CONN_HEADER);
            nh.authenticate(&client_eph);
            let eph_pub = x25519_public(&ephemeral);
            nh.authenticate(&eph_pub);
            nh.mix_shared_secret(&ephemeral, &client_eph).unwrap();
            let static_pub = x25519_public(&static_key);
            let static_ct = nh.encrypt(&static_pub);
            nh.mix_shared_secret(&static_key, &client_eph).unwrap();
            let cert_ct = nh.encrypt(&chain_for(&static_pub, now));
            let msg = wa6::HandshakeMessage {
                server_hello: Some(wa6::ServerHello {
                    ephemeral: Some(eph_pub.to_vec()),
                    r#static: Some(static_ct),
                    payload: Some(cert_ct),
                }),
                ..Default::default()
            }
            .encode_to_vec();
            (Self { nh, ephemeral }, msg)
        }

        /// Returns the client's static public key, the login payload and the
        /// server's transport (whose write key is the client's read key).
        pub fn finish(mut self, finish: &[u8]) -> ([u8; 32], Vec<u8>, Transport) {
            let msg = wa6::HandshakeMessage::decode(finish)
                .unwrap()
                .client_finish
                .unwrap();
            let client_static: [u8; 32] = self
                .nh
                .decrypt(&msg.r#static.unwrap())
                .unwrap()
                .try_into()
                .unwrap();
            self.nh
                .mix_shared_secret(&self.ephemeral, &client_static)
                .unwrap();
            let payload = self.nh.decrypt(&msg.payload.unwrap()).unwrap();
            let (c2s, s2c) = extract_and_expand(&self.nh.salt, &[]);
            let transport = Transport {
                write: CipherState::new(&s2c),
                read: CipherState::new(&c2s),
            };
            (client_static, payload, transport)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use super::testing::*;

    #[test]
    fn pattern_is_used_as_the_initial_hash() {
        assert_eq!(NOISE_START_PATTERN.len(), 32);
        let nh = NoiseHandshake::start(&[]);
        let expected: [u8; 32] = Sha256::new()
            .chain_update(NOISE_START_PATTERN)
            .chain_update([])
            .finalize()
            .into();
        assert_eq!(nh.hash(), expected);
    }

    #[test]
    fn x25519_rfc7748_vector() {
        // RFC 7748 section 6.1.
        let hex = |s: &str| -> [u8; 32] {
            (0..32)
                .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
                .collect::<Vec<_>>()
                .try_into()
                .unwrap()
        };
        let alice = hex("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a");
        let bob_pub = hex("de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f");
        assert_eq!(
            x25519_public(&alice),
            hex("8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a")
        );
        assert_eq!(
            x25519(&alice, &bob_pub).unwrap(),
            hex("4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742")
        );
        assert!(matches!(x25519(&alice, &[0; 32]), Err(NoiseError::BadKey)));
    }

    #[test]
    fn full_handshake_against_a_responder() {
        let (client, hello) = ClientHandshake::new([0x31; 32]);
        let (server, server_hello) = Server::hello(&hello, NOW);
        let static_private = [0x33; 32];
        let result = client
            .finish(
                &server_hello,
                &static_private,
                b"login payload",
                &fake_verify,
                NOW,
            )
            .unwrap();
        let (client_static, payload, mut server_transport) = server.finish(&result.finish_message);
        assert_eq!(client_static, x25519_public(&static_private));
        assert_eq!(payload, b"login payload");

        let mut client_transport = result.transport;
        for i in 0..3u8 {
            let up = client_transport.write.seal(&[i; 5]);
            assert_eq!(server_transport.read.open(&up).unwrap(), [i; 5]);
            let down = server_transport.write.seal(&[i + 100; 7]);
            assert_eq!(client_transport.read.open(&down).unwrap(), [i + 100; 7]);
        }
        // A frame decrypted out of turn fails, and the counter still moves on.
        let a = server_transport.write.seal(b"a");
        let b = server_transport.write.seal(b"b");
        assert!(client_transport.read.open(&b).is_err());
        assert!(client_transport.read.open(&a).is_err());
    }

    #[test]
    fn handshake_rejects_a_forged_certificate() {
        let (client, hello) = ClientHandshake::new([0x31; 32]);
        let (_, server_hello) = Server::hello(&hello, NOW);
        let reject_all = |_: &[u8; 32], _: &[u8], _: &[u8; 64]| false;
        let err = client
            .finish(&server_hello, &[0x33; 32], b"", &reject_all, NOW)
            .err()
            .unwrap();
        assert!(matches!(err, NoiseError::Certificate(_)), "{err}");
    }

    #[test]
    fn certificate_checks() {
        let key = [5u8; 32];
        let chain = chain_for(&key, NOW);
        verify_server_cert(&chain, &key, &fake_verify, NOW).unwrap();
        // The leaf must name the key the server used.
        assert!(verify_server_cert(&chain, &[6; 32], &fake_verify, NOW).is_err());
        // Validity window.
        assert!(verify_server_cert(&chain, &key, &fake_verify, NOW + 11).is_err());
        assert!(verify_server_cert(&chain, &key, &fake_verify, NOW - 11).is_err());
        // Garbage.
        assert!(verify_server_cert(b"\xff\xff", &key, &fake_verify, NOW).is_err());
    }

    #[test]
    fn frames_round_trip_across_message_boundaries() {
        let first = encode_frame(Some(&CONN_HEADER), b"hello").unwrap();
        assert_eq!(&first[..7], &[b'W', b'A', 6, 3, 0, 0, 5]);
        let mut stream = Vec::new();
        stream.extend(encode_frame(None, b"one").unwrap());
        stream.extend(encode_frame(None, &[7; 300]).unwrap());
        stream.extend(encode_frame(None, b"").unwrap());
        stream.extend(encode_frame(None, b"last").unwrap());

        let mut dec = FrameDecoder::default();
        let mut frames = Vec::new();
        // Feed in awkward pieces, including splits inside a length prefix.
        for chunk in stream.chunks(2) {
            frames.extend(dec.push(chunk));
        }
        assert_eq!(frames.len(), 4);
        assert_eq!(frames[0], b"one");
        assert_eq!(frames[1], vec![7; 300]);
        assert!(frames[2].is_empty());
        assert_eq!(frames[3], b"last");
        assert!(matches!(
            encode_frame(None, &vec![0; FRAME_MAX_SIZE]),
            Err(NoiseError::FrameTooLarge(_))
        ));
    }
}
