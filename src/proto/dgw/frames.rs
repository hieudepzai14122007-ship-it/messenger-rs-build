// DGW frame encoding and decoding.
//
// Ported from mautrix-meta's pkg/messagix/dgw (frames.go), Copyright (C) 2026 Tulir Asokan.
// Licensed under the GNU Affero General Public License v3.0 or later, like the original.

//! Binary DGW frames (MX `dgw/frames.go`).
//!
//! All multi-byte integers are little endian. Lengths are 24-bit little endian and count the
//! bytes that follow the length field.

use std::fmt;

/// Stream IDs are 16-bit. MX `MaxStreamID` (`1<<16 - 1`).
pub const MAX_STREAM_ID: u64 = (1 << 16) - 1;
/// Ack IDs are 15-bit (the top bit of the field is the "requires ack" flag). MX `MaxAckID`.
pub const MAX_ACK_ID: u16 = 0x7fff;
/// Largest value that fits in the 24-bit length field.
pub const MAX_FRAME_LENGTH: usize = (1 << 24) - 1;

/// WebSocket close codes used by the gateway (MX `CloseStatus*`).
pub const CLOSE_STATUS_GRACEFUL_CLOSE: u16 = 4000;
pub const CLOSE_STATUS_KEEPALIVE_TIMEOUT: u16 = 4001;
pub const CLOSE_STATUS_DGW_SERVER_ERROR: u16 = 4002;
pub const CLOSE_STATUS_UNAUTHORIZED: u16 = 4003;
pub const CLOSE_STATUS_REJECTED: u16 = 4004;
pub const CLOSE_STATUS_BAD_REQUEST: u16 = 4005;

pub type StreamId = u16;

/// First byte of every frame (MX `FrameType`).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct FrameType(pub u8);

impl FrameType {
    pub const EMPTY: Self = Self(2);
    pub const DRAIN: Self = Self(3);
    pub const DEAUTH: Self = Self(4);
    pub const DEPRECATED_ESTAB_STREAM: Self = Self(5);
    pub const DEPRECATED_DATA: Self = Self(6);
    pub const SMALL_ACK: Self = Self(7);
    pub const DEPRECATED_END_OF_DATA: Self = Self(8);
    pub const PING: Self = Self(9);
    pub const PONG: Self = Self(10);
    pub const ACK: Self = Self(12);
    pub const DATA: Self = Self(13);
    pub const END_OF_DATA: Self = Self(14);
    pub const ESTAB_STREAM: Self = Self(15);
    pub const END_OF_DATA_WITH_REASON: Self = Self(16);
    pub const EXTENDED_DATA: Self = Self(17);
}

impl fmt::Display for FrameType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match *self {
            Self::EMPTY => "FrameTypeEmpty",
            Self::DRAIN => "FrameTypeDrain",
            Self::DEAUTH => "FrameTypeDeauth",
            Self::DEPRECATED_ESTAB_STREAM => "FrameTypeDeprecatedEstabStream",
            Self::DEPRECATED_DATA => "FrameTypeDeprecatedData",
            Self::SMALL_ACK => "FrameTypeSmallAck",
            Self::DEPRECATED_END_OF_DATA => "FrameTypeDeprecatedEndOfData",
            Self::PING => "FrameTypePing",
            Self::PONG => "FrameTypePong",
            Self::ACK => "FrameTypeAck",
            Self::DATA => "FrameTypeData",
            Self::END_OF_DATA => "FrameTypeEndOfData",
            Self::ESTAB_STREAM => "FrameTypeEstabStream",
            Self::END_OF_DATA_WITH_REASON => "FrameTypeEndOfDataWithReason",
            Self::EXTENDED_DATA => "FrameTypeExtendedData",
            Self(other) => return write!(f, "FrameType({other})"),
        };
        f.write_str(name)
    }
}

/// Reason byte of a drain frame (MX `DrainReason`).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct DrainReason(pub u8);

impl DrainReason {
    pub const ELB: Self = Self(0);
    pub const SLB: Self = Self(1);
    pub const APP_SERVER_PUSH: Self = Self(2);
    pub const GRACE_PERIOD_EXPIRED: Self = Self(3);
    pub const UNKNOWN: Self = Self(4);
    pub const MAX_CONNECTION_AGE_EXCEEDED: Self = Self(5);
}

impl fmt::Display for DrainReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match *self {
            Self::ELB => "ELB",
            Self::SLB => "SLB",
            Self::APP_SERVER_PUSH => "AppServerPush",
            Self::GRACE_PERIOD_EXPIRED => "GracePeriodExpired",
            Self::UNKNOWN => "Unknown",
            Self::MAX_CONNECTION_AGE_EXCEEDED => "MaxConnectionAgeExceeded",
            Self(other) => return write!(f, "DrainReason({other})"),
        };
        f.write_str(name)
    }
}

/// Reason byte of an end-of-data-with-reason frame (MX `EndOfDataReason`).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct EndOfDataReason(pub u8);

impl EndOfDataReason {
    pub const UNKNOWN: Self = Self(0);
    pub const UPSTREAM_TERMINATION: Self = Self(1);
    pub const CLIENT_HAS_FINISHED_SENDING: Self = Self(2);
    pub const STREAM_ERROR: Self = Self(3);
    pub const AUTH_ERROR: Self = Self(4);
    pub const PARSING_ERROR: Self = Self(5);
    pub const CLIENT_PUBACK_ERROR: Self = Self(6);
    pub const UPSTREAM_EXCEPTION: Self = Self(7);
    pub const DRAINING: Self = Self(8);
    pub const ENDPOINT_REGISTRATION_FAILED: Self = Self(9);
}

impl fmt::Display for EndOfDataReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match *self {
            Self::UNKNOWN => "Unknown",
            Self::UPSTREAM_TERMINATION => "UpstreamTermination",
            Self::CLIENT_HAS_FINISHED_SENDING => "ClientHasFinishedSending",
            Self::STREAM_ERROR => "StreamError",
            Self::AUTH_ERROR => "AuthError",
            Self::PARSING_ERROR => "ParsingError",
            Self::CLIENT_PUBACK_ERROR => "ClientPubackError",
            Self::UPSTREAM_EXCEPTION => "UpstreamException",
            Self::DRAINING => "Draining",
            Self::ENDPOINT_REGISTRATION_FAILED => "EndpointRegistrationFailed",
            Self(other) => return write!(f, "EndOfDataReason({other})"),
        };
        f.write_str(name)
    }
}

/// A data frame (type 13, or 17 "extended" when `content_type` is set). MX `DataFrame`.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct DataFrame {
    pub stream_id: StreamId,
    pub payload: Vec<u8>,
    pub requires_ack: bool,
    /// 15-bit ack ID; the top bit is dropped on encode.
    pub ack_id: u16,
    pub content_type: Option<u8>,
}

impl fmt::Debug for DataFrame {
    // Payloads can contain message text: only show their length.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DataFrame")
            .field("stream_id", &self.stream_id)
            .field("ack_id", &self.ack_id)
            .field("requires_ack", &self.requires_ack)
            .field("content_type", &self.content_type)
            .field("payload_len", &self.payload.len())
            .finish()
    }
}

/// One DGW frame. MX has one Go type per variant (`frames.go`).
#[derive(Clone, PartialEq, Eq)]
pub enum Frame {
    /// `[3][len u24 = 1][reason]`
    Drain { reason: DrainReason },
    /// `[4]`
    Deauth,
    /// `[9]`
    Ping,
    /// `[10]`
    Pong,
    /// `[13|17][stream u16][len u24][ack u16 (bit 15 = requires ack)][content type u8 if 17][payload]`
    Data(DataFrame),
    /// `[12][stream u16][len u24 = 2][ack u16]`
    Ack { stream_id: StreamId, ack_id: u16 },
    /// `[14][stream u16]`
    EndOfData { stream_id: StreamId },
    /// `[16][stream u16][len u24 = 1][reason]`
    EndOfDataWithReason {
        stream_id: StreamId,
        reason: EndOfDataReason,
    },
    /// `[15][stream u16][len u24][JSON parameters]`
    EstablishStream {
        stream_id: StreamId,
        parameters: Vec<u8>,
    },
    /// Any other frame type. Like MX, it swallows the rest of the WebSocket message.
    Unsupported { raw: Vec<u8> },
}

impl fmt::Debug for Frame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Frame::Drain { reason } => write!(f, "DrainFrame{{Reason: {reason}}}"),
            Frame::Deauth => f.write_str("DeauthFrame{}"),
            Frame::Ping => f.write_str("PingFrame{}"),
            Frame::Pong => f.write_str("PongFrame{}"),
            Frame::Data(d) => d.fmt(f),
            Frame::Ack { stream_id, ack_id } => {
                write!(f, "AckFrame{{StreamID: {stream_id}, AckID: {ack_id}}}")
            }
            Frame::EndOfData { stream_id } => write!(f, "EndOfDataFrame{{StreamID: {stream_id}}}"),
            Frame::EndOfDataWithReason { stream_id, reason } => write!(
                f,
                "EndOfDataWithReasonFrame{{StreamID: {stream_id}, Reason: {reason}}}"
            ),
            Frame::EstablishStream {
                stream_id,
                parameters,
            } => write!(
                f,
                "OpenFrame{{StreamID: {stream_id}, Parameters: {}}}",
                String::from_utf8_lossy(parameters)
            ),
            Frame::Unsupported { raw } => write!(
                f,
                "UnsupportedFrame{{Type: {}, Len: {}}}",
                raw.first().map_or(FrameType(0), |b| FrameType(*b)),
                raw.len()
            ),
        }
    }
}

/// Decode errors. Messages follow MX.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FrameError {
    #[error("empty input")]
    Empty,
    #[error("input too short for {0}")]
    TooShort(&'static str),
    #[error("unnatural {0}")]
    Unnatural(&'static str),
    #[error("invalid JSON in OpenFrame parameters")]
    InvalidJson,
}

fn put_u16_le(b: &mut Vec<u8>, v: u16) {
    b.extend_from_slice(&v.to_le_bytes());
}

/// MX `appendUint24LE`: values above 24 bits are truncated, like the Go code.
fn put_u24_le(b: &mut Vec<u8>, v: u32) {
    b.extend_from_slice(&[v as u8, (v >> 8) as u8, (v >> 16) as u8]);
}

/// MX `uint24LE`. Caller guarantees `b.len() >= 3`.
fn u24_le(b: &[u8]) -> usize {
    b[0] as usize | (b[1] as usize) << 8 | (b[2] as usize) << 16
}

fn u16_le(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}

impl Frame {
    pub fn frame_type(&self) -> FrameType {
        match self {
            Frame::Drain { .. } => FrameType::DRAIN,
            Frame::Deauth => FrameType::DEAUTH,
            Frame::Ping => FrameType::PING,
            Frame::Pong => FrameType::PONG,
            Frame::Data(d) if d.content_type.is_some() => FrameType::EXTENDED_DATA,
            Frame::Data(_) => FrameType::DATA,
            Frame::Ack { .. } => FrameType::ACK,
            Frame::EndOfData { .. } => FrameType::END_OF_DATA,
            Frame::EndOfDataWithReason { .. } => FrameType::END_OF_DATA_WITH_REASON,
            Frame::EstablishStream { .. } => FrameType::ESTAB_STREAM,
            Frame::Unsupported { raw } => FrameType(raw.first().copied().unwrap_or(0)),
        }
    }

    /// Stream the frame belongs to, if any (MX `StreamFrame`).
    pub fn stream_id(&self) -> Option<StreamId> {
        match self {
            Frame::Data(d) => Some(d.stream_id),
            Frame::Ack { stream_id, .. }
            | Frame::EndOfData { stream_id }
            | Frame::EndOfDataWithReason { stream_id, .. }
            | Frame::EstablishStream { stream_id, .. } => Some(*stream_id),
            _ => None,
        }
    }

    /// Encoded size in bytes (MX `Length()`).
    pub fn encoded_len(&self) -> usize {
        match self {
            Frame::Drain { .. } => 5,
            Frame::Deauth | Frame::Ping | Frame::Pong => 1,
            Frame::Data(d) if d.content_type.is_some() => 9 + d.payload.len(),
            Frame::Data(d) => 8 + d.payload.len(),
            Frame::Ack { .. } => 8,
            Frame::EndOfData { .. } => 3,
            Frame::EndOfDataWithReason { .. } => 7,
            Frame::EstablishStream { parameters, .. } => 6 + parameters.len(),
            Frame::Unsupported { raw } => raw.len(),
        }
    }

    /// Value of the 24-bit length field, for frames that have one.
    pub(super) fn length_field(&self) -> Option<usize> {
        match self {
            Frame::Drain { .. } | Frame::EndOfDataWithReason { .. } => Some(1),
            Frame::Ack { .. } => Some(2),
            Frame::Data(_) | Frame::EstablishStream { .. } => Some(self.encoded_len() - 6),
            _ => None,
        }
    }

    /// Append the encoded frame to `b` (MX `MarshalAppend`).
    pub fn encode_into(&self, b: &mut Vec<u8>) {
        match self {
            Frame::Drain { reason } => {
                b.push(FrameType::DRAIN.0);
                put_u24_le(b, 1);
                b.push(reason.0);
            }
            Frame::Deauth => b.push(FrameType::DEAUTH.0),
            Frame::Ping => b.push(FrameType::PING.0),
            Frame::Pong => b.push(FrameType::PONG.0),
            Frame::Data(d) => {
                b.push(self.frame_type().0);
                put_u16_le(b, d.stream_id);
                put_u24_le(b, (self.encoded_len() - 6) as u32);
                put_u16_le(b, d.ack_id);
                let last = b.len() - 1;
                b[last] &= 0b0111_1111;
                if d.requires_ack {
                    b[last] |= 0b1000_0000;
                }
                if let Some(ct) = d.content_type {
                    b.push(ct);
                }
                b.extend_from_slice(&d.payload);
            }
            Frame::Ack { stream_id, ack_id } => {
                b.push(FrameType::ACK.0);
                put_u16_le(b, *stream_id);
                put_u24_le(b, 2);
                put_u16_le(b, *ack_id);
            }
            Frame::EndOfData { stream_id } => {
                b.push(FrameType::END_OF_DATA.0);
                put_u16_le(b, *stream_id);
            }
            Frame::EndOfDataWithReason { stream_id, reason } => {
                b.push(FrameType::END_OF_DATA_WITH_REASON.0);
                put_u16_le(b, *stream_id);
                put_u24_le(b, 1);
                b.push(reason.0);
            }
            Frame::EstablishStream {
                stream_id,
                parameters,
            } => {
                b.push(FrameType::ESTAB_STREAM.0);
                put_u16_le(b, *stream_id);
                put_u24_le(b, parameters.len() as u32);
                b.extend_from_slice(parameters);
            }
            Frame::Unsupported { raw } => b.extend_from_slice(raw),
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(self.encoded_len());
        self.encode_into(&mut b);
        b
    }

    /// Decode one frame from the start of `b`, returning it and the remaining bytes
    /// (MX `CheckFrameType` + `Unmarshal`). Never panics.
    pub fn decode(b: &[u8]) -> Result<(Frame, &[u8]), FrameError> {
        let Some(&first) = b.first() else {
            return Err(FrameError::Empty);
        };
        match FrameType(first) {
            FrameType::DRAIN => {
                if b.len() < 5 {
                    return Err(FrameError::TooShort("DrainFrame"));
                }
                if u24_le(&b[1..4]) != 1 {
                    return Err(FrameError::Unnatural("DrainFrame"));
                }
                Ok((
                    Frame::Drain {
                        reason: DrainReason(b[4]),
                    },
                    &b[5..],
                ))
            }
            FrameType::DEAUTH => Ok((Frame::Deauth, &b[1..])),
            FrameType::PING => Ok((Frame::Ping, &b[1..])),
            FrameType::PONG => Ok((Frame::Pong, &b[1..])),
            FrameType::ACK => {
                if b.len() < 8 {
                    return Err(FrameError::TooShort("AckFrame"));
                }
                if u24_le(&b[3..6]) != 2 {
                    return Err(FrameError::Unnatural("AckFrame"));
                }
                Ok((
                    Frame::Ack {
                        stream_id: u16_le(&b[1..3]),
                        ack_id: u16_le(&b[6..8]),
                    },
                    &b[8..],
                ))
            }
            FrameType::DATA | FrameType::EXTENDED_DATA => {
                if b.len() < 8 {
                    return Err(FrameError::TooShort("DataFrame"));
                }
                let stream_id = u16_le(&b[1..3]);
                let length = u24_le(&b[3..6]);
                let extended = FrameType(first) == FrameType::EXTENDED_DATA;
                let header_size = if extended { 9 } else { 8 };
                if length < header_size - 6 || b.len() < 6 + length {
                    return Err(FrameError::TooShort("DataFrame payload"));
                }
                let frame = DataFrame {
                    stream_id,
                    ack_id: u16_le(&b[6..8]) & MAX_ACK_ID,
                    requires_ack: b[7] & 0b1000_0000 != 0,
                    content_type: extended.then(|| b[8]),
                    payload: b[header_size..6 + length].to_vec(),
                };
                Ok((Frame::Data(frame), &b[6 + length..]))
            }
            FrameType::ESTAB_STREAM => {
                if b.len() < 6 {
                    return Err(FrameError::TooShort("OpenFrame"));
                }
                let stream_id = u16_le(&b[1..3]);
                let length = u24_le(&b[3..6]);
                if b.len() < 6 + length {
                    return Err(FrameError::TooShort("OpenFrame payload"));
                }
                let parameters = &b[6..6 + length];
                if serde_json::from_slice::<serde::de::IgnoredAny>(parameters).is_err() {
                    return Err(FrameError::InvalidJson);
                }
                Ok((
                    Frame::EstablishStream {
                        stream_id,
                        parameters: parameters.to_vec(),
                    },
                    &b[6 + length..],
                ))
            }
            FrameType::END_OF_DATA => {
                if b.len() < 3 {
                    return Err(FrameError::TooShort("EndOfDataFrame"));
                }
                Ok((
                    Frame::EndOfData {
                        stream_id: u16_le(&b[1..3]),
                    },
                    &b[3..],
                ))
            }
            FrameType::END_OF_DATA_WITH_REASON => {
                if b.len() < 7 {
                    return Err(FrameError::TooShort("EndOfDataWithReasonFrame"));
                }
                let remaining = u24_le(&b[3..6]);
                if remaining < 1 {
                    return Err(FrameError::Unnatural("EndOfDataWithReasonFrame"));
                }
                // MX slices b[6+remaining:] without a bounds check (a Go panic); return an error.
                if b.len() < 6 + remaining {
                    return Err(FrameError::TooShort("EndOfDataWithReasonFrame"));
                }
                Ok((
                    Frame::EndOfDataWithReason {
                        stream_id: u16_le(&b[1..3]),
                        reason: EndOfDataReason(b[6]),
                    },
                    &b[6 + remaining..],
                ))
            }
            _ => Ok((Frame::Unsupported { raw: b.to_vec() }, &[])),
        }
    }
}

/// Decode every frame of one WebSocket message. Stops at the first malformed frame, like the
/// MX read loop (the rest of the message is dropped); the error is returned alongside.
pub fn decode_message(mut b: &[u8]) -> (Vec<Frame>, Option<FrameError>) {
    let mut frames = Vec::new();
    while !b.is_empty() {
        match Frame::decode(b) {
            Ok((frame, rest)) => {
                frames.push(frame);
                b = rest;
            }
            Err(err) => return (frames, Some(err)),
        }
    }
    (frames, None)
}

/// Concatenate frames into one WebSocket message (MX `writeFrames`). With `extended_data`
/// (MX HTTP stream transport only), data frames are sent as extended data with content type 0.
pub fn encode_frames(frames: &[Frame], extended_data: bool) -> Vec<u8> {
    let total: usize = frames
        .iter()
        .map(|f| match f {
            Frame::Data(d) if extended_data && d.content_type.is_none() => f.encoded_len() + 1,
            _ => f.encoded_len(),
        })
        .sum();
    let mut b = Vec::with_capacity(total);
    for frame in frames {
        match frame {
            Frame::Data(d) if extended_data => {
                let native = Frame::Data(DataFrame {
                    content_type: Some(0),
                    ..d.clone()
                });
                native.encode_into(&mut b);
            }
            _ => frame.encode_into(&mut b),
        }
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(stream_id: u16, payload: &[u8], requires_ack: bool, ack_id: u16) -> Frame {
        Frame::Data(DataFrame {
            stream_id,
            payload: payload.to_vec(),
            requires_ack,
            ack_id,
            content_type: None,
        })
    }

    fn round_trip(frame: Frame, expected: &[u8]) {
        let encoded = frame.encode();
        assert_eq!(encoded, expected, "encoding of {frame:?}");
        assert_eq!(frame.encoded_len(), expected.len());
        let (decoded, rest) = Frame::decode(&encoded).expect("decode");
        assert!(rest.is_empty());
        assert_eq!(decoded, frame);
    }

    #[test]
    fn drain_bytes() {
        round_trip(
            Frame::Drain {
                reason: DrainReason::MAX_CONNECTION_AGE_EXCEEDED,
            },
            &[0x03, 0x01, 0x00, 0x00, 0x05],
        );
    }

    #[test]
    fn single_byte_frames() {
        round_trip(Frame::Deauth, &[0x04]);
        round_trip(Frame::Ping, &[0x09]);
        round_trip(Frame::Pong, &[0x0a]);
    }

    #[test]
    fn data_bytes_with_ack() {
        round_trip(
            data(0x0102, b"abc", true, 0x1234),
            &[
                0x0d, 0x02, 0x01, 0x05, 0x00, 0x00, 0x34, 0x92, b'a', b'b', b'c',
            ],
        );
    }

    #[test]
    fn data_bytes_without_ack() {
        round_trip(
            data(7, b"{}", false, 0),
            &[0x0d, 0x07, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00, b'{', b'}'],
        );
        // Empty payload: length field is 2 (only the ack ID).
        round_trip(
            data(1, b"", false, 3),
            &[0x0d, 0x01, 0x00, 0x02, 0x00, 0x00, 0x03, 0x00],
        );
    }

    #[test]
    fn data_ack_id_top_bit_is_masked() {
        // MX clears bit 15 of the ack ID before applying the requires-ack flag.
        let f = data(0, b"", false, 0xffff);
        assert_eq!(f.encode(), [0x0d, 0, 0, 2, 0, 0, 0xff, 0x7f]);
        let (decoded, _) = Frame::decode(&f.encode()).unwrap();
        assert_eq!(decoded, data(0, b"", false, 0x7fff));
        let f = data(0, b"", true, 0xffff);
        assert_eq!(f.encode(), [0x0d, 0, 0, 2, 0, 0, 0xff, 0xff]);
        let (decoded, _) = Frame::decode(&f.encode()).unwrap();
        assert_eq!(decoded, data(0, b"", true, 0x7fff));
    }

    #[test]
    fn extended_data_bytes() {
        let f = Frame::Data(DataFrame {
            stream_id: 0x0203,
            payload: b"xyz".to_vec(),
            requires_ack: true,
            ack_id: 5,
            content_type: Some(0),
        });
        assert_eq!(f.frame_type(), FrameType::EXTENDED_DATA);
        round_trip(
            f,
            &[
                0x11, 0x03, 0x02, 0x06, 0x00, 0x00, 0x05, 0x80, 0x00, b'x', b'y', b'z',
            ],
        );
    }

    #[test]
    fn ack_bytes() {
        round_trip(
            Frame::Ack {
                stream_id: 7,
                ack_id: 0x0105,
            },
            &[0x0c, 0x07, 0x00, 0x02, 0x00, 0x00, 0x05, 0x01],
        );
        // Unlike data frames, MX does not mask the ack ID of ack frames.
        round_trip(
            Frame::Ack {
                stream_id: 0xffff,
                ack_id: 0x8001,
            },
            &[0x0c, 0xff, 0xff, 0x02, 0x00, 0x00, 0x01, 0x80],
        );
    }

    #[test]
    fn end_of_data_bytes() {
        round_trip(Frame::EndOfData { stream_id: 0x0203 }, &[0x0e, 0x03, 0x02]);
        round_trip(
            Frame::EndOfDataWithReason {
                stream_id: 1,
                reason: EndOfDataReason::DRAINING,
            },
            &[0x10, 0x01, 0x00, 0x01, 0x00, 0x00, 0x08],
        );
    }

    #[test]
    fn establish_stream_bytes() {
        round_trip(
            Frame::EstablishStream {
                stream_id: 0,
                parameters: b"{}".to_vec(),
            },
            &[0x0f, 0x00, 0x00, 0x02, 0x00, 0x00, b'{', b'}'],
        );
        round_trip(
            Frame::EstablishStream {
                stream_id: 0x1234,
                parameters: br#"{"code":200}"#.to_vec(),
            },
            &[
                0x0f, 0x34, 0x12, 0x0c, 0x00, 0x00, b'{', b'"', b'c', b'o', b'd', b'e', b'"', b':',
                b'2', b'0', b'0', b'}',
            ],
        );
        // MX persistent streams with nil parameters send a zero-length parameter block.
        let empty = Frame::EstablishStream {
            stream_id: 3,
            parameters: Vec::new(),
        };
        assert_eq!(empty.encode(), [0x0f, 0x03, 0x00, 0x00, 0x00, 0x00]);
        // ...which is not valid JSON, so the MX decoder rejects it.
        assert_eq!(
            Frame::decode(&empty.encode()).unwrap_err(),
            FrameError::InvalidJson
        );
    }

    #[test]
    fn large_lengths_use_all_three_bytes() {
        let payload = vec![0xaa; 0x012345];
        let f = data(9, &payload, false, 0);
        let enc = f.encode();
        assert_eq!(&enc[..8], &[0x0d, 0x09, 0x00, 0x47, 0x23, 0x01, 0x00, 0x00]);
        assert_eq!(enc.len(), 8 + 0x012345);
        let (dec, rest) = Frame::decode(&enc).unwrap();
        assert!(rest.is_empty());
        assert_eq!(dec, f);
    }

    #[test]
    fn length_field_values() {
        assert_eq!(data(0, b"abc", false, 0).length_field(), Some(5));
        assert_eq!(
            Frame::Ack {
                stream_id: 0,
                ack_id: 0
            }
            .length_field(),
            Some(2)
        );
        assert_eq!(Frame::Ping.length_field(), None);
        assert_eq!(
            Frame::EstablishStream {
                stream_id: 0,
                parameters: b"{}".to_vec()
            }
            .length_field(),
            Some(2)
        );
    }

    #[test]
    fn decode_errors() {
        assert_eq!(Frame::decode(&[]).unwrap_err(), FrameError::Empty);
        assert_eq!(
            Frame::decode(&[0x03, 0x01, 0x00]).unwrap_err(),
            FrameError::TooShort("DrainFrame")
        );
        assert_eq!(
            Frame::decode(&[0x03, 0x02, 0x00, 0x00, 0x05]).unwrap_err(),
            FrameError::Unnatural("DrainFrame")
        );
        assert_eq!(
            Frame::decode(&[0x0c, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00]).unwrap_err(),
            FrameError::TooShort("AckFrame")
        );
        assert_eq!(
            Frame::decode(&[0x0c, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x00]).unwrap_err(),
            FrameError::Unnatural("AckFrame")
        );
        assert_eq!(
            Frame::decode(&[0x0d, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00]).unwrap_err(),
            FrameError::TooShort("DataFrame")
        );
        // Length smaller than the ack ID field.
        assert_eq!(
            Frame::decode(&[0x0d, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00]).unwrap_err(),
            FrameError::TooShort("DataFrame payload")
        );
        // Extended data needs at least 3 bytes after the length.
        assert_eq!(
            Frame::decode(&[0x11, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00]).unwrap_err(),
            FrameError::TooShort("DataFrame payload")
        );
        // Length larger than the input.
        assert_eq!(
            Frame::decode(&[0x0d, 0x00, 0x00, 0x09, 0x00, 0x00, 0x00, 0x00, 0x01]).unwrap_err(),
            FrameError::TooShort("DataFrame payload")
        );
        assert_eq!(
            Frame::decode(&[0x0e, 0x00]).unwrap_err(),
            FrameError::TooShort("EndOfDataFrame")
        );
        assert_eq!(
            Frame::decode(&[0x10, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01]).unwrap_err(),
            FrameError::Unnatural("EndOfDataWithReasonFrame")
        );
        // A length that runs past the input panics in MX; here it is an error.
        assert_eq!(
            Frame::decode(&[0x10, 0x00, 0x00, 0x05, 0x00, 0x00, 0x01]).unwrap_err(),
            FrameError::TooShort("EndOfDataWithReasonFrame")
        );
        assert_eq!(
            Frame::decode(&[0x0f, 0x00, 0x00, 0x05, 0x00, 0x00, b'{']).unwrap_err(),
            FrameError::TooShort("OpenFrame payload")
        );
        assert_eq!(
            Frame::decode(&[0x0f, 0x00, 0x00, 0x02, 0x00, 0x00, b'{', b'{']).unwrap_err(),
            FrameError::InvalidJson
        );
    }

    #[test]
    fn end_of_data_with_reason_skips_extra_bytes() {
        // A longer length field is accepted; the extra bytes are skipped (MX behaviour).
        let (f, rest) =
            Frame::decode(&[0x10, 0x02, 0x00, 0x02, 0x00, 0x00, 0x04, 0xee, 0x09]).unwrap();
        assert_eq!(
            f,
            Frame::EndOfDataWithReason {
                stream_id: 2,
                reason: EndOfDataReason::AUTH_ERROR
            }
        );
        assert_eq!(rest, &[0x09]);
    }

    #[test]
    fn unsupported_swallows_rest() {
        let (f, rest) = Frame::decode(&[0x07, 0x01, 0x02, 0x09]).unwrap();
        assert_eq!(
            f,
            Frame::Unsupported {
                raw: vec![0x07, 0x01, 0x02, 0x09]
            }
        );
        assert!(rest.is_empty());
        assert_eq!(f.frame_type(), FrameType::SMALL_ACK);
        // Re-encoding gives the raw bytes back.
        assert_eq!(f.encode(), [0x07, 0x01, 0x02, 0x09]);
    }

    #[test]
    fn multiple_frames_per_message() {
        let frames = vec![
            Frame::EstablishStream {
                stream_id: 0,
                parameters: b"{}".to_vec(),
            },
            data(0, b"hi", true, 0),
            Frame::Ping,
            Frame::Ack {
                stream_id: 4,
                ack_id: 2,
            },
            Frame::EndOfData { stream_id: 4 },
        ];
        let bytes = encode_frames(&frames, false);
        assert_eq!(
            bytes,
            [
                0x0f, 0, 0, 2, 0, 0, b'{', b'}', // establish
                0x0d, 0, 0, 4, 0, 0, 0x00, 0x80, b'h', b'i', // data
                0x09, // ping
                0x0c, 4, 0, 2, 0, 0, 2, 0, // ack
                0x0e, 4, 0, // eod
            ]
        );
        let (decoded, err) = decode_message(&bytes);
        assert!(err.is_none());
        assert_eq!(decoded, frames);
    }

    #[test]
    fn decode_message_stops_at_bad_frame() {
        let mut bytes = Frame::Ping.encode();
        bytes.extend_from_slice(&[0x0c, 0x00]); // truncated ack
        bytes.extend_from_slice(&Frame::Pong.encode());
        let (decoded, err) = decode_message(&bytes);
        assert_eq!(decoded, vec![Frame::Ping]);
        assert_eq!(err, Some(FrameError::TooShort("AckFrame")));
    }

    #[test]
    fn encode_frames_extended_data() {
        let frames = vec![data(1, b"a", true, 2), Frame::EndOfData { stream_id: 1 }];
        let bytes = encode_frames(&frames, true);
        assert_eq!(
            bytes,
            [0x11, 1, 0, 4, 0, 0, 2, 0x80, 0x00, b'a', 0x0e, 1, 0]
        );
        assert_eq!(bytes.capacity(), bytes.len());
    }

    #[test]
    fn names() {
        assert_eq!(
            FrameType::EXTENDED_DATA.to_string(),
            "FrameTypeExtendedData"
        );
        assert_eq!(FrameType(99).to_string(), "FrameType(99)");
        assert_eq!(DrainReason::SLB.to_string(), "SLB");
        assert_eq!(DrainReason(42).to_string(), "DrainReason(42)");
        assert_eq!(
            EndOfDataReason::UPSTREAM_TERMINATION.to_string(),
            "UpstreamTermination"
        );
        assert_eq!(EndOfDataReason(200).to_string(), "EndOfDataReason(200)");
    }

    #[test]
    fn debug_does_not_print_payload() {
        let f = data(1, b"secret message text", false, 0);
        let s = format!("{f:?}");
        assert!(!s.contains("secret"), "{s}");
        assert!(s.contains("payload_len: 19"), "{s}");
    }

    #[test]
    fn decode_never_panics_on_any_short_input() {
        // Exhaustive over every first byte with short tails.
        for t in 0..=255u8 {
            for len in 0..12usize {
                let mut b = vec![t];
                b.extend((0..len).map(|i| (i as u8).wrapping_mul(37)));
                let _ = decode_message(&b);
                let mut b = vec![t];
                b.extend(std::iter::repeat_n(0xff, len));
                let _ = decode_message(&b);
            }
        }
    }
}
