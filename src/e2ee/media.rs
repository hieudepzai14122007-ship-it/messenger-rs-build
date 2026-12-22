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
use base64::engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD};
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit};
use hkdf::Hkdf;
use hmac::{Hmac, KeyInit, Mac};
use prost::Message;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::binary::Node;
use super::pb::media::{
    AnyIntegral, AudioAncillary, AudioTransport, DocumentAncillary, DocumentTransport,
    DownloadableThumbnail, ImageAncillary, ImageIntegral, ImageTransport, MediaAncillary,
    MediaIntegral, MediaTransport, StickerAncillary, StickerTransport, Thumbnail, VideoAncillary,
    VideoTransport,
};
use crate::model::AttachmentKind;
use crate::proto::http::client::describe_reqwest_error;

/// Bytes of the MAC appended to the ciphertext.
const MAC_LEN: usize = 10;
/// The media connection is asked again this long before it expires.
const EXPIRY_MARGIN: Duration = Duration::from_secs(60);
/// Thumbnail sizes are scaled down to fit this square.
const THUMBNAIL_MAX: u32 = 400;
/// A video's streaming sidecar has a MAC for every chunk this long.
const SIDECAR_CHUNK: usize = 64 * 1024;
/// Links to the media of encrypted messages start with this: the rest is the
/// [`MediaRef`] (where the file is and its key), so a kept message can still
/// open its media later.
pub const URL_SCHEME: &str = "e2ee-media:";

/// What a file is; names its key derivation and its upload path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaKind {
    /// Photos and stickers.
    Image,
    Video,
    Audio,
    Document,
}

impl MediaKind {
    /// The HKDF `info` that expands the media key.
    fn key_info(self) -> &'static [u8] {
        match self {
            MediaKind::Image => b"WhatsApp Image Keys",
            MediaKind::Video => b"WhatsApp Video Keys",
            MediaKind::Audio => b"WhatsApp Audio Keys",
            MediaKind::Document => b"WhatsApp Document Keys",
        }
    }

    /// The path segment of the upload URL. Messenger only takes voice
    /// messages ("ptt"), not audio files (whatsmeow `rawUpload`).
    fn mms_type(self) -> &'static str {
        match self {
            MediaKind::Image => "image",
            MediaKind::Video => "video",
            MediaKind::Audio => "ptt",
            MediaKind::Document => "document",
        }
    }

    /// The `mms-type` of a download link.
    fn download_mms_type(self) -> &'static str {
        match self {
            MediaKind::Audio => "audio",
            other => other.mms_type(),
        }
    }

    /// How a message's attachment is encrypted (stickers are images).
    pub fn of(kind: AttachmentKind) -> Self {
        match kind {
            AttachmentKind::Video => MediaKind::Video,
            AttachmentKind::Audio => MediaKind::Audio,
            AttachmentKind::File | AttachmentKind::Link | AttachmentKind::Other => {
                MediaKind::Document
            }
            AttachmentKind::Image | AttachmentKind::Sticker => MediaKind::Image,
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
    #[error("download failed: {0}")]
    Download(String),
    #[error("the file is too large")]
    TooLarge,
    #[error("the downloaded file is not the one sent")]
    Hash,
    #[error("the message names no file to download")]
    NoFile,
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
    /// For videos: a MAC per 64 KiB, so they can be played while downloading.
    pub sidecar: Vec<u8>,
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
    let sidecar = if kind == MediaKind::Video {
        streaming_sidecar(&keys, &data)
    } else {
        Vec::new()
    };
    EncryptedMedia {
        kind,
        media_key,
        file_sha256: Sha256::digest(plaintext).into(),
        file_enc_sha256: Sha256::digest(&data).into(),
        file_length: plaintext.len() as u64,
        data,
        sidecar,
    }
}

/// whatsmeow `makeStreamingSidecar`: over IV + upload, the first 10 bytes of
/// HMAC-SHA256 of each window of 64 KiB + 16 bytes, the windows 64 KiB apart.
fn streaming_sidecar(keys: &Keys, data: &[u8]) -> Vec<u8> {
    let iv_len = keys.iv.len();
    let total = iv_len + data.len();
    let mut out = Vec::new();
    let mut start = 0;
    loop {
        let end = (start + SIDECAR_CHUNK + iv_len).min(total);
        let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(&keys.mac)
            .expect("HMAC takes any key length");
        if start < iv_len {
            mac.update(&keys.iv[start..iv_len.min(end)]);
        }
        mac.update(&data[start.max(iv_len) - iv_len..end - iv_len]);
        out.extend_from_slice(&mac.finalize().into_bytes()[..MAC_LEN]);
        if end == total {
            return out;
        }
        start += SIDECAR_CHUNK;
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
        .map_err(|e| MediaError::Upload(describe_reqwest_error(e)))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(MediaError::Status(status.as_u16()));
    }
    let body = resp
        .bytes()
        .await
        .map_err(|e| MediaError::Upload(describe_reqwest_error(e)))?;
    let uploaded: Uploaded =
        serde_json::from_slice(&body).map_err(|e| MediaError::Answer(e.to_string()))?;
    if uploaded.direct_path.is_empty() {
        return Err(MediaError::Answer("no direct_path".into()));
    }
    Ok(uploaded)
}

/// Where a received file is and how to open it: enough to download it again
/// at any time. Carried in the attachment's link (see [`URL_SCHEME`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MediaRef {
    pub kind: MediaKind,
    pub direct_path: String,
    /// Base64 (URL-safe, no padding) of the key and the two hashes.
    pub media_key: String,
    pub file_sha256: String,
    pub file_enc_sha256: String,
    #[serde(default)]
    pub mime: String,
}

fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn unb64(s: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(s).ok()
}

impl MediaRef {
    /// The file of a received media transport.
    pub fn of_transport(t: &MediaTransport, kind: MediaKind) -> Option<Self> {
        let i = t.integral.as_ref()?;
        let r = Self {
            kind,
            direct_path: i.direct_path.clone()?,
            media_key: b64(i.media_key.as_deref()?),
            file_sha256: b64(i.file_sha256.as_deref().unwrap_or_default()),
            file_enc_sha256: b64(i.file_enc_sha256.as_deref().unwrap_or_default()),
            mime: t
                .ancillary
                .as_ref()
                .and_then(|a| a.mimetype.clone())
                .unwrap_or_default(),
        };
        r.is_valid().then_some(r)
    }

    /// A thumbnail uploaded as a file of its own (always a JPEG image).
    pub fn of_thumbnail(t: &DownloadableThumbnail) -> Option<Self> {
        let r = Self {
            kind: MediaKind::Image,
            direct_path: t.direct_path.clone()?,
            media_key: b64(t.media_key.as_deref()?),
            file_sha256: b64(t.file_sha256.as_deref().unwrap_or_default()),
            file_enc_sha256: b64(t.file_enc_sha256.as_deref().unwrap_or_default()),
            mime: "image/jpeg".into(),
        };
        r.is_valid().then_some(r)
    }

    fn is_valid(&self) -> bool {
        self.direct_path.starts_with('/') && self.key().is_some()
    }

    fn key(&self) -> Option<[u8; 32]> {
        unb64(&self.media_key)?.try_into().ok()
    }

    /// The hashes, when they are the 32 bytes they should be.
    fn hash(s: &str) -> Option<[u8; 32]> {
        unb64(s)?.try_into().ok()
    }

    pub fn to_url(&self) -> String {
        let json = serde_json::to_vec(self).expect("a MediaRef serializes");
        format!("{URL_SCHEME}{}", b64(&json))
    }

    /// The reference in an attachment link, if it is one of ours.
    pub fn from_url(url: &str) -> Option<Self> {
        let json = unb64(url.strip_prefix(URL_SCHEME)?)?;
        let r: Self = serde_json::from_slice(&json).ok()?;
        r.is_valid().then_some(r)
    }

    /// A name for the decrypted file in the cache (the plaintext hash, else
    /// the path).
    pub fn cache_name(&self) -> String {
        let id = match Self::hash(&self.file_sha256) {
            Some(h) => hex(&h),
            None => hex(&Sha256::digest(self.direct_path.as_bytes())),
        };
        id[..32].to_string()
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The download link of `r` on `host` (whatsmeow `DownloadMediaWithPath`).
pub fn download_url(host: &str, r: &MediaRef) -> String {
    let enc = MediaRef::hash(&r.file_enc_sha256).unwrap_or_default();
    let sep = if r.direct_path.contains('?') {
        '&'
    } else {
        '?'
    };
    format!(
        "https://{host}{}{sep}hash={}&mms-type={}&__wa-mms=",
        r.direct_path,
        URL_SAFE.encode(enc),
        r.kind.download_mms_type()
    )
}

/// Check a downloaded file against its hashes and decrypt it.
pub fn open_download(data: &[u8], r: &MediaRef) -> Result<Vec<u8>, MediaError> {
    let key = r.key().ok_or(MediaError::NoFile)?;
    if let Some(enc) = MediaRef::hash(&r.file_enc_sha256)
        && <[u8; 32]>::from(Sha256::digest(data)) != enc
    {
        return Err(MediaError::Hash);
    }
    let plain = decrypt(data, r.kind, &key)?;
    if let Some(sha) = MediaRef::hash(&r.file_sha256)
        && <[u8; 32]>::from(Sha256::digest(&plain)) != sha
    {
        return Err(MediaError::Hash);
    }
    Ok(plain)
}

/// Download and decrypt `r`, trying the media hosts in order. Files over
/// `limit` bytes are refused.
pub async fn download(
    http: &reqwest::Client,
    conn: &MediaConn,
    origin: &str,
    user_agent: &str,
    r: &MediaRef,
    limit: u64,
) -> Result<Vec<u8>, MediaError> {
    let mut last = MediaError::NoHost;
    for host in &conn.hosts {
        let resp = http
            .get(download_url(host, r))
            .header("Origin", origin)
            .header("Referer", format!("{origin}/"))
            .header("User-Agent", user_agent)
            .send()
            .await;
        let mut resp = match resp {
            Ok(resp) => resp,
            Err(e) => {
                last = MediaError::Download(describe_reqwest_error(e));
                continue;
            }
        };
        let status = resp.status();
        if !status.is_success() {
            last = MediaError::Status(status.as_u16());
            // Gone or refused everywhere: no use asking the other hosts.
            if matches!(status.as_u16(), 403 | 404 | 410) {
                return Err(last);
            }
            continue;
        }
        if resp.content_length().is_some_and(|n| n > limit) {
            return Err(MediaError::TooLarge);
        }
        let mut body = Vec::new();
        let read: Result<(), MediaError> = async {
            while let Some(chunk) = resp
                .chunk()
                .await
                .map_err(|e| MediaError::Download(describe_reqwest_error(e)))?
            {
                body.extend_from_slice(&chunk);
                if body.len() as u64 > limit {
                    return Err(MediaError::TooLarge);
                }
            }
            Ok(())
        }
        .await;
        match read {
            Ok(()) => return open_download(&body, r),
            Err(MediaError::TooLarge) => return Err(MediaError::TooLarge),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// A received photo, video, voice message, file or sticker: its file, a
/// thumbnail to show (videos), and what the message says about it.
#[derive(Debug, Clone, PartialEq)]
pub struct IncomingMedia {
    pub file: MediaRef,
    pub thumbnail: Option<MediaRef>,
    pub width: u32,
    pub height: u32,
    pub seconds: u32,
}

/// Read the serialized transport of a received attachment of `kind`.
pub fn read_transport(kind: AttachmentKind, bytes: &[u8]) -> Option<IncomingMedia> {
    fn integral(i: Option<AnyIntegral>) -> Option<MediaTransport> {
        i?.transport
    }
    let (transport, width, height, seconds) = match kind {
        AttachmentKind::Image => {
            let t = ImageTransport::decode(bytes).ok()?;
            let a = t.ancillary.unwrap_or_default();
            let transport = t.integral.and_then(|i| i.transport);
            (transport, a.width, a.height, None)
        }
        AttachmentKind::Video => {
            let t = VideoTransport::decode(bytes).ok()?;
            let a = t.ancillary.unwrap_or_default();
            (integral(t.integral), a.width, a.height, a.seconds)
        }
        AttachmentKind::Audio => {
            let t = AudioTransport::decode(bytes).ok()?;
            let a = t.ancillary.unwrap_or_default();
            (integral(t.integral), None, None, a.seconds)
        }
        AttachmentKind::Sticker => {
            let t = StickerTransport::decode(bytes).ok()?;
            let a = t.ancillary.unwrap_or_default();
            (integral(t.integral), a.width, a.height, None)
        }
        AttachmentKind::File | AttachmentKind::Link | AttachmentKind::Other => {
            let t = DocumentTransport::decode(bytes).ok()?;
            (integral(t.integral), None, None, None)
        }
    };
    let transport = transport?;
    let file = MediaRef::of_transport(&transport, MediaKind::of(kind))?;
    let thumb = transport
        .ancillary
        .as_ref()
        .and_then(|a| a.thumbnail.as_ref());
    let thumbnail = thumb
        .and_then(|t| t.downloadable.as_ref())
        .and_then(MediaRef::of_thumbnail);
    // Without a size of its own, the thumbnail's gives the shape.
    let (width, height) = match (width, height) {
        (Some(w), Some(h)) if w > 0 && h > 0 => (w, h),
        _ => thumb.map_or((0, 0), |t| {
            (
                t.thumbnail_width.unwrap_or(0),
                t.thumbnail_height.unwrap_or(0),
            )
        }),
    };
    Some(IncomingMedia {
        file,
        thumbnail,
        width,
        height,
        seconds: seconds.unwrap_or(0),
    })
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

/// The `WAMediaTransport` of an uploaded file. Messenger's apps refuse to
/// show media without a thumbnail entry, so one is always given, with the
/// picture's size but no picture (as mautrix-meta sends it).
fn media_transport(
    media: &EncryptedMedia,
    uploaded: &Uploaded,
    mimetype: &str,
    (thumb_w, thumb_h): (u32, u32),
    file_length: Option<u64>,
    now_secs: i64,
) -> MediaTransport {
    MediaTransport {
        integral: Some(MediaIntegral {
            file_sha256: Some(media.file_sha256.to_vec()),
            media_key: Some(media.media_key.to_vec()),
            file_enc_sha256: Some(media.file_enc_sha256.to_vec()),
            direct_path: Some(uploaded.direct_path.clone()),
            media_key_timestamp: Some(now_secs),
        }),
        ancillary: Some(MediaAncillary {
            file_length,
            mimetype: Some(mimetype.to_string()),
            thumbnail: Some(Thumbnail {
                jpeg_thumbnail: None,
                downloadable: None,
                thumbnail_width: Some(thumb_w),
                thumbnail_height: Some(thumb_h),
            }),
            object_id: Some(uploaded.object_id.clone()),
        }),
    }
}

/// The serialized `ImageTransport` for an uploaded photo.
pub fn image_transport(
    media: &EncryptedMedia,
    uploaded: &Uploaded,
    mimetype: &str,
    width: u32,
    height: u32,
    now_secs: i64,
) -> Vec<u8> {
    // iOS needs a size that is not empty (mautrix-meta `reuploadMediaToWhatsApp`).
    let thumb = match thumbnail_size(width, height) {
        (0, _) => (THUMBNAIL_MAX, THUMBNAIL_MAX),
        size => size,
    };
    ImageTransport {
        integral: Some(ImageIntegral {
            transport: Some(media_transport(
                media,
                uploaded,
                mimetype,
                thumb,
                Some(media.file_length),
                now_secs,
            )),
        }),
        ancillary: Some(ImageAncillary {
            height: Some(height),
            width: Some(width),
        }),
    }
    .encode_to_vec()
}

/// The serialized `StickerTransport` for an uploaded sticker (mautrix-meta
/// `wrapWhatsAppMedia`).
pub fn sticker_transport(
    media: &EncryptedMedia,
    uploaded: &Uploaded,
    mimetype: &str,
    width: u32,
    height: u32,
    now_secs: i64,
) -> Vec<u8> {
    // As for photos: a size that is not empty.
    let thumb = match thumbnail_size(width, height) {
        (0, _) => (THUMBNAIL_MAX, THUMBNAIL_MAX),
        size => size,
    };
    StickerTransport {
        integral: Some(AnyIntegral {
            transport: Some(media_transport(
                media,
                uploaded,
                mimetype,
                thumb,
                Some(media.file_length),
                now_secs,
            )),
        }),
        ancillary: Some(StickerAncillary {
            height: Some(height),
            width: Some(width),
        }),
    }
    .encode_to_vec()
}

/// The serialized `VideoTransport` for an uploaded video (no file length,
/// as mautrix-meta sends videos; the size is 400×400 when unknown).
pub fn video_transport(
    media: &EncryptedMedia,
    uploaded: &Uploaded,
    mimetype: &str,
    (width, height): (u32, u32),
    seconds: u32,
    now_secs: i64,
) -> Vec<u8> {
    let thumb = if width == 0 || height == 0 {
        (THUMBNAIL_MAX, THUMBNAIL_MAX)
    } else {
        thumbnail_size(width, height)
    };
    VideoTransport {
        integral: Some(AnyIntegral {
            transport: Some(media_transport(
                media, uploaded, mimetype, thumb, None, now_secs,
            )),
        }),
        ancillary: Some(VideoAncillary {
            seconds: (seconds > 0).then_some(seconds),
            gif_playback: Some(false),
            height: Some(height),
            width: Some(width),
            sidecar: (!media.sidecar.is_empty()).then(|| media.sidecar.clone()),
            is_hd: Some(false),
        }),
    }
    .encode_to_vec()
}

/// The serialized `VideoTransport` for an uploaded GIF, still an `image/gif`
/// file (as mautrix-meta sends GIFs).
pub fn gif_transport(
    media: &EncryptedMedia,
    uploaded: &Uploaded,
    mimetype: &str,
    (width, height): (u32, u32),
    now_secs: i64,
) -> Vec<u8> {
    VideoTransport {
        integral: Some(AnyIntegral {
            transport: Some(media_transport(
                media,
                uploaded,
                mimetype,
                thumbnail_size(width, height),
                Some(media.file_length),
                now_secs,
            )),
        }),
        ancillary: Some(VideoAncillary {
            seconds: None,
            gif_playback: Some(true),
            height: Some(height),
            width: Some(width),
            sidecar: None,
            is_hd: Some(false),
        }),
    }
    .encode_to_vec()
}

/// The serialized `AudioTransport` for an uploaded voice message.
pub fn audio_transport(
    media: &EncryptedMedia,
    uploaded: &Uploaded,
    mimetype: &str,
    seconds: u32,
    now_secs: i64,
) -> Vec<u8> {
    AudioTransport {
        integral: Some(AnyIntegral {
            transport: Some(media_transport(
                media,
                uploaded,
                mimetype,
                (0, 0),
                Some(media.file_length),
                now_secs,
            )),
        }),
        ancillary: Some(AudioAncillary {
            seconds: Some(seconds),
            waveform: None,
        }),
    }
    .encode_to_vec()
}

/// The serialized `DocumentTransport` for an uploaded file.
pub fn document_transport(
    media: &EncryptedMedia,
    uploaded: &Uploaded,
    mimetype: &str,
    now_secs: i64,
) -> Vec<u8> {
    DocumentTransport {
        integral: Some(AnyIntegral {
            transport: Some(media_transport(
                media,
                uploaded,
                mimetype,
                (0, 0),
                Some(media.file_length),
                now_secs,
            )),
        }),
        ancillary: Some(DocumentAncillary { page_count: None }),
    }
    .encode_to_vec()
}

/// Duration and picture size of an MP4 or QuickTime video, read from its
/// `mvhd` and first video `tkhd` boxes: ((width, height), seconds).
pub fn mp4_info(data: &[u8]) -> ((u32, u32), u32) {
    fn boxes(mut b: &[u8]) -> impl Iterator<Item = (&[u8; 4], &[u8])> {
        std::iter::from_fn(move || {
            if b.len() < 8 {
                return None;
            }
            let size32 = u32::from_be_bytes(b[..4].try_into().ok()?) as u64;
            let kind: &[u8; 4] = b[4..8].try_into().ok()?;
            let (header, size) = match size32 {
                1 => (16, u64::from_be_bytes(b.get(8..16)?.try_into().ok()?)),
                0 => (8, b.len() as u64),
                n => (8, n),
            };
            let size = usize::try_from(size).ok()?;
            if size < header || size > b.len() {
                return None;
            }
            let body = &b[header..size];
            b = &b[size..];
            Some((kind, body))
        })
    }
    fn be32(b: &[u8], at: usize) -> Option<u32> {
        Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
    }
    fn be64(b: &[u8], at: usize) -> Option<u64> {
        Some(u64::from_be_bytes(b.get(at..at + 8)?.try_into().ok()?))
    }
    let Some((_, moov)) = boxes(data).find(|(k, _)| *k == b"moov") else {
        return ((0, 0), 0);
    };
    let mut seconds = 0;
    let mut size = (0, 0);
    for (kind, body) in boxes(moov) {
        match kind {
            b"mvhd" => {
                let (scale, duration) = if body.first() == Some(&1) {
                    (be32(body, 20), be64(body, 24))
                } else {
                    (be32(body, 12), be32(body, 16).map(u64::from))
                };
                if let (Some(scale), Some(duration)) = (scale, duration)
                    && scale > 0
                {
                    seconds = u32::try_from(duration.div_ceil(u64::from(scale))).unwrap_or(0);
                }
            }
            b"trak" if size == (0, 0) => {
                if let Some((_, tkhd)) = boxes(body).find(|(k, _)| *k == b"tkhd") {
                    // Width and height (16.16 fixed point) end the box.
                    let n = tkhd.len();
                    if n >= 8 {
                        let w = be32(tkhd, n - 8).unwrap_or(0) >> 16;
                        let h = be32(tkhd, n - 4).unwrap_or(0) >> 16;
                        if w > 0 && h > 0 {
                            size = (w, h);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    (size, seconds)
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
        // A photo whose size could not be read still gets a thumbnail size.
        let bytes = image_transport(&enc, &uploaded, "image/jpeg", 0, 0, 1);
        let t = ImageTransport::decode(&bytes[..]).unwrap();
        let media = t.integral.unwrap().transport.unwrap();
        let thumb = media.ancillary.unwrap().thumbnail.unwrap();
        assert_eq!(
            (thumb.thumbnail_width, thumb.thumbnail_height),
            (Some(400), Some(400))
        );
    }

    #[test]
    fn sticker_transport_carries_key_type_and_size() {
        let enc = encrypt_with(b"sticker", MediaKind::Image, [3; 32]);
        let uploaded = Uploaded {
            direct_path: "/v/t62/abc".into(),
            object_id: "123".into(),
        };
        let bytes = sticker_transport(&enc, &uploaded, "image/webp", 240, 200, 1);
        let t = StickerTransport::decode(&bytes[..]).unwrap();
        let media = t.integral.unwrap().transport.unwrap();
        assert_eq!(
            media.integral.unwrap().media_key.as_deref(),
            Some(&[3u8; 32][..])
        );
        let ancillary = media.ancillary.unwrap();
        assert_eq!(ancillary.mimetype.as_deref(), Some("image/webp"));
        assert_eq!(ancillary.file_length, Some(7));
        let size = t.ancillary.unwrap();
        assert_eq!((size.width, size.height), (Some(240), Some(200)));
    }

    #[test]
    fn gifs_are_sent_as_looping_videos() {
        let enc = encrypt_with(b"GIF89a", MediaKind::Video, [3; 32]);
        let uploaded = Uploaded {
            direct_path: "/v/t62/abc".into(),
            object_id: "123".into(),
        };
        let bytes = gif_transport(&enc, &uploaded, "image/gif", (800, 400), 1);
        let t = VideoTransport::decode(&bytes[..]).unwrap();
        let a = t.ancillary.unwrap();
        assert_eq!((a.gif_playback, a.sidecar), (Some(true), None));
        let media = t.integral.unwrap().transport.unwrap().ancillary.unwrap();
        assert_eq!(media.mimetype.as_deref(), Some("image/gif"));
        assert_eq!(media.file_length, Some(6));
        let got = read_transport(AttachmentKind::Video, &bytes).unwrap();
        assert_eq!(got.file.kind, MediaKind::Video);
        assert_eq!((got.width, got.height), (800, 400));
    }

    #[tokio::test]
    async fn a_network_error_does_not_show_the_token() {
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let conn = MediaConn {
            auth: "SECRET".into(),
            hosts: vec!["127.0.0.1:1".into()],
            expires: Instant::now(),
        };
        let enc = encrypt_with(b"x", MediaKind::Image, [1; 32]);
        let e = upload(&http, &conn, "https://www.facebook.com", "test", &enc)
            .await
            .unwrap_err();
        assert!(matches!(e, MediaError::Upload(_)), "{e}");
        assert!(!e.to_string().contains("SECRET"), "{e}");
    }

    #[test]
    fn other_kinds_use_their_own_keys_and_paths() {
        let a = encrypt_with(b"x", MediaKind::Image, [1; 32]);
        let d = encrypt_with(b"x", MediaKind::Document, [1; 32]);
        assert_ne!(a.data, d.data);
        assert!(decrypt(&d.data, MediaKind::Image, &[1; 32]).is_err());
        assert_eq!(
            decrypt(&d.data, MediaKind::Document, &[1; 32]).unwrap(),
            b"x"
        );
        let v = encrypt_with(b"x", MediaKind::Audio, [1; 32]);
        assert!(upload_url("h", "a", &v).starts_with("https://h/wa-msgr/mms/ptt/"));
        assert!(v.sidecar.is_empty());
        assert_eq!(MediaKind::of(AttachmentKind::Sticker), MediaKind::Image);
        assert_eq!(MediaKind::of(AttachmentKind::File), MediaKind::Document);
    }

    #[test]
    fn video_sidecar_has_a_mac_per_64k_window() {
        let plain = vec![7u8; 3 * SIDECAR_CHUNK];
        let enc = encrypt_with(&plain, MediaKind::Video, [5; 32]);
        // 3 * 64 KiB + 16 padding + 10 MAC bytes: four windows.
        assert_eq!(enc.sidecar.len(), 4 * MAC_LEN);
        let keys = expand(&[5; 32], MediaKind::Video);
        let mut prefixed = keys.iv.to_vec();
        prefixed.extend_from_slice(&enc.data);
        for (i, tag) in enc.sidecar.chunks(MAC_LEN).enumerate() {
            let start = i * SIDECAR_CHUNK;
            let end = (start + SIDECAR_CHUNK + 16).min(prefixed.len());
            let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(&keys.mac).unwrap();
            mac.update(&prefixed[start..end]);
            assert_eq!(&mac.finalize().into_bytes()[..MAC_LEN], tag, "window {i}");
        }
        // Up to one window: one MAC; a byte more: two.
        let enc = encrypt_with(&vec![0u8; SIDECAR_CHUNK - 32], MediaKind::Video, [5; 32]);
        assert!(enc.data.len() <= SIDECAR_CHUNK);
        assert_eq!(enc.sidecar.len(), MAC_LEN);
        let enc = encrypt_with(&vec![0u8; SIDECAR_CHUNK], MediaKind::Video, [5; 32]);
        assert!(enc.data.len() > SIDECAR_CHUNK);
        assert_eq!(enc.sidecar.len(), 2 * MAC_LEN);
    }

    #[test]
    fn sent_media_reads_back_and_downloads_open() {
        let enc = encrypt_with(b"a video", MediaKind::Video, [4; 32]);
        let up = Uploaded {
            direct_path: "/v/t62.7161-24/x.enc?ccb=11-4&oh=1".into(),
            object_id: "9".into(),
        };
        let bytes = video_transport(&enc, &up, "video/mp4", (1280, 720), 12, 1);
        let got = read_transport(AttachmentKind::Video, &bytes).unwrap();
        assert_eq!((got.width, got.height, got.seconds), (1280, 720, 12));
        assert_eq!(got.file.kind, MediaKind::Video);
        assert_eq!(got.file.mime, "video/mp4");
        assert_eq!(open_download(&enc.data, &got.file).unwrap(), b"a video");
        let mut bad = enc.data.clone();
        bad[0] ^= 1;
        assert!(matches!(
            open_download(&bad, &got.file),
            Err(MediaError::Hash)
        ));
        // The link round-trips, and names host, hash and type.
        let url = got.file.to_url();
        assert!(url.starts_with(URL_SCHEME));
        assert_eq!(MediaRef::from_url(&url), Some(got.file.clone()));
        assert_eq!(MediaRef::from_url("https://x"), None);
        let dl = download_url("media.example", &got.file);
        assert!(dl.starts_with("https://media.example/v/t62.7161-24/x.enc?ccb=11-4&oh=1&hash="));
        assert!(dl.ends_with("&mms-type=video&__wa-mms="));

        let enc = encrypt_with(b"ogg", MediaKind::Audio, [6; 32]);
        let bytes = audio_transport(&enc, &up, "audio/ogg; codecs=opus", 3, 1);
        let got = read_transport(AttachmentKind::Audio, &bytes).unwrap();
        assert_eq!(got.seconds, 3);
        assert!(download_url("h", &got.file).contains("mms-type=audio"));
        let enc = encrypt_with(b"%PDF", MediaKind::Document, [7; 32]);
        let bytes = document_transport(&enc, &up, "application/pdf", 1);
        let got = read_transport(AttachmentKind::File, &bytes).unwrap();
        assert_eq!(open_download(&enc.data, &got.file).unwrap(), b"%PDF");
        assert_eq!(got.file.cache_name().len(), 32);
    }

    #[test]
    fn video_thumbnails_are_files_of_their_own() {
        let t = VideoTransport {
            integral: Some(AnyIntegral {
                transport: Some(MediaTransport {
                    integral: Some(MediaIntegral {
                        media_key: Some(vec![1; 32]),
                        direct_path: Some("/v/main".into()),
                        ..Default::default()
                    }),
                    ancillary: Some(MediaAncillary {
                        thumbnail: Some(Thumbnail {
                            downloadable: Some(DownloadableThumbnail {
                                media_key: Some(vec![2; 32]),
                                direct_path: Some("/v/thumb".into()),
                                ..Default::default()
                            }),
                            thumbnail_width: Some(320),
                            thumbnail_height: Some(180),
                            ..Default::default()
                        }),
                        ..Default::default()
                    }),
                }),
            }),
            ancillary: None,
        };
        let got = read_transport(AttachmentKind::Video, &t.encode_to_vec()).unwrap();
        let thumb = got.thumbnail.unwrap();
        assert_eq!(
            (thumb.kind, thumb.direct_path.as_str()),
            (MediaKind::Image, "/v/thumb")
        );
        assert_eq!((got.width, got.height), (320, 180));
        // No key, no file.
        assert!(read_transport(AttachmentKind::Video, &[]).is_none());
    }

    #[test]
    fn mp4_size_and_length_are_read() {
        fn mp4_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
            let mut b = ((body.len() + 8) as u32).to_be_bytes().to_vec();
            b.extend_from_slice(kind);
            b.extend_from_slice(body);
            b
        }
        let mut mvhd = vec![0u8; 100];
        mvhd[12..16].copy_from_slice(&1000u32.to_be_bytes());
        mvhd[16..20].copy_from_slice(&12_500u32.to_be_bytes());
        let mut tkhd = vec![0u8; 84];
        tkhd[76..80].copy_from_slice(&(1920u32 << 16).to_be_bytes());
        tkhd[80..84].copy_from_slice(&(1080u32 << 16).to_be_bytes());
        let trak = mp4_box(b"trak", &mp4_box(b"tkhd", &tkhd));
        let mut moov_body = mp4_box(b"mvhd", &mvhd);
        moov_body.extend(trak);
        let mut file = mp4_box(b"ftyp", b"isom0000");
        file.extend(mp4_box(b"moov", &moov_body));
        file.extend(mp4_box(b"mdat", &[0; 32]));
        assert_eq!(mp4_info(&file), ((1920, 1080), 13));
        assert_eq!(mp4_info(b"not a video"), ((0, 0), 0));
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
