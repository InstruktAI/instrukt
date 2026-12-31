"""Process-line systemd user manager fixture: `systemctl --user` and
`loginctl` at the process boundary. Unit files are read from the user unit
folder on `daemon-reload`; enabled, loaded and active are kept apart; a
service's ExecStart runs with its Environment lines; `Restart=` and
`RestartSec=` decide whether and when an exited process starts again. After a
test kills a process, the test and not the time brings that restart due.
Enabling a unit wants it from the targets its [Install] section names, and
nothing else: a service without `WantedBy=default.target` is not enabled,
and a timer is enabled when `timers.target` wants it. A started timer is
active without running a process; this fixture does not fire it. A
simulated restart of the computer ends every process and starts the units
the user manager's default target wants."""
import json
import os
import shlex
import signal
import socket
import sys
import time
from dataclasses import dataclass, field
from typing import cast

from home_versions import HomeVersions, home_versions


@dataclass
class Unit:
    argv: list[str] = field(default_factory=list)
    environment: dict[str, str] = field(default_factory=dict)
    restart: str = "no"
    restart_sec: float = 0.1
    pid: int | None = None
    enabled: bool = False
    due: float | None = None
    # Between a test kill and the final step, only the test advances `due`.
    controlled_restart: bool = False
    starts: int = 0
    wanted_by: list[str] = field(default_factory=list)
    timer: bool = False
    armed: bool = False


def unquote(value: str) -> list[str]:
    return [word.replace("%%", "%") for word in shlex.split(value)]


def parse(path: str) -> Unit:
    unit = Unit()
    with open(path) as source:
        for line in source:
            key, _, value = line.strip().partition("=")
            if key == "ExecStart":
                unit.argv = unquote(value)
            elif key == "Environment":
                name, _, setting = unquote(value)[0].partition("=")
                unit.environment[name] = setting
            elif key == "Restart":
                unit.restart = value
            elif key == "RestartSec":
                unit.restart_sec = float(value)
            elif key == "WantedBy":
                unit.wanted_by.extend(value.split())
    return unit


def stop(unit: Unit) -> None:
    unit.due = None
    unit.controlled_restart = False
    unit.armed = False
    if unit.pid is not None:
        try:
            os.kill(unit.pid, signal.SIGKILL)
            os.waitpid(unit.pid, 0)
        except (ProcessLookupError, ChildProcessError):
            pass
        unit.pid = None


# What the home held at each start of each unit, kept across reloads that
# drop and recreate the unit.
LAUNCHES: dict[str, list[HomeVersions]] = {}


def start(unit: Unit) -> None:
    stop(unit)
    if unit.timer:
        unit.armed = True
        return
    if not unit.argv:
        return
    unit.starts += 1
    LAUNCHES.setdefault(" ".join(unit.argv), []).append(home_versions(unit.environment))
    pid = os.fork()
    if pid == 0:
        os.execve(unit.argv[0], unit.argv, dict(os.environ, **unit.environment))
    unit.pid = pid


def supervise(units: dict[str, Unit]) -> None:
    now = time.monotonic()
    for unit in units.values():
        if unit.pid is not None:
            try:
                finished, _ = os.waitpid(unit.pid, os.WNOHANG)
            except ChildProcessError:
                finished = unit.pid
            if finished:
                unit.pid = None
                if unit.restart == "always":
                    unit.due = now + unit.restart_sec
        elif not unit.controlled_restart:
            restart_if_due(unit, now)


def restart_if_due(unit: Unit, now: float) -> bool:
    if unit.due is None or now < unit.due:
        return False
    start(unit)
    return True


def reload(folder: str, units: dict[str, Unit]) -> None:
    present = set()
    for name in sorted(os.listdir(folder)) if os.path.isdir(folder) else []:
        if not name.endswith((".service", ".timer")):
            continue
        present.add(name)
        fresh = parse(os.path.join(folder, name))
        fresh.timer = name.endswith(".timer")
        if name in units:
            # A running process keeps the command it was started with.
            old = units[name]
            old.argv, old.environment = fresh.argv, fresh.environment
            old.restart, old.restart_sec = fresh.restart, fresh.restart_sec
            old.wanted_by = fresh.wanted_by
        else:
            units[name] = fresh
    for name in list(units):
        if (
            name not in present
            and units[name].pid is None
            and not units[name].armed
            and not units[name].enabled
        ):
            del units[name]


def shell_maybe_quote(text: str) -> str:
    """As systemctl show prints an assignment (systemd's shell_maybe_quote):
    in double quotes when it holds whitespace or a shell-special character,
    with " \\ ` $ backslash-escaped and control characters C-escaped."""
    special = " \t\n\r\"\\`$*?['()<>|&;!"
    if not any(c in special or ord(c) < 32 or ord(c) == 127 for c in text):
        return text
    names = {"\a": "a", "\b": "b", "\f": "f", "\n": "n", "\r": "r", "\t": "t", "\v": "v"}
    out = []
    for c in text:
        if c in names:
            out.append("\\" + names[c])
        elif ord(c) < 32 or ord(c) == 127:
            out.append("\\%03o" % ord(c))
        elif c in "\"\\`$":
            out.append("\\" + c)
        else:
            out.append(c)
    return '"' + "".join(out) + '"'


def handle(args: list[str], folder: str, units: dict[str, Unit], state: dict[str, str]) -> dict:
    if args and args[0] == "--user":
        args = args[1:]
    quiet = "--quiet" in args
    now = "--now" in args
    args = [a for a in args if a not in ("--quiet", "--now")]
    operation, rest = args[0], args[1:]
    result: dict = {"ok": True, "stdout": ""}
    unit = units.get(rest[0]) if rest else None
    if operation == "daemon-reload":
        reload(folder, units)
    elif operation == "enable":
        reload(folder, units)
        target = units[rest[0]]
        # Enabling links the unit into the targets that want it; a unit
        # without an installation target stays not enabled.
        wanting = "timers.target" if target.timer else "default.target"
        target.enabled = wanting in target.wanted_by
        if now and target.pid is None and not target.armed:
            start(target)
    elif operation == "disable":
        if unit is not None:
            unit.enabled = False
            if now:
                stop(unit)
    elif operation in ("start", "restart"):
        start(units[rest[0]])
    elif operation == "stop":
        if unit is not None:
            stop(unit)
    elif operation == "is-active":
        result["ok"] = unit is not None and (unit.pid is not None or unit.armed)
        result["stdout"] = "" if quiet else ("active" if result["ok"] else "inactive")
    elif operation == "is-enabled":
        result["ok"] = unit is not None and unit.enabled
        result["stdout"] = "" if quiet else ("enabled" if result["ok"] else "disabled")
    elif operation == "show":
        prop = next(a for a in rest if a.startswith("--property=")).split("=", 1)[1]
        if prop == "UnitPath":
            result["stdout"] = shell_maybe_quote(folder)
        elif prop == "LoadState":
            result["stdout"] = "loaded" if unit is not None else "not-found"
        elif prop == "Environment":
            result["stdout"] = " ".join(
                shell_maybe_quote(f"{key}={value}")
                for key, value in (unit.environment if unit is not None else {}).items()
            )
        elif prop == "MainPID":
            result["stdout"] = str(unit.pid if unit is not None and unit.pid else 0)
        elif prop == "Linger":
            result["stdout"] = state["linger"]
    elif operation == "show-user":
        result["stdout"] = state["linger"]
    elif operation == "linger":
        state["linger"] = rest[0]
    elif operation == "reboot":
        for each in units.values():
            stop(each)
        reload(folder, units)
        for each in units.values():
            if each.enabled and ("timers.target" if each.timer else "default.target") in each.wanted_by:
                start(each)
    elif operation == "kill-process":
        result["ok"] = unit is not None and unit.pid is not None
        if unit is not None and unit.pid is not None:
            unit.controlled_restart = True
            os.kill(unit.pid, signal.SIGKILL)
    elif operation in ("step-restart", "step-and-resume"):
        # Only supervise schedules a restart, after reaping the process.
        result["ok"] = (
            unit is not None
            and unit.controlled_restart
            and unit.due is not None
            and restart_if_due(unit, unit.due)
        )
        if unit is not None and result["ok"]:
            unit.controlled_restart = operation == "step-restart"
    elif operation == "inspect":
        result["pid"] = unit.pid if unit is not None else None
        result["enabled"] = unit is not None and unit.enabled
        result["starts"] = unit.starts if unit is not None else 0
        result["launches"] = LAUNCHES.get(" ".join(unit.argv), []) if unit is not None else []
        result["environment"] = unit.environment if unit is not None else {}
    elif operation == "list-units":
        result["stdout"] = "".join(
            f"{name} loaded {'active' if each.pid or each.armed else 'inactive'} running\n"
            for name, each in units.items()
            if each.pid is not None or each.armed or each.enabled
        )
    else:
        result["ok"] = False
        result["stdout"] = f"unsupported: {operation}"
    return result


def serve(address: str, folder: str) -> None:
    units: dict[str, Unit] = {}
    state = {"linger": "no"}
    with socket.socket(socket.AF_UNIX) as control:
        control.bind(address)
        control.listen()
        control.settimeout(0.1)
        try:
            while True:
                supervise(units)
                try:
                    connection, _ = control.accept()
                except TimeoutError:
                    continue
                connection.settimeout(None)
                with connection:
                    args = cast(list[str], json.loads(connection.makefile().readline()))
                    if args == ["shutdown"]:
                        try:
                            connection.sendall(b'{"ok": true}\n')
                        except BrokenPipeError:
                            pass
                        return
                    reply = handle(args, folder, units, state)
                    connection.sendall(json.dumps(reply).encode() + b"\n")
        finally:
            for unit in units.values():
                stop(unit)


def rpc(address: str, args: list[str]) -> dict:
    with socket.socket(socket.AF_UNIX) as connection:
        connection.connect(address)
        connection.sendall(json.dumps(args).encode() + b"\n")
        return cast(dict, json.loads(connection.makefile().readline()))


if sys.argv[1] == "serve":
    serve(sys.argv[2], sys.argv[3])
else:
    reply = rpc(sys.argv[2], sys.argv[3:])
    if reply.get("stdout"):
        print(reply["stdout"])
    sys.exit(0 if reply["ok"] else 1)
