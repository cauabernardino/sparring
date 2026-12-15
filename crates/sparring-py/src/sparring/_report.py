"""What a run did, as plain Python objects."""

from __future__ import annotations

import os
from dataclasses import dataclass, field
from typing import Any, Literal

Status = Literal["passed", "failed", "error", "skipped"]
Outcome = Literal["finished", "timed_out", "stopped"]
Direction = Literal["in", "out"]


@dataclass(frozen=True)
class ActionResult:
    """One action of a scenario, as played on one connection."""

    index: int
    """1-based position in the scenario."""
    label: str
    """`#3 recv 'ping'`, as in the summary and JUnit."""
    kind: str
    """`send`, `recv`, `pause`, `close`, `expect_close` or `expect_reconnect`."""
    message: str | None
    status: Status
    started: float
    """Seconds from the start of the run."""
    duration: float
    detail_kind: str | None
    """e.g. `mismatch`, `timeout`, `closed`, `unexpected_data`, `garbled`, `session`."""
    detail: str | None
    is_assertion: bool
    """`recv`, `expect_close` and `expect_reconnect` check the client; the rest are steps."""


@dataclass(frozen=True)
class SessionMessage:
    """A message the FIX session received and answered, or sent by itself."""

    started: float
    """Seconds from the start of the run."""
    direction: Direction
    """`in` from the client, `out` from sparring."""
    message: str
    """Message type by dictionary name, e.g. `Heartbeat`."""
    text: str
    """The message as one line, `|` standing for SOH."""


@dataclass(frozen=True)
class ConnectionResult:
    number: int
    """1-based accept order within the scenario."""
    peer: tuple[str, int] | None
    actions: list[ActionResult]
    warnings: list[str]
    session: list[SessionMessage]
    """What the FIX session handled by itself; not assertions."""


@dataclass(frozen=True)
class ScenarioResult:
    name: str
    address: tuple[str, int]
    expected_connections: int
    connections: list[ConnectionResult]
    failures: list[str]
    """Missing or unexpected connections."""
    warnings: list[str]
    """Load-time warnings."""


@dataclass(frozen=True)
class Report:
    """The result of a run. `str(report)` is a readable summary."""

    outcome: Outcome
    duration: float
    passed: bool
    """No scenario failures, no failed or errored action, no skipped assertion."""
    scenarios: list[ScenarioResult]
    warnings: list[str]
    _summary: str = field(repr=False)
    _junit: str = field(repr=False)

    def assert_passed(self) -> None:
        """Raises `AssertionError` with the summary when the run didn't pass."""
        if not self.passed:
            raise AssertionError(self._summary)

    def junit(self) -> str:
        return self._junit

    def write_junit(self, path: str | os.PathLike[str]) -> None:
        with open(path, "w", encoding="utf-8") as file:
            file.write(self._junit)

    def __str__(self) -> str:
        return self._summary

    @classmethod
    def _from_data(cls, data: dict[str, Any]) -> Report:
        return cls(
            outcome=data["outcome"],
            duration=data["duration"],
            passed=data["passed"],
            warnings=data["warnings"],
            scenarios=[
                ScenarioResult(
                    name=scenario["name"],
                    address=tuple(scenario["address"]),
                    expected_connections=scenario["expected_connections"],
                    failures=scenario["failures"],
                    warnings=scenario["warnings"],
                    connections=[
                        ConnectionResult(
                            number=connection["number"],
                            peer=tuple(connection["peer"]) if connection["peer"] else None,
                            warnings=connection["warnings"],
                            actions=[ActionResult(**action) for action in connection["actions"]],
                            session=[SessionMessage(**message) for message in connection["session"]],
                        )
                        for connection in scenario["connections"]
                    ],
                )
                for scenario in data["scenarios"]
            ],
            _summary=data["summary"],
            _junit=data["junit"],
        )
