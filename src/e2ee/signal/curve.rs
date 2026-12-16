//! Curve25519 keys: generation, the 0x05-prefixed public key format, X25519
//! agreement and XEdDSA signatures.
//!
//! Ported from `ecc/` of libsignal-protocol-go (GPL-3.0). Signatures follow its
//! `SignCurve25519.go`: the Montgomery private key signs as an Ed25519 key and
//! the sign bit of the Edwards public key travels in the top bit of the
//! signature, because a Montgomery public key does not carry it.

use std::fmt;

use curve25519_dalek::edwards::CompressedEdwardsY;
use curve25519_dalek::scalar::clamp_integer;
use curve25519_dalek::{EdwardsPoint, MontgomeryPoint, Scalar};
use sha2::{Digest, Sha512};

use super::Error;

/// The "DJB" key type byte in front of every serialized public key.
pub const DJB_TYPE: u8 = 0x05;

/// A Curve25519 public key, as the raw 32-byte Montgomery u-coordinate.
///
/// On the wire (inside Signal messages, and as the signed data of a signed
/// prekey) it is prefixed by [`DJB_TYPE`]: see [`serialize_public_key`].
pub type PublicKey = [u8; 32];

/// A Curve25519 key pair. The private key is always clamped.
#[derive(Clone, PartialEq, Eq)]
pub struct KeyPair {
    pub private: [u8; 32],
    pub public: [u8; 32],
}

impl KeyPair {
    /// A new random key pair.
    pub fn generate() -> Self {
        let mut private = [0u8; 32];
        rand::fill(&mut private);
        Self::from_private(private)
    }

    /// The key pair of `private`, clamped first like `ecc.CreateKeyPair`.
    pub fn from_private(private: [u8; 32]) -> Self {
        let private = clamp_integer(private);
        let public = MontgomeryPoint::mul_base_clamped(private).to_bytes();
        Self { private, public }
    }

    /// The public key with its type byte.
    pub fn serialized_public(&self) -> [u8; 33] {
        serialize_public_key(&self.public)
    }
}

// Keep private keys out of logs.
impl fmt::Debug for KeyPair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeyPair")
            .field("public", &hex(&self.public))
            .finish_non_exhaustive()
    }
}

/// Lowercase hex, for debug output.
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A public key with its type byte, the form used inside Signal messages.
pub fn serialize_public_key(key: &PublicKey) -> [u8; 33] {
    let mut out = [0u8; 33];
    out[0] = DJB_TYPE;
    out[1..].copy_from_slice(key);
    out
}

/// Decodes a public key in the Signal format: the type byte, then 32 bytes.
///
/// Like every libsignal (`ecc.DecodePoint`), trailing bytes are ignored.
pub fn deserialize_public_key(bytes: &[u8]) -> Result<PublicKey, Error> {
    match bytes.first() {
        None => Err(Error::InvalidKey("empty public key".into())),
        Some(&DJB_TYPE) if bytes.len() >= 33 => {
            let mut key = [0u8; 32];
            key.copy_from_slice(&bytes[1..33]);
            Ok(key)
        }
        Some(&DJB_TYPE) => Err(Error::InvalidKey(format!(
            "public key of {} bytes",
            bytes.len()
        ))),
        Some(other) => Err(Error::InvalidKey(format!("bad key type {other}"))),
    }
}

/// A raw 32-byte public key, as WhatsApp sends them outside Signal messages
/// (prekey bundles, device identities).
pub fn public_key_from_raw(bytes: &[u8]) -> Result<PublicKey, Error> {
    <[u8; 32]>::try_from(bytes)
        .map_err(|_| Error::InvalidKey(format!("raw public key of {} bytes", bytes.len())))
}

/// A public key in either form: 32 raw bytes or the 33-byte Signal format.
pub fn public_key_from_bytes(bytes: &[u8]) -> Result<PublicKey, Error> {
    if bytes.len() == 32 {
        public_key_from_raw(bytes)
    } else {
        deserialize_public_key(bytes)
    }
}

/// X25519 shared secret of our private key and their public key.
///
/// Like Go's `curve25519.ScalarMult`, an all-zero result (low-order public
/// key) is not rejected here.
pub fn calculate_agreement(their_public: &PublicKey, our_private: &[u8; 32]) -> [u8; 32] {
    MontgomeryPoint(*their_public)
        .mul_clamped(*our_private)
        .to_bytes()
}

/// XEdDSA signature of `message` with a Curve25519 private key.
pub fn calculate_signature(private: &[u8; 32], message: &[u8]) -> [u8; 64] {
    let mut random = [0u8; 64];
    rand::fill(&mut random);
    sign_with_random(private, message, &random)
}

/// The signing algorithm of `SignCurve25519.go`, with the 64 random bytes
/// given so tests can be deterministic.
fn sign_with_random(private: &[u8; 32], message: &[u8], random: &[u8; 64]) -> [u8; 64] {
    // The Ed25519 key pair of the (clamped) Montgomery private scalar.
    let a = Scalar::from_bytes_mod_order(clamp_integer(*private));
    let ed_public = EdwardsPoint::mul_base(&a).compress().to_bytes();

    // Nonce: hash of a diversifier (0xFE then 31 × 0xFF), the private key, the
    // message and fresh randomness, so a bad RNG alone cannot leak the key.
    let mut diversifier = [0xFFu8; 32];
    diversifier[0] = 0xFE;
    let r = Scalar::from_bytes_mod_order_wide(&sha512(&[&diversifier, private, message, random]));
    let cap_r = EdwardsPoint::mul_base(&r).compress().to_bytes();

    // S = r + SHA-512(R || A || M) · a, as in Ed25519.
    let h = Scalar::from_bytes_mod_order_wide(&sha512(&[&cap_r, &ed_public, message]));
    let s = h * a + r;

    let mut signature = [0u8; 64];
    signature[..32].copy_from_slice(&cap_r);
    signature[32..].copy_from_slice(s.as_bytes());
    // S < 2^253, so its top bit is free to carry the sign of A's x-coordinate.
    signature[63] |= ed_public[31] & 0x80;
    signature
}

/// Checks an XEdDSA signature made by [`calculate_signature`].
pub fn verify_signature(public: &PublicKey, message: &[u8], signature: &[u8; 64]) -> bool {
    // Montgomery u to Edwards y = (u - 1) / (u + 1), then the sign bit of x is
    // taken from the signature. `to_edwards` rejects u = -1 and points on the
    // twist, which are never valid identity keys.
    let mut u = *public;
    u[31] &= 0x7F;
    let Some(positive) = MontgomeryPoint(u).to_edwards(0) else {
        return false;
    };
    let mut ed_public = positive.compress().to_bytes();
    ed_public[31] = (ed_public[31] & 0x7F) | (signature[63] & 0x80);
    let Some(cap_a) = CompressedEdwardsY(ed_public).decompress() else {
        return false;
    };

    // From here on, plain Ed25519 verification as Go's crypto/ed25519 does it:
    // canonical S, and the R recomputed from S·B - k·A must match byte for byte.
    let mut s_bytes = [0u8; 32];
    s_bytes.copy_from_slice(&signature[32..]);
    s_bytes[31] &= 0x7F;
    let Some(s) = Option::<Scalar>::from(Scalar::from_canonical_bytes(s_bytes)) else {
        return false;
    };
    let cap_r = &signature[..32];
    let k = Scalar::from_bytes_mod_order_wide(&sha512(&[cap_r, &ed_public, message]));
    let check = EdwardsPoint::vartime_double_scalar_mul_basepoint(&k, &-cap_a, &s);
    check.compress().as_bytes() == cap_r
}

fn sha512(parts: &[&[u8]]) -> [u8; 64] {
    let mut hasher = Sha512::new();
    for part in parts {
        hasher.update(part);
    }
    let mut out = [0u8; 64];
    out.copy_from_slice(&hasher.finalize());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unhex<const N: usize>(s: &str) -> [u8; N] {
        let bytes: Vec<u8> = (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect();
        bytes.try_into().unwrap()
    }

    /// RFC 7748 section 5.2: X25519 of arbitrary scalars and u-coordinates
    /// (neither clamped nor masked beforehand).
    #[test]
    fn rfc7748_x25519_vectors() {
        let scalar = unhex("a546e36bf0527c9d3b16154b82465edd62144c0ac1fc5a18506a2244ba449ac4");
        let u = unhex("e6db6867583030db3594c1a424b15f7c726624ec26b3353b10a903a6d0ab1c4c");
        assert_eq!(
            calculate_agreement(&u, &scalar),
            unhex::<32>("c3da55379de9c6908e94ea4df28d084f32eccf03491c71f754b4075577a28552")
        );

        let scalar = unhex("4b66e9d4d1b4673c5ad22691957d6af5c11b6421e0ea01d42ca4169e7918ba0d");
        let u = unhex("e5210f12786811d3f4b7959d0538ae2c31dbe7106fc03c3efc4cd549c715a493");
        assert_eq!(
            calculate_agreement(&u, &scalar),
            unhex::<32>("95cbde9476e8907d7aade45cb4b873f88b595a68799fa152e6f8f7647aac7957")
        );
    }

    /// RFC 7748 section 5.2, iterated: k = X25519(k, u), u = old k.
    #[test]
    fn rfc7748_x25519_iterated() {
        let mut k = unhex::<32>("0900000000000000000000000000000000000000000000000000000000000000");
        let mut u = k;
        for i in 1..=1000 {
            let next = calculate_agreement(&u, &k);
            u = k;
            k = next;
            if i == 1 {
                assert_eq!(
                    k,
                    unhex::<32>("422c8e7a6227d7bca1350b3e2bb7279f7897b87bb6854b783c60e80311ae3079")
                );
            }
        }
        assert_eq!(
            k,
            unhex::<32>("684cf59ba83309552800ef566f2f4d3c1c3887c49360e3875f2eb94d99532c51")
        );
    }

    /// RFC 7748 section 6.1: the Diffie-Hellman example.
    #[test]
    fn rfc7748_diffie_hellman() {
        let alice_private =
            unhex("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a");
        let bob_private = unhex("5dab087e624a8a4b79e17f8b83800ee66f3bb1292618b6fd1c2f8b27ff88e0eb");
        let alice = KeyPair::from_private(alice_private);
        let bob = KeyPair::from_private(bob_private);
        assert_eq!(
            alice.public,
            unhex::<32>("8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a")
        );
        assert_eq!(
            bob.public,
            unhex::<32>("de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f")
        );
        let shared =
            unhex::<32>("4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742");
        assert_eq!(calculate_agreement(&bob.public, &alice.private), shared);
        assert_eq!(calculate_agreement(&alice.public, &bob.private), shared);
    }

    #[test]
    fn generated_keys_are_clamped_and_agree() {
        for _ in 0..16 {
            let a = KeyPair::generate();
            let b = KeyPair::generate();
            assert_eq!(a.private[0] & 7, 0);
            assert_eq!(a.private[31] & 0xC0, 0x40);
            assert_eq!(
                calculate_agreement(&a.public, &b.private),
                calculate_agreement(&b.public, &a.private)
            );
        }
    }

    #[test]
    fn public_key_formats() {
        let key = KeyPair::generate();
        let serialized = key.serialized_public();
        assert_eq!(serialized[0], 0x05);
        assert_eq!(&serialized[1..], &key.public);
        assert_eq!(deserialize_public_key(&serialized).unwrap(), key.public);
        assert_eq!(public_key_from_bytes(&serialized).unwrap(), key.public);
        assert_eq!(public_key_from_bytes(&key.public).unwrap(), key.public);
        assert_eq!(public_key_from_raw(&key.public).unwrap(), key.public);

        assert!(deserialize_public_key(&[]).is_err());
        assert!(deserialize_public_key(&serialized[..32]).is_err());
        // A raw key is not the Signal format (too short).
        assert!(deserialize_public_key(&key.public).is_err());
        let mut wrong_type = serialized;
        wrong_type[0] = 0x06;
        assert!(deserialize_public_key(&wrong_type).is_err());
        assert!(public_key_from_raw(&serialized).is_err());
    }

    #[test]
    fn xeddsa_round_trip_and_rejections() {
        for i in 0..32u8 {
            let key = KeyPair::generate();
            let message = vec![i; usize::from(i) * 7];
            let signature = calculate_signature(&key.private, &message);
            assert!(verify_signature(&key.public, &message, &signature));

            // Another message.
            let mut other = message.clone();
            other.push(1);
            assert!(!verify_signature(&key.public, &other, &signature));

            // Every single-bit change of the signature fails, including the
            // borrowed sign bit.
            for bit in [0, 7, 255, 256, 300, 503, 511] {
                let mut bad = signature;
                bad[bit / 8] ^= 1 << (bit % 8);
                assert!(!verify_signature(&key.public, &message, &bad), "bit {bit}");
            }

            // Another key.
            let other_key = KeyPair::generate();
            assert!(!verify_signature(&other_key.public, &message, &signature));
        }
    }

    #[test]
    fn xeddsa_is_randomized_but_deterministic_for_fixed_random() {
        let key = KeyPair::generate();
        let a = sign_with_random(&key.private, b"hello", &[1; 64]);
        let b = sign_with_random(&key.private, b"hello", &[1; 64]);
        let c = sign_with_random(&key.private, b"hello", &[2; 64]);
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert!(verify_signature(&key.public, b"hello", &c));
    }

    /// An XEdDSA signature is a plain Ed25519 signature for the Edwards form
    /// of the key; checked with an independent verifier (ring).
    #[test]
    fn xeddsa_verifies_as_ed25519() {
        use ring::signature::{ED25519, UnparsedPublicKey};

        let mut checked = [false, false];
        while !(checked[0] && checked[1]) {
            let key = KeyPair::generate();
            let message = b"signed prekey or group message";
            let signature = calculate_signature(&key.private, message);
            let sign = signature[63] >> 7;

            let ed_public = MontgomeryPoint(key.public)
                .to_edwards(sign)
                .unwrap()
                .compress()
                .to_bytes();
            let mut plain = signature;
            plain[63] &= 0x7F;
            let ok = UnparsedPublicKey::new(&ED25519, ed_public)
                .verify(message, &plain)
                .is_ok();
            assert!(ok, "sign bit {sign}");
            if sign == 0 {
                // With the sign bit 0 the signature is untouched: exactly the
                // standard Ed25519 signature of the converted key.
                assert_eq!(plain, signature);
            }
            checked[usize::from(sign)] = true;
        }
    }
}
