# Running

A **run** plays one or more scenarios at the same time:

1. It validates each scenario.
2. It opens one port for each scenario.
3. It plays each scenario with the clients that connect to its port.

The run ends by itself when one of these conditions occurs:

| Outcome | When |
|---|---|
| **finished** | Each scenario had all its expected clients, and each client played all its actions |
| **timed out** | The run timeout ended (default `60s`). The current action fails, and sparring skips the remaining actions |
| **stopped** | Ctrl-C or SIGTERM in the CLI, or `stop()` from Python or Rust. sparring skips the current action and the remaining actions |

You do not write a shutdown step ([ADR 0002](adr/0002-runs-end-on-their-own.md)).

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

| Flag | Default | Meaning |
|---|---|---|
| `--port NAME=PORT` | a free port | A fixed port for one scenario. You can use it more than once |
| `--host IP` | `127.0.0.1` | The local address for all scenarios. It must be an IP address, not a host name. Without the flag, sparring reads the environment variable `SPARRING_HOST` |
| `--timeout DURATION` | `60s` | The run timeout, for example `30s` or `2m` |
| `--report FILE` | none | Writes a JUnit report |
| `-v`, `-vv` | | `-v` logs each action and the FIX session traffic. `-vv` also logs each byte |

| Exit code | Meaning |
|---|---|
| `0` | The run passed |
| `1` | The run finished, timed out or stopped, and it did not pass |
| `2` | Bad input: an invalid scenario, a bad flag, an unknown `--port` name, or a port that is in use |

When you press Ctrl-C, sparring stops the run. It still prints the report and writes the `--report` file.

To install the CLI, use one of these ways:

- **A binary.** Each [GitHub release](https://github.com/cauabernardino/sparring/releases) has one archive for each platform: Linux and macOS, x86_64 and aarch64. The Linux binaries are static, so they also run on Alpine. `cargo binstall sparring` downloads the correct one.
- **From source.** Use `cargo install sparring`.
- **Docker.** See the next section.

To run it from a checkout, use `cargo run -p sparring -- run …`.

## Docker

The image `ghcr.io/cauabernardino/sparring` contains the CLI, for `linux/amd64` and `linux/arm64`:

```console
$ docker run --rm -p 6020:6020 -v "$PWD:/work" ghcr.io/cauabernardino/sparring \
    run scenarios/orders.yaml --port orders=6020 --report junit.xml
```

- The working directory in the container is `/work`. Mount the folder with your scenarios there. The report also goes there.
- Give `--port` for each scenario, and publish the same port with `-p`. A client on the host cannot reach a free port.
- The image sets `SPARRING_HOST=0.0.0.0`, because a published port does not reach `127.0.0.1` in the container.
- The exit code of the container is the exit code of sparring.
- The container runs as root. On Linux, add `--user "$(id -u):$(id -g)"` to own the report file.

To run the client in the same script, start the container in the background. Then wait for a `listening on` line before you start the client. sparring prints these lines when all the ports are open.

```bash
set -e
docker run -d --name sparring -p 6020:6020 -v "$PWD:/work" ghcr.io/cauabernardino/sparring \
    run scenarios/orders.yaml --port orders=6020 --report junit.xml
trap 'docker logs sparring; docker rm -f sparring' EXIT
for _ in $(seq 100); do
    docker logs sparring | grep "listening on" && break
    sleep 0.1
done
./gateway --venue 127.0.0.1:6020     # the client under test
exit "$(docker wait sparring)"       # waits for the run to end
```

Do not connect to the port to see if it is open. sparring counts each connection as a client.

GitHub Actions `services:` cannot run a scenario: a service container starts before the checkout, so it has no scenario files. Use a step with `docker run -d`.

## Python

```console
pip install sparring       # Python 3.12 or newer
```

```python
import sparring

run = sparring.Run(timeout="30s")                    # host="127.0.0.1" by default
run.scenario("scenarios/orders.yaml")                # a free port
run.scenario("scenarios/cancels.yaml", port=9001)    # a fixed port
run.scenario(sparring.Scenario.from_yaml(TEXT, name="ping"))

with run:                                            # or: async with run:
    gateway.connect(*run.address("orders"))          # ("127.0.0.1", 54012)
    gateway.place_order()

run.report.write_junit("junit.xml")
run.report.assert_passed()                           # AssertionError that lists each failure
```

- **Start and wait.** When the `with` block starts, sparring validates each scenario and opens its port. When the block ends, sparring waits for the run to end. The wait releases the GIL, so other threads continue to run, and Ctrl-C continues to work.
- **Stop early.** `run.stop()` stops the run. You can call it from any thread or coroutine. An exception in the block also stops the run, and the exception continues to the caller. The report is still available.
- **Single use.** You can enter a `Run` one time only.
- **Load scenarios.** `run.scenario(...)` loads the file immediately and returns the `Scenario`. If the file is not valid, it raises `ScenarioError`.
- **Errors.** `sparring.SparringError` is the base class. `ScenarioError` has `.file`, `.line`, `.column` and `.errors` (all the problems). `StartError` is for problems with names and ports.
- **Forks.** All runs in a process use one background runtime. The first run creates it. If the process forks after that, the child process cannot use sparring.

### pytest

The package has a pytest plugin. pytest loads it automatically, and it gives you the `sparring_run` fixture:

```python
def test_an_order_is_acknowledged(sparring_run):
    run = sparring_run("scenarios/orders.yaml", timeout="10s")   # the port is open now
    with Gateway(*run.address("orders")) as gateway:
        assert gateway.place_order() == "0"
```

After the test body, the plugin waits for the run to end. If the run did not pass, the test fails, and the failure message is the report.

- **Close the client in the test body.** The plugin waits for the run before the teardown of other fixtures. If a fixture closes the client in its teardown, a scenario that ends with `expect_close` waits until the run timeout and fails.
- **Set a short `timeout`.** It is the run timeout. A client that does not complete the scenario keeps the test waiting for that time.
- **Paths.** A relative path that you give to `sparring_run` starts at the folder of the test file, not at the working directory.
- **Sources.** Give one or more scenario files or `Scenario` objects: they go into one run. For a fixed port, prepare a `Run` and give it as the only argument: `sparring_run(run)`. Paths in `run.scenario(...)` start at the working directory, as always.
- **Two or more runs.** Call `sparring_run` again in the same test. The plugin ends the runs in the order of their start. A failure message gives each run its number: `sparring run 2 (orders):`.
- **An exception in the test.** The plugin stops each run. The test fails with its own exception, and the section `Captured sparring call` shows the report.
- **Examine a failure.** To test that a run fails, use `sparring.Run` directly and read `run.report`.
- **Type hint.** The fixture is a `sparring.pytest_plugin.RunStarter`.

The plugin needs pytest 8.0 or newer. If `PYTEST_DISABLE_PLUGIN_AUTOLOAD` is set, load the plugin with `-p sparring.pytest_plugin`.

[`examples/pytest/test_orders.py`](../examples/pytest/test_orders.py) shows the fixture, a failure that a test examines, and an async client.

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

- **Builder.** `.scenario(...)` takes a path or a `Scenario`. For an inline scenario, use `Scenario::from_yaml(text)?.named("ping")`. `Run::builder()` also has `.scenario_on(source, port)`, `.host(ip)` and `.timeout(duration)`.
- **Start and wait.** `start()` opens each port and returns immediately. `finished()` waits for the end of the run and returns the `Report`.
- **Stop early.** `run.stop_handle()` gives a handle that you can clone. Its `stop()` ends the run. If you drop a `Run` before `finished()` returns, the run stops.
- **Runtime.** sparring runs on your tokio runtime. A client with blocking I/O blocks a current-thread `#[tokio::test]`. Use `flavor = "multi_thread"` or an async client.

[`crates/sparring-core/examples/new_order.rs`](../crates/sparring-core/examples/new_order.rs) is a full program. Run it with `cargo run -p sparring-core --example new_order`.

## Ports and clients

- Each scenario listens on its own port. A client plays the scenario of the port that it connects to. So many scenarios can run at the same time.
- sparring uses a free port unless you set one. The address is known when the run starts: the CLI prints it, and `run.address(name)` returns it.
- Do not connect to a port to check that it is ready. That connection is a client of the scenario, and sparring counts it. Wait for the `listening on` line, or use the API.
