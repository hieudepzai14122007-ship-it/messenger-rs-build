//! Registering this app as an encrypted-chat device of the account ("ICDC"),
//! and refreshing the crypto auth token (CAT) that proves who we are to the
//! encrypted-chat servers.
//!
//! Ported from mautrix-meta (`pkg/messagix/e2ee-register.go`,
//! `e2ee-client.go`; AGPL-3.0-or-later).

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use reqwest::Method;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde::Deserialize;

use crate::proto::http::graphql::GraphQlDoc;
use crate::proto::http::useragent::USER_AGENT;
use crate::proto::http::{ContentType, HttpClient, HttpError};

/// Signal key type byte for Curve25519 ("DJB").
const DJB_TYPE: u8 = 5;

/// MX `GraphQLDocs["MAWCatQuery"]`: a fresh crypto auth token.
const CAT_QUERY: GraphQlDoc = GraphQlDoc {
    doc_id: "29559957360285299",
    friendly_name: "MAWCatQuery",
    jssesw: "1",
    ..GraphQlDoc::EMPTY
};

#[derive(Debug, thiserror::Error)]
pub enum RegisterError {
    /// The token is stale: refresh it and try again.
    #[error("the encrypted chat token was refused")]
    Unauthorized,
    #[error("device registration failed: {0}")]
    Failed(String),
}

/// The public keys the server hands to people who start a chat with this device.
pub struct DeviceKeys<'a> {
    pub registration_id: u32,
    pub identity_public: &'a [u8; 32],
    pub signed_pre_key_id: u32,
    pub signed_pre_key_public: &'a [u8; 32],
    pub signed_pre_key_signature: &'a [u8; 64],
    /// Random per install; the server keys the device on it.
    pub device_uuid: &'a str,
}

/// Who registers: the account and its current token.
pub struct Account<'a> {
    pub fbid: &'a str,
    pub cat: &'a str,
    pub app_id: i64,
}

/// The form fields, in MX's order. Numbers are base64 of their big-endian
/// bytes; the signed prekey id uses only its low three bytes.
pub fn registration_form(
    account: &Account<'_>,
    keys: &DeviceKeys<'_>,
) -> Vec<(&'static str, String)> {
    vec![
        ("fbid", account.fbid.to_owned()),
        ("fb_cat", account.cat.to_owned()),
        ("app_id", account.app_id.to_string()),
        ("device_id", keys.device_uuid.to_owned()),
        ("e_regid", B64.encode(keys.registration_id.to_be_bytes())),
        ("e_keytype", B64.encode([DJB_TYPE])),
        ("e_ident", B64.encode(keys.identity_public)),
        (
            "e_skey_id",
            B64.encode(&keys.signed_pre_key_id.to_be_bytes()[1..]),
        ),
        ("e_skey_val", B64.encode(keys.signed_pre_key_public)),
        ("e_skey_sig", B64.encode(keys.signed_pre_key_signature)),
    ]
}

#[derive(Debug, Deserialize)]
struct RegisterResponse {
    #[serde(default)]
    status: i64,
    #[serde(default)]
    wa_device_id: Option<u16>,
}

/// The device number the server gave us (our JID is `fbid.N@msgr`).
fn parse_response(body: &[u8]) -> Result<u16, RegisterError> {
    let resp: RegisterResponse = serde_json::from_slice(body)
        .map_err(|e| RegisterError::Failed(format!("unexpected response: {e}")))?;
    if resp.status != 200 {
        return Err(RegisterError::Failed(format!(
            "server status {}",
            resp.status
        )));
    }
    resp.wa_device_id
        .ok_or_else(|| RegisterError::Failed("no device id in the response".into()))
}

/// POST the keys to `icdc_register`. Registering the same `device_uuid` again
/// updates the keys and returns the same device number.
pub async fn register(
    http: &HttpClient,
    account: &Account<'_>,
    keys: &DeviceKeys<'_>,
) -> Result<u16, RegisterError> {
    let endpoints = http.endpoints();
    let body = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(registration_form(account, keys))
        .finish();

    let mut headers = HeaderMap::new();
    let mut set = |name: &'static str, value: &str| {
        if let Ok(v) = HeaderValue::from_str(value) {
            headers.insert(HeaderName::from_static(name), v);
        }
    };
    set(
        "content-type",
        "application/x-www-form-urlencoded; charset=UTF-8",
    );
    set("accept-language", "en-US,en;q=0.9");
    set("user-agent", USER_AGENT);
    set("sec-fetch-dest", "empty");
    set("sec-fetch-mode", "cors");
    set("sec-fetch-site", "cross-site");
    set("origin", &endpoints.base);
    set("referer", &format!("{}/", endpoints.messages));

    match http
        .make_request(
            &endpoints.icdc_register,
            Method::POST,
            headers,
            Some(body.into_bytes()),
            ContentType::None,
        )
        .await
    {
        Ok(resp) => parse_response(&resp.body),
        Err(HttpError::UnexpectedStatus(401)) => Err(RegisterError::Unauthorized),
        Err(e) => Err(RegisterError::Failed(e.to_string())),
    }
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct CatResponse {
    data: CatData,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct CatData {
    secure_message_over_wa_cat_query: CatToken,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct CatToken {
    encrypted_serialized_cat: String,
    expiration_time_in_seconds: i64,
}

/// The token from a `MAWCatQuery` response: `(token, expires at)`.
fn parse_cat(body: &[u8]) -> Result<(String, i64), RegisterError> {
    let resp: CatResponse = serde_json::from_slice(body)
        .map_err(|e| RegisterError::Failed(format!("unexpected token response: {e}")))?;
    let token = resp.data.secure_message_over_wa_cat_query;
    if token.encrypted_serialized_cat.is_empty() {
        return Err(RegisterError::Failed("no token in the response".into()));
    }
    Ok((
        token.encrypted_serialized_cat,
        token.expiration_time_in_seconds,
    ))
}

/// Ask for a new crypto auth token; returns it with its expiry (Unix seconds).
pub async fn refresh_cat(http: &HttpClient) -> Result<(String, i64), RegisterError> {
    let resp = http
        .make_graphql_request(&CAT_QUERY, &serde_json::json!({}))
        .await
        .map_err(|e| RegisterError::Failed(e.to_string()))?;
    parse_cat(&resp.body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn form_matches_the_web_client() {
        let keys = DeviceKeys {
            registration_id: 0x0102_0304,
            identity_public: &[0xaa; 32],
            signed_pre_key_id: 0x00ab_cdef,
            signed_pre_key_public: &[0xbb; 32],
            signed_pre_key_signature: &[0xcc; 64],
            device_uuid: "8f4d8c2e-0000-4000-8000-000000000001",
        };
        let account = Account {
            fbid: "100001",
            cat: "token",
            app_id: 2220391788200892,
        };
        let form = registration_form(&account, &keys);
        let get = |k: &str| form.iter().find(|(n, _)| *n == k).unwrap().1.clone();
        assert_eq!(get("fbid"), "100001");
        assert_eq!(get("app_id"), "2220391788200892");
        assert_eq!(get("e_regid"), "AQIDBA==");
        assert_eq!(get("e_keytype"), "BQ==");
        assert_eq!(get("e_skey_id"), "q83v");
        assert_eq!(B64.decode(get("e_ident")).unwrap(), [0xaa; 32]);
        assert_eq!(B64.decode(get("e_skey_sig")).unwrap(), [0xcc; 64]);
        assert_eq!(form.len(), 10);
    }

    #[test]
    fn registration_response() {
        let ok = br#"{"icdc_success":true,"product":"msgr","status":200,"type":"new","wa_device_id":12}"#;
        assert_eq!(parse_response(ok).unwrap(), 12);
        let bad = br#"{"status":400}"#;
        assert!(matches!(parse_response(bad), Err(RegisterError::Failed(_))));
        assert!(parse_response(b"<html>").is_err());
        assert!(parse_response(br#"{"status":200}"#).is_err());
    }

    #[test]
    fn cat_response() {
        let body = br#"{"data":{"secure_message_over_wa_cat_query":{"encrypted_serialized_cat":"abc","expiration_time_in_seconds":1800000000}},"extensions":{"is_final":true}}"#;
        assert_eq!(parse_cat(body).unwrap(), ("abc".into(), 1_800_000_000));
        assert!(parse_cat(br#"{"data":{}}"#).is_err());
    }
}
