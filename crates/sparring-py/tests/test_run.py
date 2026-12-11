import _thread
import asyncio
import socket
import threading
from datetime import timedelta
from pathlib import Path

import pytest

import sparring

PING = """
name: ping
protocol: raw
messages:
  ping: "PING\\n"
  pong: "PONG\\n"
actions:
  - recv: ping
  - send: pong
"""


def scenario(text: str = PING, name: str | None = None) -> sparring.Scenario:
    return sparring.Scenario.from_yaml(text, name=name)


def exchange(address: tuple[str, int], request: bytes, reply_len: int = 0) -> bytes:
    with socket.create_connection(address) as client:
        client.sendall(request)
        data = b""
        while len(data) < reply_len:
            chunk = client.recv(reply_len - len(data))
            if not chunk:
                break
            data += chunk
        return data


def test_sync_run_passes() -> None:
    run = sparring.Run(timeout="10s")
    run.scenario(scenario())

    with run:
        assert exchange(run.address("ping"), b"PING\n", 5) == b"PONG\n"

    report = run.report
    report.assert_passed()
    assert report.passed
    assert report.outcome == "finished"
    actions = report.scenarios[0].connections[0].actions
    assert [(a.label, a.status) for a in actions] == [
        ("#1 recv 'ping'", "passed"),
        ("#2 send 'pong'", "passed"),
    ]
    assert "<testcase classname=\"ping\" name=\"#1 recv 'ping'\"" in report.junit()


def test_async_run_passes() -> None:
    async def main() -> sparring.Report:
        run = sparring.Run(timeout=timedelta(seconds=10))
        run.scenario(scenario())
        async with run:
            reader, writer = await asyncio.open_connection(*run.address("ping"))
            writer.write(b"PING\n")
            assert await reader.readexactly(5) == b"PONG\n"
            writer.close()
            await writer.wait_closed()
        return run.report

    report = asyncio.run(main())
    report.assert_passed()


def test_failure_explains_itself(tmp_path: Path) -> None:
    run = sparring.Run(timeout="10s")
    run.scenario(scenario())
    with run:
        exchange(run.address("ping"), b"PIGN\n")

    report = run.report
    assert not report.passed
    with pytest.raises(AssertionError, match=r"mismatch at byte 2 of 5"):
        report.assert_passed()
    first = report.scenarios[0].connections[0].actions[0]
    assert (first.status, first.detail_kind) == ("failed", "mismatch")
    assert "expected: 50 49 [4e] 47 0a" in str(report)

    junit = tmp_path / "junit.xml"
    report.write_junit(junit)
    assert 'failures="1"' in junit.read_text()


def test_scenario_errors_carry_positions() -> None:
    with pytest.raises(sparring.ScenarioError) as caught:
        sparring.Scenario.from_yaml("protocol: raw\nactions:\n  - recieve: x\n  - pause: 2\n")
    error = caught.value
    assert isinstance(error, sparring.SparringError)
    assert (error.file, error.line, error.column) == ("<inline>", 3, 5)
    assert [message for _, _, message in error.errors] == [
        "unknown action 'recieve', did you mean 'recv'?",
        "duration '2' needs a unit, e.g. '2s' or '2000ms'",
    ]


def test_files_and_names(tmp_path: Path) -> None:
    path = tmp_path / "orders.yaml"
    path.write_text("protocol: raw\nmessages: {a: x}\nactions: [close]\n")

    loaded = sparring.Scenario.from_file(path)
    assert loaded.name == "orders"
    assert loaded.warnings == [f"{path}:2:12: message 'a' is never used"]
    assert sparring.Scenario.from_file(path, name="renamed").name == "renamed"

    run = sparring.Run()
    run.scenario(path)
    run.scenario(path, port=None)
    with pytest.raises(sparring.StartError, match="two scenarios are named 'orders'"):
        run.__enter__()


def test_inline_scenarios_need_a_name() -> None:
    run = sparring.Run()
    run.scenario(sparring.Scenario.from_yaml("protocol: raw\nactions: [close]"))
    with pytest.raises(sparring.StartError, match="no name"):
        with run:
            pass


def test_exception_in_block_stops_the_run() -> None:
    run = sparring.Run(timeout="10s")
    run.scenario(scenario())
    with pytest.raises(RuntimeError, match="client blew up"):
        with run:
            raise RuntimeError("client blew up")
    assert run.report.outcome == "stopped"
    assert run.report.scenarios[0].failures == ["client never connected (connection 1 of 1)"]


def test_stop_from_another_thread() -> None:
    run = sparring.Run(timeout="10s")
    run.scenario(scenario())
    with run:
        threading.Timer(0.1, run.stop).start()
    assert run.report.outcome == "stopped"


def test_ctrl_c_while_waiting_keeps_the_report() -> None:
    run = sparring.Run(timeout="10s")
    run.scenario(scenario())
    with pytest.raises(KeyboardInterrupt):
        with run:
            threading.Timer(0.2, _thread.interrupt_main).start()
    assert run.report.outcome == "stopped"


def test_cancelling_async_run_keeps_the_report() -> None:
    async def main() -> sparring.Run:
        run = sparring.Run(timeout="10s")
        run.scenario(scenario())

        async def play() -> None:
            async with run:
                pass

        task = asyncio.create_task(play())
        await asyncio.sleep(0.2)
        task.cancel()
        with pytest.raises(asyncio.CancelledError):
            await task
        return run

    assert asyncio.run(main()).report.outcome == "stopped"


def test_timeout_ends_the_run() -> None:
    run = sparring.Run(timeout="200ms")
    run.scenario(scenario())
    with run:
        pass
    assert run.report.outcome == "timed_out"
    assert not run.report.passed


def test_fixed_port() -> None:
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        port = probe.getsockname()[1]
    run = sparring.Run(timeout="200ms")
    run.scenario(scenario(), port=port)
    with run:
        assert run.address("ping") == ("127.0.0.1", port)


def test_lifecycle_rules() -> None:
    run = sparring.Run(timeout="200ms")
    run.scenario(scenario())
    with pytest.raises(RuntimeError, match="not running"):
        run.address("ping")
    with pytest.raises(RuntimeError, match="once the run has ended"):
        run.report
    with run:
        with pytest.raises(KeyError):
            run.address("nope")
        with pytest.raises(RuntimeError, match="before the run starts"):
            run.scenario(scenario(name="late"))
    with pytest.raises(RuntimeError, match="only be used once"):
        with run:
            pass


@pytest.mark.parametrize(
    ("kwargs", "error", "match"),
    [
        ({"host": "localhost"}, ValueError, "must be an IP address"),
        ({"timeout": "5"}, ValueError, "needs a unit"),
        ({"timeout": "0s"}, ValueError, "greater than zero"),
        ({"timeout": timedelta(0)}, ValueError, "greater than zero"),
        ({"timeout": 5}, TypeError, "timeout must be"),
    ],
)
def test_bad_arguments(kwargs: dict, error: type[Exception], match: str) -> None:
    with pytest.raises(error, match=match):
        sparring.Run(**kwargs)


def test_sub_millisecond_timeouts_round_up_and_ports_are_checked() -> None:
    sparring.Run(timeout=timedelta(microseconds=400))
    with pytest.raises(ValueError, match="between 0 and 65535"):
        sparring.Run().scenario(scenario(), port=70000)
