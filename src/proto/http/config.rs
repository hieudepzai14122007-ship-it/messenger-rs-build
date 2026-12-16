// Ported from mautrix-meta's messagix (pkg/messagix/httpclient/configs.go, types/configs.go,
// types/account.go, types/bootloader.go, crypto/bitmap.go, methods/methods.go), AGPL-3.0-or-later.
//
// MX keeps a `SchedulerJSDefineConfig` struct filled by reflection from the page's `define`
// entries. Here the raw JSON of every define MX knows is kept in `PageConfig::defines` and the
// values later steps need are extracted into typed fields by `PageConfig::finish`.

use std::collections::BTreeMap;

use rand::RngExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::cookies::Platform;

/// Define names MX reads (fields of MX `types.SchedulerJSDefineConfig`, types/configs.go:260).
pub(crate) const KNOWN_DEFINES: &[&str] = &[
    "MqttWebConfig",
    "MqttWebDeviceID",
    "IGDMqttWebDeviceID",
    "WebDevicePerfClassData",
    "BootloaderConfig",
    "CurrentBusinessUser",
    "SiteData",
    "InstagramWebPushInfo",
    "InstagramSecurityConfig",
    "PolarisSiteData",
    "SprinkleConfig",
    "USIDMetadata",
    "WebConnectionClassServerGuess",
    "MessengerWebRegion",
    "MessengerWebInitData",
    "LSD",
    "IntlViewerContext",
    "IntlCurrentLocale",
    "DTSGInitData",
    "DTSGInitialData",
    "CurrentUserInitialData",
    "LSPlatformMessengerSyncParams",
    "ServerNonce",
    "InitialCookieConsent",
    "InstagramPasswordEncryption",
    "XIGSharedData",
    "RelayAPIConfigDefaults",
    "PolarisViewer",
    "DGWWebConfig",
];

/// Everything parsed from the messages page that later requests need (MX `httpclient.Configs`
/// plus the parts of its `BrowserConfigTable` used by the socket, sync and GraphQL code).
/// Serializable so the backend can cache it (MX `DumpState`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PageConfig {
    pub platform: Platform,
    /// Logged-in account (CurrentUserInitialData.ACCOUNT_ID, MX `GetFBID`). 0 if logged out.
    pub user_id: i64,
    /// CurrentUserInitialData.NAME
    pub name: String,
    /// CurrentUserInitialData.APP_ID
    pub app_id: String,
    pub current_user: CurrentUserInitialData,

    /// `lsd` form field and `x-fb-lsd` header (define `LSD.token`, MX `Configs.LSDToken`).
    pub lsd: String,
    /// `fb_dtsg` form field (define `DTSGInitData.token`; `DTSGInitialData.token` as fallback).
    pub fb_dtsg: String,
    /// DTSGInitData.async_get_token
    pub dtsg_async_get_token: String,
    /// `jazoest` form field, from the `__eqmc` script's ajax URL (computed from fb_dtsg if absent).
    pub jazoest: String,
    /// `__comet_req`, from the `__eqmc` ajax URL.
    pub comet_req: String,
    /// `__s`: random per page load (MX `GenerateWebsessionID`).
    pub web_session_id: String,
    /// `envjson.routing_namespace`.
    pub routing_namespace: String,
    /// `__dyn`: compressed bitmap of the define config IDs.
    pub dyn_bitmap: String,
    /// `__csr`: compressed bitmap of the bootloader CSR bits.
    pub csr_bitmap: String,

    /// Lightspeed schema version (`version` of LS requests; MX `Configs.VersionID`).
    pub version_id: i64,
    /// LSPlatformMessengerSyncParams: `sync_params` JSON strings per sync channel.
    pub sync_params: SyncParams,
    /// Parent thread keys of LSThreadsRangesQuery (MX setupConfigs, configs.go:60).
    /// `load_messages_page` fills it from the page's LS data; empty if the page had none.
    pub parent_thread_keys: Vec<i64>,
    /// HasteSupportData gkx 9575 / qex 2933, 2960, 848 (MX `MessengerOpenWrite`).
    pub messenger_open_write: bool,

    /// SiteData: `__spin_r`, `__spin_b`, `__spin_t`, `__hs`, `__hsi`, `__rev`, `dpr`.
    pub site: SiteData,
    /// WebConnectionClassServerGuess.connectionClass (`__ccg`).
    pub connection_class: String,

    /// MqttWebConfig (MQTT endpoint, app ID, capabilities).
    pub mqtt: MqttWebConfig,
    /// MqttWebDeviceID.clientID: the device ID of the DGW socket and LS requests.
    pub mqtt_device_id: String,
    /// Socket device ID (MX updateSocketIDs: `cmp.Or(IGDMqttWebDeviceID.ClientID,
    /// MqttWebDeviceID.ClientID)`); `None` if the page had neither.
    pub device_id: Option<String>,
    /// MX NewClient passes `LoggingID: true` to the DGW socket.
    pub dgw_logging_id: bool,
    /// MX never sets `AppStreamGroup` for the web platforms: always `None`.
    pub dgw_app_stream_group: Option<String>,
    /// DGWWebConfig (gateway app ID etc.).
    pub dgw: DgwWebConfig,
    /// MessengerWebInitData.
    pub messenger_web_init: MessengerWebInitData,
    /// SprinkleConfig (jazoest parameter name and version).
    pub sprinkle: SprinkleConfig,
    /// ServerNonce.ServerNonce
    pub server_nonce: String,
    /// IntlCurrentLocale.code
    pub locale: String,

    /// Raw JSON of every define in [`KNOWN_DEFINES`] found on the page.
    pub defines: BTreeMap<String, Value>,
}

/// MX `types.CurrentUserInitialData`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CurrentUserInitialData {
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub account_id: String,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub user_id: String,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub name: String,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub short_name: String,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub app_id: String,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub non_facebook_user_id: String,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub is_messenger_only_user: bool,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub is_deactivated_allowed_on_messenger: bool,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub is_business_person_account: bool,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub is_facebook_work_account: bool,
}

/// MX `types.SiteData`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SiteData {
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub spin_r: i64,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub spin_b: String,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub spin_t: i64,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub haste_session: String,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub hsi: String,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub pr: f64,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub server_revision: i64,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub client_revision: i64,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub push_phase: String,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub pkg_cohort: String,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub comet_env: i64,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub is_comet: bool,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub spin: i64,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub tier: String,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub vip: String,
}

/// MX `types.MqttWebConfig`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MqttWebConfig {
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub app_id: i64,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub capabilities: i64,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub chat_visibility: bool,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub client_capabilities: i64,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub endpoint: String,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub fbid: String,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub host_name_override: String,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub polling_endpoint: String,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub subscribed_topics: Vec<String>,
}

/// MX `types.DGWWebConfig`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DgwWebConfig {
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub app_id: String,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub app_version: String,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub dgw_version: String,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub endpoint: String,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub fb_id: String,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub auth_type: String,
}

/// MX `types.MessengerWebInitData`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MessengerWebInitData {
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub account_key: String,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub account_key_v2: String,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub app_id: i64,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub logout_token: String,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub session_id: String,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub user_id: String,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub crypto_auth_token: String,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub crypto_auth_token_expiration: i64,
}

/// MX `types.SprinkleConfig`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SprinkleConfig {
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub param_name: String,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub should_randomize: bool,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub version: i64,
}

/// MX `types.LSPlatformMessengerSyncParams`: each value is a JSON string sent as `sync_params`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncParams {
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub mailbox: String,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub contact: String,
    #[serde(deserialize_with = "crate::proto::null_default")]
    pub e2ee: String,
}

impl PageConfig {
    /// MX `IsAuthenticated`: `ACCOUNT_ID != "0"` (an absent ID also counts as logged out here).
    pub fn is_authenticated(&self) -> bool {
        let id = self.current_user.account_id.as_str();
        !id.is_empty() && id != "0"
    }

    /// User ID for the socket and `__user` (MX updateSocketIDs: CurrentUserInitialData.USER_ID).
    pub fn socket_user_id(&self) -> &str {
        &self.current_user.user_id
    }

    /// App ID for the DGW socket (MX updateSocketIDs: DGWWebConfig.appId).
    pub fn dgw_app_id(&self) -> &str {
        &self.dgw.app_id
    }

    /// `dpr` query parameter: SiteData.pr with Go `FormatFloat(pr, 'g', 4, 64)`.
    pub fn dpr(&self) -> String {
        format_float_g4(self.site.pr)
    }

    /// Raw JSON of a known define, e.g. `define("PolarisViewer")`.
    pub fn define(&self, name: &str) -> Option<&Value> {
        self.defines.get(name)
    }

    /// Merge a define's data like Go's `json.Unmarshal` into an existing struct: objects are
    /// merged key by key, nulls keep the old value, other values replace it.
    pub(crate) fn merge_define(&mut self, name: &str, data: &Value) {
        match self.defines.get_mut(name) {
            Some(old) => merge_json(old, data),
            None => {
                if !data.is_null() {
                    self.defines.insert(name.to_owned(), data.clone());
                }
            }
        }
    }

    /// Fill the typed fields from `defines` (MX reads them from BrowserConfigTable).
    pub(crate) fn extract_defines(&mut self) {
        let d = |name: &str| self.defines.get(name).cloned().unwrap_or(Value::Null);

        let u = d("CurrentUserInitialData");
        self.current_user = CurrentUserInitialData {
            account_id: s(&u, "ACCOUNT_ID"),
            user_id: s(&u, "USER_ID"),
            name: s(&u, "NAME"),
            short_name: s(&u, "SHORT_NAME"),
            app_id: s(&u, "APP_ID"),
            non_facebook_user_id: s(&u, "NON_FACEBOOK_USER_ID"),
            is_messenger_only_user: b(&u, "IS_MESSENGER_ONLY_USER"),
            is_deactivated_allowed_on_messenger: b(&u, "IS_DEACTIVATED_ALLOWED_ON_MESSENGER"),
            is_business_person_account: b(&u, "IS_BUSINESS_PERSON_ACCOUNT"),
            is_facebook_work_account: b(&u, "IS_FACEBOOK_WORK_ACCOUNT"),
        };
        self.user_id = self.current_user.account_id.parse().unwrap_or(0);
        self.name = self.current_user.name.clone();
        self.app_id = self.current_user.app_id.clone();

        self.lsd = s(&d("LSD"), "token");
        let dtsg = d("DTSGInitData");
        self.fb_dtsg = s(&dtsg, "token");
        self.dtsg_async_get_token = s(&dtsg, "async_get_token");
        if self.fb_dtsg.is_empty() {
            self.fb_dtsg = s(&d("DTSGInitialData"), "token");
        }

        let site = d("SiteData");
        self.site = SiteData {
            spin_r: i(&site, "__spin_r"),
            spin_b: s(&site, "__spin_b"),
            spin_t: i(&site, "__spin_t"),
            haste_session: s(&site, "haste_session"),
            hsi: s(&site, "hsi"),
            pr: f(&site, "pr"),
            server_revision: i(&site, "server_revision"),
            client_revision: i(&site, "client_revision"),
            push_phase: s(&site, "push_phase"),
            pkg_cohort: s(&site, "pkg_cohort"),
            comet_env: i(&site, "comet_env"),
            is_comet: b(&site, "is_comet"),
            spin: i(&site, "spin"),
            tier: s(&site, "tier"),
            vip: s(&site, "vip"),
        };
        self.connection_class = s(&d("WebConnectionClassServerGuess"), "connectionClass");

        let mqtt = d("MqttWebConfig");
        self.mqtt = MqttWebConfig {
            app_id: i(&mqtt, "appID"),
            capabilities: i(&mqtt, "capabilities"),
            chat_visibility: b(&mqtt, "chatVisibility"),
            client_capabilities: i(&mqtt, "clientCapabilities"),
            endpoint: s(&mqtt, "endpoint"),
            fbid: s(&mqtt, "fbid"),
            host_name_override: s(&mqtt, "hostNameOverride"),
            polling_endpoint: s(&mqtt, "pollingEndpoint"),
            subscribed_topics: mqtt
                .get("subscribedTopics")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(scalar).collect())
                .unwrap_or_default(),
        };
        self.mqtt_device_id = s(&d("MqttWebDeviceID"), "clientID");
        let igd_device_id = s(&d("IGDMqttWebDeviceID"), "clientId");
        self.device_id = [igd_device_id, self.mqtt_device_id.clone()]
            .into_iter()
            .find(|id| !id.is_empty());
        self.dgw_logging_id = true;
        self.dgw_app_stream_group = None;

        let dgw = d("DGWWebConfig");
        self.dgw = DgwWebConfig {
            app_id: s(&dgw, "appId"),
            app_version: s(&dgw, "appVersion"),
            dgw_version: s(&dgw, "dgwVersion"),
            endpoint: s(&dgw, "endpoint"),
            fb_id: s(&dgw, "fbId"),
            auth_type: s(&dgw, "authType"),
        };

        let init = d("MessengerWebInitData");
        let cat = init.get("cryptoAuthToken").cloned().unwrap_or(Value::Null);
        self.messenger_web_init = MessengerWebInitData {
            account_key: s(&init, "accountKey"),
            account_key_v2: s(&init, "accountKeyV2"),
            app_id: i(&init, "appId"),
            logout_token: s(&init, "logoutToken"),
            session_id: s(&init, "sessionId"),
            user_id: s(&init, "userId"),
            crypto_auth_token: s(&cat, "encrypted_serialized_cat"),
            crypto_auth_token_expiration: i(&cat, "expiration_time_in_seconds"),
        };

        let sprinkle = d("SprinkleConfig");
        self.sprinkle = SprinkleConfig {
            param_name: s(&sprinkle, "param_name"),
            should_randomize: b(&sprinkle, "should_randomize"),
            version: i(&sprinkle, "version"),
        };

        let sync = d("LSPlatformMessengerSyncParams");
        self.sync_params = SyncParams {
            mailbox: s(&sync, "mailbox"),
            contact: s(&sync, "contact"),
            e2ee: s(&sync, "e2ee"),
        };
        self.server_nonce = s(&d("ServerNonce"), "ServerNonce");
        self.locale = s(&d("IntlCurrentLocale"), "code");
    }

    /// `BootloaderConfig.phdOn`, read while parsing Bootloader payloads.
    pub(crate) fn bootloader_phd_on(&self) -> bool {
        self.defines
            .get("BootloaderConfig")
            .is_some_and(|v| b(v, "phdOn"))
    }

    /// MX `Configs.Setup` (httpclient/configs.go:42): session ID, LSD and the two bitmaps.
    pub(crate) fn setup(&mut self, authenticated: bool, dyn_bits: &[i64], csr_bits: &[i64]) {
        self.web_session_id = generate_web_session_id(authenticated);
        self.dyn_bitmap = compress_bitmap(dyn_bits);
        self.csr_bitmap = compress_bitmap(csr_bits);
        if self.jazoest.is_empty() {
            // Not in MX (it only reads __eqmc): compute it like the page's SprinkleConfig does.
            let token = if self.fb_dtsg.is_empty() {
                &self.lsd
            } else {
                &self.fb_dtsg
            };
            if !token.is_empty() {
                self.jazoest = compute_jazoest(token, self.sprinkle.version);
            }
        }
    }
}

/// Go `json.Unmarshal` into an existing value: merge objects recursively, ignore nulls.
fn merge_json(old: &mut Value, new: &Value) {
    match (old, new) {
        (_, Value::Null) => {}
        (Value::Object(o), Value::Object(n)) => {
            for (k, v) in n {
                match o.get_mut(k) {
                    Some(slot) => merge_json(slot, v),
                    None => {
                        if !v.is_null() {
                            o.insert(k.clone(), v.clone());
                        }
                    }
                }
            }
        }
        (old, new) => *old = new.clone(),
    }
}

fn scalar(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// String field; numbers are stringified, null/missing is "".
fn s(v: &Value, key: &str) -> String {
    v.get(key).and_then(scalar).unwrap_or_default()
}

/// Integer field; numeric strings are accepted, anything else is 0.
fn i(v: &Value, key: &str) -> i64 {
    match v.get(key) {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

fn f(v: &Value, key: &str) -> f64 {
    match v.get(key) {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

fn b(v: &Value, key: &str) -> bool {
    match v.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        _ => false,
    }
}

/// jazoest as computed by the page (SprinkleConfig): the sum of the UTF-16 code units of the
/// token (fb_dtsg when logged in, LSD when logged out), prefixed with "2" for version 2.
pub fn compute_jazoest(token: &str, sprinkle_version: i64) -> String {
    let sum: u64 = token.encode_utf16().map(u64::from).sum();
    if sprinkle_version == 1 {
        sum.to_string()
    } else {
        format!("2{sum}")
    }
}

/// MX `methods.GenerateWebsessionID`: `xxxxxx:xxxxxx:xxxxxx` (logged in) or `:xxxxxx:xxxxxx`.
pub fn generate_web_session_id(logged_in: bool) -> String {
    let part = || {
        let mut rng = rand::rng();
        (0..6)
            .map(|_| {
                let n = rng.random_range(0..36u32);
                char::from_digit(n, 36).unwrap_or('0')
            })
            .collect::<String>()
    };
    if logged_in {
        format!("{}:{}:{}", part(), part(), part())
    } else {
        format!(":{}:{}", part(), part())
    }
}

const BITMAP_CHARS: &[u8; 64] = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ-_";
/// Indices above this are ignored (protects against absurd values in the page).
const MAX_BITMAP_INDEX: i64 = 1 << 24;

/// MX `crypto.Bitmap{}.Update(indices).ToCompressedString()` (crypto/bitmap.go): run-length
/// (Elias gamma) encoding of the bit set, packed 6 bits per character.
pub fn compress_bitmap(indices: &[i64]) -> String {
    let max = indices
        .iter()
        .copied()
        .filter(|i| (0..=MAX_BITMAP_INDEX).contains(i))
        .max();
    let Some(max) = max else {
        return String::new();
    };
    let mut bits = vec![false; max as usize + 1];
    for &i in indices {
        if (0..=MAX_BITMAP_INDEX).contains(&i) {
            bits[i as usize] = true;
        }
    }
    let mut out = String::with_capacity(bits.len() / 4 + 8);
    out.push(if bits[0] { '1' } else { '0' });
    let mut count = 1usize;
    let mut last = bits[0];
    for &bit in &bits[1..] {
        if bit == last {
            count += 1;
        } else {
            encode_run_length(count, &mut out);
            last = bit;
            count = 1;
        }
    }
    encode_run_length(count, &mut out);
    while !out.len().is_multiple_of(6) {
        out.push('0');
    }
    out.as_bytes()
        .chunks(6)
        .map(|chunk| {
            let v = chunk
                .iter()
                .fold(0usize, |acc, &c| (acc << 1) | usize::from(c == b'1'));
            BITMAP_CHARS[v] as char
        })
        .collect()
}

fn encode_run_length(num: usize, out: &mut String) {
    let bin = format!("{num:b}");
    for _ in 1..bin.len() {
        out.push('0');
    }
    out.push_str(&bin);
}

/// Go `strconv.FormatFloat(f, 'g', 4, 64)`.
pub fn format_float_g4(f: f64) -> String {
    if f == 0.0 {
        return "0".to_owned();
    }
    if !f.is_finite() {
        return if f.is_nan() {
            "NaN".to_owned()
        } else if f > 0.0 {
            "+Inf".to_owned()
        } else {
            "-Inf".to_owned()
        };
    }
    // Round to 4 significant digits: d.ddde±x
    let e = format!("{:.3e}", f.abs());
    let (mantissa, exp) = e.split_once('e').unwrap_or((&e, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let digits = digits.trim_end_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    let sign = if f < 0.0 { "-" } else { "" };
    let nd = digits.len() as i32;
    let dp = exp + 1;
    let eprec = if 4 > nd && nd >= dp { nd } else { 4 };
    if exp < -4 || exp >= eprec {
        let (first, rest) = digits.split_at(1);
        let frac = if rest.is_empty() {
            String::new()
        } else {
            format!(".{rest}")
        };
        let esign = if exp < 0 { '-' } else { '+' };
        return format!("{sign}{first}{frac}e{esign}{:02}", exp.abs());
    }
    if dp <= 0 {
        format!("{sign}0.{}{digits}", "0".repeat((-dp) as usize))
    } else if dp >= nd {
        format!("{sign}{digits}{}", "0".repeat((dp - nd) as usize))
    } else {
        let (int, frac) = digits.split_at(dp as usize);
        format!("{sign}{int}.{frac}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn jazoest() {
        // Pairs observed on the logged-out pages (LSD token -> __eqmc jazoest).
        assert_eq!(compute_jazoest("AdSD5UXPv8E593S3rF542lLFC0s", 2), "21983");
        assert_eq!(compute_jazoest("", 2), "20");
        assert_eq!(compute_jazoest("AB", 1), "131");
        assert_eq!(compute_jazoest("é", 0), "2233");
    }

    #[test]
    fn web_session_id() {
        let id = generate_web_session_id(true);
        let parts: Vec<&str> = id.split(':').collect();
        assert_eq!(parts.len(), 3);
        assert!(parts.iter().all(|p| {
            p.len() == 6
                && p.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        }));
        let anon = generate_web_session_id(false);
        assert!(anon.starts_with(':') && anon.len() == 14);
    }

    #[test]
    fn bitmap() {
        assert_eq!(compress_bitmap(&[]), "");
        // bits [0,1] -> "0" + rl(1)="1" + rl(1)="1" -> "011" padded "011000" -> 24 -> 'o'
        assert_eq!(compress_bitmap(&[1]), "o");
        // bits [0,1,1,0,1]: "0" 1 010 1 1 -> "0101011" -> "010101"+"100000" -> 21,32 -> "lw"
        assert_eq!(compress_bitmap(&[1, 2, 4]), "lw");
        // duplicates, order and out-of-range values do not matter
        assert_eq!(compress_bitmap(&[4, 2, 1, 2, -5]), "lw");
        let big = compress_bitmap(&[323, 3515, 258, 270, 317, 2111]);
        assert!(!big.is_empty());
        assert!(big.bytes().all(|c| BITMAP_CHARS.contains(&c)));
    }

    #[test]
    fn float_g4() {
        for (f, want) in [
            (1.0, "1"),
            (1.5, "1.5"),
            (2.625, "2.625"),
            (1.333333, "1.333"),
            (0.5, "0.5"),
            (1000.0, "1000"),
            (12345.0, "1.234e+04"),
            (0.00001, "1e-05"),
            (0.0, "0"),
            (-1.25, "-1.25"),
        ] {
            assert_eq!(format_float_g4(f), want, "{f}");
        }
    }

    #[test]
    fn merge_and_extract() {
        let mut pc = PageConfig::default();
        pc.merge_define(
            "CurrentUserInitialData",
            &json!({"ACCOUNT_ID": "100012345678901", "USER_ID": "100012345678901",
                    "NAME": "Jane Doe", "SHORT_NAME": null, "APP_ID": "2220391788200892"}),
        );
        pc.merge_define(
            "CurrentUserInitialData",
            &json!({"SHORT_NAME": "Jane", "NAME": null}),
        );
        pc.merge_define(
            "SiteData",
            &json!({"__spin_r": 1058881863, "__spin_b": "trunk",
            "__spin_t": 1797212341, "haste_session": "20801.HYP", "hsi": "77", "pr": 1.5}),
        );
        pc.merge_define(
            "MqttWebConfig",
            &json!({"appID": 219994525426954u64,
            "endpoint": "wss://edge-chat.facebook.com/chat", "subscribedTopics": ["/t_ms"]}),
        );
        pc.merge_define(
            "DTSGInitData",
            &json!({"token": "", "async_get_token": "a"}),
        );
        pc.merge_define("DTSGInitialData", &json!({"token": "NAcD:1"}));
        pc.extract_defines();
        assert!(pc.is_authenticated());
        assert_eq!(pc.user_id, 100012345678901);
        assert_eq!(pc.name, "Jane Doe");
        assert_eq!(pc.current_user.short_name, "Jane");
        assert_eq!(pc.app_id, "2220391788200892");
        assert_eq!(pc.site.spin_r, 1058881863);
        assert_eq!(pc.dpr(), "1.5");
        assert_eq!(pc.mqtt.app_id, 219994525426954);
        assert_eq!(pc.mqtt.subscribed_topics, vec!["/t_ms".to_owned()]);
        assert_eq!(pc.fb_dtsg, "NAcD:1");
        assert_eq!(pc.dtsg_async_get_token, "a");
        pc.setup(true, &[1], &[]);
        assert_eq!(pc.dyn_bitmap, "o");
        assert_eq!(pc.csr_bitmap, "");
        assert_eq!(pc.jazoest, compute_jazoest("NAcD:1", 0));
        // JSON round trip for state caching
        let back: PageConfig = serde_json::from_str(&serde_json::to_string(&pc).unwrap()).unwrap();
        assert_eq!(back.current_user, pc.current_user);
        assert_eq!(back.web_session_id, pc.web_session_id);
    }

    #[test]
    fn logged_out_is_not_authenticated() {
        let mut pc = PageConfig::default();
        assert!(!pc.is_authenticated());
        pc.merge_define(
            "CurrentUserInitialData",
            &json!({"ACCOUNT_ID": "0", "USER_ID": "0"}),
        );
        pc.extract_defines();
        assert!(!pc.is_authenticated());
        assert_eq!(pc.user_id, 0);
    }
}
