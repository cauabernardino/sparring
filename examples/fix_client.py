"""A small FIX tag=value client for the examples, standard library only.

It frames, checks and numbers messages like a FIX engine would, which is
what the FIX examples test sparring against. It is not an engine: there is no
persistence, no resend handling and no message validation beyond the header.
"""

from __future__ import annotations

import socket
import time
from datetime import datetime, timezone

SOH = b"\x01"


class Garbled(Exception):
    """A frame with a bad BodyLength or CheckSum. It has been consumed."""


class SeqTooLow(Exception):
    """A message whose MsgSeqNum is below the next expected one."""

    def __init__(self, received: int, expected: int) -> None:
        super().__init__(f"MsgSeqNum too low, expecting {expected} but received {received}")


class Message:
    def __init__(self, fields: list[tuple[int, str]]) -> None:
        self.fields = fields

    @property
    def type(self) -> str:
        return self[35]

    def get(self, tag: int) -> str | None:
        return next((value for t, value in self.fields if t == tag), None)

    def __getitem__(self, tag: int) -> str:
        value = self.get(tag)
        if value is None:
            raise KeyError(f"tag {tag} missing from {self}")
        return value

    def __str__(self) -> str:
        return "".join(f"{tag}={value}|" for tag, value in self.fields)


def frame(begin_string: str, fields: list[tuple[int, str]]) -> bytes:
    """`8=…|9=…|<fields>|10=…|` with BodyLength and CheckSum computed."""
    body = b"".join(f"{tag}={value}".encode() + SOH for tag, value in fields)
    head = f"8={begin_string}".encode() + SOH + f"9={len(body)}".encode() + SOH
    checksum = sum(head + body) % 256
    return head + body + f"10={checksum:03}".encode() + SOH


def sending_time() -> str:
    return datetime.now(timezone.utc).strftime("%Y%m%d-%H:%M:%S.%f")[:-3]


class FixClient:
    def __init__(
        self,
        port: int,
        begin_string: str = "FIX.4.4",
        sender: str = "CLIENT",
        target: str = "EXCH",
        host: str = "127.0.0.1",
    ) -> None:
        self.sock = socket.create_connection((host, port), timeout=5)
        self.begin_string = begin_string
        self.sender = sender
        self.target = target
        self.next_out = 1
        self.next_in = 1
        self.buffer = b""
        self.last_sent = time.monotonic()

    def send(self, msg_type: str, *fields: tuple[int, str]) -> str:
        """Sends a message with the next MsgSeqNum. Returns its SendingTime."""
        now = sending_time()
        header = [
            (35, msg_type),
            (49, self.sender),
            (56, self.target),
            (34, str(self.next_out)),
            (52, now),
        ]
        self.sock.sendall(frame(self.begin_string, header + list(fields)))
        self.next_out += 1
        self.last_sent = time.monotonic()
        return now

    def recv(self, timeout: float = 5.0) -> Message:
        """The next message. Raises `Garbled` for a broken frame, `SeqTooLow`
        for a sequence number already seen, `TimeoutError` when nothing comes."""
        self.sock.settimeout(timeout)
        while (raw := self._take_frame()) is None:
            data = self.sock.recv(4096)
            if not data:
                raise ConnectionError("sparring closed the connection")
            self.buffer += data
        message = self._parse(raw)
        seq = int(message[34])
        if seq < self.next_in:
            raise SeqTooLow(seq, self.next_in)
        self.next_in = seq + 1
        return message

    def close(self) -> None:
        """Closes our side and waits for sparring to close its side."""
        self.sock.shutdown(socket.SHUT_WR)
        self.sock.settimeout(5)
        while self.sock.recv(4096):
            pass
        self.sock.close()

    def _take_frame(self) -> bytes | None:
        start = self.buffer.find(b"8=")
        if start < 0:
            return None
        length_at = self.buffer.find(SOH + b"9=", start)
        length_end = self.buffer.find(SOH, length_at + 1) if length_at >= 0 else -1
        if length_end < 0:
            return None
        body_length = int(self.buffer[length_at + 3 : length_end])
        end = length_end + 1 + body_length + 7  # `10=nnn` and its SOH
        if len(self.buffer) < end:
            return None
        raw, self.buffer = self.buffer[start:end], self.buffer[end:]
        return raw

    def _parse(self, raw: bytes) -> Message:
        trailer = raw[-7:]
        given = trailer[3:6]
        computed = f"{sum(raw[:-7]) % 256:03}".encode()
        if not trailer.startswith(b"10=") or given != computed:
            raise Garbled(f"CheckSum {given.decode(errors='replace')}, computed {computed.decode()}")
        fields = []
        for field in raw.split(SOH)[:-1]:
            tag, _, value = field.partition(b"=")
            fields.append((int(tag), value.decode()))
        return Message(fields)
