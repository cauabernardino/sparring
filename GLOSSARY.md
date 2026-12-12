# sparring

sparring plays the other side of a protocol session (usually the exchange or server) so that a client can be tested against it. This glossary fixes the words used in scenarios, reports, code and docs.

## Language

**Scenario**:
The conversation sparring holds with each client that connects to it: the messages it knows and the ordered actions it performs. One scenario can serve several identical clients, each played separately.
_Avoid_: Mapping, test, script

**Action**:
One entry in a scenario, always seen from sparring's side: sending a message, expecting one, pausing, closing the connection, or expecting the client to close it.
_Avoid_: Step, instruction, command

**Message**:
A named unit of data a scenario sends or expects, as it travels over the wire.
_Avoid_: Packet, frame, payload

**Assertion**:
An action that checks the client's behaviour (expecting a message, expecting the client to disconnect). Each assertion is a test case in a report.
_Avoid_: Check, expectation, test case

**Run**:
One execution of sparring over a set of scenarios. It ends by itself once every scenario has finished, when its timeout expires, or when it is stopped.
_Avoid_: Session, suite, test run

**Dictionary**:
The definition of one FIX version that sparring reads messages with: field names and tags, message types, enum values and repeating groups. Built in per protocol, or supplied by the scenario for venue-specific fields.
_Avoid_: Schema (reserved for SBE), spec

**Session**:
The protocol layer sparring runs under a scenario's actions on each connection: it stamps headers, counts sequence numbers and answers logon, logout, heartbeats and test requests by itself. A scenario can turn it off to script that traffic by hand.
_Avoid_: Connection (the TCP link the session runs on)

**Matcher**:
A rule a received field must satisfy in an expected message, other than plain equality: a regular expression, a set of allowed values, present or absent.
_Avoid_: Predicate, filter

**Capture**:
A received message kept under a name (`as: order`) so that later messages can reuse its values (`{{order.ClOrdID}}`).
_Avoid_: Variable, binding

**Template**:
A value in a message sparring sends that is filled in from a capture when it is sent, e.g. `"EX-{{order.ClOrdID}}"`.
_Avoid_: Placeholder, variable

**Client**:
The program under test, connecting to sparring.
_Avoid_: Peer, user, SUT
