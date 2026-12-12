# Reports

Every run produces a report: per scenario and per client connection, what each action did. The CLI prints it, Python returns it as `run.report`, Rust as `run.finished().await`, and all three write the same JUnit.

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

## Passed or not

A run **passes** when every condition holds:

- every scenario had all its expected clients, and no extra ones;
- no action failed or errored, including a `send`;
- no assertion was skipped.

Warnings never make a run fail.

## Shape

The same names in Rust (fields and methods) and Python (attributes):

```text
Report
├── outcome          finished | timed_out | stopped
├── duration
├── passed           Rust: passed(); Python: .passed and .assert_passed()
├── warnings         every warning, flattened
├── junit()          JUnit XML; write_junit(path) writes it
└── scenarios[]
    ├── name, address, expected_connections
    ├── failures[]   client never connected (k of N), unexpected connection #k
    ├── warnings[]   found while loading
    └── connections[]
        ├── number   1, 2, … in the order clients connected
        ├── peer
        ├── warnings[]   e.g. data left after the last action
        ├── session[]    FIX: messages the session handled by itself
        └── actions[]    every action, in order
            ├── index, kind, message, label    label: "#3 recv 'ping'"
            ├── status       passed | failed | error | skipped
            ├── started, duration
            └── detail       kind + text (Python: detail_kind, detail)
```

## Statuses and details

| Status | Means |
|---|---|
| `passed` | the action did what the scenario says |
| `failed` | the client didn't behave as expected |
| `error` | sparring couldn't perform the action (e.g. a write failed) |
| `skipped` | an earlier action failed, or the run ended first |

| Detail kind | When |
|---|---|
| `mismatch` | a `recv` got something else; raw messages show a hex dump, FIX ones every failing field |
| `timeout` | the action's timeout ran out: no complete message for a `recv`, no close for an `expect_close` |
| `closed` | the client closed or reset the connection while sparring waited |
| `unexpected_data` | the client sent data where `expect_close` expected it to close |
| `garbled` | FIX: bytes that aren't a valid frame (BodyLength, CheckSum, …) |
| `session` | FIX: a header the session rejects (sequence number, CompIDs, BeginString, no Logon first) |
| `template` | FIX: a template reads a field the captured message doesn't have |
| `run_timeout`, `run_stopped`, `previous_failure` | why an action failed or was skipped when the run ended or an earlier action failed |
| `io` | an operating system error |
| `note` | something worth knowing on a passed action, e.g. a reset instead of a close |

## Session traffic (FIX)

Messages the FIX session handled by itself are listed per connection, with a time offset, a direction (`in` from the client, `out` from sparring), the message type and the message as one line:

```text
fix44_new_order connection 1 session traffic:
  2.451s session out: Logon 8=FIX.4.4|9=71|35=A|49=EXCH|56=CLIENT|34=1|52=…|98=0|108=30|10=003|
  2.469s session out: Logout 8=FIX.4.4|9=53|35=5|49=EXCH|56=CLIENT|34=3|52=…|10=187|
```

The CLI prints it with `-v`. It's in the report data (`connections[].session`) and in each connection's JUnit `<system-out>`. These messages aren't assertions.

## JUnit

| JUnit | sparring |
|---|---|
| `<testsuites>` | the run |
| `<testsuite name="orders">` | one connection; with `connections: N`, `orders (connection 2)` |
| `<testcase name="#3 recv 'ping'">` | one assertion (`recv`, `expect_close`), plus any other action that failed |
| `<failure type="mismatch">`, `<error type="io">`, `<skipped>` | the status, with the detail as text |
| `<testcase name="connected">` with a failure | a client that never connected, or an extra one |
| `<system-out>` | the connection's warnings and session traffic; load warnings go in the scenario's first suite |
