//! The encrypted-chat connection: a websocket to `web-chat-e2ee.facebook.com`,
//! the Noise handshake over it, then encrypted frames both ways. Frames come
//! out as plaintext bytes; [`super::binary`] turns them into stanzas.
//!
//! Ported from whatsmeow (`socket/framesocket.go`, `socket/noisesocket.go`,
//! `client.go` Connect; MPL-2.0).

use std::sync::Arc;
use std::time::Duration;

use futures_util::stream::SplitSink;
use futures_util::{SinkExt, StreamExt};
use tokio::sync::{Mutex, mpsc, watch};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, warn};

use super::noise::{
    CONN_HEADER, CipherState, ClientHandshake, FrameDecoder, NoiseError, VerifyFn, encode_frame,
};
use crate::proto::dgw::{DIAL_TIMEOUT, ProxySetting, WsStream, dial};

/// How long the server gets to answer the client hello.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(20);
/// How long one frame may take to leave; longer means the connection is dead.
const WRITE_TIMEOUT: Duration = Duration::from_secs(20);
/// How long saying goodbye may take.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, thiserror::Error)]
pub enum SocketError {
    #[error("could not connect to the encrypted chat server: {0}")]
    Dial(String),
    #[error("encrypted chat handshake failed: {0}")]
    Handshake(#[from] NoiseError),
    #[error("the encrypted chat server did not answer the handshake")]
    HandshakeTimeout,
    #[error("the encrypted chat connection is closed")]
    Closed,
    #[error("encrypted chat connection error: {0}")]
    Websocket(String),
}

/// Who we are on this connection.
pub struct ConnectOptions<'a> {
    pub url: &'a str,
    /// `Origin` header: Messenger's web origin, not WhatsApp's.
    pub origin: &'a str,
    pub user_agent: &'a str,
    /// The device's long-term noise key (private half).
    pub noise_key: [u8; 32],
    /// A serialized `ClientPayload`: who logs in, with which token.
    pub client_payload: Vec<u8>,
}

/// What the read side reports.
#[derive(Debug)]
pub enum SocketEvent {
    /// A decrypted frame.
    Frame(Vec<u8>),
    /// The connection ended; nothing more will come.
    Closed(String),
}

type Sink = SplitSink<WsStream, Message>;

/// The write half. Cheap to clone; frames are encrypted and sent in the order
/// `send` is called, since the nonce counter and the sink share one lock.
#[derive(Clone)]
pub struct NoiseSocket {
    writer: Arc<Mutex<Option<(Sink, CipherState)>>>,
    /// True once the connection is given up: the read side stops then, without
    /// waiting for a server that may be unreachable.
    closing: Arc<watch::Sender<bool>>,
}

impl NoiseSocket {
    /// Dial, run the handshake and start reading. Frames arrive on the
    /// returned channel; it ends with one [`SocketEvent::Closed`].
    pub async fn connect(
        opts: ConnectOptions<'_>,
        verify: VerifyFn<'_>,
    ) -> Result<(Self, mpsc::Receiver<SocketEvent>), SocketError> {
        Self::connect_with_proxy(opts, verify, &ProxySetting::FromEnv).await
    }

    pub(crate) async fn connect_with_proxy(
        opts: ConnectOptions<'_>,
        verify: VerifyFn<'_>,
        proxy: &ProxySetting,
    ) -> Result<(Self, mpsc::Receiver<SocketEvent>), SocketError> {
        let headers = [
            ("origin", opts.origin.to_owned()),
            ("user-agent", opts.user_agent.to_owned()),
            ("cache-control", "no-cache".to_owned()),
            ("pragma", "no-cache".to_owned()),
        ];
        debug!(url = opts.url, "Dialing encrypted chat socket");
        let ws = timeout(DIAL_TIMEOUT, dial(opts.url, &headers, proxy))
            .await
            .map_err(|_| SocketError::Dial("handshake timed out".into()))?
            .map_err(|e| SocketError::Dial(e.to_string()))?;
        let (mut sink, mut stream) = ws.split();
        let mut decoder = FrameDecoder::default();

        let mut ephemeral = [0u8; 32];
        rand::fill(&mut ephemeral);
        let (handshake, hello) = ClientHandshake::new(ephemeral);
        let hello = encode_frame(Some(&CONN_HEADER), &hello)?;
        timeout(HANDSHAKE_TIMEOUT, send_raw(&mut sink, hello))
            .await
            .map_err(|_| SocketError::HandshakeTimeout)??;

        let server_hello = timeout(HANDSHAKE_TIMEOUT, async {
            loop {
                match stream.next().await {
                    Some(Ok(Message::Binary(data))) => {
                        if let Some(frame) = decoder.push(&data).into_iter().next() {
                            return Ok(frame);
                        }
                    }
                    Some(Ok(Message::Close(frame))) => {
                        return Err(SocketError::Websocket(format!("closed: {frame:?}")));
                    }
                    Some(Ok(_)) => {}
                    Some(Err(e)) => return Err(SocketError::Websocket(e.to_string())),
                    None => return Err(SocketError::Closed),
                }
            }
        })
        .await
        .map_err(|_| SocketError::HandshakeTimeout)??;

        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or_default();
        let result = handshake.finish(
            &server_hello,
            &opts.noise_key,
            &opts.client_payload,
            verify,
            now,
        )?;
        let finish = encode_frame(None, &result.finish_message)?;
        timeout(HANDSHAKE_TIMEOUT, send_raw(&mut sink, finish))
            .await
            .map_err(|_| SocketError::HandshakeTimeout)??;

        let (tx, rx) = mpsc::channel(64);
        let mut read = result.transport.read;
        let (closing, mut closed) = watch::channel(false);
        tokio::spawn(async move {
            let reason = loop {
                let next = tokio::select! {
                    biased;
                    _ = closed.wait_for(|c| *c) => break "closed".to_owned(),
                    next = stream.next() => next,
                };
                let data = match next {
                    Some(Ok(Message::Binary(data))) => data,
                    Some(Ok(Message::Close(frame))) => {
                        break format!("closed by server: {frame:?}");
                    }
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => break e.to_string(),
                    None => break "connection ended".to_owned(),
                };
                for frame in decoder.push(&data) {
                    match read.open(&frame) {
                        Ok(plain) => {
                            if tx.send(SocketEvent::Frame(plain)).await.is_err() {
                                return;
                            }
                        }
                        Err(e) => warn!(error = %e, "Dropping an encrypted chat frame"),
                    }
                }
            };
            debug!(%reason, "Encrypted chat socket closed");
            let _ = tx.send(SocketEvent::Closed(reason)).await;
        });

        let socket = Self {
            writer: Arc::new(Mutex::new(Some((sink, result.transport.write)))),
            closing: Arc::new(closing),
        };
        Ok((socket, rx))
    }

    pub async fn send(&self, plaintext: &[u8]) -> Result<(), SocketError> {
        let mut guard = self.writer.lock().await;
        let (sink, cipher) = guard.as_mut().ok_or(SocketError::Closed)?;
        let frame = encode_frame(None, &cipher.seal(plaintext))?;
        let mut closed = self.closing.subscribe();
        let result = tokio::select! {
            r = timeout(WRITE_TIMEOUT, send_raw(sink, frame)) => {
                r.unwrap_or_else(|_| Err(SocketError::Websocket("sending timed out".into())))
            }
            _ = closed.wait_for(|c| *c) => Err(SocketError::Closed),
        };
        if result.is_err() {
            // A frame may be half sent: nothing can follow it on this connection.
            *guard = None;
            self.closing.send_replace(true);
        }
        result
    }

    /// Close the connection; the read side then reports [`SocketEvent::Closed`],
    /// even when the server cannot be reached any more.
    pub async fn close(&self) {
        // First, so that a write stuck on a dead connection lets go of the lock.
        self.closing.send_replace(true);
        if let Some((mut sink, _)) = self.writer.lock().await.take() {
            let _ = timeout(CLOSE_TIMEOUT, sink.close()).await;
        }
    }
}

async fn send_raw(sink: &mut Sink, frame: Vec<u8>) -> Result<(), SocketError> {
    sink.send(Message::Binary(frame.into()))
        .await
        .map_err(|e| SocketError::Websocket(e.to_string()))
}

/// A connection to a local server, for tests here and in [`super::client`].
#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use crate::e2ee::noise::Transport;
    use crate::e2ee::noise::testing::{Server, fake_verify};
    use tokio::net::{TcpListener, TcpStream};
    use tokio_tungstenite::WebSocketStream;

    /// The server's side.
    pub struct Peer {
        ws: WebSocketStream<TcpStream>,
        decoder: FrameDecoder,
        frames: std::collections::VecDeque<Vec<u8>>,
        transport: Option<Transport>,
    }

    impl Peer {
        async fn raw(&mut self) -> Vec<u8> {
            loop {
                if let Some(frame) = self.frames.pop_front() {
                    return frame;
                }
                match self.ws.next().await {
                    Some(Ok(Message::Binary(data))) => self.frames.extend(self.decoder.push(&data)),
                    other => panic!("the client left: {other:?}"),
                }
            }
        }

        pub async fn recv(&mut self) -> Vec<u8> {
            let frame = self.raw().await;
            let transport = self.transport.as_mut().unwrap();
            transport.read.open(&frame).unwrap()
        }

        pub async fn send(&mut self, plaintext: &[u8]) {
            let sealed = self.transport.as_mut().unwrap().write.seal(plaintext);
            let frame = encode_frame(None, &sealed).unwrap();
            self.ws.send(Message::Binary(frame.into())).await.unwrap();
        }
    }

    pub async fn pair() -> (NoiseSocket, mpsc::Receiver<SocketEvent>, Peer) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/ws/chat", listener.local_addr().unwrap());
        let server = async {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            let Some(Ok(Message::Binary(data))) = ws.next().await else {
                panic!("no client hello");
            };
            let mut decoder = FrameDecoder::default();
            let hello = decoder.push(&data[CONN_HEADER.len()..]).remove(0);
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs();
            let (server, server_hello) = Server::hello(&hello, now);
            let frame = encode_frame(None, &server_hello).unwrap();
            ws.send(Message::Binary(frame.into())).await.unwrap();
            let mut peer = Peer {
                ws,
                decoder,
                frames: Default::default(),
                transport: None,
            };
            let finish = peer.raw().await;
            peer.transport = Some(server.finish(&finish).2);
            peer
        };
        let opts = ConnectOptions {
            url: &url,
            origin: "https://www.facebook.com",
            user_agent: "test",
            noise_key: [0x51; 32],
            client_payload: b"payload".to_vec(),
        };
        let client = NoiseSocket::connect_with_proxy(opts, &fake_verify, &ProxySetting::FromEnv);
        let (client, peer) = tokio::join!(client, server);
        let (socket, rx) = client.unwrap();
        (socket, rx, peer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::e2ee::noise::testing::{Server, fake_verify};
    use crate::e2ee::noise::x25519_public;
    use tokio::net::TcpListener;

    /// A websocket server speaking the responder side: echoes each frame back
    /// with "echo:" in front, and closes after "bye".
    async fn serve(listener: TcpListener) -> ([u8; 32], Vec<u8>) {
        let (tcp, _) = listener.accept().await.unwrap();
        let ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        let (mut sink, mut stream) = ws.split();
        let mut decoder = FrameDecoder::default();
        let mut header_seen = false;
        let mut next_frame = async || loop {
            let Some(Ok(Message::Binary(mut data))) = stream.next().await else {
                return None;
            };
            if !header_seen {
                assert_eq!(&data[..4], &CONN_HEADER);
                data = data.slice(4..);
                header_seen = true;
            }
            if let Some(frame) = decoder.push(&data).into_iter().next() {
                return Some(frame);
            }
        };
        let hello = next_frame().await.unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let (server, server_hello) = Server::hello(&hello, now);
        sink.send(Message::Binary(
            encode_frame(None, &server_hello).unwrap().into(),
        ))
        .await
        .unwrap();
        let finish = next_frame().await.unwrap();
        let (client_static, payload, mut transport) = server.finish(&finish);
        while let Some(frame) = next_frame().await {
            let plain = transport.read.open(&frame).unwrap();
            if plain == b"bye" {
                break;
            }
            let reply = transport
                .write
                .seal(&[b"echo:".as_slice(), &plain].concat());
            // Two frames in one websocket message, to exercise the decoder.
            let mut both = encode_frame(None, &reply).unwrap();
            both.extend(encode_frame(None, &transport.write.seal(b"extra")).unwrap());
            sink.send(Message::Binary(both.into())).await.unwrap();
        }
        let _ = sink.close().await;
        (client_static, payload)
    }

    #[tokio::test]
    async fn connects_handshakes_and_exchanges_frames() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/ws/chat", listener.local_addr().unwrap());
        let server = tokio::spawn(serve(listener));

        let noise_key = [0x51; 32];
        let opts = ConnectOptions {
            url: &url,
            origin: "https://www.facebook.com",
            user_agent: "test",
            noise_key,
            client_payload: b"payload".to_vec(),
        };
        // ws:// URLs never go through HTTPS_PROXY.
        let (socket, mut rx) =
            NoiseSocket::connect_with_proxy(opts, &fake_verify, &ProxySetting::FromEnv)
                .await
                .unwrap();
        socket.send(b"one").await.unwrap();
        socket.send(b"two").await.unwrap();
        let mut got = Vec::new();
        for _ in 0..4 {
            match rx.recv().await.unwrap() {
                SocketEvent::Frame(f) => got.push(String::from_utf8(f).unwrap()),
                SocketEvent::Closed(r) => panic!("closed early: {r}"),
            }
        }
        assert_eq!(got, ["echo:one", "extra", "echo:two", "extra"]);
        socket.send(b"bye").await.unwrap();
        assert!(matches!(rx.recv().await, Some(SocketEvent::Closed(_))));

        let (client_static, payload) = server.await.unwrap();
        assert_eq!(client_static, x25519_public(&noise_key));
        assert_eq!(payload, b"payload");
    }

    /// A server that went away without a word (sleep, a changed network) never
    /// answers our goodbye.
    #[tokio::test]
    async fn closing_does_not_wait_for_a_silent_server() {
        // The peer keeps the connection open and never reads again.
        let (socket, mut rx, _peer) = testing::pair().await;
        socket.close().await;
        let end = timeout(Duration::from_secs(5), rx.recv()).await;
        assert!(matches!(end, Ok(Some(SocketEvent::Closed(_)))));
        assert!(matches!(
            socket.send(b"late").await,
            Err(SocketError::Closed)
        ));
    }
}
