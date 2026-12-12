# sparring

A sparring partner for network clients: describe a protocol session in YAML, let sparring play the server, and check how your client behaves, from the command line in CI or from your Rust and Python tests.

> Alpha. Released 0.0.x speaks raw byte protocols; FIX (below) is on `main` and ships with 0.1.0.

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

## FIX

With `protocol: fix42`, `fix44` or `fix50sp2`, messages are written by field name. sparring decodes what the client sends, checks only the fields you list, and a built-in session stamps headers (`MsgSeqNum`, `SendingTime`, CompIDs, `BodyLength`, `CheckSum`) and answers Logon, Logout, Heartbeat and TestRequest.

```yaml
protocol: fix44
messages:
  ack:
    ExecutionReport:
      ExecType: New
      OrdStatus: New
      ClOrdID: "{{order.ClOrdID}}"        # copied from the captured order
      LeavesQty: "{{order.OrderQty}}"
actions:
  - recv: { Logon: { HeartBtInt: 30 } }   # the session sends the Logon reply
  - recv:
      NewOrderSingle:
        ClOrdID: { regex: "^ORD-\\d+$" }
        Side: { one_of: [Buy, Sell] }      # enum names or raw values ("1")
        Account: { present }               # also: { absent }
    as: order
  - send: ack
  - recv: Logout
  - expect_close
```

- Fields are dictionary names or tag numbers (`"5001": x` for venue-specific tags). Unlisted fields are ignored on `recv`.
- `dictionary: venue.xml` loads a QuickFIX-format dictionary with a venue's custom fields. The built-in ones are QuickFIX's [FIX 4.2, 4.4, 5.0 SP2 and FIXT 1.1 dictionaries](https://github.com/quickfix/quickfix/tree/master/spec), used under the [QuickFIX Software License](crates/sparring-core/dictionaries/LICENSE-QUICKFIX).
- `session: none` turns the session off, to script logon, heartbeats and broken headers by hand. A message written as a string is sent byte for byte, for testing how clients handle garbled input.
- Not yet (0.2.0): repeating groups in scenarios, sparring's own heartbeats, resend requests and sequence resets.

Why these versions: FIX 4.4 is what [Kraken](https://docs.kraken.com/exchange/api-reference/unified-fix/header-trailer), [Deribit](https://docs.deribit.com/fix-api/production/overview) and [Binance](https://developers.binance.com/docs/binance-spot-api-docs/fix-api) speak; 4.2 is still common, e.g. [Cboe's US equities session](https://cdn.cboe.com/resources/techspec/technical-specifications-cboe-titanium-u-s-equities-fix-specification.md); 5.0 SP2 over FIXT 1.1 is used by [Coinbase Exchange](https://docs.cdp.coinbase.com/exchange/fix-api/connectivity.md). See the [FIX Trading Community](https://www.fixtrading.org/?p=12444) for the standards themselves.

## Command line

```console
$ sparring run ping.yaml --port ping=6020 --report junit.xml
ping listening on 127.0.0.1:6020
PASSED: run finished after 0.012s
ping (127.0.0.1:6020)
  connection 1: 2/2 assertions passed
```

Each scenario listens on its own port (a free one unless `--port NAME=PORT` is given). The run ends by itself once every expected client has played its scenario, or after `--timeout` (default `60s`). `-v` also prints the FIX session traffic. Exit codes: `0` passed, `1` failed, `2` bad input.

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
