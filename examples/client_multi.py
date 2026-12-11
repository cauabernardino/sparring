"""Clients for examples/multi.yaml, all running at the same time."""
import argparse
import socket
import threading


def session(client: int, sock: socket.socket, wrong_ping: bool) -> None:
    ping = b"PIGN\n" if wrong_ping else b"PING\n"
    with sock, sock.makefile("rb") as replies:
        for request, expected in [(b"HELLO\n", b"WELCOME\n"), (ping, b"PONG\n")]:
            sock.sendall(request)
            response = replies.readline()
            if response != expected:
                print(f"client {client}: sent {request!r}, got {response!r}")
                return
        sock.sendall(b"BYE\n")
        print(f"client {client}: done")


parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--port", type=int, default=6020)
parser.add_argument("-n", "--clients", type=int, default=3)
parser.add_argument("--wrong", type=int, metavar="N", help="client number (1-based) that sends a wrong PING")
args = parser.parse_args()

# Connect one by one so client N is connection N in the report.
sockets = [socket.create_connection(("127.0.0.1", args.port)) for _ in range(args.clients)]
threads = [
    threading.Thread(target=session, args=(number, sock, number == args.wrong))
    for number, sock in enumerate(sockets, start=1)
]
for thread in threads:
    thread.start()
for thread in threads:
    thread.join()
