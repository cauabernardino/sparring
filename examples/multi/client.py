"""Clients for examples/multi/scenario.yaml: Redis-style PING, SET, GET and QUIT, all at once."""

import argparse
import socket
import threading


def command(*parts: str) -> bytes:
    """A RESP array of bulk strings, as Redis clients send commands."""
    encoded = [f"${len(part)}\r\n{part}\r\n" for part in parts]
    return f"*{len(parts)}\r\n{''.join(encoded)}".encode()


def session(number: int, sock: socket.socket, wrong_key: bool) -> None:
    key = "greting" if wrong_key else "greeting"
    exchanges = [
        (command("PING"), b"+PONG\r\n"),
        (command("SET", "greeting", "hello"), b"+OK\r\n"),
        (command("GET", key), b"$5\r\nhello\r\n"),
        (command("QUIT"), b"+OK\r\n"),
    ]
    with sock, sock.makefile("rb") as replies:
        for request, expected in exchanges:
            sock.sendall(request)
            reply = replies.readline()
            if expected.startswith(b"$"):
                reply += replies.readline()
            if reply != expected:
                print(f"client {number}: sent {request!r}, got {reply!r}")
                return
    print(f"client {number}: done")


parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--port", type=int, default=6020)
parser.add_argument("-n", "--clients", type=int, default=3)
parser.add_argument("--wrong", type=int, metavar="N", help="client number (1-based) that asks for the wrong key")
args = parser.parse_args()

# Connect one by one so client N is connection N in the report.
sockets = [socket.create_connection(("127.0.0.1", args.port), timeout=5) for _ in range(args.clients)]
threads = [
    threading.Thread(target=session, args=(number, sock, number == args.wrong))
    for number, sock in enumerate(sockets, start=1)
]
for thread in threads:
    thread.start()
for thread in threads:
    thread.join()
