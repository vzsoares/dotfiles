#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = [
#     "typer>=0.12",
#     "pytest>=8.0",
# ]
# ///
"""Tests for scripts/merge.py.

Run with:  uv run scripts/test_merge.py
"""

from __future__ import annotations

import importlib.util
import json
import os
import subprocess
import sys
from dataclasses import dataclass, field
from pathlib import Path

import pytest
from typer.testing import CliRunner

_spec = importlib.util.spec_from_file_location(
    "merge", Path(__file__).parent / "merge.py"
)
assert _spec is not None and _spec.loader is not None
merge = importlib.util.module_from_spec(_spec)
sys.modules["merge"] = merge
_spec.loader.exec_module(merge)
_real_board_note = merge.run_board_note


# --------------------------------------------------------------------------- #
# Fixtures                                                                      #
# --------------------------------------------------------------------------- #


UNUSED = " · first use: not needed"
MERGED = " · first use: not checked: already merged"


def _git(*args: str, cwd: Path) -> str:
    return subprocess.run(
        ["git", *args], cwd=cwd, capture_output=True, text=True, check=True
    ).stdout


def _commit(repo: Path, name: str, content: str, msg: str = "change") -> None:
    (repo / name).write_text(content)
    _git("add", "-A", cwd=repo)
    _git("commit", "-q", "-m", msg, cwd=repo)


@dataclass
class Fake:
    """Stands in for agent-manager, zen-release and zen-board."""

    sessions: list[dict[str, object]] = field(default_factory=list)
    calls: list[tuple[str, ...]] = field(default_factory=list)
    release_ok: bool = True
    releases: int = 0
    board_ok: bool = True
    # (task id, note, branch still present) per zen-board call
    boards: list[tuple[str, str, bool]] = field(default_factory=list)
    # (task id, note) per zen-board note call
    notes: list[tuple[str, str]] = field(default_factory=list)
    kill_ok: bool = True
    # What a plain `archive` prints when it refuses; "" = it succeeds.
    archive_refusal: str = ""
    forced_ok: bool = True
    propose_ok: bool = True
    # (title, project, task id, why) per proposal
    proposals: list[tuple[str, str, str, str]] = field(default_factory=list)

    def project(self, main: str, task_id: str) -> subprocess.CompletedProcess[str]:
        return subprocess.CompletedProcess([], 0, json.dumps({"project": "Me"}), "")

    def propose(
        self, main: str, title: str, project: str, task_id: str, why: str
    ) -> subprocess.CompletedProcess[str]:
        self.proposals.append((title, project, task_id, why))
        if not self.propose_ok:
            return subprocess.CompletedProcess([], 3, "", "zen-board: no db")
        return subprocess.CompletedProcess([], 0, json.dumps({"proposal": 4}), "")

    def agent_manager(self, *args: str) -> tuple[int, str]:
        self.calls.append(args)
        if args[0] == "sessions":
            return 0, json.dumps(self.sessions)
        if args[0] == "kill":
            return (0, "{}") if self.kill_ok else (1, "")
        return 1, ""

    def archive(self, session_id: str, *extra: str) -> tuple[int, str]:
        self.calls.append(("archive", session_id, "--json", *extra))
        if self.archive_refusal and ("--force" not in extra or not self.forced_ok):
            return 1, self.archive_refusal
        return 0, "{}"

    def release(self, main: str) -> subprocess.CompletedProcess[str]:
        if merge.DRY_RUN:
            return subprocess.CompletedProcess([], 0, "", "")
        if not self.release_ok:
            return subprocess.CompletedProcess([], 1, "", "boom")
        self.releases += 1
        _git("tag", f"v0.0.{self.releases}-dev.0", cwd=Path(main))
        return subprocess.CompletedProcess([], 0, "", "")

    def board(
        self, main: str, task_id: str, note: str
    ) -> subprocess.CompletedProcess[str]:
        self.boards.append((task_id, note, merge.branch_exists(main, "am/task")))
        if not self.board_ok:
            return subprocess.CompletedProcess([], 1, "", "zen-board: HTTP 502")
        return subprocess.CompletedProcess([], 0, "", "")

    def note(
        self, main: str, task_id: str, note: str
    ) -> subprocess.CompletedProcess[str]:
        self.notes.append((task_id, note))
        if not self.board_ok:
            return subprocess.CompletedProcess([], 1, "", "zen-board: HTTP 502")
        return subprocess.CompletedProcess([], 0, "", "")


@dataclass
class Setup:
    main: Path
    worktree: Path
    fake: Fake


def _make(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    base: str = "dev",
    trailer: str = "\n\nTask: #568",
) -> Setup:
    main = tmp_path / "repo"
    main.mkdir()
    _git("init", "-q", "-b", base, cwd=main)
    _git("config", "user.email", "t@t.dev", cwd=main)
    _git("config", "user.name", "tester", cwd=main)
    _commit(main, "a.txt", "a\n", "init")
    wt = tmp_path / "wt"
    _git("worktree", "add", "-q", "-b", "am/task", str(wt), cwd=main)
    _commit(wt, "b.txt", "b\n", f"feat: b{trailer}")

    fake = Fake(
        sessions=[
            {
                "id": "s1",
                "name": "task",
                "directory": str(wt),
                "branch": "am/task",
                "status": "finished",
            }
        ]
    )
    monkeypatch.setattr(merge._sessions, "agent_manager", fake.agent_manager)
    monkeypatch.setattr(merge, "run_release", fake.release)
    monkeypatch.setattr(merge, "run_archive", fake.archive)
    # No vault: the default screen globs, and no records outside tmp_path.
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    monkeypatch.setattr(merge, "run_board", fake.board)
    monkeypatch.setattr(merge, "run_board_note", fake.note)
    monkeypatch.setattr(merge, "run_board_project", fake.project)
    monkeypatch.setattr(merge, "run_board_propose", fake.propose)
    monkeypatch.setattr(merge, "DRY_RUN", False)
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path / "state"))
    monkeypatch.setenv("AGENT_MANAGER_SESSION_ID", "orch")
    return Setup(main=main, worktree=wt, fake=fake)


@pytest.fixture
def setup(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Setup:
    return _make(tmp_path, monkeypatch)


def _sha(repo: Path, ref: str) -> str:
    return _git("log", "-1", "--format=%h", ref, cwd=repo).strip()


def _code() -> int:
    with pytest.raises(merge.Stop) as exc:
        merge.land("task", "dev")
    code: int = exc.value.code
    return code


# --------------------------------------------------------------------------- #
# Happy paths                                                                   #
# --------------------------------------------------------------------------- #


def test_lands_releases_and_cleans_up(setup: Setup) -> None:
    sha = _sha(setup.worktree, "HEAD")
    state = merge.land("task", "dev")
    assert setup.fake.boards == [("568", f"v0.0.1-dev.0 · {sha}{UNUSED}", False)]
    assert state.board == "done"
    assert merge.summary_line(state) == f"#568 · v0.0.1-dev.0 · cleanup ok{UNUSED}"
    assert (setup.main / "b.txt").exists()
    assert not setup.worktree.exists()
    assert "am/task" not in _git("branch", "--list", cwd=setup.main)
    assert ("archive", "s1", "--json") in setup.fake.calls
    assert not merge.state_path("task").exists()


def test_dry_run_changes_nothing(setup: Setup, monkeypatch: pytest.MonkeyPatch) -> None:
    head = _git("rev-parse", "HEAD", cwd=setup.main)
    monkeypatch.setattr(merge, "DRY_RUN", True)
    state = merge.land("task", "dev")
    assert (state.tag, state.board) == ("(dry-run)", "(dry-run)")
    assert _git("rev-parse", "HEAD", cwd=setup.main) == head
    assert setup.worktree.exists()
    assert not any(c[0] in ("archive", "kill") for c in setup.fake.calls)
    assert not merge.state_path("task").exists()


def test_dry_run_summary_and_json(setup: Setup) -> None:
    res = CliRunner().invoke(merge.app, ["task", "--dry-run"])
    assert res.exit_code == 0
    assert "dry-run, nothing changed" in res.stdout
    assert "cleanup ok" not in res.stdout
    res = CliRunner().invoke(merge.app, ["task", "--dry-run", "--json"])
    assert json.loads(res.stdout)["cleanup"] == "dry-run"


def test_kills_the_worker_after_archiving_it(setup: Setup) -> None:
    state = merge.land("task", "dev")
    kinds = [c[0] for c in setup.fake.calls]
    assert kinds.index("archive") < kinds.index("kill")
    assert ("kill", "s1", "--json") in setup.fake.calls
    assert [c for c in setup.fake.calls if c[0] == "kill"] == [("kill", "s1", "--json")]
    assert state.stopped == "killed"


@pytest.mark.parametrize("dead", [{"status": "dead"}, {"running": False}])
def test_skips_kill_when_already_dead(setup: Setup, dead: dict[str, object]) -> None:
    setup.fake.sessions[0].update(dead)
    state = merge.land("task", "dev")
    assert not any(c[0] == "kill" for c in setup.fake.calls)
    assert state.stopped == "already dead"


def test_failing_kill_only_warns(setup: Setup) -> None:
    setup.fake.kill_ok = False
    res = CliRunner().invoke(merge.app, ["task", "--json"])
    assert res.exit_code == 0
    assert json.loads(res.stdout)["stopped"] == "failed"
    assert "kill s1 failed" in res.stderr
    assert not setup.worktree.exists()
    assert not merge.state_path("task").exists()


def _stub_just(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, code: int = 0, show_code: int = 0
) -> Path:
    """A fake `just` on PATH that logs its cwd and args; never touches a database."""
    bin_dir = tmp_path / "fake-bin"
    bin_dir.mkdir()
    log = tmp_path / "just.log"
    stub = bin_dir / "just"
    stub.write_text(
        f'#!/bin/sh\necho "$PWD $*" >> "{log}"\n'
        f'if [ "$1" = "--show" ]; then exit {show_code}; fi\n'
        f'echo "recipe output"\nexit {code}\n'
    )
    stub.chmod(0o755)
    monkeypatch.setenv("PATH", f"{bin_dir}:{os.environ['PATH']}")
    return log


def _write_env(setup: Setup, url: str, symlink: bool = False) -> None:
    common = _git(
        "rev-parse", "--path-format=absolute", "--git-common-dir", cwd=setup.main
    )
    exclude = Path(common.strip()) / "info" / "exclude"
    exclude.parent.mkdir(exist_ok=True)
    exclude.write_text(".env\n")
    env = setup.worktree / ".env"
    if symlink:
        (setup.main / ".env").write_text(f"DATABASE_URL={url}\n")
        env.symlink_to(setup.main / ".env")
    else:
        env.write_text(f"PORT=1\nDATABASE_URL={url}\n")


def test_drops_the_worktree_database_before_removal(
    setup: Setup, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    log = _stub_just(tmp_path, monkeypatch)
    _write_env(setup, "postgres://u:p@localhost:5432/core_wt_am_task")
    wt = str(setup.worktree.resolve())
    merge.land("task", "dev")
    assert log.read_text().split() == [wt, "wt-db", "--drop"]
    assert not setup.worktree.exists()


@pytest.mark.parametrize("kind", ["none", "main-db", "symlink"])
def test_skips_the_drop_without_a_wt_database(
    setup: Setup, tmp_path: Path, monkeypatch: pytest.MonkeyPatch, kind: str
) -> None:
    log = _stub_just(tmp_path, monkeypatch)
    if kind == "main-db":
        _write_env(setup, "postgres://u:p@localhost:5432/core")
    if kind == "symlink":
        _write_env(setup, "postgres://u:p@localhost:5432/core_wt_x", symlink=True)
    res = CliRunner().invoke(merge.app, ["task"])
    assert res.exit_code == 0
    assert not log.exists()
    assert res.stderr == ""


def test_failing_drop_only_warns(
    setup: Setup, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    _stub_just(tmp_path, monkeypatch, code=1)
    _write_env(setup, "postgres://u:p@localhost:5432/core_wt_am_task")
    res = CliRunner().invoke(merge.app, ["task"])
    assert res.exit_code == 0
    assert "wt-db --drop failed for core_wt_am_task" in res.stderr
    assert not setup.worktree.exists()


def test_missing_just_only_warns(
    setup: Setup, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    _write_env(setup, "postgres://u:p@localhost:5432/core_wt_am_task")
    monkeypatch.setenv("PATH", "/usr/bin:/bin")
    res = CliRunner().invoke(merge.app, ["task"])
    assert res.exit_code == 0
    assert "could not drop core_wt_am_task" in res.stderr


def test_dry_run_does_not_drop(
    setup: Setup, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    log = _stub_just(tmp_path, monkeypatch)
    _write_env(setup, "postgres://u:p@localhost:5432/core_wt_am_task")
    res = CliRunner().invoke(merge.app, ["task", "--dry-run"])
    assert res.exit_code == 0
    assert "just wt-db --drop" in res.stderr
    assert not log.exists()


def test_never_kills_the_calling_session(
    setup: Setup, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("AGENT_MANAGER_SESSION_ID", "s1")
    state = merge.land("task", "dev")
    assert not any(c[0] == "kill" for c in setup.fake.calls)
    assert state.stopped == "self"
    assert not setup.worktree.exists()


def test_dry_run_prints_the_kill(setup: Setup) -> None:
    res = CliRunner().invoke(merge.app, ["task", "--dry-run", "--json"])
    assert res.exit_code == 0
    assert "[dry-run] agent-manager kill s1 --json" in res.stderr
    assert json.loads(res.stdout)["stopped"] == "(dry-run)"
    assert not any(c[0] == "kill" for c in setup.fake.calls)


# --------------------------------------------------------------------------- #
# Stops                                                                         #
# --------------------------------------------------------------------------- #


def test_gate_hit(setup: Setup) -> None:
    _commit(setup.worktree, "c.test.ts", "it.only('x', () => {})\n")
    assert _code() == merge.EXIT_GATE
    assert "b.txt" not in _git("ls-files", cwd=setup.main)


@pytest.mark.parametrize("kind", ["passing", "no-recipe", "no-justfile"])
def test_optional_merge_gate(
    setup: Setup, tmp_path: Path, monkeypatch: pytest.MonkeyPatch, kind: str
) -> None:
    log = _stub_just(tmp_path, monkeypatch, show_code=int(kind == "no-recipe"))
    if kind == "passing":
        _commit(setup.worktree, "justfile", "merge-gate:\n    true\n")
    elif kind == "no-recipe":
        _commit(setup.worktree, "justfile", "check:\n    true\n")
    wt = setup.worktree.resolve()
    merge.land("task", "dev")
    assert (setup.main / "b.txt").exists()
    expected = {
        "passing": [f"{wt} --show merge-gate", f"{wt} merge-gate"],
        "no-recipe": [f"{wt} --show merge-gate"],
        "no-justfile": [],
    }
    assert (log.read_text().splitlines() if log.exists() else []) == expected[kind]


def test_failing_merge_gate(
    setup: Setup, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    log = _stub_just(tmp_path, monkeypatch, code=1)
    _commit(setup.worktree, "justfile", "merge-gate:\n    false\n")
    res = CliRunner().invoke(merge.app, ["task"])
    assert res.exit_code == merge.EXIT_GATE
    assert "recipe output" in res.stderr
    assert "just merge-gate failed" in res.stderr
    assert not (setup.main / "b.txt").exists()
    assert setup.worktree.exists()
    assert log.read_text().splitlines()[-1] == f"{setup.worktree.resolve()} merge-gate"


def test_dry_run_merge_gate(
    setup: Setup, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    log = _stub_just(tmp_path, monkeypatch)
    _commit(setup.worktree, "justfile", "merge-gate:\n    true\n")
    res = CliRunner().invoke(merge.app, ["task", "--dry-run"])
    assert res.exit_code == 0
    assert "&& just merge-gate)" in res.stderr
    assert log.read_text().splitlines() == [
        f"{setup.worktree.resolve()} --show merge-gate"
    ]
    assert not (setup.main / "b.txt").exists()


def test_not_fast_forward(setup: Setup) -> None:
    _commit(setup.main, "z.txt", "z\n")
    assert _code() == merge.EXIT_NOT_FF


@pytest.mark.parametrize("where", ["worktree", "main"])
def test_dirty_tree(setup: Setup, where: str) -> None:
    target = setup.worktree if where == "worktree" else setup.main
    (target / "a.txt").write_text("dirty\n")
    assert _code() == merge.EXIT_DIRTY


def test_main_checkout_on_other_branch(setup: Setup) -> None:
    _git("checkout", "-q", "-b", "other", cwd=setup.main)
    assert _code() == merge.EXIT_DIRTY


def test_release_failure_then_resume(setup: Setup) -> None:
    setup.fake.release_ok = False
    assert _code() == merge.EXIT_RELEASE
    saved = merge.load_state("task")
    assert saved is not None
    assert saved.phases["merge"] == "done" and saved.phases["release"] == "failed"

    setup.fake.release_ok = True
    state = merge.land("task", "dev")
    assert state.tag == "v0.0.1-dev.0"
    assert not setup.worktree.exists()


def test_resume_regates_a_moved_branch(setup: Setup) -> None:
    _commit(setup.main, "z.txt", "z\n")
    assert _code() == merge.EXIT_NOT_FF
    _git("rebase", "-q", "dev", cwd=setup.worktree)
    _commit(setup.worktree, "c.test.ts", "it.only('x', () => {})\n")
    assert _code() == merge.EXIT_GATE


def test_resume_after_manual_merge(setup: Setup) -> None:
    _commit(setup.main, "z.txt", "z\n")
    assert _code() == merge.EXIT_NOT_FF
    _git("merge", "-q", "--no-edit", "am/task", cwd=setup.main)
    state = merge.land("task", "dev")
    assert state.tag == "v0.0.1-dev.0"
    assert not setup.worktree.exists()


def test_name_prefers_live_session(setup: Setup) -> None:
    live = setup.fake.sessions[0]
    stale = {**live, "id": "old", "directory": "/gone", "archived": True}
    setup.fake.sessions = [stale, live]
    state = merge.land("task", "dev")
    assert state.session_id == "s1"


@pytest.mark.parametrize("single", ["master", "main"])
def test_single_branch_lands_without_release(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, single: str
) -> None:
    s = _make(tmp_path, monkeypatch, base=single)
    state = merge.land("task", "dev")
    assert (state.base, state.tag, state.release) == (single, "push pending", False)
    assert s.fake.releases == 0
    assert s.fake.boards[0][1].startswith("push pending · ")
    assert (s.main / "b.txt").exists()


@pytest.mark.parametrize("on", ["prod", "feature"])
def test_no_dev_and_other_checkout_refused(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, on: str
) -> None:
    s = _make(tmp_path, monkeypatch, base=on)
    head = _git("rev-parse", "HEAD", cwd=s.main)
    with pytest.raises(merge.Stop) as exc:
        merge.land("task", "dev")
    assert exc.value.code == merge.EXIT_REFUSED
    assert repr(on) in str(exc.value) and "Branch model" in str(exc.value)
    assert _git("rev-parse", "HEAD", cwd=s.main) == head
    assert s.worktree.exists()
    assert s.fake.releases == 0


def test_base_prod_refused(setup: Setup) -> None:
    _git("branch", "prod", cwd=setup.main)
    with pytest.raises(merge.Stop) as exc:
        merge.land("task", "prod")
    assert exc.value.code == merge.EXIT_REFUSED
    assert "b.txt" not in _git("ls-tree", "--name-only", "prod", cwd=setup.main)


def test_explicit_non_dev_base_never_releases(setup: Setup) -> None:
    _git("branch", "staging", cwd=setup.main)
    _git("checkout", "-q", "staging", cwd=setup.main)
    state = merge.land("task", "staging")
    assert (state.tag, setup.fake.releases) == ("push pending", 0)


def test_single_branch_lands_on_saved_target(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    s = _make(tmp_path, monkeypatch, base="master")
    common = _git("rev-parse", "--git-common-dir", cwd=s.main).strip()
    (s.main / common / "zen-release.json").write_text(
        json.dumps({"branches": {"source": "", "target": "master"}})
    )
    state = merge.land("task", "dev")
    assert (state.base, state.tag) == ("master", "push pending")


def test_refuses_release_target(setup: Setup) -> None:
    common = _git("rev-parse", "--git-common-dir", cwd=setup.main).strip()
    (setup.main / common / "zen-release.json").write_text(
        json.dumps({"branches": {"source": "", "target": "dev"}})
    )
    assert _code() == merge.EXIT_REFUSED


def test_unknown_session(setup: Setup) -> None:
    setup.fake.sessions = []
    assert _code() == merge.EXIT_ERROR
    assert not merge.state_path("task").exists()


# --------------------------------------------------------------------------- #
# Board                                                                         #
# --------------------------------------------------------------------------- #


def test_board_skipped_without_task_trailer(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    s = _make(tmp_path, monkeypatch, trailer="")
    state = merge.land("task", "dev")
    assert (state.task_id, state.board) == ("", "skipped")
    assert s.fake.boards == []
    assert merge.summary_line(state).endswith(f"board skipped{UNUSED}")


def test_board_failure_exits_7_then_resumes_only_board(setup: Setup) -> None:
    setup.fake.board_ok = False
    assert _code() == merge.EXIT_BOARD
    saved = merge.load_state("task")
    assert saved is not None
    assert saved.phases["branch"] == "done" and saved.phases["board"] == "failed"
    calls = len(setup.fake.calls)

    setup.fake.board_ok = True
    state = merge.land("task", "dev")
    assert state.board == "done"
    assert setup.fake.releases == 1
    assert len(setup.fake.calls) == calls
    assert [b[1] for b in setup.fake.boards] == [setup.fake.boards[0][1]] * 2
    assert not merge.state_path("task").exists()


def test_board_note_keeps_shas_after_manual_merge(setup: Setup) -> None:
    sha = _sha(setup.worktree, "HEAD")
    _commit(setup.main, "z.txt", "z\n")
    assert _code() == merge.EXIT_NOT_FF
    _git("merge", "-q", "--no-edit", "am/task", cwd=setup.main)
    merge.land("task", "dev")
    assert setup.fake.boards[-1][1] == f"v0.0.1-dev.0 · {sha}{MERGED}"


def test_run_board_dry_run_echoes(
    setup: Setup, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.undo()
    monkeypatch.setattr(merge, "DRY_RUN", True)
    assert merge.run_board(str(setup.main), "568", "tag · abc").returncode == 0
    err = capsys.readouterr().err
    assert "board.py done 568 --note 'tag · abc'" in err


def _stop_not_ff(s: Setup) -> None:
    _commit(s.main, "z.txt", "z\n")
    assert _code() == merge.EXIT_NOT_FF


def test_restart_after_manual_merge_recovers_task(setup: Setup) -> None:
    sha = _sha(setup.worktree, "HEAD")
    _stop_not_ff(setup)
    _git("merge", "-q", "--no-edit", "am/task", cwd=setup.main)
    state = merge.land("task", "dev", restart=True)
    assert state.task_id == "568"
    assert setup.fake.boards == [("568", f"v0.0.1-dev.0 · {sha}{MERGED}", False)]


def test_manual_merge_without_prior_run(setup: Setup) -> None:
    sha = _sha(setup.worktree, "HEAD")
    _git("merge", "-q", "--ff-only", "am/task", cwd=setup.main)
    state = merge.land("task", "dev")
    assert (state.task_id, state.board, state.shas) == ("568", "done", [sha])


def test_rebase_then_manual_merge_lists_new_shas(setup: Setup) -> None:
    old = _sha(setup.worktree, "HEAD")
    _stop_not_ff(setup)
    _git("rebase", "-q", "dev", cwd=setup.worktree)
    new = _sha(setup.worktree, "HEAD")
    assert new != old
    _git("merge", "-q", "--ff-only", "am/task", cwd=setup.main)
    merge.land("task", "dev")
    note = setup.fake.boards[-1][1]
    assert new in note and old not in note


def _expire_reflog(repo: Path) -> None:
    _git("reflog", "expire", "--expire=now", "--all", cwd=repo)


def test_no_reflog_keeps_saved_shas_on_branch(setup: Setup) -> None:
    sha = _sha(setup.worktree, "HEAD")
    (setup.main / "a.txt").write_text("dirty\n")
    assert _code() == merge.EXIT_DIRTY
    _git("checkout", "-q", "a.txt", cwd=setup.main)
    _git("reset", "-q", "--hard", "am/task", cwd=setup.main)
    _expire_reflog(setup.main)
    state = merge.land("task", "dev")
    assert state.shas == [sha]


def test_no_reflog_after_rebase_falls_back_to_tip(setup: Setup) -> None:
    _stop_not_ff(setup)
    _git("rebase", "-q", "dev", cwd=setup.worktree)
    tip = _sha(setup.worktree, "HEAD")
    _git("reset", "-q", "--hard", "am/task", cwd=setup.main)
    _expire_reflog(setup.main)
    state = merge.land("task", "dev")
    assert state.shas == [tip]


def test_phase_1_of_2_notes_and_leaves_task_open(setup: Setup) -> None:
    sha = _sha(setup.worktree, "HEAD")
    res = CliRunner().invoke(merge.app, ["task", "--phase", "1/2", "--json"])
    assert res.exit_code == 0
    out = json.loads(res.stdout)
    assert (out["phase"], out["board"]) == ("1/2", "noted")
    assert setup.fake.boards == []
    assert setup.fake.notes == [("568", f"phase 1/2 · v0.0.1-dev.0 · {sha}{UNUSED}")]


def test_phase_summary_ends_with_board_noted(setup: Setup) -> None:
    state = merge.land("task", "dev", phase="1/2")
    assert state.board == "noted"
    assert merge.summary_line(state).endswith(
        f"#568 · v0.0.1-dev.0 · cleanup ok · board noted (phase 1/2){UNUSED}"
    )


def test_final_phase_closes_task_with_prefixed_note(setup: Setup) -> None:
    state = merge.land("task", "dev", phase="2/2")
    assert state.board == "done"
    assert setup.fake.notes == []
    assert setup.fake.boards[0][1].startswith("phase 2/2 · v0.0.1-dev.0 · ")


def test_phase_flag_on_rerun_overrides_saved_state(setup: Setup) -> None:
    setup.fake.board_ok = False
    assert _code() == merge.EXIT_BOARD
    setup.fake.board_ok = True
    state = merge.land("task", "dev", phase="1/3")
    assert state.board == "noted"
    assert setup.fake.boards[0][0] == "568"


def test_noted_board_failure_exits_7(setup: Setup) -> None:
    setup.fake.board_ok = False
    res = CliRunner().invoke(merge.app, ["task", "--phase", "1/2"])
    assert res.exit_code == merge.EXIT_BOARD


@pytest.mark.parametrize("value", ["3/2", "0/2", "x", "1/", "1/0", "-1/2"])
def test_invalid_phase_exits_1(setup: Setup, value: str) -> None:
    res = CliRunner().invoke(merge.app, ["task", "--phase", value])
    assert res.exit_code == merge.EXIT_ERROR
    assert setup.worktree.exists() and setup.fake.calls == []


def test_task_flag_wins_over_trailer(
    setup: Setup, capsys: pytest.CaptureFixture[str]
) -> None:
    state = merge.land("task", "dev", task="#900")
    assert (state.task_id, setup.fake.boards[0][0]) == ("900", "900")
    assert "--task 900 overrides Task: 568" in capsys.readouterr().err


def test_task_flag_without_trailer_runs_board(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    s = _make(tmp_path, monkeypatch, trailer="")
    state = merge.land("task", "dev", task="700")
    assert (state.task_id, state.board) == ("700", "done")
    assert s.fake.boards[0][0] == "700"


def test_dry_run_phase_echoes_board_note(
    setup: Setup, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.setattr(merge, "run_board_note", _real_board_note)
    monkeypatch.setattr(merge, "DRY_RUN", True)
    state = merge.land("task", "dev", phase="1/2")
    assert state.board == "(dry-run)"
    assert "board.py note 568 'phase 1/2 · (dry-run) · " in capsys.readouterr().err


# --------------------------------------------------------------------------- #
# Branch cleanup                                                                #
# --------------------------------------------------------------------------- #


def test_delete_branch_force_only_when_merged(setup: Setup) -> None:
    _git("merge", "-q", "--ff-only", "am/task", cwd=setup.main)
    _git("worktree", "remove", str(setup.worktree), cwd=setup.main)
    _git("checkout", "-q", "-b", "elsewhere", "HEAD~1", cwd=setup.main)
    merge.delete_branch(str(setup.main), "am/task", "dev")
    assert "am/task" not in _git("branch", "--list", cwd=setup.main)

    _git("branch", "unmerged", cwd=setup.main)
    _commit(setup.main, "u.txt", "u\n")
    _git("checkout", "-q", "dev", cwd=setup.main)
    _git("branch", "-f", "unmerged", "elsewhere", cwd=setup.main)
    with pytest.raises(merge.Stop):
        merge.delete_branch(str(setup.main), "unmerged", "dev")


def test_cli_json(setup: Setup) -> None:
    res = CliRunner().invoke(merge.app, ["task", "--json"])
    assert res.exit_code == 0
    out = json.loads(res.stdout)
    assert (out["task_id"], out["tag"], out["cleanup"]) == ("568", "v0.0.1-dev.0", "ok")
    assert out["board"] == "done"


def test_no_dev_explicit_base_skips_release(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    s = _make(tmp_path, monkeypatch, base="master")
    state = merge.land("task", "master")
    assert (state.base, state.tag, state.release) == ("master", "push pending", False)
    assert s.fake.releases == 0
    assert (s.main / "b.txt").exists()


# --------------------------------------------------------------------------- #
# Shortcut proposals                                                            #
# --------------------------------------------------------------------------- #

# Split so this file carries no marker of its own.
MARKER = "# short" + "cut:"


def _add_markers(repo: Path, *notes: str) -> None:
    body = "".join(f"{MARKER} {n}\n" for n in notes)
    _commit(repo, "s.py", body, "feat: s\n\nTask: #568")


def test_one_proposal_for_all_shortcuts(setup: Setup) -> None:
    _add_markers(setup.worktree, "first", "second")
    res = CliRunner().invoke(merge.app, ["task", "--json"])
    assert res.exit_code == 0
    assert json.loads(res.stdout)["proposal"] == "p4"
    ((title, project, task_id, why),) = setup.fake.proposals
    assert (title, project, task_id) == ("Shortcuts left by #568: 2", "Me", "568")
    assert why == f"s.py:1 {MARKER} first; s.py:2 {MARKER} second"


def test_long_shortcut_list_is_clipped(setup: Setup) -> None:
    _add_markers(setup.worktree, "x" * 200, "y" * 200)
    merge.land("task", "dev")
    assert len(setup.fake.proposals[0][3]) == 300


def test_no_proposal_without_shortcuts(setup: Setup) -> None:
    assert merge.land("task", "dev").proposal == ""
    assert setup.fake.proposals == []


def test_no_proposal_without_a_task(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    s = _make(tmp_path, monkeypatch, trailer="")
    _commit(s.worktree, "s.py", f"{MARKER} x\n")
    merge.land("task", "dev")
    assert s.fake.proposals == []


def test_failed_proposal_only_warns(setup: Setup) -> None:
    _add_markers(setup.worktree, "a")
    setup.fake.propose_ok = False
    res = CliRunner().invoke(merge.app, ["task", "--json"])
    assert res.exit_code == 0
    assert "shortcuts not proposed: zen-board: no db" in res.stderr
    assert json.loads(res.stdout)["proposal"] == ""


def test_resumed_merge_proposes_once(setup: Setup) -> None:
    _add_markers(setup.worktree, "a")
    setup.fake.board_ok = False
    assert _code() == merge.EXIT_BOARD
    assert setup.fake.proposals == []
    setup.fake.board_ok = True
    merge.land("task", "dev")
    assert [p[0] for p in setup.fake.proposals] == ["Shortcuts left by #568: 1"]


def test_regated_merge_does_not_double_the_list(setup: Setup) -> None:
    _add_markers(setup.worktree, "a")
    _commit(setup.main, "z.txt", "z\n")
    assert _code() == merge.EXIT_NOT_FF
    _git("rebase", "-q", "dev", cwd=setup.worktree)
    merge.land("task", "dev")
    assert [p[0] for p in setup.fake.proposals] == ["Shortcuts left by #568: 1"]


def test_propose_command_dry_run_echoes(
    setup: Setup, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.undo()
    monkeypatch.setattr(merge, "DRY_RUN", True)
    merge.run_board_propose(str(setup.main), "t", "Me", "568", "why")
    err = capsys.readouterr().err
    assert "board.py add t --project Me --leftover --related 568 --why why" in err


# --------------------------------------------------------------------------- #
# Phase-suffixed task IDs                                                       #
# --------------------------------------------------------------------------- #

SUFFIX_WARNING = "has a phase suffix but no --phase"


@pytest.mark.parametrize(
    ("raw", "expected"),
    [
        ("568", ("568", "")),
        ("#568", ("568", "")),
        ("1168-P2", ("1168", "P2")),
        ("#1168-P12", ("1168", "P12")),
        ("1168-p2", ("1168", "p2")),
        ("MB-1159", ("1159", "")),
        ("mb-1159", ("1159", "")),
        ("#MB-1168-P2", ("1168", "P2")),
        ("MB-", ("MB-", "")),
        ("MB-abc", ("MB-abc", "")),
        ("1168-P", ("1168-P", "")),
        ("abc", ("abc", "")),
        ("", ("", "")),
    ],
)
def test_normalize_task(raw: str, expected: tuple[str, str]) -> None:
    assert merge.normalize_task(raw) == expected


def test_suffixed_trailer_non_final_phase_notes_bare_id(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
) -> None:
    s = _make(tmp_path, monkeypatch, trailer="\n\nTask: #1168-P2")
    sha = _sha(s.worktree, "HEAD")
    state = merge.land("task", "dev", phase="2/3")
    assert state.board == "noted"
    assert s.fake.boards == []
    assert s.fake.notes == [("1168", f"phase 2/3 · v0.0.1-dev.0 · {sha}{UNUSED}")]
    assert SUFFIX_WARNING not in capsys.readouterr().err


def test_suffixed_trailer_final_phase_closes_bare_id(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    s = _make(tmp_path, monkeypatch, trailer="\n\nTask: 1168-P3")
    state = merge.land("task", "dev", phase="3/3")
    assert state.board == "done"
    assert s.fake.notes == []
    assert s.fake.boards[0][0] == "1168"
    assert s.fake.boards[0][1].startswith("phase 3/3 · ")


def test_suffixed_trailer_without_phase_warns_and_closes(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
) -> None:
    s = _make(tmp_path, monkeypatch, trailer="\n\nTask: 1168-P2")
    state = merge.land("task", "dev")
    assert (state.task_id, state.board) == ("1168", "done")
    assert s.fake.boards[0][0] == "1168"
    assert (
        "zen-merge: task 1168-P2 has a phase suffix but no --phase; closing the task"
        in capsys.readouterr().err
    )
    assert "1168-P2" not in merge.summary_line(state)


def test_mb_prefixed_trailer_closes_bare_id(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    s = _make(tmp_path, monkeypatch, trailer="\n\nTask: MB-1159")
    state = merge.land("task", "dev")
    assert (state.task_id, state.board) == ("1159", "done")
    assert s.fake.boards[0][0] == "1159"


def test_task_flag_suffix_is_reduced(
    setup: Setup, capsys: pytest.CaptureFixture[str]
) -> None:
    state = merge.land("task", "dev", task="1168-P2")
    assert (state.task_id, setup.fake.boards[0][0]) == ("1168", "1168")
    err = capsys.readouterr().err
    assert "--task 1168 overrides Task: 568" in err
    assert SUFFIX_WARNING in err


def test_task_flag_matching_suffixed_trailer_is_no_override(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
) -> None:
    _make(tmp_path, monkeypatch, trailer="\n\nTask: #1168-P2")
    state = merge.land("task", "dev", phase="2/3", task="1168")
    assert state.task_id == "1168"
    assert "overrides" not in capsys.readouterr().err


def test_task_flag_mismatch_with_suffixed_trailer_warns_normalized(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
) -> None:
    _make(tmp_path, monkeypatch, trailer="\n\nTask: #1168-P2")
    merge.land("task", "dev", phase="2/3", task="900")
    assert "--task 900 overrides Task: 1168\n" in capsys.readouterr().err


def test_resume_heals_saved_suffixed_task_id(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    s = _make(tmp_path, monkeypatch, trailer="\n\nTask: #1168-P2")
    s.fake.board_ok = False
    assert _code() == merge.EXIT_BOARD
    path = merge.state_path("task")
    saved = json.loads(path.read_text())
    saved["task_id"] = "1168-P2"
    path.write_text(json.dumps(saved))
    s.fake.board_ok = True
    s.fake.boards.clear()
    state = merge.land("task", "dev", phase="3/3")
    assert state.task_id == "1168"
    assert [b[0] for b in s.fake.boards] == ["1168"]
    assert s.fake.releases == 1


# --------------------------------------------------------------------------- #
# First use                                                                     #
# --------------------------------------------------------------------------- #

_USED = {"result": "pass", "proof": "shot.png"}


def _screen_change(setup: Setup, body: str = "<p>one</p>\n") -> None:
    _commit(setup.worktree, "page.tsx", body, "feat: page\n\nTask: #568")


def _record(
    setup: Setup, tmp_path: Path, monkeypatch: pytest.MonkeyPatch, text: str = "pass"
) -> None:
    """A real record, stored by a second session through zen-first-use."""
    first_use = merge.load_script("zen_first_use", merge.HERE / "first_use.py")
    (tmp_path / "shot.png").write_bytes(b"png")
    screen = {
        "name": "Page",
        "options": [{"name": "Open", **_USED}],
        "empty": _USED,
        "prefilled": _USED,
        "closes": [{"name": "Escape", **_USED}],
        "text": {**_USED, "result": text},
    }
    report = first_use.parse_report(
        {"task": "568", "data": "real", "screens": [screen]}, tmp_path
    )
    branch = first_use.open_branch("s1", str(setup.worktree), "am/task", "dev")
    with monkeypatch.context() as patch:
        patch.setenv("AGENT_MANAGER_SESSION_ID", "t2")
        first_use.store("t2", branch, report)


def _assert_nothing_landed(setup: Setup, head: str) -> None:
    assert _git("rev-parse", "HEAD", cwd=setup.main) == head
    assert setup.worktree.exists()
    assert setup.fake.releases == 0
    assert setup.fake.boards == [] and setup.fake.notes == []
    assert not any(c[0] in ("archive", "kill") for c in setup.fake.calls)


@pytest.mark.parametrize("args", [[], ["--phase", "1/2"], ["--dry-run"]])
def test_screen_branch_without_a_first_use_is_refused(
    setup: Setup, tmp_path: Path, monkeypatch: pytest.MonkeyPatch, args: list[str]
) -> None:
    log = _stub_just(tmp_path, monkeypatch)
    _screen_change(setup)
    _commit(setup.worktree, "justfile", "merge-gate:\n    true\n")
    head = _git("rev-parse", "HEAD", cwd=setup.main)
    res = CliRunner().invoke(merge.app, ["task", "--json", *args])
    assert res.exit_code == 9
    out = json.loads(res.stdout)
    assert (out["ok"], out["exit"]) == (False, 9)
    assert "first use missing: page.tsx changed" in out["error"]
    assert "--saved first-use" in res.stderr
    assert not log.exists()
    _assert_nothing_landed(setup, head)


def test_first_use_comes_before_zen_gate(setup: Setup) -> None:
    _screen_change(setup)
    _commit(setup.worktree, "c.test.ts", "it.only('x', () => {})\n")
    assert _code() == merge.EXIT_FIRST_USE


@pytest.mark.parametrize("kind", ["stale", "failed"])
def test_bad_first_use_is_refused(
    setup: Setup, tmp_path: Path, monkeypatch: pytest.MonkeyPatch, kind: str
) -> None:
    _screen_change(setup)
    head = _git("rev-parse", "HEAD", cwd=setup.main)
    _record(setup, tmp_path, monkeypatch, "fail" if kind == "failed" else "pass")
    if kind == "stale":
        _screen_change(setup, "<p>two</p>\n")
    with pytest.raises(merge.Stop) as exc:
        merge.land("task", "dev")
    assert exc.value.code == merge.EXIT_FIRST_USE
    assert f"first use {kind}: " in str(exc.value)
    _assert_nothing_landed(setup, head)


@pytest.mark.parametrize("rebased", [False, True])
def test_valid_first_use_lands(
    setup: Setup, tmp_path: Path, monkeypatch: pytest.MonkeyPatch, rebased: bool
) -> None:
    _screen_change(setup)
    _record(setup, tmp_path, monkeypatch)
    if rebased:
        _commit(setup.main, "z.txt", "z\n")
        _git("rebase", "-q", "dev", cwd=setup.worktree)
    res = CliRunner().invoke(merge.app, ["task", "--json"])
    assert res.exit_code == 0, res.output
    assert json.loads(res.stdout)["first_use"] == "pass by t2"
    assert (setup.main / "page.tsx").exists()
    assert setup.fake.boards[0][1].endswith(" · first use: pass by t2")


@pytest.mark.parametrize(
    "broken", ["record", "record-keys", "config", "crash", "import"]
)
def test_broken_first_use_check_stops_before_the_merge(
    setup: Setup, tmp_path: Path, monkeypatch: pytest.MonkeyPatch, broken: str
) -> None:
    _screen_change(setup)
    head = _git("rev-parse", "HEAD", cwd=setup.main)
    record = tmp_path / "state" / "zen-first-use" / "s1.json"
    record.parent.mkdir(parents=True)
    if broken == "record":
        record.mkdir()
    elif broken == "record-keys":
        record.write_text("[]")
    elif broken == "config":
        brain = tmp_path / "home" / ".claude" / "second-brain.json"
        brain.parent.mkdir(parents=True)
        brain.write_text("{")
    else:
        bad = tmp_path / "scripts"
        bad.mkdir()
        body = "def (" if broken == "import" else "def open_branch(*a):\n    1 / 0\n"
        (bad / "first_use.py").write_text(body)
        monkeypatch.setattr(merge, "HERE", bad)
    res = CliRunner().invoke(merge.app, ["task"])
    assert res.exit_code == merge.EXIT_ERROR, res.output
    assert "first use check failed: " in res.stderr
    _assert_nothing_landed(setup, head)
    saved = merge.load_state("task")
    assert saved is not None and saved.phases["gate"] == "failed"
    assert "merge" not in saved.phases


def test_hand_merged_screen_branch_is_reported_unchecked(setup: Setup) -> None:
    _screen_change(setup)
    _git("merge", "-q", "--ff-only", "am/task", cwd=setup.main)
    state = merge.land("task", "dev")
    assert state.first_use == "not checked: already merged"


@pytest.mark.parametrize(
    "refusal", ["session never reported; pass --force", '{"error": "use --force"}']
)
def test_archive_refusal_is_retried_with_force(setup: Setup, refusal: str) -> None:
    setup.fake.archive_refusal = refusal
    merge.land("task", "dev")
    assert [c for c in setup.fake.calls if c[0] == "archive"] == [
        ("archive", "s1", "--json"),
        ("archive", "s1", "--json", "--force"),
    ]
    assert not setup.worktree.exists()


@pytest.mark.parametrize(
    ("refusal", "tries"), [("daemon not running", 1), ("still refused: --force", 2)]
)
def test_failed_archive_stops(setup: Setup, refusal: str, tries: int) -> None:
    setup.fake.archive_refusal = refusal
    setup.fake.forced_ok = False
    with pytest.raises(merge.Stop) as exc:
        merge.land("task", "dev")
    assert exc.value.code == merge.EXIT_ERROR and refusal in str(exc.value)
    assert [c[0] for c in setup.fake.calls].count("archive") == tries
    assert setup.worktree.exists()


def test_presets_never_tell_an_agent_to_create_a_task() -> None:
    config = json.loads(
        (Path(__file__).parent.parent / "agent-manager" / "config.json").read_text()
    )
    by_name = {p["name"]: p["instructions"] for p in config["presets"]}
    for text in by_name.values():
        assert "into To Do tasks" not in text
        assert "becomes a Human Approval task" not in text


# A budget so presets do not grow unnoticed, not a transport limit.
def test_presets_stay_within_their_size_budget() -> None:
    config = json.loads(
        (Path(__file__).parent.parent / "agent-manager" / "config.json").read_text()
    )
    by_name = {p["name"]: p["instructions"] for p in config["presets"]}
    budgets = {"worker-rules": 11000, "spec-writer": 8000, "routine": 8000}
    for name, limit in budgets.items():
        assert len(by_name[name].encode()) < limit, name


def test_presets_use_bare_task_id() -> None:
    config = json.loads(
        (Path(__file__).parent.parent / "agent-manager" / "config.json").read_text()
    )
    by_name = {p["name"]: p["instructions"] for p in config["presets"]}
    rules = by_name["worker-rules"]
    assert "bare numeric board task ID" in rules
    assert "(`WORKER_DONE 1168`, never `1168-P2`)" in rules
    assert "bare numeric task ID (name a phase in words" in by_name["orchestrator"]


def test_worker_rules_preset_names_wt_db() -> None:
    config = json.loads(
        (Path(__file__).parent.parent / "agent-manager" / "config.json").read_text()
    )
    rules = next(p for p in config["presets"] if p["name"] == "worker-rules")
    assert "run `just wt-db` before any migrating recipe" in rules["instructions"]


if __name__ == "__main__":
    sys.exit(pytest.main([__file__, "-q"]))
