# sparring-core

The engine of [sparring](https://github.com/cauabernardino/sparring), a sparring partner for network clients. It does these things:

- It loads YAML scenarios.
- It plays the server side of a protocol session: raw bytes, or FIX 4.2, 4.4 and 5.0 SP2.
- It reports what each client did.

Use it to run sparring in Rust tests:

```rust
use sparring_core::Run;

#[tokio::test(flavor = "multi_thread")]
async fn order_is_acknowledged() -> Result<(), Box<dyn std::error::Error>> {
    let run = Run::builder().scenario("scenarios/orders.yaml")?.start().await?;
    let address = run.address("orders").ok_or("no orders scenario")?;
    // … drive the client under test against `address` …
    let report = run.finished().await;
    assert!(report.passed(), "{report}");
    Ok(())
}
```

The engine runs on your tokio runtime. Use a multi-thread runtime or an async client.

- [Documentation](https://github.com/cauabernardino/sparring/tree/main/docs): scenarios, FIX, running, reports.
- [A complete example](https://github.com/cauabernardino/sparring/blob/main/crates/sparring-core/examples/new_order.rs): `cargo run -p sparring-core --example new_order`.
- For the command line, install the [`sparring`](https://crates.io/crates/sparring) crate. For Python, use `pip install sparring`.

Licensed under Apache-2.0. The built-in FIX dictionaries come from QuickFIX under the QuickFIX Software License (see `NOTICE` and `dictionaries/LICENSE-QUICKFIX`).
