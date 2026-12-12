# sparring documentation

- A **scenario** is a YAML file. It describes the conversation that sparring has with each client.
- A **run** plays one or more scenarios and makes a **report**.

Read the scenario page first. Then read the FIX page if your client uses FIX.

| Page | Read it to |
|---|---|
| [Scenarios](scenarios.md) | write a scenario: messages, actions, timeouts, validation |
| [FIX](fix.md) | test FIX 4.2, 4.4 and 5.0 SP2 clients: fields, matchers, captures, the session |
| [Running](running.md) | run scenarios from the command line, Python or Rust |
| [Reports](reports.md) | read the results: statuses, failure details, JUnit, session traffic |

Also:

- [`examples/`](../examples): scenarios and their clients that you can run, from a binary protocol to a FIX order lifecycle.
- [`GLOSSARY.md`](../GLOSSARY.md): the words that these pages use (scenario, action, assertion, run, …).
- [`docs/adr/`](adr): the reasons for the design decisions.
