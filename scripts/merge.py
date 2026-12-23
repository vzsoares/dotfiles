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
#      _ __ ___   ___ _ __ __ _  ___      z e n - m e r g e
#     | '_ ` _ \ / _ \ '__/ _` |/ _ \
#     | | | | | |  __/ | | (_| |  __/
#     |_| |_| |_|\___|_|  \__, |\___|
#                         |___/
#
# ------------------------------------------------------------------------------
#
#  NAME
#      merge.py  --  land a finished worker branch and clean up after it
#
#  SYNOPSIS
#      zen-merge <session> [--base dev] [--phase N/M] [--task ID] [--dry-run]
#                          [--restart] [--json]
#                          [--background [--leftovers FILE] [--wake]]
#      zen-merge --status [--json]
#
#  OPTIONS
#      --base BRANCH  Branch to land on. Default dev; a repo without `dev`
#                     lands on its main checkout's branch when that is main
#                     or master (no release, "push pending"), else exit 6.
#                     Only base dev is released.
#      --phase N/M    The merge is phase N of M of a phased task. A non-final
#                     phase appends a note and leaves the task open; only
#                     N == M (or no flag) marks it Done.
#      --task ID      Board task ID. Wins over the Task: trailer (stderr
#                     warning on a mismatch). `MB-<id>` and `<id>-P<n>` (here,
#                     in the trailer or in saved state) are reduced to `<id>`.
#      --dry-run      Run the checks, echo the mutating commands, save nothing.
#      --restart      Discard the saved state for this session and start over.
#      --json         Print the outcome as JSON.
#      --background   Land in a detached copy that outlives the caller's turn
#                     and shell; prints the log path and returns at once. Any
#                     failure sends the caller one message. A green landing
#                     sends chief the summary line and does not wake the caller.
#      --leftovers F  Text added to chief's message. Kept for a rerun after a
#                     failure.
#      --wake         Message the caller on a green landing too.
#      --status       Landings running, interrupted (their process is gone) or
#                     ended in the last 24 h, with result and log.
#
#  PHASES (resumable; state in ~/.local/state/zen-merge/<session>.json)
#      resolve   worktree + branch from `agent-manager sessions --json`
#      clean     clean trees in the worker worktree and the main checkout
#      rebase    `git rebase <base>` in the worktree, only when base is not an
#                ancestor. Refused while the session is not at rest, when a
#                remote-tracking ref has the branch, or when the branch holds
#                merge commits (a rebase drops their resolutions). A conflict
#                is aborted: the branch stays where it was.
#      gate      first use (`zen-first-use check`; skipped once the branch is
#                in base), then zen-gate
#      checks    `just merge-gate`, else `checks` for this repo in the vault's
#                config/zen-merge.json, else none. Red once is run once more.
#                The worktree must still be clean and on the same commit after.
#                When base moved meanwhile, rebase, gate and checks run once more.
#      merge     `git merge --ff-only <the checked commit>` in the main checkout
#      release   `zen-release --dev --yes --bump patch`, capturing the tag
#      archive   `agent-manager archive <session>`, once more with --force when
#                the refusal names it
#      stop      `agent-manager kill <session>` so the archived worker's
#                process exits; skipped when it is already dead or is the
#                calling session itself; a failed kill only warns
#      worktree  `just wt-db --drop` first when the worktree's own .env names
#                a core_wt_* database (a failure only warns), then
#                `git worktree remove <path>`
#      branch    `git branch -d`, or -D once merge-base --is-ancestor agrees
#      board     `zen-board done <task> --note "<tag> · <shas>"`, or `zen-board
#                note <task> "phase N/M · <tag> · <shas>"` for a non-final
#                phase; skipped without a task ID. The ID and shas come from
#                base..branch, else the base reflog's `merge <branch>:` entry
#                (a branch merged by hand), else the saved shas still on the
#                branch, else the branch tip.
#      propose    one `zen-board add --leftover` proposal for the gate's shortcut
#                 follow-ups; skipped without any or without a task ID, and a
#                 failure only warns
#
#      Never merges into, or releases from, prod, or the zen-release target
#      branch of a repo with `dev`. `zen-lock merge-<repo>` is held from clean to
#      branch, so landings in one repo queue.
#
#  FILES (~/.local/state/zen-merge/)
#      <session>.json             resume state, removed once landed
#      <session>.log              output of background landings
#      <session>.checks.log       output of the last checks run
#      <session>.checks.first.log the red run before a rerun
#      runs/<session>.json        last landing, read by --status
#
#  CONFIG (config/zen-merge.json in the vault; `<base>` becomes the base branch)
#      {"repos": {"~/code/x": {"checks": "make check BASE=<base>", "lock": "heavy"}}}
#      `lock` runs the recipe, `just merge-gate` too, under `zen-lock <lock>`.
#
#  EXIT CODES
#      0 landed   2 gate hit   3 rebase refused or conflicting, or base kept
#      moving   4 dirty tree / wrong branch   8 checks red twice
#      9 no valid first use of a changed screen
#      5 release failed   6 refused (protected base, or no dev and the main
#      checkout off main/master)   7 board step failed
#      1 anything else (rerun resumes)
#
#  AUTHOR
#      vzsoares.
#
# ==============================================================================
"""Merge a worker session's branch, cut the dev release, then clean up."""

from __future__ import annotations

import fcntl
import importlib.util
import json
import logging
import os
import re
import shlex
import signal
import subprocess
import sys
import time
from collections.abc import Callable, Iterator
from contextlib import contextmanager
from dataclasses import asdict, dataclass, field
from datetime import datetime, timedelta
from pathlib import Path
from types import FrameType, ModuleType
from urllib.parse import urlparse

import typer

EXIT_ERROR = 1
EXIT_GATE = 2
EXIT_NOT_FF = 3
EXIT_DIRTY = 4
EXIT_RELEASE = 5
EXIT_REFUSED = 6
EXIT_BOARD = 7
EXIT_CHECKS = 8
EXIT_FIRST_USE = 9
LOCK_TIMEOUT = 75  # zen-lock's exit code

NEXT_STEP = {
    EXIT_ERROR: "fix it, then rerun zen-merge to resume",
    EXIT_GATE: "send the hits to the worker, then rerun",
    EXIT_NOT_FF: "have the worker do what the reason says, then rerun",
    EXIT_DIRTY: "clean the tree or switch the branch named above, then rerun",
    EXIT_RELEASE: "rerun zen-merge to retry the release",
    EXIT_REFUSED: "do not work around it; see Branch model in the zen-flow skill",
    EXIT_BOARD: "rerun zen-merge to retry the board step, or mark it Done via MCP",
    EXIT_CHECKS: "send the failing lines and the log to the worker, then rerun",
    EXIT_FIRST_USE: "send the reason and the fix command to the worker, then rerun",
}

PROTECTED = ("prod",)
SINGLE_BRANCH = ("main", "master")
PUSH_PENDING = "push pending"
HERE = Path(__file__).resolve().parent
BOARD = HERE / "board.py"
LOCK = HERE / "lock.sh"
REPO_LOCK_WAIT = 4 * 3600
CHECKS_LOCK_WAIT = 2 * 3600
AT_REST = ("idle", "finished", "errored")
TAIL_LINES = 40
MESSAGE_LIMIT = 7000

DRY_RUN = False
logger = logging.getLogger("zen-merge")


class Stop(Exception):
    def __init__(self, code: int, message: str) -> None:
        super().__init__(message)
        self.code = code


@dataclass
class State:
    session: str
    session_id: str = ""
    worktree: str = ""
    branch: str = ""
    main: str = ""
    base: str = ""
    release: bool = False
    task_id: str = ""
    first_use: str = ""
    tag: str = ""
    part: str = ""
    shas: list[str] = field(default_factory=list)
    board: str = ""
    stopped: str = ""
    followups: list[str] = field(default_factory=list)
    proposal: str = ""
    worker_live: bool = True
    caller: str = ""
    # The tip gate and checks run on, and the last one that passed them.
    tip: str = ""
    passed: str = ""
    checks: str = ""
    # The branch before the rebase in flight ("" when none), and before this run.
    rebase_from: str = ""
    was: str = ""
    release_from: str = ""
    # Process group of the checks in flight, 0 when none.
    checks_group: int = 0
    phases: dict[str, str] = field(default_factory=dict)

    def done(self, phase: str) -> bool:
        return self.phases.get(phase) == "done"


# --------------------------------------------------------------------------- #
# Shell helpers                                                                #
# --------------------------------------------------------------------------- #


def git(cwd: str | Path, *args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["git", *args], cwd=cwd, capture_output=True, text=True, check=False
    )


def git_out(cwd: str | Path, *args: str) -> str:
    """git's output; stops on an error, which must not read as "nothing"."""
    result = git(cwd, *args)
    if result.returncode != 0:
        why = result.stderr.strip() or f"exit {result.returncode}"
        raise Stop(EXIT_ERROR, f"git {args[0]} in {cwd}: {why}")
    return result.stdout.strip()


def is_ancestor(repo: str, older: str, newer: str) -> bool:
    code = git(repo, "merge-base", "--is-ancestor", older, newer).returncode
    if code not in (0, 1):
        raise Stop(EXIT_ERROR, f"cannot compare {older} and {newer} in {repo}")
    return code == 0


def mutate(
    cwd: str | Path, cmd: list[str], env: dict[str, str] | None = None
) -> subprocess.CompletedProcess[str]:
    """Run a mutating command, or echo it under --dry-run."""
    if DRY_RUN:
        print(f"[dry-run] (cd {cwd} && {shlex.join(cmd)})", file=sys.stderr)
        return subprocess.CompletedProcess(cmd, 0, "", "")
    return subprocess.run(
        cmd,
        cwd=cwd,
        capture_output=True,
        text=True,
        check=False,
        env={**os.environ, **env} if env else None,
    )


def run_release(main: str) -> subprocess.CompletedProcess[str]:
    return mutate(main, ["zen-release", "--dev", "--yes", "--bump", "patch"])


def run_board(main: str, task_id: str, note: str) -> subprocess.CompletedProcess[str]:
    return mutate(main, [str(BOARD), "done", task_id, "--note", note])


def run_board_note(
    main: str, task_id: str, note: str
) -> subprocess.CompletedProcess[str]:
    return mutate(main, [str(BOARD), "note", task_id, note])


def run_board_project(main: str, task_id: str) -> subprocess.CompletedProcess[str]:
    # Read-only, so it runs under --dry-run too.
    return subprocess.run(
        [str(BOARD), "project", task_id, "--json"],
        cwd=main,
        capture_output=True,
        text=True,
        check=False,
    )


def run_board_propose(
    main: str, title: str, project: str, task_id: str, why: str
) -> subprocess.CompletedProcess[str]:
    return mutate(
        main,
        [
            str(BOARD),
            "add",
            title,
            "--project",
            project,
            "--leftover",
            "--related",
            task_id,
            "--why",
            why,
            "--json",
        ],
    )


def load_script(name: str, path: Path) -> ModuleType:
    spec = importlib.util.spec_from_file_location(name, path)
    if spec is None or spec.loader is None:
        raise Stop(EXIT_ERROR, f"cannot load {path}")
    module = importlib.util.module_from_spec(spec)
    # @dataclass resolves its module through sys.modules.
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


_sessions = load_script("zen_sessions", HERE / "lib" / "sessions.py")


def branch_exists(repo: str, name: str) -> bool:
    return (
        git(repo, "rev-parse", "--verify", "--quiet", f"refs/heads/{name}").returncode
        == 0
    )


def current_branch(repo: str) -> str:
    return git(repo, "branch", "--show-current").stdout.strip()


def main_checkout(worktree: str) -> str:
    out = git(worktree, "worktree", "list", "--porcelain").stdout
    for line in out.splitlines():
        if line.startswith("worktree "):
            return line[len("worktree ") :]
    raise Stop(EXIT_ERROR, f"{worktree} is not a git worktree")


def release_target(main: str) -> str:
    common = git(
        main, "rev-parse", "--path-format=absolute", "--git-common-dir"
    ).stdout.strip()
    path = Path(common) / "zen-release.json"
    if not common or not path.exists():
        return ""
    raw = json.loads(path.read_text())
    branches = raw.get("branches") if isinstance(raw, dict) else None
    target = branches.get("target", "") if isinstance(branches, dict) else ""
    return str(target)


def protected_branches(main: str) -> set[str]:
    """prod, plus the zen-release target in a dev+prod repo; a single-branch
    repo releases from the branch it lands on."""
    names: set[str] = set(PROTECTED)
    target = release_target(main)
    if target and branch_exists(main, "dev"):
        names.add(target)
    return names


def worker_range(main: str, base: str, branch: str) -> str:
    """Revision range of the worker's commits, or "" when it cannot be found."""
    ahead = git(main, "rev-list", "--count", f"{base}..{branch}").stdout.strip()
    if ahead.isdigit() and int(ahead) > 0:
        return f"{base}..{branch}"
    if git(main, "merge-base", "--is-ancestor", branch, base).returncode != 0:
        return ""
    log = git(main, "log", "-g", "--format=%H %gs", f"refs/heads/{base}").stdout
    entries = log.splitlines()
    for i, entry in enumerate(entries):
        if entry.partition(" ")[2].startswith(f"merge {branch}:"):
            return (
                f"{entries[i + 1].split()[0]}..{branch}" if i + 1 < len(entries) else ""
            )
    return ""


def normalize_task(raw: str) -> tuple[str, str]:
    """Split a board ID into (bare id, phase suffix); drops `#` and `MB-`."""
    ident = raw.strip().lstrip("#")
    m = re.fullmatch(r"(?:MB-)?(\d+)(?:-(P\d+))?", ident, re.IGNORECASE)
    return (m.group(1), m.group(2) or "") if m else (ident, "")


def task_from_trailers(main: str, rng: str) -> str:
    if not rng:
        return ""
    out = git(main, "log", rng, "--format=%(trailers:key=Task,valueonly)").stdout
    for line in out.splitlines():
        if line.strip():
            return line.strip().lstrip("#")
    return ""


def branch_shas(main: str, rng: str, branch: str, saved: list[str]) -> list[str]:
    if rng:
        return git(main, "log", "--format=%h", rng).stdout.split()
    kept = [
        sha
        for sha in saved
        if git(main, "merge-base", "--is-ancestor", sha, branch).returncode == 0
    ]
    return kept or git(main, "log", "-1", "--format=%h", branch).stdout.split()


def parse_phase(raw: str) -> tuple[int, int]:
    match = re.fullmatch(r"(\d+)/(\d+)", raw)
    if match is None or not 1 <= int(match[1]) <= int(match[2]):
        raise Stop(EXIT_ERROR, f"bad --phase {raw!r}: want N/M with 1 <= N <= M")
    return int(match[1]), int(match[2])


# --------------------------------------------------------------------------- #
# State                                                                        #
# --------------------------------------------------------------------------- #


def state_dir() -> Path:
    base = os.environ.get("XDG_STATE_HOME") or str(Path.home() / ".local" / "state")
    return Path(base) / "zen-merge"


def state_path(session: str) -> Path:
    return state_file(session, "json")


def state_file(session: str, suffix: str) -> Path:
    return state_dir() / f"{session.replace('/', '_')}.{suffix}"


def write_json(path: Path, data: dict[str, object]) -> None:
    """Whole or not at all: a kill must not leave half a file."""
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(path.name + ".tmp")
    tmp.write_text(json.dumps(data, indent=2) + "\n")
    tmp.replace(path)


def load_state(session: str) -> State | None:
    path = state_path(session)
    if not path.exists():
        return None
    raw = json.loads(path.read_text())
    if not isinstance(raw, dict):
        return None
    state = State(session=session)
    for key, value in raw.items():
        if hasattr(state, str(key)):
            setattr(state, str(key), value)
    return state


def save_state(state: State) -> None:
    if DRY_RUN:
        return
    write_json(state_path(state.session), asdict(state))


def clear_state(state: State) -> None:
    if not DRY_RUN:
        state_path(state.session).unlink(missing_ok=True)


# --------------------------------------------------------------------------- #
# Phases                                                                       #
# --------------------------------------------------------------------------- #


def phase_resolve(state: State, base: str) -> None:
    sessions = _sessions.list_sessions()
    if sessions is None:
        raise Stop(EXIT_ERROR, "agent-manager sessions failed")
    match = _sessions.find_session(state.session, sessions)
    if match is None:
        raise Stop(EXIT_ERROR, f"unknown session {state.session!r}")
    worktree, branch = match.get("directory"), match.get("branch")
    if not isinstance(worktree, str) or not isinstance(branch, str) or not branch:
        raise Stop(EXIT_ERROR, f"session {state.session!r} has no worktree branch")

    state.session_id = str(match.get("id"))
    state.worktree = worktree
    state.branch = branch
    state.main = main_checkout(worktree)
    if Path(state.main).resolve() == Path(worktree).resolve():
        raise Stop(
            EXIT_ERROR, f"{worktree} is the main checkout, not a worker worktree"
        )

    guarded = protected_branches(state.main)
    if base in guarded:
        raise Stop(EXIT_REFUSED, f"refusing to land on protected branch {base!r}")
    if branch_exists(state.main, base):
        state.base = base
    elif base == "dev":
        on = current_branch(state.main)
        if on not in SINGLE_BRANCH:
            raise Stop(
                EXIT_REFUSED,
                f"no dev branch and the main checkout is on {on!r},"
                " not main/master; see Branch model in the zen-flow skill",
            )
        state.base = on
    else:
        raise Stop(EXIT_ERROR, f"no branch {base!r} in {state.main}")
    state.release = state.base == "dev"

    if state.base in guarded:
        raise Stop(EXIT_REFUSED, f"refusing to land on protected branch {state.base!r}")
    if state.branch in guarded or state.branch == state.base:
        raise Stop(EXIT_REFUSED, f"refusing to merge branch {state.branch!r}")
    rng = worker_range(state.main, state.base, state.branch)
    state.task_id = task_from_trailers(state.main, rng) or state.task_id
    state.shas = branch_shas(state.main, rng, state.branch, state.shas)


def tip_of(state: State) -> str:
    return git_out(
        state.main, "rev-parse", "--verify", f"refs/heads/{state.branch}^{{commit}}"
    )


def in_base(state: State) -> bool:
    return is_ancestor(state.main, state.branch, state.base)


def landed_here(state: State) -> bool:
    """In base with the tip this landing passed: a run stopped before saving."""
    return bool(state.passed) and state.passed == tip_of(state) and in_base(state)


def check_main(state: State) -> None:
    if git_out(state.main, "status", "--porcelain"):
        raise Stop(EXIT_DIRTY, f"main checkout {state.main} has uncommitted changes")
    on = current_branch(state.main)
    if on != state.base:
        raise Stop(EXIT_DIRTY, f"main checkout is on {on!r}, not {state.base!r}")


def check_worktree(state: State) -> None:
    on = current_branch(state.worktree)
    if on != state.branch:
        raise Stop(
            EXIT_DIRTY,
            f"{state.worktree} is on {on or 'no branch'}, not {state.branch}",
        )
    if git_out(state.worktree, "status", "--porcelain"):
        raise Stop(
            EXIT_DIRTY, f"worker worktree {state.worktree} has uncommitted changes"
        )


def rebase_dir(worktree: str) -> Path | None:
    """Where git keeps a rebase in progress in this worktree."""
    for name in ("rebase-merge", "rebase-apply"):
        path = Path(
            git_out(worktree, "rev-parse", "--path-format=absolute", "--git-path", name)
        )
        if path.is_dir():
            return path
    return None


def check_at_rest(state: State, why: str) -> None:
    """Stop unless the worker's session is known not to be in a turn."""
    sessions = _sessions.list_sessions()
    if not sessions:
        raise Stop(EXIT_ERROR, "agent-manager sessions failed; is the worker at rest?")
    row = next((s for s in sessions if s.get("id") == state.session_id), None)
    if row is not None and _sessions.is_live(row) and row.get("status") not in AT_REST:
        raise Stop(
            EXIT_NOT_FF,
            f"{why} but session {state.session_id} is {row.get('status')};"
            " wait for its turn to end",
        )


def abort_own_rebase(state: State) -> None:
    """Undo a rebase that a killed landing left behind; refuse anyone else's."""
    found = rebase_dir(state.worktree)
    if found is None:
        return
    orig = found / "orig-head"
    started_at = orig.read_text().strip() if orig.is_file() else ""
    if not state.rebase_from or started_at != state.rebase_from:
        raise Stop(
            EXIT_DIRTY,
            f"{state.worktree} has an unfinished rebase that zen-merge did not start",
        )
    result = mutate(state.worktree, ["git", "rebase", "--abort"])
    if result.returncode != 0:
        raise Stop(
            EXIT_DIRTY,
            f"cannot abort the interrupted rebase in {state.worktree}:"
            f" {result.stderr.strip()}",
        )


def check_no_orphan(state: State) -> None:
    """Checks that outlived a killed landing would share the worktree with ours."""
    if not state.checks_group:
        return
    try:
        os.killpg(state.checks_group, 0)
    except (ProcessLookupError, PermissionError):
        state.checks_group = 0
        return
    raise Stop(
        EXIT_ERROR,
        "the checks of a killed landing still run; wait for them or stop them:"
        f" kill -- -{state.checks_group}",
    )


def phase_clean(state: State) -> None:
    if not Path(state.worktree).is_dir():
        raise Stop(EXIT_ERROR, f"no worktree at {state.worktree}; already landed?")
    check_no_orphan(state)
    if rebase_dir(state.worktree) is not None:
        check_at_rest(state, f"{state.worktree} has an unfinished rebase")
    abort_own_rebase(state)
    check_worktree(state)
    check_main(state)


def refuse_rebase(state: State) -> None:
    """Stop unless nobody else can be holding the commits a rebase rewrites."""
    check_at_rest(state, f"{state.branch} needs a rebase")
    # shortcut: a branch pushed by URL leaves no tracking ref, ask the remote if that happens
    pushed = git_out(
        state.main,
        "for-each-ref",
        "--format=%(refname:short)",
        f"refs/remotes/*/{state.branch}",
    )
    if pushed:
        raise Stop(
            EXIT_NOT_FF,
            f"{state.branch} needs a rebase but is on a remote ({pushed.split()[0]})",
        )
    merges = git_out(
        state.main, "rev-list", "--merges", f"{state.base}..{state.branch}"
    )
    if merges:
        raise Stop(
            EXIT_NOT_FF,
            f"{state.branch} needs a rebase but has merge commits"
            f" ({merges.split()[0][:9]}), whose resolutions a rebase drops;"
            " the worker rebases it",
        )


def phase_rebase(state: State) -> None:
    state.tip = tip_of(state)
    if in_base(state) or is_ancestor(state.main, state.base, state.branch):
        return
    refuse_rebase(state)
    old, onto = state.tip, git_out(state.main, "rev-parse", state.base)
    # User config must not move other branches or rewrite more than asked.
    cmd = ["git", "-c", "rebase.updateRefs=false", "-c", "rebase.autoSquash=false"]
    cmd += ["-c", "rebase.autoStash=false", "rebase", "--no-fork-point"]
    # Without it git silently drops a commit that base once took and reverted.
    cmd += ["--reapply-cherry-picks", onto]
    state.rebase_from = old
    save_state(state)
    result = mutate(state.worktree, cmd)
    if DRY_RUN:
        return
    if result.returncode != 0:
        files = git(
            state.worktree, "diff", "--name-only", "--diff-filter=U"
        ).stdout.split("\n")
        why = ", ".join(f for f in files if f) or result.stderr.strip()
        abort_own_rebase(state)
        state.rebase_from = ""
        check_worktree(state)
        raise Stop(
            EXIT_NOT_FF,
            f"rebasing {state.branch} onto {state.base} ({onto[:9]}) failed: {why}\n"
            f"aborted; {state.branch} is at {tip_of(state)[:9]}",
        )
    state.tip = tip_of(state)
    state.was = state.was or old
    state.rebase_from = ""
    save_state(state)
    print(
        f"zen-merge: rebased {state.branch} onto {state.base}:"
        f" {old[:9]} -> {state.tip[:9]}",
        file=sys.stderr,
    )
    check_worktree(state)
    if not is_ancestor(state.main, onto, state.branch):
        raise Stop(EXIT_NOT_FF, f"{state.branch} is still not on top of {state.base}")
    if state.tip == onto:
        raise Stop(
            EXIT_NOT_FF,
            f"nothing is left to land: {state.base} already has every change of"
            f" {state.branch}; a rerun closes it as already merged",
        )


def check_first_use(state: State) -> str:
    """The first-use verdict; stops unless it is valid or not needed."""
    if in_base(state):
        # The diff against base is empty here, which would read as "not needed".
        return "not checked: already merged"
    try:
        first_use = load_script("zen_first_use", HERE / "first_use.py")
        verdict = first_use.verify(
            first_use.open_branch(
                state.session_id, state.worktree, state.branch, state.base
            )
        )
        ok, text = verdict.ok, str(verdict.first_use)
        why = f"first use {text}: {verdict.reason}\n  fix: {verdict.fix}"
    except Exception as exc:  # whatever breaks in the check, nothing lands
        raise Stop(
            EXIT_ERROR, f"first use check failed: {type(exc).__name__}: {exc}"
        ) from exc
    if not ok:
        raise Stop(EXIT_FIRST_USE, why)
    return text


def phase_gate(state: State) -> None:
    if landed_here(state):
        return
    state.first_use = check_first_use(state)
    gate = load_script("zen_gate", HERE / "gate.py")
    try:
        report = gate.run_gate(Path(state.worktree), state.base)
    except gate.GateError as exc:
        raise Stop(EXIT_ERROR, f"zen-gate: {exc}") from exc
    for hit in report.followups:
        print(f"{hit} (follow-up)", file=sys.stderr)
    state.followups = [f"{h.file}:{h.line} {h.text}" for h in report.followups]
    if not report.clean:
        for hit in report.hits:
            print(hit, file=sys.stderr)
        raise Stop(EXIT_GATE, f"zen-gate: {len(report.hits)} hit(s)")


def repo_checks(main: str) -> tuple[str, str]:
    """(recipe, lock) for this repo from the vault's zen-merge.json, "" each."""
    first_use = load_script("zen_first_use", HERE / "first_use.py")
    found = {"checks": "", "lock": ""}
    brain = Path.home() / ".claude" / "second-brain.json"
    try:
        vault = first_use.read_config(brain).get("vault")
        if vault is None:
            return "", ""
        if not isinstance(vault, str) or not Path(vault).expanduser().is_dir():
            raise Stop(EXIT_ERROR, f"{brain}: no vault at {vault!r}")
        path = Path(vault).expanduser() / "config" / "zen-merge.json"
        repos = first_use.read_config(path).get("repos", {})
    except first_use.Stop as exc:
        raise Stop(EXIT_ERROR, str(exc)) from exc
    if not isinstance(repos, dict):
        raise Stop(EXIT_ERROR, f"{path}: repos: want an object")
    for repo, entry in repos.items():
        if Path(repo).expanduser().resolve() != Path(main).resolve():
            continue
        if not isinstance(entry, dict):
            raise Stop(EXIT_ERROR, f"{path}: {repo}: want an object")
        for key in found.keys() & entry.keys():
            value = entry[key]
            if not isinstance(value, str) or not value.strip():
                raise Stop(EXIT_ERROR, f"{path}: {repo}.{key}: want a non-empty text")
            found[key] = value
    return found["checks"], found["lock"]


def just(worktree: str, *args: str) -> int:
    try:
        return subprocess.run(
            ["just", *args], cwd=worktree, capture_output=True, check=False
        ).returncode
    except OSError as exc:
        raise Stop(EXIT_ERROR, f"just {args[0]}: {exc}") from exc


def find_recipe(state: State, configured: str) -> list[str]:
    names = {p.name.lower() for p in Path(state.worktree).iterdir()}
    if names & {"justfile", ".justfile"}:
        if just(state.worktree, "--show", "merge-gate") == 0:
            return ["just", "merge-gate"]
        # --show fails alike for a missing recipe and a justfile that is broken.
        if just(state.worktree, "--summary") != 0:
            raise Stop(EXIT_ERROR, f"just cannot read the justfile in {state.worktree}")
    if not configured:
        return []
    return ["sh", "-c", configured.replace("<base>", shlex.quote(state.base))]


def recipe_env(env: dict[str, str]) -> dict[str, str]:
    """`env` without what `uv run` adds for this script (its venv's bin dir on
    PATH and VIRTUAL_ENV), which a recipe would take for its own."""
    out = dict(env)
    if sys.prefix == sys.base_prefix or out.get("VIRTUAL_ENV") != sys.prefix:
        return out
    del out["VIRTUAL_ENV"]
    own = str(Path(sys.prefix) / "bin")
    out["PATH"] = ":".join(
        part for part in out.get("PATH", "").split(":") if part.rstrip("/") != own
    )
    return out


def run_recipe(state: State, recipe: list[str], lock: str, log: Path) -> int:
    """Exit code, with the whole output in `log`; stops when `lock` never came."""
    log.parent.mkdir(parents=True, exist_ok=True)
    log.unlink(missing_ok=True)
    # The recipe opens the log itself: zen-lock prints only the last lines, and
    # no log means the recipe never started.
    cmd = ["sh", "-c", 'exec >"$1" 2>&1; shift; exec "$@"', "sh", str(log), *recipe]
    if lock:
        cmd = [str(LOCK), lock, "--wait", str(CHECKS_LOCK_WAIT), "--", *cmd]
    process = subprocess.Popen(
        cmd,
        cwd=state.worktree,
        env=recipe_env(dict(os.environ)),
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
        start_new_session=True,
    )
    state.checks_group = process.pid
    save_state(state)
    try:
        code = process.wait()
    except BaseException:
        os.killpg(process.pid, signal.SIGTERM)
        raise
    state.checks_group = 0
    if lock and not log.exists():
        why = "timed out" if code == LOCK_TIMEOUT else f"failed (exit {code})"
        raise Stop(EXIT_ERROR, f"zen-lock {lock} {why}; the checks did not run")
    return code


ANSI_RE = re.compile(r"\x1b\[[0-9;?]*[A-Za-z]|[\x00-\x08\x0b-\x1f\x7f]")


def log_tail(log: Path) -> str:
    try:
        lines = log.read_text(errors="replace").splitlines()[-TAIL_LINES:]
    except OSError as exc:
        return f"(no log: {exc})"
    return "\n".join(ANSI_RE.sub("", line)[:300] for line in lines)


def phase_checks(state: State) -> None:
    if landed_here(state):
        return
    if in_base(state):
        state.checks = "not run: already merged"
        return
    configured, lock = repo_checks(state.main)
    recipe = find_recipe(state, configured)
    if DRY_RUN:
        if recipe:
            mutate(
                state.worktree, ["zen-lock", lock, "--", *recipe] if lock else recipe
            )
        state.checks = "(dry-run)" if recipe else "none"
        return
    flaky = state.checks if state.checks.startswith("flaky") else ""
    state.checks = flaky or ("ok" if recipe else "none")
    log = state_file(state.session, "checks.log")
    if recipe and run_recipe(state, recipe, lock, log) != 0:
        first = state_file(state.session, "checks.first.log")
        log.replace(first)
        print(f"zen-merge: checks red, running them again: {first}", file=sys.stderr)
        code = run_recipe(state, recipe, lock, log)
        if code != 0:
            raise Stop(
                EXIT_CHECKS,
                f"checks failed twice on {state.tip[:9]}:"
                f" {configured if recipe[0] == 'sh' else shlex.join(recipe)}"
                f" (exit {code})\n{log_tail(log)}\nlogs: {first} {log}",
            )
        state.checks = f"flaky: first run failed ({first})"
    check_worktree(state)
    if tip_of(state) != state.tip:
        raise Stop(
            EXIT_DIRTY,
            f"{state.branch} moved during the checks:"
            f" {state.tip[:9]} -> {tip_of(state)[:9]}",
        )
    state.passed = state.tip


def phase_merge(state: State) -> None:
    rng = worker_range(state.main, state.base, state.branch)
    state.task_id = (
        state.task_id or normalize_task(task_from_trailers(state.main, rng))[0]
    )
    state.shas = branch_shas(state.main, rng, state.branch, state.shas)
    if in_base(state):
        return
    # The checks can take long enough for someone to switch the main checkout.
    check_main(state)
    if DRY_RUN:
        mutate(state.main, ["git", "merge", "--ff-only", state.branch])
        return
    if tip_of(state) != state.passed:
        raise Stop(EXIT_DIRTY, f"{state.branch} moved after its checks")
    if not is_ancestor(state.main, state.base, state.passed):
        raise Stop(EXIT_NOT_FF, f"{state.branch} is not a fast-forward of {state.base}")
    # worker_range finds the landing by this reflog entry.
    result = mutate(
        state.main,
        ["git", "merge", "--ff-only", state.passed],
        env={"GIT_REFLOG_ACTION": f"merge {state.branch}"},
    )
    if result.returncode != 0:
        raise Stop(EXIT_NOT_FF, result.stderr.strip() or "git merge --ff-only failed")


def released_tag(state: State) -> str:
    """The tag of a release that finished before its landing could save it."""
    if not state.release_from:
        return ""
    head = git_out(state.main, "rev-parse", "HEAD")
    tags = git_out(
        state.main, "tag", "--points-at", "HEAD", "--sort=-v:refname"
    ).split()
    if tags and not git_out(state.main, "remote"):
        return tags[0]
    # zen-release pushes last, so an unpushed tag is a release cut short.
    pushed = git_out(
        state.main,
        "for-each-ref",
        "--format=%(objectname)",
        f"refs/remotes/*/{state.base}",
    ).split()
    return tags[0] if tags and head in pushed else ""


def phase_release(state: State) -> None:
    if not state.release:
        state.tag = PUSH_PENDING
        return
    if state.base in protected_branches(state.main):
        raise Stop(EXIT_REFUSED, f"refusing to release from {state.base!r}")
    on = current_branch(state.main)
    if on != state.base:
        raise Stop(EXIT_DIRTY, f"main checkout is on {on!r}, not {state.base!r}")
    if tag := released_tag(state):
        state.tag = tag
        return
    state.release_from = git_out(state.main, "rev-parse", "HEAD")
    save_state(state)
    result = run_release(state.main)
    if result.returncode != 0:
        tail = (result.stdout + result.stderr).strip().splitlines()[-5:]
        raise Stop(EXIT_RELEASE, "zen-release failed:\n" + "\n".join(tail))
    if DRY_RUN:
        state.tag = "(dry-run)"
        return
    tags = git(
        state.main, "tag", "--points-at", "HEAD", "--sort=-v:refname"
    ).stdout.split()
    state.tag = tags[0] if tags else "(untagged)"


def run_archive(session_id: str, *extra: str) -> tuple[int, str]:
    """Exit code and both streams: the refusal text decides the retry."""
    try:
        result = subprocess.run(
            ["agent-manager", "archive", session_id, "--json", *extra],
            capture_output=True,
            text=True,
            check=False,
        )
    except FileNotFoundError:
        return 127, "agent-manager not found"
    return result.returncode, result.stdout + result.stderr


def phase_archive(state: State) -> None:
    if DRY_RUN:
        print(
            f"[dry-run] agent-manager archive {state.session_id} --json",
            file=sys.stderr,
        )
        return
    row = next(
        (s for s in _sessions.list_sessions() or [] if s.get("id") == state.session_id),
        None,
    )
    # Probed before archiving: the row may report differently afterwards.
    state.worker_live = row is None or _sessions.is_live({**row, "archived": False})
    code, output = run_archive(state.session_id)
    if code != 0 and "--force" in output:
        # The branch has landed, so a refusal must not stop the cleanup.
        code, output = run_archive(state.session_id, "--force")
    if code != 0:
        tail = "\n".join(output.strip().splitlines()[-3:])
        raise Stop(
            EXIT_ERROR, f"agent-manager archive {state.session_id} failed\n{tail}"
        )


def phase_stop(state: State) -> None:
    if state.session_id == state.caller:
        state.stopped = "self"
        print("zen-merge: not stopping the calling session", file=sys.stderr)
        return
    if DRY_RUN:
        print(
            f"[dry-run] agent-manager kill {state.session_id} --json",
            file=sys.stderr,
        )
        state.stopped = "(dry-run)"
        return
    if not state.worker_live:
        state.stopped = "already dead"
        return
    code, _ = _sessions.agent_manager("kill", state.session_id, "--json")
    if code != 0:
        print(
            f"zen-merge: agent-manager kill {state.session_id} failed;"
            " the worker process may still be running",
            file=sys.stderr,
        )
        state.stopped = "failed"
        return
    state.stopped = "killed"


WT_DB_PREFIX = "core_wt_"
DATABASE_URL_LINE = re.compile(
    r"^\s*(?:export\s+)?DATABASE_URL\s*=\s*(.*?)\s*$", re.MULTILINE
)


def worktree_database(worktree: str) -> str:
    """The core_wt_* database named by the worktree's own .env, else ""."""
    env = Path(worktree) / ".env"
    if env.is_symlink() or not env.is_file():
        return ""
    try:
        match = DATABASE_URL_LINE.search(env.read_text())
    except (OSError, UnicodeDecodeError):
        return ""
    if match is None:
        return ""
    value = match[1]
    if value[:1] in ("'", '"'):
        url = value[1:].split(value[0], 1)[0]
    else:
        url = value.split(" #", 1)[0].strip()
    name = urlparse(url).path.lstrip("/")
    return name if name.startswith(WT_DB_PREFIX) else ""


def drop_worktree_database(worktree: str) -> None:
    name = worktree_database(worktree)
    if not name:
        return
    try:
        result = mutate(worktree, ["just", "wt-db", "--drop"])
    except OSError as exc:
        print(f"zen-merge: could not drop {name}: {exc}", file=sys.stderr)
        return
    if result.returncode != 0:
        tail = (result.stdout + result.stderr).strip().splitlines()[-3:]
        print(
            f"zen-merge: just wt-db --drop failed for {name}; drop it by hand:\n"
            + "\n".join(tail),
            file=sys.stderr,
        )


def phase_worktree(state: State) -> None:
    if not Path(state.worktree).exists():
        return
    drop_worktree_database(state.worktree)
    result = mutate(state.main, ["git", "worktree", "remove", state.worktree])
    if result.returncode != 0:
        raise Stop(EXIT_ERROR, result.stderr.strip() or "git worktree remove failed")


def delete_branch(main: str, branch: str, base: str) -> None:
    if not branch_exists(main, branch):
        return
    if mutate(main, ["git", "branch", "-d", branch]).returncode == 0:
        return
    if git(main, "merge-base", "--is-ancestor", branch, base).returncode != 0:
        raise Stop(EXIT_ERROR, f"{branch} is not merged into {base}; left in place")
    result = mutate(main, ["git", "branch", "-D", branch])
    if result.returncode != 0:
        raise Stop(
            EXIT_ERROR, result.stderr.strip() or f"git branch -D {branch} failed"
        )


def phase_branch(state: State) -> None:
    delete_branch(state.main, state.branch, state.base)


def is_partial(state: State) -> bool:
    if not state.part:
        return False
    n, m = parse_phase(state.part)
    return n < m


def phase_board(state: State) -> None:
    if not state.task_id:
        state.board = "skipped"
        return
    parts = [state.tag, " ".join(state.shas)] if state.shas else [state.tag]
    if state.part:
        parts.insert(0, f"phase {state.part}")
    if state.first_use:
        parts.append(f"first use: {state.first_use}")
    note = " · ".join(parts)
    verb = "note" if is_partial(state) else "done"
    run = run_board_note if verb == "note" else run_board
    result = run(state.main, state.task_id, note)
    if result.returncode != 0:
        tail = (result.stdout + result.stderr).strip().splitlines()[-5:]
        raise Stop(EXIT_BOARD, f"zen-board {verb} failed:\n" + "\n".join(tail))
    if DRY_RUN:
        state.board = "(dry-run)"
    else:
        state.board = "noted" if verb == "note" else "done"


def propose_followups(state: State) -> str:
    """One proposal for all shortcut follow-ups; returns its id, "" in a dry run."""
    found = run_board_project(state.main, state.task_id)
    if found.returncode != 0:
        raise ValueError(found.stderr.strip() or "zen-board project failed")
    info = json.loads(found.stdout)
    project = info.get("project") if isinstance(info, dict) else None
    if not isinstance(project, str) or not project:
        raise ValueError(f"task #{state.task_id} has no mapped project")
    why = "; ".join(state.followups)
    result = run_board_propose(
        state.main,
        f"Shortcuts left by #{state.task_id}: {len(state.followups)}",
        project,
        state.task_id,
        why if len(why) <= 300 else why[:299] + "…",
    )
    if result.returncode != 0:
        raise ValueError(result.stderr.strip() or "zen-board add failed")
    if DRY_RUN:
        return ""
    added = json.loads(result.stdout)
    ident = added.get("proposal") if isinstance(added, dict) else None
    return f"p{ident}" if isinstance(ident, int) else ""


def phase_propose(state: State) -> None:
    if not state.followups or not state.task_id:
        return
    try:
        state.proposal = propose_followups(state)
    except (OSError, ValueError) as exc:
        print(f"zen-merge: shortcuts not proposed: {exc}", file=sys.stderr)


def run_phase(state: State, name: str, fn: Callable[[], None]) -> None:
    if state.done(name):
        return
    # Last in the dict = the phase --status shows.
    state.phases.pop(name, None)
    state.phases[name] = "started"
    if name != "resolve":
        save_state(state)
    try:
        fn()
    except Stop:
        state.phases[name] = "failed"
        if name != "resolve":
            save_state(state)
        raise
    state.phases[name] = "done"
    save_state(state)


@contextmanager
def repo_lock(state: State) -> Iterator[None]:
    """Hold `zen-lock merge-<repo>`; it goes with this process, however that ends."""
    if DRY_RUN or state.done("branch"):
        yield
        return
    name = "merge-" + re.sub(r"[^A-Za-z0-9._-]", "-", Path(state.main).name)
    ready, held = os.pipe()
    # The holder's command waits for the end of our stdin pipe, which the kernel
    # closes for us even on a kill -9.
    holder = subprocess.Popen(
        [
            *(str(LOCK), name, "--wait", str(REPO_LOCK_WAIT), "--"),
            *("sh", "-c", 'echo held >"/dev/fd/$1"; exec cat', "sh", str(held)),
        ],
        stdin=subprocess.PIPE,
        stdout=subprocess.DEVNULL,
        pass_fds=(held,),
        start_new_session=True,
    )
    os.close(held)
    got = ""
    try:
        with os.fdopen(ready) as pipe:
            got = pipe.readline()
        if not got:
            raise Stop(EXIT_ERROR, f"zen-lock {name} failed (exit {holder.wait()})")
        yield
    finally:
        if not got:
            holder.terminate()
        if holder.stdin is not None:
            holder.stdin.close()
        holder.wait()


def land_branch(state: State) -> None:
    """Rebase, check and merge; once more when base moved during the checks."""
    for last in (False, True):
        run_phase(state, "rebase", lambda: phase_rebase(state))
        run_phase(state, "gate", lambda: phase_gate(state))
        run_phase(state, "checks", lambda: phase_checks(state))
        if (
            DRY_RUN
            or in_base(state)
            or is_ancestor(state.main, state.base, state.branch)
        ):
            break
        if last:
            raise Stop(
                EXIT_NOT_FF,
                f"{state.base} moved again during the second checks; nothing merged",
            )
        print(f"zen-merge: {state.base} moved, checking again", file=sys.stderr)
        for name in ("rebase", "gate", "checks"):
            state.phases.pop(name)
    run_phase(state, "merge", lambda: phase_merge(state))


def land(
    session: str,
    base: str,
    restart: bool = False,
    phase: str = "",
    task: str = "",
    caller: str | None = None,
) -> State:
    if phase:
        parse_phase(phase)
    state = None if restart else load_state(session)
    if state is None:
        state = State(session=session)
    if phase:
        state.part = phase
    if caller is None:
        caller = os.environ.get("AGENT_MANAGER_SESSION_ID", "")
    state.caller = caller
    if not state.done("merge"):
        # The branch may have moved since a failed run, so re-check it.
        for name in ("clean", "rebase", "gate", "checks"):
            state.phases.pop(name, None)
    run_phase(state, "resolve", lambda: phase_resolve(state, base))
    state.task_id, suffix = normalize_task(state.task_id)
    task, task_suffix = normalize_task(task)
    suffix = suffix or task_suffix
    if task and task != state.task_id:
        if state.task_id:
            print(
                f"zen-merge: --task {task} overrides Task: {state.task_id}",
                file=sys.stderr,
            )
        state.task_id = task
    if suffix and not state.part:
        print(
            f"zen-merge: task {state.task_id}-{suffix} has a phase suffix"
            " but no --phase; closing the task",
            file=sys.stderr,
        )
    if not state.done("merge") and not landed_here(state):
        state.was = state.checks = ""
    with repo_lock(state):
        run_phase(state, "clean", lambda: phase_clean(state))
        if not state.done("merge"):
            land_branch(state)
        run_phase(state, "release", lambda: phase_release(state))
        run_phase(state, "archive", lambda: phase_archive(state))
        run_phase(state, "stop", lambda: phase_stop(state))
        run_phase(state, "worktree", lambda: phase_worktree(state))
        run_phase(state, "branch", lambda: phase_branch(state))
    run_phase(state, "board", lambda: phase_board(state))
    run_phase(state, "propose", lambda: phase_propose(state))
    clear_state(state)
    return state


def summary_line(state: State) -> str:
    task = f"#{state.task_id}" if state.task_id else "-"
    used = f" · checks: {state.checks}" if state.checks else ""
    used += f" · first use: {state.first_use}" if state.first_use else ""
    if DRY_RUN:
        return f"{task} · {state.tag} · dry-run, nothing changed{used}"
    board = {
        "skipped": " · board skipped",
        "noted": f" · board noted (phase {state.part})",
    }.get(state.board, "")
    return f"{task} · {state.tag} · cleanup ok{board}{used}"


# --------------------------------------------------------------------------- #
# Runs: what --status lists and who hears about it                             #
# --------------------------------------------------------------------------- #


@dataclass
class Run:
    session: str
    command: str = ""
    started: str = ""
    ended: str = ""
    exit: int = -1
    result: str = ""
    log: str = ""
    pid: int = 0
    caller: str = ""
    wake: bool = False
    leftovers: str = ""
    unsent: str = ""


def run_path(session: str) -> Path:
    path = state_path(session)
    return path.parent / "runs" / path.name


def load_run(path: Path) -> Run | None:
    try:
        raw = json.loads(path.read_text())
    except (OSError, ValueError):
        return None
    if not isinstance(raw, dict):
        return None
    run = Run(session=str(raw.get("session", path.stem)))
    for key, value in raw.items():
        if hasattr(run, str(key)):
            setattr(run, str(key), value)
    return run


def save_run(run: Run) -> None:
    write_json(run_path(run.session), asdict(run))


def claim(session: str) -> int:
    """Lock this session's landing; the lock lives as long as its process."""
    path = run_path(session).with_suffix(".lock")
    path.parent.mkdir(parents=True, exist_ok=True)
    fd = os.open(path, os.O_RDWR | os.O_CREAT, 0o644)
    for _ in range(10):
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            return fd
        except BlockingIOError:
            # --status holds it for an instant while it looks.
            time.sleep(0.05)
    os.close(fd)
    raise Stop(EXIT_ERROR, f"{session} is already landing; see zen-merge --status")


def is_running(path: Path) -> bool:
    try:
        fd = os.open(path.with_suffix(".lock"), os.O_RDWR)
    except FileNotFoundError:
        return False
    try:
        fcntl.flock(fd, fcntl.LOCK_SH | fcntl.LOCK_NB)
    except BlockingIOError:
        return True
    finally:
        os.close(fd)
    return False


def now() -> str:
    return datetime.now().astimezone().isoformat(timespec="seconds")


def branch_position(session: str) -> str:
    """Where a failed landing left the worker's branch, when it moved it."""
    state = load_state(session)
    if state is None or not state.branch or state.done("merge"):
        return ""
    at = git(state.main, "rev-parse", f"refs/heads/{state.branch}").stdout.strip()
    lines: list[str] = []
    old = state.was or state.rebase_from
    if old and at != old:
        lines.append(f"{state.branch} was rebased: now {at}, before {old}")
    unfinished = state.rebase_from and Path(state.worktree).is_dir()
    if unfinished and rebase_dir(state.worktree) is not None:
        lines.append(f"a rebase is unfinished in {state.worktree}; a rerun aborts it")
    return "\n".join(lines)


@dataclass
class Outcome:
    code: int
    text: str
    state: State | None = None


def attempt(
    session: str, base: str, restart: bool, phase: str, task: str, caller: str
) -> Outcome:
    """Land; every way to fail becomes an exit code and a text."""
    try:
        state = land(session, base, restart, phase, task, caller)
        return Outcome(0, summary_line(state), state)
    except Stop as exc:
        code, text = exc.code, str(exc)
    except Exception as exc:
        logger.exception("the landing crashed")
        code, text = EXIT_ERROR, f"crashed: {type(exc).__name__}: {exc}"
    try:
        where = branch_position(session)
    except (Stop, OSError, ValueError) as exc:
        where = f"cannot tell where the branch is: {exc}"
    return Outcome(code, f"{text}\n{where}" if where else text)


def clip(text: str, full: Path) -> str:
    """Cut the middle of a long message: the reason leads, the log's end closes."""
    if len(text) <= MESSAGE_LIMIT:
        return text
    head = MESSAGE_LIMIT // 2
    return f"{text[:head]}\n[cut; all of it: {full}]\n{text[-head:]}"


def find_chief() -> str:
    """The id of the one live session named chief, else ""."""
    rows = [
        s
        for s in _sessions.list_sessions() or []
        if s.get("name") == "chief" and _sessions.is_live(s)
    ]
    return str(rows[0].get("id")) if len(rows) == 1 else ""


def notify(run: Run, outcome: Outcome) -> str:
    """Tell whoever a background landing owes a message; returns what failed."""

    def send(to: str, text: str) -> str:
        if not to:
            return "no session to tell"
        return _sessions.send_message(
            to, clip(text, run_path(run.session)), "zen-merge"
        )[1]

    state = outcome.state
    if state is None:
        saved = load_state(run.session)
        landed = saved is not None and saved.done("merge")
        what = "landed, but its cleanup stopped" if landed else "did NOT land"
        why = send(
            run.caller,
            f"zen-merge {run.session} {what}: exit {outcome.code}\n{outcome.text}\n"
            f"Next: {NEXT_STEP[outcome.code]}\nRerun: {run.command}\nLog: {run.log}",
        )
        return f"caller not told: {why}" if why else ""

    line = outcome.text
    if state.proposal:
        line += f" · proposal {state.proposal}"
    if run.leftovers:
        line += f"\n{run.leftovers}"
    chief = find_chief()
    unsent = send(chief, line)
    if unsent:
        unsent = f"chief not told: {unsent}"
        lead = f"zen-merge {run.session} landed; {unsent}. Pass this on:\n"
        if why := send(run.caller, lead + line):
            unsent += f"; caller not told: {why}"
    elif (
        run.wake
        and run.caller != chief
        and (why := send(run.caller, f"zen-merge {run.session} landed: {line}"))
    ):
        unsent = f"caller not told: {why}"
    return unsent


# --------------------------------------------------------------------------- #
# Background                                                                   #
# --------------------------------------------------------------------------- #

SESSION_ENV = ("AGENT_MANAGER_", "CLAUDE")


def detach(keep: int, log: Path) -> bool:
    """True in a copy with its own session, no terminal and no agent identity;
    False in the caller, once that copy is on its own."""
    sys.stdout.flush()
    sys.stderr.flush()
    log.parent.mkdir(parents=True, exist_ok=True)
    out = os.open(log, os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o644)
    child = os.fork()
    if child:
        os.close(out)
        if os.waitpid(child, 0)[1] != 0:
            raise Stop(EXIT_ERROR, "could not start the background copy")
        return False
    ready = False
    try:
        os.setsid()
        if os.fork():
            os._exit(0)
        null = os.open(os.devnull, os.O_RDONLY)
        for fd, source in ((0, null), (1, out), (2, out)):
            os.dup2(source, fd)
        # A pipe left open here would keep the caller's shell waiting.
        for fd in [int(name) for name in os.listdir("/dev/fd")]:
            if fd > 2 and fd != keep:
                try:
                    os.close(fd)
                except OSError:
                    continue  # the listing's own descriptor
        os.chdir("/")
        for key in list(os.environ):
            if key.startswith(SESSION_ENV) or key in ("TMUX", "TMUX_PANE"):
                del os.environ[key]
        ready = True
    finally:
        if not ready:
            os._exit(1)
    return True


def stop_on_signal(number: int, frame: FrameType | None) -> None:
    raise Stop(EXIT_ERROR, f"stopped by {signal.Signals(number).name}")


def finish(run: Run, outcome: Outcome) -> None:
    run.ended, run.exit, run.result = now(), outcome.code, outcome.text
    save_run(run)


def run_detached(run: Run, land_it: Callable[[], Outcome]) -> None:
    """The background copy's whole life; never returns."""
    code = EXIT_ERROR
    try:
        signal.signal(signal.SIGTERM, stop_on_signal)
        print(f"--- {now()} {run.command}", file=sys.stderr, flush=True)
        run.pid = os.getpid()
        save_run(run)
        outcome = land_it()
        signal.signal(signal.SIGTERM, signal.SIG_IGN)
        print(outcome.text, flush=True)
        run.unsent = "stopped before its message; it may not have been sent"
        finish(run, outcome)
        code = outcome.code
        run.unsent = notify(run, outcome)
        save_run(run)
        if run.unsent:
            print(f"zen-merge: {run.unsent}", file=sys.stderr)
    except BaseException:
        logger.exception("the background copy crashed")
        raise
    finally:
        sys.stdout.flush()
        sys.stderr.flush()
        os._exit(code)


def rerun_command(session: str, base: str, phase: str, task: str, wake: bool) -> str:
    """The command that resumes this landing; saved leftovers need no flag."""
    cmd = ["zen-merge", session, "--base", base]
    for flag, value in (("--phase", phase), ("--task", task)):
        if value:
            cmd += [flag, value]
    return shlex.join([*cmd, "--background", *(["--wake"] if wake else [])])


# --------------------------------------------------------------------------- #
# Status                                                                       #
# --------------------------------------------------------------------------- #


def current_phase(session: str) -> str:
    state = load_state(session)
    if state is None or not state.phases:
        return "starting"
    name, how = list(state.phases.items())[-1]
    return name if how != "done" else "waiting for the repo's lock"


def recent_runs() -> list[tuple[str, Run]]:
    """(result, run), newest first: running, interrupted, or ended in 24 h."""
    since = datetime.now().astimezone() - timedelta(hours=24)
    found: list[tuple[str, Run]] = []
    for path in (state_dir() / "runs").glob("*.json"):
        alive = is_running(path)
        # Read after the look at the lock: a run that ends in between is saved.
        run = load_run(path)
        if run is None:
            print(f"zen-merge: cannot read {path}", file=sys.stderr)
            continue
        if run.ended:
            if datetime.fromisoformat(run.ended) >= since:
                found.append(("landed" if run.exit == 0 else f"exit {run.exit}", run))
        else:
            found.append(("running" if alive else "interrupted", run))
    return sorted(found, key=lambda item: item[1].started, reverse=True)


def print_status(as_json: bool) -> None:
    runs = recent_runs()
    if as_json:
        rows = [{"status": status, **asdict(run)} for status, run in runs]
        print(json.dumps(rows, ensure_ascii=False))
        return
    if not runs:
        print("no landings in the last 24 h")
    for status, run in runs:
        when = datetime.fromisoformat(run.ended or run.started).strftime("%d/%m %H:%M")
        what = run.result.split("\n")[0] or f"at {current_phase(run.session)}"
        print(f"{status:<11}  {when}  {run.session}  {what}")
        if status == "interrupted":
            print(f"{'':<13}resume: {run.command}")
        if run.unsent:
            print(f"{'':<13}{run.unsent}")
        if run.log:
            print(f"{'':<13}log: {run.log}")


# --------------------------------------------------------------------------- #
# CLI                                                                          #
# --------------------------------------------------------------------------- #

app = typer.Typer(add_completion=False, help=__doc__)


def print_failure(session: str, outcome: Outcome, as_json: bool) -> None:
    if as_json:
        print(
            json.dumps(
                {
                    "session": session,
                    "ok": False,
                    "exit": outcome.code,
                    "error": outcome.text,
                }
            )
        )
    print(f"zen-merge: {outcome.text}", file=sys.stderr)
    if not DRY_RUN:
        print(f"  next: {NEXT_STEP[outcome.code]}", file=sys.stderr)


@app.command()
def main(
    session: str = typer.Argument("", help="Worker session id or name."),
    base: str = typer.Option("dev", "--base", help="Branch to land on."),
    dry_run: bool = typer.Option(
        False, "--dry-run", help="Echo mutating commands only."
    ),
    restart: bool = typer.Option(False, "--restart", help="Discard saved state."),
    phase: str = typer.Option(
        "", "--phase", help="Phase N/M of a phased task; only N == M closes it."
    ),
    task: str = typer.Option(
        "", "--task", help="Board task ID; wins over the trailer."
    ),
    background: bool = typer.Option(
        False, "--background", help="Land in a detached copy and return at once."
    ),
    leftovers: str = typer.Option(
        "", "--leftovers", help="File whose text goes to chief with a green landing."
    ),
    wake: bool = typer.Option(
        False, "--wake", help="Message the caller on a green landing too."
    ),
    status: bool = typer.Option(
        False, "--status", help="List landings running or ended in the last 24 h."
    ),
    as_json: bool = typer.Option(False, "--json", help="JSON output."),
) -> None:
    """Land a worker branch; exit 0 landed, 2 gate, 3 rebase or base moved, 4 dirty, 5 release, 6 refused, 7 board, 8 checks, 9 first use."""
    global DRY_RUN
    DRY_RUN = dry_run
    if status:
        print_status(as_json)
        return
    if not session:
        raise typer.BadParameter("name a worker session, or pass --status")
    if (leftovers or wake) and not background:
        raise typer.BadParameter("--leftovers and --wake need --background")
    if background and dry_run:
        raise typer.BadParameter("--dry-run runs in the foreground")

    caller = os.environ.get("AGENT_MANAGER_SESSION_ID", "")

    def land_it() -> Outcome:
        return attempt(session, base, restart, phase, task, caller)

    if dry_run:
        outcome = land_it()
    else:
        try:
            if phase:
                parse_phase(phase)
            extra = Path(leftovers).read_text().strip() if leftovers else ""
            lock = claim(session)
        except (Stop, OSError, ValueError) as exc:
            print_failure(session, Outcome(EXIT_ERROR, str(exc)), as_json)
            raise typer.Exit(EXIT_ERROR) from exc
        before = load_run(run_path(session))
        if not extra and before is not None and before.exit != 0:
            extra = before.leftovers
        run = Run(
            session=session,
            command=rerun_command(session, base, phase, task, wake),
            started=now(),
            log=str(state_file(session, "log" if background else "checks.log")),
            pid=os.getpid(),
            caller=caller,
            wake=wake,
            leftovers=extra,
        )
        save_run(run)
        if background:
            try:
                detached = detach(lock, Path(run.log))
            except (Stop, OSError) as exc:
                finish(run, Outcome(EXIT_ERROR, str(exc)))
                print_failure(session, Outcome(EXIT_ERROR, str(exc)), as_json)
                raise typer.Exit(EXIT_ERROR) from exc
            if detached:
                run_detached(run, land_it)
            os.close(lock)
            if as_json:
                print(
                    json.dumps({"session": session, "background": True, "log": run.log})
                )
            else:
                print(f"landing {session} in the background; log: {run.log}")
            if not caller:
                print(
                    "zen-merge: no calling session to message; see zen-merge --status",
                    file=sys.stderr,
                )
            return
        try:
            outcome = land_it()
            finish(run, outcome)
        finally:
            os.close(lock)

    state = outcome.state
    if state is None:
        print_failure(session, outcome, as_json)
        raise typer.Exit(outcome.code)
    if as_json:
        print(
            json.dumps(
                {
                    "session": session,
                    "ok": True,
                    "task_id": state.task_id,
                    "tag": state.tag,
                    "base": state.base,
                    "branch": state.branch,
                    "cleanup": "dry-run" if dry_run else "ok",
                    "board": state.board,
                    "checks": state.checks,
                    "first_use": state.first_use,
                    "proposal": state.proposal,
                    "stopped": state.stopped,
                    "phase": state.part,
                }
            )
        )
    else:
        print(outcome.text)


if __name__ == "__main__":
    app()
