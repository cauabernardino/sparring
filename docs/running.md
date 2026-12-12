# Running

A **run** plays one or more scenarios at once. It starts by validating every scenario and binding one port per scenario, then plays each scenario with the clients that connect to it. It ends by itself when the first of these happens:

- **finished**: every scenario has had all its expected clients, and each one has played its actions;
- **timed out**: the run's timeout expired (default `60s`);
- **stopped**: Ctrl-C or SIGTERM in the CLI, or `stop()` from Python or Rust.

There's no "shutdown" step to script ([ADR 0002](adr/0002-runs-end-on-their-own.md)). When a run times out, the action in progress fails and the rest are skipped. When it's stopped, the action in progress and the rest are skipped.

## Command line

```console
$ sparring run orders.yaml cancels.yaml --port orders=6020 --timeout 30s --report junit.xml
orders listening on 127.0.0.1:6020
cancels listening on 127.0.0.1:54012
PASSED: run finished after 1.204s
orders (127.0.0.1:6020)
  connection 1: 4/4 assertions passed
cancels (127.0.0.1:54012)
  connection 1: 2/2 assertions passed
```

| Flag | Default | |
|---|---|---|
| `--port NAME=PORT` | a free port | Fixed port for one scenario; repeatable |
| `--host IP` | `127.0.0.1` | Local address every scenario listens on; an IP, not a host name |
| `--timeout DURATION` | `60s` | Run timeout, e.g. `30s`, `2m` |
| `--report FILE` | none | Writes a JUnit report |
| `-v`, `-vv` | | Log every action and the FIX session traffic / every byte |

| Exit code | Meaning |
|---|---|
| `0` | the run passed |
| `1` | it finished, timed out or was stopped without passing |
| `2` | bad input: an invalid scenario, a bad flag, an unknown `--port` name, a port in use |

Ctrl-C stops the run and still prints the report and writes `--report`.

Install with `cargo install sparring`, or run it from a checkout with `cargo run -p sparring -- run …`. FIX needs 0.1.0: until it is released, build from `main`.

## Python

```console
pip install sparring       # Python 3.12 or newer; FIX needs 0.1.0
```

```python
import sparring

run = sparring.Run(timeout="30s")                    # host="127.0.0.1" by default
run.scenario("scenarios/orders.yaml")                # a free port
run.scenario("scenarios/cancels.yaml", port=9001)    # a fixed one
run.scenario(sparring.Scenario.from_yaml(TEXT, name="ping"))

with run:                                            # or: async with run:
    gateway.connect(*run.address("orders"))          # ("127.0.0.1", 54012)
    gateway.place_order()

run.report.write_junit("junit.xml")
run.report.assert_passed()                           # AssertionError listing every failure
```

- **Starting and waiting.** Entering the block validates and binds every scenario; leaving it waits for the run to end. Waiting doesn't hold the GIL, so threads keep running, and Ctrl-C still works.
- **Stopping early.** `run.stop()` stops the run from any thread or coroutine. An exception inside the block also stops it and propagates; the report is still available.
- **Single use.** A `Run` can be entered once. `run.scenario(...)` loads the file at once, raising `ScenarioError`, and returns the `Scenario`.
- **Errors.** `sparring.SparringError` is the base class. `ScenarioError` has `.file`, `.line`, `.column` and `.errors` (every problem); `StartError` covers names and ports.
- **Forking.** Runs share one background runtime per process, created by the first run. A process forked after that can't use sparring in the child.

[`examples/pytest/test_orders.py`](../examples/pytest/test_orders.py) shows it in pytest, sync and async, including how to inspect a failure.

## Rust

```toml
[dev-dependencies]
sparring-core = "0.1"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

```rust
use sparring_core::Run;

#[tokio::test(flavor = "multi_thread")]
async fn order_is_acknowledged() -> Result<(), Box<dyn std::error::Error>> {
    let run = Run::builder()
        .scenario("scenarios/orders.yaml")?               // a free port
        .start()
        .await?;
    let address = run.address("orders").ok_or("no orders scenario")?;
    // … drive the client under test against `address` …
    let report = run.finished().await;
    report.write_junit("target/junit.xml")?;
    assert!(report.passed(), "{report}");
    Ok(())
}
```

- **Builder.** `.scenario(...)` takes a path or a `Scenario` (`Scenario::from_yaml(text)?.named("ping")` for inline ones). `Run::builder()` also takes `.scenario_on(source, port)`, `.host(ip)` and `.timeout(duration)`. `start()` binds every port and returns at once; `finished()` waits for the end and returns the `Report`.
- **Stopping.** `run.stop_handle()` gives a cloneable handle whose `stop()` ends the run early. Dropping a `Run` without awaiting `finished()` stops it.
- **Runtime.** sparring runs on your tokio runtime. A client using blocking I/O inside a current-thread `#[tokio::test]` starves it, so use `flavor = "multi_thread"` or an async client.

[`crates/sparring-core/examples/new_order.rs`](../crates/sparring-core/examples/new_order.rs) is a complete program: `cargo run -p sparring-core --example new_order`.

## Ports and clients

- Each scenario listens on its own port. A client plays the scenario whose port it connects to, so several scenarios can run side by side.
- Ports are free ones unless fixed. The address is known as soon as the run has started: the CLI prints it, `run.address(name)` returns it.
- Don't probe a scenario's port to check it's up: a probe is a connection, and counts as one of the scenario's clients. Wait for the `listening on` line, or use the API.
