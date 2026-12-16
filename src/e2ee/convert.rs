//! What a decrypted encrypted-chat message says, and how to say something.
//!
//! A message decrypts to a `MessageTransport` holding a `MessageApplication`
//! holding a `ConsumerApplication`: three nested protobufs, each wrapped in a
//! versioned `SubProtocol`. This module unwraps them into [`Incoming`] and
//! builds them for sending. Ported from whatsmeow (`armadillomessage.go`,
//! `sendfb.go`; MPL-2.0).

use hmac::{Hmac, KeyInit, Mac};
use prost::Message;
use sha2::Sha256;

use super::media::{MediaKind, MediaRef};
use super::pb::{application as app, common, consumer, media as mt, transport};
use crate::model::AttachmentKind;

/// `enc v="3"`: Messenger's message format (no plaintext padding to strip).
pub const FB_MESSAGE_VERSION: u32 = 3;
/// `MessageTransport.Payload.applicationPayload.version` for Facebook.
const FB_APPLICATION_VERSION: i32 = 2;
const CONSUMER_VERSION: i32 = 1;

#[derive(Debug, thiserror::Error)]
pub enum ConvertError {
    #[error("malformed message: {0}")]
    Protobuf(#[from] prost::DecodeError),
    #[error("unsupported message version {0}")]
    Version(i32),
}

/// A reference to an earlier message: its id and who sent it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MessageRef {
    pub id: String,
    /// Sender JID as text (`fbid@msgr`, or `fbid.device@msgr`); may be empty.
    pub sender: String,
}

/// What a person wrote or did.
#[derive(Debug, Clone, PartialEq)]
pub enum Content {
    Text(String),
    /// A photo, video, voice message, file or sticker.
    Media {
        kind: AttachmentKind,
        voice: bool,
        caption: String,
        file_name: Option<String>,
        details: MediaDetails,
    },
    /// A link with its preview.
    Link {
        text: String,
        url: String,
        title: String,
    },
    Location {
        name: String,
        latitude: f64,
        longitude: f64,
    },
    /// Reaction to `target`; an empty emoji takes it back.
    Reaction {
        target: MessageRef,
        emoji: String,
    },
    Edit {
        target: MessageRef,
        text: String,
    },
    /// The sender unsent `target`.
    Revoke {
        target: MessageRef,
    },
    /// Something this app cannot show yet; the name says what.
    Unsupported(&'static str),
}

/// A decrypted message.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Incoming {
    /// `None` for messages that only carry protocol data (sender keys).
    pub content: Option<Content>,
    pub reply_to: Option<MessageRef>,
    /// A sender key for a group chat: `(group id, serialized distribution message)`.
    pub sender_key: Option<(String, Vec<u8>)>,
    /// Set when another device of ours sent this to someone else: the chat it went to.
    pub sent_to: Option<String>,
}

/// What a message's media transport says about its file.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MediaDetails {
    /// Where to download it and its key; `None` if the message does not say.
    pub file: Option<MediaRef>,
    pub width: u32,
    pub height: u32,
    /// Length of a video or voice message.
    pub seconds: u32,
}

/// Read the kind-specific transport of a photo, video, audio, file or sticker.
/// A transport that does not parse leaves the file unknown (shown by name).
fn media_details(kind: AttachmentKind, sub: Option<&common::SubProtocol>) -> MediaDetails {
    let Some(sub) = sub else {
        return MediaDetails::default();
    };
    let wrapped = |w: Option<mt::Wrapped>| w.and_then(|w| w.transport);
    let file = |k: MediaKind, t: Option<mt::WaMediaTransport>| {
        t.and_then(|t| MediaRef::from_transport(k, &t))
    };
    let parsed = match kind {
        AttachmentKind::Image => sub.decode::<mt::ImageTransport>().map(|t| {
            let a = t.ancillary.unwrap_or_default();
            MediaDetails {
                file: file(MediaKind::Image, wrapped(t.integral)),
                width: a.width.unwrap_or(0),
                height: a.height.unwrap_or(0),
                seconds: 0,
            }
        }),
        AttachmentKind::Video => sub.decode::<mt::VideoTransport>().map(|t| {
            let a = t.ancillary.unwrap_or_default();
            MediaDetails {
                file: file(MediaKind::Video, wrapped(t.integral)),
                width: a.width.unwrap_or(0),
                height: a.height.unwrap_or(0),
                seconds: a.seconds.unwrap_or(0),
            }
        }),
        AttachmentKind::Audio => sub.decode::<mt::AudioTransport>().map(|t| MediaDetails {
            file: file(MediaKind::Audio, wrapped(t.integral)),
            seconds: t.ancillary.and_then(|a| a.seconds).unwrap_or(0),
            ..Default::default()
        }),
        AttachmentKind::Sticker | AttachmentKind::File => {
            let k = if kind == AttachmentKind::Sticker {
                MediaKind::Sticker
            } else {
                MediaKind::Document
            };
            sub.decode::<mt::OtherTransport>().map(|t| {
                let a = t.ancillary.unwrap_or_default();
                let sticker = k == MediaKind::Sticker;
                MediaDetails {
                    file: file(k, wrapped(t.integral)),
                    width: if sticker { a.width.unwrap_or(0) } else { 0 },
                    height: if sticker { a.height.unwrap_or(0) } else { 0 },
                    seconds: 0,
                }
            })
        }
        AttachmentKind::Link | AttachmentKind::Other => return MediaDetails::default(),
    };
    parsed.unwrap_or_default()
}

fn text_of(t: Option<&common::MessageText>) -> String {
    t.and_then(|t| t.text.clone()).unwrap_or_default()
}

fn key_ref(key: Option<&common::MessageKey>) -> MessageRef {
    let key = key.cloned().unwrap_or_default();
    MessageRef {
        id: key.id.unwrap_or_default(),
        sender: key.participant.or(key.remote_jid).unwrap_or_default(),
    }
}

fn media(
    kind: AttachmentKind,
    sub: Option<&common::SubProtocol>,
    caption: Option<&common::MessageText>,
) -> Content {
    Content::Media {
        kind,
        voice: false,
        caption: text_of(caption),
        file_name: None,
        details: media_details(kind, sub),
    }
}

fn consumer_content(c: consumer::ConsumerApplication) -> Option<Content> {
    use consumer::{ApplicationContent, ContentKind, PayloadKind};
    let kind = match c.payload?.payload? {
        PayloadKind::Content(content) => content.content,
        PayloadKind::ApplicationData(data) => {
            return match data.content? {
                ApplicationContent::Revoke(r) => Some(Content::Revoke {
                    target: key_ref(r.key.as_ref()),
                }),
            };
        }
    };
    let Some(kind) = kind else {
        return Some(Content::Unsupported("message"));
    };
    Some(match kind {
        ContentKind::MessageText(t) => Content::Text(t.text.unwrap_or_default()),
        ContentKind::ExtendedTextMessage(t) => {
            let text = text_of(t.text.as_ref());
            match t.canonical_url.or(t.matched_text).filter(|u| !u.is_empty()) {
                Some(url) => Content::Link {
                    text,
                    url,
                    title: t.title.unwrap_or_default(),
                },
                None => Content::Text(text),
            }
        }
        ContentKind::ImageMessage(m) => {
            media(AttachmentKind::Image, m.image.as_ref(), m.caption.as_ref())
        }
        ContentKind::VideoMessage(m) => {
            media(AttachmentKind::Video, m.video.as_ref(), m.caption.as_ref())
        }
        ContentKind::StickerMessage(m) => media(AttachmentKind::Sticker, m.sticker.as_ref(), None),
        ContentKind::AudioMessage(m) => {
            let mut c = media(AttachmentKind::Audio, m.audio.as_ref(), None);
            if let Content::Media { voice, .. } = &mut c {
                *voice = m.ptt.unwrap_or(false);
            }
            c
        }
        ContentKind::DocumentMessage(m) => {
            let mut c = media(AttachmentKind::File, m.document.as_ref(), None);
            if let Content::Media { file_name, .. } = &mut c {
                *file_name = m.file_name;
            }
            c
        }
        ContentKind::LocationMessage(m) => {
            let loc = m.location.unwrap_or_default();
            Content::Location {
                name: loc.name.or(m.address).unwrap_or_default(),
                latitude: loc.degrees_latitude.unwrap_or_default(),
                longitude: loc.degrees_longitude.unwrap_or_default(),
            }
        }
        ContentKind::ReactionMessage(r) => Content::Reaction {
            target: key_ref(r.key.as_ref()),
            emoji: r.text.unwrap_or_default(),
        },
        ContentKind::EditMessage(e) => Content::Edit {
            target: key_ref(e.key.as_ref()),
            text: text_of(e.message.as_ref()),
        },
    })
}

/// Unwrap a decrypted `MessageTransport`.
pub fn decode(plaintext: &[u8]) -> Result<Incoming, ConvertError> {
    let t = transport::MessageTransport::decode(plaintext)?;
    let mut out = Incoming::default();
    if let Some(protocol) = &t.protocol {
        if let Some(skdm) = protocol.ancillary.as_ref().and_then(|a| a.skdm.as_ref())
            && let Some(bytes) = &skdm.axolotl_sender_key_distribution_message
        {
            out.sender_key = Some((skdm.group_id.clone().unwrap_or_default(), bytes.clone()));
        }
        out.sent_to = protocol
            .integral
            .as_ref()
            .and_then(|i| i.dsm.as_ref())
            .and_then(|d| d.destination_jid.clone());
    }
    let Some(sub) = t.payload.and_then(|p| p.application_payload) else {
        return Ok(out);
    };
    let version = sub.version.unwrap_or_default();
    if version != FB_APPLICATION_VERSION {
        // Version 3 is Instagram's format, which Messenger chats do not use.
        return Err(ConvertError::Version(version));
    }
    let application: app::MessageApplication = sub.decode()?;
    if let Some(q) = application
        .metadata
        .as_ref()
        .and_then(|m| m.quoted_message.as_ref())
    {
        out.reply_to = Some(MessageRef {
            id: q.stanza_id.clone().unwrap_or_default(),
            sender: q.participant.clone().unwrap_or_default(),
        });
    }
    let Some(app::Content::SubProtocol(payload)) = application.payload.and_then(|p| p.content)
    else {
        return Ok(out);
    };
    out.content = match payload.sub_protocol {
        Some(app::SubProtocolKind::ConsumerMessage(sub)) => {
            consumer_content(sub.decode::<consumer::ConsumerApplication>()?)
        }
        // Device housekeeping; nothing to show.
        Some(app::SubProtocolKind::MultiDevice(_)) => None,
        Some(app::SubProtocolKind::Armadillo(_)) => {
            Some(Content::Unsupported("Messenger-only message"))
        }
        None => Some(Content::Unsupported("message")),
    };
    Ok(out)
}

/// Something to send, already wrapped down to the per-recipient layer.
pub struct Outgoing {
    /// `MessageTransport.payload`, shared by every recipient device.
    pub payload: transport::Payload,
    /// HMAC of the application bytes with the franking key, sent beside the
    /// ciphertext so the message can be reported (Meta's "message franking").
    pub franking_tag: Vec<u8>,
    /// `type` attribute of the `<message>` stanza.
    pub stanza_type: &'static str,
    /// `edit` attribute, for edits and unsends.
    pub edit: Option<&'static str>,
    /// `decrypt-fail` attribute: hide, rather than show "waiting for this message".
    pub hide_on_failure: bool,
    /// `mediatype` attribute of each `<enc>`, for photos, videos and files.
    pub media_type: Option<&'static str>,
}

/// A file we uploaded, to send as a message.
#[derive(Clone, PartialEq)]
pub struct OutgoingMedia {
    /// Image, Video, Audio (a voice message) or Document.
    pub kind: MediaKind,
    pub direct_path: String,
    pub object_id: Option<String>,
    pub media_key: [u8; 32],
    pub file_sha256: [u8; 32],
    pub file_enc_sha256: [u8; 32],
    pub file_length: u64,
    pub mime: String,
    /// Documents: the name the recipient sees.
    pub file_name: Option<String>,
    pub caption: Option<String>,
    pub width: u32,
    pub height: u32,
    pub seconds: u32,
    /// A small JPEG shown while the photo loads, with its size.
    pub thumbnail: Option<(Vec<u8>, u32, u32)>,
    /// Unix seconds when the key was made.
    pub key_timestamp: i64,
}

// Not derived: the media key decrypts the file.
impl std::fmt::Debug for OutgoingMedia {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutgoingMedia")
            .field("kind", &self.kind)
            .field("mime", &self.mime)
            .field("file_length", &self.file_length)
            .finish_non_exhaustive()
    }
}

impl OutgoingMedia {
    /// Where the file is, as a received copy of this message would say.
    pub fn file_ref(&self) -> MediaRef {
        MediaRef {
            kind: self.kind,
            direct_path: self.direct_path.clone(),
            media_key: self.media_key.to_vec(),
            file_sha256: self.file_sha256.to_vec(),
            file_enc_sha256: self.file_enc_sha256.to_vec(),
            mime: self.mime.clone(),
            file_length: self.file_length,
        }
    }

    fn transport(&self) -> mt::WaMediaTransport {
        mt::WaMediaTransport {
            integral: Some(mt::Integral {
                file_sha256: Some(self.file_sha256.to_vec()),
                media_key: Some(self.media_key.to_vec()),
                file_enc_sha256: Some(self.file_enc_sha256.to_vec()),
                direct_path: Some(self.direct_path.clone()),
                media_key_timestamp: Some(self.key_timestamp),
            }),
            ancillary: Some(mt::Ancillary {
                file_length: Some(self.file_length),
                mimetype: Some(self.mime.clone()),
                thumbnail: self.thumbnail.as_ref().map(|(jpeg, w, h)| mt::Thumbnail {
                    jpeg_thumbnail: Some(jpeg.clone()),
                    thumbnail_width: Some(*w),
                    thumbnail_height: Some(*h),
                }),
                object_id: self.object_id.clone(),
            }),
        }
    }

    /// The consumer content for this file, and the `mediatype` attribute
    /// (whatsmeow `getAttrsFromFBConsumerMessage`).
    fn content(&self) -> (consumer::ContentKind, &'static str) {
        use consumer::ContentKind;
        let wrapped = |audio_format: Option<i32>| {
            Some(mt::Wrapped {
                transport: Some(self.transport()),
                audio_format,
            })
        };
        let some = |n: u32| (n > 0).then_some(n);
        let caption =
            self.caption
                .as_ref()
                .filter(|c| !c.is_empty())
                .map(|c| common::MessageText {
                    text: Some(c.clone()),
                    ..Default::default()
                });
        fn wrap<M: prost::Message>(m: &M) -> common::SubProtocol {
            common::SubProtocol::wrap(m, mt::TRANSPORT_VERSION)
        }
        match self.kind {
            MediaKind::Image | MediaKind::Sticker => (
                ContentKind::ImageMessage(consumer::ImageMessage {
                    image: Some(wrap(&mt::ImageTransport {
                        integral: wrapped(None),
                        ancillary: Some(mt::ImageAncillary {
                            height: some(self.height),
                            width: some(self.width),
                        }),
                    })),
                    caption,
                }),
                "image",
            ),
            MediaKind::Video => (
                ContentKind::VideoMessage(consumer::VideoMessage {
                    video: Some(wrap(&mt::VideoTransport {
                        integral: wrapped(None),
                        ancillary: Some(mt::VideoAncillary {
                            seconds: some(self.seconds),
                            gif_playback: None,
                            height: some(self.height),
                            width: some(self.width),
                        }),
                    })),
                    caption,
                }),
                "video",
            ),
            MediaKind::Audio => (
                ContentKind::AudioMessage(consumer::AudioMessage {
                    audio: Some(wrap(&mt::AudioTransport {
                        // 1: Opus, what this app records.
                        integral: wrapped(self.mime.contains("opus").then_some(1)),
                        ancillary: Some(mt::AudioAncillary {
                            seconds: some(self.seconds),
                        }),
                    })),
                    ptt: Some(true),
                }),
                "ptt",
            ),
            MediaKind::Document => (
                ContentKind::DocumentMessage(consumer::DocumentMessage {
                    document: Some(wrap(&mt::OtherTransport {
                        integral: wrapped(None),
                        ancillary: None,
                    })),
                    file_name: self.file_name.clone(),
                }),
                "document",
            ),
        }
    }
}

fn message_key(target: &MessageRef, chat: &str, from_me: bool) -> common::MessageKey {
    common::MessageKey {
        remote_jid: Some(chat.to_owned()),
        from_me: Some(from_me),
        id: Some(target.id.clone()),
        participant: (!target.sender.is_empty()).then(|| target.sender.clone()),
    }
}

/// What to send.
pub enum Draft<'a> {
    Text {
        text: &'a str,
        reply_to: Option<&'a MessageRef>,
    },
    Reaction {
        target: &'a MessageRef,
        target_from_me: bool,
        emoji: &'a str,
    },
    Edit {
        target: &'a MessageRef,
        text: &'a str,
    },
    Revoke {
        target: &'a MessageRef,
    },
    /// A photo, video, voice message or file, already uploaded.
    Media {
        media: &'a OutgoingMedia,
        reply_to: Option<&'a MessageRef>,
    },
}

/// Build the application layers for `draft` in `chat` (a chat JID as text).
/// `franking_key` is 32 random bytes; `now_ms` the sender's clock.
pub fn encode(draft: &Draft<'_>, chat: &str, franking_key: [u8; 32], now_ms: i64) -> Outgoing {
    use consumer::{ApplicationContent, ApplicationData, ContentKind, PayloadKind};
    let mut quoted = None;
    let mut media_type = None;
    let (payload, stanza_type, edit, hide) = match draft {
        Draft::Media { media, reply_to } => {
            quoted = reply_to.map(|r| app::QuotedMessage {
                stanza_id: Some(r.id.clone()),
                participant: Some(r.sender.clone()),
                ..Default::default()
            });
            let (content, mt) = media.content();
            media_type = Some(mt);
            (
                PayloadKind::Content(consumer::Content {
                    content: Some(content),
                }),
                "media",
                None,
                false,
            )
        }
        Draft::Text { text, reply_to } => {
            quoted = reply_to.map(|r| app::QuotedMessage {
                stanza_id: Some(r.id.clone()),
                participant: Some(r.sender.clone()),
                ..Default::default()
            });
            let t = common::MessageText {
                text: Some((*text).to_owned()),
                ..Default::default()
            };
            (
                PayloadKind::Content(consumer::Content {
                    content: Some(ContentKind::MessageText(t)),
                }),
                "text",
                None,
                false,
            )
        }
        Draft::Reaction {
            target,
            target_from_me,
            emoji,
        } => (
            PayloadKind::Content(consumer::Content {
                content: Some(ContentKind::ReactionMessage(consumer::ReactionMessage {
                    key: Some(message_key(target, chat, *target_from_me)),
                    text: Some((*emoji).to_owned()),
                    sender_timestamp_ms: Some(now_ms),
                })),
            }),
            "reaction",
            None,
            true,
        ),
        Draft::Edit { target, text } => (
            PayloadKind::Content(consumer::Content {
                content: Some(ContentKind::EditMessage(consumer::EditMessage {
                    key: Some(message_key(target, chat, true)),
                    message: Some(common::MessageText {
                        text: Some((*text).to_owned()),
                        ..Default::default()
                    }),
                    timestamp_ms: Some(now_ms),
                })),
            }),
            "text",
            Some("1"),
            true,
        ),
        Draft::Revoke { target } => (
            PayloadKind::ApplicationData(ApplicationData {
                content: Some(ApplicationContent::Revoke(consumer::RevokeMessage {
                    key: Some(message_key(target, chat, true)),
                })),
            }),
            "text",
            // Sender revoke; "8" is an admin removing someone else's message.
            Some("7"),
            true,
        ),
    };
    let consumer_app = consumer::ConsumerApplication {
        payload: Some(consumer::Payload {
            payload: Some(payload),
        }),
    };
    let application = app::MessageApplication {
        payload: Some(app::Payload {
            content: Some(app::Content::SubProtocol(app::SubProtocolPayload {
                future_proof: Some(0),
                sub_protocol: Some(app::SubProtocolKind::ConsumerMessage(
                    common::SubProtocol::wrap(&consumer_app, CONSUMER_VERSION),
                )),
            })),
        }),
        metadata: Some(app::Metadata {
            franking_key: Some(franking_key.to_vec()),
            franking_version: Some(0),
            quoted_message: quoted,
        }),
    };
    let app_bytes = application.encode_to_vec();
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(&franking_key)
        .expect("HMAC accepts any key length");
    mac.update(&app_bytes);
    Outgoing {
        payload: transport::Payload {
            application_payload: Some(common::SubProtocol {
                payload: Some(app_bytes),
                version: Some(FB_APPLICATION_VERSION),
            }),
            future_proof: Some(0),
        },
        franking_tag: mac.finalize().into_bytes().to_vec(),
        stanza_type,
        edit,
        hide_on_failure: hide,
        media_type,
    }
}

/// 1 to 15 bytes, each holding the count, so ciphertext lengths vary.
pub fn random_padding() -> Vec<u8> {
    let mut b = [0u8; 1];
    rand::fill(&mut b);
    let n = match b[0] & 0x0f {
        0 => 0x0f,
        n => n,
    };
    vec![n; usize::from(n)]
}

/// The plaintext for one recipient device: the shared payload plus padding,
/// the destination chat for our own other devices, and a sender key for groups.
pub fn transport_for_device(
    payload: &transport::Payload,
    sent_to: Option<&str>,
    sender_key: Option<(&str, &[u8])>,
) -> Vec<u8> {
    transport::MessageTransport {
        payload: Some(payload.clone()),
        protocol: Some(transport::Protocol {
            integral: Some(transport::Integral {
                padding: Some(random_padding()),
                dsm: sent_to.map(|to| transport::DeviceSentMessage {
                    destination_jid: Some(to.to_owned()),
                    phash: Some(String::new()),
                }),
            }),
            ancillary: Some(transport::Ancillary {
                skdm: sender_key.map(|(group, skdm)| transport::SenderKeyDistribution {
                    group_id: Some(group.to_owned()),
                    axolotl_sender_key_distribution_message: Some(skdm.to_vec()),
                }),
                device_list_metadata: None,
            }),
        }),
    }
    .encode_to_vec()
}

/// What each member device of a group gets in its pairwise message: no
/// content, only our sender key for `group` (whatsmeow `sendGroupV3`). The
/// content itself goes once to everyone, encrypted with that key.
pub fn sender_key_transport(group: &str, skdm: &[u8]) -> Vec<u8> {
    transport::MessageTransport {
        payload: None,
        protocol: Some(transport::Protocol {
            integral: Some(transport::Integral {
                padding: Some(random_padding()),
                dsm: None,
            }),
            ancillary: Some(transport::Ancillary {
                skdm: Some(transport::SenderKeyDistribution {
                    group_id: Some(group.to_owned()),
                    axolotl_sender_key_distribution_message: Some(skdm.to_vec()),
                }),
                device_list_metadata: None,
            }),
        }),
    }
    .encode_to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sender_key_transport_carries_only_the_key() {
        let plain = sender_key_transport("55@g.us", &[1, 2, 3]);
        let inc = decode(&plain).unwrap();
        assert_eq!(inc.content, None);
        assert_eq!(inc.sender_key, Some(("55@g.us".into(), vec![1, 2, 3])));
    }

    fn uploaded(kind: MediaKind, mime: &str) -> OutgoingMedia {
        OutgoingMedia {
            kind,
            direct_path: "/v/t62.7118-24/1_2.enc?ccb=11-4".into(),
            object_id: Some("4242".into()),
            media_key: [1; 32],
            file_sha256: [2; 32],
            file_enc_sha256: [3; 32],
            file_length: 12_345,
            mime: mime.into(),
            file_name: None,
            caption: None,
            width: 0,
            height: 0,
            seconds: 0,
            thumbnail: None,
            key_timestamp: 1_700_000_000,
        }
    }

    fn sent_and_read(media: &OutgoingMedia, reply_to: Option<&MessageRef>) -> (Outgoing, Incoming) {
        round_trip(Draft::Media { media, reply_to })
    }

    #[test]
    fn photos_read_back_with_their_file_and_size() {
        let photo = OutgoingMedia {
            width: 640,
            height: 480,
            caption: Some("look (^_^)".into()),
            thumbnail: Some((vec![0xff, 0xd8], 100, 75)),
            ..uploaded(MediaKind::Image, "image/jpeg")
        };
        let target = MessageRef {
            id: "3EB0Q".into(),
            sender: "100002@msgr".into(),
        };
        let (out, inc) = sent_and_read(&photo, Some(&target));
        assert_eq!(out.stanza_type, "media");
        assert_eq!(out.media_type, Some("image"));
        assert!(!out.hide_on_failure);
        assert_eq!(inc.reply_to, Some(target));
        let Some(Content::Media {
            kind,
            voice,
            caption,
            details,
            ..
        }) = inc.content
        else {
            panic!("expected media, got {:?}", inc.content);
        };
        assert_eq!(
            (kind, voice, caption.as_str()),
            (AttachmentKind::Image, false, "look (^_^)")
        );
        assert_eq!((details.width, details.height), (640, 480));
        assert_eq!(details.file, Some(photo.file_ref()));
    }

    #[test]
    fn voice_video_and_files_read_back() {
        let voice = OutgoingMedia {
            seconds: 7,
            ..uploaded(MediaKind::Audio, "audio/ogg; codecs=opus")
        };
        let (out, inc) = sent_and_read(&voice, None);
        assert_eq!(out.media_type, Some("ptt"));
        let Some(Content::Media {
            kind,
            voice: ptt,
            details,
            ..
        }) = inc.content
        else {
            panic!("expected media");
        };
        assert_eq!(
            (kind, ptt, details.seconds),
            (AttachmentKind::Audio, true, 7)
        );
        assert_eq!(details.file.unwrap().kind, MediaKind::Audio);

        let video = OutgoingMedia {
            seconds: 12,
            ..uploaded(MediaKind::Video, "video/mp4")
        };
        let (out, inc) = sent_and_read(&video, None);
        assert_eq!(out.media_type, Some("video"));
        let Some(Content::Media { kind, details, .. }) = inc.content else {
            panic!("expected media");
        };
        assert_eq!((kind, details.seconds), (AttachmentKind::Video, 12));

        let doc = OutgoingMedia {
            file_name: Some("report.pdf".into()),
            ..uploaded(MediaKind::Document, "application/pdf")
        };
        let (out, inc) = sent_and_read(&doc, None);
        assert_eq!(out.media_type, Some("document"));
        let Some(Content::Media {
            kind,
            file_name,
            details,
            ..
        }) = inc.content
        else {
            panic!("expected media");
        };
        assert_eq!(kind, AttachmentKind::File);
        assert_eq!(file_name.as_deref(), Some("report.pdf"));
        let file = details.file.unwrap();
        assert_eq!(
            (file.kind, file.mime.as_str()),
            (MediaKind::Document, "application/pdf")
        );
        assert!(
            !format!("{doc:?}").contains("[1, 1"),
            "media keys stay out of logs"
        );
    }

    #[test]
    fn unreadable_transports_leave_the_file_unknown() {
        let garbage = common::SubProtocol {
            payload: Some(vec![0xff, 0xff, 0xff]),
            version: Some(1),
        };
        assert_eq!(
            media_details(AttachmentKind::Image, Some(&garbage)),
            MediaDetails::default()
        );
        assert_eq!(
            media_details(AttachmentKind::Video, None),
            MediaDetails::default()
        );
    }

    /// The two halves of a group send, as a member device sees them: our key
    /// in its pairwise message, then the message encrypted once with that key.
    #[test]
    fn group_send_reads_back_with_the_distributed_key() {
        use crate::e2ee::signal::{
            self, IdentityKeyPair, InMemoryStore, ProtocolAddress, SenderKeyName,
        };
        let new_store = || InMemoryStore::new(IdentityKeyPair::generate(), 1);
        let (mut sender, mut member) = (new_store(), new_store());
        let name = SenderKeyName::new("55@g.us", ProtocolAddress::new("100001", 7));
        let reply_to = MessageRef {
            id: "3EB0OLD".into(),
            sender: "100002@msgr".into(),
        };

        for (i, text) in ["first (^_^)", "second \\o/"].into_iter().enumerate() {
            let out = encode(
                &Draft::Text {
                    text,
                    reply_to: (i == 1).then_some(&reply_to),
                },
                "55@g.us",
                [3; 32],
                0,
            );
            let skdm = signal::group::create_distribution_message(&mut sender, &name).unwrap();
            let skmsg = signal::group::encrypt(
                &mut sender,
                &name,
                &transport_for_device(&out.payload, None, None),
            )
            .unwrap();

            // Pairwise part: only the key, no content to show.
            let pairwise = decode(&sender_key_transport("55@g.us", &skdm)).unwrap();
            assert_eq!(pairwise.content, None);
            let (group, key) = pairwise.sender_key.unwrap();
            assert_eq!(group, "55@g.us");
            signal::group::process_distribution_message(&mut member, &name, &key).unwrap();

            // Group part: everyone decrypts the same bytes.
            let plain = signal::group::decrypt(&mut member, &name, &skmsg).unwrap();
            let inc = decode(&plain).unwrap();
            assert_eq!(inc.content, Some(Content::Text(text.into())));
            assert_eq!(inc.reply_to.is_some(), i == 1);
        }
    }

    fn round_trip(draft: Draft<'_>) -> (Outgoing, Incoming) {
        let out = encode(&draft, "100002@msgr", [7; 32], 1_700_000_000_000);
        let plain = transport_for_device(&out.payload, None, None);
        let incoming = decode(&plain).unwrap();
        (out, incoming)
    }

    #[test]
    fn text_with_reply_round_trips() {
        let target = MessageRef {
            id: "3EB0ABC".into(),
            sender: "100002@msgr".into(),
        };
        let (out, inc) = round_trip(Draft::Text {
            text: "hello (^_^)",
            reply_to: Some(&target),
        });
        assert_eq!(out.stanza_type, "text");
        assert!(!out.hide_on_failure);
        assert_eq!(inc.content, Some(Content::Text("hello (^_^)".into())));
        assert_eq!(inc.reply_to, Some(target));
        assert_eq!(inc.sender_key, None);
    }

    #[test]
    fn franking_tag_is_hmac_of_the_application_bytes() {
        let out = encode(
            &Draft::Text {
                text: "x",
                reply_to: None,
            },
            "1@msgr",
            [9; 32],
            0,
        );
        let app = out.payload.application_payload.as_ref().unwrap();
        let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(&[9; 32]).unwrap();
        mac.update(app.payload.as_deref().unwrap());
        assert_eq!(out.franking_tag, mac.finalize().into_bytes().to_vec());
        assert_eq!(app.version, Some(2));
        // The key travels inside the message so the recipient can verify the tag.
        let decoded: app::MessageApplication = app.decode().unwrap();
        assert_eq!(decoded.metadata.unwrap().franking_key.unwrap(), [9; 32]);
    }

    #[test]
    fn reactions_edits_and_revokes() {
        let target = MessageRef {
            id: "M1".into(),
            sender: String::new(),
        };
        let (out, inc) = round_trip(Draft::Reaction {
            target: &target,
            target_from_me: false,
            emoji: "<3",
        });
        assert_eq!((out.stanza_type, out.hide_on_failure), ("reaction", true));
        // With no participant, the chat JID names the target's sender.
        let mut expected = target.clone();
        expected.sender = "100002@msgr".into();
        assert_eq!(
            inc.content,
            Some(Content::Reaction {
                target: expected.clone(),
                emoji: "<3".into()
            })
        );

        let (out, inc) = round_trip(Draft::Edit {
            target: &target,
            text: "fixed",
        });
        assert_eq!(out.edit, Some("1"));
        assert_eq!(
            inc.content,
            Some(Content::Edit {
                target: expected.clone(),
                text: "fixed".into()
            })
        );

        let (out, inc) = round_trip(Draft::Revoke { target: &target });
        assert_eq!((out.edit, out.hide_on_failure), (Some("7"), true));
        assert_eq!(inc.content, Some(Content::Revoke { target: expected }));
    }

    #[test]
    fn sender_keys_and_own_device_copies() {
        let out = encode(
            &Draft::Text {
                text: "hi",
                reply_to: None,
            },
            "55@g.us",
            [1; 32],
            0,
        );
        let plain = transport_for_device(&out.payload, Some("55@g.us"), Some(("55@g.us", b"skdm")));
        let inc = decode(&plain).unwrap();
        assert_eq!(inc.sender_key, Some(("55@g.us".into(), b"skdm".to_vec())));
        assert_eq!(inc.sent_to.as_deref(), Some("55@g.us"));
    }

    #[test]
    fn padding_is_one_to_fifteen_bytes_of_its_length() {
        for _ in 0..200 {
            let p = random_padding();
            assert!((1..=15).contains(&p.len()));
            assert!(p.iter().all(|&b| usize::from(b) == p.len()));
        }
    }

    #[test]
    fn media_and_unknown_messages() {
        let image = consumer::ConsumerApplication {
            payload: Some(consumer::Payload {
                payload: Some(consumer::PayloadKind::Content(consumer::Content {
                    content: Some(consumer::ContentKind::AudioMessage(
                        consumer::AudioMessage {
                            audio: Some(common::SubProtocol {
                                payload: Some(vec![1, 2, 3]),
                                version: Some(1),
                            }),
                            ptt: Some(true),
                        },
                    )),
                })),
            }),
        };
        let application = app::MessageApplication {
            payload: Some(app::Payload {
                content: Some(app::Content::SubProtocol(app::SubProtocolPayload {
                    future_proof: None,
                    sub_protocol: Some(app::SubProtocolKind::ConsumerMessage(
                        common::SubProtocol::wrap(&image, 1),
                    )),
                })),
            }),
            metadata: None,
        };
        let payload = transport::Payload {
            application_payload: Some(common::SubProtocol::wrap(&application, 2)),
            future_proof: None,
        };
        let inc = decode(&transport_for_device(&payload, None, None)).unwrap();
        assert_eq!(
            inc.content,
            Some(Content::Media {
                kind: AttachmentKind::Audio,
                voice: true,
                caption: String::new(),
                file_name: None,
                details: MediaDetails::default(),
            })
        );
        // Instagram's application version is refused, garbage is an error.
        let ig = transport::Payload {
            application_payload: Some(common::SubProtocol::wrap(&application, 3)),
            future_proof: None,
        };
        assert!(matches!(
            decode(&transport_for_device(&ig, None, None)),
            Err(ConvertError::Version(3))
        ));
        assert!(decode(&[0xff, 0xff, 0xff]).is_err());
        // A transport with no payload (a bare sender key) has no content.
        assert_eq!(decode(&[]).unwrap(), Incoming::default());
    }
}
