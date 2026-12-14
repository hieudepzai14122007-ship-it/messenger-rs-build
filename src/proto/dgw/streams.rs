// DGW streams: one-off request/response streams and persistent streams.
//
// Ported from mautrix-meta's pkg/messagix/dgw (basestream.go, oneoffstream.go,
// persistentstream.go), Copyright (C) 2026 Tulir Asokan.
// Licensed under the GNU Affero General Public License v3.0 or later, like the original.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;
use tracing::{debug, trace, warn};

use super::DgwError;
use super::conn::{Connection, Event};
use super::frames::{DataFrame, EndOfDataReason, Frame, MAX_ACK_ID, StreamId};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// MX `receiveEstablish` (basestream.go): the server answers an establish frame with an
/// establish frame whose parameters are `{"code": 200, ...}` (or a bare number).
pub(super) fn check_establish_response(parameters: &[u8]) -> Result<(), String> {
    let value: serde_json::Value =
        serde_json::from_slice(parameters).map_err(|_| "no response status code".to_owned())?;
    let code = if value.is_object() {
        value.get("code")
    } else {
        Some(&value)
    };
    match code.and_then(serde_json::Value::as_f64) {
        None => Err("no response status code".to_owned()),
        Some(code) if code != 200.0 => Err(format!("code {}", code as i64)),
        Some(_) => Ok(()),
    }
}

/// MX `baseStream`.
pub(super) struct BaseStream {
    pub id: StreamId,
    pub conn: Arc<Connection>,
    pub log_name: String,
    established: Event,
    establish_err: Mutex<Option<String>>,
}

impl BaseStream {
    fn new(conn: Arc<Connection>, id: StreamId, log_name: String) -> Self {
        Self {
            id,
            conn,
            log_name,
            established: Event::new(),
            establish_err: Mutex::new(None),
        }
    }

    fn receive_establish(&self, parameters: &[u8]) {
        match check_establish_response(parameters) {
            Ok(()) => debug!(
                stream_id = self.id,
                stream_name = %self.log_name,
                parameters = %String::from_utf8_lossy(parameters),
                "Stream established"
            ),
            Err(err) => {
                if err == "no response status code" {
                    warn!(
                        stream_id = self.id,
                        raw_params = %String::from_utf8_lossy(parameters),
                        "Encountered establish stream response without code field"
                    );
                }
                *lock(&self.establish_err) = Some(err);
            }
        }
        self.established.set();
    }

    /// Wait for the establish response (MX: `AckTimeout` "for establish frame").
    async fn wait_established(&self) -> Result<(), DgwError> {
        timeout(self.conn.timeouts.ack, self.established.wait())
            .await
            .map_err(|_| DgwError::AckTimeout(" for establish frame"))?;
        match lock(&self.establish_err).clone() {
            Some(err) => Err(DgwError::Establish(err)),
            None => Ok(()),
        }
    }
}

/// MX `oneOffAckID`.
const ONE_OFF_ACK_ID: u16 = 0;

/// MX `OneOffStream`.
pub(super) struct OneOffStream {
    pub base: BaseStream,
    acked: Event,
    received: Event,
    closed: AtomicBool,
    data: Mutex<Option<Vec<u8>>>,
    no_ack: bool,
    no_data: bool,
}

impl OneOffStream {
    pub fn new(conn: Arc<Connection>, id: StreamId, no_ack_or_data: bool) -> Self {
        Self {
            base: BaseStream::new(conn, id, String::new()),
            acked: Event::new(),
            received: Event::new(),
            closed: AtomicBool::new(false),
            data: Mutex::new(None),
            no_ack: no_ack_or_data,
            no_data: no_ack_or_data,
        }
    }

    /// MX `OneOffStream.Do`. MX always passes nil parameters, which become `{}`.
    pub async fn run(&self, payload: Vec<u8>) -> Result<Vec<u8>, DgwError> {
        let id = self.base.id;
        let conn = &self.base.conn;
        conn.write_frames(&[
            Frame::EstablishStream {
                stream_id: id,
                parameters: b"{}".to_vec(),
            },
            Frame::Data(DataFrame {
                stream_id: id,
                payload,
                requires_ack: !self.no_ack,
                ack_id: ONE_OFF_ACK_ID,
                content_type: None,
            }),
        ])
        .await?;
        self.base.wait_established().await?;
        if !self.no_ack {
            timeout(conn.timeouts.ack, self.acked.wait())
                .await
                .map_err(|_| DgwError::AckTimeout(" for init payload"))?;
        }
        if !self.no_data {
            timeout(conn.timeouts.response, self.received.wait())
                .await
                .map_err(|_| DgwError::ResponseTimeout)?;
        }
        match lock(&self.data).take() {
            Some(data) => Ok(data),
            None if self.no_data => Ok(Vec::new()),
            None if self.closed.load(Ordering::SeqCst) => Err(DgwError::ClosedBeforeAck),
            None => Err(DgwError::Protocol("data is unexpectedly nil".into())),
        }
    }

    fn receive_frame(&self, frame: DataFrame) {
        let id = self.base.id;
        let had_data = lock(&self.data).replace(frame.payload).is_some();
        if had_data {
            warn!(
                stream_id = id,
                frame_ack_id = frame.ack_id,
                "Received multiple frames in one-off stream"
            );
        } else {
            trace!(
                stream_id = id,
                frame_ack_id = frame.ack_id,
                "Received data frame for one-off stream"
            );
            self.received.set();
        }
        let conn = self.base.conn.clone();
        let (requires_ack, ack_id) = (frame.requires_ack, frame.ack_id);
        tokio::spawn(async move {
            if requires_ack {
                let _ = conn
                    .write_frames(&[Frame::Ack {
                        stream_id: id,
                        ack_id,
                    }])
                    .await;
            }
            let _ = conn
                .write_frames(&[Frame::EndOfData { stream_id: id }])
                .await;
        });
    }

    fn receive_ack(&self, id: u16) -> bool {
        id == ONE_OFF_ACK_ID && self.acked.set()
    }

    fn close(&self) {
        trace!(stream_id = self.base.id, "Close called for one-off stream");
        self.closed.store(true, Ordering::SeqCst);
        self.received.set();
        self.acked.set();
        self.base.established.set();
    }
}

#[derive(Default)]
struct AckState {
    next_ack_id: u16,
    /// ack id -> (token, waiter). The token identifies the waiter after the IDs wrap around.
    pending: HashMap<u16, (u64, oneshot::Sender<bool>)>,
}

type OnClose = Box<dyn FnOnce(String) + Send>;

/// MX `PersistentStream` internals.
pub(super) struct PersistentInner {
    pub base: BaseStream,
    closed: Event,
    acks: Mutex<AckState>,
    ack_tokens: AtomicU64,
    frames: Mutex<Option<mpsc::UnboundedSender<Vec<u8>>>>,
    on_close: Mutex<Option<OnClose>>,
}

/// A waiter for one ack. Dropping it unregisters the ack ID (MX `cancelAck`).
pub(super) struct PendingAck {
    stream: Arc<PersistentInner>,
    ack_id: u16,
    token: u64,
    rx: oneshot::Receiver<bool>,
}

impl PendingAck {
    async fn wait(&mut self, context: &'static str) -> Result<(), DgwError> {
        match timeout(self.stream.base.conn.timeouts.ack, &mut self.rx).await {
            Ok(Ok(true)) => Ok(()),
            Ok(_) => Err(DgwError::ClosedBeforeAck),
            Err(_) => Err(DgwError::AckTimeout(context)),
        }
    }
}

impl Drop for PendingAck {
    fn drop(&mut self) {
        let mut acks = lock(&self.stream.acks);
        if acks
            .pending
            .get(&self.ack_id)
            .is_some_and(|(token, _)| *token == self.token)
        {
            acks.pending.remove(&self.ack_id);
        }
    }
}

impl PersistentInner {
    pub fn new(
        conn: Arc<Connection>,
        id: StreamId,
        log_name: String,
        frames: mpsc::UnboundedSender<Vec<u8>>,
        on_close: Option<OnClose>,
    ) -> Self {
        Self {
            base: BaseStream::new(conn, id, log_name),
            closed: Event::new(),
            acks: Mutex::new(AckState::default()),
            ack_tokens: AtomicU64::new(0),
            frames: Mutex::new(Some(frames)),
            on_close: Mutex::new(on_close),
        }
    }

    /// MX `addAck`: allocate the next ack ID, or `None` if the stream is closed.
    fn add_ack(self: &Arc<Self>) -> Option<PendingAck> {
        let mut acks = lock(&self.acks);
        if self.closed.is_set() {
            return None;
        }
        let ack_id = acks.next_ack_id;
        acks.next_ack_id = acks.next_ack_id.wrapping_add(1);
        if acks.next_ack_id > MAX_ACK_ID {
            acks.next_ack_id = 0;
        }
        let token = self.ack_tokens.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        acks.pending.insert(ack_id, (token, tx));
        Some(PendingAck {
            stream: self.clone(),
            ack_id,
            token,
            rx,
        })
    }

    fn no_ack_data_frame(&self, payload: Vec<u8>) -> DataFrame {
        DataFrame {
            stream_id: self.base.id,
            payload,
            requires_ack: false,
            ack_id: 0,
            content_type: None,
        }
    }

    /// MX `formDataFrame`.
    fn data_frame(self: &Arc<Self>, payload: Vec<u8>) -> Option<(DataFrame, PendingAck)> {
        let pending = self.add_ack()?;
        let mut frame = self.no_ack_data_frame(payload);
        frame.requires_ack = true;
        frame.ack_id = pending.ack_id;
        Some((frame, pending))
    }

    /// MX `PersistentStream.establish`. `parameters == None` sends a zero-length parameter
    /// block (MX nil `json.RawMessage`); `init_payload == None` sends no data frame.
    pub async fn establish(
        self: &Arc<Self>,
        parameters: Option<Vec<u8>>,
        init_payload: Option<Vec<u8>>,
    ) -> Result<(), DgwError> {
        let mut frames = vec![Frame::EstablishStream {
            stream_id: self.base.id,
            parameters: parameters.unwrap_or_default(),
        }];
        let mut pending = None;
        if let Some(payload) = init_payload {
            let (frame, ack) = self.data_frame(payload).ok_or(DgwError::AlreadyClosed)?;
            frames.push(Frame::Data(frame));
            pending = Some(ack);
        }
        self.base.conn.write_frames(&frames).await?;
        self.base.wait_established().await?;
        if let Some(mut ack) = pending {
            ack.wait(" for init payload").await?;
        }
        Ok(())
    }

    /// MX `PersistentStream.receiveFrame`.
    fn receive_frame(&self, frame: DataFrame) -> Result<(), DgwError> {
        let ack_id = frame.ack_id;
        let delivered = lock(&self.frames)
            .as_ref()
            .map(|tx| tx.send(frame.payload).is_ok());
        match delivered {
            Some(true) => {}
            Some(false) => {
                warn!(stream_id = self.base.id, stream_name = %self.base.log_name, "Failed to handle frame: receiver dropped");
                return Err(DgwError::Closed(format!(
                    "frame handler error: receiver of stream {} dropped",
                    self.base.id
                )));
            }
            None => debug!(
                stream_id = self.base.id,
                "Dropping data frame for closed persistent stream"
            ),
        }
        if frame.requires_ack {
            let conn = self.base.conn.clone();
            let id = self.base.id;
            tokio::spawn(async move {
                if let Err(err) = conn
                    .write_frames(&[Frame::Ack {
                        stream_id: id,
                        ack_id,
                    }])
                    .await
                {
                    warn!(stream_id = id, frame_ack_id = ack_id, error = %err, "Failed to send ack");
                }
            });
        }
        Ok(())
    }

    /// MX `PersistentStream.receiveAck`.
    fn receive_ack(&self, id: u16) -> bool {
        let Some((_, tx)) = lock(&self.acks).pending.remove(&id) else {
            return false;
        };
        let _ = tx.send(true);
        true
    }

    /// MX `PersistentStream.close`. `end_of_data` is set when the server ended the stream.
    fn close(&self, end_of_data: Option<EndOfDataReason>) {
        debug!(stream_id = self.base.id, stream_name = %self.base.log_name, "Close called for persistent stream");
        if !self.closed.set() {
            return;
        }
        let pending = std::mem::take(&mut lock(&self.acks).pending);
        for (_, (_, tx)) in pending {
            let _ = tx.send(false);
        }
        // Dropping the sender ends the consumer's frame channel.
        lock(&self.frames).take();
        if !self.base.established.is_set() {
            *lock(&self.base.establish_err) = Some(DgwError::ClosedBeforeAck.to_string());
            self.base.established.set();
        } else if let Some(reason) = end_of_data
            && let Some(on_close) = lock(&self.on_close).take()
        {
            on_close(reason.to_string());
        }
    }
}

/// A persistent DGW stream (MX `PersistentStream`). Cheap to clone.
#[derive(Clone)]
pub struct PersistentStream {
    pub(super) inner: Arc<PersistentInner>,
}

impl std::fmt::Debug for PersistentStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PersistentStream")
            .field("id", &self.inner.base.id)
            .field("name", &self.inner.base.log_name)
            .field("closed", &self.is_closed())
            .finish()
    }
}

impl PersistentStream {
    pub fn id(&self) -> u16 {
        self.inner.base.id
    }

    /// True once the stream ended (server end-of-data or connection loss).
    pub fn is_closed(&self) -> bool {
        self.inner.closed.is_set()
    }

    /// MX `SendData`: send a data frame and wait for its ack (`ACK_TIMEOUT`).
    pub async fn send_data(&self, payload: Vec<u8>) -> Result<(), DgwError> {
        let (frame, mut pending) = self
            .inner
            .data_frame(payload)
            .ok_or(DgwError::AlreadyClosed)?;
        self.inner
            .base
            .conn
            .write_frames(&[Frame::Data(frame)])
            .await?;
        pending.wait("").await
    }

    /// MX `SendDataNoAck`.
    pub async fn send_data_no_ack(&self, payload: Vec<u8>) -> Result<(), DgwError> {
        let frame = self.inner.no_ack_data_frame(payload);
        if self.is_closed() {
            return Err(DgwError::AlreadyClosed);
        }
        self.inner
            .base
            .conn
            .write_frames(&[Frame::Data(frame)])
            .await
    }

    /// MX `EndData`: tell the server we are done sending (end-of-data frame).
    pub async fn end_data(&self) -> Result<(), DgwError> {
        if self.is_closed() {
            return Err(DgwError::AlreadyClosed);
        }
        self.inner
            .base
            .conn
            .write_frames(&[Frame::EndOfData {
                stream_id: self.id(),
            }])
            .await
    }
}

/// A registered stream (MX `Stream` interface).
#[derive(Clone)]
pub(super) enum StreamRef {
    OneOff(Arc<OneOffStream>),
    Persistent(Arc<PersistentInner>),
}

impl StreamRef {
    fn base(&self) -> &BaseStream {
        match self {
            StreamRef::OneOff(s) => &s.base,
            StreamRef::Persistent(s) => &s.base,
        }
    }

    pub fn id(&self) -> StreamId {
        self.base().id
    }

    pub fn same(&self, other: &StreamRef) -> bool {
        match (self, other) {
            (StreamRef::OneOff(a), StreamRef::OneOff(b)) => Arc::ptr_eq(a, b),
            (StreamRef::Persistent(a), StreamRef::Persistent(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }

    /// Called from the frame handler task, in order with `close`.
    pub fn receive_frame(&self, frame: DataFrame) -> Result<(), DgwError> {
        match self {
            StreamRef::OneOff(s) => {
                s.receive_frame(frame);
                Ok(())
            }
            StreamRef::Persistent(s) => s.receive_frame(frame),
        }
    }

    pub fn receive_establish(&self, parameters: &[u8]) {
        self.base().receive_establish(parameters)
    }

    pub fn receive_ack(&self, id: u16) -> bool {
        match self {
            StreamRef::OneOff(s) => s.receive_ack(id),
            StreamRef::Persistent(s) => s.receive_ack(id),
        }
    }

    pub fn close(&self, end_of_data: Option<EndOfDataReason>) {
        match self {
            StreamRef::OneOff(s) => s.close(),
            StreamRef::Persistent(s) => s.close(end_of_data),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn establish_response_codes() {
        assert_eq!(check_establish_response(br#"{"code":200}"#), Ok(()));
        assert_eq!(check_establish_response(br#"{"code":200.0,"x":1}"#), Ok(()));
        assert_eq!(check_establish_response(b"200"), Ok(()));
        assert_eq!(
            check_establish_response(br#"{"code":403}"#),
            Err("code 403".to_owned())
        );
        assert_eq!(
            check_establish_response(br#"{"code":"200"}"#),
            Err("no response status code".to_owned())
        );
        assert_eq!(
            check_establish_response(b"{}"),
            Err("no response status code".to_owned())
        );
        assert_eq!(
            check_establish_response(b""),
            Err("no response status code".to_owned())
        );
        assert_eq!(
            check_establish_response(b"[200]"),
            Err("no response status code".to_owned())
        );
    }

    fn persistent() -> (Arc<PersistentInner>, mpsc::UnboundedReceiver<Vec<u8>>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let inner = Arc::new(PersistentInner::new(
            Connection::detached(),
            1,
            "test".into(),
            tx,
            None,
        ));
        (inner, rx)
    }

    #[test]
    fn ack_ids_increment_and_wrap() {
        let (s, _rx) = persistent();
        let mut held = Vec::new();
        for expected in 0..5u16 {
            let (frame, pending) = s.data_frame(vec![]).unwrap();
            assert_eq!(frame.ack_id, expected);
            assert!(frame.requires_ack);
            held.push(pending);
        }
        lock(&s.acks).next_ack_id = MAX_ACK_ID;
        let (frame, _p1) = s.data_frame(vec![]).unwrap();
        assert_eq!(frame.ack_id, MAX_ACK_ID);
        let (frame, _p2) = s.data_frame(vec![]).unwrap();
        assert_eq!(frame.ack_id, 0, "wraps to 0 after 0x7fff");
        // The new ack 0 replaced the old waiter; dropping the old waiter must not remove it.
        drop(held.remove(0));
        assert!(lock(&s.acks).pending.contains_key(&0));
    }

    #[test]
    fn dropping_pending_ack_unregisters_it() {
        let (s, _rx) = persistent();
        let (_, pending) = s.data_frame(vec![]).unwrap();
        assert_eq!(lock(&s.acks).pending.len(), 1);
        drop(pending);
        assert!(lock(&s.acks).pending.is_empty());
        assert!(!s.receive_ack(0), "ack for unknown request");
    }

    #[tokio::test]
    async fn receive_ack_resolves_waiter() {
        let (s, _rx) = persistent();
        let (_, mut pending) = s.data_frame(vec![]).unwrap();
        assert!(s.receive_ack(0));
        assert!(!s.receive_ack(0), "second ack is unknown");
        pending.wait("").await.unwrap();
    }

    #[tokio::test]
    async fn close_fails_pending_acks_and_blocks_new_ones() {
        let (s, mut rx) = persistent();
        s.base.established.set();
        let (_, mut pending) = s.data_frame(vec![]).unwrap();
        StreamRef::Persistent(s.clone()).close(None);
        assert!(matches!(
            pending.wait("").await,
            Err(DgwError::ClosedBeforeAck)
        ));
        assert!(s.data_frame(vec![]).is_none());
        assert_eq!(rx.recv().await, None, "frame channel closed");
        let stream = PersistentStream { inner: s };
        assert!(matches!(
            stream.send_data(vec![]).await,
            Err(DgwError::AlreadyClosed)
        ));
        assert!(matches!(
            stream.end_data().await,
            Err(DgwError::AlreadyClosed)
        ));
        assert!(matches!(
            stream.send_data_no_ack(vec![]).await,
            Err(DgwError::AlreadyClosed)
        ));
    }

    #[test]
    fn close_before_established_sets_establish_error() {
        let (s, _rx) = persistent();
        s.close(Some(EndOfDataReason::STREAM_ERROR));
        assert!(s.base.established.is_set());
        assert_eq!(
            lock(&s.base.establish_err).as_deref(),
            Some("dgw: stream closed before ack")
        );
    }

    #[test]
    fn on_close_only_for_server_end_of_data() {
        let called = Arc::new(Mutex::new(Vec::<String>::new()));
        let make = |called: Arc<Mutex<Vec<String>>>| {
            let (tx, _rx) = mpsc::unbounded_channel();
            let s = Arc::new(PersistentInner::new(
                Connection::detached(),
                2,
                String::new(),
                tx,
                Some(Box::new(move |r| called.lock().unwrap().push(r))),
            ));
            s.base.established.set();
            s
        };
        let s = make(called.clone());
        s.close(None);
        assert!(called.lock().unwrap().is_empty());
        let s = make(called.clone());
        s.close(Some(EndOfDataReason::UPSTREAM_TERMINATION));
        s.close(Some(EndOfDataReason::DRAINING)); // second close is a no-op
        assert_eq!(*called.lock().unwrap(), vec!["UpstreamTermination"]);
    }

    #[test]
    fn one_off_ack_only_for_id_zero_once() {
        let s = OneOffStream::new(Connection::detached(), 0, false);
        assert!(!s.receive_ack(1));
        assert!(s.receive_ack(0));
        assert!(!s.receive_ack(0));
    }
}
