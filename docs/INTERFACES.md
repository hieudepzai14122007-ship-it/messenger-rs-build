# messenger-native: module contracts (stage 1)

A native Rust Messenger client (no webview). Protocol ported from mautrix-meta's
`pkg/messagix` (Go, AGPL-3.0), checked out read-only at
`/tmp/claude-0/s/170464879538/scratchpad/ref/meta/pkg/messagix` (called `MX` below).
Port behaviour faithfully: field names, JSON shapes, header names, magic numbers
and ordering matter, because Facebook's servers are strict. Do not invent protocol
details; when the Go code does something, do the same.

Crate: `/home/user/messenger-native`, edition 2024, Rust 1.88+. Async runtime: tokio.
Errors: `anyhow` at boundaries, `thiserror` for typed module errors. Logging: `tracing`
(never log cookie values, tokens or message text at info level; trace level is fine for
payloads, but redact `cookie`, `fb_dtsg`, `lsd`, `xs`).

Stage 1 scope: cookie login, chat list, read and send text in non-E2EE chats.

```
src/
  main.rs            UI entry (agent D)
  model.rs           shared app types (exists, do not change without reason)
  backend.rs         runtime bridging UI <-> protocol (lead)
  ui/                egui UI (agent D)
  proto/
    mod.rs           declares submodules (lead)
    dgw/             DGW realtime socket            (agent A)  <- MX/dgw
    lightspeed.rs    LS step decoder               (agent B)  <- MX/lightspeed
    table/           LS table row types            (agent B)  <- MX/table
    http/            cookies, HTTP client, page    (agent C)  <- MX/cookies, MX/httpclient, MX/useragent, MX/configs.go
    socket/          LS request tasks + queries    (lead)     <- MX/socket, MX/taskManager.go
    sync.rs          sync manager                  (lead)     <- MX/syncManager.go
    client.rs        glue                          (lead)     <- MX/client.go, MX/socket.go
```

## proto::dgw (agent A)

```rust
pub struct SocketOptions {
    pub ws_url: String,          // "wss://gateway.facebook.com/ws/lightspeed" (MX endpoints dgw_lightspeed, https->wss)
    pub origin: String,          // "https://www.facebook.com"
    pub cookie_header: String,   // full Cookie header value
    pub user_agent: String,
    pub facebook: bool,          // web facebook.com/messenger.com => true (x-dgw-authtype 1:0)
    pub logging_id: bool,
    pub app_stream_group: Option<String>,
    pub app_id: String,
    pub user_id: String,
    pub device_id: String,       // uuid v4, stable per install
}

#[derive(Debug, thiserror::Error)]
pub enum DgwError { /* NotOpen, AlreadyOpen, Dial(String), Unauthorized, Deauth, Drain,
                       PongTimeout, AckTimeout, ResponseTimeout, Closed(String), Protocol(String), ... */ }
impl DgwError { pub fn is_unauthorized(&self) -> bool; }

#[derive(Clone)] pub struct Socket { /* Arc inside */ }
impl Socket {
    pub fn new(opts: SocketOptions) -> Self;
    /// Dial and start the read/write/ping tasks. Returns Ok once the socket is ready for
    /// streams (the point where MX calls OnConnect).
    pub async fn connect(&self) -> Result<(), DgwError>;
    /// Resolves when the current connection ends, with the reason.
    pub async fn closed(&self) -> DgwError;
    pub fn is_connected(&self) -> bool;
    /// MX DoOneOffStream.
    pub async fn one_off(&self, payload: Vec<u8>, no_ack_or_data: bool) -> Result<Vec<u8>, DgwError>;
    /// MX EstablishStream. Incoming data frames of the stream go to `init.frames`.
    pub async fn establish_stream(&self, init: StreamInit) -> Result<PersistentStream, DgwError>;
    pub async fn disconnect(&self);
}
pub struct StreamInit {
    pub parameters: serde_json::Value,
    pub init_payload: Vec<u8>,
    pub log_name: String,
    pub frames: tokio::sync::mpsc::UnboundedSender<Vec<u8>>,
    /// Called (once) when the stream ends.
    pub on_close: Option<Box<dyn FnOnce(String) + Send>>,
}
#[derive(Clone)] pub struct PersistentStream { /* ... */ }
impl PersistentStream {
    pub fn id(&self) -> u16;
    pub async fn send_data(&self, payload: Vec<u8>) -> Result<(), DgwError>;
    pub async fn send_data_no_ack(&self, payload: Vec<u8>) -> Result<(), DgwError>;
    pub async fn end_data(&self) -> Result<(), DgwError>;
}
```
WebSocket: tokio-tungstenite with `rustls-tls-native-roots`; honour `HTTPS_PROXY` (CONNECT
tunnel) if set, because users behind proxies exist and our CI sandbox requires it.
The HTTP-stream fallback (MX HTTPStreamOptions) is not needed.

## proto::lightspeed + proto::table (agent B)

```rust
// lightspeed.rs
pub fn sp_to_dep_map(sp: &[String]) -> HashMap<String, String>;      // MX table.SPToDepMap
pub fn decode_steps(steps: &serde_json::Value, deps: &HashMap<String, String>) -> LsTable;
/// Parse a PublishResponseData `payload` string (JSON with "steps") + its `sp` list.
pub fn parse_publish_payload(payload: &str, sp: &[String]) -> anyhow::Result<LsTable>;

// table/mod.rs
#[derive(Debug, Default, Clone)]
pub struct LsTable { /* one Vec per supported LS function, snake_case of the MX field name,
                        e.g. pub ls_insert_message: Vec<LsInsertMessage>,
                        plus pub unknown: Vec<String> (names of unhandled functions) */ }
```
Row structs mirror MX table structs (same fields and argument indices), at least for every
table used by MX syncManager.go, socket.go, threads.go, methods/, client.go and the
thread/message/contact/attachment tables needed to show a chat list and messages.

## proto::http (agent C)

```rust
pub enum Platform { Facebook, Messenger }            // which site the cookies belong to
pub struct Cookies { ... }
impl Cookies {
    /// Accept a Cookie header string ("c_user=1; xs=..."), a JSON object {"c_user": ..},
    /// a JSON array export from cookie-editor extensions, or Netscape cookies.txt.
    pub fn parse(input: &str) -> anyhow::Result<Self>;
    pub fn is_logged_in(&self) -> bool;               // c_user and xs present
    pub fn user_id(&self) -> Option<i64>;
    pub fn header(&self) -> String;
    pub fn platform(&self) -> Platform;
    pub fn to_json(&self) -> String; pub fn from_json(s: &str) -> anyhow::Result<Self>;  // for storage
}
pub struct HttpClient { ... }                         // reqwest; updates cookies from Set-Cookie
impl HttpClient {
    pub fn new(cookies: Cookies) -> anyhow::Result<Self>;
    pub fn cookies(&self) -> Cookies;                 // current (possibly refreshed) cookies
    pub fn endpoints(&self) -> &Endpoints;            // MX endpoints for the platform
    pub fn user_agent(&self) -> &str;
}
pub struct PageConfig { /* everything later steps need: user_id, name, app_id, lsd, fb_dtsg,
    jazoest, version_id (LS schema version), sync params JSON, parent_thread_keys,
    dgw/gateway settings, spin/hs/rev params, ... mirror MX configs */ }
/// MX LoadMessagesPage: fetch the messages page, parse configs and the embedded LS data.
pub async fn load_messages_page(http: &HttpClient) -> anyhow::Result<(PageConfig, Option<LsTable>)>;
```
Expired or invalid cookies must produce a clear error the UI can show ("session expired,
log in again").

## proto::socket, sync, client (lead) and backend

`backend::spawn(ctx: egui::Context) -> (std::sync::mpsc::Sender<UiCommand>, std::sync::mpsc::Receiver<UiEvent>)`
runs a tokio runtime on a background thread, calls `ctx.request_repaint()` after each event.
`backend::demo::spawn(ctx)` has the same signature and serves fake data (agent D writes it).

## UI (agent D)

eframe/egui. Uses only `model.rs` types and the `backend` channel pair. See its brief.
