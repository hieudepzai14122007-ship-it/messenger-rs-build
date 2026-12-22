//! The stanzas the encrypted-chat client sends and reads, built and parsed
//! without any I/O: info queries, acks and receipts, prekey uploads and
//! bundles, device lists, message envelopes.
//!
//! Ported from whatsmeow (`request.go`, `receipt.go`, `prekeys.go`,
//! `user.go`, `sendfb.go`, `message.go`; MPL-2.0).

use base64::Engine;
use base64::engine::general_purpose::STANDARD_NO_PAD as B64_RAW;
use sha2::{Digest, Sha256};

use super::binary::{GROUP_SERVER, Jid, MESSENGER_SERVER, Node, Value};

/// The server itself, `s.whatsapp.net`, addressed by every info query.
pub fn server_jid() -> Jid {
    Jid::new("", super::binary::DEFAULT_USER_SERVER)
}

/// Signal key type byte for Curve25519.
const DJB_TYPE: u8 = 5;

#[derive(Debug, thiserror::Error, PartialEq)]
#[error("{0}")]
pub struct StanzaError(pub String);

fn err<T>(msg: impl Into<String>) -> Result<T, StanzaError> {
    Err(StanzaError(msg.into()))
}

/// An info query: `<iq id xmlns type to>`.
pub fn iq(id: &str, xmlns: &str, kind: &str, content: Vec<Node>) -> Node {
    let node = Node::new("iq")
        .attr("id", id)
        .attr("xmlns", xmlns)
        .attr("type", kind)
        .attr("to", server_jid());
    if content.is_empty() {
        node
    } else {
        node.children(content)
    }
}

/// Answer a server `<iq type="get"|"set">` (such as its pings) with an empty result.
pub fn iq_result(request: &Node) -> Node {
    let mut node = Node::new("iq").attr("type", "result");
    for key in ["id", "from"] {
        if let Some(v) = request.attrs.get(key) {
            node = node.attr(if key == "from" { "to" } else { key }, v.clone());
        }
    }
    node
}

/// Acknowledge a stanza so the server stops redelivering it. `error` is a nack code.
pub fn ack(node: &Node, error: Option<u32>) -> Node {
    let mut a = Node::new("ack").attr("class", node.tag.as_str());
    let copy = |a: Node, from: &str, to: &str| match node.attrs.get(from) {
        Some(v) => a.attr(to, v.clone()),
        None => a,
    };
    a = copy(a, "id", "id");
    a = copy(a, "from", "to");
    a = copy(a, "participant", "participant");
    a = copy(a, "recipient", "recipient");
    if node.tag != "message" {
        a = copy(a, "type", "type");
    }
    if let Some(code) = error {
        a = a.attr("error", code.to_string());
    }
    a
}

/// Delivery receipt for a message we decrypted. Copies of our own messages
/// from our other devices get a "sender" receipt instead.
pub fn delivery_receipt(message: &Node, from_me: bool) -> Node {
    let mut r = Node::new("receipt");
    for (from, to) in [
        ("id", "id"),
        ("from", "to"),
        ("recipient", "recipient"),
        ("participant", "participant"),
    ] {
        if let Some(v) = message.attrs.get(from) {
            r = r.attr(to, v.clone());
        }
    }
    if from_me {
        let peer = message.attr_str("type") == Some("peer_msg");
        r = r.attr("type", if peer { "peer_msg" } else { "sender" });
    }
    r
}

/// Whether a receipt of this type says "read" (else "delivered"); `None` for
/// the types that say something else.
pub fn receipt_read(kind: &str) -> Option<bool> {
    match kind {
        "" | "delivery" => Some(false),
        "read" | "read-self" => Some(true),
        _ => None,
    }
}

/// One person's part of a grouped receipt.
#[derive(Debug, Clone, PartialEq)]
pub struct UserReceipt {
    pub id: String,
    pub user: Jid,
    pub read: bool,
    /// Unix seconds.
    pub timestamp: Option<i64>,
}

/// The receipts of several group members in one stanza (whatsmeow
/// `handleGroupedReceipt`): `<participants key=id><user jid= t= type=/>`.
pub fn grouped_receipts(receipt: &Node) -> Vec<UserReceipt> {
    let mut out = Vec::new();
    for group in receipt.children_by_tag("participants") {
        let Some(id) = group.attr_str("key").or(group.attr_str("message_id")) else {
            continue;
        };
        for user in group.children_by_tag("user") {
            let kind = user
                .attr_str("type")
                .filter(|t| !t.is_empty() && *t != "delivery")
                .or(receipt.attr_str("type"))
                .unwrap_or_default();
            if let (Some(jid), Some(read)) = (user.attr_jid("jid"), receipt_read(kind)) {
                out.push(UserReceipt {
                    id: id.to_owned(),
                    user: jid,
                    read,
                    timestamp: user.attr_i64("t"),
                });
            }
        }
    }
    out
}

/// Tell the sender we read these messages (whatsmeow `MarkRead`).
pub fn read_receipt(chat: &Jid, sender: Option<&Jid>, ids: &[String], unix: i64) -> Option<Node> {
    let (first, rest) = ids.split_first()?;
    let mut node = Node::new("receipt")
        .attr("id", first.as_str())
        .attr("type", "read")
        .attr("to", chat)
        .attr("t", unix.to_string());
    if let Some(sender) = sender
        && chat.server != MESSENGER_SERVER
        && !sender.is_empty()
    {
        node = node.attr("participant", sender.to_non_ad());
    }
    if !rest.is_empty() {
        let items = rest
            .iter()
            .map(|id| Node::new("item").attr("id", id.as_str()))
            .collect();
        node = node.children(vec![Node::new("list").children(items)]);
    }
    Some(node)
}

/// whatsmeow `SendChatPresence` with text media: `<chatstate to=chat>` holding
/// `<composing/>` or `<paused/>`.
pub fn chat_state(chat: &Jid, composing: bool) -> Node {
    let state = if composing { "composing" } else { "paused" };
    Node::new("chatstate")
        .attr("to", chat)
        .children(vec![Node::new(state)])
}

/// Someone typing, or no longer, from a `<chatstate>` (whatsmeow
/// `handleChatState`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatState {
    pub chat: Jid,
    pub sender: Jid,
    pub composing: bool,
    /// Recording a voice message rather than typing.
    pub audio: bool,
}

/// whatsmeow `handleChatState` and `parseMessageSource`: in a group the chat is
/// `from` and the sender its `participant`; otherwise `from` is both. `None`
/// for anything else (more than one child, an unknown state).
pub fn parse_chat_state(node: &Node) -> Option<ChatState> {
    let from = node.attr_jid("from")?;
    let (chat, sender) = if from.server == GROUP_SERVER {
        (from.clone(), node.attr_jid("participant")?)
    } else {
        (from.to_non_ad(), from)
    };
    let [child] = node.get_children() else {
        return None;
    };
    let composing = match child.tag.as_str() {
        "composing" => true,
        "paused" => false,
        _ => return None,
    };
    Some(ChatState {
        chat,
        sender,
        composing,
        audio: child.attr_str("media") == Some("audio"),
    })
}

/// `<iq xmlns="w:p" type="get">`: the keepalive ping.
pub fn ping(id: &str) -> Node {
    iq(id, "w:p", "get", vec![])
}

/// Ask how many of our one-time prekeys the server still has.
pub fn prekey_count(id: &str) -> Node {
    iq(id, "encrypt", "get", vec![Node::new("count")])
}

/// Ask where to upload media (`<media_conn>`).
pub fn media_conn(id: &str) -> Node {
    iq(id, "w:m", "set", vec![Node::new("media_conn")])
}

pub fn parse_prekey_count(resp: &Node) -> Option<u64> {
    resp.child("count")?.attr_u64("value")
}

fn key_id_bytes(id: u32) -> Vec<u8> {
    id.to_be_bytes()[1..].to_vec()
}

/// Upload one-time prekeys `(id, public key)` and the signed prekey.
pub fn prekey_upload(
    id: &str,
    registration_id: u32,
    identity_public: &[u8; 32],
    pre_keys: &[(u32, [u8; 32])],
    signed: (u32, &[u8; 32], &[u8; 64]),
) -> Node {
    let list = pre_keys
        .iter()
        .map(|(id, public)| {
            Node::new("key").children(vec![
                Node::new("id").bytes(key_id_bytes(*id)),
                Node::new("value").bytes(public.to_vec()),
            ])
        })
        .collect();
    iq(
        id,
        "encrypt",
        "set",
        vec![
            Node::new("registration").bytes(registration_id.to_be_bytes().to_vec()),
            Node::new("type").bytes(vec![DJB_TYPE]),
            Node::new("identity").bytes(identity_public.to_vec()),
            Node::new("list").children(list),
            Node::new("skey").children(vec![
                Node::new("id").bytes(key_id_bytes(signed.0)),
                Node::new("value").bytes(signed.1.to_vec()),
                Node::new("signature").bytes(signed.2.to_vec()),
            ]),
        ],
    )
}

/// One device's keys from a prekey fetch.
#[derive(Debug, Clone, PartialEq)]
pub struct Bundle {
    pub jid: Jid,
    pub registration_id: u32,
    pub identity: [u8; 32],
    pub pre_key: Option<(u32, [u8; 32])>,
    pub signed_pre_key: (u32, [u8; 32], [u8; 64]),
}

/// Fetch prekey bundles for devices we have no session with.
pub fn prekey_fetch(id: &str, devices: &[Jid]) -> Node {
    let users = devices
        .iter()
        .map(|jid| {
            Node::new("user")
                .attr("jid", jid)
                .attr("reason", "identity")
        })
        .collect();
    iq(id, "encrypt", "get", vec![Node::new("key").children(users)])
}

fn fixed<const N: usize>(node: Option<&Node>, what: &str) -> Result<[u8; N], StanzaError> {
    match node.and_then(Node::content_bytes) {
        Some(b) if b.len() == N => Ok(b.try_into().expect("length checked")),
        _ => err(format!("invalid {what} in prekey response")),
    }
}

fn parse_key(node: &Node) -> Result<(u32, [u8; 32]), StanzaError> {
    let id: [u8; 3] = fixed(node.child("id"), "key id")?;
    let value = fixed(node.child("value"), "key value")?;
    Ok((u32::from_be_bytes([0, id[0], id[1], id[2]]), value))
}

/// Parse the answer to [`prekey_fetch`]; a device the server could not
/// serve comes back as an error for that device only.
pub fn parse_prekey_bundles(resp: &Node) -> Result<Vec<Result<Bundle, StanzaError>>, StanzaError> {
    let Some(list) = resp.child("list") else {
        return err("empty prekey response");
    };
    Ok(list
        .children_by_tag("user")
        .map(|user| {
            let jid = user
                .attr_jid("jid")
                .ok_or_else(|| StanzaError("prekey response without a jid".into()))?;
            parse_bundle(user, jid)
        })
        .collect())
}

/// The prekey bundle of device `jid` in `node`: a user of a prekey answer,
/// or a retry receipt (whatsmeow `nodeToPreKeyBundle`).
pub fn parse_bundle(node: &Node, jid: Jid) -> Result<Bundle, StanzaError> {
    if let Some(e) = node.child("error") {
        return err(format!("no prekeys for {jid}: {e}"));
    }
    let registration: [u8; 4] = fixed(node.child("registration"), "registration id")?;
    let keys = node.child("keys").unwrap_or(node);
    let identity = fixed(keys.child("identity"), "identity key")?;
    let pre_key = keys.child("key").map(parse_key).transpose()?;
    let skey = keys
        .child("skey")
        .ok_or_else(|| StanzaError("prekey bundle without a signed prekey".into()))?;
    let (skey_id, skey_value) = parse_key(skey)?;
    let signature = fixed(skey.child("signature"), "signed prekey signature")?;
    Ok(Bundle {
        jid,
        registration_id: u32::from_be_bytes(registration),
        identity,
        pre_key,
        signed_pre_key: (skey_id, skey_value, signature),
    })
}

/// Ask for the devices of Messenger users (`fbid@msgr`).
pub fn fb_devices_query(id: &str, users: &[Jid]) -> Node {
    let users = users
        .iter()
        .map(|jid| Node::new("user").attr("jid", jid.to_non_ad()))
        .collect();
    iq(
        id,
        "fbid:devices",
        "get",
        vec![Node::new("users").children(users)],
    )
}

/// Device JIDs of every user in a [`fb_devices_query`] answer.
pub fn parse_fb_devices(resp: &Node) -> Result<Vec<Jid>, StanzaError> {
    let Some(users) = resp.child("users") else {
        return err("device response without users");
    };
    let mut devices = Vec::new();
    for user in users.children_by_tag("user") {
        let Some(jid) = user.attr_jid("jid") else {
            continue;
        };
        let Some(list) = user.child("devices") else {
            continue;
        };
        for device in list.children_by_tag("device") {
            if let Some(id) = device.attr_u64("id").and_then(|id| u16::try_from(id).ok()) {
                let mut d = jid.to_non_ad();
                d.device = id;
                devices.push(d);
            }
        }
    }
    Ok(devices)
}

/// Ask a group for its members (whatsmeow `getGroupInfo`).
pub fn group_info_query(id: &str, group: &Jid) -> Node {
    Node::new("iq")
        .attr("id", id)
        .attr("xmlns", "w:g2")
        .attr("type", "get")
        .attr("to", group)
        .children(vec![Node::new("query").attr("request", "interactive")])
}

/// The members of a group, from a [`group_info_query`] answer.
pub fn parse_group_members(resp: &Node) -> Result<Vec<Jid>, StanzaError> {
    let Some(group) = resp.child("group") else {
        return err("group answer without a group");
    };
    Ok(group
        .children_by_tag("participant")
        .filter_map(|p| p.attr_jid("jid"))
        .map(|jid| jid.to_non_ad())
        .collect())
}

/// whatsmeow `participantListHashV2`: which devices a message went to.
pub fn participant_hash(devices: &[Jid]) -> String {
    let mut ids: Vec<String> = devices.iter().map(Jid::ad_string).collect();
    ids.sort();
    let hash = Sha256::digest(ids.concat().as_bytes());
    format!("2:{}", B64_RAW.encode(&hash[..6]))
}

/// One recipient device's ciphertext: `<to jid><enc v type>…</enc></to>`.
pub fn encrypted_for(
    device: &Jid,
    prekey: bool,
    ciphertext: Vec<u8>,
    media_type: Option<&str>,
    hide: bool,
) -> Node {
    let mut enc = enc_node(prekey, ciphertext, media_type);
    if hide {
        enc = enc.attr("decrypt-fail", "hide");
    }
    Node::new("to").attr("jid", device).children(vec![enc])
}

/// `<enc v="3" type="pkmsg"|"msg" mediatype?>ciphertext</enc>`.
fn enc_node(prekey: bool, ciphertext: Vec<u8>, media_type: Option<&str>) -> Node {
    let mut enc = Node::new("enc")
        .attr("v", "3")
        .attr("type", if prekey { "pkmsg" } else { "msg" });
    if let Some(mt) = media_type {
        enc = enc.attr("mediatype", mt);
    }
    enc.bytes(ciphertext)
}

/// A message encrypted again for the one device that asked with a retry
/// receipt (whatsmeow `handleRetryReceipt`, Messenger case).
pub struct Resend<'a> {
    /// The retry receipt.
    pub receipt: &'a Node,
    pub id: &'a str,
    /// The message's original time (from the receipt).
    pub timestamp: i64,
    pub retry_count: u64,
    pub stanza_type: &'a str,
    pub media_type: Option<&'a str>,
    pub is_group: bool,
    pub prekey: bool,
    pub ciphertext: Vec<u8>,
    pub franking_tag: &'a [u8],
}

pub fn resend(r: Resend<'_>) -> Node {
    let mut node = Node::new("message");
    if let Some(from) = r.receipt.attrs.get("from") {
        node = node.attr("to", from.clone());
    }
    node = node
        .attr("type", r.stanza_type)
        .attr("id", r.id)
        .attr("t", r.timestamp.to_string());
    if !r.is_group {
        node = node.attr("device_fanout", "false");
    }
    for key in ["participant", "recipient", "edit"] {
        if let Some(v) = r.receipt.attrs.get(key) {
            node = node.attr(key, v.clone());
        }
    }
    let enc =
        enc_node(r.prekey, r.ciphertext, r.media_type).attr("count", r.retry_count.to_string());
    node.children(vec![
        enc,
        Node::new("franking").children(vec![
            Node::new("franking_tag").bytes(r.franking_tag.to_vec()),
        ]),
    ])
}

/// The `<message>` envelope around per-device ciphertexts (whatsmeow `prepareMessageNodeV3`).
pub struct Envelope<'a> {
    pub id: &'a str,
    pub to: &'a Jid,
    pub stanza_type: &'a str,
    pub edit: Option<&'a str>,
    pub hide_on_failure: bool,
    pub participants: Vec<Node>,
    pub franking_tag: &'a [u8],
    /// Random 16 bytes identifying the send for Meta's tracing.
    pub trace_id: [u8; 16],
    /// For groups: the message encrypted with our sender key, which every
    /// member decrypts, and the devices it went to (`phash`).
    pub group: Option<GroupPart<'a>>,
}

/// The part of a group message every member shares.
pub struct GroupPart<'a> {
    pub ciphertext: Vec<u8>,
    pub media_type: Option<&'a str>,
    pub phash: String,
}

pub fn message(e: Envelope<'_>) -> Node {
    let mut node = Node::new("message")
        .attr("id", e.id)
        .attr("type", e.stanza_type)
        .attr("to", e.to);
    if let Some(edit) = e.edit {
        node = node.attr("edit", edit);
    }
    if let Some(group) = &e.group {
        node = node.attr("phash", group.phash.as_str());
    }
    let mut content = vec![Node::new("participants").children(e.participants)];
    if e.hide_on_failure {
        content.push(Node::new("meta").attr("decrypt-fail", "hide"));
    }
    content.push(Node::new("franking").children(vec![
        Node::new("franking_tag").bytes(e.franking_tag.to_vec()),
    ]));
    content.push(
        Node::new("trace").children(vec![Node::new("request_id").bytes(e.trace_id.to_vec())]),
    );
    if let Some(group) = e.group {
        let mut enc = Node::new("enc").attr("v", "3").attr("type", "skmsg");
        if let Some(mt) = group.media_type {
            enc = enc.attr("mediatype", mt);
        }
        content.push(enc.bytes(group.ciphertext));
    }
    node.children(content)
}

/// Who sent an incoming message, and in which chat.
#[derive(Debug, Clone, PartialEq)]
pub struct MessageInfo {
    pub id: String,
    /// `fbid@msgr` for one-to-one chats, `id@g.us` for groups.
    pub chat: Jid,
    /// The sending device.
    pub sender: Jid,
    pub is_group: bool,
    pub from_me: bool,
    /// Unix seconds.
    pub timestamp: i64,
}

/// whatsmeow `parseMessageSource` + `parseMessageInfo`, for the Messenger cases.
pub fn parse_message_info(node: &Node, own_fbid: &str) -> Result<MessageInfo, StanzaError> {
    let Some(from) = node.attr_jid("from") else {
        return err("message without a sender");
    };
    let Some(id) = node.attr_str("id").filter(|s| !s.is_empty()) else {
        return err("message without an id");
    };
    let timestamp = node.attr_i64("t").unwrap_or_default();
    let info = if from.server == GROUP_SERVER {
        let Some(sender) = node.attr_jid("participant") else {
            return err("group message without a participant");
        };
        MessageInfo {
            from_me: sender.user == own_fbid,
            chat: from,
            sender,
            is_group: true,
            id: id.to_owned(),
            timestamp,
        }
    } else if from.user == own_fbid {
        // Our own message, sent from another of our devices.
        let chat = node
            .attr_jid("recipient")
            .unwrap_or_else(|| from.to_non_ad());
        MessageInfo {
            from_me: true,
            chat,
            sender: from,
            is_group: false,
            id: id.to_owned(),
            timestamp,
        }
    } else {
        MessageInfo {
            from_me: false,
            chat: from.to_non_ad(),
            sender: from,
            is_group: false,
            id: id.to_owned(),
            timestamp,
        }
    };
    Ok(info)
}

/// The response id a stanza answers, if it is a response at all:
/// `<iq type=result|error>`, or the `<ack class=message>` for something we sent.
pub fn response_id(node: &Node) -> Option<&str> {
    let is_response = match node.tag.as_str() {
        "iq" => matches!(node.attr_str("type"), Some("result" | "error")),
        "ack" => true,
        _ => false,
    };
    is_response.then(|| node.attr_str("id")).flatten()
}

/// Turn an `<iq type="error">` into a readable error.
pub fn iq_error(node: &Node) -> Option<String> {
    if node.attr_str("type") != Some("error") {
        return None;
    }
    let e = node.child("error");
    let code = e.and_then(|e| e.attr_str("code")).unwrap_or("?");
    let text = e.and_then(|e| e.attr_str("text")).unwrap_or("");
    Some(format!("server error {code} {text}").trim_end().to_owned())
}

/// A new message id in Messenger's style, as whatsmeow makes it for Messenger:
/// the time in milliseconds shifted left 22 bits, and 22 random bits, in decimal
/// (like "7539595842987876289"), the form Messenger's own apps use. Messages sent
/// with WhatsApp's "3EB0..." ids were accepted by the server but did not show
/// up in Messenger's apps.
pub fn new_message_id() -> String {
    const RANDOM_MASK: u64 = (1 << 22) - 1;
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let random = u64::from(rand::random::<u32>()) & RANDOM_MASK;
    ((millis << 22) | random).to_string()
}

/// Turn a value back into a JID if it is one (attributes may carry either).
pub fn value_jid(v: &Value) -> Option<Jid> {
    match v {
        Value::Jid(j) => Some(j.clone()),
        Value::Str(s) => s.parse().ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::e2ee::binary::{marshal, unmarshal};

    fn fb(user: &str, device: u16) -> Jid {
        let mut j = Jid::new(user, MESSENGER_SERVER);
        j.device = device;
        j
    }

    /// whatsmeow `handleGroupedReceipt`.
    #[test]
    fn grouped_receipts_name_each_reader() {
        let user = |jid: &str, t: &str| {
            Node::new("user")
                .attr("jid", jid.parse::<Jid>().unwrap())
                .attr("t", t)
        };
        let node = Node::new("receipt")
            .attr("from", "555@g.us".parse::<Jid>().unwrap())
            .attr("type", "read")
            .children(vec![Node::new("participants").attr("key", "77").children(
                vec![
                    user("200@msgr", "5"),
                    user("300@msgr", "6").attr("type", "played"),
                ],
            )]);
        let got = grouped_receipts(&node);
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].id.as_str(), got[0].read), ("77", true));
        assert_eq!(got[0].user.user, "200");
        assert_eq!(got[0].timestamp, Some(5));
    }

    #[test]
    fn ack_copies_routing_attributes() {
        let msg = Node::new("message")
            .attr("id", "M1")
            .attr("from", fb("100", 2))
            .attr("type", "text")
            .attr("participant", fb("200", 0));
        let a = ack(&msg, None);
        assert_eq!(a.attr_str("class"), Some("message"));
        assert_eq!(a.attr_str("id"), Some("M1"));
        assert_eq!(a.attr_jid("to"), Some(fb("100", 2)));
        assert_eq!(a.attr_jid("participant"), Some(fb("200", 0)));
        // Message acks leave the type out; receipt acks keep it.
        assert_eq!(a.attr_str("type"), None);
        let r = Node::new("receipt").attr("id", "R").attr("type", "read");
        assert_eq!(ack(&r, Some(487)).attr_str("type"), Some("read"));
        assert_eq!(ack(&r, Some(487)).attr_str("error"), Some("487"));
    }

    #[test]
    fn receipts() {
        let msg = Node::new("message")
            .attr("id", "M1")
            .attr("from", fb("100", 0));
        let r = delivery_receipt(&msg, false);
        assert_eq!(r.attr_str("type"), None);
        assert_eq!(r.attr_jid("to"), Some(fb("100", 0)));
        assert_eq!(
            delivery_receipt(&msg, true).attr_str("type"),
            Some("sender")
        );

        let ids = vec!["a".to_owned(), "b".to_owned(), "c".to_owned()];
        let read = read_receipt(&fb("100", 0), Some(&fb("100", 3)), &ids, 5).unwrap();
        assert_eq!(read.attr_str("id"), Some("a"));
        assert_eq!(
            read.attr_str("participant"),
            None,
            "not in one-to-one chats"
        );
        let items: Vec<_> = read
            .child("list")
            .unwrap()
            .get_children()
            .iter()
            .map(|n| n.attr_str("id").unwrap())
            .collect();
        assert_eq!(items, ["b", "c"]);
        let group = Jid::new("55", GROUP_SERVER);
        let read = read_receipt(&group, Some(&fb("100", 3)), &ids[..1], 5).unwrap();
        assert_eq!(read.attr_jid("participant"), Some(fb("100", 0)));
        assert!(read_receipt(&group, None, &[], 5).is_none());
    }

    #[test]
    fn prekey_upload_and_bundle_parsing() {
        let up = prekey_upload(
            "1",
            0x01020304,
            &[1; 32],
            &[(0x0a0b0c, [2; 32])],
            (7, &[3; 32], &[4; 64]),
        );
        // Survives the wire.
        let up = unmarshal(&marshal(&up)).unwrap();
        assert_eq!(
            up.child("registration").unwrap().content_bytes(),
            Some(&[1u8, 2, 3, 4][..])
        );
        assert_eq!(up.child("type").unwrap().content_bytes(), Some(&[5u8][..]));
        let key = &up.child("list").unwrap().get_children()[0];
        assert_eq!(
            key.child("id").unwrap().content_bytes(),
            Some(&[0x0a, 0x0b, 0x0c][..])
        );

        // Shape the server answers a fetch with.
        let user = |jid: Jid, with_key: bool| {
            let mut keys = vec![
                Node::new("identity").bytes(vec![9; 32]),
                Node::new("skey").children(vec![
                    Node::new("id").bytes(vec![0, 0, 7]),
                    Node::new("value").bytes(vec![3; 32]),
                    Node::new("signature").bytes(vec![4; 64]),
                ]),
            ];
            if with_key {
                keys.push(Node::new("key").children(vec![
                    Node::new("id").bytes(vec![0, 1, 0]),
                    Node::new("value").bytes(vec![2; 32]),
                ]));
            }
            Node::new("user").attr("jid", jid).children(vec![
                Node::new("registration").bytes(vec![0, 0, 1, 0]),
                Node::new("keys").children(keys),
            ])
        };
        let resp = Node::new("iq").children(vec![Node::new("list").children(vec![
                user(fb("100", 0), true),
                user(fb("100", 4), false),
                Node::new("user")
                    .attr("jid", fb("100", 5))
                    .children(vec![Node::new("error").attr("code", "404")]),
            ])]);
        let resp = unmarshal(&marshal(&resp)).unwrap();
        let bundles = parse_prekey_bundles(&resp).unwrap();
        let first = bundles[0].as_ref().unwrap();
        assert_eq!(first.jid, fb("100", 0));
        assert_eq!(first.registration_id, 256);
        assert_eq!(first.pre_key, Some((256, [2; 32])));
        assert_eq!(first.signed_pre_key, (7, [3; 32], [4; 64]));
        assert_eq!(bundles[1].as_ref().unwrap().pre_key, None);
        assert!(bundles[2].is_err());
        assert!(parse_prekey_bundles(&Node::new("iq")).is_err());
    }

    #[test]
    fn device_lists() {
        let resp = Node::new("iq").children(vec![Node::new("users").children(vec![
            Node::new("user").attr("jid", fb("100", 0)).children(vec![
                Node::new("devices").attr("dhash", "x").children(vec![
                    Node::new("device").attr("id", "0"),
                    Node::new("device").attr("id", "12"),
                ]),
            ]),
            Node::new("user").attr("jid", fb("200", 0)),
        ])]);
        let resp = unmarshal(&marshal(&resp)).unwrap();
        assert_eq!(
            parse_fb_devices(&resp).unwrap(),
            [fb("100", 0), fb("100", 12)]
        );
        let q = fb_devices_query("9", &[fb("100", 3)]);
        assert_eq!(q.attr_str("xmlns"), Some("fbid:devices"));
        assert_eq!(
            q.child_path(&["users", "user"]).unwrap().attr_jid("jid"),
            Some(fb("100", 0))
        );
    }

    #[test]
    fn group_members_and_group_envelope() {
        let q = group_info_query("7", &Jid::new("555", GROUP_SERVER));
        assert_eq!(q.attr_str("xmlns"), Some("w:g2"));
        assert_eq!(q.attr_jid("to"), Some(Jid::new("555", GROUP_SERVER)));
        assert_eq!(
            q.child("query").unwrap().attr_str("request"),
            Some("interactive")
        );

        let resp =
            Node::new("iq").children(vec![Node::new("group").attr("id", "555").children(vec![
            Node::new("participant").attr("jid", fb("100", 0)).attr("type", "admin"),
            Node::new("participant").attr("jid", fb("200", 0)),
            Node::new("description"),
        ])]);
        let resp = unmarshal(&marshal(&resp)).unwrap();
        assert_eq!(
            parse_group_members(&resp).unwrap(),
            [fb("100", 0), fb("200", 0)]
        );
        assert!(parse_group_members(&Node::new("iq")).is_err());

        let to = Jid::new("555", GROUP_SERVER);
        let node = message(Envelope {
            id: "3EB0Y",
            to: &to,
            stanza_type: "media",
            edit: None,
            hide_on_failure: false,
            participants: vec![encrypted_for(&fb("100", 2), false, vec![1], None, false)],
            franking_tag: &[7; 32],
            trace_id: [1; 16],
            group: Some(GroupPart {
                ciphertext: vec![9, 9],
                media_type: Some("image"),
                phash: "2:abc".into(),
            }),
        });
        let node = unmarshal(&marshal(&node)).unwrap();
        assert_eq!(node.attr_str("phash"), Some("2:abc"));
        // The shared ciphertext comes last, after the per-device key handouts.
        let last = node.get_children().last().unwrap();
        assert_eq!(last.tag, "enc");
        assert_eq!(last.attr_str("type"), Some("skmsg"));
        assert_eq!(last.attr_str("mediatype"), Some("image"));
        assert_eq!(last.content_bytes(), Some(&[9u8, 9][..]));
        let handout = node.child_path(&["participants", "to", "enc"]).unwrap();
        assert_eq!(handout.attr_str("mediatype"), None);
    }

    /// A retry receipt as a device sends it: its keys inside `<keys>`.
    fn retry_receipt(from: Jid, participant: Option<Jid>, with_keys: bool) -> Node {
        let mut r = Node::new("receipt")
            .attr("from", from)
            .attr("id", "3EB0RETRY")
            .attr("type", "retry");
        if let Some(p) = participant {
            r = r.attr("participant", p);
        }
        let mut children = vec![
            Node::new("retry")
                .attr("count", "2")
                .attr("id", "3EB0RETRY")
                .attr("t", "1700000000")
                .attr("v", "1"),
        ];
        if with_keys {
            children.push(Node::new("registration").bytes(vec![0, 0, 1, 2]));
            children.push(Node::new("keys").children(vec![
                Node::new("type").bytes(vec![5]),
                Node::new("identity").bytes(vec![1; 32]),
                Node::new("key").children(vec![
                    Node::new("id").bytes(vec![0, 0, 7]),
                    Node::new("value").bytes(vec![2; 32]),
                ]),
                Node::new("skey").children(vec![
                    Node::new("id").bytes(vec![0, 0, 1]),
                    Node::new("value").bytes(vec![3; 32]),
                    Node::new("signature").bytes(vec![4; 64]),
                ]),
            ]));
        }
        unmarshal(&marshal(&r.children(children))).unwrap()
    }

    #[test]
    fn retry_receipts_carry_the_devices_new_keys() {
        let r = retry_receipt(fb("100", 3), None, true);
        let b = parse_bundle(&r, fb("100", 3)).unwrap();
        assert_eq!(b.registration_id, 258);
        assert_eq!(b.identity, [1; 32]);
        assert_eq!(b.pre_key, Some((7, [2; 32])));
        assert_eq!(b.signed_pre_key, (1, [3; 32], [4; 64]));
        assert!(parse_bundle(&retry_receipt(fb("100", 3), None, false), fb("100", 3)).is_err());
    }

    #[test]
    fn a_resent_message_goes_to_the_asking_device_only() {
        // One-to-one: back to the device, which takes no other devices' copies.
        let r = retry_receipt(fb("100", 3), None, false);
        let node = resend(Resend {
            receipt: &r,
            id: "3EB0RETRY",
            timestamp: 1_700_000_000,
            retry_count: 2,
            stanza_type: "text",
            media_type: None,
            is_group: false,
            prekey: true,
            ciphertext: vec![9],
            franking_tag: &[7; 32],
        });
        let node = unmarshal(&marshal(&node)).unwrap();
        assert_eq!(node.attr_jid("to"), Some(fb("100", 3)));
        assert_eq!(node.attr_str("id"), Some("3EB0RETRY"));
        assert_eq!(node.attr_str("t"), Some("1700000000"));
        assert_eq!(node.attr_str("device_fanout"), Some("false"));
        let enc = node.child("enc").unwrap();
        assert_eq!(enc.attr_str("type"), Some("pkmsg"));
        assert_eq!(enc.attr_str("count"), Some("2"));
        assert_eq!(enc.attr_str("v"), Some("3"));
        assert!(node.child_path(&["franking", "franking_tag"]).is_some());

        // Group: to the group, for the member device that asked.
        let group = Jid::new("555", GROUP_SERVER);
        let r = retry_receipt(group.clone(), Some(fb("200", 4)), false);
        let node = resend(Resend {
            receipt: &r,
            id: "3EB0RETRY",
            timestamp: 1,
            retry_count: 1,
            stanza_type: "media",
            media_type: Some("image"),
            is_group: true,
            prekey: false,
            ciphertext: vec![9],
            franking_tag: &[7; 32],
        });
        let node = unmarshal(&marshal(&node)).unwrap();
        assert_eq!(node.attr_jid("to"), Some(group));
        assert_eq!(node.attr_jid("participant"), Some(fb("200", 4)));
        assert_eq!(node.attr_str("device_fanout"), None);
        assert_eq!(
            node.child("enc").unwrap().attr_str("mediatype"),
            Some("image")
        );
    }

    #[test]
    fn participant_hash_is_order_independent() {
        let a = participant_hash(&[fb("1", 0), fb("2", 3)]);
        let b = participant_hash(&[fb("2", 3), fb("1", 0)]);
        assert_eq!(a, b);
        assert!(a.starts_with("2:"));
        assert_eq!(a.len(), 2 + 8);
    }

    #[test]
    fn message_envelope() {
        let to = fb("100", 0);
        let node = message(Envelope {
            id: "3EB0X",
            to: &to,
            stanza_type: "reaction",
            edit: None,
            hide_on_failure: true,
            participants: vec![encrypted_for(&fb("100", 2), true, vec![1, 2], None, true)],
            franking_tag: &[7; 32],
            trace_id: [1; 16],
            group: None,
        });
        let node = unmarshal(&marshal(&node)).unwrap();
        assert_eq!(node.attr_str("phash"), None);
        let enc = node.child_path(&["participants", "to", "enc"]).unwrap();
        assert_eq!(enc.attr_str("type"), Some("pkmsg"));
        assert_eq!(enc.attr_str("v"), Some("3"));
        assert_eq!(enc.attr_str("decrypt-fail"), Some("hide"));
        assert_eq!(
            node.child("meta").unwrap().attr_str("decrypt-fail"),
            Some("hide")
        );
        assert_eq!(
            node.child_path(&["franking", "franking_tag"])
                .unwrap()
                .content_bytes(),
            Some(&[7u8; 32][..])
        );
    }

    #[test]
    fn message_sources() {
        let dm = Node::new("message")
            .attr("id", "A")
            .attr("from", fb("200", 3))
            .attr("t", "1700000000");
        let info = parse_message_info(&dm, "100").unwrap();
        assert_eq!(
            (info.chat.clone(), info.from_me, info.is_group),
            (fb("200", 0), false, false)
        );
        assert_eq!(info.timestamp, 1_700_000_000);

        let mine = Node::new("message")
            .attr("id", "B")
            .attr("from", fb("100", 5))
            .attr("recipient", fb("200", 0));
        let info = parse_message_info(&mine, "100").unwrap();
        assert_eq!((info.chat, info.from_me), (fb("200", 0), true));

        let group = Node::new("message")
            .attr("id", "C")
            .attr("from", Jid::new("55", GROUP_SERVER))
            .attr("participant", fb("200", 1));
        let info = parse_message_info(&group, "100").unwrap();
        assert!(info.is_group && !info.from_me);
        assert_eq!(info.sender, fb("200", 1));

        let no_participant = Node::new("message")
            .attr("id", "D")
            .attr("from", Jid::new("55", GROUP_SERVER));
        assert!(parse_message_info(&no_participant, "100").is_err());
    }

    #[test]
    fn responses_and_errors() {
        let ok = Node::new("iq").attr("id", "5").attr("type", "result");
        assert_eq!(response_id(&ok), Some("5"));
        assert_eq!(
            response_id(&Node::new("iq").attr("id", "6").attr("type", "get")),
            None
        );
        let bad = Node::new("iq")
            .attr("id", "7")
            .attr("type", "error")
            .children(vec![
                Node::new("error")
                    .attr("code", "401")
                    .attr("text", "not-authorized"),
            ]);
        assert_eq!(iq_error(&bad).unwrap(), "server error 401 not-authorized");
        let ping = Node::new("iq")
            .attr("id", "p")
            .attr("type", "get")
            .attr("from", server_jid());
        let pong = iq_result(&ping);
        assert_eq!(
            (pong.attr_str("id"), pong.attr_jid("to")),
            (Some("p"), Some(server_jid()))
        );
    }

    #[test]
    fn message_ids_are_in_messengers_style() {
        let before = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        let id = new_message_id();
        let n: u64 = id.parse().expect("a decimal number");
        assert!(n >> 22 >= before && n >> 22 <= before + 60_000, "{id}");
        // Two ids made in the same millisecond still differ (22 random bits).
        assert_ne!(new_message_id(), new_message_id());
        // The shape of an id the phone app sent in the log.
        assert_eq!(id.len(), "7539595842987876289".len());
    }

    #[test]
    fn chat_states_go_out_and_come_back() {
        let chat = Jid::new("123", MESSENGER_SERVER);
        let out = chat_state(&chat, true);
        assert_eq!(out.tag, "chatstate");
        assert_eq!(out.attr_jid("to"), Some(chat.clone()));
        assert_eq!(out.get_children()[0].tag, "composing");
        assert_eq!(chat_state(&chat, false).get_children()[0].tag, "paused");

        // One-to-one: `from` is the sender's device; the chat has no device.
        let device = Jid::new_ad("123", 0, 7);
        let incoming = Node::new("chatstate")
            .attr("from", &device)
            .children(vec![Node::new("composing").attr("media", "audio")]);
        let s = parse_chat_state(&incoming).unwrap();
        assert_eq!(s.chat, device.to_non_ad());
        assert_eq!(s.sender, device);
        assert!(s.composing && s.audio);

        // A group names who types.
        let group = Jid::new("987", GROUP_SERVER);
        let who = Jid::new("55", MESSENGER_SERVER);
        let incoming = Node::new("chatstate")
            .attr("from", &group)
            .attr("participant", &who)
            .children(vec![Node::new("paused")]);
        let s = parse_chat_state(&incoming).unwrap();
        assert_eq!((s.chat, s.sender, s.composing), (group.clone(), who, false));

        // No participant in a group, or an unknown state: nothing.
        let bad = Node::new("chatstate")
            .attr("from", &group)
            .children(vec![Node::new("paused")]);
        assert_eq!(parse_chat_state(&bad), None);
        let odd = Node::new("chatstate")
            .attr("from", &device)
            .children(vec![Node::new("dancing")]);
        assert_eq!(parse_chat_state(&odd), None);
    }
}
