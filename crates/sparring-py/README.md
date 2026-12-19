# sparring (Python)

Python bindings for [sparring](https://github.com/cauabernardino/sparring), a sparring partner for network clients. You describe a protocol session in YAML: raw bytes, or FIX 4.2, 4.4 and 5.0 SP2 by field name. sparring plays the server, and your tests check what your client does.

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

- When the `with` block starts, sparring opens each port. When the block ends, sparring waits until the run ends or times out. `run.stop()` ends the run early, from any thread or coroutine.
- `sparring.Scenario.from_yaml(text, name="orders")` defines a scenario without a file.
- All runs in a process use one background tokio runtime. The first run creates it. If the process forks after that, the child process cannot use sparring.
- Errors: `sparring.ScenarioError` (with `.file`, `.line`, `.column`, `.errors`) and `sparring.StartError`. Both are subclasses of `sparring.SparringError`.
- `run.report` has each scenario, connection and action with its status and detail. It also has the FIX session traffic and `junit()`.

## pytest

The package has a pytest plugin with the `sparring_run` fixture. It starts a run, and the test fails with the report if the run does not pass:

```python
def test_an_order_is_acknowledged(sparring_run):
    run = sparring_run("scenarios/orders.yaml", timeout="10s")
    with Gateway(*run.address("orders")) as gateway:
        assert gateway.place_order() == "0"
```

Close the client in the test body: the plugin waits for the run immediately after it. The plugin needs pytest 8.0 or newer.

For more information, read the [documentation](https://github.com/cauabernardino/sparring/tree/main/docs) and the [pytest example](https://github.com/cauabernardino/sparring/blob/main/examples/pytest/test_orders.py).

## Development

```bash
uv sync                    # builds the extension into .venv
uv run pytest -q tests
```

`uv sync` builds the extension again when the Rust code in this crate or in `sparring-core` changes (see `tool.uv.cache-keys` in `pyproject.toml`).

Licensed under Apache-2.0. The built-in FIX dictionaries come from QuickFIX under the QuickFIX Software License (see `NOTICE` and `LICENSE-QUICKFIX`).
