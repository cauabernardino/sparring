# Scenarios

A scenario is one YAML file describing the conversation sparring holds with each client that connects to it: the messages it knows and the actions it performs, always seen from sparring's side.

```yaml
name: greeting                 # optional; defaults to the file name
protocol: raw
connections: 2                 # optional; how many clients to expect (default 1)

messages:
  hello: "HELLO\n"
  welcome: "WELCOME\n"

actions:
  - send: welcome              # sparring speaks first
  - recv: hello                # then expects the client's HELLO
    timeout: 5s
  - expect_close               # and expects the client to hang up
```

## Top-level keys

| Key | Required | Meaning |
|---|---|---|
| `name` | no | Identifier used by `--port NAME=PORT`, `run.address(name)` and reports. Defaults to the file stem; inline scenarios must set it |
| `protocol` | **yes** | `raw`, or a FIX version: `fix42`, `fix44`, `fix50sp2` ([FIX](fix.md)) |
| `connections` | no | Number of clients this scenario expects, ≥ 1 (default `1`). Each plays the actions on its own connection |
| `messages` | when an action uses one | Named messages, by identifier |
| `actions` | **yes** | The conversation, in order |
| `dictionary`, `session` | no | FIX only ([FIX](fix.md)) |

Identifiers (`name`, message names, capture names) start with a letter and use letters, digits, `_` and `-`, up to 64 characters.

## Messages (`protocol: raw`)

A raw message is a YAML string, and **each character is one byte**. Use double quotes for escapes:

```yaml
messages:
  ping: "PING\r\n"                          # text
  heartbeat: "\x04\x00\x20\x03"             # binary: \xNN is the byte 0xNN
  login: "\x12\x00\x02\x01trader\x00s3cret\x00"
```

- `"\x80"` is the single byte 0x80, not its UTF-8 encoding. A character above U+00FF is an error.
- An empty message is an error (expecting nothing would always pass).
- A value that isn't a string (`ping: 1`) is an error with a hint to quote it.

Raw `recv` compares bytes exactly. For protocols sparring understands (FIX), messages are written by field instead.

## Actions

Each list item is one action, with the action as the key and its options as sibling keys. Actions that take no value can be written as a bare word.

| Action | Value | Options | Checks the client | What sparring does |
|---|---|---|---|---|
| `send` | message | | no | writes the message |
| `recv` | message | `timeout` (default `10s`), `as` (FIX) | **yes** | waits for the message and compares it |
| `pause` | duration | | no | waits; whatever the client sends meanwhile is kept for the next `recv` |
| `close` | | | no | closes the connection |
| `expect_close` | | `timeout` (default `10s`) | **yes** | expects the client to close the connection without sending anything else |

```yaml
actions:
  - send: welcome
  - recv: ping
    timeout: 2s
  - pause: 500ms
  - close                     # bare form
  - expect_close:             # with options: a null value plus sibling keys
    timeout: 3s
```

`recv` and `expect_close` are **assertions**: each is a test case in the report.

How they behave:

- **`recv`** fails as soon as the bytes received so far differ from the expected ones, without waiting for the rest. When it matches, exactly the message is consumed; anything after it stays buffered for the next action. It fails on its timeout (counted from the start of the `recv`) or when the client closes first.
- **`expect_close`** passes when the client closes (a reset counts, with a note). Any data before the close fails it; with FIX, the session first answers Logout, Heartbeat and TestRequest ([FIX](fix.md#the-session)).
- **The connection ends** after the last action. If the client sent bytes no action consumed, the connection still passes, with a warning. Unless the client already closed, sparring then closes the connection.
- **`close` and `expect_close` end the conversation**: an action after either is an error.
- **The first failure stops the connection**: the remaining actions are skipped, other connections carry on.

There is no `Shutdown` action: a run ends by itself once every expected client has played its scenario ([Running](running.md)).

## Durations

An integer and a unit, without a space: `250ms`, `10s`, `2m`. A bare number (`2`) is an error that suggests a unit. Timeouts must be greater than zero; `pause: 0ms` is allowed but warns.

## Validation

Every scenario is validated before anything listens. All problems in a file are reported at once (up to 20), each with its position:

```text
orders.yaml:12:5: unknown action 'recieve', did you mean 'recv'?
orders.yaml:14:11: recv references unknown message 'pnig', did you mean 'ping'?
orders.yaml:3:14: connections must be at least 1
```

Any error stops the run before it starts (CLI exit code 2). Warnings (an unused message, `pause: 0ms`, FIX fields outside the dictionary) are reported and the run goes on.

## Several clients, several scenarios

- `connections: N`: the scenario expects N identical clients. Each is numbered in the order it connected and plays every action on its own; a missing one fails the scenario, and so does an extra one. See [`examples/multi/scenario.yaml`](../examples/multi/scenario.yaml).
- A run can play several scenarios at once. Each listens on its own port, and a client plays the scenario whose port it connected to ([ADR 0001](adr/0001-one-port-per-scenario.md)).

## Inline scenarios

Python and Rust accept YAML text as well as files (`Scenario.from_yaml`). Its `name` comes from the `name` key or from the API, and errors point at `<inline:NAME>:line:column`.
