//! The client side of the OPAQUE login that checks the Messenger PIN against
//! Meta's HSMs without sending it.
//!
//! Messenger uses an early OPAQUE draft, as implemented by bytemare's 2021
//! `opaque` and `voprf` Go packages (VOPRF06 base mode on ristretto255 with
//! SHA-512, PBKDF2-SHA512 hardening, the "Base" envelope and 3DH), driven the
//! way mautrix-meta's `securehistory/opaque` does. Every label, length and
//! order below follows that code.

use curve25519_dalek::Scalar;
use curve25519_dalek::constants::RISTRETTO_BASEPOINT_POINT as G;
use curve25519_dalek::ristretto::{CompressedRistretto, RistrettoPoint};
use hkdf::Hkdf;
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha512};

use super::HistoryError;

/// `contextString` of VOPRF06 base mode (0) with ciphersuite RistrettoSha512 (1).
const CONTEXT: [u8; 3] = [0, 0, 1];
const PBKDF2_SALT: &[u8] = b"OPAQUE_PBKDF2_SALT";
const PBKDF2_ROUNDS: u32 = 100_000;
/// Base envelope mode.
const MODE_BASE: u8 = 1;
/// Smallest KE2: credential response (32 + 32 + 129), nonce, key, info length, MAC.
const KE2_MIN: usize = 323;

fn dst(prefix: &str) -> Vec<u8> {
    [prefix.as_bytes(), &CONTEXT].concat()
}

fn sha512(parts: &[&[u8]]) -> [u8; 64] {
    let mut h = Sha512::new();
    for p in parts {
        h.update(p);
    }
    h.finalize().into()
}

/// 2-byte big-endian length, then the bytes.
fn vector(bytes: &[u8]) -> Vec<u8> {
    let mut out = (bytes.len() as u16).to_be_bytes().to_vec();
    out.extend_from_slice(bytes);
    out
}

/// expand_message_xmd with SHA-512 for 64 bytes (one block, as bytemare's h2r).
fn expand_xmd(input: &[u8], dst: &[u8]) -> [u8; 64] {
    let dst_prime = [dst, &[dst.len() as u8]].concat();
    let b0 = sha512(&[&[0u8; 128], input, &64u16.to_be_bytes(), &[0], &dst_prime]);
    sha512(&[&b0, &[1], &dst_prime])
}

fn hash_to_group(input: &[u8]) -> RistrettoPoint {
    RistrettoPoint::from_uniform_bytes(&expand_xmd(input, &dst("VOPRF06-HashToGroup-")))
}

fn random_scalar() -> Scalar {
    loop {
        let mut wide = [0u8; 64];
        rand::fill(&mut wide);
        let s = Scalar::from_bytes_mod_order_wide(&wide);
        if s != Scalar::ZERO {
            return s;
        }
    }
}

fn decode_point(bytes: &[u8]) -> Option<RistrettoPoint> {
    let p = CompressedRistretto::from_slice(bytes).ok()?.decompress()?;
    (p != RistrettoPoint::default()).then_some(p)
}

fn expand_from_prk(prk: &[u8], info: &[u8], len: usize) -> Vec<u8> {
    let mut out = vec![0u8; len];
    Hkdf::<Sha512>::from_prk(prk)
        .expect("the PRK is a SHA-512 output")
        .expand(info, &mut out)
        .expect("short output");
    out
}

fn extract(salt: Option<&[u8]>, ikm: &[u8]) -> Vec<u8> {
    Hkdf::<Sha512>::extract(salt, ikm).0.to_vec()
}

fn hmac(key: &[u8], message: &[u8]) -> [u8; 64] {
    let mut mac = Hmac::<Sha512>::new_from_slice(key).expect("any key length");
    mac.update(message);
    mac.finalize().into_bytes().into()
}

/// The VOPRF output of the PIN for a server evaluation.
fn finalize(input: &[u8], blind: &Scalar, evaluated: &RistrettoPoint) -> [u8; 64] {
    let unblinded = evaluated * blind.invert();
    sha512(&[
        &vector(input),
        &vector(unblinded.compress().as_bytes()),
        &vector(&dst("VOPRF06-Finalize-")),
    ])
}

fn harden(output: &[u8]) -> [u8; 64] {
    let mut out = [0u8; 64];
    ring::pbkdf2::derive(
        ring::pbkdf2::PBKDF2_HMAC_SHA512,
        std::num::NonZeroU32::new(PBKDF2_ROUNDS).expect("non-zero"),
        PBKDF2_SALT,
        output,
        &mut out,
    );
    out
}

/// bytemare's `buildLabel` for 64-byte outputs.
fn label(name: &str, context: &[u8]) -> Vec<u8> {
    let full = format!("OPAQUE {name}");
    [
        &64u16.to_be_bytes()[..],
        &[full.len() as u8],
        full.as_bytes(),
        &[context.len() as u8],
        context,
    ]
    .concat()
}

/// A login in progress: send [`Login::message`], give the answer to [`Login::finish`].
pub struct Login {
    pin: Vec<u8>,
    blind: Scalar,
    esk: Scalar,
    ke1: Vec<u8>,
}

/// What a successful login gives.
pub struct LoginResult {
    /// KE3, sent back to finish the login.
    pub message: Vec<u8>,
    pub session_key: Vec<u8>,
    pub export_key: Vec<u8>,
}

impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Login")
    }
}

impl Login {
    /// MX `opaque.Begin`.
    pub fn begin(pin: &str) -> Result<Self, HistoryError> {
        let mut nonce = [0u8; 32];
        rand::fill(&mut nonce);
        Self::begin_with(pin, random_scalar(), random_scalar(), nonce)
    }

    fn begin_with(
        pin: &str,
        blind: Scalar,
        esk: Scalar,
        nonce: [u8; 32],
    ) -> Result<Self, HistoryError> {
        if pin.is_empty() {
            return Err(HistoryError::Protocol("empty recovery PIN".into()));
        }
        let pin = pin.as_bytes().to_vec();
        let blinded = hash_to_group(&pin) * blind;
        let epk = G * esk;
        let ke1 = [
            blinded.compress().as_bytes(),
            &nonce[..],
            &vector(&[]),
            epk.compress().as_bytes(),
        ]
        .concat();
        Ok(Self {
            pin,
            blind,
            esk,
            ke1,
        })
    }

    /// KE1, the first message ("opaque_l1").
    pub fn message(&self) -> &[u8] {
        &self.ke1
    }

    /// Check the server's KE2 ("opaque_l2"). A wrong PIN fails with
    /// [`HistoryError::WrongPin`].
    pub fn finish(self, response: &[u8]) -> Result<LoginResult, HistoryError> {
        let bad = || HistoryError::Protocol("invalid OPAQUE response".into());
        let n = response.len();
        if n < KE2_MIN
            || n - KE2_MIN > 255 * 64
            || response[64] != MODE_BASE
            || u16::from_be_bytes([response[257], response[258]]) as usize != n - KE2_MIN
        {
            return Err(bad());
        }
        let data = &response[..32];
        let pks = &response[32..64];
        let envelope = &response[64..193];
        let (env_nonce, env_ct, env_tag) = (&envelope[1..33], &envelope[33..65], &envelope[65..]);
        let nonce_s = &response[193..225];
        let epk_s = &response[225..257];
        let info_end = 259 + (n - KE2_MIN);
        let einfo = &response[259..info_end];
        let server_mac = &response[info_end..];

        let evaluated = decode_point(data).ok_or_else(bad)?;
        let server_pk = decode_point(pks).ok_or_else(bad)?;
        let server_epk = decode_point(epk_s).ok_or_else(bad)?;
        if data == &self.ke1[..32] {
            return Err(HistoryError::Protocol("reflected OPAQUE evaluation".into()));
        }

        // Envelope: recover the client's private key.
        let hardened = harden(&finalize(&self.pin, &self.blind, &evaluated));
        let prk = extract(Some(env_nonce), &hardened);
        let auth_key = expand_from_prk(&prk, b"AuthKey", 64);
        let export_key = expand_from_prk(&prk, b"ExportKey", 64);
        let expected = hmac(&auth_key, &[&envelope[..65], pks].concat());
        if !ct_eq(&expected, env_tag) {
            return Err(HistoryError::WrongPin);
        }
        let pad = expand_from_prk(&prk, b"Pad", 32);
        let sku: [u8; 32] = env_ct
            .iter()
            .zip(&pad)
            .map(|(a, b)| a ^ b)
            .collect::<Vec<_>>()
            .try_into()
            .expect("32 bytes");
        let sk = Option::<Scalar>::from(Scalar::from_canonical_bytes(sku))
            .ok_or_else(|| HistoryError::Protocol("invalid OPAQUE client key".into()))?;
        let pku = (G * sk).compress();

        // 3DH.
        let ikm = [
            (server_epk * self.esk).compress().to_bytes(),
            (server_pk * self.esk).compress().to_bytes(),
            (server_epk * sk).compress().to_bytes(),
        ]
        .concat();
        let mut transcript = Sha512::new();
        transcript.update(b"3DH");
        transcript.update(vector(pku.as_bytes()));
        transcript.update(&self.ke1);
        transcript.update(vector(pks));
        transcript.update(&response[..193]);
        transcript.update(nonce_s);
        transcript.update(epk_s);
        let context = transcript.clone().finalize();
        let prk = extract(None, &ikm);
        let handshake = expand_from_prk(&prk, &label("handshake secret", &context), 64);
        let session_key = expand_from_prk(&prk, &label("session secret", &context), 64);
        let server_mac_key = expand_from_prk(&handshake, &label("server mac", &[]), 64);
        let client_mac_key = expand_from_prk(&handshake, &label("client mac", &[]), 64);
        transcript.update(vector(einfo));
        let expected = hmac(&server_mac_key, &transcript.clone().finalize());
        if !ct_eq(&expected, server_mac) {
            return Err(HistoryError::WrongPin);
        }
        transcript.update(server_mac);
        let message = hmac(&client_mac_key, &transcript.finalize()).to_vec();
        Ok(LoginResult {
            message,
            session_key,
            export_key,
        })
    }
}

/// Constant-time equality (lengths are public).
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A test server doing what Meta's does, from bytemare's `Server`.
    struct Server {
        oprf_key: Scalar,
        sk: Scalar,
        envelope: Vec<u8>,
        client_pk: RistrettoPoint,
        export_key: Vec<u8>,
    }

    fn register(pin: &str) -> Server {
        let oprf_key = random_scalar();
        let sk = random_scalar();
        let pks = (G * sk).compress().to_bytes();
        // What the client computes at registration (no blinding needed here).
        let unblinded = hash_to_group(pin.as_bytes()) * oprf_key;
        let output = sha512(&[
            &vector(pin.as_bytes()),
            &vector(unblinded.compress().as_bytes()),
            &vector(&dst("VOPRF06-Finalize-")),
        ]);
        let hardened = harden(&output);
        let client_sk = random_scalar();
        let mut nonce = [0u8; 32];
        rand::fill(&mut nonce);
        let prk = extract(Some(&nonce), &hardened);
        let pad = expand_from_prk(&prk, b"Pad", 32);
        let ct: Vec<u8> = client_sk
            .as_bytes()
            .iter()
            .zip(&pad)
            .map(|(a, b)| a ^ b)
            .collect();
        let inner = [&[MODE_BASE][..], &nonce, &ct].concat();
        let tag = hmac(
            &expand_from_prk(&prk, b"AuthKey", 64),
            &[&inner[..], &pks].concat(),
        );
        Server {
            oprf_key,
            sk,
            envelope: [inner, tag.to_vec()].concat(),
            client_pk: G * client_sk,
            export_key: expand_from_prk(&prk, b"ExportKey", 64),
        }
    }

    /// KE2 for `ke1`, and the session key and client MAC key the server expects.
    fn respond(s: &Server, ke1: &[u8]) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let blinded = decode_point(&ke1[..32]).unwrap();
        let epk_u = decode_point(&ke1[66..98]).unwrap();
        let esk = random_scalar();
        let mut nonce = [0u8; 32];
        rand::fill(&mut nonce);
        let pks = (G * s.sk).compress().to_bytes();
        let cred = [
            &(blinded * s.oprf_key).compress().to_bytes()[..],
            &pks,
            &s.envelope,
        ]
        .concat();
        let epk_s = (G * esk).compress().to_bytes();
        let ikm = [
            (epk_u * esk).compress().to_bytes(),
            (epk_u * s.sk).compress().to_bytes(),
            (s.client_pk * esk).compress().to_bytes(),
        ]
        .concat();
        let mut t = Sha512::new();
        t.update(b"3DH");
        t.update(vector(s.client_pk.compress().as_bytes()));
        t.update(ke1);
        t.update(vector(&pks));
        t.update(&cred);
        t.update(nonce);
        t.update(epk_s);
        let context = t.clone().finalize();
        let prk = extract(None, &ikm);
        let hs = expand_from_prk(&prk, &label("handshake secret", &context), 64);
        let session = expand_from_prk(&prk, &label("session secret", &context), 64);
        t.update(vector(&[]));
        let mac = hmac(
            &expand_from_prk(&hs, &label("server mac", &[]), 64),
            &t.clone().finalize(),
        );
        t.update(mac);
        let client_mac = hmac(
            &expand_from_prk(&hs, &label("client mac", &[]), 64),
            &t.finalize(),
        );
        let ke2 = [&cred[..], &nonce, &epk_s, &vector(&[]), &mac].concat();
        (ke2, session, client_mac.to_vec())
    }

    #[test]
    fn login_with_the_right_pin() {
        let server = register("482915");
        let login = Login::begin("482915").unwrap();
        assert_eq!(login.message().len(), 98);
        let (ke2, session, client_mac) = respond(&server, login.message());
        assert_eq!(ke2.len(), KE2_MIN);
        let result = login.finish(&ke2).unwrap();
        assert_eq!(result.session_key, session);
        assert_eq!(result.message, client_mac);
        assert_eq!(result.export_key, server.export_key);
    }

    #[test]
    fn a_wrong_pin_is_told_apart() {
        let server = register("482915");
        let login = Login::begin("111111").unwrap();
        let (ke2, ..) = respond(&server, login.message());
        assert!(matches!(login.finish(&ke2), Err(HistoryError::WrongPin)));
    }

    #[test]
    fn malformed_responses_are_refused() {
        let login = Login::begin("482915").unwrap();
        assert!(matches!(
            login.finish(&[0u8; 100]),
            Err(HistoryError::Protocol(_))
        ));
        let server = register("482915");
        let login = Login::begin("482915").unwrap();
        let (mut ke2, ..) = respond(&server, login.message());
        ke2[..32].copy_from_slice(&login.message()[..32]);
        assert!(login.finish(&ke2).is_err());
    }

    #[test]
    fn hash_to_group_uses_the_voprf06_dst() {
        assert_eq!(
            dst("VOPRF06-HashToGroup-"),
            b"VOPRF06-HashToGroup-\x00\x00\x01"
        );
        assert_ne!(hash_to_group(b"a"), hash_to_group(b"b"));
    }
}
