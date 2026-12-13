//! Decides which URLs stay inside the app and which open in the system browser.

use url::Url;

/// Domains (and all their subdomains) that belong to Messenger / Facebook and
/// are allowed to load inside the app window.
pub const INTERNAL_DOMAINS: &[&str] = &[
    "messenger.com",
    "facebook.com",
    "fb.com",
    "fbcdn.net",
    "facebook.net",
    "fbsbx.com",
    "m.me",
];

/// Exact hosts outside the domains above that the login flow may use.
pub const INTERNAL_HOSTS: &[&str] = &[
    "accountscenter.meta.com",
    "auth.meta.com",
    "accounts.meta.com",
];

/// Hosts Facebook uses to wrap outgoing links (`/l.php?u=<real url>`).
const REDIRECT_HOSTS: &[&str] = &[
    "l.facebook.com",
    "lm.facebook.com",
    "l.messenger.com",
    "lm.messenger.com",
];

/// Path prefixes of popups that must stay in the app (calls, login, dialogs).
const IN_APP_POPUP_PATHS: &[&str] = &[
    "/groupcall",
    "/videocall",
    "/call",
    "/rtc",
    "/login",
    "/checkpoint",
    "/two_step_verification",
    "/dialog",
];

fn host_matches(host: &str, domain: &str) -> bool {
    host == domain || host.ends_with(&format!(".{domain}"))
}

/// True when `url` is a Messenger/Facebook page that may load in the app.
pub fn is_internal(url: &str) -> bool {
    let Ok(parsed) = Url::parse(url) else {
        return false;
    };
    match parsed.scheme() {
        "about" | "data" | "blob" => return true,
        "http" | "https" => {}
        _ => return false,
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    INTERNAL_DOMAINS.iter().any(|d| host_matches(&host, d))
        || INTERNAL_HOSTS.contains(&host.as_str())
}

/// If `url` is a Facebook link wrapper (`l.facebook.com/l.php?u=...`), returns the real target.
pub fn unwrap_redirect(url: &str) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    if !REDIRECT_HOSTS.contains(&host.as_str()) {
        return None;
    }
    let target = parsed
        .query_pairs()
        .find(|(k, _)| k == "u")
        .map(|(_, v)| v.into_owned())?;
    is_web_url(&target).then_some(target)
}

/// Only http(s) URLs are ever handed to the system browser.
pub fn is_web_url(url: &str) -> bool {
    Url::parse(url).is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some())
}

/// Where a navigation of the main window should go.
#[derive(Debug, PartialEq, Eq)]
pub enum Route {
    /// Load it in the app.
    InApp,
    /// Cancel it and open this URL in the default browser.
    External(String),
    /// Cancel it and do nothing.
    Block,
}

/// Routing for top-level navigations of the main window.
///
/// Anything that is not a Facebook link wrapper is allowed: iframes (captchas,
/// embedded media) report their navigations through the same callback on some
/// platforms, so blocking unknown hosts here would break the login page.
/// Clicks on external links are caught earlier by the injected script.
pub fn route_navigation(url: &str) -> Route {
    if let Some(target) = unwrap_redirect(url) {
        return Route::External(target);
    }
    Route::InApp
}

/// Routing for `window.open` / `target=_blank` requests.
pub fn route_new_window(url: &str) -> Route {
    if url.is_empty() || url == "about:blank" {
        // Messenger opens call windows blank first and navigates them afterwards.
        return Route::InApp;
    }
    if let Some(target) = unwrap_redirect(url) {
        return Route::External(target);
    }
    if is_internal(url) {
        let path = Url::parse(url)
            .map(|u| u.path().to_ascii_lowercase())
            .unwrap_or_default();
        if IN_APP_POPUP_PATHS.iter().any(|p| path.starts_with(p)) {
            return Route::InApp;
        }
    }
    if is_web_url(url) {
        Route::External(url.to_string())
    } else {
        Route::Block
    }
}

/// Builds the JS array literal of internal domains for the injected script.
pub fn internal_hosts_js() -> String {
    let all: Vec<String> = INTERNAL_DOMAINS
        .iter()
        .chain(INTERNAL_HOSTS.iter())
        .map(|h| format!("\"{h}\""))
        .collect();
    format!("[{}]", all.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internal_hosts() {
        assert!(is_internal("https://www.messenger.com/t/123"));
        assert!(is_internal("https://messenger.com/"));
        assert!(is_internal("https://www.facebook.com/messages/t/1"));
        assert!(is_internal("https://scontent.xx.fbcdn.net/v/t1/a.jpg"));
        assert!(is_internal("https://auth.meta.com/login"));
        assert!(is_internal("about:blank"));
        assert!(!is_internal("https://evilfacebook.com/"));
        assert!(!is_internal("https://facebook.com.evil.io/"));
        assert!(!is_internal("https://www.meta.com/shop"));
        assert!(!is_internal("https://github.com/"));
        assert!(!is_internal("file:///etc/passwd"));
        assert!(!is_internal("not a url"));
    }

    #[test]
    fn unwraps_facebook_redirects() {
        let wrapped = "https://l.facebook.com/l.php?u=https%3A%2F%2Fgithub.com%2Frust-lang&h=AT0";
        assert_eq!(
            unwrap_redirect(wrapped).as_deref(),
            Some("https://github.com/rust-lang")
        );
        let wrapped = "https://l.messenger.com/l.php?u=https%3A%2F%2Fexample.org%2F%3Fa%3D1&h=x";
        assert_eq!(
            unwrap_redirect(wrapped).as_deref(),
            Some("https://example.org/?a=1")
        );
        assert_eq!(
            unwrap_redirect("https://l.facebook.com/l.php?u=javascript%3Aalert(1)"),
            None
        );
        assert_eq!(
            unwrap_redirect("https://www.facebook.com/l.php?u=https%3A%2F%2Fa.b"),
            None
        );
    }

    #[test]
    fn navigation_routing() {
        assert_eq!(
            route_navigation("https://www.messenger.com/t/1"),
            Route::InApp
        );
        assert_eq!(
            route_navigation("https://www.google.com/recaptcha/api2/anchor"),
            Route::InApp
        );
        assert_eq!(
            route_navigation("https://l.facebook.com/l.php?u=https%3A%2F%2Frust-lang.org%2F"),
            Route::External("https://rust-lang.org/".into())
        );
    }

    #[test]
    fn new_window_routing() {
        assert_eq!(route_new_window("about:blank"), Route::InApp);
        assert_eq!(
            route_new_window("https://www.messenger.com/groupcall/ROOM:123"),
            Route::InApp
        );
        assert_eq!(
            route_new_window("https://www.facebook.com/videocall/incall/"),
            Route::InApp
        );
        assert_eq!(
            route_new_window("https://www.facebook.com/someone"),
            Route::External("https://www.facebook.com/someone".into())
        );
        assert_eq!(
            route_new_window("https://rust-lang.org/"),
            Route::External("https://rust-lang.org/".into())
        );
        assert_eq!(route_new_window("javascript:alert(1)"), Route::Block);
    }

    #[test]
    fn hosts_js_is_array() {
        let js = internal_hosts_js();
        assert!(js.starts_with("[\"messenger.com\""));
        assert!(js.ends_with(']'));
    }
}
