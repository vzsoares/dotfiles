#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = [
#     "typer>=0.12",
# ]
# ///
#
# ==============================================================================
#
#       _ ___      ____ _(_) |_      z e n - a w a i t
#      / _` \ \ /\ / / _` | | __|
#     | (_| |\ V  V / (_| | | |_
#      \__,_| \_/\_/ \__,_|_|\__|
#
# ------------------------------------------------------------------------------
#
#  NAME
#      await.py  --  park until a watched agent-manager session has an event
#
#  SYNOPSIS
#      zen-await <session>... [--timeout 4h] [--bg-grace 45m] [--new] [--json]
#      zen-await --summary <session>... [--json]
#
#  OPTIONS
#      --timeout DUR  Give up after DUR (e.g. 90s, 30m, 4h, 1h30m). Default 4h.
#      --bg-grace DUR How long a turn that ended with a Bash background run still
#                     pending counts as working, not idle. Default 45m.
#      --new          Ignore a final message already there when the wait starts
#                     (use right after `agent-manager send`).
#      --summary      Classify each session's last message now, without waiting.
#                     One line per session, in argument order.
#      --json         Print {session, task_id, state, summary} as JSON
#                     (JSON Lines with several sessions).
#
#  DESCRIPTION
#      Loops `agent-manager wait --timeout 5m` on every watched session and
#      returns on the first one that stops working. Its transcript is read from
#      ~/.claude/projects/<slug>/<agent_session_id>.jsonl (a pi session: from
#      ~/pi-box/agent/sessions/--<dir>--/*_<agent_session_id>.jsonl, else
#      ~/.pi/agent/sessions) and the last end_turn text is classified. Meant
#      for agents: run it from Bash with run_in_background, so the wait costs
#      no turns.
#      A live session that is not waiting and has no end_turn yet (a worker
#      still reading its spec) keeps being waited on; after 10m without a reply
#      it returns idle. A live codex session whose own pane (`agent-manager read`)
#      still shows its working status line is never idle; the 10m restarts when
#      the work ends. A claude turn that ends without a marker while a Bash
#      background run it started has no <task-notification> yet is still
#      working: the run's notification starts its next turn. Past --bg-grace
#      from the turn's end it is idle, naming the pending run (a dev server).
#      A session that is archived, not running, dead or errored
#      is dead unless its last message carries a done marker; an unreadable or
#      empty sessions list never proves that (retried, then keeps waiting).
#      Session parsing lives in lib/sessions.py. A background run dies with
#      the shell that started it (e.g. on an agent-manager restart); re-run it.
#
#  EXIT CODES
#      0    done: `WORKER_DONE <id>` or `SPEC_READY <id>`
#      10   escalation: `failing · tried · cause · needs`
#      11   idle: stopped without a marker, or waiting on a prompt
#      20   dead or errored session
#      With --summary and several sessions: the most severe code,
#      20 > 11 > 10 > 0.
#      124  timeout
#      2    usage error (unknown session)
#
#  AUTHOR
#      vzsoares.
#
# ==============================================================================
"""Wait for an agent-manager session to finish, then classify its last message."""

from __future__ import annotations

import importlib.util
import json
import re
import subprocess
import sys
import time
from dataclasses import asdict, dataclass
from datetime import datetime
from pathlib import Path
from types import ModuleType
from typing import Annotated

import typer

EXIT_DONE = 0
EXIT_USAGE = 2
EXIT_ESCALATION = 10
EXIT_IDLE = 11
EXIT_DEAD = 20
EXIT_TIMEOUT = 124

STATE_EXIT = {
    "done": EXIT_DONE,
    "escalation": EXIT_ESCALATION,
    "idle": EXIT_IDLE,
    "dead": EXIT_DEAD,
    "timeout": EXIT_TIMEOUT,
}

WAIT_SLICE = "5m"
STARTUP_GRACE = 600
BG_GRACE = "45m"
REREAD_TRIES = 4
SUMMARY_MAX = 1500

PANE_TAIL = 6
CODEX_BUSY_RE = re.compile(
    r"^\s*[•◦●○·]?\s*[A-Z][a-z]+(?:\s[a-z]+)?\s*"
    r"\((?:\d+h\s*)?(?:\d+m\s*)?\d+s\s*[•·]\s*esc to interrupt\)"
    r"(?:\s+[·•].*)?\s*$",
    re.IGNORECASE,
)

MARKER_RE = re.compile(r"\b(WORKER_DONE|SPEC_READY)\s+#?(\d+)\b")
TASK_RE = re.compile(r"(?:\btask\s*|#)(\d+)\b", re.IGNORECASE)
ESCALATION_WORDS = ("failing", "tried", "cause", "needs")

SEVERITY = {"done": 0, "escalation": 1, "idle": 2, "dead": 3}


def load_sessions() -> ModuleType:
    path = Path(__file__).resolve().parent / "lib" / "sessions.py"
    spec = importlib.util.spec_from_file_location("zen_sessions", path)
    if spec is None or spec.loader is None:
        raise ImportError(f"cannot load {path}")
    module = importlib.util.module_from_spec(spec)
    sys.modules["zen_sessions"] = module
    spec.loader.exec_module(module)
    return module


_sessions = load_sessions()
DEAD_STATUSES = (*_sessions.DEAD_STATUSES, "errored")
list_sessions = _sessions.list_sessions
find_session = _sessions.find_session
pending_background = _sessions.pending_background
project_slug = _sessions.project_slug
pi_slug = _sessions.pi_slug
is_pi = _sessions.is_pi


def is_live(session: dict[str, object]) -> bool:
    """Live for a send, and not errored: a waited-on session that errored is exit 20."""
    return _sessions.is_live(session) and session.get("status") not in DEAD_STATUSES


transcript_path = _sessions.transcript_path
last_end_turn = _sessions.last_end_turn
_records = _sessions.records
_message = _sessions.assistant_message
_text_of = _sessions.text_of


@dataclass
class Event:
    session: str
    task_id: str | None
    state: str
    summary: str

    @property
    def exit_code(self) -> int:
        return STATE_EXIT[self.state]


# --------------------------------------------------------------------------- #
# Classification (pure)                                                        #
# --------------------------------------------------------------------------- #


def is_escalation(text: str) -> bool:
    lower = text.lower()
    return all(re.search(rf"\b{w}\b", lower) for w in ESCALATION_WORDS)


def classify(text: str) -> tuple[str, str | None]:
    """Map a final message to (state, task_id)."""
    markers = MARKER_RE.findall(text)
    if markers:
        return "done", markers[-1][1]
    task = TASK_RE.search(text)
    task_id = task.group(1) if task else None
    if is_escalation(text):
        return "escalation", task_id
    return "idle", task_id


def summarize(text: str) -> str:
    text = text.strip()
    if len(text) <= SUMMARY_MAX:
        return text
    return "…" + text[-SUMMARY_MAX:]


def parse_duration(value: str) -> float:
    """Parse 90s / 30m / 4h / 1h30m (bare numbers are seconds)."""
    value = value.strip().lower()
    if re.fullmatch(r"\d+(\.\d+)?", value):
        return float(value)
    parts = re.findall(r"(\d+(?:\.\d+)?)([hms])", value)
    if not parts or "".join(n + u for n, u in parts) != value:
        raise typer.BadParameter(f"bad duration: {value!r}")
    scale = {"h": 3600, "m": 60, "s": 1}
    return sum(float(n) * scale[u] for n, u in parts)


# --------------------------------------------------------------------------- #
# Transcripts                                                                  #
# --------------------------------------------------------------------------- #


def _end_turn_epoch(rec: dict[str, object]) -> float | None:
    stamp = rec.get("timestamp")
    if not isinstance(stamp, str):
        return None
    try:
        return datetime.fromisoformat(stamp).timestamp()
    except ValueError:
        return None


def pending_runs(
    session: dict[str, object], root: Path | None = None
) -> tuple[list[str], float | None]:
    """(pending Bash background run IDs, epoch the last turn ended) of a claude session."""
    path = transcript_path(session, root)
    if is_pi(session) or path is None or not path.exists():
        return [], None
    records = _records(path)
    ended = None
    for rec in reversed(records):
        msg = _message(rec)
        if msg is not None and msg.get("stop_reason") == "end_turn":
            ended = _end_turn_epoch(rec)
            break
    return pending_background(records), ended


def last_pi_stop(path: Path) -> tuple[str, str]:
    """Return (entry id, text) of the last pi assistant message that ended its turn."""
    if not path.exists():
        return "", ""
    for rec in reversed(_records(path)):
        msg = rec.get("message")
        if (
            rec.get("type") == "message"
            and isinstance(msg, dict)
            and msg.get("role") == "assistant"
            and msg.get("stopReason") == "stop"
        ):
            return str(rec.get("id", "")), _text_of(msg).strip()
    return "", ""


def last_reply(session: dict[str, object], root: Path | None = None) -> tuple[str, str]:
    path = transcript_path(session, root)
    if path is None:
        return "", ""
    return last_pi_stop(path) if is_pi(session) else last_end_turn(path)


# --------------------------------------------------------------------------- #
# agent-manager                                                                #
# --------------------------------------------------------------------------- #


def event_for(session: dict[str, object], root: Path | None = None) -> Event:
    name = str(session.get("name") or session.get("id"))
    status = str(session.get("status", ""))
    _, text = last_reply(session, root)
    state, task_id = classify(text)
    if not is_live(session) and state != "done":
        state = "dead"
    elif status == "waiting":
        # A pending prompt outranks whatever the previous final message said.
        state, text = "idle", f"waiting for input\n{text}"
    return Event(session=name, task_id=task_id, state=state, summary=summarize(text))


def reread_session(session_id: str, gap: float) -> tuple[str, dict[str, object] | None]:
    """Look a session up again: ("found", s), ("missing", None) or ("unknown", None).

    Missing needs two consecutive readable, non-empty lists without it, `gap`
    apart. A failed, unreadable or empty read never proves anything: it resets
    that count and is retried, then the answer is unknown.
    """
    misses = 0
    for attempt in range(REREAD_TRIES):
        if attempt:
            time.sleep(gap)
        known = list_sessions()
        if not known:
            misses = 0
            continue
        found = find_session(session_id, known)
        if found is not None:
            return "found", found
        misses += 1
        if misses == 2:
            return "missing", None
    return "unknown", None


def session_alive(session_id: str, gap: float = 5.0) -> bool:
    """False only when the manager shows the session dead or gone."""
    state, found = reread_session(session_id, gap)
    if state == "found" and found is not None:
        return is_live(found)
    return state == "unknown"


def codex_busy(session: dict[str, object]) -> bool:
    """True while a codex session's own pane tail shows its working status line.

    Codex writes no transcript zen-await reads; an unreadable pane is not busy.
    """
    if session.get("tool") != "codex":
        return False
    code, out = _sessions.agent_manager("read", str(session["id"]), "--json")
    if code != 0:
        return False
    try:
        data = json.loads(out)
    except json.JSONDecodeError:
        return False
    pane = data.get("output") if isinstance(data, dict) else None
    if not isinstance(pane, str):
        return False
    tail = [line for line in pane.splitlines() if line.strip()][-PANE_TAIL:]
    return any(CODEX_BUSY_RE.match(line) for line in tail)


def fmt_duration(seconds: float) -> str:
    return f"{seconds / 60:g}m" if seconds >= 60 else f"{seconds:g}s"


def _spawn_wait(session_id: str) -> subprocess.Popen[str]:
    return subprocess.Popen(
        ["agent-manager", "wait", session_id, "--timeout", WAIT_SLICE, "--json"],
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )


def await_sessions(
    sessions: list[dict[str, object]],
    timeout: float,
    new_only: bool = False,
    root: Path | None = None,
    poll: float = 1.0,
    bg_grace: float = parse_duration(BG_GRACE),
) -> Event:
    """Block until one watched session stops with a (new) event."""
    deadline = time.monotonic() + timeout
    seen: dict[str, str] = {}
    silent: dict[str, float] = {}
    # Turn end per (session, reply uuid) when the transcript has no timestamp.
    first_pending: dict[tuple[str, str], float] = {}
    if new_only:
        for s in sessions:
            seen[str(s["id"])] = last_reply(s, root)[0]

    procs: dict[str, subprocess.Popen[str]] = {}
    try:
        while time.monotonic() < deadline:
            for s in sessions:
                sid = str(s["id"])
                if sid not in procs:
                    procs[sid] = _spawn_wait(sid)
            for s in sessions:
                sid = str(s["id"])
                proc = procs[sid]
                if proc.poll() is None:
                    continue
                out, err = proc.communicate()
                del procs[sid]
                if not out.strip().startswith("{"):
                    # Archived or deleted sessions get a refusal, not a JSON result;
                    # a manager hiccup also lands here, so confirm before calling it.
                    if session_alive(sid, poll * 5):
                        time.sleep(poll * 5)
                        continue
                    return Event(
                        session=str(s.get("name") or sid),
                        task_id=None,
                        state="dead",
                        summary=summarize(err),
                    )
                result = json.loads(out)
                if not isinstance(result, dict) or not result.get("reached"):
                    continue
                current = result.get("session")
                if not isinstance(current, dict):
                    # The startup snapshot cannot tell dead from idle.
                    state, found = reread_session(sid, poll * 5)
                    if state == "unknown":
                        continue
                    current = found if found is not None else {**s, "running": False}
                uuid = last_reply(current, root)[0]
                stale = is_live(current) and current.get("status") != "waiting"
                if new_only and stale and uuid == seen.get(sid, ""):
                    time.sleep(poll * 5)
                    continue
                if stale and codex_busy(current):
                    silent.pop(sid, None)
                    time.sleep(poll * 5)
                    continue
                if stale and not uuid:
                    first_silent = silent.setdefault(sid, time.monotonic())
                    if time.monotonic() - first_silent < STARTUP_GRACE:
                        time.sleep(poll * 5)
                        continue
                    return Event(
                        session=str(current.get("name") or sid),
                        task_id=None,
                        state="idle",
                        summary=f"no reply yet after {fmt_duration(STARTUP_GRACE)}",
                    )
                event = event_for(current, root)
                pending, ended = pending_runs(current, root) if stale else ([], None)
                if event.state == "idle" and pending:
                    if ended is None:
                        ended = first_pending.setdefault((sid, uuid), time.time())
                    if time.time() - ended < bg_grace:
                        time.sleep(poll * 5)
                        continue
                    event.summary = summarize(
                        f"{event.summary}\nbackground run {', '.join(pending)}"
                        f" still pending after {fmt_duration(bg_grace)}"
                    )
                return event
            time.sleep(poll)
    finally:
        for proc in procs.values():
            proc.kill()
    names = ", ".join(str(s.get("name") or s.get("id")) for s in sessions)
    return Event(session=names, task_id=None, state="timeout", summary="")


# --------------------------------------------------------------------------- #
# CLI                                                                          #
# --------------------------------------------------------------------------- #


def emit(event: Event, as_json: bool) -> None:
    if as_json:
        print(json.dumps(asdict(event)))
        return
    last = event.summary.splitlines()[-1] if event.summary else ""
    task = f"#{event.task_id}" if event.task_id else "-"
    print(f"{event.session} · {event.state} · {task} · {last}".rstrip(" ·"))


app = typer.Typer(add_completion=False, help=__doc__)


@app.command()
def main(
    sessions: Annotated[
        list[str], typer.Argument(help="Session ids or names to watch.")
    ],
    timeout: str = typer.Option("4h", "--timeout", help="Give up after this long."),
    bg_grace: str = typer.Option(
        BG_GRACE, "--bg-grace", help="Pending background run counts as working."
    ),
    new: bool = typer.Option(
        False, "--new", help="Ignore a final message already there."
    ),
    summary: bool = typer.Option(False, "--summary", help="Classify now, no wait."),
    as_json: bool = typer.Option(False, "--json", help="JSON output."),
) -> None:
    """Wait for a session to stop; exit 0 done, 10 escalation, 11 idle, 20 dead, 124 timeout."""
    known = list_sessions()
    if known is None:
        print("zen-await: agent-manager sessions failed", file=sys.stderr)
        raise typer.Exit(EXIT_USAGE)
    watched: list[dict[str, object]] = []
    for key in sessions:
        found = find_session(key, known)
        if found is None:
            print(f"zen-await: unknown session {key!r}", file=sys.stderr)
            raise typer.Exit(EXIT_USAGE)
        watched.append(found)

    if summary:
        events = [event_for(s) for s in watched]
        for event in events:
            emit(event, as_json)
        worst = max(events, key=lambda e: SEVERITY[e.state])
        raise typer.Exit(worst.exit_code)
    event = await_sessions(
        watched,
        parse_duration(timeout),
        new_only=new,
        bg_grace=parse_duration(bg_grace),
    )
    emit(event, as_json)
    raise typer.Exit(event.exit_code)


if __name__ == "__main__":
    app()
