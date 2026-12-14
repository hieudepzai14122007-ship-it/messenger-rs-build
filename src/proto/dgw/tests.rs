// End-to-end tests of the DGW socket against a mock gateway (server side written here with
// tokio-tungstenite), plus a mock HTTP CONNECT proxy.
//
// Part of the port of mautrix-meta's pkg/messagix/dgw. AGPL-3.0-or-later.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, sleep, timeout};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use tokio_tungstenite::tungstenite::protocol::CloseFrame;

use super::conn::{ProxySetting, Timeouts};
use super::*;

const WAIT: Duration = Duration::from_secs(5);

fn init_logging() {
    let _ = tracing_subscriber::fmt()
        .with_test_writer()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .try_init();
}

/// Timeouts generous enough not to fire in normal-flow tests.
fn normal() -> Timeouts {
    Timeouts {
        ack: Duration::from_secs(3),
        response: Duration::from_secs(5),
        ping_interval: Duration::from_secs(60),
        pong: Duration::from_secs(60),
        write: Duration::from_secs(5),
        dial: Duration::from_secs(5),
        disconnect: Duration::from_secs(3),
    }
}

const APP_ID: &str = "2220391788200892";
const USER_ID: &str = "100012345678";
const DEVICE_ID: &str = "0c9a3e9b-8b8c-4d4e-9a2b-1f2e3d4c5b6a";

fn test_opts(url: &str) -> SocketOptions {
    SocketOptions {
        ws_url: url.to_owned(),
        origin: "https://www.facebook.com".into(),
        cookie_header: "c_user=100012345678; xs=12%3Asecret".into(),
        user_agent: "Mozilla/5.0 (X11; Linux x86_64) TestAgent".into(),
        facebook: true,
        logging_id: true,
        app_stream_group: None,
        app_id: APP_ID.into(),
        user_id: USER_ID.into(),
        device_id: DEVICE_ID.into(),
    }
}

fn data(stream_id: u16, payload: &[u8], requires_ack: bool, ack_id: u16) -> Frame {
    Frame::Data(DataFrame {
        stream_id,
        payload: payload.to_vec(),
        requires_ack,
        ack_id,
        content_type: None,
    })
}

fn establish(stream_id: u16, params: &str) -> Frame {
    Frame::EstablishStream {
        stream_id,
        parameters: params.as_bytes().to_vec(),
    }
}

const OK: &str = r#"{"code":200}"#;

// ---------------------------------------------------------------------------------------------
// Mock gateway

/// Server-side decoding of a client message. Unlike the client decoder (which, like MX,
/// requires valid JSON), the gateway accepts the zero-length parameter block that MX sends for
/// persistent streams without parameters.
fn server_decode(mut raw: &[u8]) -> Vec<Frame> {
    let mut frames = Vec::new();
    while !raw.is_empty() {
        if raw.len() >= 6 && raw[0] == FrameType::ESTAB_STREAM.0 && raw[3..6] == [0, 0, 0] {
            frames.push(Frame::EstablishStream {
                stream_id: u16::from_le_bytes([raw[1], raw[2]]),
                parameters: Vec::new(),
            });
            raw = &raw[6..];
            continue;
        }
        match Frame::decode(raw) {
            Ok((frame, rest)) => {
                frames.push(frame);
                raw = rest;
            }
            Err(err) => panic!("client sent a malformed frame ({err}): {raw:x?}"),
        }
    }
    frames
}

struct MockServer {
    addr: SocketAddr,
    conns: mpsc::UnboundedReceiver<MockConn>,
}

type Captured = Arc<Mutex<Option<(String, Vec<(String, String)>)>>>;

impl MockServer {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, conns) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let tx = tx.clone();
                tokio::spawn(async move {
                    let captured: Captured = Arc::new(Mutex::new(None));
                    let cap = captured.clone();
                    let callback = move |req: &Request, resp: Response| {
                        let headers = req
                            .headers()
                            .iter()
                            .map(|(k, v)| {
                                (
                                    k.as_str().to_owned(),
                                    String::from_utf8_lossy(v.as_bytes()).into_owned(),
                                )
                            })
                            .collect();
                        *cap.lock().unwrap() = Some((req.uri().to_string(), headers));
                        Ok(resp)
                    };
                    if let Ok(ws) = tokio_tungstenite::accept_hdr_async(tcp, callback).await {
                        let (uri, headers) = captured.lock().unwrap().take().unwrap();
                        let _ = tx.send(MockConn { ws, uri, headers });
                    }
                });
            }
        });
        Self { addr, conns }
    }

    fn url(&self) -> String {
        format!("ws://{}/ws/lightspeed", self.addr)
    }

    async fn accept(&mut self) -> MockConn {
        timeout(WAIT, self.conns.recv())
            .await
            .expect("no connection to the mock server")
            .expect("mock server stopped")
    }
}

struct MockConn {
    ws: WebSocketStream<TcpStream>,
    uri: String,
    headers: Vec<(String, String)>,
}

impl MockConn {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// Next binary message from the client; `None` once the client closed or dropped.
    async fn recv_raw(&mut self) -> Option<Vec<u8>> {
        loop {
            match timeout(WAIT, self.ws.next())
                .await
                .expect("timed out waiting for a client message")
            {
                Some(Ok(Message::Binary(b))) => return Some(b.to_vec()),
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return None,
                Some(Ok(_)) => continue,
            }
        }
    }

    /// Next client message as frames, skipping keepalive pings.
    async fn recv(&mut self) -> Vec<Frame> {
        loop {
            let raw = self.recv_raw().await.expect("client closed the connection");
            let frames = server_decode(&raw);
            if frames != [Frame::Ping] {
                return frames;
            }
        }
    }

    async fn send(&mut self, frames: &[Frame]) {
        self.send_raw(encode_frames(frames, false)).await;
    }

    async fn send_raw(&mut self, bytes: Vec<u8>) {
        self.ws.send(Message::binary(bytes)).await.unwrap();
    }

    async fn close(&mut self, code: u16, reason: &str) {
        let frame = CloseFrame {
            code: code.into(),
            reason: reason.into(),
        };
        self.ws.close(Some(frame)).await.unwrap();
        // Read until the client's close reply / disconnect.
        while let Ok(Some(Ok(_))) = timeout(WAIT, self.ws.next()).await {}
    }

    /// Wait for the client's close frame and answer it. Returns its status code.
    async fn expect_close(&mut self) -> Option<u16> {
        loop {
            match timeout(WAIT, self.ws.next())
                .await
                .expect("timed out waiting for close")
            {
                Some(Ok(Message::Close(frame))) => {
                    let _ = self.ws.flush().await; // sends tungstenite's close reply
                    return frame.map(|f| f.code.into());
                }
                Some(Err(_)) | None => return None,
                Some(Ok(_)) => continue,
            }
        }
    }

    /// True if the client dropped the connection within `WAIT`.
    async fn wait_disconnected(&mut self) -> bool {
        timeout(WAIT, async {
            loop {
                match self.ws.next().await {
                    Some(Ok(_)) => continue,
                    _ => return,
                }
            }
        })
        .await
        .is_ok()
    }
}

async fn connected(timeouts: Timeouts) -> (Socket, MockServer, MockConn) {
    init_logging();
    let mut server = MockServer::start().await;
    let socket = Socket::with_tuning(test_opts(&server.url()), timeouts, ProxySetting::FromEnv);
    socket.connect().await.expect("connect");
    let conn = server.accept().await;
    (socket, server, conn)
}

fn spawn_one_off(
    socket: &Socket,
    payload: &[u8],
    no_ack_or_data: bool,
) -> tokio::task::JoinHandle<Result<Vec<u8>, DgwError>> {
    let socket = socket.clone();
    let payload = payload.to_vec();
    tokio::spawn(async move { socket.one_off(payload, no_ack_or_data).await })
}

struct StreamHandles {
    frames: mpsc::UnboundedReceiver<Vec<u8>>,
    on_close: oneshot::Receiver<String>,
    task: tokio::task::JoinHandle<Result<PersistentStream, DgwError>>,
}

fn spawn_establish(socket: &Socket, parameters: serde_json::Value, init: &[u8]) -> StreamHandles {
    let (tx, frames) = mpsc::unbounded_channel();
    let (close_tx, on_close) = oneshot::channel();
    let socket = socket.clone();
    let init = StreamInit {
        parameters,
        init_payload: init.to_vec(),
        log_name: "db 1".into(),
        frames: tx,
        on_close: Some(Box::new(move |reason| {
            let _ = close_tx.send(reason);
        })),
    };
    let task = tokio::spawn(async move { socket.establish_stream(init).await });
    StreamHandles {
        frames,
        on_close,
        task,
    }
}

async fn closed_within(socket: &Socket, limit: Duration) -> DgwError {
    timeout(limit, socket.closed())
        .await
        .expect("socket did not close in time")
}

async fn joined<T>(task: tokio::task::JoinHandle<T>) -> T {
    timeout(WAIT, task)
        .await
        .expect("task timed out")
        .expect("task panicked")
}

// ---------------------------------------------------------------------------------------------
// Handshake

#[tokio::test]
async fn handshake_sends_go_query_and_headers() {
    let (socket, mut server, conn) = connected(normal()).await;
    let (path, query) = conn.uri.split_once('?').expect("query string");
    assert_eq!(path, "/ws/lightspeed");
    let params: Vec<(&str, &str)> = query
        .split('&')
        .map(|kv| kv.split_once('=').expect("key=value"))
        .collect();
    let keys: Vec<&str> = params.iter().map(|(k, _)| *k).collect();
    // url.Values.Encode sorts by key.
    assert_eq!(
        keys,
        [
            "x-dgw-appid",
            "x-dgw-appversion",
            "x-dgw-authtype",
            "x-dgw-deviceid",
            "x-dgw-loggingid",
            "x-dgw-tier",
            "x-dgw-uuid",
            "x-dgw-version",
        ]
    );
    let get = |k: &str| params.iter().find(|(key, _)| *key == k).unwrap().1;
    assert_eq!(get("x-dgw-appid"), APP_ID);
    assert_eq!(get("x-dgw-appversion"), "0");
    assert_eq!(get("x-dgw-authtype"), "1%3A0");
    assert_eq!(get("x-dgw-deviceid"), DEVICE_ID);
    assert_eq!(get("x-dgw-tier"), "prod");
    assert_eq!(get("x-dgw-uuid"), USER_ID);
    assert_eq!(get("x-dgw-version"), "5");
    let logging_id = get("x-dgw-loggingid").to_owned();
    assert_eq!(
        uuid::Uuid::parse_str(&logging_id)
            .unwrap()
            .get_version_num(),
        4
    );

    assert_eq!(
        conn.header("cookie"),
        Some("c_user=100012345678; xs=12%3Asecret")
    );
    assert_eq!(
        conn.header("user-agent"),
        Some("Mozilla/5.0 (X11; Linux x86_64) TestAgent")
    );
    assert_eq!(conn.header("origin"), Some("https://www.facebook.com"));
    assert_eq!(conn.header("sec-fetch-dest"), Some("empty"));
    assert_eq!(conn.header("sec-fetch-mode"), Some("websocket"));
    assert_eq!(conn.header("sec-fetch-site"), Some("same-site"));
    assert_eq!(conn.header("sec-websocket-version"), Some("13"));
    // No compression extension is negotiated (coder/websocket default).
    assert_eq!(conn.header("sec-websocket-extensions"), None);

    // A new logging ID on every connection.
    assert!(socket.is_connected());
    assert!(matches!(socket.connect().await, Err(DgwError::AlreadyOpen)));
    socket.force_reconnect();
    assert!(matches!(
        closed_within(&socket, WAIT).await,
        DgwError::Closed(_)
    ));
    assert!(!socket.is_connected());
    socket.connect().await.unwrap();
    let conn2 = server.accept().await;
    assert!(!conn2.uri.contains(&logging_id));
    assert!(conn2.uri.contains("x-dgw-loggingid="));
}

#[tokio::test]
async fn handshake_with_https_url_and_stream_group() {
    // The MX endpoint is an https:// URL; it is dialed as ws(s)://.
    init_logging();
    let mut server = MockServer::start().await;
    let mut opts = test_opts(&format!("http://{}/ws/lightspeed", server.addr));
    opts.facebook = false;
    opts.logging_id = false;
    opts.app_stream_group = Some("group-1".into());
    let socket = Socket::with_tuning(opts, normal(), ProxySetting::FromEnv);
    socket.connect().await.unwrap();
    let conn = server.accept().await;
    assert_eq!(
        conn.uri,
        format!(
            "/ws/lightspeed?x-dgw-app-stream-group=group-1&x-dgw-appid={APP_ID}\
             &x-dgw-appversion=0&x-dgw-authtype=6%3A0&x-dgw-deviceid={DEVICE_ID}\
             &x-dgw-tier=prod&x-dgw-uuid={USER_ID}&x-dgw-version=5"
        )
    );
}

#[tokio::test]
async fn dial_http_error_reports_status() {
    init_logging();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut tcp, _) = listener.accept().await.unwrap();
        let mut buf = vec![0; 4096];
        let _ = tcp.read(&mut buf).await;
        let _ = tcp
            .write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n")
            .await;
        sleep(Duration::from_millis(200)).await;
    });
    let socket = Socket::with_tuning(
        test_opts(&format!("ws://{addr}/ws/lightspeed")),
        normal(),
        ProxySetting::FromEnv,
    );
    let err = socket.connect().await.unwrap_err();
    assert!(
        matches!(&err, DgwError::Dial(msg) if msg.contains("status code 401")),
        "{err}"
    );
    // Like MX, an HTTP 401 on the upgrade is a dial error, not "unauthorized".
    assert!(!err.is_unauthorized());
    assert!(!socket.is_connected());
}

#[tokio::test]
async fn dial_times_out() {
    init_logging();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        // Accept and never answer the upgrade.
        let (_tcp, _) = listener.accept().await.unwrap();
        sleep(Duration::from_secs(10)).await;
    });
    let mut t = normal();
    t.dial = Duration::from_millis(300);
    let socket = Socket::with_tuning(
        test_opts(&format!("ws://{addr}/")),
        t,
        ProxySetting::FromEnv,
    );
    let start = Instant::now();
    let err = socket.connect().await.unwrap_err();
    assert!(
        matches!(&err, DgwError::Dial(m) if m.contains("timed out")),
        "{err}"
    );
    assert!(start.elapsed() < Duration::from_secs(3));
}

// ---------------------------------------------------------------------------------------------
// One-off streams

#[tokio::test]
async fn one_off_request_response() {
    let (socket, _server, mut conn) = connected(normal()).await;
    let payload = br#"{"app_id":"1","payload":"{}","request_id":1,"type":3}"#;
    let call = spawn_one_off(&socket, payload, false);

    // Establish (stream 0, params "{}") and the data frame (ack required, ack ID 0) arrive in
    // one WebSocket message, exactly as MX writeFrames builds it.
    let raw = conn.recv_raw().await.unwrap();
    let mut expected = vec![0x0f, 0x00, 0x00, 0x02, 0x00, 0x00, b'{', b'}'];
    expected.extend_from_slice(&[0x0d, 0x00, 0x00, (payload.len() + 2) as u8, 0x00, 0x00]);
    expected.extend_from_slice(&[0x00, 0x80]);
    expected.extend_from_slice(payload);
    assert_eq!(raw, expected);

    conn.send(&[
        establish(0, OK),
        Frame::Ack {
            stream_id: 0,
            ack_id: 0,
        },
        data(0, br#"{"request_id":1,"payload":"..."}"#, true, 5),
    ])
    .await;
    let resp = joined(call).await.unwrap();
    assert_eq!(resp, br#"{"request_id":1,"payload":"..."}"#);

    // The client acks the response, then ends the stream (two separate messages).
    assert_eq!(
        conn.recv_raw().await.unwrap(),
        [0x0c, 0x00, 0x00, 0x02, 0x00, 0x00, 0x05, 0x00]
    );
    assert_eq!(conn.recv_raw().await.unwrap(), [0x0e, 0x00, 0x00]);
    conn.send(&[Frame::EndOfData { stream_id: 0 }]).await;

    // The next request gets stream ID 1. This time each answer comes in its own message and
    // the response does not require an ack.
    let call = spawn_one_off(&socket, b"second", false);
    let frames = conn.recv().await;
    assert_eq!(frames, [establish(1, "{}"), data(1, b"second", true, 0)]);
    conn.send(&[establish(1, OK)]).await;
    conn.send(&[Frame::Ack {
        stream_id: 1,
        ack_id: 0,
    }])
    .await;
    conn.send(&[data(1, b"answer", false, 0)]).await;
    assert_eq!(joined(call).await.unwrap(), b"answer");
    assert_eq!(conn.recv().await, [Frame::EndOfData { stream_id: 1 }]);
    assert!(socket.is_connected());
}

#[tokio::test]
async fn one_off_concurrent_requests_are_multiplexed() {
    let (socket, _server, mut conn) = connected(normal()).await;
    let calls: Vec<_> = (0..3u8)
        .map(|i| spawn_one_off(&socket, &[b'a' + i], false))
        .collect();
    let mut ids = Vec::new();
    for _ in 0..3 {
        let frames = conn.recv().await;
        let Frame::Data(d) = &frames[1] else {
            panic!("expected data frame, got {frames:?}")
        };
        ids.push((d.stream_id, d.payload.clone()));
    }
    ids.sort();
    assert_eq!(ids.iter().map(|(id, _)| *id).collect::<Vec<_>>(), [0, 1, 2]);
    // Answer in reverse order; each caller must get the answer for its own stream.
    for (id, payload) in ids.iter().rev() {
        let mut answer = b"re:".to_vec();
        answer.extend_from_slice(payload);
        conn.send(&[
            establish(*id, OK),
            Frame::Ack {
                stream_id: *id,
                ack_id: 0,
            },
            data(*id, &answer, false, 0),
        ])
        .await;
    }
    for (i, call) in calls.into_iter().enumerate() {
        assert_eq!(
            joined(call).await.unwrap(),
            [b'r', b'e', b':', b'a' + i as u8]
        );
    }
}

#[tokio::test]
async fn one_off_no_ack_or_data() {
    let (socket, _server, mut conn) = connected(normal()).await;
    let call = spawn_one_off(&socket, b"x", true);
    // Data frame without the ack flag.
    assert_eq!(
        conn.recv_raw().await.unwrap(),
        [
            0x0f, 0x00, 0x00, 0x02, 0x00, 0x00, b'{', b'}', 0x0d, 0x00, 0x00, 0x03, 0x00, 0x00,
            0x00, 0x00, b'x'
        ]
    );
    conn.send(&[establish(0, OK)]).await;
    assert_eq!(joined(call).await.unwrap(), Vec::<u8>::new());
}

#[tokio::test]
async fn one_off_establish_error() {
    let (socket, _server, mut conn) = connected(normal()).await;
    let call = spawn_one_off(&socket, b"req", false);
    conn.recv().await;
    conn.send(&[establish(0, r#"{"code":403,"message":"nope"}"#)])
        .await;
    let err = joined(call).await.unwrap_err();
    assert!(
        matches!(&err, DgwError::Establish(m) if m == "code 403"),
        "{err}"
    );
    assert_eq!(err.to_string(), "dgw: establish error: code 403");
    // The client ends the failed stream; the connection stays up.
    assert_eq!(conn.recv().await, [Frame::EndOfData { stream_id: 0 }]);
    assert!(socket.is_connected());
}

#[tokio::test]
async fn one_off_establish_without_code() {
    let (socket, _server, mut conn) = connected(normal()).await;
    let call = spawn_one_off(&socket, b"req", false);
    conn.recv().await;
    conn.send(&[establish(0, r#"{"status":"ok"}"#)]).await;
    let err = joined(call).await.unwrap_err();
    assert!(
        matches!(&err, DgwError::Establish(m) if m == "no response status code"),
        "{err}"
    );
}

#[tokio::test]
async fn one_off_ack_timeout() {
    let mut t = normal();
    t.ack = Duration::from_millis(300);
    let (socket, _server, mut conn) = connected(t).await;
    let start = Instant::now();
    let call = spawn_one_off(&socket, b"req", false);
    conn.recv().await;
    let err = joined(call).await.unwrap_err();
    assert!(start.elapsed() >= Duration::from_millis(300));
    assert!(
        matches!(err, DgwError::AckTimeout(" for establish frame")),
        "{err}"
    );
    assert_eq!(conn.recv().await, [Frame::EndOfData { stream_id: 0 }]);

    // Established but the init payload is never acked.
    let call = spawn_one_off(&socket, b"req", false);
    conn.recv().await;
    conn.send(&[establish(1, OK)]).await;
    let err = joined(call).await.unwrap_err();
    assert!(
        matches!(err, DgwError::AckTimeout(" for init payload")),
        "{err}"
    );
    assert_eq!(conn.recv().await, [Frame::EndOfData { stream_id: 1 }]);
    assert!(socket.is_connected());
}

#[tokio::test]
async fn one_off_response_timeout() {
    let mut t = normal();
    t.response = Duration::from_millis(300);
    let (socket, _server, mut conn) = connected(t).await;
    let call = spawn_one_off(&socket, b"req", false);
    conn.recv().await;
    conn.send(&[
        establish(0, OK),
        Frame::Ack {
            stream_id: 0,
            ack_id: 0,
        },
    ])
    .await;
    let err = joined(call).await.unwrap_err();
    assert!(matches!(err, DgwError::ResponseTimeout), "{err}");
    assert_eq!(conn.recv().await, [Frame::EndOfData { stream_id: 0 }]);
}

#[tokio::test]
async fn one_off_ended_by_server_before_data() {
    let (socket, _server, mut conn) = connected(normal()).await;
    let call = spawn_one_off(&socket, b"req", false);
    conn.recv().await;
    conn.send(&[
        establish(0, OK),
        Frame::Ack {
            stream_id: 0,
            ack_id: 0,
        },
        Frame::EndOfDataWithReason {
            stream_id: 0,
            reason: EndOfDataReason::STREAM_ERROR,
        },
    ])
    .await;
    let err = joined(call).await.unwrap_err();
    assert!(matches!(err, DgwError::ClosedBeforeAck), "{err}");
}

#[tokio::test]
async fn one_off_cancelled_sends_end_of_data() {
    let (socket, _server, mut conn) = connected(normal()).await;
    let call = spawn_one_off(&socket, b"req", false);
    conn.recv().await;
    call.abort();
    let _ = call.await;
    assert_eq!(conn.recv().await, [Frame::EndOfData { stream_id: 0 }]);
}

// ---------------------------------------------------------------------------------------------
// Persistent streams

#[tokio::test]
async fn persistent_stream_lifecycle() {
    let (socket, _server, mut conn) = connected(normal()).await;
    let mut h = spawn_establish(&socket, serde_json::Value::Null, b"init");

    // Null parameters -> zero-length parameter block (MX sync streams), then the init payload
    // with ack ID 0 and the ack flag.
    assert_eq!(
        conn.recv_raw().await.unwrap(),
        [
            0x0f, 0x00, 0x00, 0x00, 0x00, 0x00, // establish, no params
            0x0d, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00, 0x80, b'i', b'n', b'i', b't',
        ]
    );
    conn.send(&[
        establish(0, OK),
        Frame::Ack {
            stream_id: 0,
            ack_id: 0,
        },
    ])
    .await;
    let stream = joined(h.task).await.unwrap();
    assert_eq!(stream.id(), 0);
    assert!(!stream.is_closed());

    // Pushed data frames are delivered in order; those that require it are acked.
    conn.send(&[data(0, b"push1", true, 7), data(0, b"push2", false, 0)])
        .await;
    assert_eq!(h.frames.recv().await.unwrap(), b"push1");
    assert_eq!(h.frames.recv().await.unwrap(), b"push2");
    assert_eq!(
        conn.recv().await,
        [Frame::Ack {
            stream_id: 0,
            ack_id: 7
        }]
    );

    // send_data uses the next ack ID (1) and waits for the ack.
    let send = {
        let s = stream.clone();
        tokio::spawn(async move { s.send_data(b"req2".to_vec()).await })
    };
    assert_eq!(conn.recv().await, [data(0, b"req2", true, 1)]);
    conn.send(&[Frame::Ack {
        stream_id: 0,
        ack_id: 1,
    }])
    .await;
    joined(send).await.unwrap();

    stream.send_data_no_ack(b"noack".to_vec()).await.unwrap();
    assert_eq!(conn.recv().await, [data(0, b"noack", false, 0)]);

    stream.end_data().await.unwrap();
    assert_eq!(conn.recv().await, [Frame::EndOfData { stream_id: 0 }]);

    // Server ends the stream: last data frame first, then on_close, then the channel closes.
    conn.send(&[
        data(0, b"last", false, 0),
        Frame::EndOfDataWithReason {
            stream_id: 0,
            reason: EndOfDataReason::UPSTREAM_TERMINATION,
        },
    ])
    .await;
    assert_eq!(h.frames.recv().await.unwrap(), b"last");
    assert_eq!(h.frames.recv().await, None);
    assert_eq!(
        timeout(WAIT, h.on_close).await.unwrap().unwrap(),
        "UpstreamTermination"
    );
    assert!(stream.is_closed());
    assert!(matches!(
        stream.send_data(b"x".to_vec()).await,
        Err(DgwError::AlreadyClosed)
    ));
    assert!(socket.is_connected());

    // The next stream gets ID 1 and JSON parameters.
    let h = spawn_establish(&socket, serde_json::json!({"x": 1}), b"");
    assert_eq!(conn.recv().await, [establish(1, r#"{"x":1}"#)]);
    conn.send(&[establish(1, OK)]).await;
    assert_eq!(joined(h.task).await.unwrap().id(), 1);
}

#[tokio::test]
async fn persistent_send_data_ack_timeout() {
    let mut t = normal();
    t.ack = Duration::from_millis(300);
    let (socket, _server, mut conn) = connected(t).await;
    let h = spawn_establish(&socket, serde_json::Value::Null, b"");
    conn.recv().await;
    conn.send(&[establish(0, OK)]).await;
    let stream = joined(h.task).await.unwrap();
    let err = stream.send_data(b"x".to_vec()).await.unwrap_err();
    assert!(matches!(err, DgwError::AckTimeout("")), "{err}");
    assert_eq!(conn.recv().await, [data(0, b"x", true, 0)]);
    // A late ack for the abandoned request is ignored; the connection stays up.
    conn.send(&[Frame::Ack {
        stream_id: 0,
        ack_id: 0,
    }])
    .await;
    conn.send(&[Frame::Ping]).await;
    assert_eq!(conn.recv().await, [Frame::Pong]);
    assert!(socket.is_connected());
}

#[tokio::test]
async fn persistent_end_of_data_without_reason() {
    let (socket, _server, mut conn) = connected(normal()).await;
    let mut h = spawn_establish(&socket, serde_json::Value::Null, b"");
    conn.recv().await;
    conn.send(&[establish(0, OK)]).await;
    let _stream = joined(h.task).await.unwrap();
    conn.send(&[Frame::EndOfData { stream_id: 0 }]).await;
    assert_eq!(timeout(WAIT, h.on_close).await.unwrap().unwrap(), "Unknown");
    assert_eq!(h.frames.recv().await, None);
}

#[tokio::test]
async fn persistent_establish_failure_is_fatal() {
    let (socket, _server, mut conn) = connected(normal()).await;
    let h = spawn_establish(&socket, serde_json::Value::Null, b"init");
    conn.recv().await;
    conn.send(&[establish(0, r#"{"code":500}"#)]).await;
    let err = joined(h.task).await.unwrap_err();
    assert!(
        matches!(&err, DgwError::Establish(m) if m == "code 500"),
        "{err}"
    );
    // MX EstablishStream sends any error to fatalError: the connection ends with it.
    let closed = closed_within(&socket, WAIT).await;
    assert!(
        matches!(&closed, DgwError::Establish(m) if m == "code 500"),
        "{closed}"
    );
    assert!(!socket.is_connected());
    assert!(conn.wait_disconnected().await);
}

#[tokio::test]
async fn persistent_establish_ack_timeout_is_fatal() {
    let mut t = normal();
    t.ack = Duration::from_millis(300);
    let (socket, _server, mut conn) = connected(t).await;
    let h = spawn_establish(&socket, serde_json::Value::Null, b"init");
    conn.recv().await;
    conn.send(&[establish(0, OK)]).await; // no ack for the init payload
    let err = joined(h.task).await.unwrap_err();
    assert!(
        matches!(err, DgwError::AckTimeout(" for init payload")),
        "{err}"
    );
    assert!(matches!(
        closed_within(&socket, WAIT).await,
        DgwError::AckTimeout(" for init payload")
    ));
}

#[tokio::test]
async fn connection_loss_closes_streams() {
    let (socket, _server, mut conn) = connected(normal()).await;
    let mut h = spawn_establish(&socket, serde_json::Value::Null, b"");
    conn.recv().await;
    conn.send(&[establish(0, OK)]).await;
    let stream = joined(h.task).await.unwrap();
    let send = {
        let s = stream.clone();
        tokio::spawn(async move { s.send_data(b"pending".to_vec()).await })
    };
    assert_eq!(conn.recv().await, [data(0, b"pending", true, 0)]);
    let pending_one_off = spawn_one_off(&socket, b"q", false);
    conn.recv().await;
    drop(conn); // server vanishes without a close frame

    assert!(matches!(joined(send).await, Err(DgwError::ClosedBeforeAck)));
    assert!(matches!(
        joined(pending_one_off).await,
        Err(DgwError::ClosedBeforeAck)
    ));
    assert_eq!(h.frames.recv().await, None);
    let err = closed_within(&socket, WAIT).await;
    assert!(matches!(err, DgwError::Read(_)), "{err}");
    assert!(!socket.is_connected());
    // on_close is only for server end-of-data (MX).
    assert!(h.on_close.try_recv().is_err());
    assert!(stream.is_closed());
    assert!(matches!(
        stream.send_data_no_ack(vec![]).await,
        Err(DgwError::AlreadyClosed)
    ));
    assert!(matches!(
        socket.one_off(vec![], false).await,
        Err(DgwError::NotOpen)
    ));
}

#[tokio::test]
async fn dropped_frame_receiver_is_fatal() {
    let (socket, _server, mut conn) = connected(normal()).await;
    let h = spawn_establish(&socket, serde_json::Value::Null, b"");
    conn.recv().await;
    conn.send(&[establish(0, OK)]).await;
    let _stream = joined(h.task).await.unwrap();
    drop(h.frames);
    conn.send(&[data(0, b"nobody listens", true, 1)]).await;
    let err = closed_within(&socket, WAIT).await;
    assert!(
        matches!(&err, DgwError::Closed(m) if m.contains("frame handler error")),
        "{err}"
    );
}

// ---------------------------------------------------------------------------------------------
// Keepalive and connection-level frames

#[tokio::test]
async fn ping_pong_keepalive() {
    let mut t = normal();
    t.ping_interval = Duration::from_millis(100);
    t.pong = Duration::from_millis(500);
    let (socket, _server, mut conn) = connected(t).await;

    // The server pings: the client answers with a pong frame.
    conn.send(&[Frame::Ping]).await;
    loop {
        let raw = conn.recv_raw().await.unwrap();
        if raw == [0x0a] {
            break;
        }
        assert_eq!(
            raw,
            [0x09],
            "only pings expected while waiting for the pong"
        );
    }

    // The client pings every interval; answering keeps the connection alive past the pong
    // timeout.
    let start = Instant::now();
    let mut pings = 0;
    while start.elapsed() < Duration::from_millis(1500) {
        let raw = conn.recv_raw().await.unwrap();
        assert_eq!(raw, [0x09]);
        pings += 1;
        conn.send(&[Frame::Pong]).await;
    }
    assert!(pings >= 8, "only {pings} pings in 1.5 s");
    assert!(socket.is_connected());
}

#[tokio::test]
async fn server_pings_also_reset_pong_timeout() {
    let mut t = normal();
    t.pong = Duration::from_millis(400);
    let (socket, _server, mut conn) = connected(t).await;
    for _ in 0..10 {
        sleep(Duration::from_millis(100)).await;
        conn.send(&[Frame::Ping]).await;
        assert_eq!(conn.recv().await, [Frame::Pong]);
    }
    assert!(socket.is_connected());
}

#[tokio::test]
async fn pong_timeout_closes_connection() {
    let mut t = normal();
    t.pong = Duration::from_millis(300);
    let (socket, _server, mut conn) = connected(t).await;
    let start = Instant::now();
    let err = closed_within(&socket, WAIT).await;
    assert!(matches!(err, DgwError::PongTimeout), "{err}");
    assert!(start.elapsed() >= Duration::from_millis(250));
    assert!(!socket.is_connected());
    assert!(conn.wait_disconnected().await);
}

#[tokio::test]
async fn unauthorized_close() {
    let (socket, _server, mut conn) = connected(normal()).await;
    let pending = spawn_one_off(&socket, b"q", false);
    conn.recv().await;
    conn.close(CLOSE_STATUS_UNAUTHORIZED, "unauthorized").await;
    let err = closed_within(&socket, WAIT).await;
    assert!(
        matches!(&err, DgwError::CloseStatus { code: 4003, reason } if reason == "unauthorized"),
        "{err}"
    );
    assert!(err.is_unauthorized());
    assert_eq!(err.close_status(), Some(4003));
    assert!(matches!(
        joined(pending).await,
        Err(DgwError::ClosedBeforeAck)
    ));
    assert!(!socket.is_connected());
}

#[tokio::test]
async fn other_close_codes_are_not_unauthorized() {
    let (socket, _server, mut conn) = connected(normal()).await;
    conn.close(CLOSE_STATUS_GRACEFUL_CLOSE, "").await;
    let err = closed_within(&socket, WAIT).await;
    assert_eq!(err.close_status(), Some(4000));
    assert!(!err.is_unauthorized());
}

#[tokio::test]
async fn drain_frame_closes_connection() {
    let (socket, _server, mut conn) = connected(normal()).await;
    conn.send(&[Frame::Drain {
        reason: DrainReason::MAX_CONNECTION_AGE_EXCEEDED,
    }])
    .await;
    let err = closed_within(&socket, WAIT).await;
    assert!(
        matches!(
            err,
            DgwError::Drain(DrainReason::MAX_CONNECTION_AGE_EXCEEDED)
        ),
        "{err}"
    );
    assert_eq!(
        err.to_string(),
        "dgw: received drain frame (MaxConnectionAgeExceeded)"
    );
    assert!(conn.wait_disconnected().await);
}

#[tokio::test]
async fn deauth_is_ignored_on_websocket() {
    let (socket, _server, mut conn) = connected(normal()).await;
    conn.send(&[Frame::Deauth]).await;
    let call = spawn_one_off(&socket, b"after deauth", false);
    conn.recv().await;
    conn.send(&[
        establish(0, OK),
        Frame::Ack {
            stream_id: 0,
            ack_id: 0,
        },
        data(0, b"ok", false, 0),
    ])
    .await;
    assert_eq!(joined(call).await.unwrap(), b"ok");
    assert!(socket.is_connected());
}

#[tokio::test]
async fn frames_for_unknown_streams() {
    let (socket, _server, mut conn) = connected(normal()).await;
    conn.send(&[
        establish(42, OK),
        Frame::Ack {
            stream_id: 42,
            ack_id: 1,
        },
        Frame::EndOfData { stream_id: 42 },
        data(999, b"lost", false, 0),
        data(999, b"lost too", true, 3),
    ])
    .await;
    // Only the data frame that requires an ack gets an answer.
    assert_eq!(
        conn.recv().await,
        [Frame::Ack {
            stream_id: 999,
            ack_id: 3
        }]
    );
    assert!(socket.is_connected());
}

#[tokio::test]
async fn malformed_input_does_not_kill_connection() {
    let (socket, _server, mut conn) = connected(normal()).await;
    conn.send_raw(vec![0x0d, 0x00]).await; // truncated data frame
    conn.send_raw(vec![0x07, 0x01, 0x02, 0x03]).await; // unsupported (small ack)
    conn.send_raw(vec![0x0f, 0x00, 0x00, 0x01, 0x00, 0x00, b'{'])
        .await; // invalid JSON
    conn.send_raw(vec![0x10, 0x00, 0x00, 0xff, 0x00, 0x00, 0x01])
        .await; // EOD length overflow
    conn.send_raw(vec![0x03, 0x05, 0x00, 0x00, 0x05]).await; // drain with bad length
    conn.send_raw(vec![]).await; // empty message
    conn.ws.send(Message::text("hello")).await.unwrap();
    // A ping followed by garbage in the same message: the ping is still handled.
    conn.send_raw(vec![0x09, 0x0c, 0x00]).await;
    assert_eq!(conn.recv().await, [Frame::Pong]);
    conn.send(&[Frame::Ping]).await;
    assert_eq!(conn.recv().await, [Frame::Pong]);
    assert!(socket.is_connected());
}

// ---------------------------------------------------------------------------------------------
// Lifecycle

#[tokio::test]
async fn disconnect_is_graceful_and_final() {
    let (socket, _server, mut conn) = connected(normal()).await;
    let disconnect = {
        let s = socket.clone();
        tokio::spawn(async move { s.disconnect().await })
    };
    assert_eq!(conn.expect_close().await, Some(1000));
    let start = Instant::now();
    joined(disconnect).await;
    assert!(start.elapsed() < Duration::from_secs(2));
    assert!(matches!(socket.closed().await, DgwError::Stopped));
    assert!(!socket.is_connected());
    assert!(matches!(socket.connect().await, Err(DgwError::Stopped)));
}

#[tokio::test]
async fn disconnect_without_close_reply_times_out() {
    let mut t = normal();
    t.disconnect = Duration::from_millis(300);
    let (socket, _server, mut conn) = connected(t).await;
    let start = Instant::now();
    let disconnect = {
        let s = socket.clone();
        tokio::spawn(async move { s.disconnect().await })
    };
    // Read the close frame but never answer it.
    loop {
        match timeout(WAIT, conn.ws.next()).await.unwrap() {
            Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
            _ => {}
        }
    }
    joined(disconnect).await;
    assert!(start.elapsed() >= Duration::from_millis(300));
    assert!(matches!(socket.closed().await, DgwError::Stopped));
    assert!(!socket.is_connected());
}

#[tokio::test]
async fn reconnect_resets_stream_ids() {
    let (socket, mut server, mut conn) = connected(normal()).await;
    let call = spawn_one_off(&socket, b"a", false);
    conn.recv().await;
    conn.send(&[
        establish(0, OK),
        Frame::Ack {
            stream_id: 0,
            ack_id: 0,
        },
        data(0, b"A", false, 0),
    ])
    .await;
    joined(call).await.unwrap();
    assert_eq!(conn.recv().await, [Frame::EndOfData { stream_id: 0 }]);
    let _second = spawn_one_off(&socket, b"b", false);
    assert_eq!(conn.recv().await[0].stream_id(), Some(1));

    conn.close(CLOSE_STATUS_DGW_SERVER_ERROR, "").await;
    assert_eq!(
        closed_within(&socket, WAIT).await.close_status(),
        Some(4002)
    );

    socket.connect().await.unwrap();
    let mut conn = server.accept().await;
    let call = spawn_one_off(&socket, b"c", false);
    assert_eq!(conn.recv().await[0].stream_id(), Some(0));
    conn.send(&[
        establish(0, OK),
        Frame::Ack {
            stream_id: 0,
            ack_id: 0,
        },
        data(0, b"C", false, 0),
    ])
    .await;
    assert_eq!(joined(call).await.unwrap(), b"C");
}

#[tokio::test]
async fn fatal_error_from_caller_ends_connection() {
    let (socket, _server, mut conn) = connected(normal()).await;
    socket.fatal_error(DgwError::OnConnect("sync failed".into()));
    let err = closed_within(&socket, WAIT).await;
    assert_eq!(err.to_string(), "dgw: OnConnect error: sync failed");
    assert!(conn.wait_disconnected().await);
}

// ---------------------------------------------------------------------------------------------
// HTTP CONNECT proxy

/// A one-shot CONNECT proxy. Sends the request head it received on the returned channel.
async fn start_proxy(status_line: &'static str) -> (SocketAddr, oneshot::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, rx) = oneshot::channel();
    tokio::spawn(async move {
        let (mut client, _) = listener.accept().await.unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(client.read_u8().await.unwrap());
        }
        let head = String::from_utf8(head).unwrap();
        let target = head
            .strip_prefix("CONNECT ")
            .and_then(|r| r.split(' ').next())
            .unwrap()
            .to_owned();
        let _ = tx.send(head);
        client
            .write_all(format!("{status_line}\r\nX-Proxy: mock\r\n\r\n").as_bytes())
            .await
            .unwrap();
        if !status_line.contains(" 200 ") {
            return;
        }
        let mut upstream = TcpStream::connect(target).await.unwrap();
        let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
    });
    (addr, rx)
}

#[tokio::test]
async fn connects_through_http_connect_proxy() {
    init_logging();
    let mut server = MockServer::start().await;
    let (proxy_addr, head) = start_proxy("HTTP/1.1 200 Connection established").await;
    let socket = Socket::with_tuning(
        test_opts(&server.url()),
        normal(),
        ProxySetting::Explicit(format!("http://user:p%40ss@{proxy_addr}")),
    );
    socket.connect().await.unwrap();
    let head = head.await.unwrap();
    let target = server.addr.to_string();
    assert!(
        head.starts_with(&format!("CONNECT {target} HTTP/1.1\r\n")),
        "{head}"
    );
    assert!(head.contains(&format!("\r\nHost: {target}\r\n")), "{head}");
    assert!(
        head.contains("\r\nProxy-Authorization: Basic dXNlcjpwQHNz\r\n"),
        "{head}"
    );

    let mut conn = server.accept().await;
    assert_eq!(conn.header("origin"), Some("https://www.facebook.com"));
    let call = spawn_one_off(&socket, b"via proxy", false);
    assert_eq!(
        conn.recv().await,
        [establish(0, "{}"), data(0, b"via proxy", true, 0)]
    );
    conn.send(&[
        establish(0, OK),
        Frame::Ack {
            stream_id: 0,
            ack_id: 0,
        },
        data(0, b"tunnelled", false, 0),
    ])
    .await;
    assert_eq!(joined(call).await.unwrap(), b"tunnelled");
}

#[tokio::test]
async fn proxy_refusal_is_a_dial_error() {
    init_logging();
    let (proxy_addr, head) = start_proxy("HTTP/1.1 403 Forbidden").await;
    let socket = Socket::with_tuning(
        test_opts("wss://gateway.facebook.com/ws/lightspeed"),
        normal(),
        ProxySetting::Explicit(proxy_addr.to_string()),
    );
    let err = socket.connect().await.unwrap_err();
    assert!(
        matches!(&err, DgwError::Dial(m) if m.contains("403 Forbidden")),
        "{err}"
    );
    let head = head.await.unwrap();
    assert!(
        head.starts_with("CONNECT gateway.facebook.com:443 HTTP/1.1\r\n"),
        "{head}"
    );
    assert!(!head.contains("Proxy-Authorization"));
}

#[tokio::test]
async fn unsupported_proxy_scheme() {
    let socket = Socket::with_tuning(
        test_opts("wss://gateway.facebook.com/ws/lightspeed"),
        normal(),
        ProxySetting::Explicit("socks5://127.0.0.1:1".into()),
    );
    let err = socket.connect().await.unwrap_err();
    assert!(
        matches!(&err, DgwError::Dial(m) if m.contains("socks5")),
        "{err}"
    );
}
