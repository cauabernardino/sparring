# FIX

Set `protocol` to `fix42`, `fix44` or `fix50sp2` and sparring speaks FIX tag=value. With FIX, sparring does these things:

- It reads and writes messages by field name.
- It decodes the messages from the client and checks only the fields that you list.
- It can copy values from a client message into its replies.
- It runs a **session** below the actions. The session writes the headers and answers Logon, Logout, Heartbeat and TestRequest.

```yaml
protocol: fix44

messages:
  ack:
    ExecutionReport:
      OrderID: "EX-{{order.ClOrdID}}"
      ExecID: "EX-{{order.ClOrdID}}-1"
      ExecType: New
      OrdStatus: New
      ClOrdID: "{{order.ClOrdID}}"        # copied from the captured order
      Symbol: "{{order.Symbol}}"
      Side: "{{order.Side}}"
      LeavesQty: "{{order.OrderQty}}"
      CumQty: 0
      AvgPx: 0

actions:
  - recv: { Logon: { HeartBtInt: 30 } }   # the session sends the Logon reply
  - recv:
      NewOrderSingle:
        ClOrdID: { regex: "^ORD-\\d+$" }
        Side: { one_of: [Buy, Sell] }
        OrderQty: 100
        Account: { present }
    as: order
  - send: ack
  - recv: Logout                          # the session sends the Logout reply
  - expect_close
```

## Versions

| `protocol` | BeginString | Built-in dictionaries |
|---|---|---|
| `fix42` | `FIX.4.2` | FIX 4.2 |
| `fix44` | `FIX.4.4` | FIX 4.4 |
| `fix50sp2` | `FIXT.1.1` | FIXT 1.1 (session) and FIX 5.0 SP2 (application) |

Venues use all three versions. Examples: [Kraken](https://docs.kraken.com/exchange/api-reference/unified-fix/header-trailer) (4.4), [Cboe US equities](https://cdn.cboe.com/resources/techspec/technical-specifications-cboe-titanium-u-s-equities-fix-specification.md) (4.2) and [Coinbase Exchange](https://docs.cdp.coinbase.com/exchange/fix-api/connectivity.md) (5.0 SP2). The [FIX Trading Community](https://www.fixtrading.org/?p=12444) publishes the standards.

## Dictionaries

A dictionary defines one FIX version:

- field names and tags (`Side` is 54);
- message types (`NewOrderSingle` is `D`);
- enum values (`1` is `BUY`);
- repeating groups.

sparring reads dictionaries in the QuickFIX XML format. It includes the [QuickFIX dictionaries](https://github.com/quickfix/quickfix/tree/master/spec) for the versions above, under the [QuickFIX Software License](../crates/sparring-core/dictionaries/LICENSE-QUICKFIX).

Venues frequently add their own fields. To use them, give the scenario the dictionary of the venue:

```yaml
protocol: fix50sp2
dictionary: dictionaries/venue-fix50sp2.xml   # relative to the scenario file
```

- The file replaces the full application dictionary. It must contain every message type and field that the scenario uses.
- For `fix50sp2`, the FIXT 1.1 session layer (header, trailer, Logon, Heartbeat, …) stays built in.
- An error in the file is a scenario error. It shows the line and column in the XML.

See [`examples/fix50sp2_venue/scenario.yaml`](../examples/fix50sp2_venue/scenario.yaml) and its [dictionary](../examples/fix50sp2_venue/venue-fix50sp2.xml). That dictionary defines only NewOrderSingle and ExecutionReport.

## Messages

A FIX message is a map with one key, the message type. That key holds a map of fields:

```yaml
messages:
  ack:
    ExecutionReport:              # by dictionary name, or a MsgType: "8"
      ExecType: New               # enum by name, or by value: "0"
      "5002": desk-7              # any field by tag number
```

| Part | You can write |
|---|---|
| Message type | A dictionary name (`NewOrderSingle`), a dictionary MsgType (`D`), or a custom type of one to three letters and digits (`U5`) |
| Field | A dictionary name, or a tag number (`5001:` or `"5001":`). An unknown name is an error, with a suggestion. A field that the dictionary does not list for that message gives a warning |
| Value | Text. sparring keeps numbers exactly as you write them (`100.50` stays `100.50`). `true` and `false` become `Y` and `N` |
| Enum value | A value or a name from the dictionary. Names ignore case and underscores, so `Buy`, `BUY` and `"1"` are the same. A value that the dictionary does not know gives a warning, and sparring sends it as written. Use this to test a client with bad values |

**Inline messages.** An action can contain the message itself: `- recv: { Logon: { HeartBtInt: 30 } }`. A type without fields is also correct: `- recv: Logout`.

**Raw strings.** sparring sends a string message byte for byte. It adds no header and uses no sequence number. Use a raw string to send a broken frame (see [`examples/fix44_bad_counterparty/scenario.yaml`](../examples/fix44_bad_counterparty/scenario.yaml)). A `recv` of a raw string is an error, because sparring matches FIX messages by field.

## Matching (`recv`)

A `recv` passes when the next message from the client has the expected type and all the listed fields match. sparring ignores the fields that you do not list.

| Write | The field matches when it is |
|---|---|
| `OrderQty: 100`, `Side: Buy` | present and equal |
| `ClOrdID: { regex: "^ORD-\\d+$" }` | present and matches the regex. The regex is not anchored unless the pattern has anchors |
| `Side: { one_of: [Buy, Sell] }` | present and one of the values |
| `Account: { present }` | present, with any value |
| `Text: { absent }` | not present |

sparring compares values as text, so `100` and `100.0` are different. When a `recv` fails, the report shows each field that does not match. Then it shows the message as received:

```text
NewOrderSingle (D) did not match:
  Side (54): expected one of 1 (BUY), 2 (SELL); got 5 (SELL_SHORT)
  Account (1): expected present; missing
  received: 8=FIX.4.4|9=142|35=D|49=CLIENT|56=EXCH|34=2|…|10=201|
```

## Captures and templates

Add `as: name` to a `recv` to keep the received message. This is a **capture**. A later `send` can read its fields with `{{name.Field}}`, by field name or by tag number. This is a **template**. A value can have text and templates together:

```yaml
  - recv: NewOrderSingle
    as: order
  - send:
      ExecutionReport:
        OrderID: "EX-{{order.ClOrdID}}"
        LeavesQty: "{{order.OrderQty}}"
        VenueOrderTag: "{{order.5002}}"
```

- A template must read a capture from an earlier action. sparring checks this when it loads the scenario.
- If the captured message does not have the field, the `send` fails: `order has no OrderQty (38)`.
- You can use templates only in a `send`, and matchers only in a `recv`.

[`examples/fix44_order_lifecycle/scenario.yaml`](../examples/fix44_order_lifecycle/scenario.yaml) copies values through an order, its fills and its cancel.

## The session

By default, sparring runs a FIX session below the actions on each connection. The session does the standard FIX work, so the scenario can show only the business messages.

### What the session sends

The session adds these fields to each message that sparring sends:

- `BeginString`, `BodyLength`, `MsgType`;
- `SenderCompID`, `TargetCompID`;
- `MsgSeqNum`, `SendingTime` (UTC, with milliseconds);
- `CheckSum`.

The CompIDs are present only when you set them, or after the first message from the client. The header comes first, in the standard order. The other fields follow, in the order that the scenario lists them.

### What the session checks

The session checks each received message before the `recv` compares it:

- The first message must be a Logon.
- `BeginString` must agree with the protocol.
- `SenderCompID` and `TargetCompID` must be present. Their values must agree with the [CompIDs](#compids) of the session.
- `MsgSeqNum` must be present and a number. It must be one more than the previous number. The Logon from the client sets the first number.

If a check fails, the current `recv` fails. Example: `MsgSeqNum 5, expected 3`.

### What the session answers

| The client sends | The session answers |
|---|---|
| Logon | Logon with `EncryptMethod=0` and the same `HeartBtInt`. It also sends `ResetSeqNumFlag=Y` if the client sent it, and `DefaultApplVerID=9` on FIX 5.0 SP2 |
| TestRequest | Heartbeat with the same `TestReqID` |
| Heartbeat | nothing |
| Logout | Logout |

### Who gets these messages

It depends on the current action:

- **The action is a `recv` for that type** (for example, `- recv: Logout`). The action gets the message and checks it like all other messages. When the `recv` passes, the session sends its answer.
- **Any other action.** The session takes the message and sends its answer, if it has one. The actions do not see the message. For example, a Heartbeat that comes while a `recv` waits for an order does not cause a failure.

So `- recv: Logon` is optional. If you do not write it, the session still answers the Logon. Write it when you want to check the fields of the Logon.

`expect_close` works in the same way. Before the client closes the connection, the session takes a Logon, Heartbeat, TestRequest or Logout, and answers it. A reset also counts as a close.

The session reads only while an action waits for the client. If a TestRequest comes during a `pause` or a `send`, the session answers it when the next action reads.

The report shows all the messages that the session handled as **session traffic**. This includes session messages that come after the last action.

### CompIDs

```yaml
session:
  sender_comp_id: VENUE   # optional
  target_comp_id: DESK-7  # optional
```

If you do not set them, sparring takes them from the first message of the client. The TargetCompID of the client becomes the SenderCompID of sparring, and the opposite. After that, the session checks them on each message.

### Each connection is a new session

Outgoing sequence numbers start at 1 on each connection. sparring keeps no session data between connections or between runs.

### Change the header

When the scenario lists a header field, sparring sends that value in place of the session value. This includes `BodyLength` and `CheckSum`. Use this to test a client against a bad counterparty.

```yaml
  - send: { Heartbeat: { MsgSeqNum: 1 } }       # a sequence number that sparring used before
```

A message with a changed `MsgSeqNum` still uses up the next session number. So the next message skips one number. A real FIX engine sees this as a gap and asks for a resend.

### Turn off the session

Set `session: none` to turn off the session:

```yaml
protocol: fix44
session: none
```

Then sparring does only what the actions say. It sends no answers, it checks only the frame, and it counts no sequence numbers. Use this to test how a client runs its own session: its heartbeat interval, its answer to a TestRequest, or its logout.

| | Session on (default) | `session: none` |
|---|---|---|
| Fields that sparring adds to a `send` | the full header and `CheckSum` | `BeginString`, `BodyLength`, `MsgType` and `CheckSum` only |
| Checks on a received message | frame, BeginString, CompIDs, MsgSeqNum, Logon first | frame only (BodyLength and CheckSum) |
| Logon, Heartbeat, TestRequest and Logout from the client | the session takes them, and answers Logon, TestRequest and Logout | the actions get them, like all other messages |
| A Heartbeat while a `recv` waits for an order | the session takes it, and the `recv` continues to wait | the `recv` fails with a mismatch |
| A message before the client closes, in `expect_close` | the session takes Logon, Heartbeat, TestRequest and Logout | each message fails `expect_close` |
| Session traffic in the report | the messages that the session handled | none. A session message after the last action gives a warning |

With `session: none`, the scenario must do the session work:

- **Send the header fields.** Write `SenderCompID`, `TargetCompID`, `MsgSeqNum` and `SendingTime` in each message that sparring sends. A FIX client usually rejects a message without them.
- **Count the sequence numbers.** Write the correct `MsgSeqNum` in each `send`. To check the numbers from the client, list `MsgSeqNum` in each `recv`.
- **Answer the client.** Add a `send` for each Logon, TestRequest or Logout reply that the client waits for.
- **Expect each message.** Add a `recv` for each message the client sends, including heartbeats. An unexpected message fails the current `recv`.

A capture can copy values from the client, for example `HeartBtInt: "{{logon.HeartBtInt}}"`.

```yaml
actions:
  - recv: { Logon: { MsgSeqNum: 1, HeartBtInt: 1 } }
    as: logon
  - send:
      Logon:
        SenderCompID: EXCH
        TargetCompID: CLIENT
        MsgSeqNum: 1
        SendingTime: "{{logon.SendingTime}}"   # a real venue writes its own clock
        EncryptMethod: None
        HeartBtInt: "{{logon.HeartBtInt}}"
  - recv: { Heartbeat: { MsgSeqNum: 2 } }    # the client must send a heartbeat
    timeout: 2s
```

The full example is [`examples/fix44_scripted_session/scenario.yaml`](../examples/fix44_scripted_session/scenario.yaml).

## Not yet

These items come in 0.2.0:

- Repeating groups in scenarios. sparring decodes received messages with groups correctly, but a group field in a scenario is an error for now.
- Heartbeats that sparring sends on a timer.
- ResendRequest, SequenceReset and sequence gaps.
