# FIX

With `protocol: fix42`, `fix44` or `fix50sp2`, sparring speaks FIX tag=value. You write messages by field name; sparring decodes what the client sends, checks only the fields you list, builds replies from values the client sent, and runs a session underneath that stamps headers and answers logon, logout, heartbeats and test requests.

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

Venues use all three, for example [Kraken](https://docs.kraken.com/exchange/api-reference/unified-fix/header-trailer) (4.4), [Cboe US equities](https://cdn.cboe.com/resources/techspec/technical-specifications-cboe-titanium-u-s-equities-fix-specification.md) (4.2) and [Coinbase Exchange](https://docs.cdp.coinbase.com/exchange/fix-api/connectivity.md) (5.0 SP2). The standards are published by the [FIX Trading Community](https://www.fixtrading.org/?p=12444).

## Dictionaries

A dictionary is the definition of one FIX version: field names and tags (`Side` is 54), message types (`NewOrderSingle` is `D`), enum values (`1` is `BUY`) and repeating groups. sparring reads dictionaries in QuickFIX's XML format and ships [QuickFIX's](https://github.com/quickfix/quickfix/tree/master/spec) for the versions above, under the [QuickFIX Software License](../crates/sparring-core/dictionaries/LICENSE-QUICKFIX).

Venues often add their own fields. Give the scenario the venue's dictionary:

```yaml
protocol: fix50sp2
dictionary: dictionaries/venue-fix50sp2.xml   # relative to the scenario file
```

It replaces the whole application dictionary, so every message type and field the scenario uses must be in it; the example's file defines only NewOrderSingle and ExecutionReport. For `fix50sp2`, the FIXT 1.1 session layer (header, trailer, Logon, Heartbeat, …) stays built in. Problems in the file are scenario errors pointing at the XML line and column. See [`examples/fix50sp2_venue/scenario.yaml`](../examples/fix50sp2_venue/scenario.yaml) and its [dictionary](../examples/fix50sp2_venue/venue-fix50sp2.xml).

## Messages

A FIX message is a map with one key, its type, holding a map of fields:

```yaml
messages:
  ack:
    ExecutionReport:              # by dictionary name, or a MsgType: "8"
      ExecType: New               # enum by name, or by value: "0"
      "5002": desk-7              # any field by tag number
```

- **Message type**: a dictionary name (`NewOrderSingle`), a dictionary `MsgType` (`D`), or any other type of up to three letters and digits (`U5`) for custom messages.
- **Fields**: dictionary names or tag numbers (`5001:` or `"5001":`). An unknown name is an error with a suggestion. A field the dictionary doesn't list for that message warns.
- **Values** are written as text. Numbers are kept exactly as written (`100.50` stays `100.50`), and `true`/`false` become `Y`/`N`.
- **Enums** take a value or a name. Names come from the dictionary and ignore case and underscores, so `Buy`, `BUY` and `"1"` are the same. A value the dictionary doesn't know is sent as written, with a warning, so clients can be tested with bad values.
- **Inline messages**: actions can also write messages in place: `- recv: { Logon: { HeartBtInt: 30 } }`. A bare type with no fields listed works too: `- recv: Logout`.
- **Raw strings**: a string message is sent byte for byte, with nothing stamped and no sequence number used. Use it for garbled input (see [`examples/fix44_bad_counterparty/scenario.yaml`](../examples/fix44_bad_counterparty/scenario.yaml)). `recv` of a raw string is an error: FIX messages are matched by field.

## Matching (`recv`)

A `recv` passes when the client's next message has the expected type and every listed field matches. Unlisted fields are ignored.

| Write | Matches when the field is |
|---|---|
| `OrderQty: 100`, `Side: Buy` | present and equal |
| `ClOrdID: { regex: "^ORD-\\d+$" }` | present and matching the regex (unanchored unless the pattern anchors) |
| `Side: { one_of: [Buy, Sell] }` | present and one of the values |
| `Account: { present }` | present, any value |
| `Text: { absent }` | not present |

Values are compared as text: `100` and `100.0` differ. When a `recv` fails, the report lists every field that didn't match, then the message as received:

```text
NewOrderSingle (D) did not match:
  Side (54): expected one of 1 (BUY), 2 (SELL); got 5 (SELL_SHORT)
  Account (1): expected present; missing
  received: 8=FIX.4.4|9=142|35=D|49=CLIENT|56=EXCH|34=2|…|10=201|
```

## Captures and templates

`as: name` on a `recv` keeps the received message. Later `send`s read its fields with `{{name.Field}}`, by field name or tag number. A value can mix text and templates:

```yaml
  - recv: NewOrderSingle
    as: order
  - send:
      ExecutionReport:
        OrderID: "EX-{{order.ClOrdID}}"
        LeavesQty: "{{order.OrderQty}}"
        VenueOrderTag: "{{order.5002}}"
```

- A template must read a capture made earlier in the scenario. This is checked when loading.
- If the captured message doesn't have the field, the `send` fails: `order has no OrderQty (38)`.
- Templates only work in `send`, and matchers only in `recv`.

[`examples/fix44_order_lifecycle/scenario.yaml`](../examples/fix44_order_lifecycle/scenario.yaml) carries values across an order, its fills and its cancel.

## The session

By default, sparring runs a FIX session under the actions on every connection.

**What it sends.** Every message it sends gets `BeginString`, `BodyLength`, `MsgType`, `SenderCompID`, `TargetCompID`, `MsgSeqNum`, `SendingTime` (UTC, milliseconds) and `CheckSum`. The header comes first in the standard order, then the fields in the order the scenario lists them.

**What it checks.** Every received message is checked before matching: `BeginString`, the CompIDs, and a `MsgSeqNum` exactly one above the previous one. The client's Logon sets the starting sequence number. The first message must be a Logon. A failed check fails the current `recv`, e.g. `MsgSeqNum 5, expected 3`.

**What it answers.**

| The client sends | The session answers |
|---|---|
| Logon | Logon: `EncryptMethod=0`, `HeartBtInt` echoed, `ResetSeqNumFlag=Y` echoed if sent, `DefaultApplVerID=9` on FIX 5.0 SP2 |
| TestRequest | Heartbeat with the `TestReqID` |
| Heartbeat | nothing |
| Logout | Logout |

**Who gets those messages.** When the current action is a `recv` for that type (`- recv: Logout`), the action receives the message and checks it like any other; the session answers once the `recv` has passed. Otherwise the session handles it quietly, and the scenario never sees it: a Heartbeat arriving while you wait for an order doesn't get in the way. Session messages arriving after the last action are recorded too. Everything the session handled appears in the report as session traffic.

So `- recv: Logon` is optional: leave it out and the session still answers the client's Logon; write it to check the Logon's fields. The same goes for `expect_close`, which answers a Logout, Heartbeat or TestRequest that comes before the client hangs up (a reset counts as hanging up). The session only reads while an action is waiting for the client: a TestRequest arriving during a `pause` or a `send` is answered when the next action reads.

**CompIDs.**

```yaml
session:
  sender_comp_id: VENUE   # optional
  target_comp_id: DESK-7  # optional
```

Unset, sparring takes them from the client's first message: its TargetCompID becomes sparring's SenderCompID, and the other way round. Set or taken, they are checked on every later message.

**Each connection is a fresh session.** Outgoing sequence numbers start at 1, and nothing is stored between connections or runs.

### Overriding the header

Any header field the scenario lists replaces what the session would write, including `BodyLength` and `CheckSum`. That's how you test a client against a bad counterparty. An overridden `MsgSeqNum` still uses up the session's next number, so the following message jumps ahead (a gap a real engine would ask to have resent):

```yaml
  - send: { Heartbeat: { MsgSeqNum: 1 } }       # a sequence number already used
```

### Turning the session off

`session: none` turns the session off. sparring then answers nothing and checks nothing, every message goes to the actions, and sparring writes only `BeginString`, `BodyLength`, `MsgType` and `CheckSum`. Logon, heartbeats and logout become actions you script, header fields included. See [`examples/fix44_scripted_session/scenario.yaml`](../examples/fix44_scripted_session/scenario.yaml).

## Not yet

These come in 0.2.0:

- repeating groups in scenarios (received messages with groups decode correctly; listing a group field is an error for now);
- sparring sending its own heartbeats on a timer;
- ResendRequest and SequenceReset handling, and sequence gaps.
