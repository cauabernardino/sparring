"""Client for examples/fix44_sequence_gaps/scenario.yaml: loses messages on
purpose and recovers from each gap the way a FIX engine does.

fix_client.py has no resend handling, so this client does each step by hand
and sets its sequence counters (next_in, next_out) where an engine would.
"""

import argparse
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))  # the shared fix_client.py
from fix_client import FixClient, Message, sending_time

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--port", type=int, default=6020)
args = parser.parse_args()


def order(cl_ord_id: str) -> list[tuple[int, str]]:
    return [(11, cl_ord_id), (1, "ACC-1"), (55, "BTC-USD"), (54, "1"), (38, "100"), (40, "1"), (60, sending_time())]


def show(message: Message) -> str:
    flags = " PossDupFlag=Y" if message.get(43) == "Y" else ""
    return f"MsgSeqNum {message[34]}, MsgType {message.type}{flags}"


client = FixClient(args.port)

# Step 1: sparring's Logon has MsgSeqNum 10, and this client expects 1.
client.send("A", (98, "0"), (108, "30"))
logon = client.recv()
print(f"logon reply: {show(logon)}; expected 1, so 1 to 9 are missing")
client.send("2", (7, "1"), (16, "0"))
client.next_in = 1  # accept the answer from 1 on
gap_fill = client.recv()
assert gap_fill.type == "4" and gap_fill[123] == "Y", gap_fill
client.next_in = int(gap_fill[36])
print(f"gap fill: {show(gap_fill)}, NewSeqNo {gap_fill[36]}")

# Step 2: ORD-1 gets MsgSeqNum 3 but never goes on the wire.
lost_seq = client.next_out
lost_order = order("ORD-1")
lost_time = sending_time()
client.next_out += 1
second_order = order("ORD-2")
second_time = client.send("D", *second_order)
print(f"sent ORD-2 as {lost_seq + 1}; ORD-1 ({lost_seq}) was lost")

request = client.recv()
assert request.type == "2" and int(request[7]) == lost_seq, request
print(f"sparring asks for a resend from {lost_seq}: {show(request)}")
resume_at = client.next_out
client.next_out = lost_seq
for fields, first_sent in ((lost_order, lost_time), (second_order, second_time)):
    client.send("D", (43, "Y"), (122, first_sent), *fields)
client.next_out = resume_at
print(f"sent {lost_seq} to {resume_at - 1} again with PossDupFlag=Y")

# Step 3: the first acknowledgement is lost on the way. The client has the
# second one, so it asks for the missing number only (EndSeqNo = BeginSeqNo).
lost_ack = client.recv()
assert lost_ack.type == "8", lost_ack
missing = int(lost_ack[34])
print(f"lost the acknowledgement {missing}")
second_ack = client.recv()
print(f"acknowledgement {second_ack[34]} shows a gap; asking for {missing} again")
client.send("2", (7, str(missing)), (16, str(missing)))
resume_in = client.next_in
client.next_in = missing
resent = client.recv()
assert resent.type == "8" and resent.get(43) == "Y" and resent.get(122), resent
print(f"resent: {show(resent)}, ClOrdID {resent[11]}")
client.next_in = resume_in

client.send("5")
print("logout reply:", show(client.recv()))
client.close()
