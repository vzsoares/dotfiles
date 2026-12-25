# scripts

Utility scripts for this dotfiles repo. The Python scripts are
[`uv`](https://docs.astral.sh/uv/) single-file scripts — they declare their own
deps in a `# /// script` header and run via the `#!/usr/bin/env -S uv run --script`
shebang, so no virtualenv setup is needed.

The `zen-*` commands are symlinked onto `PATH` by the root `./link-bin` script,
which owns the authoritative name → source table. `./link-bin --check` reports
drift (missing, dangling, or unmanaged links) without changing anything.

The commit, merge and release links still run Python. To try the opt-in
Rust commands, follow [the Git workflow instructions](../zen/README.md#git-workflow).
Keep both implementations during each tool's seven-day soak. They use
the same state files, so resume a failed run with `--resume` for release
or the same session for merge after rollback.

## Commands

| Script | Command | What it does |
|---|---|---|
| `commit.py` | `zen-commit` | Conventional-Commit helper: stage → secret-scan → AI message (claude haiku) → commit. |
| `release.py` | `zen-release` | Resumable release orchestrator: version bump, tag, changelog, push, GitHub release. A full release needs `--approval <id>` (exit 3 without); `--dev` refuses prod/main/master and the saved target. |
| `await.py` | `zen-await` | Waits on agent-manager sessions and classifies the last message (done, escalation, idle, dead). A turn ending with a Bash background run pending is not idle (up to `--bg-grace`, 45m). Ported to `zen/` (Rust); the script is the fallback until the soak ends. |
| `gate.py` | `zen-gate` | Flags skipped tests, widened timeouts, auth bypasses and other fake greens in a branch diff. |
| `first_use.py` | `zen-first-use` | Records that a session other than the author used a branch's changed screens (`record`), and says whether the branch needs that and has it (`check`: 0 or 9). Tests: `uv run scripts/test_first_use.py`. |
| `merge.py` | `zen-merge` | Lands a worker branch, also in the background: rebase, gate, the repo's checks, ff-merge, dev release, session + worktree cleanup (first `just wt-db --drop` when the worktree's `.env` names a `core_wt_*` database; a failure only warns). Resumable; `MB-<id>` and `<id>-P<n>` task IDs are reduced to `<id>`; `--dry-run` prints `dry-run, nothing changed` and JSON `cleanup: dry-run`. |
| `merge-check.sh` | — | What `zen-merge` runs for this repo: `bash scripts/merge-check.sh <base>` (or `--all`) picks the checks the changed paths need (their tests, `shellcheck` findings the branch adds, Go vet and tests, `cargo fmt`, clippy, unit tests and six parity shards for `zen/` or `inbox/`, `zen-role check`), runs up to 6 at once, prints a line per part and each failure's output, and names every path with no check. Exit 1 on a failed part, 2 on an unknown base. Tests: `bash scripts/test_merge_check.sh`. |
| `am_prune.py` | `zen-am-prune` | Deletes agent-manager session rows archived more than `--days` ago (default 3). Dry run by default: prints each row it would delete and each kept row with its reason (live or unarchived, named chief/orchestrator, inside the window, an open zen-inbox decision or pending answer/note reply, an open `delivery_log` entry, Claude sessions with tool calls but no telemetry meta, no archive time). `--apply` runs `zen-telemetry fill` first, re-reads `sessions --json` before each `agent-manager delete <id>` (never SQL; `state.db` is read only for `last_status_at`), skips a row that came back and stops at the first failed delete. Weekly via the `am-prune` zen-report job. Tests: `uv run scripts/test_am_prune.py`. |
| `role.py` | `zen-role` | Per-role Claude Code config for agent-manager sessions, from `agent-manager/roles.json`: `list`, `show <name> [--json]` (mode, flags and settings overlay a role resolves to; a role with `isolate` loads only the global sections and skills it names), `check` (validates the file against the presets, the skill dirs and `agent-manager/roles/`), `build` (sets one env profile `role-<name>` per role: `ZEN_ROLE` and a `PATH` led by `agent-manager/shim`; idempotent, never removes a profile). `agent-manager/shim/claude` calls its `launch` for a session with `ZEN_ROLE` set. Tests: `uv run scripts/test_role.py`, `bash agent-manager/test/shim.sh`. |
| `board.py` | `zen-board` | Everyday Notion board ops over REST: check, next, start, done, wontdo, add, note, priority, relate, checklist, stale, project, page, plus proposals and counts: an agent's `add` only proposes a task. `page <id> [--json]` reads a task: title, status, url and the body as markdown (tables, nested and toggled blocks), with the block kinds left out; it writes nothing and exits non-zero rather than print part of a page. |
| `night.py` | `zen-night` | The night shift. `start [--until HH:MM] [--dry-run]` (chief or the user's shell, refused by `git/hooks/pre-push`'s agent rule, so also in an agent-manager terminal; a session that copies chief's id gets through; `--dry-run` anyone and writes nothing; a second start fills in missing rounds) checks the AWS logins in `night.aws_profiles` of `~/.config/zen/config.json`, usage, disk, load, cockpit and resume-watch, arms one `zen-report` one-shot to chief per :00 and :30 until the end (default 09:00) and holds `caffeinate`. `round [--json]` lists in flight, forgotten, stale and new tasks and the limits (live workers, counting only sessions at work: `finished` and `idle` take no slot, and `free` does not subtract Approva's kept slots; disk; Claude usage) without writing to the board; a failed or slow tool reads `unknown`, never empty. `mark <id> started\|done\|parked\|failed\|skipped "why"`, `stop`, `status [--json]`, `report [--json]` (one row per shift in `night_shifts` of zen-flow.db). State and `<date>.jsonl` in `~/.cache/zen/night/`; `ZEN_NIGHT_NOW` pins the clock. Tests: `uv run scripts/test_night.py`. |
| `sweep.py` | `zen-sweep` | Read-only report of dirty trees, unpushed work, stashes, orphan branches/worktrees, `branch-model` drift and `hooks-path` repos that skip the global pre-push hook. |
| `lock.sh` | `zen-lock` | `zen-lock <name> [--wait SECS] -- <cmd>` runs cmd holding `~/.cache/zen/<name>.lock` (mkdir, owner file, released on exit/INT/TERM; stale owner taken over; a takeover guard left by a killed waiter expires after 60 s or when its pid dies; exit 75 on timeout). Waiters get the lock in arrival order: each drops a ticket in `~/.cache/zen/<name>.queue/` (session, pid, host, command) and only the oldest live ticket may take the lock. `core-heavy` has 2 slots (`core-heavy.lock`, `core-heavy.2.lock`; other names 1; `ZEN_LOCK_SLOTS` 1-9 overrides): two different repos may run at once, never two runs of one repo (its git common dir, so every worktree; the `repo=` line of owner and ticket), and a run outside git or from an older zen-lock is alone. A ticket waiting only for its own repo is passed by younger tickets of other repos. `status` and `break` cover both slots. `lock.sh` without `perl` uses one slot; a ticket whose pid is gone is pruned by the next poll, and a waiter still on an older zen-lock (no ticket) is simply not ordered. Quiet by default: full output goes to `~/.cache/zen/lock-logs/*.log` (pruned past 7 days), only the last 40 lines plus `zen-lock: <name> exit N · waited Ns · ran Ns · log <path>` print, and the exit status passes through; each run appends a tab-separated line (UTC time, name, session, waited, ran, exit, command cut to 200) to `~/.cache/zen/lock-stats.tsv`. Don't pipe it through grep/head/tail. `status <name>` (holder, then the queue in order with session, wait so far and command; also reports a leftover guard), `break <name>` (also removes it). Tests: `bash scripts/test_lock.sh`. |
| `resume-watch.sh` | `zen-resume-watch` | Always-on watcher in chief's `resume-watch` terminal: every minute revives a dead, unarchived `chief` (at most once per 5 min); every 5 min sends `agent-manager send` "limit has reset" to running claude sessions whose screen shows a usage limit, once a haiku probe passes (re-probed every 10 min). The session's transcript decides where there is one: it must end on the limit stop, checked again right before the send, and one stop gets one "Continue" (until the watcher restarts: its state folder is new each time unless `ZEN_RESUME_STATE` is set). A passing probe at first sight means a limit the probe does not see (one model's): the session is resumed after the reset time in the error, or named once as needing you when it gives none; without a transcript the screen is ignored. After a confirmed wait, 5-hour, session, weekly and usage limits are resumed at once; a model's limit still waits for its time. A stop whose reset (without one, the stop itself) is over 12 hours old is named once and not resumed, and so is a reset time given in another zone than this machine's; a failed send is retried at the next 3 scans without a probe, then dropped; every minute pass also runs `zen-rotate tick` (never while a confirmed limit is waited out; a failing or missing `zen-rotate` prints one line); every 5th pass runs `zen-inbox delivery scan`, the backstop for a closed cockpit (a failing or missing `zen-inbox` prints one line). `--once` runs one pass; `ZEN_RESUME_PROBE_WAIT` sets the probe interval; `ZEN_RESUME_STATE=<dir>` keeps the seen/pending/waiting state across runs. With `resume.limit_switch` true (off by default) the Rust watcher also offers `zen-resume-watch switch <id>`, which moves a limited session to Codex (`docs/wiki/architecture/limit-switch.md`); the script has no switch. Tests: `bash scripts/test_resume_watch.sh` (`ZEN_BIN=<zen>` runs them against the binary, as `zen/crates/zen/tests/resume_script.rs` does). Ported to `zen/` (Rust); the script is the fallback until the soak ends. |
| `rotate.py` | `zen-rotate` | Restarts chief and the orchestrator in place every 6 h (`zen.json` `rotate`, both roles off by default): asks the session for a handoff note in `~/.cache/zen/handoff/<role>/`, types `/clear` once it answers `HANDOFF_READY` at rest, and resumes it from the note plus its saved prompt; the session id never changes. `tick` (run by `zen-resume-watch`), `status [--json]`, `now <role>` / `now --session <id> [--saved <name>]`, `check-note <path>`, `resume <role>`. Tests: `uv run scripts/test_rotate.py`. See `docs/wiki/architecture/agent-rotation.md`. Ported to `zen/` (Rust); the script is the fallback until the soak ends. |
| `../zen/` (Rust) | `zen-inbox` | Decision inbox: agents `ask`, the `watch` cockpit answers by pick, free text or talk; batched delivery. See `zen/README.md`. |
| `telemetry/` (Go) | `zen-telemetry` | Hook that logs every agent tool call to `zen-flow.db`; weekly time-sink report for chief; `fill` writes missing session meta (run by `zen-am-prune --apply`). |
| `pgp.py` | `zen-pgp` | gum-driven `gpg` encrypt/decrypt helper (symmetric or to a recipient key). |
| `env-build.py` | `zen-env` | Resolves `.env.example` parameters from AWS SSM Parameter Store. |
| `view.py` | `zen-view` | `zen-view <d1399.1\|n12> [--no-open] [--out FILE]`: builds one offline HTML page (`~/.cache/zen/view/<owner>.html`) for an inbox item's pictures: images as data URIs, before/after pairs side by side, mermaid diagrams (fences in the body and `.mmd` files) drawn with the library `./link-bin` installs. A CSP forbids every network load. Reads `zen-inbox attachments/show/notes --json`; tests: `uv run scripts/test_view.py` |
| `hash.sh` | `zen-hash` | `sha256sum` helper: hashes files given as args, or gum-picks them. Ported to `zen/` (Rust); the script is the fallback until the soak ends. |
| `ytdl.py` | `zen-ytdl` | Interactive `yt-dlp` downloader with WhatsApp-safe re-encode. |
| `doc.sh` | `zen-doc` | Adds PDFs/docs to the second-brain vault as Markdown (markitdown/docling) and refreshes the qmd index. `fetch <url> --name SLUG` snapshots a web page or PDF as `SLUG-<date>` with `url:` frontmatter; `add --url` stamps a page saved by hand. Tests: `bash scripts/test_doc.sh`. |
| `wrapup.sh` | `zen-wrapup` | SessionEnd hook: digests the transcript and runs the `wrapup` skill headless (memories, vault session log, consolidation). |
| `chief.py` | `zen-chief` | `zen-chief "<message>"` queues a message to the one live, unarchived session named `chief` (`agent-manager send --from zenha`) and prints the message id; `--status <id>` prints queued/held/delivered/dropped/answered; `--json`. Exit 3: no live chief (the panel queues the message on this one); exit 1: several chiefs, or agent-manager failed or refused. The `zen-inbox watch` panel (`c`) runs it. Tests: `uv run scripts/test_chief.py`. |
| `route.py` | `zen-route` | Nanduti launch routing from `agents/routing.json`; `models` moves tiers to newer models through an overlay (`docs/wiki/architecture/harness-routing.md`). Tests: `uv run --with pytest python -m pytest test_route.py` in `scripts/`. |
| `report.py` | `zen-report` | Scheduled routines (06h/12h/18h work reports, Monday survey and board sweep), run by the `launchd/` agent `local.zen.report` every minute (an idle tick takes no lock). `tick` spawns each due job as its own session (`zen-route spawn normal --name <job>-<MMDD> --group me --env role-worker --saved routine`, prompt `[zen-report] <job> <slot>[ (late by …)]: <prompt>`; `report.jobs[].spawn` sets `group`, `directory`, and `note: true` issues the session a one-use `zen-inbox note-grant` that expires with the slot's window, at most 12 h; legacy `model` and `effort` keys are ignored with a warning). A live session of that name already there counts as sent; a failed spawn, or `spawn: false`, delivers through `zen-chief "[zen-report] <job> <slot>: <prompt>"` (log: `fallback: chief (<reason>)`). `status [--json]` shows `spawned <session id>`; `run <job> [--force]`. One-shots: `at <when> [--to <session>] [--expires <dur>] [--key <name>] "<prompt>"` (`YYYY-MM-DD HH:MM`, `HH:MM` or `+<dur>`; stored in `~/.cache/zen/report/once.json`, survive restarts), `list [--all]`, `cancel <id>`; `tick` sends them with `agent-manager send`, late ones too (`--expires` marks them `missed`), and an unresolvable target falls back to chief after 1 h. Schedule: `zen.json` `report.jobs` (machine override in `~/.config/zen/config.json`). A daily slot is due until `window_until`, only the latest runs after a wake (the rest `stale`), an undelivered one is `missed` with a banner. State, `report.log`, `launchd.log` in `~/.cache/zen/report/`; `ZEN_REPORT_NOW` pins the clock. Install: `launchd/link` (macOS; `--uninstall`). Tests: `uv run scripts/test_report.py`. Ported to `zen/` (Rust); the script is the fallback until the soak ends. |
| `../zen-relay/relay.ts` | `zen-relay` | CONNECT relay for apps on the tailnet (macOS, launchd `local.zen.relay`): a secret and allowed hosts per app, private addresses refused. `list`, `add`, `remove`, `new-secret`, `status`, `install`, `uninstall`; changes only look without `--apply`. See `zen-relay/README.md`. Tests: `bun test ./zen-relay/`. |
| `bell.sh` | `zen-bell` | Plays a feedback sound / desktop notification, unless the terminal is focused. `--chief` (Stop hook): acts only when `$AGENT_MANAGER_SESSION_ID` is the unarchived `chief` session, and then banners even with `bell.enabled=false` (no sound). Ported to `zen/` (Rust); the script is the fallback until the soak ends. Tests: `bash scripts/test_bell.sh`, parity in `zen/`. |
| `npmrc-unscope.sh` | | `npmrc-unscope.sh [--check] [file]` removes a default `registry=` line pointing at CodeArtifact from `~/.npmrc` (scoped registries, tokens and all else untouched; `--check` never edits, exits 10 if one exists and lists each such line with tokens, URL userinfo and account ids masked; otherwise prints only a count). Run by the `aws` wrapper in `zsh/codeartifact.zsh` (zsh with that function loaded only, not bash or `package.json` scripts) after `aws codeartifact login --tool npm`, which also adds `--namespace @approva` when missing. Tests: `bash scripts/test_codeartifact.sh`. |
| `config.sh` | `zen-config` | Reads personal settings from `zen.json` (+ untracked `~/.config/zen/config.json`). Ported to `zen/` (Rust); the script stays for callers that run it by path (`.zshrc`, `bell.sh`, `commit.py`, `wrapup.sh`, `caffeinate.sh`) and as the fallback. |
| `run.sh` | — | Fuzzy picker that lists & runs the scripts in this dir (and aliases). |
| `screenkey.sh` | — | Loops `screenkey` for on-screen keystroke display (demos/screencasts). |

### zen-commit
```
zen-commit                 # interactive: pick files, AI message, confirm
zen-commit --all --yes     # headless: stage everything, accept AI message
zen-commit --all -m "..."  # headless: verbatim message, skip AI
zen-commit --all --yes --task 42  # appends a "Task: #42" trailer
```
Stages files, scans the staged diff for secrets/sensitive files, generates a
Conventional Commit message, then lets you commit / edit / regenerate. Runs
headless (no `gum` prompts) when there's no TTY or `--yes`/`-m` is given. The
secret guardrail aborts on findings; `--force` overrides it.

Env files are flagged by name, with two exceptions: the documentation suffixes
(`.env.example`, `.sample`, `.template`) and **encrypted** ones (`.env.gpg`,
`.age`, `.asc`, `.enc`) — the latter committed on purpose beside a decrypt
script. The suffix is not enough on its own: the guardrail also reads the
staged bytes and still aborts if they aren't an encrypted blob, so renaming a
plaintext `.env` to `.env.gpg` does not get past it.

### zen-release
```
zen-release setup          # run once per repo: detect tools, configure branches/phases
zen-release                # full release
zen-release --dev          # quick dev (-dev.N) release on current branch; refused on prod/main/master/target
zen-release --resume        # continue a release interrupted mid-run
zen-release --yes --bump <patch|minor|major> --approval <id>   # headless
```
A full release fails closed: with `--yes`, inside an agent session, or without a TTY
it needs `--approval <id>`, an ask filed with `zen-inbox ask <task> --prod release
--repo R --branch B --sha S` and answered Approve. It is consumed once, before the
first mutating phase, and must match the repo (main checkout name), target branch
and full tip sha of the chain's first branch; otherwise it exits 3 and prints the ask
to file. A TTY run in your own terminal may go without one after a default-No
confirm. `--resume` reuses the consumed id unless the branch moved before the
merge; `--dry-run` never consumes. `--dev` needs no approval. The global pre-push
hook then lets one push through on the used approval, recorded in the inbox, when
the tip adds only the root package version (parsed, not pattern-matched) and
`CHANGELOG.md` to the approved sha. A hotfix-on-target release (the target has
commits the approved sha lacks) is refused; file a `--prod push` ask for the tip.
Resumable, interactive orchestrator — state is saved so an interrupted run can
`--resume`. `--dry-run` echoes mutating commands instead of running them.

A release flows up a **merge chain**, target last: the branch you're on → the
configured source → the target (e.g. `feature/x → develop → master`). On a
feature branch it merges up through the source; on the target with no source it
releases in place (no merge, no checkout). `--source`/`--target` override the
saved config for one run. See `docs/wiki/architecture/release-tooling.md` for the
full design, `BACKLOG.md` for future work. A first run pre-fills source `dev`,
target `prod` when both branches exist (also headless with no saved config).

### Agent orchestration (zen-await, zen-gate, zen-first-use, zen-merge, zen-sweep)

Repeated orchestrator work as scripts, so an agent only wakes on a non-zero exit.
All take `--json`; the header of each script is the full reference.

```
zen-await <session>... [--timeout 4h] [--new]   # 0 done · 10 escalation · 11 idle · 20 dead · 124 timeout
zen-await --summary <session>...                # classify each last message now; worst code wins
zen-gate [--base dev]                           # 0 clean · 1 hits (file:line rule)
zen-first-use record <author> --file <json>     # 0 recorded · 2 refused (the author, a bad entry)
zen-first-use check <author> [--base BRANCH]    # 0 valid or not needed · 9 missing, failed or stale
zen-merge <session> [--base dev] [--phase N/M] [--task ID] [--dry-run]
          [--background [--leftovers FILE] [--wake]]
                                                # 0 landed · 2 gate · 3 rebase or base moved · 4 dirty · 5 release · 6 refused · 7 board · 8 checks · 9 first use
zen-merge --status                              # landings running, interrupted or ended in 24 h
zen-sweep                                       # 0 clean · 1 findings; never changes anything
```

- **zen-await** loops `agent-manager wait` and reads the last `end_turn` text from
  `~/.claude/projects/<slug>/<agent_session_id>.jsonl`; a `pi` session's last `stop`
  message comes from `~/pi-box/agent/sessions/--<dir>--/*_<agent_session_id>.jsonl`
  (host pi: `~/.pi/agent/sessions`). `WORKER_DONE <id>` /
  `SPEC_READY <id>` = done; `failing · tried · cause · needs` = escalation. Agents run
  it from Bash with `run_in_background`; `--new` ignores a message already there.
  A live worker with no reply yet is waited on for up to 10m, then reported idle; an
  archived, stopped, dead or errored session is dead (20) unless it ended with a done
  marker. A session counts as gone only when a readable, non-empty list shows it dead
  or omits it twice 5s apart; an unreadable or empty list keeps it waiting. An
  unreadable list at start-up exits 2 ("agent-manager sessions failed").
  Re-run it after an agent-manager restart, which kills background runs.
- **zen-gate** scans only added lines (docs skipped). `shortcut:` markers print as
  follow-ups, not failures. `.zen-gate-allow` takes `<path glob> [rule]` per line.
- **zen-first-use** stores `~/.local/state/zen-first-use/<author>.json`: the tester, the
  time, the commit, the checks with their proof files, and a content id (`git patch-id
  --stable` of the branch's diff without docs and tests). A clean rebase keeps the id, a
  code edit changes it; an edit of whitespace alone does not. Screens are changed `*.tsx
  *.jsx *.vue *.svelte *.html *.css *.scss` files, tests excluded. `config/zen-merge.json`
  in the vault adds or drops globs per repo (`*` also crosses `/`):
  `{"repos": {"~/code/x": {"screens": ["ui/*.rs"], "not_screens": ["*.html"]}}}`. No file
  means the defaults; a broken one is exit 1, never "not needed". The base is found as in
  zen-merge. `--not-visible "<reason>"` replaces `--file` when nothing visible changed.
- **zen-merge** keeps state in `~/.local/state/zen-merge/<session>.json`; rerun to
  resume. A repo without `dev` whose main checkout is on `main` or `master` lands
  there and reports "push pending"; any other checkout exits 6. Only base `dev` is
  released. It refuses (exit 6) prod, and the zen-release target branch when the repo has `dev`.
  Its gate phase runs the `zen-first-use check` rules before `zen-gate`: without a valid
  first use of a changed screen it exits 9 and lands nothing, phase merges and dry runs
  included; a check that breaks exits 1. The verdict (`pass by <session>`,
  `not visible: <reason>`, `not needed`, or `not checked: already merged`) is in the
  summary line, the board note and `--json` `first_use`.
  When the base moved it first runs `git rebase <base>` in the worktree. It refuses that
  (exit 3) unless the session is idle, finished or errored, when a remote-tracking ref has
  the branch, and when the branch has merge commits; a conflict is aborted and the branch
  stays put. A branch with nothing left to land also stops there. A later failure prints where the rebased branch is now and was before.
  After the gate it runs the repo's checks: `just merge-gate`, else `checks` from
  `config/zen-merge.json` in the vault, else none (`checks: none` in the summary):
  `{"repos": {"~/code/x": {"checks": "make check BASE=<base>", "lock": "heavy"}}}`.
  `<base>` becomes the base branch; `lock` runs either recipe under `zen-lock <lock>`, and
  a lock that does not come in 2 h is exit 1, not a red run. A red run is run once more: green lands
  as `flaky: first run failed`, red is exit 8 with the last 40 lines. Output:
  `~/.local/state/zen-merge/<session>.checks.log` (`.checks.first.log` for the red one).
  The worktree must be clean and on the same commit afterwards (else 4), and exactly that
  commit is merged. A base that moved during the checks means one more round, then exit 3.
  `zen-lock merge-<repo>` is held throughout, so landings in one repo queue.
  `--background` lands in a detached copy that survives the caller's turn and shell. A
  failure sends the caller one message; a green landing sends chief the summary line plus
  the text of `--leftovers`, and the caller only with `--wake`. `--status` shows a landing
  whose process is gone as `interrupted`, with the command that resumes it.
  A refused `archive` whose error names `--force` is retried once with it.
  Its last phase runs `zen-board done <task> --note "<tag> · <shas>"` from the
  branch's `Task:` trailer, or the base reflog's `merge <branch>:` range once merged
  by hand, or `--task` (skipped without an ID); exit 7 = that step failed.
  `--phase N/M` on a non-final phase runs `zen-board note` instead and leaves the
  task open (`board noted`). A last phase files one `zen-board add --leftover`
  proposal for the gate's shortcut follow-ups (`--json` gains `proposal`, `p12` or
  `""`); a failure only warns.
  After archiving the worker it runs `agent-manager kill <id>` so the process
  exits (~250 MB each). Skipped when the session was already dead (probed before
  the archive) or is the calling session (`$AGENT_MANAGER_SESSION_ID`). A failed
  kill only warns; exit stays 0. `--json` gains `stopped` (`killed`,
  `already dead`, `self`, `failed`, `(dry-run)`); `--dry-run` prints the kill.
- **zen-sweep** covers the vault `repos` (config/zen-flow.json) plus
  `~/code/personal/*`, and every worktree of each. A linked worktree with a live
  session is skipped and noted as `live worker: <path> (<branch>)`; the main checkout
  is always checked. Session parsing is shared in `scripts/lib/sessions.py`.
  Repos under `~/code/personal` also get `branch-model`: `dev` without `prod` (or
  the reverse), a `main`/`master` beside dev+prod, or a dev+prod `origin/HEAD`
  other than `dev`. Single-branch repos are valid.
  A repo-local `core.hooksPath` shadows the global prod-push gate: `hooks-path`
  warning, except a husky value (`.husky` or `.husky/_`), noted as `husky hooks:
  prod gate via zen-release only`.

### zen-board
```
zen-board add "<title>" --project <p> [--related <id>] --why "<line>"   # agent: proposal p12
zen-board add "<title>" --project <p> --asked "<the user's words>"      # chief / user session
zen-board proposals [--all]                                             # open, asked, applying
zen-board proposals triage <p> fold|drop|merge [--into X] --why "<line>"
zen-board proposals ask | apply | settle <p> make|fold|drop
zen-board counts                                                        # open, opened, closed today
```

- An agent session (`AGENT_MANAGER_SESSION_ID`, `AGENT_MANAGER_AGENT_PID` or
  `CLAUDECODE`) never creates a task without `--asked`; only chief and sessions the
  user opened may pass it. Proposals live in `zen-flow.db` (`task_proposals`).
- `ask` files one `zen-inbox` ask per proposal (10 at most, one group at a time,
  expiring after 7 days); only the user's pick creates a task.

### zen-inbox
```
zen-inbox ask <task> -q "<question>" -o a -o b --rec a   # prints 580.1 (--gate: 580.g)
          [--title "<task title>"] [--brief "<1-3 lines>"]  # session+task context
          [--body "<md>" | --body -]  # markdown under the question: commands, lists
zen-inbox ask <task> --manual -q "<step the user runs>" [--body ...]  # Done/Later; Done: typed y in the panel
zen-inbox ask <task> --prod release --repo R --branch B --sha <40 hex>  # Approve/Hold; exit 2 when R releases to another branch
zen-inbox ask <task> --prod push --repo R --branch B --sha <40 hex>  # replaces the open push ask for R and B
zen-inbox ask <task> ... --after <id>        # hidden until <id> has run (used, pushed, Done, ran, answered)
zen-inbox ran <id>                           # asker only: the approved --agent-runs step has run
zen-inbox approval use|check <id> --action A --repo R --branch B --sha S [--by who]
zen-inbox approval use|check --match --action A --repo R --branch B --sha S  # oldest approved unused, for 12 h after the answer
zen-inbox ask <task> --prod run --repo R --cmd "<exact command>"  # prod script/migration
zen-inbox approval use|check <id> --action run --repo R --cmd "<exact command>"  # byte for byte
zen-inbox approval pending --repo R --branch B  # read-only: used release asks not yet pushed
zen-inbox approval push <id> --repo R --branch B --sha S  # a release's one push
zen-inbox approval open [--json]  # read-only: approved in the last 12 h and not yet run; exit 1 when none
zen-inbox brief <task> [--title ...] [--text ...] [--session <id>]  # set/replace it
zen-inbox amend|withdraw <id> [--force]                 # asker only, --force for chief
                                             # amend: -q, -o, --rec, --context, --body
zen-inbox list [--all] | show <id>                      # --json on both
zen-inbox answer <id> (<letter> | --text "...") [--note "..."]  # not a --prod ask, nor Done on --manual
zen-inbox resolve <id> [--note "..."]                   # settled in talk; not --prod
zen-inbox retry <session>                    # resend a failed or waiting delivery or note reply
zen-inbox retry --waiting                    # one pass: send what waits for a session that is back
zen-inbox note [<task>] --title "<one line>" [--body "<md>" | --body -]  # chief, or one use of a grant; prints n12
zen-inbox note-grant <session id> [--task <id>] [--expires <dur>]  # chief or no-session caller; one note, 12 h; prints g3
zen-inbox notes [--all] [--json]                        # visible notes, newest first
zen-inbox read <id>... | --all [--unread]               # mark notes read (n12 or 12)
zen-inbox refile <id> <task|->                          # move a note into a task's thread; - clears
zen-inbox attach <id> <path>... | attachments <id>      # pictures; also --attach on ask/note/amend
zen-inbox watch                  # one row per session; outside agents, y/N Approve
```
SQLite at `<vault>/config/zen-flow.db` (`ZEN_FLOW_DB` overrides). Answers are held
until the asking session has no open decision, then sent as one
`agent-manager send … --from zen-inbox` message (without `--from` when run inside an
agent pane, where agent-manager refuses it). An agent that withdraws its own last
open decision gets the held answers printed on stdout instead of a send to itself.
Answers, note replies and `c` chats for a session that is down (listed, not archived,
dead) are kept as `waiting` and sent by the panel's 15 s pass, or `retry --waiting`,
once it is live again; an archived or missing asker is a failed delivery.
Exit codes: 0 ok · 1 not found or wrong state · 2 usage · 3 recorded, delivery
failed or waiting · 4 vault or db unavailable. `approval use` consumes a prod-action ask
once (exit 1 with the reason when it does not match); `check` never consumes; amend
of a prod-action ask is refused. `--match` takes no id and picks the oldest approved
unused ask bound to all four fields. `git/hooks/pre-push` (global `core.hooksPath`
in `.gitconfig`) runs `check --match` then `use --match --action push` before an
agent push, a force push or a delete of `prod`/`main`/`master` lands (an agent is
an agent env var or a claude/codex/agentmgr-tmux ancestor), asks a default-No
`gum confirm` for a human create or update in your own terminal, and accepts
zen-release's push once via `approval pending` and `approval push`. Before all of that it scans
the pushed commits (`git/secret-scan.sh`): gitleaks with `git/gitleaks.toml` and
each pushed tip's own committed `.gitleaks.toml`/`.gitleaksignore` on every
push, ggshield on `github.com/vzsoares/*` remotes (a skip line when it cannot
run), and a finding refuses the push with ignore/rotate steps. `--no-verify` skips
it; see `docs/wiki/architecture/release-tooling.md`. `watch` is the cockpit panel: one row per
asking session; opening one shows each task's title, brief and asker, then its
questions. Answer walks them (`a`-`d` pick, `f` free text, `s` skip, `t` talk, `v`
view full, `esc` back), a review screen sends them; nothing is recorded before Send.
The open session updates live: amended questions show their new text, ones answered
elsewhere leave the walk, new ones join it. Talk opens `tmux display-popup` on
`tmux -L agentmgr attach -t am_<session>`, then asks which decisions it settled.
It is part of the Rust `zen` binary, built and linked by `./link-bin` (see
`zen/README.md`). See `docs/wiki/architecture/decision-inbox.md`.

### zen-board
```
zen-board check [--json]                          # open tasks with Priority, In Progress → Inbox
zen-board next [--agent] [--json]                 # In Progress, then To Do by Priority,
                                                  # vault next_order, due, age; --agent:
                                                  # To Do without Human Only; --json "rule"
zen-board start <task>                            # In Progress
zen-board done <task> [--note TEXT]               # Done + Conclusion Date, one PATCH
zen-board add <title> --project P [--inbox] [--human-only]   # prints the new ID
          [--human-approval]   # both tags allowed
          [--priority low|medium] [--related <task>]...
zen-board priority <task> low|medium|none         # refuses High and tasks already High (exit 2)
zen-board relate <task> <task>...                 # adds to Related Tasks, keeps old links
zen-board note <task> <text>                      # appends **YYYY-MM-DD:** text
zen-board wontdo <task> --note TEXT               # Won't Do + Conclusion Date, then the note
zen-board checklist <task> <item> [--check]       # append a to-do (or tick the open one
                                                  #   starting with <item>); prints open
                                                  #   count and oldest open item's age
zen-board stale [--days 14] [--json]              # In Progress/To Do/Blocked whose newest
                                                  #   dated note or checklist item (or
                                                  #   creation) is N+ days old
zen-board project <task> [--json]                 # the task's board project tag: vault
                                                  #   projects[].tag, else the name; empty
                                                  #   when unmapped; {id, project, tag}
```
`<task>` is `570`, `#570`, a page URL or a page UUID. `--json` lists `related` as
page UUIDs (no dashes) and `priority` as null when unset. Calls the Notion REST API
(`Notion-Version: 2025-09-03`) on the vault's `board.tasks_data_source`; every ID
comes from the vault `config/zen-flow.json`. `NOTION_TOKEN` is read from the env,
else from the `export NOTION_TOKEN=` line in `~/.zshrc.local`. Exit 0 ok · 1 API ·
2 usage or not found · 3 token/config missing. Block, reopen and triage stay on the
Notion MCP (zen-flow skill).
### zen-telemetry
```
zen-telemetry hook                              # PostToolUse/PostToolUseFailure hook; reads stdin, always exits 0
zen-telemetry import [--days 31] [--dry-run]    # one-time import from ~/.claude/projects transcripts
zen-telemetry report [--days 7] [--slow 30s] [--json] [--due]   # --due: exit 10 if this week is done
zen-telemetry report --by-model [--days 7] [--json]             # tokens by role, agent and model; import fills tool_usage
zen-telemetry filed <week> <sink-key> <task-id> # chief records a filed task
zen-telemetry mark-done <week>                  # chief closes the week
```
A Go module in `scripts/telemetry/` (modernc sqlite, no cgo), built by `./link-bin` to
`scripts/telemetry/bin/` (gitignored), because it runs on every tool call. It logs
only sessions with `AGENT_MANAGER_SESSION_ID` set, into the `tool_*`/`telemetry_*`
tables of `zen-flow.db` beside zen-inbox, and never touches `user_version`. Secrets are
redacted before storage; MCP inputs keep key names only; tool output keeps its size
only. `report` ranks time sinks (Agent/Task, AskUserQuestion, ExitPlanMode and
background runs excluded) and compares tools that do the same job per
`scripts/telemetry/jobs.json`. It never writes to the task board. See
`docs/wiki/architecture/agent-telemetry.md`.
`report` charges a Bash call to the first `primary` executable (jobs.json
precedence list) among its chained exes, else the main exe. `rtk <cmd>` is
unwrapped to `<cmd>`; rtk's own `read`, `recall` and `bypass` key as `bash:rtk <sub>`.

### zen-pgp
```
zen-pgp                    # interactive menu
zen-pgp encrypt [FILE]     # symmetric (passphrase) or asymmetric (recipient)
zen-pgp decrypt [FILE]     # auto-detects symmetric vs. key-based
```

## Conventions

- **Header doc** — each Python script carries a man-page-style banner at the top
  (NAME / SYNOPSIS / OPTIONS / DESCRIPTION). Read it first; it's the source of truth
  for flags and behaviour. Keep it in sync when changing the interface.
- **uv single-file** — declare runtime deps in the `# /// script` block, not a
  `requirements.txt` or venv.
- **gum-driven UI** — interactive scripts shell out to [`gum`](https://github.com/charmbracelet/gum);
  they fall back to headless mode when there's no TTY.
- **Shell scripts** — `bash` with `set -e`.

## Gotchas

- **gum captures stderr → invisible hang.** `gum` draws its interactive widgets
  (choose/input/file/confirm) on **stderr** and reads keystrokes from the tty.
  When shelling out and capturing the selection, pipe **stdout only** (Python:
  `subprocess.run([...], stdout=subprocess.PIPE)`, never `capture_output=True`).
  Capturing stderr hides the UI and the program looks frozen while gum silently
  waits for input. Sneaky part: a blind tmux `send-keys` test still passes with
  stderr captured (default option + Enter selects fine), so confirm the widget
  is actually visible via `capture-pane`.

## Dependencies

- `uv` — runs the Python scripts
- `go` — builds `zen-telemetry` (`./link-bin` runs `go build`)
- `gum` — interactive UI (commit, release, pgp, run)
- `fzf` — fuzzy matching in `run.sh`
- `gpg` — `zen-pgp`
- `claude` — AI commit messages
- `gitleaks` — secret scan in `zen-release` (optional via `--no-scan`)
- `git-cliff` — changelog in `zen-release` (optional via `--no-changelog`)
- `gh` — GitHub release creation in `zen-release`

## Tests

```
uv run scripts/test_commit.py
uv run scripts/test_release.py
uv run scripts/test_await.py
uv run scripts/test_chief.py
uv run scripts/test_gate.py
uv run scripts/test_merge.py
uv run scripts/test_board.py
uv run scripts/test_sweep.py
uv run scripts/test_role.py
bash agent-manager/test/shim.sh
uv run scripts/test_prepush.py
(cd scripts/telemetry && gofmt -l . && go vet ./... && go test ./...)
uv run scripts/lib/test_sessions.py
bash scripts/test_bell.sh
```

`scripts/conftest.py` gives every test a temp global git config with an empty `core.hooksPath`, so the user's global hooks never run in a temp repo.

`zen-inbox` is in `zen/`: `cd zen && cargo test`.

### zen-config
```
zen-config show                 # merged settings
zen-config get bell.enabled     # one key
zen-config edit                 # shared zen.json (both machines)
zen-config edit --local         # ~/.config/zen/config.json (this machine)
```
`zen.json` at the repo root is tracked and public, so it holds no secrets. The
machine file is deep-merged on top. Env vars (`ZEN_BELL_OFF=1 …`) win over both.
Scripts read keys at runtime; shell-side keys (`bell.threshold`, `bell.ignore`,
`git.fetchIntervalMinutes`) apply to new shells.
