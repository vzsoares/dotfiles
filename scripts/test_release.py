#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = [
#     "tomlkit>=0.13",
#     "typer>=0.12",
#     "pytest>=8.0",
# ]
# ///
"""Tests for scripts/release.py.

Run with:  uv run scripts/test_release.py
(pytest is invoked on this file at the bottom via __main__).
"""

from __future__ import annotations

import importlib.util
import os
import shutil
import sqlite3
import subprocess
import sys
from datetime import UTC, datetime, timedelta
from pathlib import Path
from typing import Self

import pytest
import typer
from test_prepush import inbox_binary  # noqa: F401 - fixture

# Load release.py by path so tests work regardless of cwd / sys.path.
_spec = importlib.util.spec_from_file_location(
    "release", Path(__file__).parent / "release.py"
)
assert _spec is not None and _spec.loader is not None
release = importlib.util.module_from_spec(_spec)
sys.modules["release"] = release  # dataclass introspection looks the module up here
_spec.loader.exec_module(release)


# --------------------------------------------------------------------------- #
# Fixtures                                                                      #
# --------------------------------------------------------------------------- #


def _git(*args: str, cwd: Path | None = None) -> str:
    out = subprocess.run(
        ["git", *args], cwd=cwd, capture_output=True, text=True, check=True
    )
    return out.stdout


@pytest.fixture
def git_repo(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Path:
    """A fresh git repo (in a subdir) as cwd, with an initial commit.

    The repo lives in `tmp_path/repo` so `tmp_path/config` (the XDG config home)
    is a sibling — writing config never dirties the repo's working tree.
    """
    repo = tmp_path / "repo"
    repo.mkdir()
    monkeypatch.chdir(repo)
    _git("init", "-q", "-b", "main", cwd=repo)
    _git("config", "user.email", "t@t.dev", cwd=repo)
    _git("config", "user.name", "tester", cwd=repo)
    (repo / "README.md").write_text("hi\n")
    _git("add", ".", cwd=repo)
    _git("commit", "-q", "-m", "init", cwd=repo)
    return repo


@pytest.fixture(autouse=True)
def _reset_globals(monkeypatch: pytest.MonkeyPatch) -> None:
    # do_release/do_dev_release set these module globals; reset for test isolation.
    monkeypatch.setattr(release, "HEADLESS", False)
    monkeypatch.setattr(release, "DRY_RUN", False)


REAL_CONFIRM_UNAPPROVED = release.confirm_unapproved


@pytest.fixture(scope="session")
def inbox_bin(
    tmp_path_factory: pytest.TempPathFactory,
    inbox_binary: Path,  # noqa: F811
) -> tuple[Path, Path]:
    """PATH dir with the real zen-inbox and a fake agent-manager.

    The fake keeps zen-inbox from reaching real sessions; the cache dir keeps
    its files out of ~/.cache.
    """
    root = tmp_path_factory.mktemp("inbox")
    bin_dir = root / "bin"
    bin_dir.mkdir()
    (bin_dir / "zen-inbox").symlink_to(inbox_binary)
    fake = bin_dir / "agent-manager"
    fake.write_text('#!/bin/sh\n[ "$1" = sessions ] && echo "[]" && exit 0\nexit 1\n')
    fake.chmod(0o755)
    return bin_dir, root / "cache"


@pytest.fixture(autouse=True)
def _own_terminal(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, inbox_bin: tuple[Path, Path]
) -> None:
    """A TTY run in the user's own terminal, on a temp inbox db, by default."""
    bin_dir, cache = inbox_bin
    monkeypatch.delenv("AGENT_MANAGER_SESSION_ID", raising=False)
    monkeypatch.setenv("ZEN_FLOW_DB", str(tmp_path / "zen-flow.db"))
    monkeypatch.setenv("ZEN_INBOX_NO_SPAWN", "1")
    monkeypatch.setenv("XDG_CACHE_HOME", str(cache))
    monkeypatch.setenv("PATH", f"{bin_dir}{os.pathsep}{os.environ['PATH']}")
    monkeypatch.setattr(release, "stdin_is_tty", lambda: True)
    monkeypatch.setattr(release, "confirm_unapproved", lambda prompt: True)


def zen_inbox(
    *args: str, session: str = "", cwd: Path | None = None
) -> subprocess.CompletedProcess[str]:
    env = dict(os.environ)
    if session:
        env["AGENT_MANAGER_SESSION_ID"] = session
    return subprocess.run(
        ["zen-inbox", *args],
        capture_output=True,
        text=True,
        check=False,
        env=env,
        cwd=cwd,
    )


def file_approval(
    branch: str,
    sha: str,
    *,
    repo: str = "repo",
    answer: str = "a",
    cwd: Path | None = None,
) -> str:
    """A prod-action ask from session s1, answered as the panel would.

    Inside the repo, zen-inbox refuses a branch it does not release to.
    """
    asked = zen_inbox(
        "ask", "680", "--session", "s1", "--prod", "release",
        "--repo", repo, "--branch", branch, "--sha", sha, cwd=cwd,
    )  # fmt: skip
    assert asked.returncode == 0, asked.stderr
    approval = asked.stdout.strip()
    if answer:
        panel_answer(approval, "talk" if answer == "talk" else "pick", answer)
    return approval


def panel_answer(approval: str, kind: str, option: str) -> None:
    """Only the user answers a prod-action ask (#691); write the panel's close."""
    now = datetime.now(UTC).isoformat(timespec="seconds")
    with sqlite3.connect(os.environ["ZEN_FLOW_DB"]) as db:
        db.execute(
            "UPDATE decisions SET status = 'answered', answer_kind = ?,"
            " answer_option = ?, delivery = 'sent',"
            " answered_at = ?, rev = rev + 1 WHERE id = ?",
            (kind, "" if kind == "talk" else option, now, approval),
        )


def approval_use(approval: str) -> tuple[str, str]:
    with sqlite3.connect(os.environ["ZEN_FLOW_DB"]) as db:
        row = db.execute(
            "SELECT used_at, used_by FROM prod_actions WHERE decision_id = ?",
            (approval,),
        ).fetchone()
    assert row is not None
    return row[0], row[1]


@pytest.fixture
def xdg_home(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Path:
    monkeypatch.setenv("XDG_CONFIG_HOME", str(tmp_path / "config"))
    return tmp_path / "config"


@pytest.fixture
def offline_gum(monkeypatch: pytest.MonkeyPatch):
    """Silence gum styling and replace `run` with a plain (no gum-spin) runner."""
    monkeypatch.setattr(release, "gum_style", lambda *a, **k: None)

    def plain_run(
        cmd: list[str], *, title: str = "", live: bool = False
    ) -> subprocess.CompletedProcess[str]:
        if release.DRY_RUN:
            return subprocess.CompletedProcess(cmd, 0, "", "")
        return subprocess.run(cmd, text=True, capture_output=True, check=False)

    monkeypatch.setattr(release, "run", plain_run)


def write_config(*, extra_enabled: tuple[str, ...] = ()) -> None:
    """Save a config with git+gum (and any extras) enabled, rest absent."""
    names = ("git", "gum", *extra_enabled)
    tools = {
        n: release.ToolStatus(enabled=True, path=f"/bin/{n}", version="v1")
        for n in names
    }
    release.save_config(
        release.Config(schema=release.CONFIG_SCHEMA, created_at=0.0, tools=tools)
    )


def write_repo_config(
    *, source: str = "", target: str = "", phases: dict[str, bool] | None = None
) -> None:
    """Save a per-repo config so do_release skips the interactive first-run setup."""
    enabled = dict.fromkeys(release.OPTIONAL_PHASES, True)
    if phases:
        enabled.update(phases)
    release.save_repo_config(
        release.RepoConfig(
            schema=release.REPO_SCHEMA,
            source_branch=source,
            target_branch=target,
            phases=enabled,
        )
    )


# --------------------------------------------------------------------------- #
# Config                                                                        #
# --------------------------------------------------------------------------- #


def test_config_path_respects_xdg(xdg_home: Path) -> None:
    assert release.config_path() == xdg_home / "zen-release" / "config.json"


def test_load_config_missing_returns_none(xdg_home: Path) -> None:
    assert release.load_config() is None


def test_config_roundtrip(xdg_home: Path) -> None:
    cfg = release.Config(
        schema=release.CONFIG_SCHEMA,
        created_at=123.0,
        tools={
            "gum": release.ToolStatus(enabled=True, path="/bin/gum", version="v1"),
            "git-cliff": release.ToolStatus(enabled=False, path="", version=""),
        },
    )
    release.save_config(cfg)
    loaded = release.load_config()
    assert loaded is not None
    assert loaded.schema == release.CONFIG_SCHEMA
    assert loaded.enabled("gum") is True
    assert loaded.enabled("git-cliff") is False
    assert loaded.enabled("nonexistent") is False
    assert loaded.tools["gum"].path == "/bin/gum"


def test_load_config_tolerates_garbage(xdg_home: Path) -> None:
    path = release.config_path()
    path.parent.mkdir(parents=True)
    path.write_text('{"schema": "bad", "tools": "nope"}')
    loaded = release.load_config()
    assert loaded is not None
    assert loaded.tools == {}


# --------------------------------------------------------------------------- #
# Tool probing                                                                  #
# --------------------------------------------------------------------------- #


def test_probe_tool_missing() -> None:
    spec = release.ToolSpec(
        "definitely-not-a-real-tool-xyz", ["definitely-not-a-real-tool-xyz"], ""
    )
    status = release.probe_tool(spec)
    assert status.enabled is False
    assert status.path == ""


def test_probe_tool_present() -> None:
    # git is guaranteed present in this environment.
    spec = release.ToolSpec("git", ["git", "--version"], "")
    status = release.probe_tool(spec)
    assert status.enabled is True
    assert status.path != ""
    assert "git" in status.version.lower()


def _enabled(name: str):
    return release.ToolStatus(enabled=True, path=f"/bin/{name}", version="v1")


def _disabled():
    return release.ToolStatus(enabled=False, path="", version="")


def test_missing_required_all_present() -> None:
    tools = {spec.name: _enabled(spec.name) for spec in release.TOOL_SPECS}
    assert release.missing_required(tools) == []


def test_missing_required_flags_required_only() -> None:
    # All required tools missing, all optional present.
    tools = {
        spec.name: (_disabled() if spec.required else _enabled(spec.name))
        for spec in release.TOOL_SPECS
    }
    gaps = {spec.name for spec in release.missing_required(tools)}
    assert gaps == {spec.name for spec in release.TOOL_SPECS if spec.required}
    assert "git" in gaps and "gum" in gaps


def test_missing_required_ignores_optional() -> None:
    # Required present, every optional missing → no required gaps.
    tools = {
        spec.name: (_enabled(spec.name) if spec.required else _disabled())
        for spec in release.TOOL_SPECS
    }
    assert release.missing_required(tools) == []


# --------------------------------------------------------------------------- #
# Semver                                                                        #
# --------------------------------------------------------------------------- #


def test_parse_semver_plain() -> None:
    sv = release.parse_semver("1.2.3")
    assert (sv.major, sv.minor, sv.patch, sv.dev) == (1, 2, 3, None)


def test_parse_semver_dev() -> None:
    sv = release.parse_semver("1.2.3-dev.5")
    assert (sv.major, sv.minor, sv.patch, sv.dev) == (1, 2, 3, 5)


@pytest.mark.parametrize("bad", ["1.2", "v1.2.3", "1.2.3-rc.1", "abc"])
def test_parse_semver_invalid(bad: str) -> None:
    with pytest.raises(typer.Exit):
        release.parse_semver(bad)


# --------------------------------------------------------------------------- #
# Version detection (in real temp repos)                                        #
# --------------------------------------------------------------------------- #


def test_detect_version_default(git_repo: Path) -> None:
    assert release.detect_version() == "0.0.0"


def test_detect_version_from_tag(git_repo: Path) -> None:
    subprocess.run(["git", "tag", "-a", "v2.4.6", "-m", "x"], check=True)
    assert release.detect_version() == "2.4.6"


def test_detect_version_pyproject_wins(git_repo: Path) -> None:
    (git_repo / "pyproject.toml").write_text(
        '[project]\nname = "x"\nversion = "9.9.9"\n'
    )
    subprocess.run(["git", "tag", "-a", "v2.4.6", "-m", "x"], check=True)
    assert release.detect_version() == "9.9.9"


def test_detect_version_package_json(git_repo: Path) -> None:
    (git_repo / "package.json").write_text('{"name": "x", "version": "3.1.4"}\n')
    assert release.detect_version() == "3.1.4"


def test_detect_version_pubspec_in_subdir(git_repo: Path) -> None:
    (git_repo / "app").mkdir()
    (git_repo / "app" / "pubspec.yaml").write_text("name: x\nversion: 0.7.0+7\n")
    subprocess.run(["git", "tag", "-a", "v0.4.0", "-m", "x"], check=True)
    assert release.detect_version() == "0.7.0"


def test_write_version_pubspec_bumps_build(git_repo: Path) -> None:
    (git_repo / "app").mkdir()
    pubspec = git_repo / "app" / "pubspec.yaml"
    pubspec.write_text("name: x\nversion: 0.7.0+7 # app\nenvironment: {}\n")
    state = release.State(version="0.7.1-dev.1", no_merge=True, target_branch="main")
    release.phase_write_version(state)
    assert pubspec.read_text() == (
        "name: x\nversion: 0.7.1-dev.1+8 # app\nenvironment: {}\n"
    )
    # A resumed run keeps the build number it already wrote.
    release.phase_write_version(state)
    assert "version: 0.7.1-dev.1+8" in pubspec.read_text()


def test_fetch_tags_sees_tags_made_on_origin(git_repo: Path, tmp_path: Path) -> None:
    origin = tmp_path / "origin.git"
    _git("clone", "-q", "--bare", str(git_repo), str(origin))
    _git("remote", "add", "origin", str(origin))
    _git("tag", "-a", "v0.5.0", "-m", "ci", cwd=origin)
    assert release.detect_version() == "0.0.0"
    release.fetch_tags()
    assert release.detect_version() == "0.5.0"


def test_ci_owned_releases_turn_off_github_release(git_repo: Path) -> None:
    state = release.State(is_github=True)
    assert release.detected_phase_defaults(state, _empty_config())["github_release"]
    workflows = git_repo / ".github" / "workflows"
    workflows.mkdir(parents=True)
    (workflows / "release.yml").write_text("run: gh release create v1\n")
    assert not release.detected_phase_defaults(state, _empty_config())["github_release"]


# --------------------------------------------------------------------------- #
# Capability detection                                                          #
# --------------------------------------------------------------------------- #


def test_detect_project_type(git_repo: Path) -> None:
    assert release.detect_project_type() == "generic"
    (git_repo / "package.json").write_text('{"name": "x"}')
    assert release.detect_project_type() == "node"
    (git_repo / "pyproject.toml").write_text('[project]\nname="x"\n')
    assert release.detect_project_type() == "python"
    (git_repo / "go.mod").write_text("module x\n")
    assert release.detect_project_type() == "go"


def test_detect_publishable_node(git_repo: Path) -> None:
    (git_repo / "package.json").write_text('{"name": "x", "version": "1.0.0"}')
    assert release.detect_publishable("node") is True
    (git_repo / "package.json").write_text('{"name": "x", "private": true}')
    assert release.detect_publishable("node") is False
    (git_repo / "package.json").write_text('{"version": "1.0.0"}')
    assert release.detect_publishable("node") is False


def test_detect_publishable_python(git_repo: Path) -> None:
    (git_repo / "pyproject.toml").write_text('[project]\nname="x"\n')
    assert release.detect_publishable("python") is False
    (git_repo / "pyproject.toml").write_text(
        '[build-system]\nrequires=["hatchling"]\n[project]\nname="x"\n'
    )
    assert release.detect_publishable("python") is True


# --------------------------------------------------------------------------- #
# Publish idempotency (registry check)                                          #
# --------------------------------------------------------------------------- #


def test_project_name(git_repo: Path) -> None:
    assert release.project_name() == ""
    (git_repo / "package.json").write_text('{"name": "pkg"}')
    assert release.project_name() == "pkg"


def test_already_published_no_name_is_false(git_repo: Path) -> None:
    assert release.already_published("node", "1.0.0") is False


def test_already_published_node_true(
    git_repo: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    (git_repo / "package.json").write_text('{"name": "pkg", "version": "1.0.0"}')
    monkeypatch.setattr(
        release.subprocess,
        "run",
        lambda *a, **k: subprocess.CompletedProcess(a, 0, "1.0.0\n", ""),
    )
    assert release.already_published("node", "1.0.0") is True


def test_already_published_node_false(
    git_repo: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    (git_repo / "package.json").write_text('{"name": "pkg", "version": "1.0.0"}')
    monkeypatch.setattr(
        release.subprocess,
        "run",
        lambda *a, **k: subprocess.CompletedProcess(a, 1, "", "npm ERR! 404"),
    )
    assert release.already_published("node", "1.0.0") is False


def test_already_published_python(
    git_repo: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    import urllib.error
    from email.message import Message

    (git_repo / "pyproject.toml").write_text('[project]\nname = "pkg"\n')

    class _Resp:
        status = 200

        def __enter__(self) -> Self:
            return self

        def __exit__(self, *_a: object) -> None:
            return None

    monkeypatch.setattr("urllib.request.urlopen", lambda url, timeout=5: _Resp())
    assert release.already_published("python", "1.0.0") is True

    def _raise(url: str, timeout: int = 5) -> object:
        raise urllib.error.HTTPError(url, 404, "Not Found", Message(), None)

    monkeypatch.setattr("urllib.request.urlopen", _raise)
    assert release.already_published("python", "1.0.0") is False


def test_publish_records_target(
    git_repo: Path, offline_gum: None, monkeypatch: pytest.MonkeyPatch
) -> None:
    (git_repo / "package.json").write_text('{"name": "pkg", "version": "1.0.0"}')
    monkeypatch.setattr(release, "already_published", lambda *a: False)
    monkeypatch.setattr(release, "gum_confirm", lambda prompt, default=True: True)
    monkeypatch.setattr(
        release,
        "run",
        lambda cmd, *, title="": subprocess.CompletedProcess(cmd, 0, "", ""),
    )
    state = release.State(version="1.0.0", publishable=True, project_type="node")
    release.phase_publish(state)
    assert state.published == "npm: pkg@1.0.0"


def test_publish_skips_when_already_published(
    git_repo: Path, offline_gum: None, monkeypatch: pytest.MonkeyPatch
) -> None:
    (git_repo / "package.json").write_text('{"name": "pkg", "version": "1.0.0"}')
    monkeypatch.setattr(release, "already_published", lambda *a: True)
    state = release.State(version="1.0.0", publishable=True, project_type="node")
    release.phase_publish(state)
    assert state.published == ""  # nothing published


def test_github_release_captures_url(
    git_repo: Path, offline_gum: None, monkeypatch: pytest.MonkeyPatch
) -> None:
    url = "https://github.com/o/r/releases/tag/v1.0.0"
    # `gh release view` → not found (rc 1); `gh release create` (run) → prints URL.
    monkeypatch.setattr(
        release.subprocess,
        "run",
        lambda *a, **k: subprocess.CompletedProcess(a, 1, "", ""),
    )
    monkeypatch.setattr(release, "gum_confirm", lambda prompt, default=True: True)
    monkeypatch.setattr(
        release,
        "run",
        lambda cmd, *, title="": subprocess.CompletedProcess(cmd, 0, url + "\n", ""),
    )
    state = release.State(version="1.0.0", is_github=True, changelog="notes")
    release.phase_github_release(state)
    assert state.github_release_url == url


def test_detect_hook_manager(git_repo: Path) -> None:
    assert release.detect_hook_manager() == "none"
    (git_repo / ".pre-commit-config.yaml").write_text("repos: []\n")
    assert release.detect_hook_manager() == "pre-commit"


def test_detect_hook_manager_lefthook(git_repo: Path) -> None:
    (git_repo / "lefthook.yml").write_text("pre-commit:\n")
    assert release.detect_hook_manager() == "lefthook"


def test_find_config_version_files(git_repo: Path) -> None:
    (git_repo / "app").mkdir()
    target = git_repo / "app" / "config.py"
    target.write_text('VERSION: str = "1.0.0"\n')
    (git_repo / "node_modules").mkdir()
    (git_repo / "node_modules" / "settings.py").write_text('VERSION: str = "0.0.0"\n')
    found = release.find_config_version_files()
    names = {str(p) for p in found}
    assert any("config.py" in n for n in names)
    assert not any("node_modules" in n for n in names)


# --------------------------------------------------------------------------- #
# Version writing                                                               #
# --------------------------------------------------------------------------- #


def test_write_version_config_variants(git_repo: Path) -> None:
    # Unannotated Portuguese key (VERSAO), annotated VERSION, and __version__.
    (git_repo / "core").mkdir()
    (git_repo / "core" / "settings.py").write_text('VERSAO = "1.0.0"\n')
    (git_repo / "app").mkdir()
    (git_repo / "app" / "config.py").write_text('VERSION: str = "1.0.0"\n')
    (git_repo / "pkg").mkdir()
    (git_repo / "pkg" / "settings.py").write_text('__version__ = "1.0.0"\n')
    state = release.State(version="1.2.0", no_merge=True, target_branch="main")
    release.phase_write_version(state)
    assert (git_repo / "core" / "settings.py").read_text() == 'VERSAO = "1.2.0"\n'
    assert (git_repo / "app" / "config.py").read_text() == 'VERSION: str = "1.2.0"\n'
    assert (git_repo / "pkg" / "settings.py").read_text() == '__version__ = "1.2.0"\n'


def test_write_version_preserves_toml(git_repo: Path) -> None:
    (git_repo / "pyproject.toml").write_text(
        '# keep me\n[project]\nname = "x"\nversion = "1.0.0"  # inline\n'
    )
    state = release.State(version="1.2.0", no_merge=True, target_branch="main")
    release.phase_write_version(state)
    text = (git_repo / "pyproject.toml").read_text()
    assert 'version = "1.2.0"' in text
    assert "# keep me" in text
    assert "# inline" in text


LOCK_CASES = {
    "root": (
        (
            '{\n  "name": "a",\n  "version": "1",\n  "packages": {\n    "": {\n'
            '      "version": "1",\n      "x": [{"version": "z"}]\n    },\n'
            '    "node_modules/d": {"version": "1"}\n  }\n}\n'
        ),
        (
            '{\n  "name": "a",\n  "version": "2",\n  "packages": {\n    "": {\n'
            '      "version": "2",\n      "x": [{"version": "z"}]\n    },\n'
            '    "node_modules/d": {"version": "1"}\n  }\n}\n'
        ),
    ),
    "no-root": (
        '{"version":"1","packages":{"dep":{"version":"keep"}}}',
        '{"version":"2","packages":{"dep":{"version":"keep"}}}',
    ),
    "dependency-first": (
        '{"packages":{"d":{"version":"keep"},"":{"version":"1"}},"version":"1"}',
        '{"packages":{"d":{"version":"keep"},"":{"version":"2"}},"version":"2"}',
    ),
    "root-without-version": (
        '{"packages":{"":{"name":"x"},"d":{"version":"keep"}}}',
        '{"packages":{"":{"name":"x"},"d":{"version":"keep"}}}',
    ),
    "legacy": (
        '{"version":"1","lockfileVersion":1,"dependencies":{"d":{"version":"keep"}}}',
        '{"version":"2","lockfileVersion":1,"dependencies":{"d":{"version":"keep"}}}',
    ),
    "packages-array": (
        '{"version":"1","packages":[{"":{"version":"keep"}}]}',
        '{"version":"2","packages":[{"":{"version":"keep"}}]}',
    ),
    "escaped-key": (
        '{"ver\\u0073ion":"1","packages":{"":{"version":"1"}}}',
        '{"version":"2","packages":{"":{"version":"2"}}}'.replace(
            '"version":"2","packages"', '"ver\\u0073ion":"2","packages"'
        ),
    ),
    "non-string": (
        '{"version":1,"packages":{"":{"version":null},"d":{"version":"keep"}}}',
        '{"version":1,"packages":{"":{"version":null},"d":{"version":"keep"}}}',
    ),
}


@pytest.mark.parametrize("case", LOCK_CASES)
def test_write_version_lockfile_touches_only_root_fields(
    git_repo: Path, case: str
) -> None:
    before, after = LOCK_CASES[case]
    lock = git_repo / "package-lock.json"
    lock.write_text(before)
    state = release.State(version="2", no_merge=True, target_branch="main")
    release.phase_write_version(state)
    assert lock.read_text() == after
    release.phase_write_version(state)  # resume is idempotent
    assert lock.read_text() == after


def test_write_version_lockfile_dry_run_leaves_file(
    git_repo: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    lock = git_repo / "package-lock.json"
    lock.write_text(LOCK_CASES["root"][0])
    monkeypatch.setattr(release, "DRY_RUN", True)
    release.phase_write_version(
        release.State(version="2", no_merge=True, target_branch="main")
    )
    assert lock.read_text() == LOCK_CASES["root"][0]


def test_write_version_skips_duplicate_commit(git_repo: Path) -> None:
    (git_repo / "package.json").write_text('{"name": "x", "version": "1.0.0"}\n')
    state = release.State(version="1.1.0", no_merge=True, target_branch="main")
    release.phase_write_version(state)
    first = subprocess.run(
        ["git", "rev-parse", "HEAD"], capture_output=True, text=True, check=True
    ).stdout
    # Re-running with the bump already committed must not create a new commit.
    release.phase_write_version(state)
    second = subprocess.run(
        ["git", "rev-parse", "HEAD"], capture_output=True, text=True, check=True
    ).stdout
    assert first == second


# --------------------------------------------------------------------------- #
# Changelog rendering                                                           #
# --------------------------------------------------------------------------- #


def test_render_changelog_groups() -> None:
    out = release.render_changelog(
        "1.0.0",
        [
            "feat: add thing",
            "fix(core): crash",
            "feat!: breaking",
            "random commit",
        ],
    )
    assert "## v1.0.0" in out
    assert "### Features" in out
    assert "- add thing" in out
    assert "### Bug Fixes" in out
    assert "- crash" in out
    assert "### Other" in out
    assert "- random commit" in out


def _empty_config():
    return release.Config(schema=release.CONFIG_SCHEMA, created_at=0.0, tools={})


def test_changelog_amend_folds_into_bump_commit(
    git_repo: Path, offline_gum: None, monkeypatch: pytest.MonkeyPatch
) -> None:
    """--amend-changelog puts CHANGELOG.md in the bump commit, no separate commit."""
    (git_repo / "package.json").write_text('{"name": "x", "version": "1.0.0"}\n')
    monkeypatch.setattr(
        release, "gum_confirm", lambda prompt, default=True: False
    )  # don't edit
    state = release.State(version="1.1.0", no_merge=True, target_branch="main")
    release.phase_write_version(state)  # makes the "chore: bump version to 1.1.0"
    bump_commit = _git("rev-parse", "HEAD").strip()

    release.phase_changelog(state, _empty_config(), no_changelog=False, amend=True)

    head_subject = _git("log", "-1", "--pretty=%s").strip()
    assert head_subject == "chore: bump version to 1.1.0"  # still the bump commit
    assert _git("rev-parse", "HEAD").strip() != bump_commit  # amended (new hash)
    files = _git("show", "--name-only", "--pretty=", "HEAD").split()
    assert "CHANGELOG.md" in files and "package.json" in files
    # No separate "docs: changelog" commit was made.
    assert "docs: changelog" not in _git("log", "--pretty=%s")


def test_changelog_separate_commit_default(
    git_repo: Path, offline_gum: None, monkeypatch: pytest.MonkeyPatch
) -> None:
    (git_repo / "package.json").write_text('{"name": "x", "version": "1.0.0"}\n')
    monkeypatch.setattr(release, "gum_confirm", lambda prompt, default=True: False)
    state = release.State(version="1.1.0", no_merge=True, target_branch="main")
    release.phase_write_version(state)
    release.phase_changelog(state, _empty_config(), no_changelog=False, amend=False)
    assert "docs: changelog for v1.1.0" in _git("log", "--pretty=%s")


# --------------------------------------------------------------------------- #
# State machine                                                                 #
# --------------------------------------------------------------------------- #


def test_state_roundtrip(git_repo: Path) -> None:
    state = release.State(version="1.2.3", target_branch="prod", no_merge=False)
    state.phases["merge"] = "done"
    release.save_state(state)
    loaded = release.load_state()
    assert loaded is not None
    assert loaded.version == "1.2.3"
    assert loaded.status("merge") == "done"
    assert loaded.status("push") == "pending"


def test_clear_state(git_repo: Path) -> None:
    release.save_state(release.State(version="1.0.0"))
    assert release.state_path().exists()
    release.clear_state()
    assert not release.state_path().exists()
    # Idempotent.
    release.clear_state()


def test_run_phase_skips_done(git_repo: Path, offline_gum: None) -> None:
    state = release.State()
    calls: list[str] = []
    release.run_phase("a", state, lambda: calls.append("a"))
    assert state.status("a") == "done"
    release.run_phase("a", state, lambda: calls.append("a"))  # already done -> skip
    assert calls == ["a"]


def test_run_phase_marks_failed_and_persists(git_repo: Path, offline_gum: None) -> None:
    state = release.State()

    def boom() -> None:
        raise typer.Exit(1)

    with pytest.raises(typer.Exit):
        release.run_phase("b", state, boom)
    assert state.status("b") == "failed"
    reloaded = release.load_state()
    assert reloaded is not None
    assert reloaded.status("b") == "failed"


# --------------------------------------------------------------------------- #
# Per-repo config (.git/zen-release.json)                                       #
# --------------------------------------------------------------------------- #


def test_repo_config_missing_returns_none(git_repo: Path) -> None:
    assert release.load_repo_config() is None


def test_repo_config_roundtrip(git_repo: Path) -> None:
    write_repo_config(source="dev", target="prod", phases={"publish": False})
    cfg = release.load_repo_config()
    assert cfg is not None
    assert cfg.source_branch == "dev"
    assert cfg.target_branch == "prod"
    assert cfg.enabled("publish") is False
    assert cfg.enabled("changelog") is True
    # Lives in .git/, uncommitted.
    assert (git_repo / ".git" / "zen-release.json").exists()


def test_repo_config_enabled_defaults_true_for_unknown(git_repo: Path) -> None:
    cfg = release.RepoConfig(schema=1, source_branch="", target_branch="", phases={})
    assert cfg.enabled("anything") is True


def test_apply_branches_no_merge(git_repo: Path, offline_gum: None) -> None:
    cfg = release.RepoConfig(schema=1, source_branch="", target_branch="", phases={})
    state = release.State()
    release.apply_branches_from_repo(state, cfg)
    assert state.no_merge is True
    assert state.target_branch == "main"  # current branch
    assert state.source_branch == ""


def test_apply_branches_merge(git_repo: Path, offline_gum: None) -> None:
    _git("branch", "prod")
    _git("checkout", "-q", "-b", "dev")
    cfg = release.RepoConfig(
        schema=1, source_branch="dev", target_branch="prod", phases={}
    )
    state = release.State()
    release.apply_branches_from_repo(state, cfg)
    assert state.no_merge is False
    assert state.source_branch == "dev"
    assert state.target_branch == "prod"


def test_apply_branches_missing_branch_aborts(
    git_repo: Path, offline_gum: None
) -> None:
    cfg = release.RepoConfig(
        schema=1, source_branch="ghost", target_branch="main", phases={}
    )
    with pytest.raises(typer.Exit):
        release.apply_branches_from_repo(release.State(), cfg)


def test_apply_branches_feature_branch_chains_through_source(
    git_repo: Path, offline_gum: None
) -> None:
    """On a feature branch with a source configured: chain feature -> source -> target."""
    _git("branch", "dev")
    _git("branch", "prod")
    _git("checkout", "-q", "-b", "feature/xyz")
    cfg = release.RepoConfig(
        schema=1, source_branch="dev", target_branch="prod", phases={}
    )
    state = release.State()
    release.apply_branches_from_repo(state, cfg)
    assert state.no_merge is False
    assert state.branches == ["feature/xyz", "dev", "prod"]
    assert state.source_branch == "dev"  # immediate source = chain[-2]
    assert state.target_branch == "prod"


def test_apply_branches_feature_branch_no_source(
    git_repo: Path, offline_gum: None
) -> None:
    """On a feature branch with no source: chain straight into the target."""
    _git("branch", "prod")
    _git("checkout", "-q", "-b", "feature/xyz")
    cfg = release.RepoConfig(
        schema=1, source_branch="", target_branch="prod", phases={}
    )
    state = release.State()
    release.apply_branches_from_repo(state, cfg)
    assert state.no_merge is False
    assert state.branches == ["feature/xyz", "prod"]
    assert state.source_branch == "feature/xyz"
    assert state.target_branch == "prod"


def test_apply_branches_on_target_uses_configured_source(
    git_repo: Path, offline_gum: None
) -> None:
    """Standing on the target with an empty configured source = no merge, even when
    other branches exist (release in place, no checkout)."""
    _git("branch", "feature/xyz")
    cfg = release.RepoConfig(
        schema=1, source_branch="", target_branch="main", phases={}
    )
    state = release.State()
    release.apply_branches_from_repo(state, cfg)
    assert state.no_merge is True
    assert state.branches == ["main"]
    assert state.source_branch == ""
    assert state.target_branch == "main"


def test_apply_branches_cli_overrides_config(git_repo: Path, offline_gum: None) -> None:
    """--source/--target override the saved repo config for a single run."""
    _git("branch", "prod")
    _git("checkout", "-q", "-b", "feature/xyz")
    cfg = release.RepoConfig(
        schema=1, source_branch="", target_branch="main", phases={}
    )
    state = release.State()
    release.apply_branches_from_repo(
        state, cfg, cli_source="feature/xyz", cli_target="prod"
    )
    assert state.no_merge is False
    assert state.branches == ["feature/xyz", "prod"]
    assert state.target_branch == "prod"


def test_apply_branches_cli_source_still_chains_from_current(
    git_repo: Path, offline_gum: None
) -> None:
    """--source overrides config, but the branch you're on still leads the chain."""
    _git("branch", "dev")
    _git("branch", "prod")
    _git("checkout", "-q", "-b", "feature/xyz")
    cfg = release.RepoConfig(
        schema=1, source_branch="", target_branch="main", phases={}
    )
    state = release.State()
    release.apply_branches_from_repo(state, cfg, cli_source="dev", cli_target="prod")
    assert state.branches == ["feature/xyz", "dev", "prod"]
    assert state.source_branch == "dev"
    assert state.target_branch == "prod"


def test_e2e_disabled_phases_are_skipped(
    git_repo: Path, xdg_home: Path, offline_gum: None, monkeypatch: pytest.MonkeyPatch
) -> None:
    """A repo with changelog/publish/github_release off: tag still cut, no CHANGELOG."""
    write_config()
    write_repo_config(
        source="",
        phases={"changelog": False, "publish": False, "github_release": False},
    )
    monkeypatch.setattr(release, "gum_choose", lambda header, options: options[0])
    monkeypatch.setattr(release, "gum_confirm", lambda prompt, default=True: False)

    release.do_release(
        resume=False, restart=False, dry_run=False, no_scan=False, no_changelog=False
    )

    assert "v0.0.1" in _git("tag").split()
    assert not (git_repo / "CHANGELOG.md").exists()  # changelog phase was skipped


def test_e2e_first_run_creates_repo_config(
    git_repo: Path, xdg_home: Path, offline_gum: None, monkeypatch: pytest.MonkeyPatch
) -> None:
    """No repo config yet → interactive first-run picker writes one, then releases."""
    write_config()  # global config only; no repo config
    monkeypatch.setattr(release, "gum_input", lambda *a, **k: "")  # release current
    monkeypatch.setattr(release, "gum_choose", lambda header, options: options[0])
    # First call (phase multi-select) returns none-checked; rest decline.
    monkeypatch.setattr(release, "gum_choose_multi", lambda h, opts, sel: [])
    monkeypatch.setattr(release, "gum_confirm", lambda prompt, default=True: False)

    release.do_release(
        resume=False, restart=False, dry_run=False, no_scan=False, no_changelog=False
    )

    cfg = release.load_repo_config()
    assert cfg is not None  # the first run persisted a repo config
    assert cfg.source_branch == ""
    # All optional phases were left unchecked in the picker.
    assert cfg.enabled("changelog") is False
    assert "v0.0.1" in _git("tag").split()
    assert not (git_repo / "CHANGELOG.md").exists()


# --------------------------------------------------------------------------- #
# Headless mode (--yes / --bump)                                                #
# --------------------------------------------------------------------------- #


def _add_bare_remote(repo: Path) -> None:
    """Give the repo a pushable origin so headless push succeeds."""
    bare = repo.parent / "bare.git"
    subprocess.run(["git", "init", "--bare", "-q", str(bare)], check=True)
    _git("remote", "add", "origin", str(bare))


def test_headless_release_no_prompts(
    git_repo: Path, xdg_home: Path, offline_gum: None
) -> None:
    """--yes --bump runs a full release start-to-finish with zero gum prompts.

    No gum_* prompt functions are monkeypatched here: if any prompt were reached,
    the headless guard would raise — so passing proves the path is prompt-free.
    """
    write_config()  # no repo config → headless uses ephemeral defaults
    _add_bare_remote(git_repo)
    approval = file_approval("main", _git("rev-parse", "HEAD").strip())
    release.do_release(
        resume=False,
        restart=False,
        dry_run=False,
        no_scan=False,
        no_changelog=False,
        yes=True,
        bump="patch",
        source="",  # release current branch
        approval=approval,
    )
    assert "v0.0.1" in _git("tag").split()
    # Pushed to the bare remote (--yes auto-confirmed the push).
    assert (
        "v0.0.1"
        in subprocess.run(
            ["git", "ls-remote", "--tags", "origin"],
            capture_output=True,
            text=True,
            check=True,
        ).stdout
    )


def test_dry_run_leaves_no_resume_state(
    git_repo: Path, xdg_home: Path, offline_gum: None
) -> None:
    """A dry run must not leave `.git/release-state.json` behind — the next real
    run would otherwise stop at "A previous release is in progress"."""
    write_config()
    _add_bare_remote(git_repo)
    release.do_release(
        resume=False,
        restart=False,
        dry_run=True,
        no_scan=False,
        no_changelog=False,
        yes=True,
        bump="patch",
        source="",
    )
    assert not release.state_path().exists()
    assert "v0.0.1" not in _git("tag").split()


def test_dry_run_restart_keeps_real_state(
    git_repo: Path, xdg_home: Path, offline_gum: None
) -> None:
    """`--dry-run --restart` previews a restart; it must not discard a real resume point."""
    write_config()
    _add_bare_remote(git_repo)
    saved = release.State(version="9.9.9", phases={"merge": "done"})
    release.save_state(saved)
    release.do_release(
        resume=False,
        restart=True,
        dry_run=True,
        no_scan=False,
        no_changelog=False,
        yes=True,
        bump="patch",
        source="",
    )
    kept = release.load_state()
    assert kept is not None and kept.version == "9.9.9"
    assert kept.phases == {"merge": "done"}


def test_headless_requires_bump(
    git_repo: Path, xdg_home: Path, offline_gum: None
) -> None:
    write_config()
    with pytest.raises(typer.Exit):
        release.do_release(
            resume=False,
            restart=False,
            dry_run=False,
            no_scan=False,
            no_changelog=False,
            yes=True,
            bump="",  # missing → abort, no prompt
        )


def test_headless_dev_release(
    git_repo: Path, xdg_home: Path, offline_gum: None
) -> None:
    write_config()
    _add_bare_remote(git_repo)
    _git("switch", "-q", "-c", "dev")
    release.do_dev_release(dry_run=False, yes=True, bump="patch")
    assert "v0.0.1-dev.1" in _git("tag").split()


@pytest.mark.parametrize("branch", ["prod", "main", "master", "release"])
def test_dev_release_refused_on_prod_branches(
    git_repo: Path,
    xdg_home: Path,
    offline_gum: None,
    monkeypatch: pytest.MonkeyPatch,
    branch: str,
) -> None:
    write_config()
    write_repo_config(source="dev", target="release")
    _add_bare_remote(git_repo)
    if branch != "main":
        _git("switch", "-q", "-c", branch)
    head = _git("rev-parse", "HEAD")
    cmds: list[list[str]] = []
    monkeypatch.setattr(
        release, "run", lambda cmd, *, title="", live=False: cmds.append(cmd)
    )
    messages: list[str] = []
    monkeypatch.setattr(release, "fail", messages.append)

    with pytest.raises(typer.Exit):
        release.do_dev_release(dry_run=False, yes=True, bump="patch")

    assert cmds == []
    assert _git("tag") == ""
    assert _git("rev-parse", "HEAD") == head
    assert any(repr(branch) in m for m in messages)


@pytest.mark.parametrize(
    ("branches", "expected"),
    [(("dev", "prod"), ("dev", "prod")), (("dev",), ("", "")), ((), ("", ""))],
)
def test_first_run_branch_defaults(
    git_repo: Path,
    xdg_home: Path,
    offline_gum: None,
    monkeypatch: pytest.MonkeyPatch,
    branches: tuple[str, ...],
    expected: tuple[str, str],
) -> None:
    for name in branches:
        _git("branch", name)
    write_config()
    config = release.load_config()
    assert config is not None

    values: list[str] = []

    def fake_input(header: str, placeholder: str = "", value: str = "") -> str:
        values.append(value)
        return value

    monkeypatch.setattr(release, "gum_input", fake_input)
    monkeypatch.setattr(release, "gum_choose_multi", lambda h, opts, sel: [])
    cfg = release.create_repo_config(release.State(), config)
    assert tuple(values) == expected
    assert (cfg.source_branch, cfg.target_branch) == expected

    headless = release.headless_repo_config(release.State(), config, "", "")
    assert (headless.source_branch, headless.target_branch) == expected
    explicit = release.headless_repo_config(release.State(), config, "", "main")
    assert (explicit.source_branch, explicit.target_branch) == ("", "main")


def test_decide_version_headless_bump(
    git_repo: Path, offline_gum: None, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setattr(release, "HEADLESS", True)
    state = release.State()
    release.decide_version(state, _empty_config(), bump="minor")
    assert state.version == "0.1.0"  # from 0.0.0


# --------------------------------------------------------------------------- #
# Dev release (--dev)                                                           #
# --------------------------------------------------------------------------- #


def test_decide_version_dev_continue(
    git_repo: Path, offline_gum: None, monkeypatch: pytest.MonkeyPatch
) -> None:
    (git_repo / "package.json").write_text('{"name": "x", "version": "1.2.3-dev.2"}\n')
    monkeypatch.setattr(release, "gum_choose", lambda h, opts: opts[0])  # "continue"
    state = release.State()
    release.decide_version_dev(state)
    assert state.version == "1.2.3-dev.3"


def test_decide_version_dev_patch_from_release(
    git_repo: Path, offline_gum: None, monkeypatch: pytest.MonkeyPatch
) -> None:
    (git_repo / "package.json").write_text('{"name": "x", "version": "1.2.3"}\n')
    monkeypatch.setattr(release, "gum_choose", lambda h, opts: opts[0])  # patch
    state = release.State()
    release.decide_version_dev(state)
    assert state.version == "1.2.4-dev.1"


def test_decide_version_dev_custom(
    git_repo: Path, offline_gum: None, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setattr(release, "gum_choose", lambda h, opts: "custom")
    monkeypatch.setattr(release, "gum_input", lambda *a, **k: "2.0.0-dev.1")
    state = release.State()
    release.decide_version_dev(state)
    assert state.version == "2.0.0-dev.1"


def test_phase_tag_dev_message(git_repo: Path, offline_gum: None) -> None:
    state = release.State(version="1.0.0-dev.1", target_branch="main", dev=True)
    release.phase_tag(state)
    notes = _git("for-each-ref", "refs/tags/v1.0.0-dev.1", "--format=%(contents)")
    assert "Dev release" in notes


def test_e2e_dev_release(
    git_repo: Path, xdg_home: Path, offline_gum: None, monkeypatch: pytest.MonkeyPatch
) -> None:
    """--dev: bump to -dev.N, tag current branch; no merge/changelog/repo-config."""
    write_config()  # NOTE: no repo config written — dev mode must not need one
    monkeypatch.setattr(release, "gum_choose", lambda h, opts: opts[0])  # patch -dev.1
    monkeypatch.setattr(
        release, "gum_confirm", lambda prompt, default=True: False
    )  # skip push

    _git("switch", "-q", "-c", "dev")
    release.do_dev_release(dry_run=False)

    assert "v0.0.1-dev.1" in _git("tag").split()
    assert not (git_repo / "CHANGELOG.md").exists()
    assert release.load_repo_config() is None  # dev mode never creates a repo config
    # Dev mode is stateless — it must not write a release-state file at all.
    assert not (git_repo / ".git" / "release-state.json").exists()


def test_dev_release_is_stateless(
    git_repo: Path, xdg_home: Path, offline_gum: None, monkeypatch: pytest.MonkeyPatch
) -> None:
    """A full release's leftover state must not be touched by a dev run."""
    write_config()
    # Simulate an interrupted full release leaving state behind.
    leftover = release.State(version="9.9.9")
    leftover.phases["merge"] = "failed"
    release.save_state(leftover)

    monkeypatch.setattr(release, "gum_choose", lambda h, opts: opts[0])
    monkeypatch.setattr(release, "gum_confirm", lambda prompt, default=True: False)
    _git("switch", "-q", "-c", "dev")
    release.do_dev_release(dry_run=False)

    # The dev run tagged its own version and left the full-release state intact.
    assert "v0.0.1-dev.1" in _git("tag").split()
    survived = release.load_state()
    assert survived is not None
    assert survived.version == "9.9.9"
    assert survived.status("merge") == "failed"


# --------------------------------------------------------------------------- #
# Interactive gum I/O guard                                                     #
# --------------------------------------------------------------------------- #


def test_interactive_gum_keeps_terminal_io(monkeypatch: pytest.MonkeyPatch) -> None:
    """Regression guard: `gum input`/`choose` draw their UI on stderr and read
    the tty. If we capture stderr/stdin the prompt is invisible and looks hung,
    so interactive gum must capture stdout ONLY. (See the open-oembed-widgets
    hang.)"""
    calls: list[tuple[list[str], dict[str, object]]] = []

    def recorder(cmd: list[str], **kwargs: object) -> subprocess.CompletedProcess[str]:
        calls.append((cmd, kwargs))
        return subprocess.CompletedProcess(cmd, 0, "value", "")

    monkeypatch.setattr(release.subprocess, "run", recorder)

    release.gum_input("pick a branch")
    release.gum_choose("pick a bump", ["patch", "minor"])

    assert calls, "gum was never invoked"
    for cmd, kwargs in calls:
        assert cmd[0] == "gum"
        # Capturing both pipes (capture_output=True) is exactly the bug.
        assert kwargs.get("capture_output") in (None, False), (
            f"{cmd}: must not capture both"
        )
        assert kwargs.get("stderr") is None, (
            f"{cmd}: stderr must reach the terminal (UI)"
        )
        assert kwargs.get("stdin") is None, (
            f"{cmd}: stdin must stay attached to the tty"
        )
        # ...but stdout must be captured so we can read the chosen value.
        assert kwargs.get("stdout") is subprocess.PIPE, (
            f"{cmd}: stdout must be captured"
        )


# --------------------------------------------------------------------------- #
# Phase behavior (tag idempotency, conflict)                                    #
# --------------------------------------------------------------------------- #


def test_phase_tag_idempotent(git_repo: Path, offline_gum: None) -> None:
    state = release.State(version="1.0.0", target_branch="main")
    release.phase_tag(state)
    release.phase_tag(state)  # already at HEAD -> continue, no new tag, no error
    tags = _git("tag").split()
    assert tags.count("v1.0.0") == 1


def test_phase_tag_conflict_aborts(git_repo: Path, offline_gum: None) -> None:
    _git("tag", "-a", "v1.0.0", "-m", "x")
    (git_repo / "x.txt").write_text("x\n")
    _git("add", ".")
    _git("commit", "-q", "-m", "more")  # HEAD moved past the tag
    state = release.State(version="1.0.0", target_branch="main")
    with pytest.raises(typer.Exit):
        release.phase_tag(state)


# --------------------------------------------------------------------------- #
# Secret scan phase                                                             #
# --------------------------------------------------------------------------- #


def _make_gitleaks_config(xdg_home: Path, *, enabled: bool = True) -> release.Config:
    tools = {
        "git": release.ToolStatus(enabled=True, path="/bin/git", version="v1"),
        "gum": release.ToolStatus(enabled=True, path="/bin/gum", version="v1"),
    }
    if enabled:
        tools["gitleaks"] = release.ToolStatus(
            enabled=True, path="/bin/gitleaks", version="v1"
        )
    return release.Config(schema=release.CONFIG_SCHEMA, created_at=0.0, tools=tools)


def test_secret_scan_uses_remote_range(
    git_repo: Path, xdg_home: Path, offline_gum: None, monkeypatch: pytest.MonkeyPatch
) -> None:
    """When origin/<branch> exists, gitleaks is called with remote_sha..HEAD."""
    config = _make_gitleaks_config(xdg_home)
    state = release.State(no_merge=True, target_branch="main")
    remote_sha = "abc1234def5678901234567890123456789012ab"

    calls: list[list[str]] = []

    def _mock_run(cmd, *, title="", live=False):
        calls.append(cmd)
        return subprocess.CompletedProcess(cmd, 0, "", "")

    monkeypatch.setattr(release, "run", _mock_run)
    monkeypatch.setattr(
        release,
        "git",
        lambda *args: subprocess.CompletedProcess(
            list(args),
            0,
            remote_sha + "\n",
            "",
        ),
    )

    release.phase_secret_scan(state, config, no_scan=False)

    gitleaks_call = next(c for c in calls if c[0] == "gitleaks")
    assert f"--log-opts={remote_sha}..HEAD" in gitleaks_call


def test_secret_scan_falls_back_to_head_when_no_remote(
    git_repo: Path, xdg_home: Path, offline_gum: None, monkeypatch: pytest.MonkeyPatch
) -> None:
    """When origin/<branch> doesn't exist, gitleaks scans from HEAD (new branch)."""
    config = _make_gitleaks_config(xdg_home)
    state = release.State(no_merge=True, target_branch="new-branch")

    calls: list[list[str]] = []

    def _mock_run(cmd, *, title="", live=False):
        calls.append(cmd)
        return subprocess.CompletedProcess(cmd, 0, "", "")

    monkeypatch.setattr(release, "run", _mock_run)
    monkeypatch.setattr(
        release,
        "git",
        lambda *args: subprocess.CompletedProcess(list(args), 1, "", ""),
    )

    release.phase_secret_scan(state, config, no_scan=False)

    gitleaks_call = next(c for c in calls if c[0] == "gitleaks")
    assert "--log-opts=HEAD" in gitleaks_call


def test_secret_scan_skipped_when_disabled(
    xdg_home: Path, offline_gum: None, monkeypatch: pytest.MonkeyPatch
) -> None:
    config = _make_gitleaks_config(xdg_home, enabled=False)
    state = release.State(no_merge=True, target_branch="main")
    calls: list[list[str]] = []
    monkeypatch.setattr(
        release,
        "run",
        lambda cmd, **k: (
            calls.append(cmd) or subprocess.CompletedProcess(cmd, 0, "", "")
        ),
    )
    release.phase_secret_scan(state, config, no_scan=False)
    assert not any(c[0] == "gitleaks" for c in calls)


def test_secret_scan_skipped_with_no_scan_flag(
    xdg_home: Path, offline_gum: None, monkeypatch: pytest.MonkeyPatch
) -> None:
    config = _make_gitleaks_config(xdg_home)
    state = release.State(no_merge=True, target_branch="main")
    calls: list[list[str]] = []
    monkeypatch.setattr(
        release,
        "run",
        lambda cmd, **k: (
            calls.append(cmd) or subprocess.CompletedProcess(cmd, 0, "", "")
        ),
    )
    release.phase_secret_scan(state, config, no_scan=True)
    assert not any(c[0] == "gitleaks" for c in calls)


# --------------------------------------------------------------------------- #
# End-to-end release flow (gum prompts scripted)                                #
# --------------------------------------------------------------------------- #


def test_e2e_release_current_branch(
    git_repo: Path, xdg_home: Path, offline_gum: None, monkeypatch: pytest.MonkeyPatch
) -> None:
    """No-merge release of the current branch: bump -> changelog -> tag."""
    write_config()  # git+gum only; gitleaks/git-cliff/gh all disabled
    write_repo_config(source="")  # release current branch, all phases on
    monkeypatch.setattr(
        release, "gum_choose", lambda header, options: options[0]
    )  # patch bump
    monkeypatch.setattr(
        release, "gum_confirm", lambda prompt, default=True: False
    )  # decline push/edit/rebase

    release.do_release(
        resume=False, restart=False, dry_run=False, no_scan=False, no_changelog=False
    )

    assert "v0.0.1" in _git("tag").split()
    assert (git_repo / "CHANGELOG.md").exists()
    # State file is removed on success.
    assert not (git_repo / ".git" / "release-state.json").exists()
    # Tag points at HEAD of the current branch.
    assert (
        _git("rev-list", "-n", "1", "v0.0.1").strip()
        == _git("rev-parse", "HEAD").strip()
    )


def test_e2e_release_with_merge(
    git_repo: Path, xdg_home: Path, offline_gum: None, monkeypatch: pytest.MonkeyPatch
) -> None:
    """Merge dev -> prod, then tag the merge commit on prod."""
    write_config()
    _git("branch", "prod")
    _git("checkout", "-q", "-b", "dev")
    (git_repo / "feature.txt").write_text("feature\n")
    _git("add", ".")
    _git("commit", "-q", "-m", "feat: add feature")

    write_repo_config(source="dev", target="prod")
    monkeypatch.setattr(
        release, "gum_choose", lambda header, options: options[0]
    )  # patch
    monkeypatch.setattr(release, "gum_confirm", lambda prompt, default=True: False)

    release.do_release(
        resume=False, restart=False, dry_run=False, no_scan=False, no_changelog=False
    )

    assert _git("branch", "--show-current").strip() == "prod"
    assert "v0.0.1" in _git("tag").split()
    log = _git("log", "--oneline")
    assert "Release version 0.0.1" in log  # the --no-ff merge commit
    assert "feat: add feature" in log


def _diverged_version_repo(git_repo: Path, *, extra_prod_change: bool) -> None:
    """prod bumped outside the tool (2.17.1), dev bumped by a dev release; dev
    also carries a feature. Optionally prod changes a non-version line too."""
    (git_repo / "package.json").write_text(
        '{\n  "version": "2.17.0",\n  "private": true\n}\n'
    )
    (git_repo / "package-lock.json").write_text(
        '{\n  "name": "app",\n  "version": "2.17.0",\n  "lockfileVersion": 3\n}\n'
    )
    (git_repo / "settings.py").write_text(
        'NOME = "app"\nVERSAO = "2.17.0"\nDEBUG = False\n'
    )
    _git("add", ".")
    _git("commit", "-q", "-m", "chore: 2.17.0")
    _git("branch", "prod")

    _git("checkout", "-q", "-b", "dev")
    (git_repo / "feature.txt").write_text("feature\n")
    (git_repo / "package.json").write_text(
        '{\n  "version": "2.18.0-dev.1",\n  "private": true\n}\n'
    )
    (git_repo / "package-lock.json").write_text(
        '{\n  "name": "App",\n  "version": "2.18.0-dev.1",\n  "lockfileVersion": 3\n}\n'
    )
    (git_repo / "settings.py").write_text(
        'NOME = "app"\nVERSAO = "2.18.0-dev.1"\nDEBUG = False\n'
    )
    _git("add", ".")
    _git("commit", "-q", "-m", "feat: feature + dev bump")

    _git("checkout", "-q", "prod")
    (git_repo / "package.json").write_text(
        '{\n  "version": "2.17.1",\n  "private": true\n}\n'
    )
    (git_repo / "package-lock.json").write_text(
        '{\n  "name": "app-old",\n  "version": "2.17.1",\n  "lockfileVersion": 3\n}\n'
    )
    settings = 'NOME = "app"\nVERSAO = "2.17.1"\nDEBUG = False\n'
    if extra_prod_change:
        settings = 'NOME = "app"\nVERSAO = "2.17.1"\nDEBUG = True\n'
    (git_repo / "settings.py").write_text(settings)
    (git_repo / "hotfix.txt").write_text("hotfix\n")
    _git("add", ".")
    _git("commit", "-q", "-m", "fix: hotfix released by another tool")
    _git("checkout", "-q", "dev")


def test_merge_auto_resolves_version_only_conflicts(
    git_repo: Path, xdg_home: Path, offline_gum: None, monkeypatch: pytest.MonkeyPatch
) -> None:
    write_config()
    _diverged_version_repo(git_repo, extra_prod_change=False)
    write_repo_config(source="dev", target="prod")
    monkeypatch.setattr(release, "gum_choose", lambda header, options: options[0])
    monkeypatch.setattr(release, "gum_confirm", lambda prompt, default=True: False)

    release.do_release(
        resume=False, restart=False, dry_run=False, no_scan=False, no_changelog=False
    )

    assert _git("branch", "--show-current").strip() == "prod"
    assert not (git_repo / ".git" / "MERGE_HEAD").exists()
    version = release.detect_version()
    assert f'"version": "{version}"' in (git_repo / "package.json").read_text()
    assert f'VERSAO = "{version}"' in (git_repo / "settings.py").read_text()
    assert (
        '"name": "App"' in (git_repo / "package-lock.json").read_text()
    )  # incoming side
    assert (git_repo / "feature.txt").exists()  # dev's work landed
    assert (git_repo / "hotfix.txt").exists()  # prod's own work kept
    assert "<<<<<<<" not in _git("grep", "-n", "", "--", "*.py", "*.json")


def test_merge_with_a_real_conflict_still_stops(
    git_repo: Path, xdg_home: Path, offline_gum: None, monkeypatch: pytest.MonkeyPatch
) -> None:
    write_config()
    _diverged_version_repo(git_repo, extra_prod_change=True)
    # dev touches the same non-version line so the hunk mixes VERSAO and DEBUG.
    (git_repo / "settings.py").write_text(
        'NOME = "app"\nVERSAO = "2.18.0-dev.1"\nDEBUG = "x"\n'
    )
    _git("commit", "-q", "-am", "dev changes DEBUG")
    write_repo_config(source="dev", target="prod")
    monkeypatch.setattr(release, "gum_choose", lambda header, options: options[0])
    monkeypatch.setattr(release, "gum_confirm", lambda prompt, default=True: False)

    with pytest.raises(typer.Exit):
        release.do_release(
            resume=False,
            restart=False,
            dry_run=False,
            no_scan=False,
            no_changelog=False,
        )

    assert (git_repo / ".git" / "MERGE_HEAD").exists()  # left for a human
    assert "<<<<<<<" in (git_repo / "settings.py").read_text()


def test_take_theirs_handles_diff3_and_rejects_mixed_hunks() -> None:
    diff3 = (
        "{\n<<<<<<< HEAD\n"
        '  "version": "2.17.1",\n'
        "||||||| base\n"
        '  "version": "2.17.0",\n'
        "=======\n"
        '  "version": "2.18.0-dev.1",\n'
        ">>>>>>> dev\n"
        '  "private": true\n}\n'
    )
    assert release._take_theirs_if_version_only(diff3, "package.json") == (
        '{\n  "version": "2.18.0-dev.1",\n  "private": true\n}\n'
    )
    mixed = (
        '<<<<<<< HEAD\nVERSAO = "1"\nDEBUG = True\n=======\nVERSAO = "2"\n>>>>>>> dev\n'
    )
    assert release._take_theirs_if_version_only(mixed, "settings.py") is None
    # "name" is only a version-like line inside the lockfile.
    name = '<<<<<<< HEAD\n  "name": "a",\n=======\n  "name": "b",\n>>>>>>> dev\n'
    assert release._take_theirs_if_version_only(name, "package.json") is None
    assert (
        release._take_theirs_if_version_only(name, "package-lock.json")
        == '  "name": "b",\n'
    )
    assert release._take_theirs_if_version_only("no conflicts\n", "x.py") is None


def test_resume_commits_a_merge_resolved_by_hand(
    git_repo: Path, offline_gum: None
) -> None:
    _git("branch", "prod")
    _git("checkout", "-q", "-b", "dev")
    (git_repo / "README.md").write_text("dev\n")
    _git("commit", "-q", "-am", "dev edit")
    _git("checkout", "-q", "prod")
    (git_repo / "README.md").write_text("prod\n")
    _git("commit", "-q", "-am", "prod edit")
    subprocess.run(
        ["git", "merge", "dev", "--no-ff", "-m", "Release version 1.0.0"],
        capture_output=True,
        check=False,
    )
    (git_repo / "README.md").write_text("resolved\n")
    _git("add", "README.md")

    state = release.State(version="1.0.0", source_branch="dev", target_branch="prod")
    state.no_merge = False
    release.phase_merge(state)

    assert not (git_repo / ".git" / "MERGE_HEAD").exists()
    assert _git("log", "-1", "--pretty=%s").strip() == "Release version 1.0.0"


def test_resume_after_manual_merge_commit_does_not_rebase(
    git_repo: Path, offline_gum: None
) -> None:
    """pull.rebase=true + an unpushed merge commit: the target pull on --resume
    must not turn into a rebase that leaves the repo mid-rebase."""
    _add_bare_remote(git_repo)
    _git("config", "pull.rebase", "true")
    _git("branch", "prod")
    _git("push", "-q", "origin", "prod")
    _git("checkout", "-q", "-b", "dev")
    (git_repo / "a.txt").write_text("a\n")
    _git("add", ".")
    _git("commit", "-q", "-m", "dev a")
    (git_repo / "b.txt").write_text("b\n")
    _git("add", ".")
    _git("commit", "-q", "-m", "dev b")
    _git("checkout", "-q", "prod")
    _git("merge", "-q", "dev", "--no-ff", "-m", "Release version 1.0.0")
    merged = _git("rev-parse", "HEAD").strip()

    state = release.State(version="1.0.0", source_branch="dev", target_branch="prod")
    state.no_merge = False
    release.phase_merge(state)

    assert not (git_repo / ".git" / "rebase-merge").exists()
    assert _git("branch", "--show-current").strip() == "prod"
    assert _git("rev-parse", "HEAD").strip() == merged


def test_phases_refuse_to_run_mid_rebase(git_repo: Path, offline_gum: None) -> None:
    _git("branch", "prod")
    _git("checkout", "-q", "prod")
    (git_repo / ".git" / "rebase-merge").mkdir()
    state = release.State(version="1.0.0", source_branch="dev", target_branch="prod")
    state.no_merge = False
    for phase in (release.phase_merge, release.phase_tag, release.phase_push):
        with pytest.raises(typer.Exit):
            phase(state)
    assert "v1.0.0" not in _git("tag").split()


def test_tag_refuses_detached_head(git_repo: Path, offline_gum: None) -> None:
    _git("branch", "prod")
    _git("checkout", "-q", "--detach", "HEAD")
    state = release.State(version="1.0.0", target_branch="prod")
    with pytest.raises(typer.Exit):
        release.phase_tag(state)
    assert "v1.0.0" not in _git("tag").split()


def test_version_conflicts_settled_even_when_another_file_needs_a_human(
    git_repo: Path, xdg_home: Path, offline_gum: None, monkeypatch: pytest.MonkeyPatch
) -> None:
    write_config()
    _diverged_version_repo(git_repo, extra_prod_change=False)
    (git_repo / "log.md").write_text("dev entry\n")
    _git("add", ".")
    _git("commit", "-q", "-m", "dev log")
    _git("checkout", "-q", "prod")
    (git_repo / "log.md").write_text("prod entry\n")
    _git("add", ".")
    _git("commit", "-q", "-m", "prod log")
    _git("checkout", "-q", "dev")
    write_repo_config(source="dev", target="prod")
    monkeypatch.setattr(release, "gum_choose", lambda header, options: options[0])
    monkeypatch.setattr(release, "gum_confirm", lambda prompt, default=True: False)

    with pytest.raises(typer.Exit):
        release.do_release(
            resume=False,
            restart=False,
            dry_run=False,
            no_scan=False,
            no_changelog=False,
        )

    unresolved = _git("diff", "--name-only", "--diff-filter=U").split()
    assert unresolved == ["log.md"]
    assert "<<<<<<<" not in (git_repo / "settings.py").read_text()

    (git_repo / "log.md").write_text("dev entry\nprod entry\n")
    _git("add", "log.md")
    release.do_release(
        resume=True, restart=False, dry_run=False, no_scan=False, no_changelog=False
    )

    assert _git("branch", "--show-current").strip() == "prod"
    version = release.detect_version()
    assert f'VERSAO = "{version}"' in (git_repo / "settings.py").read_text()
    assert f"v{version}" in _git("tag", "--points-at", "HEAD").split()


def test_e2e_headless_feature_branch_chain(
    git_repo: Path, xdg_home: Path, offline_gum: None
) -> None:
    """Headless from a feature branch: chain feature -> develop -> master.

    The feature merges into develop, develop into master, master is tagged, then
    all three branches are synced back down. Exercises the full multi-leg chain.
    """
    write_config()
    _add_bare_remote(git_repo)
    _git("branch", "develop")
    _git("branch", "master")
    _git("checkout", "-q", "-b", "feature/xyz")
    (git_repo / "feature.txt").write_text("feature\n")
    _git("add", ".")
    _git("commit", "-q", "-m", "feat: add feature")
    write_repo_config(source="develop", target="master")
    approval = file_approval("master", _git("rev-parse", "HEAD").strip())

    release.do_release(
        resume=False,
        restart=False,
        dry_run=False,
        no_scan=False,
        no_changelog=False,
        yes=True,
        bump="patch",
        approval=approval,
    )

    assert "v0.0.1" in _git("tag").split()
    master_log = _git("log", "master", "--oneline")
    assert "Release version 0.0.1" in master_log  # release merge landed on master
    assert "feat: add feature" in master_log
    # The feature reached develop too (the intermediate leg), and develop was
    # synced back down to the released master.
    assert "feat: add feature" in _git("log", "develop", "--oneline")
    assert "Release version 0.0.1" in _git("log", "develop", "--oneline")


def test_e2e_headless_feature_branch_override(
    git_repo: Path, xdg_home: Path, offline_gum: None
) -> None:
    """--source/--target override the saved (no-merge) repo config for one run."""
    write_config()
    _add_bare_remote(git_repo)
    _git("branch", "prod")
    _git("checkout", "-q", "-b", "feature/xyz")
    (git_repo / "feature.txt").write_text("feature\n")
    _git("add", ".")
    _git("commit", "-q", "-m", "feat: add feature")
    write_repo_config(source="", target="main")  # saved config = no-merge on main
    head = _git("rev-parse", "HEAD").strip()
    approval = file_approval("prod", head, cwd=git_repo.parent)

    release.do_release(
        resume=False,
        restart=False,
        dry_run=False,
        no_scan=False,
        no_changelog=False,
        yes=True,
        bump="patch",
        source="feature/xyz",  # override: merge the feature branch...
        target="prod",  # ...into prod, not the configured main
        approval=approval,
    )

    assert "v0.0.1" in _git("tag").split()
    prod_log = _git("log", "prod", "--oneline")
    assert "Release version 0.0.1" in prod_log  # merge commit landed on prod
    assert "feat: add feature" in prod_log


def test_e2e_dry_run_mutates_nothing(
    git_repo: Path, xdg_home: Path, offline_gum: None, monkeypatch: pytest.MonkeyPatch
) -> None:
    write_config()
    write_repo_config(source="")
    before = _git("rev-parse", "HEAD").strip()
    monkeypatch.setattr(release, "gum_choose", lambda header, options: options[0])
    monkeypatch.setattr(release, "gum_confirm", lambda prompt, default=True: False)

    release.do_release(
        resume=False, restart=False, dry_run=True, no_scan=False, no_changelog=False
    )

    assert _git("tag").strip() == ""  # no tag created
    assert _git("rev-parse", "HEAD").strip() == before  # no commit
    assert not (git_repo / "CHANGELOG.md").exists()


def test_e2e_missing_config_aborts(
    git_repo: Path, xdg_home: Path, offline_gum: None
) -> None:
    # No write_config() — load_config returns None.
    with pytest.raises(typer.Exit):
        release.do_release(
            resume=False,
            restart=False,
            dry_run=False,
            no_scan=False,
            no_changelog=False,
        )


def test_e2e_resume_after_crash(
    git_repo: Path, xdg_home: Path, offline_gum: None, monkeypatch: pytest.MonkeyPatch
) -> None:
    """Crash during tag, then --resume completes without redoing prior phases."""
    write_config()
    write_repo_config(source="")
    monkeypatch.setattr(release, "gum_choose", lambda header, options: options[0])
    monkeypatch.setattr(release, "gum_confirm", lambda prompt, default=True: False)

    # First run: blow up inside the tag phase.
    real_tag = release.phase_tag

    def exploding_tag(state: object) -> None:
        raise RuntimeError("boom")

    monkeypatch.setattr(release, "phase_tag", exploding_tag)
    with pytest.raises(RuntimeError):
        release.do_release(
            resume=False,
            restart=False,
            dry_run=False,
            no_scan=False,
            no_changelog=False,
        )

    # State persisted: changelog done, tag failed, nothing past it ran.
    mid = release.load_state()
    assert mid is not None
    assert mid.status("changelog") == "done"
    assert mid.status("tag") == "failed"
    assert mid.status("push") == "pending"
    assert mid.version == "0.0.1"
    changelog_commit = _git("rev-parse", "HEAD").strip()

    # Second run: real tag phase, resume. Must not re-run the changelog commit.
    monkeypatch.setattr(release, "phase_tag", real_tag)
    release.do_release(
        resume=True, restart=False, dry_run=False, no_scan=False, no_changelog=False
    )

    assert "v0.0.1" in _git("tag").split()
    # HEAD is unchanged — changelog wasn't committed a second time.
    assert _git("rev-parse", "HEAD").strip() == changelog_commit
    assert not (git_repo / ".git" / "release-state.json").exists()


# --------------------------------------------------------------------------- #
# Prod approval gate (#680)                                                     #
# --------------------------------------------------------------------------- #


@pytest.fixture
def dev_prod(git_repo: Path, xdg_home: Path, offline_gum: None) -> Path:
    """dev one commit ahead of prod, a bare origin, no repo config, on dev."""
    write_config()
    _add_bare_remote(git_repo)
    _git("branch", "prod")
    _git("checkout", "-q", "-b", "dev")
    (git_repo / "feature.txt").write_text("feature\n")
    _git("add", ".")
    _git("commit", "-q", "-m", "feat: add feature")
    return git_repo


@pytest.fixture
def failures(monkeypatch: pytest.MonkeyPatch) -> list[str]:
    messages: list[str] = []
    monkeypatch.setattr(release, "fail", messages.append)
    return messages


def dev_tip() -> str:
    return _git("rev-parse", "dev").strip()


def full_release(
    *,
    resume: bool = False,
    restart: bool = False,
    dry_run: bool = False,
    yes: bool = True,
    bump: str = "patch",
    approval: str = "",
) -> None:
    release.do_release(
        resume=resume,
        restart=restart,
        dry_run=dry_run,
        no_scan=False,
        no_changelog=False,
        yes=yes,
        bump=bump,
        approval=approval,
    )


def refused(
    *, restart: bool = False, yes: bool = True, bump: str = "patch", approval: str = ""
) -> int:
    with pytest.raises(typer.Exit) as exc:
        full_release(restart=restart, yes=yes, bump=bump, approval=approval)
    return exc.value.exit_code


def remote_refs() -> str:
    return _git("ls-remote", "origin")


def assert_untouched(prod: str) -> None:
    """No tag, no push, no version commit, no state file."""
    assert _git("tag") == ""
    assert remote_refs() == ""
    assert _git("rev-parse", "prod").strip() == prod
    assert "bump version" not in _git("log", "--all", "--oneline")
    assert not release.state_path().exists()


def test_headless_no_config_no_approval_refuses(
    dev_prod: Path, failures: list[str]
) -> None:
    prod = _git("rev-parse", "prod").strip()
    assert refused() == release.APPROVAL_EXIT
    assert_untouched(prod)
    ask = f"zen-inbox ask <task> --prod release --repo repo --branch prod --sha {dev_tip()}"
    assert any(ask in m for m in failures)


@pytest.mark.parametrize(
    ("answer", "reason"),
    [("b", "answered Hold"), ("", "not answered"), ("talk", "resolved in talk")],
)
def test_approval_not_approve_refuses(
    dev_prod: Path, failures: list[str], answer: str, reason: str
) -> None:
    prod = _git("rev-parse", "prod").strip()
    approval = file_approval("prod", dev_tip(), answer=answer)
    assert refused(approval=approval) == release.APPROVAL_EXIT
    assert_untouched(prod)
    assert any(reason in m for m in failures)
    assert approval_use(approval) == ("", "")


def test_expired_approval_refuses(dev_prod: Path, failures: list[str]) -> None:
    prod = _git("rev-parse", "prod").strip()
    approval = file_approval("prod", dev_tip())
    old = datetime.now(UTC) - timedelta(hours=12, minutes=1)
    with sqlite3.connect(os.environ["ZEN_FLOW_DB"]) as db:
        db.execute(
            "UPDATE decisions SET answered_at = ?", (old.isoformat(timespec="seconds"),)
        )
    assert refused(approval=approval) == release.APPROVAL_EXIT
    assert_untouched(prod)
    assert any("an approval lasts 12 hours" in m for m in failures)
    assert approval_use(approval) == ("", "")


def test_approved_release_completes_and_marks_used(dev_prod: Path) -> None:
    approval = file_approval("prod", dev_tip())
    full_release(approval=approval)
    assert "v0.0.1" in _git("tag").split()
    assert "refs/tags/v0.0.1" in remote_refs()
    assert "Release version 0.0.1" in _git("log", "prod", "--oneline")
    used_at, used_by = approval_use(approval)
    assert used_at != ""
    assert used_by == "user"
    assert not release.state_path().exists()


def test_reused_approval_refuses(dev_prod: Path, failures: list[str]) -> None:
    approval = file_approval("prod", dev_tip())
    full_release(approval=approval)
    first = approval_use(approval)
    _git("checkout", "-q", "dev")
    (dev_prod / "more.txt").write_text("more\n")
    _git("add", ".")
    _git("commit", "-q", "-m", "feat: more")
    tags = _git("tag")
    assert refused(approval=approval) == release.APPROVAL_EXIT
    assert any("already used by user at" in m for m in failures)
    assert _git("tag") == tags
    assert approval_use(approval) == first


@pytest.mark.parametrize(
    ("mismatch", "reason"),
    [
        ("sha", "sha mismatch: approved"),
        ("branch", "branch mismatch"),
        ("repo", "repo mismatch"),
    ],
)
def test_mismatched_approval_refuses_and_stays_unused(
    dev_prod: Path, failures: list[str], mismatch: str, reason: str
) -> None:
    approved_sha = dev_tip()
    approval = file_approval(
        "main" if mismatch == "branch" else "prod",
        approved_sha,
        repo="other" if mismatch == "repo" else "repo",
        cwd=dev_prod.parent,
    )
    if mismatch == "sha":
        (dev_prod / "late.txt").write_text("late\n")
        _git("add", ".")
        _git("commit", "-q", "-m", "feat: late")
    prod = _git("rev-parse", "prod").strip()
    assert refused(approval=approval) == release.APPROVAL_EXIT
    assert_untouched(prod)
    assert any(reason in m for m in failures)
    if mismatch == "sha":
        assert any(
            f"approved {approved_sha}, releasing {dev_tip()}" in m for m in failures
        )
    assert approval_use(approval) == ("", "")


def test_unknown_approval_and_missing_inbox_refuse(
    dev_prod: Path, failures: list[str], monkeypatch: pytest.MonkeyPatch
) -> None:
    prod = _git("rev-parse", "prod").strip()
    assert refused(approval="680.9") == release.APPROVAL_EXIT
    assert any("unknown id" in m for m in failures)
    no_inbox = dev_prod.parent / "no-inbox"
    no_inbox.mkdir()
    for tool in ("git", "gum"):
        found = shutil.which(tool)
        assert found is not None
        (no_inbox / tool).symlink_to(found)
    monkeypatch.setenv("PATH", str(no_inbox))
    assert refused(approval="680.9") == release.APPROVAL_EXIT
    assert any("zen-inbox unavailable" in m for m in failures)
    assert_untouched(prod)


def test_headless_dev_release_needs_no_approval_in_agent_pane(
    git_repo: Path, xdg_home: Path, offline_gum: None, monkeypatch: pytest.MonkeyPatch
) -> None:
    write_config()
    _add_bare_remote(git_repo)
    _git("switch", "-q", "-c", "dev")
    monkeypatch.setenv("AGENT_MANAGER_SESSION_ID", "worker")
    release.do_dev_release(dry_run=False, yes=True, bump="patch")
    assert "v0.0.1-dev.1" in _git("tag").split()


def test_dry_run_checks_but_never_consumes(dev_prod: Path) -> None:
    approval = file_approval("prod", dev_tip())
    full_release(dry_run=True, approval=approval)
    assert approval_use(approval) == ("", "")
    full_release(dry_run=True)  # no approval: still runs
    assert _git("tag") == ""
    assert not release.state_path().exists()


class _PushRecorder:
    """Records each push's spinner title, or "live" for a terminal run."""

    def __init__(self, code: int = 0) -> None:
        self.code = code
        self.titles: list[str] = []

    def __call__(
        self, cmd: list[str], *, title: str = "", live: bool = False
    ) -> subprocess.CompletedProcess[str]:
        self.titles.append("live" if live else title)
        return subprocess.CompletedProcess(cmd, self.code, "", "")


@pytest.fixture
def push_recorder(git_repo: Path, monkeypatch: pytest.MonkeyPatch) -> _PushRecorder:
    _git("branch", "-M", "prod")
    rec = _PushRecorder()
    monkeypatch.setattr(release, "run", rec)
    monkeypatch.setattr(release, "gum_confirm", lambda *a, **k: True)
    monkeypatch.setattr(release, "good", lambda *a: None)
    return rec


def test_phase_push_writes_nothing_to_the_repo(push_recorder: _PushRecorder) -> None:
    _git("branch", "dev")
    common = Path(
        _git("rev-parse", "--path-format=absolute", "--git-common-dir").strip()
    )
    before = sorted(p.name for p in common.iterdir())
    release.phase_push(release.State(target_branch="prod", approval_id="680.1"))
    release.phase_push(release.State(target_branch="dev", dev=True, approval_id="x"))
    assert sorted(p.name for p in common.iterdir()) == before
    # The hook may prompt on the tty, so a prod push runs live, never captured.
    assert push_recorder.titles == ["live", "Pushing dev..."]


def test_phase_push_failure_hints_resume(
    push_recorder: _PushRecorder, monkeypatch: pytest.MonkeyPatch
) -> None:
    push_recorder.code = 1
    hints: list[str] = []
    monkeypatch.setattr(release, "info", hints.append)
    monkeypatch.setattr(release, "fail", lambda *a: None)
    with pytest.raises(typer.Exit):
        release.phase_push(release.State(target_branch="prod", approval_id="680.1"))
    assert hints == [
        "Pushing prod (pre-push hook output follows)...",
        "  or push it yourself: git push origin prod --follow-tags",
        "  The approval's one push may be spent; a retry may need a --prod push ask.",
    ]


def test_release_through_the_real_hook_consumes_once(
    dev_prod: Path, monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    hooks = Path(__file__).resolve().parent.parent / "git" / "hooks"
    cfg = tmp_path / "hook-gitconfig"
    cfg.write_text(f"[core]\n\thooksPath = {hooks}\n")
    fakes = tmp_path / "fakes"
    fakes.mkdir()
    (fakes / "gitleaks").write_text("#!/bin/sh\nexit 0\n")
    (fakes / "gitleaks").chmod(0o755)
    monkeypatch.setenv("GIT_CONFIG_GLOBAL", str(cfg))
    monkeypatch.setenv("PATH", f"{fakes}{os.pathsep}{os.environ['PATH']}")
    monkeypatch.setenv("ZEN_PREPUSH_TTY", str(tmp_path / "no-tty"))
    monkeypatch.setenv("AGENT_MANAGER_SESSION_ID", "w1")
    approval = file_approval("prod", dev_tip())
    full_release(approval=approval)
    tip = _git("rev-parse", "prod").strip()
    assert f"{tip}\trefs/heads/prod" in remote_refs()
    with sqlite3.connect(os.environ["ZEN_FLOW_DB"]) as db:
        row = db.execute(
            "SELECT used_by, pushed_sha, pushed_by FROM prod_actions"
            " WHERE decision_id = ?",
            (approval,),
        ).fetchone()
    assert row == ("w1", tip, "w1")
    _git("checkout", "-q", "prod")
    Path("CHANGELOG.md").write_text("## v9.9.9\n")
    _git("commit", "-q", "-am", "docs: changelog again")
    again = subprocess.run(
        ["git", "push", "origin", "prod"], capture_output=True, text=True, check=False
    )
    assert again.returncode != 0
    assert "no approved unused ask" in again.stderr, again.stderr
    assert f"{tip}\trefs/heads/prod" in remote_refs()


def _push_fails_once(monkeypatch: pytest.MonkeyPatch) -> None:
    real_push = release.phase_push

    def failing_push(state: release.State) -> None:
        monkeypatch.setattr(release, "phase_push", real_push)
        raise typer.Exit(1)

    monkeypatch.setattr(release, "phase_push", failing_push)


def test_resume_reuses_the_consumed_approval(
    dev_prod: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    approval = file_approval("prod", dev_tip())
    _push_fails_once(monkeypatch)
    with pytest.raises(typer.Exit):
        full_release(approval=approval)
    mid = release.load_state()
    assert mid is not None and mid.approval_id == approval
    assert mid.status("push") == "failed"
    full_release(resume=True)
    assert "refs/tags/v0.0.1" in remote_refs()
    assert not release.state_path().exists()


def test_resume_refuses_when_branch_moved_before_merge(
    dev_prod: Path, monkeypatch: pytest.MonkeyPatch, failures: list[str]
) -> None:
    approval = file_approval("prod", dev_tip())

    def failing_merge(state: release.State) -> None:
        raise typer.Exit(1)

    monkeypatch.setattr(release, "phase_merge", failing_merge)
    with pytest.raises(typer.Exit):
        full_release(approval=approval)
    (dev_prod / "late.txt").write_text("late\n")
    _git("add", ".")
    _git("commit", "-q", "-m", "feat: unapproved change")
    with pytest.raises(typer.Exit) as exc:
        full_release(resume=True)
    assert exc.value.exit_code == release.APPROVAL_EXIT
    assert any("moved since approval" in m for m in failures)
    assert remote_refs() == ""


def test_restart_needs_a_fresh_approval(
    dev_prod: Path, monkeypatch: pytest.MonkeyPatch, failures: list[str]
) -> None:
    approval = file_approval("prod", dev_tip())
    _push_fails_once(monkeypatch)
    with pytest.raises(typer.Exit):
        full_release(approval=approval)
    assert refused(restart=True, approval=approval) == release.APPROVAL_EXIT
    assert any("already used" in m for m in failures)
    assert remote_refs() == ""


@pytest.mark.parametrize("why", ["agent", "no-tty"])
def test_interactive_agent_or_pipe_needs_approval(
    dev_prod: Path, monkeypatch: pytest.MonkeyPatch, why: str
) -> None:
    write_repo_config(source="dev", target="prod")
    if why == "agent":
        monkeypatch.setenv("AGENT_MANAGER_SESSION_ID", "worker")
    else:
        monkeypatch.setattr(release, "stdin_is_tty", lambda: False)
    prod = _git("rev-parse", "prod").strip()
    assert refused(yes=False, bump="") == release.APPROVAL_EXIT
    assert_untouched(prod)


def test_own_terminal_confirm_declined_releases_nothing(
    dev_prod: Path, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    write_repo_config(source="dev", target="prod")
    log = tmp_path / "gum.log"
    gum_dir = tmp_path / "gum-bin"
    gum_dir.mkdir()
    gum = gum_dir / "gum"
    gum.write_text(f'#!/bin/sh\necho "$@" >> {log}\n[ "$1" = confirm ] && exit 1\n')
    gum.chmod(0o755)
    monkeypatch.setenv("PATH", f"{gum_dir}{os.pathsep}{os.environ['PATH']}")
    monkeypatch.setattr(release, "confirm_unapproved", REAL_CONFIRM_UNAPPROVED)
    prod = _git("rev-parse", "prod").strip()
    with pytest.raises(typer.Abort):
        full_release(yes=False, bump="")
    assert_untouched(prod)
    assert f"--default=false Release repo prod@{dev_tip()[:12]}" in log.read_text()


if __name__ == "__main__":
    import sys

    sys.exit(pytest.main([__file__, "-v"]))
