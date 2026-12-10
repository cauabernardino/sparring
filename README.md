# sparring

A sparring partner for network clients: describe a protocol session in YAML, let sparring play the server, and check how your client behaves, from the command line in CI or from your Rust and Python tests.

> Alpha (0.0.x): raw byte protocols only. FIX support arrives with 0.1.0.

## A scenario

```yaml
# ping.yaml
protocol: raw
messages:
  ping: "PING\n"
  pong: "PONG\n"
actions:
  - recv: ping          # sparring expects these bytes from the client
  - send: pong          # sparring sends these
  - expect_close        # the client must disconnect
```

Actions are always seen from sparring's side: `send`, `recv` (with an optional `timeout: 2s`), `pause: 500ms`, `close` and `expect_close`. A scenario can expect several identical clients with `connections: 3`. Messages are written one character per byte, so `"\x80"` is the byte 0x80.

## Command line

```console
$ sparring run ping.yaml --port ping=6020 --report junit.xml
ping listening on 127.0.0.1:6020
PASSED: run finished after 0.012s
ping (127.0.0.1:6020)
  connection 1: 2/2 assertions passed
```

Each scenario listens on its own port (a free one unless `--port NAME=PORT` is given). The run ends by itself once every expected client has played its scenario, or after `--timeout` (default `60s`). Exit codes: `0` passed, `1` failed, `2` bad input.

## Python

```python
import sparring

def test_ping(client):
    run = sparring.Run(timeout="10s")
    run.scenario("ping.yaml")
    with run:                      # or: async with run:
        client.connect(*run.address("ping"))
        client.ping()
    run.report.assert_passed()     # AssertionError with a readable diff
```

## Rust

```rust
let run = sparring_core::Run::builder().scenario("ping.yaml")?.start().await?;
let addr = run.address("ping").unwrap();
// … drive the client …
let report = run.finished().await;
assert!(report.passed(), "{report}");
```

More in [`examples/`](examples).

## Layout

| Path | Published as |
|---|---|
| `crates/sparring-core` | crates.io `sparring-core`: the engine, for embedding in Rust tests |
| `crates/sparring` | crates.io `sparring`: the CLI (`cargo install sparring`) |
| `crates/sparring-py` | PyPI `sparring`: Python bindings, built with uv + maturin |

Vocabulary is in [`GLOSSARY.md`](GLOSSARY.md), design decisions in [`docs/adr/`](docs/adr).

## Development

See [`DEVELOPMENT.md`](DEVELOPMENT.md): prerequisites, running the CLI and the Python package locally, tests and the workflow.

## License

Licensed under [Apache-2.0](https://github.com/cauabernardino/sparring/blob/main/LICENSE).
