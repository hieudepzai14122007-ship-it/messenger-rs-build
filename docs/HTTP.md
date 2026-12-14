# Web HTTP layer (as ported in `src/proto/http`)

Cookies, the HTTP client and the messages page load. Ported from mautrix-meta
`pkg/messagix` (Go, AGPL-3.0): `cookies/`, `useragent/`, `endpoints/facebook.go`,
`httpclient/` (`http.go`, `js_module_parser.go`, `modules.go`, `configs.go`, `graphql.go`),
`client.go` and `configs.go`. Cited below as `file.go:line` (paths relative to
`pkg/messagix/`). Instagram, MessengerLite, bloks and login-form paths are not ported.

## Files

| File | What | MX source |
|---|---|---|
| `cookies.rs` | `Platform`, `Cookies` (parse, store, Set-Cookie updates) | `cookies/cookies.go`, `types/platform.go` |
| `useragent.rs` | Chrome 157 / Linux UA and client hints | `useragent/useragent.go` |
| `endpoints.rs` | URLs per platform | `endpoints/facebook.go:17` |
| `client.rs` | `HttpClient`: headers, retries, redirects | `httpclient/http.go` |
| `html.rs` | `<script>` / `<link>` tokenizer | `js_module_parser.go:339` `findTags` |
| `parser.rs` | page modules (ScheduledServerJS, Bootloader, ...) | `js_module_parser.go`, `modules.go` |
| `config.rs` | `PageConfig`, jazoest, `__s`, bitmaps | `types/configs.go`, `httpclient/configs.go`, `crypto/bitmap.go`, `methods/methods.go` |
| `graphql.rs` | form query, GraphQL and LS-over-GraphQL requests | `http.go:361`, `graphql.go:192,255`, `graphql/docs.go` |
| `error.rs` | `HttpError`, `is_session_expired` | `http.go:397-483`, `graphql.go` |
| `mod.rs` | `load_messages_page` | `client.go:190`, `js_module_parser.go:106` |

## Cookies (`Cookies::parse`)

Accepted input, detected automatically:

- a `Cookie` header (`c_user=1; xs=...`, a leading `Cookie:` is dropped);
- a JSON object (`{"c_user": "...", "xs": "..."}`), or the app's storage form
  `{"platform": "facebook", "cookies": {...}}` (`to_json` / `from_json`);
- a JSON array export (Cookie-Editor, EditThisCookie, `{name, value, domain}` objects);
- Netscape `cookies.txt` (7 tab-separated columns, `#HttpOnly_` prefix) and the tab-separated
  table copied from the browser DevTools.

The platform comes from the cookie domains (`messenger.com` -> Messenger, otherwise Facebook,
the default). Cookies of other sites are dropped. When an export holds both sites, only the
chosen platform's cookies are kept. `parse_with_platform(input, Some(p))` forces one.
`c_user` and `xs` are required (error names the missing ones); `c_user` must be numeric.
`datr` is reported by `missing_cookie_names` (MX `FBRequiredCookies`, `cookies.go:48`) but not
required. `Debug` prints cookie names only.

`update_from_set_cookies` follows MX `UpdateFromResponse` (`cookies.go:196`) with Go's
`readSetCookies` semantics: a cookie with `Max-Age <= 0`, or no Max-Age and an `Expires` in the
past, is removed; others are set.

## Endpoints (`endpoints/facebook.go:17`)

| Field | facebook.com | messenger.com |
|---|---|---|
| `host` | `www.facebook.com` | `www.messenger.com` |
| `base` (MX `base_url`) | `https://www.facebook.com` | `https://www.messenger.com` |
| `messages` (page loaded) | `{base}/messages` | `{base}/` |
| `graphql` | `{base}/api/graphql/` | same |
| `dgw_lightspeed` | `https://gateway.facebook.com/ws/lightspeed` | `https://gateway.messenger.com/ws/lightspeed` |

`dgw_lightspeed_wss()` returns it as `wss://`. Also `thread`, `cookie_consent`,
`media_upload`, `web_push`, `e2ee_ws_url`, `icdc_register`, `logout` (messenger.com only);
`get(name)` looks up by the MX key.

## Requests (`http.go`)

- reqwest 0.13 with rustls; certificates are checked against the OS store
  (rustls-platform-verifier). `HTTPS_PROXY` is honoured. No Chrome TLS/HTTP2 fingerprint.
- Two clients: normal (60 s total, 20 s read/header, `http.go:104`) and LS sync (90 s / 60 s,
  `http.go:130,291`), connect 20 s. reqwest has no response-header timeout, so the read timeout
  stands in for it.
- `make_request` retries (`http.go:554`): up to 5 attempts (`MaxHTTPRetries`), backoff
  3 s x attempt, doubled on 429. Errors that are permanent or a status < 500 other than 429
  are not retried.
- Redirects are followed by hand like Go's `http.Client` (max 5; 301-303 become GET without
  body; `cookie`/`authorization` dropped when leaving the initial host; Go referer rules) and
  each hop is checked like `checkHTTPRedirect` (`http.go:485`):
  `/challenge/` -> `ChallengeRequired`, `/accounts/suspended/` -> `AccountSuspended`,
  `/consent/`, `/terms/unblock/`, `/privacy/consent/*` -> `ConsentRequired`, `/checkpoint/`
  -> `CheckpointRequired`, an `xs`/`sessionid` cookie being deleted or `/login.php` ->
  `TokenInvalidated` (session expired).
- Cookies are updated from every response's `Set-Cookie` headers.
- URLs are logged with their query string removed. Cookie values, `fb_dtsg`, `lsd` and `xs`
  are never logged.

### Headers (`BuildHeaders`, `http.go:709`)

Page load (`with_cookies`, document): `dpr: 1`, `viewport-width` (from the `wd` cookie, default
1920), `sec-ch-ua`, `sec-ch-ua-mobile: ?0`, `sec-ch-ua-platform: "Linux"`,
`sec-ch-ua-platform-version`, `sec-ch-ua-model: ""`, `sec-ch-ua-full-version-list`,
`sec-ch-prefers-color-scheme: light`, `upgrade-insecure-requests: 1`, `user-agent`,
`accept: text/html,...`, `x-asbd-id: 359341`, `sec-fetch-site: none`,
`sec-fetch-mode: navigate`, `sec-fetch-user: ?1`, `sec-fetch-dest: document` (MX: required, or
the page omits the CSR bitmap data), `accept-language: en-US,en;q=0.9`, `cookie`.

XHR (`document = false`): same client hints, `accept: */*`, `x-fb-lsd` (once the page is
loaded), no sec-fetch navigation headers. GraphQL (`graphql.go:192`) adds
`x-fb-friendly-name`, `sec-fetch-dest: empty`, `sec-fetch-mode: cors`,
`sec-fetch-site: same-origin`, `origin: {base}`, `referer: {messages}/`.

### Form query (`NewHTTPQuery`, `http.go:361`)

`__user`, `__a=1`, `__req` (base 36 counter from 1), `__hs`, `dpr`, `__ccg`, `__rev`, `__s`,
`__hsi`, `__dyn`, `__csr`, `__comet_req`, `fb_dtsg`, `jazoest`, `lsd`, `__spin_r`, `__spin_b`,
`__spin_t`, `__aaid=0`; GraphQL adds `fb_api_caller_class`, `fb_api_req_friendly_name`,
`variables`, `server_timestamps=true`, `doc_id`. Encoded like Go `url.Values.Encode` (sorted
keys, `QueryEscape`), empty values omitted. Responses lose their `for (;;);` prefix.
`make_ls_request` (`graphql.go:255`) posts `LSPlatformGraphQLLightspeedRequestQuery`
(doc `9697184873702141`) and decodes `data.viewer.lightspeed_web_request` into an `LsTable`.

## Page load (`load_messages_page`, `client.go:190`)

1. No `c_user`/`xs` cookie -> `TokenInvalidated` without any request.
2. GET `endpoints.messages` with document headers (`fetchPageData`, `http.go:686`). A 500 is
   `PageInternalServerError`.
3. messenger.com only: `"USER_ID":"0"` in the HTML -> session expired
   (`js_module_parser.go:117`, `ErrUserIDIsZero`).
4. Parse the HTML (below). No `CurrentUserInitialData` -> parse error. `ACCOUNT_ID` empty or
   `"0"` -> session expired (MX `setupConfigs` stops when not authenticated). An account that
   differs from `c_user` -> error (MX connector `login.go`).
5. No LS version on the page -> fetch the preloaded JS files (`<link as="script">`, then
   `<script src="https://...">`) until one matches `__d("LSVersion"...){x.exports="N"}`
   (`js_module_parser.go:160-199`, `:286`). None -> `VersionIdNotFound`.
6. `PageConfig::setup` (`httpclient/configs.go:42`): `__s`, `__dyn`, `__csr`, jazoest
   fallback.
7. Decode all embedded LS payloads into one `LsTable`, take `parent_thread_keys` from
   `LSThreadsRangesQuery` (`configs.go:60`), store the config in the client for later
   GraphQL requests.

The logged-out cases of steps 1, 3 and 4 and the expired-session redirects are
`HttpError::TokenInvalidated`, shown as "session expired or not logged in, log in again
(...)". `is_session_expired(&err)` is true for those and for GraphQL error 1357001
("please log in"); parse errors and an account mismatch are not session errors.

### HTML parsing (`js_module_parser.go:106-199`, `modules.go`)

- Tags: every `<script>` with its attributes and text (`,BootloaderConfig` replaced by `,`, as
  MX does) and every `<link>` (`findTags`, `:339`).
- `<script id="envjson">` -> `routing_namespace`; `<script id="__eqmc">` -> the `u` ajax URL,
  whose query gives `jazoest` and `__comet_req` (`HandleRawJSON`, `modules.go:18`).
- Other scripts starting with `{"require":` are JSON. Top-level `require` entries
  (`handleModule`, `:305`):
  - `ScheduledServerJS` / `ScheduledServerJSWithCSS` `handle` -> `SSJSHandle`
    (`modules.go:251`): `{__bbox: {require, define}}` or a plain define list.
  - `Bootloader` `handlePayload` -> `HandleBootloaderPayload` (`modules.go:296`): `csrUpgrade`
    bits and `rsrcMap` entries with `c` set (and `p` bits when `BootloaderConfig.phdOn`)
    feed `__csr`.
  - `HasteSupportData` -> `messenger_open_write` (gkx 9575 or qex 2933/2960/848,
    `modules.go:184`).
- Defines `["Name", [], {data}, configID]` (`handleConfigData`, `modules.go:44`): every
  `configID > 0` goes into `__dyn`; known names (`types/configs.go:260`) are kept in
  `PageConfig.defines` and read into typed fields (table below).
- Requires inside `__bbox` (`handleRequire`, `modules.go:102`):
  `CometPlatformRootClient` (`init` args[4] / `initialize` args[0] `expectedPreloaders`) ->
  `version_id` from `requestPayload.version`; `RelayPrefetchedStreamCache` `next` with
  `adp_LSPlatformGraphQLLightspeedRequestQueryRelayPreloader_*` -> the LS payload
  (`data.viewer.lightspeed_web_request.payload`, a JSON string with `step`, plus
  `dependencies` `[{name, value: {__dr}}]`) (`modules.go:195`); an `LSVersion` define also
  sets `version_id`.
- Legacy `requireLazy([...], ...)` scripts (`requireLazyModule`, `:208`) are parsed when
  possible and otherwise skipped (MX fails the load).

### Where each value comes from

| `PageConfig` field | Source |
|---|---|
| `user_id`, `name`, `app_id`, `current_user` | define `CurrentUserInitialData` (`ACCOUNT_ID`, `NAME`, `APP_ID`, ...) |
| `lsd` | define `LSD.token` (also the `x-fb-lsd` header) |
| `fb_dtsg`, `dtsg_async_get_token` | define `DTSGInitData` (`DTSGInitialData` as fallback) |
| `jazoest`, `comet_req` | `__eqmc` ajax URL; else jazoest = `"2"` + sum of the UTF-16 code units of `fb_dtsg` (SprinkleConfig version 2) |
| `routing_namespace` | `envjson` |
| `version_id` | CometPlatformRootClient preloader, `LSVersion` define, or the JS crawl |
| `sync_params.{mailbox,contact,e2ee}` | define `LSPlatformMessengerSyncParams` (JSON strings) |
| `parent_thread_keys` | page LS data, `LSThreadsRangesQuery` |
| `site` (`__spin_r/b/t`, `__hs`, `__hsi`, `__rev`, `pr`) | define `SiteData` |
| `connection_class` (`__ccg`) | define `WebConnectionClassServerGuess` |
| `mqtt`, `mqtt_device_id` | defines `MqttWebConfig`, `MqttWebDeviceID.clientID` |
| `device_id` | `IGDMqttWebDeviceID.clientId`, else `MqttWebDeviceID.clientID` (MX `updateSocketIDs`) |
| `dgw`, `dgw_logging_id` (always true), `dgw_app_stream_group` (always `None`) | define `DGWWebConfig`; MX `NewClient` socket options |
| `messenger_web_init`, `sprinkle`, `server_nonce`, `locale` | `MessengerWebInitData`, `SprinkleConfig`, `ServerNonce`, `IntlCurrentLocale` |
| `messenger_open_write` | `HasteSupportData` |
| `web_session_id` (`__s`) | random, `xxxxxx:xxxxxx:xxxxxx` (lowercase base 36, `methods.go:37`) |
| `dyn_bitmap` / `csr_bitmap` | Elias-gamma run-length bitmap of the define IDs / CSR bits, 6 bits per char from `0-9a-zA-Z-_` (`crypto/bitmap.go`) |

## Tests

`src/proto/http/testdata/facebook_logged_out.html` is trimmed from the real logged-out
`https://www.facebook.com/` page (no cookies sent); `messages_logged_in_synthetic.html` is
hand-made in the same format with fake IDs and tokens. The tests cover every cookie format,
header sets, redirect rules, the form encoding, jazoest (real page: LSD
`AdSD5UXPv8E593S3rF542lLFC0s` -> `21983`, as in its `__eqmc`), bitmaps, extraction of every
field above, LS payload decoding, malformed pages (no panics) and the session-expired path.
`fake_cookies_live` (ignored) loads the real page with fake cookies and needs network access.
