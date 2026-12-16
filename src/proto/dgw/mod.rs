// DGW realtime socket ("distributed gateway", wss://gateway.facebook.com/ws/lightspeed).
//
// Ported from mautrix-meta's pkg/messagix/dgw (Go), Copyright (C) 2026 Tulir Asokan.
// Licensed under the GNU Affero General Public License v3.0 or later, like the original.
// Wire protocol notes: docs/DGW.md.

//! DGW socket used by Messenger web for Lightspeed requests and sync streams.
//!
//! One WebSocket carries many multiplexed streams. [`Socket::one_off`] is a request/response
//! stream (MX `DoOneOffStream`); [`Socket::establish_stream`] opens a long-lived stream whose
//! incoming data frames are delivered on a channel (MX `EstablishStream`).

// Protocol API surface: the app does not use every item.
#![allow(dead_code)]

mod conn;
mod frames;
mod socket;
mod streams;
#[cfg(test)]
mod tests;

pub use conn::{
    ACK_TIMEOUT, DIAL_TIMEOUT, DISCONNECT_TIMEOUT, PING_INTERVAL, PONG_TIMEOUT, RESPONSE_TIMEOUT,
    WRITE_TIMEOUT,
};
pub use frames::{
    CLOSE_STATUS_BAD_REQUEST, CLOSE_STATUS_DGW_SERVER_ERROR, CLOSE_STATUS_GRACEFUL_CLOSE,
    CLOSE_STATUS_KEEPALIVE_TIMEOUT, CLOSE_STATUS_REJECTED, CLOSE_STATUS_UNAUTHORIZED, DataFrame,
    DrainReason, EndOfDataReason, Frame, FrameError, FrameType, MAX_ACK_ID, MAX_STREAM_ID,
    StreamId, decode_message, encode_frames,
};
// The encrypted-chat socket dials the same way (headers, HTTPS proxy).
pub(crate) use conn::{ProxySetting, WsStream, dial};
pub use socket::{Socket, SocketOptions, StreamInit};
pub use streams::PersistentStream;

/// DGW errors. Messages follow the MX error strings.
#[derive(Debug, Clone, thiserror::Error)]
pub enum DgwError {
    /// MX `ErrSocketNotOpen`.
    #[error("dgw: socket is not open")]
    NotOpen,
    /// MX `ErrSocketAlreadyOpen`.
    #[error("dgw: socket is already open")]
    AlreadyOpen,
    /// `disconnect()` was called: the socket will not connect again.
    #[error("dgw: socket was disconnected")]
    Stopped,
    /// MX `ErrDial` (includes the HTTP status code when the upgrade was refused).
    #[error("dgw: failed to dial socket: {0}")]
    Dial(String),
    /// MX `ErrUnauthorized` (only produced by MX's HTTP stream transport; kept for API parity).
    #[error("dgw: unauthorized")]
    Unauthorized,
    /// The server closed the WebSocket with this status (4003 = unauthorized, see
    /// `CLOSE_STATUS_*`).
    #[error("dgw: websocket closed with status {code}{}", if reason.is_empty() { String::new() } else { format!(": {reason}") })]
    CloseStatus { code: u16, reason: String },
    /// MX `ErrDeauthFrame` (only fatal on the HTTP stream transport, like MX).
    #[error("dgw: received deauth frame")]
    Deauth,
    /// MX `ErrDrainFrame`: the server asks us to reconnect.
    #[error("dgw: received drain frame ({0})")]
    Drain(DrainReason),
    /// MX `ErrPongTimeout`.
    #[error("dgw: pong timeout")]
    PongTimeout,
    /// MX `ErrAckTimeout`, with MX's context suffix (" for establish frame", ...).
    #[error("dgw: ack timed out{0}")]
    AckTimeout(&'static str),
    /// MX `ErrReceiveTimeout`: no response frame within `RESPONSE_TIMEOUT`.
    #[error("dgw: oneoffstream: data receive timed out")]
    ResponseTimeout,
    /// MX `ErrClosedBeforeTimeout`.
    #[error("dgw: stream closed before ack")]
    ClosedBeforeAck,
    /// MX `ErrAlreadyClosed`.
    #[error("dgw: stream already closed")]
    AlreadyClosed,
    /// The establish response was not `{"code": 200}` (e.g. "code 403").
    #[error("dgw: establish error: {0}")]
    Establish(String),
    #[error("dgw: exhausted stream IDs")]
    ExhaustedStreamIds,
    #[error("dgw: stream ID collision on {0}")]
    StreamIdCollision(u16),
    #[error("dgw: write failed: {0}")]
    Write(String),
    /// MX "dgw: reading message: ...".
    #[error("dgw: reading message: {0}")]
    Read(String),
    /// For callers: an on-connect step failed (MX "dgw: OnConnect error").
    #[error("dgw: OnConnect error: {0}")]
    OnConnect(String),
    #[error("dgw: {0}")]
    Closed(String),
    #[error("dgw: protocol error: {0}")]
    Protocol(String),
}
