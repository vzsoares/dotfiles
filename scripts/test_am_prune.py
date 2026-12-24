#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = [
#     "pytest>=8.0",
# ]
# ///
"""Tests for scripts/am_prune.py, with agent-manager and zen-telemetry stubbed on PATH.

Run with:  uv run scripts/test_am_prune.py
"""

from __future__ import annotations

import importlib.util
import json
import os
import sqlite3
import stat
import subprocess
import sys
import time
from pathlib import Path

import pytest

SCRIPT = Path(__file__).parent / "am_prune.py"
DAY = 86400
NOW = time.time()

AM_STUB = """#!/usr/bin/env python3
import json, os, sys
d = os.environ["FAKE_DIR"]
args = sys.argv[1:]
with open(os.path.join(d, "am-calls"), "a") as f:
    f.write(json.dumps(args) + "\\n")
path = os.path.join(d, "sessions.json")
rows = json.load(open(path))
if args[0] == "sessions":
    if os.path.exists(os.path.join(d, "sessions-fail")):
        sys.exit(1)
    n = sum(1 for l in open(os.path.join(d, "am-calls")) if json.loads(l)[0] == "sessions")
    revive = os.path.join(d, "revive")
    if n > 1 and os.path.exists(revive):
        for r in rows:
            if r["id"] == open(revive).read().strip():
                r["archived"], r["running"], r["status"] = False, True, "idle"
    print(json.dumps(rows))
elif args[0] == "delete":
    if args[1] == "old1" and os.path.exists(os.path.join(d, "delete-gone")):
        json.dump([r for r in rows if r["id"] != args[1]], open(path, "w"))
        sys.stderr.write("session old1 does not exist; refresh the list\\n")
        sys.exit(1)
    if os.path.exists(os.path.join(d, "delete-fail")):
        sys.stderr.write("worktree has unpushed work\\n")
        sys.exit(1)
    json.dump([r for r in rows if r["id"] != args[1]], open(path, "w"))
    print("deleted")
"""

TELEMETRY_STUB = """#!/bin/sh
echo "$@" >> "$FAKE_DIR/telemetry-calls"
[ -e "$FAKE_DIR/fill-fail" ] && exit 1
echo "filled 0 sessions"
"""


def dead(sid: str, name: str = "", **kw: object) -> dict[str, object]:
    return {
        "id": sid,
        "name": name or f"w-{sid}",
        "group": "g",
        "status": "dead",
        "running": False,
        "archived": True,
        **kw,
    }


ROWS = [
    dead("old1"),
    dead("old2"),
    dead("recent"),
    dead("chief1", "chief"),
    dead("orch1", "Orchestrator"),
    dead("asked"),
    dead("waits"),
    dead("hidden"),
    dead("dlv"),
    dead("nometa"),
    dead("notime"),
    {
        "id": "live",
        "name": "live",
        "status": "idle",
        "running": True,
        "archived": False,
    },
    {
        "id": "unarch",
        "name": "u",
        "status": "dead",
        "running": False,
        "archived": False,
    },
]

AGE = {sid: NOW - 10 * DAY for sid in [r["id"] for r in ROWS] if sid != "notime"}
AGE["recent"] = NOW - 1 * DAY


def make_flow(path: Path) -> None:
    db = sqlite3.connect(path)
    db.executescript(
        """
        CREATE TABLE decisions (id TEXT, session_id TEXT, status TEXT, delivery TEXT);
        CREATE TABLE notes (id INTEGER, session_id TEXT, delivery TEXT, deleted_at TEXT);
        CREATE TABLE delivery_log (id INTEGER, recipient_id TEXT, state TEXT);
        CREATE TABLE tool_calls (session_id TEXT, am_session TEXT);
        CREATE TABLE tool_sessions (session_id TEXT PRIMARY KEY);
        INSERT INTO decisions VALUES ('7.1', 'asked', 'open', 'none'),
            ('7.2', 'old1', 'answered', 'sent'), ('7.3', 'waits', 'answered', 'waiting'),
            ('7.4', 'hidden', 'blocked', 'none');
        INSERT INTO notes VALUES (1, 'old2', 'sent', ''), (2, 'old1', 'held', 'x');
        INSERT INTO delivery_log VALUES (1, 'dlv', 'open'), (2, 'old1', 'resolved');
        INSERT INTO tool_calls VALUES ('c-old1', 'old1'), ('c-nometa', 'nometa');
        INSERT INTO tool_sessions VALUES ('c-old1');
        """
    )
    db.commit()
    db.close()


def make_state(path: Path) -> None:
    db = sqlite3.connect(path)
    db.execute("CREATE TABLE sessions (id TEXT PRIMARY KEY, last_status_at INTEGER)")
    db.executemany(
        "INSERT INTO sessions VALUES (?, ?)",
        [(sid, int(at * 1e9)) for sid, at in AGE.items()],
    )
    db.commit()
    db.close()


@pytest.fixture
def fake(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Path:
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    for name, body in (("agent-manager", AM_STUB), ("zen-telemetry", TELEMETRY_STUB)):
        p = bin_dir / name
        p.write_text(body)
        p.chmod(p.stat().st_mode | stat.S_IEXEC)
    (tmp_path / "sessions.json").write_text(json.dumps(ROWS))
    make_flow(tmp_path / "zen-flow.db")
    make_state(tmp_path / "state.db")
    monkeypatch.setenv("PATH", f"{bin_dir}:{os.environ['PATH']}")
    monkeypatch.setenv("FAKE_DIR", str(tmp_path))
    monkeypatch.setenv("ZEN_FLOW_DB", str(tmp_path / "zen-flow.db"))
    monkeypatch.setenv("ZEN_AM_STATE_DB", str(tmp_path / "state.db"))
    return tmp_path


def prune(*args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, str(SCRIPT), *args],
        check=False,
        capture_output=True,
        text=True,
    )


def calls(d: Path, verb: str) -> list[list[str]]:
    f = d / "am-calls"
    if not f.exists():
        return []
    return [c for c in map(json.loads, f.read_text().splitlines()) if c[0] == verb]


def lines(out: str, prefix: str) -> dict[str, str]:
    return {
        line.split()[1]: line
        for line in out.splitlines()
        if line.startswith(prefix + " ")
    }


def test_dry_run_lists_deletes_and_keep_reasons(fake: Path) -> None:
    r = prune()
    assert r.returncode == 0, r.stderr
    assert set(lines(r.stdout, "delete")) == {"old1", "old2"}
    keep = lines(r.stdout, "keep")
    want = {
        "recent": "archived within 3 days",
        "chief1": "named chief",
        "orch1": "named orchestrator",
        "asked": "open zen-inbox decision or pending answer",
        "waits": "open zen-inbox decision or pending answer",
        "hidden": "open zen-inbox decision or pending answer",
        "dlv": "open delivery entry",
        "nometa": "telemetry meta missing",
        "notime": "no archive time in state.db",
        "live": "live or unarchived",
        "unarch": "live or unarchived",
    }
    assert set(keep) == set(want)
    for sid, reason in want.items():
        assert f"({reason})" in keep[sid]
    assert "would delete 2; kept 11" in r.stdout
    assert calls(fake, "delete") == []
    assert not (fake / "telemetry-calls").exists()


def test_days_widens_the_window(fake: Path) -> None:
    r = prune("--days", "0.5")
    assert "recent" in lines(r.stdout, "delete")
    r = prune("--days", "30")
    assert lines(r.stdout, "delete") == {}


def test_apply_fills_then_deletes_each_once_and_reruns_clean(fake: Path) -> None:
    r = prune("--apply")
    assert r.returncode == 0, r.stderr
    assert (fake / "telemetry-calls").read_text().split() == ["fill"]
    assert calls(fake, "delete") == [["delete", "old1"], ["delete", "old2"]]
    assert "deleted 2; kept 11" in r.stdout
    left = {s["id"] for s in json.loads((fake / "sessions.json").read_text())}
    assert "old1" not in left and "nometa" in left and "chief1" in left

    r = prune("--apply")
    assert r.returncode == 0, r.stderr
    assert len(calls(fake, "delete")) == 2
    assert "deleted 0" in r.stdout


def test_apply_stops_at_the_first_failed_delete(fake: Path) -> None:
    (fake / "delete-fail").touch()
    r = prune("--apply")
    assert r.returncode == 1
    assert calls(fake, "delete") == [["delete", "old1"]]
    assert "unpushed work" in r.stderr


def test_apply_continues_when_delete_target_is_gone(fake: Path) -> None:
    (fake / "delete-gone").touch()
    r = prune("--apply")
    assert r.returncode == 0, r.stderr
    assert calls(fake, "delete") == [["delete", "old1"], ["delete", "old2"]]
    assert set(lines(r.stdout, "gone")) == {"old1"}
    assert "deleted 1; kept 11" in r.stdout


def test_apply_skips_a_row_that_came_back(fake: Path) -> None:
    (fake / "revive").write_text("old1")
    r = prune("--apply")
    assert r.returncode == 0, r.stderr
    assert calls(fake, "delete") == [["delete", "old2"]]
    assert "(live or unarchived)" in lines(r.stdout, "skip")["old1"]


def test_apply_rereads_sessions_before_each_delete(fake: Path) -> None:
    prune("--apply")
    assert len(calls(fake, "sessions")) == 1 + 2


@pytest.mark.parametrize("args", [(), ("--apply",)])
def test_sessions_failure_exits_nonzero_deleting_nothing(
    fake: Path, args: tuple[str, ...]
) -> None:
    (fake / "sessions-fail").touch()
    r = prune(*args)
    assert r.returncode == 1
    assert "sessions --json failed" in r.stderr
    assert calls(fake, "delete") == []


def test_fill_failure_deletes_nothing(fake: Path) -> None:
    (fake / "fill-fail").touch()
    r = prune("--apply")
    assert r.returncode == 1
    assert calls(fake, "delete") == []
    assert calls(fake, "sessions") == []


def test_missing_flow_db_deletes_nothing(
    fake: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("ZEN_FLOW_DB", str(fake / "absent.db"))
    r = prune("--apply")
    assert r.returncode == 1
    assert calls(fake, "delete") == []


def test_state_db_follows_the_manager_on_path(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    spec = importlib.util.spec_from_file_location("am_prune", SCRIPT)
    assert spec and spec.loader
    mod = importlib.util.module_from_spec(spec)
    monkeypatch.setitem(sys.modules, "am_prune", mod)
    spec.loader.exec_module(mod)
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    monkeypatch.setenv("HOME", str(tmp_path))
    monkeypatch.setenv("XDG_CONFIG_HOME", str(tmp_path / ".config"))
    monkeypatch.setenv("PATH", str(bin_dir))
    monkeypatch.delenv("ZEN_AM_STATE_DB", raising=False)
    monkeypatch.delenv("NANDUTI_HOME", raising=False)
    base = tmp_path / (
        "Library/Application Support" if sys.platform == "darwin" else ".config"
    )
    am = bin_dir / "agent-manager"
    am.write_text("#!/bin/sh\n")
    am.chmod(0o755)
    assert mod.state_db_path() == base / "agent-manager" / "state.db"
    am.unlink()
    nanduti = bin_dir / "nanduti"
    nanduti.write_text("#!/bin/sh\n")
    nanduti.chmod(0o755)
    am.symlink_to(nanduti)
    assert mod.state_db_path() == base / "nanduti" / "state.db"
    monkeypatch.setenv("NANDUTI_HOME", "/n/home")
    assert mod.state_db_path() == Path("/n/home/state.db")
    monkeypatch.setenv("ZEN_AM_STATE_DB", "/x/state.db")
    assert mod.state_db_path() == Path("/x/state.db")


if __name__ == "__main__":
    sys.exit(pytest.main([__file__, "-q"]))
