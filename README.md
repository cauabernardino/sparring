# sparring 🥊

A sparring partner for network clients. You describe a protocol session in YAML. sparring plays the other side, usually the exchange or the server, and checks what your client does. Use it from the command line in CI, or in your Python and Rust tests.

- **FIX 4.2, 4.4 and 5.0 SP2** by field name. Matchers check the fields, captures copy values from the client, and a built-in session does headers, sequence numbers and resends, logon and heartbeats.
- **All TCP protocols** byte for byte, text or binary.
- **Made for CI**: scenarios that always give the same result, exit codes, JUnit reports and clear failures.

> Alpha: the API can change before 1.0. FIX support starts in 0.1.0. The 0.0.x versions speak raw protocols only.

## A scenario

```yaml
# orders.yaml: sparring plays a FIX 4.4 venue
protocol: fix44

messages:
  ack:
    ExecutionReport:
      OrderID: "EX-{{order.ClOrdID}}"
      ExecID: "EX-{{order.ClOrdID}}-1"
      ExecType: New
      OrdStatus: New
      ClOrdID: "{{order.ClOrdID}}"      # copied from the client's order
      Symbol: "{{order.Symbol}}"
      Side: "{{order.Side}}"
      LeavesQty: "{{order.OrderQty}}"
      CumQty: 0
      AvgPx: 0

actions:
  - recv: { Logon: { HeartBtInt: 30 } } # the session answers the logon
  - recv:
      NewOrderSingle:
        ClOrdID: { regex: "^ORD-\\d+$" }
        Side: { one_of: [Buy, Sell] }
        OrderQty: 100
    as: order
  - send: ack
  - recv: Logout
  - expect_close                        # the client must hang up
```

Actions describe what sparring does: `send`, `recv`, `pause`, `close`, `expect_close`, `expect_reconnect`. When the client does something different, the report tells you exactly what:

```text
NewOrderSingle (D) did not match:
  Side (54): expected one of 1 (BUY), 2 (SELL); got 5 (SELL_SHORT)
  received: 8=FIX.4.4|9=142|35=D|49=CLIENT|56=EXCH|34=2|…|10=201|
```

## Run it

**Command line**

```console
$ sparring run orders.yaml --port orders=6020 --report junit.xml
orders listening on 127.0.0.1:6020
PASSED: run finished after 0.171s
orders (127.0.0.1:6020)
  connection 1: 4/4 assertions passed
```

The run ends by itself when each expected client has played the scenario, or after `--timeout` (default `60s`). Exit codes: `0` passed, `1` failed, `2` bad input.

**Python** (`pip install sparring`)

```python
import sparring

def test_orders(gateway):
    run = sparring.Run(timeout="10s")
    run.scenario("orders.yaml")
    with run:                                   # or: async with run:
        gateway.connect(*run.address("orders"))
        gateway.place_order()
    run.report.assert_passed()                  # AssertionError that lists each failure
```

**Rust** (`sparring-core`)

```rust
let run = sparring_core::Run::builder().scenario("orders.yaml")?.start().await?;
let address = run.address("orders").ok_or("no orders scenario")?;
// … drive the client under test …
let report = run.finished().await;
assert!(report.passed(), "{report}");
```

## Examples

[`examples/`](examples) has one folder for each example, with a scenario and a client that plays it. `examples/run_example NAME` runs the two:

| Example | Shows |
|---|---|
| [`raw`](examples/raw/scenario.yaml) | a binary protocol: escapes, timeouts, pauses, heartbeats; sparring speaks first |
| [`multi`](examples/multi/scenario.yaml) | three Redis-style clients at once, and what happens to a fourth |
| [`fix44_new_order`](examples/fix44_new_order/scenario.yaml) | the FIX basics: logon, an order, its acknowledgement |
| [`fix44_order_lifecycle`](examples/fix44_order_lifecycle/scenario.yaml) | an order accepted, partly filled and cancelled |
| [`fix44_bad_counterparty`](examples/fix44_bad_counterparty/scenario.yaml) | rejects, a broken frame, a reused sequence number |
| [`fix44_order_parties`](examples/fix44_order_parties/scenario.yaml) | repeating groups: an order's parties checked entry by entry; some copied into the reply |
| [`fix44_sequence_gaps`](examples/fix44_sequence_gaps/scenario.yaml) | sequence gaps in both directions: resend requests, gap fills, duplicates |
| [`fix50sp2_venue`](examples/fix50sp2_venue/scenario.yaml) | FIX 5.0 SP2 with a venue's own dictionary and fields |
| [`fix44_scripted_session`](examples/fix44_scripted_session/scenario.yaml) | the session scripted by hand: heartbeats, test request, logout |
| [`pytest/test_orders.py`](examples/pytest/test_orders.py) | sparring inside pytest, with the `sparring_run` fixture |
| [`new_order.rs`](crates/sparring-core/examples/new_order.rs) | sparring inside a Rust program |

## Documentation

[`docs/`](docs) has pages about [scenarios](docs/scenarios.md), [FIX](docs/fix.md), [running](docs/running.md) from the CLI, Python and Rust, and [reports](docs/reports.md). [`GLOSSARY.md`](GLOSSARY.md) defines the words, and [`docs/adr/`](docs/adr) records the design decisions.

## Packages

| Path | Published as |
|---|---|
| `crates/sparring` | crates.io `sparring`: the CLI (`cargo install sparring`) |
| `crates/sparring-core` | crates.io `sparring-core`: the engine, for Rust tests |
| `crates/sparring-py` | PyPI `sparring`: the Python package |

To work on sparring itself, read [`DEVELOPMENT.md`](DEVELOPMENT.md).

## License

[Apache-2.0](LICENSE). The built-in FIX dictionaries come from [QuickFIX](https://github.com/quickfix/quickfix) under the QuickFIX Software License; see [`NOTICE`](NOTICE).
