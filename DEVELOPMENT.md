# Development

Everything runs from the repository root unless a step says otherwise.

## Prerequisites

| Tool | Version | Used for |
|---|---|---|
| Rust (via rustup) | stable, 1.85 or newer | the workspace crates |
| [uv](https://docs.astral.sh/uv/) | recent | the Python package: builds it with maturin, runs pytest and ty |
| make | any | the shortcuts below |
| Python 3 | 3.12 or newer | the example clients (uv fetches its own Python for the package) |

## Layout

```
crates/
├── sparring-core/   the engine: scenarios, runs, reports, JUnit (crates.io `sparring-core`)
├── sparring/        the `sparring` CLI (crates.io `sparring`)
└── sparring-py/     Python bindings (PyPI `sparring`): thin pyo3 layer + Python API
examples/            scenarios with matching Python clients
docs/adr/            architecture decisions
GLOSSARY.md          the words used in code, scenarios and reports
CLAUDE.md            coding rules
local/               personal plans and specs; gitignored, never committed
```

## Everyday commands

```bash
make check      # what CI runs: fmt, clippy, Rust tests, ty, pytest
make help       # every target
```

| Target | Does |
|---|---|
| `make build` | Debug build of every crate |
| `make release` | Optimised CLI at `target/release/sparring` |
| `make test` | Rust tests |
| `make fmt` / `make lint` | Format Rust code / rustfmt check + clippy with warnings as errors |
| `make py` | Build the Python extension and run its tests (e.g. `PYTHON=3.15`) |
| `make py-types` | Type-check the Python package with ty |
| `make wheel` | Python sdist + wheel into `target/wheels` |
| `make package` | Dry-run crates.io packaging of the published crates |
| `make clean` | Remove build output and the Python venv |

## The `sparring` CLI

Run it from source:

```bash
cargo run -p sparring -- run examples/multi.yaml --port multi=6020
```

or build it once and use the binary:

```bash
make release
./target/release/sparring run examples/multi.yaml --port multi=6020 --report junit.xml
```

Then drive it with a client from a second terminal:

```bash
python3 examples/client_multi.py                   # 3 clients: the run passes (exit 0)
python3 examples/client_multi.py -n 4 --wrong 2    # bad PING + an extra client: it fails (exit 1)
```

The other examples work the same way:

```bash
sparring run examples/dummy.yaml --port dummy=6020   # then: python3 examples/client_dummy.py
sparring run examples/sbe.yaml --port sbe=6020       # then: python3 examples/client_sbe.py
```

- `-v` / `-vv` log every action / every byte.
- Ctrl-C (or SIGTERM) stops the run and still prints the report and writes `--report`.
- Exit codes: `0` passed, `1` failed, `2` bad input (invalid scenario, bad flag, port in use).

Tests:

```bash
cargo test -p sparring        # the real binary: exit codes, ports, JUnit, bad input
cargo test -p sparring-core   # scenario loading (unit) + run behaviour against real TCP clients
```

## The Python package

```bash
cd crates/sparring-py
uv sync                       # builds the Rust extension into .venv
uv run python
```

```python
>>> import sparring, socket
>>> run = sparring.Run(timeout="10s")
>>> run.scenario("../../examples/dummy.yaml")
>>> with run:
...     with socket.create_connection(run.address("dummy")) as client:
...         client.sendall(b"+hello world-123neg"); client.recv(1024)
>>> print(run.report)
```

`uv sync` rebuilds the extension whenever Rust code in `sparring-py` or `sparring-core` changes (`tool.uv.cache-keys` in `pyproject.toml`).

Tests and types:

```bash
uv run pytest -q tests        # sync, async, failures, Ctrl-C, cancellation
uv run ty check               # type-checking (the `_core.pyi` stub must match the binding)
make py PYTHON=3.15           # from the repo root: the suite on another Python (3.12–3.15 supported)
```

## Writing tests

- **Scenario parsing**: unit tests in `crates/sparring-core/src/scenario/tests.rs`, asserting exact `line:column: message` diagnostics.
- **Run behaviour**: `crates/sparring-core/tests/run.rs`, one test per rule, with real TCP clients. Prefer pauses and timeouts in the hundreds of milliseconds and a short run timeout, so failures stay fast. Use `#[tokio::test(flavor = "multi_thread")]`.
- **CLI**: `crates/sparring/tests/cli.rs` spawns the built binary.
- **Python**: `crates/sparring-py/tests/`, plain pytest; async tests use `asyncio.run`, no plugin.
- Timing-sensitive tests should pass repeatedly: run a suite in a loop before pushing when you touch the engine.

## Coding rules

The rules in [`CLAUDE.md`](CLAUDE.md) apply to everyone. In short:

- **Rust**: no `unwrap()` / `expect()` outside tests (clippy denies them), `thiserror` for library errors.
- **Python**: fully typed, passing `ty check`; the binding stays thin, the API lives in Python.
- Use the words from [`GLOSSARY.md`](GLOSSARY.md); record hard-to-reverse decisions as ADRs in `docs/adr/`.
- Never commit personal data (emails, home paths) or anything under `local/`.

## Workflow

- `main` is protected: every change goes through a pull request, and `check (ubuntu-latest)` must pass. The macOS job and the Python 3.12 / 3.15 jobs run too but don't block.
- Commits: a meaningful title and a short explanatory body.
- Python: 3.12 is the oldest supported version (one abi3 wheel per platform covers 3.12 and newer); CI also tests 3.15, the newest. `requires-python` has no upper cap, on purpose: caps break installs and resolvers on new Pythons.
- Versions: `0.0.x` is the alpha (raw bytes only); `0.1.0` ships with FIX support. All crates and the Python package share the workspace version in `Cargo.toml`.
- Releases (crates.io + PyPI wheels) aren't automated yet.
