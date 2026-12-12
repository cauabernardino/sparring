"""Client for examples/fix44_scripted_session/scenario.yaml: a session loop with
heartbeats, test request answers and logout, against a scripted venue."""

import argparse
import time
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))  # the shared fix_client.py
from fix_client import FixClient

HEART_BT_INT = 1.0

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--port", type=int, default=6020)
args = parser.parse_args()

client = FixClient(args.port)
client.send("A", (98, "0"), (108, str(int(HEART_BT_INT))))
print("logon reply:", client.recv())

while True:
    # FIX heartbeats count from the last message *sent*: anything we send resets the timer.
    idle_left = HEART_BT_INT - (time.monotonic() - client.last_sent)
    try:
        message = client.recv(timeout=max(idle_left, 0.01))
    except TimeoutError:
        print("idle: heartbeat")
        client.send("0")
        continue
    if message.type == "1":
        print(f"test request {message[112]}: heartbeat")
        client.send("0", (112, message[112]))
    elif message.type == "5":
        print(f"logout requested: {message.get(58)}")
        client.send("5")
        break

client.close()
