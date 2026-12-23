# zen-inbox

Decision inbox: agents `ask`, the user answers from `zen-inbox watch` (a Bubble
Tea panel), and each session gets its answers back as one `agent-manager send`.
Usage, exit codes and flow: `scripts/README.md` and
`docs/wiki/architecture/decision-inbox.md`.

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

## Build

`./link-bin` links `~/.local/bin/zen-inbox` to the launcher `inbox/zen-inbox`. On
each run it rebuilds the binary into `${XDG_CACHE_HOME:-~/.cache}/zen/bin/zen-inbox`
(`CGO_ENABLED=0 go build`) when any `.go`, `go.mod` or `go.sum` here is newer than
it, then execs it; a `git pull` takes effect on the next run. Go comes from PATH,
else mise's shims; without either it exits 4. Builds go to a temp file renamed
into place, so concurrent first runs are safe. Nothing built lands in the repo.

The SQLite driver is `modernc.org/sqlite` (pure Go), so the same build works on
macOS arm64 and Manjaro amd64.

## Writing for the cockpit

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
  are `Approve: an agent runs it` and `Later`, rec `a`.
- Every list row and view header leads with `{project} ● {type}`, the project name
  in its stable colour and the type in a fixed one: `note`, `decision` (an
  `--agent-runs` ask is one and keeps its "The agent runs this" line), `gate`,
  `human action` (a `--manual` ask, with its "Did you run it? type y" confirm) and
  `approval` (a `--prod` ask). With no project the type shows alone. Colours are
  adaptive: light shades on dark terminals, deep ones on light terminals.
- `y` then a block's number copies its source exactly; a `--prod run` ask shows
  its `--cmd` as such a block. A code line wider than the pane wraps at the pane
  edge on screen only.

## Threads

The cockpit groups everything with one task ID into a collapsible `#task` thread:
its asking sessions, visible notes (with replies), and in the thread screen
(`o` on its row; `enter` folds it) the full timeline, closed decisions and your `c` chats to chief included.
Notes without a task sit in `No task`; `zen-inbox refile <note> <task|->` or `T` on
a note moves one in or out. `c` on a thread binds the message as `[#task title] …`
and stores it in the `chats` table (schema v10). Every 15 s a pass sends what waits
for a session that was down (see Waiting) and tracks the status of the undelivered chats.
The top Inbox row is always shown (`Inbox · all clear` at zero); `enter` lists the unread notes and open decisions flat; finishing
one opens the next. Expanded threads (`threads_open`) whose task has nothing left are dropped from the state file, except from an empty snapshot.

## Project tag

Every decision and note leads with its board project in its stable colour (list rows, walk
and note headers). `zen-inbox projects [TASK]...` asks `zen-board project` and stores the
answer in `task_projects`; with no task it is the backfill over every open decision and
visible note without an answer. `ask`/`note` start it detached, and the panel retries
every 5 minutes, so a failing board only leaves the name off. Answers are re-asked
after 24 h. Tests set
`ZEN_INBOX_NO_SPAWN=1` and `ZEN_BOARD_BIN`.

## Note grants

Notes come from chief. Any other session posts one only by consuming a grant:
`zen-inbox note-grant <session id> [--task N] [--expires DUR]` (default `12h`,
Go duration syntax) prints `g3`. Only chief or a caller with no
`$AGENT_MANAGER_SESSION_ID` (launchd's zen-report, the user's shell) may issue one.
A grant is good for one note by that session id, before it expires, on its task
when `--task` was given; the note keeps the session's own name as sender. Without
one, `note` exits 1 (`a routine session needs a grant from zen-report or chief`).
`note --session <id>` naming a session other than the caller's is refused. Grants
live in `note_grants` (schema v18); used and expired ones are pruned with notes.

## Attachments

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
  `attach/<owner>/` for that same owner, and the rows; a plain hide keeps the copies. Rows live in `attachments` (schema v19, additive: a v18 binary ignores the table and so
  leaves the rows and copies behind when it purges).
- `internal/attach` also holds the cockpit-paste helpers: any-type copy, `draft/<yyyymmdd-hhmmss>-<n>/` folders and
  `PruneDrafts` (14 days); the cockpit paste calls them (P6a).

### Pictures in the cockpit

- A row or an opened item's header ends in ` ▣ n` when it holds pictures: its attachments plus the
  ` ```mermaid ` fences in an ask's or note's body (never the question), the things `zen-view` draws.
  Rows without pictures render as before. The counts come from one `GROUP BY` query per refresh, so
  attaching to a note (no `rev` bump) shows on the next poll. A session row sums its open asks.
- `o` on a note or ask row, a session row or screen, the thread, note and walk screens runs
  `zen-view <d1399.1|n12>` in a background command (one argv element, no shell); the panel stays usable.
  A session row or thread opens the newest item that has pictures (in a thread, the focused entry first);
  the `?` help names it. No pictures: `no pictures on this item`. `zen-view` missing: `zen-view not installed: run ./link-bin`;
  a failing one shows its last stderr line.
- A thread header keeps `o` for opening the thread; in a text box `o` types an o; the Agents screen has no `o`.

### Pasting files and screenshots into a text box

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
  a message. One backspace right after a chip removes it and its copy; editing the label makes it plain
  text and its copy goes. Clearing or leaving a message for good removes its folder. A send keeps the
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

## Delete

`zen-inbox delete [ID]... [--task N] [--purge] [--dry-run] [--json]` hides notes
(`n12`), chats (`c151`) and closed decisions (`580.1`, `580.g`); `--purge` removes
them and their children. `zen-inbox chats [TASK] [--json]` lists chat IDs. Guards,
exit codes and the `--task` leniency: `docs/wiki/architecture/decision-inbox.md`.

## Waiting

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
- The pass (`inbox.Pass`: the panel every 15 s and at start, or `zen-inbox retry
  --waiting`) lists sessions once, claims each item in its own `BEGIN IMMEDIATE`
  and sends at most one message per target: answers, then replies oldest first,
  then the oldest chat. With nothing waiting it runs no command.
- `chats.claimed_at` (schema v13) is the chat claim; a `sending` chat older than
  60 s is taken over. A chat written while others wait or are being sent queues behind them.
- Retry and pacing (schema v14, `send_log` / `send_retry`): a send agent-manager
  refuses as transient (`am.Transient`: the per-minute limit, a timeout, the
  manager not answering) stays `waiting` with `retrying (attempt n, next HH:MM:SS):
  <error>` and is retried by the pass after 15 s, 30 s, then every 60 s, for 30
  min, then shows as failed with its `r` key. A session that is gone fails at
  once. Sends to one session are held to 4 a minute (agent-manager refuses a
  sixth); a chat or answer past that waits for the window. `ZEN_INBOX_PACE=off`
  skips pacing (the golden run's frozen clock).
- Answers submitted together in the panel are recorded (`Record`) then flushed
  once per session (`FlushSession`, across tasks): one message, or the fewest
  that fit `SendLimit` unclipped (`packAnswers`). A refused group and the groups
  after it stay `waiting` and the pass sends them again together. A send with
  a note (`FlushSession(sid, true)`) goes now even while the task has open
  asks, and closes the skipped non-prod, non-manual asks (`CloseByNote`:
  `answer_kind note`, held, stored and retried like an answer) so answers and
  closures leave in one message; any send ahead of open asks in its tasks ends
  in `Left open: <ids>` (recomputed on each retry). `--prod` and `--manual`
  asks never close by a note.
- A chat or reply delivered 10 minutes or more after it was written says so:
  `(written 3h ago, queued while chief was down) …` when chief being down kept
  the chat waiting, `(written 3h ago) …` when it only queued behind another chat
  (a reply: `…: (written 3h ago)`).
- The list shows a `Waiting` group and the header `◷ <name> is down · n queued`;
  after 15 minutes the header turns red and one banner is posted per outage.

## Delivery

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
- `zen-inbox delivery list [--all]`, `check <message id>` (any sender: `delivered`,
  `false drop`, `lost`, `held: <why>`, `unverified: <why>`, `unknown`, exit 1),
  `dismiss <entry>`, `resend <entry>` (recipient if live, else its one live
  namesake, through pacing; prefixed `(resent from the cockpit: <sender>'s message
  <id> of HH:MM)`; exit 3 when down); all take `--json`.
- Closed entries are pruned 30 days after `closed_at`. Bodies live only in the db.

## Layout

```
main.go             wires the CLI to the real agent-manager client and the panel
internal/inbox      store: schema v19, IDs, guarded transitions, flush, message,
                    prod-action approvals, notes and note grants, threads, chats, the
                    waiting pass, the delivery log
internal/attach     attachment copy, caps, name sanitizing, owner and draft folders
internal/guard      refuses prod answers and a manual Done from inside an agent session (env, ps walk)
internal/am         agent-manager, tmux popup, stuck-paste follow-up, banners (terminal-notifier, osascript, zen-bell),
                    read-only state.db reader and transcript match (amtest builds their fixtures)
internal/view       text for list rows, context blocks and question screens
internal/md         glamour markdown for the panel: ANSI-16 style, boxed code, hardwrap, cache
internal/cli        cobra commands, output and exit codes
internal/tui        the watch panel (list, threads, session, review all, walk, review, talk, notes)
internal/pyfmt      Python textwrap / repr / json.dumps behaviour, for parity
testdata/golden     inbox.py's output per command, which the binary must match
testdata/panel      panel screens at fixed sizes (`go test ./internal/tui -update-panel`)
testdata/xver       v1 and v2 dbs written by inbox.py, and v4, v9, v12 and v14 dbs
                    written by those binaries (v4.sql ... v14.sql), as SQL dumps
testdata/fakes      fake agent-manager, tmux, zen-bell, terminal-notifier, osascript for tests
```

## Test

```
cd inbox
gofmt -l . && go vet ./... && go test -race ./...
```

`ZEN_NTFY_TOPIC` (with optional `ZEN_NTFY_URL`, default `https://ntfy.sh`, and
`ZEN_NTFY_CLICK`) makes the desk panel POST a counts-only alert per new decision or note;
nothing is sent over SSH (see the wiki's "Phone access").

`ZEN_FLOW_DB` points tests at a temp db and `ZEN_INBOX_NOW` pins the clock (tests
only). The golden files were captured once from `inbox.py` with
`testdata/golden/pyshim.py` before it was deleted; `withdraw` by the asking session
itself is a deliberate deviation (#582) and is not in them. Steps 147 on (waiting
answers, `retry --waiting`) were captured from the Go binary.
