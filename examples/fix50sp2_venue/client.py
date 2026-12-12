"""Client for examples/fix50sp2_venue/scenario.yaml: FIXT 1.1 logon, one market order with venue fields."""

import argparse
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))  # the shared fix_client.py
from fix_client import FixClient, sending_time

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--port", type=int, default=6020)
args = parser.parse_args()

client = FixClient(args.port, begin_string="FIXT.1.1", sender="DESK-7", target="VENUE")
client.send("A", (98, "0"), (108, "30"), (1137, "9"))
logon = client.recv()
assert logon[1137] == "9", logon
print("logged on, DefaultApplVerID", logon[1137])

order = [(11, "ORD-3"), (55, "ETH-USD"), (54, "2"), (38, "4"), (40, "1"), (5001, "T"), (5002, "desk-7-algo")]
client.send("D", *order, (60, sending_time()))
fill = client.recv()
assert fill[39] == "2" and fill[5002] == "desk-7-algo", fill
print(f"filled {fill[32]} {fill[55]} at {fill[31]}, tag {fill[5002]}")

client.send("5")
client.recv()
client.close()
