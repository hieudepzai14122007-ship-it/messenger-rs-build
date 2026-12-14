// Ported from mautrix-meta's messagix (pkg/messagix: client.go LoadMessagesPage, configs.go
// setupConfigs, httpclient/, cookies/, useragent/, endpoints/), AGPL-3.0-or-later.
//
//! Cookies, the web HTTP client and the messages page load (MX `LoadMessagesPage`).
//!
//! See docs/HTTP.md for what is extracted from where.

// Library-style port: the app does not use every request helper and config field yet.
#![allow(dead_code)]

pub mod client;
pub mod config;
pub mod cookies;
pub mod endpoints;
pub mod error;
pub mod graphql;
mod html;
pub mod mercury;
mod parser;
pub mod useragent;

#[allow(unused_imports)]
pub use client::{ContentType, HttpClient, HttpResponse};
#[allow(unused_imports)]
pub use config::{
    CurrentUserInitialData, DgwWebConfig, MessengerWebInitData, MqttWebConfig, PageConfig,
    SiteData, SprinkleConfig, SyncParams, compute_jazoest,
};
#[allow(unused_imports)]
pub use cookies::{Cookies, Platform};
#[allow(unused_imports)]
pub use endpoints::Endpoints;
#[allow(unused_imports)]
pub use error::{HttpError, is_session_expired};
#[allow(unused_imports)]
pub use graphql::{GraphQlDoc, HttpQuery, LS_REQUEST_QUERY, LsRequestVariables};

use anyhow::anyhow;
use reqwest::Method;
use reqwest::header::{HeaderMap, HeaderValue};

use crate::proto::table::LsTable;

/// MX `LoadMessagesPage` (client.go:190) up to `Configs.Setup`: fetch the messages page, parse
/// its configs and decode the embedded Lightspeed data (`None` if the page had none, then the
/// caller syncs over GraphQL like MX setupConfigs). The config is also stored in `http` for
/// later GraphQL requests.
///
/// Expired or logged-out cookies give an error for which [`is_session_expired`] is true and
/// whose message starts with "session expired or not logged in, log in again".
pub async fn load_messages_page(
    http: &HttpClient,
) -> anyhow::Result<(PageConfig, Option<LsTable>)> {
    let cookies = http.cookies();
    if !cookies.is_logged_in() {
        return Err(
            HttpError::TokenInvalidated("the c_user or xs cookie is missing".into()).into(),
        );
    }
    let page = http.endpoints().messages.clone();
    let body = http.fetch_page_data(&page).await?;
    let html = String::from_utf8_lossy(&body);
    // MX Load (js_module_parser.go:117), messenger.com only: logged-out pages carry
    // "USER_ID":"0" (ErrUserIDIsZero). On facebook.com the ACCOUNT_ID check below catches it.
    if cookies.platform() == Platform::Messenger
        && !page.contains("login")
        && html.contains(r#""USER_ID":"0""#)
    {
        return Err(HttpError::TokenInvalidated("user id in initial data is zero".into()).into());
    }
    let mut parsed = parser::parse_page(&html, cookies.platform())
        .map_err(|e| anyhow!("failed to parse the messages page: {e:#}"))?;
    drop(html);

    let cfg = &parsed.config;
    if cfg.current_user.account_id.is_empty() {
        return Err(anyhow!(
            "failed to parse the messages page: CurrentUserInitialData not found (the page \
             format may have changed)"
        ));
    }
    // MX setupConfigs returns early when not authenticated; the connector then fails.
    if !cfg.is_authenticated() {
        return Err(HttpError::TokenInvalidated("the messages page is logged out".into()).into());
    }
    if let Some(uid) = cookies.user_id()
        && cfg.user_id != uid
    {
        // MX connector login.go: "logged-in account does not match cookies".
        return Err(anyhow!(
            "the logged-in account ({}) does not match the c_user cookie ({uid})",
            cfg.user_id
        ));
    }

    if parsed.config.version_id == 0 {
        tracing::warn!("version ID not found in index page");
        parsed.config.version_id = crawl_for_version(http, &parsed).await?;
    }

    parsed
        .config
        .setup(true, &parsed.dyn_bits, &parsed.csr_bits);

    let ls = decode_page_ls(&parsed.ls_payloads);
    if let Some(table) = &ls {
        // MX setupConfigs (configs.go:60): parent thread keys of the threads ranges.
        parsed.config.parent_thread_keys = table
            .ls_threads_ranges_query
            .iter()
            .map(|r| r.parent_thread_key)
            .collect();
    }
    tracing::debug!(
        user_id = parsed.config.user_id,
        version_id = parsed.config.version_id,
        ls_payloads = parsed.ls_payloads.len(),
        messenger_open_write = parsed.config.messenger_open_write,
        "messages page loaded"
    );
    http.set_page_config(parsed.config.clone());
    Ok((parsed.config, ls))
}

/// Decode the page's LS payloads into one table, like MX's shared `ModuleParser.LS`.
fn decode_page_ls(payloads: &[parser::LsPayload]) -> Option<LsTable> {
    if payloads.is_empty() {
        return None;
    }
    let mut table = LsTable::default();
    for p in payloads {
        crate::proto::lightspeed::decode_steps_into(&mut table, &p.steps, &p.deps);
    }
    Some(table)
}

/// MX Load (js_module_parser.go:160-199): when the page has no LS version, fetch the preloaded
/// JS files (`<link as="script">`, then `<script src="https://...">`) until one defines
/// `LSVersion`.
async fn crawl_for_version(http: &HttpClient, parsed: &parser::ParsedPage) -> anyhow::Result<i64> {
    let links = parsed
        .links
        .iter()
        .filter(|l| l.attributes.get("as").map(String::as_str) == Some("script"))
        .filter_map(|l| l.attributes.get("href"))
        .filter(|h| !h.is_empty());
    let scripts = parsed
        .scripts
        .iter()
        .filter_map(|s| s.attributes.get("src"))
        .filter(|h| h.starts_with("https://"));
    for href in links.chain(scripts) {
        if let Some(v) = crawl_javascript_file(http, href).await? {
            tracing::info!(ls_version = v, "found LSVersion in JS file");
            return Ok(v);
        }
    }
    Err(HttpError::VersionIdNotFound.into())
}

/// MX `crawlJavascriptFile`. MX sends no headers; we send the browser user agent.
async fn crawl_javascript_file(http: &HttpClient, href: &str) -> anyhow::Result<Option<i64>> {
    let mut headers = HeaderMap::new();
    headers.insert(
        reqwest::header::USER_AGENT,
        HeaderValue::from_static(useragent::USER_AGENT),
    );
    let resp = http
        .make_request(href, Method::GET, headers, None, ContentType::None)
        .await
        .map_err(|e| anyhow!("failed to crawl js file {href} ({e})"))?;
    Ok(parser::find_ls_version(&String::from_utf8_lossy(
        &resp.body,
    )))
}

#[cfg(test)]
mod tests;
