# zen

One Rust binary for the `zen-*` tools. Each ported tool's command name is a
link to it, so callers see no change: `zen-config get bell.enabled` and
`zen config get bell.enabled` run the same code (dispatch on `argv[0]`, else
on the first argument). Names, flags, output and exit codes match the scripts
they replace.

| Crate | Holds |
| --- | --- |
| `zen-git` | Git CLI, captured process output, gum prompts and JSON state for commit, merge and release |
| `zen-am` | the agent-manager client (`--json` CLI contract) and session transcript parsing (port of `scripts/lib/sessions.py`) |
| `zen-notion` | Notion over blocking ureq + rustls (token from `NOTION_TOKEN` or `~/.zshrc.local`), the vault's board config and the task model |
| `zen-core` | the Python tools' option grammar, paths, the `zen.json` + `~/.config/zen/config.json` merge (jq `*` rules), the vault path from `~/.claude/second-brain.json`, secrets from `~/.zshrc.local`, output helpers |
| `zen-inbox` | the decision inbox: its store, deliveries and command line, and the `Client` trait for what it runs outside itself |
| `zen-flowdb` | `zen-flow.db` access: path (`$ZEN_FLOW_DB`, else the vault), a WAL connection with `busy_timeout` that never creates the file, schema checks, and the inbox schema as one SQL file per version (`src/inbox/`), which zen-inbox runs and tests seed from; the telemetry DDL is shipped for tests only, since the Go writer still owns it |
| `zen-tui` | the cockpit, `zen inbox watch` (see below), with the text boxes' paste chips, the clipboard read (osascript, wl-paste or xclip) and the cleanup at start |
| `zen` | the binary: `zen-config`, `zen-hash`, `zen-bell`, `zen-await`, `zen-report`, `zen-rotate`, `zen-resume-watch`, `zen wrapup`, `doc`, `env`, `ytdl`, `pgp`, `cava` and `cockpit` (opt-in, see "The rest"), the agent-called CLIs `zen board`, `gate`, `lock`, `chief`, `role`, `am-prune` and `sweep` (built and parity-tested, not switched, see below), and `zen telemetry` (built and parity-tested; its `LINKS` entry and the Claude Code hook still point at the Go `zen-telemetry`), and `zen inbox` (every subcommand, watch included; `zen-inbox` links to it, with the Go launcher `inbox/zen-inbox` as the fallback) |

`zen merge` is behind `scripts/merge.py`: no first-use check (exit 9), no `first_use`
output and no `archive --force` retry. Port them before linking `zen-merge`.

## Install and rollback

`./link-bin` builds `cargo build --release --locked`, copies the binary to
`~/.cache/zen/bin/zen` (temp + rename) and links every `LINKS` entry of the
form `name:zen:<old script>` to it. Without cargo or a built binary those names
link to the old script. `./link-bin --check` reports a missing binary, or one
older than a file under `zen/`, as drift.

Rollback, all ported tools at once: `ZEN_RUST=0 ./link-bin` (relinks the old
scripts; `ZEN_RUST=0 ./link-bin --check` is then clean). Undo it with a plain
`./link-bin`. The old scripts stay until their 7-day soak ends; `inbox/` stays
only until the checks of its switch pass.

## Built but not switched

`zen board`, `gate`, `lock`, `chief`, `role`, `am-prune` and `sweep` run from
the binary only when asked for by name; their commands still link to the
scripts. To switch one, replace its `LINKS` line in `link-bin` with the
`zen:` form in the comment above it and rerun `./link-bin`. `zen-role` also
needs `agent-manager/shim/claude` to run `zen-role launch` instead of
`scripts/role.py launch`.

Differences from the scripts, besides help and usage-error wording:

- `zen-board`: TLS trusts the bundled web roots, not the system store.
  `ZEN_NOTION_API` (loopback only) and `ZEN_BOARD_NOW` override the API host and
  the clock, in both, for tests. It still creates its own `task_proposals`
  table, as board.py does.
- `zen-lock`: the command is executed directly, so a shell builtin or function
  is "command not found". Lock, ticket and stats files are shared with lock.sh,
  so both can run at once. `ZEN_BIN=<zen> bash scripts/test_lock.sh` runs its
  tests against the binary.
- `zen-role`: run-set files are written 0600, as before.

## Git workflow

Build from `zen/` with `cargo build --release --locked`. Try
`target/release/zen commit --help`, `target/release/zen merge --help` or
`target/release/zen release --help`. These subcommands operate on the
current checkout. Merge uses the installed `zen-board` and `zen-release`
commands. Full releases call `zen-inbox approval check` for dry runs and
`use` for real approvals. Git pushes run the configured hooks.

Run the Git fixtures from `zen/` with a built binary and Go available.

```sh
uv run tests/parity/gen/git_tools.py target/release/zen
ZEN_BIN=$PWD/target/release/zen uv run tests/parity/gen/test_git_flow.py
```

The first command compares temporary argv[0] links against Python goldens
in `tests/parity/golden/git/`. Use `--record` in place of the binary path to
regenerate from Python. Git dates and identities are fixed. The runner
normalizes temp paths, board command location, setup timestamps, Git version,
and JSON object order. The second command uses a scratch database initialized
by Go, each inbox CLI, the real global hook and local bare remotes only.

Keep the three Python LINKS until each switch is approved. From the main
dotfiles checkout, change just the approved entry in `link-bin` to its
corresponding line below and run `./link-bin && ./link-bin --check`.

```text
"zen-commit:zen:scripts/commit.py"
"zen-merge:zen:scripts/merge.py"
"zen-release:zen:scripts/release.py"
```

To roll back one, remove the middle `zen:` and repeat the link and check.
For all tools run `ZEN_RUST=0 ./link-bin && ZEN_RUST=0 ./link-bin --check`.
Keep the Python scripts for at least seven days on both machines after
each switch. Resume release with `zen-release --resume`, merge with
`zen-merge SESSION`. Never run both implementations on the same job at once.

Help and usage errors are shorter. Commit passes literal paths to Git.
Release uses curl for PyPI availability, edits root package versions by JSON
key, and skips tag fetch, config writes and conflict resolution in dry runs.
It refuses detached dev releases. When a merge is interrupted it checks
the current leg against the saved branch chain and continues through the
remaining legs. It stops on failed checkout, version or changelog commit,
or tag creation. A failed uv build prevents publication. Optional publish
failures can still leave a successful overall exit, so check the summary.

## The rest

`zen wrapup`, `doc`, `env`, `ytdl`, `pgp`, `cava` and `cockpit` are built and
parity-tested; their `LINKS` entries still name the scripts (`wrapup.sh`,
`doc.sh`, `env-build.py`, `ytdl.py`, `pgp.py`, `cava.sh`, `cockpit.sh`). They
keep the interactive tools on their helpers: `gum` for prompts, `gpg`,
`yt-dlp`, `ffmpeg`/`ffprobe`, `curl`, `uvx` (markitdown, docling), `qmd` and
`claude -p`, each looked up on `PATH` as before.

- `zen-env` reads SSM through the `aws` CLI (`aws ssm get-parameter
  --with-decryption --output json`, one call per candidate path) instead of
  boto3. `--profile` and `--region` are passed through. A missing aws CLI, no
  credentials and other AWS errors end with exit 1 before anything is written.
  Its parity cases stop short of AWS (the old tool needs boto3, which a stub
  cannot answer); `crates/zen/tests/env_ssm.rs` covers the SSM paths with a stub
  `aws`.
- `zen-wrapup` digests transcripts natively instead of through `jq`. Like jq,
  a malformed line skips that line, and the exit code is that of the last line
  read. `hook` starts the detached run through `nohup` on its own binary.
  `ZEN_BIN=<zen> bash scripts/test_wrapup.sh` and `test_doc.sh` run their tests
  against the binary.
- `zen-doc` writes a converted file once, after the converter finishes; a
  failed conversion leaves no `<name>.md.body` file behind. It expands a `~`
  in the vault path and fails on a config without `vault`, where the script
  used the literal text.
- `zen-cava --help` prints the stripped header on both OSes (BSD sed kept the
  `# `); its macOS golden is not compared.
- `zen-ytdl`, `zen-env` and `zen-pgp` take the options of the typer scripts;
  usage errors and `--help` use click-style text, exit 2 as before. A prompt
  aborted with Esc exits as before (`Aborted!`, 1; zen-pgp 130).
- `zen-cockpit` runs `zen-inbox watch` from `PATH`.

Switch and roll back one tool at a time like the git commands above: change its
`LINKS` line to the `name:zen:<script>` form, run `./link-bin && ./link-bin
--check`, and drop the `zen:` to go back. The scripts stay for the seven-day
soak on both machines; deleting them, `scripts/telemetry` and the
Python/Go build steps of `link-bin` is a separate commit after it.

## The cockpit

`zen-inbox watch` runs the Rust cockpit. Start it by that name, not as
`zen inbox watch`: nanduti unlocks prod asks only for a process named
`zen-inbox`. A Go panel still open next to it is safe: both take their claims in
the db, so nothing is sent twice. Screens and keys are the Go panel's. What
differs:

- **Events, no poll.** A write to `zen-flow.db-wal` (kqueue or inotify), a line
  of `agent-manager __watch` (nanduti's event stream) or a deadline wakes it.
  Constant writes cost one read every 2 s. Without the stream it polls
  `sessions --json` every 30 s; every 30 s it also rereads the db for the ages.
  Only the WAL file is watched, because closing a handle on the db file itself
  would drop sqlite's locks.
- **Text boxes.** Pasting files, screenshots and text works as `inbox/README.md`
  says under "Pasting files and screenshots into a text box". Differences: a
  saved answer or note reopens with its chips (removing one there leaves the
  copy to the 14-day prune), and previews name the file, not its path; a paste over 800 bytes or 3 lines goes in as a `[Pasted text #N
  +L lines]` chip, expanded on send, and a chat or note reply over the send
  limit goes as a pointer to a file in `~/.cache/zen/cockpit/`, `[Attached: …]`
  lines included (the Go panel refuses it).
- **Erasing a saved answer.** Emptying the free-text box and pressing esc drops
  the draft (the Go panel brings the old text back). An unedited box changes
  nothing.
- **Box footers.** A box that takes files names `ctrl+v paste`. The chief box
  says `esc back` while it holds something. The free-text box says `ctrl+d next`:
  it drafts the answer, and Send on the review sends it. A free answer too long
  to save leaves on a second esc, unsaved.
- **Unsent text.** A message to chief stays with the task it was typed on, a
  reply with its note, a review note with its session, and each is shown only
  there. Esc on a review note keeps it, the cursor rests on `Send with note` and
  the review says it was not sent. A talk note takes a second esc to be left
  out. A box whose question closed or note was deleted stays and says so. q and
  ctrl+c ask once while something typed is unsent; q and esc on the list also
  ask once while confirmed picks are not sent.
- **Review all and help.** `o` there opens only the marked question's pictures.
  `?` on a question too tall for the pane scrolls to the help.
- **No recommendation.** No option is marked and Enter does nothing until an
  arrow or a letter picks (the Go panel starts on the first option).
- **After a copied command.** Any key but `y` only closes "Did you run it?"
  (the Go panel also lets it act on the question, so enter answers it).
- **Leaving after a confirmed Approve or Done.** It stays picked, in memory
  only, until the panel quits; `n` on its confirm drops it.
- **After a send.** A thread's round ends on its thread (from the list's thread
  header, on the list). A session's round stays on the session while it has an
  open ask, a skipped one included. An answer too long for its message says the
  agent reads the rest with `zen-inbox show`, and the message names the id (the
  Go build writes `<id>`).
- **Keys named.** A failed talk popup offers `c` only where `c` opens the chief
  box, and Delivery shows `r` and `R` only on an entry that can be resent.
- **Cleanup at start.** Paste drafts older than 14 days go. In the user's own
  panel, so do a `~/.cache/zen/proof/<task>/` folder where nothing changed for
  14 days, unless the board lists the task as open, and every copy past the
  newest 5 of each database in `~/.cache/zen/backups/` (names
  `zen-flow[-tag]`, `nanduti`, `nanduti-state`, `core-local`, `core-wt-<n>`
  with a `YYYYMMDD[-HHMM]` stamp). A link, an unknown name or a board that
  cannot be read (`zen-board check --json`) removes nothing. Each removal is a
  line in `~/.cache/zen/cleanup.log`.
- **Resize.** Text wraps down to 10 columns, scrolled text keeps its place, and
  a box takes the rows the screen has.
- **Markdown.** Code blocks have one colour (no token colours), wrapped list
  items hang under their text, tables are as wide as their content, and lines do
  not break at hyphens.

- **Pictures.** `▣ n` and `o` work as in the Go panel; notes are not named by
  their id. Rust also marks a task's grouped row and the questions of the
  session and Review all screens, and `o` works in Review all.
- **First-use fixes, Rust only.** The cursor starts on the recommended option;
  review warns before an answer is held; `esc` closes the help first; leaving a
  reply opened with `f` returns to its row; after a send the `sent` line stays,
  and the panel moves on only once that session has nothing open; a thread
  opened again loads; note ids, agents' tmux names and environment variable
  names are not shown; `?` on any screen scrolls to its help;
  "drafted" leaves out skips; the send-with-note prompt counts held answers; a
  locked Approve or Done says why.

`crates/zen-tui/testdata/record.sh` records the Go panel's frames for
`scenarios.json` (text and colours); a test replays the same keys on the same db
and compares every cell. A step that differs on purpose is kept in
`testdata/frames-rust/`; `ZEN_FRAMES_WRITE=1` rewrites those, so read the diff.
`ZEN_FRAME=<case>` limits the compare to one case.

## Tests

```
cd zen
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test                                  # unit tests + parity
cargo test --test parity -- --record        # rewrite this OS's goldens from the old tools
cargo test --test parity -- bell-chief      # only cases whose name contains it
cargo test --test parity -- --shard 0/6     # one of 6 slices; run 0/6 to 5/6 side by side
```

The parity runner (`tests/parity/`) runs each `cases/*.json` against the old
script named in the tool's `LINKS` entry and against the binary, each in a
fresh temp root: `HOME`, the XDG dirs and `ZEN_FLOW_DB` inside it, `PATH`
limited to recording stubs (the case's `stubs`, answered by the first rule
whose `match` is in the arguments) plus a short list of real tools, and a
local fake HTTP server (`http` routes, URL in `ZEN_NOTION_API`; a route may
narrow to a body substring with `match` and retire with `once`) for Notion
clients. A case may add `real` tools, `sqlite` databases and a `setup` shell
script. It compares exit code, stdout, stderr (`compare.stderr`: `exact`,
`nonempty` or `ignore`), the files left under `home/` and `repo/`, the stub
calls and the HTTP requests with `golden/<os>/<case>.json`; `compare.stdout`
takes the same modes; `compare.dates` and `compare.stamps` mask dates and
`HH:MM` log stamps. A case with `db`
(SQL run on a fresh `home/zen-flow.db` with the telemetry schema, plus
zen-inbox's current schema with `"schema": "inbox"`) also
compares every table's rows, the short hostname written as `$HOST`. A tool whose
`LINKS` entry is not yet switched (`zen-telemetry`) is tested against the old
path that entry names; zen-inbox's fallback is a build launcher, so its old tool is
`inbox/bin/zen-inbox` (`cd inbox && go build -o bin/zen-inbox .`). Its cases
come from `tests/parity/gen/inbox.py`; the cases of the tools in "The rest" from
`tests/parity/gen/rest.py`. With no golden
for this OS (Linux, until recorded there) old and new must match each other.

Deliberate differences from the scripts: `zen-config` needs no `jq`;
`zen-bell --help` strips the `# ` comment markers on macOS too (BSD sed kept
them); `zen-hash` passes picked files to `sha256sum` one per line, so names
with spaces work, and sorts bytewise (`sort` in the C locale). `--help` and usage-error wording of `zen-await`, `zen-report` and `zen-rotate` is its own (argparse/typer text is not reproduced; exit codes match). `zen-resume-watch` keeps its seen/pending state in memory unless `ZEN_RESUME_STATE` is set, and stays quiet on unreadable session JSON instead of printing a Python traceback; SIGINT/SIGTERM end it with exit 0, as the script's trap did (crates/zen/tests/resume_signal.rs). `zen-resume-watch switch` (`resume.limit_switch`) is in the binary only; the script says so when the key is true. `zen-report` and `zen-rotate` call `zen-lock`, found on `PATH`.
`zen telemetry` runs no DDL: telemetry exits 3 (hook silent) if
`zen-flow.db` is missing or lacks its tables; zen-inbox creates them. Its
redaction `(?i)` folds ASCII only (RE2 also folds U+212A and U+017F). Its JSON
input does not match keys case-insensitively, and the hook writes no row for
a payload with a duplicate key or invalid UTF-8 (Go keeps the last value and
writes U+FFFD).
`ZEN_TELEMETRY_NOW` (RFC 3339) pins the clock in both, for tests.
`zen inbox` creates a missing `zen-flow.db` (and its folder) and migrates an
older one, with the Go binary's SQL and folder lock; a newer one is left as is.
Attachments follow `inbox/README.md` as the Go binary does, `ask --prod
--attach` included (only `attach` and `amend` refuse a prod ask). Unlike the Go
binary, its connections enforce foreign keys.
Help and cobra usage-error text is its own (exit codes match); the background
board lookup after an ask or note starts in its own process group, not a new
session (no `unsafe` for setsid); a `--body -` that is not UTF-8 is stored
with U+FFFD, and an argument that is not UTF-8 exits 2 (`arguments must be
UTF-8`). `--prod run` vets `--cmd` with Go's own `unicode.IsPrint` table
(Unicode 15.0.0, `crates/zen-inbox/src/print_ranges.rs`).
`ZEN_INBOX_NOW` (RFC 3339) pins its clock and `ZEN_INBOX_NO_SPAWN` stops the
background lookup, in both.
The bell for a paste still stuck after an answer is
sent runs as a detached child process (Go rings it from a goroutine that can
die with the command).

Bench: `uv run scripts/bench.py run -- ~/.cache/zen/bin/zen config get bell.enabled`.
On macOS each `zen` process pays about 2 ms of wall time to load CoreFoundation. chrono's local time zone pulls it in, through iana-time-zone.
