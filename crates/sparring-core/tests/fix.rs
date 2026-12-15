//! FIX scenarios against a client that speaks FIX by hand.

// Tests may unwrap: a panic is the failure report (see AGENTS.md).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{net::SocketAddr, time::Duration};

use sparring_core::{ActionKind, DetailKind, Direction, Report, Run, Scenario, Status};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

const NEW_ORDER: &str = r#"
name: new_order_ack
protocol: fix44
messages:
  ack:
    ExecutionReport:
      OrderID: "EX-1"
      ExecID: "EX-1-1"
      ExecType: New
      OrdStatus: New
      ClOrdID: "{{order.ClOrdID}}"
      Symbol: "{{order.Symbol}}"
      Side: "{{order.Side}}"
      LeavesQty: "{{order.OrderQty}}"
      CumQty: 0
      AvgPx: 100.50
actions:
  - recv: { Logon: { HeartBtInt: 30 } }
  - recv:
      NewOrderSingle:
        ClOrdID: { regex: "^ORD-\\d+$" }
        Side: { one_of: [Buy, Sell] }
        OrderQty: 100
        Account: { present }
    as: order
  - send: ack
  - recv: Logout
  - expect_close
"#;

async fn start(yaml: &str) -> (Run, SocketAddr) {
    start_with_timeout(yaml, Duration::from_secs(5)).await
}

async fn start_with_timeout(yaml: &str, timeout: Duration) -> (Run, SocketAddr) {
    let scenario = Scenario::from_yaml(yaml).unwrap_or_else(|err| panic!("{err}"));
    let name = scenario.name().unwrap().to_owned();
    let run = Run::builder()
        .scenario(scenario)
        .unwrap()
        .timeout(timeout)
        .start()
        .await
        .unwrap();
    let address = run.address(&name).unwrap();
    (run, address)
}

/// A FIX client written against the standard, independent of sparring's codec.
struct Client {
    stream: TcpStream,
    begin_string: &'static str,
    buffer: Vec<u8>,
}

impl Client {
    async fn connect(address: SocketAddr, begin_string: &'static str) -> Client {
        Client {
            stream: TcpStream::connect(address).await.unwrap(),
            begin_string,
            buffer: Vec::new(),
        }
    }

    /// Sends `35=<msg_type>` plus `fields` with the standard CompIDs and the
    /// given sequence number.
    async fn send(&mut self, msg_type: &str, seq: u32, fields: &[(u32, &str)]) {
        let seq = seq.to_string();
        let mut all = vec![
            (35, msg_type),
            (49, "CLIENT"),
            (56, "EXCH"),
            (34, seq.as_str()),
            (52, "20261212-10:00:00.000"),
        ];
        all.extend_from_slice(fields);
        let bytes = frame(self.begin_string, &all);
        self.stream.write_all(&bytes).await.unwrap();
    }

    async fn send_bytes(&mut self, bytes: &[u8]) {
        self.stream.write_all(bytes).await.unwrap();
    }

    /// The next message as `(tag, value)` pairs, checking its CheckSum.
    async fn recv(&mut self) -> Vec<(u32, String)> {
        loop {
            if let Some(end) = frame_end(&self.buffer) {
                let frame: Vec<u8> = self.buffer.drain(..end).collect();
                let sum = frame[..frame.len() - 7]
                    .iter()
                    .fold(0u8, |sum, byte| sum.wrapping_add(*byte));
                let fields = fields(&frame);
                assert_eq!(
                    fields.last().unwrap(),
                    &(10, format!("{sum:03}")),
                    "CheckSum"
                );
                let body_start = frame
                    .iter()
                    .enumerate()
                    .filter(|(_, b)| **b == 1)
                    .nth(1)
                    .unwrap()
                    .0
                    + 1;
                let body_length: usize = fields[1].1.parse().unwrap();
                assert_eq!(body_length, frame.len() - 7 - body_start, "BodyLength");
                return fields;
            }
            let mut chunk = [0; 4096];
            let read = tokio::time::timeout(Duration::from_secs(2), self.stream.read(&mut chunk))
                .await
                .expect("a message within 2s")
                .unwrap();
            assert!(
                read > 0,
                "sparring closed the connection; got {:?}",
                String::from_utf8_lossy(&self.buffer)
            );
            self.buffer.extend_from_slice(&chunk[..read]);
        }
    }

    /// The next `len` bytes, framed or not.
    async fn recv_raw(&mut self, len: usize) -> Vec<u8> {
        while self.buffer.len() < len {
            let mut chunk = [0; 4096];
            let read = self.stream.read(&mut chunk).await.unwrap();
            assert!(read > 0, "sparring closed the connection");
            self.buffer.extend_from_slice(&chunk[..read]);
        }
        self.buffer.drain(..len).collect()
    }

    async fn close(mut self) {
        self.stream.shutdown().await.unwrap();
        let mut rest = Vec::new();
        self.stream.read_to_end(&mut rest).await.unwrap();
    }
}

fn frame(begin_string: &str, fields: &[(u32, &str)]) -> Vec<u8> {
    let body: String = fields
        .iter()
        .map(|(tag, value)| format!("{tag}={value}\x01"))
        .collect();
    let mut message = format!("8={begin_string}\x019={}\x01{body}", body.len()).into_bytes();
    let sum = message
        .iter()
        .fold(0u8, |sum, byte| sum.wrapping_add(*byte));
    message.extend_from_slice(format!("10={sum:03}\x01").as_bytes());
    message
}

/// Where the first complete message in `buffer` ends.
fn frame_end(buffer: &[u8]) -> Option<usize> {
    let text = String::from_utf8_lossy(buffer);
    let at = text.find("\x0110=")?;
    let end = at + 8;
    (buffer.len() >= end).then_some(end)
}

fn fields(frame: &[u8]) -> Vec<(u32, String)> {
    String::from_utf8_lossy(frame)
        .split('\x01')
        .filter(|field| !field.is_empty())
        .map(|field| {
            let (tag, value) = field.split_once('=').unwrap();
            (tag.parse().unwrap(), value.to_owned())
        })
        .collect()
}

fn get(fields: &[(u32, String)], tag: u32) -> Option<&str> {
    fields
        .iter()
        .find(|(t, _)| *t == tag)
        .map(|(_, v)| v.as_str())
}

fn statuses(report: &Report) -> Vec<(ActionKind, Status)> {
    report.scenarios[0].connections[0]
        .actions
        .iter()
        .map(|a| (a.kind, a.status))
        .collect()
}

const ORDER: &[(u32, &str)] = &[
    (11, "ORD-1"),
    (1, "ACC"),
    (55, "BTC-USD"),
    (54, "1"),
    (38, "100"),
    (40, "1"),
    (60, "20261212-10:00:00"),
];

#[tokio::test(flavor = "multi_thread")]
async fn plays_a_new_order_conversation() {
    let (run, address) = start(NEW_ORDER).await;
    let mut client = Client::connect(address, "FIX.4.4").await;

    client.send("A", 1, &[(98, "0"), (108, "30")]).await;
    let logon = client.recv().await;
    assert_eq!(get(&logon, 8), Some("FIX.4.4"));
    assert_eq!(get(&logon, 35), Some("A"));
    assert_eq!(get(&logon, 49), Some("EXCH"));
    assert_eq!(get(&logon, 56), Some("CLIENT"));
    assert_eq!(get(&logon, 34), Some("1"));
    assert_eq!(get(&logon, 98), Some("0"));
    assert_eq!(get(&logon, 108), Some("30"));
    let sending_time = get(&logon, 52).unwrap();
    assert!(
        sending_time.len() == 21
            && sending_time.as_bytes()[8] == b'-'
            && sending_time.as_bytes()[17] == b'.',
        "SendingTime {sending_time}"
    );

    client.send("D", 2, ORDER).await;
    let report = client.recv().await;
    assert_eq!(get(&report, 35), Some("8"));
    assert_eq!(get(&report, 34), Some("2"));
    assert_eq!(get(&report, 11), Some("ORD-1"));
    assert_eq!(get(&report, 55), Some("BTC-USD"));
    assert_eq!(get(&report, 54), Some("1"));
    assert_eq!(get(&report, 151), Some("100"));
    assert_eq!(get(&report, 150), Some("0"));
    assert_eq!(get(&report, 6), Some("100.50"));
    let tags: Vec<u32> = report.iter().map(|(tag, _)| *tag).collect();
    assert_eq!(
        &tags[..7],
        [8, 9, 35, 49, 56, 34, 52],
        "header first, in standard order"
    );

    client.send("5", 3, &[]).await;
    let logout = client.recv().await;
    assert_eq!(get(&logout, 35), Some("5"));
    assert_eq!(get(&logout, 34), Some("3"));
    client.close().await;

    let report = run.finished().await;
    assert!(report.passed(), "{report}");
    assert_eq!(
        statuses(&report),
        [
            (ActionKind::Recv, Status::Passed),
            (ActionKind::Recv, Status::Passed),
            (ActionKind::Send, Status::Passed),
            (ActionKind::Recv, Status::Passed),
            (ActionKind::ExpectClose, Status::Passed),
        ]
    );
}

/// The detail of the first action that didn't pass.
fn failure(report: &Report) -> (DetailKind, String) {
    let action = report.scenarios[0].connections[0]
        .actions
        .iter()
        .find(|a| a.status != Status::Passed)
        .unwrap_or_else(|| panic!("nothing failed: {report}"));
    let detail = action.detail.clone().unwrap();
    (detail.kind, detail.text)
}

const LOGON_THEN_ORDER: &str = r#"
name: logon_then_order
protocol: fix44
actions:
  - recv: Logon
  - recv:
      NewOrderSingle:
        ClOrdID: { regex: "^ORD-\\d+$" }
        Side: { one_of: [Buy, Sell] }
        OrderQty: 100
        Account: { present }
        Text: { absent }
"#;

#[tokio::test(flavor = "multi_thread")]
async fn mismatch_lists_every_failing_field() {
    let (run, address) = start(LOGON_THEN_ORDER).await;
    let mut client = Client::connect(address, "FIX.4.4").await;
    client.send("A", 1, &[(98, "0"), (108, "30")]).await;
    client.recv().await;
    client
        .send("D", 2, &[(11, "ORD-1"), (54, "5"), (38, "100"), (58, "hi")])
        .await;

    let report = run.finished().await;
    let (kind, text) = failure(&report);
    assert_eq!(kind, DetailKind::Mismatch);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines[..4],
        [
            "NewOrderSingle (D) did not match:",
            "  Side (54): expected one of 1 (BUY), 2 (SELL); got 5 (SELL_SHORT)",
            "  Account (1): expected present; missing",
            "  Text (58): expected absent; got hi",
        ]
    );
    assert!(
        lines[4].starts_with("  received: 8=FIX.4.4|9=")
            && lines[4].contains("|35=D|49=CLIENT|56=EXCH|34=2|"),
        "{}",
        lines[4]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_different_message_type_fails_the_recv() {
    let (run, address) = start(LOGON_THEN_ORDER).await;
    let mut client = Client::connect(address, "FIX.4.4").await;
    client.send("A", 1, &[(108, "30")]).await;
    client.recv().await;
    client.send("F", 2, &[(11, "ORD-2"), (41, "ORD-1")]).await;

    let (kind, text) = failure(&run.finished().await);
    assert_eq!(kind, DetailKind::Mismatch);
    assert!(
        text.starts_with(
            "expected NewOrderSingle (D), got OrderCancelRequest (F)\n  received: 8=FIX.4.4|"
        ),
        "{text}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_session_answers_test_requests_and_skips_heartbeats() {
    let (run, address) = start(NEW_ORDER).await;
    let mut client = Client::connect(address, "FIX.4.4").await;
    client.send("A", 1, &[(98, "0"), (108, "30")]).await;
    client.recv().await;

    client.send("0", 2, &[]).await;
    client.send("1", 3, &[(112, "T-1")]).await;
    let heartbeat = client.recv().await;
    assert_eq!(get(&heartbeat, 35), Some("0"));
    assert_eq!(get(&heartbeat, 112), Some("T-1"));
    assert_eq!(get(&heartbeat, 34), Some("2"));

    client.send("D", 4, ORDER).await;
    let execution = client.recv().await;
    assert_eq!(get(&execution, 34), Some("3"));

    client.send("5", 5, &[]).await;
    client.recv().await;
    client.close().await;
    let report = run.finished().await;
    assert!(report.passed(), "{report}");

    let traffic: Vec<(Direction, &str)> = report.scenarios[0].connections[0]
        .session
        .iter()
        .map(|m| (m.direction, m.message.as_str()))
        .collect();
    assert_eq!(
        traffic,
        [
            (Direction::Out, "Logon"),
            (Direction::In, "Heartbeat"),
            (Direction::In, "TestRequest"),
            (Direction::Out, "Heartbeat"),
            (Direction::Out, "Logout"),
        ]
    );
    let logon = &report.scenarios[0].connections[0].session[0];
    assert!(
        logon.text.starts_with("8=FIX.4.4|9=") && logon.text.contains("|10="),
        "{}",
        logon.text
    );
    let test_request = &report.scenarios[0].connections[0].session[2];
    assert!(
        test_request.text.contains("|35=1|") && test_request.text.contains("|112=T-1|"),
        "{}",
        test_request.text
    );
    assert!(
        report
            .junit()
            .contains("session in: TestRequest 8=FIX.4.4|"),
        "{}",
        report.junit()
    );
}

/// PossDupFlag and OrigSendingTime, for a message the client sends again.
const RESENT: &[(u32, &str)] = &[(43, "Y"), (122, "20261212-09:59:59.000")];

#[tokio::test(flavor = "multi_thread")]
async fn a_gap_from_the_client_gets_a_resend_request() {
    let (run, address) = start(LOGON_THEN_ORDER).await;
    let mut client = Client::connect(address, "FIX.4.4").await;
    client.send("A", 7, &[(108, "30")]).await;
    client.recv().await;
    client.send("0", 9, &[]).await;

    let request = client.recv().await;
    assert_eq!(get(&request, 35), Some("2"));
    assert_eq!(get(&request, 34), Some("2"));
    assert_eq!(get(&request, 7), Some("8"));
    assert_eq!(get(&request, 16), Some("0"));
    client.send("D", 8, &[RESENT, ORDER].concat()).await;

    let report = run.finished().await;
    assert!(report.passed(), "{report}");
    assert_eq!(
        traffic(&report),
        [
            (Direction::Out, "Logon"),
            (Direction::Out, "ResendRequest"),
            (Direction::In, "Heartbeat"),
        ]
    );
    drop(client);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_message_must_be_a_logon() {
    let (run, address) = start(LOGON_THEN_ORDER).await;
    let mut client = Client::connect(address, "FIX.4.4").await;
    client.send("D", 1, ORDER).await;

    let (kind, text) = failure(&run.finished().await);
    assert_eq!(kind, DetailKind::Session);
    assert!(
        text.starts_with("expected Logon first, got NewOrderSingle (D)"),
        "{text}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn configured_comp_ids_are_checked() {
    let yaml = LOGON_THEN_ORDER.replace(
        "protocol: fix44",
        "protocol: fix44\nsession:\n  sender_comp_id: VENUE\n  target_comp_id: CLIENT",
    );
    let (run, address) = start(&yaml).await;
    let mut client = Client::connect(address, "FIX.4.4").await;
    client.send("A", 1, &[(108, "30")]).await;

    let (kind, text) = failure(&run.finished().await);
    assert_eq!(kind, DetailKind::Session);
    assert!(
        text.starts_with("TargetCompID EXCH, expected VENUE"),
        "{text}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_session_messages_are_scripted_by_hand() {
    let yaml = r#"
name: scripted
protocol: fix44
session: none
actions:
  - recv: { Logon: { MsgSeqNum: 1 } }
  - send: { Logon: { HeartBtInt: 30, MsgSeqNum: 1, SenderCompID: EXCH } }
  - recv: Heartbeat
"#;
    let (run, address) = start(yaml).await;
    let mut client = Client::connect(address, "FIX.4.4").await;
    client.send("A", 1, &[(108, "30")]).await;
    let logon = client.recv().await;
    let tags: Vec<u32> = logon.iter().map(|(tag, _)| *tag).collect();
    assert_eq!(
        tags,
        [8, 9, 35, 49, 34, 108, 10],
        "only what the scenario lists, plus framing"
    );

    client.send("0", 2, &[]).await;
    let report = run.finished().await;
    assert!(report.passed(), "{report}");
}

#[tokio::test(flavor = "multi_thread")]
async fn raw_sends_go_out_verbatim_without_using_a_sequence_number() {
    let yaml = r#"
name: garbling
protocol: fix44
messages:
  garbled: "8=FIX.4.4\x019=5\x0135=0\x0110=000\x01"
actions:
  - recv: Logon
  - send: garbled
  - send: { News: { Headline: after } }
"#;
    let (run, address) = start(yaml).await;
    let mut client = Client::connect(address, "FIX.4.4").await;
    client.send("A", 1, &[(108, "30")]).await;
    assert_eq!(get(&client.recv().await, 34), Some("1"));

    assert_eq!(
        client.recv_raw(26).await,
        b"8=FIX.4.4\x019=5\x0135=0\x0110=000\x01"
    );
    assert_eq!(get(&client.recv().await, 34), Some("2"));
    assert!(run.finished().await.passed());
}

#[tokio::test(flavor = "multi_thread")]
async fn garbled_frames_fail_the_recv() {
    let (run, address) = start(LOGON_THEN_ORDER).await;
    let mut client = Client::connect(address, "FIX.4.4").await;
    client
        .send_bytes(b"8=FIX.4.4\x019=5\x0135=A\x0110=000\x01")
        .await;

    let (kind, text) = failure(&run.finished().await);
    assert_eq!(kind, DetailKind::Garbled);
    assert!(text.starts_with("CheckSum 000, computed "), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn fix50sp2_logs_on_over_fixt() {
    let yaml = r#"
name: fixt
protocol: fix50sp2
actions:
  - recv: { Logon: { DefaultApplVerID: "9" } }
  - recv: { NewOrderSingle: { ClOrdID: ORD-1 } }
"#;
    let (run, address) = start(yaml).await;
    let mut client = Client::connect(address, "FIXT.1.1").await;
    client
        .send("A", 1, &[(98, "0"), (108, "30"), (1137, "9")])
        .await;
    let logon = client.recv().await;
    assert_eq!(get(&logon, 8), Some("FIXT.1.1"));
    assert_eq!(get(&logon, 1137), Some("9"));
    client.send("D", 2, ORDER).await;
    let report = run.finished().await;
    assert!(report.passed(), "{report}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_template_reading_a_missing_field_fails_the_send() {
    let yaml = r#"
name: missing
protocol: fix44
actions:
  - recv: Logon
  - recv: NewOrderSingle
    as: order
  - send: { ExecutionReport: { Account: "{{order.Account}}" } }
"#;
    let (run, address) = start(yaml).await;
    let mut client = Client::connect(address, "FIX.4.4").await;
    client.send("A", 1, &[(108, "30")]).await;
    client.recv().await;
    client.send("D", 2, &[(11, "ORD-1")]).await;

    let (kind, text) = failure(&run.finished().await);
    assert_eq!(kind, DetailKind::Template);
    assert_eq!(text, "order has no Account (1)");
}

#[tokio::test(flavor = "multi_thread")]
async fn expect_close_answers_a_logout_first() {
    let yaml = r#"
name: logout
protocol: fix44
actions:
  - recv: Logon
  - expect_close
"#;
    let (run, address) = start(yaml).await;
    let mut client = Client::connect(address, "FIX.4.4").await;
    client.send("A", 1, &[(108, "30")]).await;
    client.recv().await;
    client.send("5", 2, &[]).await;
    assert_eq!(get(&client.recv().await, 35), Some("5"));
    client.close().await;
    let report = run.finished().await;
    assert!(report.passed(), "{report}");
}

#[tokio::test(flavor = "multi_thread")]
async fn session_traffic_survives_a_run_that_times_out_mid_action() {
    let (run, address) = start_with_timeout(LOGON_THEN_ORDER, Duration::from_millis(300)).await;
    let mut client = Client::connect(address, "FIX.4.4").await;
    client.send("A", 1, &[(108, "30")]).await;
    client.recv().await;
    client.send("0", 2, &[]).await;

    let report = run.finished().await;
    let traffic: Vec<(Direction, &str)> = report.scenarios[0].connections[0]
        .session
        .iter()
        .map(|m| (m.direction, m.message.as_str()))
        .collect();
    assert_eq!(
        traffic,
        [(Direction::Out, "Logon"), (Direction::In, "Heartbeat")]
    );
    drop(client);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_logon_without_comp_ids_fails() {
    let (run, address) = start(LOGON_THEN_ORDER).await;
    let mut client = Client::connect(address, "FIX.4.4").await;
    let logon = frame(
        "FIX.4.4",
        &[
            (35, "A"),
            (34, "1"),
            (52, "20261212-10:00:00.000"),
            (108, "30"),
        ],
    );
    client.send_bytes(&logon).await;

    let (kind, text) = failure(&run.finished().await);
    assert_eq!(kind, DetailKind::Session);
    assert!(text.starts_with("SenderCompID (49) is missing"), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn session_messages_no_action_reads_are_traffic_not_warnings() {
    let yaml = r#"
name: trailing
protocol: fix44
actions:
  - recv: Logon
  - pause: 200ms
"#;
    let (run, address) = start(yaml).await;
    let mut client = Client::connect(address, "FIX.4.4").await;
    let common = [(49, "CLIENT"), (56, "EXCH"), (52, "20261212-10:00:00.000")];
    let mut both = frame(
        "FIX.4.4",
        &[&[(35, "A"), (34, "1")][..], &common, &[(108, "30")]].concat(),
    );
    both.extend(frame(
        "FIX.4.4",
        &[&[(35, "0"), (34, "2")][..], &common].concat(),
    ));
    client.send_bytes(&both).await;

    let report = run.finished().await;
    assert!(report.passed(), "{report}");
    assert_eq!(report.warnings().count(), 0, "{report}");
    // The session routes both on arrival: the Heartbeat is in before the
    // Logon reply goes out, which waits for the recv to pass.
    assert_eq!(
        traffic(&report),
        [(Direction::In, "Heartbeat"), (Direction::Out, "Logon")]
    );
}

/// A Logon, then an idle pause long enough for every timer to fire. The
/// timer tests take seconds: HeartBtInt counts whole seconds, so 1s is the
/// shortest interval, and the timeout comes at 2.4s.
const IDLE: &str = r#"
name: idle
protocol: fix44
actions:
  - recv: Logon
  - pause: 3s
"#;

fn traffic(report: &Report) -> Vec<(Direction, &str)> {
    report.scenarios[0].connections[0]
        .session
        .iter()
        .map(|m| (m.direction, m.message.as_str()))
        .collect()
}

impl Client {
    /// Logs on with `HeartBtInt` and reads the Logon reply.
    async fn log_on(address: SocketAddr, heart_bt_int: &str) -> Client {
        let mut client = Client::connect(address, "FIX.4.4").await;
        client.send("A", 1, &[(98, "0"), (108, heart_bt_int)]).await;
        let reply = client.recv().await;
        assert_eq!(get(&reply, 35), Some("A"));
        client
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn sparring_sends_heartbeats_while_the_client_is_idle() {
    let (run, address) = start(IDLE).await;
    let mut client = Client::log_on(address, "1").await;
    for seq in 2..=3 {
        let heartbeat = client.recv().await;
        assert_eq!(get(&heartbeat, 35), Some("0"));
        assert_eq!(get(&heartbeat, 112), None);
        client.send("0", seq, &[]).await;
    }

    let report = run.finished().await;
    assert!(report.passed(), "{report}");
    let sent = traffic(&report)
        .iter()
        .filter(|m| **m == (Direction::Out, "Heartbeat"))
        .count();
    assert!(sent >= 2, "{report}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_silent_client_gets_a_test_request_then_fails() {
    let (run, address) = start(IDLE).await;
    let mut client = Client::log_on(address, "1").await;
    let heartbeat = client.recv().await;
    assert_eq!(get(&heartbeat, 35), Some("0"));
    let test_request = client.recv().await;
    assert_eq!(get(&test_request, 35), Some("1"));
    assert_eq!(get(&test_request, 112), Some("TEST-1"));
    let logout = client.recv().await;
    assert_eq!(get(&logout, 35), Some("5"));
    assert_eq!(get(&logout, 58), Some("heartbeat timeout"));

    let report = run.finished().await;
    assert_eq!(
        statuses(&report),
        [
            (ActionKind::Recv, Status::Passed),
            (ActionKind::Pause, Status::Failed)
        ]
    );
    assert_eq!(
        failure(&report),
        (
            DetailKind::Session,
            "client sent nothing for 2400ms; no answer to TestRequest TEST-1".to_owned()
        )
    );
    assert_eq!(
        traffic(&report),
        [
            (Direction::Out, "Logon"),
            (Direction::Out, "Heartbeat"),
            (Direction::Out, "TestRequest"),
            (Direction::Out, "Logout"),
        ]
    );
    drop(client);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_answers_test_requests_passes() {
    let (run, address) = start(IDLE).await;
    let mut client = Client::log_on(address, "1").await;
    let mut seq = 2;
    let mut answered = 0;
    while answered < 2 {
        let message = client.recv().await;
        if get(&message, 35) == Some("1") {
            let id = get(&message, 112).unwrap().to_owned();
            client.send("0", seq, &[(112, &id)]).await;
            seq += 1;
            answered += 1;
        }
    }

    let report = run.finished().await;
    assert!(report.passed(), "{report}");
    let requests = traffic(&report)
        .iter()
        .filter(|m| **m == (Direction::Out, "TestRequest"))
        .count();
    assert_eq!(requests, 2, "{report}");
}

#[tokio::test(flavor = "multi_thread")]
async fn heartbeat_off_turns_the_timers_off() {
    let yaml = IDLE.replace(
        "protocol: fix44",
        "protocol: fix44\nsession:\n  heartbeat: off",
    );
    let (run, address) = start(&yaml).await;
    let client = Client::log_on(address, "1").await;

    let report = run.finished().await;
    assert!(report.passed(), "{report}");
    assert_eq!(traffic(&report), [(Direction::Out, "Logon")]);
    drop(client);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_heart_bt_int_of_zero_turns_the_timers_off() {
    let (run, address) = start(IDLE).await;
    let client = Client::log_on(address, "0").await;

    let report = run.finished().await;
    assert!(report.passed(), "{report}");
    assert_eq!(traffic(&report), [(Direction::Out, "Logon")]);
    drop(client);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_test_request_during_a_pause_is_answered_at_once() {
    let (run, address) = start(IDLE).await;
    let mut client = Client::log_on(address, "30").await;
    let asked = std::time::Instant::now();
    client.send("1", 2, &[(112, "T-1")]).await;
    let heartbeat = client.recv().await;
    assert_eq!(get(&heartbeat, 112), Some("T-1"));
    assert!(
        asked.elapsed() < Duration::from_secs(1),
        "{:?}",
        asked.elapsed()
    );

    let report = run.finished().await;
    assert!(report.passed(), "{report}");
    drop(client);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_logout_during_a_pause_goes_to_the_following_recv() {
    let yaml = r#"
name: logout_later
protocol: fix44
actions:
  - recv: Logon
  - pause: 300ms
  - recv: { Logout: { Text: bye } }
  - expect_close
"#;
    let (run, address) = start(yaml).await;
    let mut client = Client::log_on(address, "30").await;
    client.send("5", 2, &[(58, "bye")]).await;
    let logout = client.recv().await;
    assert_eq!(get(&logout, 35), Some("5"));
    client.close().await;

    let report = run.finished().await;
    assert!(report.passed(), "{report}");
    assert_eq!(
        traffic(&report),
        [(Direction::Out, "Logon"), (Direction::Out, "Logout")]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_header_check_failure_during_a_pause_fails_the_pause() {
    let yaml = r#"
name: too_low_in_pause
protocol: fix44
actions:
  - recv: Logon
  - pause: 2s
  - recv: NewOrderSingle
"#;
    let (run, address) = start(yaml).await;
    let mut client = Client::log_on(address, "30").await;
    client.send("D", 1, ORDER).await;
    let logout = client.recv().await;
    assert_eq!(get(&logout, 35), Some("5"));
    assert_eq!(
        get(&logout, 58),
        Some("MsgSeqNum too low, expecting 2 but received 1")
    );

    let report = run.finished().await;
    assert_eq!(
        statuses(&report),
        [
            (ActionKind::Recv, Status::Passed),
            (ActionKind::Pause, Status::Failed),
            (ActionKind::Recv, Status::Skipped),
        ]
    );
    let (kind, text) = failure(&report);
    assert_eq!(kind, DetailKind::Session);
    assert!(
        text.starts_with("MsgSeqNum 1 is too low, expected 2\n  received: "),
        "{text}"
    );
    drop(client);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_logout_that_the_scenario_sends_stops_the_timers() {
    let yaml = r#"
name: logout_first
protocol: fix44
actions:
  - recv: Logon
  - send: Logout
  - pause: 3s
"#;
    let (run, address) = start(yaml).await;
    let mut client = Client::log_on(address, "1").await;
    let logout = client.recv().await;
    assert_eq!(get(&logout, 35), Some("5"));

    let report = run.finished().await;
    assert!(report.passed(), "{report}");
    assert_eq!(traffic(&report), [(Direction::Out, "Logon")]);
    drop(client);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_gap_fill_lets_the_queued_message_through() {
    let (run, address) = start(LOGON_THEN_ORDER).await;
    let mut client = Client::log_on(address, "30").await;
    client.send("D", 4, ORDER).await;
    let request = client.recv().await;
    assert_eq!(get(&request, 7), Some("2"));
    client
        .send("4", 2, &[(43, "Y"), (123, "Y"), (36, "4")])
        .await;

    let report = run.finished().await;
    assert!(report.passed(), "{report}");
    assert_eq!(
        traffic(&report),
        [
            (Direction::Out, "Logon"),
            (Direction::Out, "ResendRequest"),
            (Direction::In, "SequenceReset"),
        ]
    );
    drop(client);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reset_moves_the_incoming_sequence() {
    let (run, address) = start(LOGON_THEN_ORDER).await;
    let mut client = Client::log_on(address, "30").await;
    client.send("4", 99, &[(36, "10")]).await;
    client.send("D", 10, ORDER).await;

    let report = run.finished().await;
    assert!(report.passed(), "{report}");
    drop(client);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_possible_duplicate_below_the_sequence_is_dropped() {
    let (run, address) = start(LOGON_THEN_ORDER).await;
    let mut client = Client::log_on(address, "30").await;
    client.send("0", 1, RESENT).await;
    client.send("D", 2, ORDER).await;

    let report = run.finished().await;
    assert!(report.passed(), "{report}");
    assert_eq!(
        traffic(&report),
        [(Direction::Out, "Logon"), (Direction::In, "Heartbeat")]
    );
    drop(client);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_resend_request_gets_application_messages_again() {
    let (run, address) = start(NEW_ORDER).await;
    let mut client = Client::log_on(address, "30").await;
    client.send("D", 2, ORDER).await;
    let report = client.recv().await;
    assert_eq!(get(&report, 34), Some("2"));
    let first_time = get(&report, 52).unwrap().to_owned();

    client.send("2", 3, &[(7, "1"), (16, "0")]).await;
    let gap_fill = client.recv().await;
    assert_eq!(get(&gap_fill, 35), Some("4"));
    assert_eq!(get(&gap_fill, 34), Some("1"));
    assert_eq!(get(&gap_fill, 43), Some("Y"));
    assert_eq!(get(&gap_fill, 123), Some("Y"));
    assert_eq!(get(&gap_fill, 36), Some("2"));
    let resent = client.recv().await;
    assert_eq!(get(&resent, 35), Some("8"));
    assert_eq!(get(&resent, 34), Some("2"));
    assert_eq!(get(&resent, 43), Some("Y"));
    assert_eq!(get(&resent, 122), Some(first_time.as_str()));
    assert_eq!(get(&resent, 11), Some("ORD-1"));
    let tags: Vec<u32> = resent.iter().map(|(tag, _)| *tag).collect();
    assert_eq!(&tags[..9], [8, 9, 35, 49, 56, 34, 52, 43, 122]);

    client.send("5", 4, &[]).await;
    client.recv().await;
    client.close().await;
    let report = run.finished().await;
    assert!(report.passed(), "{report}");
}

#[tokio::test(flavor = "multi_thread")]
async fn sparring_can_start_its_sequence_higher() {
    let yaml = LOGON_THEN_ORDER.replace(
        "protocol: fix44\n",
        "protocol: fix44\nsession: { next_out_seq_num: 20 }\n",
    );
    let (run, address) = start(&yaml).await;
    let mut client = Client::connect(address, "FIX.4.4").await;
    client.send("A", 1, &[(108, "30")]).await;
    let logon = client.recv().await;
    assert_eq!(get(&logon, 34), Some("20"));

    client.send("2", 2, &[(7, "1"), (16, "0")]).await;
    let gap_fill = client.recv().await;
    assert_eq!(get(&gap_fill, 35), Some("4"));
    assert_eq!(get(&gap_fill, 34), Some("1"));
    assert_eq!(get(&gap_fill, 36), Some("21"));
    client.send("D", 3, ORDER).await;

    let report = run.finished().await;
    assert!(report.passed(), "{report}");
    drop(client);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_logon_above_the_expected_sequence_gets_a_resend_request() {
    let yaml = LOGON_THEN_ORDER.replace(
        "protocol: fix44\n",
        "protocol: fix44\nsession: { next_in_seq_num: 5 }\n",
    );
    let (run, address) = start(&yaml).await;
    let mut client = Client::connect(address, "FIX.4.4").await;
    client.send("A", 10, &[(108, "30")]).await;
    let logon = client.recv().await;
    assert_eq!(get(&logon, 35), Some("A"));
    let request = client.recv().await;
    assert_eq!(get(&request, 35), Some("2"));
    assert_eq!(get(&request, 7), Some("5"));
    client
        .send("4", 5, &[(43, "Y"), (123, "Y"), (36, "10")])
        .await;
    client.send("D", 11, ORDER).await;

    let report = run.finished().await;
    assert!(report.passed(), "{report}");
    drop(client);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_changed_msg_seq_num_moves_the_sequence_on() {
    let yaml = r#"
name: skip_ahead
protocol: fix44
actions:
  - recv: Logon
  - send: { Heartbeat: { MsgSeqNum: 9 } }
  - send: Heartbeat
  - send: { Heartbeat: { MsgSeqNum: 1 } }
  - send: Heartbeat
"#;
    let (run, address) = start(yaml).await;
    let mut client = Client::log_on(address, "30").await;
    let mut numbers = Vec::new();
    for _ in 0..4 {
        numbers.push(get(&client.recv().await, 34).unwrap().to_owned());
    }
    assert_eq!(numbers, ["9", "10", "1", "11"]);

    let report = run.finished().await;
    assert!(report.passed(), "{report}");
    drop(client);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_message_must_be_a_logon_with_a_set_incoming_sequence() {
    let yaml = LOGON_THEN_ORDER.replace(
        "protocol: fix44\n",
        "protocol: fix44\nsession: { next_in_seq_num: 5 }\n",
    );
    let (run, address) = start(&yaml).await;
    let mut client = Client::connect(address, "FIX.4.4").await;
    client.send("D", 5, ORDER).await;

    let (kind, text) = failure(&run.finished().await);
    assert_eq!(kind, DetailKind::Session);
    assert!(
        text.starts_with("expected Logon first, got NewOrderSingle (D)"),
        "{text}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reset_on_logon_starts_both_sequences_at_one() {
    let yaml = LOGON_THEN_ORDER.replace(
        "protocol: fix44\n",
        "protocol: fix44\nsession: { next_out_seq_num: 20, next_in_seq_num: 5 }\n",
    );
    let (run, address) = start(&yaml).await;
    let mut client = Client::connect(address, "FIX.4.4").await;
    client.send("A", 1, &[(108, "30"), (141, "Y")]).await;
    let logon = client.recv().await;
    assert_eq!(get(&logon, 34), Some("1"));
    assert_eq!(get(&logon, 141), Some("Y"));
    client.send("D", 2, ORDER).await;

    let report = run.finished().await;
    assert!(report.passed(), "{report}");
    drop(client);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_gap_fill_that_goes_back_fails() {
    let (run, address) = start(LOGON_THEN_ORDER).await;
    let mut client = Client::log_on(address, "30").await;
    client
        .send("4", 2, &[(43, "Y"), (123, "Y"), (36, "2")])
        .await;

    let (kind, text) = failure(&run.finished().await);
    assert_eq!(kind, DetailKind::Session);
    assert!(
        text.starts_with("SequenceReset NewSeqNo 2 must be more than MsgSeqNum 2"),
        "{text}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn each_new_gap_gets_one_resend_request() {
    let yaml = r#"
name: two_gaps
protocol: fix44
actions:
  - recv: Logon
  - recv: NewOrderSingle
  - recv: NewOrderSingle
"#;
    let (run, address) = start(yaml).await;
    let mut client = Client::log_on(address, "30").await;
    client.send("0", 3, &[]).await;
    client.send("0", 4, &[]).await;
    let request = client.recv().await;
    assert_eq!(get(&request, 7), Some("2"));
    client.send("D", 2, &[RESENT, ORDER].concat()).await;

    client.send("0", 7, &[]).await;
    let request = client.recv().await;
    assert_eq!(get(&request, 35), Some("2"));
    assert_eq!(get(&request, 7), Some("5"));
    client
        .send("4", 5, &[(43, "Y"), (123, "Y"), (36, "6")])
        .await;
    client.send("D", 6, &[RESENT, ORDER].concat()).await;

    let report = run.finished().await;
    assert!(report.passed(), "{report}");
    let requests = traffic(&report)
        .iter()
        .filter(|m| **m == (Direction::Out, "ResendRequest"))
        .count();
    assert_eq!(requests, 2, "{report}");
    drop(client);
}

/// An order with two parties: a NoPartyIDs (453) group.
const ORDER_WITH_PARTIES: &[(u32, &str)] = &[
    (11, "ORD-1"),
    (1, "ACC"),
    (453, "2"),
    (448, "DESK-7"),
    (447, "D"),
    (452, "1"),
    (448, "TRADER-9"),
    (447, "D"),
    (452, "11"),
    (55, "BTC-USD"),
    (54, "1"),
    (38, "100"),
    (40, "1"),
    (60, "20261212-10:00:00"),
];

/// Logs on, sends `order` and returns what sparring reports.
async fn play_order(yaml: &str, order: &[(u32, &str)]) -> Report {
    let (run, address) = start(yaml).await;
    let mut client = Client::log_on(address, "30").await;
    client.send("D", 2, order).await;
    let report = run.finished().await;
    drop(client);
    report
}

fn expect_parties(parties: &str) -> String {
    format!(
        r#"
name: parties
protocol: fix44
actions:
  - recv: Logon
  - recv:
      NewOrderSingle:
        ClOrdID: ORD-1
        NoPartyIDs: {parties}
        Side: Buy
"#
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recv_matches_group_entries_in_order() {
    let yaml = expect_parties(
        "[ { PartyID: DESK-7, PartyRole: ExecutingFirm }, { PartyRole: OrderOriginationTrader } ]",
    );
    let report = play_order(&yaml, ORDER_WITH_PARTIES).await;
    assert!(report.passed(), "{report}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_group_mismatch_names_the_entry() {
    let yaml =
        expect_parties("[ { PartyID: DESK-7 }, { PartyID: TRADER-9, PartyRole: ClientID } ]");
    let (kind, text) = failure(&play_order(&yaml, ORDER_WITH_PARTIES).await);
    assert_eq!(kind, DetailKind::Mismatch);
    assert!(
        text.starts_with(
            "NewOrderSingle (D) did not match:\n  NoPartyIDs (453)[1] PartyRole (452): \
             expected 3 (CLIENT_ID); got 11 (ORDER_ORIGINATION_TRADER)\n  received: "
        ),
        "{text}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_group_with_another_count_fails() {
    let yaml = expect_parties("[ { PartyID: DESK-7 } ]");
    let (_, text) = failure(&play_order(&yaml, ORDER_WITH_PARTIES).await);
    assert!(
        text.contains("\n  NoPartyIDs (453): expected 1 entry; got 2\n"),
        "{text}"
    );

    let (_, text) = failure(&play_order(&yaml, ORDER).await);
    assert!(
        text.contains("\n  NoPartyIDs (453): expected 1 entry; missing\n"),
        "{text}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_list_expects_no_entries() {
    let report = play_order(&expect_parties("[]"), ORDER).await;
    assert!(report.passed(), "{report}");

    let (_, text) = failure(&play_order(&expect_parties("[]"), ORDER_WITH_PARTIES).await);
    assert!(
        text.contains("\n  NoPartyIDs (453): expected 0 entries; got 2\n"),
        "{text}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_writes_groups_in_dictionary_order() {
    let yaml = r#"
name: send_parties
protocol: fix44
actions:
  - recv: Logon
  - send:
      ExecutionReport:
        ClOrdID: ORD-1
        NoPartyIDs:
          - { PartyRole: ExecutingFirm, PartyIDSource: D, PartyID: DESK-7 }
          - PartyID: TRADER-9
            NoPartySubIDs:
              - { PartySubIDType: Person, PartySubID: Jo }
        Side: Buy
"#;
    let (run, address) = start(yaml).await;
    let mut client = Client::log_on(address, "30").await;
    let report = client.recv().await;
    let body: Vec<(u32, &str)> = report
        .iter()
        .skip_while(|(tag, _)| *tag != 11)
        .take_while(|(tag, _)| *tag != 10)
        .map(|(tag, value)| (*tag, value.as_str()))
        .collect();
    assert_eq!(
        body,
        [
            (11, "ORD-1"),
            (453, "2"),
            (448, "DESK-7"),
            (447, "D"),
            (452, "1"),
            (448, "TRADER-9"),
            (802, "1"),
            (523, "Jo"),
            (803, "2"),
            (54, "1"),
        ]
    );

    assert!(run.finished().await.passed());
    drop(client);
}

const ECHO_PARTY: &str = r#"
name: echo_party
protocol: fix44
actions:
  - recv: Logon
  - recv: NewOrderSingle
    as: order
  - send:
      ExecutionReport:
        ClOrdID: "{{order.ClOrdID}}"
        NoPartyIDs:
          - PartyID: "{{order.NoPartyIDs[1].PartyID}}"
            PartyRole: "{{order.NoPartyIDs[1].452}}"
"#;

#[tokio::test(flavor = "multi_thread")]
async fn a_template_reads_a_group_entry() {
    let (run, address) = start(ECHO_PARTY).await;
    let mut client = Client::log_on(address, "30").await;
    client.send("D", 2, ORDER_WITH_PARTIES).await;
    let report = client.recv().await;
    assert_eq!(get(&report, 448), Some("TRADER-9"));
    assert_eq!(get(&report, 452), Some("11"));

    assert!(run.finished().await.passed());
    drop(client);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_template_on_a_missing_entry_fails_the_send() {
    let (kind, text) = failure(&play_order(ECHO_PARTY, ORDER).await);
    assert_eq!(kind, DetailKind::Template);
    assert_eq!(text, "order has no NoPartyIDs[1].PartyID (448)");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_count_that_disagrees_with_the_entries_fails() {
    let yaml = expect_parties("[ { PartyID: DESK-7 }, { PartyID: TRADER-9 } ]");
    let three = ORDER_WITH_PARTIES
        .iter()
        .map(|&(tag, value)| if tag == 453 { (453, "3") } else { (tag, value) })
        .collect::<Vec<_>>();
    let (_, text) = failure(&play_order(&yaml, &three).await);
    assert!(
        text.contains("\n  NoPartyIDs (453): count 3, but 2 entries start with PartyID (448)\n"),
        "{text}"
    );

    // Entries must start with the delimiter, so the codec finds none here.
    let out_of_order: &[(u32, &str)] = &[
        (11, "ORD-1"),
        (453, "1"),
        (452, "1"),
        (448, "DESK-7"),
        (54, "1"),
    ];
    let (_, text) = failure(&play_order(&expect_parties("[]"), out_of_order).await);
    assert!(
        text.contains("\n  NoPartyIDs (453): count 1, but 0 entries start with PartyID (448)\n"),
        "{text}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_resend_keeps_the_groups() {
    let yaml = r#"
name: resend_parties
protocol: fix44
actions:
  - recv: Logon
  - send:
      ExecutionReport:
        ClOrdID: ORD-1
        NoPartyIDs: [ { PartyID: DESK-7, PartyRole: ExecutingFirm }, { PartyID: TRADER-9 } ]
  - recv: Logout
"#;
    let (run, address) = start(yaml).await;
    let mut client = Client::log_on(address, "30").await;
    let first = client.recv().await;
    client.send("2", 2, &[(7, "2"), (16, "0")]).await;
    let resent = client.recv().await;
    let group = |message: &[(u32, String)]| {
        message
            .iter()
            .skip_while(|(tag, _)| *tag != 453)
            .take_while(|(tag, _)| *tag != 10)
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(get(&resent, 43), Some("Y"));
    assert_eq!(group(&resent), group(&first));
    assert_eq!(group(&resent).len(), 4, "{resent:?}");
    client.send("5", 3, &[]).await;

    assert!(run.finished().await.passed());
    drop(client);
}

const RECONNECT: &str = r#"
name: reconnect
protocol: fix44
messages:
  ack:
    ExecutionReport:
      OrderID: EX-1
      ExecID: EX-1-1
      ExecType: New
      OrdStatus: New
      ClOrdID: "{{order.ClOrdID}}"
      Side: "{{order.Side}}"
actions:
  - recv: NewOrderSingle
    as: order
  - send: ack
    drop: true
  - close
  - expect_reconnect
  - recv: Logout
  - expect_close
"#;

impl Client {
    /// Waits until sparring closes the connection, and returns what came first.
    async fn closed_by_sparring(mut self) -> Vec<u8> {
        let mut rest = std::mem::take(&mut self.buffer);
        tokio::time::timeout(Duration::from_secs(2), self.stream.read_to_end(&mut rest))
            .await
            .expect("sparring closes within 2s")
            .unwrap();
        rest
    }
}

/// The text of each action's detail, `-` for none.
fn details(report: &Report) -> Vec<String> {
    report.scenarios[0].connections[0]
        .actions
        .iter()
        .map(|a| a.detail.as_ref().map_or("-".into(), |d| d.text.clone()))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dropped_message_comes_again_after_a_reconnect() {
    let (run, address) = start(RECONNECT).await;
    let mut client = Client::log_on(address, "30").await;
    client.send("D", 2, ORDER).await;
    assert_eq!(client.closed_by_sparring().await, b"", "the ack is dropped");

    let mut client = Client::connect(address, "FIX.4.4").await;
    client.send("A", 3, &[(98, "0"), (108, "30")]).await;
    let logon = client.recv().await;
    assert_eq!(get(&logon, 35), Some("A"));
    assert_eq!(get(&logon, 34), Some("3"), "the dropped ack used up 2");
    client.send("2", 4, &[(7, "2"), (16, "0")]).await;
    let ack = client.recv().await;
    assert_eq!(get(&ack, 35), Some("8"));
    assert_eq!(get(&ack, 34), Some("2"));
    assert_eq!(get(&ack, 43), Some("Y"));
    assert_eq!(get(&ack, 11), Some("ORD-1"));
    let gap_fill = client.recv().await;
    assert_eq!(
        get(&gap_fill, 35),
        Some("4"),
        "the Logon reply is a gap fill"
    );
    assert_eq!(get(&gap_fill, 36), Some("4"));
    client.send("5", 5, &[]).await;
    let logout = client.recv().await;
    assert_eq!(get(&logout, 35), Some("5"));
    assert_eq!(get(&logout, 34), Some("4"));
    let peer = client.stream.local_addr().unwrap();
    client.close().await;

    let report = run.finished().await;
    assert!(report.passed(), "{report}");
    assert_eq!(report.scenarios[0].connections.len(), 1);
    assert!(report.scenarios[0].failures.is_empty(), "{report}");
    assert_eq!(
        statuses(&report),
        [
            (ActionKind::Recv, Status::Passed),
            (ActionKind::Send, Status::Passed),
            (ActionKind::Close, Status::Passed),
            (ActionKind::ExpectReconnect, Status::Passed),
            (ActionKind::Recv, Status::Passed),
            (ActionKind::ExpectClose, Status::Passed),
        ]
    );
    assert_eq!(
        details(&report)[1..4],
        [
            "dropped MsgSeqNum 2; sparring did not write it".to_owned(),
            "-".to_owned(),
            format!("client reconnected from {peer}"),
        ]
    );
}

const CLIENT_RECONNECTS: &str = r#"
name: client_reconnects
protocol: fix44
actions:
  - recv: NewOrderSingle
  - expect_close
  - expect_reconnect:
    timeout: 1s
  - recv: NewOrderSingle
"#;

#[tokio::test(flavor = "multi_thread")]
async fn a_client_can_connect_again_before_it_drops_the_old_connection() {
    let (run, address) = start(CLIENT_RECONNECTS).await;
    let mut client = Client::log_on(address, "30").await;
    client.send("D", 2, ORDER).await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    // Connects before the old connection ends: expect_close waits for a
    // reconnect from its start, so this socket is not an extra one.
    let new_client = Client::connect(address, "FIX.4.4").await;
    client.close().await;
    let mut client = new_client;
    client.send("A", 3, &[(98, "0"), (108, "30")]).await;
    let logon = client.recv().await;
    assert_eq!(get(&logon, 34), Some("2"));
    client.send("D", 4, ORDER).await;

    let report = run.finished().await;
    assert!(report.passed(), "{report}");
    assert!(report.scenarios[0].failures.is_empty(), "{report}");
    drop(client);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_does_not_reconnect_fails() {
    let (run, address) = start(CLIENT_RECONNECTS).await;
    let mut client = Client::log_on(address, "30").await;
    client.send("D", 2, ORDER).await;
    client.close().await;

    let report = run.finished().await;
    assert!(!report.passed());
    assert_eq!(
        failure(&report),
        (
            DetailKind::Timeout,
            "client did not reconnect within 1s".to_owned()
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_connection_while_the_first_is_open_is_an_extra_one() {
    let (run, address) = start(CLIENT_RECONNECTS).await;
    let mut client = Client::log_on(address, "30").await;
    let extra = Client::connect(address, "FIX.4.4").await;
    assert_eq!(extra.closed_by_sparring().await, b"");
    client.send("D", 2, ORDER).await;
    client.close().await;

    let report = run.finished().await;
    assert!(!report.passed());
    assert!(
        matches!(
            report.scenarios[0].failures[..],
            [sparring_core::ScenarioFailure::UnexpectedConnection { number: 2, .. }]
        ),
        "{report}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn after_a_reconnect_the_logon_comes_first_and_in_sequence() {
    let (run, address) = start(CLIENT_RECONNECTS).await;
    let mut client = Client::log_on(address, "30").await;
    client.send("D", 2, ORDER).await;
    client.close().await;
    let mut client = Client::connect(address, "FIX.4.4").await;
    client.send("D", 3, ORDER).await;
    let report = run.finished().await;
    assert_eq!(
        failure(&report).1.lines().next(),
        Some("expected Logon first, got NewOrderSingle (D)")
    );
    drop(client);

    let (run, address) = start(CLIENT_RECONNECTS).await;
    let mut client = Client::log_on(address, "30").await;
    client.send("D", 2, ORDER).await;
    client.close().await;
    let mut client = Client::connect(address, "FIX.4.4").await;
    client.send("A", 1, &[(98, "0"), (108, "30")]).await;
    let logout = client.recv().await;
    assert_eq!(get(&logout, 35), Some("5"));
    let report = run.finished().await;
    assert_eq!(
        failure(&report).1.lines().next(),
        Some("MsgSeqNum 1 is too low, expected 3")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn held_messages_do_not_survive_a_reconnect() {
    let (run, address) = start(CLIENT_RECONNECTS).await;
    let mut client = Client::log_on(address, "30").await;
    client.send("D", 2, ORDER).await;
    client.send("D", 4, ORDER).await;
    let resend = client.recv().await;
    assert_eq!(get(&resend, 35), Some("2"));
    assert_eq!(get(&resend, 7), Some("3"));
    client.close().await;

    let mut client = Client::connect(address, "FIX.4.4").await;
    client.send("A", 5, &[(98, "0"), (108, "30")]).await;
    assert_eq!(get(&client.recv().await, 35), Some("A"));
    let resend = client.recv().await;
    assert_eq!(get(&resend, 35), Some("2"), "a new ResendRequest");
    assert_eq!(get(&resend, 7), Some("3"));
    client.send("4", 3, &[(123, "Y"), (36, "6")]).await;
    client.send("D", 6, ORDER).await;

    let report = run.finished().await;
    assert!(report.passed(), "{report}");
    drop(client);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dropped_session_message_becomes_a_gap_fill() {
    let yaml = r#"
name: dropped_heartbeat
protocol: fix44
actions:
  - recv: Logon
  - send: Heartbeat
    drop: true
  - send: Heartbeat
  - recv: ResendRequest
"#;
    let (run, address) = start(yaml).await;
    let mut client = Client::log_on(address, "30").await;
    let heartbeat = client.recv().await;
    assert_eq!(get(&heartbeat, 34), Some("3"));
    client.send("2", 2, &[(7, "2"), (16, "2")]).await;
    let gap_fill = client.recv().await;
    assert_eq!(get(&gap_fill, 35), Some("4"));
    assert_eq!(get(&gap_fill, 34), Some("2"));
    assert_eq!(get(&gap_fill, 36), Some("3"));

    let report = run.finished().await;
    assert!(report.passed(), "{report}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reset_on_logon_after_a_reconnect_starts_at_one() {
    let (run, address) = start(CLIENT_RECONNECTS).await;
    let mut client = Client::log_on(address, "30").await;
    client.send("D", 2, ORDER).await;
    client.close().await;

    let mut client = Client::connect(address, "FIX.4.4").await;
    client
        .send("A", 1, &[(98, "0"), (108, "30"), (141, "Y")])
        .await;
    let logon = client.recv().await;
    assert_eq!(get(&logon, 34), Some("1"));
    assert_eq!(get(&logon, 141), Some("Y"));
    client.send("D", 2, ORDER).await;

    let report = run.finished().await;
    assert!(report.passed(), "{report}");
    drop(client);
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_session_expect_reconnect_only_waits_for_the_socket() {
    let yaml = r#"
name: scripted_reconnect
protocol: fix44
session: none
actions:
  - recv: { Logon: { MsgSeqNum: 1 } }
  - close
  - expect_reconnect
  - recv: { Logon: { MsgSeqNum: 7 } }
"#;
    let (run, address) = start(yaml).await;
    let mut client = Client::connect(address, "FIX.4.4").await;
    client.send("A", 1, &[(98, "0"), (108, "30")]).await;
    assert_eq!(client.closed_by_sparring().await, b"", "no Logon reply");

    let mut client = Client::connect(address, "FIX.4.4").await;
    client.send("A", 7, &[(98, "0"), (108, "30")]).await;

    let report = run.finished().await;
    assert!(report.passed(), "{report}");
    drop(client);
}
