# sparring

sparring plays the other side of a protocol session, usually the exchange or the server, so that you can test a client against it. This glossary gives the words to use in scenarios, reports, code and docs.

## Language

**Scenario**:
The conversation that sparring has with each client that connects to it: the messages that it knows and the actions that it does, in order. One scenario can serve many identical clients. Each client plays it on its own connection.
_Avoid_: Mapping, test, script

**Action**:
One step that sparring does in a scenario: send a message, expect a message, pause, close the connection, expect the client to close it, or expect the client to connect again.
_Avoid_: Step, instruction, command

**Message**:
A named unit of data a scenario sends or expects, as it travels over the wire.
_Avoid_: Packet, frame, payload

**Assertion**:
An action that checks what the client does: expect a message, or expect the client to close the connection. Each assertion is a test case in a report.
_Avoid_: Check, expectation, test case

**Run**:
One execution of sparring with a set of scenarios. It ends by itself when all scenarios finish, when its timeout ends, or when a user or the API stops it.
_Avoid_: Session, suite, test run

**Dictionary**:
The definition of one FIX version that sparring uses to read and write messages: field names and tags, message types, enum values and repeating groups. Each FIX protocol has a built-in dictionary. A scenario can give its own dictionary for the fields of a venue.
_Avoid_: Schema (reserved for SBE), spec

**Session**:
The protocol layer that sparring runs below the actions of a scenario, on each connection. It writes the headers, counts the sequence numbers, answers logon, logout, heartbeats and test requests, sends heartbeats and test requests on a timer, and recovers from sequence gaps, all by itself. A scenario can turn it off (`session: none`) and do that work with actions.
_Avoid_: Connection (the TCP link the session runs on)

**Repeating group**:
A list of entries in a FIX message, for example the parties of an order (`NoPartyIDs`). The **count field** gives the number of entries. Each **entry** is a set of fields that starts with the same field, the **delimiter** (`PartyID`). An entry can contain a repeating group of its own.
_Avoid_: Array, list, block

**Sequence gap**:
A jump in the FIX sequence numbers (`MsgSeqNum`) of one side, for example from 4 to 7. The other side asks for the missing messages with a ResendRequest. They come again with `PossDupFlag=Y`, or a gap fill (a SequenceReset with `GapFillFlag=Y`) skips them. The session holds the messages after the gap until their turn comes.
_Avoid_: Hole, missing range

**Reconnect**:
A new connection from the same client after the old connection ended, in the same conversation. The session continues on it: the sequence numbers and the sent messages stay, so the client can ask for what it missed.
_Avoid_: Retry, new session

**Dropped message**:
A message that sparring loses on purpose (`drop: true`). It uses up a sequence number and stays available for a resend, but sparring does not write it. So the client sees a sequence gap.
_Avoid_: Skipped message (a skipped action is a different thing), lost message

**Matcher**:
A rule, other than equality, for a field in an expected message: a regular expression, a set of permitted values, present or absent.
_Avoid_: Predicate, filter

**Capture**:
A received message that sparring keeps with a name (`as: order`), so that later messages can use its values (`{{order.ClOrdID}}`).
_Avoid_: Variable, binding

**Template**:
A value in a message that sparring sends. sparring fills it from a capture when it sends the message, for example `"EX-{{order.ClOrdID}}"`.
_Avoid_: Placeholder, variable

**Client**:
The program that you test. It connects to sparring.
_Avoid_: Peer, user, SUT
