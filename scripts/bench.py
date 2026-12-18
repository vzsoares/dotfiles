#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Wall, CPU and RSS of a command, p50/p95, via wait4 rusage.

  bench.py run [-n 30] [--stdin FILE] [--cwd DIR] [--env K=V]... -- CMD...
  bench.py clawd [--bin PATH] [-n 40] [--json]

`run` measures any command. `clawd` compares the clawd-status bash scripts with
bin/clawd (warm status-line tick, git refresh, state hook) and models CPU per
hour at 7 live sessions. Measure at low load: every cost grows 3-4x past load 100.
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from collections.abc import Callable, Sequence
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PLUGIN = ROOT / ".claude/skills/clawd-status"

# Rates behind "CPU per hour": one status line a second per session, a git
# refresh on every third tick (3 s cache), up to 482 tool calls an hour.
SESSIONS = 7
REFRESH_SHARE = 1 / 3
HOOKS_PER_HOUR = 482


@dataclass(frozen=True)
class Sample:
    wall_ms: float
    cpu_ms: float
    rss_mb: float


def run_once(
    cmd: Sequence[str],
    *,
    env: dict[str, str] | None,
    stdin_path: Path | None,
    cwd: Path | None,
) -> Sample:
    stdin_file = open(stdin_path, "rb") if stdin_path else None  # noqa: SIM115
    try:
        t0 = time.perf_counter()
        proc = subprocess.Popen(
            list(cmd),
            stdin=stdin_file or subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            env=env,
            cwd=cwd,
        )
        _, _, ru = os.wait4(proc.pid, 0)
        wall = time.perf_counter() - t0
    finally:
        if stdin_file:
            stdin_file.close()
    # ru_maxrss is bytes on macOS, KiB on Linux.
    rss = ru.ru_maxrss / (1024 * 1024 if sys.platform == "darwin" else 1024)
    return Sample(wall * 1000, (ru.ru_utime + ru.ru_stime) * 1000, rss)


def measure(
    cmd: Sequence[str],
    *,
    runs: int,
    warmup: int = 3,
    env: dict[str, str] | None = None,
    stdin_path: Path | None = None,
    cwd: Path | None = None,
    prepare: Callable[[], None] | None = None,
) -> list[Sample]:
    out: list[Sample] = []
    for i in range(warmup + runs):
        if prepare:
            prepare()
        s = run_once(cmd, env=env, stdin_path=stdin_path, cwd=cwd)
        if i >= warmup:
            out.append(s)
    return out


def pct(values: Sequence[float], q: float) -> float:
    ordered = sorted(values)
    return ordered[min(len(ordered) - 1, round(q * (len(ordered) - 1)))]


def summarize(samples: Sequence[Sample]) -> dict[str, float]:
    out: dict[str, float] = {}
    for field in ("wall_ms", "cpu_ms", "rss_mb"):
        vals = [getattr(s, field) for s in samples]
        out[f"{field}_p50"] = statistics.median(vals)
        out[f"{field}_p95"] = pct(vals, 0.95)
    return out


def row(name: str, s: dict[str, float]) -> str:
    return (
        f"| {name} | {s['wall_ms_p50']:.1f} / {s['wall_ms_p95']:.1f}"
        f" | {s['cpu_ms_p50']:.1f} / {s['cpu_ms_p95']:.1f}"
        f" | {s['rss_mb_p50']:.1f} / {s['rss_mb_p95']:.1f} |"
    )


HEADER = (
    "| case | wall ms p50 / p95 | CPU ms p50 / p95 | RSS MB p50 / p95 |\n"
    "| --- | --- | --- | --- |"
)


def cmd_run(args: argparse.Namespace) -> int:
    env = dict(os.environ)
    for kv in args.env:
        k, _, v = kv.partition("=")
        env[k] = v
    samples = measure(
        args.cmd,
        runs=args.n,
        env=env,
        stdin_path=args.stdin,
        cwd=args.cwd,
    )
    print(HEADER)
    print(row(" ".join(args.cmd)[:60], summarize(samples)))
    return 0


def cpu_per_hour(warm_ms: float, refresh_ms: float, hook_ms: float) -> float:
    tick = (1 - REFRESH_SHARE) * warm_ms + REFRESH_SHARE * refresh_ms
    return (SESSIONS * 3600 * tick + HOOKS_PER_HOUR * hook_ms) / 1000


def cmd_clawd(args: argparse.Namespace) -> int:
    binary = args.bin or PLUGIN / "bin/clawd"
    if not os.access(binary, os.X_OK):
        print(f"no binary at {binary} (run ./link-bin)", file=sys.stderr)
        return 1
    tmp = Path(tempfile.mkdtemp(prefix="clawd-bench-"))
    try:
        return _clawd(args, binary, tmp)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def _clawd(args: argparse.Namespace, binary: Path, tmp: Path) -> int:
    repo = tmp / "repo"
    repo.mkdir()
    git = ["git", "-C", str(repo), "-c", "user.name=t", "-c", "user.email=t@t"]
    subprocess.run([*git, "init", "-q", "-b", "main"], check=True)
    subprocess.run([*git, "commit", "-q", "--allow-empty", "-m", "i"], check=True)

    home, run = tmp / "home", tmp / "run"
    home.mkdir()
    state_dir = run / "clawd-status"
    state_dir.mkdir(parents=True)
    env = {
        **os.environ,
        "HOME": str(home),
        "XDG_RUNTIME_DIR": str(run),
        "CLAWD_HIDDEN": "0",
        "COLUMNS": "100",
    }
    (state_dir / "bench.state").write_text("working")
    status_in = tmp / "status.json"
    status_in.write_text(
        json.dumps(
            {
                "cwd": str(repo),
                "session_id": "bench",
                "model": {"display_name": "Opus 5.5"},
                "context_window": {"used_percentage": 37.9},
                "effort": {"level": "high"},
                "rate_limits": {"five_hour": {"used_percentage": 12.4, "resets_at": 1}},
            }
        )
    )
    hook_in = tmp / "hook.json"
    hook_in.write_text('{"session_id":"bench","hook_event_name":"PostToolUse"}')

    quota = home / ".cache/zen/claude-quota.json"

    def caches() -> list[Path]:
        return list(state_dir.glob("git-*"))

    def warm() -> None:
        # A "working" state older than 180 s decays to idle.
        (state_dir / "bench.state").touch()
        for p in [*caches(), quota]:
            if p.exists():
                p.touch()

    def refresh() -> None:
        (state_dir / "bench.state").touch()
        for p in caches():
            p.unlink()
        if quota.exists():
            quota.touch()

    impls = {
        "bash": (
            ["bash", str(PLUGIN / "scripts/statusline.sh")],
            ["bash", str(PLUGIN / "scripts/state-hook.sh"), "working"],
        ),
        "rust": ([str(binary), "statusline"], [str(binary), "state", "working"]),
    }
    results: dict[str, dict[str, dict[str, float]]] = {}
    for name, (status_cmd, hook_cmd) in impls.items():
        # One run first so the git cache, tick and quota files exist.
        run_once(status_cmd, env=env, stdin_path=status_in, cwd=repo)
        results[name] = {
            "warm tick": summarize(
                measure(
                    status_cmd,
                    runs=args.n,
                    env=env,
                    stdin_path=status_in,
                    cwd=repo,
                    prepare=warm,
                )
            ),
            "git refresh": summarize(
                measure(
                    status_cmd,
                    runs=args.n,
                    env=env,
                    stdin_path=status_in,
                    cwd=repo,
                    prepare=refresh,
                )
            ),
            "state hook": summarize(
                measure(hook_cmd, runs=args.n, env=env, stdin_path=hook_in, cwd=repo)
            ),
        }

    per_hour = {
        name: cpu_per_hour(
            r["warm tick"]["cpu_ms_p50"],
            r["git refresh"]["cpu_ms_p50"],
            r["state hook"]["cpu_ms_p50"],
        )
        for name, r in results.items()
    }
    if args.json:
        print(json.dumps({"results": results, "cpu_s_per_hour": per_hour}, indent=2))
        return 0
    print(
        f"load average {', '.join(f'{x:.1f}' for x in os.getloadavg())}, {args.n} runs each\n"
    )
    print(HEADER)
    for name, r in results.items():
        for case, s in r.items():
            print(row(f"{name}: {case}", s))
    print(
        f"\nCPU per hour at {SESSIONS} sessions "
        f"(1 tick/s each, {REFRESH_SHARE:.0%} refreshes, {HOOKS_PER_HOUR} hooks/h, "
        "p50 CPU; the 10 s quota write is not modelled):"
    )
    for name, v in per_hour.items():
        print(f"  {name}: {v:.0f} CPU-s/h")
    return 0


def main(argv: Sequence[str] | None = None) -> int:
    ap = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    sub = ap.add_subparsers(dest="cmd_name", required=True)

    r = sub.add_parser("run", help="measure one command")
    r.add_argument("-n", type=int, default=30)
    r.add_argument("--stdin", type=Path)
    r.add_argument("--cwd", type=Path)
    r.add_argument("--env", action="append", default=[], metavar="K=V")
    r.add_argument("cmd", nargs="+")
    r.set_defaults(func=cmd_run)

    c = sub.add_parser("clawd", help="clawd-status bash vs rust")
    c.add_argument("--bin", type=Path)
    c.add_argument("-n", type=int, default=40)
    c.add_argument("--json", action="store_true")
    c.set_defaults(func=cmd_clawd)

    args = ap.parse_args(argv)
    return args.func(args)


if __name__ == "__main__":
    sys.exit(main())
