//! Photos, videos, voice messages and files in encrypted chats.
//!
//! A file is encrypted on the sender's computer with a random 32-byte media
//! key (AES-256-CBC, plus a 10-byte HMAC), uploaded to WhatsApp's media
//! servers, and the message carries the key and where the file is. Receivers
//! download it, check its hashes and MAC, and decrypt it.
//!
//! Ported from whatsmeow (`upload.go`, `download.go`, `mediaconn.go`; MPL-2.0).

use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD};
use prost::Message as _;
use sha2::{Digest, Sha256};

use super::pb::media as pb;
use super::signal::{aes_cbc_decrypt, aes_cbc_encrypt, derive_secrets, hmac_sha256};
use super::stanza::MediaConnInfo;
use crate::proto::http::mercury::Progress;

/// The length of the MAC appended to every encrypted file.
const MAC_LEN: usize = 10;
/// Links to encrypted files start with this (they are not web addresses:
/// the rest is the file's location and key, see [`MediaRef::to_link`]).
pub const LINK_SCHEME: &str = "e2ee:";
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Debug, thiserror::Error)]
pub enum MediaError {
    #[error("{0}")]
    Http(String),
    #[error("the media server answered {0}")]
    Status(u16),
    #[error("the file is damaged ({0})")]
    Integrity(&'static str),
    #[error("unexpected answer from the media server: {0}")]
    BadResponse(String),
    #[error("file too large")]
    TooLarge,
    #[error("this file can no longer be downloaded")]
    Gone,
}

/// What kind of file: each has its own encryption keys and server folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    Video,
    /// Voice messages (Messenger accepts only these, not audio files).
    Audio,
    Document,
    Sticker,
}

impl MediaKind {
    fn key_info(self) -> &'static [u8] {
        match self {
            Self::Image | Self::Sticker => b"WhatsApp Image Keys",
            Self::Video => b"WhatsApp Video Keys",
            Self::Audio => b"WhatsApp Audio Keys",
            Self::Document => b"WhatsApp Document Keys",
        }
    }

    /// The folder in upload URLs (whatsmeow `rawUpload` for Messenger: audio goes up as "ptt").
    fn upload_folder(self) -> &'static str {
        match self {
            Self::Image | Self::Sticker => "image",
            Self::Video => "video",
            Self::Audio => "ptt",
            Self::Document => "document",
        }
    }

    /// `mms-type` in download URLs (whatsmeow `mediaTypeToMMSType`).
    fn download_type(self) -> &'static str {
        match self {
            Self::Image | Self::Sticker => "image",
            Self::Video => "video",
            Self::Audio => "audio",
            Self::Document => "document",
        }
    }

    fn to_i32(self) -> i32 {
        match self {
            Self::Image => 1,
            Self::Video => 2,
            Self::Audio => 3,
            Self::Document => 4,
            Self::Sticker => 5,
        }
    }

    fn from_i32(v: i32) -> Option<Self> {
        Some(match v {
            1 => Self::Image,
            2 => Self::Video,
            3 => Self::Audio,
            4 => Self::Document,
            5 => Self::Sticker,
            _ => return None,
        })
    }
}

struct Keys {
    iv: [u8; 16],
    cipher: [u8; 32],
    mac: [u8; 32],
}

/// whatsmeow `getMediaKeys`: 112 bytes of HKDF, of which the last 32 (a
/// "ref key") are unused.
fn keys(media_key: &[u8], kind: MediaKind) -> Keys {
    let k: [u8; 112] = derive_secrets(media_key, None, kind.key_info());
    Keys {
        iv: k[..16].try_into().expect("16 bytes"),
        cipher: k[16..48].try_into().expect("32 bytes"),
        mac: k[48..80].try_into().expect("32 bytes"),
    }
}

/// A file encrypted for upload.
pub struct Encrypted {
    pub media_key: [u8; 32],
    /// Ciphertext and MAC: what is uploaded.
    pub data: Vec<u8>,
    pub file_sha256: [u8; 32],
    pub file_enc_sha256: [u8; 32],
    pub file_length: u64,
}

pub fn encrypt(plaintext: &[u8], kind: MediaKind) -> Encrypted {
    let mut media_key = [0u8; 32];
    rand::fill(&mut media_key);
    encrypt_with(plaintext, kind, media_key)
}

fn encrypt_with(plaintext: &[u8], kind: MediaKind, media_key: [u8; 32]) -> Encrypted {
    let k = keys(&media_key, kind);
    let mut data = aes_cbc_encrypt(&k.cipher, &k.iv, plaintext);
    let mac = hmac_sha256(&k.mac, &[&k.iv, &data]);
    data.extend_from_slice(&mac[..MAC_LEN]);
    Encrypted {
        media_key,
        file_sha256: Sha256::digest(plaintext).into(),
        file_enc_sha256: Sha256::digest(&data).into(),
        file_length: plaintext.len() as u64,
        data,
    }
}

/// Check and decrypt a downloaded file (whatsmeow `downloadAndDecrypt`).
/// The hashes are checked when the message gave them.
pub fn decrypt(
    data: &[u8],
    media_key: &[u8],
    kind: MediaKind,
    file_enc_sha256: Option<&[u8]>,
    file_sha256: Option<&[u8]>,
) -> Result<Vec<u8>, MediaError> {
    if data.len() <= MAC_LEN {
        return Err(MediaError::Integrity("too short"));
    }
    if let Some(expected) = file_enc_sha256.filter(|h| !h.is_empty())
        && Sha256::digest(data).as_slice() != expected
    {
        return Err(MediaError::Integrity("encrypted hash mismatch"));
    }
    let (ciphertext, mac) = data.split_at(data.len() - MAC_LEN);
    let k = keys(media_key, kind);
    let expected_mac = hmac_sha256(&k.mac, &[&k.iv, ciphertext]);
    if !constant_time_eq(&expected_mac[..MAC_LEN], mac) {
        return Err(MediaError::Integrity("MAC mismatch"));
    }
    let plaintext = aes_cbc_decrypt(&k.cipher, &k.iv, ciphertext)
        .map_err(|_| MediaError::Integrity("bad padding"))?;
    if let Some(expected) = file_sha256.filter(|h| !h.is_empty())
        && Sha256::digest(&plaintext).as_slice() != expected
    {
        return Err(MediaError::Integrity("hash mismatch"));
    }
    Ok(plaintext)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Where a file is and how to read it: what a message's media transport says,
/// kept on the attachment as an `e2ee:` link.
#[derive(Clone, PartialEq)]
pub struct MediaRef {
    pub kind: MediaKind,
    pub direct_path: String,
    pub media_key: Vec<u8>,
    pub file_sha256: Vec<u8>,
    pub file_enc_sha256: Vec<u8>,
    pub mime: String,
    pub file_length: u64,
}

// Not derived: the media key decrypts the file.
impl std::fmt::Debug for MediaRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MediaRef")
            .field("kind", &self.kind)
            .field("mime", &self.mime)
            .field("file_length", &self.file_length)
            .finish_non_exhaustive()
    }
}

impl MediaRef {
    /// From a message's media transport; `None` when it cannot be downloaded.
    pub fn from_transport(kind: MediaKind, t: &pb::WaMediaTransport) -> Option<Self> {
        let i = t.integral.as_ref()?;
        let a = t.ancillary.clone().unwrap_or_default();
        let media_key = i.media_key.clone().filter(|k| k.len() == 32)?;
        let direct_path = i.direct_path.clone().filter(|p| p.starts_with('/'))?;
        Some(Self {
            kind,
            direct_path,
            media_key,
            file_sha256: i.file_sha256.clone().unwrap_or_default(),
            file_enc_sha256: i.file_enc_sha256.clone().unwrap_or_default(),
            mime: a.mimetype.unwrap_or_default(),
            file_length: a.file_length.unwrap_or_default(),
        })
    }

    /// A link that stands for the file wherever the app takes a URL. It holds
    /// the key, so it is kept only with the encrypted chat's messages.
    pub fn to_link(&self) -> String {
        let r = pb::LocalRef {
            kind: Some(self.kind.to_i32()),
            integral: Some(pb::Integral {
                file_sha256: Some(self.file_sha256.clone()),
                media_key: Some(self.media_key.clone()),
                file_enc_sha256: Some(self.file_enc_sha256.clone()),
                direct_path: Some(self.direct_path.clone()),
                media_key_timestamp: None,
            }),
            mimetype: Some(self.mime.clone()),
            file_length: Some(self.file_length),
        };
        format!("{LINK_SCHEME}{}", URL_SAFE_NO_PAD.encode(r.encode_to_vec()))
    }

    pub fn from_link(link: &str) -> Option<Self> {
        let bytes = URL_SAFE_NO_PAD
            .decode(link.strip_prefix(LINK_SCHEME)?)
            .ok()?;
        let r = pb::LocalRef::decode(bytes.as_slice()).ok()?;
        let kind = MediaKind::from_i32(r.kind?)?;
        let t = pb::WaMediaTransport {
            integral: r.integral,
            ancillary: Some(pb::Ancillary {
                file_length: r.file_length,
                mimetype: r.mimetype,
                ..Default::default()
            }),
        };
        Self::from_transport(kind, &t)
    }
}

pub fn is_link(url: &str) -> bool {
    url.starts_with(LINK_SCHEME)
}

/// Where an uploaded file went.
#[derive(Debug, Clone, PartialEq)]
pub struct Uploaded {
    pub direct_path: String,
    pub object_id: Option<String>,
}

/// Headers the web client sends to the media servers.
fn request(builder: reqwest::RequestBuilder, origin: &str) -> reqwest::RequestBuilder {
    let origin = origin.trim_end_matches('/');
    builder
        .header(reqwest::header::ORIGIN, origin)
        .header(reqwest::header::REFERER, format!("{origin}/"))
}

/// The upload URL (whatsmeow `rawUpload`): the token is the hash of the
/// encrypted file, in padded URL-safe base64.
fn upload_url(host: &str, kind: MediaKind, file_enc_sha256: &[u8], auth: &str) -> String {
    let token = URL_SAFE.encode(file_enc_sha256);
    let mut url = url::Url::parse(&format!("https://{host}/")).expect("checked host");
    url.set_path(&format!("/wa-msgr/mms/{}/{}", kind.upload_folder(), token));
    url.query_pairs_mut()
        .append_pair("auth", auth)
        .append_pair("token", &token);
    url.into()
}

/// The download URL (whatsmeow `DownloadMediaWithPath`): the direct path
/// already has a query; the hash and type are added to it.
fn download_url(host: &str, r: &MediaRef) -> String {
    let sep = if r.direct_path.contains('?') {
        '&'
    } else {
        '?'
    };
    format!(
        "https://{host}{}{sep}hash={}&mms-type={}&__wa-mms=",
        r.direct_path,
        URL_SAFE.encode(&r.file_enc_sha256),
        r.kind.download_type()
    )
}

#[derive(serde::Deserialize)]
struct UploadAnswer {
    #[serde(default)]
    direct_path: String,
    #[serde(default)]
    object_id: Option<String>,
}

fn parse_upload_answer(body: &[u8]) -> Result<Uploaded, MediaError> {
    let a: UploadAnswer =
        serde_json::from_slice(body).map_err(|e| MediaError::BadResponse(e.to_string()))?;
    if !a.direct_path.starts_with('/') {
        return Err(MediaError::BadResponse("no direct path".into()));
    }
    Ok(Uploaded {
        direct_path: a.direct_path,
        object_id: a.object_id.filter(|s| !s.is_empty()),
    })
}

/// Upload an encrypted file to the first media server.
pub async fn upload(
    http: &reqwest::Client,
    conn: &MediaConnInfo,
    origin: &str,
    file: &Encrypted,
    kind: MediaKind,
    progress: Option<Progress>,
) -> Result<Uploaded, MediaError> {
    let host = conn.hosts.first().ok_or(MediaError::Gone)?;
    let url = upload_url(host, kind, &file.file_enc_sha256, &conn.auth);
    let body = std::sync::Arc::new(file.data.clone());
    let resp = request(http.post(url), origin)
        .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
        .header(reqwest::header::CONTENT_LENGTH, file.data.len())
        .timeout(UPLOAD_TIMEOUT)
        .body(crate::proto::http::mercury::progress_body(body, progress))
        .send()
        .await
        .map_err(|e| MediaError::Http(e.without_url().to_string()))?;
    let status = resp.status().as_u16();
    let body = resp
        .bytes()
        .await
        .map_err(|e| MediaError::Http(e.without_url().to_string()))?;
    if status >= 400 {
        return Err(MediaError::Status(status));
    }
    parse_upload_answer(&body)
}

/// Download and decrypt a file, trying each media server in turn.
pub async fn download(
    http: &reqwest::Client,
    conn: &MediaConnInfo,
    origin: &str,
    r: &MediaRef,
    limit: u64,
) -> Result<Vec<u8>, MediaError> {
    if r.file_length > limit {
        return Err(MediaError::TooLarge);
    }
    let mut last = MediaError::Gone;
    for host in &conn.hosts {
        match download_from(http, host, origin, r, limit).await {
            Ok(data) => {
                let r = r.clone();
                return tokio::task::spawn_blocking(move || {
                    decrypt(
                        &data,
                        &r.media_key,
                        r.kind,
                        Some(&r.file_enc_sha256),
                        Some(&r.file_sha256),
                    )
                })
                .await
                .map_err(|e| MediaError::Http(e.to_string()))?;
            }
            // Expired links are gone everywhere.
            Err(e @ (MediaError::Gone | MediaError::TooLarge)) => return Err(e),
            Err(e) => {
                tracing::debug!(host, error = %e, "encrypted media download failed");
                last = e;
            }
        }
    }
    Err(last)
}

async fn download_from(
    http: &reqwest::Client,
    host: &str,
    origin: &str,
    r: &MediaRef,
    limit: u64,
) -> Result<Vec<u8>, MediaError> {
    let mut resp = request(http.get(download_url(host, r)), origin)
        .send()
        .await
        .map_err(|e| MediaError::Http(e.without_url().to_string()))?;
    match resp.status().as_u16() {
        404 | 410 => return Err(MediaError::Gone),
        s if s >= 400 => return Err(MediaError::Status(s)),
        _ => {}
    }
    // Ciphertext is padded to the next block and carries the MAC.
    let cap = limit + 16 + MAC_LEN as u64;
    if resp.content_length().is_some_and(|n| n > cap) {
        return Err(MediaError::TooLarge);
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| MediaError::Http(e.without_url().to_string()))?
    {
        body.extend_from_slice(&chunk);
        if body.len() as u64 > cap {
            return Err(MediaError::TooLarge);
        }
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypt_then_decrypt() {
        let plain = b"a photo, more or less".repeat(50);
        let e = encrypt(&plain, MediaKind::Image);
        assert_eq!(e.file_length, plain.len() as u64);
        assert_eq!(e.data.len() % 16, MAC_LEN);
        let back = decrypt(
            &e.data,
            &e.media_key,
            MediaKind::Image,
            Some(&e.file_enc_sha256),
            Some(&e.file_sha256),
        )
        .unwrap();
        assert_eq!(back, plain);
        // Stickers share the image keys; other kinds do not.
        assert!(decrypt(&e.data, &e.media_key, MediaKind::Sticker, None, None).is_ok());
        assert!(matches!(
            decrypt(&e.data, &e.media_key, MediaKind::Video, None, None),
            Err(MediaError::Integrity("MAC mismatch"))
        ));
    }

    #[test]
    fn tampering_is_caught() {
        let e = encrypt(b"voice", MediaKind::Audio);
        let mut bad = e.data.clone();
        bad[0] ^= 1;
        assert!(matches!(
            decrypt(
                &bad,
                &e.media_key,
                MediaKind::Audio,
                Some(&e.file_enc_sha256),
                None
            ),
            Err(MediaError::Integrity("encrypted hash mismatch"))
        ));
        assert!(matches!(
            decrypt(&bad, &e.media_key, MediaKind::Audio, None, None),
            Err(MediaError::Integrity("MAC mismatch"))
        ));
        assert!(matches!(
            decrypt(
                &e.data,
                &e.media_key,
                MediaKind::Audio,
                None,
                Some(&[0; 32])
            ),
            Err(MediaError::Integrity("hash mismatch"))
        ));
        assert!(decrypt(&e.data[..5], &e.media_key, MediaKind::Audio, None, None).is_err());
    }

    /// The key schedule matches whatsmeow's: HKDF-SHA256 with no salt, then
    /// IV, cipher key and MAC key in that order.
    #[test]
    fn key_schedule() {
        let media_key = [7u8; 32];
        let k = keys(&media_key, MediaKind::Document);
        let mut all = [0u8; 112];
        hkdf::Hkdf::<Sha256>::new(None, &media_key)
            .expand(b"WhatsApp Document Keys", &mut all)
            .unwrap();
        assert_eq!(k.iv, all[..16]);
        assert_eq!(k.cipher, all[16..48]);
        assert_eq!(k.mac, all[48..80]);
        // Deterministic for a given key.
        let a = encrypt_with(b"x", MediaKind::Document, media_key);
        let b = encrypt_with(b"x", MediaKind::Document, media_key);
        assert_eq!(a.data, b.data);
    }

    fn sample_ref() -> MediaRef {
        MediaRef {
            kind: MediaKind::Video,
            direct_path: "/v/t62.7161-24/123_456.enc?ccb=11-4&oh=01_x&oe=6600".into(),
            media_key: vec![1; 32],
            file_sha256: vec![2; 32],
            file_enc_sha256: vec![0xfb; 32],
            mime: "video/mp4".into(),
            file_length: 1234,
        }
    }

    #[test]
    fn links_round_trip_and_hide_the_key() {
        let r = sample_ref();
        let link = r.to_link();
        assert!(is_link(&link));
        assert!(!link.contains('/') && !link.contains('+'));
        assert_eq!(MediaRef::from_link(&link), Some(r.clone()));
        assert_eq!(MediaRef::from_link("e2ee:!!"), None);
        assert_eq!(MediaRef::from_link("https://example.com"), None);
        let debug = format!("{r:?}");
        assert!(
            !debug.contains("[1, 1") && !debug.contains("enc?"),
            "{debug}"
        );
        // Nor does the link show up when the UI logs what it is loading.
        let source = crate::model::MediaSource::Url(link.clone());
        assert!(!format!("{source:?}").contains(&link[6..]));
        let plain = crate::model::MediaSource::Url("https://x.example/a.jpg".into());
        assert!(format!("{plain:?}").contains("x.example"));
    }

    #[test]
    fn transports_without_a_key_or_path_are_not_downloadable() {
        let t = |key: usize, path: &str| pb::WaMediaTransport {
            integral: Some(pb::Integral {
                media_key: Some(vec![1; key]),
                direct_path: Some(path.into()),
                ..Default::default()
            }),
            ancillary: None,
        };
        assert!(MediaRef::from_transport(MediaKind::Image, &t(32, "/v/x")).is_some());
        assert!(MediaRef::from_transport(MediaKind::Image, &t(31, "/v/x")).is_none());
        assert!(MediaRef::from_transport(MediaKind::Image, &t(32, "https://x/y")).is_none());
        assert!(
            MediaRef::from_transport(MediaKind::Image, &pb::WaMediaTransport::default()).is_none()
        );
    }

    #[test]
    fn urls_match_the_web_client() {
        let up = upload_url("media.example.net", MediaKind::Audio, &[0xfb; 32], "A/B+C=");
        assert!(
            up.starts_with("https://media.example.net/wa-msgr/mms/ptt/-_v7"),
            "{up}"
        );
        // Padded URL-safe base64, and the token escaped in the query.
        let token = URL_SAFE.encode([0xfb; 32]);
        assert!(token.ends_with('='));
        assert!(up.contains("auth=A%2FB%2BC%3D"), "{up}");
        assert!(up.contains("&token=-_v7"), "{up}");

        let down = download_url("mmg.example.net", &sample_ref());
        assert_eq!(
            down,
            format!(
                "https://mmg.example.net/v/t62.7161-24/123_456.enc?ccb=11-4&oh=01_x&oe=6600&hash={token}&mms-type=video&__wa-mms="
            )
        );
        let no_query = MediaRef {
            direct_path: "/v/plain".into(),
            ..sample_ref()
        };
        assert!(
            download_url("h.example", &no_query).starts_with("https://h.example/v/plain?hash=")
        );
    }

    #[test]
    fn upload_answers() {
        let u = parse_upload_answer(
            br#"{"url":"https://mmg/x","direct_path":"/v/t62/abc?ccb=1","handle":"h","object_id":"987"}"#,
        )
        .unwrap();
        assert_eq!(u.direct_path, "/v/t62/abc?ccb=1");
        assert_eq!(u.object_id.as_deref(), Some("987"));
        assert!(parse_upload_answer(br#"{"url":"x"}"#).is_err());
        assert!(parse_upload_answer(b"<html>").is_err());
    }
}
