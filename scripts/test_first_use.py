#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = [
#     "typer>=0.12",
#     "pytest>=8.0",
# ]
# ///
"""Tests for scripts/first_use.py.

Run with:  uv run scripts/test_first_use.py
"""

from __future__ import annotations

import importlib.util
import json
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path

import pytest
from typer.testing import CliRunner, Result

_spec = importlib.util.spec_from_file_location(
    "first_use", Path(__file__).parent / "first_use.py"
)
assert _spec is not None and _spec.loader is not None
first_use = importlib.util.module_from_spec(_spec)
sys.modules["first_use"] = first_use
_spec.loader.exec_module(first_use)


def _git(*args: str, cwd: Path) -> str:
    return subprocess.run(
        ["git", *args], cwd=cwd, capture_output=True, text=True, check=True
    ).stdout


def _commit(repo: Path, files: dict[str, str | bytes]) -> None:
    for name, content in files.items():
        path = repo / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(content.encode() if isinstance(content, str) else content)
    _git("add", "-A", cwd=repo)
    _git("commit", "-q", "-m", "change", cwd=repo)


@dataclass
class Env:
    home: Path
    main: Path
    worktree: Path
    tmp: Path

    def run(self, *args: str) -> Result:
        return CliRunner().invoke(first_use.app, [*args])

    def record(self, report: object) -> Result:
        path = self.tmp / "report.json"
        path.write_text(json.dumps(report))
        return self.run("record", "author", "--file", str(path))

    def check(self) -> tuple[int, dict[str, object]]:
        result = self.run("check", "author", "--json")
        assert result.exit_code in (0, 9), result.output
        return result.exit_code, json.loads(result.stdout)

    def saved(self) -> dict[str, object]:
        path = self.home / ".local/state/zen-first-use/a1.json"
        return json.loads(path.read_text())

    def config(self, text: str) -> None:
        folder = self.home / "vault" / "config"
        folder.mkdir(parents=True, exist_ok=True)
        (folder / "zen-merge.json").write_text(text)

    def override(self, **globs: list[str]) -> None:
        self.config(json.dumps({"repos": {"~/repo": globs}}))


@pytest.fixture
def env(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Env:
    home = tmp_path / "home"
    main, wt = home / "repo", home / "wt"
    (home / "vault").mkdir(parents=True)
    (home / ".claude").mkdir()
    (home / ".claude" / "second-brain.json").write_text('{"vault": "~/vault"}')
    main.mkdir()
    _git("init", "-q", "-b", "dev", cwd=main)
    _git("config", "user.email", "t@t.dev", cwd=main)
    _git("config", "user.name", "tester", cwd=main)
    _commit(main, {"base.ts": "base\n"})
    _git("worktree", "add", "-q", "-b", "am/task", str(wt), cwd=main)
    _commit(wt, {"ui/page.tsx": "<p>one</p>\n"})
    row = {"id": "a1", "name": "author", "directory": str(wt), "branch": "am/task"}
    monkeypatch.setattr(first_use._sessions, "list_sessions", lambda: [row])
    monkeypatch.setenv("HOME", str(home))
    monkeypatch.delenv("XDG_STATE_HOME", raising=False)
    monkeypatch.setenv("AGENT_MANAGER_SESSION_ID", "t2")
    (tmp_path / "shot.png").write_bytes(b"png")
    (tmp_path / "empty.png").touch()
    return Env(home=home, main=main, worktree=wt, tmp=tmp_path)


def _screen() -> dict[str, object]:
    ok = {"result": "pass", "proof": "shot.png"}
    return {
        "name": "Login",
        "options": [{"name": "Sign in", **ok}],
        "empty": {"result": "n/a", "why": "no list on it"},
        "prefilled": dict(ok),
        "closes": [{"name": "Escape", **ok}],
        "text": dict(ok),
    }


def _report(**screen: object) -> dict[str, object]:
    return {"task": "42", "data": "real", "screens": [{**_screen(), **screen}]}


# --------------------------------------------------------------------------- #
# record                                                                        #
# --------------------------------------------------------------------------- #


def test_a_second_session_records_a_pass(env: Env) -> None:
    assert env.check()[0] == 9
    result = env.record(_report())
    assert result.exit_code == 0, result.output
    saved = env.saved()
    assert saved["tester"] == "t2"
    assert saved["commit"] == _git("rev-parse", "am/task", cwd=env.main).strip()
    assert saved["content_id"] and saved["at"]
    screens = saved["screens"]
    assert isinstance(screens, list)
    assert screens[0]["text"]["proof"] == str((env.tmp / "shot.png").resolve())
    assert env.check() == (
        0,
        {"ok": True, "first_use": "pass by t2", "reason": "", "fix": ""},
    )


@pytest.mark.parametrize("caller", ["a1", ""])
def test_the_author_or_no_session_is_refused(
    env: Env, monkeypatch: pytest.MonkeyPatch, caller: str
) -> None:
    monkeypatch.setenv("AGENT_MANAGER_SESSION_ID", caller)
    for result in (
        env.record(_report()),
        env.run("record", "author", "--not-visible", "a rename"),
    ):
        assert result.exit_code == 2
        assert ("another session" if caller else "is not set") in result.output
    assert not (env.home / ".local").exists()


OK = {"result": "pass", "proof": "shot.png"}
REFUSED: list[tuple[dict[str, object], str]] = [
    ({**_report(), "screens": []}, "screens is empty"),
    ({**_report(), "extra": 1}, "report: unknown key 'extra'"),
    ({**_report(), "data": "stand-in: "}, "data: want 'real' or"),
    ({**_report(), "data": "mostly real"}, "data: want 'real' or"),
    ({**_report(), "task": ""}, "task: want a non-empty text"),
    (_report(options=[]), "screen 'Login': options is empty"),
    (_report(closes=[]), "screen 'Login': closes is empty"),
    (_report(colour="red"), "unknown key 'colour'"),
    (_report(options=[OK]), "options[0].name: want a non-empty text"),
    (
        _report(options=[{"name": "Go", **OK, "note": "x"}]),
        "options[0]: unknown key 'note'",
    ),
    (_report(text={**OK, "name": "x"}), "text: unknown key 'name'"),
    (_report(text={"result": "ok"}), "text.result: want pass, fail or n/a"),
    (_report(text={"result": "pass"}), "text.proof: want a non-empty text"),
    (
        _report(closes=[{"name": "Back", "result": "fail", "proof": "gone.png"}]),
        "closes[0] 'Back'.proof: no file at",
    ),
    (_report(text={"result": "pass", "proof": "empty.png"}), "empty.png is empty"),
    (_report(text={"result": "pass", "proof": "."}), "text.proof: no file at"),
    (_report(empty={"result": "n/a"}), "empty.why: want a non-empty text"),
    (_report(empty={"result": "n/a", "why": " "}), "empty.why: want a non-empty"),
]


@pytest.mark.parametrize(("report", "message"), REFUSED, ids=[m for _, m in REFUSED])
def test_a_bad_report_is_refused_by_name(
    env: Env, report: dict[str, object], message: str
) -> None:
    result = env.record(report)
    assert result.exit_code == 2
    assert message in result.output
    assert not (env.home / ".local").exists()


def test_a_missing_check_is_refused(env: Env) -> None:
    screen = _screen()
    del screen["prefilled"]
    result = env.record({**_report(), "screens": [screen]})
    assert result.exit_code == 2
    assert "prefilled is missing" in result.output


def test_uncommitted_code_is_refused(env: Env) -> None:
    (env.worktree / "ui/page.tsx").write_text("<p>two</p>\n")
    result = env.record(_report())
    assert result.exit_code == 2
    assert "uncommitted changes (ui/page.tsx)" in result.output


def test_a_failed_check_is_stored_and_blocks(env: Env) -> None:
    fail = {"name": "Escape", "result": "fail", "proof": "shot.png", "why": "hangs"}
    result = env.record(_report(closes=[fail]))
    assert result.exit_code == 0
    assert "failed: Login: closes 'Escape'" in result.output
    code, verdict = env.check()
    assert (code, verdict["first_use"]) == (9, "failed")
    assert verdict["reason"] == "Login: closes 'Escape'"
    assert "zen-route spawn normal" in str(verdict["fix"])


def test_not_visible_replaces_the_record(env: Env) -> None:
    env.record(_report(text={"result": "fail", "proof": "shot.png"}))
    result = env.run("record", "author", "--not-visible", "a type changed")
    assert result.exit_code == 0, result.output
    assert env.check()[1]["first_use"] == "not visible: a type changed"
    _commit(env.worktree, {"ui/page.tsx": "<p>two</p>\n"})
    assert env.check()[1]["first_use"] == "stale"
    assert env.run("record", "author", "--not-visible", " ").exit_code == 2
    assert env.run("record", "author").exit_code == 2


# --------------------------------------------------------------------------- #
# content id                                                                    #
# --------------------------------------------------------------------------- #


def test_a_rebase_keeps_the_record(env: Env) -> None:
    env.record(_report())
    _commit(env.main, {"other.ts": "x\n"})
    _git("rebase", "-q", "dev", cwd=env.worktree)
    assert env.saved()["commit"] != _git("rev-parse", "am/task", cwd=env.main).strip()
    assert env.check()[0] == 0


def test_docs_and_tests_keep_the_record(env: Env) -> None:
    env.record(_report())
    _commit(env.worktree, {"README.md": "x\n", "ui/page.test.tsx": "it()\n"})
    assert env.check()[0] == 0


@pytest.mark.parametrize("name", ["ui/page.tsx", "lib/api.ts"])
def test_a_code_edit_makes_it_stale(env: Env, name: str) -> None:
    env.record(_report())
    _commit(env.worktree, {name: "<p>two</p>\n"})
    code, verdict = env.check()
    assert (code, verdict["first_use"]) == (9, "stale")
    assert "changed since the record" in str(verdict["reason"])


def test_a_new_picture_makes_it_stale(env: Env) -> None:
    _commit(env.worktree, {"ui/logo.png": b"\0one"})
    env.record(_report())
    assert env.check()[0] == 0
    _commit(env.worktree, {"ui/logo.png": b"\0two"})
    assert env.check()[1]["first_use"] == "stale"


def test_the_users_diff_config_does_not_matter(env: Env) -> None:
    env.record(_report())
    for key, value in (("diff.noprefix", "true"), ("diff.context", "0")):
        _git("config", key, value, cwd=env.main)
    assert env.check()[0] == 0


# --------------------------------------------------------------------------- #
# screens                                                                       #
# --------------------------------------------------------------------------- #


def _drop_page(env: Env) -> None:
    _git("reset", "-q", "--hard", "dev", cwd=env.worktree)


@pytest.mark.parametrize(
    ("name", "needed"),
    [
        ("a.tsx", True),
        ("deep/er/a.css", True),
        ("a.html", True),
        ("a.ts", False),
        ("a.test.tsx", False),
        ("tests/a.html", False),
    ],
)
def test_which_files_are_screens(env: Env, name: str, needed: bool) -> None:
    _drop_page(env)
    _commit(env.worktree, {name: "x\n"})
    code, verdict = env.check()
    assert (code, verdict["first_use"]) == (
        (9, "missing") if needed else (0, "not needed")
    )


def test_a_deleted_screen_counts(env: Env) -> None:
    _drop_page(env)
    _commit(env.main, {"old.tsx": "x\n"})
    _git("rebase", "-q", "dev", cwd=env.worktree)
    assert env.check()[0] == 0
    _git("rm", "-q", "old.tsx", cwd=env.worktree)
    _git("commit", "-q", "-m", "drop", cwd=env.worktree)
    assert env.check()[0] == 9


def test_overrides_add_and_drop_globs(env: Env) -> None:
    env.override(not_screens=["ui/*"])
    assert env.check()[0] == 0
    _commit(env.worktree, {"tui/view.rs": "x\n"})
    assert env.check()[0] == 0
    env.override(screens=["tui/*.rs"], not_screens=["ui/*"])
    code, verdict = env.check()
    assert code == 9
    assert str(verdict["reason"]).startswith("tui/view.rs changed")
    env.config(json.dumps({"repos": {"~/elsewhere": {"not_screens": ["ui/*"]}}}))
    assert str(env.check()[1]["reason"]).startswith("ui/page.tsx changed")


@pytest.mark.parametrize(
    "text",
    [
        "{",
        "[]",
        '{"repos": []}',
        '{"repos": {"~/repo": []}}',
        '{"repos": {"~/repo": {"screens": "*.rs"}}}',
        '{"repos": {"~/repo": {"not_screens": [1]}}}',
    ],
)
def test_a_broken_config_is_an_error(env: Env, text: str) -> None:
    _drop_page(env)
    env.config(text)
    result = env.run("check", "author")
    assert result.exit_code == 1
    assert "zen-merge.json" in result.output


def test_an_unreadable_config_is_an_error(env: Env) -> None:
    (env.home / "vault/config/zen-merge.json").mkdir(parents=True)
    assert env.run("check", "author").exit_code == 1


def test_a_vault_that_is_not_there_is_an_error(env: Env) -> None:
    (env.home / "vault").rmdir()
    assert env.run("check", "author").exit_code == 1


def test_no_second_brain_means_the_defaults(env: Env) -> None:
    (env.home / ".claude" / "second-brain.json").unlink()
    assert env.check()[0] == 9


# --------------------------------------------------------------------------- #
# errors and base                                                               #
# --------------------------------------------------------------------------- #


def test_an_unknown_session_is_an_error(env: Env) -> None:
    result = env.run("check", "nobody")
    assert result.exit_code == 1
    assert "unknown session 'nobody'" in result.output


def test_a_torn_record_counts_as_missing(env: Env) -> None:
    env.record(_report())
    (env.home / ".local/state/zen-first-use/a1.json").write_text("{")
    code, verdict = env.check()
    assert (code, verdict["first_use"]) == (9, "missing")


def test_the_base_is_dev_else_the_main_checkouts_branch(env: Env) -> None:
    main = str(env.main)
    assert first_use.default_base(main) == "dev"
    _git("branch", "-m", "dev", "master", cwd=env.main)
    _git("branch", "dev/x", cwd=env.main)
    assert first_use.default_base(main) == "master"
    assert env.check()[0] == 9
    _git("checkout", "-q", "-b", "side", cwd=env.main)
    result = env.run("check", "author")
    assert result.exit_code == 1
    assert "pass --base" in result.output
    assert env.run("check", "author", "--base", "master").exit_code == 9


if __name__ == "__main__":
    sys.exit(pytest.main([__file__, "-q", *sys.argv[1:]]))
