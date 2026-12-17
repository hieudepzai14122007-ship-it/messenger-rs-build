// Ported from mautrix-meta's messagix (pkg/messagix/cookies/cookies.go and the Platform type in
// pkg/messagix/types/client.go), AGPL-3.0-or-later.
//
// The input formats accepted by `Cookies::parse` (header string, JSON object, cookie-editor JSON
// array, Netscape cookies.txt, DevTools table) are not in MX, which receives a name->value map
// from its provisioning API.

use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};

/// Session cookie (MX `FBCookieXS`).
pub const COOKIE_XS: &str = "xs";
/// User ID cookie (MX `FBCookieCUser`).
pub const COOKIE_C_USER: &str = "c_user";
/// Browser/device ID cookie (MX `MetaCookieDatr`).
pub const COOKIE_DATR: &str = "datr";
pub const COOKIE_SB: &str = "sb";
pub const COOKIE_FR: &str = "fr";
/// Window dimensions, e.g. `1920x1003` (MX `FBCookieWindowDimensions`).
pub const COOKIE_WD: &str = "wd";
pub const COOKIE_PRESENCE: &str = "presence";

/// Cookies MX requires for a Facebook/Messenger login (MX `FBRequiredCookies`, cookies.go:48).
pub const FB_REQUIRED_COOKIES: [&str; 3] = [COOKIE_XS, COOKIE_C_USER, COOKIE_DATR];

/// Which website the cookies belong to (MX `types.Platform`, only the web Messenger variants).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Platform {
    /// www.facebook.com/messages
    #[default]
    Facebook,
    /// www.messenger.com
    Messenger,
}

impl Platform {
    /// MX `Platform.String()`.
    pub fn as_str(self) -> &'static str {
        match self {
            Platform::Facebook => "facebook",
            Platform::Messenger => "messenger",
        }
    }

    /// MX `PlatformFromString` (also accepts the numeric values of MX `UnmarshalJSON`).
    pub fn from_name(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "facebook" | "2" | "facebook.com" | "www.facebook.com" => Some(Platform::Facebook),
            "messenger" | "3" | "messenger.com" | "www.messenger.com" => Some(Platform::Messenger),
            _ => None,
        }
    }

    /// Platform of a cookie domain such as `.facebook.com` or `www.messenger.com`.
    pub fn from_domain(domain: &str) -> Option<Self> {
        let d = domain
            .trim()
            .trim_start_matches("#HttpOnly_")
            .trim_start_matches('.')
            .to_ascii_lowercase();
        let d = d.split(':').next().unwrap_or_default();
        let is = |host: &str| d == host || d.ends_with(&format!(".{host}"));
        if is("facebook.com") {
            Some(Platform::Facebook)
        } else if is("messenger.com") {
            Some(Platform::Messenger)
        } else {
            None
        }
    }
}

impl fmt::Display for Platform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for Platform {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Platform {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = serde_json::Value::deserialize(d)?;
        let s = match &v {
            serde_json::Value::String(s) => s.clone(),
            serde_json::Value::Number(n) => n.to_string(),
            _ => String::new(),
        };
        Platform::from_name(&s)
            .ok_or_else(|| serde::de::Error::custom(format!("unsupported platform {v}")))
    }
}

/// Cookie jar of one account (MX `cookies.Cookies`). Insertion order is kept for the header.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Cookies {
    platform: Platform,
    values: Vec<(String, String)>,
}

/// Never print cookie values.
impl fmt::Debug for Cookies {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Cookies")
            .field("platform", &self.platform)
            .field("names", &self.names())
            .finish()
    }
}

impl Cookies {
    /// Empty jar for a platform.
    pub fn new(platform: Platform) -> Self {
        Cookies {
            platform,
            values: Vec::new(),
        }
    }

    /// Build from name/value pairs (MX `UpdateValues`), without validation.
    pub fn from_pairs<I, K, V>(platform: Platform, pairs: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        let mut c = Cookies::new(platform);
        for (k, v) in pairs {
            c.set(k, v);
        }
        c
    }

    /// Parse cookies pasted by the user. Accepts:
    /// - a Cookie header (`c_user=1; xs=...`, optionally prefixed with `Cookie:`),
    /// - a JSON object `{"c_user": "...", "xs": "..."}` (or this type's `to_json` format),
    /// - a JSON array as exported by Cookie-Editor / EditThisCookie (objects with
    ///   name/value/domain),
    /// - Netscape cookies.txt, or rows copied from the browser DevTools cookie table.
    ///
    /// The platform is inferred from the cookie domains when present, else Facebook.
    /// Fails if `c_user` or `xs` is missing, naming the missing cookie(s).
    pub fn parse(input: &str) -> anyhow::Result<Self> {
        Self::parse_with_platform(input, None)
    }

    /// Like [`Cookies::parse`], with an explicit platform overriding the inferred one.
    pub fn parse_with_platform(input: &str, platform: Option<Platform>) -> anyhow::Result<Self> {
        let parsed = parse_any(input)?;
        if parsed.entries.is_empty() {
            bail!(
                "no cookies found: paste the Cookie header, a JSON export (Cookie-Editor, \
                 EditThisCookie) or a cookies.txt file of facebook.com or messenger.com"
            );
        }
        let platform = platform
            .or(parsed.platform)
            .or_else(|| infer_platform(&parsed.entries))
            .unwrap_or_default();
        let from_both = parsed
            .entries
            .iter()
            .filter_map(|e| e.platform)
            .any(|p| p != platform);
        let mut cookies = Cookies::new(platform);
        for e in parsed.entries {
            // A full browser export may contain cookies of both sites: keep the chosen one.
            if from_both && e.platform.is_some_and(|p| p != platform) {
                continue;
            }
            let name = e.name.trim();
            let value = unquote(e.value.trim());
            if name.is_empty() {
                continue;
            }
            if !is_cookie_name_valid(name) {
                bail!("invalid cookie name {name:?}");
            }
            if !value.bytes().all(valid_cookie_value_byte) {
                bail!("the value of cookie {name} contains invalid characters");
            }
            cookies.set(name, value);
        }
        cookies.validate()?;
        Ok(cookies)
    }

    /// Check that the cookies needed to log in are present.
    pub fn validate(&self) -> anyhow::Result<()> {
        let missing: Vec<&str> = [COOKIE_C_USER, COOKIE_XS]
            .into_iter()
            .filter(|n| self.get(n).is_none_or(str::is_empty))
            .collect();
        match missing.len() {
            0 => {}
            1 => bail!(
                "the {} cookie is missing: copy all cookies of {} while logged in",
                missing[0],
                self.site()
            ),
            _ => bail!(
                "the {} cookies are missing: copy all cookies of {} while logged in",
                missing.join(" and "),
                self.site()
            ),
        }
        if self.user_id().is_none() {
            bail!("the c_user cookie must be a numeric user ID");
        }
        Ok(())
    }

    fn site(&self) -> &'static str {
        match self.platform {
            Platform::Facebook => "www.facebook.com",
            Platform::Messenger => "www.messenger.com",
        }
    }

    /// `c_user` and `xs` are present (MX `IsLoggedIn` only checks `xs`).
    pub fn is_logged_in(&self) -> bool {
        self.get(COOKIE_XS).is_some_and(|v| !v.is_empty())
            && self.get(COOKIE_C_USER).is_some_and(|v| !v.is_empty())
    }

    /// The `c_user` cookie (MX `GetUserID`, which returns 0 instead of `None`).
    pub fn user_id(&self) -> Option<i64> {
        self.get(COOKIE_C_USER)?
            .trim()
            .parse()
            .ok()
            .filter(|v| *v > 0)
    }

    /// MX `GetMissingCookieNames`: required cookies (`xs`, `c_user`, `datr`) without a value.
    pub fn missing_cookie_names(&self) -> Vec<&'static str> {
        FB_REQUIRED_COOKIES
            .into_iter()
            .filter(|n| self.get(n).is_none_or(str::is_empty))
            .collect()
    }

    /// Value of the Cookie request header (MX `String`): `name=value; name=value`.
    pub fn header(&self) -> String {
        self.values
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ")
    }

    pub fn platform(&self) -> Platform {
        self.platform
    }

    pub fn set_platform(&mut self, platform: Platform) {
        self.platform = platform;
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.values
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn set(&mut self, name: impl Into<String>, value: impl Into<String>) {
        let (name, value) = (name.into(), value.into());
        match self.values.iter_mut().find(|(k, _)| *k == name) {
            Some(slot) => slot.1 = value,
            None => self.values.push((name, value)),
        }
    }

    pub fn remove(&mut self, name: &str) {
        self.values.retain(|(k, _)| k != name);
    }

    /// Sorted names of cookies with a value (MX `GetNames`), safe to log.
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .values
            .iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, _)| k.clone())
            .collect();
        names.sort();
        names
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.values.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// MX `GetViewports`: window size from the `wd` cookie, default 1920x1003.
    pub fn viewports(&self) -> (String, String) {
        if let Some(wd) = self.get(COOKIE_WD) {
            let parts: Vec<&str> = wd.split('x').collect();
            if parts.len() == 2 {
                return (parts[0].to_owned(), parts[1].to_owned());
            }
        }
        ("1920".to_owned(), "1003".to_owned())
    }

    /// Serialize for storage: `{"platform":"facebook","cookies":{"c_user":"...",...}}`.
    pub fn to_json(&self) -> String {
        let mut map = serde_json::Map::new();
        for (k, v) in &self.values {
            map.insert(k.clone(), serde_json::Value::String(v.clone()));
        }
        serde_json::json!({ "platform": self.platform, "cookies": map }).to_string()
    }

    /// Inverse of [`Cookies::to_json`]. Also accepts a plain `{"name": "value"}` object (the MX
    /// `MarshalJSON` format, platform Facebook). Does not require `c_user`/`xs`.
    pub fn from_json(s: &str) -> anyhow::Result<Self> {
        let v: serde_json::Value = serde_json::from_str(s).context("invalid cookie JSON")?;
        let obj = v.as_object().context("cookie JSON must be an object")?;
        let (platform, map) = match obj.get("cookies").and_then(|c| c.as_object()) {
            Some(map) => {
                let platform = match obj.get("platform") {
                    Some(p) => serde_json::from_value(p.clone())?,
                    None => Platform::default(),
                };
                (platform, map)
            }
            None => (Platform::default(), obj),
        };
        let mut c = Cookies::new(platform);
        for (k, v) in map {
            if let Some(v) = json_scalar(v) {
                c.set(k.clone(), v);
            }
        }
        Ok(c)
    }

    /// Apply `Set-Cookie` response headers (MX `UpdateFromResponse`, cookies.go:196): deleted or
    /// expired cookies are removed, others are set. Domain and path are ignored like in MX.
    pub fn update_from_set_cookies<'a>(&mut self, set_cookies: impl IntoIterator<Item = &'a str>) {
        self.update_from_set_cookies_at(set_cookies, unix_now());
    }

    pub(crate) fn update_from_set_cookies_at<'a>(
        &mut self,
        set_cookies: impl IntoIterator<Item = &'a str>,
        now: i64,
    ) {
        for line in set_cookies {
            let Some(c) = SetCookie::parse(line) else {
                continue;
            };
            if c.is_deletion(now) {
                self.remove(&c.name);
            } else {
                self.set(c.name, c.value);
            }
        }
    }
}

/// A parsed `Set-Cookie` header, with Go `net/http` semantics (`readSetCookies`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SetCookie {
    pub name: String,
    pub value: String,
    /// Go `Cookie.MaxAge`: 0 = no Max-Age attribute, <0 = delete now (Max-Age<=0), >0 = seconds.
    pub max_age: i64,
    /// Expires attribute as unix seconds, if present and parseable.
    pub expires: Option<i64>,
}

impl SetCookie {
    pub fn parse(line: &str) -> Option<SetCookie> {
        let mut parts = line.trim().split(';');
        let first = parts.next()?.trim();
        let (name, value) = first.split_once('=')?;
        let name = name.trim();
        if !is_cookie_name_valid(name) {
            return None;
        }
        let value = parse_cookie_value(value, true)?;
        let mut c = SetCookie {
            name: name.to_owned(),
            value: value.to_owned(),
            max_age: 0,
            expires: None,
        };
        for part in parts {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            let (attr, val) = part.split_once('=').unwrap_or((part, ""));
            let Some(val) = parse_cookie_value(val, false) else {
                continue;
            };
            match attr.trim().to_ascii_lowercase().as_str() {
                "max-age" => {
                    let Ok(secs) = val.parse::<i64>() else {
                        continue;
                    };
                    if secs != 0 && val.starts_with('0') {
                        continue;
                    }
                    c.max_age = if secs <= 0 { -1 } else { secs };
                }
                "expires" => c.expires = parse_cookie_date(val),
                _ => {}
            }
        }
        Some(c)
    }

    /// MX: `MaxAge < 0 || (MaxAge == 0 && !Expires.IsZero() && Expires.Before(now))`.
    pub fn is_deletion(&self, now: i64) -> bool {
        self.max_age < 0 || (self.max_age == 0 && self.expires.is_some_and(|e| e < now))
    }
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default()
}

/// Go `isCookieNameValid`: a non-empty HTTP token.
fn is_cookie_name_valid(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_graphic() && !b"()<>@,;:\\\"/[]?={}".contains(&b))
}

/// Go `validCookieValueByte`.
fn valid_cookie_value_byte(b: u8) -> bool {
    (0x20..0x7f).contains(&b) && b != b'"' && b != b';' && b != b'\\'
}

/// Go `parseCookieValue`.
fn parse_cookie_value(raw: &str, allow_double_quote: bool) -> Option<&str> {
    let mut raw = raw;
    if allow_double_quote && raw.len() > 1 && raw.starts_with('"') && raw.ends_with('"') {
        raw = &raw[1..raw.len() - 1];
    }
    raw.bytes().all(valid_cookie_value_byte).then_some(raw)
}

/// Parse a cookie date (`Mon, 02 Jan 2006 15:04:05 GMT` or `Mon, 02-Jan-2006 15:04:05 GMT`)
/// into unix seconds. The zone is taken as UTC.
pub(crate) fn parse_cookie_date(s: &str) -> Option<i64> {
    let s = s.trim();
    let rest = match s.split_once(',') {
        Some((_weekday, rest)) => rest.trim(),
        None => s,
    };
    let rest = rest.replace('-', " ");
    let mut it = rest.split_whitespace();
    let day: i64 = it.next()?.parse().ok()?;
    let month = match it.next()?.to_ascii_lowercase().as_str() {
        "jan" => 1,
        "feb" => 2,
        "mar" => 3,
        "apr" => 4,
        "may" => 5,
        "jun" => 6,
        "jul" => 7,
        "aug" => 8,
        "sep" => 9,
        "oct" => 10,
        "nov" => 11,
        "dec" => 12,
        _ => return None,
    };
    let mut year: i64 = it.next()?.parse().ok()?;
    if year < 100 {
        year += if year < 70 { 2000 } else { 1900 };
    }
    let mut hms = it.next()?.split(':');
    let h: i64 = hms.next()?.parse().ok()?;
    let m: i64 = hms.next()?.parse().ok()?;
    let sec: i64 = hms.next()?.parse().ok()?;
    if !(1..=31).contains(&day) || h > 23 || m > 59 || sec > 60 {
        return None;
    }
    Some(days_from_civil(year, month, day) * 86400 + h * 3600 + m * 60 + sec)
}

/// Days since 1970-01-01 (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

// ---------------------------------------------------------------------------------------------
// Input parsing
// ---------------------------------------------------------------------------------------------

struct Entry {
    name: String,
    value: String,
    /// Platform of the cookie's domain; `None` when the format has no domain.
    platform: Option<Platform>,
}

#[derive(Default)]
struct Parsed {
    entries: Vec<Entry>,
    platform: Option<Platform>,
}

impl Parsed {
    /// Add a cookie; cookies of other sites (domain given but not Facebook/Messenger) are dropped.
    fn push(&mut self, name: &str, value: String, domain: Option<&str>) {
        let platform = match domain.map(str::trim).filter(|d| !d.is_empty()) {
            Some(d) => match Platform::from_domain(d) {
                Some(p) => Some(p),
                None => return,
            },
            None => None,
        };
        self.entries.push(Entry {
            name: name
                .trim()
                .trim_matches(|c| c == '"' || c == '\'')
                .to_owned(),
            value,
            platform,
        });
    }
}

fn infer_platform(entries: &[Entry]) -> Option<Platform> {
    if let Some(p) = entries
        .iter()
        .find(|e| e.name == COOKIE_C_USER)
        .and_then(|e| e.platform)
    {
        return Some(p);
    }
    let mut it = entries.iter().filter_map(|e| e.platform);
    let first = it.next()?;
    it.all(|p| p == first).then_some(first)
}

fn parse_any(input: &str) -> anyhow::Result<Parsed> {
    let mut s = input.trim_start_matches('\u{feff}').trim();
    // A whole paste wrapped in quotes, e.g. copied from a JSON string or a shell command.
    for q in ['"', '\''] {
        if s.len() >= 2 && s.starts_with(q) && s.ends_with(q) {
            s = s[1..s.len() - 1].trim();
        }
    }
    if s.starts_with('{') || s.starts_with('[') {
        match serde_json::from_str::<serde_json::Value>(s) {
            Ok(v) => {
                let mut p = Parsed::default();
                parse_json(&v, &mut p)?;
                return Ok(p);
            }
            Err(e) if s.starts_with('{') => {
                // Not strict JSON (single quotes, trailing commas, JS object): be lenient.
                let p = parse_loose_object(s);
                if p.entries.is_empty() {
                    bail!("the cookies look like JSON but could not be parsed: {e}");
                }
                return Ok(p);
            }
            Err(e) => bail!("the cookies look like JSON but could not be parsed: {e}"),
        }
    }
    if s.lines().any(|l| l.contains('\t')) {
        return Ok(parse_tab_separated(s));
    }
    Ok(parse_header(s))
}

/// Cookie header / `name=value` list separated by `;` or newlines.
fn parse_header(s: &str) -> Parsed {
    let mut p = Parsed::default();
    for line in s.lines() {
        parse_header_line(line, &mut p);
    }
    p
}

const SET_COOKIE_ATTRIBUTES: [&str; 8] = [
    "path", "domain", "expires", "max-age", "secure", "httponly", "samesite", "priority",
];

fn parse_header_line(line: &str, p: &mut Parsed) {
    let mut line = line.trim();
    for prefix in ["cookie:", "set-cookie:"] {
        // `get` and not `[..]`: the prefix length can fall inside a multi-byte
        // character of pasted text ("xin chào c_user=..."), which would panic.
        if line
            .get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
        {
            line = line[prefix.len()..].trim();
        }
    }
    for piece in line.split(';') {
        let piece = piece.trim().trim_end_matches(',');
        let Some((name, value)) = piece.split_once('=') else {
            continue;
        };
        let name = name.trim();
        if SET_COOKIE_ATTRIBUTES.contains(&name.to_ascii_lowercase().as_str()) {
            continue;
        }
        p.push(name, unquote(value.trim()).to_owned(), None);
    }
}

/// Netscape cookies.txt (`domain flag path secure expiry name value`) or rows copied from the
/// DevTools cookie table (`name value domain path ...`).
fn parse_tab_separated(s: &str) -> Parsed {
    let mut p = Parsed::default();
    for line in s.lines() {
        let line = line.trim_end_matches('\r');
        let trimmed = line.trim();
        if trimmed.is_empty() || (trimmed.starts_with('#') && !trimmed.starts_with("#HttpOnly_")) {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        let is_bool = |f: &str| f.eq_ignore_ascii_case("true") || f.eq_ignore_ascii_case("false");
        if fields.len() >= 7 && is_bool(fields[1].trim()) {
            let domain = fields[0].trim().trim_start_matches("#HttpOnly_");
            p.push(fields[5], fields[6].trim().to_owned(), Some(domain));
        } else if fields.len() >= 2 {
            p.push(
                fields[0],
                fields[1].trim().to_owned(),
                fields.get(2).copied(),
            );
        } else {
            parse_header_line(line, &mut p);
        }
    }
    p
}

/// `{c_user: "1", 'xs': '...',}` and similar non-JSON objects.
fn parse_loose_object(s: &str) -> Parsed {
    let mut p = Parsed::default();
    let inner = s.trim().trim_start_matches('{').trim_end_matches('}');
    for piece in inner.split([',', '\n']) {
        let piece = piece.trim();
        let Some((name, value)) = piece.split_once(':').or_else(|| piece.split_once('=')) else {
            continue;
        };
        let value = value.trim();
        let value = value
            .strip_prefix('\'')
            .and_then(|v| v.strip_suffix('\''))
            .unwrap_or(value);
        p.push(name, unquote(value).to_owned(), None);
    }
    p
}

fn parse_json(v: &serde_json::Value, p: &mut Parsed) -> anyhow::Result<()> {
    use serde_json::Value;
    match v {
        Value::Array(items) => {
            for item in items {
                match item {
                    Value::Object(o) => {
                        let field = |names: &[&str]| {
                            names.iter().find_map(|n| o.get(*n)).and_then(json_scalar)
                        };
                        let Some(name) = field(&["name", "Name", "key"]) else {
                            continue;
                        };
                        let value = field(&["value", "Value"]).unwrap_or_default();
                        let domain = field(&["domain", "Domain", "host", "host_key"]);
                        p.push(&name, value, domain.as_deref());
                    }
                    Value::Array(pair) if pair.len() >= 2 => {
                        if let (Some(n), Some(v)) = (json_scalar(&pair[0]), json_scalar(&pair[1])) {
                            p.push(&n, v, None);
                        }
                    }
                    _ => {}
                }
            }
        }
        Value::Object(o) => {
            if let Some(platform) = o.get("platform").and_then(Value::as_str) {
                p.platform = Platform::from_name(platform);
            }
            if let Some(inner @ (Value::Array(_) | Value::Object(_))) = o.get("cookies") {
                return parse_json(inner, p);
            }
            for (name, value) in o {
                if name == "platform" && p.platform.is_some() {
                    continue;
                }
                match value {
                    // {"xs": {"value": "...", "domain": ".facebook.com"}}
                    Value::Object(inner) => {
                        if let Some(v) = inner.get("value").and_then(json_scalar) {
                            let domain = inner.get("domain").and_then(json_scalar);
                            p.push(name, v, domain.as_deref());
                        }
                    }
                    other => {
                        if let Some(v) = json_scalar(other) {
                            p.push(name, v, None);
                        }
                    }
                }
            }
        }
        _ => bail!("cookie JSON must be an object or an array"),
    }
    Ok(())
}

fn json_scalar(v: &serde_json::Value) -> Option<String> {
    match v {
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        serde_json::Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn unquote(s: &str) -> &str {
    let s = s.trim();
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        s[1..s.len() - 1].trim()
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const XS: &str = "12%3AAbCdEf%3A2%3A1700000000%3A-1%3A1234";

    fn check(c: &Cookies, platform: Platform) {
        assert_eq!(c.platform(), platform);
        assert_eq!(c.user_id(), Some(100012345678901));
        assert_eq!(c.get("xs"), Some(XS));
        assert!(c.is_logged_in());
    }

    #[test]
    fn header_string() {
        let c = Cookies::parse(&format!(
            "  c_user=100012345678901; xs={XS}; datr=abc_DEF-123; fr=0x.y=z \n"
        ))
        .unwrap();
        check(&c, Platform::Facebook);
        assert_eq!(c.get("datr"), Some("abc_DEF-123"));
        // value containing '=' is split at the first '=' only
        assert_eq!(c.get("fr"), Some("0x.y=z"));
        assert_eq!(
            c.header(),
            format!("c_user=100012345678901; xs={XS}; datr=abc_DEF-123; fr=0x.y=z")
        );
        assert!(c.missing_cookie_names().is_empty());
    }

    #[test]
    fn header_string_with_prefix_quotes_and_newlines() {
        let c = Cookies::parse(&format!(
            "'Cookie: c_user=\"100012345678901\";\n xs = {XS} ;;  path=/; Secure'"
        ))
        .unwrap();
        check(&c, Platform::Facebook);
        assert_eq!(c.len(), 2);
        assert_eq!(c.missing_cookie_names(), vec!["datr"]);
    }

    /// A multi-byte character across byte 7 or 11 (the prefix lengths) used to panic
    /// and take the whole backend down.
    #[test]
    fn non_ascii_text_before_the_cookies() {
        for text in [
            "xin chào c_user=1; xs=2",
            "Cookieé c_user=1; xs=2",
            "set-cooki😀 c_user=1",
        ] {
            let _ = Cookies::parse(text);
        }
        // The prefix is still taken off, in any case.
        let c = Cookies::parse(&format!("COOKIE: xs={XS}; c_user=100012345678901")).unwrap();
        check(&c, Platform::Facebook);
    }

    #[test]
    fn json_object() {
        let c = Cookies::parse(&format!(
            r#"{{"c_user": 100012345678901, "xs": "{XS}", "presence": null}}"#
        ))
        .unwrap();
        check(&c, Platform::Facebook);
        assert_eq!(c.get("presence"), None);
    }

    #[test]
    fn loose_object() {
        let c =
            Cookies::parse(&format!("{{ c_user: '100012345678901', 'xs': \"{XS}\", }}")).unwrap();
        check(&c, Platform::Facebook);
    }

    #[test]
    fn cookie_editor_array_messenger() {
        let json = format!(
            r#"[
  {{"domain": ".messenger.com", "expirationDate": 1800000000.5, "hostOnly": false,
    "httpOnly": false, "name": "c_user", "path": "/", "sameSite": "no_restriction",
    "secure": true, "session": false, "storeId": "0", "value": "100012345678901"}},
  {{"domain": ".messenger.com", "name": "xs", "value": "{XS}", "httpOnly": true}},
  {{"domain": ".google.com", "name": "NID", "value": "nope"}},
  {{"domain": "www.messenger.com", "name": "wd", "value": "1280x720"}}
]"#
        );
        let c = Cookies::parse(&json).unwrap();
        check(&c, Platform::Messenger);
        assert_eq!(c.get("NID"), None);
        assert_eq!(c.viewports(), ("1280".to_owned(), "720".to_owned()));
        // an explicit platform wins: messenger.com cookies are not valid on facebook.com
        let err = Cookies::parse_with_platform(&json, Some(Platform::Facebook)).unwrap_err();
        assert!(err.to_string().contains("www.facebook.com"), "{err}");
        let c = Cookies::parse_with_platform("c_user=1; xs=2", Some(Platform::Messenger)).unwrap();
        assert_eq!(c.platform(), Platform::Messenger);
    }

    #[test]
    fn mixed_export_keeps_c_user_site() {
        let json = format!(
            r#"[{{"domain": ".facebook.com", "name": "c_user", "value": "100012345678901"}},
               {{"domain": ".facebook.com", "name": "xs", "value": "{XS}"}},
               {{"domain": ".messenger.com", "name": "xs", "value": "other"}},
               {{"domain": ".messenger.com", "name": "c_user", "value": "1"}}]"#
        );
        let c = Cookies::parse(&json).unwrap();
        check(&c, Platform::Facebook);
    }

    #[test]
    fn netscape_cookies_txt() {
        let txt = format!(
            "# Netscape HTTP Cookie File\n# https://curl.se/docs/http-cookies.html\n\n\
             .facebook.com\tTRUE\t/\tTRUE\t1800000000\tc_user\t100012345678901\n\
             #HttpOnly_.facebook.com\tTRUE\t/\tTRUE\t1800000000\txs\t{XS}\n\
             .example.org\tTRUE\t/\tFALSE\t0\txs\tnope\n"
        );
        let c = Cookies::parse(&txt).unwrap();
        check(&c, Platform::Facebook);
        assert_eq!(c.len(), 2);
        let c = Cookies::parse(&txt.replace("facebook.com", "messenger.com")).unwrap();
        check(&c, Platform::Messenger);
    }

    #[test]
    fn devtools_table_rows() {
        let txt = format!(
            "Name\tValue\tDomain\tPath\n\
             c_user\t100012345678901\t.messenger.com\t/\t2027-01-01\t21\t\t✓\n\
             xs\t{XS}\t.messenger.com\t/\n"
        );
        let c = Cookies::parse(&txt).unwrap();
        check(&c, Platform::Messenger);
    }

    #[test]
    fn missing_cookies_are_named() {
        let err = Cookies::parse("c_user=100012345678901; datr=x").unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("xs cookie is missing"), "{msg}");
        let err = Cookies::parse(&format!("xs={XS}")).unwrap_err().to_string();
        assert!(err.contains("c_user cookie is missing"), "{err}");
        let err = Cookies::parse("datr=1").unwrap_err().to_string();
        assert!(err.contains("c_user and xs cookies are missing"), "{err}");
        let err = Cookies::parse("   ").unwrap_err().to_string();
        assert!(err.contains("no cookies found"), "{err}");
        let err = Cookies::parse("c_user=abc; xs=1").unwrap_err().to_string();
        assert!(err.contains("numeric"), "{err}");
        assert!(Cookies::parse("[1, 2").is_err());
        assert!(Cookies::parse("c_user=1; xs=a\u{7f}b").is_err());
    }

    #[test]
    fn json_roundtrip() {
        let mut c = Cookies::parse(&format!("c_user=100012345678901; xs={XS}")).unwrap();
        c.set_platform(Platform::Messenger);
        let json = c.to_json();
        assert!(json.contains("\"platform\":\"messenger\""));
        let back = Cookies::from_json(&json).unwrap();
        assert_eq!(back, c);
        // the storage format is also accepted by parse
        assert_eq!(Cookies::parse(&json).unwrap(), c);
        // plain MX MarshalJSON format
        let plain = Cookies::from_json(r#"{"c_user":"5","xs":"x"}"#).unwrap();
        assert_eq!(plain.platform(), Platform::Facebook);
        assert_eq!(plain.user_id(), Some(5));
        assert!(Cookies::from_json("[]").is_err());
    }

    #[test]
    fn debug_does_not_leak_values() {
        let c = Cookies::parse(&format!("c_user=100012345678901; xs={XS}")).unwrap();
        let dbg = format!("{c:?}");
        assert!(!dbg.contains("AbCdEf"), "{dbg}");
        assert!(dbg.contains("xs"));
    }

    #[test]
    fn set_cookie_parsing() {
        let c = SetCookie::parse(
            "datr=AbC; expires=Tue, 18-Jan-2028 01:39:01 GMT; Max-Age=34560000; path=/; \
             domain=.facebook.com; secure; httponly; SameSite=None",
        )
        .unwrap();
        assert_eq!((c.name.as_str(), c.value.as_str()), ("datr", "AbC"));
        assert_eq!(c.max_age, 34560000);
        assert_eq!(c.expires, Some(1831772341));
        let d = SetCookie::parse(
            "xs=deleted; expires=Thu, 01-Jan-1970 00:00:01 GMT; Max-Age=0; path=/; domain=.facebook.com",
        )
        .unwrap();
        assert_eq!(d.max_age, -1);
        assert!(d.is_deletion(0));
        let e = SetCookie::parse("a=b; Expires=Thu, 01 Jan 1970 00:00:01 GMT").unwrap();
        assert_eq!((e.max_age, e.expires), (0, Some(1)));
        assert!(e.is_deletion(100));
        assert!(!e.is_deletion(0));
        // quoted value, leading-zero max-age ignored like Go
        let q = SetCookie::parse("q=\"v\"; Max-Age=0123").unwrap();
        assert_eq!((q.value.as_str(), q.max_age), ("v", 0));
        assert!(SetCookie::parse("novalue").is_none());
        assert!(SetCookie::parse("bad name=x").is_none());
        assert!(SetCookie::parse("x=a\\b").is_none());
        assert_eq!(parse_cookie_date("garbage"), None);
        assert_eq!(
            parse_cookie_date("Wed, 09 Jun 2021 10:18:14 GMT"),
            Some(1623233894)
        );
    }

    #[test]
    fn update_from_set_cookies() {
        let mut c = Cookies::parse(&format!("c_user=100012345678901; xs={XS}; fr=old")).unwrap();
        c.update_from_set_cookies_at(
            [
                "fr=new; Max-Age=100",
                "sb=fresh; path=/",
                "c_user=deleted; expires=Thu, 01-Jan-1970 00:00:01 GMT; Max-Age=0",
                "presence=x; expires=Thu, 01-Jan-1970 00:00:01 GMT",
            ],
            1_000_000,
        );
        assert_eq!(c.get("fr"), Some("new"));
        assert_eq!(c.get("sb"), Some("fresh"));
        assert_eq!(c.get("c_user"), None);
        assert_eq!(c.get("presence"), None);
        assert!(!c.is_logged_in());
    }

    #[test]
    fn platform_names() {
        assert_eq!(Platform::from_name("Messenger"), Some(Platform::Messenger));
        assert_eq!(Platform::from_name("2"), Some(Platform::Facebook));
        assert_eq!(Platform::from_name("instagram"), None);
        assert_eq!(
            Platform::from_domain(".www.facebook.com"),
            Some(Platform::Facebook)
        );
        assert_eq!(Platform::from_domain("notfacebook.com"), None);
        assert_eq!(
            Platform::from_domain("#HttpOnly_.messenger.com"),
            Some(Platform::Messenger)
        );
        assert_eq!(
            serde_json::to_string(&Platform::Messenger).unwrap(),
            "\"messenger\""
        );
        let p: Platform = serde_json::from_str("3").unwrap();
        assert_eq!(p, Platform::Messenger);
    }
}
