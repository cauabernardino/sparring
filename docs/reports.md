# Reports

Each run makes a report. The report shows what each action did, for each scenario and each client connection.

- The CLI prints the report.
- Python returns it as `run.report`.
- Rust returns it from `run.finished().await`.
- All three write the same JUnit.

```text
FAILED: run finished after 0.085s
multi (127.0.0.1:6020)
  connection 1: 4/4 assertions passed
  connection 2: 2/4 assertions passed
    #5 recv 'get_greeting' failed: mismatch at byte 14 of 27
      expected: 2a 32 0d 0a 24 33 0d 0a 47 45 54 0d 0a 24 [38] 0d 0a 67 72 65 65 74 69 6e 67 0d 0a
      received: 2a 32 0d 0a 24 33 0d 0a 47 45 54 0d 0a 24 [37] 0d 0a 67 72 65 74 69 6e 67 0d 0a
  connection 3: 4/4 assertions passed
  unexpected connection #4 from 127.0.0.1:58064
```

## When a run passes

A run **passes** when all these conditions are true:

- Each scenario had all its expected clients, and no extra clients.
- No action failed and no action had an error. This includes `send`.
- sparring skipped no assertion.

Warnings never cause a run to fail.

## Structure

Rust (fields and methods) and Python (attributes) use the same names:

```text
Report
├── outcome          finished | timed_out | stopped
├── duration
├── passed           Rust: passed(); Python: .passed and .assert_passed()
├── warnings         all the warnings, in one list
├── junit()          JUnit XML; write_junit(path) writes it
└── scenarios[]
    ├── name, address, expected_connections
    ├── failures[]   a client did not connect (k of N), unexpected connection #k
    ├── warnings[]   found when sparring loaded the scenario
    └── connections[]
        ├── number   1, 2, … in the order that the clients connected
        ├── peer
        ├── warnings[]   for example, data after the last action
        ├── session[]    FIX: the messages that the session handled
        └── actions[]    all the actions, in order
            ├── index, kind, message, label    label: "#3 recv 'ping'"
            ├── status       passed | failed | error | skipped
            ├── started, duration
            └── detail       kind + text (Python: detail_kind, detail)
```

## Statuses and details

| Status | Meaning |
|---|---|
| `passed` | The action did what the scenario says |
| `failed` | The client did not do what the scenario expects |
| `error` | sparring could not do the action (for example, a write failed) |
| `skipped` | An earlier action failed, or the run ended first |

| Detail kind | When |
|---|---|
| `mismatch` | A `recv` got a different message. For raw messages, the detail shows a hex dump. For FIX, it shows each field that does not match |
| `timeout` | The timeout of the action ended. A `recv` got no full message, an `expect_close` got no close, or an `expect_reconnect` got no new connection |
| `closed` | The client closed or reset the connection while sparring waited |
| `unexpected_data` | The client sent data, but `expect_close` expected it to close the connection |
| `garbled` | FIX: the bytes are not a correct frame (BodyLength, CheckSum, …) |
| `session` | FIX: the session rejects the header (sequence number, CompIDs, BeginString, no Logon first), or the client sent nothing for too long ([heartbeats](fix.md#heartbeats-and-silent-clients)) |
| `template` | FIX: a template reads a field that is not in the captured message |
| `run_timeout`, `run_stopped`, `previous_failure` | The reason why an action failed or was skipped: the run timed out, the run stopped, or an earlier action failed |
| `io` | An operating system error |
| `note` | Information on an action that passed. For example, the client reset the connection in place of a close, the client connected again, or sparring dropped a message |

## Session traffic (FIX)

The report lists the messages that the FIX session handled by itself, for each connection. Each line shows:

- the time from the start of the run;
- the direction: `in` from the client, `out` from sparring;
- the message type;
- the message on one line.

```text
fix44_new_order connection 1 session traffic:
  2.451s session out: Logon 8=FIX.4.4|9=71|35=A|49=EXCH|56=CLIENT|34=1|52=…|98=0|108=30|10=003|
  2.469s session out: Logout 8=FIX.4.4|9=53|35=5|49=EXCH|56=CLIENT|34=3|52=…|10=187|
```

The CLI prints the session traffic with `-v`. It is also in the report data (`connections[].session`) and in the JUnit `<system-out>` of each connection. These messages are not assertions.

## JUnit

| JUnit | sparring |
|---|---|
| `<testsuites>` | The run |
| `<testsuite name="orders">` | One connection. With `connections: N`, the name is `orders (connection 2)` |
| `<testcase name="#3 recv 'ping'">` | One assertion (`recv`, `expect_close`, `expect_reconnect`). Also, each other action that failed |
| `<failure type="mismatch">`, `<error type="io">`, `<skipped>` | The status, with the detail as text |
| `<testcase name="connected">` with a failure | A client that did not connect, or an extra client |
| `<system-out>` | The warnings and session traffic of the connection. Load warnings go in the first suite of the scenario |
