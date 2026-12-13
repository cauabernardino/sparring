"""Client for examples/fix44_order_parties/scenario.yaml: sends an order with
two parties (a repeating group, one entry with a nested group) and checks the
parties in the acknowledgement. --wrong sends the parties in the wrong order,
so the recv of sparring fails."""

import argparse
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))  # the shared fix_client.py
from fix_client import FixClient, Message, sending_time

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--port", type=int, default=6020)
parser.add_argument("--wrong", action="store_true", help="send the parties in the wrong order")
args = parser.parse_args()

# A group on the wire: the count (NoPartyIDs, 453), then each entry. Each
# entry starts with its first field, PartyID (448).
entering_firm = [(448, "FIRM-7"), (447, "D"), (452, "7"), (802, "1"), (523, "Jo Bloggs"), (803, "2")]
account = [(448, "ACC-42"), (447, "D"), (452, "3")]
parties = account + entering_firm if args.wrong else entering_firm + account

# The tags of a NoPartyIDs entry, its NoPartySubIDs group included.
PARTY_TAGS = {tag for tag, _ in entering_firm + account}


def entries(message: Message) -> list[dict[int, str]]:
    """The NoPartyIDs entries of a message. Each one starts at PartyID."""
    tags = [tag for tag, _ in message.fields]
    assert 453 in tags, message
    start = tags.index(453)
    split: list[dict[int, str]] = []
    for tag, value in message.fields[start + 1 :]:
        if tag not in PARTY_TAGS:
            break
        if tag == 448:
            split.append({})
        split[-1][tag] = value
    return split


client = FixClient(args.port)
client.send("A", (98, "0"), (108, "30"))
client.recv()

order = [(11, "ORD-1"), (1, "ACC-42"), (453, "2"), *parties, (55, "BTC-USD"), (54, "1"), (38, "100"), (40, "1"), (60, sending_time())]
client.send("D", *order)
print("sent the order with NoPartyIDs=2:", "account, entering firm" if args.wrong else "entering firm, account")

try:
    ack = client.recv()
except ConnectionError:
    print("sparring closed the connection: the parties did not match (see the report below)")
    sys.exit(0)

print(f"acknowledgement: NoPartyIDs={ack[453]}")
for index, entry in enumerate(entries(ack)):
    print(f"  [{index}]", " ".join(f"{tag}={value}" for tag, value in entry.items()))
venue, firm = entries(ack)
assert venue[448] == "VENUE-1" and venue[452] == "1", ack
assert firm[448] == "FIRM-7" and firm[452] == "7", ack
assert firm[523] == "Jo Bloggs" and firm[803] == "2", ack

client.send("5")
client.recv()
client.close()
