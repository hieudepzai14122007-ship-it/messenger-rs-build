// DGW connection: write loop, fatal-error bookkeeping and dialing (with HTTPS proxy support).
//
// Ported from mautrix-meta's pkg/messagix/dgw (conn.go, socket.go), Copyright (C) 2026 Tulir Asokan.
// Licensed under the GNU Affero General Public License v3.0 or later, like the original.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use futures_util::stream::{FuturesUnordered, SplitSink};
use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{Instant, timeout};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue};
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tokio_tungstenite::tungstenite::{self, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use tracing::{debug, warn};
use url::Url;

use super::DgwError;
use super::frames::{Frame, MAX_FRAME_LENGTH, encode_frames};

pub(crate) type WsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// MX `AckTimeout`.
pub const ACK_TIMEOUT: Duration = Duration::from_secs(5);
/// MX `ResponseTimeout`.
pub const RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);
/// MX `PingInterval`.
pub const PING_INTERVAL: Duration = Duration::from_secs(10);
/// MX `PongTimeout`.
pub const PONG_TIMEOUT: Duration = Duration::from_secs(30);
/// MX `WriteTimeout`.
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(20);
/// MX httpclient `WebsocketHandshakeTimeout` (global timeout of the dialer's HTTP client).
pub const DIAL_TIMEOUT: Duration = Duration::from_secs(20);
/// Head start of one address over the next when a host has several (Go
/// `net.Dialer.FallbackDelay`).
const FALLBACK_DELAY: Duration = Duration::from_millis(300);
/// The largest WebSocket message taken: far above any real one.
const MAX_WS_MESSAGE: usize = 256 << 20;
/// How long `Socket::disconnect` waits for the close handshake (MX `Disconnect`).
pub const DISCONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// Timeouts of one socket. Defaults are the MX constants; tests shorten them.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Timeouts {
    pub ack: Duration,
    pub response: Duration,
    pub ping_interval: Duration,
    pub pong: Duration,
    pub write: Duration,
    pub dial: Duration,
    pub disconnect: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            ack: ACK_TIMEOUT,
            response: RESPONSE_TIMEOUT,
            ping_interval: PING_INTERVAL,
            pong: PONG_TIMEOUT,
            write: WRITE_TIMEOUT,
            dial: DIAL_TIMEOUT,
            disconnect: DISCONNECT_TIMEOUT,
        }
    }
}

/// Where the proxy for the WebSocket connection comes from.
#[derive(Debug, Clone, Default)]
pub(crate) enum ProxySetting {
    /// `HTTPS_PROXY`/`https_proxy` for `wss://` URLs, minus `NO_PROXY` matches.
    #[default]
    FromEnv,
    /// Always use this proxy URL (tests).
    #[cfg_attr(not(test), allow(dead_code))]
    Explicit(String),
}

/// One-shot flag that can be awaited (MX `exsync.Event`).
pub(super) struct Event {
    tx: watch::Sender<bool>,
}

impl Event {
    pub fn new() -> Self {
        Self {
            tx: watch::channel(false).0,
        }
    }

    /// Set the event. Returns true if it was not set before (MX `Event.Set`).
    pub fn set(&self) -> bool {
        !self.tx.send_replace(true)
    }

    pub fn is_set(&self) -> bool {
        *self.tx.borrow()
    }

    pub async fn wait(&self) {
        let mut rx = self.tx.subscribe();
        // The sender lives as long as `self`, so this cannot fail.
        let _ = rx.wait_for(|set| *set).await;
    }
}

enum WriteCmd {
    Data {
        data: Vec<u8>,
        result: oneshot::Sender<Result<(), DgwError>>,
    },
    Close {
        code: u16,
        reason: String,
    },
}

/// One live WebSocket connection (MX `connection` plus the per-connection state of `readLoop`).
pub(super) struct Connection {
    /// MX `extendedData`: only true for the HTTP stream transport, which is not ported.
    pub extended_data: bool,
    pub timeouts: Timeouts,
    write_tx: mpsc::Sender<WriteCmd>,
    /// MX `conn.done`: set by the first fatal error.
    done: Event,
    fatal_once: AtomicBool,
    err: Mutex<Option<DgwError>>,
    /// Set once the connection has been fully torn down, with the final error.
    finished: watch::Sender<Option<DgwError>>,
    pong_deadline: Mutex<Instant>,
}

impl Connection {
    /// Create the connection state and the receiving end of its write queue.
    fn new(timeouts: Timeouts) -> (Arc<Self>, mpsc::Receiver<WriteCmd>) {
        let (write_tx, write_rx) = mpsc::channel(64);
        let conn = Arc::new(Self {
            extended_data: false,
            timeouts,
            write_tx,
            done: Event::new(),
            fatal_once: AtomicBool::new(false),
            err: Mutex::new(None),
            finished: watch::channel(None).0,
            pong_deadline: Mutex::new(Instant::now() + timeouts.pong),
        });
        (conn, write_rx)
    }

    /// Start the write loop on `sink`. Returns the connection and the write loop task.
    pub fn start(
        timeouts: Timeouts,
        sink: SplitSink<WsStream, Message>,
    ) -> (Arc<Self>, impl Future<Output = ()> + Send + 'static) {
        let (conn, write_rx) = Self::new(timeouts);
        let fut = write_loop(conn.clone(), sink, write_rx);
        (conn, fut)
    }

    /// A connection with no transport behind it (unit tests).
    #[cfg(test)]
    pub fn detached() -> Arc<Self> {
        Self::new(Timeouts::default()).0
    }

    /// MX `fatalError`: record the first error and tear the connection down.
    pub fn fatal(&self, err: DgwError) {
        if !self.fatal_once.swap(true, Ordering::SeqCst) {
            debug!(error = %err, "DGW connection failing");
            *self.err.lock().unwrap_or_else(|e| e.into_inner()) = Some(err);
            self.done.set();
        }
    }

    /// Close status errors are the most precise reason, so they replace any earlier error
    /// (MX readLoop: "Close status errors are the best").
    pub fn override_error(&self, err: DgwError) {
        *self.err.lock().unwrap_or_else(|e| e.into_inner()) = Some(err);
    }

    pub fn error(&self) -> Option<DgwError> {
        self.err.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn is_done(&self) -> bool {
        self.done.is_set()
    }

    pub async fn wait_done(&self) {
        self.done.wait().await
    }

    pub fn finish(&self, err: DgwError) {
        self.finished.send_replace(Some(err));
    }

    pub fn is_finished(&self) -> bool {
        self.finished.borrow().is_some()
    }

    pub async fn wait_finished(&self) -> DgwError {
        let mut rx = self.finished.subscribe();
        match rx.wait_for(Option::is_some).await {
            Ok(v) => v.clone().unwrap_or(DgwError::NotOpen),
            Err(_) => DgwError::NotOpen,
        }
    }

    pub fn reset_pong_deadline(&self) {
        *self.pong_deadline.lock().unwrap_or_else(|e| e.into_inner()) =
            Instant::now() + self.timeouts.pong;
    }

    pub fn pong_deadline(&self) -> Instant {
        *self.pong_deadline.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// MX `queueWrite`: hand one WebSocket message to the write loop and wait for the result.
    pub async fn queue_write(&self, data: Vec<u8>) -> Result<(), DgwError> {
        if self.is_done() {
            return Err(DgwError::NotOpen);
        }
        let (tx, rx) = oneshot::channel();
        let cmd = WriteCmd::Data { data, result: tx };
        tokio::select! {
            res = self.write_tx.send(cmd) => res.map_err(|_| DgwError::NotOpen)?,
            _ = self.done.wait() => return Err(DgwError::NotOpen),
        }
        // The write loop drops queued requests when it stops: that means the socket closed.
        rx.await.unwrap_or(Err(DgwError::NotOpen))
    }

    /// MX `writeFrames`: send `frames` as one WebSocket message.
    pub async fn write_frames(&self, frames: &[Frame]) -> Result<(), DgwError> {
        for frame in frames {
            // MX silently truncates the 24-bit length; refuse instead of sending a corrupt frame.
            if let Some(len) = frame.length_field()
                && len > MAX_FRAME_LENGTH
            {
                return Err(DgwError::Protocol(format!(
                    "frame too large ({len} bytes after header)"
                )));
            }
        }
        self.queue_write(encode_frames(frames, self.extended_data))
            .await
    }

    /// MX `tryWriteFrame`: a failed write is fatal for the connection.
    pub async fn try_write_frame(&self, frame: Frame, task: &str) {
        if let Err(err) = self.write_frames(&[frame]).await {
            self.fatal(DgwError::Write(format!("failed to write {task}: {err}")));
        }
    }

    /// Start a graceful WebSocket close (MX `Disconnect` -> `conn.Close(StatusNormalClosure)`).
    pub fn request_close(&self, code: u16, reason: &str) {
        let cmd = WriteCmd::Close {
            code,
            reason: reason.to_owned(),
        };
        if self.is_done() || self.write_tx.try_send(cmd).is_err() {
            self.fatal(DgwError::Stopped);
        }
    }
}

/// MX `connection.writeLoop`.
async fn write_loop(
    conn: Arc<Connection>,
    mut sink: SplitSink<WsStream, Message>,
    mut rx: mpsc::Receiver<WriteCmd>,
) {
    loop {
        let cmd = tokio::select! {
            biased;
            _ = conn.done.wait() => break,
            cmd = rx.recv() => match cmd {
                Some(cmd) => cmd,
                None => break,
            },
        };
        match cmd {
            WriteCmd::Data { data, result } => {
                if result.is_closed() {
                    // The caller gave up (MX: req.ctx.Err() != nil).
                    continue;
                }
                let res = match timeout(conn.timeouts.write, sink.send(Message::binary(data))).await
                {
                    Ok(Ok(())) => Ok(()),
                    Ok(Err(err)) => Err(DgwError::Write(err.to_string())),
                    Err(_) => Err(DgwError::Write("write timed out".into())),
                };
                if let Err(err) = &res {
                    // coder/websocket closes the connection when a write fails or times out.
                    conn.fatal(err.clone());
                }
                let _ = result.send(res);
            }
            WriteCmd::Close { code, reason } => {
                let frame = CloseFrame {
                    code: CloseCode::from(code),
                    reason: reason.into(),
                };
                match timeout(conn.timeouts.write, sink.send(Message::Close(Some(frame)))).await {
                    Ok(Ok(())) => debug!("Sent DGW close frame"),
                    Ok(Err(err)) => conn.fatal(DgwError::Write(err.to_string())),
                    Err(_) => conn.fatal(DgwError::Write("close write timed out".into())),
                }
            }
        }
    }
    // Dropping the sink (together with the read half) closes the TCP connection (MX CloseNow).
}

/// Convert MX's `https://` endpoint to the `wss://` form tungstenite expects.
pub(super) fn websocket_url(url: &str) -> String {
    if let Some(rest) = url.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = url.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        url.to_owned()
    }
}

fn host_of(url: &Url) -> Result<String, DgwError> {
    match url.host() {
        Some(url::Host::Domain(d)) => Ok(d.to_owned()),
        Some(url::Host::Ipv4(ip)) => Ok(ip.to_string()),
        Some(url::Host::Ipv6(ip)) => Ok(ip.to_string()),
        None => Err(DgwError::Dial(format!("no host in URL {url}"))),
    }
}

fn authority(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// Proxy for `url` according to the environment: `HTTPS_PROXY`/`https_proxy` for `wss://`,
/// skipped for loopback hosts and hosts listed in `NO_PROXY`/`no_proxy`.
fn proxy_from_env(url: &Url) -> Option<String> {
    proxy_for(url, |name| std::env::var(name).ok())
}

fn proxy_for(url: &Url, var: impl Fn(&str) -> Option<String>) -> Option<String> {
    if url.scheme() != "wss" {
        return None;
    }
    let env = |names: &[&str]| {
        names
            .iter()
            .filter_map(|n| var(n))
            .find(|v| !v.trim().is_empty())
    };
    let proxy = env(&["HTTPS_PROXY", "https_proxy"])?;
    let host = host_of(url).ok()?;
    let loopback = host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    if loopback {
        return None;
    }
    if let Some(no_proxy) = env(&["NO_PROXY", "no_proxy"])
        && no_proxy_matches(&host, &no_proxy)
    {
        return None;
    }
    Some(proxy.trim().to_owned())
}

/// Simple `NO_PROXY` matching: `*`, exact hosts and domain suffixes (`.example.com`,
/// `example.com`, `*.example.com`). Ports are ignored; CIDR ranges are not supported.
pub(super) fn no_proxy_matches(host: &str, no_proxy: &str) -> bool {
    let host = host.to_ascii_lowercase();
    no_proxy.split(',').map(str::trim).any(|entry| {
        if entry == "*" {
            return true;
        }
        let mut entry = entry.trim_start_matches("*.").trim_start_matches('.');
        if let Some((h, port)) = entry.rsplit_once(':')
            && !h.contains(':')
            && port.bytes().all(|b| b.is_ascii_digit())
        {
            entry = h;
        }
        let entry = entry.trim_start_matches('[').trim_end_matches(']');
        if entry.is_empty() {
            return false;
        }
        let entry = entry.to_ascii_lowercase();
        host == entry || host.ends_with(&format!(".{entry}"))
    })
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            )
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(super) fn base64_encode(input: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let n = (chunk[0] as u32) << 16
            | (chunk.get(1).copied().unwrap_or(0) as u32) << 8
            | chunk.get(2).copied().unwrap_or(0) as u32;
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Open a TCP tunnel to `host:port` through an HTTP proxy with `CONNECT`.
/// The addresses to try, in order: IPv6 and IPv4 take turns, starting with the
/// family the system prefers.
fn alternate_families(addrs: Vec<SocketAddr>) -> Vec<SocketAddr> {
    let first_v6 = addrs.first().is_some_and(SocketAddr::is_ipv6);
    let (a, b): (Vec<_>, Vec<_>) = addrs.into_iter().partition(|x| x.is_ipv6() == first_v6);
    let (mut a, mut b) = (a.into_iter(), b.into_iter());
    let mut out = Vec::new();
    loop {
        let (x, y) = (a.next(), b.next());
        if x.is_none() && y.is_none() {
            return out;
        }
        out.extend(x);
        out.extend(y);
    }
}

/// Connect to the first address of `host` that answers. A broken IPv6 path
/// must not keep IPv4 from being tried (as Go's `net.Dialer` does).
async fn connect_tcp(host: &str, port: u16) -> std::io::Result<TcpStream> {
    let addrs = alternate_families(tokio::net::lookup_host((host, port)).await?.collect());
    connect_first(addrs).await
}

async fn connect_first(addrs: Vec<SocketAddr>) -> std::io::Result<TcpStream> {
    let mut waiting = addrs.into_iter();
    let mut running = FuturesUnordered::new();
    let mut last = std::io::Error::new(std::io::ErrorKind::NotFound, "the host has no address");
    if let Some(addr) = waiting.next() {
        running.push(TcpStream::connect(addr));
    }
    loop {
        let more = !waiting.as_slice().is_empty();
        tokio::select! {
            done = running.next() => match done {
                Some(Ok(tcp)) => return Ok(tcp),
                Some(Err(e)) => {
                    last = e;
                    // Refused: the next one needn't wait.
                    if let Some(addr) = waiting.next() {
                        running.push(TcpStream::connect(addr));
                    }
                }
                None => return Err(last),
            },
            _ = tokio::time::sleep(FALLBACK_DELAY), if more => {
                if let Some(addr) = waiting.next() {
                    running.push(TcpStream::connect(addr));
                }
            }
        }
    }
}

async fn connect_tunnel(proxy: &str, host: &str, port: u16) -> Result<TcpStream, DgwError> {
    let proxy_url = if proxy.contains("://") {
        Url::parse(proxy)
    } else {
        Url::parse(&format!("http://{proxy}"))
    }
    .map_err(|e| DgwError::Dial(format!("invalid proxy URL: {e}")))?;
    if proxy_url.scheme() != "http" {
        return Err(DgwError::Dial(format!(
            "unsupported proxy scheme {:?} (only http:// proxies are supported)",
            proxy_url.scheme()
        )));
    }
    let proxy_host = host_of(&proxy_url)?;
    let proxy_port = proxy_url.port_or_known_default().unwrap_or(80);
    let mut tcp = connect_tcp(&proxy_host, proxy_port)
        .await
        .map_err(|e| DgwError::Dial(format!("failed to connect to proxy: {e}")))?;

    let target = authority(host, port);
    let mut req = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n");
    if !proxy_url.username().is_empty() {
        let creds = format!(
            "{}:{}",
            percent_decode(proxy_url.username()),
            percent_decode(proxy_url.password().unwrap_or(""))
        );
        req.push_str(&format!(
            "Proxy-Authorization: Basic {}\r\n",
            base64_encode(creds.as_bytes())
        ));
    }
    req.push_str("\r\n");
    tcp.write_all(req.as_bytes())
        .await
        .map_err(|e| DgwError::Dial(format!("failed to write proxy CONNECT: {e}")))?;

    // Read the response head byte by byte so that nothing past it is consumed.
    let mut head = Vec::with_capacity(256);
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() >= 16 * 1024 {
            return Err(DgwError::Dial("proxy response header too large".into()));
        }
        let byte = tcp
            .read_u8()
            .await
            .map_err(|e| DgwError::Dial(format!("failed to read proxy response: {e}")))?;
        head.push(byte);
    }
    let head = String::from_utf8_lossy(&head);
    let status_line = head.lines().next().unwrap_or_default();
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok());
    match status {
        Some(code) if (200..300).contains(&code) => Ok(tcp),
        _ => Err(DgwError::Dial(format!(
            "proxy CONNECT failed: {}",
            status_line.trim()
        ))),
    }
}

/// Dial the gateway: TCP (directly or through an HTTP CONNECT tunnel), TLS for `wss://`, then
/// the WebSocket upgrade with `headers`.
pub(crate) async fn dial(
    url: &str,
    headers: &[(&'static str, String)],
    proxy: &ProxySetting,
) -> Result<WsStream, DgwError> {
    let parsed = Url::parse(url).map_err(|e| DgwError::Dial(format!("invalid URL: {e}")))?;
    let host = host_of(&parsed)?;
    let port = parsed
        .port_or_known_default()
        .ok_or_else(|| DgwError::Dial(format!("no port for URL scheme {}", parsed.scheme())))?;

    let mut request = url
        .into_client_request()
        .map_err(|e| DgwError::Dial(e.to_string()))?;
    for (name, value) in headers {
        let value = HeaderValue::from_str(value)
            .map_err(|e| DgwError::Dial(format!("invalid {name} header: {e}")))?;
        request
            .headers_mut()
            .insert(HeaderName::from_static(name), value);
    }

    let proxy = match proxy {
        ProxySetting::FromEnv => proxy_from_env(&parsed),
        ProxySetting::Explicit(p) => Some(p.clone()),
    };
    let tcp = match &proxy {
        Some(proxy) => {
            debug!(target_host = %host, "Connecting to DGW through HTTP proxy");
            connect_tunnel(proxy, &host, port).await?
        }
        None => connect_tcp(&host, port)
            .await
            .map_err(|e| DgwError::Dial(e.to_string()))?,
    };
    if let Err(err) = tcp.set_nodelay(true) {
        warn!(error = %err, "Failed to set TCP_NODELAY on DGW socket");
    }

    // MX calls SetReadLimit(-1): no message size limit. tungstenite reserves
    // the size a frame header claims, though, so there must be some limit.
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_WS_MESSAGE))
        .max_frame_size(Some(MAX_WS_MESSAGE));
    match tokio_tungstenite::client_async_tls_with_config(request, tcp, Some(config), None).await {
        Ok((ws, _response)) => Ok(ws),
        Err(tungstenite::Error::Http(response)) => Err(DgwError::Dial(format!(
            "unexpected HTTP response (status code {})",
            response.status().as_u16()
        ))),
        Err(err) => Err(DgwError::Dial(err.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn websocket_url_conversion() {
        assert_eq!(
            websocket_url("https://gateway.facebook.com/ws/lightspeed"),
            "wss://gateway.facebook.com/ws/lightspeed"
        );
        assert_eq!(websocket_url("http://127.0.0.1:1/x"), "ws://127.0.0.1:1/x");
        assert_eq!(websocket_url("wss://a/b"), "wss://a/b");
    }

    #[test]
    fn addresses_take_turns_by_family() {
        let a = |s: &str| s.parse::<SocketAddr>().unwrap();
        let (v6a, v6b, v4) = (a("[::1]:1"), a("[::2]:1"), a("1.1.1.1:1"));
        assert_eq!(alternate_families(vec![v6a, v6b, v4]), [v6a, v4, v6b]);
        assert_eq!(alternate_families(vec![v4, v6a, v6b]), [v4, v6a, v6b]);
        assert!(alternate_families(Vec::new()).is_empty());
    }

    #[tokio::test]
    async fn a_dead_address_does_not_keep_the_next_from_being_tried() {
        let live = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let live = live.local_addr().map(|a| (live, a)).unwrap();
        let closed = {
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            l.local_addr().unwrap()
        };
        let tcp = connect_first(vec![closed, live.1]).await.unwrap();
        assert_eq!(tcp.peer_addr().unwrap(), live.1);
        assert!(connect_first(vec![closed]).await.is_err());
        assert!(connect_first(Vec::new()).await.is_err());
    }

    #[test]
    fn no_proxy() {
        assert!(no_proxy_matches("gateway.facebook.com", "*"));
        assert!(no_proxy_matches(
            "gateway.facebook.com",
            "localhost, facebook.com"
        ));
        assert!(no_proxy_matches("gateway.facebook.com", ".facebook.com"));
        assert!(no_proxy_matches("gateway.facebook.com", "*.facebook.com"));
        assert!(no_proxy_matches(
            "gateway.facebook.com",
            "gateway.facebook.com:443"
        ));
        assert!(no_proxy_matches("Gateway.Facebook.com", "FACEBOOK.COM"));
        assert!(!no_proxy_matches("gateway.facebook.com", "book.com"));
        assert!(!no_proxy_matches("gateway.facebook.com", ""));
        assert!(!no_proxy_matches(
            "gateway.facebook.com",
            "localhost,127.0.0.1"
        ));
        assert!(no_proxy_matches("::1", "[::1]"));
    }

    #[test]
    fn proxy_selection() {
        let env = |no_proxy: Option<&'static str>| {
            move |name: &str| match name {
                "https_proxy" => Some("http://127.0.0.1:3128".to_owned()),
                "NO_PROXY" => no_proxy.map(str::to_owned),
                _ => None,
            }
        };
        let url = |s: &str| Url::parse(s).unwrap();
        let gw = url("wss://gateway.facebook.com/ws/lightspeed");
        assert_eq!(
            proxy_for(&gw, env(None)).as_deref(),
            Some("http://127.0.0.1:3128")
        );
        assert_eq!(proxy_for(&gw, env(Some(".facebook.com"))), None);
        assert_eq!(proxy_for(&gw, |_| None), None);
        // Plain ws:// never uses HTTPS_PROXY; loopback always bypasses it.
        assert_eq!(
            proxy_for(&url("ws://gateway.facebook.com/"), env(None)),
            None
        );
        assert_eq!(proxy_for(&url("wss://127.0.0.1:9/"), env(None)), None);
        assert_eq!(proxy_for(&url("wss://[::1]:9/"), env(None)), None);
        assert_eq!(proxy_for(&url("wss://localhost/"), env(None)), None);
    }

    #[test]
    fn base64() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"user:p@ss"), "dXNlcjpwQHNz");
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(percent_decode("p%40ss"), "p@ss");
        assert_eq!(percent_decode("plain"), "plain");
        assert_eq!(percent_decode("bad%zz%4"), "bad%zz%4");
    }

    #[tokio::test]
    async fn event_set_wait() {
        let ev = Arc::new(Event::new());
        assert!(!ev.is_set());
        let waiter = {
            let ev = ev.clone();
            tokio::spawn(async move { ev.wait().await })
        };
        assert!(ev.set());
        assert!(!ev.set());
        assert!(ev.is_set());
        waiter.await.unwrap();
        // Waiting on an already-set event returns immediately.
        ev.wait().await;
    }

    #[tokio::test]
    async fn detached_connection_write_fails_after_fatal() {
        let conn = Connection::detached();
        conn.fatal(DgwError::PongTimeout);
        conn.fatal(DgwError::Deauth); // only the first error is kept
        assert!(matches!(conn.error(), Some(DgwError::PongTimeout)));
        assert!(matches!(
            conn.write_frames(&[Frame::Ping]).await,
            Err(DgwError::NotOpen)
        ));
    }
}
