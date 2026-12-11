//! Run behaviour, rule by rule (local/specs/run-behaviour.md), against real TCP clients.

// Tests may unwrap: a panic is the failure report (see CLAUDE.md).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{net::SocketAddr, time::Duration};

use sparring_core::{
    ActionKind, DetailKind, Report, Run, RunOutcome, Scenario, ScenarioFailure, StartError, Status,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::sleep,
};

const ECHO: &str = r#"
name: echo
protocol: raw
messages:
  hello: "HELLO\n"
  welcome: "WELCOME\n"
  ping: "PING\n"
actions:
  - recv: hello
  - send: welcome
  - recv: ping
"#;

fn scenario(yaml: &str) -> Scenario {
    Scenario::from_yaml(yaml).unwrap_or_else(|err| panic!("{err}"))
}

async fn start(yaml: &str) -> (Run, SocketAddr) {
    start_with_timeout(yaml, Duration::from_secs(5)).await
}

async fn start_with_timeout(yaml: &str, timeout: Duration) -> (Run, SocketAddr) {
    let scenario = scenario(yaml);
    let name = scenario.name().unwrap().to_owned();
    let run = Run::builder()
        .scenario(scenario)
        .unwrap()
        .timeout(timeout)
        .start()
        .await
        .unwrap();
    let addr = run.address(&name).unwrap();
    (run, addr)
}

async fn read_exactly(stream: &mut TcpStream, len: usize) -> Vec<u8> {
    let mut buf = vec![0; len];
    stream.read_exact(&mut buf).await.unwrap();
    buf
}

fn statuses(report: &Report) -> Vec<(ActionKind, Status)> {
    report.scenarios[0].connections[0]
        .actions
        .iter()
        .map(|a| (a.kind, a.status))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn completes_expected_actions() {
    let (run, addr) = start(ECHO).await;

    let mut client = TcpStream::connect(addr).await.unwrap();
    client.write_all(b"HELLO\n").await.unwrap();
    assert_eq!(read_exactly(&mut client, 8).await, b"WELCOME\n");
    client.write_all(b"PING\n").await.unwrap();

    let report = run.finished().await;
    assert!(report.passed(), "{report}");
    assert_eq!(report.outcome, RunOutcome::Finished);
    assert_eq!(
        statuses(&report),
        [
            (ActionKind::Recv, Status::Passed),
            (ActionKind::Send, Status::Passed),
            (ActionKind::Recv, Status::Passed),
        ]
    );
    // §5.3: sparring closes the connection once the actions are over.
    assert_eq!(client.read(&mut [0; 1]).await.unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn every_connection_plays_the_scenario_on_its_own() {
    let (run, addr) = start("name: multi\nprotocol: raw\nconnections: 3\nmessages: {hi: HI}\nactions: [recv: hi, send: hi]").await;

    let mut clients = Vec::new();
    for _ in 0..3 {
        clients.push(TcpStream::connect(addr).await.unwrap());
    }
    for client in &mut clients {
        client.write_all(b"HI").await.unwrap();
        assert_eq!(read_exactly(client, 2).await, b"HI");
    }

    let report = run.finished().await;
    assert!(report.passed(), "{report}");
    let numbers: Vec<_> = report.scenarios[0]
        .connections
        .iter()
        .map(|c| c.number)
        .collect();
    assert_eq!(numbers, [1, 2, 3]);
    let junit = report.junit();
    for k in 1..=3 {
        assert!(
            junit.contains(&format!("<testsuite name=\"multi (connection {k})\"")),
            "{junit}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn mismatch_fails_fast_and_skips_the_rest() {
    let (run, addr) = start(ECHO).await;

    let mut client = TcpStream::connect(addr).await.unwrap();
    // Wrong from the second byte; the connection stays open, so only failing
    // fast can end this before the recv timeout.
    client.write_all(b"HE").await.unwrap();
    client.write_all(b"X").await.unwrap();

    let report = tokio::time::timeout(Duration::from_secs(2), run.finished())
        .await
        .expect("a mismatch must not wait for the rest of the message");
    assert!(!report.passed());
    assert_eq!(
        statuses(&report),
        [
            (ActionKind::Recv, Status::Failed),
            (ActionKind::Send, Status::Skipped),
            (ActionKind::Recv, Status::Skipped),
        ]
    );
    let detail = report.scenarios[0].connections[0].actions[0]
        .detail
        .clone()
        .unwrap();
    assert_eq!(detail.kind, DetailKind::Mismatch);
    assert_eq!(
        detail.text,
        "mismatch at byte 2 of 6\n  expected: 48 45 [4c] 4c 4f 0a\n  received: 48 45 [58]"
    );
    assert!(
        report
            .to_string()
            .contains("#1 recv 'hello' failed: mismatch at byte 2 of 6")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn recv_times_out() {
    let (run, addr) = start(
        "name: slow\nprotocol: raw\nmessages: {a: AB}\nactions:\n  - recv: a\n    timeout: 200ms",
    )
    .await;

    let mut client = TcpStream::connect(addr).await.unwrap();
    client.write_all(b"A").await.unwrap();

    let report = run.finished().await;
    let detail = report.scenarios[0].connections[0].actions[0]
        .detail
        .clone()
        .unwrap();
    assert_eq!(detail.kind, DetailKind::Timeout);
    assert_eq!(
        detail.text,
        "no complete message within 200ms\n  received so far (1 bytes): 41"
    );
    drop(client);
}

#[tokio::test(flavor = "multi_thread")]
async fn client_closing_early_fails_the_recv() {
    let (run, addr) = start(ECHO).await;

    let mut client = TcpStream::connect(addr).await.unwrap();
    client.write_all(b"HEL").await.unwrap();
    drop(client);

    let report = run.finished().await;
    let action = &report.scenarios[0].connections[0].actions[0];
    assert_eq!(action.status, Status::Failed);
    let detail = action.detail.clone().unwrap();
    assert_eq!(detail.kind, DetailKind::Closed);
    assert!(detail.text.starts_with("client "), "{}", detail.text);
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_skips_what_is_left() {
    let (run, addr) = start(ECHO).await;
    let _client = TcpStream::connect(addr).await.unwrap();
    sleep(Duration::from_millis(100)).await;

    run.stop_handle().stop();
    let report = run.finished().await;
    assert_eq!(report.outcome, RunOutcome::Stopped);
    assert!(!report.passed());
    let actions = &report.scenarios[0].connections[0].actions;
    assert!(actions.iter().all(|a| a.status == Status::Skipped));
    assert_eq!(
        actions[0].detail.as_ref().unwrap().kind,
        DetailKind::RunStopped
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn run_timeout_fails_the_current_action() {
    let (run, addr) = start_with_timeout(
        "name: paused\nprotocol: raw\nmessages: {a: A}\nactions: [pause: 10s, recv: a]",
        Duration::from_millis(300),
    )
    .await;
    let _client = TcpStream::connect(addr).await.unwrap();

    let report = run.finished().await;
    assert_eq!(report.outcome, RunOutcome::TimedOut);
    // The pause isn't an assertion, but failing during it still fails the run.
    assert!(!report.passed());
    let actions = &report.scenarios[0].connections[0].actions;
    assert_eq!(actions[0].status, Status::Failed);
    assert_eq!(
        actions[0].detail.as_ref().unwrap().text,
        "run timed out during pause 10s"
    );
    assert_eq!(actions[1].status, Status::Skipped);
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_connections_fail_the_scenario() {
    let (run, addr) = start_with_timeout(
        "name: pair\nprotocol: raw\nconnections: 2\nactions: [close]",
        Duration::from_millis(300),
    )
    .await;
    let mut client = TcpStream::connect(addr).await.unwrap();
    assert_eq!(client.read(&mut [0; 1]).await.unwrap(), 0);

    let report = run.finished().await;
    assert_eq!(report.outcome, RunOutcome::TimedOut);
    assert!(!report.passed());
    assert_eq!(
        report.scenarios[0].failures,
        [ScenarioFailure::NeverConnected {
            connection: 2,
            of: 2
        }]
    );
    let junit = report.junit();
    assert!(
        junit.contains("<testsuite name=\"pair (connection 2)\""),
        "{junit}"
    );
    assert!(
        junit.contains("client never connected (connection 2 of 2)"),
        "{junit}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn extra_connections_fail_the_scenario() {
    let (run, addr) = start("name: single\nprotocol: raw\nactions: [pause: 300ms]").await;

    let _first = TcpStream::connect(addr).await.unwrap();
    sleep(Duration::from_millis(50)).await;
    let mut second = TcpStream::connect(addr).await.unwrap();
    assert_eq!(
        second.read(&mut [0; 1]).await.unwrap_or(0),
        0,
        "extra connection is closed"
    );

    let report = run.finished().await;
    assert!(!report.passed());
    assert!(matches!(
        report.scenarios[0].failures[..],
        [ScenarioFailure::UnexpectedConnection { number: 2, .. }]
    ));
    assert!(report.junit().contains("single (unexpected connection 2)"));
}

#[tokio::test(flavor = "multi_thread")]
async fn leftover_data_only_warns() {
    let (run, addr) =
        start("name: extra\nprotocol: raw\nmessages: {ping: PING}\nactions: [recv: ping]").await;

    let mut client = TcpStream::connect(addr).await.unwrap();
    client.write_all(b"PINGPING").await.unwrap();

    let report = run.finished().await;
    assert!(report.passed(), "{report}");
    let warnings: Vec<_> = report.warnings().map(ToString::to_string).collect();
    assert_eq!(
        warnings,
        ["extra connection 1: unexpected data after last action: 4 bytes\n  received: 50 49 4e 47"]
    );
    assert!(
        report
            .junit()
            .contains("<system-out>extra connection 1: unexpected data")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn expect_close_outcomes() {
    let yaml = "name: bye\nprotocol: raw\nactions:\n  - expect_close:\n    timeout: 300ms";

    let (run, addr) = start(yaml).await;
    drop(TcpStream::connect(addr).await.unwrap());
    let report = run.finished().await;
    assert!(report.passed(), "{report}");

    let (run, addr) = start(yaml).await;
    let mut client = TcpStream::connect(addr).await.unwrap();
    client.write_all(b"?").await.unwrap();
    let report = run.finished().await;
    let detail = report.scenarios[0].connections[0].actions[0]
        .detail
        .clone()
        .unwrap();
    assert_eq!(detail.kind, DetailKind::UnexpectedData);
    assert_eq!(
        detail.text,
        "expected the client to close, but it sent 1 bytes\n  received: 3f"
    );

    let (run, addr) = start(yaml).await;
    let _client = TcpStream::connect(addr).await.unwrap();
    let report = run.finished().await;
    let detail = report.scenarios[0].connections[0].actions[0]
        .detail
        .clone()
        .unwrap();
    assert_eq!(detail.kind, DetailKind::Timeout);
}

#[tokio::test(flavor = "multi_thread")]
async fn scenarios_run_side_by_side_on_their_own_ports() {
    let orders = scenario("name: orders\nprotocol: raw\nmessages: {o: ORDER}\nactions: [recv: o]");
    let cancels =
        scenario("name: cancels\nprotocol: raw\nmessages: {c: CANCEL}\nactions: [recv: c]");
    let run = Run::builder()
        .scenario(orders)
        .unwrap()
        .scenario(cancels)
        .unwrap()
        .start()
        .await
        .unwrap();
    let orders_addr = run.address("orders").unwrap();
    let cancels_addr = run.address("cancels").unwrap();
    assert_ne!(orders_addr.port(), cancels_addr.port());

    let mut cancel = TcpStream::connect(cancels_addr).await.unwrap();
    let mut order = TcpStream::connect(orders_addr).await.unwrap();
    cancel.write_all(b"CANCEL").await.unwrap();
    order.write_all(b"ORDER").await.unwrap();

    let report = run.finished().await;
    assert!(report.passed(), "{report}");
    assert_eq!(report.outcome, RunOutcome::Finished);
}

#[tokio::test(flavor = "multi_thread")]
async fn start_rejects_bad_runs() {
    let named = || scenario("name: a\nprotocol: raw\nactions: [close]");
    let unnamed = scenario("protocol: raw\nactions: [close]");

    let err = Run::builder()
        .scenario(named())
        .unwrap()
        .scenario(named())
        .unwrap()
        .start()
        .await;
    assert!(matches!(err, Err(StartError::DuplicateName(name)) if name == "a"));

    let err = Run::builder()
        .scenario(unnamed.clone())
        .unwrap()
        .start()
        .await;
    assert!(matches!(err, Err(StartError::MissingName)));
    let ok = Run::builder()
        .scenario(unnamed.named("b"))
        .unwrap()
        .start()
        .await;
    assert!(ok.is_ok());

    let err = Run::builder().start().await;
    assert!(matches!(err, Err(StartError::NoScenarios)));

    let err = Run::builder()
        .scenario(named())
        .unwrap()
        .timeout(Duration::ZERO)
        .start()
        .await;
    assert!(matches!(err, Err(StartError::ZeroTimeout)));

    // §1.3: one bind failure stops the run and releases what was bound.
    let taken = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let taken_port = taken.local_addr().unwrap().port();
    let free_port = {
        let probe = TcpListener::bind("127.0.0.1:0").await.unwrap();
        probe.local_addr().unwrap().port()
    };
    let err = Run::builder()
        .scenario_on(
            scenario("name: first\nprotocol: raw\nactions: [close]"),
            free_port,
        )
        .unwrap()
        .scenario_on(
            scenario("name: second\nprotocol: raw\nactions: [close]"),
            taken_port,
        )
        .unwrap()
        .start()
        .await;
    assert!(matches!(err, Err(StartError::Bind { scenario, .. }) if scenario == "second"));
    TcpListener::bind(("127.0.0.1", free_port))
        .await
        .expect("the first scenario's port is released");
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_a_finished_run_changes_nothing() {
    let (run, addr) = start("name: quick\nprotocol: raw\nactions: [close]").await;
    let stop = run.stop_handle();
    let mut client = TcpStream::connect(addr).await.unwrap();
    assert_eq!(client.read(&mut [0; 1]).await.unwrap(), 0);

    let report = run.finished().await;
    stop.stop();
    assert_eq!(report.outcome, RunOutcome::Finished);
    assert!(report.passed(), "{report}");
}

#[tokio::test(flavor = "multi_thread")]
async fn leftover_data_sent_separately_is_seen() {
    let (run, addr) = start(
        "name: late\nprotocol: raw\nmessages: {ping: PING}\nactions: [recv: ping, pause: 200ms]",
    )
    .await;

    let mut client = TcpStream::connect(addr).await.unwrap();
    client.write_all(b"PING").await.unwrap();
    sleep(Duration::from_millis(30)).await;
    client.write_all(b"JUNK").await.unwrap();

    let report = run.finished().await;
    assert!(report.passed(), "{report}");
    let warnings: Vec<_> = report.warnings().map(|w| w.message.clone()).collect();
    assert_eq!(
        warnings,
        ["late connection 1: unexpected data after last action: 4 bytes"]
    );
    // The unread data was drained first, so the client sees a normal close.
    assert_eq!(client.read(&mut [0; 1]).await.unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn junit_marks_failures_and_skips() {
    let (run, addr) = start(ECHO).await;
    let mut client = TcpStream::connect(addr).await.unwrap();
    client.write_all(b"HELLO?").await.unwrap();

    let junit = run.finished().await.junit();
    assert!(junit.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuites name=\"sparring\" tests=\"2\" failures=\"1\" errors=\"0\" skipped=\"1\""), "{junit}");
    assert!(
        junit.contains("<testcase classname=\"echo\" name=\"#1 recv 'hello'\""),
        "{junit}"
    );
    assert!(
        junit.contains("<failure type=\"mismatch\" message=\"mismatch at byte 5 of 6\">"),
        "{junit}"
    );
    assert!(
        junit.contains("<skipped message=\"skipped after an earlier failure\"/>"),
        "{junit}"
    );
    // Only assertions (and failing actions) are test cases: the passing send isn't.
    assert!(!junit.contains("send 'welcome'"), "{junit}");
}
