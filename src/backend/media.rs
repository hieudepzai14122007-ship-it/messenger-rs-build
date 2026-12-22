//! Media helpers: what kind of file is being sent, decoding images for display, and
//! downloading photos and videos to open or save them.

use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use image::{DynamicImage, ImageDecoder, ImageReader};
use tokio::io::AsyncWriteExt;
use tokio::sync::Semaphore;

use crate::e2ee::media::MediaRef;
use crate::model::{
    AttachmentKind, AttachmentSummary, DecodedAudio, DecodedImage, ImageKey, MediaSource, UiEvent,
};

/// Messenger refuses attachments above 25 MB.
pub const MAX_UPLOAD_BYTES: u64 = 25 * 1024 * 1024;
/// Images bigger than this are not decoded for display.
const MAX_IMAGE_BYTES: u64 = 40 * 1024 * 1024;
/// Videos and photos downloaded to open or save.
const MAX_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;
/// Voice messages and audio files downloaded to play.
const MAX_AUDIO_BYTES: u64 = 30 * 1024 * 1024;
/// Memory a picture may take while it is decoded: a small file can claim a huge one.
const MAX_DECODE_BYTES: u64 = 256 * 1024 * 1024;
/// Images downloaded and decoded at the same time.
const PARALLEL_IMAGES: usize = 4;
/// Media of encrypted chats is decrypted in memory: files above this are refused.
const MAX_E2EE_BYTES: u64 = 200 * 1024 * 1024;

/// The MIME type and attachment kind of a file we are about to send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileType {
    pub kind: AttachmentKind,
    pub mime: &'static str,
}

impl FileType {
    const fn new(kind: AttachmentKind, mime: &'static str) -> Self {
        Self { kind, mime }
    }
}

/// The type of a group's new photo; refuses what Messenger doesn't take as one.
pub fn group_photo_type(path: &Path, data: &[u8]) -> anyhow::Result<&'static str> {
    if data.len() as u64 > MAX_UPLOAD_BYTES {
        anyhow::bail!("the photo is larger than 25 MB");
    }
    let mime = detect(path, &data[..data.len().min(64)]).mime;
    if !matches!(mime, "image/jpeg" | "image/png" | "image/webp") {
        anyhow::bail!("not a JPEG, PNG or WebP picture");
    }
    Ok(mime)
}

/// Recognise a file from its first bytes, falling back to its extension.
pub fn detect(path: &Path, head: &[u8]) -> FileType {
    use AttachmentKind::{Audio, File, Image, Video};
    let at = |i: usize, s: &[u8]| head.get(i..i + s.len()) == Some(s);
    if at(0, b"\xff\xd8\xff") {
        return FileType::new(Image, "image/jpeg");
    }
    if at(0, b"\x89PNG\r\n\x1a\n") {
        return FileType::new(Image, "image/png");
    }
    if at(0, b"GIF87a") || at(0, b"GIF89a") {
        return FileType::new(Image, "image/gif");
    }
    if at(0, b"RIFF") && at(8, b"WEBP") {
        return FileType::new(Image, "image/webp");
    }
    if at(0, b"RIFF") && at(8, b"AVI ") {
        return FileType::new(Video, "video/x-msvideo");
    }
    if at(4, b"ftyp") {
        let brand = head.get(8..12).unwrap_or_default();
        return match brand {
            b"heic" | b"heix" | b"heim" | b"heis" | b"mif1" | b"msf1" => {
                FileType::new(Image, "image/heic")
            }
            b"avif" | b"avis" => FileType::new(Image, "image/avif"),
            b"qt  " => FileType::new(Video, "video/quicktime"),
            b"M4A " | b"M4B " => FileType::new(Audio, "audio/mp4"),
            b"3gp4" | b"3gp5" | b"3gp6" | b"3g2a" => FileType::new(Video, "video/3gpp"),
            _ => FileType::new(Video, "video/mp4"),
        };
    }
    if at(0, b"OggS") {
        return FileType::new(Audio, "audio/ogg");
    }
    if at(0, b"\x1a\x45\xdf\xa3") {
        let mkv = extension(path).as_deref() == Some("mkv");
        return FileType::new(
            Video,
            if mkv {
                "video/x-matroska"
            } else {
                "video/webm"
            },
        );
    }
    match extension(path).as_deref() {
        Some("jpg" | "jpeg") => FileType::new(Image, "image/jpeg"),
        Some("png") => FileType::new(Image, "image/png"),
        Some("gif") => FileType::new(Image, "image/gif"),
        Some("webp") => FileType::new(Image, "image/webp"),
        Some("heic" | "heif") => FileType::new(Image, "image/heic"),
        Some("mp4" | "m4v") => FileType::new(Video, "video/mp4"),
        Some("mov") => FileType::new(Video, "video/quicktime"),
        Some("webm") => FileType::new(Video, "video/webm"),
        Some("mkv") => FileType::new(Video, "video/x-matroska"),
        Some("mp3") => FileType::new(Audio, "audio/mpeg"),
        Some("m4a") => FileType::new(Audio, "audio/mp4"),
        Some("ogg" | "opus") => FileType::new(Audio, "audio/ogg"),
        Some("pdf") => FileType::new(File, "application/pdf"),
        Some("txt") => FileType::new(File, "text/plain"),
        Some("zip") => FileType::new(File, "application/zip"),
        _ => FileType::new(File, "application/octet-stream"),
    }
}

fn extension(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
}

/// Pixel size of an image file from its header, without decoding it.
pub fn image_dimensions(path: &Path) -> Option<(u32, u32)> {
    ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()
}

/// Decode an image (EXIF rotation applied) and shrink it so no side exceeds `max_side`.
pub fn decode(bytes: &[u8], max_side: u32) -> Result<DecodedImage> {
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .context("reading the image")?;
    let mut decoder = reader.into_decoder().context("unsupported image format")?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    // The decoders do not count the picture itself.
    limits
        .reserve(decoder.total_bytes())
        .context("image too large to show")?;
    decoder
        .set_limits(limits)
        .context("image too large to show")?;
    let orientation = decoder.orientation().ok();
    let mut img = DynamicImage::from_decoder(decoder).context("decoding the image")?;
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    let max_side = max_side.max(1);
    if img.width() > max_side || img.height() > max_side {
        img = img.thumbnail(max_side, max_side);
    }
    let rgba = img.to_rgba8();
    Ok(DecodedImage {
        width: rgba.width(),
        height: rgba.height(),
        rgba: Arc::from(rgba.into_raw()),
    })
}

/// Photos and videos downloaded to be opened in another app.
fn cache_dir() -> Result<PathBuf> {
    Ok(super::store::data_dir()?.join("media"))
}

/// Where the voice messages we record are kept until they are sent (and for a
/// retry if sending fails). Cleared with the media cache on log out.
fn voice_dir() -> Result<PathBuf> {
    Ok(cache_dir()?.join("voice"))
}

/// Bumped when the media cache is deleted (log out): a download or copy started
/// before must not leave its file behind.
static CACHE_GENERATION: AtomicU64 = AtomicU64::new(0);

/// Take it before the work, and give it to [`check_still_wanted`] after.
pub fn cache_generation() -> u64 {
    CACHE_GENERATION.load(Ordering::SeqCst)
}

/// Delete the finished file `path` if the cache was deleted since `generation`.
/// (Deleted after this check, the file goes with the rest.)
fn check_still_wanted(path: &Path, generation: u64) -> Result<()> {
    if cache_generation() == generation {
        return Ok(());
    }
    let _ = std::fs::remove_file(path);
    bail!("logged out meanwhile")
}

/// Save a recorded voice message, returning its path.
pub fn save_voice(otid: &str, ogg: &[u8]) -> Result<PathBuf> {
    let dir = voice_dir()?;
    std::fs::create_dir_all(&dir).context("creating the voice folder")?;
    let name: String = otid.chars().filter(char::is_ascii_alphanumeric).collect();
    let path = dir.join(format!("voice-{name}.ogg"));
    std::fs::write(&path, ogg).context("saving the voice message")?;
    Ok(path)
}

/// A pasted photo as a PNG file (fast compression: screenshots can be large).
pub fn encode_png(img: &crate::model::PastedImage) -> Result<Vec<u8>> {
    use image::ImageEncoder;
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    let expected = img.width as usize * img.height as usize * 4;
    anyhow::ensure!(
        img.width > 0 && img.height > 0 && img.rgba.len() == expected,
        "the pasted image is empty or damaged"
    );
    let opaque = img.rgba.chunks_exact(4).all(|px| px[3] == 255);
    let mut out = Vec::new();
    let encoder =
        PngEncoder::new_with_quality(&mut out, CompressionType::Fast, FilterType::Adaptive);
    if opaque {
        // No alpha channel: a quarter smaller.
        let rgb: Vec<u8> = img
            .rgba
            .chunks_exact(4)
            .flat_map(|px| [px[0], px[1], px[2]])
            .collect();
        encoder.write_image(&rgb, img.width, img.height, image::ExtendedColorType::Rgb8)
    } else {
        encoder.write_image(
            &img.rgba,
            img.width,
            img.height,
            image::ExtendedColorType::Rgba8,
        )
    }
    .context("encoding the pasted image")?;
    Ok(out)
}

/// Save a pasted photo as PNG (kept for a retry, cleared on log out); returns its path.
pub fn save_pasted(otid: &str, img: &crate::model::PastedImage) -> Result<PathBuf> {
    let generation = cache_generation();
    let png = encode_png(img)?;
    let dir = cache_dir()?.join("pasted");
    std::fs::create_dir_all(&dir).context("creating the pasted images folder")?;
    let name: String = otid.chars().filter(char::is_ascii_alphanumeric).collect();
    let path = dir.join(format!("pasted-{name}.png"));
    std::fs::write(&path, png).context("saving the pasted image")?;
    check_still_wanted(&path, generation)?;
    Ok(path)
}

/// A voice message recorded here, as opposed to an audio file the user picked.
pub fn is_voice_file(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    name.starts_with("voice-")
        && name.ends_with(".ogg")
        && voice_dir().is_ok_and(|d| path.parent() == Some(d.as_path()))
}

/// Delete the downloaded photos and videos (on log out: they are other
/// people's pictures). A file still open in a viewer may stay behind on Windows.
pub fn clear_cache() {
    CACHE_GENERATION.fetch_add(1, Ordering::SeqCst);
    let Ok(dir) = cache_dir() else { return };
    match remove_tree(&dir) {
        Ok(()) => tracing::info!("media cache deleted"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => tracing::warn!(error = %e, "could not delete the media cache"),
    }
}

/// Delete a folder and all it can of what is in it: one file still in use does
/// not keep the others. Returns the first error.
fn remove_tree(dir: &Path) -> std::io::Result<()> {
    let mut result = Ok(());
    for entry in std::fs::read_dir(dir)? {
        let removed = entry.and_then(|e| {
            if e.file_type()?.is_dir() {
                remove_tree(&e.path())
            } else {
                std::fs::remove_file(e.path())
            }
        });
        // Gone meanwhile is as good.
        let removed = match removed {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            r => r,
        };
        result = result.and(removed);
    }
    result.and_then(|()| std::fs::remove_dir(dir))
}

/// A file name that is safe on every OS (no folders, reserved characters or names).
pub fn safe_filename(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let mut out: String = base
        .chars()
        // Bidi controls can make "photo\u{202E}gpj.exe" look like "photoexe.jpg".
        .filter(|&c| !is_invisible_format_char(c))
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    out = out.trim_matches([' ', '.']).to_string();
    let stem = out.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit());
    if out.is_empty() || reserved {
        out = format!("file{}", if out.is_empty() { "" } else { "_" }) + &out;
    }
    // Most systems allow 255 bytes; numbers and endings are added to the name.
    if out.chars().count() > 120 || out.len() > 200 {
        let ext = Path::new(&out)
            .extension()
            .and_then(|e| e.to_str())
            .filter(|e| e.len() <= 8)
            .map(|e| format!(".{e}"))
            .unwrap_or_default();
        let end = out
            .char_indices()
            .map(|(at, c)| at + c.len_utf8())
            .take(110)
            .take_while(|&end| end <= 190)
            .last()
            .unwrap_or(0);
        out.truncate(end);
        out += &ext;
    }
    out
}

/// Direction marks, bidi embeddings and overrides, and zero-width characters: they
/// change how a name looks without being visible themselves.
fn is_invisible_format_char(c: char) -> bool {
    matches!(
        c,
        '\u{061C}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206F}'
            | '\u{FEFF}'
    )
}

/// The name to save a downloaded photo or video under: the sender's name, made safe,
/// with the extension of what the server actually sent (a video named "x.exe" is saved
/// as "x.exe.mp4", so it opens as a video and not as a program).
pub fn media_save_name(filename: &str, ext: Option<&str>) -> String {
    let name = safe_filename(filename);
    let Some(ext) = ext else { return name };
    let same = |a: &str| {
        let a = a.to_ascii_lowercase();
        a == ext
            || matches!(
                (ext, a.as_str()),
                ("jpg", "jpeg" | "jpe" | "jfif") | ("mov", "qt") | ("ogg", "opus" | "oga")
            )
    };
    match Path::new(&name).extension().and_then(|e| e.to_str()) {
        Some(current) if same(current) => name,
        _ => format!("{name}.{ext}"),
    }
}

/// The file extension for a downloaded photo or video, from its Content-Type. Only media
/// types: we never hand anything else to the system to open.
pub fn media_extension(content_type: &str) -> Option<&'static str> {
    let ct = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    Some(match ct.as_str() {
        "image/jpeg" | "image/jpg" | "image/pjpeg" => "jpg",
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/heic" => "heic",
        "video/mp4" => "mp4",
        "video/quicktime" => "mov",
        "video/webm" => "webm",
        "video/3gpp" => "3gp",
        "audio/mp4" | "audio/m4a" => "m4a",
        "audio/mpeg" => "mp3",
        "audio/ogg" | "audio/opus" => "ogg",
        _ => return None,
    })
}

/// `dir/name`, `dir/name (2).ext`, ... `dir/name (9999).ext`.
fn candidates(dir: &Path, name: &str) -> impl Iterator<Item = PathBuf> {
    let p = Path::new(name);
    let stem = p
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("file")
        .to_owned();
    let ext = p
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{e}"))
        .unwrap_or_default();
    let first = dir.join(name);
    let dir = dir.to_owned();
    std::iter::once(first).chain((2..10_000).map(move |i| dir.join(format!("{stem} ({i}){ext}"))))
}

/// Claim the first free name among [`candidates`] by creating it empty: checking and
/// creating are one step, so nothing else can take the name in between.
fn reserve_unique_path(dir: &Path, name: &str) -> std::io::Result<PathBuf> {
    for path in candidates(dir, name) {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(_) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "too many files with this name",
    ))
}

/// Saves a file in Downloads that only this user can open, under `name` or
/// a numbered one.
pub fn save_private(name: &str, contents: &[u8]) -> Result<PathBuf> {
    let dir = dirs::download_dir()
        .or_else(dirs::home_dir)
        .context("no Downloads folder")?;
    save_private_in(&dir, name, contents)
}

fn write_private(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    // Before anything is in it.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    std::fs::write(path, contents)
}

fn save_private_in(dir: &Path, name: &str, contents: &[u8]) -> Result<PathBuf> {
    std::fs::create_dir_all(dir).context("opening the Downloads folder")?;
    let path = reserve_unique_path(dir, name).context("choosing a file name in Downloads")?;
    let written = write_private(&path, contents);
    if let Err(e) = written {
        let _ = std::fs::remove_file(&path);
        return Err(anyhow::Error::new(e).context("writing the file"));
    }
    Ok(path)
}

/// A hidden temporary name next to `target`, unique to this download.
fn part_path(target: &Path) -> PathBuf {
    let name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("download");
    target.with_file_name(format!(".{name}.{:08x}.part", rand::random::<u32>()))
}

/// Decrypted media of encrypted chats, kept to be shown and opened again.
fn e2ee_dir() -> Result<PathBuf> {
    Ok(cache_dir()?.join("e2ee"))
}

/// Put a file we sent to an encrypted chat in the cache of decrypted media,
/// so opening it later does not download it again. Best effort.
/// `generation` is the cache's when the sending started.
pub fn keep_sent(path: &Path, r: &MediaRef, generation: u64) {
    let result = (|| -> Result<()> {
        let dir = e2ee_dir()?;
        std::fs::create_dir_all(&dir)?;
        let ext = media_extension(&r.mime).unwrap_or("bin");
        let target = dir.join(format!("{}.{ext}", r.cache_name()));
        // Never half a file under the final name.
        let part = part_path(&target);
        let copied = std::fs::copy(path, &part).and_then(|_| std::fs::rename(&part, &target));
        if let Err(e) = copied {
            let _ = std::fs::remove_file(&part);
            return Err(e.into());
        }
        check_still_wanted(&target, generation)
    })();
    if let Err(e) = result {
        tracing::debug!(
            error = format!("{e:#}"),
            "could not keep a copy of a sent file"
        );
    }
}

/// What downloading the media of encrypted chats needs: the connected
/// encrypted-chat client (for the media hosts) and the Messenger site.
#[derive(Clone)]
pub struct E2eeSource {
    pub client: crate::e2ee::client::Client,
    pub origin: String,
}

/// Downloads and decodes media for the UI. Cheap to clone.
#[derive(Clone)]
pub struct Media {
    http: reqwest::Client,
    ui: std::sync::mpsc::Sender<UiEvent>,
    ctx: egui::Context,
    inflight: Arc<Mutex<HashSet<ImageKey>>>,
    audio_inflight: Arc<Mutex<HashSet<MediaSource>>>,
    slots: Arc<Semaphore>,
    e2ee: Arc<Mutex<Option<E2eeSource>>>,
}

impl Media {
    pub fn new(ui: std::sync::mpsc::Sender<UiEvent>, ctx: egui::Context) -> Self {
        // No cookies: Messenger's CDN links are signed and do not need the session.
        let http = reqwest::Client::builder()
            .user_agent(crate::proto::http::useragent::USER_AGENT)
            .connect_timeout(Duration::from_secs(20))
            .read_timeout(Duration::from_secs(60))
            .build()
            .unwrap_or_default();
        Self {
            http,
            ui,
            ctx,
            inflight: Arc::new(Mutex::new(HashSet::new())),
            audio_inflight: Arc::new(Mutex::new(HashSet::new())),
            slots: Arc::new(Semaphore::new(PARALLEL_IMAGES)),
            e2ee: Arc::new(Mutex::new(None)),
        }
    }

    /// Set (or, when encrypted chats disconnect, clear) what downloads their media.
    pub fn set_e2ee(&self, source: Option<E2eeSource>) {
        *self.e2ee.lock().unwrap() = source;
    }

    /// The decrypted file of an encrypted chat's attachment, downloaded and
    /// decrypted into the cache unless it is there already.
    async fn e2ee_file(&self, r: &MediaRef) -> Result<PathBuf> {
        let generation = cache_generation();
        let dir = e2ee_dir()?;
        let ext = media_extension(&r.mime).unwrap_or("bin");
        let path = dir.join(format!("{}.{ext}", r.cache_name()));
        if tokio::fs::try_exists(&path).await.unwrap_or(false) {
            return Ok(path);
        }
        let source = self
            .e2ee
            .lock()
            .unwrap()
            .clone()
            .context("encrypted chats are not connected")?;
        let conn = source
            .client
            .media_conn()
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))
            .context("asking for the media servers")?;
        let data = crate::e2ee::media::download(
            &self.http,
            &conn,
            &source.origin,
            crate::proto::http::useragent::USER_AGENT,
            r,
            MAX_E2EE_BYTES,
        )
        .await?;
        tokio::fs::create_dir_all(&dir).await?;
        let part = part_path(&path);
        let written = async {
            tokio::fs::write(&part, &data).await?;
            tokio::fs::rename(&part, &path).await
        }
        .await;
        if let Err(e) = written {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(e.into());
        }
        check_still_wanted(&path, generation)?;
        Ok(path)
    }

    /// Read a file to show it, if it is not over `limit` bytes.
    async fn read_limited(path: &Path, limit: u64, what: &str) -> Result<Vec<u8>> {
        let len = tokio::fs::metadata(path).await?.len();
        if len > limit {
            bail!("{what} too large to show here");
        }
        tokio::fs::read(path).await.context("reading the file")
    }

    fn emit(&self, ev: UiEvent) {
        let _ = self.ui.send(ev);
        self.ctx.request_repaint();
    }

    /// Load an image in the background; answers with `UiEvent::ImageLoaded`.
    pub fn load_image(&self, key: ImageKey) {
        if !self.inflight.lock().unwrap().insert(key.clone()) {
            return;
        }
        let this = self.clone();
        tokio::spawn(async move {
            let result = {
                let _slot = this.slots.acquire().await;
                this.fetch_and_decode(&key).await
            };
            if let Err(e) = &result {
                tracing::debug!(error = format!("{e:#}"), "image not loaded");
            }
            this.inflight.lock().unwrap().remove(&key);
            this.emit(UiEvent::ImageLoaded {
                key,
                result: result.map_err(|e| format!("{e:#}")),
            });
        });
    }

    async fn fetch_and_decode(&self, key: &ImageKey) -> Result<DecodedImage> {
        let bytes = match &key.source {
            MediaSource::File(path) => Self::read_limited(path, MAX_IMAGE_BYTES, "image").await?,
            MediaSource::Url(url) => match MediaRef::from_url(url) {
                Some(r) => {
                    let path = self.e2ee_file(&r).await?;
                    Self::read_limited(&path, MAX_IMAGE_BYTES, "image").await?
                }
                None => self.download(url, MAX_IMAGE_BYTES).await?.1,
            },
        };
        let max_side = key.max_side;
        tokio::task::spawn_blocking(move || decode(&bytes, max_side)).await?
    }

    /// Load a voice message or audio file in the background; answers with
    /// `UiEvent::AudioLoaded`.
    pub fn load_audio(&self, source: MediaSource) {
        if !self.audio_inflight.lock().unwrap().insert(source.clone()) {
            return;
        }
        let this = self.clone();
        tokio::spawn(async move {
            let result = this.fetch_audio(&source).await;
            if let Err(e) = &result {
                tracing::debug!(error = format!("{e:#}"), "audio not loaded");
            }
            this.audio_inflight.lock().unwrap().remove(&source);
            this.emit(UiEvent::AudioLoaded {
                source,
                result: result.map_err(|e| format!("{e:#}")),
            });
        });
    }

    async fn fetch_audio(&self, source: &MediaSource) -> Result<DecodedAudio> {
        let bytes = match source {
            MediaSource::File(path) => Self::read_limited(path, MAX_AUDIO_BYTES, "audio").await?,
            MediaSource::Url(url) => match MediaRef::from_url(url) {
                Some(r) => {
                    let path = self.e2ee_file(&r).await?;
                    Self::read_limited(&path, MAX_AUDIO_BYTES, "audio").await?
                }
                None => self.download(url, MAX_AUDIO_BYTES).await?.1,
            },
        };
        tokio::task::spawn_blocking(move || crate::audio::decode::decode(&bytes)).await?
    }

    /// GET a URL into memory. Returns (content type, body).
    async fn download(&self, url: &str, limit: u64) -> Result<(String, Vec<u8>)> {
        check_url(url)?;
        let mut resp = self
            .http
            .get(url)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(download_error)?;
        if resp.content_length().is_some_and(|n| n > limit) {
            bail!("file too large");
        }
        let ct = content_type(&resp);
        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(download_error)? {
            body.extend_from_slice(&chunk);
            if body.len() as u64 > limit {
                bail!("file too large");
            }
        }
        Ok((ct, body))
    }

    /// Download a photo or video, then open it with the default app or save it to the
    /// Downloads folder. Reports the outcome as a `Notice`.
    pub fn open(&self, url: String, filename: String, save: bool) {
        let this = self.clone();
        tokio::spawn(async move {
            let notice = match this.download_to_disk(&url, &filename, save).await {
                Ok(path) if save => format!("Saved to {}", path.display()),
                Ok(path) => match open::that_detached(&path) {
                    Ok(()) => "Opening in your default app…".to_string(),
                    Err(e) => {
                        tracing::warn!(error = %e, "could not open the file");
                        format!("Could not open the file: {e}")
                    }
                },
                Err(e) => {
                    tracing::warn!(error = format!("{e:#}"), save, "media download failed");
                    format!("Could not {} it: {e:#}", if save { "save" } else { "open" })
                }
            };
            this.emit(UiEvent::Notice(notice));
        });
    }

    async fn download_to_disk(&self, url: &str, filename: &str, save: bool) -> Result<PathBuf> {
        if let Some(r) = MediaRef::from_url(url) {
            return self.e2ee_to_disk(&r, filename, save).await;
        }
        let generation = cache_generation();
        check_url(url)?;
        let mut resp = self
            .http
            .get(url)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(download_error)?;
        if resp
            .content_length()
            .is_some_and(|n| n > MAX_DOWNLOAD_BYTES)
        {
            bail!("file too large");
        }
        let ext = media_extension(&content_type(&resp));
        // `reserved`: an empty file holding the chosen name in Downloads, so two saves
        // of the same name, or a file appearing meanwhile, never get overwritten.
        let (target, reserved) = if save {
            let dir = dirs::download_dir()
                .or_else(dirs::home_dir)
                .context("no Downloads folder")?;
            let name = media_save_name(filename, ext);
            let target = tokio::task::spawn_blocking(move || reserve_unique_path(&dir, &name))
                .await?
                .context("choosing a file name in Downloads")?;
            (target, true)
        } else {
            // Opening: only photos, videos and audio, with an extension we chose.
            let ext = ext.context("not a photo or video")?;
            let dir = cache_dir()?;
            tokio::fs::create_dir_all(&dir).await?;
            let mut h = std::collections::hash_map::DefaultHasher::new();
            url.hash(&mut h);
            (dir.join(format!("{:016x}.{ext}", h.finish())), false)
        };
        // A temporary name of our own next to the target: never an existing file
        // of the user's ("report.part" next to "report.pdf").
        let part = part_path(&target);
        let created = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&part)
            .await
            .with_context(|| format!("creating {}", part.display()));
        let mut file = match created {
            Ok(f) => f,
            Err(e) => {
                if reserved {
                    let _ = tokio::fs::remove_file(&target).await;
                }
                return Err(e);
            }
        };
        let mut written = 0u64;
        let result: Result<()> = async {
            while let Some(chunk) = resp.chunk().await.map_err(download_error)? {
                written += chunk.len() as u64;
                if written > MAX_DOWNLOAD_BYTES {
                    bail!("file too large");
                }
                file.write_all(&chunk).await?;
            }
            file.flush().await?;
            Ok(())
        }
        .await;
        drop(file);
        // Replaces only our own empty placeholder (or our own cache file).
        let result = match result {
            Ok(()) => tokio::fs::rename(&part, &target).await.map_err(Into::into),
            Err(e) => Err(e),
        };
        if let Err(e) = result {
            let _ = tokio::fs::remove_file(&part).await;
            if reserved {
                let _ = tokio::fs::remove_file(&target).await;
            }
            return Err(e);
        }
        // A file saved to Downloads is the user's: it stays.
        if !save {
            check_still_wanted(&target, generation)?;
        }
        Ok(target)
    }
}

impl Media {
    /// An encrypted chat's attachment: opened from the cache (photos, videos
    /// and audio only, as for other chats), or copied to Downloads.
    async fn e2ee_to_disk(&self, r: &MediaRef, filename: &str, save: bool) -> Result<PathBuf> {
        let ext = media_extension(&r.mime);
        if !save && ext.is_none() {
            bail!("only photos, videos and audio open here: save the file instead");
        }
        let cached = self.e2ee_file(r).await?;
        if !save {
            return Ok(cached);
        }
        let dir = dirs::download_dir()
            .or_else(dirs::home_dir)
            .context("no Downloads folder")?;
        let name = media_save_name(filename, ext);
        let target = tokio::task::spawn_blocking(move || reserve_unique_path(&dir, &name))
            .await?
            .context("choosing a file name in Downloads")?;
        let part = part_path(&target);
        let copied = async {
            tokio::fs::copy(&cached, &part).await?;
            tokio::fs::rename(&part, &target).await
        }
        .await;
        if let Err(e) = copied {
            let _ = tokio::fs::remove_file(&part).await;
            let _ = tokio::fs::remove_file(&target).await;
            return Err(e).context("saving to Downloads");
        }
        Ok(target)
    }
}

/// Copies of attachments being forwarded to another chat, one folder per message.
fn forward_dir() -> Result<PathBuf> {
    Ok(cache_dir()?.join("forward"))
}

/// Forwarded files kept this long (a failed send can be retried meanwhile).
const FORWARD_KEEP: Duration = Duration::from_secs(24 * 3600);

impl Media {
    /// The file of `a` on this computer, to send it again in another chat: a copy
    /// with the attachment's own name, in a folder of its own (`otid`) under the
    /// media cache. Photos and videos of encrypted chats are decrypted on the way.
    pub async fn fetch_for_forward(&self, a: &AttachmentSummary, otid: &str) -> Result<PathBuf> {
        let generation = cache_generation();
        let path = self.copy_for_forward(a, otid).await?;
        check_still_wanted(&path, generation)?;
        Ok(path)
    }

    async fn copy_for_forward(&self, a: &AttachmentSummary, otid: &str) -> Result<PathBuf> {
        let root = forward_dir()?;
        prune_forwarded(&root).await;
        let dir = root.join(safe_filename(otid));
        tokio::fs::create_dir_all(&dir).await?;
        let title = if a.title.trim().is_empty() {
            "file"
        } else {
            a.title.as_str()
        };
        if let Some(local) = a.local_path.as_ref().filter(|p| p.is_file()) {
            let name = local
                .file_name()
                .map_or_else(|| title.to_string(), |n| n.to_string_lossy().into_owned());
            let target = dir.join(safe_filename(&name));
            tokio::fs::copy(local, &target)
                .await
                .context("copying the file")?;
            return Ok(target);
        }
        let url = a
            .url
            .as_deref()
            .or(a
                .preview_url
                .as_deref()
                .filter(|_| a.kind == AttachmentKind::Image))
            .context("this attachment has no file")?;
        if let Some(r) = MediaRef::from_url(url) {
            let cached = self.e2ee_file(&r).await?;
            let target = dir.join(media_save_name(title, media_extension(&r.mime)));
            tokio::fs::copy(&cached, &target)
                .await
                .context("copying the file")?;
            return Ok(target);
        }
        let (ct, body) = self.download(url, MAX_UPLOAD_BYTES).await?;
        let target = dir.join(media_save_name(title, media_extension(&ct)));
        tokio::fs::write(&target, &body)
            .await
            .context("saving the file")?;
        Ok(target)
    }
}

/// Removes the copies of forwarded files older than [`FORWARD_KEEP`].
async fn prune_forwarded(root: &Path) {
    let Ok(mut entries) = tokio::fs::read_dir(root).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let old = entry
            .metadata()
            .await
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > FORWARD_KEEP);
        if old {
            let _ = tokio::fs::remove_dir_all(entry.path()).await;
        }
    }
}

/// Why a download failed, without the link: it is signed, so whoever has it can
/// open the file.
fn download_error(e: reqwest::Error) -> anyhow::Error {
    anyhow::Error::new(e.without_url()).context("downloading")
}

fn content_type(resp: &reqwest::Response) -> String {
    resp.headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string()
}

/// Media links come from message data: only fetch plain https URLs.
fn check_url(url: &str) -> Result<()> {
    let u = url::Url::parse(url).context("bad media link")?;
    if u.scheme() != "https" || u.host_str().is_none() {
        bail!("refusing to download a non-https link");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_by_magic_then_extension() {
        let p = Path::new("x.bin");
        assert_eq!(detect(p, b"\xff\xd8\xff\xe0..").mime, "image/jpeg");
        assert_eq!(detect(p, b"\x89PNG\r\n\x1a\n").mime, "image/png");
        assert_eq!(detect(p, b"GIF89a").mime, "image/gif");
        assert_eq!(detect(p, b"RIFF\0\0\0\0WEBPVP8 ").mime, "image/webp");
        assert_eq!(detect(p, b"\0\0\0\x20ftypisom").mime, "video/mp4");
        assert_eq!(detect(p, b"\0\0\0\x14ftypqt  ").mime, "video/quicktime");
        assert_eq!(detect(p, b"\0\0\0\x18ftypheic").kind, AttachmentKind::Image);
        assert_eq!(detect(p, b"\x1a\x45\xdf\xa3").mime, "video/webm");
        assert_eq!(detect(p, b"OggS\0\x02").mime, "audio/ogg");
        assert_eq!(detect(Path::new("a.opus"), b"").kind, AttachmentKind::Audio);
        assert_eq!(
            detect(Path::new("a.MKV"), b"\x1a\x45\xdf\xa3").mime,
            "video/x-matroska"
        );
        // A photo with the wrong extension is still a photo.
        assert_eq!(
            detect(Path::new("photo.pdf"), b"\xff\xd8\xff").kind,
            AttachmentKind::Image
        );
        assert_eq!(detect(Path::new("Clip.MOV"), b"").mime, "video/quicktime");
        assert_eq!(
            detect(Path::new("doc.pdf"), b"%PDF").kind,
            AttachmentKind::File
        );
        assert_eq!(
            detect(Path::new("noext"), b"").mime,
            "application/octet-stream"
        );
    }

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_fn(w, h, |x, y| image::Rgba([x as u8, y as u8, 0, 255]));
        let mut out = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn decodes_and_shrinks_keeping_the_aspect_ratio() {
        let d = decode(&png(400, 100), 200).unwrap();
        assert_eq!((d.width, d.height), (200, 50));
        assert_eq!(d.rgba.len(), 200 * 50 * 4);
        let d = decode(&png(30, 20), 200).unwrap();
        assert_eq!((d.width, d.height), (30, 20));
        assert!(decode(b"not an image", 100).is_err());
        assert!(decode(&png(10, 10)[..20], 100).is_err());
    }

    #[test]
    fn filenames_are_made_safe() {
        assert_eq!(safe_filename("../../etc/passwd"), "passwd");
        assert_eq!(safe_filename(r"C:\Users\x\a.jpg"), "a.jpg");
        assert_eq!(safe_filename("a<b>c:d|e?.jpg"), "a_b_c_d_e_.jpg");
        assert_eq!(safe_filename("  .hidden. "), "hidden");
        assert_eq!(safe_filename(""), "file");
        assert_eq!(safe_filename("CON.txt"), "file_CON.txt");
        assert_eq!(safe_filename("com1"), "file_com1");
        assert_eq!(safe_filename("Ảnh đẹp.jpg"), "Ảnh đẹp.jpg");
        let long = format!("{}.mp4", "x".repeat(300));
        let s = safe_filename(&long);
        assert!(s.chars().count() <= 120 && s.ends_with(".mp4"));
        // File systems count bytes, and more is added to the name after this.
        for c in ["ệ", "日", "😀"] {
            let s = safe_filename(&format!("{}.mp4", c.repeat(119)));
            assert!(s.len() <= 200 && s.ends_with(".mp4"), "{}", s.len());
        }
        assert!(safe_filename(&"日".repeat(119)).len() <= 200);
    }

    /// A PNG header for a picture of this size, with no picture data.
    fn png_header(w: u32, h: u32) -> Vec<u8> {
        let mut png = png(1, 1);
        png[16..20].copy_from_slice(&w.to_be_bytes());
        png[20..24].copy_from_slice(&h.to_be_bytes());
        let crc = crc32(&png[12..29]);
        png[29..33].copy_from_slice(&crc.to_be_bytes());
        png
    }

    fn crc32(data: &[u8]) -> u32 {
        !data.iter().fold(!0u32, |mut crc, b| {
            crc ^= u32::from(*b);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(crc & 1));
            }
            crc
        })
    }

    #[test]
    fn a_small_file_cannot_claim_a_huge_picture() {
        // 16000 x 16000 is 1 GB of pixels: refused before it is allocated.
        let e = decode(&png_header(16_000, 16_000), 200).unwrap_err();
        assert!(format!("{e:#}").contains("too large to show"), "{e:#}");
        // The same file at a normal size only lacks its data.
        let e = decode(&png_header(1000, 1000), 200).unwrap_err();
        assert!(!format!("{e:#}").contains("too large to show"), "{e:#}");
    }

    #[test]
    fn a_download_that_ends_after_log_out_leaves_no_file() {
        let dir = std::env::temp_dir().join(format!("mn-late-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let file = dir.join("sub/a.jpg");
        std::fs::write(&file, b"x").unwrap();
        let generation = cache_generation();
        check_still_wanted(&file, generation).unwrap();
        assert!(file.exists());
        CACHE_GENERATION.fetch_add(1, Ordering::SeqCst);
        assert!(check_still_wanted(&file, generation).is_err());
        assert!(!file.exists());
        std::fs::write(&file, b"x").unwrap();
        remove_tree(&dir).unwrap();
        assert!(!dir.exists());
    }

    #[tokio::test]
    async fn a_failed_download_does_not_show_its_link() {
        let (ui, _rx) = std::sync::mpsc::channel();
        let media = Media::new(ui, egui::Context::default());
        let url = "https://127.0.0.1:1/a.jpg?oh=SIGNED";
        let e = media.download(url, 10).await.unwrap_err();
        assert!(!format!("{e:#}").contains("SIGNED"), "{e:#}");
    }

    #[test]
    fn only_our_recordings_are_voice_files() {
        let dir = voice_dir().unwrap();
        assert!(is_voice_file(&dir.join("voice-123.ogg")));
        assert!(!is_voice_file(Path::new("/tmp/voice-123.ogg")));
        assert!(!is_voice_file(&dir.join("song.ogg")));
        assert!(!is_voice_file(&dir.join("voice-1.mp3")));
    }

    #[test]
    fn only_media_types_get_an_extension() {
        assert_eq!(media_extension("image/jpeg"), Some("jpg"));
        assert_eq!(media_extension("video/mp4; codecs=avc1"), Some("mp4"));
        assert_eq!(media_extension("audio/ogg"), Some("ogg"));
        assert_eq!(media_extension("application/x-msdownload"), None);
        assert_eq!(media_extension("text/html"), None);
        assert_eq!(media_extension(""), None);
    }

    #[test]
    fn group_photos_are_pictures_messenger_takes() {
        let p = Path::new("x");
        let kind = |head: &[u8]| group_photo_type(p, head).ok();
        assert_eq!(kind(b"\xff\xd8\xff\xe0.."), Some("image/jpeg"));
        assert_eq!(kind(b"\x89PNG\r\n\x1a\n"), Some("image/png"));
        assert_eq!(kind(b"GIF89a"), None);
        assert_eq!(kind(b"%PDF-1.7"), None);
        let mut big = b"\xff\xd8\xff\xe0".to_vec();
        big.resize(MAX_UPLOAD_BYTES as usize + 1, 0);
        assert_eq!(kind(&big), None);
    }

    #[test]
    fn an_exported_chat_is_private_and_overwrites_nothing() {
        let dir = std::env::temp_dir().join(format!("mn-private-{}", std::process::id()));
        let a = save_private_in(&dir, "chat.txt", b"one").unwrap();
        let b = save_private_in(&dir, "chat.txt", b"two").unwrap();
        assert_eq!(std::fs::read(&a).unwrap(), b"one");
        assert_eq!(std::fs::read(&b).unwrap(), b"two");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&a).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn unique_paths_do_not_overwrite() {
        let dir = std::env::temp_dir().join(format!("mn-unique-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = reserve_unique_path(&dir, "v.mp4").unwrap();
        assert_eq!(a.file_name().unwrap(), "v.mp4");
        // Reserved, even though nothing was written yet.
        let b = reserve_unique_path(&dir, "v.mp4").unwrap();
        assert_eq!(b.file_name().unwrap(), "v (2).mp4");
        // The temporary file is ours alone, never "v.part" that the user may have.
        std::fs::write(dir.join("v.part"), b"keep").unwrap();
        let part = part_path(&a);
        assert_ne!(part.file_name().unwrap(), "v.part");
        assert!(
            part.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with(".v.mp4.")
        );
        assert_eq!(std::fs::read(dir.join("v.part")).unwrap(), b"keep");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn saved_names_hide_no_tricks() {
        assert_eq!(safe_filename("photo\u{202E}gpj.exe"), "photogpj.exe");
        assert_eq!(safe_filename("a\u{200B}b\u{2066}.jpg"), "ab.jpg");
        assert_eq!(media_save_name("clip.mp4", Some("mp4")), "clip.mp4");
        assert_eq!(media_save_name("IMG_1.JPEG", Some("jpg")), "IMG_1.JPEG");
        assert_eq!(media_save_name("clip", Some("mp4")), "clip.mp4");
        assert_eq!(
            media_save_name("holiday.mp4.exe", Some("mp4")),
            "holiday.mp4.exe.mp4"
        );
        assert_eq!(media_save_name("notes.txt", None), "notes.txt");
    }

    #[test]
    fn only_https_links_are_fetched() {
        assert!(check_url("https://scontent.xx.fbcdn.net/v/t1/a.jpg?oh=1").is_ok());
        assert!(check_url("http://example.com/a.jpg").is_err());
        assert!(check_url("file:///etc/passwd").is_err());
        assert!(check_url("not a url").is_err());
    }
}
