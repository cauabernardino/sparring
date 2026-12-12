# sparring (Python)

Python bindings for [sparring](https://github.com/cauabernardino/sparring), a sparring partner for network clients: describe a protocol session in YAML (raw bytes, or FIX 4.2, 4.4 and 5.0 SP2 by field name), let sparring play the server, and check how your client behaves from your tests.

```python
import sparring

run = sparring.Run(timeout="10s")          # host="127.0.0.1" by default
run.scenario("scenarios/orders.yaml")      # free port
run.scenario("scenarios/cancels.yaml", port=9001)

with run:                                  # or: async with run:
    client.connect(*run.address("orders"))
    client.place_order()

run.report.write_junit("junit.xml")
run.report.assert_passed()
```

- Entering the run binds every port; leaving it waits for the run to end (or its timeout). `run.stop()` ends it early from any thread or coroutine.
- `sparring.Scenario.from_yaml(text, name="orders")` defines a scenario inline.
- Runs share one background tokio runtime per process, created on the first run: a process forked after that can't run sparring in the child.
- Errors: `sparring.ScenarioError` (with `.file`, `.line`, `.column`, `.errors`) and `sparring.StartError`, both `sparring.SparringError`.
- `run.report` has every scenario, connection and action with its status and detail, FIX session traffic, and `junit()`.

More in the [documentation](https://github.com/cauabernardino/sparring/tree/main/docs) and the [pytest example](https://github.com/cauabernardino/sparring/blob/main/examples/pytest/test_orders.py).

## Development

```bash
uv sync                    # builds the extension into .venv
uv run pytest -q tests
```

`uv sync` rebuilds the extension when Rust code here or in `sparring-core` changes (see `tool.uv.cache-keys` in `pyproject.toml`).

Licensed under Apache-2.0. The built-in FIX dictionaries come from QuickFIX under the QuickFIX Software License (see `NOTICE` and `LICENSE-QUICKFIX`).
