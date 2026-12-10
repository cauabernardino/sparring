from __future__ import annotations

import ipaddress
import math
import os
from datetime import timedelta
from types import TracebackType

from sparring import _core
from sparring._core import Scenario
from sparring._report import Report

# How often a blocking wait returns to Python, so Ctrl-C is delivered promptly.
_POLL_SECONDS = 0.1


class Run:
    """Plays scenarios against the clients that connect to them.

    Entering the run (`with` or `async with`) binds every scenario's port and
    starts it; leaving waits for it to end, then `report` holds the result.
    A `Run` is used once.

    Runs share one background tokio runtime per process, created on the first
    run. A process forked after that point can't run sparring in the child.
    """

    def __init__(self, host: str = "127.0.0.1", timeout: str | timedelta = "60s") -> None:
        try:
            self._host = str(ipaddress.ip_address(host))
        except ValueError:
            raise ValueError(f"host must be an IP address such as '127.0.0.1', not {host!r}") from None
        self._timeout_ms = _timeout_ms(timeout)
        self._scenarios: list[tuple[Scenario, int | None]] = []
        self._handle: _core.RunHandle | None = None
        self._report: Report | None = None

    def scenario(self, source: str | os.PathLike[str] | Scenario, port: int | None = None) -> Scenario:
        """Adds a scenario from a file or an already loaded `Scenario`.

        Without `port`, it listens on a free port; read it with `address()`.
        """
        if self._handle is not None:
            raise RuntimeError("scenarios must be added before the run starts")
        if port is not None and not 0 <= port <= 65535:
            raise ValueError(f"port must be between 0 and 65535, not {port}")
        scenario = source if isinstance(source, Scenario) else Scenario.from_file(os.fspath(source))
        self._scenarios.append((scenario, port))
        return scenario

    def address(self, name: str) -> tuple[str, int]:
        """The `(host, port)` a scenario listens on, while the run is going."""
        if self._handle is None or self._report is not None:
            raise RuntimeError("the run is not running")
        return self._handle.address(name)

    def stop(self) -> None:
        """Asks the run to end now. Safe from any thread or coroutine; never blocks."""
        if self._handle is not None:
            self._handle.stop()

    @property
    def report(self) -> Report:
        if self._report is None:
            raise RuntimeError("the report is available once the run has ended")
        return self._report

    def __enter__(self) -> Run:
        self._start()
        return self

    def __exit__(
        self,
        exc_type: type[BaseException] | None,
        exc: BaseException | None,
        traceback: TracebackType | None,
    ) -> None:
        handle = self._running()
        if exc_type is not None:
            handle.stop()
        try:
            while (data := handle.wait(_POLL_SECONDS)) is None:
                pass
        except BaseException:
            # Ctrl-C (or another async exception) while waiting: end the run
            # and keep its report before letting the exception through.
            handle.stop()
            self._report = Report._from_data(handle.wait())
            raise
        self._report = Report._from_data(data)

    async def __aenter__(self) -> Run:
        self._start()
        return self

    async def __aexit__(
        self,
        exc_type: type[BaseException] | None,
        exc: BaseException | None,
        traceback: TracebackType | None,
    ) -> None:
        handle = self._running()
        if exc_type is not None:
            handle.stop()
        try:
            data = await handle.wait_async()
        except BaseException:
            # Cancelled while waiting: end the run and keep its report.
            handle.stop()
            self._report = Report._from_data(handle.wait())
            raise
        self._report = Report._from_data(data)

    def _start(self) -> None:
        if self._handle is not None:
            raise RuntimeError("a Run can only be used once")
        self._handle = _core.start(self._scenarios, self._host, self._timeout_ms)

    def _running(self) -> _core.RunHandle:
        assert self._handle is not None, "entered before exiting"
        return self._handle


def _timeout_ms(timeout: str | timedelta) -> int:
    if isinstance(timeout, timedelta):
        millis = math.ceil(timeout.total_seconds() * 1000)
    elif isinstance(timeout, str):
        millis = _core.parse_duration_ms(timeout)
    else:
        raise TypeError(f"timeout must be a duration like '30s' or a timedelta, not {type(timeout).__name__}")
    if millis <= 0:
        raise ValueError("timeout must be greater than zero")
    return millis
