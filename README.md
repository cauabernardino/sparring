# sparring

A sparring partner for network clients: describe a protocol session in YAML, let sparring play the server, and check how your client behaves, in CI or from your tests.

Work in progress.

| Path | Published as |
|---|---|
| `crates/sparring-core` | crates.io `sparring-core`: the engine, for embedding in Rust tests |
| `crates/sparring` | crates.io `sparring`: the CLI (`cargo install sparring`) |
| `crates/sparring-py` | PyPI `sparring`: Python bindings, built with uv + maturin |

## Development

```bash
cargo test --workspace
cargo run -p sparring

cd crates/sparring-py
uv sync                      # builds the extension into .venv
uv run python -c "import sparring; print(sparring.__version__)"
```

## License

Licensed under [Apache-2.0](https://github.com/cauabernardino/sparring/blob/main/LICENSE).
