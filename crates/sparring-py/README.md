# sparring (Python)

Python bindings for [sparring](https://github.com/cauabernardino/sparring), built with pyo3 and maturin.

```bash
uv sync                      # builds the extension and installs it in .venv
uv run python -c "import sparring; print(sparring.__version__, sparring.core_version)"
```

`uv sync` rebuilds the extension when Rust code here or in `sparring-core` changes (see `tool.uv.cache-keys` in `pyproject.toml`).

Licensed under Apache-2.0.
