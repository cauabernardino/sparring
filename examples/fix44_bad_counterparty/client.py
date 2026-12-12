"""Client for examples/fix44_bad_counterparty/scenario.yaml: handles a reject, a broken
frame and a stale sequence number the way a FIX engine should."""

import argparse
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))  # the shared fix_client.py
from fix_client import FixClient, Garbled, SeqTooLow, sending_time

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--port", type=int, default=6020)
args = parser.parse_args()

client = FixClient(args.port)
client.send("A", (98, "0"), (108, "30"))
client.recv()

client.send("D", (11, "ORD-9"), (55, "NOPE-USD"), (54, "2"), (38, "5"), (40, "1"), (60, sending_time()))
reject = client.recv()
assert reject[39] == "8", reject
print(f"order rejected: OrdRejReason {reject[103]}, {reject[58]!r}")

while True:
    try:
        client.recv()
    except Garbled as broken:
        print(f"ignoring a broken frame: {broken}")
    except SeqTooLow as stale:
        print(f"logging out: {stale}")
        client.send("5", (58, str(stale)))
        break

print("logout reply:", client.recv(), sep="\n  ")
client.close()
