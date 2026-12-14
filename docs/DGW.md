# DGW wire protocol (as ported in `src/proto/dgw`)

DGW ("distributed gateway") is the realtime socket used by Messenger web for Lightspeed. It is
ported from mautrix-meta `pkg/messagix/dgw` (Go, AGPL-3.0), cited below as `file.go:line`.
Only the WebSocket transport is ported. The HTTP stream transport (`conn.go:78-236`) and the
native flatbuffer helpers (`native.go`) are not.

## Connection

- URL: endpoint `dgw_lightspeed` = `https://gateway.<host>/ws/lightspeed` (dialed as `wss://`).
  Query string from `socket.go:532-555`, encoded with Go `url.Values.Encode`, so keys are
  **sorted** and values `QueryEscape`d (`1:0` -> `1%3A0`):
  `x-dgw-app-stream-group` (only if set), `x-dgw-appid`, `x-dgw-appversion=0`,
  `x-dgw-authtype` (`1:0` for facebook.com/messenger.com web, else `6:0`), `x-dgw-deviceid`,
  `x-dgw-loggingid` (new UUID v4 per connect, if enabled), `x-dgw-tier=prod`, `x-dgw-uuid`
  (user id), `x-dgw-version=5` (DGWVER_BIG_IDS).
- Headers (`socket.go:519-530`): `cookie`, `user-agent`, `origin` (`https://www.facebook.com`),
  `sec-fetch-dest: empty`, `sec-fetch-mode: websocket`, `sec-fetch-site: same-site`. No
  permessage-deflate. No read size limit (`socket.go:223`). Handshake timeout: 20 s
  (`httpclient/http.go:289`).
- Proxy (Rust only): for `wss://`, `HTTPS_PROXY`/`https_proxy` is used through an HTTP
  `CONNECT host:443` tunnel, then TLS and WebSocket over it. Loopback hosts and `NO_PROXY` matches
  (`*`, exact host, domain suffix) bypass it.
- Every WebSocket message is binary and holds one or more whole frames back to back. Frames
  never span messages (`socket.go:440-449`). A malformed frame drops the rest of that message.
  Text messages are dropped.

## Frames (`frames.go`)

The first byte is the type. Integers are little endian. `len` is a 24-bit LE count of the bytes
after the length field.

| Type | Name | Layout | Go |
|---|---|---|---|
| 3 | Drain | `03 len(=1) reason` | `frames.go:241-266` |
| 4 | Deauth | `04` | `frames.go:272-286` |
| 9 / 10 | Ping / Pong | `09` / `0a` | `frames.go:292-326` |
| 12 | Ack | `0c stream:u16 len(=2) ack_id:u16` | `frames.go:412-440` |
| 13 | Data | `0d stream:u16 len ack:u16 payload`; bit 15 of `ack` = requires ack, bits 0-14 = ack id; `len = 2 + payload` | `frames.go:332-402` |
| 17 | ExtendedData | as 13 plus `content_type:u8` after `ack`; `len = 3 + payload` (HTTP transport only) | same |
| 14 | EndOfData | `0e stream:u16` (no length) | `frames.go:446-470` |
| 16 | EndOfDataWithReason | `10 stream:u16 len(>=1) reason ...` | `frames.go:476-508` |
| 15 | EstablishStream | `0f stream:u16 len json_params` | `frames.go:514-545` |
| other | Unsupported | swallows the rest of the message | `frames.go:220-235` |

Validation on decode: drain `len` must be 1, ack `len` must be 2, data `len` >= 2 (3 when
extended), establish params must be valid JSON. Drain reasons are 0-5 (`frames.go:42-49`).
End-of-data reasons are 0-9 (`frames.go:72-83`). WebSocket close codes are 4000 graceful,
4001 keepalive timeout, 4002 server error, **4003 unauthorized**, 4004 rejected, 4005 bad
request (`frames.go:31-38`). One deviation: MX panics on an end-of-data-with-reason `len` longer
than the input (`frames.go:507`); the Rust decoder returns an error instead.

`writeFrames` (`frames.go:551-570`) concatenates the frames of one call into one WebSocket
message.

## Ids

- Stream ids (`socket.go:87-107`): a per-socket counter that starts at **0** and is reset to 0
  when a connection ends (`socket.go:511`). After 65535, ids are `counter % 65535`, and ids still
  in use are skipped. Ids are never checked for use before the counter overflows.
- Ack ids: one-off streams always use 0 (`oneoffstream.go:51`). Persistent streams count from 0
  and wrap to 0 after 0x7fff (`persistentstream.go:336-352`).

## One-off request (`socket.go:123-151`, `oneoffstream.go:55-146`)

1. The client sends one message: `EstablishStream(id, "{}")` + `Data(id, payload, requires_ack,
   ack 0)`. With `noAckOrData` (LS request type 4) the data frame has no ack flag.
2. Server: `EstablishStream(id, {"code":200})`. Anything other than code 200 is an error
   (`basestream.go:60-79`). Wait limit: AckTimeout 5 s.
3. Server: `Ack(id, 0)` (AckTimeout 5 s, skipped with noAckOrData).
4. Server: `Data(id, response)` (ResponseTimeout 30 s, skipped with noAckOrData). The client
   replies `Ack(id, ack)` if the frame requires an ack, then `EndOfData(id)`, as two messages.
5. Server: `EndOfData(id)` removes the stream. An end-of-data before the response gives "stream
   closed before ack".
6. On error or cancellation, the client sends `EndOfData(id)` and forgets the stream. The
   connection stays up.

## Persistent stream (`socket.go:153-181`, `persistentstream.go`)

1. The client sends one message: `EstablishStream(id, params)` + `Data(id, init, requires_ack,
   next ack id)` (data frame only if there is an init payload). MX sync streams pass **no
   parameters** (nil `json.RawMessage`). `parameters: Value::Null` reproduces that: a
   **zero-length** parameter block, `0f id_lo id_hi 00 00 00`.
2. The client waits for the establish response (5 s), then the ack of the init payload (5 s).
   **Any failure here ends the whole connection** (`socket.go:158-162`).
3. Server data frames go to the stream handler in order, together with end-of-data, on one task
   (`socket.go:319-343`). They are acked after the handler succeeds. A handler error (Rust: the
   frame receiver was dropped) ends the connection.
4. `SendData` uses the next ack id and waits up to 5 s for the ack. `SendDataNoAck` sends ack id 0
   without the flag. `EndData` sends `EndOfData(id)`.
5. When the server sends end-of-data, the stream closes and `OnClose(reason)` is called, but
   only for an established stream. A dropped connection closes the stream without calling
   `OnClose` (`persistentstream.go:365-383`). Pending acks fail with "stream closed before ack".

## Keepalive and connection-level frames (`socket.go:265-517`)

- The client sends a DGW `Ping` every 10 s (PingInterval). Any server `Ping` or `Pong` resets a
  30 s timer (PongTimeout). If the timer expires, the connection ends with "pong timeout".
  A server `Ping` is answered with `Pong`.
- Every write has a 20 s limit (WriteTimeout, `conn.go:61-76`). A write that fails or times out
  ends the connection.
- `Drain`: ends the connection so that the client reconnects (`socket.go:401-403`).
- `Deauth`: only fatal on the HTTP transport (`socket.go:404-408`). It is ignored on the
  WebSocket.
- Data for an unknown stream is acked if it requires an ack (`socket.go:358-367`).
- A WebSocket close frame from the server becomes the connection error and replaces any
  earlier error (`socket.go:428-431`). The client loop treats close code 4003 as permanent:
  log in again (`client.go:296-301`). Any other error leads to a reconnect with backoff.
- `Disconnect` closes the WebSocket with status 1000, and the socket does not reconnect after
  that (`socket.go:245-257`).
