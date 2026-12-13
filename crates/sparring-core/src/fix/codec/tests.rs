use super::*;
use crate::fix::dictionary::FixVersion;

/// Wire bytes from the readable form, with `|` standing for SOH.
fn wire(text: &str) -> BytesMut {
    BytesMut::from(text.replace('|', "\x01").as_bytes())
}

fn codec() -> FixCodec {
    FixCodec::new(Dictionary::builtin(FixVersion::Fix44).unwrap())
}

// Checksums worked out independently (sum of bytes mod 256, in Python).
const LOGON: &str =
    "8=FIX.4.4|9=65|35=A|34=1|49=CLIENT|52=20261212-10:00:00.000|56=EXCH|98=0|108=30|10=201|";
const ORDER_WITH_PARTIES: &str = "8=FIX.4.4|9=118|35=D|34=2|49=CLIENT|52=20261212-10:00:01.000|56=EXCH|11=ORD-1|453=2|448=P1|447=D|452=1|448=P2|447=D|452=3|54=1|38=100|10=252|";

fn tags(message: &FixMessage) -> Vec<u32> {
    message.fields.iter().map(|field| field.tag).collect()
}

#[test]
fn decodes_a_message_into_fields_in_wire_order() {
    let mut buffer = wire(LOGON);
    let logon = codec().decode(&mut buffer).unwrap().unwrap();

    assert_eq!(tags(&logon), [8, 9, 35, 34, 49, 52, 56, 98, 108, 10]);
    assert_eq!(logon.get(108), Some(&b"30"[..]));
    assert_eq!(logon.msg_type(), Some(&b"A"[..]));
    assert!(buffer.is_empty());
}

#[test]
fn waits_for_the_whole_message_when_it_arrives_byte_by_byte() {
    let codec = codec();
    let bytes = wire(LOGON);
    let mut buffer = BytesMut::new();
    for (index, byte) in bytes.iter().enumerate() {
        buffer.extend_from_slice(&[*byte]);
        let decoded = codec.decode(&mut buffer).unwrap();
        assert_eq!(
            decoded.is_some(),
            index == bytes.len() - 1,
            "after byte {index}"
        );
    }
}

#[test]
fn leaves_the_next_message_in_the_buffer() {
    let mut buffer = wire(&format!("{LOGON}{ORDER_WITH_PARTIES}"));
    let codec = codec();

    assert_eq!(
        codec.decode(&mut buffer).unwrap().unwrap().msg_type(),
        Some(&b"A"[..])
    );
    assert_eq!(
        codec.decode(&mut buffer).unwrap().unwrap().msg_type(),
        Some(&b"D"[..])
    );
    assert!(codec.decode(&mut buffer).unwrap().is_none());
}

#[test]
fn keeps_group_entries_apart_from_top_level_fields() {
    let mut buffer = wire(ORDER_WITH_PARTIES);
    let order = codec().decode(&mut buffer).unwrap().unwrap();

    let top_level: Vec<u32> = order
        .fields
        .iter()
        .filter(|f| f.depth == 0)
        .map(|f| f.tag)
        .collect();
    assert_eq!(top_level, [8, 9, 35, 34, 49, 52, 56, 11, 453, 54, 38, 10]);
    assert_eq!(order.get(448), None, "PartyID only exists inside the group");
    assert_eq!(order.get(54), Some(&b"1"[..]));
}

// Checksum worked out in Python, as above.
const ORDER_WITH_NESTED_PARTIES: &str = "8=FIX.4.4|9=130|35=D|34=2|49=CLIENT|52=20261212-10:00:01.000|56=EXCH|11=ORD-1|453=2|448=P1|447=D|452=1|802=1|523=S1|803=1|448=P2|447=D|452=3|54=1|10=043|";

#[test]
fn reads_group_entries_down_to_nested_groups() {
    let mut buffer = wire(ORDER_WITH_NESTED_PARTIES);
    let order = codec().decode(&mut buffer).unwrap().unwrap();

    let parties = order.scope().entries(453).unwrap();
    assert_eq!(parties.len(), 2);
    assert_eq!(parties[0].get(448), Some(&b"P1"[..]));
    assert_eq!(parties[0].get(523), None, "PartySubID is one level deeper");
    let sub_ids = parties[0].entries(802).unwrap();
    assert_eq!(sub_ids.len(), 1);
    assert_eq!(sub_ids[0].get(803), Some(&b"1"[..]));
    assert_eq!(parties[1].get(448), Some(&b"P2"[..]));
    assert_eq!(parties[1].get(452), Some(&b"3"[..]));
    assert!(parties[1].entries(802).is_none());
    assert_eq!(order.get(54), Some(&b"1"[..]));
    assert!(order.scope().entries(78).is_none(), "no NoAllocs group");
}

#[test]
fn reads_data_fields_by_their_length_even_with_soh_inside() {
    let mut buffer = wire(
        "8=FIX.4.4|9=72|35=B|34=3|49=CLIENT|52=20261212-10:00:02.000|56=EXCH|148=Hi|95=3|96=a|b|10=143|",
    );
    let news = codec().decode(&mut buffer).unwrap().unwrap();

    assert_eq!(news.get(96), Some(&b"a\x01b"[..]));
    assert_eq!(tags(&news), [8, 9, 35, 34, 49, 52, 56, 148, 95, 96, 10]);
}

#[test]
fn encodes_with_computed_body_length_and_checksum() {
    let logon = FixMessage::from_fields([
        (8, "FIX.4.4"),
        (35, "A"),
        (34, "1"),
        (49, "CLIENT"),
        (52, "20261212-10:00:00.000"),
        (56, "EXCH"),
        (98, "0"),
        (108, "30"),
    ]);
    let mut out = BytesMut::new();
    codec().encode(&logon, &mut out);

    assert_eq!(out, wire(LOGON));
}

#[test]
fn encodes_given_body_length_and_checksum_verbatim() {
    let broken = FixMessage::from_fields([(8, "FIX.4.4"), (9, "99"), (35, "0"), (10, "000")]);
    let mut out = BytesMut::new();
    codec().encode(&broken, &mut out);

    assert_eq!(out, wire("8=FIX.4.4|9=99|35=0|10=000|"));
}

fn garbled(text: &str) -> String {
    let mut buffer = wire(text);
    codec()
        .decode(&mut buffer)
        .expect_err("should be garbled")
        .reason
}

#[test]
fn rejects_garbled_frames() {
    assert_eq!(
        garbled(
            "8=FIX.4.4|9=65|35=A|34=1|49=CLIENT|52=20261212-10:00:00.000|56=EXCH|98=0|108=30|10=200|"
        ),
        "CheckSum 200, computed 201"
    );
    assert_eq!(
        garbled(
            "8=FIX.4.4|9=64|35=A|34=1|49=CLIENT|52=20261212-10:00:00.000|56=EXCH|98=0|108=30|10=201|"
        ),
        "BodyLength 64 does not end where CheckSum (10) starts"
    );
    assert_eq!(
        garbled("HELLO"),
        "a FIX message starts with '8=', got \"HE\""
    );
    assert_eq!(
        garbled("8=FIX.4.4|9=abc|"),
        "BodyLength 'abc' is not a number"
    );
    assert_eq!(
        garbled("8=FIX.4.4|35=A|"),
        "the second field must be BodyLength (9), got tag 35"
    );
    assert_eq!(
        garbled("8=FIX.4.4|9=2000000|"),
        "BodyLength 2000000 is above the 1048576-byte limit"
    );
}

#[test]
fn a_frame_with_broken_fields_stays_in_the_buffer() {
    // Framing and CheckSum are fine; the tag `x` is not a number.
    let text = "8=FIX.4.4|9=9|35=0|x=1|10=142|";
    let mut buffer = wire(text);
    let garbled = codec().decode(&mut buffer).expect_err("broken field");

    assert_eq!(garbled.reason, "tag 'x' is not a number");
    assert_eq!(buffer, wire(text));
}
