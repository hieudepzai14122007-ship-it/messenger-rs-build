// Ported from mautrix-meta's messagix (pkg/messagix/httpclient/js_module_parser.go and
// modules.go), AGPL-3.0-or-later.
//
// Walks the script tags of the messages page: `envjson` / `__eqmc` raw JSON, the
// `{"require":[...]}` JSON scripts (ScheduledServerJS `__bbox` require/define arrays, Bootloader
// payloads, HasteSupportData) and legacy `requireLazy(...)` scripts, and fills a `PageConfig`.
// The embedded Lightspeed payloads (RelayPrefetchedStreamCache of the LS GraphQL query) are
// collected for decoding.
//
// Deviations from MX, all on inputs where MX panics or gives up: no panics on short arrays or
// nulls, `requireLazy` errors are logged instead of failing the load (MX's requireLazy handler
// passes config IDs to SSJSHandle and fails on every legacy page), empty CSR segments are skipped.

use std::collections::HashMap;

use anyhow::{Context, bail};
use serde_json::Value;

use super::config::{KNOWN_DEFINES, PageConfig};
use super::cookies::Platform;
use super::html::{LinkTag, ScriptTag, find_tags};

/// One embedded Lightspeed payload: the `step` array and the dependency map
/// (`name -> __dr`, MX `DependencyList.ToMap`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LsPayload {
    pub steps: Value,
    pub deps: HashMap<String, String>,
}

/// Result of parsing the page, before the version crawl and `PageConfig::setup`.
#[derive(Debug, Default)]
pub(crate) struct ParsedPage {
    pub config: PageConfig,
    /// Define config IDs (`__dyn` bitmap).
    pub dyn_bits: Vec<i64>,
    /// Bootloader CSR bits (`__csr` bitmap).
    pub csr_bits: Vec<i64>,
    pub ls_payloads: Vec<LsPayload>,
    pub scripts: Vec<ScriptTag>,
    pub links: Vec<LinkTag>,
}

struct ModuleEntry<'a> {
    name: &'a str,
    data: &'a [Value],
}

/// MX `ModuleEntry.UnmarshalJSON`: `["Name", data...]`.
fn module_entry(v: &Value) -> anyhow::Result<ModuleEntry<'_>> {
    let arr = v.as_array().context("module entry is not an array")?;
    let (first, data) = arr.split_first().context("module entry is empty")?;
    let name = match first {
        Value::String(s) => s.as_str(),
        Value::Null => "",
        other => bail!("failed to unmarshal ssjs entry name: {other}"),
    };
    Ok(ModuleEntry { name, data })
}

fn module_list(v: Option<&Value>) -> anyhow::Result<Vec<ModuleEntry<'_>>> {
    match v {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items.iter().map(module_entry).collect(),
        Some(other) => bail!("module list is not an array: {}", type_name(other)),
    }
}

/// MX `BBox`: `{"require": [...], "define": [...]}`.
fn bbox(v: &Value) -> anyhow::Result<(Vec<ModuleEntry<'_>>, Vec<ModuleEntry<'_>>)> {
    match v {
        Value::Object(o) => Ok((
            module_list(o.get("require"))?,
            module_list(o.get("define"))?,
        )),
        Value::Null => Ok((Vec::new(), Vec::new())),
        other => bail!("bbox is not an object: {}", type_name(other)),
    }
}

fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

#[derive(Default)]
struct ModuleParser {
    pc: PageConfig,
    dyn_bits: Vec<i64>,
    csr_bits: Vec<i64>,
    ls: Vec<LsPayload>,
}

/// MX `ModuleParser.Load` after the page fetch (js_module_parser.go:121-158).
pub(crate) fn parse_page(html: &str, platform: Platform) -> anyhow::Result<ParsedPage> {
    let (scripts, links) = find_tags(html);
    let mut m = ModuleParser::default();
    m.pc.platform = platform;
    for tag in &scripts {
        let id = tag.attributes.get("id").map(String::as_str).unwrap_or("");
        match id {
            "envjson" | "__eqmc" => m
                .handle_raw_json(&tag.content, id)
                .context("failed to handle raw JSON")?,
            _ => {
                if tag.content.is_empty() {
                    continue;
                }
                let data = match serde_json::from_str::<Value>(&tag.content) {
                    Ok(Value::Object(o)) => Value::Object(o),
                    Ok(Value::Null) => continue,
                    Ok(_) | Err(_) => {
                        if tag.content.starts_with("requireLazy") {
                            if let Err(e) = m.require_lazy_module(&tag.content) {
                                tracing::warn!("ignoring requireLazy script: {e:#}");
                            }
                        } else {
                            tracing::trace!("skipping non-JSON script tag");
                        }
                        continue;
                    }
                };
                let requires = match data.get("require").map(Some).map(module_list) {
                    Some(Ok(r)) => r,
                    None => Vec::new(),
                    Some(Err(e)) => {
                        tracing::warn!("failed to parse script tag into bbox: {e:#}");
                        continue;
                    }
                };
                for module in &requires {
                    m.handle_module(module)?;
                }
            }
        }
    }
    m.pc.extract_defines();
    Ok(ParsedPage {
        config: m.pc,
        dyn_bits: m.dyn_bits,
        csr_bits: m.csr_bits,
        ls_payloads: m.ls,
        scripts,
        links,
    })
}

impl ModuleParser {
    /// MX `HandleRawJSON` (modules.go:18).
    fn handle_raw_json(&mut self, data: &str, id: &str) -> anyhow::Result<()> {
        let v: Value = serde_json::from_str(data)
            .with_context(|| format!("failed to parse data from {id}"))?;
        match id {
            "envjson" => {
                if let Some(ns) = v.get("routing_namespace").and_then(Value::as_str) {
                    self.pc.routing_namespace = ns.to_owned();
                }
            }
            "__eqmc" => {
                // {"u": "/ajax/qm/?__a=1&__user=0&__comet_req=15&jazoest=21983", ...}
                let ajax_url = v.get("u").and_then(Value::as_str).unwrap_or("");
                let query = ajax_url.split_once('?').map_or("", |(_, q)| q);
                let query = query.split('#').next().unwrap_or("");
                let get = |key: &str| {
                    url::form_urlencoded::parse(query.as_bytes())
                        .find(|(k, _)| k == key)
                        .map(|(_, v)| v.into_owned())
                        .unwrap_or_default()
                };
                self.pc.jazoest = get("jazoest");
                self.pc.comet_req = get("__comet_req");
            }
            _ => {}
        }
        Ok(())
    }

    /// MX `handleModule` (js_module_parser.go:305): top-level `require` entries.
    fn handle_module(&mut self, module: &ModuleEntry<'_>) -> anyhow::Result<()> {
        let data = module.data;
        if data.len() < 3 {
            bail!("module {} has less than 3 data elements", module.name);
        }
        match module.name {
            "ScheduledServerJS" | "ScheduledServerJSWithCSS" => {
                if data[0].as_str() != Some("handle") {
                    bail!("unexpected SSJS command {}", data[0]);
                }
                let items = match &data[2] {
                    Value::Array(items) => items.as_slice(),
                    Value::Null => &[],
                    other => bail!("failed to unmarshal ssjs list: {}", type_name(other)),
                };
                for item in items {
                    self.ssjs_handle(item)
                        .context("failed to handle serverjs module")?;
                }
            }
            "Bootloader" => {
                if data[0].as_str() != Some("handlePayload") {
                    bail!("unexpected Bootloader command {}", data[0]);
                }
                self.handle_bootloader_payload(&data[2])
                    .context("failed to handle bootloader payload")?;
            }
            "HasteSupportData" => self.handle_haste_support_data(&data[2]),
            _ => {}
        }
        Ok(())
    }

    /// MX `SSJSHandle` (modules.go:251).
    fn ssjs_handle(&mut self, data: &Value) -> anyhow::Result<()> {
        match data {
            Value::Array(items) => {
                let entries: anyhow::Result<Vec<_>> = items.iter().map(module_entry).collect();
                let entries = match entries {
                    Ok(e) => e,
                    // MX: `if data[1] == '"' { return nil }`
                    Err(_) if items.first().is_some_and(Value::is_string) => return Ok(()),
                    Err(e) => {
                        return Err(e.context(
                            "failed to unmarshal ssjs data into default_define module entries",
                        ));
                    }
                };
                for entry in &entries {
                    self.handle_config_data(entry)
                        .context("error handling ssjs default define")?;
                }
                Ok(())
            }
            Value::Object(o) => {
                let Some(inner) = o.get("__bbox").filter(|v| !v.is_null()) else {
                    return Ok(());
                };
                let (requires, defines) =
                    bbox(inner).context("failed to unmarshal ssjs data into bbox container")?;
                for r in &requires {
                    self.handle_require(r)
                        .context("error handling ssjs require")?;
                }
                for d in &defines {
                    self.handle_config_data(d)
                        .context("error handling ssjs define")?;
                }
                Ok(())
            }
            Value::Null => Ok(()),
            other => bail!(
                "failed to unmarshal ssjs data into bbox container: {}",
                type_name(other)
            ),
        }
    }

    /// MX `handleConfigData` (modules.go:44): `["Name", [deps], {data}, configID]`.
    fn handle_config_data(&mut self, entry: &ModuleEntry<'_>) -> anyhow::Result<()> {
        let data = entry.data;
        if data.len() < 3 {
            return Ok(());
        }
        let config_id = match &data[2] {
            Value::Null => 0,
            Value::Number(n) => n.as_i64().with_context(|| {
                format!("failed to parse config id from config data {}", entry.name)
            })?,
            other => bail!(
                "failed to parse config id from config data {}: {}",
                entry.name,
                type_name(other)
            ),
        };
        if config_id <= 0 {
            return Ok(());
        }
        self.dyn_bits.push(config_id);
        if KNOWN_DEFINES.contains(&entry.name) {
            self.pc.merge_define(entry.name, &data[1]);
        }
        Ok(())
    }

    /// MX `handleRequire` (modules.go:102): `require` entries inside `__bbox`.
    fn handle_require(&mut self, entry: &ModuleEntry<'_>) -> anyhow::Result<()> {
        let name = if entry.name.starts_with("CometPlatformRootClient@") {
            "CometPlatformRootClient"
        } else {
            entry.name
        };
        let data = entry.data;
        match name {
            "CometPlatformRootClient" => self.handle_comet_root(data),
            "HasteSupportData" => {
                if data.len() >= 3 {
                    self.handle_haste_support_data(&data[2]);
                }
                Ok(())
            }
            "RelayPrefetchedStreamCache" => self.handle_relay_prefetched(data),
            _ => Ok(()),
        }
    }

    /// CometPlatformRootClient: the LS version from the expected GraphQL preloaders.
    fn handle_comet_root(&mut self, data: &[Value]) -> anyhow::Result<()> {
        let comet_type = match data.first() {
            Some(Value::String(s)) => s.as_str(),
            Some(Value::Null) => "",
            _ => bail!("failed to parse comet type from CometPlatformRootClient"),
        };
        let args = data.get(2).unwrap_or(&Value::Null);
        let expected_preloaders = match comet_type {
            "init" => {
                let inner = args
                    .as_array()
                    .context("failed to parse inner array from CometPlatformRootClient")?;
                if inner.len() < 5 {
                    bail!("inner array from CometPlatformRootClient init has less than 5 elements");
                }
                &inner[4]
            }
            "initialize" => match args.get(0).and_then(|a| a.get("expectedPreloaders")) {
                Some(v @ Value::Array(_)) => v,
                _ => {
                    tracing::trace!("expectedPreloaders not found in CometPlatformRootClient");
                    return Ok(());
                }
            },
            other => {
                tracing::trace!(comet_type = other, "unsupported comet data");
                return Ok(());
            }
        };
        let preloaders = match expected_preloaders {
            Value::Array(p) => p.as_slice(),
            Value::Null => &[],
            _ => bail!("failed to parse graphql preload requests from CometPlatformRootClient"),
        };
        for preloader in preloaders {
            let id = preloader
                .get("preloaderID")
                .and_then(Value::as_str)
                .unwrap_or("");
            if !id.starts_with("adp_LSPlatformGraphQLLightspeedRequest") {
                continue;
            }
            let payload = preloader
                .get("variables")
                .and_then(|v| v.get("requestPayload"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let sync: Value = serde_json::from_str(payload)
                .context("failed to parse graphql lightspeed preload request payload")?;
            self.pc.version_id = sync.get("version").and_then(Value::as_i64).unwrap_or(0);
            tracing::debug!(ls_version = self.pc.version_id, "found LSVersion in SSJS");
            break;
        }
        Ok(())
    }

    /// RelayPrefetchedStreamCache: `["next", [], ["adp_<Query>RelayPreloader_<id>",
    /// {"__bbox": {"complete": true, "result": {...}}}]]`.
    fn handle_relay_prefetched(&mut self, data: &[Value]) -> anyhow::Result<()> {
        let Some(args) = data.get(2) else {
            return Ok(());
        };
        let arr = match args {
            Value::Array(a) if a.len() >= 2 => a,
            _ => bail!("RelayPrefetchedStreamCache array has less than 2 elements"),
        };
        let preload_id = match &arr[0] {
            Value::String(s) => s.as_str(),
            Value::Null => "",
            _ => bail!("failed to unmarshal PreloadID for RelayPrefetchedStreamCache"),
        };
        let result = arr[1]
            .get("__bbox")
            .and_then(|b| b.get("result"))
            .filter(|r| !r.is_null());
        let Some(result) = result else {
            return Ok(());
        };
        self.handle_lightspeed_ql_request(result, &parse_graph_method_name(preload_id))
    }

    /// MX `handleLightSpeedQLRequest` (modules.go:195).
    fn handle_lightspeed_ql_request(
        &mut self,
        data: &Value,
        parser_func: &str,
    ) -> anyhow::Result<()> {
        let request = match parser_func {
            "LSPlatformGraphQLLightspeedRequestForIGDQuery" => data
                .get("data")
                .and_then(|d| d.get("lightspeed_web_request_for_igd")),
            "LSPlatformGraphQLLightspeedRequestQuery" => data
                .get("data")
                .and_then(|d| d.get("viewer"))
                .and_then(|v| v.get("lightspeed_web_request")),
            _ => return Ok(()),
        };
        let Some(request) = request.filter(|r| !r.is_null()) else {
            return Ok(());
        };
        let payload = request.get("payload").and_then(Value::as_str).unwrap_or("");
        if payload.is_empty() {
            return Ok(());
        }
        let ls: Value = serde_json::from_str(payload).context(
            "messagix-moduleparser: failed to unmarshal lsPayloadStr into LightSpeedData",
        )?;
        self.ls.push(LsPayload {
            steps: ls.get("step").cloned().unwrap_or(Value::Null),
            deps: dependencies_to_map(request.get("dependencies")),
        });
        Ok(())
    }

    /// MX `handleHasteSupportData` (modules.go:184).
    fn handle_haste_support_data(&mut self, data: &Value) {
        const PATHS: [(&str, &str, &str); 4] = [
            ("gkxData", "9575", "result"),
            ("qexData", "2933", "r"),
            ("qexData", "2960", "r"),
            ("qexData", "848", "r"),
        ];
        let Some(items) = data.as_array() else {
            return;
        };
        for item in items {
            for (a, b, c) in PATHS {
                let v = item.get(a).and_then(|v| v.get(b)).and_then(|v| v.get(c));
                if v == Some(&Value::Bool(true)) {
                    tracing::debug!(path = %format!("{a}.{b}.{c}"), "Messenger open write is enabled");
                    self.pc.messenger_open_write = true;
                }
            }
        }
    }

    /// MX `HandleBootloaderPayload` (modules.go:296).
    fn handle_bootloader_payload(&mut self, payload: &Value) -> anyhow::Result<()> {
        let items = match payload {
            Value::Array(items) => items.as_slice(),
            Value::Null => &[],
            other => bail!("bootloader payload is not an array: {}", type_name(other)),
        };
        let phd_on = self.pc.bootloader_phd_on();
        for item in items {
            let Some(obj) = item.as_object() else {
                continue;
            };
            if let Some(csr) = obj.get("csrUpgrade").and_then(Value::as_str) {
                let bits = parse_csr_bits(csr)?;
                self.csr_bits.extend(bits);
            }
            if let Some(map) = obj.get("rsrcMap").and_then(Value::as_object) {
                for v in map.values() {
                    let c = v.get("c").and_then(Value::as_i64).unwrap_or(0);
                    let should_add = (phd_on && c == 2) || (!phd_on && c != 0);
                    if should_add {
                        let p = v.get("p").and_then(Value::as_str).unwrap_or("");
                        self.csr_bits.extend(parse_csr_bits(p)?);
                    }
                }
            }
        }
        Ok(())
    }

    /// MX `requireLazyModule` (js_module_parser.go:208).
    fn require_lazy_module(&mut self, data: &str) -> anyhow::Result<()> {
        let rest = data
            .strip_prefix("requireLazy(")
            .context("not a requireLazy call")?;
        let first = rest.split("],").next().unwrap_or("");
        let names: Vec<String> = serde_json::from_str(&format!("{first}]"))
            .context("failed to get module names from requireLazy module")?;
        for name in names {
            match name.as_str() {
                "__bigPipe" => {
                    if data.len() < 5000 {
                        continue;
                    }
                    let Some(after) = data.split("bigPipe.onPageletArrive(").nth(1) else {
                        continue;
                    };
                    let handle = after.split(");requireLazy").next().unwrap_or("");
                    let cut = handle.len().saturating_sub(6);
                    let handle = handle.get(..cut).context("bad BigPipe data")?;
                    let handle = preprocess_js_object(handle);
                    let big: Value = serde_json::from_str(&handle)
                        .context("failed to unmarshal BigPipe data")?;
                    let (_, defines) = bbox(big.get("jsmods").unwrap_or(&Value::Null))?;
                    for d in &defines {
                        let arg = d.data.get(2).context("BigPipe define is too short")?;
                        self.ssjs_handle(arg)
                            .context("failed to handle serverjs module")?;
                    }
                }
                "ServerJS" => {
                    let Some(after) = data.split(".handle({").nth(1) else {
                        continue;
                    };
                    let handle = format!("{{{}", after.split(");requireLazy").next().unwrap_or(""));
                    let v: Value = serde_json::from_str(&handle)
                        .context("failed to unmarshal ServerJS handle data")?;
                    let (_, defines) = bbox(&v)?;
                    for d in &defines {
                        let arg = d.data.get(2).context("ServerJS define is too short")?;
                        self.ssjs_handle(arg)
                            .context("failed to handle serverjs module")?;
                    }
                }
                "HasteSupportData" => {
                    let parts: Vec<&str> = data.split(".handle({").collect();
                    if parts.len() <= 2 {
                        continue;
                    }
                    let handle =
                        format!("{{{}", parts[2].split(");requireLazy").next().unwrap_or(""));
                    let cut = handle.len().saturating_sub(5);
                    let handle = handle.get(..cut).context("bad HasteSupportData")?;
                    let v: Value = serde_json::from_str(handle)
                        .context("failed to unmarshal HasteSupportData handle data")?;
                    let (_, defines) = bbox(&v)?;
                    for d in &defines {
                        let arg = d
                            .data
                            .get(2)
                            .context("HasteSupportData define is too short")?;
                        self.ssjs_handle(arg)
                            .context("failed to handle hastesupportdata module")?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

/// MX `parseGraphMethodName`: `adp_LSPlatformGraphQLLightspeedRequestQueryRelayPreloader_x`
/// -> `LSPlatformGraphQLLightspeedRequestQuery`.
pub(crate) fn parse_graph_method_name(name: &str) -> String {
    let s = name.replace("adp_", "");
    s.split("RelayPreloader_").next().unwrap_or("").to_owned()
}

/// MX `DependencyList.ToMap`: `[{"name": n, "value": {"__dr": r}}]` -> `{n: r}`.
pub(crate) fn dependencies_to_map(v: Option<&Value>) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for dep in v.and_then(Value::as_array).into_iter().flatten() {
        let Some(name) = dep.get("name").and_then(Value::as_str) else {
            continue;
        };
        let reference = dep
            .get("value")
            .and_then(|v| v.get("__dr"))
            .and_then(Value::as_str)
            .unwrap_or("");
        map.insert(name.to_owned(), reference.to_owned());
    }
    map
}

/// MX `parseCSRBit`: `":12,0,345"` -> `[12, 345]` (the first character is dropped).
fn parse_csr_bits(s: &str) -> anyhow::Result<Vec<i64>> {
    let skip = s.chars().next().map_or(0, char::len_utf8);
    let mut bits = Vec::new();
    for part in s[skip..].split(',') {
        if part.is_empty() {
            continue;
        }
        let n: i32 = part
            .parse()
            .with_context(|| format!("messagix-moduleparser: failed to parse csrbit {part:?}"))?;
        if n > 0 {
            bits.push(i64::from(n));
        }
    }
    Ok(bits)
}

fn is_js_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0c)
}

/// MX `methods.PreprocessJSObject`: quote unquoted object keys, i.e. the regex
/// `(\s*{|\s*,\s*)\s*([a-zA-Z0-9_]+)\s*:` replaced with `$1 "$2":`.
pub(crate) fn preprocess_js_object(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len() + 64);
    let mut i = 0;
    let mut copied = 0;
    while i < b.len() {
        if let Some((g1_end, key, end)) = match_js_key(b, i) {
            out.push_str(&s[copied..i]);
            out.push_str(&s[i..g1_end]);
            out.push_str(" \"");
            out.push_str(&s[key.0..key.1]);
            out.push_str("\":");
            i = end;
            copied = end;
        } else {
            i += 1;
        }
    }
    out.push_str(&s[copied..]);
    out
}

fn match_js_key(b: &[u8], start: usize) -> Option<(usize, (usize, usize), usize)> {
    let skip = |mut j: usize| {
        while j < b.len() && is_js_space(b[j]) {
            j += 1;
        }
        j
    };
    let j = skip(start);
    let g1_end = match b.get(j)? {
        b'{' => j + 1,
        b',' => skip(j + 1),
        _ => return None,
    };
    let ks = skip(g1_end);
    let mut ke = ks;
    while ke < b.len() && (b[ke].is_ascii_alphanumeric() || b[ke] == b'_') {
        ke += 1;
    }
    if ke == ks {
        return None;
    }
    let colon = skip(ke);
    (b.get(colon) == Some(&b':')).then_some((g1_end, (ks, ke), colon + 1))
}

/// The regex `__d\("LSVersion"[^)]+\)\{\w\.exports="(\d+)"\}` of MX `crawlJavascriptFile`.
pub(crate) fn find_ls_version(js: &str) -> Option<i64> {
    const START: &str = "__d(\"LSVersion\"";
    let b = js.as_bytes();
    let mut from = 0;
    while let Some(off) = js[from..].find(START) {
        let p = from + off;
        from = p + START.len();
        let mut k = from;
        while k < b.len() && b[k] != b')' {
            k += 1;
        }
        if k == from || k >= b.len() {
            continue;
        }
        let rest = &b[k..];
        if rest.len() < 3
            || rest[1] != b'{'
            || !(rest[2].is_ascii_alphanumeric() || rest[2] == b'_')
        {
            continue;
        }
        let Some(tail) = js[k + 3..].strip_prefix(".exports=\"") else {
            continue;
        };
        let digits: &str = &tail[..tail.bytes().take_while(u8::is_ascii_digit).count()];
        if digits.is_empty() || !tail[digits.len()..].starts_with("\"}") {
            continue;
        }
        if let Ok(v) = digits.parse() {
            return Some(v);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graph_method_name() {
        assert_eq!(
            parse_graph_method_name(
                "adp_LSPlatformGraphQLLightspeedRequestQueryRelayPreloader_6571a3f2e4c5b0"
            ),
            "LSPlatformGraphQLLightspeedRequestQuery"
        );
        assert_eq!(parse_graph_method_name("plain"), "plain");
    }

    #[test]
    fn csr_bits() {
        assert_eq!(parse_csr_bits(":12,0,345").unwrap(), vec![12, 345]);
        assert_eq!(parse_csr_bits("").unwrap(), Vec::<i64>::new());
        assert_eq!(parse_csr_bits(":").unwrap(), Vec::<i64>::new());
        assert_eq!(parse_csr_bits("é1,-2").unwrap(), vec![1]);
        assert!(parse_csr_bits(":1,x").is_err());
    }

    #[test]
    fn js_object_keys() {
        assert_eq!(
            preprocess_js_object(
                r#"{displayResources:["a"],id:"last_response", phase:63,jsmods:{define:[]}}"#
            ),
            // `$1 "$2":` keeps the space after the comma in $1, like the Go regexp
            r#"{ "displayResources":["a"], "id":"last_response",  "phase":63, "jsmods":{ "define":[]}}"#
        );
        // already quoted keys and values are left alone
        assert_eq!(preprocess_js_object(r#"{"a":1}"#), r#"{"a":1}"#);
        assert_eq!(preprocess_js_object("{ a : 1 }"), "{ \"a\": 1 }");
        assert_eq!(preprocess_js_object(""), "");
    }

    #[test]
    fn ls_version_regex() {
        let js = r#"__d("Other",[],(function(a,b,c){c.exports="1"}),66);__d("LSVersion",[],(function(a,b,c,d,e,f){a.exports="9477666248971112"}),66);"#;
        assert_eq!(find_ls_version(js), Some(9477666248971112));
        assert_eq!(find_ls_version(r#"__d("LSVersion")"#), None);
        assert_eq!(
            find_ls_version(r#"__d("LSVersion",x){ab.exports="1"}"#),
            None
        );
        assert_eq!(
            find_ls_version(r#"__d("LSVersion",x){a.exports="12"} "#),
            Some(12)
        );
        assert_eq!(find_ls_version("nothing"), None);
    }

    #[test]
    fn dependencies() {
        let v = serde_json::json!([
            {"name": "__ls_test", "value": {"__dr": "LSTest"}},
            {"name": "nodr", "value": {}},
            {"bad": 1}
        ]);
        let m = dependencies_to_map(Some(&v));
        assert_eq!(m.len(), 2);
        assert_eq!(m["__ls_test"], "LSTest");
        assert_eq!(m["nodr"], "");
    }
}
