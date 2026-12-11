use super::*;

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
    let Action::Send(binary) = &scenario.actions[0] else {
        panic!()
    };
    let Action::Send(text) = &scenario.actions[1] else {
        panic!()
    };
    assert_eq!(binary.bytes[..], [0x00, 0x7F, 0x80, 0xFF]);
    assert_eq!(text.bytes[..], *b"+hello");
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
fn later_protocols_point_to_their_milestone() {
    assert_eq!(
        errors("protocol: fix44\nactions: [close]"),
        ["1:11: protocol 'fix44' is available from FIX support (0.1.0); 0.0.x supports 'raw'"]
    );
    assert_eq!(
        errors("protocol: sbe\nactions: [close]"),
        ["1:11: protocol 'sbe' is available from SBE support; 0.0.x supports 'raw'"]
    );
    assert_eq!(
        errors("protocol: rwa\nactions: [close]"),
        ["1:11: unknown protocol 'rwa', did you mean 'raw'?"]
    );
}

#[test]
fn reserved_keys_point_to_their_milestone() {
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
            "3:1: 'session' is available from FIX support (0.1.0)",
            "4:1: 'schema' is available from SBE support",
            "7:5: messages written as field maps is available from FIX support (0.1.0)",
            "11:5: 'as' is available from FIX support (0.1.0)",
            "13:7: inline messages written as field maps is available from FIX support (0.1.0)",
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
