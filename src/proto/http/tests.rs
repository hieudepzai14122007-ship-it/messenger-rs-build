// Tests of the page parser and load_messages_page against fixtures. Part of the port of
// mautrix-meta's messagix (AGPL-3.0-or-later).

use super::parser::parse_page;
use super::*;

const LOGGED_IN: &str = include_str!("testdata/messages_logged_in_synthetic.html");
/// Trimmed from the real logged-out https://www.facebook.com/ page.
const LOGGED_OUT: &str = include_str!("testdata/facebook_logged_out.html");

#[test]
fn parses_synthetic_logged_in_page() {
    let mut p = parse_page(LOGGED_IN, Platform::Facebook).unwrap();
    let c = &p.config;
    assert!(c.is_authenticated());
    assert_eq!(c.user_id, 100012345678901);
    assert_eq!(c.name, "Jane Doe");
    assert_eq!(c.current_user.short_name, "Jane");
    assert_eq!(c.app_id, "2220391788200892");
    assert_eq!(c.socket_user_id(), "100012345678901");
    assert_eq!(c.lsd, "AVfakeLsdToken");
    assert_eq!(c.fb_dtsg, "NAcNfake_dtsg:12:1700000000");
    assert_eq!(c.dtsg_async_get_token, "Adfake:12:1700000000");
    assert_eq!(c.jazoest, "21959");
    assert_eq!(c.jazoest, compute_jazoest(&c.fb_dtsg, c.sprinkle.version));
    assert_eq!(c.comet_req, "15");
    assert_eq!(c.routing_namespace, "fb_comet");
    assert_eq!(c.version_id, 9477666248971112);
    assert_eq!(c.sync_params.mailbox, r#"{"locale":"en_US"}"#);
    assert_eq!(c.sync_params.contact, r#"{"locale":"en_US"}"#);
    assert_eq!(c.sync_params.e2ee, r#"{"locale":"en_US"}"#);
    assert!(c.messenger_open_write);
    assert_eq!(c.site.spin_r, 1058881863);
    assert_eq!(c.site.spin_b, "trunk");
    assert_eq!(c.site.spin_t, 1797212341);
    assert_eq!(c.site.haste_session, "20801.HYP:comet_pkg.2.1...0");
    assert_eq!(c.site.hsi, "7718968230026194066");
    assert_eq!(c.dpr(), "1");
    assert_eq!(c.connection_class, "EXCELLENT");
    assert_eq!(c.mqtt.app_id, 219994525426954);
    assert_eq!(
        c.mqtt.endpoint,
        "wss://edge-chat.facebook.com/chat?region=eag&sid=1"
    );
    assert_eq!(c.mqtt_device_id, "4b2f6a1e-0000-4000-8000-000000000001");
    assert_eq!(
        c.device_id.as_deref(),
        Some("4b2f6a1e-0000-4000-8000-000000000001")
    );
    assert!(c.dgw_logging_id);
    assert_eq!(c.dgw_app_stream_group, None);
    assert_eq!(c.dgw_app_id(), "2220391788200892");
    assert_eq!(c.dgw.dgw_version, "2");
    assert_eq!(c.messenger_web_init.app_id, 772021112871879);
    assert_eq!(c.messenger_web_init.user_id, "100012345678901");
    assert_eq!(c.messenger_web_init.crypto_auth_token, "cat");
    assert_eq!(c.locale, "en_US");
    assert_eq!(c.server_nonce, "nonce");
    assert!(c.define("SomeUnknownConfig").is_none());
    // config IDs of all defines with id > 0 (LSD twice), in page order
    assert_eq!(
        p.dyn_bits,
        vec![
            270, 3515, 258, 323, 317, 2111, 3790, 5003, 5508, 5200, 4705, 3009, 329, 5954, 141,
            999, 323
        ]
    );
    // csrUpgrade (0 skipped) + rsrcMap entries with c != 0 (phdOn false)
    let mut csr = p.csr_bits.clone();
    csr.sort();
    assert_eq!(csr, vec![10, 20, 30, 40]);
    // embedded LS data
    assert_eq!(p.ls_payloads.len(), 1);
    assert_eq!(
        p.ls_payloads[0].deps["threadsRangesQuery"],
        "LSThreadsRangesQuery"
    );
    let table = super::decode_page_ls(&p.ls_payloads).unwrap();
    let ptks: Vec<i64> = table
        .ls_threads_ranges_query
        .iter()
        .map(|r| r.parent_thread_key)
        .collect();
    assert_eq!(ptks, vec![1, 95]);
    // link/script tags kept for the LS version crawl
    assert_eq!(p.links.len(), 1);
    p.config.setup(true, &p.dyn_bits, &p.csr_bits);
    assert_eq!(p.config.web_session_id.len(), 20);
    assert!(!p.config.dyn_bitmap.is_empty() && !p.config.csr_bitmap.is_empty());
}

#[test]
fn jazoest_fallback_without_eqmc() {
    let html = LOGGED_IN.replace("id=\"__eqmc\"", "id=\"not_eqmc\"");
    let mut p = parse_page(&html, Platform::Facebook).unwrap();
    assert_eq!(p.config.jazoest, "");
    p.config.setup(true, &[], &[]);
    assert_eq!(p.config.jazoest, "21959");
}

#[test]
fn parses_real_logged_out_page() {
    assert!(LOGGED_OUT.contains(r#""USER_ID":"0""#));
    let p = parse_page(LOGGED_OUT, Platform::Facebook).unwrap();
    let c = &p.config;
    assert!(!c.is_authenticated());
    assert_eq!(c.current_user.account_id, "0");
    assert_eq!(c.user_id, 0);
    assert_eq!(c.lsd, "AdSD5UXPv8E593S3rF542lLFC0s");
    // jazoest from __eqmc is the sprinkle sum of the LSD token when logged out
    assert_eq!(c.jazoest, "21983");
    assert_eq!(compute_jazoest(&c.lsd, c.sprinkle.version), "21983");
    assert_eq!(c.sprinkle.param_name, "jazoest");
    assert_eq!(c.sprinkle.version, 2);
    assert_eq!(c.comet_req, "15");
    assert_eq!(c.fb_dtsg, "");
    assert_eq!(c.app_id, "2220391788200892");
    assert_eq!(c.site.spin_r, 1058881863);
    assert_eq!(c.site.spin_b, "trunk");
    assert_eq!(c.site.hsi, "7718968230026194066");
    assert_eq!(
        c.site.haste_session,
        "20801.HYP:comet_loggedout_pkg.2.1...0"
    );
    assert_eq!(c.mqtt.app_id, 219994525426954);
    assert_eq!(c.dgw.app_id, "2220391788200892");
    assert!(c.device_id.is_some());
    assert_eq!(c.connection_class, "EXCELLENT");
    assert_eq!(c.version_id, 0);
    assert!(p.ls_payloads.is_empty());
    assert!(!p.dyn_bits.is_empty());
    assert!(!p.csr_bits.is_empty());
}

#[test]
fn malformed_pages_do_not_panic() {
    let cases = [
        "",
        "<html>",
        "<script>null</script>",
        "<script>[]</script>",
        "<script>{\"require\":5}</script>",
        "<script>{\"require\":[[]]}</script>",
        "<script>{\"require\":[[\"ScheduledServerJS\"]]}</script>",
        "<script>{\"require\":[[\"ScheduledServerJS\",\"handle\",null,null]]}</script>",
        "<script>{\"require\":[[\"ScheduledServerJS\",\"handle\",null,[5,null,[],[\"x\"]]]]}</script>",
        "<script>{\"require\":[[\"ScheduledServerJS\",\"handle\",null,[{\"__bbox\":{\"require\":[[\"CometPlatformRootClient\"]]}}]]]}</script>",
        "<script>{\"require\":[[\"ScheduledServerJS\",\"handle\",null,[{\"__bbox\":{\"require\":[[\"RelayPrefetchedStreamCache\",\"next\",[],null]]}}]]]}</script>",
        "<script>{\"require\":[[\"ScheduledServerJS\",\"handle\",null,[{\"__bbox\":{\"require\":[[\"RelayPrefetchedStreamCache\",\"next\",[],[\"adp_LSPlatformGraphQLLightspeedRequestQueryRelayPreloader_1\",{\"__bbox\":{\"result\":{\"data\":null}}}]]]}}]]]}</script>",
        "<script>{\"require\":[[\"ScheduledServerJS\",\"handle\",null,[{\"__bbox\":{\"define\":[[\"LSD\",[],{\"token\":1},1.5]]}}]]]}</script>",
        "<script>{\"require\":[[\"Bootloader\",\"handlePayload\",null,[null,{\"csrUpgrade\":\":x\"}]]]}</script>",
        "<script>{\"require\":[[\"Bootloader\",\"handlePayload\",null,{}]]}</script>",
        "<script id=\"__eqmc\">{\"u\":5}</script>",
        "<script id=\"envjson\">not json</script>",
        "<script>requireLazy(</script>",
        "<script>requireLazy([\"ServerJS\"],function(){s.handle({\"define\":[[\"x\"]]});requireLazy</script>",
        "<script>requireLazy([\"__bigPipe\"],x)</script>",
    ];
    for html in cases {
        // errors are fine, panics are not
        let _ = parse_page(html, Platform::Facebook);
    }
    // invalid config IDs and broken SSJS fail like MX
    assert!(parse_page(cases[12], Platform::Facebook).is_err());
    assert!(parse_page(cases[13], Platform::Facebook).is_err());
    assert!(parse_page(cases[16], Platform::Facebook).is_err());
    // non-JSON scripts and legacy requireLazy scripts are skipped
    assert!(parse_page(cases[17], Platform::Facebook).is_ok());
    assert!(parse_page(cases[18], Platform::Facebook).is_ok());
}

#[test]
fn json_string_payloads_are_decoded() {
    // `payload` is a JSON string inside JSON: make sure escapes survive the HTML layer.
    let p = parse_page(LOGGED_IN, Platform::Facebook).unwrap();
    let steps = &p.ls_payloads[0].steps;
    assert_eq!(steps[0], 1);
    assert_eq!(steps[1][1], "threadsRangesQuery");
}

#[tokio::test]
async fn logged_out_cookies_fail_without_network() {
    let mut c = Cookies::new(Platform::Facebook);
    c.set("datr", "x");
    let http = HttpClient::new(c).unwrap();
    let err = load_messages_page(&http).await.unwrap_err();
    assert!(is_session_expired(&err), "{err:#}");
    assert!(err.to_string().starts_with("session expired"));
}

/// Live check against www.facebook.com with obviously fake cookies (needs network):
/// `cargo test -- --ignored fake_cookies_live`.
#[tokio::test]
#[ignore = "needs network access to www.facebook.com"]
async fn fake_cookies_live() {
    for platform in [Platform::Facebook, Platform::Messenger] {
        let c = Cookies::parse_with_platform("c_user=1; xs=fake", Some(platform)).unwrap();
        let http = HttpClient::new(c).unwrap();
        let err = load_messages_page(&http).await.unwrap_err();
        println!("{platform}: {err:#}");
        assert!(is_session_expired(&err), "{platform}: {err:#}");
    }
}
