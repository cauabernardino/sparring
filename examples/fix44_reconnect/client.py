"""Client for examples/fix44_reconnect/scenario.yaml: connects again after
sparring drops the connection, and asks for the message that it missed.
--wrong does not connect again, so expect_reconnect fails.

fix_client.py has no persistence and no resend handling, so this client
keeps its sequence counters across the connections by hand, as an engine
does with its message store.
"""

import argparse
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))  # the shared fix_client.py
from fix_client import FixClient, Message, sending_time

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--port", type=int, default=6020)
parser.add_argument("--wrong", action="store_true", help="do not connect again")
args = parser.parse_args()


def show(message: Message) -> str:
    flags = " PossDupFlag=Y" if message.get(43) == "Y" else ""
    return f"MsgSeqNum {message[34]}, MsgType {message.type}{flags}"


# Step 1: an order, and no acknowledgement.
client = FixClient(args.port)
client.send("A", (98, "0"), (108, "30"))
print("logon reply:", show(client.recv()))
client.send("D", (11, "ORD-1"), (1, "ACC-1"), (55, "BTC-USD"), (54, "1"), (38, "100"), (40, "1"), (60, sending_time()))
print("sent ORD-1")
try:
    lost = client.recv()
    raise AssertionError(f"expected no acknowledgement, got {lost}")
except ConnectionError:
    print("sparring closed the connection; no acknowledgement came")
client.sock.close()

if args.wrong:
    print("--wrong: not connecting again")
    sys.exit(0)

# Step 2: the same session on a new connection.
next_out, next_in = client.next_out, client.next_in
client = FixClient(args.port)
client.next_out, client.next_in = next_out, next_in
client.send("A", (98, "0"), (108, "30"))
logon = client.recv()
missing = next_in
print(f"logon reply: {show(logon)}; expected {missing}, so {missing} is missing")

# Step 3: ask for it again.
client.send("2", (7, str(missing)), (16, "0"))
resume_in = client.next_in
client.next_in = missing
resent = client.recv()
assert resent.type == "8" and resent.get(43) == "Y" and resent[11] == "ORD-1", resent
print(f"resent: {show(resent)}, ClOrdID {resent[11]}")
gap_fill = client.recv()
assert gap_fill.type == "4" and gap_fill[123] == "Y", gap_fill
client.next_in = max(resume_in, int(gap_fill[36]))
print(f"gap fill: {show(gap_fill)}, NewSeqNo {gap_fill[36]}")

client.send("5")
print("logout reply:", show(client.recv()))
client.close()
