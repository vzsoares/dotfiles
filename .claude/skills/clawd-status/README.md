# clawd-status

A little pixel Clawd that lives in the Claude Code status line. It breathes
when idle, pumps its arms and strides when Claude is working, and waves a gold
`!` when it needs you. Subagents get their own one-row mini clawd.

```
 ▀▀▀▀▀▀▀    dotfiles git:master ✗
▀▀▀▀▀▀▀▀▀   Opus 5 high ctx:23%
 ▀ ▀ ▀ ▀    quota:41% idle
```

## Install

The plugin loads itself. `~/.claude/skills/` is a symlink to `.claude/skills/`
in this repo, and any folder there with a `.claude-plugin/plugin.json` is
picked up as `clawd-status@skills-dir` on the next session — no marketplace, no
install step. That covers the hooks and the subagent rows.

The main status line is the one piece a plugin can't ship (plugin
`settings.json` only supports `agent` and `subagentStatusLine`), so it's wired
into `.claude/settings.json` directly:

```json
"statusLine": {
  "type": "command",
  "command": "\"$HOME/.claude/skills/clawd-status/bin/clawd\" statusline 2>/dev/null || \"$HOME/.claude/skills/clawd-status/scripts/statusline.sh\"",
  "refreshInterval": 1
}
```

The command runs the Rust binary and falls back to the bash script when the
binary is missing. `clawd-status install` writes that for you and
`clawd-status uninstall` puts the old one back (stashed in
`~/.claude/clawd-status-previous-statusline.json`).

## Hiding the character

`clawd-status hide` (or `show` / `toggle`) drops the sprite and collapses the
status line to a single row with every segment on it — the info stays, only
the character goes:

```
dotfiles git:master ✗ Opus 5 ⚡ high ctx:23% quota:41% idle
```

Subagent rows fall back to Claude Code's default rendering. The flag lives in
`~/.claude/clawd-status.json` and applies on the next tick with no restart.
`CLAWD_HIDDEN=1` (or `=0`) in the environment overrides the file for a single
session.

## Rust binary

`bin/clawd` (built from `rs/` by `./link-bin`, gitignored) does what the bash
scripts do, in about a tenth of the CPU: `clawd statusline` replaces
`scripts/statusline.sh`, `clawd state <idle|working|waiting>` replaces
`scripts/state-hook.sh`. The state files, git cache and quota file are the same
ones, so either side can take over mid-session. The bash scripts stay as the
fallback for good; the plugin must work without Rust.

Rollback is deleting `bin/clawd`: every command string falls back to bash at
once, no settings edit. `clawd-status doctor` says whether the binary exists and
is newer than `rs/`.

```
cargo fmt --check && cargo clippy -- -D warnings && cargo test   # in rs/
bash scripts/test_statusline_golden.sh   # CLAWD_IMPL=bash|rust, default both
bash scripts/test_statusline.sh          # quota file, same switch
bash scripts/test_state.sh               # hook, concurrency, fallback
uv run scripts/bench.py clawd            # wall/CPU/RSS, bash vs rust (repo root)
```

## Layout

```
.claude-plugin/plugin.json   manifest
settings.json                subagentStatusLine (plugin-scoped)
hooks/hooks.json             session state tracking
rs/                          Rust crate: statusline + state hook (bin/clawd)
lib/sprite.sh                frames + half-block renderer
lib/state.sh                 shared runtime state
scripts/statusline.sh        main status line (fallback for bin/clawd)
scripts/test_statusline*.sh  golden output and quota file, bash and rust
scripts/test_state.sh        state hook, concurrency, fallback
scripts/subagent.sh          subagent rows
scripts/state-hook.sh        hook handler (fallback for bin/clawd)
bin/clawd-status             preview / frames / hide / install / doctor
skills/clawd/SKILL.md        how to drive and edit it
```

## Cost

The status line runs locally and burns no tokens. With `bin/clawd` a warm tick
forks nothing (a few ms of CPU); a git refresh, at most every 3 s, reads
`.git/HEAD` itself and forks git only for the dirty flag. The bash fallback
costs about 20 ms warm: one bash process plus one `jq` per tick. The
`PostToolUse` hook adds one tiny process per tool call either way.

## Quota file

When Claude Code's input carries `rate_limits`, the status line also writes
`~/.cache/zen/claude-quota.json` (tmp + mv, at most every 10 s): the
`five_hour` and `seven_day` windows, each `used_percentage` and `resets_at`
(epoch seconds), plus `updated_at`. `zen-inbox watch` shows it in the cockpit
header. Without `rate_limits` nothing is written. An EXIT trap removes the temp file
on SIGTERM/SIGHUP; each write also deletes `claude-quota.json.*` temp files
older than 5 min (SIGKILL).
