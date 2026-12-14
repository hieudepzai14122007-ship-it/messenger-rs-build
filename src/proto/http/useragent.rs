// Ported from mautrix-meta's messagix (pkg/messagix/useragent/useragent.go), AGPL-3.0-or-later.
//
// Browser identity sent with every web request. Keep these in sync with each other: Meta
// compares the user agent with the client hints.

pub const DPR: &str = "1";
pub const BROWSER_NAME: &str = "Chrome";
pub const CHROME_VERSION: &str = "157";
pub const CHROME_VERSION_FULL: &str = "157.0.8103.78";
pub const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/157.0.0.0 Safari/537.36";
pub const SEC_CH_USER_AGENT: &str =
    r#""Not-A.Brand";v="99", "Google Chrome";v="157", "Chromium";v="157""#;
pub const SEC_CH_FULL_VERSION_LIST: &str = r#""Not-A.Brand";v="99.0.0.0", "Google Chrome";v="157.0.8103.78", "Chromium";v="157.0.8103.78""#;
pub const OS_NAME: &str = "Linux";
pub const OS_VERSION: &str = "";
pub const SEC_CH_PLATFORM: &str = r#""Linux""#;
pub const SEC_CH_PLATFORM_VERSION: &str = r#""""#;
pub const SEC_CH_MOBILE: &str = "?0";
pub const SEC_CH_MODEL: &str = r#""""#;
pub const SEC_CH_PREFERS_COLOR_SCHEME: &str = "light";

/// `x-asbd-id` header value.
pub const ASBD_ID: &str = "359341";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constants_are_consistent() {
        assert!(USER_AGENT.contains(&format!("Chrome/{CHROME_VERSION}.0.0.0")));
        assert!(CHROME_VERSION_FULL.starts_with(CHROME_VERSION));
        assert!(SEC_CH_USER_AGENT.contains(&format!("v=\"{CHROME_VERSION}\"")));
        assert!(SEC_CH_FULL_VERSION_LIST.contains(CHROME_VERSION_FULL));
        assert_eq!(SEC_CH_PLATFORM, format!("\"{OS_NAME}\""));
        assert_eq!(SEC_CH_PLATFORM_VERSION, format!("\"{OS_VERSION}\""));
        assert_eq!(BROWSER_NAME, "Chrome");
    }
}
