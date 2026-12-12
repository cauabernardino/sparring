"""Client for examples/fix44_new_order/scenario.yaml: logon, one order, logout."""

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
print("logon reply:", client.recv())

order = [(11, "ORD-1"), (1, "ACC-1"), (55, "BTC-USD"), (54, "1"), (38, "100"), (40, "1")]
client.send("D", *order, (60, sending_time()))
report = client.recv()
assert report.type == "8" and report[11] == "ORD-1", report
print("execution report:", report)

client.send("5")
print("logout reply:", client.recv())
client.close()
