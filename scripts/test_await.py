#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = [
#     "typer>=0.12",
#     "pytest>=8.0",
# ]
# ///
"""Tests for scripts/await.py.

Run with:  uv run scripts/test_await.py
"""

from __future__ import annotations

import importlib.util
import json
import os
import sys
import threading
import time
from pathlib import Path

import pytest
import typer
from typer.testing import CliRunner

_spec = importlib.util.spec_from_file_location(
    "zen_await", Path(__file__).parent / "await.py"
)
assert _spec is not None and _spec.loader is not None
zen_await = importlib.util.module_from_spec(_spec)
sys.modules["zen_await"] = zen_await
_spec.loader.exec_module(zen_await)


# --------------------------------------------------------------------------- #
# Fixtures                                                                      #
# --------------------------------------------------------------------------- #


def _assistant(
    text: str, stop: str = "end_turn", msg_id: str = "m1", uuid: str = "u1"
) -> str:
    return json.dumps(
        {
            "type": "assistant",
            "uuid": uuid,
            "message": {
                "id": msg_id,
                "stop_reason": stop,
                "content": [{"type": "text", "text": text}],
            },
        }
    )


def _session(
    directory: str, status: str = "finished", sid: str = "abc123"
) -> dict[str, object]:
    return {
        "id": sid,
        "name": f"worker-{sid}",
        "directory": directory,
        "status": status,
        "agent_session_id": f"agent-{sid}",
    }


@pytest.fixture
def projects(tmp_path: Path) -> Path:
    root = tmp_path / "projects"
    root.mkdir()
    return root


def _write_transcript(root: Path, session: dict[str, object], lines: list[str]) -> Path:
    path: Path | None = zen_await.transcript_path(session, root)
    assert path is not None
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("\n".join(lines) + "\n")
    return path


@pytest.fixture
def fake_am(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Path:
    """An `agent-manager` on PATH that prints $FAKE_AM/<subcommand>.json."""
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    data = tmp_path / "am"
    data.mkdir()
    script = bin_dir / "agent-manager"
    script.write_text('#!/usr/bin/env bash\ncat "$FAKE_AM/$1.json"\n')
    script.chmod(0o755)
    monkeypatch.setenv("PATH", f"{bin_dir}{os.pathsep}{os.environ['PATH']}")
    monkeypatch.setenv("FAKE_AM", str(data))
    return data


# --------------------------------------------------------------------------- #
# classify                                                                      #
# --------------------------------------------------------------------------- #


@pytest.mark.parametrize(
    ("text", "state", "task"),
    [
        ("all green\n\nWORKER_DONE 568", "done", "568"),
        ("spec written. SPEC_READY #42", "done", "42"),
        (
            "failing: tests · tried: x · cause: y · needs: decision on #9",
            "escalation",
            "9",
        ),
        (
            "Failing — e2e\nTried — retry\nCause — flake\nNeeds — a human",
            "escalation",
            None,
        ),
        ("I made some progress on task 12", "idle", "12"),
        ("", "idle", None),
    ],
)
def test_classify(text: str, state: str, task: str | None) -> None:
    assert zen_await.classify(text) == (state, task)


def test_classify_last_marker_wins() -> None:
    assert zen_await.classify("SPEC_READY 1 then WORKER_DONE 2") == ("done", "2")


def test_escalation_needs_all_words() -> None:
    assert not zen_await.is_escalation("failing and tried, no cause")


@pytest.mark.parametrize(
    ("value", "seconds"),
    [("90s", 90), ("30m", 1800), ("4h", 14400), ("1h30m", 5400), ("15", 15)],
)
def test_parse_duration(value: str, seconds: float) -> None:
    assert zen_await.parse_duration(value) == seconds


@pytest.mark.parametrize("value", ["", "4x", "h", "1h junk"])
def test_parse_duration_rejects(value: str) -> None:
    with pytest.raises(typer.BadParameter):
        zen_await.parse_duration(value)


def test_summarize_keeps_tail() -> None:
    text = "x" * 3000 + "WORKER_DONE 1"
    out = zen_await.summarize(text)
    assert out.endswith("WORKER_DONE 1")
    assert len(out) <= zen_await.SUMMARY_MAX + 1


# --------------------------------------------------------------------------- #
# transcripts                                                                   #
# --------------------------------------------------------------------------- #


def test_project_slug() -> None:
    assert (
        zen_await.project_slug("/Users/me/code/dot-files_x.y")
        == "-Users-me-code-dot-files-x-y"
    )


def test_last_end_turn_skips_tool_use(projects: Path) -> None:
    s = _session("/repo")
    path = _write_transcript(
        projects,
        s,
        [
            _assistant("first", uuid="a", msg_id="m1"),
            _assistant("working", stop="tool_use", uuid="b", msg_id="m2"),
            "not json",
        ],
    )
    assert zen_await.last_end_turn(path) == ("a", "first")


def test_last_end_turn_joins_blocks_of_one_message(projects: Path) -> None:
    s = _session("/repo")
    path = _write_transcript(
        projects,
        s,
        [
            _assistant("part one", stop="", uuid="a", msg_id="m9"),
            _assistant("WORKER_DONE 7", uuid="b", msg_id="m9"),
        ],
    )
    assert zen_await.last_end_turn(path) == ("b", "part one\nWORKER_DONE 7")


def test_last_end_turn_ignores_sidechain(projects: Path) -> None:
    s = _session("/repo")
    side = json.loads(_assistant("subagent", uuid="z", msg_id="m2"))
    side["isSidechain"] = True
    path = _write_transcript(
        projects, s, [_assistant("main", uuid="a"), json.dumps(side)]
    )
    assert zen_await.last_end_turn(path)[1] == "main"


def test_last_end_turn_missing_file(tmp_path: Path) -> None:
    assert zen_await.last_end_turn(tmp_path / "nope.jsonl") == ("", "")


# --------------------------------------------------------------------------- #
# event_for                                                                     #
# --------------------------------------------------------------------------- #


def test_event_for_done(projects: Path) -> None:
    s = _session("/repo")
    _write_transcript(projects, s, [_assistant("ok\nWORKER_DONE 568")])
    ev = zen_await.event_for(s, projects)
    assert (ev.state, ev.task_id, ev.exit_code) == ("done", "568", 0)


def test_event_for_dead_without_marker(projects: Path) -> None:
    s = _session("/repo", status="errored")
    _write_transcript(projects, s, [_assistant("half way")])
    assert zen_await.event_for(s, projects).exit_code == 20


def test_event_for_waiting_is_idle(projects: Path) -> None:
    s = _session("/repo", status="waiting")
    _write_transcript(projects, s, [_assistant("WORKER_DONE 3")])
    ev = zen_await.event_for(s, projects)
    assert (ev.state, ev.exit_code) == ("idle", 11)
    assert ev.summary.startswith("waiting for input")


# --------------------------------------------------------------------------- #
# pi sessions (~/pi-box/agent/sessions)                                         #
# --------------------------------------------------------------------------- #

PI_DIR = "/Users/me/pi-box/work/898"


def _pi_message(entry_id: str, role: str, text: str, stop: str = "stop") -> str:
    message: dict[str, object] = {
        "role": role,
        "content": [{"type": "text", "text": text}],
        "timestamp": 1733234402000,
    }
    if role == "assistant":
        message.update(provider="venice", model="glm", stopReason=stop)
    return json.dumps(
        {
            "type": "message",
            "id": entry_id,
            "parentId": None,
            "timestamp": "2026-11-19T20:00:00.000Z",
            "message": message,
        }
    )


def _pi_session(status: str = "finished") -> dict[str, object]:
    return {**_session(PI_DIR, status=status, sid="pi1"), "tool": "pi"}


def _write_pi(root: Path, lines: list[str]) -> Path:
    path = (
        root
        / "--Users-me-pi-box-work-898--"
        / "2026-11-19T20-00-00-000Z_agent-pi1.jsonl"
    )
    path.parent.mkdir(parents=True, exist_ok=True)
    header = json.dumps(
        {"type": "session", "version": 3, "id": "agent-pi1", "cwd": PI_DIR}
    )
    path.write_text("\n".join([header, *lines]) + "\n")
    return path


def test_pi_slug_matches_pi() -> None:
    assert (
        zen_await.pi_slug("/Users/me/pi-box/work/a:b") == "--Users-me-pi-box-work-a-b--"
    )


def test_pi_transcript_path(projects: Path) -> None:
    path = _write_pi(projects, [])
    assert zen_await.transcript_path(_pi_session(), projects) == path
    other = {**_pi_session(), "agent_session_id": "agent-nope"}
    assert zen_await.transcript_path(other, projects) is None


def test_pi_transcript_path_symlinked_dir(projects: Path, tmp_path: Path) -> None:
    real = tmp_path / "real-898"
    real.mkdir()
    link = tmp_path / "link-898"
    link.symlink_to(real)
    path = projects / zen_await.pi_slug(str(real)) / "t_agent-pi1.jsonl"
    path.parent.mkdir(parents=True)
    path.write_text("")
    session = {**_pi_session(), "directory": str(link)}
    assert zen_await.transcript_path(session, projects) == path


def test_pi_transcript_path_host_pi(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setattr(Path, "home", lambda: tmp_path)
    host = tmp_path / ".pi" / "agent" / "sessions"
    path = _write_pi(host, [])
    assert zen_await.transcript_path(_pi_session()) == path


def test_pi_done_marker(projects: Path) -> None:
    _write_pi(
        projects,
        [
            _pi_message("a1", "user", "do task 898"),
            _pi_message("a2", "assistant", "fetching", stop="toolUse"),
            _pi_message("a3", "toolResult", "WORKER_DONE 1"),
            _pi_message("a4", "assistant", "RESULT.md written\nWORKER_DONE 898"),
        ],
    )
    ev = zen_await.event_for(_pi_session(), projects)
    assert (ev.state, ev.task_id, ev.exit_code) == ("done", "898", 0)


def test_pi_without_marker_is_idle(projects: Path) -> None:
    _write_pi(
        projects,
        [
            _pi_message("a1", "assistant", "WORKER_DONE 1", stop="error"),
            _pi_message("a2", "assistant", "half way on 898"),
            _pi_message("a3", "assistant", "still going", stop="toolUse"),
        ],
    )
    assert zen_await.last_reply(_pi_session(), projects) == ("a2", "half way on 898")
    ev = zen_await.event_for(_pi_session(), projects)
    assert (ev.state, ev.exit_code) == ("idle", 11)


def test_pi_without_transcript_dead(projects: Path) -> None:
    ev = zen_await.event_for(_pi_session(status="dead"), projects)
    assert (ev.state, ev.exit_code) == ("dead", 20)


def test_await_pi_session(projects: Path, fake_am: Path) -> None:
    s = _pi_session()
    _write_pi(projects, [_pi_message("a1", "assistant", "WORKER_DONE 898")])
    (fake_am / "wait.json").write_text(json.dumps({"reached": True, "session": s}))
    ev = zen_await.await_sessions([s], timeout=10, root=projects, poll=0.01)
    assert (ev.state, ev.task_id) == ("done", "898")


# --------------------------------------------------------------------------- #
# await_sessions (fake agent-manager)                                           #
# --------------------------------------------------------------------------- #


def test_await_returns_on_reached(projects: Path, fake_am: Path) -> None:
    s = _session("/repo")
    _write_transcript(projects, s, [_assistant("failing a tried b cause c needs d")])
    (fake_am / "wait.json").write_text(json.dumps({"reached": True, "session": s}))
    ev = zen_await.await_sessions([s], timeout=10, root=projects, poll=0.01)
    assert (ev.state, ev.exit_code) == ("escalation", 10)


def test_await_times_out(projects: Path, fake_am: Path) -> None:
    s = _session("/repo")
    (fake_am / "wait.json").write_text(
        json.dumps({"reached": False, "outcome": "timeout"})
    )
    ev = zen_await.await_sessions([s], timeout=0.3, root=projects, poll=0.01)
    assert (ev.state, ev.exit_code) == ("timeout", 124)


def test_await_new_ignores_stale_message(projects: Path, fake_am: Path) -> None:
    s = _session("/repo")
    _write_transcript(projects, s, [_assistant("WORKER_DONE 1")])
    (fake_am / "wait.json").write_text(json.dumps({"reached": True, "session": s}))
    ev = zen_await.await_sessions(
        [s], timeout=0.3, new_only=True, root=projects, poll=0.01
    )
    assert ev.state == "timeout"


def test_await_refused_wait_is_dead(projects: Path, fake_am: Path) -> None:
    s = _session("/repo")
    (fake_am / "wait.json").write_text("")
    (fake_am / "sessions.json").write_text(json.dumps([{**s, "archived": True}]))
    ev = zen_await.await_sessions([s], timeout=5, root=projects, poll=0.01)
    assert (ev.state, ev.exit_code) == ("dead", 20)


def test_await_refusal_from_live_session_keeps_waiting(
    projects: Path, fake_am: Path
) -> None:
    s = _session("/repo", status="working")
    (fake_am / "wait.json").write_text("")
    (fake_am / "sessions.json").write_text(json.dumps([s]))
    ev = zen_await.await_sessions([s], timeout=0.3, root=projects, poll=0.01)
    assert ev.state == "timeout"


def _reached(fake_am: Path, session: dict[str, object] | None) -> None:
    body: dict[str, object] = {"reached": True}
    if session is not None:
        body["session"] = session
    (fake_am / "wait.json").write_text(json.dumps(body))


def test_fresh_worker_keeps_waiting_until_reply(
    projects: Path, fake_am: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    s = _session("/repo", status="idle")
    monkeypatch.setattr(zen_await, "STARTUP_GRACE", 30)
    _reached(fake_am, s)
    timer = threading.Timer(
        0.4, _write_transcript, (projects, s, [_assistant("ok\nWORKER_DONE 571")])
    )
    timer.start()
    started = time.monotonic()
    ev = zen_await.await_sessions([s], timeout=10, root=projects, poll=0.01)
    timer.join()
    assert (ev.state, ev.task_id, ev.exit_code) == ("done", "571", 0)
    assert time.monotonic() - started >= 0.4


def test_fresh_worker_without_reply_goes_idle_after_grace(
    projects: Path, fake_am: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    s = _session("/repo", status="idle")
    monkeypatch.setattr(zen_await, "STARTUP_GRACE", 0.3)
    _reached(fake_am, s)
    ev = zen_await.await_sessions([s], timeout=10, root=projects, poll=0.01)
    assert (ev.state, ev.exit_code) == ("idle", 11)
    assert ev.summary.startswith("no reply yet after")


def test_fresh_worker_waiting_is_idle_at_once(
    projects: Path, fake_am: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    s = _session("/repo", status="waiting")
    monkeypatch.setattr(zen_await, "STARTUP_GRACE", 30)
    _reached(fake_am, s)
    ev = zen_await.await_sessions([s], timeout=10, root=projects, poll=0.01)
    assert (ev.state, ev.exit_code) == ("idle", 11)
    assert ev.summary.startswith("waiting for input")


def test_fresh_worker_dead_returns_at_once(
    projects: Path, fake_am: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    s = _session("/repo", status="errored")
    monkeypatch.setattr(zen_await, "STARTUP_GRACE", 30)
    _reached(fake_am, s)
    ev = zen_await.await_sessions([s], timeout=10, root=projects, poll=0.01)
    assert ev.exit_code == 20


def _codex(status: str = "idle", sid: str = "cdx") -> dict[str, object]:
    return {**_session("/repo", status=status, sid=sid), "tool": "codex"}


BUSY = "• Working (2m 03s • esc to interrupt)"
COMPOSER = ["", "› Ask Codex to do anything", "", "  gpt-5 high · ~/repo"]


def _pane(fake_am: Path, *lines: str) -> None:
    (fake_am / "read.json").write_text(json.dumps({"output": "\n".join(lines)}))


@pytest.mark.parametrize(
    ("line", "busy"),
    [
        ("• Working (3s • esc to interrupt)", True),
        ("◦ Thinking (1h 2m 3s • esc to interrupt) · 1 background terminal", True),
        ("Working (45s • esc to interrupt)", True),
        ('"• Working (3s • esc to interrupt)"', False),
        ("> • Working (3s • esc to interrupt)", False),
        ("the status says Working (3s • esc to interrupt) here", False),
        ("• Worked for 3m 02s", False),
    ],
)
def test_codex_busy_matches_only_the_status_line(
    fake_am: Path, line: str, busy: bool
) -> None:
    _pane(fake_am, line, *COMPOSER)
    assert zen_await.codex_busy(_codex()) is busy


def test_codex_busy_only_in_tail(fake_am: Path) -> None:
    _pane(fake_am, BUSY, *["more output"] * 10)
    assert not zen_await.codex_busy(_codex())


def test_codex_busy_unreadable_pane(fake_am: Path) -> None:
    assert not zen_await.codex_busy(_codex())
    (fake_am / "read.json").write_text("not json")
    assert not zen_await.codex_busy(_codex())


def test_busy_pane_is_ignored_for_other_tools(fake_am: Path) -> None:
    _pane(fake_am, BUSY, *COMPOSER)
    assert not zen_await.codex_busy(_session("/repo"))


def test_busy_codex_outlasts_startup_grace(
    projects: Path, fake_am: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    s = _codex()
    monkeypatch.setattr(zen_await, "STARTUP_GRACE", 0.2)
    _reached(fake_am, s)
    _pane(fake_am, "output", BUSY, *COMPOSER)
    timer = threading.Timer(0.8, _pane, (fake_am, "done", *COMPOSER))
    timer.start()
    started = time.monotonic()
    ev = zen_await.await_sessions([s], timeout=10, root=projects, poll=0.01)
    timer.join()
    assert (ev.state, ev.exit_code) == ("idle", 11)
    assert ev.summary.startswith("no reply yet after")
    # The grace restarts once the work ends instead of counting the busy time.
    assert time.monotonic() - started >= 0.8 + 0.2


def test_busy_codex_restarts_silent_grace_after_each_burst(
    projects: Path, fake_am: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    s = _codex()
    monkeypatch.setattr(zen_await, "STARTUP_GRACE", 0.5)
    _reached(fake_am, s)
    _pane(fake_am, BUSY, *COMPOSER)
    timers = [
        threading.Timer(0.3, _pane, (fake_am, "idle", *COMPOSER)),
        threading.Timer(0.6, _pane, (fake_am, BUSY, *COMPOSER)),
        threading.Timer(1.2, _pane, (fake_am, "idle", *COMPOSER)),
    ]
    for t in timers:
        t.start()
    started = time.monotonic()
    ev = zen_await.await_sessions([s], timeout=10, root=projects, poll=0.01)
    for t in timers:
        t.join()
    assert ev.state == "idle"
    assert time.monotonic() - started >= 1.2 + 0.5


def test_busy_codex_times_out_at_caller_timeout(projects: Path, fake_am: Path) -> None:
    s = _codex()
    _reached(fake_am, s)
    _pane(fake_am, BUSY, *COMPOSER)
    ev = zen_await.await_sessions([s], timeout=0.4, root=projects, poll=0.01)
    assert (ev.state, ev.exit_code) == ("timeout", 124)


def test_busy_codex_beats_stale_marker(
    projects: Path, fake_am: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    s = _codex()
    _write_transcript(projects, s, [_assistant("old\nWORKER_DONE 9")])
    _reached(fake_am, s)
    _pane(fake_am, BUSY, *COMPOSER)
    ev = zen_await.await_sessions([s], timeout=0.4, root=projects, poll=0.01)
    assert ev.state == "timeout"


def test_quoted_working_text_does_not_hold_idle_codex(
    projects: Path, fake_am: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    s = _codex()
    monkeypatch.setattr(zen_await, "STARTUP_GRACE", 0.2)
    _reached(fake_am, s)
    _pane(fake_am, f'"{BUSY}"', "> quoted above", *COMPOSER)
    ev = zen_await.await_sessions([s], timeout=10, root=projects, poll=0.01)
    assert ev.summary.startswith("no reply yet after")


def test_unreadable_pane_keeps_existing_idle(
    projects: Path, fake_am: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    s = _codex()
    monkeypatch.setattr(zen_await, "STARTUP_GRACE", 0.2)
    _reached(fake_am, s)
    ev = zen_await.await_sessions([s], timeout=10, root=projects, poll=0.01)
    assert ev.summary.startswith("no reply yet after")


def test_waiting_codex_is_idle_even_with_busy_pane(
    projects: Path, fake_am: Path
) -> None:
    s = _codex(status="waiting")
    _reached(fake_am, s)
    _pane(fake_am, BUSY, *COMPOSER)
    ev = zen_await.await_sessions([s], timeout=10, root=projects, poll=0.01)
    assert (ev.state, ev.exit_code) == ("idle", 11)
    assert ev.summary.startswith("waiting for input")


def test_dead_codex_is_dead_even_with_busy_pane(projects: Path, fake_am: Path) -> None:
    s = _codex(status="dead")
    _reached(fake_am, s)
    _pane(fake_am, BUSY, *COMPOSER)
    ev = zen_await.await_sessions([s], timeout=10, root=projects, poll=0.01)
    assert ev.exit_code == 20


def test_busy_codex_does_not_hold_back_another_session(
    projects: Path, fake_am: Path
) -> None:
    busy = _codex(sid="cdx")
    done = _session("/other", sid="dn")
    _write_transcript(projects, done, [_assistant("ok\nWORKER_DONE 3")])
    (fake_am / "wait.json").write_text(json.dumps({"reached": True, "session": busy}))
    _pane(fake_am, BUSY, *COMPOSER)
    script = fake_am.parent / "bin" / "agent-manager"
    script.write_text(
        "#!/usr/bin/env bash\n"
        'if [ "$1" = wait ] && [ "$2" = dn ]; then\n'
        f"  echo '{json.dumps({'reached': True, 'session': done})}'\n"
        'else cat "$FAKE_AM/$1.json"; fi\n'
    )
    ev = zen_await.await_sessions([busy, done], timeout=10, root=projects, poll=0.01)
    assert (ev.state, ev.task_id) == ("done", "3")


def test_busy_codex_with_new_keeps_waiting(projects: Path, fake_am: Path) -> None:
    s = _codex()
    _reached(fake_am, s)
    _pane(fake_am, BUSY, *COMPOSER)
    ev = zen_await.await_sessions(
        [s], timeout=0.4, new_only=True, root=projects, poll=0.01
    )
    assert ev.state == "timeout"


@pytest.mark.parametrize(
    "current",
    [
        {"status": "dead"},
        {"status": "errored"},
        {"running": False},
        {"archived": True},
        None,
    ],
    ids=["dead", "errored", "not-running", "archived", "missing-twice"],
)
def test_wait_without_session_rereads_dead(
    projects: Path, fake_am: Path, current: dict[str, object] | None
) -> None:
    s = _session("/repo", status="working")
    _write_transcript(projects, s, [_assistant("half way")])
    _reached(fake_am, None)
    other = _session("/other", sid="other1")
    listed = [other] if current is None else [{**s, **current}]
    (fake_am / "sessions.json").write_text(json.dumps(listed))
    ev = zen_await.await_sessions([s], timeout=5, root=projects, poll=0.01)
    assert (ev.state, ev.exit_code) == ("dead", 20)


@pytest.mark.parametrize("body", [None, "", "[]", "not json", '{"id": "x"}'])
def test_wait_without_session_unreadable_list_keeps_waiting(
    projects: Path, fake_am: Path, body: str | None
) -> None:
    s = _session("/repo", status="working")
    _write_transcript(projects, s, [_assistant("half way")])
    _reached(fake_am, None)
    if body is not None:
        (fake_am / "sessions.json").write_text(body)
    ev = zen_await.await_sessions([s], timeout=0.5, root=projects, poll=0.01)
    assert (ev.state, ev.exit_code) == ("timeout", 124)


def test_wait_without_session_retries_until_readable(
    projects: Path, fake_am: Path
) -> None:
    s = _session("/repo", status="working")
    _write_transcript(projects, s, [_assistant("half way")])
    _reached(fake_am, None)
    timer = threading.Timer(
        0.08,
        (fake_am / "sessions.json").write_text,
        (json.dumps([{**s, "status": "dead"}]),),
    )
    timer.start()
    ev = zen_await.await_sessions([s], timeout=5, root=projects, poll=0.01)
    timer.join()
    assert (ev.state, ev.exit_code) == ("dead", 20)


def test_wait_without_session_one_miss_is_not_dead(
    projects: Path, fake_am: Path
) -> None:
    s = _session("/repo", status="working")
    other = _session("/other", sid="other1")
    _write_transcript(projects, s, [_assistant("half way")])
    _reached(fake_am, None)
    (fake_am / "sessions.json").write_text(json.dumps([other]))
    timer = threading.Timer(
        0.02,
        (fake_am / "sessions.json").write_text,
        (json.dumps([other, {**s, "status": "idle"}]),),
    )
    timer.start()
    ev = zen_await.await_sessions([s], timeout=5, root=projects, poll=0.01)
    timer.join()
    assert (ev.state, ev.exit_code) == ("idle", 11)


def test_wait_without_session_dead_with_marker_is_done(
    projects: Path, fake_am: Path
) -> None:
    s = _session("/repo", status="working")
    _write_transcript(projects, s, [_assistant("WORKER_DONE 571")])
    _reached(fake_am, None)
    (fake_am / "sessions.json").write_text(json.dumps([{**s, "archived": True}]))
    ev = zen_await.await_sessions([s], timeout=5, root=projects, poll=0.01)
    assert (ev.state, ev.exit_code) == ("done", 0)


def test_wait_without_session_uses_fresh_status(projects: Path, fake_am: Path) -> None:
    s = _session("/repo", status="working")
    _write_transcript(projects, s, [_assistant("stopped, no marker")])
    _reached(fake_am, None)
    (fake_am / "sessions.json").write_text(json.dumps([{**s, "status": "idle"}]))
    ev = zen_await.await_sessions([s], timeout=5, root=projects, poll=0.01)
    assert (ev.state, ev.exit_code) == ("idle", 11)


@pytest.fixture
def summary_env(
    fake_am: Path, monkeypatch: pytest.MonkeyPatch, projects: Path
) -> list[dict[str, object]]:
    done = _session("/a", sid="aaa")
    dead = _session("/b", status="errored", sid="bbb")
    idle = _session("/c", sid="ccc")
    _write_transcript(projects, done, [_assistant("SPEC_READY 5")])
    _write_transcript(projects, dead, [_assistant("half way")])
    _write_transcript(projects, idle, [_assistant("stopped")])
    (fake_am / "sessions.json").write_text(json.dumps([done, dead, idle]))
    real = zen_await.event_for
    monkeypatch.setattr(zen_await, "event_for", lambda sess: real(sess, projects))
    return [done, dead, idle]


def test_cli_summary_and_unknown(summary_env: list[dict[str, object]]) -> None:
    runner = CliRunner()
    ok = runner.invoke(zen_await.app, ["--summary", "worker-aaa", "--json"])
    assert ok.exit_code == 0
    assert json.loads(ok.stdout) == {
        "session": "worker-aaa",
        "task_id": "5",
        "state": "done",
        "summary": "SPEC_READY 5",
    }

    missing = runner.invoke(zen_await.app, ["--summary", "ghost"])
    assert missing.exit_code == 2


def test_cli_summary_reports_every_session(
    summary_env: list[dict[str, object]],
) -> None:
    runner = CliRunner()
    out = runner.invoke(
        zen_await.app, ["--summary", "worker-ccc", "worker-aaa", "worker-bbb", "--json"]
    )
    states = [json.loads(line)["state"] for line in out.stdout.splitlines()]
    assert states == ["idle", "done", "dead"]
    assert out.exit_code == 20

    text = runner.invoke(zen_await.app, ["--summary", "worker-aaa", "worker-ccc"])
    assert [line.split(" · ")[0] for line in text.stdout.splitlines()] == [
        "worker-aaa",
        "worker-ccc",
    ]
    assert text.exit_code == 11


@pytest.mark.parametrize("body", ["not json", '{"id": "a"}'])
def test_cli_bad_sessions_json_is_a_manager_failure(fake_am: Path, body: str) -> None:
    (fake_am / "sessions.json").write_text(body)
    out = CliRunner().invoke(zen_await.app, ["--summary", "worker-aaa"])
    assert out.exit_code == 2
    assert "agent-manager sessions failed" in out.output
    assert "unknown session" not in out.output


def test_cli_summary_unknown_among_several(
    summary_env: list[dict[str, object]],
) -> None:
    out = CliRunner().invoke(zen_await.app, ["--summary", "worker-aaa", "ghost"])
    assert out.exit_code == 2
    assert out.stdout == ""


# --------------------------------------------------------------------------- #
# Pending background runs                                                       #
# --------------------------------------------------------------------------- #


def _bg_start(task_id: str, tool_id: str = "toolu_1") -> str:
    text = (
        f"Command running in background with ID: {task_id}. Output is being"
        f" written to: /tmp/tasks/{task_id}.output. You will be notified when"
        " it completes"
    )
    return json.dumps(
        {
            "type": "user",
            "isSidechain": False,
            "message": {
                "role": "user",
                "content": [
                    {"tool_use_id": tool_id, "type": "tool_result", "content": text}
                ],
            },
            "toolUseResult": {"backgroundTaskId": task_id},
        }
    )


def _notification(task_id: str, summary: str = "completed (exit code 0)") -> str:
    return json.dumps(
        {
            "type": "user",
            "isSidechain": False,
            "origin": {"kind": "task-notification"},
            "message": {
                "role": "user",
                "content": (
                    f"<task-notification>\n<task-id>{task_id}</task-id>\n"
                    f"<status>completed</status>\n<summary>{summary}</summary>\n"
                    "</task-notification>"
                ),
            },
        }
    )


def _ended(text: str, uuid: str, seconds_ago: float = 0.0) -> str:
    rec = json.loads(_assistant(text, msg_id=f"m-{uuid}", uuid=uuid))
    stamp = time.time() - seconds_ago
    rec["timestamp"] = time.strftime("%Y-%m-%dT%H:%M:%S", time.gmtime(stamp)) + "Z"
    return json.dumps(rec)


def _records_of(lines: list[str]) -> list[dict[str, object]]:
    return [json.loads(line) for line in lines]


def test_pending_background_two_runs_one_notified() -> None:
    lines = [_bg_start("aaa"), _bg_start("bbb"), _notification("aaa")]
    assert zen_await.pending_background(_records_of(lines)) == ["bbb"]


def test_pending_background_ignores_agent_notification() -> None:
    lines = [_bg_start("aaa"), _notification("agent-xyz")]
    assert zen_await.pending_background(_records_of(lines)) == ["aaa"]


def test_pending_background_ignores_quoted_text() -> None:
    quoted = json.loads(_bg_start("aaa"))
    quoted["message"]["content"][0]["content"] = (
        "grep hit: Command running in background with ID: aaa"
    )
    note = json.loads(_notification("bbb"))
    note["isSidechain"] = True
    assert zen_await.pending_background(
        [quoted, json.loads(_bg_start("bbb")), note]
    ) == ["bbb"]


def test_pending_background_mid_turn_notification() -> None:
    queued = {
        "type": "attachment",
        "isSidechain": False,
        "attachment": {
            "type": "queued_command",
            "prompt": json.loads(_notification("aaa"))["message"]["content"],
        },
    }
    lines = _records_of([_bg_start("aaa"), _bg_start("bbb")])
    assert zen_await.pending_background([*lines, queued]) == ["bbb"]


def test_pending_background_stopped_run() -> None:
    stop = json.loads(_bg_start("zzz"))
    stop["message"]["content"][0]["content"] = (
        '{"message":"Successfully stopped task: aaa (bun dev)","task_id":"aaa"}'
    )
    lines = _records_of([_bg_start("aaa"), _bg_start("bbb")])
    assert zen_await.pending_background([*lines, stop]) == ["bbb"]


def test_pending_run_keeps_waiting(projects: Path, fake_am: Path) -> None:
    s = _session("/repo", status="idle")
    _write_transcript(projects, s, [_bg_start("b1"), _ended("running tests", "e1")])
    _reached(fake_am, s)
    ev = zen_await.await_sessions([s], timeout=0.4, root=projects, poll=0.01)
    assert (ev.state, ev.exit_code) == ("timeout", 124)


def test_pending_run_then_done(projects: Path, fake_am: Path) -> None:
    s = _session("/repo", status="idle")
    first = [_bg_start("b1"), _ended("running tests", "e1")]
    _write_transcript(projects, s, first)
    _reached(fake_am, s)
    done = [*first, _notification("b1"), _ended("green\nWORKER_DONE 914", "e2")]
    timer = threading.Timer(0.3, _write_transcript, (projects, s, done))
    timer.start()
    started = time.monotonic()
    ev = zen_await.await_sessions([s], timeout=10, root=projects, poll=0.01)
    timer.join()
    assert (ev.state, ev.task_id, ev.exit_code) == ("done", "914", 0)
    assert time.monotonic() - started >= 0.3


def test_no_pending_run_is_idle(projects: Path, fake_am: Path) -> None:
    s = _session("/repo", status="idle")
    lines = [_bg_start("b1"), _notification("b1"), _ended("stopped here", "e1")]
    _write_transcript(projects, s, lines)
    _reached(fake_am, s)
    ev = zen_await.await_sessions([s], timeout=10, root=projects, poll=0.01)
    assert (ev.state, ev.exit_code) == ("idle", 11)
    assert "background run" not in ev.summary


def test_pending_run_past_grace_is_idle(projects: Path, fake_am: Path) -> None:
    s = _session("/repo", status="idle")
    lines = [_bg_start("devsrv"), _ended("server up", "e1", seconds_ago=120)]
    _write_transcript(projects, s, lines)
    _reached(fake_am, s)
    ev = zen_await.await_sessions(
        [s], timeout=10, root=projects, poll=0.01, bg_grace=60
    )
    assert (ev.state, ev.exit_code) == ("idle", 11)
    assert ev.summary.splitlines()[-1] == (
        "background run devsrv still pending after 1m"
    )


def test_pending_run_grace_without_timestamp(projects: Path, fake_am: Path) -> None:
    s = _session("/repo", status="idle")
    _write_transcript(projects, s, [_bg_start("b1"), _assistant("running", uuid="e1")])
    _reached(fake_am, s)
    started = time.monotonic()
    ev = zen_await.await_sessions(
        [s], timeout=10, root=projects, poll=0.01, bg_grace=0.3
    )
    assert (ev.state, ev.exit_code) == ("idle", 11)
    assert time.monotonic() - started >= 0.3


def test_two_runs_one_notified_keeps_waiting(projects: Path, fake_am: Path) -> None:
    s = _session("/repo", status="idle")
    lines = [_bg_start("b1"), _bg_start("b2"), _notification("b1"), _ended("x", "e1")]
    _write_transcript(projects, s, lines)
    _reached(fake_am, s)
    ev = zen_await.await_sessions([s], timeout=0.4, root=projects, poll=0.01)
    assert ev.state == "timeout"


def test_agent_notification_keeps_bash_run_pending(
    projects: Path, fake_am: Path
) -> None:
    s = _session("/repo", status="idle")
    lines = [_bg_start("b1"), _notification("a7f3agent"), _ended("x", "e1")]
    _write_transcript(projects, s, lines)
    _reached(fake_am, s)
    ev = zen_await.await_sessions([s], timeout=0.4, root=projects, poll=0.01)
    assert ev.state == "timeout"


def test_pending_run_with_marker_is_done(projects: Path, fake_am: Path) -> None:
    s = _session("/repo", status="idle")
    _write_transcript(projects, s, [_bg_start("b1"), _ended("WORKER_DONE 5", "e1")])
    _reached(fake_am, s)
    ev = zen_await.await_sessions([s], timeout=10, root=projects, poll=0.01)
    assert (ev.state, ev.exit_code) == ("done", 0)


def test_pending_run_waiting_for_input_is_idle(projects: Path, fake_am: Path) -> None:
    s = _session("/repo", status="waiting")
    _write_transcript(projects, s, [_bg_start("b1"), _ended("approve?", "e1")])
    _reached(fake_am, s)
    ev = zen_await.await_sessions([s], timeout=10, root=projects, poll=0.01)
    assert (ev.state, ev.exit_code) == ("idle", 11)


def test_cli_timeout_shorter_than_grace(
    tmp_path: Path, fake_am: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("HOME", str(tmp_path))
    s = _session("/repo", status="idle")
    root = tmp_path / ".claude" / "projects"
    _write_transcript(root, s, [_bg_start("b1"), _ended("running", "e1")])
    (fake_am / "sessions.json").write_text(json.dumps([s]))
    _reached(fake_am, s)
    started = time.monotonic()
    result = CliRunner().invoke(
        zen_await.app, ["worker-abc123", "--timeout", "1", "--bg-grace", "45m"]
    )
    assert result.exit_code == 124
    assert time.monotonic() - started < 30


if __name__ == "__main__":
    sys.exit(pytest.main([__file__, "-q"]))
