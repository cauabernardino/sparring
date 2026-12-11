# sparring: working rules

Vocabulary: `GLOSSARY.md`. Decisions: `docs/adr/`. Run everything with `make check` before committing.

## Rust

- **No `unwrap()` or `expect()` outside tests.** Handle every value: propagate with `?`, map to a domain error, or pick a documented fallback. A state that "can't happen" is better removed by restructuring the code than asserted. Enforced by `clippy::unwrap_used` / `clippy::expect_used` (denied in the workspace `Cargo.toml`); tests may unwrap, and integration test files opt out with a crate-level `#![allow]`.
- Panics inside sparring's own tasks are bugs: re-raise them (`resume_unwind`), don't swallow them.
- Library errors use `thiserror`; no `anyhow` in public APIs.

## Python

- Everything is typed and passes `ty check` (`make py-types`). The `_core.pyi` stub must match the Rust binding exactly.
- Keep the Rust binding thin; Pythonic API and data classes live in Python.
