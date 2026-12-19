"""The pytest plugin of sparring: the `sparring_run` fixture.

    def test_an_order_is_acknowledged(sparring_run):
        run = sparring_run("scenarios/orders.yaml", timeout="10s")
        with Gateway(*run.address("orders")) as gateway:
            assert gateway.place_order() == "0"

After the test body, the plugin waits for each run to end. The test fails with
the report when a run did not pass. pytest loads this module from its entry
point; `import sparring` does not import it.
"""

from __future__ import annotations

import contextlib
import os
from collections.abc import Generator, Iterator
from datetime import timedelta
from pathlib import Path
from typing import TypedDict

import pytest

from sparring._core import Scenario
from sparring._run import Run

# The hook below needs `wrapper=True`, which only pytest 8.0 and newer guarantee.
_PYTEST_IS_SUPPORTED = tuple(int(part) for part in pytest.__version__.split(".")[:2]) >= (8, 0)

_STARTER = pytest.StashKey["RunStarter"]()


class _RunOptions(TypedDict, total=False):
    host: str
    timeout: str | timedelta


class RunStarter:
    """What the `sparring_run` fixture gives to a test: call it to start a run."""

    def __init__(self, folder: Path) -> None:
        self._folder = folder
        self._runs: list[Run] = []

    def __call__(
        self,
        *sources: str | os.PathLike[str] | Scenario | Run,
        host: str | None = None,
        timeout: str | timedelta | None = None,
    ) -> Run:
        """Starts a run and returns it; its ports are open.

        A source is a scenario file, a `Scenario`, or one `Run` that is not
        started (use it for a fixed port). A relative path given here starts at
        the folder of the test file; a prepared `Run` loaded its files already. `host` and `timeout` are those of `sparring.Run`.
        """
        run = self._prepare(sources, host, timeout)
        run.__enter__()
        self._runs.append(run)
        return run

    def _prepare(
        self,
        sources: tuple[str | os.PathLike[str] | Scenario | Run, ...],
        host: str | None,
        timeout: str | timedelta | None,
    ) -> Run:
        if not sources:
            raise TypeError("sparring_run needs a scenario or a Run")
        alone = "a Run must be the only argument: add scenarios and options to the Run itself"
        first = sources[0]
        if isinstance(first, Run):
            if len(sources) > 1 or host is not None or timeout is not None:
                raise TypeError(alone)
            return first

        options: _RunOptions = {}
        if host is not None:
            options["host"] = host
        if timeout is not None:
            options["timeout"] = timeout
        run = Run(**options)
        for source in sources:
            if isinstance(source, Run):
                raise TypeError(alone)
            run.scenario(source if isinstance(source, Scenario) else self._folder / source)
        return run

    def _end(self, *, stop: bool) -> None:
        """Waits for each run that is still going, in start order, or stops it first."""
        for run in self._runs:
            if run._report is None:
                if stop:
                    run.stop()
                run.__exit__(None, None, None)

    def _summaries(self) -> list[str]:
        """The summary of each ended run that did not pass."""
        several = len(self._runs) > 1
        summaries = []
        for number, run in enumerate(self._runs, start=1):
            report = run._report
            if report is None or report.passed:
                continue
            names = ", ".join(scenario.name for scenario in report.scenarios)
            summaries.append(f"sparring run {number} ({names}):\n{report}" if several else str(report))
        return summaries


@pytest.fixture
def sparring_run(request: pytest.FixtureRequest) -> Iterator[RunStarter]:
    """Starts sparring runs for one test and checks them after the test body.

    The client must be done when the test body returns: the wait for the runs
    comes before the teardown of other fixtures.
    """
    if not _PYTEST_IS_SUPPORTED:
        raise pytest.UsageError(f"the sparring_run fixture needs pytest 8.0 or newer, not {pytest.__version__}")
    starter = RunStarter(request.path.parent)
    request.node.stash[_STARTER] = starter
    yield starter
    # Runs are still going only when the call phase did not get to its end.
    starter._end(stop=True)


if _PYTEST_IS_SUPPORTED:

    @pytest.hookimpl(wrapper=True)
    def pytest_runtest_call(item: pytest.Item) -> Generator[None, object, object]:
        """Ends the runs of the test inside the call phase.

        A failure raised here makes the test `FAILED`. The same failure in the
        fixture teardown would be an `ERROR`.
        """
        starter = item.stash.get(_STARTER, None)  # set in the setup phase, when the test uses the fixture
        try:
            result = yield
            if starter is not None:
                starter._end(stop=False)
        except BaseException:
            if starter is not None:
                # The exception of the test is the result. A problem in this cleanup must not replace it.
                with contextlib.suppress(Exception):
                    starter._end(stop=True)
                for summary in starter._summaries():
                    item.add_report_section("call", "sparring", summary)
            raise

        if starter is not None and (summaries := starter._summaries()):
            pytest.fail("\n\n".join(summaries), pytrace=False)
        return result
