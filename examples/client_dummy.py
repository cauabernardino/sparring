"""Client for examples/dummy.yaml."""
import argparse
import socket

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--port", type=int, default=6020)
args = parser.parse_args()

with socket.create_connection(("127.0.0.1", args.port)) as client:
    for message in (b"+hello world", b"-123neg"):
        client.sendall(message)
        print(f"send: {message!r}")
    print(f"recv: {client.recv(1024)!r}")
