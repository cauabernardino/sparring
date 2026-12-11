"""Client for examples/sbe.yaml: logon, then three heartbeats, then close."""
import argparse
import socket
import time

LOGON = b"\x14\x00\x00\x00\x02\x00\x01\x00\x00\x00user1\x00pass1\x00\x39\x30\x00\x00"
LOGON_ACK = b"\x0C\x00\x00\x00\x03\x00\x01\x00\x00\x00\x01\x00\x39\x30\x00\x00"
HEARTBEAT = b"\x08\x00\x00\x00\x01\x00\x01\x00\x00\x00"

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--port", type=int, default=6020)
args = parser.parse_args()

with socket.create_connection(("127.0.0.1", args.port)) as client:
    client.sendall(LOGON)
    response = client.recv(1024)
    print("logon acknowledged" if response == LOGON_ACK else f"unexpected reply: {response!r}")
    for _ in range(3):
        time.sleep(0.5)
        client.sendall(HEARTBEAT)
        print("heartbeat sent")
