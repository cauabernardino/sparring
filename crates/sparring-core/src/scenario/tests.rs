use super::*;
use crate::fix::spec::{Expect, Matcher, Value};

fn load(yaml: &str) -> Scenario {
    Scenario::from_yaml(yaml).unwrap_or_else(|err| panic!("{err}"))
}

/// Every diagnostic as `line:column: message`.
fn errors(yaml: &str) -> Vec<String> {
    let err = Scenario::from_yaml(yaml).expect_err("scenario should be rejected");
    err.diagnostics()
        .iter()
        .map(|d| match (d.line, d.column) {
            (Some(line), Some(column)) => format!("{line}:{column}: {}", d.message),
            _ => d.message.clone(),
        })
        .collect()
}

const VALID: &str = r#"
name: multi_client
protocol: raw
connections: 3
messages:
  hello: "HELLO\n"
  ping: "PING\n"
actions:
  - recv: hello
  - send: ping
  - recv: ping
    timeout: 5s
  - pause: 500ms
  - expect_close:
    timeout: 3s
"#;

#[test]
fn loads_every_action_kind() {
    let scenario = load(VALID);
    assert_eq!(scenario.name(), Some("multi_client"));
    assert_eq!(scenario.connections.get(), 3);
    let shown: Vec<String> = scenario.actions.iter().map(ToString::to_string).collect();
    assert_eq!(
        shown,
        [
            "recv 'hello'",
            "send 'ping'",
            "recv 'ping'",
            "pause 500ms",
            "expect_close"
        ]
    );
    assert!(matches!(
        scenario.actions[2],
        Action::Recv { timeout, .. } if timeout == Duration::from_secs(5)
    ));
    assert!(matches!(
        scenario.actions[4],
        Action::ExpectClose { timeout } if timeout == Duration::from_secs(3)
    ));
    assert!(scenario.warnings().is_empty());
}

#[test]
fn defaults() {
    let scenario = load("protocol: raw\nmessages: {a: x}\nactions: [recv: a, close]");
    assert_eq!(scenario.name(), None);
    assert_eq!(scenario.connections.get(), 1);
    assert!(matches!(
        scenario.actions[0],
        Action::Recv { timeout, .. } if timeout == DEFAULT_TIMEOUT
    ));
    assert!(matches!(scenario.actions[1], Action::Close));
}

#[test]
fn escapes_above_ascii_map_to_single_bytes() {
    let scenario = load(
        r#"
protocol: raw
messages:
  binary: "\x00\x7F\x80\xFF"
  text: "+hello"
actions: [send: binary, send: text]
"#,
    );
    let raw = |action: &Action| match action {
        Action::Send {
            body: SendBody::Raw(bytes),
            ..
        } => bytes.clone(),
        other => panic!("{other} is not a raw send"),
    };
    assert_eq!(raw(&scenario.actions[0])[..], [0x00, 0x7F, 0x80, 0xFF]);
    assert_eq!(raw(&scenario.actions[1])[..], *b"+hello");
}

#[test]
fn characters_that_do_not_fit_a_byte_are_rejected() {
    let errors = errors("protocol: raw\nmessages:\n  price: \"10\\u20AC\"\nactions: [send: price]");
    assert_eq!(errors.len(), 1);
    assert!(
        errors[0].starts_with("3:10: message 'price' contains '€' (U+20AC)"),
        "{errors:?}"
    );
}

#[test]
fn protocol_is_required() {
    assert_eq!(
        errors("messages: {a: x}\nactions: [send: a]"),
        ["1:1: missing 'protocol' (e.g. 'protocol: raw')"]
    );
}

#[test]
fn unsupported_protocols_are_rejected() {
    assert_eq!(
        errors("protocol: sbe\nactions: [close]"),
        ["1:11: protocol 'sbe' is available from SBE support"]
    );
    assert_eq!(
        errors("protocol: rwa\nactions: [close]"),
        ["1:11: unknown protocol 'rwa', did you mean 'raw'?"]
    );
}

#[test]
fn fix_features_need_a_fix_protocol() {
    let errors = errors(
        r#"
protocol: raw
session: {}
schema: x.xml
messages:
  ack:
    ExecutionReport: {}
  a: x
actions:
  - recv: a
    as: order
  - send:
      NewOrderSingle: {}
"#,
    );
    assert_eq!(
        errors,
        [
            "4:1: 'schema' is available from SBE support",
            "3:1: 'session' applies to FIX protocols only",
            "7:5: messages written as field maps need a FIX protocol, e.g. 'protocol: fix44'",
            "11:5: 'as' captures FIX messages; raw messages have no fields",
            "13:7: messages written as field maps need a FIX protocol, e.g. 'protocol: fix44'",
        ]
    );
}

#[test]
fn typos_get_suggestions() {
    let errors = errors(
        r#"
protocol: raw
mesages: {}
messages:
  ping: PING
actions:
  - recieve: ping
  - recv: pnig
  - recv: ping
    timout: 2s
"#,
    );
    assert_eq!(
        errors,
        [
            "3:1: unknown key 'mesages', did you mean 'messages'?",
            "7:5: unknown action 'recieve', did you mean 'recv'?",
            "8:11: recv references unknown message 'pnig', did you mean 'ping'?",
            "10:5: unknown option 'timout', did you mean 'timeout'?",
        ]
    );
}

#[test]
fn every_error_is_reported_not_just_the_first() {
    let errors = errors(
        r#"
protocol: raw
connections: 0
messages:
  1abc: x
  empty: ""
actions:
  - pause: 2
  - recv: x
    timeout: 0s
"#,
    );
    assert_eq!(
        errors,
        [
            "3:14: connections must be at least 1",
            "5:3: message name '1abc' must start with a letter and use only letters, digits, '_' and '-' (max 64)",
            "6:10: message 'empty' is empty",
            "8:12: duration '2' needs a unit, e.g. '2s' or '2000ms'",
            "10:14: timeout must be greater than zero",
            "9:11: recv references unknown message 'x'",
        ]
    );
}

#[test]
fn non_string_messages_ask_for_quotes() {
    assert_eq!(
        errors("protocol: raw\nmessages:\n  ping: 1\nactions: [send: ping]"),
        ["3:9: message 'ping' must be a string; quote it: ping: \"1\""]
    );
}

#[test]
fn names_must_start_with_a_letter() {
    assert_eq!(
        errors("name: 123\nprotocol: raw\nactions: [close]"),
        ["1:7: name must be text starting with a letter, found a number"]
    );
    assert_eq!(
        errors("protocol: raw\nmessages:\n  null: x\nactions: [close]"),
        ["3:3: message name must be text starting with a letter, found nothing (null)"]
    );
}

#[test]
fn nothing_may_follow_a_close() {
    assert_eq!(
        errors("protocol: raw\nmessages: {a: x}\nactions:\n  - close\n  - send: a"),
        ["5:5: 'send' after 'close' can never run"]
    );
    assert_eq!(
        errors("protocol: raw\nactions:\n  - expect_close\n  - close"),
        ["4:5: 'close' after 'expect_close' can never run"]
    );
}

#[test]
fn malformed_actions() {
    assert_eq!(
        errors(
            r#"
protocol: raw
messages: {a: x}
actions:
  - send
  - pause: soon
  - close: now
  - send: a
    recv: a
  - send: a
    timeout: 1s
  - 42
"#
        ),
        [
            "5:5: 'send' needs a message, e.g. 'send: hello'",
            "6:12: invalid duration 'soon', expected e.g. '500ms', '2s' or '1m'",
            "7:12: 'close' takes no value",
            "9:5: one action per list item; found 'send' and 'recv'",
            "11:5: 'send' has no 'timeout'",
            "12:5: an action looks like '- send: hello' or '- close'",
        ]
    );
}

#[test]
fn missing_and_empty_actions() {
    assert_eq!(errors("protocol: raw"), ["1:1: missing 'actions'"]);
    assert_eq!(
        errors("protocol: raw\nactions: []"),
        ["2:10: 'actions' is empty"]
    );
}

#[test]
fn unused_messages_and_empty_pauses_warn() {
    let scenario =
        load("protocol: raw\nmessages:\n  a: x\n  b: y\nactions:\n  - send: a\n  - pause: 0ms");
    let warnings: Vec<_> = scenario
        .warnings()
        .iter()
        .map(|w| w.message.as_str())
        .collect();
    assert_eq!(
        warnings,
        [
            "<inline>:7:12: 'pause: 0ms' has no effect",
            "<inline>:4:3: message 'b' is never used",
        ]
    );
}

#[test]
fn yaml_syntax_errors_have_positions() {
    let err = Scenario::from_yaml("protocol: raw\nactions: [close\n").unwrap_err();
    let diagnostic = &err.diagnostics()[0];
    assert!(diagnostic.line.is_some(), "{err}");
}

#[test]
fn one_scenario_per_file() {
    assert_eq!(
        errors("protocol: raw\nactions: [close]\n---\nprotocol: raw\nactions: [close]"),
        ["4:1: one scenario per file; found several YAML documents"]
    );
    assert_eq!(errors(""), ["the scenario is empty"]);
}

#[test]
fn inline_errors_are_labelled_with_the_name() {
    let err = Scenario::from_yaml("name: orders\nactions: [close]").unwrap_err();
    assert_eq!(
        err.to_string(),
        "<inline:orders>:1:1: missing 'protocol' (e.g. 'protocol: raw')"
    );
}

#[test]
fn file_name_is_the_default_name() {
    let dir = std::env::temp_dir().join(format!("sparring-scenario-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();

    let good = dir.join("orders.yaml");
    fs::write(&good, "protocol: raw\nactions: [close]").unwrap();
    assert_eq!(Scenario::from_file(&good).unwrap().name(), Some("orders"));

    let bad = dir.join("my orders.yaml");
    fs::write(&bad, "protocol: raw\nactions: [close]").unwrap();
    let err = Scenario::from_file(&bad).unwrap_err().to_string();
    assert!(
        err.ends_with("file name 'my orders' is not a valid scenario name; add a 'name:' key"),
        "{err}"
    );

    let missing = Scenario::from_file(dir.join("missing.yaml"))
        .unwrap_err()
        .to_string();
    assert!(
        missing.contains("missing.yaml: cannot read the file"),
        "{missing}"
    );

    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn error_list_is_capped() {
    let actions: String = (0..30).map(|i| format!("  - recv: m{i}\n")).collect();
    let err = Scenario::from_yaml(&format!("protocol: raw\nactions:\n{actions}")).unwrap_err();
    assert_eq!(err.diagnostics().len(), MAX_ERRORS);
    assert!(err.to_string().ends_with("… and 10 more errors"));
}

#[test]
fn suggestions() {
    assert_eq!(suggestion("recieve", ACTION_KINDS), Some("recv"));
    assert_eq!(
        suggestion("expectclose", ACTION_KINDS),
        Some("expect_close")
    );
    assert_eq!(suggestion("banana", ACTION_KINDS), None);
}

// FIX (local/specs/fix.md)

const NEW_ORDER: &str = r#"
name: new_order_ack
protocol: fix44
messages:
  ack:
    ExecutionReport:
      OrderID: "EX-1"
      ExecType: New
      ClOrdID: "{{order.ClOrdID}}"
      AvgPx: 100.50
actions:
  - recv: { Logon: { HeartBtInt: 30 } }
  - recv:
      NewOrderSingle:
        ClOrdID: { regex: "^ORD-\\d+$" }
        Side: { one_of: [Buy, Sell] }
        OrderQty: 100
        Account: { present }
        Text: { absent }
    as: order
  - send: ack
  - recv: Logout
  - expect_close
"#;

/// A FIX `recv` as `(tag, expectation)`.
fn expects(action: &Action) -> (&Expected, Vec<(u32, String)>) {
    let Action::Recv {
        body: RecvBody::Fix(expected),
        ..
    } = action
    else {
        panic!("{action} is not a FIX recv");
    };
    let fields = expected
        .fields
        .iter()
        .map(|(tag, expect)| {
            let shown = match expect {
                Expect::Equals(value) => format!("= {value}"),
                Expect::Matching(Matcher::Regex(regex)) => format!("regex {regex}"),
                Expect::Matching(Matcher::OneOf(values)) => format!("one of {values:?}"),
                Expect::Matching(Matcher::Present) => "present".to_owned(),
                Expect::Matching(Matcher::Absent) => "absent".to_owned(),
                Expect::Group(group) => format!("{} entries", group.entries.len()),
            };
            (*tag, shown)
        })
        .collect();
    (expected, fields)
}

/// A FIX `send` as `(tag, value)`.
fn sends(action: &Action) -> (&Outgoing, Vec<(u32, String)>) {
    let Action::Send {
        body: SendBody::Fix(outgoing),
        ..
    } = action
    else {
        panic!("{action} is not a FIX send");
    };
    let fields = outgoing
        .fields
        .iter()
        .map(|(tag, value)| {
            let shown = match value {
                Value::Text(text) => format!("= {text}"),
                Value::Template(parts) => format!("template {parts:?}"),
                Value::Group(group) => format!("{} entries", group.entries.len()),
            };
            (*tag, shown)
        })
        .collect();
    (outgoing, fields)
}

#[test]
fn loads_a_fix_scenario() {
    let scenario = load(NEW_ORDER);

    let shown: Vec<String> = scenario.actions.iter().map(ToString::to_string).collect();
    assert_eq!(
        shown,
        [
            "recv 'Logon'",
            "recv 'NewOrderSingle' as order",
            "send 'ack'",
            "recv 'Logout'",
            "expect_close"
        ]
    );
    assert!(scenario.warnings().is_empty(), "{:?}", scenario.warnings());
    assert!(matches!(
        &scenario.protocol,
        Protocol::Fix(fix) if fix.version == FixVersion::Fix44 && fix.session.is_some()
    ));

    let (order, fields) = expects(&scenario.actions[1]);
    assert_eq!(order.msg_type, "D");
    assert_eq!(
        fields,
        [
            (11, r"regex ^ORD-\d+$".to_owned()),
            (54, r#"one of ["1", "2"]"#.to_owned()),
            (38, "= 100".to_owned()),
            (1, "present".to_owned()),
            (58, "absent".to_owned()),
        ]
    );

    let (ack, fields) = sends(&scenario.actions[2]);
    assert_eq!(ack.msg_type, "8");
    assert_eq!(
        fields,
        [
            (37, "= EX-1".to_owned()),
            (150, "= 0".to_owned()),
            (
                11,
                r#"template [Captured { capture: "order", path: [], tag: 11 }]"#.to_owned()
            ),
            (6, "= 100.50".to_owned()),
        ]
    );
}

#[test]
fn reports_every_fix_error_with_its_position() {
    let errors = errors(
        r#"
protocol: fix44
session:
  sender_comp_id: EXCH
  heartbeat: auto
  sender: X
messages:
  ack:
    ExecutionReport:
      ClOrdId: x
      Side: { regex: "(" }
      OrderQty: { gt: 1 }
      Text:
      NoPartyIDs: 1
      LastPx: "{{nope.Price}}"
      Price: "{{order.Prise}}"
  garbled: "8=FIX.4.4\x01"
actions:
  - recv: { NewOrderSingel: {} }
  - recv: garbled
  - recv: { NewOrderSingle: { ClOrdID: "{{x.ClOrdID}}" } }
  - send: { Heartbeat: { TestReqID: { present } } }
  - send: ack
    as: order
"#,
    );
    assert_eq!(
        errors,
        [
            "5:14: 'heartbeat' must be on or off, found 'auto'",
            "6:3: unknown session key 'sender'",
            "10:7: unknown field 'ClOrdId', did you mean 'ClOrdID'?",
            "11:22: invalid regex: regex parse error:\n    (\n    ^\nerror: unclosed group",
            "12:19: unknown matcher 'gt'",
            "13:11: Text (58) needs a value; write '{ absent }' to expect it missing",
            "16:14: unknown field 'Prise' in '{{order.Prise}}', did you mean 'Price'?",
            "19:13: unknown message type 'NewOrderSingel', did you mean 'NewOrderSingle'?",
            "20:11: recv of raw message 'garbled' is not supported with protocol fix44; describe it by fields",
            "21:40: templates like '{{order.ClOrdID}}' work in send only",
            "22:37: matchers work in recv only",
            "24:5: 'send' has no 'as'",
            "15:15: no earlier recv captures a message 'as: nope'",
            "14:19: write NoPartyIDs (453) as a list of entries",
        ]
    );
}

fn warnings(scenario: &Scenario) -> Vec<&str> {
    scenario
        .warnings()
        .iter()
        .map(|w| w.message.as_str())
        .collect()
}

#[test]
fn venue_specific_fields_and_values_load_with_warnings() {
    let scenario = load(
        r#"
protocol: fix44
session: none
actions:
  - recv:
      NewOrderSingle:
        Side: Sideways
        LastPx: 1
        "5001": venue
  - send: { U5: { 5002: x } }
"#,
    );

    assert!(matches!(&scenario.protocol, Protocol::Fix(fix) if fix.session.is_none()));
    assert_eq!(
        warnings(&scenario),
        [
            "<inline>:7:15: 'Sideways' is not a value of Side (54); used as written",
            "<inline>:8:9: LastPx (31) is not part of NewOrderSingle in the dictionary",
            "<inline>:9:9: tag 5001 is not part of NewOrderSingle in the dictionary",
        ]
    );
    assert_eq!(scenario.actions[1].to_string(), "send 'U5'");
    let (custom, fields) = sends(&scenario.actions[1]);
    assert_eq!(custom.msg_type, "U5");
    assert_eq!(fields, [(5002, "= x".to_owned())]);
}

#[test]
fn templates_mix_text_and_captured_fields() {
    let scenario = load(
        r#"
protocol: fix44
actions:
  - recv: NewOrderSingle
    as: order
  - send: { ExecutionReport: { ExecID: "EX-{{order.ClOrdID}}-{{ order.38 }}" } }
"#,
    );
    assert_eq!(
        sends(&scenario.actions[1]).1,
        [(
            17,
            r#"template [Text("EX-"), Captured { capture: "order", path: [], tag: 11 }, Text("-"), Captured { capture: "order", path: [], tag: 38 }]"#
                .to_owned()
        )]
    );
}

#[test]
fn dictionary_files_are_relative_to_the_scenario() {
    let dir = std::env::temp_dir().join(format!("sparring-dictionary-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("venue.xml"),
        "<fix>\n <messages>\n  <message name='Order' msgtype='D'>\n   <field name='Price'/>\n  </message>\n </messages>\n</fix>",
    )
    .unwrap();
    fs::write(
        dir.join("venue.yaml"),
        "protocol: fix44\ndictionary: venue.xml\nactions: [close]\n",
    )
    .unwrap();

    let err = Scenario::from_file(dir.join("venue.yaml")).expect_err("broken dictionary");
    let venue = dir.join("venue.xml");
    assert_eq!(
        err.diagnostics()[0].message,
        format!("{}:4:4: unknown field 'Price'", venue.display())
    );
    assert_eq!(
        (err.diagnostics()[0].line, err.diagnostics()[0].column),
        (Some(2), Some(13))
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn misuse_in_a_shared_message_is_reported_once() {
    assert_eq!(
        errors(
            r#"
protocol: fix44
messages:
  ack: { ExecutionReport: { ClOrdID: "{{order.ClOrdID}}" } }
  garbled: "8=FIX.4.4\x0135={{order.MsgType}}\x01"
actions:
  - send: ack
  - send: ack
  - recv: NewOrderSingle
    as: order
"#
        ),
        [
            "5:12: message 'garbled' is sent byte for byte, so its '{{' is never filled; write it as a field map to use templates",
            "4:38: no earlier recv captures a message 'as: order'",
        ]
    );
}

#[test]
fn heartbeat_is_on_unless_turned_off() {
    let heartbeat = |session: &str| {
        let scenario = load(&format!(
            "protocol: fix44\n{session}\nactions:\n  - recv: Logon\n"
        ));
        match &scenario.protocol {
            Protocol::Fix(fix) => fix.session.as_ref().map(|session| session.heartbeat),
            Protocol::Raw => panic!("not FIX"),
        }
    };
    assert_eq!(heartbeat("session: {}"), Some(Heartbeat::On));
    assert_eq!(heartbeat("session: { heartbeat: on }"), Some(Heartbeat::On));
    assert_eq!(
        heartbeat("session: { heartbeat: true }"),
        Some(Heartbeat::On)
    );
    assert_eq!(
        heartbeat("session: { heartbeat: off }"),
        Some(Heartbeat::Off)
    );
    assert_eq!(
        heartbeat("session: { heartbeat: false }"),
        Some(Heartbeat::Off)
    );

    let errors = errors("protocol: fix44\nsession: { heartbeat: 1 }\nactions:\n  - recv: Logon\n");
    assert_eq!(
        errors,
        ["2:23: 'heartbeat' must be on or off, found a number"]
    );
}

#[test]
fn sequence_numbers_can_start_elsewhere() {
    let scenario = load(
        "protocol: fix44\nsession: { next_out_seq_num: 20, next_in_seq_num: 5 }\nactions:\n  - recv: Logon\n",
    );
    let Protocol::Fix(fix) = &scenario.protocol else {
        panic!("not FIX");
    };
    let session = fix.session.as_ref().unwrap();
    assert_eq!(session.next_out_seq_num, Some(20));
    assert_eq!(session.next_in_seq_num, Some(5));

    let errors = errors(
        r#"
protocol: fix44
session:
  next_out_seq_num: 0
  next_in_seq_num: five
actions:
  - recv: Logon
"#,
    );
    assert_eq!(
        errors,
        [
            "4:21: 'next_out_seq_num' must be a whole number of 1 or more, found 0",
            "5:20: 'next_in_seq_num' must be a whole number of 1 or more, found 'five'",
        ]
    );
}

#[test]
fn group_entries_are_sent_in_dictionary_order() {
    let scenario = load(
        r#"
protocol: fix44
actions:
  - send:
      ExecutionReport:
        NoPartyIDs:
          - { PartyRole: ExecutingFirm, PartyID: DESK-7 }
          - PartyID: ACC-1
            NoPartySubIDs: [ { PartySubIDType: Firm, PartySubID: S1 } ]
"#,
    );
    let Action::Send {
        body: SendBody::Fix(outgoing),
        ..
    } = &scenario.actions[0]
    else {
        panic!("not a FIX send");
    };
    let [(453, Value::Group(parties))] = outgoing.fields.as_slice() else {
        panic!("{:?}", outgoing.fields);
    };
    assert_eq!(parties.delimiter, 448);
    let tags = |entry: &[(u32, Value)]| entry.iter().map(|(tag, _)| *tag).collect::<Vec<_>>();
    assert_eq!(tags(&parties.entries[0]), [448, 452]);
    assert_eq!(tags(&parties.entries[1]), [448, 802]);
    let Value::Group(sub_ids) = &parties.entries[1][1].1 else {
        panic!("NoPartySubIDs is not a group");
    };
    assert_eq!(sub_ids.delimiter, 523);
    assert_eq!(tags(&sub_ids.entries[0]), [523, 803]);
}

#[test]
fn reports_every_group_error_with_its_position() {
    let errors = errors(
        r#"
protocol: fix44
messages:
  custom: { U1: { 453: [ { 448: X } ] } }
actions:
  - recv:
      NewOrderSingle:
        ClOrdID: [ { Side: Buy } ]
        PartyID: X
        NoPartyIDs:
          - { Side: Buy }
          - just-text
  - send:
      ExecutionReport:
        NoPartyIDs: 2
  - send: { ExecutionReport: { NoPartyIDs: [ { PartyRole: ClientID } ] } }
  - send: { ExecutionReport: { NoPartyIDs: [] } }
  - send: custom
"#,
    );
    assert_eq!(
        errors,
        [
            "4:24: groups need a message type from the dictionary",
            "8:18: ClOrdID (11) is not a repeating group",
            "9:9: PartyID (448) belongs in an entry of NoPartyIDs (453)",
            "11:15: Side (54) is not part of a NoPartyIDs (453) entry",
            "12:13: each NoPartyIDs (453) entry must be a map of fields",
            "15:21: write NoPartyIDs (453) as a list of entries",
            "16:44: each NoPartyIDs (453) entry needs PartyID (448), its first field",
            "17:44: leave NoPartyIDs (453) out to send no entries",
        ]
    );
}

#[test]
fn templates_name_group_steps() {
    let errors = errors(
        r#"
protocol: fix44
actions:
  - recv: NewOrderSingle
    as: order
  - send:
      ExecutionReport:
        ClOrdID: "{{order.ClOrdID[0].Side}}"
        Text: "{{order.NoPartyIDs.PartyID}}"
        Symbol: "{{order.NoPartyIDs[x].PartyID}}"
        Account: "{{order.NoPartyIDs[0].Nope}}"
"#,
    );
    assert_eq!(
        errors,
        [
            "8:18: 'ClOrdID' in '{{order.ClOrdID[0].Side}}' is not a repeating group",
            "9:15: 'NoPartyIDs' in '{{order.NoPartyIDs.PartyID}}' needs an entry, like NoPartyIDs[0]",
            "10:17: 'NoPartyIDs[x]' in '{{order.NoPartyIDs[x].PartyID}}' needs an entry, like NoPartyIDs[0]",
            "11:18: unknown field 'Nope' in '{{order.NoPartyIDs[0].Nope}}', did you mean 'Scope'?",
        ]
    );
}

#[test]
fn expect_reconnect_follows_a_close() {
    let scenario = load(
        "protocol: fix44\nactions:\n  - close\n  - expect_reconnect\n  - expect_close\n  - expect_reconnect:\n    timeout: 3s\n",
    );
    let shown: Vec<String> = scenario.actions.iter().map(ToString::to_string).collect();
    assert_eq!(
        shown,
        [
            "close",
            "expect_reconnect",
            "expect_close",
            "expect_reconnect"
        ]
    );
    assert!(matches!(
        scenario.actions[1],
        Action::ExpectReconnect { timeout } if timeout == DEFAULT_TIMEOUT
    ));
    assert!(matches!(
        scenario.actions[3],
        Action::ExpectReconnect { timeout } if timeout == Duration::from_secs(3)
    ));
}

#[test]
fn expect_reconnect_needs_a_close_one_connection_and_fix() {
    assert_eq!(
        errors("protocol: fix44\nactions:\n  - recv: Logon\n  - expect_reconnect\n"),
        ["4:5: 'expect_reconnect' must follow 'close' or 'expect_close'"]
    );
    assert_eq!(
        errors(
            "protocol: fix44\nactions:\n  - close\n  - expect_reconnect\n  - expect_reconnect\n"
        ),
        ["5:5: 'expect_reconnect' must follow 'close' or 'expect_close'"]
    );
    assert_eq!(
        errors(
            "protocol: fix44\nactions:\n  - close\n  - expect_reconnect\n  - close\n  - recv: Logon\n"
        ),
        ["6:5: 'recv' after 'close' can never run"]
    );
    assert_eq!(
        errors("protocol: fix44\nconnections: 2\nactions:\n  - close\n  - expect_reconnect\n"),
        ["5:5: 'expect_reconnect' needs 'connections: 1'"]
    );
    assert_eq!(
        errors("protocol: raw\nactions:\n  - expect_close\n  - expect_reconnect\n"),
        ["4:5: raw scenarios do not support 'expect_reconnect' yet"]
    );
}

#[test]
fn a_send_can_be_dropped() {
    let scenario = load(
        "protocol: fix44\nactions:\n  - send: Heartbeat\n    drop: true\n  - send: Heartbeat\n    drop: false\n  - send: Heartbeat\n",
    );
    let drops: Vec<bool> = scenario
        .actions
        .iter()
        .map(|action| matches!(action, Action::Send { drop: true, .. }))
        .collect();
    assert_eq!(drops, [true, false, false]);
}

#[test]
fn drop_needs_a_fix_message_and_the_session() {
    let errors = errors(
        r#"
protocol: fix44
messages:
  broken: "8=FIX.4.4"
actions:
  - send: Heartbeat
    drop: yes please
  - recv: Heartbeat
    drop: true
  - send: broken
    drop: true
"#,
    );
    assert_eq!(
        errors,
        [
            "7:11: 'drop' must be true or false",
            "9:5: 'recv' has no 'drop'",
            "11:11: 'drop' needs a FIX message; a raw string has no sequence number",
        ]
    );
    assert_eq!(
        self::errors(
            "protocol: fix44\nsession: none\nactions:\n  - send: Heartbeat\n    drop: true\n"
        ),
        [
            "5:11: 'drop' needs the FIX session; with 'session: none' nothing counts sequence numbers"
        ]
    );
    assert_eq!(
        self::errors("protocol: raw\nmessages: {a: x}\nactions:\n  - send: a\n    drop: true\n"),
        ["5:11: 'drop' applies to FIX protocols only"]
    );
    // The default is correct anywhere.
    load("protocol: raw\nmessages: {a: x}\nactions:\n  - send: a\n    drop: false\n");
}
