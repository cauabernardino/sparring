"""Client for examples/fix44_order_lifecycle/scenario.yaml: place, see a partial fill, cancel the rest."""

import argparse
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))  # the shared fix_client.py
from fix_client import FixClient, sending_time

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--port", type=int, default=6020)
args = parser.parse_args()

client = FixClient(args.port)
client.send("A", (98, "0"), (108, "30"))
client.recv()

order = [(11, "ORD-7"), (55, "BTC-USD"), (54, "1"), (38, "100"), (40, "2"), (44, "64250.5"), (59, "1")]
client.send("D", *order, (60, sending_time()))

for expected_status in ("0", "1"):  # New, then PartiallyFilled
    report = client.recv()
    assert report.type == "8" and report[39] == expected_status, report
    print(f"order {report[11]}: OrdStatus {report[39]}, CumQty {report[14]}, LeavesQty {report[151]}")

client.send("F", (41, "ORD-7"), (11, "CXL-1"), (55, "BTC-USD"), (54, "1"), (38, "100"), (60, sending_time()))
report = client.recv()
assert report[39] == "4" and report[41] == "ORD-7" and report[11] == "CXL-1", report
print(f"cancelled {report[41]} with {report[11]}, filled {report[14]} at {report[6]}")

client.send("5")
client.recv()
client.close()
