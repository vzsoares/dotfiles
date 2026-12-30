---
title: Decision Inbox — zen-inbox
category: architecture
updated: 2026-12-26
related: [overview, release-tooling, agent-rotation]
---

# Decision Inbox — zen-inbox

`zen-inbox` collects agent decisions in one place, so they never interrupt chief's
pane. Spec-writers and the orchestrator run `zen-inbox ask` and end their turn; the
user answers from a watcher terminal; the answers go back to the asking session in
one message.

It is part of the `zen` binary: `zen/crates/zen-inbox` (store and CLI) and
`zen/crates/zen-tui` (the `watch` panel, driven by db writes and nanduti events).
`zen/README.md` holds the panel's behaviour: threads, attachments, paste, waiting and
delivery.

## Flow

1. **ask** — `zen-inbox ask <task> -q ... -o ... --rec <letter> [--context ...]
   [--body <markdown> | --body -] [--gate] [--title ... --brief ...]` (`--manual`
   instead of `-o`: see Manual-step asks). A fenced block in `--body` needs
   `--manual` or `--agent-runs` (the asker runs it after the answer, `kind`
   `agent-runs`), else exit 2; the panel banners an `--agent-runs` ask, and a
   copied block then asks "Did you run it? type y", recorded in `confirmed_at`
   and the answer line (`user ran it; skip your run`) (#1092). `-q` is one
   sentence; `--body` (at most 16 KiB, also on `amend`, `""` clears it) carries
   commands and lists and is shown under the question (#928). The asker is `--session`, else
   `$AGENT_MANAGER_SESSION_ID` (set in every agent-manager pane); its name comes from
   `agent-manager sessions --json`. `--title`/`--brief` (or `zen-inbox brief`) store
   the task context for that session.
2. **watch** — a terminal named `cockpit` in group `chief` runs `zen-inbox watch`:
   one row per asking session (`name · #task title · n open · age · [status]`, `gate`
   when it has one). Each new decision (ask, gate, prod ask) or unread note posts one banner, never one
   per poll: title `zen-inbox · #<task> <task title>`, body the question's first line or the note title.
   macOS posts with `terminal-notifier` (Ping sound, click activates the terminal app
   from `$__CFBundleIdentifier`) and falls back to `osascript` when it exits non-zero,
   e.g. notifications are off for it (exit 3; `terminal-notifier -diagnose`); Linux
   goes through `zen-bell window-attention -n`.
   **Session picker** (`S`): `enter`/`a` switches account profile (same conversation),
   `p` provider (fresh conversation with handoff), and for a running session with a
   conversation `y` YOLO, `m` model, `e` effort (#1321): `agent-manager switch <id>
   --expect-conversation <c> --json` with one of `--yolo=<bool>`, `--model`, `--effort`;
   the restart resumes the same conversation (Codex reports its real thread as
   `previous_agent_session_id`) and the panel re-reads the row to check id, running,
   conversation and the new value. Enabling YOLO needs a typed `y`; only the user may
   change it (`ib.User`, or the cockpit `agent-manager user-terminal` verifies, checked
   at open, confirm and apply, in asynchronous commands). A busy session holds the change in memory
   (`YOLO on · waits for idle`), applied on the first idle poll; Nanduti's busy refusal
   keeps it waiting with retries after 5, 10, 20, 40 and then 60 seconds per refusal;
   a new request resets the delay, any other error drops it, and `x` cancels. Lost when the panel exits.
   **Where prod asks can be answered** (#1326): in a plain user terminal (`guard.Current`)
   or the cockpit verified by `agent-manager user-terminal`. Nanduti exports
   `AGENT_MANAGER_SESSION_ID` into every pane it launches, startup terminals included, so
   `guard.Current` alone refuses the cockpit; `openToUser` retries through
   `guard.YoloCockpit` + `am.VerifyCockpit` (no marker, an agent marker or ancestor, or a
   failed verification stays locked). The typed Approve `y`, sending staged answers,
   marking a command as run, and the YOLO checks verify in background commands so
   polling continues and keys wait through the verification screen. An explicit
   refusal locks prod asks until restart and drops staged confirmed picks.
   A timeout, command failure or invalid/incomplete response refuses the action,
   keeps the existing access and staged picks, and permits a fresh check next time.
   A pending YOLO change is dropped if its apply-time verification fails.
   The marker's presence or absence proves nothing beyond what `guard.Current` already says.
3. **session screen** — per task a context block (`#task title`, the brief, `asked by
   name (group, repo) · status · age`; without a brief just `#task` and the asker),
   then the questions in ID order.
4. **answer** — Answer walks the open questions one screen each: `a`-`d` pick, `f`
   free text (a textarea, `ctrl+d` sends, `esc` keeps the text as a draft), `s` skip, `t` talk, `v` view full, `esc`
   the session's decision list; `?` opens the screen's keys in a centred box (`q`, `esc` or `?` close it; arrows, `j` `k`, space, pgup and pgdn scroll it; the screen under it does not move) and the footer lists the screen's keys. Answers are
   staged with the decision's `rev` and kept as drafts (see Drafts under Panel); a
   review screen offers Send / Send with note (`n`: one note for the batch, stored on every answer, printed once after the answers in the delivered message; empty = plain send, esc back) / Change one / Cancel. A non-empty note sends now, ahead of open asks in the task, and closes the asks skipped in that walk as `answer_kind note` (held, stored and retried like an answer, rendered `closed by your note (no option picked)`); answers and closures go out in one message, and `Left open: <ids>` lists only the open non-prod asks that remain (skipped `--manual` asks, asks never staged). `--prod` and `--manual` asks never close by a note, and a skipped ask amended since staging stays open and is asked again (#1109, #1132). The open session updates live: an amended question shows
   its new text, a staged answer to it goes stale and is asked again before the
   review, one answered elsewhere shows `answered elsewhere: <answer>` and leaves the
   walk (the db records no answerer, so it names the answer), and new questions join
   its end. At Send the `rev` check stays the backstop: one closed elsewhere is
   reported and skipped, one amended is shown again. Talk opens `tmux display-popup`
   on the agent's session, then a multi-select resolves the decisions it settled (as
   `talk`, optional note); the rest stay open. A talk returns to where it started
   (the walk, the session menu, or Review all); the popup is checked before the agent is told.
5. **flush** — when the session's last open non-prod decision in a task closes (answer,
   resolve or withdraw), that task's held answers are sent as one message; open asks in
   other tasks and open `--prod` asks never hold them (#871):

   ```
   [zen-inbox] Answers to your decisions:
   580.1 <question> → b: <option text>
     Note: <note>
   580.2 <question> → free text: <text>
   ```

   Talk-resolved and withdrawn decisions are left out. Questions are clipped, then
   dropped, when the message nears agent-manager's send limit (`SendLimit`: read once
   from `agent-manager limits --json`, 8000 bytes when that fails, at most 124 KiB
   since the message is one argv string). A chief chat over it is refused, unsent,
   and the draft stays in the box. The message
   goes to the asking session while it is live, else to the one live session with its
   name; an asker that is only down keeps the answers `waiting` (see Waiting).
6. **delivery check** — see Stuck paste below.

## Panel

- **Drafts (#711).** Every staged answer (pick, free text with its text, skip) is
  written to `decision_drafts` as it is staged, so esc, the list, a talk, a restart
  or a crash keep it. Writes run off the UI thread, one batch at a time so they land in
  order; the panel mirrors the table, and a poll that started before a local change
  (`draftGen`) never overwrites it. Answer resumes at the first question with no
  draft, or the review when all have one. The store drops a draft when its decision
  closes (`closeOne`); an amend keeps it behind the decision's `rev`, and the panel
  shows it as `changed: review` and asks that question again before the review, so
  it is never sent unconfirmed (#838). A send clears the session's drafts. An `Approve` on a `--prod`
  ask is never written (store and panel both refuse), so after a restart it is asked
  again with its y/N confirm. Cancel and esc keep drafts. Esc on free text keeps
  non-blank typed text as that question's draft (blank stages nothing). `q`, esc on
  the list and `ctrl+c` quit only after the queued writes land; a second `ctrl+c`
  quits at once.
- **Decision list (#838).** Esc in the walk (and `l`) opens the session's decision
  list, `<name> · decisions · k/n drafted`: every open question with `○` none, `●`
  pick or free text, `–` skipped, and `· changed: review` on a draft amended since.
  Decisions a pass showed that closed since (withdrawn, answered elsewhere, talk) sit
  below, dimmed, `× id  question · state`; that memory is per cockpit run, not kept
  across a restart. `enter` opens a question on its draft (cursor on the pick, free
  text prefilled, `draft: …` under the question); esc there returns to the list with
  the cursor on it; esc on the list goes to the cockpit list (from the review's Change
  one, back to the review). Each session row shows `k/n drafted` after `n open`, and
  Review all shows each draft.
- **Moving in the walk.** `←` or `shift+tab` shows the previous question of the pass
  (from the review, the last one) with the cursor on its drafted option, and free
  text reopens with its text; `→` goes forward without changing anything (on the
  last question it opens the review once every question has a draft, else stays).
  After answering, the walk goes on at the first question with no draft. The walk
  footer drops `t talk · v full` (still menu items) when it would take more than two
  rows.
- **Busy loader.** A send, retry, resolve or talk runs off the UI thread; while it runs
  the panel shows a spinner screen instead of freezing,
  and polls keep running.
- **Cockpit layout (#785).** Every screen has a header row on top and its key footer
  pinned to the last rows. The header is `cockpit · » <busy text> ⠋` while busy,
  `cockpit · ✕ delivery failed · name · r retry` on a failed delivery,
  `cockpit · ◷ name has stopped · n queued · sends when back` while something waits, the chief
  message status, else counts: `cockpit · n open · k prod · ✉ u unread · h held`
  (`all clear` when none). The list shows labelled groups, most urgent first:
  `Failed delivery` (retry rows with the reason), `Waiting · sent when the session is
  back` (see Waiting), `Threads` (one per task, see
  Threads below), `No task` (notes without a task), then `Held` (answers waiting for the session's
  open asks in the same task; not selectable; the thread header shows `held: N open`). The `Inbox · all clear` row is always first; its
  empty list shows `All clear · nothing to act on` and `last item closed <age> ago`
  (latest decision close or note read) centred.
  The list footer is one row of keys for the row under the cursor (`enter open` /
  `a answer` on a session, `enter retry` on a failure, `enter open · m read|unread ·
  f reply` on a note) plus `r retry`, `c chief`, `M all read`, `? help`, `q quit`;
  when the row is too narrow it drops whole keys by rank (↑↓ first, the focused key
  last), never a cut word. Other screens wrap whole keys onto two rows. Keys are
  bold, labels plain. A success flash (`» sent …`) tops the list for a few seconds;
  polls clear it.
- **Code blocks (#864).** Fenced blocks render on a tinted background with no
  border characters beside the code (a drag-select copies only code; the context
  `│ ` gutter is dropped on those lines). Each has a `[n] copy` header, numbered in
  screen order on notes, the session screen, the walk, View full, Review all and the
  thread. A `--prod run` ask shows its `--cmd` as a block under the question, so it
  copies byte for byte (the y/N confirm keeps its own wrapped text). Each block is
  rendered alone at a wide width first, so a line longer than the pane breaks only
  at the pane edge, never at a word wrap. `y` then `1`-`9` copies that block's
  raw source by OSC 52 (plus `pbcopy` on a local Mac) and toasts `copied n`; another
  key cancels, an out-of-range number does nothing. No click-to-copy: the panel
  already captures the mouse, and a click target would not survive a drag.
- **Quota (#790, #1325).** `zen quota collect` (`zen/crates/zen/src/quota.rs`)
  atomically writes `~/.cache/zen/quota.json` for every provider with `enabled: true`
  in `agents/routing.json` that has a collector in its `COLLECTORS` table (one fn per
  provider; an enabled one without it shows `<id> ?`). Claude reads the statusline's
  `claude-quota.json`; Codex reads the newest `rate_limits` with `limit_id` `codex`
  from the last 256 KB of `~/.codex/sessions` rollouts modified in the last 2 days.
  No network, no provider process; Codex updates only when a turn runs, so it lags
  like Claude and the stale marker covers it. The panel runs the collect at most every
  30 s (own timer, in the load command) and reads `quota.json` each poll, falling
  back to `claude-quota.json` while it is missing. The header shows each provider
  on the right: `claude 5h 42% · resets 15:20 · week 63% · resets Fri`, yellow from
  80 %, red from 95 %, `5h reset` once `resets_at` has passed, dimmed with
  `· <age> old` past 15 min, `<id> n/a` for a missing source, `quota n/a` when
  nothing is readable. A provider at 100 % (or with `rate_limit_reached_type`) adds
  a red `⚠ <id> limit hit · back 15:22`; the warnings come first and survive any
  width by clipping the left text, while the providers shorten, then drop from the right.
- **`c` message chief.** On the list, `c` opens a multi-line compose box sized to the
  pane (crush-style): `ctrl+d` sends (as in free text), `enter` adds a line, `esc`
  cancels and keeps the draft for the next `c`. Sending runs `zen-chief --json`
  (`scripts/chief.py`, the same script shells use), which finds the one live session
  named `chief` and queues the message with `agent-manager send --from zenha`. The
  status row then shows `✉ chief · message <id> queued`, polled with `zen-chief
  --status` until `delivered` (or `dropped`/`answered`), and clears 6 s later. With no
  live chief (zen-chief exit 3), or one whose agent has exited, the chat is stored
  `waiting`, the box clears and the flash says it is kept (see Waiting); any other send error (several chiefs, a refusal, a timeout)
  stays in the box with the draft. `message-status` is
  scoped to the sender: if agent-manager cannot report a message sent with `--from
  zenha` (not verifiable from inside an agent session, which refuses `--from`), the
  third empty poll shows `sent` rather than `delivered`.
- **`r` retry.** On the list, `r` retries the first failed delivery, else the first
  waiting one; `enter` or `r` on a `retry <session>: n answer(s)` or `waiting …` row
  retries that one. It runs `zen-inbox retry`'s
  path, including the delivery check.
- **Markdown (#611).** Question, body, context, option and brief text render through
  `zen-tui`'s `md.rs` with a cut-down style on ANSI-16 colour indexes, so the
  terminal's own palette applies; no margins, and under `NO_COLOR` (Ascii profile)
  no escape bytes at all. Lines are hard-wrapped (`ansi.Hardwrap`, escapes carried
  across breaks) so none exceeds the pane. Renders are cached per decision id, `rev`,
  field and width, and the cache is bounded.
- **Scrolling on every screen.** When a body outruns the pane it scrolls by half a
  page: `pgup`/`pgdn` everywhere, `ctrl+u`/`ctrl+b` and `ctrl+d`/`ctrl+f` except in
  the text inputs, `j`/`k` or the arrows one line on View full, and the mouse wheel
  (3 lines a notch). Elsewhere `j`/`k` move the menu cursor. The walk keeps its
  scroll position across View full.

## Prod-action asks (#680)

`zen-inbox ask <task> --prod <action> --repo R --branch B --sha S [--context …]
[--title … --brief …]` files an approval for one prod action. zen-inbox writes the
question `<action> <repo> <branch>@<sha12>?` and the options `Approve`/`Hold` with
rec `a`; `--prod` refuses `-q`, `-o`, `--rec` and `--gate`, needs all three
bindings, and `--sha` must be 40 lowercase hex (exit 2). The bound fields live in
`prod_actions`, so tools match on them, never on the question text. Amend is
refused (withdraw and re-ask), so the bindings cannot drift from the question.

**One open push ask per repo and branch (#1408).** `--prod push` closes every open push
ask for the same repo and branch (`withdrawn`, with `replaced_by` set to the new id) and
files the new one in the same transaction. The new context starts with `Replaces 1331.12
(#1331)`, plus `; also covers #1290` for tasks whose asks the old one had replaced. The
same commit as the open ask files nothing when the new one adds no context, body or file:
it prints the open id, with a line on stderr, exit 0. The answer then goes only to the
session that filed the open ask, so the second one has to look the id up. When it does add
something, such as the hook's `force push over …`, it replaces the open ask and keeps that
one's context and body under `From <id>:`. Lines that start with `force push over` go
first, above `Replaces …`, and the confirm screen shows them too. A merged body over 16 KiB
keeps the new body and adds `From <id>: see that ask`. For the same commit the old ask's
files are copied over as well, within the usual caps; the context says how many stayed
behind. An answered ask is never touched, and only `push` replaces. Another session's
asker gets one message: `1331.12 was replaced by 1408.3; check that your commit is in it.` If
that send fails or the asker is down, the ask is still filed, stderr says so and Delivery
lists the message. zen-inbox does not compare the commits. `show`, the panel and the approval refusals say `replaced by <id>`; an Approve given
while the ask is replaced is refused like any changed ask. The panel names the replacement
on the next screen too when it learns of it from its own Send, talk or retry.

**Release asks are checked against the repo's release branch (#1408).** `--prod release`
reads `branches.target` from `zen-release.json` in the repo's git dir: the current
directory's repo when its main checkout's folder is called R, else the checkout with that
name in the vault's `config/zen-merge.json` (`repos`) or `config/zen-flow.json`
(`repos.release_routine`). Another branch exits 2 (`task-flow releases to prod, not dev`).
With no saved target it follows `zen-release`: `prod` when the repo has local `dev` and
`prod` branches, else `main` or `master`. A repo that is not found is allowed, with a
warning on stderr; an unreadable config exits 2.

`zen-inbox approval use <id> --action A --repo R --branch B --sha S [--by who]`
checks and consumes it in one `BEGIN IMMEDIATE` transaction; `approval check` does
the same matching without consuming. Valid means answered, kind `pick`, option text
exactly `Approve`, unused, and the same action, repo, branch and sha; talk-resolved
and free-text answers never count. Exit 0 valid or consumed, 1 rejected with a
one-line reason on stderr, 2 usage, 4 db. `--by` defaults to
`$AGENT_MANAGER_SESSION_ID`, else `user`. zen-release is the consumer; see
[[release-tooling]].

**An approval lasts 12 hours (#1408).** Every kind can be used until 12 hours after its
answer; then `use` and `check`, by id or `--match`, exit 1 and change nothing: `approval
1408.3: approved at 2026-11-10 08:00 -03:00, and an approval lasts 12 hours; file the ask
again`. A time that is missing, unreadable or over 5 minutes ahead of the clock is refused
too. `--match` passes over expired approvals. A used release has 12 hours from its use to
push; then `approval pending` drops it, `approval push` refuses (`used at …, and a used
release can push for 12 hours; file the ask again`) and the pre-push hook asks for a
`--prod push` ask for the exact tip.

`approval use|check --match --action A --repo R --branch B --sha S` takes no id
(an id together with `--match`, or neither, is exit 2). In one `BEGIN IMMEDIATE`
it picks the oldest decision whose `prod_actions` row matches all four fields and
that is answered `pick` = `Approve`, in time and unused; `use` consumes it, `check` never
does. None → exit 1, `no approved unused ask for <action> <repo> <branch>@<sha12>`.
Concurrent `use --match` calls on one approval: exactly one wins.

`approval pending --repo R --branch B` is read-only: one `<id> <approved sha>` line
per release ask answered `Approve`, used in the last 12 hours and not yet pushed, oldest first; exit 1
when none. `approval push <id> --repo R --branch B --sha S [--by who]` records S as
that release's one push (`pushed_sha`, `pushed_at`, `pushed_by`, default
`$AGENT_MANAGER_SESSION_ID` else `user`) in one `BEGIN IMMEDIATE`; not answered
Approve, not used, already pushed, or a repo/branch mismatch is exit 1. The pre-push
hook checks the pushed content against the approved sha before calling it.

`approval open [--json]` is read-only too: one `<id> <approved|used> <action> <repo>
<branch>@<sha12>` line (a run: `<id> approved run in <repo>: <cmd>`) per prod ask
answered `Approve` in the last 12 hours that is unused, or a used release not yet
pushed; exit 1 when none. zen-rotate holds a restart while it lists anything; see
[[agent-rotation]].

`zen-inbox ask <task> --prod run --repo R --cmd "<exact command>"` (#736) files an
approval for a script or migration run against prod. It binds the repo (the main
checkout folder name) and the command string, no branch or sha. `--cmd` and `--repo`
must be one line of text that shows as it is, so the panel shows exactly what runs: no
control, format or line-separator character, no space but ASCII space, and none that
draws as nothing or as a space (`is_blank_looking` in `text.rs`: U+2800, the Hangul
fillers such as U+3164, variation selectors, the other default-ignorable or blank code
points, and letters the panel draws with no cell (Hangul vowels and finals U+1161–11FF
and U+D7B0–D7FB, a few Indic ones); so an emoji spelled with U+FE0F and Korean typed in decomposed
form are refused too), and no combining mark without a letter or number under it. The
refusal is exit 2 and names the flag, the code point and its position. Accented text
passes. `zen-tui/tests/drawn.rs` checks that all that passes is drawn. An ask filed
before a character was refused cannot take Approve (Hold works), its approval cannot be
used, and `approval open` leaves it out. The question is `run in <repo>: <cmd>?` and the
y/N confirm prints the whole command, wrapped. `approval use|check <id> --action run
--repo R --cmd C`
(or `--match`) consumes it only when the command matches byte for byte, once.
`--cmd` with any other action, or `--branch`/`--sha` with `run`, is exit 2.

Both serve the global `git/hooks/pre-push` gate (#703, #788): an agent, force or
delete push to `prod`/`main`/`master` runs `check --match` for every gated ref, then
`use --match` for each. zen-release's own push passes once on its used approval via
`approval pending` and `approval push`; no file in the repo grants anything. See
[[release-tooling]].

### Only the user answers one (#691)

- **CLI refusal.** The store refuses every close as `answered` (`answer` pick or
  text, `resolve`, `CloseRaw`) of a decision with a `prod_actions` row, inside
  `closeOne`'s `BEGIN IMMEDIATE`, unless `Inbox.User` is set: exit 1, `<id> is a
  prod-action ask; answer it in the decisions panel`, row left `open`. `withdraw`
  is unchanged (the asker's own, or `--force`). Chief can no longer record a chat
  "Approve" with `answer`.
- **The bit.** `Inbox.User` is an in-process field; only the watch panel sets it, from
  the guard at panel start. No flag, env var or file reaches it.
- **Guard (`zen-tui`'s `guard.rs`).** Refuses, with the reason, when any of
  `AGENT_MANAGER_SESSION_ID`, `AGENT_MANAGER_AGENT_PID`, `CLAUDECODE` is non-empty,
  or when walking parents with `ps -o ppid=,comm= -p <pid>` finds a `claude` or
  `codex` comm. A `ps` error or a walk past 256
  levels refuses (fail closed). Gemini runs as `node`, so only the env check
  catches it.
- **Refused panel.** Everything else works; a prod ask shows `prod approvals only
  from the cockpit terminal (<reason>)`, its menu is Skip / Talk / View full /
  Back, `a`-`d` and `f` do nothing, and Talk's resolve list leaves it out.
- **Confirm.** In a passing panel, Approve (`a` or enter) opens a screen with
  action, repo, branch and the full 40-char sha, and `Approve? y/N`. Only `y`
  stages the pick for the normal review → Send; any other key stages nothing and
  returns to the question. Hold, free text and talk need no confirm.
- **Out of scope.** Deliberate bypasses: `tmux send-keys` into the cockpit pane,
  `tmux new-window 'zen-inbox watch'` (escapes the agent ancestry), raw `sqlite3`
  writes, editing the source `./link-bin` builds. The cockpit terminal must
  not inherit an agent env var from the agentmgr tmux server's environment, or the
  guard refuses there too.
- **Accepted limit (#1428).** A panel that an agent starts detached from its own
  process tree, with the three marker variables removed, passes the guard and can
  answer a prod ask as the user. The guard stays as it is: it stops mistakes, not an
  agent that sets out to get round it.

## Manual-step asks (#929)

`zen-inbox ask <task> --manual -q "<the step>" [--body <markdown>] [--context …]`
files a step the user runs by hand, so it cannot be closed by reflex. A look,
phone or listening check is not one: it is a plain choice ask (`Works` / `Skip
it` / `Later`, `.claude/skills/zen-flow/human-part.md`). zen-inbox
writes the options `Done`/`Later` (rec `a` unless `--rec b`); `--manual` refuses
`-o`, `--gate` and `--prod` (exit 2). `decisions.kind` is `manual`.

- **Confirm.** Picking Done (`a` or enter) opens the confirm screen: the question
  and body again, then a pinned `Did you run it? type y`. Only `y` stages the pick
  for the normal review → Send; `↑↓`, `j`/`k` and `pgup`/`pgdn` scroll a long step;
  any other key stages nothing and returns to the question. The step's code blocks
  carry no `[n] copy` label there (`md.Unlabel`), since `y` confirms. A `y` on a step
  amended while the confirm was open stages nothing (`confirmRev`) and returns to the
  question with `changed: read it again before confirming`. Later, free text and
  talk need no confirm.
- **Only the user answers Done.** Inside `closeOne`'s transaction a pick of Done on
  a manual ask needs `Inbox.User` (the bit prod asks use): from the CLI it is exit 1,
  `<id> is a manual-step ask; confirm Done in the decisions panel`, row left `open`.
  `answer <id> b`, `--text` and `resolve` work as on any ask. A panel inside an
  agent session shows `Done only from the cockpit terminal (<reason>)` and ignores
  `a`.
- **Never a draft.** Like a prod Approve, a staged Done is kept only in the pass
  (store and panel both refuse to write it), so a restart asks it again with its
  confirm.
- **Record.** The close stamps `decisions.confirmed_at`; the delivered line reads
  `929.1 <question> → a: Done (confirmed)`, and `--json` carries `kind` and
  `confirmed_at` (only on asks with a kind).
- **Marker.** `MANUAL · ` leads the session row and the Inbox row, `MANUAL` sits in
  a thread header, and the question line reads `929.1 manual  <question>`.
- **Amend.** `-q`, `--body`, `--context` and `--rec` amend as usual (the staged
  answer goes stale and is asked again); `-o` is refused, so the options stay fixed.
- Unlike prod asks, an open manual ask holds its task's other answers, as any ask does.

## Asks that wait for a step (#1408)

`zen-inbox ask … --after <id>` files an ask that makes sense only once another has
run, so the user is not asked to test something before the step that installs it. For a
prod step "has run" means its approval was used, which comes before the result: a push or
deploy can still fail. The ask it opens then says so in its context, and whoever ran the
step withdraws that ask when it failed. The code is `zen/crates/zen-inbox/src/after.rs`.

| Step | Has run when | Never runs when |
| --- | --- | --- |
| `--prod push`, `run`, `deploy` | its approval is used | Hold, or 12 h pass unused |
| `--prod release` | the pre-push hook lets its push through (`pushed_at`) | Hold, 12 h unused, or used and not pushed in 12 h |
| `--manual` | answered Done | any other answer |
| `--agent-runs` | its asker calls `zen-inbox ran <id>` after an Approve, or the user marked it as run in the panel | any other answer, or no option starts with "Approve" |
| any other ask | it is answered, "Later" too | – |

Withdrawn, deleted for good and replaced steps never run either; a replaced one names
the ask that took its place.

- **Hidden.** The ask has `status = 'blocked'`, so every reader of `status = 'open'`
  skips it: no row, bell, phone push, count or thread entry, and it holds back no
  answer of its session. `list` adds `9.2 waits for 9.1: "…" comes after "…"`;
  `list --json` and `show` carry `after_id` and `after_question`. `show` heads it
  `[blocked until 9.1 has run]`, or `[never opens]` once it cannot, and both then say
  `9.2 was to come after 9.1` in place of `waits for`. `ran` on a hidden or
  unanswered ask exits 1 and says what to do next.
- **Opening.** The transaction that makes the step run turns `blocked` into `open`,
  sets `created_at` to now and raises `rev`; the panel rings then. A step that has
  already run opens the ask at once. No time opens one. In a chain a → b → c, c
  waits until b itself has opened and run.
- **Prod step.** The opened ask's context gets the line `After 7.1 "push r main@…":
  approval used, result not checked`, below a force push warning and `Replaces …`. An ask
  filed after the approval was used opens at once, without the line.
- **Approval time.** The 12 hours of a hidden `--prod` ask begin at its answer.
- **Never.** The ask stays hidden and its asker gets one message to withdraw or refile
  it (`after_told` holds the reason it heard). A session that is down hears it on a later
  pass. For an asker that is gone, or whose name two live sessions share, the message
  becomes a `refused` entry in Delivery, and the panel's pass says so. The entry closes as
  `outdated` when the ask opens, is withdrawn, or stays hidden for another reason.
- **Not reported.** An approved `--agent-runs` step whose asker has not called `ran` 12
  hours after the answer: the hidden asks stay hidden, and each asker gets one message.
  `ran` still works after that, so a step that has not run yet can be left alone. The
  delivered Approve ends `then run: zen-inbox ran <id>` when an ask waits for it.
- **Refused at filing.** An unknown id, a step that can never run, and a circle.
- **Push asks.** A hidden push ask neither replaces nor is replaced. When it opens it
  replaces the open one of its repo and branch, unless one filed later for another
  commit is open: then the hidden one closes as replaced by that.
- **Changing one.** `amend`, `attach` and `withdraw` work; answering, `resolve` and
  `delete` do not, and a step that a hidden ask waits for cannot be deleted.
- `zen-am-prune` keeps a session that has a hidden ask.
- An open ask holds back the answers of its session and task, but not the answer of the
  step it was filed after, nor those still held beside it: one Send that answers a
  question and the step sends both. Answers given after the step's went out wait for the
  open ask as usual.

## Notes (#707)

A second channel from chief to the user: a note is a short message that is not a
decision (a task finished, something very important). `zen-inbox note [<task>]
--title "<one line>" [--body <markdown> | --body -]` prints `n<id>`; the sender must
resolve to the session named `chief` or hold a note grant (else exit 1: a guard
against mistakes, not a security boundary). Titles are one line of at most 120 characters, bodies at most
16 KiB. IDs are a global `AUTOINCREMENT`, never reused, separate from decision IDs.

- **Visible** means unread, read within 24 h, or with a reply in flight or failed;
  `zen-inbox notes [--all] [--json]` lists them newest first. Each insert prunes notes
  read over 30 days ago. `zen-inbox read <id>... | --all [--unread]` marks them.
- **Panel.** Notes with a task sit in that task's thread (Threads below); the rest
  under a `No task · n unread` header, one
  row per note (`● title · sender · #task · age`, bold unread, dim `○` read, `↩` once
  replied). Enter opens the note screen (header, title, markdown body cached per note
  id and width, then each reply in order as `↩ [n · ]age: text`), which scrolls like View full. `m` toggles read on the
  list row or the note, `M` marks every visible note read; opening never marks read.
  Notes bind none of `←`, `→`, `shift+tab`, `l`.
- **Fold (#801).** `z` on a `No task` note row collapses the group to one selectable header,
  `No task · n unread` (yellow) or `No task · all read` (dim); `enter` or `z` on it expands.
  New notes still raise the count and the banner. The state persists in
  `~/.cache/zen/inbox-panel.json` (`notes_folded`), not the db, so there is no migration.
- **Reply.** `f` opens the textarea; `ctrl+d` sends a reply, as many per note as you like, through the
  answer send path (`agent-manager send … --from zen-inbox`, the refusal fallback, the
  30 s timeout and the stuck-paste follow-up) as `[zen-inbox] Reply to your note n12
  (#707 <title>):` (`Reply 2 to …` from the second on) plus the text, cut at a UTF-8 boundary under the send limit. Schema v9 keeps every reply in `note_replies`; `notes.reply` and the delivery columns
  track the latest. A new reply waits while the latest is `sending` or `failed` (retry
  it first), and is refused while it is `waiting` (`n12 has a reply waiting for chief; it
  is sent when chief is back`). The claim runs in one `BEGIN IMMEDIATE`, so two panels never overwrite
  each other's delivery state. The target is the one live session named like the sender (as `zen-chief`
  does), falling back to the stored id only while that session is alive; several live
  fail the reply, none keeps it `waiting` with the note unread (see Waiting). The send stores `message_id` first, then marks `sent`; a
  retry that finds a `message_id` asks `agent-manager message-status` and marks `sent`
  without resending unless the status is missing or `dropped`. Success marks the note read; a failure keeps the reply and its error, shows
  a `retry reply n12` row and the `✕ delivery failed` status, and `r` / `zen-inbox
  retry <session>` resend it (answers first; a `sending` claim whose `claimed_at` is older than 60 s counts).
- **Header and bell.** Unread notes count in the header (`✉ k unread`). Notes never
  ring zen-bell and refresh like decisions, on the db write.
- **Grants (#1258).** A routine session (zen-report's spawned `report-*` jobs) posts its
  own note through a one-use grant: `zen-inbox note-grant <session id> [--task N]
  [--expires DUR]` prints `g<id>`. Only chief or a caller with no
  `$AGENT_MANAGER_SESSION_ID` issues one (another session: exit 1); default lifetime
  12 h (Go duration). `note` from a non-chief session consumes the oldest unused,
  unexpired grant for its session id (and its task when the grant names one) in the
  same `BEGIN IMMEDIATE` as the insert, so a grant is never used twice; the note keeps
  the session's name as sender and the grant records `note_id`. `note --session <id>`
  naming another session than the caller's is refused, so a session cannot post as
  chief. Schema v18 adds `note_grants` (session_id, task, issued_by, created_at,
  expires_at, used_at, note_id); each note insert prunes used and expired grants.
  A reply to a routine's note targets that session by name, so once it archived
  itself the reply waits (see Waiting).

## Threads (#861)

Everything about one task ID is one thread: its asking sessions, its visible notes
with their replies, and in the thread screen also its closed decisions and chats.

- **Key.** The task ID only; no board lookup, no merging of related tasks. A session
  asking for several tasks sits under its oldest open decision's task. The title is
  the task's newest `decision_briefs.title`.
- **List.** One `Threads · n` group. A thread with one row shows it flat; otherwise a
  header `▸ #task · n open · k unread · m items · age · title` (only the title
  is cut), bold with open asks or unread notes, red with a prod ask. Order: prod ask,
  open ask, unread notes, newest activity. Collapsed by default; `z`/`→`/`←` toggle,
  expand, collapse (`←` on a child collapses its parent). Expanded children are the
  usual `s:`/`n:` rows indented, notes without `#task`, so their keys are unchanged.
  `enter` on a header opens the thread, `a` answers its first session (prod first),
  `m` marks its notes read. Expanded tasks persist as `threads_open` in
  `~/.cache/zen/inbox-panel.json`; a poll keeps the cursor on its row, or on the
  thread a row folded into.
- **Thread screen.** `#task title` with `n open · k unread · m entries`, the brief
  (dropped first when rows run short), then the timeline oldest first (created time,
  then decisions, notes, chats, then ID): notes with replies, decisions with their state
  (`open`, `→ b: …`, `free text: …`, `held`, `talk`, dim `withdrawn`), chats as
  `✉ you → chief · age · status`. It opens at the first unread note or open ask, else
  at the end, and marks nothing read. `tab`/`shift+tab` move the `›` focus; `enter` opens
  the note (esc back to the thread) or walks the open ask (esc → decision list →
  thread); `f` replies to the focused note, else the newest; `m`, `a`, `c`, `T`, `g`/`G`.
  The panel reads `Thread(task)` only while a thread is open.
- **Re-file.** `zen-inbox refile <note> <task|->` (prints `n12 → #860`; `-` clears; a
  task that is not digits exits 2) or `T` on any note, a one-line input. Last write wins.
- **Chats.** `c` on a thread row, child or thread screen sends `[#task title] text`
  through `zen-chief`; every `c` send is stored in `chats` (task blank elsewhere) before
  the send (`sending`, claimed), then gets the message id and `queued`, `waiting` when
  chief is down, or `failed` with the error; status polls mirror
  `delivered`/`dropped`/`answered`/`sent` into the row. The timeline shows a waiting one
  as `✉ you → chief · 5m · waiting for chief`.

## Pictures (#1399)

A note or ask can carry pictures: files copied in with `--attach` or `zen-inbox attach` into
`~/.cache/zen/attach/<owner>/` (table `attachments`, schema v19), and `mermaid` fences in its
body. The row shows `▣ n`; `o` in the panel runs `zen-view <id>`, which builds one offline HTML
page. Commands, types and caps: `zen/README.md`, "Attachments".

- Agents attach by default when a picture is cheap and shows what words do not (screen changes,
  flow decisions, visual choices); status, pushes and text-only changes get none. The full rule
  is in the zen-flow skill (Decision inbox → Pictures) and the chief, orchestrator, spec-writer
  and worker presets.
- It is guidance only: the tool requires no picture and refuses no item without one.
- Workers leave captures in `~/.cache/zen/proof/<task>/` and name them in `WORKER_DONE`; whoever
  files the note or ask attaches them, or they stay in that folder.
- A `--prod` ask takes pictures when filed; `attach` on it later is refused.

## Waiting (#933)

A message whose target is down is kept as `waiting` and sent by zen-inbox itself once
the target is back, instead of failing for a manual retry.

- **Down** is "cannot receive now, can come back". By name, for `c` chats and note
  replies: no live session has the name (`chief`, or the note's sender). By id, for
  answers: the asking session is listed by `agent-manager sessions --json`, not
  archived, and `am.Status` is `gone`. An asker that is archived or not listed is
  gone for good and stays `failed`, as do several live namesakes, refusals, timeouts
  and an agent-manager that cannot list sessions.
- **An exited agent (#1444)** is down too: its window is open and the list says running,
  but nanduti refuses the send (`is not running (its agent has exited)`, `is not running;
  revive it with`). The item waits as `<name>'s agent has exited`, which the panel reads out as `<name> has stopped`. Every pass asks again
  without a Delivery entry, a flash, a pace slot, a backoff or a give-up. `whether … is
  running is not known` is a transient refusal, retried as before.
- **`B` brings chief back.** It runs `agent-manager revive` for the one session named
  chief, only on that key (list, Delivery, thread, note, or `enter` on anything waiting for chief) and only while something waits
  for a chief that stopped; a failure is told in plain words. The pass then sends what
  waits. No other session is revived from the panel. `R` on `waiting chief` sends
  all of it now, oldest first.
- **Answer target** (flush, `retry`, the pass): the stored session id while live, else
  the one live session with the asker's stored name, else waiting or failed as above.
  `Inbox.Self` applies to the resolved target.
- **The pass** (`inbox.Pass`). The panel runs it at start and every 15 s
  (`chiefPassEvery`); `zen-inbox retry --waiting` runs one from the CLI and prints a
  line per item sent or left waiting (exit 3 when a send failed). With nothing
  waiting it runs no external command; otherwise it lists sessions once and makes no
  send attempt to a target that is still down. Order: answers as one message per
  session, note replies oldest first, then the oldest chat; at most one message per
  target per pass, so a queue stays under agent-manager's five a minute and in order.
  It never sends to the caller's own session. A send that finds the target down again
  goes back to `waiting`; any other failure is `failed` and stops that target for the
  pass.
- **Exactly once.** Each item is claimed in one `BEGIN IMMEDIATE` before its send
  (`sending`): answers and replies with their existing claims, chats with
  `chats.claimed_at`. A chat claim older than 60 s is taken over. A chat written
  while others wait or are being sent is stored `waiting` behind them, chief live or not.
  No chat is claimed while another panel sends one, nor a reply while an earlier one to
  the same session is being sent, so two panels keep the order.
- **Late marker.** A chat or reply delivered 10 minutes or more after it was written
  carries its age: `[#task title] (written 3h ago, queued while chief was down) text`,
  and `… (#707 title): (written 3h ago)` on a reply's header line. Answers carry none.
- **Panel.** The `Waiting` group has one row per target and kind: `waiting <name>: n
  answer(s) · <reason> · <age>`, `waiting reply n12 to <name> · …`, `waiting chief: n
  message(s) · …` (age of the oldest); `enter` or `r` retries it now. The header shows
  `◷ <name> has stopped · n queued · sends when back` (`B brings chief back` for a chief that
  stopped; `<name> +k` for more targets) below
  a failed delivery; once the oldest item is 15 minutes old it turns red, `✕ <name>
  stopped <age> · n queued · r retry`, and one banner per target per outage is posted
  (`zen-inbox · <name> still down`), none from an SSH panel. Queueing never rings. A
  pass that delivers flashes `sent to <name>: n answers`.
- **CLI.** `answer`/`resolve`/`withdraw`/`retry` print `waiting: <reason>; the panel
  sends <ids> when the session is back` and exit 3; `list` prints `waiting · <name>:
  <ids> (<reason>)`, `--json` shows `delivery: "waiting"`, `notes` shows `reply
  waiting`. `retry <session>` also takes that session's waiting answers and replies.
- **Limits.** The panel is the automatic sender: with none running, items wait until
  one starts or `retry --waiting` runs. A queued message cannot be cancelled. A chat
  the pass fails for another reason is `failed` and only flashed; it has no retry row.

## Delivery (#1007)

agent-manager marks some delivered messages `dropped` (upstream #1150): on 2026-11-24
all five drops had `delivered_at == dropped_at` and the body in the recipient's
transcript. zen-inbox keeps its own log so real losses are told from false drops and
can be resent, before agent-manager prunes its ~12 h of `session_inbox` rows.

- **Table** `delivery_log` (schema v15): kind (`lost`, `false_drop`, `refused`,
  `held`, `unverified`), source (`am_inbox`, `zen_inbox_send`, `telemetry`,
  `status_poll`), source id, sender, recipient id and name, body (only when it may be
  resent), reason, sent/first/last seen, state (`open`, `resolved`, `dismissed`),
  resolution (`delivered_late`, `retried`, `resent`, `dismissed`, `auto`), closed at.
  `UNIQUE (source, source_id)`; the upsert never touches a closed row, so concurrent
  scans (panel tick, CLI, resume-watch) leave one row per message.
- **Reader** (`am.OpenState`): `file:…?mode=ro` plus `query_only`, a column check via
  `pragma_table_info`; any gap is `unavailable: <why>` and nothing from state.db is
  recorded. It never writes agent-manager's schema.
- **Proof of loss**: a dropped message to a Claude recipient is `lost` only when its
  body (first 200 runes, whitespace folded) is in no user turn carrying
  `[agent-manager] Message from` across the current, retired and released agent
  session ids' jsonl and any jsonl in those dirs or the cwd's dir written after
  `sent_at`, except a cwd-dir file named for another session's agent id (a sibling
  sharing the cwd; unclaimed files, e.g. a rotation's, still count). Found means `false_drop`, logged closed (`auto`) without a body; the
  Delivery screen counts them per week, the figure to cite upstream. pi/codex
  recipients and missing transcripts are `unverified`.
- **Held** is undelivered for 5+ minutes (a dialog, not running); it closes itself as
  `delivered_late`, or is `lost` when the recipient is archived or deleted.
- **Lost to a closed recipient**: an agent's message is forwarded by the scan (starter,
  else orchestrator, else chief); the user's words stay for `f` or `x`. Whose words is
  told by sender session and zen-inbox's own message ids, in doubt the user's. The claim
  lives in the open entry's `resolution`, so no schema change; `reason` is kept while it
  is set. Rules: `zen/README.md`, "Closed recipient".
- **Refusals**: zen-inbox's own transient refusals open one entry per message in
  a retry chain (`retry:<target>:<first_at>:<msgkey>`; the key is the caller's stable
  message id: `answers:SID:ID`, `chat:cN`, `note:SID:ID`, `reply:nN`, `tochief:SID:ID`,
  `resend:ENTRY`), closed `retried` by the next success to the target, left open on
  the 30-min give-up; a chat or answers send that ends `failed` opens one too. A later
  clean chat closes every open `chat:*` refusal, a clean note send the session's
  `note:SID:*` ones, both as `retried`.
  Agents' failed `send_session` calls in `tool_calls` (last 24 h) close when the same
  sender's next successful one lands within 10 min (upstream #1151 would retire most).
- **Withdrawn (#1408)**: the reader takes nanduti's `cancelled_at` and `replaced_by`
  when the columns exist. Such a message is never `lost` or `held` and never opens an
  entry; an open one closes as `withdrawn by <sender>`, `replaced by a newer message
  from <sender>`, or `returned to <sender>` (the recipient ended first and nanduti sent
  the sender a `bounce` notice), dated when it happened.
  The waiting notice is not `held`; a lost one is logged like any message. `resend`
  reads the message again first and refuses a withdrawn one in the same words, sending
  nothing.
- **Closed entries** lead with how and when they closed (local time). The home row
  stays as `Delivery · 0 open · n closed today` while any closed in the last 24 h.
  A narrow pane shows `replaced 23:21 · sender → recipient`.
  A closed row or entry drops the open reason and offers no `r`, `R` or `x`.
- **Selection** follows the message, not the row: one that closes by itself keeps its
  place and the cursor, greyed, until the user moves or leaves the list; `r` and `R` on
  it say why. An opened entry that closes stays on screen.
- **Cockpit**: a `Delivery · n open` row under Inbox while anything is open (red with a
  `lost`); its screen lists kind, sender → recipient, age, reason and a preview;
  `enter` shows one, `r` resends (recipient if live, else its one live namesake, under
  pacing, prefixed `(resent from the cockpit: …)`), `R` sends to chief at once,
  `x` dismisses, `a` shows closed
  ones. No bell. The chief status line and chat rows check `dropped` (or a failed
  status poll) against state.db first: `delivered` for a false drop, `lost · R in
  Delivery to resend` for a loss; an uncheckable drop is logged `unverified` with the
  chat text.
- **Held entries (#1431)**: `r` sends nothing while the message is still queued (a copy would
  arrive twice) and says what it waits on; `R` takes it back first, then sends chief the copy
  and tells the sender. When the take-back fails, or nanduti is typing it in, the panel's `R`
  sends anyway and says it may arrive twice; `resend --to-chief` sends nothing then. While a
  message waits for a chief that has exited, the panel's `R` leaves the others where they are.
  When `R` is what finds chief stopped, its entry stays open as `waits for chief` and is the
  stored copy: it counts in `waiting chief`, so `B` is offered, and the pass sends it once,
  oldest first among the chats. It is not a chat, since the words are an agent's and not the
  user's. A refusal that does not pass by itself ends the wait (the panel says why, the text
  stays in the entry), because the chats behind it would never leave. Scans, the forward of
  lost messages and the `lost` counts leave such an entry alone. The stored reason is as old as
  the last try, so the `waiting chief` row puts a chief seen stopped before it. nanduti decides
  claim against withdraw in one conditional update, so a message is typed in or taken back,
  never both.
  nanduti marks such a row `taken_back`; an open entry with this program's own mark stays
  open until its copy leaves, any other closes as `taken back by the user, sent by <sender>`.
  A dated routine session's still goes to chief by itself. Delivered meanwhile, it sends nothing and closes the entry
  as delivered late. With no `state.db`, or the row pruned,
  only an entry last seen `held` is refused.
- **Agents**: on `dropped`, run `zen-inbox delivery check <message id>` and resend only
  on `lost` (orchestrator and chief presets, zen-flow skill).
- **Retention**: closed entries are pruned 30 days after `closed_at`; open ones stay.

## Phone access (#830)

The phone works the cockpit through a second panel, never the desk pane:

```
phone (Blink/Termius) → Tailscale → sshd (key-only) → zsh → zen-cockpit → zen-inbox watch
```

- **Quiet panel.** `zen-cockpit` (`scripts/cockpit.sh`) refuses to run without
  `SSH_CONNECTION` and keeps `TERM` as the client set it. With it set, `watch`
  posts no banner, rings no zen-bell and sends no ntfy push (`am.Remote`): those
  belong to the desk cockpit. Everything else is unchanged.
- **Prod asks.** The phone may approve them: the guard checks env vars and the
  process tree for an agent, and an SSH shell has neither, so the y/N confirm
  works. `guard` is untouched. The trust is the SSH key.
- **Layout.** Goldens at 44x24 (`phone-*-44x24`) cover the list, the walk, the
  review, the decision list and the prod confirm (full 40-char sha wrapped).
- **Alert.** With `ZEN_NTFY_TOPIC` set, the desk panel POSTs once per new decision
  or unread note, next to the banner, to `${ZEN_NTFY_URL:-https://ntfy.sh}/$topic`.
  The body is counts only: `#<task> · <n> open` (`· PROD` for a prod ask) or
  `✉ <n> unread`; never question, option, brief or note text. `ZEN_NTFY_CLICK`
  sets the optional `Click` header. 5 s timeout, runs off the UI thread, a failure
  goes to stderr and is not retried.
- **Security posture.** Tailscale: private tailnet, optional ACL so only the phone
  reaches port 22. sshd: Remote Login for the user only, key-only. Key: Secure
  Enclave, so it cannot leave the phone. ntfy.sh: the topic name is the only
  secret and the body carries no content, so a leaked topic reveals only counts.
- **Limit.** The Mac must be awake; nothing here wakes it. Start the desk tmux
  server from a local terminal: one started over SSH leaks `SSH_CONNECTION` into
  every pane and silences the desk cockpit too.

Setup checklist (this Mac and the phone only):

1. Install Tailscale on both, one tailnet; optionally an ACL: phone → Mac:22.
2. Turn on Remote Login for the user only; in `/etc/ssh/sshd_config.d/` set
   `PasswordAuthentication no` and `KbdInteractiveAuthentication no` (sudo).
3. In Blink or Termius create a Secure Enclave key; add its public key to
   `~/.ssh/authorized_keys`.
4. Pick a long random topic; `export ZEN_NTFY_TOPIC=…` in `~/.zshrc.local`;
   subscribe in the ntfy app; restart the cockpit.
5. On cellular with Wi-Fi off: connect, run `zen-cockpit`, answer a test ask,
   approve a test prod ask.

## Delete (#1110)

`zen-inbox delete [ID]... [--task N] [--purge] [--dry-run] [--json]` takes notes
(`n12`), chats (`c151`) and closed decisions (`580.1`, gates `580.g`, `580.g2`) out
of the inbox. It hides by default (stamps `deleted_at`); `--purge` removes the rows
and their children (note replies; a decision's options, drafts and prod action). A
bare number or any other shape is exit 2. `zen-inbox chats [TASK] [--json]` lists the
visible chats newest first, which is where chat IDs show.

- **Anyone may run it.** No access guard; the guards are about row state.
- **Refused** (exit 1, nothing written): an open decision (`withdraw it first`); a
  decision whose delivery is `held`, `sending` or `waiting`; a `--prod` ask answered
  Approve, used or not (the audit trail); a chat or note reply `sending` under 60 s
  (`in flight; try again in a minute`); an unknown or already hidden ID (hiding twice).
  Allowed: `none`, `sent` and `failed` deliveries (the cleanup for a stuck one),
  withdrawn, Hold, free-text and talk-resolved prod asks, and a `waiting` chat or reply,
  which the delete cancels: reads skip hidden rows, so `Pass` and `retry --waiting`
  never send it.
- **Strict vs lenient.** Explicit IDs are strict: one failure writes nothing and exits 1
  with every reason. `--task N` takes every decision, note and chat of the task and
  skips what a guard keeps, listing each (`skipped 580.3: open; withdraw it first`),
  exit 0. Both can be mixed; a failing explicit ID stops the task rows too.
- **One transaction.** Checks and writes share one `BEGIN IMMEDIATE`, so a concurrent
  answer, flush, retry or pass lands before the delete (which then sees the new state)
  or sees the row gone.
- **Hidden means gone.** Every read skips `deleted_at != ''` (`list`, `show` which says
  `580.1 is deleted`, `notes`, `chats`, threads, the panel, the failed/waiting/held
  groups, `retry`, the flush, `Pass`, the `projects` backfill). Only ID allocation,
  `approval` reads and the delete itself read hidden rows. Hide leaves `read_at`,
  status and delivery alone; the 30-day prune of read notes still removes hidden ones.
- **IDs never come back.** Purge first writes the row's seq into `decision_seq`
  (`task, gate, seq`, a high-water mark); allocation takes the larger of `MAX(seq)` and
  the mark.
- `--dry-run` runs the same checks and prints `would hide …` / `would purge …`;
  `--json` is `{dry_run, deleted: [{id, kind, mode}], skipped: [{id, reason}]}`. No y/N
  prompt. No panel key and no undo yet.

## Task proposals

An agent's `zen-board add` stores a row in `task_proposals` (`zen-flow.db`) instead of
creating a task, so the board grows only on the user's pick. `board.py` creates that
table itself and never touches `user_version`, which `zen-inbox` owns.

`zen-board proposals ask` files one ask per proposal under the pseudo-task `proposals`
(`proposals.1`, `proposals.2`…), which gives one cockpit row, one thread and one Send
with no UI code. `apply` reads each answer with `zen-inbox show --json`, claims the row
(`asked` → `applying`) and then makes, folds or drops. A killed process leaves
`applying`, settled by hand with `proposals settle`. The `report-18` routine triages
first, then asks and applies; see the zen-flow skill.

## IDs

`<task>.<n>` with n = 1 + the highest n ever used for that task (withdrawn included);
gates `<task>.g`, `<task>.g2`, … in their own sequence. IDs never shift or get reused,
not even after `delete --purge` (see Delete).

## Storage

### Project tag (#1094)

Each decision and note leads with `{project} ● {type}` in the list rows and the walk,
confirm and note headers; the type (`note`, `decision`, `gate`, `human action` for a
`--manual` ask, `approval` for a `--prod` ask) replaces #1092's YOU RUN THIS / PROD
tags and has one fixed colour each, with no project the type shows alone. The project is the task's `☢️ Projeto`, never the asking
session's group. `zen-board project <task> --json` returns `{id, project, tag}`; `tag`
is the vault `projects[].tag` when set, else the project name (empty for a task with no
mapped project). v16 adds `task_projects (task, project, checked_at)`; an empty
`project` means the board answered "none". Every answer, that one included, is asked
again after 24 h; until the new one lands the stored tag keeps showing. The name's colour is
a hash into an 8-colour adaptive palette (`zen-tui`).

v17 adds `deleted_at TEXT NOT NULL DEFAULT ''` to `decisions`, `notes` and `chats`, and
`decision_seq (task, gate, seq, PRIMARY KEY (task, gate))`; the migration fills nothing.
It is additive: a v16 reader keeps working on a v17 db but shows hidden rows.

The board never blocks anything: `ask` and `note` file first, then start a detached
`zen-inbox projects <task>`; the panel also retries unanswered tasks off the render
path every 5 minutes (`zen-tui`). A lookup that fails or times out (8 s)
stores nothing and the row shows the type alone. `zen-inbox projects` with no task is the
backfill: every open decision and visible note without an answer. `ZEN_BOARD_BIN`
names the lookup binary; `ZEN_INBOX_NO_SPAWN` stops the detached start (tests).

`<vault>/config/zen-flow.db` (vault from `~/.claude/second-brain.json`, gitignored
there); `ZEN_FLOW_DB` overrides it for tests. Schema version in `PRAGMA user_version`,
now 20. Tables `decisions` and `decision_options` use generic names because the db is
meant to hold other zen-flow state later. v2 adds `decision_briefs (session_id, task,
title, brief, updated_at)`, keyed by session and task; `connect()` migrates inside its
`BEGIN IMMEDIATE` guard, so concurrent first opens are safe and a v1 reader keeps
working on a migrated db. v3 adds `prod_actions (decision_id, action, repo, branch,
sha, used_at, used_by)` and changes no existing table, so a v2 reader keeps working
on a v3 db. v4 adds `decision_drafts (decision_id, kind, option, text, rev,
updated_at)`, the panel's unsent answers, again without touching existing tables.
v5 adds `notes` (below), also leaving existing tables alone. v6 adds `prod_actions.cmd`
(default `''`), a run's exact command; a v5 reader still works on a v6 db (it names its
columns) and can never consume a run ask, since its checks need a branch and sha.
v7 adds `notes.claimed_at`: `replied_at` is the user's reply time, written once; a send
claim and every retry set `claimed_at`, which the 60 s staleness check reads. The
migration copies `replied_at` into `claimed_at` for rows with a reply.
v8 adds `prod_actions.pushed_sha`, `pushed_at` and `pushed_by` (default `''`), the one
push a used release approval let through; the migration stamps `pushed_at = used_at`,
`pushed_by = 'schema v8'` on every used row, so no approval used before it becomes
pushable. A v7 reader still works on a v8 db and never touches the new columns.
v9 adds `note_replies` (every reply to a note). v10 adds `chats (id, task, text,
sent_at, message_id, status, error)` with index `chats_task (task, id)`, the panel's
messages to chief; no existing table changes, so a v9 reader keeps working.
v11 adds `decisions.body` (default `''`), an ask's markdown body: one `ALTER TABLE …
ADD COLUMN`, no row rewritten; a v10 reader names its columns, so it keeps reading
and writing a v11 db. `--json` carries `body` only when it is set, and the answers
message never includes it. v12 adds `decisions.kind` and `decisions.confirmed_at`
(both default `''`), two `ALTER TABLE … ADD COLUMN`; a v11 reader keeps working, and
only sees a manual ask as a plain Done/Later one it could answer without the confirm.
v13 adds `chats.claimed_at` (default `''`), one `ALTER TABLE … ADD COLUMN`; `waiting`
(decisions, notes, chats) and `sending` (chats) are new values of existing TEXT
columns. A v12 reader keeps working: it names its columns, and its panel neither
shows nor sends waiting answers and replies.
v20 adds `decisions.replaced_by` (default `''`), one `ALTER TABLE … ADD COLUMN`. A v19
build keeps reading and writing a v20 db: it shows a replaced ask as plain withdrawn, and
its own push asks replace nothing.
v21 adds `decisions.after_id`, `after_told` and `ran_at` (default `''`), three `ALTER TABLE
… ADD COLUMN`, and the status `blocked`. An older build (checked with v19) keeps reading and writing a v21 db:
it does not show or count a blocked ask, and does not open one when its step runs; the
next pass of a v21 panel does. Its `zen-am-prune` does not keep the asker's session.

Concurrency: WAL, `busy_timeout` 5000, and every ID allocation and open → closed
transition in one `BEGIN IMMEDIATE` transaction, so two watchers can never both answer
one decision. The flush claims the held rows (`delivery = sending`) in a transaction
before sending, so concurrent closers send the batch exactly once.

`delivery`: `none` → `held` → `sending` → `sent` | `failed` | `waiting`. A failure
(session archived or missing, non-zero send, refusal) keeps the answers with the error,
exits 3, and stays listed in the watcher until `zen-inbox retry <session>`; a session
that is only down keeps them `waiting` for the pass (see Waiting).
`retry` also picks up a `sending` claim older than 60 s (a send that died; sends
time out at 30 s) and `held` answers whose session has nothing left open in that task (closed but
never flushed).

### Stuck paste (#610)

Claude Code collapses a long multi-line message into `[Pasted text #1 +12 lines]`,
and the Enter agent-manager types right after can be swallowed, leaving the answers
unsent while `send` reported ok. After a successful `send`, `zen-inbox`'s follow-up checks
the asker's pane in the same command (the CLI blocks for it; the panel runs it inside
the send's background command), outside the inbox mutex:

- Only for sessions whose `tool` is `claude` and that are not gone. It captures
  `tmux -L agentmgr capture-pane -p -t am_<sid>` every 1 s for up to 15 s and stops
  early when the session is `working` or gone, the prompt clears, or a capture fails.
- Stuck means the `❯` input line holds only placeholders (`StuckPaste`) and sits
  between two ─ rules; typed text, dialogs (`❯ 1. Yes`), an empty prompt or
  placeholders in scrollback never match.
- After two consecutive matching captures it presses `Enter` once. A fresh capture
  then says `submitted` (clear) or `still stuck` (zen-bell rings once; no second
  press).
- It never touches delivery state: rows stay `sent`. `Describe` adds the suffix
  `(submitted a stuck paste)` or `; the paste is still stuck, attach: tmux -L
  agentmgr attach -t am_<sid>`. A message agent-manager held because the session was
  busy is not covered.
- Timing is `am.Interval` / `am.Window`, so tests run in milliseconds against the
  fake tmux (scripted `capture-pane` screens, recorded `send-keys`).

## Gotchas

- **`--from` is refused inside an agent pane.** agent-manager identifies the caller
  from the process tree, not only env vars: `send --from` fails with "a sender name is
  for a caller with no session" when chief or an agent runs `answer`/`withdraw`. The
  send then retries once without `--from`, so the message shows the calling session as
  sender. A clean-env pane outside any session accepts `--from`; the unnested
  `cockpit` terminal is expected to as well.
- **Self-withdraw hands answers back (#582).** When an agent withdraws its own last
  open decision (`$AGENT_MANAGER_SESSION_ID` is the decision's session), the flush
  would run in that agent's process tree, where `--from` is refused and the fallback
  messages the agent itself. So `withdraw` prints the held-answers message on stdout,
  marks them `sent` with no message id and exits 0; a `--force` withdraw by another
  session still sends.
- **Answering inside the asking session sends nothing.** `Inbox.Self` is the CLI's
  `$AGENT_MANAGER_SESSION_ID`; any delivery to that session (answer, resolve, retry,
  withdraw) is handed back instead of sent, because agent-manager refuses a session
  messaging itself. The rows close as `sent` and `answer` prints `recorded <ids>;
  nothing sent to your own session`.
- **Watcher refresh.** A write to the db's WAL, a line of `agent-manager __watch` or a
  deadline wakes the panel; without the stream it polls `sessions --json` every 30 s.
- **Popup socket.** `display-popup` goes to the watcher's own tmux server (first field
  of `$TMUX`), but the inner attach always uses `env -u TMUX tmux -L agentmgr attach -t
  am_<id>`: agent sessions live on agent-manager's server, so a watcher run in the
  user's own tmux still opens the right one. With no client the popup fails and the
  watcher prints that attach command instead.
- **Screen fit.** The question, context and full option text sit above a menu of
  short items (`a`, `b  ← rec`, `Free text`, …) and a key footer. When the pane is
  short, brief text, context, the asked-by line, help, menu height and title are cut
  first; when the question and options alone overflow, the whole body scrolls
  (`pgup`/`pgdn`): option text is never clipped.
- **Build.** `./link-bin` builds the `zen` binary and links `zen-inbox` to it; a merged
  change is live only after that run in the main checkout. Without a built binary the
  name is not linked and the pre-push hook refuses prod pushes.
- **Watcher start from chief.** agent-manager refuses `terminal send` to an un-nested
  terminal from inside a session, so chief starts it with `tmux -L agentmgr send-keys
  -t am_<terminal id> 'zen-inbox watch' Enter`.

## Tests

`cd zen && cargo test`: temp db through `ZEN_FLOW_DB`, clock pinned with
`ZEN_INBOX_NOW` (ignored unless `ZEN_FLOW_DB` is set), fake `agent-manager` and friends on PATH. The `inbox-*` parity cases
compare stdout, stderr, exit code, calls and rows with recorded goldens (macOS only);
`crates/zen/tests/inbox_gaps.rs` races processes on one db; the panel is driven through
its update loop against recorded screens.
