"""sparring: a sparring partner for network clients.

Describe a protocol session in YAML, let sparring play the server, and check
how your client behaves.
"""

from importlib.metadata import version

from sparring._core import ScenarioError, Scenario, SparringError, StartError
from sparring._core import __version__ as core_version
from sparring._report import (
    ActionResult,
    ConnectionResult,
    Report,
    ScenarioResult,
    SessionMessage,
)
from sparring._run import Run

__version__ = version("sparring")

__all__ = [
    "ActionResult",
    "ConnectionResult",
    "Report",
    "Run",
    "Scenario",
    "ScenarioError",
    "ScenarioResult",
    "SessionMessage",
    "SparringError",
    "StartError",
    "__version__",
    "core_version",
]
