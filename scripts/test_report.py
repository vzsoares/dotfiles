#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = [
#     "pytest>=8.0",
# ]
# ///
"""Tests for scripts/report.py, with zen-chief, agent-manager, zen-inbox and the
banner stubbed on PATH. A spawn fails unless `spawn_ok` exists in the fake bin,
so the recurring-schedule tests run on the chief fallback.

Run with:  uv run scripts/test_report.py
"""

from __future__ import annotations

import json
import os
import re
import shutil
import stat
import subprocess
import sys
from datetime import datetime, timedelta
from pathlib import Path

import pytest

SCRIPTS = Path(__file__).resolve().parent
REPORT = SCRIPTS / "report.py"
LINK = SCRIPTS.parent / "launchd" / "link"

CHIEF_STUB = """#!/usr/bin/env python3
import json, os, sys, time
d = os.environ["FAKE_BIN"]
time.sleep(float(os.environ.get("CHIEF_SLEEP", "0")))
with open(os.path.join(d, "calls"), "a") as f:
    f.write(json.dumps(sys.argv[1:]) + "\\n")
if os.path.exists(os.path.join(d, "chief_down")):
    print("no live session named 'chief'", file=sys.stderr)
    sys.exit(1)
n = sum(1 for _ in open(os.path.join(d, "calls")))
print(json.dumps({"id": f"m{n}", "session": "s1"}))
"""

BANNER_STUB = """#!/bin/sh
echo "$@" >> "$FAKE_BIN/banners"
"""

AM_STUB = """#!/usr/bin/env python3
import json, os, sys
d = os.environ["FAKE_BIN"]
args = sys.argv[1:]
with open(os.path.join(d, "markers"), "a") as f:
    for k in ("ZEN_REPORT_LOCKED", "ZEN_REPORT_OUT"):
        if k in os.environ:
            f.write(k + "\\n")
if args[0] == "sessions":
    sys.stdout.write(open(os.path.join(d, "sessions.json")).read())
    sys.exit(0)
if args[0] == "spawn":
    with open(os.path.join(d, "spawns"), "a") as f:
        f.write(json.dumps(args) + "\\n")
    if not os.path.exists(os.path.join(d, "spawn_ok")):
        print("spawn disabled", file=sys.stderr)
        sys.exit(1)
    n = sum(1 for _ in open(os.path.join(d, "spawns")))
    sid = f"r{n}"
    path = os.path.join(d, "sessions.json")
    sessions = json.load(open(path))
    name = args[args.index("--name") + 1]
    sessions.append({"id": sid, "name": name, "status": "working"})
    json.dump(sessions, open(path, "w"))
    print(json.dumps({"session_id": sid, "name": name}))
    sys.exit(0)
with open(os.path.join(d, "sends"), "a") as f:
    f.write(json.dumps(args) + "\\n")
if os.path.exists(os.path.join(d, "send_fail")):
    print("session busy", file=sys.stderr)
    sys.exit(1)
if "--from" in args and os.path.exists(os.path.join(d, "refuse_from")):
    print("a sender name is for a caller with no session", file=sys.stderr)
    sys.exit(1)
n = sum(1 for _ in open(os.path.join(d, "sends")))
print(json.dumps({"id": f"s{n}"}))
"""

INBOX_STUB = """#!/bin/sh
echo "$@" >> "$FAKE_BIN/grants"
if [ -e "$FAKE_BIN/grant_fail" ]; then
    echo "zen-inbox: db error: locked" >&2
    exit 4
fi
echo g1
"""

# 2026-11-18 is a Wednesday.
WED = "2026-11-18"


SESSIONS = [
    {"id": "c1", "name": "chief", "status": "idle"},
    {"id": "orch1", "name": "orch", "status": "idle"},
    {"id": "old", "name": "gone", "archived": True},
    {"id": "dead1", "name": "dead", "status": "dead"},
]


@pytest.fixture
def env(tmp_path: Path) -> dict[str, str]:
    fake = tmp_path / "fake-bin"
    fake.mkdir()
    (fake / "sessions.json").write_text(json.dumps(SESSIONS))
    for name, body in (
        ("zen-chief", CHIEF_STUB),
        ("terminal-notifier", BANNER_STUB),
        ("agent-manager", AM_STUB),
        ("zen-inbox", INBOX_STUB),
    ):
        path = fake / name
        path.write_text(body)
        path.chmod(path.stat().st_mode | stat.S_IEXEC)
    home = tmp_path / "home"
    home.mkdir()
    (fake / "nanduti").symlink_to(fake / "agent-manager")
    (fake / "claude").symlink_to("/usr/bin/true")
    route = fake / "zen-route"
    route.write_text(
        f'#!/bin/sh\nexec "{sys.executable}" "{SCRIPTS / "route.py"}" "$@"\n'
    )
    route.chmod(0o755)
    return {
        "PATH": f"{fake}:/usr/bin:/bin",
        "HOME": str(home),
        "XDG_CONFIG_HOME": str(home / ".config"),
        "FAKE_BIN": str(fake),
        "ZEN_LOCK_POLL": "0.2",
    }


def zr(env: dict[str, str], now: str, *args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, str(REPORT), *args],
        env={**env, "ZEN_REPORT_NOW": now},
        capture_output=True,
        text=True,
        check=False,
    )


def calls(env: dict[str, str]) -> list[str]:
    path = Path(env["FAKE_BIN"]) / "calls"
    if not path.exists():
        return []
    return [json.loads(line)[0] for line in path.read_text().splitlines()]


def sent(env: dict[str, str], job: str) -> list[str]:
    return [c for c in calls(env) if c.startswith(f"[zen-report] {job} ")]


def state(env: dict[str, str]) -> dict[str, dict[str, str]]:
    return json.loads((Path(env["HOME"]) / ".cache/zen/report/state.json").read_text())


def seed(env: dict[str, str], data: dict[str, dict[str, str]]) -> None:
    path = Path(env["HOME"]) / ".cache/zen/report/state.json"
    path.parent.mkdir(parents=True)
    path.write_text(json.dumps(data))


def log_text(env: dict[str, str]) -> str:
    return (Path(env["HOME"]) / ".cache/zen/report/report.log").read_text()


def test_on_time_sends_once(env: dict[str, str]) -> None:
    assert zr(env, f"{WED}T06:00:30", "tick").returncode == 0
    msgs = sent(env, "report-06")
    assert len(msgs) == 1
    assert msgs[0].startswith(
        f"[zen-report] report-06 {WED}T06:00: Write the 06h report"
    )
    assert state(env)["report-06"]["result"] == "sent"
    assert f"{WED}T06:00 sent m" in log_text(env)
    assert zr(env, f"{WED}T06:15:00", "tick").returncode == 0
    assert len(sent(env, "report-06")) == 1


def test_wake_catch_up_sends_latest_only(env: dict[str, str]) -> None:
    seed(
        env,
        {
            "report-18": {"slot": "2026-11-17T18:00", "result": "sent", "id": "m0"},
            "survey": {"slot": "2026-11-16T09:07", "result": "sent", "id": "m0"},
        },
    )
    assert zr(env, f"{WED}T14:10:00", "tick").returncode == 0
    assert len(sent(env, "report-12")) == 1
    assert sent(env, "report-06") == []
    assert sent(env, "report-18") == []
    s = state(env)
    assert s["report-06"]["result"] == "stale"
    assert s["report-12"]["result"] == "sent"
    assert s["report-18"]["id"] == "m0"
    assert not (Path(env["FAKE_BIN"]) / "banners").exists()


def test_survey_window(env: dict[str, str]) -> None:
    seed(env, {"survey": {"slot": "2026-11-09T09:07", "result": "sent", "id": "m0"}})
    assert zr(env, f"{WED}T10:00:00", "tick").returncode == 0
    assert len(sent(env, "survey")) == 1
    zr(env, "2026-11-19T10:00:00", "tick")
    assert len(sent(env, "survey")) == 1
    zr(env, "2026-11-23T09:10:00", "tick")
    assert len(sent(env, "survey")) == 2


def test_new_weekly_job_skips_old_slot_then_runs_next_week(env: dict[str, str]) -> None:
    assert zr(env, f"{WED}T10:00:00", "tick").returncode == 0
    assert not sent(env, "survey")
    assert state(env)["survey"]["result"] == "stale"
    assert state(env)["survey"]["reason"] == "new job"
    assert zr(env, "2026-11-23T09:20:00", "tick").returncode == 0
    assert len(sent(env, "survey")) == 1
    assert state(env)["survey"]["result"] == "sent"


@pytest.mark.parametrize("time", ["09:20:00", "10:07:00"])
def test_new_weekly_job_runs_within_grace(env: dict[str, str], time: str) -> None:
    assert zr(env, f"2026-11-23T{time}", "tick").returncode == 0
    assert len(sent(env, "survey")) == 1


def test_board_sweep_is_weekly_on_monday(env: dict[str, str]) -> None:
    seed(
        env,
        {"board-sweep": {"slot": "2026-11-16T09:15", "result": "sent", "id": "m0"}},
    )
    rows = {
        row["job"]: row
        for row in json.loads(zr(env, f"{WED}T10:00:00", "status", "--json").stdout)
    }
    assert rows["board-sweep"]["next"] == "2026-11-23T09:15"
    zr(env, f"{WED}T10:00:00", "tick")
    assert sent(env, "board-sweep") == []
    zr(env, "2026-11-23T09:10:00", "tick")
    assert sent(env, "board-sweep") == []
    zr(env, "2026-11-23T09:20:00", "tick")
    zr(env, "2026-11-24T09:20:00", "tick")
    msgs = sent(env, "board-sweep")
    assert len(msgs) == 1
    assert msgs[0].startswith("[zen-report] board-sweep 2026-11-23T09:15: ")
    assert "zen-board stale --days 14 --json" in msgs[0]


def test_no_live_chief_retries_then_missed(env: dict[str, str]) -> None:
    down = Path(env["FAKE_BIN"]) / "chief_down"
    down.write_text("")
    r = zr(env, f"{WED}T06:00:30", "tick")
    assert r.returncode == 1
    assert state(env)["report-06"]["result"] == "failed"
    assert "report-06" in log_text(env) and "failed" in log_text(env)
    zr(env, f"{WED}T06:15:00", "tick")
    assert len(sent(env, "report-06")) == 2

    down.unlink()
    assert zr(env, f"{WED}T06:30:00", "tick").returncode == 0
    assert state(env)["report-06"]["result"] == "sent"


def test_window_closes_undelivered_is_missed_once(env: dict[str, str]) -> None:
    down = Path(env["FAKE_BIN"]) / "chief_down"
    down.write_text("")
    zr(env, f"{WED}T11:45:00", "tick")
    assert state(env)["report-06"]["result"] == "failed"
    zr(env, f"{WED}T12:00:00", "tick")
    assert state(env)["report-06"]["result"] == "missed"
    banners = (Path(env["FAKE_BIN"]) / "banners").read_text().splitlines()
    assert len(banners) == 1 and "report-06" in banners[0]
    zr(env, f"{WED}T12:15:00", "tick")
    assert len((Path(env["FAKE_BIN"]) / "banners").read_text().splitlines()) == 1


def test_concurrent_ticks_send_once(env: dict[str, str]) -> None:
    slow = {**env, "CHIEF_SLEEP": "1", "ZEN_REPORT_NOW": f"{WED}T06:00:30"}
    procs = [
        subprocess.Popen(
            [sys.executable, str(REPORT), "tick"],
            env=slow,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        for _ in range(2)
    ]
    assert [p.wait(timeout=60) for p in procs] == [0, 0]
    assert len(sent(env, "report-06")) == 1


def test_corrupt_state_sends_current_window_only(env: dict[str, str]) -> None:
    path = Path(env["HOME"]) / ".cache/zen/report/state.json"
    path.parent.mkdir(parents=True)
    path.write_text("{not json")
    assert zr(env, f"{WED}T14:10:00", "tick").returncode == 0
    assert len(sent(env, "report-12")) == 1
    assert sent(env, "report-06") == []
    assert sent(env, "report-18") == []
    assert not (Path(env["FAKE_BIN"]) / "banners").exists()
    assert state(env)["report-12"]["result"] == "sent"


def test_run_refuses_handled_slot_without_force(env: dict[str, str]) -> None:
    now = f"{WED}T12:30:00"
    assert zr(env, now, "run", "report-12").returncode == 0
    assert zr(env, now, "run", "report-12").returncode == 1
    assert zr(env, now, "run", "report-12", "--force").returncode == 0
    assert len(sent(env, "report-12")) == 2
    assert zr(env, now, "run", "nope").returncode == 2


def test_status_json(env: dict[str, str]) -> None:
    zr(env, f"{WED}T06:00:30", "tick")
    r = zr(env, f"{WED}T06:05:00", "status", "--json")
    rows = {row["job"]: row for row in json.loads(r.stdout)}
    assert rows["report-06"]["result"].startswith("sent m")
    assert rows["report-06"]["next"] == "2026-11-19T06:00"
    assert rows["survey"]["next"] == "2026-11-23T09:07"


def test_bad_config_exits_2(env: dict[str, str]) -> None:
    cfg = Path(env["XDG_CONFIG_HOME"]) / "zen" / "config.json"
    cfg.parent.mkdir(parents=True)
    cfg.write_text(
        json.dumps({"report": {"jobs": [{"id": "x", "at": "25:99", "prompt": "p"}]}})
    )
    assert zr(env, f"{WED}T06:00:00", "tick").returncode == 2


def test_log_capped(env: dict[str, str]) -> None:
    log = Path(env["HOME"]) / ".cache/zen/report/launchd.log"
    log.parent.mkdir(parents=True)
    log.write_text("x" * 99 + "\n" * 1 + ("y" * 99 + "\n") * 12_000)
    zr(env, f"{WED}T06:00:30", "tick")
    assert 400_000 < log.stat().st_size <= 600_000
    assert log.read_text().startswith("y")


def test_plist_ticks_every_minute(tmp_path: Path) -> None:
    out = tmp_path / "out"
    subprocess.run(
        ["bash", str(LINK), "--render-only", str(out)],
        env={**os.environ, "HOME": str(tmp_path / "h")},
        check=True,
    )
    text = (out / "local.zen.report.plist").read_text()
    assert "<key>StartInterval</key>\n    <integer>60</integer>" in text


def test_plist_renders_clean(tmp_path: Path) -> None:
    out = tmp_path / "out"
    r = subprocess.run(
        ["bash", str(LINK), "--render-only", str(out)],
        env={**os.environ, "HOME": str(tmp_path / "h")},
        capture_output=True,
        text=True,
        check=False,
    )
    assert r.returncode == 0, r.stderr
    plist = out / "local.zen.report.plist"
    text = plist.read_text()
    assert "~" not in text and "$HOME" not in text and "@HOME@" not in text
    assert f"{tmp_path}/h/.local/bin/zen-report" in text
    if sys.platform == "darwin" and shutil.which("plutil"):
        lint = subprocess.run(
            ["plutil", "-lint", str(plist)], capture_output=True, check=False
        )
        assert lint.returncode == 0


# ---- spawned routines ----


def spawns(env: dict[str, str], job: str = "") -> list[list[str]]:
    """Recorded spawn argvs, only `job`'s when given."""
    path = Path(env["FAKE_BIN"]) / "spawns"
    if not path.exists():
        return []
    out = [json.loads(line) for line in path.read_text().splitlines()]
    return [a for a in out if not job or str(flag(a, "--name")).startswith(job + "-")]


def flag(argv: list[str], name: str) -> str | None:
    return argv[argv.index(name) + 1] if name in argv else None


def grants(env: dict[str, str]) -> list[str]:
    path = Path(env["FAKE_BIN"]) / "grants"
    return path.read_text().splitlines() if path.exists() else []


@pytest.fixture
def spawn_env(env: dict[str, str]) -> dict[str, str]:
    (Path(env["FAKE_BIN"]) / "spawn_ok").write_text("")
    # The Sunday am-prune slot of WED's week is still open; keep it out of the
    # daily-report spawns.
    seed(env, {"am-prune": {"slot": "2026-11-15T08:30", "result": "sent", "id": "m"}})
    return env


def test_due_job_spawns_once_and_grants_a_note(spawn_env: dict[str, str]) -> None:
    env = spawn_env
    assert zr(env, f"{WED}T06:00:30", "tick").returncode == 0
    [argv] = spawns(env, "report-06")
    assert [flag(argv, f) for f in ("--name", "--group", "--env", "--saved")] == [
        "report-06-1118",
        "me",
        "role-worker",
        "routine",
    ]
    assert flag(argv, "--model") == "claude-sonnet-5-6"
    assert flag(argv, "--tool") == "claude"
    assert flag(argv, "--effort") == "medium"
    assert "--worktree=false" in argv
    assert flag(argv, "--directory") is None
    prompt = flag(argv, "--prompt")
    assert prompt is not None
    assert prompt.startswith(f"[zen-report] report-06 {WED}T06:00: Write the 06h")
    assert calls(env) == []
    entry = state(env)["report-06"]
    assert (entry["result"], entry["id"], entry["via"]) == ("sent", "r1", "spawn")
    assert f"{WED}T06:00 spawned r1" in log_text(env)
    assert grants(env) == ["note-grant r1 --expires 21570s"]
    rows = {r["job"]: r for r in json.loads(zr(env, NOW, "status", "--json").stdout)}
    assert rows["report-06"]["result"] == "spawned r1"
    assert zr(env, f"{WED}T06:15:00", "tick").returncode == 0
    assert len(spawns(env, "report-06")) == 1 and len(grants(env)) == 1


def test_late_spawn_says_so(spawn_env: dict[str, str]) -> None:
    zr(spawn_env, f"{WED}T06:20:10", "tick")
    prompt = flag(spawns(spawn_env, "report-06")[0], "--prompt")
    assert prompt is not None
    assert prompt.startswith(f"[zen-report] report-06 {WED}T06:00 (late by 20m): ")


def test_weekly_jobs_spawn_without_grant(spawn_env: dict[str, str]) -> None:
    zr(spawn_env, "2026-11-23T09:20:00", "tick")
    weekly = spawns(spawn_env, "survey") + spawns(spawn_env, "board-sweep")
    assert [flag(a, "--name") for a in weekly] == ["survey-1123", "board-sweep-1123"]
    assert [flag(a, "--model") for a in weekly] == [
        "claude-sonnet-5-6",
        "claude-sonnet-5-6",
    ]
    [prune] = spawns(spawn_env, "am-prune")
    assert flag(prune, "--name") == "am-prune-1122"
    assert sorted(g.split()[1] for g in grants(spawn_env)) == sorted(
        [state(spawn_env)["report-06"]["id"], state(spawn_env)["am-prune"]["id"]]
    )


def test_grant_expiry_capped_at_12h(spawn_env: dict[str, str]) -> None:
    jobs_config(spawn_env, {"window_until": "05:00", "spawn": {"note": True}})
    zr(spawn_env, f"{WED}T06:00:00", "tick")
    assert grants(spawn_env) == ["note-grant r1 --expires 43200s"]


def test_grant_near_window_end_lasts_an_hour(spawn_env: dict[str, str]) -> None:
    assert zr(spawn_env, f"{WED}T23:55:00", "run", "report-18").returncode == 0
    assert grants(spawn_env) == ["note-grant r1 --expires 3600s"]


def test_grant_failure_only_logs(spawn_env: dict[str, str]) -> None:
    (Path(spawn_env["FAKE_BIN"]) / "grant_fail").write_text("")
    assert zr(spawn_env, f"{WED}T12:00:30", "tick").returncode == 0
    assert state(spawn_env)["report-12"]["result"] == "sent"
    assert "note-grant failed: zen-inbox: db error: locked" in log_text(spawn_env)
    assert calls(spawn_env) == []


def test_live_session_already_there_is_sent(spawn_env: dict[str, str]) -> None:
    set_sessions(
        spawn_env,
        [
            *SESSIONS,
            {"id": "old9", "name": "report-06-1118", "archived": True},
            {"id": "x9", "name": "report-06-1118", "status": "working"},
        ],
    )
    assert zr(spawn_env, f"{WED}T06:01:00", "tick").returncode == 0
    assert spawns(spawn_env, "report-06") == []
    assert sent(spawn_env, "report-06") == []
    entry = state(spawn_env)["report-06"]
    assert (entry["result"], entry["id"]) == ("sent", "x9")
    assert grants(spawn_env) == ["note-grant x9 --expires 21540s"]


def test_force_refuses_while_todays_session_is_live(
    spawn_env: dict[str, str],
) -> None:
    now = f"{WED}T06:01:00"
    set_sessions(
        spawn_env, [*SESSIONS, {"id": "x9", "name": "report-06-1118", "status": "idle"}]
    )
    r = zr(spawn_env, now, "run", "report-06", "--force")
    assert r.returncode == 1
    assert "live session x9" in r.stderr
    assert spawns(spawn_env, "report-06") == [] and grants(spawn_env) == []
    assert sent(spawn_env, "report-06") == []


def test_force_runs_when_no_live_session_exists(spawn_env: dict[str, str]) -> None:
    now = f"{WED}T06:01:00"
    set_sessions(
        spawn_env,
        [
            *SESSIONS,
            {"id": "old9", "name": "report-06-1118", "archived": True},
            {"id": "d9", "name": "report-06-1118", "status": "dead"},
        ],
    )
    assert zr(spawn_env, now, "run", "report-06", "--force").returncode == 0
    assert len(spawns(spawn_env, "report-06")) == 1


def test_spawn_failure_falls_back_to_chief(env: dict[str, str]) -> None:
    assert zr(env, f"{WED}T06:00:30", "tick").returncode == 0
    assert len(spawns(env, "report-06")) == 1
    assert len(sent(env, "report-06")) == 1
    assert "report-06 2026-11-18T06:00 fallback: chief (spawn disabled)" in log_text(
        env
    )
    entry = state(env)["report-06"]
    assert (entry["result"], entry["via"]) == ("sent", "chief")
    assert grants(env) == []
    rows = {r["job"]: r for r in json.loads(zr(env, NOW, "status", "--json").stdout)}
    assert rows["report-06"]["result"] == "sent m1 (fallback: chief)"


def test_spawn_and_chief_both_fail_retries(env: dict[str, str]) -> None:
    (Path(env["FAKE_BIN"]) / "chief_down").write_text("")
    assert zr(env, f"{WED}T06:00:30", "tick").returncode == 1
    entry = state(env)["report-06"]
    assert entry["result"] == "failed"
    assert str(entry["reason"]).startswith("spawn: spawn disabled; chief: ")
    (Path(env["FAKE_BIN"]) / "spawn_ok").write_text("")
    assert zr(env, f"{WED}T06:01:30", "tick").returncode == 0
    assert len(spawns(env, "report-06")) == 2
    assert state(env)["report-06"]["via"] == "spawn"


def test_list_failure_falls_back_without_spawning(spawn_env: dict[str, str]) -> None:
    (Path(spawn_env["FAKE_BIN"]) / "sessions.json").write_text("not json")
    assert zr(spawn_env, f"{WED}T06:00:30", "tick").returncode == 0
    assert spawns(spawn_env) == []
    assert len(sent(spawn_env, "report-06")) == 1
    assert "fallback: chief (could not list sessions)" in log_text(spawn_env)


def jobs_config(env: dict[str, str], job: dict[str, object]) -> None:
    cfg = Path(env["XDG_CONFIG_HOME"]) / "zen" / "config.json"
    cfg.parent.mkdir(parents=True, exist_ok=True)
    base = {"id": "x", "at": "06:00", "window_until": "12:00", "prompt": "p"}
    cfg.write_text(json.dumps({"report": {"jobs": [{**base, **job}]}}))


def test_spawn_false_keeps_chief(spawn_env: dict[str, str]) -> None:
    jobs_config(spawn_env, {"spawn": False})
    assert zr(spawn_env, f"{WED}T06:00:30", "tick").returncode == 0
    assert spawns(spawn_env) == []
    assert sent(spawn_env, "x") == [f"[zen-report] x {WED}T06:00: p"]
    assert "fallback" not in log_text(spawn_env)


def test_spawn_config_fields_reach_the_spawn(spawn_env: dict[str, str]) -> None:
    spec = {"group": "chief", "directory": "/tmp"}
    jobs_config(spawn_env, {"spawn": spec})
    zr(spawn_env, f"{WED}T06:00:30", "tick")
    [argv] = spawns(spawn_env)
    assert [flag(argv, f"--{k}") for k in spec] == list(spec.values())
    assert grants(spawn_env) == []


@pytest.mark.parametrize(
    "legacy",
    [{"effort": "obsolete", "model": "old-model"}, {"effort": None, "model": [4]}],
)
def test_legacy_spawn_keys_are_ignored(
    spawn_env: dict[str, str], legacy: dict[str, object]
) -> None:
    at = f"{WED}T06:00:30"
    jobs_config(spawn_env, {})
    formats = [("status",), ("status", "--json")]
    before = [zr(spawn_env, at, *args).stdout for args in formats]
    jobs_config(spawn_env, {"spawn": legacy})
    for args, stdout in zip(formats, before):
        result = zr(spawn_env, at, *args)
        assert result.returncode == 0
        assert result.stdout == stdout
        assert result.stderr.splitlines() == [
            f"zen-report: x.spawn.{key} ignored; remove it from ~/.config/zen/config.json"
            for key in ("model", "effort")
        ]
    result = zr(spawn_env, at, "tick")
    assert result.returncode == 0, result.stderr
    [argv] = spawns(spawn_env)
    assert flag(argv, "--model") == "claude-sonnet-5-6"
    assert flag(argv, "--effort") == "medium"
    assert state(spawn_env)["x"]["via"] == "spawn"
    logged = log_text(spawn_env)
    warnings = [line for line in logged.splitlines() if "warning:" in line]
    assert len(warnings) == 2
    for line, key in zip(warnings, ("model", "effort")):
        assert line.endswith(
            f"x {WED}T06:00 warning: spawn.{key} ignored; zen-route picks model and effort"
        )
    idle = zr(spawn_env, f"{WED}T06:01:30", "tick")
    assert idle.returncode == 0 and not idle.stderr
    assert log_text(spawn_env) == logged


@pytest.mark.parametrize(
    "spawn",
    [
        {"modle": "sonnet"},
        {"note": "yes"},
        {"legacy": []},
        {"group": ""},
        "sonnet",
        True,
    ],
)
def test_bad_spawn_config_exits_2(env: dict[str, str], spawn: object) -> None:
    jobs_config(env, {"spawn": spawn})
    r = zr(env, f"{WED}T06:00:30", "tick")
    assert r.returncode == 2, r.stderr
    assert "spawn" in r.stderr
    assert spawns(env) == [] and calls(env) == []


# ---- one-shots ----

NOW = "2026-12-07T10:00:30"


def set_sessions(env: dict[str, str], sessions: list[dict[str, object]]) -> None:
    (Path(env["FAKE_BIN"]) / "sessions.json").write_text(json.dumps(sessions))


def at(
    env: dict[str, str], when: str, prompt: str = "do it", *extra: str, now: str = NOW
):
    return zr(env, now, "at", when, prompt, *extra)


def once_file(env: dict[str, str]) -> Path:
    return Path(env["HOME"]) / ".cache/zen/report/once.json"


def once_jobs(env: dict[str, str]) -> list[dict[str, object]]:
    return json.loads(once_file(env).read_text())["jobs"]


def sends(env: dict[str, str]) -> list[list[str]]:
    path = Path(env["FAKE_BIN"]) / "sends"
    return (
        [json.loads(x) for x in path.read_text().splitlines()] if path.exists() else []
    )


@pytest.mark.parametrize(
    ("when", "due"),
    [
        ("2026-12-08 09:15", "2026-12-08T09:15"),
        ("2026-12-08T09:15", "2026-12-08T09:15"),
        ("11:30", "2026-12-07T11:30"),
        ("+90s", "2026-12-07T10:02"),
        ("+1h30m", "2026-12-07T11:30"),
        ("+2d", "2026-12-09T10:00"),
    ],
)
def test_at_when_forms(env: dict[str, str], when: str, due: str) -> None:
    r = at(env, when)
    assert r.returncode == 0, r.stderr
    assert r.stdout.strip() == "o1"
    assert once_jobs(env)[0]["due"] == due


@pytest.mark.parametrize(
    "args",
    [
        ("2026-12-07 09:00", "p"),
        ("09:00", "p"),
        ("2027-03-01 09:00", "p"),
        ("+61d", "p"),
        ("+0m", "p"),
        ("+5x", "p"),
        ("tomorrow", "p"),
        ("+1h", "   "),
        ("+1h", "x" * 4001),
        ("+1h", "p", "--to", "nobody"),
        ("+1h", "p", "--to", "gone"),
        ("+1h", "p", "--to", "dead"),
        ("+1h", "p", "--expires", "soon"),
    ],
)
def test_at_refusals_store_nothing(env: dict[str, str], args: tuple[str, ...]) -> None:
    assert zr(env, NOW, "at", *args).returncode == 2
    assert not once_file(env).exists()


def test_at_target_defaults_and_creator(env: dict[str, str]) -> None:
    at(env, "+1h")
    in_session = {**env, "AGENT_MANAGER_SESSION_ID": "orch1"}
    zr(in_session, NOW, "at", "+1h", "mine")
    zr(in_session, NOW, "at", "+1h", "other", "--to", "c1")
    jobs = once_jobs(env)
    assert [(j["to_name"], j["to_id"], j["creator"]) for j in jobs] == [
        ("chief", "c1", "user"),
        ("orch", "orch1", "orch"),
        ("chief", "c1", "orch"),
    ]
    assert jobs[1]["creator_id"] == "orch1"


def test_at_duplicate_and_key(env: dict[str, str]) -> None:
    assert at(env, "+1h", "a").stdout.strip() == "o1"
    assert at(env, "+1h", "a").stdout.strip() == "o1"
    assert at(env, "+1h", "b").stdout.strip() == "o2"
    assert at(env, "+2h", "c", "--key", "k").stdout.strip() == "o3"
    assert at(env, "+3h", "d", "--key", "k").stdout.strip() == "o3"
    jobs = {j["id"]: j for j in once_jobs(env)}
    assert len(jobs) == 3
    assert (jobs["o3"]["due"], jobs["o3"]["prompt"]) == ("2026-12-07T13:00", "d")


def test_once_file_private_and_persistent(env: dict[str, str]) -> None:
    at(env, "+1h")
    assert stat.S_IMODE(once_file(env).stat().st_mode) == 0o600
    assert zr(env, NOW, "list").stdout.count("o1") == 1
    assert at(env, "+2h").stdout.strip() == "o2"


def test_inherited_lock_markers_are_ignored_and_not_passed_on(
    env: dict[str, str], tmp_path: Path
) -> None:
    stale = tmp_path / "stale-result"
    inherited = {**env, "ZEN_REPORT_LOCKED": "1", "ZEN_REPORT_OUT": str(stale)}
    added = zr(inherited, f"{WED}T09:30:00", "at", "+30m", "check the build")
    assert added.stdout == "o1\n", added.stderr
    cancelled = zr(inherited, f"{WED}T09:30:00", "cancel", "o1")
    assert "o1" in cancelled.stdout, cancelled.stderr
    assert (Path(env["FAKE_BIN"]) / "markers").read_text() == ""
    assert not stale.exists()


def test_at_warns_without_launchd(env: dict[str, str]) -> None:
    assert "no launchd agent" in at(env, "+1h").stderr


def test_tick_delivers_once_at_due(env: dict[str, str]) -> None:
    at(env, "2026-12-07 12:00", "check soak", "--to", "orch")
    assert zr(env, "2026-12-07T11:59:30", "tick").returncode == 0
    assert sends(env) == []
    assert zr(env, "2026-12-07T12:00:20", "tick").returncode == 0
    assert sends(env) == [
        [
            "send",
            "orch1",
            (
                "[zen-report] once o1 due 2026-12-07 12:00, set by user at "
                "2026-12-07 10:00: check soak"
            ),
            "--json",
            "--from",
            "zen-report",
        ]
    ]
    assert once_jobs(env)[0]["status"] == "sent"
    zr(env, "2026-12-07T12:01:00", "tick")
    assert len(sends(env)) == 1
    assert "once o1 sent s1" in log_text(env)


def test_sender_refusal_falls_back(env: dict[str, str]) -> None:
    (Path(env["FAKE_BIN"]) / "refuse_from").write_text("")
    at(env, "+1m")
    assert zr(env, "2026-12-07T10:05:00", "tick").returncode == 0
    assert ["--from" in s for s in sends(env)] == [True, False]
    assert once_jobs(env)[0]["status"] == "sent"


def test_send_failure_retries_without_fallback(env: dict[str, str]) -> None:
    fail = Path(env["FAKE_BIN"]) / "send_fail"
    fail.write_text("")
    at(env, "+1m")
    assert zr(env, "2026-12-07T10:05:00", "tick").returncode == 1
    job = once_jobs(env)[0]
    assert (job["status"], job["reason"]) == ("pending", "session busy")
    assert "session busy" in zr(env, NOW, "list").stdout
    zr(env, "2026-12-07T12:00:00", "tick")
    assert all(s[1] == "c1" for s in sends(env))
    fail.unlink()
    assert zr(env, "2026-12-07T12:01:00", "tick").returncode == 0
    assert once_jobs(env)[0]["status"] == "sent"


def test_resolution_by_name_and_ambiguity(env: dict[str, str]) -> None:
    at(env, "+1m", "p", "--to", "orch")
    set_sessions(env, [{"id": "orch2", "name": "orch", "status": "idle"}])
    zr(env, "2026-12-07T10:05:00", "tick")
    assert sends(env)[0][1] == "orch2"

    at(env, "+1m", "q", "--to", "orch", now="2026-12-07T11:00:00")
    set_sessions(
        env,
        [
            {"id": "x1", "name": "orch", "status": "idle"},
            {"id": "x2", "name": "orch", "status": "idle"},
            {"id": "x3", "name": "orch", "archived": True},
        ],
    )
    assert zr(env, "2026-12-07T11:05:00", "tick").returncode == 1
    assert len(sends(env)) == 1
    assert "2 live sessions" in str(once_jobs(env)[1]["reason"])


def test_stored_id_live_wins_over_name(env: dict[str, str]) -> None:
    at(env, "+1m", "p", "--to", "orch1")
    set_sessions(
        env,
        [
            {"id": "orch1", "name": "orch", "status": "idle"},
            {"id": "other", "name": "orch", "status": "idle"},
        ],
    )
    zr(env, "2026-12-07T10:05:00", "tick")
    assert sends(env)[0][1] == "orch1"


def test_archived_or_dead_target_never_receives(env: dict[str, str]) -> None:
    at(env, "+1m", "p", "--to", "orch")
    set_sessions(
        env,
        [
            {"id": "orch1", "name": "orch", "archived": True},
            {"id": "d", "name": "orch", "status": "dead"},
        ],
    )
    assert zr(env, "2026-12-07T10:05:00", "tick").returncode == 1
    assert sends(env) == []
    assert "no live session" in str(once_jobs(env)[0]["reason"])


def test_unresolved_falls_back_to_chief_after_an_hour(env: dict[str, str]) -> None:
    at(env, "+1m", "p", "--to", "orch")
    set_sessions(env, [{"id": "c1", "name": "chief", "status": "idle"}])
    assert zr(env, "2026-12-07T10:05:00", "tick").returncode == 1
    assert zr(env, "2026-12-07T11:04:00", "tick").returncode == 1
    assert sends(env) == []
    assert zr(env, "2026-12-07T11:05:30", "tick").returncode == 0
    (_, sid, text, *_rest) = sends(env)[0]
    assert sid == "c1"
    first, _, rest = text.partition("\n")
    assert first == (
        "[zen-report] once o1 undeliverable to orch (orch1): "
        "no live session named 'orch'"
    )
    assert rest.startswith("[zen-report] once o1 due 2026-12-07 10:01 (late by 1h4m)")
    job = once_jobs(env)[0]
    assert (job["status"], job["fallback"]) == ("sent", "chief")
    assert "fallback chief" in zr(env, NOW, "list", "--all").stdout


def test_fallback_needs_chief_too(env: dict[str, str]) -> None:
    at(env, "+1m", "p", "--to", "orch")
    set_sessions(env, [])
    zr(env, "2026-12-07T10:05:00", "tick")
    assert zr(env, "2026-12-07T12:00:00", "tick").returncode == 1
    job = once_jobs(env)[0]
    assert job["status"] == "pending" and "chief:" in str(job["reason"])


def test_late_suffix_threshold(env: dict[str, str]) -> None:
    at(env, "2026-12-07 10:10", "a")
    at(env, "2026-12-07 10:20", "b", "--to", "orch")
    zr(env, "2026-12-07T10:19:59", "tick")
    assert "late" not in sends(env)[0][2]
    zr(env, "2026-12-07T10:30:00", "tick")
    assert "(late by 10m)" in sends(env)[1][2]


def test_expired_job_is_missed_with_banner(env: dict[str, str]) -> None:
    at(env, "+10m", "p", "--expires", "30m")
    zr(env, "2026-12-07T10:39:00", "tick")
    assert len(sends(env)) == 1  # delivered 29 min late, inside the window
    at(env, "+10m", "q", "--expires", "30m", now="2026-12-07T11:00:00")
    assert zr(env, "2026-12-07T11:40:00", "tick").returncode == 0
    assert len(sends(env)) == 1
    assert once_jobs(env)[1]["status"] == "missed"
    assert "o2" in (Path(env["FAKE_BIN"]) / "banners").read_text()
    assert "once o2 missed" in log_text(env)


def test_expiry_wins_while_retrying(env: dict[str, str]) -> None:
    at(env, "+1m", "p", "--to", "orch", "--expires", "20m")
    set_sessions(env, [])
    zr(env, "2026-12-07T10:05:00", "tick")
    zr(env, "2026-12-07T10:30:00", "tick")
    assert once_jobs(env)[0]["status"] == "missed"


def test_never_expires_by_default(env: dict[str, str]) -> None:
    at(env, "+1m")
    zr(env, "2026-12-20T10:00:00", "tick")
    assert once_jobs(env)[0]["status"] == "sent"


def test_cancel_and_list(env: dict[str, str]) -> None:
    at(env, "+2h", "later", "--key", "k")
    at(env, "+1h", "sooner")
    out = zr(env, NOW, "list").stdout.splitlines()
    assert [line.split()[0] for line in out] == ["o2", "o1"]
    assert zr(env, NOW, "cancel", "o2").returncode == 0
    assert zr(env, NOW, "cancel", "o2").returncode == 1
    assert zr(env, NOW, "cancel", "o9").returncode == 2
    assert zr(env, "2026-12-07T13:00:00", "tick").returncode == 0
    assert [s[1] for s in sends(env)] == ["c1"]  # only o1
    rows = json.loads(zr(env, NOW, "list", "--all", "--json").stdout)
    assert {(r["id"], r["status"]) for r in rows} == {
        ("o1", "cancelled"),
        ("o2", "sent"),
    } or {(r["id"], r["status"]) for r in rows} == {("o1", "sent"), ("o2", "cancelled")}
    assert json.loads(zr(env, NOW, "list", "--json").stdout) == []
    assert zr(env, "2026-12-07T13:00:00", "cancel", "o1").returncode == 1


def test_finished_pruned_after_14_days(env: dict[str, str]) -> None:
    at(env, "+1m")
    zr(env, "2026-12-07T10:05:00", "tick")
    at(env, "+1h", "later", now="2026-12-20T10:00:00")
    assert [j["id"] for j in once_jobs(env)] == ["o1", "o2"]
    at(env, "+1h", "later2", now="2026-12-22T10:00:00")
    assert [j["id"] for j in once_jobs(env)] == ["o2", "o3"]
    assert at(env, "+1h", "z", now="2026-12-22T10:00:00").stdout.strip() == "o4"


def test_status_reports_once(env: dict[str, str]) -> None:
    assert zr(env, NOW, "status").stdout.splitlines()[-1] == "once: none"
    at(env, "2026-12-08 09:00", "p", "--to", "orch")
    assert zr(env, NOW, "status").stdout.splitlines()[-1] == (
        "once: 1 pending, next 2026-12-08 09:00 -> orch"
    )
    rows = json.loads(zr(env, NOW, "status", "--json").stdout)
    assert rows[-1]["once"]["pending"] == 1
    assert rows[-1]["once"]["next"]["due"] == "2026-12-08T09:00"


def test_idle_tick_takes_no_lock(env: dict[str, str]) -> None:
    seed(
        env,
        {
            "report-06": {"slot": f"{WED}T06:00", "result": "sent", "id": "m"},
            "report-12": {"slot": f"{WED}T12:00", "result": "sent", "id": "m"},
            "report-18": {"slot": "2026-11-17T18:00", "result": "sent", "id": "m"},
            "survey": {"slot": "2026-11-16T09:07", "result": "sent", "id": "m"},
            "board-sweep": {"slot": "2026-11-16T09:15", "result": "sent", "id": "m"},
            "am-prune": {"slot": "2026-11-15T08:30", "result": "sent", "id": "m"},
        },
    )
    at_env = {**env, "ZEN_LOCK_STATS": ""}
    zr(at_env, f"{WED}T12:30:00", "at", "2026-11-19 09:00", "p")
    stats = Path(env["HOME"]) / ".cache/zen/lock-stats.tsv"
    before = stats.read_text() if stats.exists() else ""
    assert zr(env, f"{WED}T12:40:00", "tick").returncode == 0
    assert (stats.read_text() if stats.exists() else "") == before
    zr(env, "2026-11-19T09:01:00", "tick")
    assert len(sends(env)) == 1


def test_at_racing_tick_loses_nothing(env: dict[str, str]) -> None:
    at(env, "+1m", "first")
    later = {**env, "ZEN_REPORT_NOW": "2026-12-07T10:05:00"}
    procs = [
        subprocess.Popen(
            [sys.executable, str(REPORT), *cmd],
            env=later,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        for cmd in (
            ["tick"],
            ["tick"],
            ["at", "+1m", "second"],
            ["at", "+2m", "third"],
        )
    ]
    assert [p.wait(timeout=60) for p in procs][:2] == [0, 0]
    jobs = once_jobs(env)
    assert sorted(str(j["prompt"]) for j in jobs) == ["first", "second", "third"]
    first = [s for s in sends(env) if s[2].endswith(": first")]
    assert len(first) == 1


def test_corrupt_once_is_not_overwritten(env: dict[str, str]) -> None:
    once_file(env).parent.mkdir(parents=True)
    once_file(env).write_text("{nope")
    assert at(env, "+1h").returncode == 2
    assert once_file(env).read_text() == "{nope"


def test_corrupt_once_keeps_recurring_jobs_running(env: dict[str, str]) -> None:
    once_file(env).parent.mkdir(parents=True)
    once_file(env).write_text("{nope")
    zr(env, f"{WED}T06:00:30", "tick")
    assert len(sent(env, "report-06")) == 1
    assert zr(env, NOW, "status").returncode == 0


def test_missing_cli_falls_back_to_chief(spawn_env: dict[str, str]) -> None:
    Path(spawn_env["FAKE_BIN"], "claude").unlink()
    result = zr(spawn_env, f"{WED}T06:00:30", "tick")
    assert result.returncode == 0, result.stderr
    assert not spawns(spawn_env)
    assert len(sent(spawn_env, "report-06")) == 1
    assert "claude: CLI not found on PATH" in log_text(spawn_env)


def test_launchd_path_has_cargo_bin(tmp_path: Path) -> None:
    link = Path(__file__).resolve().parent.parent / "launchd" / "link"
    env = {**os.environ, "HOME": str(tmp_path)}
    subprocess.run(
        ["bash", str(link), "--render-only", str(tmp_path)], env=env, check=True
    )
    plist = (tmp_path / "local.zen.report.plist").read_text()
    assert f"{tmp_path}/.cargo/bin" in plist


# The 06h job as it reads outside a night.
DAY_PROMPT = (
    "Write the 06h report as a zen-inbox note: plan for the day and the path (board "
    "In Progress, To Do by priority, Human Only steps, open decisions). Also run "
    "`zen-route models --json` and quote every line of its `note` under a Models "
    "heading; skip the heading when it is empty. For a `different family` line, file "
    "a zen-inbox ask unless one already exists for that model; never apply it."
)


def shift(running: bool, ended: float, stopped: float | None = None) -> str:
    """`zen-night status --json`, with the end and stop given in hours ago."""

    def ago(hours: float) -> str:
        moment = datetime.now() - timedelta(hours=hours)
        return moment.replace(microsecond=0).isoformat()

    stopped_at = None if stopped is None else ago(stopped)
    return json.dumps(
        {"shift": {"running": running, "end": ago(ended), "stopped_at": stopped_at}}
    )


@pytest.mark.parametrize(
    ("status", "code", "night"),
    [
        (shift(running=True, ended=-3), 0, True),
        (shift(running=False, ended=1), 0, True),
        (shift(running=False, ended=-3, stopped=8), 0, True),
        (shift(running=False, ended=21), 0, False),
        (shift(running=False, ended=1, stopped=13), 0, False),
        (json.dumps({"shift": None}), 0, False),
        ("", 1, False),
    ],
)
def test_report_06_writes_the_night_report_only_after_a_shift(
    tmp_path: Path, status: str, code: int, night: bool
) -> None:
    jobs = json.loads((SCRIPTS.parent / "zen.json").read_text())["report"]["jobs"]
    [prompt] = [j["prompt"] for j in jobs if j["id"] == "report-06"]
    assert prompt.startswith(DAY_PROMPT + " Night exception")
    [check] = re.findall(r"`(zen-night status [^`]*)`", prompt)
    (tmp_path / "status").write_text(status)
    stub = tmp_path / "zen-night"
    stub.write_text(f'#!/bin/sh\ncat "{tmp_path}/status"\nexit {code}\n')
    stub.chmod(0o755)
    jq = shutil.which("jq")
    assert jq, "the 06h check needs jq"
    (tmp_path / "jq").symlink_to(jq)
    done = subprocess.run(
        ["bash", "-c", check],
        env={"PATH": f"{tmp_path}:/usr/bin:/bin"},
        capture_output=True,
        check=False,
    )
    assert (done.returncode == 0) is night, done.stderr


if __name__ == "__main__":
    sys.exit(pytest.main([__file__, "-q", *sys.argv[1:]]))
