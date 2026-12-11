# sparring (Python)

Python bindings for [sparring](https://github.com/cauabernardino/sparring): describe a protocol session in YAML, let sparring play the server, and check how your client behaves from your tests.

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

## Development

```bash
uv sync                    # builds the extension into .venv
uv run pytest -q tests
```

`uv sync` rebuilds the extension when Rust code here or in `sparring-core` changes (see `tool.uv.cache-keys` in `pyproject.toml`).

Licensed under Apache-2.0.
