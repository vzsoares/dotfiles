#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# ///
#
# zen-am-prune — delete agent-manager session rows archived long ago.
#
#   zen-am-prune [--days 3]           dry run: print each row it would delete
#                                     and each kept row with its reason
#   zen-am-prune --apply [--days 3]   run `zen-telemetry fill`, then
#                                     `agent-manager delete <id>` per row
#
# A row goes only when it is archived and dead, was archived more than --days
# ago, is not named chief or orchestrator, has no open zen-inbox decision,
# pending answer or note reply, no open delivery_log entry, and every Claude
# session that logged tool calls under it has telemetry meta. The archive time
# is agent-manager's state.db `last_status_at`, read only (the CLI lacks it).
# Apply re-reads `sessions --json` before each delete, skips a row that came
# back, and stops at the first failed delete.
#
# Exit: 0 ok, 1 a read or a delete failed, 2 usage.

from __future__ import annotations

import argparse
import contextlib
import importlib.util
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import time
from collections import Counter
from dataclasses import dataclass
from pathlib import Path

PROTECTED = ("chief", "orchestrator")
PENDING_DELIVERY = ("sending", "failed", "waiting", "held")


def _load_sessions():
    path = Path(__file__).resolve().parent / "lib" / "sessions.py"
    spec = importlib.util.spec_from_file_location("zen_sessions", path)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules["zen_sessions"] = module
    spec.loader.exec_module(module)
    return module


zs = _load_sessions()


class PruneError(Exception):
    pass


def state_db_path() -> Path:
    """$ZEN_AM_STATE_DB, else the state.db of the manager `agent-manager` on
    PATH runs: nanduti's when it links to nanduti, else agent-manager's."""
    if p := os.environ.get("ZEN_AM_STATE_DB"):
        return Path(p)
    if sys.platform == "darwin":
        base = Path.home() / "Library" / "Application Support"
    else:
        base = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config")
    found = shutil.which("agent-manager")
    if not found or Path(found).resolve().name != "nanduti":
        return base / "agent-manager" / "state.db"
    if home := os.environ.get("NANDUTI_HOME"):
        return Path(home) / "state.db"
    return base / "nanduti" / "state.db"


def flow_db_path() -> Path:
    if p := os.environ.get("ZEN_FLOW_DB"):
        return Path(p).expanduser()
    cfg = Path.home() / ".claude" / "second-brain.json"
    try:
        vault = json.loads(cfg.read_text()).get("vault")
    except (OSError, json.JSONDecodeError) as e:
        raise PruneError(f"{cfg}: {e}") from e
    if not isinstance(vault, str) or not vault:
        raise PruneError(f"{cfg}: no vault")
    return Path(vault).expanduser() / "config" / "zen-flow.db"


def read_only(path: Path) -> sqlite3.Connection:
    if not path.is_file():
        raise PruneError(f"no database at {path}")
    return sqlite3.connect(f"file:{path}?mode=ro", uri=True, timeout=5)


def archive_times(path: Path) -> dict[str, float]:
    """Session id -> last status change, in epoch seconds."""
    try:
        with contextlib.closing(read_only(path)) as db:
            rows = db.execute("SELECT id, last_status_at FROM sessions").fetchall()
    except sqlite3.Error as e:
        raise PruneError(f"agent-manager state.db: {e}") from e
    out = {}
    for sid, at in rows:
        # agent-manager stores nanoseconds; tolerate ms and s.
        try:
            at = float(at or 0)
        except ValueError:
            continue
        if not at > 0:
            continue
        out[sid] = at / 1e9 if at > 1e15 else at / 1e3 if at > 1e12 else at
    return out


@dataclass
class FlowHolds:
    inbox: set[str]
    delivery: set[str]
    no_meta: set[str]


def flow_holds(path: Path) -> FlowHolds:
    """am session ids zen-inbox or zen-telemetry still need."""
    marks = ",".join("?" * len(PENDING_DELIVERY))
    try:
        with contextlib.closing(read_only(path)) as db:
            inbox = {
                r[0]
                for r in db.execute(
                    f"SELECT session_id FROM decisions WHERE status IN ('open', 'blocked') OR delivery IN ({marks})",
                    PENDING_DELIVERY,
                )
            }
            inbox |= {
                r[0]
                for r in db.execute(
                    f"SELECT session_id FROM notes WHERE deleted_at = '' AND delivery IN ({marks})",
                    PENDING_DELIVERY,
                )
            }
            delivery = {
                r[0]
                for r in db.execute(
                    "SELECT recipient_id FROM delivery_log WHERE state = 'open'"
                )
            }
            no_meta = {
                r[0]
                for r in db.execute(
                    """SELECT DISTINCT c.am_session FROM tool_calls c
                    LEFT JOIN tool_sessions s ON s.session_id = c.session_id
                    WHERE s.session_id IS NULL AND c.am_session != ''"""
                )
            }
    except sqlite3.Error as e:
        raise PruneError(f"zen-flow.db: {e}") from e
    return FlowHolds(inbox, delivery, no_meta)


def keep_reason(
    s: dict[str, object],
    archived_at: dict[str, float],
    holds: FlowHolds,
    days: float,
    now: float,
) -> str:
    """Why row s stays; "" when it may be deleted."""
    sid = str(s.get("id", ""))
    if not s.get("archived") or s.get("running") or s.get("status") != "dead":
        return "live or unarchived"
    if str(s.get("name", "")).lower() in PROTECTED:
        return f"named {str(s.get('name')).lower()}"
    at = archived_at.get(sid)
    if at is None:
        return "no archive time in state.db"
    if now - at <= days * 86400:
        return f"archived within {days:g} days"
    if sid in holds.inbox:
        return "open zen-inbox decision or pending answer"
    if sid in holds.delivery:
        return "open delivery entry"
    if sid in holds.no_meta:
        return "telemetry meta missing"
    return ""


def read_sessions() -> list[dict[str, object]]:
    rows = zs.list_sessions()
    if rows is None:
        raise PruneError("agent-manager sessions --json failed")
    return rows


def plan(
    days: float, now: float
) -> tuple[list[dict[str, object]], list[tuple[dict[str, object], str]]]:
    rows = read_sessions()
    archived_at = archive_times(state_db_path())
    holds = flow_holds(flow_db_path())
    drop, keep = [], []
    for s in rows:
        reason = keep_reason(s, archived_at, holds, days, now)
        if reason:
            keep.append((s, reason))
        else:
            drop.append(s)
    return drop, keep


def label(s: dict[str, object]) -> str:
    return f"{s.get('id')}  {s.get('name', '')}  [{s.get('group', '')}]"


def summary(drop: list, keep: list, verb: str) -> str:
    counts = Counter(r for _, r in keep)
    parts = ", ".join(f"{n} {r}" for r, n in counts.most_common())
    return f"{verb} {len(drop)}; kept {len(keep)}" + (f" ({parts})" if parts else "")


def fill_telemetry() -> None:
    try:
        r = subprocess.run(
            ["zen-telemetry", "fill"], capture_output=True, text=True, check=False
        )
    except FileNotFoundError as e:
        raise PruneError("zen-telemetry not found") from e
    if r.returncode != 0:
        raise PruneError(f"zen-telemetry fill failed: {(r.stderr or r.stdout).strip()}")
    print(r.stdout.strip())


def apply(days: float, now: float) -> int:
    fill_telemetry()
    drop, keep = plan(days, now)
    for s, reason in keep:
        print(f"keep    {label(s)}  ({reason})")
    deleted: list[dict[str, object]] = []
    for s in drop:
        sid = str(s["id"])
        # Agents archive, restore and revive meanwhile: judge the row again.
        fresh = next((r for r in read_sessions() if r.get("id") == sid), None)
        if fresh is None:
            print(f"gone    {label(s)}")
            continue
        holds = flow_holds(flow_db_path())
        reason = keep_reason(
            fresh, archive_times(state_db_path()), holds, days, time.time()
        )
        if reason:
            print(f"skip    {label(fresh)}  ({reason})")
            keep.append((fresh, reason))
            continue
        try:
            r = subprocess.run(
                ["agent-manager", "delete", sid],
                capture_output=True,
                text=True,
                check=False,
            )
            if r.returncode != 0 and f"session {sid} does not exist" in (
                r.stderr + r.stdout
            ):
                print(f"gone    {label(s)}")
                continue
            err = (
                ""
                if r.returncode == 0
                else (r.stderr or r.stdout).strip() or f"exit {r.returncode}"
            )
        except FileNotFoundError:
            err = "agent-manager not found"
        if err:
            print(f"failed  {label(s)}: {err}", file=sys.stderr)
            print(summary(deleted, keep, "deleted"))
            return 1
        deleted.append(s)
        print(f"deleted {label(s)}")
    print(summary(deleted, keep, "deleted"))
    return 0


def dry_run(days: float, now: float) -> int:
    drop, keep = plan(days, now)
    for s in drop:
        print(f"delete  {label(s)}")
    for s, reason in keep:
        print(f"keep    {label(s)}  ({reason})")
    print(summary(drop, keep, "would delete"))
    print("dry run: nothing deleted; --apply deletes")
    return 0


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(
        prog="zen-am-prune",
        description="Delete agent-manager rows archived more than --days ago (dry run by default).",
    )
    ap.add_argument(
        "--days",
        type=float,
        default=3,
        help="keep rows archived within N days (default 3)",
    )
    ap.add_argument("--apply", action="store_true", help="delete; default is a dry run")
    args = ap.parse_args(argv)
    if not args.days >= 0:
        ap.error("--days must be >= 0")
    try:
        return (
            apply(args.days, time.time())
            if args.apply
            else dry_run(args.days, time.time())
        )
    except (PruneError, OSError) as e:
        print(f"zen-am-prune: {e}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
