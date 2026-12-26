#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Resolve and enforce Nanduti launch routing from agents/routing.json."""

from __future__ import annotations

import argparse
import fcntl
import http.client
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import urllib.request
from collections.abc import Iterator
from contextlib import contextmanager
from datetime import date, datetime
from pathlib import Path

CONFIG = Path(__file__).resolve().parents[1] / "agents/routing.json"
TIERS = ("routine", "normal", "complex")
EFFORT_ORDER = ("low", "medium", "high", "xhigh", "max")
# Approved per model in routing.json: a newer model never inherits these.
PER_MODEL_EFFORTS = {"xhigh", "max"}
ALIASES = {"haiku": "routine", "sonnet": "normal", "opus": "complex"}
MODELS_URL = "https://platform.claude.com/docs/en/models/overview"
# Keyed by availability source; a family outside KNOWN_FAMILIES is reported as new.
MODEL_IDS = {
    "allowlist": re.compile(
        r"(?<![\w.-])claude-(?P<family>[a-z]+)-(?P<major>\d+)-(?P<minor>\d{1,2})(?![\w-])"
    ),
    "codex-cache": re.compile(
        r"(?<![\w.-])gpt-(?P<major>\d+)(?:\.(?P<minor>\d+))?-(?P<family>[a-z]+)(?![\w-])"
    ),
}
KNOWN_FAMILIES = {
    "allowlist": {"haiku", "sonnet", "opus", "fable", "mythos"},
    "codex-cache": {"luna", "sol", "astra", "terra"},
}
MODEL_ERROR = "issue with the selected model"
WARNED: set[str] = set()
SPAWN_HELP = """\
options after the tier:
  --effort <level> --asked "<the user's words>"
      effort for this one run: low, medium or high, and on some models xhigh
      or max; a refused level names what the model offers
  --provider <name>  --model <id>
  --name  --prompt  --saved  --env  --group  --directory <value>
  --worktree  --no-worktree  --json
Write each option and its value as two words.
"""


class RouteError(Exception):
    pass


class MissingCli(RouteError):
    pass


def base_config() -> dict:
    return json.loads(CONFIG.read_text())


def config() -> dict:
    """routing.json with the overlay merged over it."""
    data = base_config()
    for name, extra in load_overlay().items():
        entry = data["providers"].get(name)
        if entry is not None and entry.get("enabled"):
            merge(name, entry, extra)
    return data


def cache_dir() -> Path:
    return Path.home() / ".cache/zen/routing"


def warn(message: str) -> None:
    if message not in WARNED:
        WARNED.add(message)
        print(f"zen-route: {message}", file=sys.stderr)


def parse_id(source: str | None, model: object) -> tuple[str, tuple[int, int]] | None:
    """(family, (major, minor)) of an undated id of that source."""
    pattern = MODEL_IDS.get(source or "")
    match = pattern.fullmatch(model) if pattern and isinstance(model, str) else None
    if match is None:
        return None
    return match["family"], (int(match["major"]), int(match["minor"] or 0))


def read_overlay() -> dict:
    """Raises ValueError when the file exists but is not an overlay."""
    try:
        data = json.loads((cache_dir() / "overlay.json").read_text())
    except FileNotFoundError:
        return {}
    if not isinstance(data, dict) or not all(
        isinstance(extra, dict)
        and all(isinstance(value, dict) for value in extra.values())
        and all(
            isinstance(change, dict)
            and all(
                isinstance(change.get(field), str)
                for field in ("model", "effort", "previous", "state", "at")
            )
            for change in extra.get("tiers", {}).values()
        )
        for extra in data.values()
    ):
        raise ValueError("overlay.json has an unexpected shape")
    return data


def load_overlay() -> dict:
    try:
        return read_overlay()
    except (OSError, ValueError) as error:
        warn(f"overlay ignored: {error}")
        return {}


def merge(name: str, entry: dict, extra: dict) -> None:
    """Only adds allowlist ids and moves a tier up within its family."""
    source = entry.get("availability")
    levels: dict[str, set[str]] = {}
    for model, efforts in entry.get("allowlist", {}).items():
        parsed = parse_id(source, model)
        if parsed:
            levels.setdefault(parsed[0], set()).update(set(efforts) - PER_MODEL_EFFORTS)
    for model, efforts in extra.get("allow", {}).items():
        parsed = parse_id(source, model)
        if (
            source == "allowlist"
            and parsed
            and isinstance(efforts, list)
            and all(isinstance(e, str) for e in efforts)
            and set(efforts) <= levels.get(parsed[0], set())
        ):
            entry["allowlist"].setdefault(model, efforts)
        else:
            warn(f"overlay: ignored allowlist entry {name}/{model}")
    for tier, change in extra.get("tiers", {}).items():
        route = entry["tiers"].get(tier)
        model = change["model"]
        new = parse_id(source, model)
        old = parse_id(source, route["model"]) if route else None
        if (
            not route
            or not new
            or not old
            or new[0] != old[0]
            or (source == "allowlist" and model not in entry["allowlist"])
        ):
            warn(f"overlay: ignored tier entry {name}/{tier}")
        elif new[1] > old[1]:
            entry["tiers"][tier] = {**route, "model": model}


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
    tier: str,
    requested: str | None = None,
    models: list[str] | None = None,
    effort: str | None = None,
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
    if effort:
        route = {**route, "effort": effort}
    models_found = catalog(name, entry)
    if not available(route, models_found):
        offered = sorted(
            models_found.get(route["model"], set()),
            key=lambda level: (
                EFFORT_ORDER.index(level) if level in EFFORT_ORDER else 99,
                level,
            ),
        )
        if offered:
            hint = (
                ""
                if effort
                else "; refresh the catalog or request an approved routing change"
            )
            raise RouteError(
                f"{name}: {route['model']} does not offer effort {route['effort']}; "
                f"it offers {', '.join(offered)}{hint}"
            )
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
        "--effort",
        "--asked",
        "--worktree",
        "--no-worktree",
        "--worktree=false",
        "--json",
    )
    values: dict[str, list[str]] = {flag: [] for flag in valued}
    passthrough: list[str] = []
    requested = None
    pins: list[str] = []
    efforts: list[str] = []
    asked: list[str] = []
    index = 0
    while index < len(args):
        flag = args[index]
        if flag in ("-h", "--help"):
            print(f"usage: zen-route spawn <tier> [options]\n\n{SPAWN_HELP}", end="")
            return 0
        if flag in ("--worktree", "--no-worktree", "--worktree=false", "--json"):
            passthrough.append("--worktree=false" if flag == "--no-worktree" else flag)
            index += 1
        elif flag in (
            *valued,
            "--provider",
            "--model",
            "--effort",
            "--asked",
        ) and index + 1 < len(args):
            value = args[index + 1]
            if value in flags:
                raise RouteError(f"missing value for {flag}")
            if flag == "--provider":
                requested = value
            elif flag == "--model":
                pins.append(value)
            elif flag == "--effort":
                efforts.append(value)
            elif flag == "--asked":
                asked.append(value)
            else:
                values[flag].append(value)
                passthrough += [flag, value]
            index += 2
        else:
            option, joined, _ = flag.partition("=")
            if joined and option in flags:
                raise RouteError(f"write {option} <value> as two words, without =")
            raise RouteError(f"unsupported spawn option or missing value: {flag}")
    if "--worktree" in passthrough and "--worktree=false" in passthrough:
        raise RouteError("--worktree conflicts with --no-worktree / --worktree=false")
    no_code_roles = ("spec-writer", "explorer", "routine", "reviewer")
    if not {"--worktree", "--worktree=false"}.intersection(passthrough) and any(
        role in values["--saved"] or f"role-{role}" in values["--env"]
        for role in no_code_roles
    ):
        passthrough.append("--worktree=false")
    if len(efforts) > 1 or len(asked) > 1:
        raise RouteError("--effort / --asked given more than once")
    words = " ".join(asked[0].split()) if asked else ""
    if efforts and not efforts[0].strip():
        raise RouteError("--effort needs a level, such as high; it got an empty one")
    if efforts and not words:
        raise RouteError('--effort needs --asked "<the user\'s words>"')
    if asked and not efforts:
        raise RouteError("--asked goes with --effort")
    name, entry = provider(requested)
    check_roles(name, entry, values)
    if not pins:
        for line in settle():
            print(f"zen-route: {line}", file=sys.stderr)
    launch = route_args(tier, name, pins, efforts[0] if efforts else None)
    manager = shutil.which("agent-manager")
    if not manager or not is_nanduti(manager):
        raise RouteError("agent-manager must resolve to Nanduti")
    if efforts:
        tier = ALIASES.get(tier, tier)
        session = " ".join(values["--name"]) or "unnamed"
        cache_dir().mkdir(parents=True, exist_ok=True)
        log_event(
            "effort",
            f"{name}/{tier}",
            config()["providers"][name]["tiers"][tier]["effort"],
            efforts[0],
            f'; session {session}; asked: "{words}"',
        )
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


@contextmanager
def overlay_update() -> Iterator[dict]:
    """Locked read-modify-write; written atomically only when changed."""
    cache = cache_dir()
    cache.mkdir(parents=True, exist_ok=True)
    with (cache / "overlay.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        data = read_overlay()
        before = json.dumps(data, sort_keys=True)
        yield data
        if json.dumps(data, sort_keys=True) != before:
            write_atomic(cache / "overlay.json", json.dumps(data, indent=2) + "\n")


def write_atomic(path: Path, text: str) -> None:
    with tempfile.NamedTemporaryFile(
        "w", dir=path.parent, prefix=f".{path.name}.", delete=False
    ) as handle:
        handle.write(text)
    os.replace(handle.name, path)


def now() -> str:
    return datetime.now().astimezone().isoformat(timespec="seconds")


def stuck_line(label: str, previous: str) -> str:
    return f"stuck: session {label} needs a restart on {previous}"


def log_event(event: str, key: str, old: str, new: str, detail: str = "") -> None:
    with (cache_dir() / "overlay.log").open("a") as log:
        log.write(f"{now()} {event} {key} {old} -> {new}{detail}\n")


def source_models(entry: dict) -> dict[str, set[str] | None]:
    """Ids the provider lists, with their efforts where the source says."""
    found: dict[str, set[str] | None] = {}
    if entry.get("availability") == "allowlist":
        request = urllib.request.Request(
            os.environ.get("ZEN_ROUTE_MODELS_URL") or MODELS_URL,
            headers={"User-Agent": "zen-route"},
        )
        with urllib.request.urlopen(request, timeout=10) as response:
            page = response.read().decode("utf-8", "replace")
        pattern = MODEL_IDS["allowlist"]
        found.update((match[0], None) for match in pattern.finditer(page))
    else:
        found.update(codex_catalog())
    if not any(parse_id(entry.get("availability"), model) for model in found):
        raise ValueError("no model ids found")
    return found


def newest(source: str, found: dict, route: dict) -> str | None:
    """The highest id of the route's family above the routed one."""
    current = parse_id(source, route["model"])
    if current is None:
        return None
    higher = [
        (parsed[1], model)
        for model in found
        if (parsed := parse_id(source, model))
        and parsed[0] == current[0]
        and parsed[1] > current[1]
    ]
    return max(higher)[1] if higher else None


def switch(name: str, tier: str, entry: dict, model: str) -> str:
    """Point an effective tier at `model`; returns the previous id."""
    previous = entry["tiers"][tier]["model"]
    effort = entry["tiers"][tier]["effort"]
    with overlay_update() as data:
        extra = data.setdefault(name, {})
        extra.get("skip", {}).pop(model, None)
        if entry.get("availability") == "allowlist" and model not in entry["allowlist"]:
            extra.setdefault("allow", {})[model] = [
                level
                for level in entry["allowlist"][previous]
                if level not in PER_MODEL_EFFORTS
            ]
        extra.setdefault("tiers", {})[tier] = {
            "model": model,
            "effort": effort,
            "previous": previous,
            "state": "pending",
            "at": now(),
        }
        log_event("switch", f"{name}/{tier}", previous, model)
    return previous


def undo(
    data: dict, name: str, tier: str, reason: str, stuck: dict[str, str] | None = None
) -> tuple[str, str]:
    """Drop one overlay switch and remember not to repeat it."""
    extra = data[name]
    change = extra["tiers"].pop(tier)
    model, previous = change["model"], change["previous"]
    base = base_config()["providers"][name]["tiers"][tier]["model"]
    if previous != base:
        extra["tiers"][tier] = {
            "model": previous,
            "effort": change["effort"],
            "previous": base,
            "state": "confirmed",
            "at": now(),
        }
    extra.setdefault("skip", {})[model] = reason
    if stuck:
        records = extra.setdefault("stuck", {})
        before = records.get(model, {})
        records[model] = {
            "previous": previous,
            "sessions": before.get("sessions", {}) | stuck,
            "since": before.get("since", change["at"]),
        }
    if not any(row["model"] == model for row in extra["tiers"].values()):
        extra.get("allow", {}).pop(model, None)
    log_event(
        "revert" if reason == "reverted" else "fallback",
        f"{name}/{tier}",
        model,
        previous,
        "".join(f"; {stuck_line(label, previous)}" for label in (stuck or {}).values()),
    )
    return model, previous


def revert(key: str) -> str:
    name, _, tier = key.partition("/")
    with overlay_update() as data:
        if tier not in data.get(name, {}).get("tiers", {}):
            raise RouteError(f"no overlay switch for {key}")
        model, previous = undo(data, name, tier, "reverted")
    return f"{key} reverted {model} -> {previous}"


def pending() -> list[tuple[str, str, dict]]:
    return [
        (name, tier, change)
        for name, extra in load_overlay().items()
        for tier, change in extra.get("tiers", {}).items()
        if change["state"] == "pending"
    ]


def claude_verdict(
    model: str, since: datetime, sessions: list
) -> tuple[str | None, dict[str, str]]:
    """'failed' or 'confirmed' from the transcripts of sessions on `model`, and
    the rejected sessions as {id: "name (id)"}.

    nanduti exits 0 for a rejected model; only the transcript shows it.
    """
    base = Path(os.environ.get("CLAUDE_CONFIG_DIR") or Path.home() / ".claude")
    verdict = None
    stuck: dict[str, str] = {}
    for session in sessions:
        conversation = session.get("agent_session_id")
        if session.get("model") != model or not conversation:
            continue
        for path in base.glob(f"projects/*/{conversation}.jsonl"):
            try:
                lines = path.read_text(errors="replace").splitlines()
            except OSError:
                continue
            for line in lines:
                if '"assistant"' not in line:
                    continue
                try:
                    row = json.loads(line)
                    if datetime.fromisoformat(row["timestamp"]) < since:
                        continue
                    if row.get("isApiErrorMessage"):
                        text = row["message"]["content"][0]["text"]
                        if MODEL_ERROR in text and f"({model})" in text:
                            key = str(session.get("id"))
                            stuck[key] = f"{session.get('name')} ({key})"
                    elif row["message"]["model"] == model:
                        verdict = "confirmed"
                except (ValueError, KeyError, TypeError, IndexError):
                    continue
    return ("failed" if stuck else verdict), stuck


def nanduti_sessions() -> list | None:
    """None when nanduti did not answer."""
    try:
        result = subprocess.run(
            ["agent-manager", "sessions", "--all", "--json"],
            capture_output=True,
            text=True,
            check=True,
            timeout=20,
        )
        data = json.loads(result.stdout)
        rows = data["sessions"] if isinstance(data, dict) else data
        return [row for row in rows if isinstance(row, dict)]
    except (OSError, subprocess.SubprocessError, ValueError, KeyError, TypeError):
        return None


def settle(usage: bool = False) -> list[str]:
    """Confirm or fall back pending switches; returns one line per fallback."""
    waiting = pending()
    if not waiting:
        return []
    sessions = nanduti_sessions() or []
    runs = telemetry("--by-model").get("current", []) if usage else []
    lines = []
    for name, tier, change in waiting:
        model = change["model"]
        stuck: dict[str, str] = {}
        if name == "claude":
            verdict, stuck = claude_verdict(
                model, datetime.fromisoformat(change["at"]), sessions
            )
        else:
            ran = any(r.get("model") == model and r.get("runs") for r in runs)
            verdict = "confirmed" if ran else None
        if verdict is None:
            continue
        with overlay_update() as data:
            row = data.get(name, {}).get("tiers", {}).get(tier)
            if not row or row["model"] != model or row["state"] != "pending":
                continue
            if verdict == "confirmed":
                row["state"] = "confirmed"
                data[name].get("stuck", {}).pop(model, None)
            else:
                _, previous = undo(data, name, tier, "failed", stuck)
                lines.append(f"{model} failed to run, fell back to {previous}")
                lines += [stuck_line(label, previous) for label in stuck.values()]
    return lines


def pin_lines(model: str, previous: str) -> list[str]:
    """Id pins in settings files that a switch leaves behind; never edited."""
    root = CONFIG.parents[1]
    lines = []
    try:
        settings = json.loads((root / ".claude/settings.json").read_text())
        per_model = settings.get("modelSettings", {})
        if previous in per_model and model not in per_model:
            lines.append(
                f"{model} has no modelSettings entry in .claude/settings.json while "
                f"{previous} has one: it runs with the global autoCompactWindow "
                f"{settings.get('autoCompactWindow')} and no per-model effort."
            )
    except (OSError, ValueError):
        pass
    try:
        agents = json.loads((root / "agents/settings.json").read_text())
        if agents.get("defaultModel") == previous:
            lines.append(f"agents/settings.json still pins {previous} (not edited).")
    except (OSError, ValueError):
        pass
    return lines


def stuck_sessions() -> list[str]:
    """Rejected sessions not yet restarted on another model."""
    records = [
        (name, model, record)
        for name, extra in load_overlay().items()
        for model, record in extra.get("stuck", {}).items()
    ]
    if not records:
        return []
    sessions = nanduti_sessions()
    live = None
    if sessions is not None:
        live = {
            (row.get("id"), row.get("model"))
            for row in sessions
            if not row.get("archived")
        }
    lines = []
    for name, model, record in records:
        labels = dict(record["sessions"])
        # A session can hit the rejected model after the fallback.
        if name == "claude" and sessions and "since" in record:
            since = datetime.fromisoformat(record["since"])
            labels |= claude_verdict(model, since, sessions)[1]
        lines += [
            stuck_line(label, record["previous"])
            for key, label in labels.items()
            if live is None or (key, model) in live
        ]
    return lines


def models(apply: bool) -> dict[str, list[str]]:
    """Compare each enabled provider's source with its routes."""
    report: dict[str, list[str]] = {
        key: []
        for key in ("new", "gone", "unreachable", "switched", "stuck", "skipped")
    }
    extra_lines: list[str] = []
    if apply:
        settle(usage=True)
    data = base_config()
    for name, raw in data["providers"].items():
        source = raw.get("availability")
        if not raw.get("enabled") or source not in MODEL_IDS:
            report["skipped"].append(f"{name}: not enabled")
            continue
        try:
            found = source_models(raw)
        except (OSError, ValueError, http.client.HTTPException) as error:
            report["unreachable"].append(f"unreachable: {name}: {error}")
            continue
        entry = config()["providers"][name]
        routed = {route["model"] for route in entry["tiers"].values()}
        listed = routed | set(entry.get("allowlist", {}))
        report["gone"] += [
            f"gone: {name}: {model} is no longer listed by the source"
            for model in sorted(listed - set(found))
        ]
        known = KNOWN_FAMILIES[source] | {
            parsed[0] for model in listed if (parsed := parse_id(source, model))
        }
        report["new"] += [
            f"new: {name}: {model} is a different family; not applied"
            for model in sorted(found)
            if (parsed := parse_id(source, model)) and parsed[0] not in known
        ]
        for tier, route in entry["tiers"].items():
            key = f"{name}/{tier}"
            model = newest(source, found, route)
            if model is None:
                continue
            efforts = found[model]
            reason = load_overlay().get(name, {}).get("skip", {}).get(model)
            if reason == "failed":
                report["new"].append(
                    f"failed before: {key}: {model} did not run, the tier stays on "
                    f"{route['model']}; retry by hand: zen-route models --apply {key}"
                )
            elif reason:
                report["skipped"].append(f"{key}: {model} was reverted by hand")
            elif efforts is not None and route["effort"] not in efforts:
                report["new"].append(
                    f"new: {key}: {model} does not support effort "
                    f"{route['effort']}; not applied"
                )
            elif apply:
                previous = switch(name, tier, entry, model)
                report["switched"].append(
                    f"switched: {key}: {previous} -> {model}; "
                    f"back: zen-route models --revert {key}"
                )
                entry = config()["providers"][name]
            else:
                report["new"].append(f"new: {key}: {model} (now {route['model']})")
        merged = config()["providers"][name]["tiers"]
        for tier, change in load_overlay().get(name, {}).get("tiers", {}).items():
            route = merged.get(tier)
            if not route or route["model"] != change["model"]:
                continue
            key = f"{name}/{tier}"
            model, previous = change["model"], change["previous"]
            fresh = any(
                line.startswith(f"switched: {key}:") for line in report["switched"]
            )
            if change["state"] == "pending" and not fresh:
                extra_lines.append(
                    f"unconfirmed: {key}: on {model} (was {previous}), no run seen yet; "
                    f"back: zen-route models --revert {key}"
                )
            if name == "claude":
                extra_lines += pin_lines(model, previous)
    report["stuck"] = stuck_sessions()
    report["note"] = [
        *report["stuck"],
        *report["switched"],
        *report["new"],
        *report["gone"],
        *report["unreachable"],
        *dict.fromkeys(extra_lines),
    ]
    return report


def apply_one(key: str) -> str:
    """Hand apply of the newest id for one tier, even one that failed before."""
    name, _, tier = key.partition("/")
    _, entry = provider(name)
    route = entry["tiers"].get(tier)
    if route is None:
        raise RouteError(f"unknown tier {key}; use <provider>/<tier>")
    found = source_models(entry)
    model = newest(entry["availability"], found, route)
    if model is None:
        raise RouteError(f"nothing newer than {route['model']} for {key}")
    efforts = found[model]
    if efforts is not None and route["effort"] not in efforts:
        raise RouteError(f"{model} does not support effort {route['effort']}")
    previous = switch(name, tier, entry, model)
    lines = [
        f"switched: {key}: {previous} -> {model}; back: zen-route models --revert {key}"
    ]
    if name == "claude":
        lines += pin_lines(model, previous)
    return "\n".join(lines)


def fold() -> str:
    """Write the merged overlay into routing.json, then drop the switches."""
    with overlay_update() as data:
        base, merged = base_config(), config()
        text = CONFIG.read_text()
        for name, entry in merged["providers"].items():
            before = base["providers"][name]
            for tier, route in entry.get("tiers", {}).items():
                old = before["tiers"][tier]["model"]
                if route["model"] != old:
                    text, count = re.subn(
                        rf'("{tier}": *\{{"model": *)"{re.escape(old)}"',
                        rf'\g<1>"{route["model"]}"',
                        text,
                    )
                    if count != 1:
                        raise RouteError(f"cannot fold {name}/{tier}; edit by hand")
            for model, efforts in entry.get("allowlist", {}).items():
                if model not in before["allowlist"]:
                    opening = re.search(r'"allowlist": *\{(\n *)', text)
                    count = 0 if opening is None else 1
                    if opening:
                        row = f"{json.dumps(model)}: {json.dumps(efforts)},"
                        end = opening.end()
                        text = f"{text[:end]}{row}{opening[1]}{text[end:]}"
                    if count != 1:
                        raise RouteError(f"cannot fold {name}/{model}; edit by hand")
        if json.loads(text) != merged:
            raise RouteError(
                "fold would not reproduce the merged routing; edit by hand"
            )
        if merged == base:
            return "nothing to fold"
        write_atomic(CONFIG, text)
        for extra in data.values():
            extra.pop("tiers", None)
            extra.pop("allow", None)
    return "folded into agents/routing.json; run the tests and commit"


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
            "models": {**models(apply=False), "overlay": load_overlay()},
        }
        temporary = report.with_suffix(".tmp")
        temporary.write_text(json.dumps(data, indent=2) + "\n")
        temporary.replace(report)
        print(json.dumps(data, indent=2))
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(prog="zen-route", description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    for name in ("resolve", "spawn"):
        sub = commands.add_parser(
            name,
            epilog=SPAWN_HELP if name == "spawn" else None,
            formatter_class=argparse.RawDescriptionHelpFormatter,
        )
        sub.add_argument("tier", choices=(*TIERS, *ALIASES))
        if name == "resolve":
            sub.add_argument("--provider")
            sub.add_argument("--model", action="append")
        else:
            sub.add_argument("args", nargs=argparse.REMAINDER)
    commands.add_parser("review")
    sub = commands.add_parser("models")
    sub.add_argument("--json", action="store_true")
    action = sub.add_mutually_exclusive_group()
    action.add_argument("--apply", metavar="PROVIDER/TIER")
    action.add_argument("--revert", metavar="PROVIDER/TIER")
    action.add_argument("--fold", action="store_true")
    args = parser.parse_args()
    try:
        if args.command == "review":
            return review(date.today(), cache_dir())
        if args.command == "models":
            if args.apply:
                print(apply_one(args.apply))
            elif args.revert:
                print(revert(args.revert))
            elif args.fold:
                print(fold())
            else:
                report = models(apply=True)
                print(
                    json.dumps(report, indent=2)
                    if args.json
                    else "\n".join(report["note"]) or "nothing new"
                )
            return 0
        if args.command == "resolve":
            print(" ".join(route_args(args.tier, args.provider, args.model)))
            return 0
        return spawn(args.tier, args.args)
    except MissingCli as error:
        print(f"zen-route: {error}", file=sys.stderr)
        return 3
    except (
        RouteError,
        OSError,
        ValueError,
        KeyError,
        TypeError,
        http.client.HTTPException,
    ) as error:
        print(f"zen-route: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
