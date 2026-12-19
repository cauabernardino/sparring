"""sparring inside pytest: each test plays a FIX venue for a client.

The `sparring_run` fixture comes from the pytest plugin of sparring. It starts
a run, and the test fails with the report if the run does not pass.

    pip install sparring pytest
    pytest examples/pytest

`place_order` stands in for the client under test; in a real suite it is your
order gateway, connecting to `run.address(...)`.
"""

import asyncio
import sys
from pathlib import Path

import sparring
from sparring.pytest_plugin import RunStarter

EXAMPLES = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(EXAMPLES))
from fix_client import FixClient, sending_time  # noqa: E402

VENUE = EXAMPLES / "fix44_new_order" / "scenario.yaml"


def place_order(address: tuple[str, int], quantity: str = "100") -> str:
    """Logs on, sends one order and returns its OrdStatus."""
    client = FixClient(address[1], host=address[0])
    client.send("A", (98, "0"), (108, "30"))
    client.recv()
    order = [(11, "ORD-1"), (1, "ACC-1"), (55, "BTC-USD"), (54, "1"), (38, quantity), (40, "1")]
    client.send("D", *order, (60, sending_time()))
    status = client.recv()[39]
    client.send("5")
    client.recv()
    client.close()
    return status


def test_an_order_is_acknowledged(sparring_run: RunStarter) -> None:
    run = sparring_run(VENUE, timeout="10s")  # binds the port
    assert place_order(run.address("fix44_new_order")) == "0"
    # After the test body, the plugin waits for the run and fails the test if it did not pass.


def test_the_report_says_what_was_wrong() -> None:
    # A test that expects a failure uses `sparring.Run` directly and reads the report.
    run = sparring.Run(timeout="10s")
    run.scenario(VENUE)
    with run:
        try:
            place_order(run.address("fix44_new_order"), quantity="250")
        except ConnectionError:
            pass  # sparring hangs up once a recv fails

    assert not run.report.passed
    failed = next(a for c in run.report.scenarios[0].connections for a in c.actions if a.status == "failed")
    assert failed.label == "#2 recv 'NewOrderSingle'"
    assert failed.detail_kind == "mismatch"
    assert failed.detail is not None and "OrderQty (38): expected 100; got 250" in failed.detail


def test_async_clients_work_too() -> None:
    # Without the fixture: `async with` waits for the run and does not block the event loop.
    async def main() -> sparring.Report:
        run = sparring.Run(timeout="10s")
        run.scenario(VENUE)
        async with run:
            await asyncio.to_thread(place_order, run.address("fix44_new_order"))
        return run.report

    asyncio.run(main()).assert_passed()
