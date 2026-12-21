#!/usr/bin/env python3
"""Synchronize agent-manager JSON with its last known daemon state."""

from __future__ import annotations

import hashlib
import json
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent
HOME = Path.home()
STAMP = HOME / ".cache/zen/am-sync.json"


def canonical(data: str) -> tuple[str, set[str]]:
    value = json.loads(data)
    if not isinstance(value, dict):
        raise TypeError("expected a JSON object")
    names = set()
    if "presets" in value:
        presets = value["presets"]
        if not isinstance(presets, list) or not all(
            isinstance(preset, dict) and isinstance(preset.get("name"), str)
            for preset in presets
        ):
            raise ValueError("invalid presets list")
        value["presets"] = sorted(presets, key=lambda preset: preset["name"])
        names = {preset["name"] for preset in presets}
    elif isinstance(value.get("groups"), list):
        names = {
            group["name"]
            for group in value["groups"]
            if isinstance(group, dict) and isinstance(group.get("name"), str)
        }
    digest = hashlib.sha256(
        json.dumps(value, sort_keys=True, allow_nan=False).encode()
    ).hexdigest()
    return digest, names


def atomic_write(path: Path, data: str, mode: int) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(
        mode="w", encoding="utf-8", dir=path.parent, delete=False
    ) as temp:
        temp_path = Path(temp.name)
        try:
            temp.write(data)
            temp.close()
            temp_path.chmod(mode)
            temp_path.replace(path)
        finally:
            temp_path.unlink(missing_ok=True)


def daemon_export(groups: bool) -> str:
    if groups:
        data = subprocess.run(
            ["agent-manager", "export", "--groups"],
            check=True,
            capture_output=True,
            text=True,
            encoding="utf-8",
        ).stdout
        return data.replace(str(HOME), "$HOME")
    with tempfile.TemporaryDirectory() as directory:
        target = Path(directory) / "config.json"
        subprocess.run(
            ["agent-manager", "export", "--settings", "--presets", str(target)],
            check=True,
            capture_output=True,
            text=True,
            encoding="utf-8",
        )
        return target.read_text(encoding="utf-8")


def daemon_import(path: Path, data: str, groups: bool) -> None:
    args = ["agent-manager", "import"]
    if groups:
        subprocess.run(
            [*args, "--groups", "-"],
            input=data.replace("$HOME", str(HOME)),
            text=True,
            encoding="utf-8",
            check=True,
            stdout=subprocess.DEVNULL,
        )
    else:
        subprocess.run([*args, str(path)], check=True, stdout=subprocess.DEVNULL)


def skipped(label: str, reason: str) -> None:
    print(
        f"am: NOT synced: {label}\n"
        f"    {reason}\n"
        f"    keep the file: {ROOT}/link import\n"
        f"    keep the app:  {ROOT}/link export --force (overwrites BOTH config.json and the vault groups file)",
        file=sys.stderr,
    )


def sync_entry(
    path: Path, label: str, groups: bool, command: str, previous: dict[str, str] | None
) -> dict[str, str] | None:
    data = daemon_export(groups)
    daemon_hash, _ = canonical(data)
    file_data = None
    if command != "export --force":
        try:
            file_data = path.read_text(encoding="utf-8")
        except FileNotFoundError:
            pass

    if file_data is None:
        if command == "record":
            return previous
        atomic_write(path, data, 0o644)
        print(f"am: exported app changes to {label}, review with git diff")
        return {"file": daemon_hash, "daemon": daemon_hash}

    try:
        file_hash, file_names = canonical(file_data)
    except (ValueError, TypeError) as exc:
        raise ValueError(f"file is not valid JSON ({exc})") from exc
    if command == "record" or file_hash == daemon_hash:
        return {"file": file_hash, "daemon": daemon_hash}

    if previous is None:
        raise ValueError(
            "no sync stamp and file differs from the app; nothing was overwritten"
        )
    file_changed = file_hash != previous["file"]
    daemon_changed = daemon_hash != previous["daemon"]
    if file_changed and daemon_changed:
        raise ValueError(
            "changed both in the file and in the app; nothing was overwritten"
        )
    if file_changed:
        if command == "export":
            raise ValueError("file changed since last sync; nothing was overwritten")
        daemon_import(path, file_data, groups)
        daemon_hash, daemon_names = canonical(daemon_export(groups))
        print(f"am: imported {label} into the daemon")
        extras = daemon_names - file_names
        if extras:
            kind = "groups" if groups else "presets"
            print(
                f"am: extra {kind} in the app: {', '.join(sorted(extras))}; "
                "delete in the app, or the next app change writes them back"
            )
    elif daemon_changed:
        atomic_write(path, data, 0o644)
        file_hash = daemon_hash
        print(f"am: exported app changes to {label}, review with git diff")
    return {"file": file_hash, "daemon": daemon_hash}


def main() -> int:
    args = sys.argv[1:]
    if args not in (["sync"], ["export"], ["export", "--force"], ["record"]):
        print("usage: sync.py sync | export [--force] | record", file=sys.stderr)
        return 1
    try:
        stamps = json.loads(STAMP.read_text(encoding="utf-8"))
    except FileNotFoundError:
        stamps = {}
    except (OSError, ValueError) as exc:
        print(f"am: cannot read sync stamp: {exc}", file=sys.stderr)
        return 3
    if not isinstance(stamps, dict):
        print("am: invalid sync stamp", file=sys.stderr)
        return 3

    entries = [(ROOT / "config.json", "agent-manager/config.json", False)]
    rc = 0
    try:
        settings = json.loads(
            (HOME / ".claude/second-brain.json").read_text(encoding="utf-8")
        )
        if isinstance(settings, dict) and settings.get("vault"):
            vault = Path(settings["vault"]).expanduser()
            if not vault.is_absolute():
                raise ValueError(f"vault path is not absolute: {vault}")
            # An absent vault is never created: it would block a later clone.
            if vault.is_dir():
                path = (vault / "config/agent-manager-groups.json").resolve()
                entries.append((path, str(path), True))
    except FileNotFoundError:
        pass
    except (OSError, ValueError, TypeError) as exc:
        skipped("vault groups", f"cannot read vault settings: {exc}")
        rc = 3

    updated = stamps.copy()
    for path, label, groups in entries:
        key = str(path)
        try:
            previous = stamps.get(key)
            if previous is not None and (
                not isinstance(previous, dict)
                or not all(isinstance(previous.get(k), str) for k in ("file", "daemon"))
            ):
                raise ValueError("invalid sync stamp entry")
            stamp = sync_entry(path, label, groups, " ".join(args), previous)
            if stamp is not None:
                updated[key] = stamp
        except (OSError, ValueError, TypeError, subprocess.CalledProcessError) as exc:
            stderr = getattr(exc, "stderr", None)
            skipped(label, f"{exc}\n{stderr.strip()}" if stderr else str(exc))
            rc = 3
    if updated != stamps:
        try:
            atomic_write(
                STAMP, json.dumps(updated, indent=2, sort_keys=True) + "\n", 0o600
            )
        except OSError as exc:
            print(f"am: cannot write sync stamp: {exc}", file=sys.stderr)
            rc = 3
    return rc


if __name__ == "__main__":
    sys.exit(main())
