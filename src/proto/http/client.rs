// Ported from mautrix-meta's messagix (pkg/messagix/httpclient/http.go), AGPL-3.0-or-later.
//
// Differences from MX: no Chrome TLS fingerprint (MX uses imroc/req ImpersonateChrome; here
// rustls via reqwest, trusting the OS certificate store), no proxy rotation, and redirects are
// followed by hand so MX's `checkHTTPRedirect` rules and Go's header copying can be applied.

use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use reqwest::header::{self, HeaderMap, HeaderName, HeaderValue};
use reqwest::{Method, StatusCode};
use url::Url;

use super::config::PageConfig;
use super::cookies::Cookies;
use super::endpoints::Endpoints;
use super::error::HttpError;
use super::useragent;

/// MX `MaxHTTPRetries`.
pub const MAX_HTTP_RETRIES: u32 = 5;
/// MX `SetConfig`: global timeout 60 s, response header timeout 20 s.
const GLOBAL_TIMEOUT: Duration = Duration::from_secs(60);
const HEADER_TIMEOUT: Duration = Duration::from_secs(20);
/// MX `LightspeedSyncTimeout` / `LightspeedSyncHeaderTimeout` (GraphQL docs with SlowQuery).
const LS_SYNC_TIMEOUT: Duration = Duration::from_secs(90);
const LS_SYNC_HEADER_TIMEOUT: Duration = Duration::from_secs(60);
/// MX `MediaUploadTimeout`: total and per-read limit of a media upload.
const MEDIA_UPLOAD_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// MX `checkHTTPRedirect`: `len(via) > 5` fails.
const MAX_REDIRECTS: usize = 5;

/// MX `types.ContentType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentType {
    None,
    Json,
    Form,
}

impl ContentType {
    fn header(self) -> Option<&'static str> {
        match self {
            ContentType::None => None,
            ContentType::Json => Some("application/json"),
            ContentType::Form => Some("application/x-www-form-urlencoded"),
        }
    }
}

/// A fully read HTTP response.
#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
    /// Final URL after redirects.
    pub url: String,
}

/// An error, plus the response that caused it when there was one (MX returns both).
pub(crate) struct Failure {
    pub error: HttpError,
    pub response: Option<HttpResponse>,
}

impl Failure {
    fn new(error: HttpError) -> Self {
        Failure {
            error,
            response: None,
        }
    }
}

/// HTTP client of one account (MX `httpclient.HTTPClient`). Cheap to clone; all clones share
/// the cookie jar, which is updated from `Set-Cookie` headers of page and GraphQL responses.
#[derive(Clone)]
pub struct HttpClient {
    inner: Arc<Inner>,
}

struct Inner {
    http: reqwest::Client,
    ls_sync_http: reqwest::Client,
    upload_http: reqwest::Client,
    endpoints: Endpoints,
    cookies: Mutex<Cookies>,
    config: RwLock<Option<Arc<PageConfig>>>,
    /// MX `graphQLRequests` (starts at 1, incremented before use for `__req`).
    graphql_requests: AtomicU64,
    /// MX `lsRequests` (LS GraphQL `requestId`).
    ls_requests: AtomicI64,
}

fn build_reqwest(timeout: Duration, read_timeout: Duration) -> anyhow::Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(timeout)
        .read_timeout(read_timeout)
        .connect_timeout(HEADER_TIMEOUT)
        .build()?)
}

impl HttpClient {
    /// Create a client for the cookies' platform. Does no network I/O.
    pub fn new(cookies: Cookies) -> anyhow::Result<Self> {
        Ok(HttpClient {
            inner: Arc::new(Inner {
                http: build_reqwest(GLOBAL_TIMEOUT, HEADER_TIMEOUT)?,
                ls_sync_http: build_reqwest(LS_SYNC_TIMEOUT, LS_SYNC_HEADER_TIMEOUT)?,
                upload_http: build_reqwest(MEDIA_UPLOAD_TIMEOUT, MEDIA_UPLOAD_TIMEOUT)?,
                endpoints: Endpoints::for_platform(cookies.platform()),
                cookies: Mutex::new(cookies),
                config: RwLock::new(None),
                graphql_requests: AtomicU64::new(1),
                ls_requests: AtomicI64::new(0),
            }),
        })
    }

    /// MX `uploadClient`: long timeouts for media uploads.
    pub(crate) fn upload_http(&self) -> &reqwest::Client {
        &self.inner.upload_http
    }

    /// Current cookies (refreshed from `Set-Cookie` headers). Persist them after requests.
    pub fn cookies(&self) -> Cookies {
        self.inner
            .cookies
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn platform(&self) -> super::cookies::Platform {
        self.cookies_ref(|c| c.platform())
    }

    fn cookies_ref<T>(&self, f: impl FnOnce(&Cookies) -> T) -> T {
        f(&self.inner.cookies.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// MX endpoints of the cookies' platform.
    pub fn endpoints(&self) -> &Endpoints {
        &self.inner.endpoints
    }

    pub fn user_agent(&self) -> &str {
        useragent::USER_AGENT
    }

    /// The config of the last `load_messages_page`, used by GraphQL requests and `x-fb-lsd`.
    pub fn page_config(&self) -> Option<Arc<PageConfig>> {
        self.inner
            .config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Install a config, e.g. one restored from a cache (MX `SetConfigs`).
    pub fn set_page_config(&self, config: PageConfig) {
        *self.inner.config.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(config));
    }

    pub(crate) fn next_graphql_request(&self) -> u64 {
        self.inner.graphql_requests.fetch_add(1, Ordering::Relaxed) + 1
    }

    pub(crate) fn next_ls_request(&self) -> i64 {
        self.inner.ls_requests.fetch_add(1, Ordering::Relaxed)
    }

    /// MX `UpdateFromResponse`: apply the `Set-Cookie` headers of a response.
    pub fn update_cookies(&self, headers: &HeaderMap) {
        let lines: Vec<&str> = headers
            .get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .collect();
        if lines.is_empty() {
            return;
        }
        self.inner
            .cookies
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .update_from_set_cookies(lines);
    }

    /// MX `BuildHeaders` (http.go:709). `is_sec_fetch_document` selects the navigation headers
    /// (page loads) instead of the XHR ones (`x-fb-lsd`). Headers are inserted in Chrome's order.
    pub fn build_headers(&self, with_cookies: bool, is_sec_fetch_document: bool) -> HeaderMap {
        let mut h = HeaderMap::new();
        let cookies = self.cookies();
        let mut set = |name: &'static str, value: &str| match HeaderValue::from_str(value) {
            Ok(v) => {
                h.insert(HeaderName::from_static(name), v);
            }
            Err(_) => tracing::warn!(header = name, "skipping header with an invalid value"),
        };
        set("dpr", useragent::DPR);
        if with_cookies {
            set("viewport-width", &cookies.viewports().0);
        }
        set("sec-ch-ua", useragent::SEC_CH_USER_AGENT);
        set("sec-ch-ua-mobile", useragent::SEC_CH_MOBILE);
        set("sec-ch-ua-platform", useragent::SEC_CH_PLATFORM);
        set(
            "sec-ch-ua-platform-version",
            useragent::SEC_CH_PLATFORM_VERSION,
        );
        set("sec-ch-ua-model", useragent::SEC_CH_MODEL);
        set(
            "sec-ch-ua-full-version-list",
            useragent::SEC_CH_FULL_VERSION_LIST,
        );
        set(
            "sec-ch-prefers-color-scheme",
            useragent::SEC_CH_PREFERS_COLOR_SCHEME,
        );
        if is_sec_fetch_document {
            set("upgrade-insecure-requests", "1");
        }
        set("user-agent", useragent::USER_AGENT);
        if is_sec_fetch_document {
            set(
                "accept",
                "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,\
                 image/apng,*/*;q=0.8,application/signed-exchange;v=b3;q=0.7",
            );
        } else {
            set("accept", "*/*");
            // MX addFacebookHeaders
            if let Some(cfg) = self.page_config().filter(|c| !c.lsd.is_empty()) {
                set("x-fb-lsd", &cfg.lsd);
            }
        }
        if with_cookies {
            set("x-asbd-id", useragent::ASBD_ID);
        }
        if is_sec_fetch_document {
            // MX: "header is required, otherwise they dont send the csr bitmap data"
            set("sec-fetch-site", "none");
            set("sec-fetch-mode", "navigate");
            set("sec-fetch-user", "?1");
            set("sec-fetch-dest", "document");
        }
        set("accept-language", "en-US,en;q=0.9");
        if with_cookies {
            let cookie = cookies.header();
            if !cookie.is_empty() {
                set("cookie", &cookie);
            }
        }
        h
    }

    /// MX `MakeRequest`: with retries (5xx and network errors, backoff 3 s * attempt).
    pub async fn make_request(
        &self,
        url: &str,
        method: Method,
        headers: HeaderMap,
        body: Option<Vec<u8>>,
        content_type: ContentType,
    ) -> Result<HttpResponse, HttpError> {
        self.request_with_retries(false, url, method, headers, body, content_type)
            .await
            .map_err(|f| f.error)
    }

    /// MX `MakeRequestOnce`: one attempt, redirects followed.
    pub async fn make_request_once(
        &self,
        url: &str,
        method: Method,
        headers: HeaderMap,
        body: Option<Vec<u8>>,
        content_type: ContentType,
    ) -> Result<HttpResponse, HttpError> {
        let req = Request::new(url, method, headers, body, content_type);
        self.request_once(&self.inner.http, &req, true)
            .await
            .map_err(|f| f.error)
    }

    /// MX `MakeRequestOnceNoRedirect`: returns the first response, redirect or not.
    pub async fn make_request_once_no_redirect(
        &self,
        url: &str,
        method: Method,
        headers: HeaderMap,
        body: Option<Vec<u8>>,
        content_type: ContentType,
    ) -> Result<HttpResponse, HttpError> {
        let req = Request::new(url, method, headers, body, content_type);
        self.request_once(&self.inner.http, &req, false)
            .await
            .map_err(|f| f.error)
    }

    /// MX `fetchPageData` (http.go:686): GET a page with document headers, update cookies.
    pub(crate) async fn fetch_page_data(&self, url: &str) -> Result<Vec<u8>, HttpError> {
        let headers = self.build_headers(true, true);
        tracing::debug!(url, cookie_names = ?self.cookies_ref(Cookies::names), "loading page");
        match self
            .request_with_retries(false, url, Method::GET, headers, None, ContentType::None)
            .await
        {
            Ok(resp) => {
                self.update_cookies(&resp.headers);
                Ok(resp.body)
            }
            Err(f) => {
                let mut error = f.error;
                if let Some(resp) = &f.response {
                    self.update_cookies(&resp.headers);
                    let is_unexpected = match &error {
                        HttpError::UnexpectedStatus(_) => true,
                        HttpError::MaxRetriesReached(inner) => {
                            matches!(**inner, HttpError::UnexpectedStatus(_))
                        }
                        _ => false,
                    };
                    if is_unexpected && resp.status == StatusCode::INTERNAL_SERVER_ERROR {
                        error = HttpError::PageInternalServerError;
                    }
                }
                Err(error)
            }
        }
    }

    /// MX `makeRequest` (http.go:554): the retry loop.
    pub(crate) async fn request_with_retries(
        &self,
        slow: bool,
        url: &str,
        method: Method,
        headers: HeaderMap,
        body: Option<Vec<u8>>,
        content_type: ContentType,
    ) -> Result<HttpResponse, Failure> {
        let client = if slow {
            &self.inner.ls_sync_http
        } else {
            &self.inner.http
        };
        let req = Request::new(url, method, headers, body, content_type);
        let log_url = redact_url(url);
        let mut attempts: u32 = 0;
        loop {
            attempts += 1;
            let start = Instant::now();
            let result = self.request_once(client, &req, true).await;
            let duration = start.elapsed();
            let f = match result {
                Ok(resp) => {
                    tracing::debug!(url = %log_url, method = %req.method, ?duration,
                        status = resp.status.as_u16(), "request successful");
                    return Ok(resp);
                }
                Err(f) => f,
            };
            let status = f.response.as_ref().map(|r| r.status.as_u16());
            if attempts > MAX_HTTP_RETRIES {
                tracing::error!(url = %log_url, method = %req.method, error = %f.error,
                    "request failed, giving up");
                return Err(Failure {
                    error: HttpError::MaxRetriesReached(Box::new(f.error)),
                    response: f.response,
                });
            }
            if f.error.is_permanent() || status.is_some_and(|s| s < 500 && s != 429) {
                tracing::warn!(url = %log_url, method = %req.method, error = %f.error,
                    "request failed, cannot be retried");
                return Err(f);
            }
            let mut backoff = Duration::from_secs(3 * u64::from(attempts));
            if status == Some(429) {
                backoff *= 2;
            }
            tracing::warn!(url = %log_url, method = %req.method, error = %f.error, ?backoff,
                "request failed, retrying");
            tokio::time::sleep(backoff).await;
        }
    }

    /// MX `makeRequestOnce` (http.go:638), following redirects like Go's `http.Client` with
    /// MX's `CheckRedirect`.
    async fn request_once(
        &self,
        client: &reqwest::Client,
        req: &Request,
        follow_redirects: bool,
    ) -> Result<HttpResponse, Failure> {
        let initial = Url::parse(&req.url)
            .map_err(|e| Failure::new(HttpError::RequestFailed(format!("invalid URL: {e}"))))?;
        let mut url = initial.clone();
        let mut method = req.method.clone();
        let mut body = req.body.clone();
        let mut headers = req.headers.clone();
        if let Some(ct) = req.content_type.header() {
            headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
        }
        let explicit_referer = headers.contains_key(header::REFERER);
        let mut via = 0usize;
        loop {
            let mut rb = client
                .request(method.clone(), url.clone())
                .headers(headers.clone());
            if let Some(b) = &body {
                rb = rb.body(b.clone());
            }
            let resp = rb
                .send()
                .await
                .map_err(|e| Failure::new(HttpError::RequestFailed(describe_reqwest_error(e))))?;
            let status = resp.status();
            let location = resp
                .headers()
                .get(header::LOCATION)
                .and_then(|l| l.to_str().ok())
                .map(str::to_owned);
            let is_redirect = matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308);
            if follow_redirects
                && is_redirect
                && let Some(location) = location
            {
                let next = url.join(&location).map_err(|e| {
                    Failure::new(HttpError::RequestFailed(format!(
                        "failed to parse Location header: {e}"
                    )))
                })?;
                via += 1;
                let meta = HttpResponse {
                    status,
                    headers: resp.headers().clone(),
                    body: Vec::new(),
                    url: url.to_string(),
                };
                if let Err(error) = check_redirect(&next, via, &meta.headers) {
                    // MX keeps the response of challenge/checkpoint redirects for its cookies.
                    let keep = matches!(
                        error,
                        HttpError::ChallengeRequired { .. } | HttpError::CheckpointRequired { .. }
                    );
                    return Err(Failure {
                        error,
                        response: keep.then_some(meta),
                    });
                }
                // Go redirectBehavior: 301/302/303 turn into GET without body.
                if matches!(status.as_u16(), 301..=303) && method != Method::HEAD {
                    method = Method::GET;
                    body = None;
                    headers.remove(header::CONTENT_TYPE);
                    headers.remove(header::CONTENT_LENGTH);
                }
                // Go shouldCopyHeaderOnRedirect, except that the Cookie header also follows
                // www.<x> <-> web.<x> <-> m.<x> (Facebook sends www to web by region).
                let (d, i) = (
                    next.host_str().unwrap_or(""),
                    initial.host_str().unwrap_or(""),
                );
                if !is_domain_or_subdomain(d, i) {
                    for h in [header::AUTHORIZATION, header::WWW_AUTHENTICATE] {
                        headers.remove(h);
                    }
                    if !same_site_sibling(d, i) {
                        headers.remove(header::COOKIE);
                    }
                }
                // Go refererForURL
                if !explicit_referer {
                    if url.scheme() == "https" && next.scheme() == "http" {
                        headers.remove(header::REFERER);
                    } else {
                        let mut r = url.clone();
                        let _ = r.set_username("");
                        let _ = r.set_password(None);
                        if let Ok(v) = HeaderValue::from_str(r.as_str()) {
                            headers.insert(header::REFERER, v);
                        }
                    }
                }
                url = next;
                continue;
            }
            let resp_headers = resp.headers().clone();
            let final_url = resp.url().to_string();
            let bytes = resp.bytes().await;
            let response = |body: Vec<u8>| HttpResponse {
                status,
                headers: resp_headers.clone(),
                body,
                url: final_url.clone(),
            };
            if status == StatusCode::TOO_MANY_REQUESTS {
                return Err(Failure {
                    error: HttpError::RateLimited,
                    response: Some(response(bytes.map(|b| b.to_vec()).unwrap_or_default())),
                });
            }
            let body = match bytes {
                Ok(b) => b.to_vec(),
                Err(e) => {
                    return Err(Failure {
                        error: HttpError::ResponseReadFailed(describe_reqwest_error(e)),
                        response: Some(response(Vec::new())),
                    });
                }
            };
            if status.as_u16() >= 400 {
                return Err(Failure {
                    error: HttpError::UnexpectedStatus(status.as_u16()),
                    response: Some(response(body)),
                });
            }
            return Ok(response(body));
        }
    }
}

struct Request {
    url: String,
    method: Method,
    headers: HeaderMap,
    body: Option<Vec<u8>>,
    content_type: ContentType,
}

impl Request {
    fn new(
        url: &str,
        method: Method,
        headers: HeaderMap,
        body: Option<Vec<u8>>,
        content_type: ContentType,
    ) -> Self {
        Request {
            url: url.to_owned(),
            method,
            headers,
            body,
            content_type,
        }
    }
}

/// MX `accountVerificationPath` (http.go:466).
pub(crate) fn account_verification_path(path: &str) -> (bool, bool) {
    let path = format!("/{}/", path.trim_matches('/'));
    let challenge = path.contains("/challenge/")
        || path.contains("/auth_platform/")
        || path == "/accounts/scraping_warning/"
        || path == "/accounts/update_risky_contactpoint/";
    (challenge, path.contains("/checkpoint/"))
}

/// MX `checkHTTPRedirect` (http.go:485). `via` is the number of requests made so far.
pub(crate) fn check_redirect(next: &Url, via: usize, headers: &HeaderMap) -> Result<(), HttpError> {
    if via > MAX_REDIRECTS {
        return Err(HttpError::TooManyRedirects);
    }
    // The session cookies follow a redirect to the same site: never in clear text.
    if next.scheme() != "https" {
        return Err(HttpError::RequestFailed(format!(
            "refused a redirect to a non-https address ({})",
            next.scheme()
        )));
    }
    let path = next.path();
    let (challenge, checkpoint) = account_verification_path(path);
    let host = next.host_str().unwrap_or("");
    if !host.ends_with("fbcdn.net") {
        // Query strings can carry tokens: log host and path only.
        tracing::debug!(
            host,
            path = if challenge || checkpoint {
                "account_verification"
            } else {
                path
            },
            "HTTP request was redirected"
        );
    }
    let url = next.to_string();
    if challenge {
        return Err(HttpError::ChallengeRequired { url });
    }
    if path == "/accounts/suspended/" {
        return Err(HttpError::AccountSuspended { url });
    }
    if path == "/consent/" || path == "/terms/unblock/" || path.starts_with("/privacy/consent/") {
        return Err(HttpError::ConsentRequired { url });
    }
    if checkpoint {
        return Err(HttpError::CheckpointRequired { url });
    }
    for line in headers
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
    {
        if let Some(c) = super::cookies::SetCookie::parse(line)
            && (c.name == "xs" || c.name == "sessionid")
            && c.max_age < 0
        {
            return Err(HttpError::TokenInvalidated(format!(
                "{} cookie was deleted",
                c.name
            )));
        }
    }
    if path == "/login.php" {
        return Err(HttpError::TokenInvalidated(format!(
            "redirected to {}{}",
            host, path
        )));
    }
    Ok(())
}

/// Go `isDomainOrSubdomain`.
fn is_domain_or_subdomain(sub: &str, parent: &str) -> bool {
    sub == parent
        || (sub.len() > parent.len()
            && sub.ends_with(parent)
            && sub.as_bytes()[sub.len() - parent.len() - 1] == b'.')
}

/// `www.x.com`, `web.x.com`, `m.x.com` and `x.com` count as one site.
fn same_site_sibling(a: &str, b: &str) -> bool {
    let base = |h: &str| {
        ["www.", "web.", "m."]
            .iter()
            .find_map(|p| h.strip_prefix(p))
            .unwrap_or(h)
            .to_owned()
    };
    !a.is_empty() && base(a) == base(b)
}

fn redact_url(url: &str) -> String {
    url.split(['?', '#']).next().unwrap_or("").to_owned()
}

/// The error text without the address: its query can hold tokens.
pub(crate) fn describe_reqwest_error(e: reqwest::Error) -> String {
    let e = e.without_url();
    let mut msg = e.to_string();
    let mut source = std::error::Error::source(&e);
    while let Some(s) = source {
        msg.push_str(": ");
        msg.push_str(&s.to_string());
        source = s.source();
    }
    msg
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::http::cookies::Platform;

    fn client() -> HttpClient {
        let c = Cookies::parse("c_user=100012345678901; xs=12%3Aabc; datr=d; wd=1280x720").unwrap();
        HttpClient::new(c).unwrap()
    }

    #[test]
    fn document_headers() {
        let h = client().build_headers(true, true);
        let get = |n: &str| h.get(n).and_then(|v| v.to_str().ok()).unwrap_or("<none>");
        assert_eq!(get("sec-fetch-dest"), "document");
        assert_eq!(get("sec-fetch-mode"), "navigate");
        assert_eq!(get("sec-fetch-site"), "none");
        assert_eq!(get("sec-fetch-user"), "?1");
        assert_eq!(get("upgrade-insecure-requests"), "1");
        assert!(get("accept").starts_with("text/html,application/xhtml+xml"));
        assert_eq!(get("user-agent"), useragent::USER_AGENT);
        assert_eq!(get("sec-ch-ua"), useragent::SEC_CH_USER_AGENT);
        assert_eq!(get("sec-ch-ua-platform"), "\"Linux\"");
        assert_eq!(get("sec-ch-prefers-color-scheme"), "light");
        assert_eq!(get("dpr"), "1");
        assert_eq!(get("viewport-width"), "1280");
        assert_eq!(get("x-asbd-id"), "359341");
        assert_eq!(get("accept-language"), "en-US,en;q=0.9");
        assert_eq!(
            get("cookie"),
            "c_user=100012345678901; xs=12%3Aabc; datr=d; wd=1280x720"
        );
        assert!(h.get("x-fb-lsd").is_none());
        // Chrome order: client hints first, cookie last
        let names: Vec<&str> = h.keys().map(|k| k.as_str()).collect();
        assert_eq!(names.first(), Some(&"dpr"));
        assert_eq!(names.last(), Some(&"cookie"));
    }

    #[test]
    fn xhr_headers() {
        let c = client();
        let h = c.build_headers(false, false);
        assert_eq!(h.get("accept").unwrap(), "*/*");
        assert!(h.get("cookie").is_none() && h.get("sec-fetch-dest").is_none());
        assert!(h.get("x-fb-lsd").is_none());
        c.set_page_config(PageConfig {
            lsd: "AdLsd".into(),
            ..Default::default()
        });
        let h = c.build_headers(true, false);
        assert_eq!(h.get("x-fb-lsd").unwrap(), "AdLsd");
        assert_eq!(h.get("viewport-width").unwrap(), "1280");
    }

    #[test]
    fn client_basics() {
        let c = client();
        assert_eq!(c.platform(), Platform::Facebook);
        assert_eq!(c.endpoints().messages, "https://www.facebook.com/messages");
        assert!(c.user_agent().contains("Chrome/"));
        let mut h = HeaderMap::new();
        h.append(
            header::SET_COOKIE,
            HeaderValue::from_static("fr=new; Max-Age=10"),
        );
        h.append(
            header::SET_COOKIE,
            HeaderValue::from_static(
                "xs=deleted; expires=Thu, 01-Jan-1970 00:00:01 GMT; Max-Age=0",
            ),
        );
        c.update_cookies(&h);
        let cookies = c.clone().cookies();
        assert_eq!(cookies.get("fr"), Some("new"));
        assert!(!cookies.is_logged_in());
        assert_eq!(c.next_graphql_request(), 2);
        assert_eq!(c.next_graphql_request(), 3);
        assert_eq!(c.next_ls_request(), 0);
    }

    #[test]
    fn redirect_rules() {
        let none = HeaderMap::new();
        let u = |s: &str| Url::parse(s).unwrap();
        assert!(check_redirect(&u("https://www.facebook.com/messages/"), 1, &none).is_ok());
        assert!(matches!(
            check_redirect(&u("http://www.facebook.com/messages/"), 1, &none),
            Err(HttpError::RequestFailed(_))
        ));
        assert!(matches!(
            check_redirect(&u("https://www.facebook.com/login.php?next=x"), 1, &none),
            Err(HttpError::TokenInvalidated(_))
        ));
        assert!(matches!(
            check_redirect(
                &u("https://www.facebook.com/checkpoint/1501092823525282/"),
                1,
                &none
            ),
            Err(HttpError::CheckpointRequired { .. })
        ));
        assert!(matches!(
            check_redirect(&u("https://www.facebook.com/auth_platform/x"), 1, &none),
            Err(HttpError::ChallengeRequired { .. })
        ));
        assert!(matches!(
            check_redirect(
                &u("https://www.facebook.com/privacy/consent/lgpd/"),
                1,
                &none
            ),
            Err(HttpError::ConsentRequired { .. })
        ));
        assert!(matches!(
            check_redirect(&u("https://www.facebook.com/accounts/suspended/"), 1, &none),
            Err(HttpError::AccountSuspended { .. })
        ));
        assert!(matches!(
            check_redirect(&u("https://www.facebook.com/"), 6, &none),
            Err(HttpError::TooManyRedirects)
        ));
        let mut deleted = HeaderMap::new();
        deleted.append(
            header::SET_COOKIE,
            HeaderValue::from_static("xs=deleted; Max-Age=0; path=/"),
        );
        let err = check_redirect(&u("https://www.facebook.com/"), 1, &deleted).unwrap_err();
        assert!(err.is_session_expired());
        assert!(is_domain_or_subdomain("www.facebook.com", "facebook.com"));
        assert!(!is_domain_or_subdomain("facebook.com", "www.facebook.com"));
        // the www -> web redirect keeps cookies; other hosts do not
        assert!(same_site_sibling("web.facebook.com", "www.facebook.com"));
        assert!(same_site_sibling("m.facebook.com", "web.facebook.com"));
        assert!(!same_site_sibling("evil-facebook.com", "www.facebook.com"));
        assert!(!same_site_sibling(
            "facebook.com.evil.com",
            "www.facebook.com"
        ));
        assert!(!same_site_sibling("l.facebook.com", "www.facebook.com"));
        assert!(!same_site_sibling("", ""));
        assert!(!is_domain_or_subdomain("evilfacebook.com", "facebook.com"));
        assert_eq!(redact_url("https://a/b?x=1"), "https://a/b");
    }
}
