# zen

One Rust binary for the `zen-*` tools. Each ported tool's command name is a
link to it, so callers see no change: `zen-config get bell.enabled` and
`zen config get bell.enabled` run the same code (dispatch on `argv[0]`, else
on the first argument). Names, flags, output and exit codes match the scripts
they replace.

| Crate | Holds |
| --- | --- |
| `zen-am` | the agent-manager client (`--json` CLI contract) and session transcript parsing (port of `scripts/lib/sessions.py`) |
| `zen-core` | paths, the `zen.json` + `~/.config/zen/config.json` merge (jq `*` rules), the vault path from `~/.claude/second-brain.json`, secrets from `~/.zshrc.local`, output helpers |
| `zen-flowdb` | `zen-flow.db` access: path (`$ZEN_FLOW_DB`, else the vault), a WAL connection with `busy_timeout` that never creates the file, schema checks; the telemetry DDL is shipped for tests only, since the Go writer still owns it |
| `zen-tui` | the cockpit's UI pieces, ahead of the `zen-inbox watch` port: the chief chat input's `[Pasted text #N +L lines]` chips (expanded on send), images saved to `~/.cache/zen/cockpit/` as `[Image #N: <path>]` (clipboard via osascript, wl-paste or xclip, or a dropped path), and a message over the send limit written there and sent as a pointer |
| `zen` | the binary: `zen-config`, `zen-hash`, `zen-bell`, `zen-await`, `zen-report`, `zen-rotate`, `zen-resume-watch`, and `zen telemetry` (built and parity-tested; its `LINKS` entry and the Claude Code hook still point at the Go `zen-telemetry`) |

## Install and rollback

`./link-bin` builds `cargo build --release --locked`, copies the binary to
`~/.cache/zen/bin/zen` (temp + rename) and links every `LINKS` entry of the
form `name:zen:<old script>` to it. Without cargo or a built binary those names
link to the old script. `./link-bin --check` reports a missing binary, or one
older than a file under `zen/`, as drift.

Rollback, all ported tools at once: `ZEN_RUST=0 ./link-bin` (relinks the old
scripts; `ZEN_RUST=0 ./link-bin --check` is then clean). Undo it with a plain
`./link-bin`. The old scripts stay until their 7-day soak ends.

## Tests

```
cd zen
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test                                  # unit tests + parity
cargo test --test parity -- --record        # rewrite this OS's goldens from the old tools
cargo test --test parity -- bell-chief      # only cases whose name contains it
```

The parity runner (`tests/parity/`) runs each `cases/*.json` against the old
script named in the tool's `LINKS` entry and against the binary, each in a
fresh temp root: `HOME`, the XDG dirs and `ZEN_FLOW_DB` inside it, `PATH`
limited to recording stubs (the case's `stubs`, answered by the first rule
whose `match` is in the arguments) plus a short list of real tools, and a
local fake HTTP server (`http` routes, URL in `ZEN_NOTION_API`) for Notion
clients. It compares exit code, stdout, stderr (`compare.stderr`: `exact`,
`nonempty` or `ignore`), the files left under `home/` and `repo/`, the stub
calls and the HTTP requests with `golden/<os>/<case>.json`. A case with `db`
(SQL run on a fresh `home/zen-flow.db` with the telemetry schema) also
compares every table's rows, the short hostname written as `$HOST`. A tool whose
`LINKS` entry is not yet switched (`zen-telemetry`) is tested against the old
path that entry names. With no golden
for this OS (Linux, until recorded there) old and new must match each other.

Deliberate differences from the scripts: `zen-config` needs no `jq`;
`zen-bell --help` strips the `# ` comment markers on macOS too (BSD sed kept
them); `zen-hash` passes picked files to `sha256sum` one per line, so names
with spaces work, and sorts bytewise (`sort` in the C locale). `--help` and usage-error wording of `zen-await`, `zen-report` and `zen-rotate` is its own (argparse/typer text is not reproduced; exit codes match). `zen-resume-watch` keeps its seen/pending state in memory unless `ZEN_RESUME_STATE` is set, and stays quiet on unreadable session JSON instead of printing a Python traceback; SIGINT/SIGTERM end it with exit 0, as the script's trap did (crates/zen/tests/resume_signal.rs). `zen-report` and `zen-rotate` call `zen-lock`, found on `PATH`.
`zen telemetry` runs no DDL: telemetry exits 3 (hook silent) if
`zen-flow.db` is missing or lacks its tables; zen-inbox creates them. Its
redaction `(?i)` folds ASCII only (RE2 also folds U+212A and U+017F). Its JSON
input does not match keys case-insensitively, and the hook writes no row for
a payload with a duplicate key or invalid UTF-8 (Go keeps the last value and
writes U+FFFD).
`ZEN_TELEMETRY_NOW` (RFC 3339) pins the clock in both, for tests.

Bench: `uv run scripts/bench.py run -- ~/.cache/zen/bin/zen config get bell.enabled`.
On macOS each `zen` process pays about 2 ms of wall time to load CoreFoundation. chrono's local time zone pulls it in, through iana-time-zone.
