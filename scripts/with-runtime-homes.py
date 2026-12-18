#!/usr/bin/env python3
"""Run a check with native application roots and a closed scheduler boundary."""
from __future__ import annotations

import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile

ROOTS: dict[str, str] = {
    "INSTRUKT_HOME": "instrukt",
    "INSTRUKT_LOG_DIR": "logs",
    "T3CODE_HOME": "t3",
    "CODEX_HOME": "codex",
    "CLAUDE_CONFIG_DIR": "claude",
    "OPENCODE_CONFIG_DIR": "opencode",
    "FX_HOME": "fx",
    "KIRO_HOME": "kiro",
    "PI_CODING_AGENT_DIR": "pi",
    "SYSTEMD_UNIT_PATH": "systemd-user-units",
    "INSTRUKT_LAUNCH_AGENTS_DIR": "launch-agents",
    "INSTRUKT_CRONTAB_FILE": "crontab",
}


def git_local_env_vars() -> list[str]:
    """Query the installed Git for repository-locating variables hooks export."""
    # Git itself owns this set; hardcoding names would drift from installed Git.
    try:
        result = subprocess.run(
            ["git", "rev-parse", "--local-env-vars"],
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=10.0, check=False,
        )
    except (OSError, subprocess.TimeoutExpired) as error:
        raise RuntimeError(f"failed to run `git rev-parse --local-env-vars`: {error}") from error
    if result.returncode != 0:
        raise RuntimeError(f"`git rev-parse --local-env-vars` exited with {result.returncode}")
    try:
        names = [line.strip() for line in result.stdout.decode("utf-8").splitlines() if line.strip()]
    except UnicodeDecodeError as error:
        raise RuntimeError("`git rev-parse --local-env-vars` returned non-UTF-8 output") from error
    if not names or not all(name.isascii() and name.isidentifier() for name in names):
        raise RuntimeError("`git rev-parse --local-env-vars` returned an unusable variable list")
    return names


def isolated_environment(root: Path) -> dict[str, str]:
    """Preserve authentication/cache context while selecting exact output locations."""
    environment = os.environ.copy()
    for name in git_local_env_vars():
        environment.pop(name, None)
    environment.update({key: str(root / name) for key, name in ROOTS.items()})
    commands = root / "scheduler-commands"
    commands.mkdir()
    for name in ("launchctl", "systemctl", "systemd-run", "loginctl", "crontab"):
        command = commands / name
        command.write_text(f"#!/bin/sh\necho 'check attempted scheduler command: {name}' >&2\nexit 1\n")
        command.chmod(0o755)
    environment["PATH"] = str(commands) + os.pathsep + environment.get("PATH", "")
    return environment


def interrupted(signum: int, _frame: object) -> None:
    raise SystemExit(128 + signum)


def main() -> int:
    if len(sys.argv) < 2:
        print("usage: with-runtime-homes.py COMMAND [ARGUMENT ...]", file=sys.stderr)
        return 2
    signal.signal(signal.SIGTERM, interrupted)
    with tempfile.TemporaryDirectory(prefix="instrukt-check-") as directory:
        try:
            environment = isolated_environment(Path(directory))
        except RuntimeError as error:
            print(f"with-runtime-homes.py: {error}", file=sys.stderr)
            return 1
        # The requested external command is the check boundary; it has no in-process API.
        result = subprocess.run(sys.argv[1:], env=environment, check=False)
        return result.returncode if result.returncode >= 0 else 128 - result.returncode


if __name__ == "__main__":
    raise SystemExit(main())
