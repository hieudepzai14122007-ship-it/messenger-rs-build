//! Asking the backup for a page of a chat's messages and decrypting it.
//!
//! Ported from mautrix-meta's `securehistory/history.go`, `archive.go` and
//! `echo.go`, and the parts of `connector/backfill_e2ee.go` that read the
//! decrypted messages.

use std::collections::{BTreeMap, HashMap};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use prost::Message;
use serde::Deserialize;
use serde_json::json;

use super::crypto::{decrypt_data, hkdf_sha256};
use super::device::{Device, EpochDerivationSet};
use super::minos::{self, KeyEntry, Stanza};
use super::{HistoryError, MESSAGE_RANGE, b64, request};
use crate::e2ee::convert::{self, Content, Incoming, MessageRef};
use crate::e2ee::pb::common::SubProtocol;
use crate::e2ee::pb::media as pb_media;
use crate::model::AttachmentKind;
use crate::proto::http::HttpClient;

/// `WAArmadilloBackupMessage.BackupMessage`.
#[derive(Clone, PartialEq, prost::Message)]
struct BackupMessage {
    #[prost(message, optional, tag = "1")]
    metadata: Option<BackupMetadata>,
    /// A serialized `MessageApplication`.
    #[prost(bytes = "vec", optional, tag = "2")]
    transport_message: Option<Vec<u8>>,
    #[prost(message, optional, tag = "5")]
    transport_event: Option<SubProtocol>,
    #[prost(message, optional, tag = "6")]
    locally_transformed: Option<SubProtocol>,
    #[prost(message, optional, tag = "7")]
    admin_message: Option<SubProtocol>,
}

/// `WAArmadilloBackupCommon.Metadata`.
#[derive(Clone, PartialEq, prost::Message)]
struct BackupMetadata {
    #[prost(string, optional, tag = "1")]
    sender_id: Option<String>,
    #[prost(string, optional, tag = "2")]
    message_id: Option<String>,
    #[prost(int64, optional, tag = "3")]
    timestamp_ms: Option<i64>,
}

// ---- What the server sends ----

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RangeInfo {
    #[serde(default)]
    pub has_more_before: Option<bool>,
    #[serde(default)]
    pub has_more_after: Option<bool>,
    #[serde(
        default,
        rename = "next_message_timestamp_ms_before",
        deserialize_with = "super::int_string"
    )]
    pub before: i64,
    #[serde(
        default,
        rename = "next_message_timestamp_ms_after",
        deserialize_with = "super::int_string"
    )]
    pub after: i64,
}

/// MX `MessageRange`: one page of a chat's archived messages.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct MessageRange {
    #[serde(default, deserialize_with = "super::string")]
    pub backup_id: String,
    #[serde(default, rename = "encrypted_messages")]
    messages: Option<Vec<Option<ArchiveMessage>>>,
    #[serde(default, rename = "message_range_info")]
    pub range: Option<RangeInfo>,
    #[serde(default, rename = "epoch_derivation_set")]
    pub epochs: Option<EpochDerivationSet>,
    #[serde(default, rename = "minos_decryption_keys")]
    minos_keys: Option<Vec<Option<KeyEntry>>>,
    #[serde(default, rename = "exception_string")]
    exception: Option<String>,
    #[serde(default, rename = "thread_not_found")]
    thread_missing: Option<bool>,
    #[serde(default, rename = "should_delete_mailbox")]
    delete_mailbox: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct ArchiveProtobuf {
    #[serde(default, rename = "encrypted_protobuf_stanza", with = "b64")]
    encrypted: Vec<u8>,
    #[serde(default, deserialize_with = "super::string")]
    encryption_version: String,
    #[serde(default, deserialize_with = "super::string")]
    epoch_id: String,
    #[serde(default, deserialize_with = "super::string")]
    epoch_anon_id: String,
    #[serde(
        default,
        rename = "protobuf_timestamp_ms",
        deserialize_with = "super::int_string"
    )]
    timestamp_ms: i64,
    #[serde(default, rename = "sk_ciphertext", with = "b64")]
    key_ciphertext: Vec<u8>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct Unencrypted {
    #[serde(default, rename = "unencrypted_protobuf", with = "b64")]
    message: Vec<u8>,
    #[serde(
        default,
        rename = "protobuf_timestamp_ms",
        deserialize_with = "super::int_string"
    )]
    timestamp_ms: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct ArchiveProtobufs {
    #[serde(default, rename = "top_level_protobuf")]
    message: Option<ArchiveProtobuf>,
    #[serde(default, rename = "supplemental_protobufs")]
    supplementals: Option<Vec<Option<ArchiveProtobuf>>>,
    #[serde(default, rename = "top_level_protobuf_unencrypted")]
    unencrypted: Option<Unencrypted>,
    #[serde(default, rename = "top_level_protobuf_v2")]
    minos_message: Option<Stanza>,
    #[serde(default, rename = "supplemental_protobufs_v2")]
    minos_supplementals: Option<Vec<Option<Stanza>>>,
    #[serde(default, rename = "message_tags")]
    tags: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct EchoDocument {
    #[serde(default, rename = "echo_document_string", with = "b64")]
    document: Vec<u8>,
    #[serde(default, deserialize_with = "super::string")]
    encryption_version: String,
    #[serde(default, deserialize_with = "super::string")]
    epoch_anon_id: String,
    #[serde(default)]
    epoch_id: Option<String>,
}

/// Where the server has an attachment now: the path kept inside an older
/// message may no longer work.
#[derive(Debug, Clone, Default, Deserialize)]
struct ArchiveAttachment {
    #[serde(
        default,
        rename = "attachment_cdn_url",
        deserialize_with = "super::string"
    )]
    path: String,
    #[serde(
        default,
        rename = "attachment_object_id",
        deserialize_with = "super::string"
    )]
    object_id: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct ArchiveMessage {
    #[serde(default, rename = "otid", deserialize_with = "super::string")]
    id: String,
    #[serde(default, rename = "attachment_data")]
    attachments: Option<Vec<Option<ArchiveAttachment>>>,
    #[serde(default, rename = "echo_document")]
    echo: Option<EchoDocument>,
    #[serde(default, rename = "protobuf_stanzas")]
    protobufs: Option<ArchiveProtobufs>,
}

#[derive(Debug, Default, Deserialize)]
struct RangeResponse {
    #[serde(default, rename = "encrypted_backup")]
    backup: Option<BackupField>,
}

#[derive(Debug, Default, Deserialize)]
struct BackupField {
    #[serde(default)]
    mailbox: Option<MailboxField>,
}

#[derive(Debug, Default, Deserialize)]
struct MailboxField {
    #[serde(default, rename = "messages_from_selected_threads")]
    ranges: Option<Vec<Option<MessageRange>>>,
}

/// MX `FetchMessages`: up to `count` messages of `thread_id` before (or after)
/// `timestamp_ms`. `app_id` is the page's app id.
pub async fn fetch_messages(
    http: &HttpClient,
    app_id: &str,
    device: &Device,
    thread_id: &str,
    before: bool,
    timestamp_ms: i64,
    count: usize,
) -> Result<MessageRange, HistoryError> {
    if device.id.is_empty()
        || device.backup_id.is_empty()
        || device.mailbox_root_key.is_empty()
        || device.ocmf_client_state.is_empty()
        || app_id.is_empty()
    {
        return Err(HistoryError::protocol("archive device is not enrolled"));
    }
    let thread_key: i64 = thread_id.parse().unwrap_or(0);
    if thread_key <= 0 || !(0..(1 << 48)).contains(&timestamp_ms) || count == 0 {
        return Err(HistoryError::protocol("invalid Messenger archive range"));
    }
    let epochs: Vec<&String> = device.epochs.keys().collect();
    let payload = json!({
        "restore_context": {
            "act_thread_id": thread_id,
            "site": "www",
            "source": -1,
            "tam_thread_subtype": 0,
        },
        "success": {
            "device_context": {
                "device_id": device.id,
                "locally_available_epochs": epochs,
                "raw_tokens": {
                    "mailbox_root_key": b64_string(&device.mailbox_root_key),
                    "ocmf_client_state_blob": b64_string(&device.ocmf_client_state),
                },
            },
            "direction": if before { 1 } else { 2 },
            "query_num_messages": count,
            "reference_timestamp": timestamp_ms.to_string(),
            "server_thread_key": thread_key,
            "source": -1,
        },
    });
    let variables = json!({
        "app_id": app_id,
        "includeAttachmentData": true,
        "restore_payload_strings": [payload.to_string()],
        "restore_type": "RANGE_QUERY_RESTORE",
    });
    let response: Option<RangeResponse> =
        request(http, &MESSAGE_RANGE, "viewer", &variables, false).await?;
    let mut ranges = response
        .and_then(|r| r.backup)
        .and_then(|b| b.mailbox)
        .and_then(|m| m.ranges)
        .unwrap_or_default();
    if ranges.len() != 1 {
        return Err(HistoryError::protocol(
            "missing Messenger archive range response",
        ));
    }
    let result = ranges
        .pop()
        .flatten()
        .ok_or_else(|| HistoryError::protocol("missing Messenger archive range response"))?;
    if result.delete_mailbox == Some(true) {
        return Err(HistoryError::ArchiveDeleted);
    }
    if result.thread_missing == Some(true) {
        return Err(HistoryError::ThreadNotFound);
    }
    if let Some(e) = &result.exception {
        return Err(HistoryError::RangeRejected(e.clone()));
    }
    if !result.backup_id.is_empty() && result.backup_id != device.backup_id {
        return Err(HistoryError::BackupMismatch);
    }
    match &result.range {
        Some(RangeInfo {
            has_more_before: Some(_),
            has_more_after: Some(_),
            ..
        }) => Ok(result),
        _ => Err(HistoryError::protocol(
            "missing Messenger archive pagination",
        )),
    }
}

fn b64_string(v: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(v)
}

/// MX `archiveEncryptionVersion`.
fn encryption_version(version: &str) -> Result<i64, HistoryError> {
    match version {
        "" | "UNKNOWN" => Ok(0),
        "ENCRYPTION_KDF_WITH_VERSION" => Ok(2),
        "ENCRYPTION_KDF_WITH_NULL_SALT" => Ok(3),
        "ENCRYPTION_KDF_WITH_NULL_SALT_DF_CANARY" => Ok(4),
        other => Err(HistoryError::protocol(format!(
            "unsupported Messenger archive encryption version {other:?}"
        ))),
    }
}

/// MX `decryptArchivePayload`.
fn decrypt_payload(
    root_key: &[u8],
    anon_id: &str,
    thread_id: &str,
    version: i64,
    envelope: &[u8],
) -> Result<Vec<u8>, HistoryError> {
    if root_key.len() != 32 || anon_id.is_empty() || thread_id.is_empty() {
        return Err(HistoryError::Crypto(
            "missing or invalid archive epoch or thread",
        ));
    }
    let mut info = format!("message_key_in_epoch_{anon_id}");
    let mut salt = thread_id.as_bytes().to_vec();
    match version {
        0 => {}
        2 => info.push_str("_cipher_version_2"),
        3 | 4 => {
            info.push_str(&format!("_cipher_version_{version}_thread_{thread_id}"));
            salt = vec![0u8; 10];
        }
        _ => {
            return Err(HistoryError::Crypto(
                "unsupported archive encryption version",
            ));
        }
    }
    let key = hkdf_sha256(root_key, Some(&salt), info.as_bytes(), 32);
    decrypt_data(
        &key,
        envelope,
        format!("message_thread_{thread_id}").as_bytes(),
    )
}

// ---- What the app gets ----

/// MX `minosDMThreadID`: the two user ids sorted as *strings* (Go's
/// `slices.Sort` on their decimal text), joined by a colon. The order is part
/// of the key and AAD of every Minos message in the chat, so it must stay
/// exactly MX's, even where it differs from numeric order.
fn minos_dm_thread_id(a: &str, b: &str) -> String {
    if a <= b {
        format!("{a}:{b}")
    } else {
        format!("{b}:{a}")
    }
}

/// One decrypted item: a message, or a reaction, edit or unsend of one.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub message_id: String,
    /// Another id the same message may be known by: the `Message-ID` of an
    /// Echo document, where `message_id` is its offline threading id (as MX).
    pub other_id: Option<String>,
    /// The sender's Facebook id.
    pub sender_id: i64,
    pub timestamp_ms: i64,
    pub incoming: Incoming,
}

/// A decrypted archived message with the reactions and edits kept with it.
#[derive(Debug, Clone, PartialEq)]
pub struct Restored {
    pub message: Item,
    pub supplementals: Vec<Item>,
}

/// A decrypted `BackupMessage`; `None` for events the app does not show.
fn item_of(bytes: &[u8], timestamp_ms: i64) -> Result<Option<Item>, HistoryError> {
    let message = BackupMessage::decode(bytes)
        .map_err(|e| HistoryError::protocol(format!("invalid archived message: {e}")))?;
    let Some(application) = message.transport_message else {
        if message.transport_event.is_some()
            || message.locally_transformed.is_some()
            || message.admin_message.is_some()
        {
            return Ok(None);
        }
        return Err(HistoryError::protocol(
            "missing Messenger archive message payload",
        ));
    };
    let metadata = message.metadata.unwrap_or_default();
    let message_id = metadata.message_id.unwrap_or_default();
    let sender_id = metadata
        .sender_id
        .as_deref()
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    if message_id.is_empty() || sender_id <= 0 || timestamp_ms < 0 {
        return Err(HistoryError::protocol(
            "missing Messenger archive message metadata",
        ));
    }
    let incoming = convert::decode_application(&application).map_err(|e| {
        HistoryError::protocol(format!("invalid archived Messenger application: {e}"))
    })?;
    Ok(Some(Item {
        message_id,
        other_id: None,
        sender_id,
        timestamp_ms,
        incoming,
    }))
}

/// The sender and timestamp a Minos message must claim inside.
fn checked_minos_item(bytes: &[u8], stanza: &Stanza) -> Result<Option<Item>, HistoryError> {
    let message = BackupMessage::decode(bytes)
        .map_err(|e| HistoryError::protocol(format!("invalid Messenger Minos message: {e}")))?;
    let meta = message.metadata.as_ref();
    if meta.and_then(|m| m.timestamp_ms) != Some(stanza.timestamp)
        || meta.and_then(|m| m.sender_id.as_deref()) != Some(stanza.actor_token.as_str())
    {
        return Err(HistoryError::protocol(
            "mismatched Messenger Minos sender or timestamp",
        ));
    }
    item_of(bytes, stanza.timestamp)
}

impl ArchiveProtobuf {
    /// MX `ArchiveProtobuf.decrypt`: the item and its supplemental key.
    fn decrypt(
        &self,
        device: &Device,
        thread_id: &str,
    ) -> Result<(Option<Item>, String), HistoryError> {
        let epoch = device
            .epochs
            .get(&self.epoch_id)
            .filter(|e| e.anon_id == self.epoch_anon_id.as_bytes())
            .ok_or(HistoryError::Crypto(
                "missing Messenger archive message epoch",
            ))?;
        let version = encryption_version(&self.encryption_version)?;
        let plain = decrypt_payload(
            &epoch.root_key,
            &self.epoch_anon_id,
            thread_id,
            version,
            &self.encrypted,
        )?;
        let item = item_of(&plain, self.timestamp_ms)?;
        let mut key = String::new();
        if !self.key_ciphertext.is_empty() {
            let k = hkdf_sha256(
                &epoch.root_key,
                Some(&[0u8; 10]),
                b"kdf_info:mailbox_root_key_v2>supplemental_enc_key",
                32,
            );
            let decrypted = decrypt_data(&k, &self.key_ciphertext, b"supplemental_enc_aad")?;
            key = String::from_utf8_lossy(&decrypted).into_owned();
        }
        Ok((item, key))
    }
}

/// Decrypts the Minos stanzas of one page, caching opened MEKs.
struct MinosContext<'a> {
    device: &'a Device,
    keys: HashMap<&'a str, &'a KeyEntry>,
    opened: HashMap<String, Vec<u8>>,
    thread_id: String,
}

impl MinosContext<'_> {
    fn decrypt(&mut self, stanza: &Stanza, message_id: &str) -> Result<Option<Item>, HistoryError> {
        if stanza.actor_token.is_empty() || message_id.is_empty() {
            return Err(HistoryError::protocol(
                "missing Messenger Minos message metadata",
            ));
        }
        if stanza
            .server_origin_content_type
            .as_ref()
            .is_some_and(|v| !v.is_null())
        {
            return Err(HistoryError::protocol(
                "unsupported Messenger Minos server-origin message",
            ));
        }
        if stanza.timestamp < 0 {
            return Err(HistoryError::protocol(
                "invalid Messenger Minos message timestamp",
            ));
        }
        let timestamp = match stanza.metadata_version {
            1 => stanza.timestamp as u64,
            2 => {
                message_id
                    .parse::<u64>()
                    .map_err(|_| HistoryError::protocol("invalid Messenger Minos message ID"))?
                    >> 22
            }
            _ => {
                return Err(HistoryError::protocol(
                    "unsupported Messenger Minos metadata version",
                ));
            }
        };
        let entry = self
            .keys
            .get(stanza.mek_fbid.as_str())
            .copied()
            .filter(|k| {
                k.keys
                    .as_ref()
                    .and_then(|k| k.mek_info.as_ref())
                    .is_some_and(|m| m.id == stanza.mek_id)
            })
            .ok_or_else(|| {
                HistoryError::protocol("missing or mismatched Messenger Minos message key")
            })?;
        let mek = match self.opened.get(&stanza.mek_fbid) {
            Some(m) => m.clone(),
            None => {
                let m = minos::decrypt_mek(self.device, entry, &stanza.transport_signing_pk)?;
                self.opened.insert(stanza.mek_fbid.clone(), m.clone());
                m
            }
        };
        let meta = minos::Metadata {
            mek_id: &stanza.mek_id,
            message_id,
            thread_id: self.thread_id.as_bytes(),
            timestamp,
        };
        let plain = minos::decrypt_message(&meta, stanza, &mek)?;
        checked_minos_item(&plain, stanza)
    }
}

impl MessageRange {
    /// MX `MessageRange.Decrypt`: the page's messages that decrypt, oldest
    /// first; the others are logged and left out. `self_id` is our Facebook id.
    pub fn decrypt(
        &self,
        device: &Device,
        thread_id: &str,
        self_id: i64,
        is_group: bool,
    ) -> Vec<Restored> {
        let minos_thread = if is_group {
            thread_id.to_string()
        } else {
            minos_dm_thread_id(&self_id.to_string(), thread_id)
        };
        let mut minos = MinosContext {
            device,
            keys: self
                .minos_keys
                .iter()
                .flatten()
                .flatten()
                .map(|k| (k.id.as_str(), k))
                .collect(),
            opened: HashMap::new(),
            thread_id: minos_thread,
        };
        let mut out = Vec::new();
        for archived in self.messages.iter().flatten().flatten() {
            if archived
                .protobufs
                .as_ref()
                .and_then(|p| p.tags.as_ref())
                .is_some_and(|t| t.iter().any(|t| t == "EB_VISIBILITY_METADATA"))
            {
                continue;
            }
            match archived.decrypt(device, thread_id, &mut minos) {
                Ok(Some(r)) => out.push(r),
                Ok(None) => {}
                Err(e) => {
                    tracing::warn!(message_id = %archived.id, error = %e, "could not decrypt an archived message")
                }
            }
        }
        out.sort_by(|a, b| {
            (a.message.timestamp_ms, &a.message.message_id)
                .cmp(&(b.message.timestamp_ms, &b.message.message_id))
        });
        out.dedup_by(|a, b| a.message.message_id == b.message.message_id);
        out
    }

    /// Messages before this page, if any, and the timestamp to ask from.
    pub fn older(&self) -> Option<i64> {
        let range = self.range.as_ref()?;
        (range.has_more_before == Some(true)).then_some(range.before)
    }
}

/// The part every media transport starts with.
#[derive(Clone, PartialEq, prost::Message)]
struct AnyTransport {
    #[prost(message, optional, tag = "1")]
    integral: Option<pb_media::AnyIntegral>,
}

/// Point a restored attachment at the path the page gives for its object id
/// (MX `ContextKeyWAMediaPaths`).
fn use_current_path(item: &mut Item, attachments: &[Option<ArchiveAttachment>]) {
    let Some(Content::Media { transport, .. }) = &mut item.incoming.content else {
        return;
    };
    let object_id = AnyTransport::decode(transport.as_slice())
        .ok()
        .and_then(|t| t.integral?.transport?.ancillary?.object_id)
        .unwrap_or_default();
    let Some(current) = attachments
        .iter()
        .flatten()
        .rfind(|a| !object_id.is_empty() && a.object_id == object_id && a.path.starts_with('/'))
    else {
        return;
    };
    // Appended protobuf fields replace the earlier ones: only the path changes.
    AnyTransport {
        integral: Some(pb_media::AnyIntegral {
            transport: Some(pb_media::MediaTransport {
                integral: Some(pb_media::MediaIntegral {
                    direct_path: Some(current.path.clone()),
                    ..Default::default()
                }),
                ancillary: None,
            }),
        }),
    }
    .encode(transport)
    .expect("a Vec grows as needed");
}

impl ArchiveMessage {
    fn decrypt(
        &self,
        device: &Device,
        thread_id: &str,
        minos: &mut MinosContext<'_>,
    ) -> Result<Option<Restored>, HistoryError> {
        let mut restored = self.decrypt_message(device, thread_id, minos)?;
        if let (Some(r), Some(attachments)) = (&mut restored, &self.attachments) {
            use_current_path(&mut r.message, attachments);
        }
        Ok(restored)
    }

    fn decrypt_message(
        &self,
        device: &Device,
        thread_id: &str,
        minos: &mut MinosContext<'_>,
    ) -> Result<Option<Restored>, HistoryError> {
        if self.id.is_empty() || (self.protobufs.is_none() && self.echo.is_none()) {
            return Err(HistoryError::protocol(
                "missing or unsupported Messenger archive message",
            ));
        }
        let protobufs = self.protobufs.clone().unwrap_or_default();
        if let Some(echo) = &self.echo
            && protobufs.message.is_none()
            && protobufs.unencrypted.is_none()
            && protobufs.minos_message.is_none()
        {
            return decrypt_echo(echo, device, thread_id, &self.id);
        }
        let main = if let Some(stanza) = &protobufs.minos_message {
            minos.decrypt(stanza, &self.id)?
        } else if let Some(plain) = &protobufs.unencrypted {
            item_of(&plain.message, plain.timestamp_ms)?
        } else if let Some(message) = &protobufs.message {
            message.decrypt(device, thread_id)?.0
        } else {
            return Err(HistoryError::protocol(
                "missing Messenger archive message payload",
            ));
        };
        let Some(main) = main else { return Ok(None) };
        let mut supplementals = Vec::new();
        for s in protobufs.supplementals.iter().flatten().flatten() {
            match s.decrypt(device, thread_id) {
                Ok((_, key)) if key.is_empty() => {
                    tracing::warn!(message_id = %self.id, "archived supplemental without a key")
                }
                Ok((Some(item), _)) => supplementals.push(item),
                Ok((None, _)) => {}
                Err(e) => {
                    tracing::warn!(message_id = %self.id, error = %e, "could not decrypt an archived supplemental")
                }
            }
        }
        for s in protobufs.minos_supplementals.iter().flatten().flatten() {
            if s.supplemental_key.is_empty() || s.supplemental_id.is_empty() {
                continue;
            }
            match minos.decrypt(s, &s.supplemental_id) {
                Ok(Some(item)) => supplementals.push(item),
                Ok(None) => {}
                Err(e) => {
                    tracing::warn!(message_id = %self.id, error = %e, "could not decrypt an archived supplemental")
                }
            }
        }
        Ok(Some(Restored {
            message: main,
            supplementals,
        }))
    }
}

// ---- Echo documents: the oldest format, mail-header-like text ----

fn decrypt_echo(
    echo: &EchoDocument,
    device: &Device,
    thread_id: &str,
    id: &str,
) -> Result<Option<Restored>, HistoryError> {
    let epoch = match &echo.epoch_id {
        Some(eid) => device.epochs.get(eid),
        None => device
            .epochs
            .values()
            .find(|e| e.anon_id == echo.epoch_anon_id.as_bytes()),
    }
    .filter(|e| {
        !echo.epoch_anon_id.is_empty()
            && e.anon_id == echo.epoch_anon_id.as_bytes()
            && e.root_key.len() == 32
    })
    .ok_or(HistoryError::Crypto("missing Messenger archive Echo epoch"))?;
    let version = encryption_version(&echo.encryption_version)?;
    let plain = decrypt_payload(
        &epoch.root_key,
        &echo.epoch_anon_id,
        thread_id,
        version,
        &echo.document,
    )?;
    decode_echo(&plain, id)
}

struct EchoFields(BTreeMap<String, String>);

impl EchoFields {
    fn parse(data: &[u8]) -> Result<Self, HistoryError> {
        let text = std::str::from_utf8(data)
            .map_err(|_| HistoryError::protocol("invalid Echo field encoding"))?;
        if !text.contains("\r\n") {
            return Err(HistoryError::protocol("invalid Echo field encoding"));
        }
        let mut fields = BTreeMap::new();
        for line in text.split("\r\n").filter(|l| !l.is_empty()) {
            let (key, value) = line
                .split_once(':')
                .ok_or_else(|| HistoryError::protocol("invalid Echo field"))?;
            let (key, value) = (key.trim(), value.trim());
            if key.is_empty() {
                return Err(HistoryError::protocol("invalid Echo field"));
            }
            if value.is_empty() {
                fields.remove(key);
            } else {
                fields.insert(key.to_string(), value.to_string());
            }
        }
        Ok(Self(fields))
    }

    fn raw(&self, key: &str) -> &str {
        self.0.get(key).map_or("", String::as_str)
    }

    /// A value, unquoted when it is a quoted string.
    fn text(&self, key: &str) -> String {
        let value = self.raw(key);
        let Some(quoted) = value.strip_prefix('"') else {
            return value.to_string();
        };
        let mut out = String::new();
        let mut chars = quoted.chars();
        while let Some(c) = chars.next() {
            match c {
                '"' => return out,
                '\\' => match chars.next() {
                    Some('r') => out.push('\r'),
                    Some('n') => out.push('\n'),
                    Some(other) => out.push(other),
                    None => return String::new(),
                },
                c => out.push(c),
            }
        }
        String::new()
    }

    fn integer(&self, key: &str) -> Option<i64> {
        self.raw(key).parse().ok()
    }

    /// The object id of the attachment, and what its fields start with.
    fn attachment(&self) -> (String, String) {
        let objects = self.text("X-Attachment-Object-Ids");
        if objects.is_empty() {
            return (self.text("X-Object-Id"), String::new());
        }
        let mut ids = objects.split(',').map(str::trim);
        let first = ids.clone().next().unwrap_or_default();
        let id = ids
            .find(|id| {
                !self.text(&format!("{id}-X-Backup-Status")).is_empty()
                    || self.text(&format!("{id}-X-Content-Type")) == "full"
            })
            .unwrap_or(first);
        (id.to_string(), format!("{id}-"))
    }

    /// MX `mediaContent`: the serialized transport of the attachment, `None`
    /// when the document does not say enough to download it.
    fn media_transport(&self, kind: AttachmentKind) -> Option<Vec<u8>> {
        let (object_id, prefix) = self.attachment();
        let bytes = |key: &str| {
            let value = self.text(&format!("{prefix}{key}"));
            URL_SAFE_NO_PAD
                .decode(value.trim_end_matches('='))
                .ok()
                .filter(|b| b.len() == 32)
        };
        let media_key = bytes("X-Media-Key")?;
        let file_sha256 = bytes("X-Plaintext-Hash")?;
        let file_enc_sha256 = bytes("X-Encrypted-Hash")?;
        let direct_path = self.text(&format!("{prefix}X-Direct-Path"));
        if object_id.is_empty() || direct_path.is_empty() {
            return None;
        }
        let number = |key: &str| u32::try_from(self.integer(key).unwrap_or(0)).ok();
        let file_length = u64::try_from(self.integer("Size").unwrap_or(0)).ok()?;
        let (width, height) = (number("Width")?, number("Height")?);
        let duration = number("Playable-Duration")?;
        let integral = Some(pb_media::AnyIntegral {
            transport: Some(pb_media::MediaTransport {
                integral: Some(pb_media::MediaIntegral {
                    file_sha256: Some(file_sha256),
                    media_key: Some(media_key),
                    file_enc_sha256: Some(file_enc_sha256),
                    direct_path: Some(direct_path),
                    media_key_timestamp: Some(
                        self.integer(&format!("{prefix}X-Media-Key-Timestamp"))
                            .unwrap_or(0),
                    ),
                }),
                ancillary: Some(pb_media::MediaAncillary {
                    file_length: Some(file_length),
                    mimetype: Some(self.text("Content-Type")),
                    thumbnail: None,
                    object_id: Some(object_id),
                }),
            }),
        });
        Some(match kind {
            AttachmentKind::Image => pb_media::ImageTransport {
                integral: Some(pb_media::ImageIntegral {
                    transport: integral.and_then(|i| i.transport),
                }),
                ancillary: Some(pb_media::ImageAncillary {
                    height: Some(height),
                    width: Some(width),
                }),
            }
            .encode_to_vec(),
            AttachmentKind::Sticker => pb_media::StickerTransport {
                integral,
                ancillary: Some(pb_media::StickerAncillary {
                    height: Some(height),
                    width: Some(width),
                }),
            }
            .encode_to_vec(),
            AttachmentKind::Video => pb_media::VideoTransport {
                integral,
                ancillary: Some(pb_media::VideoAncillary {
                    seconds: Some(duration),
                    gif_playback: Some(self.text("Attachment-Type") == "animated_image"),
                    height: Some(height),
                    width: Some(width),
                    sidecar: None,
                    is_hd: None,
                }),
            }
            .encode_to_vec(),
            AttachmentKind::Audio => pb_media::AudioTransport {
                integral,
                ancillary: Some(pb_media::AudioAncillary {
                    // Voice messages come in milliseconds.
                    seconds: Some(if duration >= 1000 {
                        duration / 1000
                    } else {
                        duration
                    }),
                    waveform: None,
                }),
            }
            .encode_to_vec(),
            AttachmentKind::File | AttachmentKind::Link | AttachmentKind::Other => {
                pb_media::DocumentTransport {
                    integral,
                    ancillary: None,
                }
                .encode_to_vec()
            }
        })
    }
}

/// The Facebook id in an address like `Name <1234@facebook.com>`.
fn echo_sender(value: &str) -> Option<i64> {
    let value = value.trim();
    let address = match (value.rfind('<'), value.rfind('>')) {
        (Some(a), Some(b)) if a < b => &value[a + 1..b],
        _ => value,
    };
    let (user, _) = address.split_once('@')?;
    user.trim()
        .parse::<u64>()
        .ok()
        .filter(|&n| n > 0)
        .and_then(|n| i64::try_from(n).ok())
}

/// Comma-separated `Name <address>` entries, as `(name, address)`.
fn echo_list(value: &str) -> Vec<(String, String)> {
    value
        .split(',')
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .map(|e| match (e.find('<'), e.rfind('>')) {
            (Some(a), Some(b)) if a < b => (
                e[..a].trim().trim_matches('"').to_string(),
                e[a + 1..b].trim().to_string(),
            ),
            _ => (String::new(), e.to_string()),
        })
        .collect()
}

fn decode_echo(data: &[u8], id: &str) -> Result<Option<Restored>, HistoryError> {
    let f = EchoFields::parse(data)?;
    let timestamp = f.integer("Sort-Order").filter(|&t| t >= 0);
    let (Some(timestamp_ms), false, false, true) = (
        timestamp,
        f.text("Message-ID").is_empty(),
        f.text("Thread-ID").is_empty(),
        f.text("X-Offline-Threading-ID") == id,
    ) else {
        return Err(HistoryError::protocol(
            "missing or mismatched Echo message metadata",
        ));
    };
    let sender_id = echo_sender(f.raw("From"))
        .ok_or_else(|| HistoryError::protocol("invalid Echo sender address"))?;
    let kind = f.text("Message-Content-Type");
    let text = f.text("Text");
    if f.raw("Is-Tombstoned") == "1"
        || kind == "decryption_failure"
        || (kind == "placeholder" && f.text("Message-Content-Subtype") == "unsend")
        || (text.is_empty()
            && matches!(
                kind.as_str(),
                "admin_message" | "unsupported_needs_update" | "null_state" | "placeholder"
            ))
    {
        return Ok(None);
    }
    let mut incoming = Incoming::default();
    let quote = f.text("Reply-Message-Id");
    if !quote.is_empty() {
        let participant = echo_sender(f.raw("Reply-Message-Sender"))
            .ok_or_else(|| HistoryError::protocol("invalid Echo reply sender"))?;
        incoming.reply_to = Some(MessageRef {
            id: quote,
            sender: format!("{participant}@msgr"),
        });
    }
    incoming.content = Some(match kind.as_str() {
        "text"
        | "admin_message"
        | "unsupported_needs_update"
        | "null_state"
        | "placeholder"
        | "" => Content::Text(text.clone()),
        "media" => {
            let (kind, voice) = match f.text("Attachment-Type").as_str() {
                "image" => (AttachmentKind::Image, false),
                "sticker" => (AttachmentKind::Sticker, false),
                "video" | "animated_image" => (AttachmentKind::Video, false),
                "audio" => {
                    let (_, prefix) = f.attachment();
                    (
                        AttachmentKind::Audio,
                        f.text(&format!("{prefix}X-Attachment-Type")) == "1"
                            || f.text("X-Attachment-Type") == "1",
                    )
                }
                "document" | "file" => (AttachmentKind::File, false),
                other => {
                    return Err(HistoryError::protocol(format!(
                        "unsupported Echo attachment type {other:?}"
                    )));
                }
            };
            let name = f.text("File-Name");
            Content::Media {
                kind,
                voice,
                caption: if kind == AttachmentKind::Sticker {
                    String::new()
                } else {
                    text.clone()
                },
                file_name: (!name.is_empty()).then_some(name),
                // Without it the attachment shows by name only.
                transport: f.media_transport(kind).unwrap_or_default(),
            }
        }
        "xma" => {
            let url = f.text("XMA-Default-CTA");
            let title = [f.text("XMA-Title-Text"), f.text("XMA-Header-Title")]
                .into_iter()
                .find(|t| !t.is_empty())
                .unwrap_or_default();
            if url.is_empty() {
                Content::Text(if text.is_empty() { title } else { text.clone() })
            } else {
                Content::Link {
                    text: text.clone(),
                    url,
                    title,
                    description: String::new(),
                }
            }
        }
        other => {
            return Err(HistoryError::protocol(format!(
                "unsupported Echo content type {other:?}"
            )));
        }
    });
    let message_id = f.text("Message-ID");
    let main = Item {
        message_id: id.to_string(),
        other_id: (message_id != id).then_some(message_id),
        sender_id,
        timestamp_ms,
        incoming,
    };
    let target = MessageRef {
        id: id.to_string(),
        sender: String::new(),
    };
    let mut supplementals = Vec::new();
    for (key, value) in &f.0 {
        let Some(edit_id) = key.strip_prefix("Edit-Contents-") else {
            continue;
        };
        if edit_id == id {
            continue;
        }
        let ts = f
            .integer(&format!("Edit-Timestamps-{edit_id}"))
            .filter(|&t| t >= 0)
            .ok_or_else(|| HistoryError::protocol("invalid Echo edit timestamp"))?;
        let _ = value;
        supplementals.push(Item {
            message_id: edit_id.to_string(),
            other_id: None,
            sender_id,
            timestamp_ms: ts,
            incoming: Incoming {
                content: Some(Content::Edit {
                    target: target.clone(),
                    text: f.text(key),
                }),
                ..Default::default()
            },
        });
    }
    if !f.raw("Reactions").is_empty() {
        let reactions = echo_list(f.raw("Reactions"));
        let ids = echo_list(f.raw("X-Reaction-Offline-Threading-IDs"));
        let times = echo_list(f.raw("Reaction-Authoritative-Timestamps"));
        if ids.len() != reactions.len() || times.len() != reactions.len() {
            return Err(HistoryError::protocol("mismatched Echo reaction metadata"));
        }
        for (i, (emoji, address)) in reactions.into_iter().enumerate() {
            let actor = echo_sender(&address)
                .ok_or_else(|| HistoryError::protocol("invalid Echo reaction actor"))?;
            let ts = times[i].0.parse::<i64>().ok().filter(|&t| t >= 0);
            let (Some(ts), false) = (ts, ids[i].0.is_empty()) else {
                return Err(HistoryError::protocol("invalid Echo reaction metadata"));
            };
            supplementals.push(Item {
                message_id: ids[i].0.clone(),
                other_id: None,
                sender_id: actor,
                timestamp_ms: ts,
                incoming: Incoming {
                    content: Some(Content::Reaction {
                        target: target.clone(),
                        emoji,
                    }),
                    ..Default::default()
                },
            });
        }
    }
    Ok(Some(Restored {
        message: main,
        supplementals,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::e2ee::convert::{Draft, encode};
    use crate::e2ee::history::crypto::encrypt_data;
    use crate::e2ee::history::device::tests::epoch;
    use crate::e2ee::history::minos::seal;
    use crate::e2ee::signal::KeyPair;
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;

    fn application(text: &str) -> Vec<u8> {
        let out = encode(
            &Draft::Text {
                text,
                reply_to: None,
                mentioned: &[],
            },
            "2@msgr",
            [0u8; 32],
            0,
        );
        out.payload.application_payload.unwrap().payload.unwrap()
    }

    fn backup_message(id: &str, sender: &str, ts: i64, app: Vec<u8>) -> Vec<u8> {
        BackupMessage {
            metadata: Some(BackupMetadata {
                sender_id: Some(sender.into()),
                message_id: Some(id.into()),
                timestamp_ms: Some(ts),
            }),
            transport_message: Some(app),
            transport_event: None,
            locally_transformed: None,
            admin_message: None,
        }
        .encode_to_vec()
    }

    fn encrypt_payload(root: &[u8], anon: &str, thread: &str, plain: &[u8]) -> Vec<u8> {
        let info = format!("message_key_in_epoch_{anon}_cipher_version_3_thread_{thread}");
        let key = hkdf_sha256(root, Some(&[0u8; 10]), info.as_bytes(), 32);
        encrypt_data(&key, plain, format!("message_thread_{thread}").as_bytes())
    }

    #[test]
    fn a_page_with_every_format_decrypts() {
        let ep = epoch("1002", "6", 3);
        let device = Device {
            id: "dev".into(),
            backup_id: "b1".into(),
            epochs: [("1002".to_string(), ep.clone())].into(),
            ..Default::default()
        };
        let thread = "2";
        // v1 archive message with a reaction supplemental.
        let v1 = encrypt_payload(
            &ep.root_key,
            "6",
            thread,
            &backup_message("m1", "2", 1000, application("hello")),
        );
        let reaction_app = {
            let target = MessageRef {
                id: "m1".into(),
                sender: "2@msgr".into(),
            };
            let out = encode(
                &Draft::Reaction {
                    target: &target,
                    target_from_me: false,
                    emoji: "😆",
                },
                "2@msgr",
                [0u8; 32],
                0,
            );
            out.payload.application_payload.unwrap().payload.unwrap()
        };
        let supp = encrypt_payload(
            &ep.root_key,
            "6",
            thread,
            &backup_message("r1", "1", 1500, reaction_app),
        );
        let supp_key = {
            let k = hkdf_sha256(
                &ep.root_key,
                Some(&[0u8; 10]),
                b"kdf_info:mailbox_root_key_v2>supplemental_enc_key",
                32,
            );
            encrypt_data(&k, b"reaction:1", b"supplemental_enc_aad")
        };
        // Minos message from us (id 1) in the one-to-one chat with 2.
        let identity = KeyPair::generate();
        let signing_pk = [&[4u8][..], &identity.public].concat();
        let mek: Vec<u8> = [&[2u8][..], &[9u8; 32]].concat();
        let (head, roster) = ([1u8; 32], [2u8; 32]);
        let mek_id = seal::mek_id(&mek, &roster);
        let auth = [7u8; 32];
        let auth_pk = [
            &[3u8][..],
            &crate::e2ee::history::crypto::x25519_public(&auth),
        ]
        .concat();
        let aad = format!(
            "minos.hpke.mek_distribution_from_transport_v2:mek_id={};recipient_epoch={};recipient_roster_hash={};sender_transport_pubkey={}",
            seal::hex_of(&mek_id),
            seal::hex_of(&head),
            seal::hex_of(&roster),
            seal::hex_of(&signing_pk)
        );
        let sealed_mek = seal::seal_hpke(&seal::mailbox_public(&ep), &auth, &mek, aad.as_bytes());
        let mek_sig = seal::sign(
            &identity.private,
            format!(
                "minos.structured_signature.mek_distribution:ephemeral_auth_pubkey={};mek_id={}",
                seal::hex_of(&auth_pk),
                seal::hex_of(&mek_id)
            )
            .as_bytes(),
        );
        let minos_id = (3000u64 << 22).to_string();
        let minos_plain = backup_message(&minos_id, "1", 3000, application("from minos"));
        let minos_ct = seal::encrypt_message(
            &mek,
            &mek_id,
            &minos_id,
            "1:2",
            3000,
            &signing_pk,
            &minos_plain,
        );
        let minos_sig = seal::sign(
            &identity.private,
            &[&b"minos.unstructured_signature.message:"[..], &minos_ct].concat(),
        );
        // Echo document.
        let echo = "Sort-Order: 2000\r\nMessage-ID: x\r\nThread-ID: 2\r\nX-Offline-Threading-ID: e1\r\n\
                    From: Someone <2@facebook.com>\r\nMessage-Content-Type: text\r\nText: \"line\\none\"\r\n\
                    Reactions: \"❤\" <1@facebook.com>\r\nX-Reaction-Offline-Threading-IDs: \"r9\" <a@b>\r\n\
                    Reaction-Authoritative-Timestamps: \"2100\" <a@b>\r\n";
        let echo_ct = encrypt_payload(&ep.root_key, "6", thread, echo.as_bytes());
        let b = |v: &[u8]| STANDARD.encode(v);
        let page: MessageRange = serde_json::from_value(json!({
            "backup_id": "b1",
            "encrypted_messages": [
                {"otid": "m1", "protobuf_stanzas": {
                    "top_level_protobuf": {"encrypted_protobuf_stanza": b(&v1), "encryption_version": "ENCRYPTION_KDF_WITH_NULL_SALT",
                                           "epoch_id": "1002", "epoch_anon_id": "6", "protobuf_timestamp_ms": "1000"},
                    "supplemental_protobufs": [{"encrypted_protobuf_stanza": b(&supp), "encryption_version": "ENCRYPTION_KDF_WITH_NULL_SALT",
                                               "epoch_id": "1002", "epoch_anon_id": "6", "protobuf_timestamp_ms": "1500", "sk_ciphertext": b(&supp_key)}],
                    "message_tags": []}},
                {"otid": minos_id, "protobuf_stanzas": {"top_level_protobuf_v2": {
                    "actor_token": "1", "encrypted_protobuf": b(&minos_ct), "mek_fbid": "k1", "mek_id": b(&mek_id),
                    "protobuf_timestamp": "3000", "transport_sender_signing_pk": b(&signing_pk),
                    "transport_sender_message_signature": b(&minos_sig), "message_encryption_version": 2,
                    "message_metadata_version": 2, "server_origin_content_type": null}}},
                {"otid": "e1", "echo_document": {"echo_document_string": b(&echo_ct), "encryption_version": "ENCRYPTION_KDF_WITH_NULL_SALT",
                                                 "epoch_anon_id": "6", "epoch_id": null}},
                {"otid": "hidden", "protobuf_stanzas": {"message_tags": ["EB_VISIBILITY_METADATA"]}},
                {"otid": "broken", "protobuf_stanzas": {"top_level_protobuf": {"encrypted_protobuf_stanza": b(&[0u8; 50]),
                                                         "epoch_id": "1002", "epoch_anon_id": "6"}}},
            ],
            "message_range_info": {"has_more_before": true, "has_more_after": false,
                                   "next_message_timestamp_ms_before": "999", "next_message_timestamp_ms_after": "0"},
            "minos_decryption_keys": [{"id": "k1", "keys": {
                "mek_info": {"mek_id": b(&mek_id), "roster_hash": b(&roster), "encrypted_mek": b(&sealed_mek), "mek_encryption_version": 2},
                "recipient_info": {"epoch_fbid": "1002", "epoch_anon_id": b(b"6"), "epoch_head": b(&head)},
                "mek_creator_info": {"transport_keys": {"ephm_hpke_pk": b(&auth_pk), "ephm_signature": b(&mek_sig)}, "minos_keys": null}}}],
        }))
        .unwrap();
        let restored = page.decrypt(&device, thread, 1, false);
        let texts: Vec<_> = restored
            .iter()
            .map(|r| {
                (
                    r.message.message_id.clone(),
                    r.message.sender_id,
                    r.message.incoming.content.clone(),
                )
            })
            .collect();
        assert_eq!(
            texts,
            vec![
                ("m1".into(), 2, Some(Content::Text("hello".into()))),
                ("e1".into(), 2, Some(Content::Text("line\none".into()))),
                (
                    minos_id.clone(),
                    1,
                    Some(Content::Text("from minos".into()))
                ),
            ]
        );
        assert!(
            matches!(&restored[0].supplementals[0].incoming.content, Some(Content::Reaction { emoji, .. }) if emoji == "😆")
        );
        assert!(
            matches!(&restored[1].supplementals[0].incoming.content, Some(Content::Reaction { emoji, .. }) if emoji == "❤")
        );
        assert_eq!(page.older(), Some(999));
    }

    #[test]
    fn echo_tombstones_are_dropped_and_ids_must_match() {
        let base = "Sort-Order: 5\r\nMessage-ID: x\r\nThread-ID: 2\r\nX-Offline-Threading-ID: e1\r\nFrom: <2@facebook.com>\r\n";
        assert!(
            decode_echo(format!("{base}Is-Tombstoned: 1\r\n").as_bytes(), "e1")
                .unwrap()
                .is_none()
        );
        assert!(decode_echo(base.as_bytes(), "other").is_err());
        let media =
            format!("{base}Message-Content-Type: media\r\nAttachment-Type: image\r\nText: hi\r\n");
        let r = decode_echo(media.as_bytes(), "e1").unwrap().unwrap();
        assert!(
            matches!(r.message.incoming.content, Some(Content::Media { kind: AttachmentKind::Image, ref caption, .. }) if caption == "hi")
        );
    }

    fn echo_media(kind: &str, fields: &str) -> Restored {
        let doc = format!(
            "Sort-Order: 5\r\nMessage-ID: x\r\nThread-ID: 2\r\nX-Offline-Threading-ID: e1\r\n\
             From: <2@facebook.com>\r\nMessage-Content-Type: media\r\nAttachment-Type: {kind}\r\n{fields}"
        );
        decode_echo(doc.as_bytes(), "e1").unwrap().unwrap()
    }

    fn incoming_media(item: &Item) -> Option<crate::e2ee::media::IncomingMedia> {
        let Some(Content::Media {
            kind, transport, ..
        }) = &item.incoming.content
        else {
            panic!("not media: {:?}", item.incoming.content);
        };
        crate::e2ee::media::read_transport(*kind, transport)
    }

    /// The fields of one attachment, as its backup names them.
    fn echo_file(prefix: &str) -> String {
        let b = |n: u8| URL_SAFE_NO_PAD.encode([n; 32]);
        format!(
            "{prefix}X-Media-Key: {}=\r\n{prefix}X-Plaintext-Hash: {}\r\n\
             {prefix}X-Encrypted-Hash: {}\r\n{prefix}X-Direct-Path: \"/v/file?a=1\"\r\n",
            b(1),
            b(2),
            b(3)
        )
    }

    #[test]
    fn echo_media_can_be_downloaded() {
        let rest = "Content-Type: image/jpeg\r\nSize: 99\r\nWidth: 640\r\nHeight: 480\r\n";
        for (kind, prefix, ids) in [
            ("image", "", "X-Object-Id: 7\r\n"),
            // The full file, not the thumbnail listed first.
            (
                "sticker",
                "8-",
                "X-Attachment-Object-Ids: \"7, 8\"\r\n8-X-Content-Type: full\r\n",
            ),
            ("video", "7-", "X-Attachment-Object-Ids: 7\r\n"),
            ("audio", "7-", "X-Attachment-Object-Ids: 7\r\n"),
            ("file", "7-", "X-Attachment-Object-Ids: 7\r\n"),
        ] {
            let r = echo_media(
                kind,
                &format!(
                    "{ids}{}{rest}Playable-Duration: 7000\r\n",
                    echo_file(prefix)
                ),
            );
            let m = incoming_media(&r.message).unwrap_or_else(|| panic!("{kind}: no file"));
            assert_eq!(m.file.direct_path, "/v/file?a=1", "{kind}");
            assert_eq!(m.file.media_key, URL_SAFE_NO_PAD.encode([1u8; 32]));
            assert_eq!(m.file.file_sha256, URL_SAFE_NO_PAD.encode([2u8; 32]));
            assert_eq!(m.file.file_enc_sha256, URL_SAFE_NO_PAD.encode([3u8; 32]));
            assert_eq!(m.file.mime, "image/jpeg");
            if matches!(kind, "image" | "sticker" | "video") {
                assert_eq!((m.width, m.height), (640, 480), "{kind}");
            }
            if kind == "audio" {
                assert_eq!(m.seconds, 7);
            }
        }
    }

    #[test]
    fn echo_media_without_its_key_shows_by_name() {
        let r = echo_media(
            "file",
            "File-Name: a.pdf\r\nX-Object-Id: 7\r\nX-Media-Key: AAAA\r\n",
        );
        assert!(incoming_media(&r.message).is_none());
        assert!(
            matches!(&r.message.incoming.content, Some(Content::Media { file_name: Some(n), .. }) if n == "a.pdf")
        );
    }

    #[test]
    fn restored_media_uses_the_path_the_page_gives() {
        let mut item = echo_media("image", &format!("X-Object-Id: 7\r\n{}", echo_file(""))).message;
        let page: ArchiveMessage = serde_json::from_value(json!({
            "otid": "e1",
            "attachment_data": [
                null,
                {"attachment_object_id": "8", "attachment_cdn_url": "/v/other"},
                {"attachment_object_id": "7", "attachment_cdn_url": "/v/now?b=2"},
            ],
        }))
        .unwrap();
        let before = incoming_media(&item).unwrap();
        use_current_path(&mut item, page.attachments.as_deref().unwrap());
        let after = incoming_media(&item).unwrap();
        assert_eq!(after.file.direct_path, "/v/now?b=2");
        assert_eq!(after.file.media_key, before.file.media_key);
        assert_eq!(after.file.file_enc_sha256, before.file.file_enc_sha256);
    }

    #[test]
    fn minos_dm_thread_ids_sort_as_text_like_mx() {
        // Numerically 99999999 < 100004000000000, but MX sorts the decimal text.
        assert_eq!(
            minos_dm_thread_id("99999999", "100004000000000"),
            "100004000000000:99999999"
        );
        assert_eq!(minos_dm_thread_id("2", "1"), "1:2");
    }

    #[test]
    fn echo_messages_also_carry_their_message_id() {
        let doc = "Sort-Order: 5\r\nMessage-ID: mid.$abc\r\nThread-ID: 2\r\n\
                   X-Offline-Threading-ID: e1\r\nFrom: <2@facebook.com>\r\nText: hi\r\n";
        let r = decode_echo(doc.as_bytes(), "e1").unwrap().unwrap();
        assert_eq!(r.message.message_id, "e1");
        assert_eq!(r.message.other_id.as_deref(), Some("mid.$abc"));
    }

    #[test]
    fn senders_are_read_from_addresses() {
        assert_eq!(echo_sender("Jo <123@facebook.com>"), Some(123));
        assert_eq!(echo_sender("123@msgr"), Some(123));
        assert_eq!(echo_sender("nobody"), None);
    }
}
