#!/usr/bin/env python3
#
# zen-report — scheduled routines (work reports, weekly survey, board sweep), run
# by a launchd agent (launchd/) so they survive chief and reboots.
#
#   zen-report tick                 deliver every due job (launchd runs this)
#   zen-report status [--json]      per job: next slot, last slot handled, result
#   zen-report run <job> [--force]  deliver one job now (refuses a handled slot
#                                   without --force; --force refuses while
#                                   today's routine session is live)
#   zen-report at <when> [--to <session>] [--expires <dur>] [--key <name>]
#                        [--json] "<prompt>"
#                                   one-shot message to a session (default: the
#                                   caller's own, else chief); prints its id
#   zen-report list [--all] [--json]   pending one-shots (--all: last 14 days)
#   zen-report cancel <id> [--json]    cancel a pending one-shot
#
# One-shots (~/.cache/zen/report/once.json, 0600) replace session-only crons:
# <when> is `YYYY-MM-DD HH:MM`, `YYYY-MM-DDTHH:MM`, `HH:MM` (today) or `+<dur>`
# (90s, 30m, 4h, 1h30m, 2d), local time, at most 60 days ahead. `tick` sends
# `[zen-report] once <id> ...` with `agent-manager send` once due, however late
# (`late by` from 10 min); `--expires` counts from the due time, after which the
# job is `missed` with a banner. `--key` re-arms: it replaces the pending job
# with that key and target. The target is resolved when it fires: the stored
# id if live, else the one live session with the stored name. Unresolved for
# 1 h, a job goes to chief with the reason (recorded `fallback: chief`). A
# send that fails to a resolved target only retries.
#
# Schedule: zen.json `report.jobs` (id, at, weekday?, window_until, prompt,
# spawn?), deep-merged with ~/.config/zen/config.json. A slot is due from its
# time until window_until (`next-week`: the following week's slot). Only the
# latest due daily job runs; one superseded by a later slot is recorded `stale`,
# one whose window closed undelivered `missed` (and announced once with a banner).
# Delivery spawns a routine session `<job>-<MMDD>` (`zen-route spawn normal`, group
# `me`, env role-worker, saved prompt `routine`; spawn.group/
# directory per job) and, with spawn.note, issues it a one-use
# `zen-inbox note-grant`. Legacy spawn.model/effort are ignored with a warning.
# A live session of that name already there counts as sent. A failed spawn
# (a timed-out one only retries), or `spawn: false`, delivers
# `zen-chief "[zen-report] <job> <slot>: <prompt>"` instead. A slot is `sent`
# only with a session or message id, otherwise it is retried next tick.
#
# State and logs: ~/.cache/zen/report/. ZEN_REPORT_NOW (ISO local time) pins the
# clock, tests only. An idle tick (nothing due) takes no lock.
# Exit: 0 ok (nothing due included), 1 a delivery failed or the lock timed out,
# 2 usage or config error.

from __future__ import annotations

import argparse
import importlib.util
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from dataclasses import asdict, dataclass, fields
from datetime import datetime, time, timedelta
from pathlib import Path

HERE = Path(__file__).resolve().parent
# First argument of the run under the lock, then where its result line goes. Not
# an environment variable: that would reach every session this starts.
LOCKED_ARG = "--locked-result"
result_file = ""
WEEKDAYS = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"]
LOG_CAP = 1_000_000
HANDLED = ("sent", "stale", "missed")
SLOT_FMT = "%Y-%m-%dT%H:%M"


ONCE_KEEP = timedelta(days=14)
ONCE_AHEAD = timedelta(days=60)
LATE_NOTE = timedelta(minutes=10)
FALLBACK_AFTER = timedelta(hours=1)
GRANT_MAX = timedelta(hours=12)
GRANT_MIN = timedelta(hours=1)
PROMPT_CAP = 4000
SPAWN_TIMEOUT = "agent-manager spawn timed out"
DUR_RE = re.compile(r"(?:\d+[dhms])+")
FINISHED = ("sent", "missed", "cancelled")
SENDER = "zen-report"
CHIEF = "chief"


def _load_sessions():
    path = HERE / "lib" / "sessions.py"
    spec = importlib.util.spec_from_file_location("zen_sessions", path)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules["zen_sessions"] = module
    spec.loader.exec_module(module)
    return module


_sessions = _load_sessions()


class ConfigError(Exception):
    pass


@dataclass(frozen=True)
class Spawn:
    group: str = "me"
    directory: str = ""
    note: bool = False
    legacy: tuple[str, ...] = ()


@dataclass(frozen=True)
class Job:
    id: str
    at: time
    weekday: int | None
    until: time | None  # None = next-week
    prompt: str
    spawn: Spawn | None = Spawn()  # None = chief delivery


def cache_dir() -> Path:
    return Path.home() / ".cache" / "zen" / "report"


def now() -> datetime:
    pinned = os.environ.get("ZEN_REPORT_NOW")
    if pinned:
        return datetime.fromisoformat(pinned).replace(tzinfo=None)
    return datetime.now().replace(microsecond=0)


def _merge(a: dict[str, object], b: dict[str, object]) -> dict[str, object]:
    out = dict(a)
    for k, v in b.items():
        cur = out.get(k)
        out[k] = _merge(cur, v) if isinstance(cur, dict) and isinstance(v, dict) else v
    return out


def _read_json(path: Path) -> dict[str, object]:
    if not path.is_file():
        return {}
    try:
        data = json.loads(path.read_text())
    except (OSError, json.JSONDecodeError) as e:
        raise ConfigError(f"{path}: {e}") from None
    if not isinstance(data, dict):
        raise ConfigError(f"{path}: not a JSON object")
    return data


def _hhmm(value: object, what: str) -> time:
    try:
        if isinstance(value, str):
            t = time.fromisoformat(value)
            if t.tzinfo is None:
                return t
    except ValueError:
        pass
    raise ConfigError(f"{what}: expected HH:MM, got {value!r}")


def _spawn(value: object, jid: str) -> Spawn | None:
    if value is None:
        return Spawn()
    if value is False:
        return None
    if not isinstance(value, dict):
        raise ConfigError(f"{jid}.spawn: expected an object or false")
    known = {"group", "directory", "note"}
    legacy = tuple(key for key in ("model", "effort") if key in value)
    for key, v in value.items():
        if key in legacy:
            continue
        if key not in known:
            raise ConfigError(f"{jid}.spawn: unknown key {key!r}")
        want = bool if key == "note" else str
        if not isinstance(v, want):
            raise ConfigError(f"{jid}.spawn.{key}: expected {want.__name__}")
    out = Spawn(
        group=value.get("group", "me"),
        directory=value.get("directory", ""),
        note=value.get("note", False),
        legacy=legacy,
    )
    if not out.group:
        raise ConfigError(f"{jid}.spawn.group: must not be empty")
    return out


def load_jobs() -> list[Job]:
    xdg = os.environ.get("XDG_CONFIG_HOME") or str(Path.home() / ".config")
    cfg = _merge(
        _read_json(HERE.parent / "zen.json"),
        _read_json(Path(xdg) / "zen" / "config.json"),
    )
    report = cfg.get("report")
    raw = report.get("jobs") if isinstance(report, dict) else None
    if not isinstance(raw, list) or not raw:
        raise ConfigError("zen.json: report.jobs is missing or empty")
    jobs: list[Job] = []
    for item in raw:
        if not isinstance(item, dict):
            raise ConfigError("report.jobs: each job must be an object")
        jid, prompt = item.get("id"), item.get("prompt")
        if (
            not isinstance(jid, str)
            or not jid
            or not isinstance(prompt, str)
            or not prompt
        ):
            raise ConfigError("report.jobs: each job needs a string id and prompt")
        wd = item.get("weekday")
        if wd is not None and wd not in WEEKDAYS:
            raise ConfigError(f"{jid}: weekday must be one of {', '.join(WEEKDAYS)}")
        until_raw = item.get("window_until")
        if until_raw == "next-week":
            until = None
        else:
            until = _hhmm(until_raw, f"{jid}.window_until")
        jobs.append(
            Job(
                jid,
                _hhmm(item.get("at"), f"{jid}.at"),
                WEEKDAYS.index(wd) if isinstance(wd, str) else None,
                until,
                prompt,
                _spawn(item.get("spawn"), jid),
            )
        )
    return jobs


def latest_slot(job: Job, at: datetime) -> datetime:
    """The newest slot at or before `at`."""
    for back in range(8):
        day = (at - timedelta(days=back)).date()
        if job.weekday is not None and day.weekday() != job.weekday:
            continue
        slot = datetime.combine(day, job.at)
        if slot <= at:
            return slot
    raise ConfigError(f"{job.id}: no slot found")


def next_slot(job: Job, at: datetime) -> datetime:
    for ahead in range(8):
        day = (at + timedelta(days=ahead)).date()
        if job.weekday is not None and day.weekday() != job.weekday:
            continue
        slot = datetime.combine(day, job.at)
        if slot > at:
            return slot
    raise ConfigError(f"{job.id}: no slot found")


def window_end(job: Job, slot: datetime) -> datetime:
    if job.until is None:
        return slot + timedelta(days=7)
    end = datetime.combine(slot.date(), job.until)
    return end if end > slot else end + timedelta(days=1)


def iso(slot: datetime) -> str:
    return slot.strftime(SLOT_FMT)


def load_state(path: Path) -> dict[str, dict[str, object]]:
    try:
        data = json.loads(path.read_text())
    except (OSError, json.JSONDecodeError):
        return {}
    if not isinstance(data, dict):
        return {}
    return {k: v for k, v in data.items() if isinstance(k, str) and isinstance(v, dict)}


def save_state(path: Path, state: dict[str, dict[str, object]]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp = tempfile.mkstemp(dir=path.parent, prefix=".state-")
    with os.fdopen(fd, "w") as f:
        json.dump(state, f, indent=2)
        f.write("\n")
    os.replace(tmp, path)


def cap_file(path: Path) -> None:
    """Keep only the last half of a log over the cap, in place (launchd appends)."""
    try:
        if path.stat().st_size <= LOG_CAP:
            return
        with open(path, "r+b") as f:
            f.seek(-(LOG_CAP // 2), os.SEEK_END)
            tail = f.read()
            nl = tail.find(b"\n")
            tail = tail[nl + 1 :] if nl >= 0 else tail
            f.seek(0)
            f.write(tail)
            f.truncate()
    except OSError:
        pass


def log(line: str) -> None:
    path = cache_dir() / "report.log"
    path.parent.mkdir(parents=True, exist_ok=True)
    with open(path, "a") as f:
        f.write(f"{iso_sec(now())} {line}\n")
    cap_file(path)


def iso_sec(d: datetime) -> str:
    return d.strftime("%Y-%m-%dT%H:%M:%S")


def banner(job: str, slot: str) -> None:
    title, msg = "zen-report", f"{job} {slot} missed: window closed undelivered"
    if shutil.which("terminal-notifier"):
        cmd = ["terminal-notifier", "-title", title, "-message", msg]
    elif shutil.which("osascript"):
        script = f'display notification "{msg}" with title "{title}"'
        cmd = ["osascript", "-e", script]
    else:
        return
    try:
        subprocess.run(cmd, capture_output=True, check=False, timeout=30)
    except (OSError, subprocess.TimeoutExpired):
        pass


def deliver(job: Job, slot: datetime) -> tuple[str | None, str]:
    """(chief message id, failure reason)."""
    message = f"[zen-report] {job.id} {iso(slot)}: {job.prompt}"
    try:
        r = subprocess.run(
            ["zen-chief", message, "--json"],
            capture_output=True,
            text=True,
            check=False,
            timeout=120,
        )
    except FileNotFoundError:
        return None, "zen-chief not found"
    except subprocess.TimeoutExpired:
        return None, "zen-chief timed out"
    if r.returncode != 0:
        why = (r.stderr or r.stdout).strip().splitlines()
        return None, why[0] if why else f"zen-chief exited {r.returncode}"
    try:
        data = json.loads(r.stdout)
    except json.JSONDecodeError:
        data = None
    mid = data.get("id") if isinstance(data, dict) else None
    if mid is None or mid == "":
        return None, "zen-chief printed no message id"
    return str(mid), ""


def session_label(job: Job, slot: datetime) -> str:
    return f"{job.id}-{slot.strftime('%m%d')}"


def routine_prompt(job: Job, slot: datetime) -> str:
    late = now() - slot
    note = f" (late by {fmt_dur(late - timedelta(seconds=late.seconds % 60))})"
    return (
        f"[zen-report] {job.id} {iso(slot)}{note if late >= LATE_NOTE else ''}: "
        f"{job.prompt}"
    )


def spawn_session(job: Job, slot: datetime, sp: Spawn) -> tuple[str, str]:
    """(session id, failure reason): spawn the slot's routine session."""
    cmd = [
        "zen-route", "spawn", "normal",
        "--name", session_label(job, slot),
        "--group", sp.group,
        "--env", "role-worker",
        "--saved", "routine",
    ]  # fmt: skip
    if sp.directory:
        cmd += ["--directory", sp.directory]
    cmd += ["--prompt", routine_prompt(job, slot), "--json"]
    try:
        # Outside a session, spawn defaults to our cwd, which is / under launchd.
        r = subprocess.run(
            cmd,
            capture_output=True,
            text=True,
            check=False,
            timeout=120,
            cwd=Path.home(),
        )
    except FileNotFoundError:
        return "", "zen-route or agent-manager not found"
    except subprocess.TimeoutExpired:
        return "", SPAWN_TIMEOUT
    if r.returncode != 0:
        why = (r.stderr or r.stdout).strip().splitlines()
        return "", why[0] if why else f"agent-manager spawn exited {r.returncode}"
    try:
        data = json.loads(r.stdout)
    except json.JSONDecodeError:
        data = None
    sid = _spawned_id(data)
    return (sid, "") if sid else ("", "agent-manager spawn printed no session id")


def _spawned_id(data: object) -> str:
    """The session id in spawn's --json: top-level, or under `session`."""
    if not isinstance(data, dict):
        return ""
    inner = data.get("session")
    for source in (data, inner if isinstance(inner, dict) else {}):
        for key in ("session_id", "id"):
            value = source.get(key)
            if isinstance(value, str) and value:
                return value
    return ""


def grant_note(job: Job, slot: datetime, sid: str) -> None:
    """Issue the session its one-use note grant; a failure only logs."""
    ttl = max(min(window_end(job, slot) - now(), GRANT_MAX), GRANT_MIN)
    secs = int(ttl.total_seconds())
    try:
        r = subprocess.run(
            ["zen-inbox", "note-grant", sid, "--expires", f"{secs}s"],
            capture_output=True,
            text=True,
            check=False,
            timeout=60,
        )
    except (OSError, subprocess.TimeoutExpired) as e:
        log(f"{job.id} {iso(slot)} note-grant failed: {e}")
        return
    if r.returncode != 0:
        why = (r.stderr or r.stdout).strip().splitlines()
        log(
            f"{job.id} {iso(slot)} note-grant failed: {why[0] if why else r.returncode}"
        )
        return
    log(f"{job.id} {iso(slot)} note-grant {r.stdout.strip()} for {sid}")


def record(
    state: dict[str, dict[str, object]],
    job: str,
    slot: datetime,
    result: str,
    mid: str | None = None,
    reason: str = "",
    via: str = "",
) -> None:
    entry: dict[str, object] = {
        "slot": iso(slot),
        "result": result,
        "at": iso_sec(now()),
    }
    if mid:
        entry["id"] = mid
    if via:
        entry["via"] = via
    if reason:
        entry["reason"] = reason
    state[job] = entry
    if result != "sent":
        detail = result
    elif via == "spawn":
        detail = f"spawned {mid}"
    elif via == "existing":
        detail = f"sent {mid} (live session already there)"
    else:
        detail = f"sent {mid}"
    log(f"{job} {iso(slot)} {detail}" + (f": {reason}" if reason else ""))


def existing_session(name: str) -> tuple[str, str]:
    """(id of a live session with this name, failure reason)."""
    sessions = _sessions.list_sessions()
    if sessions is None:
        return "", "could not list sessions"
    live = [s for s in sessions if s.get("name") == name and _sessions.is_live(s)]
    return (str(live[0].get("id")), "") if live else ("", "")


def attempt(state: dict[str, dict[str, object]], job: Job, slot: datetime) -> bool:
    why = ""
    if job.spawn is not None:
        for key in job.spawn.legacy:
            log(
                f"{job.id} {iso(slot)} warning: spawn.{key} ignored; zen-route picks model and effort"
            )
        sid, why = existing_session(session_label(job, slot))
        via = "existing"
        if not sid and not why:
            sid, why = spawn_session(job, slot, job.spawn)
            via = "spawn"
        if sid:
            record(state, job.id, slot, "sent", sid, via=via)
            if job.spawn.note:
                grant_note(job, slot, sid)
            return True
        if why == SPAWN_TIMEOUT:
            # The session may exist; the next tick finds it instead of also asking chief.
            record(state, job.id, slot, "failed", reason=f"spawn: {why}")
            return False
        log(f"{job.id} {iso(slot)} fallback: chief ({why})")
    mid, reason = deliver(job, slot)
    if mid is None:
        reason = f"spawn: {why}; chief: {reason}" if why else reason
        record(state, job.id, slot, "failed", reason=reason)
        return False
    record(state, job.id, slot, "sent", mid, via="chief" if why else "")
    return True


def due_plan(
    jobs: list[Job], state: dict[str, dict[str, object]], at: datetime
) -> list[tuple[Job, datetime, bool]]:
    """Unhandled slots: job, slot, window open."""
    plan: list[tuple[Job, datetime, bool]] = []
    for job in jobs:
        slot = latest_slot(job, at)
        prev = state.get(job.id, {})
        if prev.get("slot") == iso(slot) and prev.get("result") in HANDLED:
            continue
        plan.append((job, slot, at < window_end(job, slot)))
    return plan


def tick(jobs: list[Job], state_path: Path) -> int:
    at = now()
    state = load_state(state_path)
    plan = due_plan(jobs, state, at)
    newest_daily = max(
        (s for j, s, open_ in plan if open_ and j.weekday is None), default=None
    )
    latest_any = max(
        (latest_slot(j, at) for j in jobs if j.weekday is None), default=None
    )
    failed = False
    for job, slot, open_ in plan:
        prev = state.get(job.id, {})
        was_failed = prev.get("slot") == iso(slot) and prev.get("result") == "failed"
        if (
            job.until is None
            and job.weekday is not None
            and job.id not in state
            and at - slot > timedelta(hours=1)
        ):
            record(state, job.id, slot, "stale", reason="new job")
        elif open_ and job.weekday is None and slot != newest_daily:
            record(state, job.id, slot, "stale", reason="superseded")
        elif open_:
            failed |= not attempt(state, job, slot)
        elif was_failed or (job.id in state and not (latest_any and latest_any > slot)):
            record(state, job.id, slot, "missed")
            banner(job.id, iso(slot))
        else:
            record(state, job.id, slot, "stale", reason="superseded")
        save_state(state_path, state)
    return 1 if failed else 0


def _describe(entry: dict[str, object]) -> str:
    result = str(entry.get("result", "?"))
    if result == "sent" and entry.get("via") in ("spawn", "existing"):
        return f"spawned {entry.get('id', '?')}"
    if result == "sent":
        suffix = " (fallback: chief)" if entry.get("via") == "chief" else ""
        return f"sent {entry.get('id', '?')}{suffix}"
    reason = entry.get("reason")
    return f"{result}: {reason}" if result == "failed" and reason else result


def status(jobs: list[Job], state_path: Path, as_json: bool) -> int:
    at = now()
    state = load_state(state_path)
    rows = []
    for job in jobs:
        if job.spawn is not None:
            for key in job.spawn.legacy:
                print(
                    f"zen-report: {job.id}.spawn.{key} ignored; remove it from ~/.config/zen/config.json",
                    file=sys.stderr,
                )
        e = state.get(job.id, {})
        rows.append(
            {
                "job": job.id,
                "next": iso(next_slot(job, at)),
                "last_slot": e.get("slot"),
                "result": _describe(e) if e else None,
                "at": e.get("at"),
            }
        )
    try:
        once_jobs = load_once(once_path())[1]
    except ConfigError as e:
        print(f"zen-report: {e}", file=sys.stderr)
        once_jobs = []
    pending = sorted(
        (j for j in once_jobs if j.status == "pending"),
        key=lambda j: (j.due, int(j.id[1:])),
    )
    nxt = pending[0] if pending else None
    if as_json:
        once = {
            "pending": len(pending),
            "next": {"id": nxt.id, "due": nxt.due, "to": nxt.to_name} if nxt else None,
        }
        print(json.dumps([*rows, {"job": "once", "once": once}], indent=2))
        return 0
    for r in rows:
        print(
            f"{r['job']:<10} next {r['next']}  last {r['last_slot'] or '-'}  "
            f"{r['result'] or '-'}  {r['at'] or ''}".rstrip()
        )
    if nxt:
        print(f"once: {len(pending)} pending, next {pretty(nxt.due)} -> {nxt.to_name}")
    else:
        print("once: none")
    return 0


def run_one(jobs: list[Job], state_path: Path, job_id: str, force: bool) -> int:
    job = next((j for j in jobs if j.id == job_id), None)
    if job is None:
        print(f"zen-report: unknown job {job_id!r}", file=sys.stderr)
        return 2
    slot = latest_slot(job, now())
    state = load_state(state_path)
    prev = state.get(job.id, {})
    if not force and prev.get("slot") == iso(slot) and prev.get("result") in HANDLED:
        print(
            f"zen-report: {job.id} {iso(slot)} already {prev['result']} (--force)",
            file=sys.stderr,
        )
        return 1
    if force and job.spawn is not None:
        sid, _ = existing_session(session_label(job, slot))
        if sid:
            print(
                f"zen-report: {job.id} refused: live session {sid} already runs today's slot",
                file=sys.stderr,
            )
            return 1
    ok = attempt(state, job, slot)
    save_state(state_path, state)
    return 0 if ok else 1


@dataclass
class Once:
    id: str
    due: str
    to_id: str
    to_name: str
    creator: str
    creator_id: str
    created: str
    prompt: str
    key: str = ""
    expires: int = 0  # seconds after due; 0 = never
    status: str = "pending"
    finished: str = ""
    mid: str = ""
    fallback: str = ""
    reason: str = ""
    unresolved_since: str = ""

    @property
    def due_at(self) -> datetime:
        return datetime.strptime(self.due, SLOT_FMT)


def once_path() -> Path:
    return cache_dir() / "once.json"


def load_once(path: Path) -> tuple[int, list[Once]]:
    """(next id number, jobs). A corrupt file is an error, never overwritten."""
    if not path.is_file():
        return 1, []
    try:
        data = json.loads(path.read_text())
        names = {f.name for f in fields(Once)}
        jobs = [
            Once(**{k: v for k, v in j.items() if k in names}) for j in data["jobs"]
        ]
        nxt = int(data["next"])
    except (OSError, ValueError, KeyError, TypeError, AttributeError):
        raise ConfigError(f"{path}: unreadable, fix or remove it") from None
    nums = [int(j.id[1:]) for j in jobs if j.id[1:].isdigit()]
    return max([nxt, *[n + 1 for n in nums]]), jobs


def save_once(path: Path, nxt: int, jobs: list[Once]) -> None:
    cutoff = iso_sec(now() - ONCE_KEEP)
    kept = [j for j in jobs if j.status == "pending" or j.finished >= cutoff]
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp = tempfile.mkstemp(dir=path.parent, prefix=".once-")
    with os.fdopen(fd, "w") as f:
        json.dump({"next": nxt, "jobs": [asdict(j) for j in kept]}, f, indent=2)
        f.write("\n")
    os.replace(tmp, path)


def parse_dur(text: str) -> timedelta:
    if not DUR_RE.fullmatch(text):
        raise ConfigError(f"bad duration {text!r} (like 90s, 30m, 4h, 1h30m, 2d)")
    unit = {"d": 86400, "h": 3600, "m": 60, "s": 1}
    secs = sum(int(n) * unit[u] for n, u in re.findall(r"(\d+)([dhms])", text))
    if secs <= 0:
        raise ConfigError(f"duration {text!r} is zero")
    return timedelta(seconds=secs)


def fmt_dur(delta: timedelta) -> str:
    secs = int(delta.total_seconds())
    parts = []
    for size, unit in ((86400, "d"), (3600, "h"), (60, "m"), (1, "s")):
        n, secs = divmod(secs, size)
        if n:
            parts.append(f"{n}{unit}")
    return "".join(parts) or "0s"


def parse_when(text: str, at: datetime) -> datetime:
    floor = at.replace(second=0)
    if text.startswith("+"):
        due = (at + parse_dur(text[1:])).replace(second=0)
    elif re.fullmatch(r"\d{1,2}:\d{2}", text):
        try:
            t = time.fromisoformat(text.zfill(5))
        except ValueError:
            raise ConfigError(f"bad time {text!r}") from None
        due = datetime.combine(at.date(), t)
        if due < floor:
            raise ConfigError(f"{text} is already past today; give the date")
    else:
        for fmt in ("%Y-%m-%d %H:%M", "%Y-%m-%dT%H:%M"):
            try:
                due = datetime.strptime(text, fmt)
                break
            except ValueError:
                continue
        else:
            raise ConfigError(f"bad time {text!r} (YYYY-MM-DD HH:MM, HH:MM or +<dur>)")
    if due < floor:
        raise ConfigError(f"{text} is in the past")
    if due > at + ONCE_AHEAD:
        raise ConfigError(f"{text} is more than 60 days ahead")
    return due


def live_named(name: str, sessions: list[dict[str, object]]) -> tuple[str, str]:
    """(id, reason): the one live session with this name."""
    live = [s for s in sessions if s.get("name") == name and _sessions.is_live(s)]
    if len(live) == 1:
        return str(live[0].get("id")), ""
    if not live:
        return "", f"no live session named {name!r}"
    return "", f"{len(live)} live sessions named {name!r}"


def resolve_target(
    to_id: str, to_name: str, sessions: list[dict[str, object]] | None
) -> tuple[str, str]:
    """(session id, reason): the stored id if live, else the one live name."""
    if sessions is None:
        return "", "could not list sessions (agent-manager failed)"
    if any(s.get("id") == to_id and _sessions.is_live(s) for s in sessions):
        return to_id, ""
    return live_named(to_name, sessions)


def session_name(sid: str, sessions: list[dict[str, object]]) -> str:
    for s in sessions:
        if s.get("id") == sid and isinstance(s.get("name"), str):
            return str(s["name"])
    return sid


def pretty(iso_minute: str) -> str:
    return iso_minute.replace("T", " ")


def add_once(args: argparse.Namespace) -> int:
    at = now()
    prompt = args.prompt.strip()
    if not prompt:
        raise ConfigError("empty prompt")
    if len(prompt.encode()) > PROMPT_CAP:
        raise ConfigError(f"prompt over {PROMPT_CAP} bytes")
    due = parse_when(args.when, at)
    expires = int(parse_dur(args.expires).total_seconds()) if args.expires else 0
    sessions = _sessions.list_sessions()
    if sessions is None:
        raise ConfigError("could not list sessions (agent-manager failed)")
    me = os.environ.get("AGENT_MANAGER_SESSION_ID", "")
    want = args.to or me or CHIEF
    by_id = next(
        (s for s in sessions if s.get("id") == want and _sessions.is_live(s)), None
    )
    if by_id is not None:
        to_id, to_name = want, session_name(want, sessions)
    else:
        to_id, why = live_named(want, sessions)
        if not to_id:
            raise ConfigError(f"--to {want}: {why}")
        to_name = want
    path = once_path()
    nxt, jobs = load_once(path)
    pending = [j for j in jobs if j.status == "pending"]
    creator = session_name(me, sessions) if me else "user"
    due_s = iso(due)
    same = next(
        (
            j
            for j in pending
            if j.to_id == to_id and j.due == due_s and j.prompt == prompt
        ),
        None,
    )
    keyed = (
        next((j for j in pending if j.key == args.key and j.to_id == to_id), None)
        if args.key
        else None
    )
    if same is not None:
        job = same
    elif keyed is not None:
        job = keyed
        job.due, job.prompt, job.expires = due_s, prompt, expires
        job.to_name, job.creator, job.creator_id = to_name, creator, me
        job.created, job.reason, job.unresolved_since = iso(at), "", ""
        log(f"once {job.id} re-armed due {pretty(due_s)} to {to_name}")
    else:
        job = Once(
            f"o{nxt}", due_s, to_id, to_name, creator, me, iso(at), prompt,
            args.key or "", expires,
        )  # fmt: skip
        nxt += 1
        jobs.append(job)
        log(f"once {job.id} added due {pretty(due_s)} to {to_name}")
    save_once(path, nxt, jobs)
    if not launchd_installed():
        print(
            "zen-report: warning: no launchd agent installed, nothing will "
            "fire this job (run launchd/link on the Mac)",
            file=sys.stderr,
        )
    emit(json.dumps(asdict(job), indent=2) if args.json else job.id)
    return 0


def emit(text: str) -> None:
    """Result line on stdout; under the lock wrapper it goes via a file."""
    if result_file:
        Path(result_file).write_text(text + "\n")
    else:
        print(text)


def launchd_installed() -> bool:
    plist = Path.home() / "Library" / "LaunchAgents" / "local.zen.report.plist"
    return sys.platform == "darwin" and plist.is_file()


def target_label(j: Once) -> str:
    return f"{j.to_name} ({j.to_id})"


def result_of(j: Once) -> str:
    extra = f" fallback {j.fallback}" if j.fallback else ""
    return f"{j.status}{extra}" + (f" {j.mid}" if j.mid else "")


def list_once(show_all: bool, as_json: bool) -> int:
    _, jobs = load_once(once_path())
    cutoff = iso_sec(now() - ONCE_KEEP)
    shown = [
        j for j in jobs if j.status == "pending" or (show_all and j.finished >= cutoff)
    ]
    shown.sort(key=lambda j: (j.due, int(j.id[1:])))
    if as_json:
        print(json.dumps([asdict(j) for j in shown], indent=2))
        return 0
    for j in shown:
        line = (
            f"{j.id:<5} {pretty(j.due)}  {target_label(j)}  by {j.creator}  "
            f"key {j.key or '-'}  "
            f"expires {fmt_dur(timedelta(seconds=j.expires)) if j.expires else '-'}  "
            f"{j.prompt[:60]!r}"
        )
        if j.status != "pending":
            line += f"  [{result_of(j)}]"
        if j.reason:
            line += f"  failed: {j.reason}"
        print(line)
    return 0


def cancel_once(job_id: str, as_json: bool) -> int:
    path = once_path()
    nxt, jobs = load_once(path)
    job = next((j for j in jobs if j.id == job_id), None)
    if job is None:
        raise ConfigError(f"unknown one-shot {job_id!r}")
    if job.status != "pending":
        print(f"zen-report: {job.id} already {result_of(job)}", file=sys.stderr)
        return 1
    job.status, job.finished = "cancelled", iso_sec(now())
    log(f"once {job.id} cancelled")
    save_once(path, nxt, jobs)
    emit(json.dumps(asdict(job), indent=2) if as_json else f"cancelled {job.id}")
    return 0


def once_text(j: Once, at: datetime) -> str:
    late = at - j.due_at
    note = f" (late by {fmt_dur(late - timedelta(seconds=late.seconds % 60))})"
    return (
        f"[zen-report] once {j.id} due {pretty(j.due)}"
        f"{note if late >= LATE_NOTE else ''}, set by {j.creator} at "
        f"{pretty(j.created)}: {j.prompt}"
    )


def deliver_once(
    j: Once, at: datetime, sessions: list[dict[str, object]] | None
) -> bool:
    """Send one due job; update it in place. False when it failed."""
    target, why = resolve_target(j.to_id, j.to_name, sessions)
    text = once_text(j, at)
    to_name = j.to_name
    if target:
        j.unresolved_since = ""
    else:
        j.unresolved_since = j.unresolved_since or iso_sec(at)
        since = datetime.strptime(j.unresolved_since, "%Y-%m-%dT%H:%M:%S")
        if at - since < FALLBACK_AFTER:
            j.reason = why
            log(f"once {j.id} failed: {why}")
            return False
        if sessions is None:
            chief, chief_why = "", why
        else:
            chief, chief_why = live_named(CHIEF, sessions)
        if not chief:
            j.reason = f"{why}; chief: {chief_why}"
            log(f"once {j.id} failed: {j.reason}")
            return False
        target, to_name, j.fallback = chief, CHIEF, CHIEF
        head = f"[zen-report] once {j.id} undeliverable to {target_label(j)}: {why}"
        text = f"{head}\n{text}"
    mid, error = _sessions.send_message(target, text, SENDER)
    if not mid:
        j.reason, j.fallback = error, ""
        log(f"once {j.id} failed: {error}")
        return False
    j.status, j.mid, j.reason, j.finished = "sent", mid, "", iso_sec(at)
    log(
        f"once {j.id} sent {mid} to {to_name}"
        + (f" (fallback: {why})" if j.fallback else "")
    )
    return True


def once_due(jobs: list[Once], at: datetime) -> list[Once]:
    due = [j for j in jobs if j.status == "pending" and j.due_at <= at]
    return sorted(due, key=lambda j: (j.due, int(j.id[1:])))


def tick_once(path: Path) -> int:
    at = now()
    nxt, jobs = load_once(path)
    due = once_due(jobs, at)
    if not due:
        return 0
    sessions: list[dict[str, object]] | None = None
    listed = False
    failed = False
    for j in due:
        if j.expires and at >= j.due_at + timedelta(seconds=j.expires):
            j.status, j.finished = "missed", iso_sec(at)
            log(f"once {j.id} missed: expired undelivered")
            banner(j.id, pretty(j.due))
        else:
            if not listed:
                sessions, listed = _sessions.list_sessions(), True
            failed |= not deliver_once(j, at, sessions)
        save_once(path, nxt, jobs)
    return 1 if failed else 0


def anything_due(jobs: list[Job], state_path: Path) -> bool:
    """Lock-free peek: an unhandled recurring slot or a due one-shot."""
    at = now()
    if due_plan(jobs, load_state(state_path), at):
        return True
    try:
        return bool(once_due(load_once(once_path())[1], at))
    except ConfigError:
        return True  # let the locked run report it; recurring jobs still fire


def locked(argv: list[str]) -> int:
    """Re-run this command under the shared lock so overlapping runs never double-send.

    zen-lock wraps the output in its own log lines, so a command's result
    (`at`, `cancel`) comes back through a file and the lock's output goes to stderr.
    """
    cap_file(cache_dir() / "launchd.log")
    cmd = [
        str(HERE / "lock.sh"),
        "report",
        "--wait",
        "30",
        "--",
        sys.executable,
        str(Path(__file__).resolve()),
    ]
    fd, result = tempfile.mkstemp(prefix="zen-report-out-")
    os.close(fd)
    cmd += [LOCKED_ARG, result, *argv]
    try:
        r = subprocess.run(cmd, check=False, capture_output=True, text=True)
        print(Path(result).read_text(), end="")
    finally:
        os.unlink(result)
    if argv[0] in ("at", "cancel") or (argv[0] == "run" and r.returncode):
        body = r.stdout.splitlines()[:-1]  # drop zen-lock's summary line
        if body:
            print("\n".join(body), file=sys.stderr)
    else:
        print(r.stdout, end="")
    print(r.stderr, end="", file=sys.stderr)
    return 1 if r.returncode == 75 else r.returncode


def main(argv: list[str] | None = None) -> int:
    global result_file
    argv = sys.argv[1:] if argv is None else argv
    # An inherited marker must not skip the lock, nor reach anything started here.
    for name in ("ZEN_REPORT_LOCKED", "ZEN_REPORT_OUT"):
        os.environ.pop(name, None)
    held = argv[:1] == [LOCKED_ARG] and len(argv) > 1
    result_file = argv[1] if held else ""
    argv = argv[2:] if held else argv
    p = argparse.ArgumentParser(
        prog="zen-report", description="Scheduled chief routines."
    )
    sub = p.add_subparsers(dest="cmd", required=True)
    sub.add_parser("tick", help="deliver every due job")
    st = sub.add_parser("status", help="show every job")
    st.add_argument("--json", action="store_true")
    rn = sub.add_parser("run", help="deliver one job now")
    rn.add_argument("job")
    rn.add_argument("--force", action="store_true")
    at_p = sub.add_parser("at", help="add a one-shot message to a session")
    at_p.add_argument("when", help="YYYY-MM-DD HH:MM, HH:MM or +<dur>")
    at_p.add_argument("prompt")
    at_p.add_argument("--to", help="session id or name (default: yours, else chief)")
    at_p.add_argument("--expires", help="miss the job this long after its due time")
    at_p.add_argument("--key", help="replace the pending job with this key")
    at_p.add_argument("--json", action="store_true")
    ls = sub.add_parser("list", help="pending one-shots")
    ls.add_argument("--all", action="store_true")
    ls.add_argument("--json", action="store_true")
    cn = sub.add_parser("cancel", help="cancel a pending one-shot")
    cn.add_argument("id")
    cn.add_argument("--json", action="store_true")
    args = p.parse_args(argv)
    try:
        if args.cmd == "list":
            return list_once(args.all, args.json)
        if args.cmd in ("at", "cancel"):
            if not held:
                return locked(argv)
            if args.cmd == "at":
                return add_once(args)
            return cancel_once(args.id, args.json)
        jobs = load_jobs()
        state_path = cache_dir() / "state.json"
        if args.cmd == "status":
            return status(jobs, state_path, args.json)
        if not held:
            if args.cmd == "tick" and not anything_due(jobs, state_path):
                return 0
            return locked(argv)
        if args.cmd == "run":
            return run_one(jobs, state_path, args.job, args.force)
        return max(tick(jobs, state_path), tick_once(once_path()))
    except (ConfigError, ValueError, TypeError) as e:
        print(f"zen-report: {e}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
