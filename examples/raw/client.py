"""Client for examples/raw/scenario.yaml: the made-up binary protocol, from the client side."""

import argparse
import socket
import struct
import time

HELLO, LOGIN, LOGIN_OK, QUOTE_REQUEST, QUOTE, HEARTBEAT, BYE = 0x01, 0x02, 0x03, 0x10, 0x11, 0x20, 0x7F


def frame(kind: int, seq: int, payload: bytes = b"") -> bytes:
    """length (u16 LE, whole frame) | type | seq | payload"""
    return struct.pack("<HBB", 4 + len(payload), kind, seq) + payload


def read_frame(sock: socket.socket) -> tuple[int, int, bytes]:
    head = sock.recv(2, socket.MSG_WAITALL)
    (length,) = struct.unpack("<H", head)
    rest = sock.recv(length - 2, socket.MSG_WAITALL)
    return rest[0], rest[1], rest[2:]


parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--port", type=int, default=6020)
args = parser.parse_args()

with socket.create_connection(("127.0.0.1", args.port), timeout=5) as sock:
    kind, _, version = read_frame(sock)
    assert kind == HELLO, f"expected HELLO, got {kind:#x}"
    print(f"server says hello: {version.decode()}")

    sock.sendall(frame(LOGIN, 1, b"trader\x00s3cret\x00"))
    kind, _, payload = read_frame(sock)
    assert kind == LOGIN_OK, f"expected LOGIN_OK, got {kind:#x}"
    print(f"logged in, session {struct.unpack('<I', payload)[0]}")

    sock.sendall(frame(QUOTE_REQUEST, 2, b"BTCUSD"))
    kind, _, payload = read_frame(sock)
    assert kind == QUOTE, f"expected QUOTE, got {kind:#x}"
    bid, ask = struct.unpack("<II", payload[6:])
    print(f"{payload[:6].decode()}: bid {bid / 100:.2f}, ask {ask / 100:.2f}")

    for seq in (3, 4):
        time.sleep(1)
        sock.sendall(frame(HEARTBEAT, seq))
        print("heartbeat")

    sock.sendall(frame(BYE, 5))
print("bye")
