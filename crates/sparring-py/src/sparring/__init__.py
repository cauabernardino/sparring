from importlib.metadata import version

from sparring._core import __version__ as core_version

__version__ = version("sparring")
__all__ = ["__version__", "core_version"]
