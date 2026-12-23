# /// script
# requires-python = ">=3.11"
# dependencies = ["pytest>=8", "typer>=0.12", "tomlkit>=0.13"]
# ///
"""Exercise zen release and both inbox CLIs with the real hook and only scratch Git objects."""

import json
import os
import pty
import sqlite3
import subprocess
import sys
from pathlib import Path

import git_tools
import pytest

sys.path.insert(0, str(git_tools.SCRIPTS))
import test_prepush as hook

env = hook.env
inbox_binary = hook.inbox_binary
live = hook.live
ZEN = Path(os.environ["ZEN_BIN"]).resolve()


@pytest.fixture
def repo(live):
    e = live
    e.vars.update(
        GIT_ALLOW_PROTOCOL="file",
        XDG_CONFIG_HOME=str(e.tmp),
        XDG_STATE_HOME=str(e.tmp),
        XDG_CACHE_HOME=str(e.tmp),
    )
    e.fake("gum", f"#!{sys.executable}\n" + git_tools.FAKE)
    e.vars.update(CASE="release", LOG=str(e.tmp / "calls"))
    (e.tmp / "zen-release").mkdir()
    (e.tmp / "zen-release/config.json").write_text('{"schema":1,"tools":{}}')
    (e.repo / ".git/zen-release.json").write_text(
        '{"schema":1,"branches":{"target":"master"},"phases":{"hooks":false}}'
    )
    hook.write_commit(
        e,
        {
            "package.json": '{\n  "version": "1.0.0"\n}\n',
            "package-lock.json": '{\n  "version": "1.0.0",\n  "packages": {"":{"version":"1.0.0"},"dep":{"version":"1"}}\n}\n',
        },
    )
    e.vars["ASK"] = hook.approved_ask(e, "release", e.git("rev-parse", "HEAD"))
    return e


def release(e, *extra, python=False, approval=True, code=0):
    env = {
        "HOME": str(e.tmp),
        "PATH": f"{e.bin}:/usr/bin:/bin",
        "GIT_CONFIG_GLOBAL": str(e.tmp / "gitconfig"),
        "GIT_CONFIG_NOSYSTEM": "1",
        "AGENT_MANAGER_SESSION_ID": "w1",
        "ZEN_PREPUSH_TTY": str(e.tmp / "no-tty"),
        "FAKE_GITLEAKS_LOG": str(e.gitleaks_log),
        "FAKE_GGSHIELD_LOG": str(e.ggshield_log),
        **e.vars,
    }
    cmd = (
        [sys.executable, git_tools.SCRIPTS / "release.py"]
        if python
        else [ZEN, "release"]
    )
    if approval:
        cmd += ["--approval", e.vars["ASK"]]
    r = subprocess.run(
        [*cmd, "--yes", "--bump", "patch", *extra],
        env=env,
        cwd=e.repo,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        check=False,
    )
    assert r.returncode == code, r.stdout + r.stderr
    return r.stdout


def row(e):
    with sqlite3.connect(e.vars["ZEN_FLOW_DB"]) as db:
        return db.execute(
            "SELECT used_at, used_by, pushed_sha, pushed_by FROM prod_actions WHERE decision_id=?",
            (e.vars["ASK"],),
        ).fetchone()


def test_once(repo):
    e = repo
    before = row(e)
    release(e, "--dry-run")
    assert row(e) == before and not e.remote_sha("master") and not e.git("tag")
    release(e)
    tip = e.git("rev-parse", "HEAD")
    assert e.remote_sha("master") == tip
    assert row(e)[1:] == ("w1", tip, "w1")
    assert e.git("show", "HEAD:package.json").find("1.0.1") > 0
    after = row(e)
    release(e, code=3)
    hook.write_commit(e, {"CHANGELOG.md": "again\n"})
    hook.assert_refused(e.run("push", "origin", "master"), "no approved unused ask")
    assert row(e) == after and e.remote_sha("master") == tip


@pytest.mark.parametrize("inbox_binary", ["go"], indirect=True)
def test_rust_consumes_an_ask_go_filed(repo):
    repo.no_fake("zen-inbox")
    (repo.bin / "zen-inbox").symlink_to(ZEN)
    test_once(repo)


@pytest.mark.parametrize(
    "reason",
    ["empty", "unknown", "sha", "branch", "repo", "action", "hold", "pending", "stale"],
)
def test_refused(repo, reason):
    e = repo
    if reason == "stale":
        e.commit("moved")
    elif reason in ("hold", "pending"):
        with sqlite3.connect(e.vars["ZEN_FLOW_DB"]) as db:
            if reason == "hold":
                db.execute(
                    "UPDATE decisions SET answer_option='b' WHERE id=?",
                    (e.vars["ASK"],),
                )
            else:
                db.execute(
                    "UPDATE decisions SET status='open' WHERE id=?", (e.vars["ASK"],)
                )
    elif reason in ("sha", "branch", "repo", "action"):
        value = {
            "sha": "0" * 40,
            "branch": "prod",
            "repo": "elsewhere",
            "action": "push",
        }[reason]
        with sqlite3.connect(e.vars["ZEN_FLOW_DB"]) as db:
            db.execute(
                f"UPDATE prod_actions SET {reason}=? WHERE decision_id=?",
                (value, e.vars["ASK"]),
            )
    before = row(e)
    head = e.git("rev-parse", "HEAD")
    saved = e.vars["ASK"]
    if reason == "unknown":
        e.vars["ASK"] = "999.9"
    release(e, approval=reason != "empty", code=3)
    e.vars["ASK"] = saved
    assert before == row(e) and not e.remote_sha("master") and not e.git("tag")
    assert e.git("rev-parse", "HEAD") == head
    assert not (e.repo / ".git/release-state.json").exists()


@pytest.mark.parametrize("reason", ["scanner", "hook", "code", "dependency", "hotfix"])
def test_blocked_push(repo, reason):
    e = repo
    if reason == "scanner":
        e.vars["FAKE_GITLEAKS"] = "leak"
    elif reason == "hook":
        hook.repo_hook(e, "pre-push", "exit 1\n")
    elif reason == "hotfix":
        e.git("branch", "dev")
        hotfix = e.commit("hotfix")
        hook.approved_ask(e, "push", hotfix)
        assert e.run("push", "origin", "master").returncode == 0
        e.git("checkout", "-q", "dev")
    else:
        file = "extra" if reason == "code" else "package-lock.json"
        content = (
            "change"
            if reason == "code"
            else (e.repo / file)
            .read_text()
            .replace('"dep":{"version":"1"}', '"dep":{"version":"2"}')
        )
        hook.repo_hook(
            e, "pre-commit", f"cat > {file} <<'END'\n{content}\nEND\ngit add {file}\n"
        )
    before = e.git("ls-remote", "origin")
    release(e, code=1)
    assert row(e)[1:] == ("w1", "", "")
    assert before == e.git("ls-remote", "origin")


@pytest.mark.parametrize("python_first", [True, False])
def test_resume(repo, python_first):
    e = repo
    e.vars["FAKE_GITLEAKS"] = "leak"
    release(e, python=python_first, code=1)
    state = e.repo / ".git/release-state.json"
    data = json.loads(state.read_text())
    assert data["phases"]["push"] == "failed" and data["approval_id"] == e.vars["ASK"]
    used = row(e)[:2]
    head = e.git("rev-parse", "HEAD")
    e.vars["FAKE_GITLEAKS"] = "0"
    release(e, "--resume", python=not python_first, approval=False)
    lock = json.loads((e.repo / "package-lock.json").read_text())
    assert lock["packages"]["dep"]["version"] == "1"
    assert row(e) == (*used, head, "w1")
    assert e.remote_sha("master") == head and not state.exists()
    assert e.git("tag") == "v1.0.1"


def test_premerge_resume(repo):
    e = repo
    cfg = e.repo / ".git/zen-release.json"
    cfg.write_text('{"branches":{"target":"master"},"phases":{"hooks":true}}')
    hook.repo_hook(e, "pre-commit", "exit 1\n")
    release(e, code=1)
    before = row(e)
    (e.repo / ".git/hooks/pre-commit").unlink()
    e.commit("new")
    assert "moved since approval" in release(e, "--resume", approval=False, code=3)
    release(e, "--restart", code=3)
    assert row(e) == before and not e.remote_sha("master") and not e.git("tag")


def test_resume_first_leg(repo):
    e = repo
    e.git("branch", "dev")
    e.git("checkout", "-qb", "feature")
    tip = hook.write_commit(e, {"init.txt": "incoming\n"})
    e.vars["ASK"] = hook.approved_ask(e, "release", tip)
    e.git("checkout", "-q", "dev")
    hook.write_commit(e, {"init.txt": "integration\n"})
    e.git("checkout", "-q", "feature")
    release(e, "--source", "dev", code=1)
    assert e.git("branch", "--show-current") == "dev"
    assert e.git("diff", "--name-only", "--diff-filter=U") == "init.txt"
    e.git("checkout", "--theirs", "--", "init.txt")
    e.git("add", "init.txt")
    release(e, "--resume", approval=False)
    assert e.remote_sha("master") == e.git("rev-parse", "master")
    assert e.git("show", "master:init.txt") == "incoming"
    assert e.git("rev-parse", "master") == e.git("rev-parse", "dev")
    assert row(e)[2:] == (e.remote_sha("master"), "w1")


def test_picker_and_model(env):
    e = env
    (e.repo / "two words").write_text("hello")
    (e.tmp / "zen").mkdir()
    (e.tmp / "zen/config.json").write_text('{"commit":{"model":"fixture-model"}}')
    calls = e.tmp / "calls"
    opts = {
        "HOME": str(e.tmp),
        "XDG_CONFIG_HOME": str(e.tmp),
        "XDG_STATE_HOME": str(e.tmp),
        "XDG_CACHE_HOME": str(e.tmp),
        "ZEN_FLOW_DB": str(e.tmp / "db"),
        "GIT_CONFIG_NOSYSTEM": "1",
        "GIT_CONFIG_GLOBAL": str(e.tmp / "gitconfig"),
        "GIT_ALLOW_PROTOCOL": "file",
        "PATH": f"{e.bin}:/usr/bin:/bin",
        "CASE": "interactive",
        "LOG": str(calls),
    }
    for tool in ("gum", "claude", "gitleaks"):
        e.fake(
            tool,
            f"#!{sys.executable}\n"
            + git_tools.FAKE
            + """
if tool=="gum" and args[0]=="choose":
    print("two words" if "--no-limit" in args else "edit")
if tool=="gum" and args[0]=="write":
    print("fix: edited")
""",
        )
    master, slave = pty.openpty()
    try:
        subprocess.run(
            [ZEN, "commit"],
            cwd=e.repo,
            env=opts,
            stdin=slave,
            stdout=slave,
            stderr=subprocess.PIPE,
            check=True,
        )
    finally:
        os.close(master)
        os.close(slave)
    log = [json.loads(line) for line in calls.read_text().splitlines()]
    assert any(c[0] == "claude" and "fixture-model" in c for c in log)
    assert e.git("log", "-1", "--pretty=%s") == "fix: edited"
    assert e.git("show", "HEAD:two words") == "hello"
    (e.repo / ".env").write_text("fixture")
    master, slave = pty.openpty()
    try:
        r = subprocess.run(
            [ZEN, "commit", "-am", "fix: blocked"],
            cwd=e.repo,
            env=opts,
            stdin=slave,
            stdout=slave,
            stderr=subprocess.PIPE,
            check=False,
        )
        assert r.returncode == 1
        transcript = os.read(master, 4096).decode()
        assert transcript.index(".env — env file") < transcript.index("Aborting.")
    finally:
        os.close(master)
        os.close(slave)
    assert e.git("log", "-1", "--pretty=%s") == "fix: edited"


if __name__ == "__main__":
    sys.exit(pytest.main([__file__, "-q", *sys.argv[1:]]))
