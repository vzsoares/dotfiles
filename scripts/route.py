#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Resolve and enforce Nanduti launch routing from agents/routing.json."""

from __future__ import annotations

import argparse
import fcntl
import json
import os
import shutil
import subprocess
import sys
from datetime import date
from pathlib import Path

CONFIG = Path(__file__).resolve().parents[1] / "agents/routing.json"
TIERS = ("routine", "normal", "complex")
ALIASES = {"haiku": "routine", "sonnet": "normal", "opus": "complex"}


class RouteError(Exception):
    pass


class MissingCli(RouteError):
    pass


def config() -> dict:
    return json.loads(CONFIG.read_text())


def provider(name: str | None = None) -> tuple[str, dict]:
    data = config()
    chosen = name or data["default"]
    entry = data["providers"].get(chosen)
    if entry is None:
        known = ", ".join(sorted(data["providers"]))
        raise RouteError(f"unknown provider {chosen!r}; configured: {known}")
    if not entry.get("enabled"):
        raise RouteError(f"provider {chosen} is disabled in agents/routing.json")
    return chosen, entry


def routes() -> dict[str, dict[str, str]]:
    """Every enabled provider's tiers, keyed `provider/tier`."""
    return {
        f"{name}/{tier}": route
        for name, entry in config()["providers"].items()
        if entry.get("enabled")
        for tier, route in entry["tiers"].items()
    }


def codex_catalog() -> dict[str, set[str]]:
    base = Path(os.environ.get("CODEX_HOME") or Path.home() / ".codex")
    try:
        models = json.loads((base / "models_cache.json").read_text())["models"]
        return {
            row["slug"]: {
                level["effort"] for level in row["supported_reasoning_levels"]
            }
            for row in models
        }
    except (OSError, ValueError, KeyError, TypeError):
        return {}


def catalog(name: str, entry: dict) -> dict[str, set[str]]:
    """Models and efforts the provider's installed CLI can run; {} if unknown."""
    if not shutil.which(name):
        return {}
    source = entry.get("availability")
    if source == "codex-cache":
        return codex_catalog()
    if source == "allowlist":
        return {model: set(levels) for model, levels in entry["allowlist"].items()}
    return {}


def available(route: dict[str, str], models: dict[str, set[str]]) -> bool:
    return route["effort"] in models.get(route["model"], set())


def route_args(
    tier: str, requested: str | None = None, models: list[str] | None = None
) -> list[str]:
    name, entry = provider(requested)
    if shutil.which(name) is None:
        raise MissingCli(
            f"{name}: CLI not found on PATH; install it or pass --provider <other>"
        )
    route = entry["tiers"][ALIASES.get(tier, tier)]
    if models:
        if len(models) > 1:
            raise RouteError("--model given more than once")
        if entry.get("availability") != "allowlist":
            raise RouteError(f"--model is not supported on provider {name}")
        # The allowlist is the gate: only ids listed there can be pinned.
        if models[0] not in entry["allowlist"]:
            raise RouteError(f"{name}: {models[0]} is not in the allowlist")
        route = {"model": models[0], "effort": route["effort"]}
    if not available(route, catalog(name, entry)):
        raise RouteError(
            f"{name}: {route['model']} / {route['effort']} unavailable "
            "(is the model in its catalog or allowlist?); "
            "refresh the catalog or request an approved routing change"
        )
    return ["--tool", name, "--model", route["model"], "--effort", route["effort"]]


def check_roles(name: str, entry: dict, values: dict[str, list[str]]) -> None:
    for role in config().get("read_only_roles", []):
        named = role in values["--saved"] or f"role-{role}" in values["--env"]
        if not named:
            continue
        if not entry.get("enforces_roles"):
            raise RouteError(
                f"read-only role {role} cannot be enforced on provider {name}"
            )
        if f"role-{role}" not in values["--env"]:
            raise RouteError(f"read-only role {role} requires --env role-{role}")


def spawn(tier: str, args: list[str]) -> int:
    valued = ("--name", "--prompt", "--saved", "--group", "--directory", "--env")
    flags = (
        *valued,
        "--provider",
        "--model",
        "--worktree",
        "--no-worktree",
        "--worktree=false",
        "--json",
    )
    values: dict[str, list[str]] = {flag: [] for flag in valued}
    passthrough: list[str] = []
    requested = None
    models: list[str] = []
    index = 0
    while index < len(args):
        flag = args[index]
        if flag in ("--worktree", "--no-worktree", "--worktree=false", "--json"):
            passthrough.append("--worktree=false" if flag == "--no-worktree" else flag)
            index += 1
        elif flag in (*valued, "--provider", "--model") and index + 1 < len(args):
            value = args[index + 1]
            if value in flags:
                raise RouteError(f"missing value for {flag}")
            if flag == "--provider":
                requested = value
            elif flag == "--model":
                models.append(value)
            else:
                values[flag].append(value)
                passthrough += [flag, value]
            index += 2
        else:
            raise RouteError(f"unsupported spawn option or missing value: {flag}")
    if "--worktree" in passthrough and "--worktree=false" in passthrough:
        raise RouteError("--worktree conflicts with --no-worktree / --worktree=false")
    no_code_roles = ("spec-writer", "explorer", "routine", "reviewer")
    if not {"--worktree", "--worktree=false"}.intersection(passthrough) and any(
        role in values["--saved"] or f"role-{role}" in values["--env"]
        for role in no_code_roles
    ):
        passthrough.append("--worktree=false")
    name, entry = provider(requested)
    check_roles(name, entry, values)
    launch = route_args(tier, name, models)
    manager = shutil.which("agent-manager")
    if not manager or not is_nanduti(manager):
        raise RouteError("agent-manager must resolve to Nanduti")
    os.execv(manager, [manager, "spawn", *passthrough, *launch])
    return 1


def is_nanduti(manager: str) -> bool:
    """Nanduti off PATH (launchd) is still found in ~/.cargo/bin."""
    candidates = [shutil.which("nanduti"), Path.home() / ".cargo" / "bin" / "nanduti"]
    return any(
        c and os.path.exists(c) and os.path.samefile(manager, c) for c in candidates
    )


def telemetry(*args: str) -> dict:
    try:
        result = subprocess.run(
            ["zen-telemetry", "report", *args, "--json"],
            capture_output=True,
            text=True,
            check=True,
            timeout=60,
        )
        return json.loads(result.stdout)
    except (OSError, subprocess.SubprocessError, ValueError):
        return {}


def review(today: date, cache: Path) -> int:
    year, week, _ = today.isocalendar()
    period = f"{year}-W{week:02}"
    cache.mkdir(parents=True, exist_ok=True)
    report = cache / f"{period}.json"
    with (cache / "review.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        if report.exists():
            print(f"Routing review already recorded for {period}")
            return 10
        configured = routes()
        providers = config()["providers"]
        status = {
            key: available(
                route, catalog(key.split("/")[0], providers[key.split("/")[0]])
            )
            for key, route in configured.items()
        }
        usage = telemetry("--by-model")
        outcomes = telemetry()
        metrics = (
            "runs",
            "messages",
            "input_tokens",
            "output_tokens",
            "cache_read_tokens",
            "cache_write_tokens",
        )
        totals = {}
        for window in ("current", "previous"):
            totals[window] = {
                tier: {
                    metric: sum(
                        row.get(metric, 0)
                        for row in usage.get(window, [])
                        if row.get("model") == route["model"]
                    )
                    for metric in metrics
                }
                for tier, route in configured.items()
            }
        calls = outcomes.get("tools", [])
        failures = sum(
            row.get("calls", 0) * row.get("fail_pct", 0) / 100 for row in calls
        )
        retries = sum(
            row.get("calls", 0) * row.get("retry_pct", 0) / 100 for row in calls
        )
        recommendations = []
        for tier, present in status.items():
            name = tier.split("/")[0]
            if shutil.which(name) is None:
                recommendations.append(
                    f"{tier}: {name} CLI not found on PATH; install it or review an approved comparable route"
                )
            elif not present:
                recommendations.append(
                    f"{tier}: refresh local catalog and review an approved comparable model"
                )
            elif totals["current"][tier]["runs"] == 0:
                recommendations.append(
                    f"{tier}: no recorded runs; retain tier pending usage and outcome evidence"
                )
            else:
                current = totals["current"][tier]
                previous = totals["previous"][tier]
                if current["runs"] >= 3 and previous["runs"] >= 3:
                    current_tokens = current["input_tokens"] + current["output_tokens"]
                    previous_tokens = (
                        previous["input_tokens"] + previous["output_tokens"]
                    )
                    if (
                        current_tokens * previous["runs"] * 4
                        > previous_tokens * current["runs"] * 5
                    ):
                        recommendations.append(
                            f"{tier}: tokens per run rose over 25%; check context size and comparable task outcomes"
                        )
        if not usage:
            recommendations.append(
                "Model usage unavailable; collect existing local telemetry before changing tiers"
            )
        if not outcomes:
            recommendations.append(
                "Tool outcome evidence unavailable; retain current routing"
            )
        if failures or retries:
            recommendations.append(
                "Inspect recurring failed/retried steps before proposing higher effort"
            )
        recommendations.append(
            "Retain existing budgets and provider policy until comparable task outcomes justify a change"
        )
        data = {
            "week": period,
            "availability": status,
            "usage": totals,
            "outcomes": {
                "tool_calls": sum(row.get("calls", 0) for row in calls),
                "estimated_failures": round(failures),
                "estimated_retries": round(retries),
            },
            "evidence_limits": [
                "Local cached availability is not a live entitlement probe.",
                "An allowlist provider (claude) only reports configured policy.",
                "Missing model rows may reflect incomplete telemetry; tool failures are aggregate, not model-specific task success.",
            ],
            "recommendations": recommendations,
        }
        temporary = report.with_suffix(".tmp")
        temporary.write_text(json.dumps(data, indent=2) + "\n")
        temporary.replace(report)
        print(json.dumps(data, indent=2))
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    for name in ("resolve", "spawn"):
        sub = commands.add_parser(name)
        sub.add_argument("tier", choices=(*TIERS, *ALIASES))
        if name == "resolve":
            sub.add_argument("--provider")
            sub.add_argument("--model", action="append")
        else:
            sub.add_argument("args", nargs=argparse.REMAINDER)
    commands.add_parser("review")
    args = parser.parse_args()
    try:
        if args.command == "review":
            return review(date.today(), Path.home() / ".cache/zen/routing")
        if args.command == "resolve":
            print(" ".join(route_args(args.tier, args.provider, args.model)))
            return 0
        return spawn(args.tier, args.args)
    except MissingCli as error:
        print(f"zen-route: {error}", file=sys.stderr)
        return 3
    except (RouteError, OSError, ValueError, KeyError, TypeError) as error:
        print(f"zen-route: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
