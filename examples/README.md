# Examples

One folder per example: `scenario.yaml` is what sparring plays, `client.py` is a client that plays against it. Run both with:

```console
$ examples/run_example raw
$ examples/run_example multi -n 4 --wrong 2      # extra arguments go to the client
```

`run_example` builds sparring, starts it on the scenario with `-v`, runs the client and prints sparring's output, session traffic included. It exits non-zero when either side failed, and stops sparring at once if the client does. With no argument it lists the examples. `PORT` sets the port (default 6020).

To run them by hand, in two terminals:

```console
$ cargo run -p sparring -- run examples/raw/scenario.yaml --port raw=6020
$ python3 examples/raw/client.py --port 6020
```

The clients use only the Python standard library (3.12+).

| Example | Shows |
|---|---|
| [`raw`](raw/scenario.yaml) | A made-up binary protocol, byte for byte. sparring speaks first; then login, a pause, a quote, heartbeats with timeouts, and `expect_close` |
| [`multi`](multi/scenario.yaml) | `connections: 3`: three Redis-style clients ([RESP](https://redis.io/docs/latest/develop/reference/protocol-spec/)) at once. `-n 4 --wrong 2` makes one mismatch and one extra client fail |
| [`fix44_new_order`](fix44_new_order/scenario.yaml) | The FIX basics: the session answers the logon, the order is matched and captured, the acknowledgement copies its values |
| [`fix44_order_lifecycle`](fix44_order_lifecycle/scenario.yaml) | An order accepted, partly filled and cancelled; two captures feed the replies |
| [`fix44_bad_counterparty`](fix44_bad_counterparty/scenario.yaml) | A reject, a frame with a broken CheckSum (a raw message), and a reused sequence number (a header override) |
| [`fix50sp2_venue`](fix50sp2_venue/scenario.yaml) | FIX 5.0 SP2 over FIXT 1.1 with a venue [dictionary](fix50sp2_venue/venue-fix50sp2.xml): custom fields by name and tag number, configured CompIDs |
| [`fix44_scripted_session`](fix44_scripted_session/scenario.yaml) | `session: none`: logon, heartbeat, test request and logout scripted as actions |

[`fix_client.py`](fix_client.py) is the small FIX client the FIX examples share: framing, CheckSum and sequence checks, nothing more.

## In tests

- [`pytest/test_orders.py`](pytest/test_orders.py): sparring inside pytest, sync and async, including how a failure reads. Run it with `pytest examples/pytest`.
- [`new_order.rs`](../crates/sparring-core/examples/new_order.rs): sparring inside a Rust program. Run it with `cargo run -p sparring-core --example new_order`.
