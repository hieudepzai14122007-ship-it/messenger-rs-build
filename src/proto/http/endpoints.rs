// Ported from mautrix-meta's messagix (pkg/messagix/endpoints/facebook.go), AGPL-3.0-or-later.

use super::cookies::Platform;

const FACEBOOK_HOST: &str = "facebook.com";
const MESSENGER_HOST: &str = "messenger.com";

/// URLs of one web platform (MX `makeFacebookEndpoints`). Field names are the MX map keys,
/// except `base` (MX `base_url`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoints {
    /// `www.facebook.com` / `www.messenger.com`
    pub host: String,
    /// `https://www.facebook.com` (MX `base_url`; also the `origin` of XHR requests).
    pub base: String,
    /// Inbox page loaded by `load_messages_page` (`https://www.facebook.com/messages`,
    /// `https://www.messenger.com/`).
    pub messages: String,
    pub thread: String,
    pub cookie_consent: String,
    pub graphql: String,
    pub media_upload: String,
    pub web_push: String,
    /// `https://gateway.facebook.com/ws/lightspeed` (https, the socket turns it into wss).
    pub dgw_lightspeed: String,
    pub e2ee_ws_url: String,
    pub icdc_register: String,
    /// Only on messenger.com.
    pub logout: Option<String>,
}

impl Endpoints {
    pub fn for_platform(platform: Platform) -> Self {
        match platform {
            Platform::Facebook => Self::make(FACEBOOK_HOST),
            Platform::Messenger => Self::make(MESSENGER_HOST),
        }
    }

    fn make(host: &str) -> Self {
        let www_host = format!("www.{host}");
        let base = format!("https://{www_host}");
        let dgw_base = format!("https://gateway.{host}");
        let mut e = Endpoints {
            host: www_host,
            messages: format!("{base}/messages"),
            thread: format!("{base}/messages/t/"),
            cookie_consent: format!("{base}/cookie/consent/"),
            graphql: format!("{base}/api/graphql/"),
            media_upload: format!("{base}/ajax/mercury/upload.php?"),
            web_push: format!("{base}/push/register/service_worker/"),
            dgw_lightspeed: format!("{dgw_base}/ws/lightspeed"),
            e2ee_ws_url: "wss://web-chat-e2ee.facebook.com/ws/chat".to_owned(),
            icdc_register: "https://reg-e2ee.facebook.com/v2/fb_register_v2".to_owned(),
            logout: None,
            base,
        };
        if host == MESSENGER_HOST {
            e.messages = format!("{}/", e.base);
            e.thread = format!("{}/t/", e.base);
            e.logout = Some(format!("{}/logout/", e.base));
        }
        e
    }

    /// `dgw_lightspeed` with the scheme changed to `wss://` (what the DGW socket dials).
    pub fn dgw_lightspeed_wss(&self) -> String {
        match self.dgw_lightspeed.strip_prefix("https://") {
            Some(rest) => format!("wss://{rest}"),
            None => self.dgw_lightspeed.clone(),
        }
    }

    /// Lookup by MX endpoint name (`GetEndpoint`).
    pub fn get(&self, name: &str) -> Option<&str> {
        Some(match name {
            "host" => &self.host,
            "base_url" => &self.base,
            "messages" => &self.messages,
            "thread" => &self.thread,
            "cookie_consent" => &self.cookie_consent,
            "graphql" => &self.graphql,
            "media_upload" => &self.media_upload,
            "web_push" => &self.web_push,
            "dgw_lightspeed" => &self.dgw_lightspeed,
            "e2ee_ws_url" => &self.e2ee_ws_url,
            "icdc_register" => &self.icdc_register,
            "logout" => return self.logout.as_deref(),
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn facebook_endpoints() {
        let e = Endpoints::for_platform(Platform::Facebook);
        assert_eq!(e.host, "www.facebook.com");
        assert_eq!(e.messages, "https://www.facebook.com/messages");
        assert_eq!(e.thread, "https://www.facebook.com/messages/t/");
        assert_eq!(e.graphql, "https://www.facebook.com/api/graphql/");
        assert_eq!(
            e.dgw_lightspeed,
            "https://gateway.facebook.com/ws/lightspeed"
        );
        assert_eq!(e.logout, None);
        assert_eq!(
            e.dgw_lightspeed_wss(),
            "wss://gateway.facebook.com/ws/lightspeed"
        );
        assert_eq!(e.get("base_url"), Some("https://www.facebook.com"));
        assert_eq!(e.get("nope"), None);
    }

    #[test]
    fn messenger_endpoints() {
        let e = Endpoints::for_platform(Platform::Messenger);
        assert_eq!(e.messages, "https://www.messenger.com/");
        assert_eq!(e.thread, "https://www.messenger.com/t/");
        assert_eq!(
            e.dgw_lightspeed,
            "https://gateway.messenger.com/ws/lightspeed"
        );
        assert_eq!(e.get("logout"), Some("https://www.messenger.com/logout/"));
        assert_eq!(e.e2ee_ws_url, "wss://web-chat-e2ee.facebook.com/ws/chat");
    }
}
