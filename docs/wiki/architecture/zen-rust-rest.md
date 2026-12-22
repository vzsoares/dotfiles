---
title: The remaining zen tools in Rust
category: architecture
updated: 2026-12-22
related: [release-tooling, agent-rotation, decision-inbox]
---

# The remaining zen tools in Rust

Phase 7 of #1274 ports the last interactive and rare tools into the `zen`
binary as opt-in subcommands: `zen wrapup`, `doc`, `env`, `ytdl`, `pgp`, `cava`
and `cockpit`. Their `zen-*` links still run the scripts until each switch is
approved and has soaked on macOS and Manjaro.

- **Helpers stay external.** Prompts go through `gum`, encryption through `gpg`,
  downloads through `yt-dlp` and `ffmpeg`, conversion through `uvx`, indexing
  through `qmd`, the wrap-up itself through `claude -p`. The binary orchestrates
  them with the scripts' arguments, so stubs on `PATH` record the same calls.
- **`zen-env` uses the aws CLI** where the script used boto3.
- **`zen-wrapup` digests transcripts itself** (the `jq` filter, ported); the
  SessionEnd hook still detaches the run and still skips a `/clear` that
  `zen-rotate` typed (see [[agent-rotation]]).
- **Parity.** `zen/tests/parity/gen/rest.py` writes about 180 cases recorded from
  the scripts; install, rollback and the soak are in `zen/README.md`.

Deleting the scripts, `scripts/telemetry` and `inbox/` waits for the soak.
