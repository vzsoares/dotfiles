---
name: zen-flow
description: Vinicius's personal work workflow — the Notion "Main Board" task board (Approva + personal projects), picking what to do next, starting and closing tasks, triage. Use when the user says "my board", "board", "tasks", "what should I do", "what's next", "check my board", "mark it done", "add a task", or wants to plan their day/week.
argument-hint: <check|next|start|done|add|triage|block|id|reopen|note> [task]
allowed-tools: Read Bash mcp__claude_ai_Notion__notion-search mcp__claude_ai_Notion__notion-fetch mcp__claude_ai_Notion__notion-query-data-sources mcp__claude_ai_Notion__notion-create-pages mcp__claude_ai_Notion__notion-update-page
---

# zen-flow — personal workflow

Grows over time: each section is one part of the workflow. Add a new `##` section
when a new habit or tool becomes part of the routine; keep sections short and factual.

Storage plan: when a workflow needs local state that Notion or the JSON config handle
poorly (history, multi-step state, joins, queries across runs), propose a SQLite db at
`<vault>/config/zen-flow.db` — the user wants this; suggest it once the need is real.

## Board (Notion)

Single source of truth for tasks. Notion MCP tools are deferred — load them with
`ToolSearch("select:mcp__claude_ai_Notion__notion-query-data-sources,mcp__claude_ai_Notion__notion-fetch,mcp__claude_ai_Notion__notion-update-page,mcp__claude_ai_Notion__notion-create-pages")`.

### IDs and projects — private, read from the vault

This skill lives in a public repo. Database IDs, data source URLs, and the project list
live in the private second-brain vault: read `config/zen-flow.json` under the `vault`
path in `~/.claude/second-brain.json` before any board call. Projects with
`"private": true` must never be named outside the vault.

`board.database_id` is the Main Board's linked view; API calls use the Tasks data
source (`board.tasks_data_source`) or the Tasks database (`board.tasks_database_id`).

Never write project names or Notion IDs into this file or any other public repo file.

### Schema

- `Write a task` (title), `Status` (select), `☢️ Projeto` (relation, limit 1),
  `Due Date`, `Conclusion Date`, `Tags` (`Has Data`), `Priority` (select),
  `Related Tasks` (two-way self-relation: link one side, both show it),
  `Created time`, `Last Edited`
- `Do` / `Undo` are Notion buttons — not callable via API; replicate their effect with
  property updates (below). They're excluded from SQL.

### Status semantics

| Status | Meaning |
|---|---|
| *(empty)* | Inbox — untriaged idea. Leave alone unless triaging. |
| `🧱 To Do` | Committed, not started |
| `In Progress` | A live session is working it now; otherwise it goes back to `🧱 To Do` |
| `✅ Done` | Finished — always set `Conclusion Date` = today |
| `🗑️ Won't Do` | Dropped — always set `Conclusion Date` = today (`zen-board wontdo`) |
| `Blocked` | **Blocked on someone else** (a colleague, a partner, an external approval). The task page says who and since when. Not the user's own pending steps — those are `🧱 To Do` + `Human Only`. |

### Priority

`High`, `Medium`, `Low`, or empty. Agents set `Low` or `Medium` freely; only the user
sets `High` (it replaces the old Urgent status). Never set `High`, and never change or
clear a task that is already `High`; `zen-board priority` refuses both (exit 2).

### Related Tasks

Follow-ups (review findings, Human Only steps, shortcuts) are proposals, never tasks
an agent creates: a picked one links to the task it came from, and a folded task links to the one it folded into. A dated note still says why.
The relation is two-way, so one write links both pages.

### Tags (labels)

- `Human Only` — a step that needs the user's own eyes, hands, accounts or secrets:
  visual and device checks, steps on another machine, messages or calls to people,
  creating or typing secrets and API keys, logins to outside dashboards and apps,
  purchases, irreversible destruction (any drop or delete of data or stacks), CMS edits
  that need the backoffice UI. Human Only steps a session leaves behind append to
  one open checklist task per project and kind (device checks, secrets, a prod
  rollout) with `zen-board checklist <id> "<step>"`; never one task per step. None
  open for that project and kind: use the project's other checklist task, else
  propose one (Operations). Write each step in the form of [human-part.md](human-part.md).
  A look, phone or listening check is a choice (Works / Skip it / Later), not
  `--manual`; any other Human Only step that goes to the inbox is a manual-step ask:
  `zen-inbox ask <task> --manual -q
  "<the step>" --body "<its commands>"` (options fixed: Done, Later). Picking Done
  asks the user to type `y` in the panel; agents never answer Done on one. A command
  you run yourself after the answer goes in `--body` with `--agent-runs` (no `-o`: options
  Approve: an agent runs it / Later, rec a); a fenced
  `--body` with neither flag is refused (exit 2).
- `Human Approval` — a step an agent can run from this machine with credentials it
  already has, once the user approves: pushes, remote branch deletes, edits to
  `.claude/settings.json` or permissions, `gh` repo settings, prod releases, deploys
  and migrations, copying data off this Mac or archiving it, scripts run against
  prod, CMS edits an API or script can write. It goes to the inbox as an approval ask
  (see Agent roles), not as a Done/Later request; a prod script or migration is
  `zen-inbox ask <task> --prod run --repo <repo> --cmd "<exact command>"`.
  If the user answers "I'll do it myself" or "Later", append the step and the ask's
  commands to the Human Only checklist.
- Local steps (no tag, no ask):
  A step on this Mac that can be undone (a link script, installing a rebuilt tool, a
  migration or seed on a local database) runs without an ask; before a step that touches
  a database, take a fresh copy of it. List each step in the finish note. Not covered:
  prod, pushes, secrets, permissions, settings, `--force` on a link script, deleting
  data, restarting the agent-manager daemon or the cockpit, anything outside this Mac or
  that cannot be undone.
  A worker lists its own under `Local steps` in WORKER_DONE, with exact commands; the
  orchestrator runs them after the merge.
- `Has Data` — the task page carries data/notes worth reading before starting.

### Checklist tasks

Two kinds of work collect in one open task each instead of a task per item; items
are to-do blocks added with `zen-board checklist <id> "<item>"`, which prints the open
count and the oldest open item's age.

1. **Prod release** — prod-gated steps (a push, tag, release or deploy to
   `prod`/`main`/`master`) append to the repo's open "Next <repo> prod release
   (checklist)" task; none open: propose it. When
   it holds 5+ open items or its oldest open item is 14+ days old, chief files the prod
   release ask (Write permissions).
2. **Human Only** — one per project and kind (Tags; form: `human-part.md`). `checklist
   --mine` puts the step under the page's "Your part" > "Now".

A spec's later phases are checklist lines on the same task, landed with
`zen-merge --phase N/M`.

Weekly sweep: the `board-sweep` zen-report job (Monday) spawns a routine session that runs
`zen-board stale --days 14 --json` and files ONE cockpit ask listing every open task with no dated note
for 14 days, each with Won't Do / fold / keep. Nothing stale, no ask.

### Operations

**check, next, start, done, wontdo, add and note run `zen-board` first** (Bash; see
`scripts/README.md`): `zen-board check`, `next`, `start <id>`,
`done <id> --note "…"`, `wontdo <id> --note "<why>"` (Status + Conclusion Date + note),
`checklist <id> "<item>" [--check]` (append, or tick the open item starting with
`<item>`), `stale --days N --json` (open tasks whose newest dated note or checklist
item, or creation, is N+ days old), `add "<title>" --project <name or group> [--inbox]
[--human-only] [--human-approval] [--priority low|medium] [--related <id>]...
[--why "<line>"] [--asked "<the user's words>"]` (prints the new ID, or `p12` for a
proposal; see **add**), `proposals`, `counts`,
`priority <id> low|medium|none`, `relate <id> <id>...` (adds to the existing links,
never drops one), `note <id> "…"`. It reads the IDs from the vault
config and `NOTION_TOKEN` from the env or `~/.zshrc.local`. When it exits non-zero
(1 API, 2 not found, 3 token/config missing), fall back to the MCP steps below, except
for `add`: it has **no MCP fallback**, so report the failure.
Triage, block, reopen and title/body edits stay on MCP.

- **check** — list open tasks (In Progress, To Do, Blocked, empty) with Priority, grouped by project:
  ```sql
  SELECT "Write a task", Status, Priority, "☢️ Projeto", "date:Due Date:start" AS due, "Last Edited", url
  FROM "<board.tasks_data_source>"
  WHERE Status IN ('🧱 To Do','In Progress','Blocked') OR Status IS NULL
  ORDER BY "Last Edited" DESC
  ```
  Map project URLs to names via `projects[].page_id`. Present In Progress → To Do (High first) →
  Blocked (with who) → Inbox.
- **next** — recommend one task by the claim order, the one rule for which work goes
  first:
  1. In Progress before To Do (finish before starting), the latest edited first;
  2. then Priority: High, Medium, Low, none;
  3. then, at equal priority, the projects in the vault's `next_order`
     (`config/zen-flow.json`, project names or agent group keys) in list order,
     unlisted projects tied after them
     (no key: this step is skipped);
  4. then the nearest due date, then the oldest task.

  Approva keeps 2 worker slots: when the caps leave fewer free slots than queued
  entries, Approva entries claim first, up to 2 running Approva workers, before any
  personal entry. Give one reason; `zen-board next --json` names the deciding `rule`.
  `zen-board next --agent` considers only To Do tasks without Human Only. Blocked tasks
  are listed separately ("waiting on …") and never recommended; nudge if blocked for
  more than a week.
- **block** — set `Status` = `Blocked` and append "Aguardando <quem> desde <data>" to the
  page. When the user says the blocker cleared, move it back to `In Progress`.
- **start** — set `Status` = `In Progress`, only while a live session works it; when
  that session ends or parks the task, set it back to `🧱 To Do`.
- **done** — set `Status` = `✅ Done` and `date:Conclusion Date:start` = today (ISO date),
  then **note** with the release tag and commits.
- **add** — agents do not create tasks: fix, fold or drop first. `zen-board add` with
  `--project` (ask if ambiguous; default Approva in an Approva repo) takes three paths:
  - the user's own shell (no agent variable) creates the task, `🧱 To Do` unless `--inbox`;
  - chief, or a session the user talks to, passes `--asked "<the user's words>"` only
    when the user asked for this task: created, with the quote on the page;
  - every other agent call stores a proposal (`p12`) and needs `--why "<one line>"`
    (300 max); `--related <id>` names the origin; `Priority` only `low` or `medium`.
- **proposals** — `zen-board proposals [--all]` lists them. The 18h report session
  triages every `open` one first, so as few as possible reach the user, with
  `zen-board proposals triage <p> fold [--into <task>] | drop | merge --into <p> --why
  "<line>"`, in this order: already done or covered by an open task → drop or fold;
  same subject as another proposal → merge; a line on an open task is enough → fold;
  no concrete harm if never done → drop. Aim for 5 or fewer left (10 is the cap) and
  report `n proposed · k folded · j dropped · m for you`, naming each dropped one.
  Then `proposals ask` files one inbox ask each (one group at a time, expiring after
  7 days), `proposals apply` acts on the answers, and `proposals settle <p>
  make|fold|drop` handles one answered in words or interrupted. Only the user's pick
  makes a task. A group of finds from the would-be list
  (`~/.cache/zen/chief/proposed-tasks.md`) is one ask chief files by hand, in the form
  of [would-be-ask.md](would-be-ask.md).
- **counts** — `zen-board counts`: per project, open, opened and closed today; waiting
  proposals and tasks made with `--asked`. `check` prints it too.
- **relate** — `zen-board relate <id> <id>...` links tasks in Related Tasks. On MCP,
  read the existing relation first and write the union.
- **triage** — walk Inbox items one at a time; for each propose To Do / Won't Do / leave.
- **wontdo** — `zen-board wontdo <id> --note "<why>"`: `Status` = `🗑️ Won't Do` and
  `Conclusion Date` = today, then the note. Never Won't Do without the date.
- **id** — a task's numeric `userDefined:ID`; create-pages doesn't return it and
  `zen-commit --task` needs it. Query with params `["%<page id: 32 hex, no dashes>%"]`:
  ```sql
  SELECT "userDefined:ID" FROM "<board.tasks_data_source>" WHERE url LIKE ?
  ```
- **reopen** — set `Status` = `In Progress` and `date:Conclusion Date:start` = null.
- **note** — append `**YYYY-MM-DD:** …` at the end of the page with `insert_content`;
  Done notes carry the release tag and commits.

Read a task page with `zen-board page <id>` (title, status, url, body as markdown); it
needs no connector. The MCP `notion-fetch` is the second way.

### Write permissions

- Status changes, reopen and note: do it, then report what changed. A dated
  note is not a body edit. Applies to chief and the orchestrator, who change status
  and append dated notes without asking. Workers don't write to the board.
- New tasks are never "do it": `--asked` or a proposal (**add**).
- `🗑️ Won't Do`, deleting, or editing a task's title/body: ask first. Exception: a
  spec-writer writes its spec into the body of the task it was spawned for (its only
  board write).
- Prod actions: a push, tag, release or deploy that targets `prod`, `main` or
  `master` is filed as `zen-inbox ask <task> --prod <push|tag|release|deploy>
  --repo <repo> --branch <branch> --sha <40-char sha>`, approved once per action in the
  panel, in every repo (Approva included). An approval lasts 12 hours, then file the ask again. `zen-release --approval <id>` consumes
  it; the global pre-push hook (`git/hooks`) consumes a `--prod push` ask for that
  repo, branch and sha, so file it before any such `git push`. A new push ask replaces
  the open one for its repo and branch (the same commit with nothing to add: prints the open one's id); a
  release ask for a branch the repo does not release to exits 2. Agents never answer a `--prod` ask. Workers
  never run one; chief or the orchestrator may after my approval. Never ff-merge a
  worker branch into `prod`. A release push rides its approval only when the
  tip adds just CHANGELOG.md and the root package version (parsed) to the approved
  sha; a hotfix-on-target release (the target has commits the approved sha lacks)
  is refused, so file a `--prod push` ask for the exact tip.
- Prod script or migration: `zen-inbox ask <task> --prod run --repo <repo> --cmd "<exact
  command>"`; the approval covers that exact command once and only I answer it.
- Secret scan: the same pre-push hook first scans the pushed commits (gitleaks with
  `git/gitleaks.toml`; ggshield on my GitHub remotes). A possibly real secret is
  never ignored: the push stays blocked and I rotate it. Agents ignore only a clear
  false positive (fixture, placeholder, doc example, hash) via `.gitleaksignore` /
  `.gitguardian.yaml`, with a `# reason` line and the reason in the commit body.
  Workers list each entry in WORKER_DONE, the orchestrator passes them to chief,
  chief reports each to me. Anything unclear is a `zen-inbox ask`.

## Linking tasks to code

- Work tasks map to a repo listed under `repos` in the vault `config/zen-flow.json`;
  check the second brain (`/second-brain`) index for which repo owns the feature
  before starting. Personal repos live under `repos.personal`; `agent_groups` maps an
  agent-manager group to its board project.
- When a task is finished and committed (`zen-commit`), run **done** on the board task.

## Agent roles

### Routing and usage

Use Nanduti (AM) for all delegation. Keep workers visible as named sessions
in the owning group. Never spawn native subagents. Use
`zen-route spawn <routine|normal|complex> [--provider <name>] ...` for each new
session with the session's `role-<name>` env profile. Providers, their tiers and the
`default` live in `agents/routing.json`; several can be enabled at once, and
`--provider` runs one session on another enabled provider. `zen-route` checks the
provider's CLI and model catalog or allowlist, then passes explicit tool, model and
effort flags to Nanduti; `zen-route resolve <tier> [--provider <name>]` prints them.
Use `--no-worktree` to disable worktrees, the default for spec-writer, explorer,
routine and reviewer sessions unless `--worktree` is explicit.

`zen-route spawn|resolve <tier> --model <id>` pins one session to another allowlisted
model of the same provider (e.g. `claude-opus-5-6` or `claude-sonnet-5-6`, allowlisted 2026-12-22), keeping the
tier's effort; other providers and ids outside the allowlist are refused. Use it only
when the user approved that model for that session. Tier choices and defaults are
unchanged.

`zen-route spawn <tier> --effort <level> --asked "<the user's words>"` sets the
effort for that one run, only on the user's own words; both go to
`~/.cache/zen/routing/overlay.log`.

| Work | Tier | Claude model | Effort |
| --- | --- | --- | --- |
| Bounded lookup, triage, routine summaries | routine | haiku | low |
| Implementation, tests, ordinary review | normal | sonnet | medium |
| Architecture, difficult debugging, permission or data safety review | complex | opus | high |

Use direct commands for deterministic checks. Reuse a suitable worker for
follow-ups. Hand off the task, paths, constraints and failing checks concisely.
Avoid duplicate investigations and polling. Escalate only the blocked step,
with evidence of the blocker. Keep a working session on its current model
until a natural handoff. If a model is unavailable the launch stops; check the
provider's catalog for a comparable option and never fall back silently. Read-only
roles (explorer, reviewer) must pass their `role-<name>` env profile and are refused
on a provider that cannot enforce it. Any routing change needs approval.

At chief's first start each ISO week, run `zen-route review`. Exit 10 means
already recorded. Review the cached availability, model usage, aggregate tool
outcomes and recommendations. Missing evidence is recorded explicitly. No paid
probe, provider enablement, model upgrade or permission change is automatic.

### Role profiles

Agent-manager presets (`agent-manager/config.json`) hold the instructions.
`agent-manager/roles.json` holds each role's Claude Code config: model, effort,
compaction window, skills, output style, plugins. A session gets it from its env
profile `role-<name>` (`create_session` `environment`, or `agent-manager spawn
--env`); the route selects model and effort explicitly. A provider that cannot enforce a role's settings gets only roles that do not rely on them. A spawn that names no
profile inherits its group's, else its spawner's, so every spawn names one.
`zen-role show <name>` prints what a role resolves to; see
`docs/wiki/architecture/agent-roles.md`.

| Role         | Preset         | Profile             | Session                                               |
| --- | --- | --- | --- |
| chief        | `chief`        | `role-chief`        | the one the user talks to; group `chief`              |
| spec-writer  | `spec-writer`  | `role-spec-writer`  | one per task, short-lived; project group; no worktree |
| orchestrator | `orchestrator` | `role-orchestrator` | one, long-running; group `chief`; no worktree         |
| worker       | `worker-rules` | `role-worker`       | one per task and repo; project group; worktree        |
| designer     | `designer`     | `role-designer`     | design or Fable entries; project group; worktree      |
| explorer     | `explorer`     | `role-explorer`     | question-only digging; routine; project group; no worktree |
| reviewer     | `reviewer`     | `role-reviewer`     | one diff review round per worker; normal; findings only; no worktree |
| routine      | `routine`      | `role-worker`       | one per zen-report slot, `<job>-<MMDD>`; group `me`    |
| first use    | `first-use`    | `role-worker`       | one per branch that changes a screen, spawned by its worker; normal; no worktree |
| tutor        | `tutor`        | `role-tutor`        | learner-facing Codex study session in the vault, normal tier, no worktree |

- **chief** reads the board, gets the user's approval and spawns a spec-writer per task
  (on "execute #N" it spawns one and ends the turn); spec-writers hand `SPEC_READY`
  straight to the orchestrator. Delegate first is a hard rule: a chief turn runs at
  most 3 quick commands, and page-body reads beyond the task row, file reads for
  content, report or routine assembly, code or log digging and multi-step prod steps
  go to a session (explorer, worker, spec-writer or the orchestrator); never the
  in-process Agent tool. It does not relay
  decisions (see Decision inbox), keeps the `cockpit` and `resume-watch` terminals running, records answers
  the user gives in chat with `zen-inbox answer` (never a `--prod` ask or Done on a
  `--manual` ask: the user confirms those in the panel), runs each Human Approval step the user approves (or hands
  it to the orchestrator; if auto mode blocks it, it asks for `go #<id>`), appends a step
  to the Human Only checklist when the user answers "I'll do it myself" or "Later", and lists Human Only work. On the user's `go #<id>` in
  its chat it spawns that queue entry's worker (`worker-rules`, tier and repo from the
  entry) and sends the orchestrator the session id; if auto mode blocks it too, it says
  so in one line. It never waits on sessions, merges or cuts dev releases; a prod
  action it runs only after an approved ask (Write permissions). After an agent-manager restart it revives the
  orchestrator and the watcher. At its first start each ISO week it runs the telemetry
  review (see Telemetry). It keeps the checklist tasks (Board → Checklist tasks): it
  appends each Human Only and prod-gated step from the orchestrator's line to the open
  checklist task, files the prod release ask when that task reaches 5 open items or a
  14-day-old item. Scheduled routines are not its work: a `[zen-report] <job>` message
  reaches it only when zen-report's spawn failed, and then it spawns the routine
  session itself (same name, env, saved and model, plus `zen-inbox note-grant` for a
  report) and ends the turn.
  It keeps In Progress true: a task whose session is gone goes back to To Do. Its chat holds only replies to what the user says there, plus
  the start-of-session sweep findings, board recommendation and approvals. It leaves a
  `zen-inbox note` (Decision inbox) only for what the user asked to hear back about,
  one per approved task when it finishes (from the orchestrator's line: task, tag,
  proposals, Human Only steps), or something very important that is not a
  decision (a session dead after a revive, a failure the user must know). Routine
  status (SPEC_READY handoffs, tasks set In Progress or queued, telemetry filed, a
  watcher restart) goes to neither; the board records it. A turn that only sent notes
  ends with nothing in chat.
- **spec-writer** writes the spec into the task page body: goal, done-criteria, file
  scope, required tests, expected load, settled decisions, out of scope, Human Only
  steps. When the work uses an outside service it makes one real call first and writes
  `Real call: <command> → <what came back>`, else `Real call: no outside service`; a
  call that needs a key, money or a login is an ask. The orchestrator returns a spec
  without the line to chief (`SPEC_RETURNED <id>`). Open decisions go to the inbox, one `zen-inbox ask` each; the answers arrive
  together in one message. Its only board write is that
  page body. Sends the orchestrator (the one live `orchestrator` in group chief; chief
  when none is live) `SPEC_READY <id> — <page url> — repo: <repo> — tier: <normal|complex>
  (<5-word reason>)`, ends with `SPEC_READY <id>`, then archives itself (`archive_self`).
- **orchestrator** takes each `SPEC_READY` (sets the task In Progress with `zen-board
  start`, queues it in claim order) and spawns workers (`saved: worker-rules`; complex for design-heavy or
  cross-cutting work, normal for pattern or spec work; max 3 core workers, or 2 while the
  5-minute load average (middle number of `uptime`) is over 150, checked before each core
  claim (check entries count) and never by stopping running workers, except that with the load over 60 and more
  than 3 workers live it parks the newest or least urgent (commit first, branch stays)
  instead of letting 5 or 6 run; all repos together at most 3 live workers while the load
  is over 60, and 5 while it is 60 or less; plus up to 2 dotfiles workers, which count toward that 3 (light: unit
  tests, no browsers or dev servers); the core-heavy lock (2 slots in `~/.cache/zen`, one run per repo)
  covers browser runs, `just check`, tsc/tsgo, `just test` and builds; `list_reservations`
  before a second worker in one repo) and waits on them. When auto mode blocks a spawn it
  files a gate (`zen-inbox ask <task> --gate`) telling the user to type `go #<id>` in
  chief's chat, then adopts the worker chief starts (zen-await, merge as usual). A blocked normal worker may get one
  complex session for the blocked step on the same branch, with evidence; anything else becomes a gate in the inbox
  (`zen-inbox ask <task> --gate`, `failing · tried · cause · needs` in `--context`).
  It passes a worker's Human Only and prod-gated steps to chief for the checklist
  tasks and never creates a task: a review finding goes back to the worker or is
  dropped with a line, and other work is a proposal. It claims queue entries in claim order
  (Priority, then `next_order`, then queue order; Approva keeps 2 slots, see **next**).
  Chief hears from it only the merge line, `SPEC_RETURNED`, `QUEUE_EMPTY` and failures it cannot gate;
  FYI results (a one-shot's outcome, a task set In Progress or queued, a passed soak
  or check, a routine restart) go on the task page with `zen-board note`.
- **routine** (`saved: routine`, `--env role-worker`, group `me`, named `<job>-<MMDD>`)
  runs one zen-report job (Scripts): it does the job's prompt, files decisions as
  `zen-inbox ask`, posts a report as its own `zen-inbox note` with the one-use grant
  zen-report issued at spawn, sends chief only a failure line (or the path of a note
  body when the grant is refused), and calls `archive_self`.
- **worker** commits on its branch with `zen-commit --task <id>` (adds a `Task: #<id>`
  trailer), never pushes or releases (a prod push it needs goes in its final
  message), reports escalations to the orchestrator, and ends with `WORKER_DONE <id>`,
  sent to the orchestrator with send_session. It runs the full suite at most twice.
  When the branch changes a screen it spawns one first use after the review fixes, and
  another after any later code change.
  Ending a turn with a background run pending is not idle: its notification wakes it.
  Its rules list the banned ways to get green (skipped tests, widened timeouts, mocked
  code under test, catch-all fallbacks, RLS/auth bypass) and the "Lessons from
  ponytail" coding rules, adopted from ponytail.
- **explorer** (`saved: explorer`, `environment role-explorer`, routine, Edit/Write
  denied) answers one question-only investigation, research or support question chief
  hands off, replies with send_session, then `archive_self`. Digging that may change
  code or data stays a `role-worker` session. Native Explore is disabled for delegation.
- **first use** (`saved: first-use`, `--env role-worker`, normal) uses each changed screen
  as a new user: every option to its success state, empty lists, pre-filled values
  untouched, every way to close it, internal names in the text. It never edits code. It
  records what it saw with `zen-first-use record`, reports to the worker, then
  `archive_self`. Once a day chief has an explorer compare one record with its picture.
- **reviewer** (`saved: reviewer`, `environment role-reviewer`, normal, Edit/Write
  denied, same denials as explorer) reviews one worker branch diff for the worker's
  review round: findings only, then `archive_self`. Workers spawn it with
  `zen-route spawn normal --saved reviewer --env role-reviewer --no-worktree`.

### Proactive starts

When the orchestrator's queue is empty and a worker slot is free, it sends chief one
line, `QUEUE_EMPTY <free slots>`, at most once an hour. Chief then runs `zen-board next
--agent --json` (when that pick is gated, it walks `zen-board check --json`, the same
order) and takes the first task that is To Do (never Inbox or Blocked), has
no Human Only tag, no open `zen-inbox` ask and no written wait on its page (a Gate,
"starts only after …", "parked"). It spawns its spec-writer, whose `SPEC_READY` goes to
the orchestrator as usual, and leaves a cockpit note
"Started #N on my own: <title> (<why it was next>)". One proactive task is in flight
at a time; proactive work never takes a prod action, a paid model or a Priority
change, and never starts a Won't Do task.

Night exception: while `zen-night status` says running, `QUEUE_EMPTY` goes at once,
chief fills every free slot and leaves no "Started #N" note (Night shift).

## Night shift

"night shift" starts agents working the board until the morning: the `night-shift`
skill holds the steps and `zen-night` the state (`scripts/README.md`). Approval, prod,
permission and settings rules are the same at night.

### One task, one session

A reused session re-reads its whole old conversation on every call, so new work
starts in a fresh session. agent-manager's built-in advice to "reuse a relevant
idle session" does not apply to this workflow.

- A session works the task named in its creation prompt, or a batch of up to 3
  small tasks that share files, all named there; nothing joins later.
- `send_session` to an existing session only steers its own task: answers to its
  escalation, rebase, gate and review fixes. A worker still mid-task may take a
  small addition on the files it is already editing, committed under that
  addition's own task ID.
- A new task, a new phase, or new scope after `WORKER_DONE` / `SPEC_READY` is a
  fresh session, with the handoff in the prompt and on the task page.
- `revive_session` is for a session that died mid-task. A finished or archived
  session is never revived or restored for new work.
- The two long-running sessions, chief and the orchestrator, are the exception to
  "fresh session": every 6 hours `zen-rotate` clears their conversation in place (same
  session id) and they carry on from a handoff note they wrote themselves, in
  `~/.cache/zen/handoff/<role>/`. A `[zen-rotate]` message is part of that restart.
- Finished sessions leave the list at once: `zen-merge` archives and stops
  workers, spec-writers and support sessions call `archive_self` after their
  final message, a replaced worker is archived when its successor starts.
- chief and the orchestrator are long-running by design and are the exception.

### Scripts

Repeated orchestration lives in `zen-*` scripts, so an agent only wakes when one exits
non-zero. Each takes `--json`; see `scripts/README.md`.

- `zen-await <session>...` (orchestrator, run_in_background): waits until a worker
  stops; 0 done marker, 10 escalation, 11 idle, 20 dead, 124 timeout.
- `zen-rotate tick|status|now <role>|check-note <path>|resume <role>` (`zen-resume-watch`
  ticks it every minute): restarts chief and the orchestrator in place every 6 h from a
  handoff note the session writes itself; off until `rotate.roles.<role>.enabled` is set.
- `zen-report tick|status|run <job>` (launchd agent, every minute): spawns each scheduled
  routine (06h/12h/18h reports, Monday survey and board sweep) as its own session
  `<job>-<MMDD>` (saved `routine`, `--env role-worker`, group `me`; normal tier from `zen-route`; per-job group, directory and note in
  zen.json `report.jobs[].spawn`) and issues report sessions a one-use note grant.
  A live session of that name counts as delivered; a failed spawn (or `spawn: false`)
  falls back to `zen-chief`.
- `zen-report at <when> [--to <session>] [--expires <dur>] [--key <name>] "<prompt>"` (also
  `list [--all]`, `cancel <id>`): a dated one-shot message to a session, stored on disk so it
  survives a revive, rotation or reboot. Use it, never `CronCreate`, for a dated action; the prompt
  must be self-contained. `--key` re-arms instead of piling up.
- `zen-gate [--base dev]` (worker, before `WORKER_DONE`): banned ways to get green
  in the branch diff; exceptions in `.zen-gate-allow`.
- `zen-first-use record <author-session> --file <json>` (the first-use session, never the
  author) stores a first use with its proofs; `--not-visible "<reason>"` when a screen file
  changed but nothing visible did. `zen-first-use check <author-session>` (worker, before
  `WORKER_DONE`): 0 valid or not needed, 9 missing, failed or the code changed since.
- `zen-merge <session> --background` (orchestrator, on exit 0): rebase when the base
  moved, gate, the repo's checks (`config/zen-merge.json` in the vault), ff-merge, dev release
  (base `dev` only; a single-branch repo lands locally as `push pending`),
  archive, worktree and branch cleanup, one proposal for the gate's shortcut
  follow-ups, then marks the task Done via `zen-board`
  with the tag and shas in a note (`--phase N/M` on a non-final phase only appends
  the note and leaves the task open; `--task <id>` overrides the recovered ID; `MB-<id>` and `<id>-P<n>` are reduced to `<id>`);
  2 gate, 3 rebase or base moved, 4 dirty, 5 release, 6 refused (see Branch model),
  7 board, 8 checks, 9 first use. A failure messages the caller; a green landing messages
  chief, with the `--leftovers <file>` text, and the caller only with `--wake`.
  `zen-merge --status` lists landings and how to resume an interrupted one.
- `zen-board` (everyone): the routine board ops and proposals above, over REST.
- `zen-sweep` (chief, at start and after a restart): read-only report of dirty
  trees, unpushed work, stashes, orphan branches and worktrees, a local
  `core.hooksPath` shadowing the prod gate (husky is only a note), and
  `branch-model` drift in personal repos.
- `zen-lock <name> [--wait SECS] -- <cmd>` (worker): runs a core-heavy command under
  `~/.cache/zen/<name>.lock` (`core-heavy` has 2 slots, one run per repo); releases on exit/INT/TERM, takes over a lock whose owner
  pid is gone, exits 75 on timeout. Output is quiet: the full stdout+stderr goes to
  `~/.cache/zen/lock-logs/` (pruned past 7 days) and it prints the last 40 lines plus
  `exit · waited · ran · log`; each run appends a line to `~/.cache/zen/lock-stats.tsv`.
  Never pipe it through grep/head/tail (hides the exit code): read the tail, grep the log
  path. Iterate with targeted runs; ~2 full runs per task; no `test` after a green `check`.
  `status <name>`, `break <name>`.
- `zen-inbox` (spec-writer, orchestrator, chief): the decision inbox below.
- `zen-chief "<message>"` (me, from a shell; the panel's `c` runs the same script):
  queues a message to the live `chief` session with `--from zenha`, prints the message id;
  exit 3 when there is no live chief, 1 when there are several or agent-manager refuses.
- `zen-telemetry` (hook on every agent tool call; chief weekly): see Telemetry.

### Telemetry

A `PostToolUse`/`PostToolUseFailure` hook (`zen-telemetry hook`, async) logs every tool
call of an agent-manager session into `zen-flow.db` (`tool_*` tables; secrets redacted,
MCP inputs as key names only). Chief, at its first start each ISO week, runs
`zen-telemetry report --due`: exit 10 means done, skip. The list of the largest time and
output costs stays in that report's text, which chief passes on as is. It writes nothing
to the board: no checklist line, no rolling task, no reopened task. Then it runs
`zen-telemetry mark-done <week>`, also when there is no data. The same-job map is
`scripts/telemetry/jobs.json`.

### Decision inbox

`zen-inbox delete <id>... [--task N] [--purge] [--dry-run]` hides notes (`n12`), chats (`c151`, listed by `zen-inbox chats`) and closed decisions; open ones need `withdraw` first, an approved `--prod` ask is never deleted.

Agents never message chief with decisions. They run `zen-inbox ask <task> -q ... -o ...
--rec <letter>` (gates: `--gate`), passing `--title "<task title>" --brief "<1-3 lines>"`
on the first ask, and end the turn; `zen-inbox brief` sets that context later. `-q`
stays one sentence: commands, lists and anything to copy go in `--body "<markdown>"`
(or `--body -` from stdin), shown under the question with fenced blocks copyable. A
step the user runs by hand is `zen-inbox ask <task> --manual -q ... [--body ...]`: no
`-o` (the options are Done and Later, rec `a`), Done opens a confirm that shows the
step again and takes a typed `y`, and the answer arrives as `a: Done (confirmed)`;
`zen-inbox answer <id> a` is refused on it. A fenced command block (untagged, sh, bash, zsh, shell, console) in `--body` needs
`--manual` (the user runs it) or `--agent-runs` (you run it after the answer), else
`ask` exits 2 (`--prod` asks are exempt); a fence tagged sql, json, ts or the like is an example and passes. An `--agent-runs` ask shows the user "The
agent runs this after you answer. Don't run it yourself."; if they ran it anyway the
answer line ends `(user ran it; skip your run)` (`show <id> --json`: `confirmed_at`
set), and you skip your run. After you ran an approved `--agent-runs` step, call
`zen-inbox ran <id>`. An ask that only makes sense once an earlier one has run (a test
of what a deploy installs, the next step of a chain) takes `--after <id>`: the user does
not see it until that step has run, and you get one message if it never will. A push,
deploy or run counts as run once its approval is used: if it failed, withdraw what it
opened (`zen-inbox withdraw <id>`, `--force` for chief). A step that must really have
happened is an `--agent-runs`, `--manual` or `--prod` ask: a plain one counts as run on
any answer, "Later" too. A
terminal named `cockpit` in group `chief` runs `zen-inbox watch`: one row per asking
session (zen-bell rings once per session per poll). Opening one shows the task context, then
its questions; the user walks them (pick, free text, skip) and sends them from a
review screen, or talks (a tmux popup on `tmux -L agentmgr attach -t am_<session>`,
then a pick of which decisions it settled; those close and send nothing).
`r` (Review all) shows every open decision of the session on one scrolling screen,
prod asks with action, repo and command or sha; enter there walks from the marked one.
`t` first picks the decisions to talk about (none marked means all), sends the agent
one `agent-manager send ... --from zen-inbox` message naming them, then opens the popup;
the talk closes nothing by itself.
Answers are held until the asking session has no open non-prod decision in the same task, then go out as one
`agent-manager send <session> ... --from zen-inbox` message. A failed delivery stays
listed until `zen-inbox retry <session>`. When the target is only down (a dead session
that is still listed, or no live `chief` for a `c` chat or a note reply), the answers,
reply or chat are kept as `waiting` and the panel sends them by itself once the session
is back (`zen-inbox retry --waiting` runs the same pass); `answer` then prints
`waiting: …` and still exits 3, so nothing has to be asked or answered again.

- IDs `<task>.<n>` and gates `<task>.g`, `.g2`, never reused; `amend`/`withdraw` are
  the asker's (`--force` for chief).
- Storage: `<vault>/config/zen-flow.db` (SQLite, gitignored in the vault).
- Notes: chief sends them, `zen-inbox note [<task>] --title "<one line>" [--body
  "<markdown>" | --body -]` (prints `n12`); they ring like asks (cockpit banner and phone push). Any other session needs a
  one-use grant: `zen-inbox note-grant <session id> [--task <id>] [--expires <dur>]`
  (prints `g3`; chief or a caller with no session issues it, default 12 h) lets that
  session post one note, under its own name; zen-report issues one to each report
  routine. `--session` naming another session than your own is refused. Pass `<task>` whenever a
  note is about one task: the panel groups asks and notes by task into one `#task`
  thread (enter shows its timeline); task-less notes sit under `No task`, and
  `zen-inbox refile <note> <task|->` (or `T`) moves one. The user marks notes read (`m`, `M`) or writes replies (`f`, any number),
  which reaches chief as `[zen-inbox] Reply to your note n12 (…)` and is treated like
  a chat message. When the user says in chat they read one, chief runs `zen-inbox read
  <id>`. Anything the user must choose stays a `zen-inbox ask`.
- Delivery: agent-manager's `dropped` is not trusted alone. Run `zen-inbox delivery
  check <message id>` and resend only on `lost`; `false drop`/`delivered` needs nothing,
  `held: <why>` means wait or fix the reason. The cockpit's `Delivery` row lists the rest.
- Chief keeps two un-nested terminals running in group `chief`: `cockpit`
  (`zen-inbox watch`) and `resume-watch` (`zen-resume-watch`: revives a dead chief,
  resumes sessions a usage limit stopped, runs `zen-rotate tick`). It checks `agent-manager terminal list --json`
  at start and after an agent-manager restart. For a terminal that is missing or idle at
  a shell prompt it runs `agent-manager terminal create --name <name> --group chief
  --nest=false --json`, then `tmux -L agentmgr send-keys -t am_<terminal id> '<cmd>'
  Enter` (agent-manager refuses `terminal send` to an un-nested terminal from inside a
  session). `resume-watch` must be un-nested so it outlives chief.

#### Pictures

Same rule as the chief, orchestrator, spec-writer and worker presets.

- **Attach by default** when a picture exists or is cheap to make and shows what words do not:
  - any screen change: `<what>-before.png` and `<what>-after.png`;
  - a screen bug the user reported: that screen after the fix;
  - a decision about flow, structure or order: one diagram, at most six boxes of about eight
    words (a `mermaid` block in `--body`, or a `.mmd` file);
  - a review finding on a screen: its screenshot, the spot named in the text;
  - a visual choice for the user: one picture per option, named by its letter (`a.png`).
- **Skip** pure status, pushes and text-only changes. Guidance only: the tool requires no
  picture and refuses no item without one.
- A screenshot is a real capture of the screen worked on; never generate or draw a screen that
  was not captured. No secrets or personal data in a picture: use made-up or masked data.
- The note or ask makes sense unopened: one sentence says what to look at.
- Commands: `--attach <file|dir>` (repeatable) on `ask`, `note`, `amend`; later `zen-inbox
  attach <id> <path>...` (refused on a filed `--prod` ask); `zen-inbox attachments <id>` lists.
  `png jpg jpeg gif webp svg mmd`; 10 MiB a file, 12 files and 25 MiB an item. Files are
  copied into `~/.cache/zen/attach/`.
- The user presses `o` in the cockpit: `zen-view <id>` opens one offline page in the browser.
- Who does what: a worker captures screen work before editing and after, leaves the files in
  `~/.cache/zen/proof/<task>/` and names them in `WORKER_DONE`; whoever files the note or ask
  (orchestrator, chief, or a worker filing its own) attaches them. The orchestrator passes their
  paths to chief in its merge line.
- A `[Attached: <path>]` line in a message is a file the user pasted: read it with the Read tool
  when it matters; it may hold personal data, so never copy it into the board, a commit or a
  public repo.

#### Writing for the cockpit

Note bodies, briefs, and an ask's question, context and options render as
markdown in a ~92x29 pane (titles and list rows stay one plain line):

- Open with a **bold lead line**: the outcome or the call, in one sentence.
- Then short bullets, one fact each; no walls of text.
- Commands, paths, IDs and flags in `code spans`.
- Fenced blocks for anything to copy, every line 70 chars or less.
- Headings (`##`) only in long notes; tables for comparisons.
- An ask: a one-sentence question, then short options that each carry their
  consequence (`-o "Keep glamour: no new code"`).
- A Human Only step or check: its words and ask forms are in `human-part.md`.
- An ask that offers would-be finds as one new task: `would-be-ask.md`.

The user never reviews diffs. A worker is done only on `WORKER_DONE <id>`; then the
orchestrator:

- checks green was reported and one normal-tier Nanduti review round ran, then runs
  `zen-merge --background`: a rebase when the base moved, `zen-gate` on the branch diff,
  the repo's checks, `git merge --ff-only` into the base (`dev`, or the
  single branch) in the repo's main checkout, `zen-release --dev --yes --bump patch`
  on `dev` only, then cleanup (below); it
  files the shortcut follow-ups as one proposal itself
- leaves **done** to `zen-merge`'s board phase (tag and shas in the note); on
  exit 7 it reruns `zen-merge` or marks it Done via MCP, and on `board skipped`
  (no `Task:` trailer) it marks it Done itself
- sends a confirmed review finding back to the worker before `zen-merge`, or drops it
  with a line in the Done note, and classifies each leftover step: Human Only (device,
  secrets, messages to people, outside logins, purchases, irreversible destruction)
  goes to chief for the checklist; Human Approval (an agent can run it from this
  machine once approved: pushes, settings edits, deploys, prod scripts)
  becomes an ask on the origin task stating the exact commands:
  `zen-inbox ask <task> -q "<what the agent will run>. Approve?" -o "Approve: an agent
  runs it" -o "I'll do it myself" -o "Later" --rec a` (`--prod …` for prod actions,
  which only the user answers); after running it, `zen-inbox ran <id>`, and a check of
  its result is filed with `--after <id>`
- runs a worker's `Local steps` after the merge, with no ask:
  A step on this Mac that can be undone (a link script, installing a rebuilt tool, a
  migration or seed on a local database) runs without an ask; before a step that touches
  a database, take a fresh copy of it. List each step in the finish note. Not covered:
  prod, pushes, secrets, permissions, settings, `--force` on a link script, deleting
  data, restarting the agent-manager daemon or the cockpit, anything outside this Mac or
  that cannot be undone.
- leaves cleanup to `zen-merge`: archive the session, `git worktree remove <path>`,
  `git branch -d <branch>` (`-D` once `git merge-base --is-ancestor <branch> dev`
  confirms it), and the one line to chief

Single-branch repos (`main` or `master` only, such as dotfiles): `zen-merge` lands
locally and reports `push pending`; the orchestrator files the push as a prod-action
ask (Write permissions) and pushes only after "Approve". Prod releases and deploys of
dev+prod repos go through the same ask.

Start chief from any shell; check `agent-manager sessions` first so only one runs:

```
zen-route spawn normal \
  --name chief \
  --saved chief \
  --env role-chief \
  --group chief \
  --prompt "Start: check the board."
```

## Study sessions

When asked for the Nanduti tutor, reuse the named `tutor` session in group
`me`. Revive it if stopped. If absent, resolve the vault directory from
`~/.claude/second-brain.json` and launch in that directory with
`zen-route spawn normal --provider codex --name tutor --group me --saved tutor --env role-tutor --no-worktree`.
The private vault holds the tutor instructions and lesson checkpoint.

## Commit → dev release routine (every repo)

Each batch of work on a dev branch ends the same way, in every repo touched
(`repos` in the vault config), not just the one the session started in:

1. `zen-commit --all -m "<type>(<scope>): …"` — one commit per logical change.
2. `zen-release --dev --yes --bump patch` — bumps the version to `-dev.N`, tags and
   pushes. Skipping this leaves the dev branch on the prod version number (happened on
   2026-10-14).
3. Board: **done** (or a status note) on the task, with the release tag in the note.

Single-branch repos skip step 2: `zen-release --dev` refuses `prod`, `main`,
`master` and the saved release target. Prod releases and deploys are not part of
this routine; each one needs an approved prod-action ask (`~/.claude/CLAUDE.md`).

## Branch model

Two models; the tooling detects which one a repo uses from its local branches.

- **dev + prod**: agents land and dev-release on `dev`; `prod` is reached only by a
  prod release (`zen-release`, `.git/zen-release.json` branches `dev → prod`).
  `zen-merge` picks this model when the repo has a `dev` branch.
- **single-branch** (`main` or `master` only): agents land on that branch locally,
  never cut a dev release, and the push waits for an approved ask. `zen-merge` picks
  this model when there is no `dev` and the main checkout is on `main` or `master`.

Anything else (no `dev`, checkout on another branch) is refused with exit 6;
`zen-merge` never creates a `dev`. Landing on `prod` is always refused, and so is
the saved release target in a dev+prod repo. `zen-release` pre-fills `dev → prod`
on a first run when both exist.
`zen-sweep` reports `branch-model` drift in personal repos only: `dev` without
`prod` (or the reverse), a `main`/`master` left beside dev+prod, or a dev+prod repo
whose `origin/HEAD` is not `dev`.

The per-repo model list lives in the vault (`repos.branch_models` in
`config/zen-flow.json`). Public ones: dotfiles is single `master` (raw URLs and
clones depend on it); the vault is single `main` (never a worker target, never
released).

Moving a repo to dev+prod, in its main checkout with a clean tree (local steps):

1. Keep the released history as `prod`: `git branch -m main prod` (or `master`).
   Never cut `prod` from `dev`.
2. Create `dev` if missing: `git branch dev prod`, then `git switch dev`.
3. Delete a leftover `main`/`master` already merged into `prod`: `git branch -d main`.
4. Write `.git/zen-release.json` with `"branches": {"source": "dev", "target":
   "prod"}` (or run `zen-release --reconfigure` and accept the defaults).

Remote steps are prod actions or Human Approval: pushing `dev` and `prod` goes through
an approved ask; the GitHub default branch (`dev`) and branch protection on `prod` are
`gh` repo settings, so Human Approval. After the default branch changes, `git remote set-head origin -a`
refreshes the local `origin/HEAD` that `zen-sweep` checks.

## Paid API models (pi)

pi runs pay-per-use API models inside `pi-box` (Docker box, no repos, secrets or host
services; see `pi-box/README.md`). Agents never start pi, spawn a pi session, or call
those APIs on their own: each use is a
`zen-inbox ask <task> --prod run --repo dotfiles --cmd "<exact command>"` that the user
approves in the cockpit, then chief runs it. The user's own pi use needs no ask.

Pi is disabled in automated routing. The following setup and commands are for a separately approved user-directed pi-box run.

- **Logged-in browsing:** a task that needs the user's own logins (reading their
  dashboards, inboxes, notifications) also routes to pi-box: the run drives the user's
  everyday Chrome through the `browser` MCP tools. The ask line says the run may use
  the user's Chrome; only one run at a time holds the browser.

- **Ask command:** `mkdir -p ~/pi-box/work/<id>/out`, then
  `python3 pi-box/contract.py command <id> <goal-file>` in the dotfiles repo prints the
  exact `agent-manager spawn --tool pi --env pi-box --group pi-box --directory
  ~/pi-box/work/<id> --model venice/glm-5-3-flash-uncensored --prompt "…"` line (default
  GLM 5.3 Flash Uncensored; fallback `venice/deepseek-v4-1-flash-uncensored`).
- **Contract:** the session writes deliverables to `out/` and `RESULT.md` with non-empty
  `## Summary`, `## Sources`, `## Left undone`, and ends with `WORKER_DONE <id>`.
- **After `zen-await` returns:** run `python3 pi-box/contract.py check <id>` (exit 1 lists
  the gaps), read `RESULT.md`, note it on the task with the `pi-box cost` figure, archive
  the session. There is no merge step.
- **Cap:** the wrapper refuses to start (exit 4) once the month's spend plus a reserve
  would pass $10 and warns at 80%; the ask line should quote `pi-box cost`.
