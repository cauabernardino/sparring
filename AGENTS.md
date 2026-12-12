# sparring: working rules

Vocabulary: `GLOSSARY.md`. Decisions: `docs/adr/`. Run everything with `make check` before committing.

## Writing

Write all text for humans in ASD-STE100 Simplified Technical English: docs, READMEs, the glossary, ADRs, code comments, error messages and commit messages.

- Short sentences: 20 words or fewer for instructions, 25 or fewer for descriptions. One idea per sentence, and 6 sentences or fewer per paragraph.
- Active voice and simple present tense. Write instructions as imperatives ("Set `session: none`").
- Full forms ("does not", not "doesn't"), and the terms from `GLOSSARY.md`, used the same way each time.
- Lists and tables in place of dense paragraphs.
- Keep it natural: when strict STE reads robotic ("the view of sparring", "Thus"), pick the plain human word ("what sparring does", "So").

## Rust

- **No `unwrap()` or `expect()` outside tests.** Handle every value: propagate with `?`, map to a domain error, or pick a documented fallback. A state that "can't happen" is better removed by restructuring the code than asserted. Enforced by `clippy::unwrap_used` / `clippy::expect_used` (denied in the workspace `Cargo.toml`); tests may unwrap, and integration test files opt out with a crate-level `#![allow]`.
- Panics inside sparring's own tasks are bugs: re-raise them (`resume_unwind`), don't swallow them.
- Library errors use `thiserror`; no `anyhow` in public APIs.

## Python

- Everything is typed and passes `ty check` (`make py-types`). The `_core.pyi` stub must match the Rust binding exactly.
- Keep the Rust binding thin; Pythonic API and data classes live in Python.
