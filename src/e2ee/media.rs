//! Media for encrypted chats: files are encrypted on this computer with a
//! fresh random key, uploaded to Meta's media servers, and the key travels
//! inside the end-to-end encrypted message (whatsmeow's media scheme, as
//! Messenger's encrypted chats use it).
//!
//! The key is expanded with HKDF-SHA256 into an IV, an AES-256-CBC key and a
//! MAC key; the upload is the ciphertext followed by the first 10 bytes of
//! HMAC-SHA256 over IV and ciphertext.

use std::time::{Duration, Instant};

use aes::Aes256;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE;
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit};
use hkdf::Hkdf;
use hmac::{Hmac, KeyInit, Mac};
use prost::Message;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::binary::Node;
use super::pb::media::{
    ImageAncillary, ImageIntegral, ImageTransport, MediaAncillary, MediaIntegral, MediaTransport,
    Thumbnail,
};

/// Bytes of the MAC appended to the ciphertext.
const MAC_LEN: usize = 10;
/// The media connection is asked again this long before it expires.
const EXPIRY_MARGIN: Duration = Duration::from_secs(60);
/// Thumbnail sizes are scaled down to fit this square.
const THUMBNAIL_MAX: u32 = 400;

/// What a file is; names its key derivation and its upload path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Image,
}

impl MediaKind {
    /// The HKDF `info` that expands the media key.
    fn key_info(self) -> &'static [u8] {
        match self {
            MediaKind::Image => b"WhatsApp Image Keys",
        }
    }

    /// The path segment of the upload URL.
    fn mms_type(self) -> &'static str {
        match self {
            MediaKind::Image => "image",
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum MediaError {
    #[error("the media server gave no upload host")]
    NoHost,
    #[error("upload failed: {0}")]
    Upload(String),
    #[error("the media server answered HTTP {0}")]
    Status(u16),
    #[error("unreadable upload answer: {0}")]
    Answer(String),
    #[error("the file does not open with its key")]
    Mac,
}

struct Keys {
    iv: [u8; 16],
    cipher: [u8; 32],
    mac: [u8; 32],
}

fn expand(media_key: &[u8; 32], kind: MediaKind) -> Keys {
    let mut out = [0u8; 112];
    Hkdf::<Sha256>::new(None, media_key)
        .expand(kind.key_info(), &mut out)
        .expect("112 bytes is a valid HKDF length");
    let mut keys = Keys {
        iv: [0; 16],
        cipher: [0; 32],
        mac: [0; 32],
    };
    keys.iv.copy_from_slice(&out[..16]);
    keys.cipher.copy_from_slice(&out[16..48]);
    keys.mac.copy_from_slice(&out[48..80]);
    keys
}

fn mac_of(keys: &Keys, ciphertext: &[u8]) -> [u8; 32] {
    let mut mac =
        <Hmac<Sha256> as KeyInit>::new_from_slice(&keys.mac).expect("HMAC takes any key length");
    mac.update(&keys.iv);
    mac.update(ciphertext);
    mac.finalize().into_bytes().into()
}

/// A file encrypted for upload.
#[derive(Debug, Clone)]
pub struct EncryptedMedia {
    pub kind: MediaKind,
    pub media_key: [u8; 32],
    pub file_sha256: [u8; 32],
    pub file_enc_sha256: [u8; 32],
    pub file_length: u64,
    /// What is uploaded: ciphertext and MAC.
    pub data: Vec<u8>,
}

/// Encrypt `plaintext` with a new random media key.
pub fn encrypt(plaintext: &[u8], kind: MediaKind) -> EncryptedMedia {
    let mut media_key = [0u8; 32];
    rand::fill(&mut media_key);
    encrypt_with(plaintext, kind, media_key)
}

fn encrypt_with(plaintext: &[u8], kind: MediaKind, media_key: [u8; 32]) -> EncryptedMedia {
    let keys = expand(&media_key, kind);
    let mut data = cbc::Encryptor::<Aes256>::new(&keys.cipher.into(), &keys.iv.into())
        .encrypt_padded_vec::<Pkcs7>(plaintext);
    let mac = mac_of(&keys, &data);
    data.extend_from_slice(&mac[..MAC_LEN]);
    EncryptedMedia {
        kind,
        media_key,
        file_sha256: Sha256::digest(plaintext).into(),
        file_enc_sha256: Sha256::digest(&data).into(),
        file_length: plaintext.len() as u64,
        data,
    }
}

/// Open a downloaded file: check its MAC, then decrypt.
pub fn decrypt(data: &[u8], kind: MediaKind, media_key: &[u8; 32]) -> Result<Vec<u8>, MediaError> {
    if data.len() < MAC_LEN + 16 {
        return Err(MediaError::Mac);
    }
    let (ciphertext, tag) = data.split_at(data.len() - MAC_LEN);
    let keys = expand(media_key, kind);
    let mac = mac_of(&keys, ciphertext);
    if !subtle_eq(&mac[..MAC_LEN], tag) {
        return Err(MediaError::Mac);
    }
    cbc::Decryptor::<Aes256>::new(&keys.cipher.into(), &keys.iv.into())
        .decrypt_padded_vec::<Pkcs7>(ciphertext)
        .map_err(|_| MediaError::Mac)
}

/// Constant-time comparison.
fn subtle_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Where and how to upload (`<media_conn>` from the `w:m` query).
#[derive(Debug, Clone)]
pub struct MediaConn {
    pub auth: String,
    pub hosts: Vec<String>,
    pub expires: Instant,
}

impl MediaConn {
    pub fn is_fresh(&self) -> bool {
        Instant::now() + EXPIRY_MARGIN < self.expires
    }

    /// The host Messenger uploads go to: the last one listed (for Messenger
    /// the first one refuses uploads, as whatsmeow notes).
    pub fn upload_host(&self) -> Option<&str> {
        self.hosts.last().map(String::as_str)
    }
}

/// Read the answer to the `w:m` query.
pub fn parse_media_conn(resp: &Node) -> Option<MediaConn> {
    let conn = resp.child("media_conn")?;
    let auth = conn.attr_str("auth")?.to_string();
    let ttl = conn.attr_u64("ttl").unwrap_or(0);
    let auth_ttl = conn.attr_u64("auth_ttl").unwrap_or(ttl);
    let valid = match (ttl, auth_ttl) {
        (0, 0) => 300,
        (0, t) | (t, 0) => t,
        (a, b) => a.min(b),
    };
    let hosts: Vec<String> = conn
        .children_by_tag("host")
        .filter_map(|h| h.attr_str("hostname"))
        .filter(|h| !h.is_empty())
        .map(str::to_string)
        .collect();
    (!auth.is_empty() && !hosts.is_empty()).then(|| MediaConn {
        auth,
        hosts,
        expires: Instant::now() + Duration::from_secs(valid),
    })
}

/// The upload URL for `media` on `host`.
pub fn upload_url(host: &str, auth: &str, media: &EncryptedMedia) -> String {
    let token = URL_SAFE.encode(media.file_enc_sha256);
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("auth", auth)
        .append_pair("token", &token)
        .finish();
    format!(
        "https://{host}/wa-msgr/mms/{}/{token}?{query}",
        media.kind.mms_type()
    )
}

/// The media server's answer to an upload.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Uploaded {
    #[serde(default)]
    pub direct_path: String,
    #[serde(default)]
    pub object_id: String,
}

/// Upload `media`. `origin` is the Messenger site (`https://www.facebook.com`
/// or `https://www.messenger.com`).
pub async fn upload(
    http: &reqwest::Client,
    conn: &MediaConn,
    origin: &str,
    user_agent: &str,
    media: &EncryptedMedia,
) -> Result<Uploaded, MediaError> {
    let host = conn.upload_host().ok_or(MediaError::NoHost)?;
    let resp = http
        .post(upload_url(host, &conn.auth, media))
        .header("Origin", origin)
        .header("Referer", format!("{origin}/"))
        .header("User-Agent", user_agent)
        .body(media.data.clone())
        .send()
        .await
        .map_err(|e| MediaError::Upload(e.to_string()))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(MediaError::Status(status.as_u16()));
    }
    let body = resp
        .bytes()
        .await
        .map_err(|e| MediaError::Upload(e.to_string()))?;
    let uploaded: Uploaded =
        serde_json::from_slice(&body).map_err(|e| MediaError::Answer(e.to_string()))?;
    if uploaded.direct_path.is_empty() {
        return Err(MediaError::Answer("no direct_path".into()));
    }
    Ok(uploaded)
}

/// Scale `(width, height)` down to fit a 400×400 square, keeping the ratio.
pub fn thumbnail_size(width: u32, height: u32) -> (u32, u32) {
    let (mut w, mut h) = (u64::from(width), u64::from(height));
    let max = u64::from(THUMBNAIL_MAX);
    if w > max {
        h = h * max / w;
        w = max;
    }
    if h > max {
        w = w * max / h;
        h = max;
    }
    (w as u32, h as u32)
}

/// The serialized `ImageTransport` for an uploaded photo. Messenger's apps
/// refuse to show media without a thumbnail entry with a size, so one is
/// always given (without a picture, as mautrix-meta sends it).
pub fn image_transport(
    media: &EncryptedMedia,
    uploaded: &Uploaded,
    mimetype: &str,
    width: u32,
    height: u32,
    now_secs: i64,
) -> Vec<u8> {
    let (thumb_w, thumb_h) = thumbnail_size(width, height);
    ImageTransport {
        integral: Some(ImageIntegral {
            transport: Some(MediaTransport {
                integral: Some(MediaIntegral {
                    file_sha256: Some(media.file_sha256.to_vec()),
                    media_key: Some(media.media_key.to_vec()),
                    file_enc_sha256: Some(media.file_enc_sha256.to_vec()),
                    direct_path: Some(uploaded.direct_path.clone()),
                    media_key_timestamp: Some(now_secs),
                }),
                ancillary: Some(MediaAncillary {
                    file_length: Some(media.file_length),
                    mimetype: Some(mimetype.to_string()),
                    thumbnail: Some(Thumbnail {
                        jpeg_thumbnail: None,
                        thumbnail_width: Some(thumb_w),
                        thumbnail_height: Some(thumb_h),
                    }),
                    object_id: Some(uploaded.object_id.clone()),
                }),
            }),
        }),
        ancillary: Some(ImageAncillary {
            height: Some(height),
            width: Some(width),
        }),
    }
    .encode_to_vec()
}

/// A PNG cut right after its `IEND` chunk: some editors leave bytes after
/// it, which Messenger's apps refuse.
pub fn trim_png_trailer(data: &[u8]) -> &[u8] {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    if !data.starts_with(SIGNATURE) {
        return data;
    }
    let mut at = SIGNATURE.len();
    while at + 12 <= data.len() {
        let len = u32::from_be_bytes(data[at..at + 4].try_into().expect("4 bytes")) as usize;
        let Some(end) = at.checked_add(12).and_then(|n| n.checked_add(len)) else {
            return data;
        };
        if end > data.len() {
            return data;
        }
        if &data[at + 4..at + 8] == b"IEND" {
            return &data[..end];
        }
        at = end;
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::e2ee::binary::Node;

    #[test]
    fn media_round_trips_and_is_checked() {
        let plain = b"not really a photo, but 33 bytes.".to_vec();
        let enc = encrypt(&plain, MediaKind::Image);
        // AES-CBC pads to whole blocks, then 10 bytes of MAC.
        assert_eq!(enc.data.len(), 48 + MAC_LEN);
        assert_eq!(enc.file_length, 33);
        assert_eq!(enc.file_sha256, <[u8; 32]>::from(Sha256::digest(&plain)));
        assert_eq!(
            enc.file_enc_sha256,
            <[u8; 32]>::from(Sha256::digest(&enc.data))
        );
        assert_eq!(
            decrypt(&enc.data, MediaKind::Image, &enc.media_key).unwrap(),
            plain
        );
        let mut broken = enc.data.clone();
        broken[3] ^= 1;
        assert!(decrypt(&broken, MediaKind::Image, &enc.media_key).is_err());
        assert!(decrypt(&enc.data, MediaKind::Image, &[0; 32]).is_err());
    }

    #[test]
    fn keys_follow_the_hkdf_layout() {
        // Same key, same file: same bytes; another key changes them.
        let a = encrypt_with(b"x", MediaKind::Image, [1; 32]);
        let b = encrypt_with(b"x", MediaKind::Image, [1; 32]);
        let c = encrypt_with(b"x", MediaKind::Image, [2; 32]);
        assert_eq!(a.data, b.data);
        assert_ne!(a.data, c.data);
        // The IV is the first 16 bytes of HKDF-SHA256(key, info).
        let mut okm = [0u8; 16];
        Hkdf::<Sha256>::new(None, &[1u8; 32])
            .expand(b"WhatsApp Image Keys", &mut okm)
            .unwrap();
        assert_eq!(expand(&[1; 32], MediaKind::Image).iv, okm);
    }

    #[test]
    fn media_conn_is_read_and_the_last_host_uploads() {
        let resp = Node::new("iq").children(vec![
            Node::new("media_conn")
                .attr("auth", "AUTH")
                .attr("ttl", "3600")
                .attr("auth_ttl", "1800")
                .children(vec![
                    Node::new("host").attr("hostname", "media.example.net"),
                    Node::new("host").attr("hostname", "rupload.facebook.com"),
                ]),
        ]);
        let conn = parse_media_conn(&resp).unwrap();
        assert_eq!(conn.auth, "AUTH");
        assert_eq!(conn.upload_host(), Some("rupload.facebook.com"));
        assert!(conn.is_fresh());
        assert!(parse_media_conn(&Node::new("iq")).is_none());
    }

    #[test]
    fn upload_url_names_the_type_token_and_auth() {
        let enc = encrypt_with(b"x", MediaKind::Image, [1; 32]);
        let url = upload_url("rupload.facebook.com", "a/b+c", &enc);
        let token = URL_SAFE.encode(enc.file_enc_sha256);
        assert!(url.starts_with(&format!(
            "https://rupload.facebook.com/wa-msgr/mms/image/{token}?"
        )));
        assert!(url.contains("auth=a%2Fb%2Bc"));
    }

    #[test]
    fn image_transport_carries_key_place_and_size() {
        let enc = encrypt_with(b"photo", MediaKind::Image, [3; 32]);
        let uploaded = Uploaded {
            direct_path: "/v/t62/abc".into(),
            object_id: "123".into(),
        };
        let bytes = image_transport(&enc, &uploaded, "image/jpeg", 1600, 1200, 1_700_000_000);
        let t = ImageTransport::decode(&bytes[..]).unwrap();
        let media = t.integral.unwrap().transport.unwrap();
        let integral = media.integral.unwrap();
        assert_eq!(integral.media_key.as_deref(), Some(&[3u8; 32][..]));
        assert_eq!(integral.direct_path.as_deref(), Some("/v/t62/abc"));
        let ancillary = media.ancillary.unwrap();
        assert_eq!(ancillary.mimetype.as_deref(), Some("image/jpeg"));
        assert_eq!(ancillary.object_id.as_deref(), Some("123"));
        let thumb = ancillary.thumbnail.unwrap();
        assert_eq!(
            (thumb.thumbnail_width, thumb.thumbnail_height),
            (Some(400), Some(300))
        );
        assert_eq!(t.ancillary.unwrap().width, Some(1600));
    }

    #[test]
    fn thumbnails_fit_400_and_png_trailers_go() {
        assert_eq!(thumbnail_size(300, 200), (300, 200));
        assert_eq!(thumbnail_size(800, 1600), (200, 400));
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend_from_slice(&[0, 0, 0, 1, b'I', b'H', b'D', b'R', 9, 0, 0, 0, 0]);
        png.extend_from_slice(&[0, 0, 0, 0, b'I', b'E', b'N', b'D', 1, 2, 3, 4]);
        let clean = png.len();
        png.extend_from_slice(b"trailing junk");
        assert_eq!(trim_png_trailer(&png).len(), clean);
        assert_eq!(trim_png_trailer(b"JFIF data"), b"JFIF data");
    }
}
