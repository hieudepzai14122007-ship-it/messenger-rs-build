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

use super::pb::{application as app, common, consumer, transport};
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
}

/// Build the application layers for `draft` in `chat` (a chat JID as text).
/// `franking_key` is 32 random bytes; `now_ms` the sender's clock.
pub fn encode(draft: &Draft<'_>, chat: &str, franking_key: [u8; 32], now_ms: i64) -> Outgoing {
    use consumer::{ApplicationContent, ApplicationData, ContentKind, PayloadKind};
    let mut quoted = None;
    let (payload, stanza_type, edit, hide) = match draft {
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
                transport: vec![1, 2, 3],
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
