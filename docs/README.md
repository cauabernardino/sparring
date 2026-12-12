# sparring documentation

A **scenario** describes, in YAML, the conversation sparring holds with each client; a **run** plays scenarios and produces a **report**. Start with the scenario page, then FIX if that's your protocol.

| Page | Read it to |
|---|---|
| [Scenarios](scenarios.md) | write a scenario: messages, actions, timeouts, validation |
| [FIX](fix.md) | test FIX 4.2, 4.4 and 5.0 SP2 clients: fields, matchers, captures, the session |
| [Running](running.md) | run scenarios from the command line, Python or Rust |
| [Reports](reports.md) | read results: statuses, failure details, JUnit, session traffic |

Also:

- [`examples/`](../examples): runnable scenarios with matching clients, from a binary protocol to a FIX order lifecycle.
- [`GLOSSARY.md`](../GLOSSARY.md): the words these pages use (scenario, action, assertion, run, …).
- [`docs/adr/`](adr): why things are the way they are.
