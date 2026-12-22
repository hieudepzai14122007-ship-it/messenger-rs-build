// Ported from mautrix-meta's messagix (pkg/messagix/httpclient/mercury.go and
// pkg/messagix/types/mercury.go), AGPL-3.0-or-later.

//! Media uploads (MX `SendMercuryUploadRequest`): a photo, video or file is posted to
//! `/ajax/mercury/upload.php` and the server answers with its Facebook id, which a
//! SendMessage task then attaches (`attachment_fbids`).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use reqwest::header::{self, HeaderValue};
use serde_json::Value;

use super::client::{HttpClient, check_redirect, describe_reqwest_error};
use super::error::{ERROR_CODE_PLEASE_RELOAD_PAGE, HttpError};
use super::graphql::ANTI_JS_PREFIX;

/// Upload attempts when the response cannot be used (MX retries parse failures).
const MAX_ATTEMPTS: u32 = 3;
/// Bytes per chunk of the request body (progress granularity).
const CHUNK: usize = 64 * 1024;

/// Called with (bytes sent, total bytes) while the body is streamed.
pub type Progress = Arc<dyn Fn(u64, u64) + Send + Sync>;

/// What the server returned for an upload (MX `FileMetadata`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UploadedMedia {
    pub image_id: i64,
    pub video_id: i64,
    pub gif_id: i64,
    pub audio_id: i64,
    pub file_id: i64,
    pub src: String,
    pub thumbnail_src: String,
}

impl UploadedMedia {
    /// MX `GetFbId`: the id to put in `attachment_fbids`.
    pub fn fbid(&self) -> i64 {
        [
            self.video_id,
            self.audio_id,
            self.image_id,
            self.gif_id,
            self.file_id,
        ]
        .into_iter()
        .find(|&id| id != 0)
        .unwrap_or(0)
    }
}

/// MX `StringOrInt`: ids come as numbers or as strings.
fn id_field(meta: &Value, key: &str) -> Result<i64> {
    match meta.get(key) {
        None | Some(Value::Null) => Ok(0),
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .ok_or_else(|| anyhow!("{key} is not an integer")),
        Some(Value::String(s)) if s.is_empty() => Ok(0),
        Some(Value::String(s)) => s.parse().with_context(|| format!("{key} is not a number")),
        Some(_) => bail!("{key} has an unexpected type"),
    }
}

/// MX `parseMercuryResponse` + `parseMetadata`.
pub fn parse_upload_response(body: &[u8]) -> Result<UploadedMedia> {
    let json = body.strip_prefix(ANTI_JS_PREFIX).unwrap_or(body);
    let v: Value = serde_json::from_slice(json).context("failed to parse mercury response")?;
    let code = v.get("error").and_then(Value::as_i64).unwrap_or(0);
    let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
    if code != 0 {
        return Err(HttpError::Api {
            code,
            summary: text("errorSummary"),
            description: text("errorDescription"),
            redirect_to: text("redirectTo"),
        }
        .into());
    }
    let redirect = text("redirect");
    if redirect.contains("/consent/") {
        return Err(HttpError::ConsentRequired { url: redirect }.into());
    }
    // Images: `metadata: [{...}]`; videos: `metadata: {"0": {...}}`.
    let meta = match v.pointer("/payload/metadata") {
        Some(Value::Array(a)) => a.first(),
        Some(Value::Object(o)) => o.get("0"),
        None | Some(Value::Null) => bail!("no metadata in upload response"),
        Some(_) => bail!("unexpected metadata in upload response"),
    }
    .ok_or_else(|| anyhow!("no metadata in upload response"))?;
    let s = |k: &str| meta.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
    let media = UploadedMedia {
        image_id: id_field(meta, "image_id")?,
        video_id: id_field(meta, "video_id")?,
        gif_id: id_field(meta, "gif_id")?,
        audio_id: id_field(meta, "audio_id")?,
        file_id: id_field(meta, "file_id")?,
        src: s("src"),
        thumbnail_src: s("thumbnail_src"),
    };
    if media.fbid() <= 0 {
        bail!("upload response has no media id");
    }
    Ok(media)
}

/// The loudness curve Messenger draws for a voice message (MX `WaveformData`).
#[derive(Debug, Clone, PartialEq)]
pub struct Waveform {
    /// 0..=1, evenly spread over the clip.
    pub amplitudes: Vec<f32>,
    /// Amplitudes per second.
    pub sampling_freq: u32,
}

impl Waveform {
    /// At most this many values are sent (MX `ruploadWaveformMaxSamples`).
    pub const MAX_SAMPLES: usize = 300;

    /// From evenly spread loudness values over a clip of `duration_ms`: pooled
    /// down to `MAX_SAMPLES` keeping the peaks, like MX `downsampleWaveform`.
    pub fn new(levels: &[f32], duration_ms: i64) -> Self {
        let amplitudes: Vec<f32> = if levels.len() <= Self::MAX_SAMPLES {
            levels.to_vec()
        } else {
            let n = levels.len();
            (0..Self::MAX_SAMPLES)
                .map(|i| {
                    levels[i * n / Self::MAX_SAMPLES..(i + 1) * n / Self::MAX_SAMPLES]
                        .iter()
                        .copied()
                        .fold(0.0, f32::max)
                })
                .collect()
        };
        // MX `makeWaveformData`: 9 per second when the length is unknown.
        let sampling_freq = if duration_ms > 0 {
            ((amplitudes.len() as f64 * 1000.0 / duration_ms as f64).round() as u32).max(1)
        } else {
            9
        };
        Self {
            amplitudes,
            sampling_freq,
        }
    }

    fn to_json(&self) -> String {
        let amplitudes: Vec<f64> = self
            .amplitudes
            .iter()
            .map(|&a| (f64::from(a.clamp(0.0, 1.0)) * 1000.0).round() / 1000.0)
            .collect();
        serde_json::json!({ "amplitudes": amplitudes, "sampling_freq": self.sampling_freq })
            .to_string()
    }
}

/// Keep a file name safe inside a quoted multipart header.
fn header_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '"' | '\\' | '\r' | '\n' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    if cleaned.trim().is_empty() {
        "file".into()
    } else {
        cleaned
    }
}

/// MX `newMercuryMediaPayload`: one `farr` part, after the voice clip fields for a
/// voice message. Returns (body, content type).
pub fn multipart_body(
    filename: &str,
    mime: &str,
    data: &[u8],
    voice: Option<&Waveform>,
) -> (Vec<u8>, String) {
    const ALNUM: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let suffix: String = (0..16)
        .map(|_| ALNUM[rand::random_range(0..ALNUM.len())] as char)
        .collect();
    let boundary = format!("----WebKitFormBoundary{suffix}");
    let mime = if mime.is_empty() || mime.contains(['\r', '\n']) {
        "application/octet-stream"
    } else {
        mime
    };
    let mut body = Vec::with_capacity(data.len() + 256);
    if let Some(waveform) = voice {
        let mut field = |name: &str, value: &str| {
            body.extend_from_slice(
                format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
                )
                .as_bytes(),
            );
        };
        field("voice_clip", "true");
        field("voice_clip_waveform_data", &waveform.to_json());
    }
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"farr\"; filename=\"{}\"\r\n\
             Content-Type: {mime}\r\n\r\n",
            header_filename(filename)
        )
        .as_bytes(),
    );
    body.extend_from_slice(data);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (body, format!("multipart/form-data; boundary={boundary}"))
}

/// A request body that reports how much of it was handed to the connection.
fn progress_body(body: Arc<Vec<u8>>, progress: Option<Progress>) -> reqwest::Body {
    reqwest::Body::wrap_stream(progress_chunks(body, progress))
}

fn progress_chunks(
    body: Arc<Vec<u8>>,
    progress: Option<Progress>,
) -> impl futures_util::Stream<Item = Result<Vec<u8>, std::io::Error>> + Send + Sync + 'static {
    let total = body.len() as u64;
    let sent = Arc::new(AtomicU64::new(0));
    let chunks = (0..body.len()).step_by(CHUNK).map(move |start| {
        let end = (start + CHUNK).min(body.len());
        let n = sent.fetch_add((end - start) as u64, Ordering::Relaxed) + (end - start) as u64;
        if let Some(p) = &progress {
            p(n, total);
        }
        Ok::<_, std::io::Error>(body[start..end].to_vec())
    });
    futures_util::stream::iter(chunks)
}

impl HttpClient {
    /// Upload a file to Messenger and return its ids. `thread` is only used for the
    /// referer, like the web client. With `voice`, the file is sent as a voice message.
    pub async fn upload_media(
        &self,
        thread: i64,
        filename: &str,
        mime: &str,
        data: &[u8],
        voice: Option<&Waveform>,
        progress: Option<Progress>,
    ) -> Result<UploadedMedia> {
        let (body, content_type) = multipart_body(filename, mime, data, voice);
        let body = Arc::new(body);
        let mut attempt = 0;
        loop {
            attempt += 1;
            let result = self
                .upload_once(thread, &content_type, body.clone(), progress.clone())
                .await;
            let err = match result {
                Ok(m) if m.fbid() != 0 => return Ok(m),
                Ok(_) => anyhow!("the upload response had no media id"),
                Err(e) => e,
            };
            let permanent = err.chain().any(|c| {
                c.downcast_ref::<HttpError>().is_some_and(|h| {
                    h.is_permanent()
                        || matches!(h, HttpError::Api { code, .. } if *code == ERROR_CODE_PLEASE_RELOAD_PAGE)
                })
            });
            if permanent || attempt >= MAX_ATTEMPTS {
                return Err(err.context("uploading the file"));
            }
            tracing::warn!(
                error = format!("{err:#}"),
                attempt,
                "upload failed, retrying"
            );
            tokio::time::sleep(Duration::from_secs(3 * u64::from(attempt))).await;
        }
    }

    async fn upload_once(
        &self,
        thread: i64,
        content_type: &str,
        body: Arc<Vec<u8>>,
        progress: Option<Progress>,
    ) -> Result<UploadedMedia> {
        let query = self.new_http_query()?.encode();
        let endpoints = self.endpoints();
        let url = format!("{}{query}", endpoints.media_upload);
        let mut h = self.build_headers(true, false);
        let mut set = |name: header::HeaderName, value: &str| {
            if let Ok(v) = HeaderValue::from_str(value) {
                h.insert(name, v);
            }
        };
        set(header::ACCEPT, "*/*");
        set(header::CONTENT_TYPE, content_type);
        set(header::CONTENT_LENGTH, &body.len().to_string());
        set(header::ORIGIN, &endpoints.base);
        set(header::REFERER, &format!("{}{thread}/", endpoints.thread));
        set(header::HeaderName::from_static("priority"), "u=1, i");
        set(header::HeaderName::from_static("sec-fetch-dest"), "empty");
        set(header::HeaderName::from_static("sec-fetch-mode"), "cors");
        // MX: "header is required"
        set(
            header::HeaderName::from_static("sec-fetch-site"),
            "same-origin",
        );

        tracing::debug!(size = body.len(), "uploading media");
        let resp = self
            .upload_http()
            .post(&url)
            .headers(h)
            .body(progress_body(body, progress))
            .send()
            .await
            .map_err(|e| HttpError::RequestFailed(describe_reqwest_error(e)))?;
        self.update_cookies(resp.headers());
        let status = resp.status().as_u16();
        if (300..400).contains(&status) {
            return Err(redirect_error(resp.url(), status, resp.headers()).into());
        }
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| HttpError::ResponseReadFailed(describe_reqwest_error(e)))?;
        match status {
            429 => return Err(HttpError::RateLimited.into()),
            s if s >= 400 => return Err(HttpError::UnexpectedStatus(s).into()),
            _ => {}
        }
        let media = parse_upload_response(&bytes)?;
        tracing::debug!(fbid = media.fbid(), "upload done");
        Ok(media)
    }
}

/// Why an upload was answered with a redirect: usually the login page or a
/// checkpoint. The file is not sent on to another address.
fn redirect_error(from: &reqwest::Url, status: u16, headers: &header::HeaderMap) -> HttpError {
    headers
        .get(header::LOCATION)
        .and_then(|l| l.to_str().ok())
        .and_then(|l| from.join(l).ok())
        .and_then(|next| check_redirect(&next, 1, headers).err())
        .unwrap_or(HttpError::UnexpectedStatus(status))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_network_error_does_not_show_the_tokens_in_the_address() {
        let e = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get("http://127.0.0.1:1/upload?fb_dtsg=secret")
            .send()
            .await
            .unwrap_err();
        assert!(e.to_string().contains("secret"), "reqwest adds the address");
        assert!(!describe_reqwest_error(e).contains("secret"));
    }

    #[test]
    fn a_redirected_upload_says_why() {
        let from = reqwest::Url::parse("https://www.facebook.com/ajax/mercury/upload.php").unwrap();
        let to = |l: &str| {
            let mut h = header::HeaderMap::new();
            h.insert(header::LOCATION, HeaderValue::from_str(l).unwrap());
            redirect_error(&from, 302, &h)
        };
        assert!(matches!(
            to("/checkpoint/1"),
            HttpError::CheckpointRequired { .. }
        ));
        assert!(matches!(to("/elsewhere"), HttpError::UnexpectedStatus(302)));
        assert!(matches!(
            redirect_error(&from, 302, &header::HeaderMap::new()),
            HttpError::UnexpectedStatus(302)
        ));
    }

    #[test]
    fn image_response_is_an_array() {
        let body = br#"for (;;);{"__ar":1,"payload":{"uploadID":"x","metadata":[{"image_id":1234567890123456,"filename":"a.jpg","filetype":"image/jpeg","src":"https://scontent/a.jpg","fbid":1}]},"lid":"1"}"#;
        let m = parse_upload_response(body).unwrap();
        assert_eq!(m.image_id, 1234567890123456);
        assert_eq!(m.fbid(), 1234567890123456);
        assert_eq!(m.src, "https://scontent/a.jpg");
    }

    #[test]
    fn video_response_is_an_object_with_string_ids() {
        let body = br#"{"payload":{"metadata":{"0":{"video_id":"9007199254740993","filename":"v.mp4","filetype":"video/mp4","thumbnail_src":"https://t"}}}}"#;
        let m = parse_upload_response(body).unwrap();
        // Beyond f64 precision: must come from the string.
        assert_eq!(m.fbid(), 9007199254740993);
        assert_eq!(m.thumbnail_src, "https://t");
    }

    #[test]
    fn video_id_wins_over_image_id() {
        let m = UploadedMedia {
            image_id: 1,
            video_id: 2,
            ..Default::default()
        };
        assert_eq!(m.fbid(), 2);
        assert_eq!(UploadedMedia::default().fbid(), 0);
    }

    #[test]
    fn errors_are_reported() {
        let err = parse_upload_response(
            br#"for (;;);{"error":1357004,"errorSummary":"Sorry, something went wrong","errorDescription":"Please try closing and re-opening your browser window."}"#,
        )
        .unwrap_err();
        let h = err.downcast_ref::<HttpError>().unwrap();
        assert!(matches!(h, HttpError::Api { code: 1357004, .. }));

        let err = parse_upload_response(br#"{"redirect":"https://www.facebook.com/consent/x"}"#)
            .unwrap_err();
        assert!(matches!(
            err.downcast_ref::<HttpError>(),
            Some(HttpError::ConsentRequired { .. })
        ));
        assert!(parse_upload_response(br#"{"payload":{}}"#).is_err());
        assert!(parse_upload_response(br#"{"payload":{"metadata":"x"}}"#).is_err());
        assert!(parse_upload_response(b"<html>").is_err());
        // Metadata without any id must not become `attachment_fbids: [0]`.
        let err = parse_upload_response(
            br#"{"payload":{"metadata":[{"filename":"a.jpg","image_id":"0"}]}}"#,
        )
        .unwrap_err();
        assert!(err.to_string().contains("no media id"), "{err:#}");
    }

    #[test]
    fn multipart_body_has_one_farr_part() {
        let (body, ct) = multipart_body("my \"pic\".jpg", "image/jpeg", b"\xff\xd8DATA", None);
        let boundary = ct.strip_prefix("multipart/form-data; boundary=").unwrap();
        assert!(boundary.starts_with("----WebKitFormBoundary"));
        assert_eq!(boundary.len(), "----WebKitFormBoundary".len() + 16);
        let text = String::from_utf8_lossy(&body);
        assert!(text.starts_with(&format!("--{boundary}\r\n")));
        assert!(text.contains(
            "Content-Disposition: form-data; name=\"farr\"; filename=\"my _pic_.jpg\"\r\n"
        ));
        assert!(text.contains("Content-Type: image/jpeg\r\n\r\n"));
        assert!(body.windows(6).any(|w| w == b"\xff\xd8DATA"));
        assert!(text.ends_with(&format!("\r\n--{boundary}--\r\n")));
        assert!(!text.contains("voice_clip"));
    }

    #[test]
    fn voice_clips_carry_their_waveform_before_the_file() {
        let w = Waveform::new(&[0.0, 0.25, 1.0, 0.123_456], 400);
        assert_eq!(w.sampling_freq, 10);
        let (body, ct) = multipart_body("audioclip-1.ogg", "audio/ogg", b"OggS....", Some(&w));
        let boundary = ct.strip_prefix("multipart/form-data; boundary=").unwrap();
        let text = String::from_utf8_lossy(&body);
        let voice = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"voice_clip\"\r\n\r\ntrue\r\n"
        );
        let wave = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"voice_clip_waveform_data\"\r\n\r\n\
             {{\"amplitudes\":[0.0,0.25,1.0,0.123],\"sampling_freq\":10}}\r\n"
        );
        assert!(text.starts_with(&(voice + &wave)), "{text}");
        assert!(text.contains(
            "name=\"farr\"; filename=\"audioclip-1.ogg\"\r\nContent-Type: audio/ogg\r\n\r\nOggS...."
        ));
    }

    #[test]
    fn long_waveforms_are_pooled_to_300_values() {
        let mut levels = vec![0.1f32; 3000];
        levels[1234] = 0.9;
        let w = Waveform::new(&levels, 300_000);
        assert_eq!(w.amplitudes.len(), 300);
        assert_eq!(w.sampling_freq, 1);
        assert_eq!(w.amplitudes[123], 0.9);
        assert_eq!(w.amplitudes.iter().filter(|&&a| a > 0.5).count(), 1);
        assert_eq!(Waveform::new(&[0.5], 0).sampling_freq, 9);
        assert_eq!(Waveform::new(&[0.5; 20], 2000).sampling_freq, 10);
    }

    #[tokio::test]
    async fn progress_body_reports_every_byte() {
        use futures_util::StreamExt;
        let data = Arc::new(vec![7u8; CHUNK * 2 + 10]);
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let s2 = seen.clone();
        let mut stream = Box::pin(progress_chunks(
            data.clone(),
            Some(Arc::new(move |n, t| s2.lock().unwrap().push((n, t)))),
        ));
        let mut got = Vec::new();
        while let Some(chunk) = stream.next().await {
            got.extend_from_slice(&chunk.unwrap());
        }
        assert_eq!(got, *data);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 3);
        assert_eq!(
            *seen.last().unwrap(),
            (data.len() as u64, data.len() as u64)
        );
    }
}
