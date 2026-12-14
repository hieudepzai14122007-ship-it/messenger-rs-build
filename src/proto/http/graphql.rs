// Ported from mautrix-meta's messagix (pkg/messagix/httpclient/graphql.go MakeGraphQLRequest /
// MakeLSRequest, http.go NewHTTPQuery, graphql/docs.go, graphql/responses.go), AGPL-3.0-or-later.

use std::collections::BTreeMap;

use anyhow::{Context, bail};
use reqwest::Method;
use reqwest::header::{HeaderName, HeaderValue};
use serde::Serialize;
use serde_json::Value;

use super::client::{ContentType, HttpClient, HttpResponse};
use super::error::HttpError;
use super::parser::dependencies_to_map;
use crate::proto::table::LsTable;

/// MX `graphql.GraphQLDoc`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GraphQlDoc {
    pub doc_id: &'static str,
    pub client_doc_id: &'static str,
    /// Empty means `RelayModern`.
    pub caller_class: &'static str,
    pub friendly_name: &'static str,
    /// One attempt only (MX `MakeRequestOnce`).
    pub no_retry: bool,
    /// Longer timeouts (MX `lsSyncClient`).
    pub slow_query: bool,
    /// Endpoint name, empty means `graphql`.
    pub endpoint_name: &'static str,
    /// `__jssesw`
    pub jssesw: &'static str,
}

impl GraphQlDoc {
    pub const EMPTY: GraphQlDoc = GraphQlDoc {
        doc_id: "",
        client_doc_id: "",
        caller_class: "",
        friendly_name: "",
        no_retry: false,
        slow_query: false,
        endpoint_name: "",
        jssesw: "",
    };
}

/// MX `GraphQLDocs["LSPlatformGraphQLLightspeedRequestQuery"]` (graphql/docs.go:63).
pub const LS_REQUEST_QUERY: GraphQlDoc = GraphQlDoc {
    doc_id: "9697184873702141",
    friendly_name: "LSPlatformGraphQLLightspeedRequestQuery",
    slow_query: true,
    ..GraphQlDoc::EMPTY
};

/// MX `AntiJSPrefix`.
pub const ANTI_JS_PREFIX: &[u8] = b"for (;;);";

/// Form body of web requests (MX `HTTPQuery` + go-querystring + `url.Values.Encode`): empty
/// values are omitted, keys are sorted, values are escaped like Go's `url.QueryEscape`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HttpQuery {
    values: BTreeMap<String, String>,
}

impl HttpQuery {
    pub fn set(&mut self, key: &str, value: impl Into<String>) {
        self.values.insert(key.to_owned(), value.into());
    }

    pub fn remove(&mut self, key: &str) {
        self.values.remove(key);
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }

    pub fn encode(&self) -> String {
        self.values
            .iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| format!("{}={}", go_query_escape(k), go_query_escape(v)))
            .collect::<Vec<_>>()
            .join("&")
    }
}

/// Go `url.QueryEscape`.
pub fn go_query_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn base36(mut n: u64) -> String {
    if n == 0 {
        return "0".to_owned();
    }
    let mut digits = Vec::new();
    while n > 0 {
        digits.push(char::from_digit((n % 36) as u32, 36).unwrap_or('0'));
        n /= 36;
    }
    digits.iter().rev().collect()
}

/// MX `graphql.LSPlatformGraphQLLightspeedVariables` (graphql/docs.go:338): the inner LS
/// request (`requestPayload`).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct LsRequestVariables {
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub database: i64,
    pub epoch_id: i64,
    #[serde(skip_serializing_if = "Value::is_null")]
    pub sync_params: Value,
    pub last_applied_cursor: Value,
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub version: i64,
}

fn is_zero_i64(v: &i64) -> bool {
    *v == 0
}

/// MX `graphql.LSPlatformGraphQLLightspeedRequestPayload` (graphql/docs.go:330).
#[derive(Debug, Clone, Serialize)]
struct LsRequestPayload {
    #[serde(rename = "deviceId", skip_serializing_if = "String::is_empty")]
    device_id: String,
    #[serde(rename = "includeChatVisibility")]
    include_chat_visibility: bool,
    #[serde(rename = "requestId")]
    request_id: i64,
    #[serde(rename = "requestPayload", skip_serializing_if = "String::is_empty")]
    request_payload: String,
    #[serde(rename = "requestType")]
    request_type: i64,
}

impl HttpClient {
    /// MX `NewHTTPQuery` (http.go:361): the common form fields of web GraphQL/ajax requests.
    /// Needs the config of `load_messages_page`.
    pub fn new_http_query(&self) -> anyhow::Result<HttpQuery> {
        let cfg = self
            .page_config()
            .context("the messages page must be loaded before GraphQL requests")?;
        let req = self.next_graphql_request();
        let site = &cfg.site;
        let mut q = HttpQuery::default();
        q.set("__user", cfg.current_user.user_id.clone());
        q.set("__a", "1");
        q.set("__req", base36(req));
        q.set("__hs", site.haste_session.clone());
        q.set("dpr", cfg.dpr());
        q.set("__ccg", cfg.connection_class.clone());
        q.set("__rev", site.spin_r.to_string());
        q.set("__s", cfg.web_session_id.clone());
        q.set("__hsi", site.hsi.clone());
        q.set("__dyn", cfg.dyn_bitmap.clone());
        q.set("__csr", cfg.csr_bitmap.clone());
        q.set("__comet_req", cfg.comet_req.clone());
        q.set("fb_dtsg", cfg.fb_dtsg.clone());
        q.set("jazoest", cfg.jazoest.clone());
        q.set("lsd", cfg.lsd.clone());
        q.set("__spin_r", site.spin_r.to_string());
        q.set("__spin_b", site.spin_b.clone());
        q.set("__spin_t", site.spin_t.to_string());
        q.set("__aaid", "0");
        Ok(q)
    }

    /// MX `MakeGraphQLRequest` (graphql.go:192). The returned body has the `for (;;);` prefix
    /// removed. Cookies are updated from the response.
    pub async fn make_graphql_request<V: Serialize + ?Sized>(
        &self,
        doc: &GraphQlDoc,
        variables: &V,
    ) -> anyhow::Result<HttpResponse> {
        let vars = serde_json::to_string(variables)
            .context("failed to marshal graphql variables to json string")?;
        let mut q = self.new_http_query()?;
        q.set(
            "fb_api_caller_class",
            if doc.caller_class.is_empty() {
                "RelayModern"
            } else {
                doc.caller_class
            },
        );
        q.set("fb_api_req_friendly_name", doc.friendly_name);
        q.set("variables", vars);
        q.set("server_timestamps", "true");
        q.set("doc_id", doc.doc_id);
        if !doc.client_doc_id.is_empty() {
            q.set("client_doc_id", doc.client_doc_id);
            q.remove("doc_id");
        }
        q.set("__jssesw", doc.jssesw);
        let body = q.encode().into_bytes();

        let endpoints = self.endpoints();
        let mut headers = self.build_headers(true, false);
        let mut set = |name: &'static str, value: &str| {
            if let Ok(v) = HeaderValue::from_str(value) {
                headers.insert(HeaderName::from_static(name), v);
            }
        };
        set("x-fb-friendly-name", doc.friendly_name);
        set("sec-fetch-dest", "empty");
        set("sec-fetch-mode", "cors");
        set("sec-fetch-site", "same-origin");
        set("origin", &endpoints.base);
        // MX appends "/" to the messages URL (on messenger.com this gives ".com//").
        set("referer", &format!("{}/", endpoints.messages));

        let name = if doc.endpoint_name.is_empty() {
            "graphql"
        } else {
            doc.endpoint_name
        };
        let url = endpoints
            .get(name)
            .with_context(|| format!("unknown endpoint {name}"))?
            .to_owned();
        let result = if doc.no_retry {
            self.make_request_once(&url, Method::POST, headers, Some(body), ContentType::Form)
                .await
        } else {
            self.request_with_retries(
                doc.slow_query,
                &url,
                Method::POST,
                headers,
                Some(body),
                ContentType::Form,
            )
            .await
            .map_err(|f| f.error)
        };
        let mut resp = result?;
        self.update_cookies(&resp.headers);
        if resp.body.starts_with(ANTI_JS_PREFIX) {
            resp.body.drain(..ANTI_JS_PREFIX.len());
        }
        Ok(resp)
    }

    /// MX `MakeLSRequest` (graphql.go:255): run a Lightspeed request over GraphQL and decode
    /// the returned steps. `variables` is usually [`LsRequestVariables`].
    pub async fn make_ls_request<T: Serialize + ?Sized>(
        &self,
        variables: &T,
        request_type: i64,
    ) -> anyhow::Result<LsTable> {
        let request_payload = serde_json::to_string(variables)?;
        let device_id = self
            .page_config()
            .map(|c| c.mqtt_device_id.clone())
            .unwrap_or_default();
        let payload = LsRequestPayload {
            device_id,
            include_chat_visibility: false,
            request_id: self.next_ls_request(),
            request_payload,
            request_type,
        };
        let resp = self
            .make_graphql_request(&LS_REQUEST_QUERY, &payload)
            .await?;
        decode_ls_response(&resp.body)
    }
}

/// Parse an `LSPlatformGraphQLLightspeedRequestQuery` response body and decode its payload.
pub(crate) fn decode_ls_response(body: &[u8]) -> anyhow::Result<LsTable> {
    let v: Value = serde_json::from_slice(body).context(
        "failed to unmarshal LSRequest response bytes into LSPlatformGraphQLLightspeedRequestQuery",
    )?;
    let code = v.get("error").and_then(Value::as_i64).unwrap_or(0);
    let data = v.get("data").filter(|d| !d.is_null());
    let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
    if code != 0 {
        tracing::warn!(error_code = code, summary = %text("errorSummary"),
            "GraphQL error in lightspeed request");
        if data.is_none() {
            return Err(HttpError::Api {
                code,
                summary: text("errorSummary"),
                description: text("errorDescription"),
                redirect_to: text("redirectTo"),
            }
            .into());
        }
    }
    let Some(data) = data else {
        bail!("graphql request didn't return data");
    };
    let request = data
        .get("lightspeed_web_request_for_igd")
        .filter(|r| !r.is_null())
        .or_else(|| {
            data.get("viewer")
                .and_then(|v| v.get("lightspeed_web_request"))
                .filter(|r| !r.is_null())
        });
    let Some(request) = request else {
        if let Some(errors) = v
            .get("errors")
            .and_then(Value::as_array)
            .filter(|e| !e.is_empty())
        {
            bail!("{}", graphql_errors_message(errors));
        }
        bail!("graphql request didn't return LS data");
    };
    let payload = request.get("payload").and_then(Value::as_str).unwrap_or("");
    let ls = crate::proto::lightspeed::LightSpeedData::parse(payload).context(
        "failed to unmarshal LSRequest lightspeed payload into lightspeed.LightSpeedData",
    )?;
    let deps = dependencies_to_map(request.get("dependencies"));
    Ok(crate::proto::lightspeed::decode_steps(&ls.steps, &deps))
}

/// MX `GraphQLError.Error()` joined like `errors.Join`.
fn graphql_errors_message(errors: &[Value]) -> String {
    errors
        .iter()
        .map(|e| {
            let s = |k: &str| e.get(k).and_then(Value::as_str).unwrap_or("");
            let mut message = s("message").to_owned();
            if !s("summary").is_empty() || !s("description").is_empty() {
                message = format!("{} - {}", s("summary"), s("description"));
            }
            let path: Vec<String> = e
                .get("path")
                .and_then(Value::as_array)
                .map(|p| {
                    p.iter()
                        .map(|x| x.as_str().map_or_else(|| x.to_string(), str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            format!("graphql error at {}: {message}", path.join("."))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::http::config::{PageConfig, SiteData};
    use crate::proto::http::cookies::Cookies;

    #[test]
    fn query_escape_like_go() {
        assert_eq!(go_query_escape("a b+c/d:e~f*g"), "a+b%2Bc%2Fd%3Ae~f%2Ag");
        assert_eq!(go_query_escape("{\"x\":1}"), "%7B%22x%22%3A1%7D");
        assert_eq!(go_query_escape("é"), "%C3%A9");
        assert_eq!(base36(2), "2");
        assert_eq!(base36(36), "10");
        assert_eq!(base36(71), "1z");
    }

    #[test]
    fn http_query_from_config() {
        let c = HttpClient::new(Cookies::parse("c_user=100012345678901; xs=x").unwrap()).unwrap();
        assert!(c.new_http_query().is_err());
        let mut pc = PageConfig {
            lsd: "AdLsd".into(),
            fb_dtsg: "NAc:1".into(),
            jazoest: "25000".into(),
            comet_req: "15".into(),
            web_session_id: "a:b:c".into(),
            connection_class: "EXCELLENT".into(),
            dyn_bitmap: "7xe".into(),
            site: SiteData {
                spin_r: 1058881863,
                spin_b: "trunk".into(),
                spin_t: 1797212341,
                haste_session: "20801.HYP".into(),
                hsi: "771".into(),
                pr: 1.0,
                ..Default::default()
            },
            ..Default::default()
        };
        pc.current_user.user_id = "100012345678901".into();
        c.set_page_config(pc);
        let q = c.new_http_query().unwrap();
        assert_eq!(
            q.encode(),
            "__a=1&__aaid=0&__ccg=EXCELLENT&__comet_req=15&__dyn=7xe&__hs=20801.HYP&__hsi=771\
             &__req=2&__rev=1058881863&__s=a%3Ab%3Ac&__spin_b=trunk&__spin_r=1058881863\
             &__spin_t=1797212341&__user=100012345678901&dpr=1&fb_dtsg=NAc%3A1&jazoest=25000\
             &lsd=AdLsd"
        );
        assert_eq!(c.new_http_query().unwrap().get("__req"), Some("3"));
    }

    #[test]
    fn ls_variables_json() {
        let v = LsRequestVariables {
            database: 1,
            epoch_id: 7,
            sync_params: Value::String("{}".into()),
            last_applied_cursor: Value::Null,
            version: 0,
        };
        assert_eq!(
            serde_json::to_string(&v).unwrap(),
            r#"{"database":1,"epoch_id":7,"sync_params":"{}","last_applied_cursor":null}"#
        );
        let p = LsRequestPayload {
            device_id: "dev".into(),
            include_chat_visibility: false,
            request_id: 0,
            request_payload: "{}".into(),
            request_type: 1,
        };
        assert_eq!(
            serde_json::to_string(&p).unwrap(),
            r#"{"deviceId":"dev","includeChatVisibility":false,"requestId":0,"requestPayload":"{}","requestType":1}"#
        );
    }

    #[test]
    fn ls_response_decoding() {
        let payload = serde_json::json!({"name": "x", "step": [1, [5, "executeFirstBlockForSyncTransaction", 1]]}).to_string();
        let body = serde_json::json!({"data": {"viewer": {"lightspeed_web_request": {
            "payload": payload, "dependencies": [], "target": "x"}}}, "extensions": {}});
        assert!(decode_ls_response(body.to_string().as_bytes()).is_ok());
        let err = decode_ls_response(
            br#"{"error":1357001,"errorSummary":"Please log in","errorDescription":"d"}"#,
        )
        .unwrap_err();
        assert!(crate::proto::http::is_session_expired(&err), "{err:#}");
        let err = decode_ls_response(
            br#"{"data":{"viewer":{}},"errors":[{"message":"boom","path":["a",1]}]}"#,
        )
        .unwrap_err();
        assert_eq!(err.to_string(), "graphql error at a.1: boom");
        assert!(decode_ls_response(br#"{"data":null}"#).is_err());
        assert!(decode_ls_response(b"<html>").is_err());
    }
}
