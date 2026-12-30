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
| `zen` | the binary: `zen-config`, `zen-hash`, `zen-bell`, `zen-await`, `zen-report`, `zen-rotate`, `zen-resume-watch`, `zen wrapup`, `doc`, `env`, `ytdl`, `pgp`, `cava` and `cockpit` (opt-in, see "The rest"), the agent-called CLIs `zen board`, `gate`, `lock`, `chief`, `role`, `am-prune` and `sweep` (built and parity-tested, not switched, see below), and `zen telemetry` (built and parity-tested; its `LINKS` entry and the Claude Code hook still point at the Go `zen-telemetry`), and `zen inbox` (every subcommand, watch included; `zen-inbox` links to it) |

`zen merge` is behind `scripts/merge.py`: no first-use check (exit 9), no `first_use`
output and no `archive --force` retry. Port them before linking `zen-merge`.

## Install and rollback

`./link-bin` builds `cargo build --release --locked`, copies the binary to
`~/.cache/zen/bin/zen` (temp + rename) and links every `LINKS` entry of the
form `name:zen:<old script>` to it. Without cargo or a built binary those names
link to the old script. `zen-inbox` has none: it is `name:zen`, so without a
built binary it is not linked and the pre-push hook refuses prod pushes. `./link-bin --check` reports a missing binary, or one
older than a file under `zen/`, as drift.

Rollback, all ported tools at once: `ZEN_RUST=0 ./link-bin` (relinks the old
scripts; `ZEN_RUST=0 ./link-bin --check` is then clean). Undo it with a plain
`./link-bin`. The old scripts stay until their 7-day soak ends. `zen-inbox` stays
on the binary either way.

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
  so both can run at once; the slot rules are the same, and the binary needs
  no `perl` for them. `ZEN_BIN=<zen> bash scripts/test_lock.sh` runs its
  tests against the binary.
- `zen-role`: run-set files are written 0600, as before.

## Git workflow

Build from `zen/` with `cargo build --release --locked`. Try
`target/release/zen commit --help`, `target/release/zen merge --help` or
`target/release/zen release --help`. These subcommands operate on the
current checkout. Merge uses the installed `zen-board` and `zen-release`
commands. Full releases call `zen-inbox approval check` for dry runs and
`use` for real approvals. Git pushes run the configured hooks.

Run the Git fixtures from `zen/` with a built binary.

```sh
uv run tests/parity/gen/git_tools.py target/release/zen
ZEN_BIN=$PWD/target/release/zen uv run tests/parity/gen/test_git_flow.py
```

The first command compares temporary argv[0] links against Python goldens
in `tests/parity/golden/git/`. Use `--record` in place of the binary path to
regenerate from Python. Git dates and identities are fixed. The runner
normalizes temp paths, board command location, setup timestamps, Git version,
and JSON object order. The second command uses a scratch database zen-inbox
created, zen-inbox, the real global hook and local bare remotes only.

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

Agents `ask`, the user answers from `zen-inbox watch`, and each session gets its
answers back as one `agent-manager send`. Usage, exit codes and flow:
`scripts/README.md` and `docs/wiki/architecture/decision-inbox.md`.

Start the panel as `zen-inbox watch`, not as `zen inbox watch`: nanduti unlocks
prod asks only for a process named `zen-inbox`. Two panels on one db are safe:
both take their claims in it, so nothing is sent twice.

In `zen-inbox watch`, press `S` to see every agent session. Select one and
press `enter` or `a` to switch account profiles while resuming its conversation;
press `p` to change providers and start a fresh conversation with Nanduti's
automatic handoff. The session detail screen has the same `S` and `p` keys.

In the session picker, `y` changes YOLO, `m` the model and `e` the effort of a
running session that has a conversation. Each restarts the session on the same
conversation (`agent-manager switch --expect-conversation`), one setting at a
time. `y` opens Cancel (selected) and Enable or Disable; enabling asks for a
typed `y`, disabling needs only enter. Model is free text prefilled with the
current one (empty keeps it); effort lists the tool's levels from
`agent-manager options --json`. Tools without a YOLO flag, and stopped or
conversation-less sessions, say so and change nothing.

A change waits until the session is idle: a busy session shows
`YOLO on · waits for idle` on its row and the change applies on the first poll
that finds it idle. `x` on the row cancels it; a new confirm replaces it. It lives
in this panel's memory only, so quitting the panel drops it. Nanduti refuses a
busy session too, and the panel keeps waiting on that; any other refusal (stale
conversation, stopped session, guard) drops the change with a message.

Prod asks (run, push, tag, release, deploy) can be answered in a plain user
terminal and in the cockpit that `agent-manager user-terminal` verifies (the
socket peer's process ancestry, never env vars); an agent session, or a
cockpit that fails verification, sees them locked. The cockpit is verified when
the panel starts and again at the typed `y` of an Approve; a failure there locks
the panel's prod asks for the rest of the run.

Only the user changes YOLO: the watcher must run outside any agent, or in the
cockpit that `agent-manager user-terminal` verifies, checked when the screen
opens, at confirmation and again when a waiting change applies. A cockpit an
agent recreated fails verification; restart it from Nanduti's startup
terminals. Model and effort need no guard.

### Panel behaviour

- **Events, no poll.** A write to `zen-flow.db-wal` (kqueue or inotify), a line
  of `agent-manager __watch` (nanduti's event stream) or a deadline wakes it.
  Constant writes cost one read every 2 s. Without the stream it polls
  `sessions --json` every 30 s; every 30 s it also rereads the db for the ages.
  Only the WAL file is watched, because closing a handle on the db file itself
  would drop sqlite's locks.
- **Text boxes** (see "Pasting files and screenshots" below). A
  saved answer or note reopens with its chips (removing one there leaves the
  copy to the 14-day prune), and previews name the file, not its path; a paste over 800 bytes or 3 lines goes in as a `[Pasted text #N
  +L lines]` chip, expanded on send, and a chat or note reply over the send
  limit goes as a pointer to a file in `~/.cache/zen/cockpit/`, `[Attached: …]`
  lines included.
- **Erasing a saved answer.** Emptying the free-text box and pressing esc drops
  the draft. An unedited box changes nothing.
- **Box footers.** A box that takes files names `ctrl+v paste`. The chief box
  says `esc back` while it holds something. The free-text box says `ctrl+d next`:
  it drafts the answer, and Send on the review sends it. A free answer too long
  to save leaves on a second esc, unsaved.
- **Unsent text.** A message to chief stays with the task it was typed on, a
  reply with its note, a review note with its session, and each is shown only
  there. Esc on a review note keeps it, the cursor rests on `Send with note` and
  the review says it was not sent. A talk note takes a second esc to be left
  out. With vim keys these are escs from normal mode. A box whose question closed or note was deleted stays and says so. q and
  ctrl+c ask once while something typed is unsent; q and esc on the list also
  ask once while confirmed picks are not sent.
- **Review all.** `o` there opens only the marked question's pictures.
- **Changed while open.** A question amended under the cursor marks no row until
  an arrow or a letter picks, so Enter cannot take a text nobody saw.
- **Unasked screens.** A question or review that a refresh puts on screen (not a
  key) marks no row until an arrow or a letter picks. The review note box stays
  when the round changes under it, and does not send until it is left.
- **Held keys.** A question that has just come up takes no Enter and no answer
  letter (`a`-`d`, `f`, `s`, `t`) for 800 ms, the review no Enter for 1 s, and
  repeats closer than 200 ms stay ignored, so a key held down never sends and
  answers one question at most (up to a repeat delay of 800 ms). An amended question
  waits again. An ignored press shows `press enter again` and does not restart the
  wait.
- **After a copied command.** Any key but `y` only closes "Did you run it?".
- **Leaving after a confirmed Approve or Done.** It stays picked, in memory
  only, until the panel quits; `n` on its confirm drops it. Skip keeps it and
  says so. Another answer, an amend, a close elsewhere or a refused cockpit check
  drops it, and the panel says that too.
- **After a send.** A thread's round ends on its thread (from the list's thread
  header, on the list). A session's round stays on the session while it has an
  open ask, a skipped one included. An answer too long for its message says the
  agent reads the rest with `zen-inbox show`, and the message names the id.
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

- **Picks and replies.** The cursor starts on the recommended option, else the first; review
  warns before an answer is held; leaving a reply
  opened with `f` returns to its row; after a send the `sent` line stays, and the
  panel moves on only once that session has nothing open; note ids, agents' tmux
  names and environment variable names are not shown; `?` opens a box of the
  screen's keys over it, 80% of the pane each way (wider on a narrow pane), which
  only `q`, `esc`, `?` (close) and arrows, `j` `k`, space, pgup, pgdn (scroll)
  act on; "drafted" leaves out skips; the send-with-note prompt counts held
  answers; a locked Approve or Done says why.

### Writing for the cockpit

Note bodies, briefs, and an ask's question, body, context and options render as
markdown in a ~92x29 pane (titles and list rows stay one plain line):

- Open with a **bold lead line**: the outcome or the call, in one sentence.
- Then short bullets, one fact each; no walls of text.
- Commands, paths, IDs and flags in `code spans`.
- Fenced blocks for anything to copy, every line 70 chars or less.
- Headings (`##`) only in long notes; tables for comparisons.
- An ask: a one-sentence question, then short options that each carry their
  consequence (`-o "Keep glamour: no new code"`). Commands, lists and anything to
  copy go in `--body` (markdown, `--body -` reads stdin, 16 KiB at most), shown
  under the question; `amend --body` replaces it and `--body ""` clears it.
- A step the user runs by hand (a Human Only step) is `ask <task> --manual -q
  "<the step>"` with its commands in `--body`: the options are fixed (Done, Later),
  Done opens a confirm that shows the step again and takes a typed `y`, and the
  asker gets `a: Done (confirmed)`. `zen-inbox answer` refuses Done on one.
  A look, phone or listening check is a plain choice instead: `Works` / `Skip
  it` / `Later` (`.claude/skills/zen-flow/human-part.md`).
- A `--body` with a command fence (untagged, or sh, bash, zsh, shell, console)
  must say who runs it, or `ask` exits 2 with `--body has a code block: add
  --manual (the user runs it) or --agent-runs (you run it after the answer); tag
  an example's fence with its language`. A fence tagged sql, json, ts, diff and
  the like is an example and passes. `--prod` asks are exempt.
  `--agent-runs` is for the asker: the panel shows "The agent runs this after you
  answer. Don't run it yourself." If the user copies a block anyway (`y`, a number)
  the panel asks "Did you run it? type y"; on `y` the answer reads `... (user ran
  it; skip your run)` and `show <id> --json` has a non-empty `confirmed_at` with
  `"kind": "agent-runs"`, so the asker skips its run. Without `-o` the options
  are `Approve: an agent runs it` and `Later`, rec `a`. After running it the asker
  calls `zen-inbox ran <id>` (refused before an Approve, saying what to do next, and
  from another session).
- `ask ... --after <id>` hides an ask until the ask `<id>` has run: no row, bell or
  count, and it holds back no other answer. `zen-inbox list` prints `9.2 waits for
  9.1: "…" comes after "…"`. It appears and rings when the step has run: a prod ask
  used (a release: pushed), a manual step Done, an `--agent-runs` ask
  reported with `ran`, any other ask answered. If the step never will, or nobody
  reports an approved one within 12 hours, the asker gets one message.
- Every list row and view header leads with `{project} ● {type}`, as does each ask on
  the screen `enter` opens on an ask row, on Review all, on View full and each
  decision entry of the thread screen. The project name is
  in its stable colour and the type in a fixed one: `note`, `decision` (an
  `--agent-runs` ask is one and keeps its "The agent runs this" line), `gate`,
  `human action` (a `--manual` ask, with its "Did you run it? type y" confirm) and
  `approval` (a `--prod` ask). With no project the type shows alone. Colours are
  adaptive: light shades on dark terminals, deep ones on light terminals.
- `y` then a block's number copies its source exactly; a `--prod run` ask shows
  its `--cmd` as such a block. A code line wider than the pane wraps at the pane
  edge on screen only.

### Threads

The cockpit groups everything with one task ID into a collapsible `#task` thread:
its asking sessions, visible notes (with replies), and in the thread screen
(`o` on its row; `enter` folds it) the full timeline, closed decisions and your `c` chats to chief included.
Notes without a task sit in `No task`; `zen-inbox refile <note> <task|->` or `T` on
a note moves one in or out. `c` on a thread binds the message as `[#task title] …`
and stores it in the `chats` table (schema v10). Every 15 s a pass sends what waits
for a session that was down (see Waiting) and tracks the status of the undelivered chats.
The top Inbox row is always shown (`Inbox · all clear` at zero, `Inbox · n lost messages` while a lost one is open); `enter` lists the unread notes and open decisions flat; finishing
one opens the next. Expanded threads (`threads_open`) whose task has nothing left are dropped from the state file, except from an empty snapshot.

### Project tag

Every decision and note leads with its board project in its stable colour (list rows, walk
and note headers, the enter-on-ask screen, Review all, View full and thread entries). `zen-inbox projects [TASK]...` asks `zen-board project` and stores the
answer in `task_projects`; with no task it is the backfill over every open decision and
visible note without an answer. `ask`/`note` start it detached, and the panel retries
every 5 minutes, so a failing board only leaves the name off. Answers are re-asked
after 24 h. Tests set
`ZEN_INBOX_NO_SPAWN=1` and `ZEN_BOARD_BIN`.

### Note grants

Notes come from chief. Any other session posts one only by consuming a grant:
`zen-inbox note-grant <session id> [--task N] [--expires DUR]` (default `12h`,
Go duration syntax) prints `g3`. Only chief or a caller with no
`$AGENT_MANAGER_SESSION_ID` (launchd's zen-report, the user's shell) may issue one.
A grant is good for one note by that session id, before it expires, on its task
when `--task` was given; the note keeps the session's own name as sender. Without
one, `note` exits 1 (`a routine session needs a grant from zen-report or chief`).
`note --session <id>` naming a session other than the caller's is refused. Grants
live in `note_grants` (schema v18); used and expired ones are pruned with notes.

### Attachments

`ask`, `note` and `amend` take `--attach <file|dir>` (repeatable); `zen-inbox attach <id> <path>...`
adds later and `zen-inbox attachments <id> [--json]` lists them in attach order. `<id>` is an ask
(`1399.1`) or a note (`n12`, or `12`); an unknown id exits 2.

- Allowed: `png jpg jpeg gif webp svg` (image), `mmd` (diagram). A folder attaches its allowed files,
  non-recursive, sorted by name. A symlink source is resolved and must be a regular file.
- Caps: 10 MiB a file, 12 files and 25 MiB an item (what the item already holds counts). Every source and cap
  is checked before anything is written: a refusal exits 2 naming the file and leaves no ask, note or copy.
- Files are copied (never linked) into `~/.cache/zen/attach/<owner>/` (`d1399.1` or `n12`; folders 0700, files
  0600); a taken name gets `-2`. The copy runs inside the write transaction, so a failed copy also rolls the row back.
- A stored path that has vanished lists as `missing: <name>` (`"missing": true` in JSON); the rest still lists.
- `attach` on an existing item follows amend's rule: the asker's open ask or the sender's note, else `--force`; it bumps the ask's `rev`.
- `delete --purge` and the 30-day note prune delete the files named by the item's rows, only when they sit in
  `attach/<owner>/` for that same owner, and the rows; a plain hide keeps the copies. Rows live in `attachments` (schema v19, additive: an older binary ignores the table and
  so leaves the rows and copies behind when it purges).
- The cockpit paste copies any type into `draft/<yyyymmdd-hhmmss>-<n>/` folders, pruned after 14 days.

#### Pictures in the cockpit

- A row or an opened item's header ends in ` ▣ n` when it holds pictures: its attachments plus the
  ` ```mermaid ` fences in an ask's or note's body (never the question), the things `zen-view` draws.
  Rows without pictures render as before. The counts come from one `GROUP BY` query per refresh, so
  attaching to a note (no `rev` bump) shows on the next read. A session row sums its open asks; a task's
  grouped row and the questions of the session and Review all screens are marked too.
- `o` on a note or ask row, a session row or screen, the thread, note, walk and Review all screens runs
  `zen-view <d1399.1|n12>` in a background command (one argv element, no shell); the panel stays usable.
  A session row or thread opens the newest item that has pictures (in a thread, the focused entry first);
  the `?` help names it. No pictures: `no pictures on this item`. `zen-view` missing: `zen-view not installed: run ./link-bin`;
  a failing one shows its last stderr line.
- In Review all `o` opens only the marked question's pictures. A thread header keeps `o` for opening the thread; in a text box `o` types an o; the Agents screen has no `o`.

#### Vim keys in the text boxes

The message to chief, the free-text answer, the note reply, the review note, the
talk note and the refile and model fields take vim keys, and ctrl+g opens any of
them in your editor. `ZEN_VIM=0 zen-inbox watch` gives the plain boxes, with
neither.

The vim code is the `nanduti-vim` crate of
[nanduti](https://github.com/vzsoares/nanduti), pinned by commit in
`Cargo.toml`; to move to a newer one, read its changes there
(`git log -p <old>..<new> -- crates/nanduti-vim`, zen runs none of its tests),
change `rev`, run `cargo update -p nanduti-vim` in `zen/` and commit both files.

- **Modes.** A box opens in insert mode with the cursor at the end; its last row
  says `-- INSERT --`, `-- NORMAL --`, `-- VISUAL --` or `-- VISUAL LINE --` and
  the keys typed so far. Esc and `ctrl+c` go from insert, visual or an unfinished
  command to normal mode. In normal mode esc leaves the box and `ctrl+c` quits the
  panel, both asking first where they do in a plain box.
- **In every mode** `ctrl+d` sends and `ctrl+v` pastes. Insert mode keeps the
  plain box's keys: arrows, enter, `ctrl+a e w u k`.
- **Move:** `h j k l`, arrows, `w b e W B E`, `0 ^ _ $` (`_` is `^`, but whole lines after an operator), `H L` (as `^ $`), `gg G`,
  `f F t T ; ,`, `%`, with counts. `j` and `k` go by line, not by wrapped row.
- **Change:** `d c y > <` with a motion or `iw aw iW aW ip ap`, quotes and
  brackets, `<>` too; `dd cc yy D C Y x X s S r J ~ p P`, `i a I A o O`, `u`, `ctrl+r`, `.`.
- **Visual:** `v V`, `o` for the other end, `J K` move the lines, `space p` puts
  without taking the replaced text.
- **Registers.** `y`, `d` and `p` share one register between all boxes. `"+`,
  `space y` and `space Y` use the system clipboard, `"_` and `space d` keep nothing.
- **Chips are one character** to every key. A chip put in another box takes its
  file or text along; on the system clipboard it is its full text. A removed
  file's copy stays until the message is sent or left, so `u` brings it back.
- A terminal paste in normal mode goes after the cursor, stays in normal mode and
  is one `u`.
- Not there: `/`, named registers, marks, macros, block visual, `ctrl+u`/`ctrl+d`
  scrolling.
- **One-line fields** (refile, model): enter saves in every mode; a line break
  from a paste, `o` or the editor becomes a space; no files. Esc on a changed
  value in normal mode warns, and a second esc drops the change.
- **`ctrl+g`** opens the box's text in `$VISUAL`, else `$EDITOR`, else nvim: in a
  tmux popup, or with the panel suspended where none can open. The file is `.md`,
  mode 0600, under `~/.cache/zen/cockpit/`, and removed after. Pasted texts are
  in it in full; a file stays its chip label. vi, vim and nvim are told not to
  wrap, nor to keep swap or undo files. Saving brings the text back as one `u`
  step and never sends it; an editor that exits non-zero (`:cq`) leaves the box
  as it was. One that is killed, or whose popup goes away, leaves it too, and
  what you had saved stays as `kept-*.md` in that folder for 14 days, named under
  the header. If the panel itself dies with the editor open, the `edit-*` files
  stay until a start a day later. The panel reads no key meanwhile.

#### Pasting files and screenshots into a text box

Every text box of the panel (message to chief, free-text answer, note reply, the talk and review
notes, and refile for text only) takes files from the clipboard or the terminal. The model box does not.

- **A pasted or dragged path** (bracketed paste, also Finder drag, `~/`, `file://`, quotes, `\ `
  escapes; several by newline or spaces) becomes one chip per file: `[File #1: notes.txt · 10 B]`,
  `[Image #2: shot.png · 214 KB]`. One path that does not exist, or a relative one, makes the whole
  paste plain text, unchanged. A folder, a dangling link or a file over a cap is refused with one line
  (`not pasted: big.bin: over the per-file cap (10 MiB)`) and nothing is inserted.
- **`ctrl+v`**, or an empty paste (`cmd+v` of a non-text clipboard), reads the clipboard off the UI
  thread, at most 5 s, as an image, then a list of files, then text. A line `reading clipboard…` shows
  while it runs; the box stays usable. On macOS it is one `osascript` (JavaScript) call on the general
  pasteboard; on Linux `wl-paste` or `xclip`. Failures are a line:
  `nothing to paste: the clipboard has no image, file or text`, `clipboard read timed out after 5 s`,
  `clipboard read failed: <program> exited N: ...`; under ssh (`SSH_CONNECTION` or `SSH_TTY`) the line
  adds that the Mac's clipboard is read, not yours. A read whose box was left, sent or closed meanwhile
  is dropped and its temp copy removed; it never lands in another message.
- **Where the copy goes:** `~/.cache/zen/attach/draft/<yyyymmdd-hhmmss>-<n>/` (0700, files 0600), one
  folder per message, made at its first paste. Caps count the folder: 10 MiB a file, 12 files and 25 MiB
  a message. One backspace right after a chip removes it and its copy (with vim keys the copy goes when the
  message is sent or left); in a plain box editing the label makes it plain text and its copy goes. Clearing or leaving a message for good removes its folder. A send keeps the
  folder, because the receiver reads the file by path; a failed send keeps text, chips and files in the
  box. A draft saved with esc (free-text answer) keeps its copy too. Folders older than 14 days are
  pruned when the panel starts. Pasted files are never written to a note body, the board or a commit.
- **What the receiver gets:** each chip becomes its own line, `[Attached: <absolute path> (214 KB)]`,
  in the message text. File names are cleaned first: control characters, escape codes, brackets and
  invisible formatting become `_`, so a name cannot break the line or reach the screen as a command.
  A message with attachments that would pass the send limit is refused in the box: a reply is checked
  against its header, the free answer and the notes against half the limit (the delivery adds other text).
  A chip whose label has one character edited is kept until the message is sent or discarded, so the
  edit can be undone.
- Text pasted in is not turned into a file; a chip-less box behaves exactly as before.

### Delete

`zen-inbox delete [ID]... [--task N] [--purge] [--dry-run] [--json]` hides notes
(`n12`), chats (`c151`) and closed decisions (`580.1`, `580.g`); `--purge` removes
them and their children. `zen-inbox chats [TASK] [--json]` lists chat IDs. Guards,
exit codes and the `--task` leniency: `docs/wiki/architecture/decision-inbox.md`.

### Waiting

A message for a session that is down is kept and sent when the session is back:

- **Down** means it can come back: no live session named `chief` for a `c` chat or
  a note reply; for answers, an asker still listed, not archived and dead. An
  archived or missing asker, several live namesakes, a refusal or a timeout stay a
  failed delivery with a manual `r`.
- Answers go to the asking session while it is live, else to the one live session
  with its name.
- `R` (panel, on a failed or waiting answer or note-reply row, or in a Delivery entry) and
  `retry SESSION --to-chief` / `delivery resend ID --to-chief` send to the one live
  `chief` instead, headed as meant for the original recipient, whether it is gone,
  down or refusing. `retry --to-chief` also takes that session's failed and
  waiting note replies, one message each. They refuse, rows untouched, unless chief is exactly one.
- The pass (the panel every 15 s and at start, or `zen-inbox retry
  --waiting`) lists sessions once, claims each item in its own `BEGIN IMMEDIATE`
  and sends at most one message per target: answers, then replies oldest first,
  then the oldest chat. With nothing waiting it runs no command.
- `chats.claimed_at` (schema v13) is the chat claim; a `sending` chat older than
  60 s is taken over. A chat written while others wait or are being sent queues behind them,
  and none is claimed while another panel sends one.
- A send nanduti refuses because the session's agent has exited stays `waiting` as
  `<name>'s agent has exited`; the pass asks again each time with no Delivery entry, flash,
  backoff or give-up. For chief, `B` on the list, in Delivery, on a thread or a note (or `enter` on anything waiting for it) runs
  `agent-manager revive` once per press, only while something waits for a chief that
  stopped; nothing else in the panel revives. `R` on `waiting chief` sends all of it now.
- Retry and pacing (schema v14, `send_log` / `send_retry`): a send agent-manager
  refuses as transient (the per-minute limit, a timeout, the
  manager not answering) stays `waiting` with `retrying (attempt n, next HH:MM:SS):
  <error>` and is retried by the pass after 15 s, 30 s, then every 60 s, for 30
  min, then shows as failed with its `r` key. A session that is gone fails at
  once. Sends to one session are held to 4 a minute (agent-manager refuses a
  sixth); a chat or answer past that waits for the window. `ZEN_INBOX_PACE=off`
  skips pacing (tests with a frozen clock).
- Answers submitted together in the panel are recorded then flushed
  once per session (across tasks): one message, or the fewest
  that fit the send limit unclipped. A refused group and the groups
  after it stay `waiting` and the pass sends them again together. A send with
  a note goes now even while the task has open
  asks, and closes the skipped non-prod, non-manual asks (`answer_kind note`, held, stored and retried like an answer) so answers and
  closures leave in one message; any send ahead of open asks in its tasks ends
  in `Left open: <ids>` (recomputed on each retry). `--prod` and `--manual`
  asks never close by a note.
- A chat or reply delivered 10 minutes or more after it was written says so:
  `(written 3h ago, queued while chief was down) …` when chief being down kept
  the chat waiting, `(written 3h ago) …` when it only queued behind another chat
  (a reply: `…: (written 3h ago)`).
- The list shows a `Waiting` group and the header `◷ <name> has stopped · n queued`;
  after 15 minutes the header turns red and one banner is posted per outage.

### Delivery

agent-manager's `dropped` is not proof of loss: a dropped message is often in the
recipient's transcript. Schema v15 adds `delivery_log`, one row per problem,
`UNIQUE (source, source_id)` so every write is an idempotent upsert.

- **Scan** (`zen-inbox delivery scan`; the panel every 60 s, `zen-resume-watch` every
  5 min) reads agent-manager's `state.db` read-only (`mode=ro`, `query_only`,
  `ZEN_AM_STATE_DB` overrides the path) before its ~12 h of `session_inbox` rows age
  out. A missing file, table or column records nothing and reports
  `unavailable: <why>`.
- **Kinds**: `false_drop` (dropped, body in a user turn of the recipient's Claude
  transcript: logged closed, no body), `lost` (dropped and not there; or undelivered to
  an archived or deleted session), `held` (undelivered 5+ min: a dialog, not running;
  closes as `delivered_late`), `unverified` (a pi/codex recipient or no transcript),
  `refused` (zen-inbox's own transient refusals per retry chain, closed `retried` by
  the next success unless it gave up; failed chats and answers; agents' failed `send_session` calls
  from `tool_calls`, closed when the same sender sends within 10 min).
- **Transcripts** (`ZEN_CLAUDE_PROJECTS`, else `~/.claude/projects`): the files of the
  current, retired and released agent session ids, plus any jsonl in those dirs or
  the cwd's dir written after `sent_at` (a rotation clears in place). The first 200
  runes of the body, whitespace folded, must sit in a user turn with
  `[agent-manager] Message from`, stamped no earlier than a minute before `sent_at`;
  tool results never count.
- **Withdrawn**: a message nanduti marks cancelled, replaced or returned to its sender
  closes its entry with that resolution and is never resent; `resend` reads it again
  right before sending.
- **Still queued**: `R` (`resend --to-chief`) takes the message
  back (`agent-manager cancel-message`), only then sends chief the copy, and tells an agent
  that sent it in one line; the entry closes `taken back from <name>, sent to chief as
  message <n>`. When nanduti already started typing it, is too old to take it back, or counts
  the panel as another session (any but the verified desk cockpit and one outside every
  session), the command sends nothing and says so, while the panel's `R` sends the copy anyway
  and says it may arrive twice. When that send is refused because chief's agent has exited, the
  entry stays open as `waits for chief` (` for chief <since> <why>` in `resolution`), counts in
  `waiting chief`, and the pass sends it once, in order with the chats, when chief is back.
  It keeps waiting only on what passes by itself (chief stopped, pacing, a send under way, the
  sessions not listed, more than one chief). Any other refusal ends the wait: the panel says
  why, the entry stays open with its text and that reason, and the next pass sends the chats
  behind it. Its waiting row says chief has stopped (and offers `B`) whenever the listed
  sessions have no live chief, whatever the last try stored.
  Such an entry is not counted as `lost`, and `delivery check` says `held: kept for chief…;
  check again later`, so its sender does not send it again.
  While something already waits for such a chief, the panel's `R` takes nothing back and sends
  nothing. If the copy fails to leave for another reason,
  the entry stays open as `lost`, since it holds the only text. The automatic forward,
  `f` and a resend to a live namesake take the original back the same way, so a restored
  session does not get it again. A lost message goes out even when its original cannot be
  taken back (a nanduti too old for that, a panel over SSH): a copy too many is the smaller
  fault. Only one already delivered, or (but for the panel's `R`) being typed in, is not sent
  again.
- `r` sends nothing while the message is queued for a session, since a copy would arrive
  twice, and says what it waits on (busy, a dialog, at rest, closed: open it again). Closed means not
  running, dead or archived, never `finished` alone. An archived recipient counts
  (forward or dismiss); a dated routine session does not, nor does a `lost` entry sent to
  chief or to the one live namesake of an archived recipient. An entry last seen `held` is not sent by either key with no
  `state.db` or once its message is gone from the log; lost and dropped ones are. Delivered in the meantime, it sends nothing and closes
  the entry.
- **Closed recipient**: archived or deleted in state.db, not live by id, and no single
  live session has its name. Only stopped, busy or errored is not closed: `r` as above.
  - An **agent's** `lost` message is forwarded by the next scan to the session that
    started the recipient (`spawned_by`), else `orchestrator`, else `chief`: never its
    sender, never the recipient. The text starts `(forwarded automatically, recipient
    closed: message <id>: from <sender> (<id>), meant for <name> (<id>), sent at HH:MM)`;
    the entry closes `forwarded, recipient closed: to <name> as message <n>` (screen key
    `a`). A copy lost again goes to chief once (`forwarded again, ...`), then stays.
    With nobody live it waits for the next scan. A failed send stays open with the reason
    and is tried 3 times. An entry never tried and first seen over 24 h ago closes unsent.
    A dated routine session (`<name>-MMDD`) keeps its own fallback to chief for an agent's
    message; the user's words, and what chief itself wrote, are not sent by it.
    A message agent-manager has already dropped from its log cannot be told apart, so it
    stays for the user, however old.
  - **The user's words** are never forwarded by themselves. Agent's means: the sender is a
    session in state.db that is no terminal, the message id is no answer, note reply or
    chat zen-inbox recorded, and the text has no `[zen-inbox]` or cockpit header (a return
    notice: none anywhere in it).
    Anything else, a sender nobody knows included, is the user's. The panel says `<name>
    is closed, so your answer can't reach it`, names the receiver, and offers `f` forward
    and `x` dismiss; `r` only says so.
  - **One copy**: every send first claims the open entry (in `resolution`); a claim cut
    off by a restart, and every send, is first checked against agent-manager's queue for a
    copy already there (a timed-out send may have left one); a cut-off claim after 6 h, when that can no longer be checked, the entry stays for the user.
- `zen-inbox delivery list [--all]`, `check <message id>` (any sender: `delivered`,
  `false drop`, `lost`, `held: <why>`, `unverified: <why>`, `unknown`, exit 1),
  `dismiss <entry>`, `resend <entry>` (recipient if live, else its one live
  namesake, through pacing; prefixed `(resent from the cockpit: <sender>'s message
  <id> of HH:MM)`; exit 3 when down); all take `--json`.
- Closed entries are pruned 30 days after `closed_at`. Bodies live only in the db.

`ZEN_NTFY_TOPIC` (with optional `ZEN_NTFY_URL`, default `https://ntfy.sh`, and
`ZEN_NTFY_CLICK`) makes the desk panel POST a counts-only alert per new decision
or note; nothing is sent over SSH (see the wiki's "Phone access").

### Recorded screens

`crates/zen-tui/testdata/frames/` holds the screens of `scenarios.json` (text and
colours); a test replays the same keys on the same db and compares every cell.
After an intended change `ZEN_FRAMES_WRITE=1 cargo test -p zen-tui frames_match`
rewrites them, so read the diff. `ZEN_FRAME=<case>` limits the run to one case.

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
path that entry names. zen-inbox has no old tool: its cases (from
`tests/parity/gen/inbox.py`) check against the recorded goldens, so they exist
for macOS only and fail on Linux with `no golden`; after an intended change,
edit the golden by hand. The cases of the tools in "The rest" come from
`tests/parity/gen/rest.py`. With no golden for this OS (Linux, until recorded
there) old and new must match each other. `crates/zen/tests/inbox_gaps.rs` runs
zen-inbox processes side by side for the races a parity case cannot reach.

Deliberate differences from the scripts: `zen-config` needs no `jq`;
`zen-bell --help` strips the `# ` comment markers on macOS too (BSD sed kept
them); `zen-hash` passes picked files to `sha256sum` one per line, so names
with spaces work, and sorts bytewise (`sort` in the C locale). `--help` and usage-error wording of `zen-await`, `zen-report` and `zen-rotate` is its own (argparse/typer text is not reproduced; exit codes match). `zen-resume-watch` keeps its seen/pending/waiting state in memory unless `ZEN_RESUME_STATE` is set, and stays quiet on unreadable session JSON instead of printing a Python traceback; SIGINT/SIGTERM end it with exit 0, as the script's trap did (crates/zen/tests/resume_signal.rs). It revives chief only when two readings of the session list, `ZEN_RESUME_RECHECK_WAIT` seconds apart (10), both say it is dead and `tmux has-session` says it has no pane; anything unclear leaves chief alone, and the log says why, as it does when a revive fails. `zen-resume-watch switch` (`resume.limit_switch`) is in the binary only; the script says so when the key is true. `zen-report` and `zen-rotate` call `zen-lock`, found on `PATH`.
`zen telemetry` runs no DDL: telemetry exits 3 (hook silent) if
`zen-flow.db` is missing or lacks its tables; zen-inbox creates them. Its
redaction `(?i)` folds ASCII only (RE2 also folds U+212A and U+017F). Its JSON
input does not match keys case-insensitively, and the hook writes no row for
a payload with a duplicate key or invalid UTF-8 (Go keeps the last value and
writes U+FFFD).
`ZEN_TELEMETRY_NOW` (RFC 3339) pins the clock in both, for tests.
`zen inbox` creates a missing `zen-flow.db` (and its folder) and migrates an
older one under a folder lock; a newer one is left as is. `ask --prod --attach`
is accepted (only `attach` and `amend` refuse a prod ask). `ask --prod push`
closes the open push asks for that repo and branch in its own transaction
(schema v20, `replaced_by`); one filed `--after` a step does so only when it opens
(schema v21, `crates/zen-inbox/src/after.rs`). `ask --prod release` runs `git rev-parse` to
find the repo's `zen-release.json` (`crates/zen-inbox/src/release.rs`). Its connections
enforce foreign keys. The background board lookup after an ask or note starts in
its own process group, not a new session (no `unsafe` for setsid); a `--body -`
that is not UTF-8 is stored with U+FFFD, and an argument that is not UTF-8 exits
2 (`arguments must be UTF-8`). `--prod run` vets `--cmd` with the
`unicode.IsPrint` table
(Unicode 15.0.0, `crates/zen-inbox/src/print_ranges.rs`).
`ZEN_INBOX_NOW` (RFC 3339) pins its clock when `ZEN_FLOW_DB` is set, and `ZEN_INBOX_NO_SPAWN` stops the
background lookup. The bell for a paste still stuck after an answer is sent runs
as a detached child process.

Bench: `uv run scripts/bench.py run -- ~/.cache/zen/bin/zen config get bell.enabled`.
On macOS each `zen` process pays about 2 ms of wall time to load CoreFoundation. chrono's local time zone pulls it in, through iana-time-zone.
