#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = [
#     "typer>=0.12",
# ]
# ///
#
# ==============================================================================
#
#      __ _         _
#     / _(_)_ __ __| |_   _  _ ___ ___     z e n - f i r s t - u s e
#    |  _| | '_(_-<  _| | || (_-</ -_)
#    |_| |_|_| /__/\__|  \_,_/__/\___|
#
# ------------------------------------------------------------------------------
#
#  NAME
#      first_use.py  --  record that someone else used a changed screen
#
#  SYNOPSIS
#      zen-first-use record <author-session> --file <json> [--base BRANCH]
#      zen-first-use record <author-session> --not-visible "<reason>"
#      zen-first-use check <author-session> [--base BRANCH] [--json]
#
#  DESCRIPTION
#      A first use is one pass through a changed screen by a session that did
#      not write it. `record` stores what that session found for the author's
#      branch; `check` says whether the branch needs one and has a valid one.
#
#      The caller of `record` is $AGENT_MANAGER_SESSION_ID and is never the
#      author. The file:
#
#        {"task": "42", "data": "real" | "stand-in: <what>", "screens": [{
#           "name": "Login",
#           "options": [{"name": "Sign in", "result": "pass", "proof": "a.png"}],
#           "empty":     {"result": "n/a", "why": "no list on it"},
#           "prefilled": {"result": "pass", "proof": "b.png"},
#           "closes": [{"name": "Escape", "result": "fail", "proof": "c.txt"}],
#           "text":      {"result": "pass", "proof": "d.txt"}}]}
#
#      A pass or fail holds a `proof` file (relative to the JSON file) and may
#      hold a `why`; an n/a holds a `why` only.
#
#      Records live in ~/.local/state/zen-first-use/<author-session>.json with
#      a content id: `git patch-id --stable` of the branch's diff without docs
#      and tests. A clean rebase keeps it, a code edit changes it. patch-id
#      ignores whitespace, so an edit of spaces alone keeps it too.
#
#      Screens are changed *.tsx *.jsx *.vue *.svelte *.html *.css *.scss files,
#      tests excluded. config/zen-merge.json in the vault adds or drops globs:
#        {"repos": {"~/code/x": {"screens": ["ui/*.rs"], "not_screens": []}}}
#
#  OPTIONS
#      --base BRANCH  Branch the work lands on. Default as zen-merge: dev, else
#                     the main checkout's branch when that is main or master.
#
#  EXIT CODES
#      0  recorded; valid or not needed      2  record refused
#      9  check: missing, failed, or the code changed since
#      1  anything else (unknown session, git error, unreadable config)
#
#  AUTHOR
#      vzsoares.
#
# ==============================================================================
"""Record and check the first use of a branch's changed screens."""

from __future__ import annotations

import fnmatch
import importlib.util
import json
import os
import shlex
import subprocess
import sys
from collections.abc import Collection
from dataclasses import asdict, dataclass
from datetime import datetime
from pathlib import Path
from types import ModuleType

import typer

EXIT_ERROR = 1
EXIT_REFUSED = 2
EXIT_INVALID = 9

SCREEN_GLOBS = ("*.tsx", "*.jsx", "*.vue", "*.svelte", "*.html", "*.css", "*.scss")
SINGLE_CHECKS = ("empty", "prefilled", "text")
NAMED_CHECKS = ("options", "closes")


class Stop(Exception):
    def __init__(self, code: int, message: str) -> None:
        super().__init__(message)
        self.code = code


def refuse(message: str) -> Stop:
    return Stop(EXIT_REFUSED, message)


def _load(name: str, path: Path) -> ModuleType:
    spec = importlib.util.spec_from_file_location(name, path)
    if spec is None or spec.loader is None:
        raise Stop(EXIT_ERROR, f"cannot load {path}")
    module = importlib.util.module_from_spec(spec)
    # @dataclass resolves its module through sys.modules.
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


_here = Path(__file__).resolve().parent
_gate = _load("zen_gate", _here / "gate.py")
_sessions = _load("zen_sessions", _here / "lib" / "sessions.py")


# --------------------------------------------------------------------------- #
# The branch                                                                   #
# --------------------------------------------------------------------------- #


def git(repo: str | Path, *args: str, stdin: bytes | None = None) -> bytes:
    result = subprocess.run(
        ["git", *args], cwd=repo, input=stdin, capture_output=True, check=False
    )
    if result.returncode != 0:
        why = result.stderr.decode(errors="replace").strip()
        raise Stop(EXIT_ERROR, why or f"git {args[0]} failed")
    return result.stdout


@dataclass
class Branch:
    session: str
    worktree: str
    main: str
    base: str
    merge_base: str
    tip: str


def default_base(main: str) -> str:
    dev = git(main, "for-each-ref", "--format=%(refname)", "refs/heads/dev")
    if dev.strip() == b"refs/heads/dev":
        return "dev"
    on = git(main, "branch", "--show-current").decode().strip()
    if on in ("main", "master"):
        return on
    raise Stop(EXIT_ERROR, f"no dev branch and {main} is on {on!r}; pass --base")


def resolve(key: str, base: str = "") -> Branch:
    """The author session's branch, found by session id or name."""
    sessions = _sessions.list_sessions()
    if sessions is None:
        raise Stop(EXIT_ERROR, "agent-manager sessions failed")
    row = _sessions.find_session(key, sessions)
    if row is None:
        raise Stop(EXIT_ERROR, f"unknown session {key!r}")
    worktree, branch = row.get("directory"), row.get("branch")
    if not isinstance(worktree, str) or not isinstance(branch, str) or not branch:
        raise Stop(EXIT_ERROR, f"session {key!r} has no worktree branch")
    if not Path(worktree).is_dir():
        raise Stop(EXIT_ERROR, f"no worktree at {worktree}")
    return open_branch(str(row.get("id")), worktree, branch, base)


def open_branch(session: str, worktree: str, branch: str, base: str = "") -> Branch:
    listed = git(worktree, "worktree", "list", "--porcelain").decode()
    main = listed.splitlines()[0].removeprefix("worktree ")
    base = base or default_base(main)
    tip = git(worktree, "rev-parse", "--verify", f"refs/heads/{branch}^{{commit}}")
    tip_sha = tip.decode().strip()
    fork = git(worktree, "merge-base", base, tip_sha).decode().strip()
    return Branch(session, worktree, main, base, fork, tip_sha)


def changed_files(branch: Branch) -> list[str]:
    out = git(
        branch.worktree,
        *("diff-tree", "-r", "-z", "--name-only", "--no-renames"),
        *(branch.merge_base, branch.tip),
    )
    return [os.fsdecode(p) for p in out.split(b"\0") if p]


def content_id(branch: Branch, files: list[str]) -> str:
    """Patch id of the code changes; "" when only docs or tests changed."""
    code = [f for f in files if not _gate.is_doc(f) and not _gate.is_test_path(f)]
    if not code:
        return ""
    # diff-tree ignores the user's diff.* config; --full-index makes patch-id
    # tell two versions of a binary file apart.
    diff = git(
        branch.worktree,
        *("--literal-pathspecs", "diff-tree", "-p", "--full-index", "--no-renames"),
        *(branch.merge_base, branch.tip, "--", *code),
    )
    out = git(branch.worktree, "patch-id", "--stable", stdin=diff).split()
    return out[0].decode() if out else ""


# --------------------------------------------------------------------------- #
# Which files are screens                                                      #
# --------------------------------------------------------------------------- #


def read_config(path: Path) -> dict[str, object]:
    """A JSON object; {} when the file is absent."""
    try:
        raw = json.loads(path.read_text())
    except FileNotFoundError:
        return {}
    except (OSError, ValueError) as exc:
        raise Stop(EXIT_ERROR, f"cannot read {path}: {exc}") from exc
    if not isinstance(raw, dict):
        raise Stop(EXIT_ERROR, f"{path}: want a JSON object")
    return raw


def screen_globs(main: str) -> tuple[list[str], list[str]]:
    """(screen globs, dropped globs) for the repo whose main checkout is `main`."""
    brain = Path.home() / ".claude" / "second-brain.json"
    vault = read_config(brain).get("vault")
    if vault is None:
        return list(SCREEN_GLOBS), []
    if not isinstance(vault, str) or not Path(vault).expanduser().is_dir():
        raise Stop(EXIT_ERROR, f"{brain}: no vault at {vault!r}")
    path = Path(vault).expanduser() / "config" / "zen-merge.json"
    repos = read_config(path).get("repos", {})
    if not isinstance(repos, dict):
        raise Stop(EXIT_ERROR, f"{path}: repos: want an object")
    found: dict[str, list[str]] = {"screens": [], "not_screens": []}
    for repo, entry in repos.items():
        if Path(repo).expanduser().resolve() != Path(main).resolve():
            continue
        if not isinstance(entry, dict):
            raise Stop(EXIT_ERROR, f"{path}: {repo}: want an object")
        for key, globs in found.items():
            value = entry.get(key, [])
            if not isinstance(value, list) or not all(
                isinstance(g, str) for g in value
            ):
                raise Stop(EXIT_ERROR, f"{path}: {repo}.{key}: want a list of globs")
            globs.extend(value)
    return [*SCREEN_GLOBS, *found["screens"]], found["not_screens"]


def screen_files(main: str, files: list[str]) -> list[str]:
    screens, dropped = screen_globs(main)

    def matches(path: str, globs: list[str]) -> bool:
        return any(fnmatch.fnmatchcase(path, g) for g in globs)

    return [
        f
        for f in files
        if matches(f, screens) and not matches(f, dropped) and not _gate.is_test_path(f)
    ]


# --------------------------------------------------------------------------- #
# The record                                                                   #
# --------------------------------------------------------------------------- #


def _object(value: object, at: str, keys: Collection[str]) -> dict[str, object]:
    if not isinstance(value, dict):
        raise refuse(f"{at}: want an object")
    if unknown := sorted(set(value) - set(keys)):
        raise refuse(f"{at}: unknown key {unknown[0]!r}")
    return value


def _text(value: object, at: str) -> str:
    if not isinstance(value, str) or not value.strip():
        raise refuse(f"{at}: want a non-empty text")
    return value.strip()


def _proof(value: object, at: str, folder: Path) -> str:
    path = folder / Path(_text(value, at)).expanduser()
    if not path.is_file():
        raise refuse(f"{at}: no file at {path}")
    if path.stat().st_size == 0:
        raise refuse(f"{at}: {path} is empty")
    return str(path.resolve())


def _check(value: object, at: str, folder: Path, named: bool) -> dict[str, str]:
    raw = _object(value, at, ("name", "result", "proof", "why")[0 if named else 1 :])
    out: dict[str, str] = {}
    if named:
        out["name"] = _text(raw.get("name"), f"{at}.name")
        at = f"{at} {out['name']!r}"
    result = raw.get("result")
    if result == "n/a":
        if "proof" in raw:
            raise refuse(f"{at}: n/a takes a why, not a proof")
        return {**out, "result": "n/a", "why": _text(raw.get("why"), f"{at}.why")}
    if result != "pass" and result != "fail":
        raise refuse(f"{at}.result: want pass, fail or n/a, got {result!r}")
    out["result"] = str(result)
    out["proof"] = _proof(raw.get("proof"), f"{at}.proof", folder)
    if "why" in raw:
        out["why"] = _text(raw["why"], f"{at}.why")
    return out


def _screen(value: object, at: str, folder: Path) -> dict[str, object]:
    raw = _object(value, at, ("name", *NAMED_CHECKS, *SINGLE_CHECKS))
    name = _text(raw.get("name"), f"{at}.name")
    at = f"screen {name!r}"
    out: dict[str, object] = {"name": name}
    for key in NAMED_CHECKS:
        entries = raw.get(key)
        if not isinstance(entries, list) or not entries:
            raise refuse(f"{at}: {key} is empty")
        out[key] = [
            _check(e, f"{at}: {key}[{i}]", folder, named=True)
            for i, e in enumerate(entries)
        ]
    for key in SINGLE_CHECKS:
        if key not in raw:
            raise refuse(f"{at}: {key} is missing")
        out[key] = _check(raw[key], f"{at}: {key}", folder, named=False)
    return out


def parse_report(value: object, folder: Path) -> dict[str, object]:
    """The validated report, proofs as absolute paths; raises on the first fault."""
    raw = _object(value, "report", ("task", "data", "screens"))
    task = raw.get("task")
    if isinstance(task, int) and not isinstance(task, bool):
        task = str(task)
    data = _text(raw.get("data"), "data")
    kind, _, what = data.partition(":")
    if data != "real" and (kind != "stand-in" or not what.strip()):
        raise refuse(f"data: want 'real' or 'stand-in: <what>', got {data!r}")
    screens = raw.get("screens")
    if not isinstance(screens, list) or not screens:
        raise refuse("screens is empty")
    return {
        "task": _text(task, "task"),
        "data": data,
        "screens": [_screen(s, f"screens[{i}]", folder) for i, s in enumerate(screens)],
    }


def failed_checks(record: dict[str, object]) -> list[str]:
    """`screen: check` for each failed check of a stored record."""
    out: list[str] = []
    screens = record.get("screens")
    for screen in screens if isinstance(screens, list) else []:
        for key in (*NAMED_CHECKS, *SINGLE_CHECKS):
            entries = screen[key] if key in NAMED_CHECKS else [screen[key]]
            for entry in entries:
                if entry["result"] == "fail":
                    label = f"{key} {entry['name']!r}" if "name" in entry else key
                    out.append(f"{screen['name']}: {label}")
    return out


def state_path(session: str) -> Path:
    base = os.environ.get("XDG_STATE_HOME") or str(Path.home() / ".local" / "state")
    return Path(base) / "zen-first-use" / f"{session}.json"


def uncommitted(worktree: str) -> list[str]:
    out = git(worktree, "status", "--porcelain", "--untracked-files=no").decode()
    return [line[3:] for line in out.splitlines()]


def admit(author: str, base: str = "") -> tuple[str, Branch]:
    """The calling session and the author's branch, unless the caller may not record."""
    tester = os.environ.get("AGENT_MANAGER_SESSION_ID", "")
    if not tester:
        raise refuse("AGENT_MANAGER_SESSION_ID is not set: run it from a session")
    branch = resolve(author, base)
    if tester == branch.session:
        raise refuse(
            f"{tester} wrote this branch: a first use needs another session.\n"
            f"  {fix_command(branch)}"
        )
    if dirty := uncommitted(branch.worktree):
        raise refuse(
            f"{branch.worktree} has uncommitted changes ({dirty[0]}):"
            " a record is for a commit"
        )
    return tester, branch


def store(tester: str, branch: Branch, body: dict[str, object]) -> Path:
    record = {
        "session": branch.session,
        "tester": tester,
        "at": datetime.now().astimezone().isoformat(timespec="seconds"),
        "commit": branch.tip,
        "content_id": content_id(branch, changed_files(branch)),
        **body,
    }
    path = state_path(branch.session)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(record, indent=2, ensure_ascii=False) + "\n")
    return path


# --------------------------------------------------------------------------- #
# The check                                                                    #
# --------------------------------------------------------------------------- #


@dataclass
class Verdict:
    """`first_use` is the text zen-merge shows; `fix` is "" when `ok`."""

    ok: bool
    first_use: str
    reason: str = ""
    fix: str = ""


def fix_command(branch: Branch) -> str:
    prompt = (
        f"First use for author session {branch.session}, base {branch.base}:"
        " <task, screens changed, how to start the app, done criteria>"
    )
    return shlex.join(
        [
            *("zen-route", "spawn", "normal", "--name", f"first-use-{branch.session}"),
            *("--saved", "first-use", "--env", "role-worker", "--no-worktree"),
            *("--directory", branch.worktree, "--prompt"),
            prompt,
        ]
    )


def verify(branch: Branch) -> Verdict:
    files = changed_files(branch)
    screens = screen_files(branch.main, files)
    if not screens:
        return Verdict(True, "not needed")

    def invalid(what: str, reason: str) -> Verdict:
        return Verdict(False, what, reason, fix_command(branch))

    path = state_path(branch.session)
    try:
        record = json.loads(path.read_text())
    except FileNotFoundError:
        more = f" and {len(screens) - 1} more" if len(screens) > 1 else ""
        return invalid("missing", f"{screens[0]}{more} changed and nobody else used it")
    except ValueError as exc:
        return invalid("missing", f"{path} is not valid JSON: {exc}")
    except OSError as exc:
        raise Stop(EXIT_ERROR, f"cannot read {path}: {exc}") from exc
    if record["content_id"] != content_id(branch, files):
        return invalid(
            "stale",
            f"the code changed since the record"
            f" ({record['commit'][:9]} -> {branch.tip[:9]})",
        )
    if failed := failed_checks(record):
        return invalid("failed", "; ".join(failed))
    if "not_visible" in record:
        return Verdict(True, f"not visible: {record['not_visible']}")
    return Verdict(True, f"pass by {record['tester']}")


# --------------------------------------------------------------------------- #
# CLI                                                                          #
# --------------------------------------------------------------------------- #

app = typer.Typer(add_completion=False, help=__doc__)
BASE_HELP = "Branch the work lands on; default dev, else main or master."


def die(exc: Stop) -> typer.Exit:
    print(f"zen-first-use: {exc}", file=sys.stderr)
    return typer.Exit(exc.code)


@app.command("record")
def record_command(
    author: str = typer.Argument(..., help="Session that wrote the branch."),
    file: str = typer.Option("", "--file", help="The report, as JSON."),
    not_visible: str | None = typer.Option(
        None, "--not-visible", help="Why a changed screen file changes nothing seen."
    ),
    base: str = typer.Option("", "--base", help=BASE_HELP),
) -> None:
    """Store a first use of the author's branch; exit 2 when it is refused."""
    try:
        if bool(file) == (not_visible is not None):
            raise refuse("pass either --file or --not-visible")
        tester, branch = admit(author, base)
        if not file:
            body: dict[str, object] = {"not_visible": _text(not_visible, "reason")}
        else:
            try:
                raw = json.loads(Path(file).read_text())
            except (OSError, ValueError) as exc:
                raise refuse(f"cannot read {file}: {exc}") from exc
            body = parse_report(raw, Path(file).resolve().parent)
        path = store(tester, branch, body)
    except Stop as exc:
        raise die(exc) from exc
    print(f"recorded {path}")
    for failed in failed_checks(body):
        print(f"failed: {failed}")


@app.command("check")
def check_command(
    author: str = typer.Argument(..., help="Session that wrote the branch."),
    base: str = typer.Option("", "--base", help=BASE_HELP),
    as_json: bool = typer.Option(False, "--json", help="JSON output."),
) -> None:
    """Exit 0 when the branch has a valid first use or needs none, else 9."""
    try:
        verdict = verify(resolve(author, base))
    except Stop as exc:
        raise die(exc) from exc
    if as_json:
        print(json.dumps(asdict(verdict), ensure_ascii=False))
    else:
        print(f"first use: {verdict.first_use}")
        if not verdict.ok:
            print(f"  {verdict.reason}\n  fix: {verdict.fix}")
    raise typer.Exit(0 if verdict.ok else EXIT_INVALID)


if __name__ == "__main__":
    app()
