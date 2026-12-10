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

**Client**:
The program under test, connecting to sparring.
_Avoid_: Peer, user, SUT
