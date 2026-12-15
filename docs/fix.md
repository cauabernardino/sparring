# FIX

Set `protocol` to `fix42`, `fix44` or `fix50sp2` and sparring speaks FIX tag=value. With FIX, sparring does these things:

- It reads and writes messages by field name.
- It decodes the messages from the client and checks only the fields that you list.
- It can copy values from a client message into its replies.
- It runs a **session** below the actions. The session writes the headers, answers Logon, Logout, Heartbeat and TestRequest, sends heartbeats on a timer, and recovers from sequence gaps.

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

## Repeating groups

A repeating group is a list of entries in a message, for example the parties of an order. Write a group under its count field (`NoPartyIDs`), as a list. Each entry is a map of fields, like the fields of a message:

```yaml
  - recv:
      NewOrderSingle:
        NoPartyIDs:
          - { PartyID: FIRM-7, PartyRole: EnteringFirm }
          - { PartyRole: ClientID }           # sparring does not check the other fields
  - send:
      ExecutionReport:
        NoPartyIDs:
          - { PartyRole: ExecutingFirm, PartyID: VENUE-1, PartyIDSource: D }
```

**In a `recv`**, the message must have exactly the entries of the list, in the same order. In each entry, sparring checks only the fields that you list. A failure names the entry, from 0:

```text
NewOrderSingle (D) did not match:
  NoPartyIDs (453)[1] PartyRole (452): expected 3 (CLIENT_ID); got 11 (ORDER_ORIGINATION_TRADER)
```

| Write | The group matches when |
|---|---|
| a list of entries | it has as many entries as the list, and each entry matches its item |
| `NoPartyIDs: []` | it has no entries |
| `NoPartyIDs: 2`, or a matcher | the count field matches, as a plain field |

The count field must also agree with the entries that follow it. An entry starts with the first field of the entry in the dictionary (the delimiter, `PartyID` here). If the count and the entries do not agree, the `recv` fails: `NoPartyIDs (453): count 3, but 2 entries start with PartyID (448)`.

**In a `send`**, sparring writes the count field and then the entries. In each entry, it writes the fields in the order of the dictionary, so the first field of the entry (the delimiter, `PartyID` here) comes first. Each entry must have that first field. To send no entries, do not write the group.

More rules:

- Groups can contain groups: an entry can have a list under a count field of its own.
- A field that is only in a group must be in an entry of that group. A field in an entry must be part of the entry in the dictionary.
- A group needs a message type that the dictionary defines.

[`examples/fix44_order_parties/scenario.yaml`](../examples/fix44_order_parties/scenario.yaml) checks the parties of an order, a nested group included. Its acknowledgement copies the entering firm and its trader from the order. Its client has a `--wrong` flag that shows a failure.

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
- To read a field in a group entry, give the group and the entry, from 0: `{{order.NoPartyIDs[1].PartyID}}`. Groups in entries work the same way: `{{order.NoLegs[0].NoLegStipulations[1].LegStipulationValue}}`.
- If the captured message does not have the field or the entry, the `send` fails: `order has no OrderQty (38)`, `order has no NoPartyIDs[1].PartyID (448)`.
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

The session checks each message when it arrives:

- The first message must be a Logon.
- `BeginString` must agree with the protocol.
- `SenderCompID` and `TargetCompID` must be present. Their values must agree with the CompIDs of the session ([Session settings](#session-settings)).
- `MsgSeqNum` must be present and a number. The Logon from the client sets the first number, unless you set `next_in_seq_num` ([Session settings](#session-settings)). A number that is too high or too low starts the rules in [Sequence gaps](#sequence-gaps).

If a check fails, the current action fails, also when it is a `pause`. Example: `BeginString FIX.4.2, expected FIX.4.4`.

### What the session answers

| The client sends | The session answers |
|---|---|
| Logon | Logon with `EncryptMethod=0` and the same `HeartBtInt`. It also sends `ResetSeqNumFlag=Y` if the client sent it, and `DefaultApplVerID=9` on FIX 5.0 SP2 |
| TestRequest | Heartbeat with the same `TestReqID` |
| Heartbeat | nothing |
| ResendRequest | the messages again ([Sequence gaps](#sequence-gaps)) |
| SequenceReset | nothing. It moves the next expected `MsgSeqNum` |
| Logout | Logout |

### Sequence gaps

The session recovers from gaps in the sequence numbers in both directions, as a venue does. The rules come from QuickFIX ([`Session.cpp`](https://github.com/quickfix/quickfix/blob/master/src/C%2B%2B/Session.cpp)).

**The client skips a number.** The session expects `MsgSeqNum` 5:

| The client sends | The session |
|---|---|
| 5 | accepts it. Then it accepts the held messages that are now in sequence |
| 7 | holds the message and sends `ResendRequest` with `BeginSeqNo=5` and `EndSeqNo=0`. While the gap is open, it sends no other ResendRequest |
| 3 with `PossDupFlag=Y` | drops it as a duplicate. The report shows it as session traffic |
| 3 without `PossDupFlag` | fails the current action with `MsgSeqNum 3 is too low, expected 5`. It sends Logout with `Text=MsgSeqNum too low, expecting 5 but received 3` and closes the connection |

More rules:

- The client fills the gap. It sends the messages again with `PossDupFlag=Y`, or it skips them with `SequenceReset` and `GapFillFlag=Y`. A message that the client sends again goes to the actions like all other messages.
- A held message goes to the actions only when its turn comes.
- A Logon or a ResendRequest that is too high gets its answer immediately. A Logout that is too high gets its answer and no ResendRequest.
- `SequenceReset` with `GapFillFlag=Y` sets the next expected number to its `NewSeqNo`. `NewSeqNo` must be more than its own `MsgSeqNum`.
- `SequenceReset` without `GapFillFlag=Y` is a reset. The session does not check its `MsgSeqNum`. Its `NewSeqNo` must not be lower than the expected number.

**The client asks for a resend.** The session answers a ResendRequest immediately, also when its `MsgSeqNum` is too high. For each number from `BeginSeqNo` to `EndSeqNo` (`0` means the last number sent):

- An application message that sparring sent goes again: the same `MsgSeqNum` and fields, `PossDupFlag=Y`, `OrigSendingTime` with the first `SendingTime`, and a new `SendingTime`.
- Session messages, raw strings and numbers that sparring did not send become one `SequenceReset` with `GapFillFlag=Y` for each run of numbers.
- A `BeginSeqNo` above the last number sent gets no messages. A `BeginSeqNo` or `EndSeqNo` that is missing or not a number fails the current action.

To test how a client recovers, start the sequence numbers at other values ([Session settings](#session-settings)), or make a gap with a changed `MsgSeqNum` ([Change the header](#change-the-header)):

```yaml
session:
  next_out_seq_num: 20   # sparring's Logon has MsgSeqNum 20; the client asks for 1 to 19
```

[`examples/fix44_sequence_gaps/scenario.yaml`](../examples/fix44_sequence_gaps/scenario.yaml) shows all of these steps. Its client loses messages on purpose, and the session recovers from each gap.

### Disconnects and lost messages

A real venue can drop the connection or lose a message. The client must then connect again, log on, and ask for what it missed. To test this, use `expect_reconnect` and `drop`:

```yaml
connections: 1
actions:
  - recv: NewOrderSingle
    as: order
  - send: ack
    drop: true             # sparring uses up MsgSeqNum 2, but does not write the ack
  - close                  # sparring drops the connection, with no Logout
  - expect_reconnect       # the client connects again; the same session continues
  - recv: Logout
  - expect_close
```

The client logs on again. The Logon reply has `MsgSeqNum` 3, so the client sees a gap and sends a ResendRequest. The session sends the ack again with `PossDupFlag=Y` ([Sequence gaps](#sequence-gaps)).

**`expect_reconnect`** expects the client to connect again, before its `timeout` (default `10s`):

- It must come right after `close` (sparring drops the client) or `expect_close` (the client drops by itself).
- It needs `connections: 1`.
- The conversation waits for the new connection from the start of that `close` or `expect_close`. So a client can connect again immediately. This connection is not an extra connection.
- The report shows one connection. A pass has a note with the new address: `client reconnected from 127.0.0.1:52341`. A timeout fails: `client did not reconnect within 10s`.

The session continues on the new connection:

| Stays | Starts again |
|---|---|
| The next `MsgSeqNum` in both directions | Held messages and an open ResendRequest |
| The messages that sparring sent, for a resend | The timers. They start with the next Logon reply |
| The CompIDs and the captures | The first message must be a Logon again |

The Logon gets the usual checks. A `MsgSeqNum` that is too high gets the Logon reply and then a ResendRequest. A number that is too low fails. `ResetSeqNumFlag=Y` starts both directions at 1. `next_out_seq_num` and `next_in_seq_num` apply only to the first connection. With `session: none`, `expect_reconnect` only waits for the new connection.

**`drop: true`** on a `send` loses the message on purpose:

- The message uses up its `MsgSeqNum`, and the session keeps it for a resend. But sparring does not write it.
- A ResendRequest gets a dropped application message in full. A dropped session message, such as a `Heartbeat`, becomes a gap fill.
- A dropped message does not count for the heartbeat timers, because nothing went on the wire.
- The report shows a note: `dropped MsgSeqNum 2; sparring did not write it`.
- `drop` needs the session, and a FIX message. A raw string has no sequence number.

**A wrong sequence number** needs no option. Change the `MsgSeqNum` in a `send` ([Change the header](#change-the-header)): a number below the expected one tests how the client handles "too low", and a number above it makes a gap.

[`examples/fix44_reconnect/scenario.yaml`](../examples/fix44_reconnect/scenario.yaml) shows the full flow. Its client has a `--wrong` flag: then it does not connect again, and the run fails.

### Heartbeats and silent clients

After sparring sends its Logon, the session watches the time, as a real venue does. It uses the `HeartBtInt` from the Logon of the client, in whole seconds:

| When | The session |
|---|---|
| sparring sent nothing for `HeartBtInt` seconds | sends a Heartbeat |
| the client sent nothing for 1.2 × `HeartBtInt` | sends a TestRequest with `TestReqID=TEST-1` (then `TEST-2`, …) |
| the client sent nothing for 2.4 × `HeartBtInt` | fails the current action, sends a Logout with `Text=heartbeat timeout`, and closes the connection |

Each message counts, not only heartbeats: a message from the client resets the two client timers, and a message from sparring resets the Heartbeat timer. The failure reads: `client sent nothing for 2400ms; no answer to TestRequest TEST-1`. These are the same factors as in QuickFIX ([`SessionState.h`](https://github.com/quickfix/quickfix/blob/master/src/C%2B%2B/SessionState.h)).

More rules:

- The timers run only while an action waits for the client: during a `recv`, a `pause` or an `expect_close` ([Who gets these messages](#who-gets-these-messages)). After the last action, no timer fires.
- The timers stop after a Logout, from the client or from sparring.
- While a TestRequest waits for an answer, the session sends no Heartbeat, as in QuickFIX.
- `HeartBtInt=0`, a `HeartBtInt` that is not a whole number, or `heartbeat: off` ([Session settings](#session-settings)) turns the timers off.

With `HeartBtInt=30`, a short test does not see these messages. To test them, make the client log on with a small value, such as `HeartBtInt=1`, and give the scenario an idle wait:

```yaml
actions:
  - recv: { Logon: { HeartBtInt: 1 } }
  - pause: 5s        # sparring sends Heartbeats and TestRequests; a silent client fails here
  - recv: Logout
  - expect_close
```

#### Turn the timers off

Heartbeats are on by default. To turn them off, set `heartbeat: off`:

```yaml
protocol: fix44
session:
  heartbeat: off
```

Then sparring sends no Heartbeat or TestRequest, and a silent client does not fail. The session still answers and checks all messages. Turn the timers off when the test is not about heartbeats and the client stays idle for a long time. For example, a client that logs on with a small `HeartBtInt` but does not send heartbeats in the test.

To script the heartbeats yourself, turn off the full session ([Turn off the session](#turn-off-the-session)).

### Who gets these messages

The session reads continuously while an action waits for the client: during a `recv`, a `pause` or an `expect_close`. A `send` only writes, and takes almost no time. The session decides who gets each message when the message arrives. The decision depends on the next action that reads, a `recv` or an `expect_close`:

- **That action is a `recv` for the same type** (for example, `- recv: Logout`). The action gets the message and checks it like all other messages. When the `recv` passes, the session sends its answer.
- **Any other case.** The session takes the message and sends its answer immediately, if it has one. The actions do not see the message. For example, a Heartbeat that comes while a `recv` waits for an order does not cause a failure.

Application messages always go to the actions, in the order that they arrive.

So `- recv: Logon` is optional. If you do not write it, the session still answers the Logon. Write it when you want to check the fields of the Logon.

`expect_close` works in the same way. Before the client closes the connection, the session takes a Logon, Heartbeat, TestRequest, ResendRequest, SequenceReset or Logout, and answers it. A reset also counts as a close.

The report shows all the messages that the session handled as **session traffic**. This includes session messages that come after the last action.

### Session settings

```yaml
session:
  sender_comp_id: VENUE   # optional
  target_comp_id: DESK-7  # optional
  heartbeat: off          # optional: on (default) or off
  next_out_seq_num: 20    # optional: MsgSeqNum of the first message from sparring (default 1)
  next_in_seq_num: 5      # optional: MsgSeqNum the session expects on the Logon
```

`heartbeat: off` turns off the timers. The session still answers and checks messages.

`next_out_seq_num` and `next_in_seq_num` take a whole number of 1 or more. If you do not set `next_in_seq_num`, the Logon from the client sets the first number. A Logon with `ResetSeqNumFlag=Y` starts both directions at 1, as in FIX. Then the two settings do not apply.

If you do not set the CompIDs, sparring takes them from the first message of the client. The TargetCompID of the client becomes the SenderCompID of sparring, and the opposite. After that, the session checks them on each message.

### Each client gets a new session

Outgoing sequence numbers start at 1 for each client, or at `next_out_seq_num`. sparring keeps no session data between clients or between runs. Only a reconnect continues the session ([Disconnects and lost messages](#disconnects-and-lost-messages)).

### Change the header

When the scenario lists a header field, sparring sends that value in place of the session value. This includes `BodyLength` and `CheckSum`. Use this to test a client against a bad counterparty.

```yaml
  - send: { Heartbeat: { MsgSeqNum: 1 } }       # a sequence number that sparring used before
```

A message with a changed `MsgSeqNum` does not use up a session number. If the changed number is higher than the next session number, the session continues after it. So `MsgSeqNum: 9`, when the next number is 5, makes a gap of 5 to 8. A real FIX engine sees the gap and asks for a resend. The session then sends a gap fill for these numbers.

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
| Heartbeats and silent clients | the session sends heartbeats and test requests, and fails a silent client | no timers |
| Sequence gaps | the session sends ResendRequest, and answers a ResendRequest | no checks. The actions get ResendRequest and SequenceReset |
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

sparring does not support these items yet:

- A template that copies a full repeating group. Copy the fields one by one (`{{order.NoPartyIDs[0].PartyID}}`).
- `NextExpectedMsgSeqNum (789)` on Logon.
- Reject messages. Where a real venue sends a Reject, the session fails the connection.
- Delays: session answers that come late, or a venue that stops sending. Use `pause` between actions.
- `expect_reconnect` with `connections` of more than 1.
