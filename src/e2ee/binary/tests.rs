//! Codec tests. Expected bytes are worked out by hand from whatsmeow's encoder, so a bug
//! shared by our encoder and decoder still shows up.

use std::io::Write as _;

use super::tokens::*;
use super::*;

fn round_trip(node: &Node) -> Vec<u8> {
    let frame = marshal(node);
    let decoded = unmarshal(&frame).unwrap_or_else(|e| panic!("decode {node:?}: {e}"));
    assert_eq!(&decoded, node, "round trip of {frame:?}");
    frame
}

fn jid_attr(jid: Jid) -> Node {
    Node::new("iq").attr("to", jid)
}

fn fb_jid(user: &str, device: u16) -> Jid {
    Jid {
        device,
        ..Jid::new(user, MESSENGER_SERVER)
    }
}

fn zlib(data: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

/// Deterministic xorshift, enough to throw junk at the decoder.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

// --- Hand-computed bytes -------------------------------------------------------------------

#[test]
fn bytes_iq_get() {
    let node = Node::new("iq").attr("id", "1").attr("type", "get");
    // LIST_8 of 5 (tag + 2 pairs), "iq", "id", "1", "type", "get": all single-byte tokens.
    assert_eq!(round_trip(&node), [0, LIST_8, 5, 25, 8, 85, 4, 41]);
}

#[test]
fn bytes_ad_jid() {
    let node = Node::new("message").attr("to", Jid::new_ad("1234", 0, 2));
    // AD_JID, agent 0, device 2, then "1234" as NIBBLE_8: 2 bytes, even length.
    let expected = [
        0, LIST_8, 3, 19, 17, AD_JID, 0, 2, NIBBLE_8, 0x02, 0x12, 0x34,
    ];
    assert_eq!(round_trip(&node), expected);
}

#[test]
fn bytes_lid_ad_jid() {
    let node = jid_attr(Jid::new_ad("456", LID_DOMAIN, 2));
    // Agent 1 selects the lid server; "456" is odd: 2 bytes | 0x80, last nibble 15.
    let expected = [
        0, LIST_8, 3, 25, 17, AD_JID, 1, 2, NIBBLE_8, 0x82, 0x45, 0x6f,
    ];
    assert_eq!(round_trip(&node), expected);
}

#[test]
fn bytes_fb_jid() {
    let node = Node::new("receipt").attr("to", fb_jid("100012345", 3));
    // FB_JID, user "100012345" (9 digits: 5 bytes | 0x80), device as u16 BE, "msgr" token.
    let expected = [
        0, LIST_8, 3, 7, 17, FB_JID, NIBBLE_8, 0x85, 0x10, 0x00, 0x12, 0x34, 0x5f, 0x00, 0x03, 204,
    ];
    assert_eq!(round_trip(&node), expected);
}

#[test]
fn bytes_interop_jid() {
    let jid = Jid {
        device: 1,
        integrator: 9,
        ..Jid::new("5551234567", INTEROP_SERVER)
    };
    let mut expected = vec![0, LIST_8, 3, 25, 17, INTEROP_JID, NIBBLE_8, 0x05];
    expected.extend([0x55, 0x51, 0x23, 0x45, 0x67, 0x00, 0x01, 0x00, 0x09]);
    // "interop" is no token: raw BINARY_8.
    expected.extend([BINARY_8, 7]);
    expected.extend(b"interop");
    assert_eq!(round_trip(&jid_attr(jid)), expected);
}

#[test]
fn bytes_enc_with_content() {
    let node = Node::new("enc")
        .attr("v", "2")
        .attr("type", "pkmsg")
        .bytes([1, 2, 3]);
    // Size 6: tag, 2 pairs, content. Keys go out sorted: type, v.
    let expected = [0, LIST_8, 6, 29, 4, 83, 81, 69, BINARY_8, 3, 1, 2, 3];
    assert_eq!(round_trip(&node), expected);
}

#[test]
fn bytes_mixed_strings() {
    let node = Node::new("iq")
        .attr("xmlns", "w:p")
        .attr("type", "read-self")
        .attr("to", Jid::new("", DEFAULT_USER_SERVER))
        .attr("hash", "DEADBEEF");
    let expected = [
        0,
        LIST_8,
        9,
        25, // <iq, 4 pairs
        95,
        HEX_8,
        4,
        0xde,
        0xad,
        0xbe,
        0xef, // hash="DEADBEEF"
        17,
        JID_PAIR,
        LIST_EMPTY,
        3, // to=@s.whatsapp.net
        4,
        DICTIONARY_0,
        0, // type="read-self", dictionary 0 index 0
        22,
        87, // xmlns="w:p"
    ];
    assert_eq!(round_trip(&node), expected);
}

#[test]
fn bytes_children_and_lists() {
    let node = Node::new("iq").children(vec![Node::new("ping"), Node::new("x")]);
    let expected = [
        0, LIST_8, 2, 25, // <iq> with content
        LIST_8, 2, // two children
        LIST_8, 1, 86, // <ping/>
        LIST_8, 1, BINARY_8, 1, b'x', // <x/>
    ];
    assert_eq!(round_trip(&node), expected);
}

#[test]
fn bytes_special_cases() {
    // whatsmeow writes a node tagged "0" as an empty list, whatever it holds.
    assert_eq!(
        marshal(&Node::new("0").attr("id", "1")),
        [0, LIST_8, LIST_EMPTY]
    );
    // Empty string attributes are left out.
    assert_eq!(marshal(&Node::new("iq").attr("id", "")), [0, LIST_8, 1, 25]);
    // The empty string itself is a zero-length NIBBLE_8, so an empty JID is still sent.
    assert_eq!(
        round_trip(&jid_attr(Jid::default())),
        [0, LIST_8, 3, 25, 17, JID_PAIR, LIST_EMPTY, NIBBLE_8, 0]
    );
    // Double-byte tokens win over packing, even for numbers.
    assert_eq!(
        round_trip(&Node::new("iq").attr("id", "1724").attr("t", "9")),
        [0, LIST_8, 5, 25, 8, DICTIONARY_3, 0, 26, DICTIONARY_1, 5]
    );
    // '-' and '.' pack as nibbles 10 and 11.
    assert_eq!(
        round_trip(&Node::new("iq").attr("id", "1.5-2")),
        [0, LIST_8, 3, 25, 8, NIBBLE_8, 0x83, 0x1b, 0x5a, 0x2f]
    );
}

#[test]
fn bytes_length_classes() {
    let cases: [(usize, &[u8]); 5] = [
        (0, &[BINARY_8, 0]),
        (255, &[BINARY_8, 255]),
        (256, &[BINARY_20, 0x00, 0x01, 0x00]),
        ((1 << 20) - 1, &[BINARY_20, 0x0f, 0xff, 0xff]),
        (1 << 20, &[BINARY_32, 0x00, 0x10, 0x00, 0x00]),
    ];
    for (len, header) in cases {
        let data: Vec<u8> = (0..len).map(|i| (i * 7) as u8).collect();
        let node = Node::new("iq").bytes(data.clone());
        let frame = round_trip(&node);
        assert_eq!(&frame[..4], [0, LIST_8, 2, 25], "len {len}");
        assert_eq!(&frame[4..4 + header.len()], header, "len {len}");
        assert_eq!(&frame[4 + header.len()..], data, "len {len}");
    }
}

#[test]
fn bytes_list_16() {
    let children = vec![Node::new("ping"); 300];
    let frame = round_trip(&Node::new("iq").children(children));
    assert_eq!(&frame[..7], [0, LIST_8, 2, 25, LIST_16, 0x01, 0x2c]);
}

// --- Round trips ---------------------------------------------------------------------------

#[test]
fn round_trip_strings() {
    let long_digits = "1".repeat(PACKED_MAX);
    let too_long_digits = "2".repeat(PACKED_MAX + 1);
    let node = Node::new("message")
        .attr("id", "3EB0C431C26A1916E07E") // hex, even
        .attr("t", 1_734_000_000_i64) // nibble, even
        .attr("count", 12_345_u32) // nibble, odd
        .attr("edit", "ABC") // hex, odd
        .attr("phash", "2:47DEQpj8") // double-byte token
        .attr("participant", "hello world") // raw
        .attr("notify", "Zoë 🎉") // raw UTF-8
        .attr("long", long_digits.as_str()) // packed at the limit
        .attr("longer", too_long_digits.as_str()) // past the limit: raw
        .attr("lower", "deadbeef") // lowercase isn't hex: raw
        .attr("neg", -42_i32)
        .attr("small", 7_u16)
        .attr("big", u64::MAX)
        .attr("yes", true)
        .attr("no", false);
    let frame = round_trip(&node);
    let decoded = unmarshal(&frame).unwrap();
    assert_eq!(decoded.attr_i64("t"), Some(1_734_000_000));
    assert_eq!(decoded.attr_u64("big"), Some(u64::MAX));
    assert_eq!(decoded.attr_i64("neg"), Some(-42));
    assert_eq!(decoded.attr_bool("yes"), Some(true));
    assert_eq!(decoded.attr_bool("no"), Some(false));
}

#[test]
fn round_trip_jids() {
    let jids = [
        Jid::new("123", DEFAULT_USER_SERVER),
        Jid::new("", DEFAULT_USER_SERVER),
        Jid::new("120363012345678901", GROUP_SERVER),
        Jid::new("status", BROADCAST_SERVER),
        Jid::new("120363012345678901", NEWSLETTER_SERVER),
        Jid::new("867051314767696", BOT_SERVER),
        Jid::new("0", LEGACY_USER_SERVER),
        Jid::new("456", HIDDEN_USER_SERVER),
        Jid::new_ad("123", 0, 5),
        Jid::new_ad("456", LID_DOMAIN, 2),
        Jid::new_ad("789", HOSTED_DOMAIN, 0),
        Jid::new_ad("789", HOSTED_LID_DOMAIN, 3),
        fb_jid("100012345", 3),
        fb_jid("100012345", 0),
        fb_jid("100012345", 65535),
        Jid {
            device: 1,
            integrator: 9,
            ..Jid::new("5551234567", INTEROP_SERVER)
        },
    ];
    for jid in jids {
        round_trip(&jid_attr(jid.clone()));
        round_trip(
            &Node::new("user")
                .attr("jid", &jid)
                .attr("lid", jid.to_string()),
        );
    }
}

#[test]
fn round_trip_nested() {
    let node = Node::new("iq")
        .attr("id", "abc.123")
        .attr("to", Jid::new("", DEFAULT_USER_SERVER))
        .attr("type", "get")
        .attr("xmlns", "usync")
        .children(vec![
            Node::new("usync")
                .attr("sid", "1734000000-1")
                .children(vec![Node::new("list").children(vec![
                    Node::new("user").attr("jid", Jid::new("123", DEFAULT_USER_SERVER)),
                    Node::new("user").attr("jid", fb_jid("100012345", 0)),
                ])]),
            Node::new("enc").bytes(vec![0xff; 300]),
            Node::new("empty").bytes(Vec::new()),
        ]);
    round_trip(&node);
}

#[test]
fn round_trip_big_binary() {
    let data: Vec<u8> = (0..(3 << 20)).map(|i: u32| (i % 251) as u8).collect();
    round_trip(&Node::new("enc").attr("type", "msg").bytes(data));
}

#[test]
fn empty_children_decode_as_no_content() {
    // whatsmeow sends an empty child list as LIST_EMPTY, which reads back as no content.
    let frame = marshal(&Node::new("iq").children(Vec::new()));
    assert_eq!(frame, [0, LIST_8, 2, 25, LIST_EMPTY]);
    assert_eq!(unmarshal(&frame).unwrap(), Node::new("iq"));
    // An explicit zero-size LIST_8 is an empty child list.
    let node = unmarshal(&[0, LIST_8, 2, 25, LIST_8, 0]).unwrap();
    assert_eq!(node.content, Content::Nodes(Vec::new()));
}

#[test]
fn non_byte_content_decodes_as_text() {
    let node = unmarshal(&[0, LIST_8, 2, 25, 41]).unwrap();
    assert_eq!(node.content_bytes(), Some(&b"get"[..]));
    let node = unmarshal(&[0, LIST_8, 2, 25, NIBBLE_8, 0x81, 0x7f]).unwrap();
    assert_eq!(node.content_bytes(), Some(&b"7"[..]));
    // We never pack ':', but the server may (nibble 12).
    let node = unmarshal(&[0, LIST_8, 2, 25, NIBBLE_8, 2, 0x12, 0xc3]).unwrap();
    assert_eq!(node.content_bytes(), Some(&b"12:3"[..]));
    let node = unmarshal(&[0, LIST_8, 2, 25, JID_PAIR, NIBBLE_8, 1, 0x12, 3]).unwrap();
    assert_eq!(node.content_bytes(), Some(&b"12@s.whatsapp.net"[..]));
}

#[test]
fn zlib_frames() {
    let node = Node::new("message")
        .attr("from", fb_jid("100012345", 2))
        .attr("type", "text")
        .children(vec![Node::new("enc").bytes(vec![42; 2000])]);
    let plain = marshal(&node);
    for flag in [0x02, 0x03, 0x06] {
        let mut frame = vec![flag];
        frame.extend(zlib(&plain[1..]));
        assert_eq!(unmarshal(&frame).unwrap(), node, "flag {flag:#x}");
    }
    // Without the flag the payload is taken as is.
    assert_eq!(unpack(&plain).unwrap().as_ref(), &plain[1..]);
}

#[test]
fn zlib_errors() {
    let mut frame = vec![0x02];
    frame.extend(zlib(&marshal(&Node::new("iq"))[1..]));
    for cut in 1..frame.len() {
        assert!(unmarshal(&frame[..cut]).is_err(), "cut at {cut}");
    }
    assert!(matches!(
        unmarshal(&[0x02, 1, 2, 3, 4]),
        Err(Error::Decompress(_))
    ));
    // Same check as MAX_INFLATED_LEN, at a size a debug build inflates quickly.
    let bomb = zlib(&[0; 4097]);
    assert!(matches!(super::inflate(&bomb, 4096), Err(Error::TooLarge)));
    assert_eq!(super::inflate(&bomb[..], 4097).unwrap().len(), 4097);
}

// --- Malformed input -------------------------------------------------------------------------

#[test]
fn malformed_inputs_are_errors() {
    let cases: &[(&[u8], &str)] = &[
        (&[], "empty frame"),
        (&[0], "no node"),
        (&[0, 5, 1, 25], "bad list tag"),
        (&[0, LIST_8, 0, 25], "list size 0"),
        (&[0, LIST_EMPTY, 25], "empty list node"),
        (&[0, LIST_8, 1, 240], "unassigned token"),
        (&[0, LIST_8, 1, 236 + 4], "unassigned dictionary tag"),
        (&[0, LIST_8, 1, BINARY_8, 0], "empty tag"),
        (&[0, LIST_8, 1, BINARY_8, 1, 0xff], "tag not UTF-8"),
        (&[0, LIST_8, 1, JID_PAIR, 0, 3], "JID as tag"),
        (&[0, LIST_8, 3, 25, JID_PAIR, 0, 3, 41], "JID as key"),
        (&[0, LIST_8, 3, 25, LIST_EMPTY, 41], "no key"),
        (
            &[0, LIST_8, 3, 25, 8, LIST_8, 1, LIST_8, 1, 25],
            "list as value",
        ),
        (
            &[0, LIST_8, 1, NIBBLE_8, 0x80],
            "odd packed string without bytes",
        ),
        (&[0, LIST_8, 1, NIBBLE_8, 0x01, 0xd1], "nibble 13"),
        (
            &[0, LIST_8, 3, 25, 17, JID_PAIR, 0, 0],
            "JID without server",
        ),
        (
            &[0, LIST_8, 3, 25, 17, JID_PAIR, JID_PAIR, 0, 3, 3],
            "JID as JID user",
        ),
        (
            &[0, LIST_8, 3, 25, 17, AD_JID, 0, 1, 0],
            "AD JID without user",
        ),
        (
            &[0, LIST_8, 3, 25, 17, FB_JID, 25, 0, 1, 3],
            "FB JID on another server",
        ),
        (
            &[0, LIST_8, 3, 25, 17, FB_JID, 25, 0, 1, 0],
            "FB JID without server",
        ),
        (
            &[0, LIST_8, 3, 25, 17, INTEROP_JID, 25, 0, 1, 0, 1, 204],
            "interop JID on msgr",
        ),
        (
            &[0, LIST_8, 2, 25, BINARY_32, 0xff, 0xff, 0xff, 0xff],
            "4 GiB content",
        ),
        (
            &[0, LIST_8, 2, 25, BINARY_20, 0xff, 0xff, 0xff, 1, 2],
            "1 MiB content",
        ),
        (
            &[0, LIST_8, 2, 25, LIST_16, 0xff, 0xff],
            "65535 children, none sent",
        ),
        (&[0, LIST_16, 0xff, 0xff, 25], "65535 attributes, none sent"),
        (&[0, LIST_8, 1, 25, 0], "leftover byte"),
        (&[0, LIST_8, 1, 25, LIST_8, 1, 25], "two nodes"),
    ];
    for (input, what) in cases {
        let result = unmarshal(input);
        assert!(result.is_err(), "{what}: {result:?}");
    }
    assert!(matches!(unmarshal(&[]), Err(Error::EmptyFrame)));
    assert!(matches!(
        unmarshal(&[0, LIST_8, 1, 240]),
        Err(Error::InvalidToken { tag: 240, .. })
    ));
    assert!(matches!(
        unmarshal(&[0, LIST_8, 1, 25, 0]),
        Err(Error::LeftoverBytes(1))
    ));
    assert!(matches!(
        unmarshal(&[0, LIST_8, 1, NIBBLE_8, 0x80]),
        Err(Error::InvalidPacked { .. })
    ));
}

#[test]
fn truncated_frames_are_errors() {
    let node = Node::new("message")
        .attr("from", fb_jid("100012345", 2))
        .attr("participant", Jid::new_ad("456", LID_DOMAIN, 1))
        .attr("id", "3EB0C431C26A1916E07E")
        .children(vec![
            Node::new("enc").attr("v", "2").bytes(vec![7; 300]),
            Node::new("to").attr(
                "jid",
                Jid {
                    device: 1,
                    integrator: 2,
                    ..Jid::new("1", INTEROP_SERVER)
                },
            ),
        ]);
    let frame = round_trip(&node);
    for cut in 0..frame.len() {
        assert!(unmarshal(&frame[..cut]).is_err(), "cut at {cut}");
    }
}

#[test]
fn deep_nesting_is_an_error() {
    // Nested lists: <iq><iq><iq>...
    let mut nested = vec![0];
    for _ in 0..100_000 {
        nested.extend([LIST_8, 2, 25, LIST_8, 1]);
    }
    assert!(matches!(unmarshal(&nested), Err(Error::TooDeep)));
    // JIDs whose user is a JID, whose user is a JID...
    let mut jids = vec![0, LIST_8, 3, 25, 17];
    jids.extend(std::iter::repeat_n(JID_PAIR, 1_000_000));
    assert!(matches!(unmarshal(&jids), Err(Error::TooDeep)));
    // Nesting just under the limit is fine.
    let mut node = Node::new("ping");
    for _ in 0..MAX_DEPTH - 1 {
        node = Node::new("iq").children(vec![node]);
    }
    round_trip(&node);
}

#[test]
fn junk_never_panics() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let valid = marshal(
        &Node::new("message")
            .attr("to", fb_jid("100012345", 3))
            .attr("type", "text")
            .children(vec![Node::new("enc").bytes(vec![1; 20])]),
    );
    for _ in 0..20_000 {
        let len = (rng.next() % 48) as usize;
        let junk: Vec<u8> = (0..len)
            .map(|i| match (i, rng.next() % 4) {
                (0, _) => 0,
                // Lean on tag bytes so the decoder gets past the first byte or two.
                (_, 0) => 236 + (rng.next() % 20) as u8,
                _ => rng.next() as u8,
            })
            .collect();
        let _ = unmarshal(&junk);
        let mut mutated = valid.clone();
        for _ in 0..1 + rng.next() % 3 {
            let at = 1 + (rng.next() as usize) % (mutated.len() - 1);
            mutated[at] = rng.next() as u8;
        }
        let _ = unmarshal(&mutated);
    }
}

// --- Node helpers and the XML view -----------------------------------------------------------

#[test]
fn node_helpers() {
    let node = Node::new("iq")
        .attr("id", "7")
        .attr("count", "-3")
        .attr("ok", "t")
        .attr("from", fb_jid("1000", 1))
        .attr("to", "123@s.whatsapp.net")
        .attr("bad", "x.y.z@g.us")
        .children(vec![
            Node::new("list").children(vec![Node::new("item").attr("n", "1")]),
            Node::new("item").attr("n", "2"),
            Node::new("item").attr("n", "3").bytes(b"data".to_vec()),
        ]);
    assert_eq!(node.get_children().len(), 3);
    assert_eq!(node.child("item").and_then(|n| n.attr_str("n")), Some("2"));
    assert_eq!(
        node.child_path(&["list", "item"])
            .and_then(|n| n.attr_str("n")),
        Some("1")
    );
    assert!(node.child_path(&["list", "nope"]).is_none());
    assert_eq!(node.child_path(&[]), Some(&node));
    let ns: Vec<_> = node
        .children_by_tag("item")
        .filter_map(|n| n.attr_str("n"))
        .collect();
    assert_eq!(ns, ["2", "3"]);
    assert_eq!(
        node.children_by_tag("item").last().unwrap().content_bytes(),
        Some(&b"data"[..])
    );
    assert!(node.content_bytes().is_none());
    assert!(Node::new("x").get_children().is_empty());

    assert_eq!(node.attr_u64("id"), Some(7));
    assert_eq!(node.attr_u64("count"), None);
    assert_eq!(node.attr_i64("count"), Some(-3));
    assert_eq!(node.attr_bool("ok"), Some(true));
    assert_eq!(node.attr_bool("id"), None);
    assert_eq!(node.attr_str("from"), None);
    assert_eq!(node.attr_jid("from"), Some(fb_jid("1000", 1)));
    assert_eq!(
        node.attr_jid("to"),
        Some(Jid::new("123", DEFAULT_USER_SERVER))
    );
    assert_eq!(node.attr_jid("bad"), None);
    assert_eq!(node.attr_jid("missing"), None);
}

#[test]
fn attr_getter_collects_errors() {
    let node = Node::new("message")
        .attr("id", "abc")
        .attr("t", "1734000000")
        .attr("from", fb_jid("1000", 1))
        .attr("offline", "1")
        .attr("count", "x");
    let mut ag = node.attr_getter();
    assert_eq!(ag.string("id"), "abc");
    assert_eq!(ag.jid("from"), fb_jid("1000", 1));
    assert_eq!(
        ag.unix_time("t").map(|t| t.timestamp()),
        Some(1_734_000_000)
    );
    assert!(ag.optional_bool("offline"));
    assert_eq!(ag.optional_string("edit"), "");
    assert_eq!(ag.optional_jid("participant"), None);
    assert!(ag.ok());

    assert_eq!(ag.string("from"), "");
    assert_eq!(ag.jid("id"), Jid::default());
    assert_eq!(ag.u64("count"), 0);
    assert_eq!(ag.i64("missing"), 0);
    let errors = ag.error().unwrap_err();
    assert_eq!(
        errors.0,
        [
            AttrError::NotString("from".into()),
            AttrError::NotJid("id".into()),
            AttrError::Uint("count".into()),
            AttrError::Missing("missing".into()),
        ]
    );
    assert_eq!(
        errors.to_string(),
        "[expected attribute 'from' to be string, but was JID \
         expected attribute 'id' to be JID, but was string \
         failed to parse uint in attribute 'count' \
         didn't find required attribute 'missing']"
    );
}

#[test]
fn xml_view() {
    assert_eq!(
        Node::new("iq").attr("type", "get").attr("id", "1").to_xml(),
        r#"<iq id="1" type="get"/>"#
    );
    let node = Node::new("message")
        .attr("to", fb_jid("100012345", 3))
        .children(vec![
            Node::new("enc")
                .attr("v", "2")
                .bytes(b"hello world".to_vec()),
            Node::new("body").bytes(vec![1, 2, 0xab]),
            Node::new("big").bytes(vec![0; 129]),
            Node::new("hex").bytes(vec![0xff; 128]),
            Node::new("line").bytes(b"a\nb".to_vec()),
            Node::new("empty").bytes(Vec::new()),
            Node::new("none").children(Vec::new()),
        ]);
    assert_eq!(
        node.to_string(),
        format!(
            r#"<message to="100012345:3@msgr"><enc v="2">hello world</enc><body>0102ab</body><big><!-- 129 bytes --></big><hex>{}</hex><line>610a62</line><empty></empty><none/></message>"#,
            "ff".repeat(128)
        )
    );
}

#[test]
fn xml_view_sorts_and_redacts() {
    // whatsmeow sorts `key="value"` strings: '-' sorts before '='.
    assert_eq!(
        Node::new("x").attr("a", "1").attr("a-b", "2").to_xml(),
        r#"<x a-b="2" a="1"/>"#
    );
    let node = Node::new("media_conn")
        .attr("auth", "secret")
        .attr("ip_token", "secret")
        .attr("ttl", "300");
    assert_eq!(
        node.to_xml(),
        r#"<media_conn auth="[redacted]" ip_token="[redacted]" ttl="300"/>"#
    );
    let node = Node::new("relay").children(vec![
        Node::new("token").attr("id", "1").bytes(b"secret".to_vec()),
        Node::new("key"),
        Node::new("te2").bytes(vec![0xab, 0xcd]),
    ]);
    assert_eq!(
        node.to_xml(),
        r#"<relay><token id="1">[redacted]</token><key>[redacted]</key><te2>abcd</te2></relay>"#
    );
}

#[test]
fn token_tables() {
    assert_eq!(DICT_VERSION, 3);
    assert_eq!(SINGLE_BYTE_TOKENS.len(), usize::from(DICTIONARY_0));
    assert!(DOUBLE_BYTE_TOKENS.iter().all(|dict| dict.len() == 256));
    assert_eq!(SINGLE_BYTE_TOKENS[3], DEFAULT_USER_SERVER);
    assert_eq!(SINGLE_BYTE_TOKENS[235], "screen_height");
    assert_eq!(DOUBLE_BYTE_TOKENS[3][255], "1961");
    assert_eq!(index_of_single_token("iq"), Some(25));
    assert_eq!(index_of_single_token(""), None);
    assert_eq!(index_of_double_token("read-self"), Some((0, 0)));
    assert_eq!(index_of_double_token("1961"), Some((3, 255)));
    assert_eq!(double_token(4, 0), None);
    assert_eq!(single_token(LIST_EMPTY), None);
    assert_eq!(single_token(236), None);
    // Every token encodes as itself and decodes back.
    for token in SINGLE_BYTE_TOKENS[1..]
        .iter()
        .chain(DOUBLE_BYTE_TOKENS.iter().flat_map(|d| d.iter()))
    {
        // A node tagged "0" is whatsmeow's special empty list, see bytes_special_cases.
        let tag = if *token == "0" { "iq" } else { token };
        round_trip(&Node::new(tag).attr("id", *token));
    }
}
