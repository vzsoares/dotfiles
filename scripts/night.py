#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = [
#     "typer>=0.12",
# ]
# ///
#
# zen-night -- the night shift: agents work the board until the morning.
#
#   zen-night start [--until HH:MM] [--dry-run]
#       check logins, usage, disk, load, cockpit and resume-watch; write the
#       shift; arm one zen-report one-shot to chief per :00 and :30 until the
#       end (default 09:00); hold caffeinate. Chief or the user's shell only
#       (--dry-run: anyone). A running shift is not restarted; its
#       missing rounds and caffeinate are filled in.
#   zen-night round [--json]
#       what to close and start, and the limits; never writes to the board or
#       touches a session. Past the end it only stops the shift.
#   zen-night mark <id> started|done|parked|failed|skipped ["<why>"]
#   zen-night stop                cancel the rounds and caffeinate, then report
#   zen-night status [--json]
#   zen-night report [--json]     count the shift into night_shifts (one row)
#
# State: ~/.cache/zen/night/current.json and <start date>.jsonl (one line per
# round). AWS profiles: night.aws_profiles in ~/.config/zen/config.json.
# ZEN_NIGHT_NOW (ISO local time) pins the clock, tests only.
# Exit: 0 ok, 1 failed (an arm or cancel, no shift), 2 usage or not allowed.
"""The night-shift command."""

from __future__ import annotations

import argparse
import fcntl
import hashlib
import importlib.util
import itertools
import json
import os
import re
import shutil
import signal
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
from collections.abc import Callable, Generator
from contextlib import contextmanager
from dataclasses import dataclass
from datetime import datetime, timedelta
from pathlib import Path
from types import ModuleType
from typing import NotRequired, TypedDict

HERE = Path(__file__).resolve().parent
sys.dont_write_bytecode = True  # `start --dry-run` writes nothing


def _load(name: str, path: Path) -> ModuleType:
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


board = _load("zen_night_board", HERE / "board.py")
sessions_lib = _load("zen_night_sessions", HERE / "lib" / "sessions.py")

TOOL_TIMEOUT = 18.0
DEADLINE = 27.0  # a round's external calls, all of them
ARM_TIMEOUT = 60.0
STALE_DAYS = 14
DEFAULT_END = "09:00"
CLOSING_AT = "05:30"
REPORT_AT = "06:00"
ROUND_HOURS = 0.5
GAP = timedelta(minutes=45)

LOAD_HIGH = 60
LOAD_VERY_HIGH = 150
CAP, CAP_LOADED = 5, 3
CORE_CAP, CORE_CAP_LOADED = 3, 2
APPROVA_SLOTS = 2
# The window is open but no turn runs. Any other status, unknown ones too, works.
# Not "errored": a usage limit leaves it set and zen-resume-watch wakes those.
AT_REST = ("finished", "idle")
CORE_DIR = re.compile(r"/code/personal/core(-worktrees)?(/|$)")
MIN_FREE_BYTES = 10 * 10**9
USAGE_STOP = 85

MARKS = ("started", "done", "parked", "failed", "skipped")
NEEDS_WHY = ("parked", "failed", "skipped")
# The wrapper's markers, inherited from the tmux server: with them zen-report
# skips its lock and prints nothing.
LEAKED_ENV = ("ZEN_REPORT_LOCKED", "ZEN_REPORT_OUT")
USAGE_MAX_AGE = 60 * 60
HOOK = HERE.parent / "git" / "hooks" / "pre-push"
# The hook's own agent_in and agent_reason run here, and only while their text
# hashes to this: after a hook edit, read it and update the pin.
HOOK_SHA256 = "3df27787ca106f70a7f1a01a6344375f5e281a7bce1c69a6c18f1117476d0067"
REASONS = ("no_work", "usage_limit", "disk", "none", "unknown")
ROUTINE = re.compile(r"(report-\d\d|survey|board-sweep|am-prune)-\d{4}")
NUMBER = re.compile(r"(?<!\d)\d{3,5}(?!\d)")
INTERPRETER = re.compile(r"(ba|z|da)?sh|[Pp]ython[\d.]*")

Json = dict[str, object]


class Mark(TypedDict):
    state: str
    why: str
    at: str


class State(TypedDict):
    start: str
    end: str
    open_ids: list[object] | None
    marks: dict[str, Mark]
    jobs: dict[str, str]
    missing: list[str]
    caffeinate_pid: NotRequired[int | None]
    caffeinate_secs: NotRequired[int]
    stopped_at: NotRequired[str]
    closing_since: NotRequired[str]


class Slots(TypedDict):
    cap: int | None
    core_cap: int | None
    live: int | None
    free: int | None
    at_rest: int | None
    core_live: int | None
    approva_live: int | None
    approva_kept: int


class Limits(TypedDict):
    load: float | None
    disk_gb: float | None
    builds: bool
    usage: dict[str, float | None]
    slots: Slots
    stop_new: bool
    stop_reasons: list[str]


class Part(TypedDict):
    """One list of a round: its items, or why they are unknown."""

    items: NotRequired[list[Json]]
    note: NotRequired[str]
    unknown: NotRequired[str]


class Gap(TypedDict):
    # "from" is a keyword.
    start: str
    end: str
    minutes: int


class Shift(TypedDict):
    start: str
    end: str
    rounds: int
    unmeasured_rounds: int
    closed: int | None
    opened: int | None
    asks_waiting: int | None
    errors: list[str]
    empty_hours: dict[str, float]
    gaps: list[Gap]
    marks: dict[str, Mark]
    history: list[Json]


@dataclass
class Gathered:
    lists: dict[str, Part]
    notes: list[Json] | None
    limits: Limits
    orchestrator: str


class NightError(Exception):
    def __init__(self, message: str, code: int = 1) -> None:
        super().__init__(message)
        self.code = code


# --------------------------------------------------------------------------- #
# the machine                                                                  #
# --------------------------------------------------------------------------- #


def now() -> datetime:
    pinned = os.environ.get("ZEN_NIGHT_NOW")
    if pinned:
        return datetime.fromisoformat(pinned).replace(tzinfo=None)
    return datetime.now().replace(microsecond=0)


def load5() -> float:
    return os.getloadavg()[1]


def free_bytes() -> int:
    return shutil.disk_usage(Path.home()).free


def process_table() -> list[str]:
    out = subprocess.run(
        ["ps", "-axo", "command="],
        capture_output=True,
        text=True,
        check=True,
        timeout=10,
    )
    return out.stdout.splitlines()


def cache_dir() -> Path:
    return Path.home() / ".cache" / "zen" / "night"


def state_path() -> Path:
    return cache_dir() / "current.json"


@contextmanager
def locked() -> Generator[None]:
    cache_dir().mkdir(parents=True, exist_ok=True)
    with open(cache_dir() / "lock", "a") as handle:
        fcntl.flock(handle, fcntl.LOCK_EX)
        yield


def read_state() -> State | None:
    path = state_path()
    if not path.is_file():
        return None
    try:
        data = json.loads(path.read_text())
        datetime.fromisoformat(data["start"])
        datetime.fromisoformat(data["end"])
        data["marks"], data["jobs"], data["missing"]
    except (OSError, ValueError, KeyError, TypeError):
        raise NightError(f"{path}: unreadable, fix or remove it") from None
    return data


def write_state(state: State) -> None:
    fd, tmp = tempfile.mkstemp(dir=cache_dir(), prefix=".state-")
    with os.fdopen(fd, "w") as f:
        json.dump(state, f, indent=2)
        f.write("\n")
    os.replace(tmp, state_path())


def when(value: str) -> datetime:
    return datetime.fromisoformat(value)


def is_running(state: State | None) -> bool:
    if not state or state.get("stopped_at"):
        return False
    return now() < when(state["end"])


def hhmm(moment: datetime) -> str:
    return moment.strftime("%H:%M")


def next_time(after: datetime, clock: str) -> datetime:
    try:
        at = datetime.strptime(clock, "%H:%M").time()
    except ValueError:
        raise NightError(f"bad time {clock!r} (HH:MM)", 2) from None
    moment = datetime.combine(after.date(), at)
    return moment if moment > after else moment + timedelta(days=1)


def round_times(start: datetime, end: datetime) -> list[datetime]:
    moment = start.replace(minute=start.minute // 30 * 30, second=0, microsecond=0)
    out: list[datetime] = []
    while (moment := moment + timedelta(minutes=30)) <= end:
        out.append(moment)
    return out


# --------------------------------------------------------------------------- #
# the other tools                                                              #
# --------------------------------------------------------------------------- #


class Unknown(Exception):
    """A tool failed or timed out: what it would have said is not known."""

    def __init__(self, message: str, output: str = "") -> None:
        super().__init__(message)
        self.output = output


def run(argv: list[str], timeout: float) -> str:
    try:
        proc = subprocess.Popen(
            argv,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            start_new_session=True,
        )
    except OSError as exc:
        raise Unknown(f"{argv[0]}: {exc}") from None
    try:
        out, err = proc.communicate(timeout=timeout)
    except subprocess.TimeoutExpired:
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except (ProcessLookupError, PermissionError):
            pass
        proc.wait()
        raise Unknown(f"{argv[0]} timed out after {timeout:g}s") from None
    if proc.returncode != 0:
        why = (err or out).strip().splitlines()
        detail = why[-1] if why else f"exit {proc.returncode}"
        raise Unknown(f"{argv[0]}: {detail}", f"{out}\n{err}")
    return out


def run_list(argv: list[str], timeout: float) -> list[Json]:
    try:
        data = json.loads(run(argv, timeout))
    except ValueError:
        raise Unknown(f"{argv[0]}: not JSON") from None
    if not isinstance(data, list):
        raise Unknown(f"{argv[0]}: not a JSON list")
    if not all(isinstance(item, dict) for item in data):
        raise Unknown(f"{argv[0]}: an item is not an object")
    return data


class Call:
    """One external read on its own daemon thread; `get` waits until the deadline."""

    def __init__(self, work: Callable[[], object]) -> None:
        self.value: object = None
        self.ok = False
        self.error = "failed"
        self.thread = threading.Thread(target=self._run, args=(work,), daemon=True)
        self.thread.start()

    def _run(self, work: Callable[[], object]) -> None:
        try:
            self.value = work()
            self.ok = True
        except (Unknown, OSError, ValueError, TypeError, board.BoardError) as exc:
            self.error = str(exc) or type(exc).__name__

    def get(self, deadline: float) -> object:
        self.thread.join(max(0.0, deadline - time.monotonic()))
        if self.thread.is_alive():
            raise Unknown("timed out")
        if not self.ok:
            raise Unknown(self.error)
        return self.value


def listing(argv: list[str]) -> Call:
    timeout = TOOL_TIMEOUT
    return Call(lambda: run_list(argv, timeout))


def answer(call: Call, deadline: float) -> tuple[list[Json] | None, str]:
    try:
        value = call.get(deadline)
    except Unknown as exc:
        return None, str(exc)
    assert isinstance(value, list)
    return value, ""


def agent_sessions() -> Call:
    return listing(["agent-manager", "sessions", "--json"])


def open_tasks() -> Call:
    return listing(["zen-board", "check", "--json"])


def task_number(value: object) -> str:
    match = re.match(r"\s*#?(?:MB-)?(\d+)", str(value or ""))
    return match[1] if match else ""


def holds(name: object, num: str) -> bool:
    return bool(re.search(rf"(?<!\d){num}(?!\d)", str(name)))


def is_routine(session: Json) -> bool:
    return bool(ROUTINE.fullmatch(str(session.get("name", ""))))


def sessions_of(num: str, sessions: list[Json]) -> list[Json]:
    return [
        s
        for s in sessions
        if not s.get("archived") and not is_routine(s) and holds(s.get("name", ""), num)
    ]


def parse_stamp(value: object) -> datetime | None:
    try:
        moment = datetime.fromisoformat(str(value))
    except ValueError:
        return None
    return moment if moment.tzinfo else moment.astimezone()


# --------------------------------------------------------------------------- #
# limits                                                                       #
# --------------------------------------------------------------------------- #


def usage() -> dict[str, float | None]:
    """Claude's used percent per window; None when it cannot be read."""
    out: dict[str, float | None] = {"five_hour": None, "week": None}
    try:
        data = json.loads((Path.home() / ".cache/zen/claude-quota.json").read_text())
    except (OSError, ValueError):
        return out
    if not isinstance(data, dict):
        return out
    moment = now().timestamp()
    updated = data.get("updated_at")
    if not isinstance(updated, int | float):
        return out
    if not 0 <= moment - updated <= USAGE_MAX_AGE:
        return out
    for name, key in (("five_hour", "five_hour"), ("week", "seven_day")):
        window = data.get(key)
        if not isinstance(window, dict):
            continue
        used, resets = window.get("used_percentage"), window.get("resets_at")
        if not isinstance(used, int | float):
            continue
        passed = isinstance(resets, int | float) and resets <= moment
        out[name] = 0.0 if passed else float(used)
    return out


def measure(sessions: list[Json] | None) -> Limits:
    """The limits of section 6, with every reason to start nothing new."""
    stop: list[str] = []
    try:
        load: float | None = load5()
    except OSError:
        load = None
        stop.append("load unknown")
    try:
        free = free_bytes()
    except OSError:
        free = None
        stop.append("free disk unknown")
    used = usage()
    for name, label in (("five_hour", "5-hour"), ("week", "weekly")):
        value = used[name]
        if value is None:
            stop.append(f"{label} usage unknown")
        elif value >= USAGE_STOP:
            stop.append(f"{label} usage {value:g}% (limit {USAGE_STOP}%)")

    cap = core_cap = None
    if load is not None:
        cap = CAP if load <= LOAD_HIGH else CAP_LOADED
        core_cap = CORE_CAP if load <= LOAD_VERY_HIGH else CORE_CAP_LOADED
    slots: Slots = {
        "cap": cap,
        "core_cap": core_cap,
        "live": None,
        "free": None,
        "at_rest": None,
        "core_live": None,
        "approva_live": None,
        "approva_kept": APPROVA_SLOTS,
    }
    if sessions is None:
        stop.append("live workers unknown")
    else:
        held = [
            s
            for s in sessions
            if sessions_lib.is_live(s)
            and s.get("group") != "chief"
            and not is_routine(s)
            and NUMBER.search(str(s.get("name", "")))
        ]
        workers = [s for s in held if s.get("status") not in AT_REST]
        slots["live"] = len(workers)
        slots["at_rest"] = len(held) - len(workers)
        slots["core_live"] = sum(
            bool(CORE_DIR.search(str(s.get("directory", "")))) for s in workers
        )
        slots["approva_live"] = sum(s.get("group") == "approva" for s in workers)
        if cap is not None:
            slots["free"] = max(0, cap - len(workers))

    return {
        "load": None if load is None else round(load, 1),
        "disk_gb": None if free is None else round(free / 10**9, 1),
        "builds": free is not None and free >= MIN_FREE_BYTES,
        "usage": used,
        "slots": slots,
        "stop_new": bool(stop),
        "stop_reasons": stop,
    }


# --------------------------------------------------------------------------- #
# the lists                                                                    #
# --------------------------------------------------------------------------- #


def page_size(blocks: list[Json]) -> tuple[int, int]:
    """(open to-dos outside "Your part", characters of the page)."""
    todos = chars = 0
    skipping = 0  # heading level of the "Your part" being skipped
    for block in blocks:
        text = board.plain(block)
        chars += len(text)
        heading = re.fullmatch(r"heading_(\d)", str(block.get("type")))
        if heading:
            level = int(heading[1])
            if text.strip().lower().startswith("your part"):
                skipping = level
            elif level <= skipping:
                skipping = 0
        if not skipping:
            todos += len(board.open_items([block]))
    return todos, chars


def page_sizes(tasks: list[Json], deadline: float) -> dict[str, tuple[int, int]]:
    """Sizes by task number; a page that cannot be read is left out."""
    try:
        client = board.Notion(board.load_token(), board.transport)
    except board.BoardError:
        return {}

    def one(page_id: str) -> Call:
        return Call(lambda: page_size(board.children(client, page_id)))

    calls = {
        str(t.get("id")): one(page_id)
        for t in tasks
        if (page_id := board.page_id_from(str(t.get("url", ""))))
    }
    out: dict[str, tuple[int, int]] = {}
    for num, call in calls.items():
        try:
            value = call.get(deadline)
        except Unknown:
            continue
        assert isinstance(value, tuple)
        out[num] = value
    return out


def items(rows: list[Json], note: str = "") -> Part:
    return {"items": rows, "note": note} if note else {"items": rows}


def unknown(*errors: str) -> Part:
    return {"unknown": "; ".join(e for e in errors if e)}


def human_only(task: Json) -> bool:
    tags = task.get("tags")
    return isinstance(tags, list) and board.HUMAN_ONLY in tags


def brief(task: Json, asked: set[str] | None) -> Json:
    num = str(task.get("id"))
    out: Json = {
        "id": task.get("id"),
        "title": task.get("title"),
        "status": task.get("status"),
        "project": task.get("project"),
    }
    if human_only(task):
        out["human_only"] = True
    out["open_ask"] = None if asked is None else num in asked
    return out


def gather(state: State) -> Gathered:
    """Every external read of a round, at the same time, within DEADLINE."""
    deadline = time.monotonic() + DEADLINE
    sessions_call, tasks_call = agent_sessions(), open_tasks()
    stale_call = listing(["zen-board", "stale", "--days", str(STALE_DAYS), "--json"])
    asks_call = listing(["zen-inbox", "list", "--json"])
    notes_call = listing(["zen-inbox", "notes", "--all", "--json"])

    tasks, board_error = answer(tasks_call, deadline)
    sessions, am_error = answer(sessions_call, deadline)
    asks, asks_error = answer(asks_call, deadline)
    if sessions is not None and not any(
        s.get("name") == "chief" and sessions_lib.is_live(s) for s in sessions
    ):
        sessions, am_error = None, "agent-manager: no live chief in the session list"
    marks = state["marks"]
    asked = (
        None
        if asks is None
        else {task_number(a.get("task")) for a in asks if a.get("status") == "open"}
    )

    def marked(task: Json) -> bool:
        return str(task.get("id")) in marks

    def busy(task: Json) -> bool:
        found = sessions_of(str(task.get("id")), sessions or [])
        return any(sessions_lib.is_live(s) for s in found)

    in_flight = forgotten = unknown(board_error, am_error)
    forgotten_ids: set[str] = set()
    if tasks is not None and sessions is not None:
        flying = [
            brief(t, asked)
            | {
                "session": s.get("name"),
                "session_status": s.get("status")
                if sessions_lib.is_live(s)
                else "dead",
            }
            for t in tasks
            for s in sessions_of(str(t.get("id")), sessions)
        ]
        in_flight = items(flying)
        lost = [
            t
            for t in tasks
            if t.get("status") == board.IN_PROGRESS and not marked(t) and not busy(t)
        ]
        forgotten_ids = {str(t.get("id")) for t in lost}
        forgotten = items([brief(t, asked) for t in lost])

    if when(state["end"]) - now() <= timedelta(hours=1):
        new = items([], "last hour of the shift: start no new task")
    elif tasks is None or sessions is None or asked is None:
        new = unknown(board_error, am_error, asks_error)
    else:
        ready = [
            t
            for t in tasks
            if t.get("status") == board.TODO
            and not human_only(t)
            and str(t.get("id")) not in asked
            and not marked(t)
            and not busy(t)
        ]
        sizes = page_sizes(ready, deadline)

        def order(task: Json) -> tuple[bool, bool, tuple[int, int], int]:
            size = sizes.get(str(task.get("id")))
            return (
                task.get("priority") != board.HIGH,
                size is None,
                size or (0, 0),
                int(str(task.get("id") or 0)),
            )

        new = items(
            [
                brief(t, asked)
                | {
                    "priority": t.get("priority"),
                    "open_todos": sizes[num][0] if num in sizes else None,
                }
                for t in sorted(ready, key=order)
                for num in [str(t.get("id"))]
            ]
        )

    # Waited for last: the page reads above must not queue behind it.
    stale, stale_error = answer(stale_call, deadline)
    notes, _ = answer(notes_call, deadline)
    old = unknown(stale_error)
    if stale is not None:
        old = items(
            [
                brief(t, asked)
                | {"age_days": t.get("age_days"), "last_note": t.get("last_note")}
                for t in stale
                if not marked(t)
                and not busy(t)
                and str(t.get("id")) not in forgotten_ids
            ],
            "" if sessions is not None else "live sessions unknown: not filtered",
        )

    lists = {"in_flight": in_flight, "forgotten": forgotten, "stale": old, "new": new}
    return Gathered(lists, notes, measure(sessions), orchestrator(sessions))


def orchestrator(sessions: list[Json] | None) -> str:
    if sessions is None:
        return "unknown"
    live = any(
        s.get("name") == "orchestrator" and sessions_lib.is_live(s) for s in sessions
    )
    return "live" if live else "dead"


def empty_reason(lists: dict[str, Part], limits: Limits) -> str:
    used = limits["usage"]
    if any(v is not None and v >= USAGE_STOP for v in used.values()):
        return "usage_limit"
    startable = [lists[k] for k in ("forgotten", "stale", "new")]
    if limits["stop_new"] or any("unknown" in part for part in startable):
        return "unknown"
    if not any(part.get("items") for part in startable):
        return "no_work"
    return "disk" if not limits["builds"] else "none"


# --------------------------------------------------------------------------- #
# commands                                                                     #
# --------------------------------------------------------------------------- #


def hook_functions(hook: str) -> str:
    """The text of agent_in() and agent_reason(), every definition of each."""
    text, inside = "", False
    for line in hook.splitlines(keepends=True):
        if line.rstrip("\n") in ("agent_in() {", "agent_reason() {"):
            inside = True
        if inside:
            text += line
            inside = line.rstrip("\n") != "}"
    return text


def agent_reason() -> str | None:
    """Why the caller looks like an agent, by git/hooks/pre-push's rule."""
    try:
        code = hook_functions(HOOK.read_text())
        if hashlib.sha256(code.encode()).hexdigest() != HOOK_SHA256:
            return (
                f"agent check refused: agent_in/agent_reason in {HOOK} changed; "
                "read them, then update HOOK_SHA256 in scripts/night.py"
            )
        done = subprocess.run(
            ["bash", "-c", f"{code}agent_reason\n"],
            capture_output=True,
            text=True,
            check=False,
            timeout=TOOL_TIMEOUT,
        )
    except OSError as exc:
        return f"agent check failed (HOOK_SHA256 guards {HOOK}): {exc}"
    except (UnicodeError, subprocess.SubprocessError) as exc:
        return f"agent check failed: {exc}"
    if done.returncode == 1:
        return None
    if done.returncode == 0:
        return done.stdout.strip() or "an agent"
    return f"agent check failed (exit {done.returncode})"


def check_caller() -> None:
    refusal = "only chief or the user's shell may start a shift"
    me = os.environ.get("AGENT_MANAGER_SESSION_ID", "")
    if not me:
        if why := agent_reason():
            raise NightError(f"{refusal} ({why})", 2)
        return
    listed, error = answer(agent_sessions(), time.monotonic() + DEADLINE)
    if listed is None:
        raise NightError(f"cannot tell which session this is: {error}", 2)
    if not any(s.get("id") == me and s.get("name") == "chief" for s in listed):
        raise NightError(refusal, 2)


def aws_profiles() -> list[str]:
    config = os.environ.get("XDG_CONFIG_HOME") or str(Path.home() / ".config")
    path = Path(config) / "zen" / "config.json"
    if not path.is_file():
        return []
    try:
        data = json.loads(path.read_text())
    except (OSError, ValueError) as exc:
        raise NightError(f"{path}: {exc}") from None
    section = data.get("night") if isinstance(data, dict) else None
    names = section.get("aws_profiles") if isinstance(section, dict) else None
    return [str(n) for n in names] if isinstance(names, list) else []


def is_command(line: str, *words: str) -> bool:
    """`line` runs `words`, directly or through an interpreter."""
    argv = [Path(a).name for a in line.split()[: len(words) + 1]]
    if argv and INTERPRETER.fullmatch(argv[0]):
        argv = argv[1:]
    return tuple(argv[: len(words)]) == words


def checks() -> list[str]:
    deadline = time.monotonic() + DEADLINE
    out: list[str] = []
    try:
        profiles = aws_profiles()
    except NightError as exc:
        profiles = []
        out.append(f"aws: unknown ({exc})")
    else:
        if not profiles:
            out.append("aws: skipped (night.aws_profiles not set)")
    calls = {
        name: Call(
            lambda name=name: run(
                ["aws", "sts", "get-caller-identity", "--profile", name], TOOL_TIMEOUT
            )
        )
        for name in profiles
    }
    # Its stderr can name accounts, so only the verdict is printed.
    for name, call in calls.items():
        try:
            call.get(deadline)
            out.append(f"aws {name}: ok")
        except Unknown as exc:
            why = "unknown (timed out)" if "timed out" in str(exc) else "login failed"
            out.append(f"aws {name}: {why}")

    limits = measure(None)
    for name, value in limits["usage"].items():
        out.append(f"usage {name}: {'unknown' if value is None else f'{value:g}%'}")
    disk = limits["disk_gb"]
    low = "" if limits["builds"] else " (no builds tonight: under 10 GB)"
    out.append(f"disk: {'unknown' if disk is None else f'{disk} GB free'}{low}")
    out.append(f"load: {'unknown' if limits['load'] is None else limits['load']}")
    try:
        table = process_table()
    except (OSError, subprocess.SubprocessError):
        out += ["cockpit: unknown", "resume-watch: unknown"]
    else:
        cockpit = any(
            is_command(line, "zen-inbox", "watch")
            or is_command(line, "zen", "inbox", "watch")
            for line in table
        )
        watch = any(
            is_command(line, "zen-resume-watch") or is_command(line, "resume-watch.sh")
            for line in table
        )
        out.append(f"cockpit: {'running' if cockpit else 'not running'}")
        out.append(f"resume-watch: {'running' if watch else 'not running'}")
    return out


def describe(state: State) -> list[str]:
    out = [
        (
            f"shift {state['start']} until {state['end']}: "
            f"{len(state['jobs'])} rounds armed"
        )
    ]
    if state.get("missing"):
        out.append(f"missing rounds: {', '.join(state['missing'])}")
    return out


def arm(moment: datetime, end: datetime) -> str:
    prompt = (
        f"[night-shift] round {hhmm(moment)}, until {hhmm(end)}. Read "
        "~/.claude/skills/night-shift/SKILL.md, then run zen-night round."
    )
    out = run(
        [
            "zen-report", "at", moment.strftime("%Y-%m-%d %H:%M"), "--to", "chief",
            "--key", f"night-{moment:%H%M}", "--json", prompt,
        ],
        ARM_TIMEOUT,
    )  # fmt: skip
    try:
        return str(json.loads(out)["id"])
    except (ValueError, KeyError, TypeError):
        raise Unknown("zen-report printed no id") from None


def keep_awake(seconds: int) -> int | None:
    if not shutil.which("caffeinate"):
        return None
    return subprocess.Popen(
        ["caffeinate", "-i", "-t", str(seconds)],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        start_new_session=True,
    ).pid


def command_of(pid: int) -> str:
    try:
        out = subprocess.run(
            ["ps", "-ww", "-o", "command=", "-p", str(pid)],
            capture_output=True,
            text=True,
            check=False,
            timeout=10,
        )
    except (OSError, subprocess.SubprocessError):
        return ""
    return out.stdout.strip()


def is_caffeinate(pid: int | None, seconds: int | None) -> bool:
    """The pid may have been reused: only our exact argv counts."""
    if not pid:
        return False
    argv = command_of(pid).split()
    return (
        bool(argv)
        and Path(argv[0]).name == "caffeinate"
        and argv[1:] == ["-i", "-t", str(seconds)]
    )


def arm_missing(state: State) -> None:
    """Arm the rounds still listed as missing, then hold caffeinate."""
    begin, end = when(state["start"]), when(state["end"])
    planned = {hhmm(t): t for t in round_times(begin, end)}
    minute = now().replace(second=0, microsecond=0)  # zen-report's own floor
    passed = [t for t in state["missing"] if planned[t] < minute]
    if passed:
        print(f"zen-night: rounds {', '.join(passed)} passed unarmed", file=sys.stderr)
        state["missing"] = [t for t in state["missing"] if t not in passed]
        write_state(state)
    for label in list(state["missing"]):
        try:
            state["jobs"][label] = arm(planned[label], end)
        except Unknown as exc:
            print(f"zen-night: round {label} not armed: {exc}")
            continue
        state["missing"].remove(label)
        write_state(state)
    held = is_caffeinate(state.get("caffeinate_pid"), state.get("caffeinate_secs"))
    if not held:
        seconds = int((end - now()).total_seconds())
        state["caffeinate_secs"] = seconds
        state["caffeinate_pid"] = keep_awake(seconds)
        write_state(state)


def missing_line(state: State) -> int:
    if not state["missing"]:
        return 0
    print(
        f"zen-night: missing rounds {', '.join(state['missing'])}; "
        "run zen-night start again, or stop to cancel the armed ones",
        file=sys.stderr,
    )
    return 1


def start(args: argparse.Namespace) -> int:
    begin = now()
    end = next_time(begin, args.until or DEFAULT_END)
    times = round_times(begin, end)
    if args.dry_run:
        print(f"dry run, nothing written: shift until {end:%Y-%m-%d %H:%M}")
        for line in checks():
            print(line)
        listed = ", ".join(map(hhmm, times))
        print(f"would arm {len(times)} rounds to chief: {listed}")
        awake = "yes" if shutil.which("caffeinate") else "no caffeinate here"
        print(f"would hold caffeinate: {awake}")
        return 0
    check_caller()
    with locked():
        previous = read_state()
        if previous and is_running(previous):
            print("already running")
            if args.until:
                kept = hhmm(when(previous["end"]))
                print(f"--until {args.until} ignored: the shift's end {kept} is kept")
            arm_missing(previous)
            print("\n".join(describe(previous)))
            return missing_line(previous)
        if previous and not previous.get("stopped_at"):
            stop_shift(previous)  # an earlier night that no round closed
        report_lines = checks()
        tasks, error = answer(open_tasks(), time.monotonic() + DEADLINE)
        state: State = {
            "start": begin.isoformat(),
            "end": end.isoformat(),
            "open_ids": None if tasks is None else [t.get("id") for t in tasks],
            "marks": {},
            "jobs": {},
            # Listed before arming, so a start killed halfway leaves them named.
            "missing": [hhmm(t) for t in times],
        }
        write_state(state)
        arm_missing(state)
    print("\n".join([*describe(state), *report_lines]))
    if tasks is None:
        print(f"open tasks: unknown ({error}); closed and opened will not be counted")
    else:
        print(f"open tasks: {len(tasks)}")
    if not state.get("caffeinate_pid"):
        print("caffeinate: not available, the machine may sleep")
    return missing_line(state)


def cancel_rounds(state: State | None) -> list[str]:
    """Cancel every pending round; returns what could not be cancelled."""
    ids = set(state["jobs"].values()) if state else set()
    try:
        pending = run_list(["zen-report", "list", "--json"], TOOL_TIMEOUT)
    except Unknown as exc:
        return [f"rounds not listed: {exc}"]
    failed: list[str] = []
    for job in pending:
        # By key too: an arm that timed out may still have made its job.
        if job.get("id") in ids or str(job.get("key", "")).startswith("night-"):
            try:
                run(["zen-report", "cancel", str(job.get("id")), "--json"], ARM_TIMEOUT)
            except Unknown as exc:
                # It fired or was cancelled since the list.
                if not re.search(r"already (sent|cancelled|missed)", exc.output):
                    failed.append(f"{job.get('id')}: {exc}")
    return failed


def release_awake(pid: int | None, seconds: int | None) -> None:
    if pid and is_caffeinate(pid, seconds):
        try:
            os.killpg(pid, signal.SIGTERM)
        except (ProcessLookupError, PermissionError):
            pass


def stop_shift(state: State, quiet: bool = False) -> int:
    """Cancel, release and report; the caller holds the lock."""
    cancelling = Call(lambda: cancel_rounds(state))
    release_awake(state.pop("caffeinate_pid", None), state.get("caffeinate_secs"))
    if not state.get("stopped_at"):
        state["stopped_at"] = min(now(), when(state["end"])).isoformat()
    write_state(state)
    problems: list[str] = []
    try:
        shift = count(state, now() > when(state["stopped_at"]) + LATE)
        if not quiet:
            print_report(shift, False)
    except NightError as exc:
        problems.append(f"{exc}; run `zen-night report` to store this shift's row")
    try:
        failed = cancelling.get(time.monotonic() + ARM_TIMEOUT)
    except Unknown as exc:
        failed = [f"rounds not cancelled: {exc}"]
    assert isinstance(failed, list)
    failed += problems
    for line in failed:
        print(f"zen-night: {line}", file=sys.stderr)
    return 1 if failed else 0


def stop(_: argparse.Namespace) -> int:
    with locked():
        broken = ""
        try:
            state = read_state()
        except NightError as exc:
            state, broken = None, str(exc)
        # A stored stop is not recounted: that would count another day's board.
        if state is None or state.get("stopped_at"):
            failed = cancel_rounds(state)
            if broken:
                failed.insert(0, f"{broken}; night rounds were cancelled by key")
            for line in failed:
                print(f"zen-night: {line}", file=sys.stderr)
            print("already stopped" if state else "no shift")
            if state is None:
                print(
                    "zen-night: caffeinate may still hold the machine awake "
                    "until the end hour"
                )
            return 1 if failed else 0
        print(f"stopping the shift started {state['start']}")
        return stop_shift(state)


def mark(args: argparse.Namespace) -> int:
    match = re.fullmatch(r"#?(?:MB-)?(\d+)", args.id.strip())
    if not match:
        raise NightError(f"{args.id!r} is not a task number", 2)
    num = match[1]
    why = args.why.strip()
    if args.state in NEEDS_WHY and not why:
        raise NightError(f"mark {args.state} needs a reason", 2)
    with locked():
        state = read_state()
        if state is None:
            raise NightError("no shift")
        if state.get("stopped_at"):
            raise NightError("the shift is stopped: nothing to mark")
        # Open at the start (it may be closed by now) or opened since.
        if num not in {str(i) for i in state["open_ids"] or []}:
            tasks, error = answer(open_tasks(), time.monotonic() + DEADLINE)
            if tasks is None:
                print(
                    f"zen-night: warning: cannot tell whether #{num} is open: {error}"
                )
            elif num not in {str(t.get("id")) for t in tasks}:
                print(f"zen-night: warning: #{num} is on no list; recorded anyway")
        entry: Mark = {"state": args.state, "why": why, "at": now().isoformat()}
        state["marks"][num] = entry
        write_state(state)
    print(f"#{num} {args.state}")
    return 0


def print_list(title: str, part: Part) -> None:
    if "unknown" in part:
        print(f"{title}: unknown ({part['unknown']})")
        return
    note = f" ({part['note']})" if part.get("note") else ""
    rows = part.get("items", [])
    print(f"{title}: {len(rows)}{note}")
    shown = ("priority", "session", "session_status", "age_days", "open_todos")
    for row in rows:
        extra = [
            f"{key.replace('_', ' ')} {row[key]}"
            for key in shown
            if row.get(key) is not None
        ]
        extra += ["human only"] if row.get("human_only") else []
        if row.get("open_ask"):
            extra.append("open ask")
        elif row.get("open_ask") is None:
            extra.append("asks unknown")
        tail = f"  [{', '.join(extra)}]" if extra else ""
        print(f"  #{row['id']} {row['status']} {row['title']}{tail}")


def print_round(
    got: Gathered,
    at: datetime,
    until: datetime,
    closing_since: str | None,
    missing: bool | None,
) -> None:
    limits = got.limits
    print(f"round {hhmm(at)}, until {hhmm(until)}")
    for title, key in (
        ("In flight", "in_flight"),
        ("Forgotten", "forgotten"),
        ("Stale", "stale"),
        ("New", "new"),
    ):
        print_list(title, got.lists[key])
    slots = limits["slots"]

    def show(value: object) -> object:
        return "unknown" if value is None else value

    print(
        f"slots: {show(slots['free'])} free of {show(slots['cap'])} "
        f"({show(slots['live'])} working, "
        f"{show(slots['at_rest'])} at rest; core {show(slots['core_live'])}/"
        f"{show(slots['core_cap'])}; approva {show(slots['approva_live'])}/"
        f"{slots['approva_kept']} kept)"
    )
    used = limits["usage"]
    print(
        f"load {show(limits['load'])} · disk {show(limits['disk_gb'])} GB · "
        f"usage 5h {show(used['five_hour'])}% week {show(used['week'])}%"
    )
    if not limits["builds"]:
        print("builds: no (specs and text work only; one disk ask)")
    reasons = (
        f" ({'; '.join(limits['stop_reasons'])})" if limits["stop_reasons"] else ""
    )
    print(f"stop_new: {'yes' if limits['stop_new'] else 'no'}{reasons}")
    since = f" (since {closing_since})" if closing_since else ""
    print(f"closing: {'yes' if closing_since else 'no'}{since}")
    shown_missing = {True: "yes", False: "no", None: "unknown"}[missing]
    print(f"report_missing: {shown_missing}")
    print(f"orchestrator: {got.orchestrator}")


def report_missing(state: State, notes: list[Json] | None) -> bool | None:
    begin = when(state["start"])
    if now() < next_time(begin, REPORT_AT):
        return False
    if notes is None:
        return None
    since = begin.astimezone()
    return not any(
        str(n.get("title", "")).startswith("Night report ·")
        and (made := parse_stamp(n.get("created_at"))) is not None
        and made >= since
        for n in notes
    )


def print_stopped(reason: str, as_json: bool) -> None:
    if as_json:
        out = {"stopped": True, "stop_new": True, "stop_reasons": [reason]}
        print(json.dumps(out))
    else:
        print(f"stopped: {reason}")
        print("stop_new: yes")


def round_(args: argparse.Namespace) -> int:
    with locked():
        state = read_state()
        if state is None:
            raise NightError("no shift")
        if state.get("stopped_at"):
            print_stopped("the shift is stopped", args.json)
            return 0
        end = when(state["end"])
        if now() >= end:
            if not args.json:
                print("shift over")
            code = stop_shift(state, quiet=args.json)
            print_stopped("the shift is over", args.json)
            return code
    got = gather(state)
    limits = got.limits
    with locked():
        # A stop, another start or the end may have come while reading.
        current = read_state()
        moment = now()
        if (
            current is None
            or current.get("stopped_at")
            or current["start"] != state["start"]
            or moment >= end
        ):
            print_stopped("the shift ended during this round", args.json)
            return 0
        state = current
        closing_at = min(
            next_time(when(state["start"]), CLOSING_AT), end - timedelta(hours=1)
        )
        closing = moment >= closing_at
        if closing:
            state.setdefault("closing_since", hhmm(moment))
            write_state(state)
        line = {
            "at": moment.isoformat(),
            "free": limits["slots"]["free"],
            "reason": empty_reason(got.lists, limits),
            "load": limits["load"],
            "disk_gb": limits["disk_gb"],
            "usage": limits["usage"],
            "stop_reasons": limits["stop_reasons"],
        }
        with open(log_path(state), "a") as f:
            f.write(json.dumps(line) + "\n")
    since = state.get("closing_since") if closing else None
    missing = report_missing(state, got.notes)
    if args.json:
        out = {
            "at": moment.isoformat(),
            "until": end.isoformat(),
            **got.lists,
            **limits,
            "orchestrator": got.orchestrator,
            "closing": closing,
            "closing_since": since,
            "report_missing": missing,
        }
        print(json.dumps(out, ensure_ascii=False))
    else:
        print_round(got, moment, end, since, missing)
    return 0


def log_path(state: State) -> Path:
    return cache_dir() / f"{when(state['start']):%Y-%m-%d}.jsonl"


def rounds_of(state: State) -> list[Json]:
    """This shift's lines; a second shift of the same date shares the file."""
    try:
        lines = log_path(state).read_text().splitlines()
    except FileNotFoundError:
        return []
    out: list[Json] = []
    for line in lines:
        try:
            row = json.loads(line)
            at = datetime.fromisoformat(row["at"])
        except (ValueError, KeyError, TypeError):
            continue
        if when(state["start"]) <= at <= when(state["end"]):
            out.append(row)
    return out


def gaps(state: State, rows: list[Json]) -> list[Gap]:
    stopped = state.get("stopped_at")
    last = min(now(), when(state["end"]), *([when(stopped)] if stopped else []))
    marks = [
        when(state["start"]),
        *(datetime.fromisoformat(str(r["at"])) for r in rows),
    ]
    marks.append(last)
    return [
        {
            "start": hhmm(a),
            "end": hhmm(b),
            "minutes": int((b - a).total_seconds() // 60),
        }
        for a, b in itertools.pairwise(marks)
        if b - a > GAP
    ]


# zen-inbox owns user_version on this db: never set it here.
SCHEMA = """
CREATE TABLE IF NOT EXISTS night_shifts (
  start TEXT PRIMARY KEY,
  end TEXT NOT NULL,
  closed INTEGER,
  opened INTEGER,
  asks_waiting INTEGER,
  rounds INTEGER NOT NULL,
  unmeasured_rounds INTEGER NOT NULL,
  empty_no_work REAL NOT NULL,
  empty_usage_limit REAL NOT NULL,
  empty_disk REAL NOT NULL,
  empty_none REAL NOT NULL,
  empty_unknown REAL NOT NULL,
  gaps TEXT NOT NULL,
  marks TEXT NOT NULL,
  updated_at TEXT NOT NULL
)
"""
# A rerun that cannot read a count keeps the one already stored. One made long
# after the end would count another day's board, so it only fills gaps.
KEEP = ("closed", "opened", "asks_waiting")
LATE = timedelta(hours=1)


def store(row: Json, late: bool) -> list[Json]:
    """Upsert this shift; returns the 7 before it. Never creates the database."""
    try:
        path = board.db_path()
        db = sqlite3.connect(path.resolve().as_uri() + "?mode=rw", uri=True)
    except (sqlite3.Error, board.BoardError) as exc:
        raise NightError(f"zen-flow db: {exc}") from None
    try:
        db.row_factory = sqlite3.Row
        db.execute("PRAGMA busy_timeout = 5000")
        with db:
            db.execute(SCHEMA)
            updates = []
            for k in row:
                if k == "start":
                    continue
                first, second = (k, f"excluded.{k}") if late else (f"excluded.{k}", k)
                value = f"COALESCE({first}, {second})" if k in KEEP else f"excluded.{k}"
                updates.append(f"{k} = {value}")
            db.execute(
                f"INSERT INTO night_shifts ({', '.join(row)}) "
                f"VALUES ({', '.join('?' * len(row))}) "
                f"ON CONFLICT(start) DO UPDATE SET {', '.join(updates)}",
                tuple(row.values()),
            )
        past = db.execute(
            "SELECT * FROM night_shifts WHERE start < ? ORDER BY start DESC LIMIT 7",
            (row["start"],),
        )
        return [dict(r) for r in past]
    except sqlite3.Error as exc:
        raise NightError(f"zen-flow db {path}: {exc}") from None
    finally:
        db.close()


def count(state: State, late: bool) -> Shift:
    deadline = time.monotonic() + DEADLINE
    tasks_call = open_tasks()
    asks_call = listing(["zen-inbox", "list", "--json"])
    tasks, board_error = answer(tasks_call, deadline)
    asks, asks_error = answer(asks_call, deadline)

    closed = opened = waiting = None
    before = state["open_ids"]
    if tasks is not None and before is not None:
        current = {t.get("id") for t in tasks}
        closed, opened = len(set(before) - current), len(current - set(before))
    if asks is not None:
        since = when(state["start"]).astimezone()
        waiting = sum(
            a.get("status") == "open"
            and (made := parse_stamp(a.get("created_at"))) is not None
            and made >= since
            for a in asks
        )

    rows = rounds_of(state)
    # One reading per half hour, the first: later runs follow chief's spawns.
    slots: dict[datetime, Json] = {}
    for r in rows:
        at = datetime.fromisoformat(str(r["at"]))
        half = at.replace(minute=at.minute // 30 * 30, second=0, microsecond=0)
        slots.setdefault(half, r)
    hours = dict.fromkeys(REASONS, 0.0)
    for r in slots.values():
        free, reason = r.get("free"), str(r.get("reason"))
        if isinstance(free, int) and reason in hours:
            hours[reason] += free * ROUND_HOURS
    stood = gaps(state, rows)
    marks = state["marks"]
    row_unmeasured = sum(not isinstance(r.get("free"), int) for r in slots.values())
    row: Json = {
        "start": state["start"],
        "end": state["end"],
        "closed": closed,
        "opened": opened,
        "asks_waiting": waiting,
        "rounds": len(rows),
        "unmeasured_rounds": row_unmeasured,
        **{f"empty_{k}": v for k, v in hours.items()},
        "gaps": json.dumps(stood),
        "marks": json.dumps(marks),
        "updated_at": board.stamp(now()),
    }
    history = store(row, late)
    return {
        "start": state["start"],
        "end": state["end"],
        "rounds": len(rows),
        "unmeasured_rounds": row_unmeasured,
        "closed": closed,
        "opened": opened,
        "asks_waiting": waiting,
        "errors": [e for e in (board_error, asks_error) if e],
        "empty_hours": hours,
        "gaps": stood,
        "marks": marks,
        "history": history,
    }


def numbers(closed: object, opened: object, waiting: object, none: object) -> str:
    def show(value: object) -> object:
        return "unknown" if value is None else value

    return (
        f"closed {show(closed)} · opened {show(opened)} · asks waiting "
        f"{show(waiting)} · empty slot hours with no reason {none}"
    )


def print_report(out: Shift, as_json: bool) -> None:
    if as_json:
        print(json.dumps(out, ensure_ascii=False))
        return
    print(f"shift {out['start']} until {out['end']}: {out['rounds']} rounds")
    hours = out["empty_hours"]
    print(numbers(out["closed"], out["opened"], out["asks_waiting"], hours["none"]))
    print("empty slot hours: " + ", ".join(f"{k} {v:g}" for k, v in hours.items()))
    for gap in out["gaps"]:
        print(f"stood still {gap['start']}-{gap['end']} ({gap['minutes']} min)")
    for num, entry in out["marks"].items():
        print(f"#{num} {entry['state']} {entry['why']}".rstrip())
    for error in out["errors"]:
        print(f"unknown: {error}")
    for night in out["history"]:
        print(
            f"  {str(night['start'])[:10]}: "
            + numbers(
                night["closed"],
                night["opened"],
                night["asks_waiting"],
                night["empty_none"],
            )
        )


def report(args: argparse.Namespace) -> int:
    with locked():
        state = read_state()
        if state is None:
            raise NightError("no shift")
        stopped = state.get("stopped_at")
        ended = when(stopped or state["end"])
        # An early stop already stored the night; a rerun must not recount it.
        early = bool(stopped) and ended < when(state["end"])
        out = count(state, early or now() > ended + LATE)
    print_report(out, args.json)
    return 0


def status(args: argparse.Namespace) -> int:
    state = read_state()
    shift: Json | None = None
    if state:
        shift = {
            "start": state["start"],
            "end": state["end"],
            "running": is_running(state),
            "stopped_at": state.get("stopped_at"),
            "missing": state.get("missing", []),
            "marks": state.get("marks", {}),
        }
    if args.json:
        print(json.dumps({"shift": shift}))
    elif state is None:
        print("no shift")
    else:
        print("running" if is_running(state) else "not running")
        print("\n".join(describe(state)))
        for num, entry in state["marks"].items():
            print(f"#{num} {entry['state']} {entry['why']}".rstrip())
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="zen-night", description="Night shift.")
    sub = parser.add_subparsers(dest="cmd", required=True)
    start_p = sub.add_parser("start", help="start a shift")
    start_p.add_argument("--until", help=f"end hour, HH:MM (default {DEFAULT_END})")
    start_p.add_argument("--dry-run", action="store_true")
    start_p.set_defaults(func=start)
    for name, func, text in (
        ("round", round_, "what to close and start now"),
        ("status", status, "the shift and its marks"),
        ("report", report, "count the shift"),
    ):
        one = sub.add_parser(name, help=text)
        one.add_argument("--json", action="store_true")
        one.set_defaults(func=func)
    sub.add_parser("stop", help="end the shift").set_defaults(func=stop)
    mark_p = sub.add_parser("mark", help="record a task's outcome tonight")
    mark_p.add_argument("id")
    mark_p.add_argument("state", choices=MARKS)
    mark_p.add_argument("why", nargs="?", default="")
    mark_p.set_defaults(func=mark)
    args = parser.parse_args(argv)
    for name in LEAKED_ENV:
        os.environ.pop(name, None)
    try:
        return args.func(args)
    except NightError as exc:
        if args.cmd == "round" and args.json:
            print_stopped(str(exc), True)
        print(f"zen-night: {exc}", file=sys.stderr)
        return exc.code


if __name__ == "__main__":
    sys.exit(main())
