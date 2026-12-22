# Development

Run all commands from the repository root, unless a step tells you differently.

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
examples/            one folder per example (scenario.yaml + client.py), run_example, a pytest example
docs/                user documentation
docs/adr/            architecture decisions
GLOSSARY.md          the words used in code, scenarios and reports
AGENTS.md            coding rules (CLAUDE.md points here)
Dockerfile           the image with the CLI; it copies a release binary and compiles nothing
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
cargo run -p sparring -- run examples/multi/scenario.yaml --port multi=6020
```

or build it once and use the binary:

```bash
make release
./target/release/sparring run examples/multi/scenario.yaml --port multi=6020 --report junit.xml
```

Then drive it with a client from a second terminal:

```bash
python3 examples/multi/client.py                   # 3 clients: the run passes (exit 0)
python3 examples/multi/client.py -n 4 --wrong 2    # wrong key + an extra client: it fails (exit 1)
```

Or use `examples/run_example multi -n 4 --wrong 2` to do the two steps. [`examples/README.md`](examples/README.md) lists all the examples.

- `-v` logs each action. `-vv` also logs each byte.
- Ctrl-C (or SIGTERM) stops the run. sparring still prints the report and writes the `--report` file.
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
>>> run.scenario(sparring.Scenario.from_yaml(
...     'protocol: raw\nmessages: {ping: "PING\\n", pong: "PONG\\n"}\nactions: [recv: ping, send: pong]',
...     name="ping"))
>>> with run:
...     with socket.create_connection(run.address("ping")) as client:
...         client.sendall(b"PING\n"); client.recv(1024)
>>> print(run.report)
```

`uv sync` builds the extension again when the Rust code in `sparring-py` or `sparring-core` changes (`tool.uv.cache-keys` in `pyproject.toml`).

Tests and types:

```bash
uv run pytest -q tests        # sync, async, failures, Ctrl-C, cancellation
uv run ty check               # type-checking (the `_core.pyi` stub must match the binding)
make py PYTHON=3.15           # from the repo root: the suite on another Python (3.12–3.15 supported)
make py PYTEST=8.0.0          # the suite on the oldest pytest that the plugin supports
```

## Writing tests

- **Scenario parsing**: unit tests in `crates/sparring-core/src/scenario/tests.rs`, asserting exact `line:column: message` diagnostics.
- **Run behaviour**: `crates/sparring-core/tests/run.rs`, one test for each rule, with real TCP clients. Keep pauses and timeouts at a few hundred milliseconds, and keep the run timeout short, so that failures stay fast. Use `#[tokio::test(flavor = "multi_thread")]`.
- **CLI**: `crates/sparring/tests/cli.rs` spawns the built binary.
- **Python**: `crates/sparring-py/tests/`, plain pytest. Async tests use `asyncio.run`, with no plugin.
- **pytest plugin**: `crates/sparring-py/tests/test_pytest_plugin.py`. Each test runs a small test file in an inner pytest session (`pytester`) and checks its result.
- Tests that depend on time must pass each time. When you change the engine, run the suite in a loop before you push.

## Coding rules

The rules in [`AGENTS.md`](AGENTS.md) apply to all contributors. In summary:

- **Rust**: no `unwrap()` or `expect()` outside tests (clippy denies them). Use `thiserror` for library errors.
- **Python**: all code has types and passes `ty check`. Keep the binding thin, and put the API in Python.
- Use the words from [`GLOSSARY.md`](GLOSSARY.md). Record decisions that are hard to reverse as ADRs in `docs/adr/`.
- Never commit personal data (emails, home paths) or anything under `local/`.

## Workflow

- `main` is protected. Each change goes through a pull request, and `check (ubuntu-latest)` must pass. The macOS job and the Python 3.12 and 3.15 jobs also run, but they do not block a merge.
- Commits: a meaningful title and a short explanatory body.
- Python: 3.12 is the oldest supported version. One abi3 wheel for each platform covers 3.12 and newer. CI also tests 3.15, the newest. `requires-python` has no upper limit, on purpose, because a limit breaks installs and resolvers on new Python versions.
- Versions: `0.0.x` is the alpha, with raw bytes only. `0.1.0` adds FIX support. All crates and the Python package use the workspace version in `Cargo.toml`.
- Releases: see the next section.

## Releasing

When you push a tag `vX.Y.Z`, `.github/workflows/release.yml` publishes all packages at that version:

1. It checks that the tag agrees with the workspace version in `Cargo.toml`.
2. It builds abi3 wheels (Linux and macOS, x86_64 and aarch64) and the sdist. `.github/workflows/build.yml` builds the CLI binaries for the same platforms, and tests the Docker image.
3. When all builds pass, it uploads the wheels and the sdist to PyPI. Then it publishes `sparring-core` and `sparring` to crates.io, in that order. It skips versions that are already on a registry, so you can run a failed workflow again.
4. It pushes the Docker image to GHCR with the tags `X.Y.Z` and `latest`.
5. It creates the GitHub release with generated notes, the binaries and their checksums.

The image and the binaries have [attestations](https://docs.github.com/en/actions/how-tos/secure-your-work/use-artifact-attestations/use-artifact-attestations). To check a file, use `gh attestation verify FILE --repo cauabernardino/sparring`. For the image, use `oci://ghcr.io/cauabernardino/sparring:X.Y.Z` as `FILE`.

CI also runs `build.yml` on each push to `main`. To run it on a branch, start the CI workflow manually: `gh workflow run ci.yml --ref BRANCH`.

PyPI and crates.io use trusted publishing (OIDC). There are no tokens in the repository secrets. The Linux wheels are manylinux only. Alpine (musl) users build from the sdist, which needs Rust.

### One-time setup, before the first release

Do these steps in order. If you push a tag before step 4, the crates.io job fails.

1. **GitHub environments**: create `pypi` and `crates-io` (Settings → Environments). In each environment, limit deployments to "Selected branches and tags" with the tag pattern `v*`. To approve each release, add yourself as a required reviewer.
2. **PyPI**: add a pending trusted publisher for the project `sparring`: owner `cauabernardino`, repository `sparring`, workflow `release.yml`, environment `pypi`. A pending publisher does not reserve the name. The first upload reserves it.
3. **crates.io**: you can set up trusted publishing only for a crate that exists. So publish the first version manually, from the release commit: `cargo login`, then `cargo publish -p sparring-core && cargo publish -p sparring`.
4. **crates.io**: on each crate's settings page, add the trusted publisher: repository `cauabernardino/sparring`, workflow `release.yml`, environment `crates-io`.

Then add the tag as the next section shows. The workflow skips the crates that you published manually.

The first release with a Docker image creates the GHCR package `sparring` as private. After that release, make the package public (Package settings → Change visibility).

### Cutting a release

```bash
# bump `version` in [workspace.package] and the sparring-core entry in [workspace.dependencies]
make check && make package
git commit -am "Release vX.Y.Z"            # through a pull request, like any change
git tag vX.Y.Z && git push origin vX.Y.Z   # on main, once merged
```
