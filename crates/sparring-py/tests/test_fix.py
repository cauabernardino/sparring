"""FIX scenarios played against a simplefix client, inside pytest."""

import asyncio
import socket

import simplefix

import sparring

NEW_ORDER = r"""
name: new_order_ack
protocol: fix44
messages:
  ack:
    ExecutionReport:
      OrderID: "EX-1"
      ExecID: "EX-1-1"
      ExecType: New
      OrdStatus: New
      ClOrdID: "{{order.ClOrdID}}"
      Side: "{{order.Side}}"
      LeavesQty: "{{order.OrderQty}}"
      CumQty: 0
      AvgPx: 0
actions:
  - recv: { Logon: { HeartBtInt: 30 } }
  - recv:
      NewOrderSingle:
        ClOrdID: { regex: "^ORD-\\d+$" }
        Side: { one_of: [Buy, Sell] }
        OrderQty: 100
    as: order
  - send: ack
  - recv: Logout
  - expect_close
"""


class FixClient:
    def __init__(self, address: tuple[str, int]) -> None:
        self.sock = socket.create_connection(address, timeout=5)
        self.parser = simplefix.FixParser()
        self.seq = 1

    def send(self, msg_type: str, *fields: tuple[int, str]) -> None:
        message = simplefix.FixMessage()
        message.append_pair(8, "FIX.4.4")
        message.append_pair(35, msg_type)
        message.append_pair(49, "CLIENT")
        message.append_pair(56, "EXCH")
        message.append_pair(34, self.seq)
        message.append_pair(52, "20261212-10:00:00.000")
        for tag, value in fields:
            message.append_pair(tag, value)
        self.sock.sendall(message.encode())
        self.seq += 1

    def recv(self) -> simplefix.FixMessage:
        while (message := self.parser.get_message()) is None:
            data = self.sock.recv(4096)
            assert data, "sparring closed the connection"
            self.parser.append_buffer(data)
        return message

    def close(self) -> None:
        self.sock.shutdown(socket.SHUT_WR)
        while self.sock.recv(4096):
            pass
        self.sock.close()


def trade(address: tuple[str, int]) -> None:
    client = FixClient(address)
    client.send("A", (98, "0"), (108, "30"))
    logon = client.recv()
    assert logon.get(35) == b"A"
    assert logon.get(49) == b"EXCH"

    client.send("D", (11, "ORD-7"), (54, "2"), (38, "100"), (55, "BTC-USD"), (40, "1"))
    report = client.recv()
    assert report.get(35) == b"8"
    assert report.get(11) == b"ORD-7"
    assert report.get(54) == b"2"
    assert report.get(151) == b"100"

    client.send("5")
    assert client.recv().get(35) == b"5"
    client.close()


def check(report: sparring.Report) -> None:
    report.assert_passed()
    connection = report.scenarios[0].connections[0]
    assert [(m.direction, m.message) for m in connection.session] == [
        ("out", "Logon"),
        ("out", "Logout"),
    ]
    assert connection.session[0].text.startswith("8=FIX.4.4|")


def test_fix_conversation_sync() -> None:
    run = sparring.Run(timeout="10s")
    run.scenario(sparring.Scenario.from_yaml(NEW_ORDER))
    with run:
        trade(run.address("new_order_ack"))
    check(run.report)


def test_fix_conversation_async() -> None:
    async def main() -> sparring.Report:
        run = sparring.Run(timeout="10s")
        run.scenario(sparring.Scenario.from_yaml(NEW_ORDER))
        async with run:
            await asyncio.to_thread(trade, run.address("new_order_ack"))
        return run.report

    check(asyncio.run(main()))


def test_fix_mismatch_is_reported() -> None:
    run = sparring.Run(timeout="10s")
    run.scenario(sparring.Scenario.from_yaml(NEW_ORDER))
    with run:
        client = FixClient(run.address("new_order_ack"))
        client.send("A", (108, "30"))
        client.recv()
        client.send("D", (11, "nope"), (54, "1"), (38, "100"))
        client.sock.close()

    report = run.report
    assert not report.passed
    failed = report.scenarios[0].connections[0].actions[1]
    assert failed.detail_kind == "mismatch"
    assert failed.detail is not None
    assert failed.detail.startswith(
        "NewOrderSingle (D) did not match:\n  ClOrdID (11): expected to match /^ORD-\\d+$/; got nope"
    )
