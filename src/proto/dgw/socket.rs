// DGW socket: connection lifecycle, read loop, keepalive and stream registry.
//
// Ported from mautrix-meta's pkg/messagix/dgw (socket.go), Copyright (C) 2026 Tulir Asokan.
// Licensed under the GNU Affero General Public License v3.0 or later, like the original.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use futures_util::StreamExt;
use futures_util::stream::SplitStream;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::{Instant, MissedTickBehavior, interval_at, sleep_until, timeout};
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, trace, warn};

use super::DgwError;
use super::conn::{self, Connection, ProxySetting, Timeouts, WsStream};
use super::frames::{
    CLOSE_STATUS_UNAUTHORIZED, DataFrame, EndOfDataReason, Frame, FrameType, MAX_STREAM_ID,
    StreamId,
};
use super::streams::{OneOffStream, PersistentInner, PersistentStream, StreamRef};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Connection options (MX `SocketOptions`, web/WebSocket variant).
#[derive(Clone, Default)]
pub struct SocketOptions {
    /// Gateway URL, e.g. `wss://gateway.facebook.com/ws/lightspeed` (MX endpoint
    /// `dgw_lightspeed`; an `https://` URL is converted to `wss://`).
    pub ws_url: String,
    /// `Origin` header, e.g. `https://www.facebook.com` (MX endpoint `base_url`).
    pub origin: String,
    /// Full `Cookie` header value.
    pub cookie_header: String,
    pub user_agent: String,
    /// facebook.com / messenger.com web cookies: `x-dgw-authtype=1:0` (else `6:0`).
    pub facebook: bool,
    /// Send a fresh random `x-dgw-loggingid` on every connect.
    pub logging_id: bool,
    pub app_stream_group: Option<String>,
    /// `x-dgw-appid` (MX `DGWWebConfig.AppID`).
    pub app_id: String,
    /// `x-dgw-uuid` (MX `PolarisViewer.ID` or `CurrentUserInitialData.UserID`).
    pub user_id: String,
    /// `x-dgw-deviceid`, a UUID v4 stable per install (MX `MqttWebDeviceID.ClientID`).
    /// A random one is generated when empty, like MX `NewSocket`.
    pub device_id: String,
}

impl std::fmt::Debug for SocketOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SocketOptions")
            .field("ws_url", &self.ws_url)
            .field("origin", &self.origin)
            .field("cookie_header", &"<redacted>")
            .field("user_agent", &self.user_agent)
            .field("facebook", &self.facebook)
            .field("logging_id", &self.logging_id)
            .field("app_stream_group", &self.app_stream_group)
            .field("app_id", &self.app_id)
            .field("user_id", &self.user_id)
            .field("device_id", &self.device_id)
            .finish()
    }
}

/// Go `url.QueryEscape`: keep `A-Za-z0-9-_.~`, space becomes `+`, everything else `%XX`.
pub(super) fn query_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// MX `getConnURL`. `url.Values.Encode` sorts parameters by key.
pub(super) fn conn_url(opts: &SocketOptions, logging_id: Option<&str>) -> String {
    let mut query: Vec<(&str, &str)> = vec![
        ("x-dgw-appid", &opts.app_id),
        ("x-dgw-appversion", "0"),
        ("x-dgw-authtype", if opts.facebook { "1:0" } else { "6:0" }),
        ("x-dgw-version", "5"), // DGWVER_BIG_IDS
        ("x-dgw-uuid", &opts.user_id),
        ("x-dgw-tier", "prod"),
    ];
    if let Some(id) = logging_id {
        query.push(("x-dgw-loggingid", id));
    }
    query.push(("x-dgw-deviceid", &opts.device_id));
    if let Some(group) = opts.app_stream_group.as_deref()
        && !group.is_empty()
    {
        query.push(("x-dgw-app-stream-group", group));
    }
    query.sort_by(|a, b| a.0.cmp(b.0));
    let encoded = query
        .iter()
        .map(|(k, v)| format!("{}={}", query_escape(k), query_escape(v)))
        .collect::<Vec<_>>()
        .join("&");
    format!("{}?{}", conn::websocket_url(&opts.ws_url), encoded)
}

/// MX `getConnHeaders`.
pub(super) fn conn_headers(opts: &SocketOptions) -> Vec<(&'static str, String)> {
    vec![
        ("cookie", opts.cookie_header.clone()),
        ("user-agent", opts.user_agent.clone()),
        ("origin", opts.origin.clone()),
        ("sec-fetch-dest", "empty".into()),
        ("sec-fetch-mode", "websocket".into()),
        ("sec-fetch-site", "same-site".into()),
    ]
}

/// Parameters of a persistent stream (MX `StreamInit`).
pub struct StreamInit {
    /// Establish-frame parameters. `Value::Null` sends a zero-length parameter block, which is
    /// what MX sends for its sync streams (nil `json.RawMessage`).
    pub parameters: serde_json::Value,
    /// First data frame, sent together with the establish frame and acked. Empty = none.
    pub init_payload: Vec<u8>,
    pub log_name: String,
    /// Payloads of incoming data frames, in order. The channel closes when the stream ends.
    /// Keep the receiver alive: if it is dropped, the next frame is a fatal connection error
    /// (MX: frame handler error).
    pub frames: mpsc::UnboundedSender<Vec<u8>>,
    /// Called once with the reason name (e.g. `"UpstreamTermination"`) when the server ends an
    /// established stream with an end-of-data frame. Not called when the connection drops
    /// (MX behaviour); the closing `frames` channel covers that case. Runs on the frame
    /// handler task: do not block.
    pub on_close: Option<Box<dyn FnOnce(String) + Send>>,
}

enum IncomingEvent {
    Data(DataFrame),
    EndOfData(EndOfDataReason),
}

/// MX `wrappedDataFrame`: data and end-of-data frames are processed in order on one task.
struct Incoming {
    stream: StreamRef,
    event: IncomingEvent,
}

pub(super) struct SocketInner {
    opts: Mutex<SocketOptions>,
    timeouts: Timeouts,
    proxy: ProxySetting,
    connect_lock: tokio::sync::Mutex<()>,
    conn: Mutex<Option<Arc<Connection>>>,
    latest: Mutex<Option<Arc<Connection>>>,
    next_stream_id: AtomicU64,
    streams: Mutex<HashMap<StreamId, StreamRef>>,
    stopping: AtomicBool,
}

/// The DGW realtime socket (MX `dgw.Socket`). Cheap to clone; all clones share the socket.
#[derive(Clone)]
pub struct Socket {
    inner: Arc<SocketInner>,
}

impl std::fmt::Debug for Socket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Socket")
            .field("connected", &self.is_connected())
            .finish_non_exhaustive()
    }
}

impl SocketInner {
    /// MX `rawNextStreamID`.
    fn raw_next_stream_id(&self) -> (StreamId, bool) {
        let placeholder = self.next_stream_id.fetch_add(1, Ordering::SeqCst);
        if placeholder > MAX_STREAM_ID {
            ((placeholder % MAX_STREAM_ID) as StreamId, true)
        } else {
            (placeholder as StreamId, false)
        }
    }

    /// MX `claimNextStreamID`: IDs count up from 0; once they overflow, IDs still in use are
    /// skipped. Caller holds the streams lock.
    fn claim_next_stream_id(
        &self,
        streams: &HashMap<StreamId, StreamRef>,
    ) -> Result<StreamId, DgwError> {
        for _ in 0..=MAX_STREAM_ID {
            let (id, overflow) = self.raw_next_stream_id();
            if !overflow || !streams.contains_key(&id) {
                return Ok(id);
            }
        }
        Err(DgwError::ExhaustedStreamIds)
    }

    /// Claim a stream ID and register the stream built by `make`.
    fn register(
        &self,
        conn: &Arc<Connection>,
        make: impl FnOnce(StreamId) -> StreamRef,
    ) -> Result<StreamRef, DgwError> {
        let mut streams = lock(&self.streams);
        // Checked under the streams lock: teardown clears the map after `done` is set, so a
        // stream can never be left behind on a dead connection.
        if conn.is_done() {
            return Err(DgwError::NotOpen);
        }
        let id = self.claim_next_stream_id(&streams)?;
        if streams.contains_key(&id) {
            return Err(DgwError::StreamIdCollision(id));
        }
        let stream = make(id);
        streams.insert(id, stream.clone());
        Ok(stream)
    }

    fn get_stream(&self, id: StreamId) -> Option<StreamRef> {
        lock(&self.streams).get(&id).cloned()
    }

    fn pop_stream(&self, id: StreamId) -> Option<StreamRef> {
        lock(&self.streams).remove(&id)
    }

    fn remove_stream_if_same(&self, stream: &StreamRef) {
        let mut streams = lock(&self.streams);
        if streams.get(&stream.id()).is_some_and(|s| s.same(stream)) {
            streams.remove(&stream.id());
        }
    }

    fn current_conn(&self) -> Option<Arc<Connection>> {
        lock(&self.conn).clone()
    }
}

/// Cleans up a one-off stream that failed or whose future was dropped (MX `DoOneOffStream`
/// error path: send end-of-data, then forget the stream).
struct OneOffCleanup {
    socket: Arc<SocketInner>,
    conn: Arc<Connection>,
    stream: StreamRef,
    armed: bool,
}

impl Drop for OneOffCleanup {
    fn drop(&mut self) {
        if !self.armed || self.socket.stopping.load(Ordering::SeqCst) {
            return;
        }
        let socket = self.socket.clone();
        let conn = self.conn.clone();
        let stream = self.stream.clone();
        match tokio::runtime::Handle::try_current() {
            Ok(handle) => {
                handle.spawn(async move {
                    let _ = conn
                        .write_frames(&[Frame::EndOfData {
                            stream_id: stream.id(),
                        }])
                        .await;
                    socket.remove_stream_if_same(&stream);
                });
            }
            Err(_) => socket.remove_stream_if_same(&stream),
        }
    }
}

/// MX `EstablishStream` defers `sendFatalError` on any error, including cancellation.
struct FatalOnDrop {
    conn: Arc<Connection>,
    armed: bool,
}

impl Drop for FatalOnDrop {
    fn drop(&mut self) {
        if self.armed {
            self.conn.fatal(DgwError::Closed(
                "stream establishment was cancelled".into(),
            ));
        }
    }
}

/// Spawn a connection task; a panic becomes a fatal error (MX `catchPanics`).
fn spawn_task<T: Send + 'static>(
    conn: &Arc<Connection>,
    name: &'static str,
    fut: impl Future<Output = T> + Send + 'static,
) -> JoinHandle<Option<T>> {
    let conn = conn.clone();
    tokio::spawn(async move {
        match tokio::spawn(fut).await {
            Ok(v) => Some(v),
            Err(err) => {
                if err.is_panic() {
                    warn!(loop_name = name, "Panic in DGW socket loop");
                    conn.fatal(DgwError::Closed(format!("panic in {name}")));
                }
                None
            }
        }
    })
}

impl Socket {
    /// MX `NewSocket`.
    pub fn new(opts: SocketOptions) -> Self {
        Self::build(opts, Timeouts::default(), ProxySetting::FromEnv)
    }

    #[cfg(test)]
    pub(crate) fn with_tuning(
        opts: SocketOptions,
        timeouts: Timeouts,
        proxy: ProxySetting,
    ) -> Self {
        Self::build(opts, timeouts, proxy)
    }

    fn build(mut opts: SocketOptions, timeouts: Timeouts, proxy: ProxySetting) -> Self {
        if opts.device_id.is_empty() {
            opts.device_id = uuid::Uuid::new_v4().to_string();
        }
        Self {
            inner: Arc::new(SocketInner {
                opts: Mutex::new(opts),
                timeouts,
                proxy,
                connect_lock: tokio::sync::Mutex::new(()),
                conn: Mutex::new(None),
                latest: Mutex::new(None),
                next_stream_id: AtomicU64::new(0),
                streams: Mutex::new(HashMap::new()),
                stopping: AtomicBool::new(false),
            }),
        }
    }

    /// Current options (including the generated device ID, if any).
    pub fn options(&self) -> SocketOptions {
        lock(&self.inner.opts).clone()
    }

    /// Change options for the next `connect` (MX mutates `AppID`/`UserID`/`DeviceID` in
    /// `updateSocketIDs` and reads cookies through `GetCookies` on every dial).
    pub fn update_options(&self, f: impl FnOnce(&mut SocketOptions)) {
        f(&mut lock(&self.inner.opts));
    }

    pub fn is_connected(&self) -> bool {
        lock(&self.inner.conn).is_some()
    }

    /// Dial and start the read/write/ping tasks (MX `Connect` up to the `OnConnect` call).
    /// Returns once the socket is ready for streams; `closed()` reports when it ends.
    pub async fn connect(&self) -> Result<(), DgwError> {
        let inner = &self.inner;
        let _guard = inner.connect_lock.lock().await;
        if inner.current_conn().is_some() {
            return Err(DgwError::AlreadyOpen);
        }
        if inner.stopping.load(Ordering::SeqCst) {
            return Err(DgwError::Stopped);
        }
        // A failed dial has no reason of its own: not that of the last connection.
        *lock(&inner.latest) = None;
        let opts = lock(&inner.opts).clone();
        let logging_id = opts.logging_id.then(|| uuid::Uuid::new_v4().to_string());
        let url = conn_url(&opts, logging_id.as_deref());
        let headers = conn_headers(&opts);
        debug!(url = %conn::websocket_url(&opts.ws_url), "Connecting to DGW");
        let ws = timeout(
            inner.timeouts.dial,
            conn::dial(&url, &headers, &inner.proxy),
        )
        .await
        .map_err(|_| DgwError::Dial("handshake timed out".into()))??;

        let (sink, stream) = ws.split();
        let (conn, write_fut) = Connection::start(inner.timeouts, sink);
        *lock(&inner.conn) = Some(conn.clone());
        *lock(&inner.latest) = Some(conn.clone());
        let write_task = spawn_task(&conn, "write loop", write_fut);

        if inner.stopping.load(Ordering::SeqCst) {
            // disconnect() raced with the dial (MX: close and return nil).
            conn.fatal(DgwError::Stopped);
            let _ = write_task.await;
            *lock(&inner.conn) = None;
            conn.finish(DgwError::Stopped);
            return Err(DgwError::Stopped);
        }

        let (incoming_tx, incoming_rx) = mpsc::channel(64);
        let frame_task = spawn_task(
            &conn,
            "frame handler",
            frame_handler_loop(conn.clone(), incoming_rx),
        );
        let read_task = spawn_task(
            &conn,
            "read loop",
            read_loop(inner.clone(), conn.clone(), stream, incoming_tx),
        );
        let pong_task = spawn_task(&conn, "pong timeout loop", pong_timeout_loop(conn.clone()));
        let ping_task = spawn_task(&conn, "ping loop", ping_loop(conn.clone()));

        tokio::spawn(teardown(
            inner.clone(),
            conn,
            [write_task, read_task, pong_task, ping_task],
            frame_task,
        ));
        debug!("DGW socket initialized");
        Ok(())
    }

    /// Resolves when the current (or most recent) connection has been torn down, with the
    /// reason. `DgwError::Stopped` after `disconnect()`, `DgwError::NotOpen` if never connected.
    pub async fn closed(&self) -> DgwError {
        let conn = lock(&self.inner.latest).clone();
        match conn {
            Some(conn) => conn.wait_finished().await,
            None => DgwError::NotOpen,
        }
    }

    /// MX `ForceReconnect`: drop the current connection without a close handshake.
    pub fn force_reconnect(&self) {
        if let Some(conn) = self.inner.current_conn() {
            conn.fatal(DgwError::Closed("forced reconnect".into()));
        }
    }

    /// Fail the current connection with `err` (MX passes this as `fatalError` to OnConnect,
    /// and an OnConnect error ends the connection the same way).
    pub fn fatal_error(&self, err: DgwError) {
        if let Some(conn) = self.inner.current_conn() {
            conn.fatal(err);
        }
    }

    /// MX `Disconnect`: stop for good (later `connect` calls return `Stopped`), closing the
    /// WebSocket with status 1000 and waiting up to 5 s for the close to complete.
    pub async fn disconnect(&self) {
        self.inner.stopping.store(true, Ordering::SeqCst);
        let Some(conn) = self.inner.current_conn() else {
            return;
        };
        conn.request_close(1000, "");
        if timeout(self.inner.timeouts.disconnect, conn.wait_finished())
            .await
            .is_err()
        {
            warn!("Timed out waiting for DGW socket to close");
            conn.fatal(DgwError::Stopped);
            let _ = timeout(Duration::from_secs(1), conn.wait_finished()).await;
        }
    }

    /// MX `DoOneOffStream`: open a stream, send `payload`, wait for the ack and the single
    /// response frame. With `no_ack_or_data` (MX LS request type 4) the payload is sent without
    /// requiring an ack and no response is awaited (returns an empty vec).
    pub async fn one_off(
        &self,
        payload: Vec<u8>,
        no_ack_or_data: bool,
    ) -> Result<Vec<u8>, DgwError> {
        let inner = &self.inner;
        let conn = inner.current_conn().ok_or(DgwError::NotOpen)?;
        let mut oneoff = None;
        let stream = inner
            .register(&conn, |id| {
                let s = Arc::new(OneOffStream::new(conn.clone(), id, no_ack_or_data));
                oneoff = Some(s.clone());
                StreamRef::OneOff(s)
            })
            .inspect_err(|err| {
                if !matches!(err, DgwError::NotOpen) {
                    conn.fatal(err.clone());
                }
            })?;
        let Some(oneoff) = oneoff else {
            return Err(DgwError::NotOpen);
        };
        let mut cleanup = OneOffCleanup {
            socket: inner.clone(),
            conn: conn.clone(),
            stream,
            armed: true,
        };
        let result = oneoff.run(payload).await;
        if result.is_ok() {
            cleanup.armed = false;
        }
        result
    }

    /// MX `EstablishStream`. Any failure is fatal for the connection, like in MX.
    pub async fn establish_stream(&self, init: StreamInit) -> Result<PersistentStream, DgwError> {
        let inner = &self.inner;
        let StreamInit {
            parameters,
            init_payload,
            log_name,
            frames,
            on_close,
        } = init;
        let parameters = match parameters {
            serde_json::Value::Null => None,
            other => {
                Some(serde_json::to_vec(&other).map_err(|e| DgwError::Protocol(e.to_string()))?)
            }
        };
        let init_payload = (!init_payload.is_empty()).then_some(init_payload);
        let conn = inner.current_conn().ok_or(DgwError::NotOpen)?;
        let mut guard = FatalOnDrop {
            conn: conn.clone(),
            armed: true,
        };
        let mut persistent = None;
        let result = match inner.register(&conn, |id| {
            let s = Arc::new(PersistentInner::new(
                conn.clone(),
                id,
                log_name.clone(),
                frames,
                on_close,
            ));
            persistent = Some(s.clone());
            StreamRef::Persistent(s)
        }) {
            Err(DgwError::NotOpen) => {
                guard.armed = false;
                return Err(DgwError::NotOpen);
            }
            Err(err) => Err(err),
            Ok(_) => match persistent {
                Some(s) => s.establish(parameters, init_payload).await.map(|()| s),
                None => Err(DgwError::NotOpen),
            },
        };
        guard.armed = false;
        match result {
            Ok(s) => Ok(PersistentStream { inner: s }),
            Err(err) => {
                warn!(stream_name = %log_name, error = %err, "dgw: failed to establish stream");
                conn.fatal(err.clone());
                Err(err)
            }
        }
    }
}

/// MX readLoop's frame handler goroutine. Returns the queue so teardown can drain it.
async fn frame_handler_loop(
    conn: Arc<Connection>,
    mut rx: mpsc::Receiver<Incoming>,
) -> mpsc::Receiver<Incoming> {
    loop {
        let item = tokio::select! {
            biased;
            _ = conn.wait_done() => break,
            item = rx.recv() => item,
        };
        let Some(Incoming { stream, event }) = item else {
            break;
        };
        match event {
            IncomingEvent::Data(frame) => {
                if let Err(err) = stream.receive_frame(frame) {
                    conn.fatal(err);
                    break;
                }
            }
            IncomingEvent::EndOfData(reason) => stream.close(Some(reason)),
        }
    }
    rx
}

/// MX readLoop's pong timeout goroutine: no ping or pong from the server for `PONG_TIMEOUT`.
async fn pong_timeout_loop(conn: Arc<Connection>) {
    loop {
        let deadline = conn.pong_deadline();
        tokio::select! {
            biased;
            _ = conn.wait_done() => return,
            _ = sleep_until(deadline) => {
                if Instant::now() >= conn.pong_deadline() {
                    conn.fatal(DgwError::PongTimeout);
                    return;
                }
            }
        }
    }
}

/// MX readLoop's ping goroutine.
async fn ping_loop(conn: Arc<Connection>) {
    let period = conn.timeouts.ping_interval;
    let mut ticker = interval_at(Instant::now() + period, period);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            biased;
            _ = conn.wait_done() => return,
            _ = ticker.tick() => conn.try_write_frame(Frame::Ping, "ping").await,
        }
    }
}

/// MX readLoop's read goroutine.
async fn read_loop(
    socket: Arc<SocketInner>,
    conn: Arc<Connection>,
    mut stream: SplitStream<WsStream>,
    incoming: mpsc::Sender<Incoming>,
) {
    loop {
        let msg = tokio::select! {
            biased;
            _ = conn.wait_done() => return,
            msg = stream.next() => msg,
        };
        match msg {
            None => {
                conn.fatal(DgwError::Read("connection closed".into()));
                return;
            }
            Some(Err(err)) => {
                conn.fatal(DgwError::Read(err.to_string()));
                return;
            }
            Some(Ok(Message::Binary(data))) => {
                let mut rest: &[u8] = &data;
                while !rest.is_empty() {
                    match Frame::decode(rest) {
                        Ok((frame, remaining)) => {
                            rest = remaining;
                            handle_frame(&socket, &conn, frame, &incoming).await;
                        }
                        Err(err) => {
                            // MX: drop the rest of the message (frames never span messages).
                            warn!(error = %err, remaining = rest.len(), "Failed to unmarshal DGW frame, dropping");
                            break;
                        }
                    }
                }
            }
            Some(Ok(Message::Close(frame))) => {
                let (code, reason) = match frame {
                    Some(f) => (u16::from(f.code), f.reason.to_string()),
                    None => (1005, String::new()), // StatusNoStatusRcvd
                };
                let err = DgwError::CloseStatus { code, reason };
                conn.fatal(err.clone());
                conn.override_error(err);
                // Give tungstenite a chance to flush its close reply before the socket is dropped.
                let _ = timeout(Duration::from_millis(500), stream.next()).await;
                return;
            }
            Some(Ok(Message::Text(text))) => {
                warn!(
                    len = text.len(),
                    "Unexpected non-binary DGW message, dropping"
                );
            }
            // WebSocket-level ping/pong is answered by tungstenite.
            Some(Ok(_)) => {}
        }
    }
}

/// MX readLoop `handleFrame`.
async fn handle_frame(
    socket: &Arc<SocketInner>,
    conn: &Arc<Connection>,
    frame: Frame,
    incoming: &mpsc::Sender<Incoming>,
) {
    match frame {
        Frame::Pong => conn.reset_pong_deadline(),
        Frame::Ping => {
            conn.reset_pong_deadline();
            let conn = conn.clone();
            tokio::spawn(async move { conn.try_write_frame(Frame::Pong, "pong").await });
        }
        Frame::EstablishStream {
            stream_id,
            parameters,
        } => match socket.get_stream(stream_id) {
            Some(stream) => stream.receive_establish(&parameters),
            None => warn!(
                stream_id,
                "Received establish stream response for unknown stream, dropping"
            ),
        },
        Frame::Data(frame) => match socket.get_stream(frame.stream_id) {
            None => {
                warn!(
                    stream_id = frame.stream_id,
                    ack_id = frame.ack_id,
                    "Received data frame for unknown stream"
                );
                if frame.requires_ack {
                    let conn = conn.clone();
                    let ack = Frame::Ack {
                        stream_id: frame.stream_id,
                        ack_id: frame.ack_id,
                    };
                    tokio::spawn(async move {
                        conn.try_write_frame(ack, "ack for unknown stream").await
                    });
                }
            }
            Some(stream) => {
                let item = Incoming {
                    stream,
                    event: IncomingEvent::Data(frame),
                };
                tokio::select! {
                    _ = incoming.send(item) => {}
                    _ = conn.wait_done() => {}
                }
            }
        },
        Frame::Ack { stream_id, ack_id } => match socket.get_stream(stream_id) {
            None => warn!(stream_id, ack_id, "Encountered ack for unknown stream"),
            Some(stream) if !stream.receive_ack(ack_id) => {
                warn!(stream_id, ack_id, "Encountered ack for unknown request")
            }
            Some(_) => trace!(stream_id, ack_id, "Received ack frame"),
        },
        Frame::EndOfData { stream_id } => {
            handle_end_of_data(socket, conn, stream_id, EndOfDataReason::UNKNOWN, incoming).await
        }
        Frame::EndOfDataWithReason { stream_id, reason } => {
            handle_end_of_data(socket, conn, stream_id, reason, incoming).await
        }
        Frame::Drain { reason } => {
            debug!(%reason, "Received drain frame, reconnecting");
            conn.fatal(DgwError::Drain(reason));
        }
        Frame::Deauth => {
            debug!("Received deauth frame");
            // MX only treats deauth as fatal on the HTTP stream transport.
            if conn.extended_data {
                conn.fatal(DgwError::Deauth);
            }
        }
        Frame::Unsupported { raw } => warn!(
            frame_type = %FrameType(raw.first().copied().unwrap_or(0)),
            len = raw.len(),
            "Encountered unknown unsupported frame, dropping with potential data loss"
        ),
    }
}

async fn handle_end_of_data(
    socket: &Arc<SocketInner>,
    conn: &Arc<Connection>,
    stream_id: StreamId,
    reason: EndOfDataReason,
    incoming: &mpsc::Sender<Incoming>,
) {
    let Some(stream) = socket.pop_stream(stream_id) else {
        debug!(stream_id, %reason, "Received end of data frame for unknown stream");
        return;
    };
    debug!(stream_id, %reason, "Received end of data frame");
    let item = Incoming {
        stream: stream.clone(),
        event: IncomingEvent::EndOfData(reason),
    };
    tokio::select! {
        res = incoming.send(item) => {
            if res.is_err() {
                stream.close(None);
            }
        }
        _ = conn.wait_done() => stream.close(None),
    }
}

/// End of MX `readLoop`: wait for all tasks, close every stream and report the final error.
async fn teardown(
    socket: Arc<SocketInner>,
    conn: Arc<Connection>,
    tasks: [JoinHandle<Option<()>>; 4],
    frame_task: JoinHandle<Option<mpsc::Receiver<Incoming>>>,
) {
    conn.wait_done().await;
    for task in tasks {
        let _ = task.await;
    }
    if let Ok(Some(mut rx)) = frame_task.await {
        rx.close();
        while let Ok(item) = rx.try_recv() {
            if let IncomingEvent::EndOfData(_) = item.event {
                item.stream.close(None);
            }
        }
    }
    let streams = std::mem::take(&mut *lock(&socket.streams));
    for stream in streams.into_values() {
        stream.close(None);
    }
    socket.next_stream_id.store(0, Ordering::SeqCst);
    {
        let mut current = lock(&socket.conn);
        if current.as_ref().is_some_and(|c| Arc::ptr_eq(c, &conn)) {
            *current = None;
        }
    }
    let err = if socket.stopping.load(Ordering::SeqCst) {
        DgwError::Stopped
    } else {
        conn.error()
            .unwrap_or_else(|| DgwError::Closed("connection ended".into()))
    };
    debug!(error = %err, "DGW socket closed");
    conn.finish(err);
}

impl DgwError {
    /// MX `IsUnauthorized`: `ErrUnauthorized` or a WebSocket close with status 4003.
    pub fn is_unauthorized(&self) -> bool {
        matches!(self, DgwError::Unauthorized)
            || self.close_status() == Some(CLOSE_STATUS_UNAUTHORIZED)
    }

    /// WebSocket close status received from the server, if that is what ended the connection
    /// (MX `websocket.CloseStatus`).
    pub fn close_status(&self) -> Option<u16> {
        match self {
            DgwError::CloseStatus { code, .. } => Some(*code),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts() -> SocketOptions {
        SocketOptions {
            ws_url: "https://gateway.facebook.com/ws/lightspeed".into(),
            origin: "https://www.facebook.com".into(),
            cookie_header: "c_user=100; xs=secret".into(),
            user_agent: "UA".into(),
            facebook: true,
            logging_id: false,
            app_stream_group: None,
            app_id: "2220391788200892".into(),
            user_id: "100012345".into(),
            device_id: "0c9a3e9b-8b8c-4d4e-9a2b-1f2e3d4c5b6a".into(),
        }
    }

    #[test]
    fn url_matches_go_encoding() {
        assert_eq!(
            conn_url(&opts(), None),
            "wss://gateway.facebook.com/ws/lightspeed?x-dgw-appid=2220391788200892\
             &x-dgw-appversion=0&x-dgw-authtype=1%3A0\
             &x-dgw-deviceid=0c9a3e9b-8b8c-4d4e-9a2b-1f2e3d4c5b6a&x-dgw-tier=prod\
             &x-dgw-uuid=100012345&x-dgw-version=5"
        );
        let mut o = opts();
        o.facebook = false;
        o.app_stream_group = Some("group 1".into());
        assert_eq!(
            conn_url(&o, Some("log-id")),
            "wss://gateway.facebook.com/ws/lightspeed?x-dgw-app-stream-group=group+1\
             &x-dgw-appid=2220391788200892&x-dgw-appversion=0&x-dgw-authtype=6%3A0\
             &x-dgw-deviceid=0c9a3e9b-8b8c-4d4e-9a2b-1f2e3d4c5b6a&x-dgw-loggingid=log-id\
             &x-dgw-tier=prod&x-dgw-uuid=100012345&x-dgw-version=5"
        );
        // Empty stream group is omitted, like MX.
        o.app_stream_group = Some(String::new());
        assert!(!conn_url(&o, None).contains("stream-group"));
    }

    #[test]
    fn query_escape_matches_go() {
        assert_eq!(query_escape("a-b_c.d~e"), "a-b_c.d~e");
        assert_eq!(query_escape("1:0"), "1%3A0");
        assert_eq!(query_escape("a b*c/d"), "a+b%2Ac%2Fd");
        assert_eq!(query_escape("é"), "%C3%A9");
    }

    #[test]
    fn headers_match_go() {
        let h = conn_headers(&opts());
        let names: Vec<_> = h.iter().map(|(k, _)| *k).collect();
        assert_eq!(
            names,
            [
                "cookie",
                "user-agent",
                "origin",
                "sec-fetch-dest",
                "sec-fetch-mode",
                "sec-fetch-site"
            ]
        );
        assert_eq!(h[0].1, "c_user=100; xs=secret");
        assert_eq!(h[3].1, "empty");
        assert_eq!(h[4].1, "websocket");
        assert_eq!(h[5].1, "same-site");
    }

    #[test]
    fn options_debug_redacts_cookie() {
        let s = format!("{:?}", opts());
        assert!(!s.contains("secret"), "{s}");
    }

    #[test]
    fn device_id_generated_when_empty() {
        let mut o = opts();
        o.device_id.clear();
        let s = Socket::new(o);
        let id = s.options().device_id;
        assert_eq!(uuid::Uuid::parse_str(&id).unwrap().get_version_num(), 4);
    }

    fn dummy_stream(id: StreamId) -> StreamRef {
        StreamRef::OneOff(Arc::new(OneOffStream::new(
            Connection::detached(),
            id,
            false,
        )))
    }

    #[test]
    fn stream_ids_count_from_zero() {
        let s = Socket::new(opts());
        let streams = HashMap::new();
        for expected in 0..5 {
            assert_eq!(s.inner.claim_next_stream_id(&streams).unwrap(), expected);
        }
    }

    #[test]
    fn stream_ids_before_overflow_do_not_check_collisions() {
        // MX only checks for IDs in use after the counter overflowed.
        let s = Socket::new(opts());
        let mut streams = HashMap::new();
        streams.insert(0, dummy_stream(0));
        assert_eq!(s.inner.claim_next_stream_id(&streams).unwrap(), 0);
    }

    #[test]
    fn stream_ids_overflow_modulo_65535_and_skip_used() {
        let s = Socket::new(opts());
        let mut streams = HashMap::new();
        s.inner.next_stream_id.store(65535, Ordering::SeqCst);
        assert_eq!(s.inner.claim_next_stream_id(&streams).unwrap(), 65535);
        // 65536 % 65535 == 1 (MX uses `% MaxStreamID`, not `% 65536`).
        assert_eq!(s.inner.claim_next_stream_id(&streams).unwrap(), 1);
        streams.insert(2, dummy_stream(2));
        streams.insert(3, dummy_stream(3));
        assert_eq!(s.inner.claim_next_stream_id(&streams).unwrap(), 4);
        // 131070 % 65535 == 0
        s.inner.next_stream_id.store(131070, Ordering::SeqCst);
        assert_eq!(s.inner.claim_next_stream_id(&streams).unwrap(), 0);
    }

    #[test]
    fn stream_ids_exhausted() {
        let s = Socket::new(opts());
        let streams: HashMap<_, _> = (0..=u16::MAX).map(|i| (i, dummy_stream(i))).collect();
        s.inner.next_stream_id.store(70000, Ordering::SeqCst);
        assert!(matches!(
            s.inner.claim_next_stream_id(&streams),
            Err(DgwError::ExhaustedStreamIds)
        ));
    }

    #[test]
    fn register_refuses_dead_connection() {
        let s = Socket::new(opts());
        let conn = Connection::detached();
        let stream = s.inner.register(&conn, dummy_stream).unwrap();
        assert_eq!(stream.id(), 0);
        conn.fatal(DgwError::PongTimeout);
        assert!(matches!(
            s.inner.register(&conn, dummy_stream),
            Err(DgwError::NotOpen)
        ));
    }

    #[test]
    fn unauthorized_detection() {
        assert!(DgwError::Unauthorized.is_unauthorized());
        assert!(
            DgwError::CloseStatus {
                code: 4003,
                reason: String::new()
            }
            .is_unauthorized()
        );
        assert!(
            !DgwError::CloseStatus {
                code: 4000,
                reason: String::new()
            }
            .is_unauthorized()
        );
        assert!(!DgwError::Dial("status code 401".into()).is_unauthorized());
    }

    #[tokio::test]
    async fn not_open_before_connect() {
        let s = Socket::new(opts());
        assert!(!s.is_connected());
        assert!(matches!(
            s.one_off(vec![], false).await,
            Err(DgwError::NotOpen)
        ));
        let (tx, _rx) = mpsc::unbounded_channel();
        let res = s
            .establish_stream(StreamInit {
                parameters: serde_json::Value::Null,
                init_payload: vec![],
                log_name: String::new(),
                frames: tx,
                on_close: None,
            })
            .await;
        assert!(matches!(res, Err(DgwError::NotOpen)));
        assert!(matches!(s.closed().await, DgwError::NotOpen));
        s.disconnect().await;
        assert!(matches!(s.connect().await, Err(DgwError::Stopped)));
    }
}
