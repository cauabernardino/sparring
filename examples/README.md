# Examples

Each example has its own folder:

- `scenario.yaml` is what sparring plays.
- `client.py` is a client that plays against it.

To run the two, use `run_example`:

```console
$ examples/run_example raw
$ examples/run_example multi -n 4 --wrong 2      # extra arguments go to the client
```

`run_example` does these steps:

1. It builds sparring and starts it on the scenario with `-v`.
2. It runs the client. If the client fails, it stops sparring immediately.
3. It prints the output of sparring, with the session traffic.

It exits with a non-zero code when sparring or the client failed. Without an argument, it lists the examples. `PORT` sets the port (default 6020). `SPARRING` gives a binary to use, and then `run_example` does not build sparring.

To run an example manually, use two terminals:

```console
$ cargo run -p sparring -- run examples/raw/scenario.yaml --port raw=6020
$ python3 examples/raw/client.py --port 6020
```

The clients use only the Python standard library (3.12+).

| Example | Shows |
|---|---|
| [`raw`](raw/scenario.yaml) | An invented binary protocol, byte for byte. sparring speaks first. Then a login, a pause, a quote, heartbeats with timeouts, and `expect_close` |
| [`multi`](multi/scenario.yaml) | `connections: 3`: three Redis-style clients ([RESP](https://redis.io/docs/latest/develop/reference/protocol-spec/)) at the same time. With `-n 4 --wrong 2`, one mismatch and one extra client cause failures |
| [`fix44_new_order`](fix44_new_order/scenario.yaml) | The FIX basics. The session answers the logon. A `recv` matches and captures the order, and the acknowledgement copies its values |
| [`fix44_order_lifecycle`](fix44_order_lifecycle/scenario.yaml) | An order that sparring accepts, partly fills and cancels. Two captures give values to the replies |
| [`fix44_bad_counterparty`](fix44_bad_counterparty/scenario.yaml) | A reject, a frame with a broken CheckSum (a raw message), and a reused sequence number (a header override) |
| [`fix44_order_parties`](fix44_order_parties/scenario.yaml) | Repeating groups. A `recv` checks the parties of an order entry by entry, a nested group included. The acknowledgement copies the entering firm and its trader with templates like `{{order.NoPartyIDs[0].PartyID}}`. With `--wrong`, the failure names each entry that does not match. See [Repeating groups](../docs/fix.md#repeating-groups) |
| [`fix44_sequence_gaps`](fix44_sequence_gaps/scenario.yaml) | Sequence gaps in both directions. The client loses messages on purpose. The session sends a gap fill and a ResendRequest, holds an early order, drops a duplicate, and sends a lost acknowledgement again. See [Sequence gaps](../docs/fix.md#sequence-gaps) |
| [`fix44_reconnect`](fix44_reconnect/scenario.yaml) | A venue that loses a message and drops the connection. The client connects again, logs on, sees the gap and gets the lost acknowledgement again. With `--wrong`, the client does not connect again. See [Disconnects and lost messages](../docs/fix.md#disconnects-and-lost-messages) |
| [`fix50sp2_venue`](fix50sp2_venue/scenario.yaml) | FIX 5.0 SP2 over FIXT 1.1 with a venue [dictionary](fix50sp2_venue/venue-fix50sp2.xml): custom fields by name and tag number, configured CompIDs |
| [`fix44_scripted_session`](fix44_scripted_session/scenario.yaml) | `session: none`: the scenario does the logon, heartbeat, test request and logout as actions. See [Turn off the session](../docs/fix.md#turn-off-the-session) |

All FIX examples use [`fix_client.py`](fix_client.py). It is a small FIX client that does framing, CheckSum and sequence checks, and nothing more.

## In tests

- [`pytest/test_orders.py`](pytest/test_orders.py): sparring in pytest with the `sparring_run` fixture. It also shows what a failure looks like, and an async client. Run it with `pytest examples/pytest`.
- [`new_order.rs`](../crates/sparring-core/examples/new_order.rs): sparring in a Rust program. Run it with `cargo run -p sparring-core --example new_order`.
