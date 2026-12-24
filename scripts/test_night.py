#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = [
#     "typer>=0.12",
#     "pytest>=8.0",
# ]
# ///
"""Tests for scripts/night.py. Every tool it calls is a stand-in on PATH.

Run with:  uv run scripts/test_night.py
"""

from __future__ import annotations

import fcntl
import hashlib
import importlib.util
import json
import os
import shutil
import signal
import sqlite3
import subprocess
import sys
import time
from dataclasses import dataclass
from datetime import datetime, timedelta
from pathlib import Path

import pytest

HERE = Path(__file__).resolve().parent
REPO = HERE.parent
# Resolved before HOME moves.
REAL_INBOX = shutil.which("zen-inbox")

_spec = importlib.util.spec_from_file_location("night", HERE / "night.py")
assert _spec is not None and _spec.loader is not None
night = importlib.util.module_from_spec(_spec)
sys.modules["night"] = night
_spec.loader.exec_module(night)
REAL_AGENT_REASON = night.agent_reason
REAL_COMMAND_OF = night.command_of

EVENING = "2030-03-04T22:10:00"

STUB = r"""#!{python} -S
import json, os, sys, time
from pathlib import Path

root = Path(os.environ["NIGHT_FAKE_DIR"])
name = Path(sys.argv[0]).name
args = sys.argv[1:]
with open(root / "calls.log", "a") as f:
    f.write(json.dumps([name, *args]) + "\n")
replies = json.loads((root / "replies.json").read_text())


def reply(key):
    r = replies.get(key, {{"out": "[]"}})
    time.sleep(r.get("sleep", 0))
    sys.stdout.write(r.get("out", ""))
    sys.stderr.write(r.get("err", ""))
    sys.exit(r.get("code", 0))


if name == "aws":
    reply("aws " + args[args.index("--profile") + 1])
if name in ("zen-board", "zen-inbox"):
    reply(name + " " + args[0])
if name == "agent-manager":
    reply(name)
if name == "zen-report":
    # Like the real one: under the lock wrapper's marker it prints nothing.
    if "ZEN_REPORT_LOCKED" in os.environ or "ZEN_REPORT_OUT" in os.environ:
        sys.exit(0)
    path = root / "jobs.json"
    jobs = json.loads(path.read_text()) if path.exists() else []
    if args[0] == "list":
        # "stale_list" lists sent jobs too, as if they fired right after.
        print(json.dumps([j for j in jobs
                          if j["status"] == "pending" or replies.get("stale_list")]))
    elif args[0] == "at":
        key = args[args.index("--key") + 1]
        if key in replies.get("fail_keys", []):
            sys.exit("zen-report: no live session named 'chief'")
        job = {{"id": f"o{{len(jobs) + 1}}", "due": args[1], "key": key,
               "to": args[args.index("--to") + 1], "prompt": args[-1],
               "status": "pending"}}
        jobs.append(job)
        print(json.dumps(job, indent=2))
    elif args[0] == "cancel":
        for j in jobs:
            if j["id"] == args[1] and j["status"] == "pending":
                j["status"] = "cancelled"
                print(json.dumps(j))
                break
        else:
            done = next((j for j in jobs if j["id"] == args[1]), None)
            state = done["status"] if done else "unknown"
            sys.exit(f"zen-report: {{args[1]}} already {{state}}\nzen-lock: exit 1")
    path.write_text(json.dumps(jobs))
    sys.exit(0)
if name == "caffeinate":
    time.sleep(30)
sys.exit(0)
"""

TOOLS = [
    "agent-manager",
    "zen-board",
    "zen-inbox",
    "zen-report",
    "aws",
    "caffeinate",
    "terminal-notifier",
    "osascript",
    "afplay",
    "zen-bell",
    "notify-send",
]


def session(name: str, **extra: object) -> dict[str, object]:
    return {
        "id": f"id-{name}",
        "name": name,
        "group": "me",
        "status": "working",
        "running": True,
        "archived": False,
        "directory": "/tmp/repo",
    } | extra


def task(num: int, status: str = "🧱 To Do", **extra: object) -> dict[str, object]:
    return {
        "id": num,
        "title": f"Made-up task {num}",
        "status": status,
        "project": "Sample",
        "tags": [],
        "priority": None,
        "url": f"https://example.invalid/t-{num:032x}",
    } | extra


@dataclass
class Night:
    root: Path
    home: Path
    db: Path
    monkeypatch: pytest.MonkeyPatch
    capsys: pytest.CaptureFixture[str]
    pages: dict[str, list]

    def reply(self, key: str, out: object = None, **extra: object) -> None:
        path = self.root / "replies.json"
        data = json.loads(path.read_text())
        entry: dict[str, object] = dict(extra)
        if out is not None:
            entry["out"] = out if isinstance(out, str) else json.dumps(out)
        data[key] = entry
        path.write_text(json.dumps(data))

    def set(self, key: str, value: object) -> None:
        path = self.root / "replies.json"
        data = json.loads(path.read_text())
        data[key] = value
        path.write_text(json.dumps(data))

    def clock(self, value: str) -> None:
        """Move the clock; the status line keeps writing the usage file."""
        self.monkeypatch.setenv("ZEN_NIGHT_NOW", value)
        path = self.home / ".cache/zen/claude-quota.json"
        if path.exists():
            self.quota_updated(datetime.fromisoformat(value))

    def quota_updated(self, moment: datetime | None) -> None:
        path = self.home / ".cache/zen/claude-quota.json"
        data = json.loads(path.read_text())
        data.pop("updated_at", None)
        if moment:
            data["updated_at"] = int(moment.timestamp())
        path.write_text(json.dumps(data))

    def sessions(self, *rows: dict[str, object]) -> None:
        self.reply("agent-manager", [session("chief", group="chief"), *rows])

    def run(self, *args: str) -> tuple[int, str]:
        code = night.main(list(args))
        out = self.capsys.readouterr()
        return code, out.out + out.err

    def begin(self, *args: str) -> None:
        """Start a shift without spawning a process per round."""
        with self.monkeypatch.context() as patch:
            patch.setattr(night, "arm", lambda moment, end: "o0")
            patch.setattr(night, "keep_awake", lambda seconds: None)
            code, out = self.run("start", *args)
        assert code == 0, out

    def round(self) -> dict:
        code, out = self.run("round", "--json")
        assert code == 0, out
        return json.loads(out)

    def calls(self, tool: str) -> list[list[str]]:
        log = self.root / "calls.log"
        lines = log.read_text().splitlines() if log.exists() else []
        return [c[1:] for c in map(json.loads, lines) if c[0] == tool]

    def jobs(self) -> list[dict]:
        path = self.root / "jobs.json"
        return json.loads(path.read_text()) if path.exists() else []

    def quota(
        self, five: int, week: int = 10, resets: str = "2031-01-01T00:00"
    ) -> None:
        stamp = int(datetime.fromisoformat(resets).timestamp())
        path = self.home / ".cache/zen/claude-quota.json"
        path.parent.mkdir(parents=True, exist_ok=True)
        window = {"used_percentage": five, "resets_at": stamp}
        other = {"used_percentage": week, "resets_at": stamp}
        data = {"five_hour": window, "seven_day": other}
        clock = os.environ.get("ZEN_NIGHT_NOW", EVENING)
        data["updated_at"] = int(datetime.fromisoformat(clock).timestamp())
        path.write_text(json.dumps(data))

    def machine(self, load: float = 5.0, disk_gb: float = 100.0) -> None:
        self.monkeypatch.setattr(night, "load5", lambda: load)
        self.monkeypatch.setattr(night, "free_bytes", lambda: int(disk_gb * 10**9))

    def state(self) -> dict:
        return json.loads((self.home / ".cache/zen/night/current.json").read_text())


@pytest.fixture(scope="session")
def bin_dir(tmp_path_factory: pytest.TempPathFactory) -> Path:
    """One set of stubs: macOS scans each new executable on its first run."""
    folder = tmp_path_factory.mktemp("bin")
    stub = STUB.format(python=sys.executable)
    for tool in TOOLS:
        path = folder / tool
        path.write_text(stub)
        path.chmod(0o755)
    return folder


@pytest.fixture
def env(
    bin_dir: Path,
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
):
    root, home = tmp_path / "fake", tmp_path / "home"
    for d in (root, home):
        d.mkdir()
    monkeypatch.setenv("NIGHT_FAKE_DIR", str(root))
    (root / "replies.json").write_text("{}")
    vault = home / "vault"
    (vault / "config").mkdir(parents=True)
    (home / ".claude").mkdir()
    (home / ".claude/second-brain.json").write_text(json.dumps({"vault": str(vault)}))
    (vault / "config/zen-flow.json").write_text(
        json.dumps({"board": {"tasks_data_source": "made-up"}, "projects": []})
    )
    db = tmp_path / "zen-flow.db"
    sqlite3.connect(db).close()
    monkeypatch.setenv("HOME", str(home))
    monkeypatch.setenv("PATH", f"{bin_dir}:/usr/bin:/bin")
    monkeypatch.setenv("ZEN_FLOW_DB", str(db))
    monkeypatch.setenv("NOTION_TOKEN", "made-up")
    for name in (
        "AGENT_MANAGER_SESSION_ID",
        "CLAUDECODE",
        "XDG_CONFIG_HOME",
        "ZEN_NTFY_TOPIC",
        "ZEN_BOARD_NOW",
    ):
        monkeypatch.delenv(name, raising=False)
    monkeypatch.setattr(
        night,
        "process_table",
        lambda: ["zen-inbox watch", "bash /x/zen-resume-watch"],
    )
    pages: dict[str, list] = {}

    def transport(method, url, data, headers):
        assert method == "GET", f"round wrote to the board: {method} {url}"
        page = url.split("/blocks/")[1].split("/")[0]
        return 200, {}, json.dumps({"results": pages.get(page, [])}).encode()

    monkeypatch.setattr(night.board, "transport", transport)
    # A stub cannot take caffeinate's argv, so what ps would show is recorded.
    commands: dict[int, str] = {}
    keep_awake = night.keep_awake

    def keep(seconds: int) -> int | None:
        pid = keep_awake(seconds)
        if pid:
            commands[pid] = f"caffeinate -i -t {seconds}"
        return pid

    monkeypatch.setattr(night, "keep_awake", keep)
    monkeypatch.setattr(night, "command_of", lambda pid: commands.get(pid, ""))
    monkeypatch.setattr(night, "agent_reason", lambda: None)
    fixture = Night(root, home, db, monkeypatch, capsys, pages)
    fixture.clock(EVENING)
    fixture.machine()
    fixture.quota(10)
    fixture.sessions()
    yield fixture
    state = home / ".cache/zen/night/current.json"
    if state.exists():
        try:
            pid = json.loads(state.read_text()).get("caffeinate_pid")
        except ValueError:
            pid = None
        if pid:
            try:
                os.killpg(pid, signal.SIGKILL)
            except (ProcessLookupError, PermissionError):
                pass


def blocks(*spec: tuple[str, str]) -> list[dict]:
    return [
        {"type": kind, kind: {"rich_text": [{"plain_text": text}], "checked": False}}
        for kind, text in spec
    ]


def page(num: int) -> str:
    return f"{num:032x}"


def ids(listing: dict) -> list[int]:
    assert "unknown" not in listing, listing
    return [item["id"] for item in listing["items"]]


# --------------------------------------------------------------------------- #
# start and stop                                                              #
# --------------------------------------------------------------------------- #


def test_start_arms_every_round_across_midnight_and_stop_cancels(env: Night) -> None:
    code, out = env.run("start")
    assert code == 0, out
    jobs = env.jobs()
    assert [j["due"] for j in jobs[:4]] == [
        "2030-03-04 22:30", "2030-03-04 23:00", "2030-03-04 23:30", "2030-03-05 00:00",
    ]  # fmt: skip
    assert jobs[-1]["due"] == "2030-03-05 09:00"
    assert len(jobs) == 22
    assert {j["to"] for j in jobs} == {"chief"}
    assert jobs[0]["key"] == "night-2230"
    assert jobs[0]["prompt"] == (
        "[night-shift] round 22:30, until 09:00. Read "
        "~/.claude/skills/night-shift/SKILL.md, then run zen-night round."
    )
    for _ in range(100):
        if env.calls("caffeinate"):
            break
        time.sleep(0.05)
    assert [c[0] for c in env.calls("caffeinate")] == ["-i"]

    code, out = env.run("start")
    assert code == 0 and "already running" in out
    assert len(env.jobs()) == 22 and len(env.calls("caffeinate")) == 1
    assert env.state()["caffeinate_pid"]

    pid = env.state()["caffeinate_pid"]
    code, out = env.run("stop")
    assert code == 0, out
    assert {j["status"] for j in env.jobs()} == {"cancelled"}
    for _ in range(100):
        try:
            if os.waitpid(pid, os.WNOHANG) != (0, 0):
                break
        except ChildProcessError:  # already reaped by a later Popen
            break
        time.sleep(0.05)
    else:
        pytest.fail("caffeinate still runs")
    assert env.state()["stopped_at"]


def test_start_until_and_next_day(env: Night) -> None:
    env.clock("2030-03-05T01:00:00")
    code, out = env.run("start", "--until", "02:00")
    assert code == 0, out
    assert [j["due"] for j in env.jobs()] == ["2030-03-05 01:30", "2030-03-05 02:00"]


def test_failed_arm_names_the_round_and_keeps_the_rest(env: Night) -> None:
    env.set("fail_keys", ["night-0200"])
    code, out = env.run("start")
    assert code == 1 and "02:00" in out
    assert len(env.jobs()) == 21
    assert env.run("stop")[0] == 0
    assert {j["status"] for j in env.jobs()} == {"cancelled"}


def test_dry_run_writes_and_arms_nothing(env: Night) -> None:
    env.monkeypatch.setenv("CLAUDECODE", "1")
    before = sorted(p for p in env.home.rglob("*"))
    env.reply("zen-board check", [task(10)])
    code, out = env.run("start", "--dry-run")
    assert code == 0, out
    assert "22 rounds" in out and "dry run" in out
    assert sorted(p for p in env.home.rglob("*")) == before
    assert env.calls("zen-report") == [] and env.calls("caffeinate") == []
    assert env.db.stat().st_size == 0


def test_only_chief_or_the_user_may_start(env: Night) -> None:
    env.reply("agent-manager", [session("chief", group="chief"), session("x-1")])
    env.monkeypatch.setenv("AGENT_MANAGER_SESSION_ID", "id-x-1")
    assert env.run("start")[0] == 2
    env.monkeypatch.delenv("AGENT_MANAGER_SESSION_ID")
    env.monkeypatch.setattr(night, "agent_reason", REAL_AGENT_REASON)
    env.monkeypatch.setenv("CLAUDECODE", "1")
    assert env.run("start")[0] == 2
    assert env.jobs() == []
    env.monkeypatch.setenv("AGENT_MANAGER_SESSION_ID", "id-chief")
    assert env.run("start")[0] == 0


def test_start_checks_are_printed(env: Night) -> None:
    config = env.home / ".config/zen/config.json"
    config.parent.mkdir(parents=True)
    env.monkeypatch.setattr(night, "process_table", lambda: ["claude zen-inbox watch"])
    _, out = env.run("start", "--dry-run")
    assert "aws: skipped (night.aws_profiles not set)" in out
    assert "cockpit: not running" in out and "resume-watch: not running" in out

    config.write_text(json.dumps({"night": {"aws_profiles": ["alpha", "beta"]}}))
    env.reply("aws alpha", "{}")
    env.reply("aws beta", "", code=255, err="expired\n")
    _, out = env.run("start", "--dry-run")
    assert "aws alpha: ok" in out and "aws beta: login failed" in out


# --------------------------------------------------------------------------- #
# round: the lists                                                            #
# --------------------------------------------------------------------------- #


def test_in_flight_and_forgotten_match_whole_numbers(env: Night) -> None:
    env.begin()
    env.reply(
        "zen-board check",
        [task(149, "In Progress"), task(1492, "In Progress"), task(7, "In Progress")],
    )
    env.sessions(
        *[
            session("1492-thing"),
            session("7-old", status="dead"),
            session("report-06-0149", status="working"),
        ]
    )
    got = env.round()
    assert [(i["id"], i["session"]) for i in got["in_flight"]["items"]] == [
        (1492, "1492-thing"),
        (7, "7-old"),
    ]
    assert ids(got["forgotten"]) == [149, 7]


def test_list_four_filters_and_order(env: Night) -> None:
    env.begin()
    env.reply(
        "zen-board check",
        [
            task(10),
            task(11),
            task(12, tags=["Human Only"]),
            task(13),
            task(14, "Blocked"),
            task(15, priority="High"),
            task(16),
            task(17),
        ],
    )
    env.reply("zen-inbox list", [{"status": "open", "task": "13", "id": "d13.1"}])
    env.pages.update(
        {
            page(10): blocks(
                ("heading_2", "Your part (Human Only)"),
                ("to_do", "a"),
                ("to_do", "b"),
                ("to_do", "c"),
                ("heading_2", "Goal"),
                ("to_do", "d"),
            ),
            page(11): blocks(("to_do", "a"), ("to_do", "b")),
            page(15): blocks(*[("to_do", "x")] * 9),
            page(16): blocks(("paragraph", "a long page " * 9), ("to_do", "a")),
            page(17): blocks(("to_do", "a")),
        }
    )
    env.run("mark", "11", "skipped", "waits for a date")
    got = env.round()
    assert ids(got["new"]) == [15, 17, 10, 16]
    assert got["new"]["items"][2]["open_todos"] == 1


def test_marks_leave_the_lists(env: Night) -> None:
    env.begin()
    env.reply("zen-board check", [task(20), task(21, "In Progress"), task(22)])
    env.reply("zen-board stale", [task(22) | {"last_note": None, "age_days": 30}])
    for num in ("20", "#21", "22"):
        assert env.run("mark", num, "done")[0] == 0
    got = env.round()
    assert ids(got["new"]) == ids(got["forgotten"]) == ids(got["stale"]) == []


def test_mark_needs_a_reason_and_a_shift(env: Night) -> None:
    assert env.run("mark", "20", "done")[0] == 1
    env.reply("zen-board check", [task(20)])
    env.begin()
    assert env.run("mark", "20", "parked")[0] == 2
    assert env.run("mark", "20", "parked", "login")[0] == 0
    assert env.state()["marks"]["20"]["why"] == "login"


def test_failing_board_is_unknown_not_empty(env: Night) -> None:
    env.begin()
    env.reply("zen-board check", "", code=1, err="zen-board: HTTP 500\n")
    env.reply("zen-board stale", "not json")
    got = env.round()
    for name in ("in_flight", "forgotten", "stale", "new"):
        assert "unknown" in got[name] and "items" not in got[name], name
    assert "HTTP 500" in got["new"]["unknown"]
    _, out = env.run("round")
    assert "New: unknown" in out


def test_hanging_tool_is_unknown_and_round_ends(env: Night) -> None:
    env.begin()
    # Wide enough for a busy machine, far below the 60 s the stubs hang.
    env.monkeypatch.setattr(night, "TOOL_TIMEOUT", 8.0)
    env.monkeypatch.setattr(night, "DEADLINE", 10.0)
    for key in ("zen-inbox list", "zen-inbox notes", "zen-board stale"):
        env.reply(key, "[]", sleep=60)
    began = time.monotonic()
    got = env.round()
    assert time.monotonic() - began < 25
    assert "timed out" in got["new"]["unknown"]
    assert "timed out" in got["stale"]["unknown"]


def test_unreadable_page_is_said(env: Night) -> None:
    env.begin()
    env.reply("zen-board check", [task(30), task(31)])
    env.pages[page(31)] = blocks(("to_do", "a"))

    def transport(method, url, data, headers):
        if page(30) in url:
            raise OSError("down")
        return 200, {}, json.dumps({"results": env.pages[page(31)]}).encode()

    env.monkeypatch.setattr(night.board, "transport", transport)
    got = env.round()
    assert ids(got["new"]) == [31, 30]
    assert got["new"]["items"][1]["open_todos"] is None


def test_last_hour_has_no_new_tasks(env: Night) -> None:
    env.begin()
    env.reply("zen-board check", [task(10)])
    env.clock("2030-03-05T08:00:00")
    got = env.round()
    assert ids(got["new"]) == [] and "last hour" in got["new"]["note"]


def test_closing_and_report_missing(env: Night) -> None:
    env.begin()
    env.clock("2030-03-05T05:00:00")
    got = env.round()
    assert got["closing"] is False and got["report_missing"] is False
    env.clock("2030-03-05T05:30:00")
    assert env.round()["closing"] is True
    env.clock("2030-03-05T06:30:00")
    got = env.round()
    assert got["report_missing"] is True and got["closing_since"] == "05:30"
    env.reply(
        "zen-inbox notes",
        [
            {
                "title": "Night report · 2030-03-05",
                "created_at": "2030-03-05T12:00:00+00:00",
            }
        ],
    )
    assert env.round()["report_missing"] is False
    env.reply("zen-inbox notes", "", code=4)
    assert env.round()["report_missing"] is None


def test_closing_is_an_hour_before_an_early_end(env: Night) -> None:
    env.begin("--until", "03:00")
    env.clock("2030-03-05T01:30:00")
    assert env.round()["closing"] is False
    env.clock("2030-03-05T02:00:00")
    assert env.round()["closing"] is True


def test_past_the_end_round_only_stops(env: Night) -> None:
    env.run("start", "--until", "00:00")
    env.clock("2030-03-05T00:00:00")
    code, out = env.run("round")
    assert code == 0 and "shift over" in out
    assert {j["status"] for j in env.jobs()} == {"cancelled"}
    assert env.state()["stopped_at"]
    assert env.calls("zen-board").count(["stale", "--days", "14", "--json"]) == 0


# --------------------------------------------------------------------------- #
# round: the limits                                                           #
# --------------------------------------------------------------------------- #


@pytest.mark.parametrize(
    ("load", "cap", "core"), [(60, 5, 3), (61, 3, 3), (150, 3, 3), (151, 3, 2)]
)
def test_load_edges(env: Night, load: int, cap: int, core: int) -> None:
    env.begin()
    env.machine(load=load)
    env.sessions(
        *[
            session(
                "101-a", directory=f"{env.home}/code/personal/core-worktrees/101-a"
            ),
            session("102-b", group="approva"),
        ]
    )
    slots = env.round()["slots"]
    assert (slots["cap"], slots["live"], slots["free"]) == (cap, 2, cap - 2)
    assert (slots["core_cap"], slots["core_live"]) == (core, 1)
    assert slots["approva_live"] == 1


def test_sessions_at_rest_take_no_slot(env: Night) -> None:
    env.begin()
    core = f"{env.home}/code/personal/core-worktrees/x"
    resting = [
        session(f"{100 + n}-r", status="finished", group="approva", directory=core)
        for n in range(10)
    ]
    env.sessions(*resting, session("201-a"), session("202-b"))
    env.reply("zen-board check", [task(10), task(100, "In Progress")])
    env.clock("2030-03-04T22:30:00")
    got = env.round()
    slots = got["slots"]
    assert (slots["live"], slots["at_rest"], slots["free"]) == (2, 10, 3)
    assert (slots["core_live"], slots["approva_live"]) == (0, 0)
    # A session at rest still holds its task.
    assert ids(got["forgotten"]) == []
    assert len(got["in_flight"]["items"]) == 1
    _, out = env.run("round")
    assert "2 working, 10 at rest" in out
    hours = json.loads(env.run("report", "--json")[1])["empty_hours"]
    assert hours["none"] == 1.5  # two rounds in one half hour, 3 free slots


@pytest.mark.parametrize(
    ("status", "working", "at_rest"),
    [
        ("starting", 1, 0),
        ("working", 1, 0),
        ("waiting", 1, 0),
        ("finished", 0, 1),
        ("idle", 0, 1),
        ("errored", 1, 0),
        ("dead", 0, 0),
        ("made-up", 1, 0),
        (None, 1, 0),
    ],
)
def test_which_statuses_take_a_slot(
    env: Night, status: str | None, working: int, at_rest: int
) -> None:
    env.begin()
    env.sessions(session("101-a", status=status))
    slots = env.round()["slots"]
    assert (slots["live"], slots["at_rest"], slots["free"]) == (
        working,
        at_rest,
        5 - working,
    )


@pytest.mark.parametrize(("disk", "builds"), [(9, False), (10, True)])
def test_disk_edges(env: Night, disk: int, builds: bool) -> None:
    env.begin()
    env.machine(disk_gb=disk)
    got = env.round()
    assert got["builds"] is builds and got["stop_new"] is False


@pytest.mark.parametrize(
    ("five", "week", "resets", "stop"),
    [
        (84, 84, "2031-01-01T00:00", False),
        (85, 10, "2031-01-01T00:00", True),
        (10, 85, "2031-01-01T00:00", True),
        (99, 99, "2030-03-04T21:00", False),
    ],
)
def test_usage_edges(env: Night, five: int, week: int, resets: str, stop: bool) -> None:
    env.begin()
    env.quota(five, week, resets)
    got = env.round()
    assert got["stop_new"] is stop, got["stop_reasons"]


def test_unmeasured_limits_stop_new(env: Night) -> None:
    env.begin()
    (env.home / ".cache/zen/claude-quota.json").unlink()
    got = env.round()
    assert got["stop_new"] is True and "unknown" in got["stop_reasons"][0]
    env.quota(1)
    env.reply("agent-manager", "", code=1)
    got = env.round()
    assert got["stop_new"] is True and got["slots"]["free"] is None


# --------------------------------------------------------------------------- #
# report                                                                      #
# --------------------------------------------------------------------------- #


def rows(db: Path) -> list[sqlite3.Row]:
    con = sqlite3.connect(db)
    con.row_factory = sqlite3.Row
    try:
        return list(con.execute("SELECT * FROM night_shifts"))
    finally:
        con.close()


def test_report_twice_one_row_gap_and_reasons(env: Night) -> None:
    env.reply("zen-board check", [task(1), task(2), task(3)])
    env.begin()
    env.reply("zen-board check", [task(1), task(4)])
    env.clock("2030-03-04T22:30:00")
    env.round()  # work is waiting: none, 5 free slots
    env.clock("2030-03-05T02:30:00")
    env.quota(90)
    env.round()  # usage limit
    env.clock("2030-03-05T03:00:00")
    env.quota(1)
    env.machine(disk_gb=5)
    env.round()  # disk
    env.machine()
    env.clock("2030-03-05T03:30:00")
    env.reply("zen-board check", [])
    env.round()  # no work
    env.reply(
        "zen-inbox list",
        [
            {"status": "open", "task": "1", "created_at": "2030-03-05T12:00:00+00:00"},
            {"status": "open", "task": "1", "created_at": "2030-03-01T12:00:00+00:00"},
        ],
    )
    env.reply("zen-board check", [task(1), task(4)])
    env.clock("2030-03-05T03:40:00")
    code, out = env.run("report", "--json")
    assert code == 0, out
    got = json.loads(out)
    assert (got["closed"], got["opened"], got["asks_waiting"]) == (2, 1, 1)
    assert got["empty_hours"] == {
        "no_work": 2.5, "usage_limit": 2.5, "disk": 2.5, "none": 2.5, "unknown": 0.0,
    }  # fmt: skip
    assert got["gaps"] == [{"start": "22:30", "end": "02:30", "minutes": 240}]
    assert env.run("report")[0] == 0
    [row] = rows(env.db)
    assert (row["closed"], row["opened"], row["empty_none"]) == (2, 1, 2.5)

    env.reply("zen-board check", "", code=1)
    code, out = env.run("report")
    assert "closed unknown" in out
    assert rows(env.db)[0]["closed"] == 2


def test_stop_writes_the_row_and_history_shows(env: Night) -> None:
    env.begin()
    env.run("stop")
    env.clock("2030-03-05T22:10:00")
    env.begin()
    env.run("stop")
    assert len(rows(env.db)) == 2
    got = json.loads(env.run("report", "--json")[1])
    assert [n["start"][:10] for n in got["history"]] == ["2030-03-04"]


def test_a_late_recount_keeps_the_nights_numbers(env: Night) -> None:
    env.reply("zen-board check", [task(1), task(2)])
    env.begin()
    env.reply("zen-board check", [task(2)])
    env.clock("2030-03-05T06:00:00")
    assert env.run("report")[0] == 0
    env.reply("zen-board check", [task(3), task(4)])
    env.clock("2030-03-05T22:00:00")
    env.begin()
    old = rows(env.db)[0]
    assert (old["closed"], old["opened"]) == (1, 0)


def test_report_never_creates_a_database(env: Night) -> None:
    env.begin()
    env.db.unlink()
    code, out = env.run("report")
    assert code == 1 and "zen-flow" in out
    assert not env.db.exists()


def test_status(env: Night) -> None:
    code, out = env.run("status", "--json")
    assert code == 0 and json.loads(out) == {"shift": None}
    env.begin()
    got = json.loads(env.run("status", "--json")[1])["shift"]
    assert got["running"] is True and got["end"] == "2030-03-05T09:00:00"
    env.run("stop")
    assert json.loads(env.run("status", "--json")[1])["shift"]["running"] is False


# --------------------------------------------------------------------------- #
# round 3                                                                     #
# --------------------------------------------------------------------------- #


def test_report_wrapper_variables_never_reach_a_child(env: Night) -> None:
    env.monkeypatch.setenv("ZEN_REPORT_LOCKED", "1")
    env.monkeypatch.setenv("ZEN_REPORT_OUT", str(env.root / "out"))
    code, out = env.run("start")
    assert code == 0, out
    assert len(env.jobs()) == 22 and env.state()["missing"] == []


@pytest.mark.parametrize("during", ["stop", "end", "restart"])
def test_a_round_overtaken_while_reading_prints_no_work(
    env: Night, during: str
) -> None:
    env.reply("zen-board check", [task(10)])
    env.begin()
    gather = night.gather

    def overtaken(state):
        got = gather(state)
        path = env.home / ".cache/zen/night/current.json"
        data = env.state()
        if during == "stop":
            data["stopped_at"] = "2030-03-04T22:30:00"
        elif during == "restart":
            data["start"] = "2030-03-04T22:29:00"
        else:
            env.clock("2030-03-05T09:00:05")
        path.write_text(json.dumps(data))
        return got

    env.monkeypatch.setattr(night, "gather", overtaken)
    env.clock("2030-03-05T08:30:00" if during == "end" else "2030-03-04T22:30:00")
    code, out = env.run("round")
    assert code == 0 and "stopped" in out and "stop_new: yes" in out
    assert "#10" not in out and "New" not in out


def test_round_json_is_json_when_stopped_over_or_broken(env: Night) -> None:
    code, out = env.run("round", "--json")
    assert code == 1 and json.loads(out.splitlines()[0])["stop_new"] is True
    env.begin()
    env.clock("2030-03-05T09:00:00")
    code, out = env.run("round", "--json")
    assert code == 0 and json.loads(out)["stopped"] is True
    code, out = env.run("round", "--json")
    assert code == 0 and json.loads(out)["stop_new"] is True


def test_a_start_killed_halfway_is_finished_by_the_next(env: Night) -> None:
    arm = night.arm
    armed: list[datetime] = []

    def dying(moment, end):
        if len(armed) == 5:
            raise KeyboardInterrupt
        armed.append(moment)
        return arm(moment, end)

    with env.monkeypatch.context() as patch:
        patch.setattr(night, "arm", dying)
        with pytest.raises(KeyboardInterrupt):
            env.run("start")
    state = env.state()
    assert len(state["jobs"]) == 5 and len(state["missing"]) == 17
    assert not state.get("caffeinate_pid")

    code, out = env.run("start")
    assert code == 0, out
    assert len(env.jobs()) == 22 and env.state()["missing"] == []
    assert env.state()["caffeinate_pid"]


def test_a_second_start_names_what_it_cannot_arm(env: Night) -> None:
    env.set("fail_keys", ["night-0200"])
    assert env.run("start")[0] == 1
    code, out = env.run("start")
    assert code == 1 and "02:00" in out and len(env.jobs()) == 21
    env.set("fail_keys", [])
    assert env.run("start")[0] == 0 and len(env.jobs()) == 22


@pytest.mark.parametrize("key", ["agent-manager", "zen-board check", "zen-inbox list"])
def test_an_item_that_is_no_object_is_unknown(env: Night, key: str) -> None:
    env.begin()
    env.reply(key, [session("chief", group="chief"), "oops"])
    got = env.round()
    assert "unknown" in got["new"]


def test_a_session_list_without_a_live_chief_is_unknown(env: Night) -> None:
    env.begin()
    env.reply("agent-manager", [session("chief", group="chief", status="dead")])
    got = env.round()
    assert got["stop_new"] is True and got["slots"]["free"] is None
    assert "no live chief" in got["new"]["unknown"]
    assert got["orchestrator"] == "unknown"


@pytest.mark.parametrize("age", [None, -5, 61])
def test_usage_that_is_missing_future_or_old_is_unknown(
    env: Night, age: int | None
) -> None:
    env.begin()
    env.quota(10, resets="2030-03-04T21:00")
    now = datetime.fromisoformat(EVENING)
    env.quota_updated(None if age is None else now - timedelta(minutes=age))
    got = env.round()
    assert got["usage"] == {"five_hour": None, "week": None}
    assert got["stop_new"] is True


def test_usage_sixty_minutes_old_counts_and_null_does_not(env: Night) -> None:
    env.begin()
    env.quota(40)
    env.quota_updated(datetime.fromisoformat(EVENING) - timedelta(minutes=60))
    assert env.round()["usage"]["five_hour"] == 40
    path = env.home / ".cache/zen/claude-quota.json"
    data = json.loads(path.read_text())
    past = int(datetime.fromisoformat("2030-03-04T21:00").timestamp())
    data["five_hour"] = {"used_percentage": None, "resets_at": past}
    path.write_text(json.dumps(data))
    assert env.round()["usage"]["five_hour"] is None


def test_the_hooks_agent_check_is_what_refuses(env: Night, tmp_path: Path) -> None:
    env.monkeypatch.undo()
    for name in night.board.AGENT_ENV:
        env.monkeypatch.delenv(name, raising=False)
    fake = tmp_path / "ps-bin"
    fake.mkdir()
    ps = fake / "ps"
    env.monkeypatch.setenv("PATH", f"{fake}:/usr/bin:/bin")

    def tree(body: str) -> str | None:
        ps.write_text(f"#!/bin/sh\n{body}\n")
        ps.chmod(0o755)
        return night.agent_reason()

    assert tree("echo '1 -zsh'") is None
    assert "inside /x/claude" in (tree("echo '1 /x/claude --resume'") or "")
    assert "unreadable" in (tree("exit 1") or "")
    env.monkeypatch.setenv("AGENT_MANAGER_AGENT_PID", "4")
    assert "AGENT_MANAGER_AGENT_PID" in (tree("echo '1 -zsh'") or "")


@pytest.mark.parametrize(
    "why", ["AGENT_MANAGER_AGENT_PID is set", "inside claude (pid 4)"]
)
def test_no_session_id_and_an_agent_above_is_refused(env: Night, why: str) -> None:
    env.monkeypatch.setattr(night, "agent_reason", lambda: why)
    code, out = env.run("start")
    assert code == 2 and why in out and env.jobs() == []


def sleeper() -> subprocess.Popen:
    return subprocess.Popen(["/bin/sleep", "30"], start_new_session=True)


@pytest.mark.parametrize(
    ("line", "killed"),
    [
        ("caffeinate -i -t 600", True),
        ("/usr/bin/caffeinate -i -t 600", True),
        ("caffeinate -i -t 601", False),
        ("claude run caffeinate -i -t 600", False),
        ("caffeinate -i -t 600 and more", False),
        ("", False),
    ],
)
def test_only_the_exact_caffeinate_is_killed(
    env: Night, line: str, killed: bool
) -> None:
    proc = sleeper()
    try:
        env.monkeypatch.setattr(night, "command_of", lambda pid: line)
        night.release_awake(proc.pid, 600)
        if killed:
            assert proc.wait(timeout=10) != 0
        else:
            time.sleep(0.2)
            assert proc.poll() is None
    finally:
        proc.kill()
        proc.wait()


@pytest.mark.parametrize("content", [None, "{broken"])
def test_stop_without_a_readable_shift_cancels_by_key(
    env: Night, content: str | None
) -> None:
    (env.root / "jobs.json").write_text(
        json.dumps(
            [
                {"id": "o1", "key": "night-0100", "status": "pending"},
                {"id": "o2", "key": "other", "status": "pending"},
            ]
        )
    )
    if content:
        path = env.home / ".cache/zen/night/current.json"
        path.parent.mkdir(parents=True)
        path.write_text(content)
    code, out = env.run("stop")
    assert code == (1 if content else 0), out
    assert [j["status"] for j in env.jobs()] == ["cancelled", "pending"]


def test_stop_cancels_a_stray_night_job_by_key(env: Night) -> None:
    env.begin()
    (env.root / "jobs.json").write_text(
        json.dumps([{"id": "o9", "key": "night-0100", "status": "pending"}])
    )
    assert env.run("stop")[0] == 0
    assert env.jobs()[0]["status"] == "cancelled"


def test_already_sent_is_not_a_failed_cancel(env: Night) -> None:
    env.begin()
    (env.root / "jobs.json").write_text(
        json.dumps([{"id": "o1", "key": "night-0100", "status": "sent"}])
    )
    env.set("stale_list", True)
    code, out = env.run("stop")
    assert code == 0, out


def test_hours_count_once_per_half_hour(env: Night) -> None:
    env.reply("zen-board check", [task(10)])
    env.begin()
    for moment in ("22:30:00", "22:31:00", "22:59:00", "23:00:00"):
        env.clock(f"2030-03-04T{moment}")
        env.round()
    got = json.loads(env.run("report", "--json")[1])
    assert got["empty_hours"]["none"] == 5.0  # two half hours, 5 free each


def test_a_report_does_not_recount_an_early_stop(env: Night) -> None:
    env.reply("zen-board check", [task(1), task(2)])
    env.begin()
    env.reply("zen-board check", [task(2)])
    env.clock("2030-03-04T23:00:00")
    assert env.run("stop")[0] == 0
    env.reply("zen-board check", [])
    env.clock("2030-03-04T23:05:00")
    assert env.run("report")[0] == 0
    assert rows(env.db)[0]["closed"] == 1


def test_stop_still_updates_the_report_row(env: Night) -> None:
    env.reply("zen-board check", [task(1), task(2)])
    env.begin()
    env.clock("2030-03-05T06:00:00")
    env.run("report")
    env.reply("zen-board check", [])
    env.clock("2030-03-05T07:00:00")
    env.run("stop")
    assert rows(env.db)[0]["closed"] == 2


def test_a_locked_database_at_stop_says_what_to_run(env: Night) -> None:
    env.begin()
    holder = sqlite3.connect(env.db)
    holder.execute("BEGIN EXCLUSIVE")
    try:
        code, out = env.run("stop")
    finally:
        holder.close()
    assert code == 1 and "run `zen-night report`" in out


def test_mark_refuses_only_a_malformed_number(env: Night) -> None:
    env.reply("zen-board check", [task(14)])
    env.begin()
    assert env.run("mark", "14a", "done")[0] == 2
    code, out = env.run("mark", "#14", "done")
    assert code == 0 and "warning" not in out
    env.reply("zen-board check", [task(15)])
    code, out = env.run("mark", "15", "done")  # opened during the night
    assert code == 0 and "warning" not in out
    code, out = env.run("mark", "99", "done")
    assert code == 0 and "warning: #99 is on no list" in out
    env.reply("zen-board check", "", code=1)
    code, out = env.run("mark", "98", "parked", "login")
    assert code == 0 and "warning: cannot tell whether #98" in out
    assert sorted(env.state()["marks"]) == ["14", "15", "98", "99"]
    env.run("stop")
    code, out = env.run("mark", "14", "done")
    assert code == 1 and "stopped" in out


def test_kept_slots_are_in_the_json(env: Night) -> None:
    env.begin()
    assert env.round()["slots"]["approva_kept"] == 2


def test_the_shift_lock_excludes_a_second_holder(env: Night) -> None:
    path = night.cache_dir() / "lock"
    with night.locked(), open(path) as other, pytest.raises(BlockingIOError):
        fcntl.flock(other, fcntl.LOCK_EX | fcntl.LOCK_NB)


def test_start_closes_a_night_no_round_closed(env: Night) -> None:
    env.run("start")
    env.clock("2030-03-05T22:10:00")
    env.begin()
    assert [r["start"][:10] for r in rows(env.db)] == ["2030-03-04"]
    assert {j["status"] for j in env.jobs()} == {"cancelled"}


@pytest.mark.parametrize(
    ("name", "reason"),
    [("load5", "load unknown"), ("free_bytes", "free disk unknown")],
)
def test_an_unmeasured_machine_stops_new(env: Night, name: str, reason: str) -> None:
    env.begin()

    def broken():
        raise OSError("no")

    env.monkeypatch.setattr(night, name, broken)
    got = env.round()
    assert got["stop_new"] is True and reason in got["stop_reasons"]


def test_an_answered_ask_is_not_open(env: Night) -> None:
    env.reply("zen-board check", [task(13)])
    env.begin()
    env.reply(
        "zen-inbox list",
        [{"status": "answered", "task": "13", "created_at": "2030-03-05T12:00:00Z"}],
    )
    assert ids(env.round()["new"]) == [13]
    got = json.loads(env.run("report", "--json")[1])
    assert got["asks_waiting"] == 0


# --------------------------------------------------------------------------- #
# the pre-push hook's agent check                                             #
# --------------------------------------------------------------------------- #


def test_the_pin_matches_the_real_hook() -> None:
    """Fails on a hook edit: read it, then update night.HOOK_SHA256."""
    text = night.hook_functions((REPO / "git/hooks/pre-push").read_text())
    assert hashlib.sha256(text.encode()).hexdigest() == night.HOOK_SHA256


def check_with_hook(env: Night, tmp_path: Path, text: str | None) -> str | None:
    hook = tmp_path / "pre-push"
    if text is not None:
        hook.write_text(text)
    env.monkeypatch.setattr(night, "HOOK", hook)
    for name in night.board.AGENT_ENV:
        env.monkeypatch.delenv(name, raising=False)
    return REAL_AGENT_REASON()


@pytest.mark.parametrize("text", [None, "", "#!/bin/bash\nexit 0\n"])
def test_a_missing_or_empty_hook_refuses(
    env: Night, tmp_path: Path, text: str | None
) -> None:
    why = check_with_hook(env, tmp_path, text)
    assert why is not None and "HOOK_SHA256" in why


@pytest.mark.parametrize(
    ("old", "new"),
    [
        ("agent_reason() {\n", "agent_reason() {\n\ttouch MARKER\n"),
        ("agent_in() {\n", "agent_in() {\n\ta_new_helper\n"),
        (
            "# One line per gated ref",
            "agent_reason() {\n\ttouch MARKER\n\treturn 1\n}\n# One line",
        ),
        (
            "\treturn 1\n}\n\n# One line",
            "\treturn 1\n} # end\ntouch MARKER\n# One line",
        ),
    ],
)
def test_a_changed_hook_refuses_and_runs_nothing(
    env: Night, tmp_path: Path, old: str, new: str
) -> None:
    real = (REPO / "git/hooks/pre-push").read_text()
    assert real.count(old) == 1
    marker = tmp_path / "ran"
    text = real.replace(old, new.replace("MARKER", str(marker)))
    why = check_with_hook(env, tmp_path, text)
    assert why is not None and "HOOK_SHA256" in why
    assert not marker.exists()


@pytest.mark.parametrize("code", [0, 2, 3, 127])
def test_only_exit_one_means_the_user(env: Night, tmp_path: Path, code: int) -> None:
    fake = tmp_path / "bash-bin"
    fake.mkdir()
    (fake / "bash").write_text(f"#!/bin/sh\nexit {code}\n")
    (fake / "bash").chmod(0o755)
    env.monkeypatch.setenv("PATH", f"{fake}:/usr/bin:/bin")
    assert REAL_AGENT_REASON() is not None
    (fake / "bash").write_text("#!/bin/sh\nexit 1\n")
    assert REAL_AGENT_REASON() is None


def test_stop_without_state_warns_about_caffeinate(env: Night) -> None:
    code, out = env.run("stop")
    assert code == 0 and "caffeinate may still hold" in out
    path = env.home / ".cache/zen/night/current.json"
    path.write_text("{broken")
    code, out = env.run("stop")
    assert code == 1 and "caffeinate may still hold" in out


def test_until_on_a_running_shift_is_said_to_be_ignored(env: Night) -> None:
    env.begin()
    code, out = env.run("start")
    assert code == 0 and "--until" not in out
    code, out = env.run("start", "--until", "07:00")
    assert code == 0 and "--until 07:00 ignored" in out and "09:00" in out
    assert env.state()["end"] == "2030-03-05T09:00:00"


def test_command_of_reads_the_real_ps(env: Night) -> None:
    proc = sleeper()
    try:
        assert REAL_COMMAND_OF(proc.pid) == "/bin/sleep 30"
    finally:
        proc.kill()
        proc.wait()
    assert REAL_COMMAND_OF(proc.pid) == ""


# --------------------------------------------------------------------------- #
# the inbox's database                                                        #
# --------------------------------------------------------------------------- #


def seed_inbox(db: Path, upto: int) -> None:
    folder = REPO / "zen/crates/zen-flowdb/src/inbox"
    con = sqlite3.connect(db)
    for step in range(1, upto + 1):
        con.executescript((folder / f"v{step:02}.sql").read_text())
    con.execute(f"PRAGMA user_version = {upto}")
    con.commit()
    con.close()


def version(db: Path) -> int:
    con = sqlite3.connect(db)
    try:
        return con.execute("PRAGMA user_version").fetchone()[0]
    finally:
        con.close()


@pytest.mark.parametrize("upto", [18, 19])
def test_table_leaves_user_version_and_the_inbox_opens_it(
    env: Night, bin_dir: Path, upto: int
) -> None:
    seed_inbox(env.db, upto)
    env.begin()
    assert env.run("stop")[0] == 0
    assert version(env.db) == upto and len(rows(env.db)) == 1
    if REAL_INBOX is None:
        pytest.skip("no zen-inbox on this machine")
    done = subprocess.run(
        [REAL_INBOX, "list", "--json"],
        env={
            "HOME": str(env.home),
            "PATH": f"{bin_dir}:/usr/bin:/bin",
            "NIGHT_FAKE_DIR": str(env.root),
            "ZEN_FLOW_DB": str(env.db),
        },
        capture_output=True,
        text=True,
        timeout=60,
        check=False,
    )
    assert done.returncode == 0, done.stderr
    assert json.loads(done.stdout) == []
    assert version(env.db) >= 19 and len(rows(env.db)) == 1


if __name__ == "__main__":
    raise SystemExit(
        pytest.main([__file__, "-q", "-p", "no:cacheprovider", *sys.argv[1:]])
    )
