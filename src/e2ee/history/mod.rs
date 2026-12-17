//! Restoring the history of encrypted chats from Messenger's encrypted backup
//! ("secure storage"), unlocked with the user's 6-digit Messenger PIN.
//!
//! Messenger keeps an end-to-end encrypted copy of encrypted chats on its
//! servers (Labyrinth). Its keys sit behind the PIN in Meta's HSMs. The steps,
//! as messenger.com does them:
//!
//! 1. [`vesta::get_backup`]: is there a backup?
//! 2. [`vesta::recover_pin`]: an OPAQUE login with the PIN gives the recovery code.
//! 3. [`device::get_virtual_device`]: the code opens the backup's secrets.
//! 4. [`device::VirtualDevice::derive_epochs`] then [`device::VirtualDevice::prepare_device`]
//!    and [`device::add_device`]: this computer joins the backup as a device.
//! 5. [`archive::fetch_messages`] and [`archive::MessageRange::decrypt`]: a
//!    chat's older messages, page by page.
//!
//! Ported from mautrix-meta's `pkg/messagix/securehistory` (AGPL-3.0).

pub mod archive;
pub mod crypto;
pub mod device;
pub mod minos;
pub mod opaque;
pub mod vesta;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use serde_json::Value;

use crate::proto::http::HttpClient;
use crate::proto::http::graphql::GraphQlDoc;

/// Messenger's PINs are six digits.
pub fn is_valid_pin(pin: &str) -> bool {
    pin.len() == 6 && pin.bytes().all(|b| b.is_ascii_digit())
}

#[derive(Debug, thiserror::Error)]
pub enum HistoryError {
    #[error("this account has no Messenger PIN backup")]
    NoBackup,
    #[error("restoring is not available for this Messenger session")]
    Unavailable,
    #[error("the PIN is not right")]
    WrongPin,
    /// The HSM refused the PIN; `attempts_remaining` is what Messenger says is left.
    #[error("Messenger recovery failed: {code}")]
    Recovery {
        code: String,
        attempts_remaining: Option<i64>,
    },
    #[error("Messenger refused this computer as a backup device: {0}")]
    Enrollment(String),
    #[error("the Messenger session has ended; log in again")]
    LoggedOut,
    #[error("the backup is no longer available")]
    ArchiveDeleted,
    #[error("the backup has no messages for this chat")]
    ThreadNotFound,
    #[error("the backup server rejected the request: {0}")]
    RangeRejected(String),
    #[error("the answer belongs to a different backup")]
    BackupMismatch,
    #[error("{0}")]
    Crypto(&'static str),
    #[error("{0}")]
    Protocol(String),
    #[error("{0}")]
    Http(String),
}

impl HistoryError {
    fn protocol(what: impl Into<String>) -> Self {
        Self::Protocol(what.into())
    }
}

// ---- JSON as Go's encoding/json reads it ----

/// Go `[]byte` fields: standard base64; `null` or missing is empty.
pub(crate) mod b64 {
    use base64::Engine;
    use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(v))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let s: Option<String> = Option::deserialize(d)?;
        let Some(s) = s else { return Ok(Vec::new()) };
        STANDARD
            .decode(&s)
            .or_else(|_| STANDARD_NO_PAD.decode(s.trim_end_matches('=')))
            .map_err(serde::de::Error::custom)
    }
}

/// `jsonbytes.UnpaddedURLBytes`: base64url without padding.
pub(crate) mod b64url {
    use base64::Engine;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use serde::{Deserialize, Deserializer};

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let s: Option<String> = Option::deserialize(d)?;
        let Some(s) = s else { return Ok(Vec::new()) };
        URL_SAFE_NO_PAD
            .decode(s.trim_end_matches('='))
            .map_err(serde::de::Error::custom)
    }

    pub fn encode(v: &[u8]) -> String {
        URL_SAFE_NO_PAD.encode(v)
    }
}

/// A string that may be `null`.
pub(crate) fn string<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(d)?.unwrap_or_default())
}

/// Go's `int64 ",string"`, also taking a plain number or `null`.
pub(crate) fn int_string<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
    match Option::<Value>::deserialize(d)? {
        None | Some(Value::Null) => Ok(0),
        Some(Value::Number(n)) => n
            .as_i64()
            .ok_or_else(|| serde::de::Error::custom("not an integer")),
        Some(Value::String(s)) if s.is_empty() => Ok(0),
        Some(Value::String(s)) => s.parse().map_err(serde::de::Error::custom),
        Some(_) => Err(serde::de::Error::custom("not an integer")),
    }
}

/// A number that may be `null`.
pub(crate) fn int<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
    int_string(d)
}

// ---- GraphQL ----

pub(crate) const FETCH_BACKUP_IDS: GraphQlDoc = GraphQlDoc {
    doc_id: "25220416984279164",
    friendly_name: "useMWEncryptedBackupsFetchBackupIdsV2Query",
    ..GraphQlDoc::EMPTY
};
pub(crate) const VESTA_INIT: GraphQlDoc = GraphQlDoc {
    doc_id: "28587565877599806",
    friendly_name: "VestaServerGraphQLLoginProviderInitQuery",
    ..GraphQlDoc::EMPTY
};
pub(crate) const VESTA_BEGIN: GraphQlDoc = GraphQlDoc {
    doc_id: "28781838094734033",
    friendly_name: "VestaServerGraphQLLoginProviderBeginLoginMutation",
    no_retry: true,
    ..GraphQlDoc::EMPTY
};
pub(crate) const VESTA_FINISH: GraphQlDoc = GraphQlDoc {
    doc_id: "28557176640587196",
    friendly_name: "VestaServerGraphQLLoginProviderFinishLoginMutation",
    no_retry: true,
    ..GraphQlDoc::EMPTY
};
pub(crate) const FETCH_VIRTUAL_DEVICE: GraphQlDoc = GraphQlDoc {
    doc_id: "27078903168382564",
    friendly_name: "EBAddDeviceGraphQLEBFetchVirtualDeviceInfoQuery",
    ..GraphQlDoc::EMPTY
};
pub(crate) const ADD_DEVICE: GraphQlDoc = GraphQlDoc {
    doc_id: "26934669346130743",
    friendly_name: "EBAddDeviceMutation",
    no_retry: true,
    ..GraphQlDoc::EMPTY
};
pub(crate) const MESSAGE_RANGE: GraphQlDoc = GraphQlDoc {
    doc_id: "28543107645309813",
    friendly_name: "EBMessageRangeQueryForThreadsQuery",
    ..GraphQlDoc::EMPTY
};

/// MX `types.ErrorResponse` and its `errors` list.
#[derive(Debug, Default, Deserialize)]
struct Envelope {
    #[serde(default, rename = "error", deserialize_with = "int")]
    error_code: i64,
    #[serde(default, rename = "errorDescription", deserialize_with = "string")]
    error_description: String,
    #[serde(default)]
    errors: Option<Vec<GqlError>>,
    #[serde(default)]
    data: Option<serde_json::Map<String, Value>>,
}

#[derive(Debug, Default, Deserialize)]
struct GqlError {
    #[serde(default, deserialize_with = "string")]
    message: String,
    #[serde(default, deserialize_with = "string")]
    summary: String,
    #[serde(default, deserialize_with = "string")]
    description: String,
}

/// MX `ErrPleaseLogIn`.
const ERROR_PLEASE_LOG_IN: i64 = 1_357_001;

/// MX `requestPartial`: run a GraphQL query and decode `data[field]`; `null`
/// is `None`. With `allow_errors`, GraphQL errors next to data are only logged.
pub(crate) async fn request<T: DeserializeOwned>(
    http: &HttpClient,
    doc: &GraphQlDoc,
    field: &str,
    variables: &Value,
    allow_errors: bool,
) -> Result<Option<T>, HistoryError> {
    let name = doc.friendly_name;
    let resp = http
        .make_graphql_request(doc, variables)
        .await
        .map_err(|e| HistoryError::Http(format!("{name} failed: {e:#}")))?;
    if resp.status != 200 {
        return Err(HistoryError::Http(format!(
            "{name} returned HTTP {}",
            resp.status
        )));
    }
    let envelope: Envelope = serde_json::from_slice(&resp.body)
        .map_err(|e| HistoryError::protocol(format!("invalid {name} response: {e}")))?;
    let data = envelope.data.as_ref().and_then(|d| d.get(field));
    let has_data = data.is_some_and(|v| !v.is_null());
    if envelope.error_code == ERROR_PLEASE_LOG_IN {
        return Err(HistoryError::LoggedOut);
    }
    let gql_errors = envelope.errors.as_deref().unwrap_or_default();
    if envelope.error_code != 0 || !gql_errors.is_empty() {
        if gql_errors.iter().any(|e| e.summary == "Query Error") && name == VESTA_INIT.friendly_name
        {
            return Err(HistoryError::Unavailable);
        }
        let text = if envelope.error_code != 0 {
            format!("{}: {}", envelope.error_code, envelope.error_description)
        } else {
            gql_errors
                .iter()
                .map(|e| {
                    if e.summary.is_empty() && e.description.is_empty() {
                        e.message.clone()
                    } else {
                        format!("{} - {}", e.summary, e.description)
                    }
                })
                .collect::<Vec<_>>()
                .join("; ")
        };
        if !allow_errors || envelope.error_code != 0 || !has_data {
            return Err(HistoryError::protocol(format!("{name} failed: {text}")));
        }
        tracing::warn!(graphql_method = name, error = %text, "ignoring GraphQL errors next to response data");
    } else if data.is_none() {
        return Err(HistoryError::protocol(format!(
            "{name} response is missing {field}"
        )));
    }
    if !has_data {
        return Ok(None);
    }
    serde_json::from_value(data.cloned().expect("has data"))
        .map(Some)
        .map_err(|e| HistoryError::protocol(format!("invalid {name} result: {e}")))
}
