"""What an instrukt home holds when a service manager stand-in launches a process.

The stand-ins record it at every launch, so a test can tell whether a service
was started onto a home before or after that home was migrated.
"""
import contextlib
import re
import sqlite3
from pathlib import Path
from typing import TypedDict


class HomeVersions(TypedDict):
    state: int | None
    global_layer: int | None


def home_versions(environment: dict[str, str]) -> HomeVersions:
    """The state database's and the global layer's schema versions of the home
    `environment` names in INSTRUKT_HOME; `None` for what is absent."""
    root = environment.get("INSTRUKT_HOME")
    if root is None:
        return {"state": None, "global_layer": None}
    home = Path(root)
    return {
        "state": _state_version(home / "state" / "instrukt.db"),
        "global_layer": _global_version(home / "instrukt.yaml"),
    }


def _state_version(path: Path) -> int | None:
    if not path.exists():
        return None
    with contextlib.closing(sqlite3.connect(f"file:{path}?mode=ro", uri=True)) as connection:
        row = connection.execute("PRAGMA user_version").fetchone()
    return int(row[0])


def _global_version(path: Path) -> int | None:
    if not path.exists():
        return None
    found = re.search(r"^schema_version:\s*(\d+)\s*$", path.read_text(), re.MULTILINE)
    return int(found.group(1)) if found else None
