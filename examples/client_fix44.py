"""Client for examples/fix44_new_order.yaml, written with the standard library only."""
import argparse
import socket
from datetime import datetime, timezone

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--port", type=int, default=6020)
args = parser.parse_args()

SOH = "\x01"


def encode(seq: int, msg_type: str, fields: list[tuple[int, str]]) -> bytes:
    now = datetime.now(timezone.utc).strftime("%Y%m%d-%H:%M:%S.%f")[:-3]
    header = [(35, msg_type), (49, "CLIENT"), (56, "EXCH"), (34, str(seq)), (52, now)]
    body = "".join(f"{tag}={value}{SOH}" for tag, value in header + fields)
    message = f"8=FIX.4.4{SOH}9={len(body)}{SOH}{body}"
    checksum = sum(message.encode()) % 256
    return f"{message}10={checksum:03}{SOH}".encode()


def receive(client: socket.socket) -> str:
    data = b""
    while f"{SOH}10=".encode() not in data or not data.endswith(SOH.encode()):
        data += client.recv(4096)
    return data.decode().replace(SOH, "|")


with socket.create_connection(("127.0.0.1", args.port)) as client:
    exchanges = [
        ("A", [(98, "0"), (108, "30")]),
        ("D", [(11, "ORD-1"), (1, "ACC-1"), (55, "BTC-USD"), (54, "1"), (38, "100"), (40, "1")]),
        ("5", []),
    ]
    for seq, (msg_type, fields) in enumerate(exchanges, start=1):
        client.sendall(encode(seq, msg_type, fields))
        print(f"send: 35={msg_type}")
        print(f"recv: {receive(client)}")
