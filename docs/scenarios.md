# Scenarios

A scenario is one YAML file. It describes the conversation that sparring has with each client that connects to it: the messages that sparring knows and the actions that it does. Each action is a step that sparring does.

```yaml
name: greeting                 # optional; the default is the file name
protocol: raw
connections: 2                 # optional; the number of clients to expect (default 1)

messages:
  hello: "HELLO\n"
  welcome: "WELCOME\n"

actions:
  - send: welcome              # sparring speaks first
  - recv: hello                # then it expects HELLO from the client
    timeout: 5s
  - expect_close               # and it expects the client to close the connection
```

## Top-level keys

| Key | Required | Meaning |
|---|---|---|
| `name` | no | The identifier for `--port NAME=PORT`, `run.address(name)` and reports. The default is the file name without its extension. An inline scenario must set it |
| `protocol` | **yes** | `raw`, or a FIX version: `fix42`, `fix44`, `fix50sp2` ([FIX](fix.md)) |
| `connections` | no | The number of clients that the scenario expects, 1 or more (default `1`). Each client plays the actions on its own connection |
| `messages` | when an action uses one | The named messages, by identifier |
| `actions` | **yes** | The conversation, in order |
| `dictionary`, `session` | no | FIX only ([FIX](fix.md)) |

An identifier (`name`, a message name, a capture name) starts with a letter. It contains letters, digits, `_` and `-`, and it has a maximum of 64 characters.

## Messages (`protocol: raw`)

A raw message is a YAML string, and **each character is one byte**. Use double quotes for escapes:

```yaml
messages:
  ping: "PING\r\n"                          # text
  heartbeat: "\x04\x00\x20\x03"             # binary: \xNN is the byte 0xNN
  login: "\x12\x00\x02\x01trader\x00s3cret\x00"
```

- `"\x80"` is the single byte 0x80. It is not the UTF-8 encoding of that character. A character above U+00FF is an error.
- An empty message is an error, because a `recv` of an empty message would always pass.
- A value that is not a string (`ping: 1`) is an error. The error tells you to put quotes around it.

A raw `recv` compares the bytes exactly. For FIX, you write messages by field ([FIX](fix.md)).

## Actions

Each item in the list is one action. The action is the key, and its options are sibling keys. You can write an action without a value as a bare word.

| Action | Value | Options | Checks the client | What sparring does |
|---|---|---|---|---|
| `send` | message | `drop` (FIX) | no | Writes the message. With `drop: true`, it uses up the sequence number but does not write the message ([FIX](fix.md#disconnects-and-lost-messages)) |
| `recv` | message | `timeout` (default `10s`), `as` (FIX) | **yes** | Waits for the message and compares it |
| `pause` | duration | | no | Waits. It keeps the data that the client sends for the next `recv`. With FIX, the session continues to answer ([FIX](fix.md#who-gets-these-messages)) |
| `close` | | | no | Closes the connection |
| `expect_close` | | `timeout` (default `10s`) | **yes** | Expects the client to close the connection and to send nothing more |
| `expect_reconnect` | | `timeout` (default `10s`) | **yes** | FIX: after `close` or `expect_close`, expects the client to connect again. The session continues ([FIX](fix.md#disconnects-and-lost-messages)) |

```yaml
actions:
  - send: welcome
  - recv: ping
    timeout: 2s
  - pause: 500ms
  - close                     # bare form
  - expect_close:             # with options: no value, and sibling keys
    timeout: 3s
```

`recv`, `expect_close` and `expect_reconnect` are **assertions**. Each assertion is a test case in the report.

### How the actions work

- **`recv`** fails immediately when the received bytes are different from the expected bytes. It does not wait for the remaining bytes. When the message matches, `recv` takes only that message. The next action gets the bytes that come after it.
- **`recv`** also fails when its timeout ends, or when the client closes the connection first. The timeout starts when the `recv` starts.
- **`expect_close`** passes when the client closes the connection. A reset also passes, with a note. If the client sends data before it closes, `expect_close` fails. With FIX, the session first takes Logon, Heartbeat, TestRequest and Logout, and answers them ([FIX](fix.md#the-session)).
- **`close` and `expect_close` end the conversation**, unless `expect_reconnect` comes next. Any other action after them is an error.
- **The first failure stops the connection.** sparring skips the remaining actions on that connection. The other connections continue.

### After the last action

The connection ends after the last action:

- If the client sent bytes that no action took, the connection passes with a warning.
- If the client did not close the connection, sparring closes it.

You do not write a shutdown action. A run ends when each expected client has played its scenario ([Running](running.md)).

## Durations

A duration is an integer and a unit, with no space: `250ms`, `10s`, `2m`.

- A number without a unit (`2`) is an error. The error tells you which units to use.
- A timeout must be more than zero.
- `pause: 0ms` is permitted, but it gives a warning.

## Validation

sparring validates each scenario before it listens. It shows all the problems in a file together (a maximum of 20), each with its position:

```text
orders.yaml:12:5: unknown action 'recieve', did you mean 'recv'?
orders.yaml:14:11: recv references unknown message 'pnig', did you mean 'ping'?
orders.yaml:3:14: connections must be at least 1
```

- An error stops the run before it starts (CLI exit code 2).
- A warning does not stop the run. Examples: a message that no action uses, `pause: 0ms`, a FIX field that is not in the dictionary.

## More than one client or scenario

- **`connections: N`.** The scenario expects N identical clients. sparring gives each client a number, in the order that they connect. Each client plays all the actions on its own connection. A missing client fails the scenario, and an extra client also fails it. See [`examples/multi/scenario.yaml`](../examples/multi/scenario.yaml).
- **More than one scenario.** A run can play many scenarios at the same time. Each scenario listens on its own port. A client plays the scenario of the port that it connects to ([ADR 0001](adr/0001-one-port-per-scenario.md)).

## Inline scenarios

Python and Rust also accept YAML text in place of a file (`Scenario.from_yaml`). The scenario name comes from the `name` key or from the API. Errors show the position as `<inline:NAME>:line:column`.
