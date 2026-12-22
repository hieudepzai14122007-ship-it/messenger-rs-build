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

use super::pb::{application as app, armadillo, common, consumer, transport};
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
    /// A photo, video, voice message, file or sticker. `transport` is the
    /// serialized media transport (where to download it and its keys).
    Media {
        kind: AttachmentKind,
        voice: bool,
        caption: String,
        file_name: Option<String>,
        transport: Vec<u8>,
    },
    /// A link with its preview.
    Link {
        text: String,
        url: String,
        title: String,
        description: String,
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
    /// JIDs @mentioned in the text (written there as `@<jid>`).
    pub mentioned: Vec<String>,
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
        transport: sub.and_then(|s| s.payload.clone()).unwrap_or_default(),
    }
}

/// The JIDs a text message @mentions (`MessageText.mentionedJID`).
fn mentioned_of(c: &consumer::ConsumerApplication) -> Vec<String> {
    use consumer::{ContentKind, PayloadKind};
    let Some(PayloadKind::Content(content)) = c.payload.as_ref().and_then(|p| p.payload.as_ref())
    else {
        return Vec::new();
    };
    match &content.content {
        Some(ContentKind::MessageText(t)) => t.mentioned_jid.clone(),
        Some(ContentKind::ExtendedTextMessage(t)) => t
            .text
            .as_ref()
            .map(|t| t.mentioned_jid.clone())
            .unwrap_or_default(),
        // An edit's new text has its own mentions.
        Some(ContentKind::EditMessage(e)) => e
            .message
            .as_ref()
            .map(|t| t.mentioned_jid.clone())
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// The web address a received link opens: `https://` is added when it has no
/// scheme ("example.com/x"), and any scheme but http and https is refused (the
/// sender picks the link, and opening `file:` and the like can run things).
fn web_url(link: &str) -> Option<String> {
    let link = link.trim();
    let start = link.split(['/', '?', '#']).next().unwrap_or_default();
    match start.split_once(':') {
        Some((scheme, _))
            if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") =>
        {
            Some(link.to_owned())
        }
        // "example.com:8080" is a port, not a scheme.
        Some((_, port)) if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) => None,
        _ if link.is_empty() => None,
        _ => Some(format!("https://{link}")),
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
            let link = t.canonical_url.or(t.matched_text).unwrap_or_default();
            match web_url(&link) {
                Some(url) => Content::Link {
                    text,
                    url,
                    title: t.title.unwrap_or_default(),
                    description: t.description.unwrap_or_default(),
                },
                None if text.is_empty() => Content::Text(link),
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
    let inner = application_content(application)?;
    out.reply_to = inner.reply_to;
    out.mentioned = inner.mentioned;
    out.content = inner.content;
    Ok(out)
}

/// Unwrap a serialized `MessageApplication`: how archived encrypted messages
/// (the encrypted backup) carry them.
pub fn decode_application(bytes: &[u8]) -> Result<Incoming, ConvertError> {
    application_content(app::MessageApplication::decode(bytes)?)
}

fn application_content(application: app::MessageApplication) -> Result<Incoming, ConvertError> {
    let mut out = Incoming::default();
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
            let consumer = sub.decode::<consumer::ConsumerApplication>()?;
            out.mentioned = mentioned_of(&consumer);
            consumer_content(consumer)
        }
        // Device housekeeping; nothing to show.
        Some(app::SubProtocolKind::MultiDevice(_)) => None,
        // Also carries what our phone syncs (chats read or archived, backup
        // secrets), which is no message.
        Some(app::SubProtocolKind::Armadillo(sub)) => sub
            .decode::<armadillo::Armadillo>()?
            .payload
            .and_then(|p| p.content)
            .map(|_| Content::Unsupported("Messenger-only message")),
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
    /// `mediatype` attribute of each `<enc>`, for media.
    pub media_type: Option<&'static str>,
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
        /// JIDs @mentioned in `text` (written there as `@<jid>`).
        mentioned: &'a [String],
    },
    Reaction {
        target: &'a MessageRef,
        target_from_me: bool,
        emoji: &'a str,
    },
    Edit {
        target: &'a MessageRef,
        text: &'a str,
        /// JIDs @mentioned in `text` (written there as `@<jid>`).
        mentioned: &'a [String],
    },
    Revoke {
        target: &'a MessageRef,
    },
    /// A file already uploaded: `transport` is its serialized transport
    /// (`ImageTransport`, `StickerTransport`, `VideoTransport`,
    /// `AudioTransport` or `DocumentTransport`, by `kind`).
    Media {
        kind: OutgoingMedia,
        transport: &'a [u8],
        caption: &'a str,
        /// Shown for documents.
        file_name: &'a str,
        reply_to: Option<&'a MessageRef>,
    },
}

/// What kind of file a [`Draft::Media`] sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutgoingMedia {
    Image,
    Sticker,
    Video,
    /// A voice message (the only audio Messenger takes).
    Voice,
    Document,
}

/// Version of every media transport in a consumer message (whatsmeow
/// `ImageTransportVersion`, `VideoTransportVersion`…: all 1).
const MEDIA_TRANSPORT_VERSION: i32 = 1;

/// Build the application layers for `draft` in `chat` (a chat JID as text).
/// `franking_key` is 32 random bytes; `now_ms` the sender's clock.
pub fn encode(draft: &Draft<'_>, chat: &str, franking_key: [u8; 32], now_ms: i64) -> Outgoing {
    use consumer::{ApplicationContent, ApplicationData, ContentKind, PayloadKind};
    let mut quoted = None;
    let mut media_type = None;
    let (payload, stanza_type, edit, hide) = match draft {
        Draft::Text {
            text,
            reply_to,
            mentioned,
        } => {
            quoted = reply_to.map(|r| app::QuotedMessage {
                stanza_id: Some(r.id.clone()),
                participant: Some(r.sender.clone()),
                ..Default::default()
            });
            let t = common::MessageText {
                text: Some((*text).to_owned()),
                mentioned_jid: mentioned.to_vec(),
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
        Draft::Edit {
            target,
            text,
            mentioned,
        } => (
            PayloadKind::Content(consumer::Content {
                content: Some(ContentKind::EditMessage(consumer::EditMessage {
                    key: Some(message_key(target, chat, true)),
                    message: Some(common::MessageText {
                        text: Some((*text).to_owned()),
                        mentioned_jid: mentioned.to_vec(),
                    }),
                    timestamp_ms: Some(now_ms),
                })),
            }),
            "text",
            Some("1"),
            true,
        ),
        Draft::Media {
            kind,
            transport,
            caption,
            file_name,
            reply_to,
        } => {
            quoted = reply_to.map(|r| app::QuotedMessage {
                stanza_id: Some(r.id.clone()),
                participant: Some(r.sender.clone()),
                ..Default::default()
            });
            let sub = Some(common::SubProtocol {
                payload: Some(transport.to_vec()),
                version: Some(MEDIA_TRANSPORT_VERSION),
            });
            let caption = (!caption.is_empty()).then(|| common::MessageText {
                text: Some((*caption).to_owned()),
                ..Default::default()
            });
            // whatsmeow `getAttrsFromFBConsumerMessage`.
            let (content, mt) = match kind {
                OutgoingMedia::Image => (
                    ContentKind::ImageMessage(consumer::ImageMessage {
                        image: sub,
                        caption,
                    }),
                    "image",
                ),
                OutgoingMedia::Sticker => (
                    ContentKind::StickerMessage(consumer::StickerMessage { sticker: sub }),
                    "sticker",
                ),
                OutgoingMedia::Video => (
                    ContentKind::VideoMessage(consumer::VideoMessage {
                        video: sub,
                        caption,
                    }),
                    "video",
                ),
                OutgoingMedia::Voice => (
                    ContentKind::AudioMessage(consumer::AudioMessage {
                        audio: sub,
                        ptt: Some(true),
                    }),
                    "ptt",
                ),
                OutgoingMedia::Document => (
                    ContentKind::DocumentMessage(consumer::DocumentMessage {
                        document: sub,
                        file_name: Some((*file_name).to_owned()),
                    }),
                    "document",
                ),
            };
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

/// The plaintext for one recipient device: the shared payload (none when
/// the device only gets a group's sender key) plus padding, the destination
/// chat for our own other devices, and a sender key for groups (whatsmeow
/// `encryptMessageForDeviceV3`).
pub fn transport_for_device(
    payload: Option<&transport::Payload>,
    sent_to: Option<&str>,
    sender_key: Option<(&str, &[u8])>,
) -> Vec<u8> {
    transport::MessageTransport {
        payload: payload.cloned(),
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
                backup_directive: None,
            }),
        }),
    }
    .encode_to_vec()
}

/// `BackupDirective.ActionType.UPSERT`.
const BACKUP_UPSERT: i32 = 1;

/// The plaintext of a group message, encrypted once with our sender key for
/// every member (whatsmeow `sendGroupV3`): the payload, padding, and a note
/// for the encrypted backup to keep message `id`.
pub fn group_transport(payload: &transport::Payload, id: &str) -> Vec<u8> {
    transport::MessageTransport {
        payload: Some(payload.clone()),
        protocol: Some(transport::Protocol {
            integral: Some(transport::Integral {
                padding: Some(random_padding()),
                dsm: None,
            }),
            ancillary: Some(transport::Ancillary {
                skdm: None,
                device_list_metadata: None,
                backup_directive: Some(transport::BackupDirective {
                    message_id: Some(id.to_owned()),
                    action_type: Some(BACKUP_UPSERT),
                }),
            }),
        }),
    }
    .encode_to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(draft: Draft<'_>) -> (Outgoing, Incoming) {
        let out = encode(&draft, "100002@msgr", [7; 32], 1_700_000_000_000);
        let plain = transport_for_device(Some(&out.payload), None, None);
        let incoming = decode(&plain).unwrap();
        (out, incoming)
    }

    #[test]
    fn photo_with_caption_round_trips_as_media() {
        let target = MessageRef {
            id: "3EB0ABC".into(),
            sender: "100002@msgr".into(),
        };
        let transport = vec![1, 2, 3];
        let (out, inc) = round_trip(Draft::Media {
            kind: OutgoingMedia::Image,
            transport: &transport,
            caption: "look (^_^)",
            file_name: "",
            reply_to: Some(&target),
        });
        assert_eq!(out.stanza_type, "media");
        assert_eq!(out.media_type, Some("image"));
        assert!(!out.hide_on_failure);
        assert_eq!(
            inc.reply_to.as_ref().map(|r| r.id.as_str()),
            Some("3EB0ABC")
        );
        let Some(Content::Media {
            kind,
            voice,
            caption,
            transport: got,
            ..
        }) = inc.content
        else {
            panic!("not media: {:?}", inc.content)
        };
        assert_eq!(kind, AttachmentKind::Image);
        assert!(!voice);
        assert_eq!(caption, "look (^_^)");
        assert_eq!(got, transport);
    }

    #[test]
    fn video_voice_and_documents_round_trip_with_their_media_type() {
        let transport = vec![9, 8, 7];
        let cases = [
            (OutgoingMedia::Video, "video", AttachmentKind::Video, false),
            (
                OutgoingMedia::Sticker,
                "sticker",
                AttachmentKind::Sticker,
                false,
            ),
            (OutgoingMedia::Voice, "ptt", AttachmentKind::Audio, true),
            (
                OutgoingMedia::Document,
                "document",
                AttachmentKind::File,
                false,
            ),
        ];
        for (kind, media_type, want, want_voice) in cases {
            let (out, inc) = round_trip(Draft::Media {
                kind,
                transport: &transport,
                caption: "",
                file_name: "report.pdf",
                reply_to: None,
            });
            assert_eq!(
                (out.stanza_type, out.media_type),
                ("media", Some(media_type))
            );
            let Some(Content::Media {
                kind: got,
                voice,
                transport: bytes,
                file_name,
                ..
            }) = inc.content
            else {
                panic!("not media: {:?}", inc.content)
            };
            assert_eq!((got, voice), (want, want_voice));
            assert_eq!(bytes, transport);
            if want == AttachmentKind::File {
                assert_eq!(file_name.as_deref(), Some("report.pdf"));
            }
        }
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
            mentioned: &[],
        });
        assert_eq!(out.stanza_type, "text");
        assert!(!out.hide_on_failure);
        assert_eq!(inc.content, Some(Content::Text("hello (^_^)".into())));
        assert_eq!(inc.reply_to, Some(target));
        assert_eq!(inc.sender_key, None);

        // Mentions arrive with a live message, not only with restored history.
        let jids = ["7@msgr".to_string()];
        let (_, inc) = round_trip(Draft::Text {
            text: "hi @7@msgr",
            reply_to: None,
            mentioned: &jids,
        });
        assert_eq!(inc.mentioned, jids);
    }

    #[test]
    fn franking_tag_is_hmac_of_the_application_bytes() {
        let out = encode(
            &Draft::Text {
                text: "x",
                reply_to: None,
                mentioned: &[],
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

        let jids = ["7@msgr".to_string()];
        let (out, inc) = round_trip(Draft::Edit {
            target: &target,
            text: "fixed",
            mentioned: &jids,
        });
        assert_eq!(out.edit, Some("1"));
        assert_eq!(inc.mentioned, jids, "an edit carries its mentions");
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
                mentioned: &[],
            },
            "55@g.us",
            [1; 32],
            0,
        );
        let plain = transport_for_device(
            Some(&out.payload),
            Some("55@g.us"),
            Some(("55@g.us", b"skdm")),
        );
        let inc = decode(&plain).unwrap();
        assert_eq!(inc.sender_key, Some(("55@g.us".into(), b"skdm".to_vec())));
        assert_eq!(inc.sent_to.as_deref(), Some("55@g.us"));

        // A device that only gets our sender key: no content, just the key.
        let key_only = decode(&transport_for_device(
            None,
            None,
            Some(("55@g.us", b"skdm")),
        ))
        .unwrap();
        assert_eq!(
            key_only.sender_key,
            Some(("55@g.us".into(), b"skdm".to_vec()))
        );
        assert_eq!(key_only.content, None);
    }

    #[test]
    fn group_messages_carry_the_payload_and_a_backup_note() {
        let out = encode(
            &Draft::Text {
                text: "hello group",
                reply_to: None,
                mentioned: &[],
            },
            "55@g.us",
            [1; 32],
            0,
        );
        let plain = group_transport(&out.payload, "MSGID");
        let t = transport::MessageTransport::decode(plain.as_slice()).unwrap();
        let ancillary = t.protocol.as_ref().unwrap().ancillary.as_ref().unwrap();
        let backup = ancillary.backup_directive.as_ref().unwrap();
        assert_eq!(backup.message_id.as_deref(), Some("MSGID"));
        assert_eq!(backup.action_type, Some(1));
        assert!(ancillary.skdm.is_none());
        let inc = decode(&plain).unwrap();
        assert_eq!(inc.content, Some(Content::Text("hello group".into())));
        assert_eq!(inc.sent_to, None);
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
    fn received_links_are_web_links() {
        for (link, url) in [
            ("https://example.org/a:b", Some("https://example.org/a:b")),
            ("HTTP://example.org", Some("HTTP://example.org")),
            ("example.com/x", Some("https://example.com/x")),
            ("example.com:8080/x", Some("https://example.com:8080/x")),
            ("file:///etc/passwd", None),
            ("javascript:alert(1)", None),
            ("ms-settings:", None),
            ("", None),
        ] {
            assert_eq!(web_url(link).as_deref(), url, "{link}");
        }
        let message = |link: &str| consumer::ConsumerApplication {
            payload: Some(consumer::Payload {
                payload: Some(consumer::PayloadKind::Content(consumer::Content {
                    content: Some(consumer::ContentKind::ExtendedTextMessage(
                        consumer::ExtendedTextMessage {
                            text: Some(common::MessageText {
                                text: Some("look".into()),
                                ..Default::default()
                            }),
                            matched_text: Some(link.into()),
                            ..Default::default()
                        },
                    )),
                })),
            }),
        };
        assert_eq!(
            consumer_content(message("smb://host/share")),
            Some(Content::Text("look".into()))
        );
        assert!(matches!(
            consumer_content(message("example.com")),
            Some(Content::Link { url, .. }) if url == "https://example.com"
        ));
    }

    /// Only Armadillo content is a message; what our phone syncs is not.
    #[test]
    fn synced_chat_actions_are_not_shown() {
        // Armadillo.payload (1) { content (1) } or { applicationData (2) }.
        for (bytes, shown) in [
            (vec![0x0a, 2, 0x0a, 0], true),
            (vec![0x0a, 2, 0x12, 0], false),
        ] {
            let application = app::MessageApplication {
                payload: Some(app::Payload {
                    content: Some(app::Content::SubProtocol(app::SubProtocolPayload {
                        future_proof: None,
                        sub_protocol: Some(app::SubProtocolKind::Armadillo(common::SubProtocol {
                            payload: Some(bytes),
                            version: Some(1),
                        })),
                    })),
                }),
                metadata: None,
            };
            let got = application_content(application).unwrap();
            assert_eq!(got.content.is_some(), shown);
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
        let inc = decode(&transport_for_device(Some(&payload), None, None)).unwrap();
        assert_eq!(
            inc.content,
            Some(Content::Media {
                kind: AttachmentKind::Audio,
                voice: true,
                caption: String::new(),
                file_name: None,
                transport: vec![1, 2, 3],
            })
        );
        // Instagram's application version is refused, garbage is an error.
        let ig = transport::Payload {
            application_payload: Some(common::SubProtocol::wrap(&application, 3)),
            future_proof: None,
        };
        assert!(matches!(
            decode(&transport_for_device(Some(&ig), None, None)),
            Err(ConvertError::Version(3))
        ));
        assert!(decode(&[0xff, 0xff, 0xff]).is_err());
        // A transport with no payload (a bare sender key) has no content.
        assert_eq!(decode(&[]).unwrap(), Incoming::default());
    }
}
