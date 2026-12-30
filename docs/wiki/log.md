# Wiki Log

## [2026-05-25] bootstrap + ingest | Project overview & fresh-install guide
Bootstrapped the wiki (index.md, log.md). Ingested a project overview from README, link scripts, .zshrc, mise config, and submodules. Created a fresh Manjaro i3 install guide and folded in the user-provided Spotify/PipeWire audio fix as a dedicated, cross-linked page. Noted two source discrepancies: README lists `packer` but nvim uses lazy.nvim; clone path is load-bearing (`~/code/personal/dotfiles`).
Pages created: overview.md, guides/fresh-install.md, guides/audio-pipewire-spotify.md, index.md, log.md

## [2026-05-25] reorg | Nest install guides under manjaroi3/
Moved fresh-install.md and audio-pipewire-spotify.md from guides/ into manjaroi3/. overview.md kept at wiki root. Wiki-links unchanged (filename-based); index "Guides" section relabeled "Manjaro i3".
Pages moved: manjaroi3/fresh-install.md, manjaroi3/audio-pipewire-spotify.md

## [2026-05-25] ingest | Chrome portal file-picker HiDPI fix
Documented the oversized/"blank" Chrome file picker bug: the dialog is drawn by the dbus/systemd-activated xdg-desktop-portal-gtk, which doesn't inherit GDK_SCALE/GDK_DPI_SCALE from ~/.profile. Fix is ~/.config/environment.d/hidpi.conf. Recorded the debugging dead-ends (not DISPLAY, not Chrome flags, not GTK4 GL/NVIDIA — portal is GTK3) so they aren't repeated.
Pages created: manjaroi3/chrome-portal-file-picker-hidpi.md

## [2026-05-26] ingest | Dark mode for GTK/GNOME apps on i3
Saved the `gsettings set org.gnome.desktop.interface color-scheme 'prefer-dark'` command. On i3 there's no settings daemon, so GTK4/libadwaita apps default to light; this dconf key flips them dark. Noted the legacy `gtk-theme` key for GTK3 apps and that the portal exposes the setting to Flatpaks.
Pages created: manjaroi3/dark-mode-gtk-apps.md

## [2026-05-26] ingest | Color emoji fonts (Notion/browsers)
Documented enabling color emoji: install `noto-fonts-emoji` (extra repo, not yay) + a `75-noto-color-emoji.conf` aliasing Apple/Segoe/Twemoji names to Noto. Verified live on this machine (`fc-match emoji` was falling back to Noto Znamenny Musical Notation). Recorded that fontconfig 2.17 makes the old `70-no-bitmaps.conf` panic unnecessary — color emoji are flagged scalable and survive the reject; only swap to the except-emoji variant if `fc-match emoji` still fails after install.
Pages created: manjaroi3/color-emoji-fonts.md

## [2026-08-20] ingest | gitleaks bootstrap requirement + login-shell PATH invariant
Added `gitleaks` to the fresh-install package list (Arch `extra`, verified) with a "Secret scanning" section. `gitleaks` is a hard dependency for committing in **two** places: `zen-commit`'s `scan_secrets()` shells out to `gitleaks protect --staged`, and work repos run `gitleaks git --staged` from a husky `pre-commit` hook — note the differing subcommands. Recorded that `~/go/bin` (holding both `gitleaks` and `gum`) is added by `.zshrc`, an interactive-only file. Documented the login-shell invariant in overview.md: naming `[terminal.shell] program` makes Alacritty spawn a non-login shell, skipping `~/.zprofile`/`/etc/zprofile` and emptying PATH — rebooting does not help, since the cause is config, not state. Overview reframed for two machines (Manjaro i3 + macOS) after an OS-only key was put in a shared config.
Pages updated: manjaroi3/fresh-install.md, overview.md
Code: commit.py now checks `git commit`'s exit code (it printed "Committed" over failed commits, leaving work staged) and preflights `gitleaks` instead of dying on FileNotFoundError.

## [2026-11-09] ingest | Decision inbox (zen-inbox)
Added `scripts/inbox.py` (`zen-inbox`): agents record decisions in `<vault>/config/zen-flow.db` instead of messaging chief; a `decisions` watcher terminal in group `chief` answers them by pick, free text or talk (tmux popup on `am_<session>`). Answers are held per session and flushed as one `agent-manager send --from zen-inbox` message. Found that agent-manager refuses `--from` inside an agent pane, so the send falls back to the caller's identity there. Presets for chief, spec-writer and orchestrator now use the inbox.
Pages created: architecture/decision-inbox.md

## [2026-11-10] update | zen-inbox session view (#586, folds in #583 and #585)
`zen-inbox watch` now lists one row per asking session; a session screen shows each task's context (title, brief, asker's group, repo, status and age), then its questions. Answers are walked one by one, reviewed, then sent; nothing is recorded before Send, and amended or elsewhere-answered decisions are caught at Send through a `rev` check. Schema v2 adds `decision_briefs`, set by `ask --title/--brief` or `zen-inbox brief`. Found that gum choose cuts items at the pane width, so full text is printed above a short-item menu fitted by `screen()`. The talk popup now always attaches with `-L agentmgr`, and chief starts the watcher with `tmux -L agentmgr send-keys`, since agent-manager refuses `terminal send` to an un-nested terminal from inside a session.
Pages updated: architecture/decision-inbox.md

## [2026-11-10] ingest | Agent tool telemetry (#588)
Added `zen-telemetry`, a Go binary (modernc sqlite) in its own module at `scripts/telemetry/`, built by `./link-bin`. An async `PostToolUse`/`PostToolUseFailure` hook logs every tool call of an agent-manager session into `zen-flow.db` beside zen-inbox: `tool_*`/`telemetry_*` tables only, `user_version` untouched. A one-time `import` pairs `tool_use`/`tool_result` from transcripts (skipping `api-request-blob` lines, which repeat tool blocks), and `report` ranks time sinks and compares same-job tools from `jobs.json` for chief's weekly step. Found that Go hook latency is mostly process start, so it tracks machine load.
Pages created: architecture/agent-telemetry.md

## [2026-11-10] update | zen-inbox rewritten in Go (#587, folds in #582)
`zen-inbox` is now one Go binary in `inbox/` (cobra CLI, Bubble Tea panel, pure-Go `modernc.org/sqlite`), replacing `scripts/inbox.py`. CLI output matches inbox.py byte for byte, checked by golden files captured from the Python version before deletion; v1/v2 dbs written by Python open and answer unchanged. The panel keeps #586's flow and adds live session updates (amended, answered elsewhere, new asks). `link-bin` now links the `inbox/zen-inbox` launcher, which rebuilds into `~/.cache/zen/bin` when a source changed. #582: an agent withdrawing its own last open decision gets the held answers on stdout instead of a send to itself.
Pages updated: architecture/decision-inbox.md

## [2026-11-10] update | dev + prod branch model and prod approval (#612)
Two branch models: dev+prod (land and dev-release on `dev`) and single-branch (`main`/`master`, land locally, `push pending`). `zen-merge` detects the model: `PROTECTED` is now `prod` plus the zen-release target of a repo with `dev`, a repo with no `dev` and a checkout off `main`/`master` exits 6, and only base `dev` is released. `zen-release --dev` refuses `prod`/`main`/`master` and the saved target, and a first run pre-fills `dev → prod` when both exist. `zen-sweep` reports `branch-model` drift in personal repos. The prod rule changed from "never" to "only after the user approves that one action as a `zen-inbox ask`" in CLAUDE.md, the presets and the zen-flow skill; dotfiles stays single-branch on `master`.
Pages updated: architecture/release-tooling.md

## [2026-11-10] update | zen-inbox stuck-paste check, panel refresh (#610, folds in #670)
After a successful `agent-manager send`, zen-inbox captures the asker's pane and presses Enter once when the prompt holds only an unsent `[Pasted text #N]` placeholder (Claude sessions only, two matching captures, early stop when the session works). The delivery state never changes; the outcome line says `submitted a stuck paste` or `still stuck` with the attach command, and zen-bell rings once on the latter. Also: an answer recorded inside the asking session is handed back instead of sent (`Inbox.Self`). The decision-inbox page now covers the panel after #614 and #611: busy loader, bottom status line, `r` retry, glamour markdown on ANSI-16 with hard-wrap, and scrolling on every screen.
Pages updated: architecture/decision-inbox.md

## [2026-11-10] update | zen-release prod approval gate (#680)
A full zen-release now fails closed: headless, agent-session or non-TTY runs need `--approval <id>`, a structured `zen-inbox ask --prod` answered Approve, bound to repo, target branch and the full source sha, consumed once by `zen-inbox approval use` (exit 3 otherwise). zen-inbox schema v3 adds `prod_actions`; amend of such an ask is refused. `--dev` is unchanged.
Pages updated: architecture/release-tooling.md, architecture/decision-inbox.md

## [2026-11-10] update | zen-inbox: only the user answers a prod ask (#691)
The store refuses `answer`/`resolve` on a prod-action ask unless `Inbox.User`, an in-process bit only the panel sets after `internal/guard` passes (agent env vars and a `ps` walk for claude/codex ancestors, fail closed). A refused panel shows a notice and offers no answer; a passing one confirms Approve on a y/N screen with the full sha.
Pages updated: architecture/decision-inbox.md

## [2026-11-10] update | Prod push hook (#703)
Global `core.hooksPath` = `git/hooks`: pre-push refuses an agent push to prod/main/master unless `zen-inbox approval use --match --action push` consumes an approved ask for that repo, branch and sha; deletion and force are refused; a human push gets a default-No gum confirm; zen-release's push passes via `ZEN_PROD_RELEASE` + read-only `approval used` (replaced by a single-use token in #788). Every other hook name dispatches to the repo's own `.git/hooks`. zen-sweep reports `hooks-path` repos that skip it.
Pages updated: architecture/release-tooling.md, architecture/decision-inbox.md

## [2026-11-11] update | zen-inbox notes (#707)
Schema v5 adds `notes`: chief's non-decision messages (`zen-inbox note`, chief only), listed in the decisions panel below the decision rows with mark read/unread (`m`, `M`) and one reply per note sent back through the answer send path, with retry. Read notes hide after 24 h and are pruned after 30 days; notes never ring. Chief's preset gained the note/neither rule: chat holds replies only, notes carry what the user asked for or something very important, routine status goes nowhere.
Pages updated: architecture/decision-inbox.md

## [2026-11-11] update | zen-inbox --prod run (#736)
Schema v6 adds `prod_actions.cmd`: `zen-inbox ask <task> --prod run --repo R --cmd "<exact command>"` files a user-only approval for a prod script or migration; `approval use|check --action run --repo R --cmd C` consumes it once, only on a byte-for-byte command match. The panel's y/N confirm prints the whole command. zen-flow Tags: copying/archiving data and API-writable CMS edits are Human Approval; drops/deletes of data or stacks and backoffice-UI CMS edits are Human Only.
Pages updated: architecture/decision-inbox.md

## [2026-11-11] update | Pre-push secret scan (#714)
The global pre-push first scans the pushed commits (`git/secret-scan.sh`): gitleaks with the tuned `git/gitleaks.toml` (defaults plus basic-auth URI, password assignment and high-entropy rules) on every push, ggshield on `github.com/vzsoares/*` remotes with a 15 s watchdog and a skip line when it can't run. A repo `.gitleaks.toml` without `[extend]` is layered on the global config. A finding refuses the push before any zen-inbox call. Dotfiles' own fixture hits went to `.gitleaksignore`.
Pages updated: manjaroi3/fresh-install.md, architecture/release-tooling.md

## [2026-11-11] update | notes claim clock (#779)
Schema v7 adds `notes.claimed_at`. A delivery retry used to rewrite `replied_at`, losing the reply's real time and skewing retry order; now `replied_at` is written once and claims/retries move `claimed_at`.
Pages updated: architecture/decision-inbox.md

## [2026-11-11] update | cockpit layout (#785)
`zen-inbox watch` puts a `cockpit · counts` header on the top row and the key footer on the last rows of every screen; the old bottom status line folded into the header. The list groups failed deliveries, asks (prod first, marked), notes and held answers under labels, its footer follows the cursor and drops whole keys by rank when narrow, and an empty inbox shows a centred `Nothing waiting for you` with when the last item closed. `a` answers and `f` replies straight from the list.
Pages updated: architecture/decision-inbox.md

## [2026-11-11] update | cockpit Claude quota (#790)
The clawd-status statusline writes `~/.cache/zen/claude-quota.json` (five_hour and seven_day `used_percentage` / `resets_at`, plus `updated_at`) from Claude Code's `rate_limits`, atomically and at most every 10 s; its git cache now reads mtimes with GNU or BSD `stat`. The cockpit header shows the quota on the right with warning and error colours, a stale age and `quota n/a`.
Pages updated: architecture/decision-inbox.md

## [2026-11-11] update | Prod push hook hardening (#788)
`ZEN_PROD_RELEASE` is gone: zen-release writes a single-use `<git-common-dir>/zen-release-token` (`<id> <branch> <sha>`) before its target push; the hook deletes it on read and passes only that branch and sha as a create or update when `approval used` gives an ancestor sha and `zen-release-ledger` binds the id to no other sha (recorded after the repo's own pre-push passes). Agents are also found by process tree (claude/codex binaries or install dirs, the `tmux -L agentmgr` server; unreadable = agent). Each gated ref is create, update, force or delete; force and delete always need an approved ask. The secret scan runs gitleaks once per pushed tip with that tip's own config.
Pages updated: architecture/release-tooling.md, architecture/decision-inbox.md

## [2026-11-11] update | Release push consumed in the inbox (#796)
The pre-push hook no longer trusts `zen-release-token` or `zen-release-ledger`: a
token for an older approval, or a deleted ledger, let a descendant sha through. Schema
v8 adds `prod_actions.pushed_sha/at/by`; `zen-inbox approval pending|push` replace
`approval used`. A release push passes once, when the remote tip is behind the
approved sha and the pushed tip adds only version lines and `CHANGELOG.md` to it.
Content-bound rather than "one child commit", since zen-release's merge, bump and
changelog commits all sit on top of the approved sha.
Pages updated: architecture/release-tooling.md, architecture/decision-inbox.md

## [2026-11-17] update | zen-report: scheduled routines via launchd (#802)
`scripts/report.py` (`zen-report`) replaces chief's session crons: a launchd agent (`launchd/`, `StartInterval` 900) runs `tick`, which sends due jobs from zen.json `report.jobs` through `zen-chief` and records them in `~/.cache/zen/report/state.json`. A daily slot is due until its `window_until`; after a wake only the latest runs (older ones `stale`), a window closed undelivered is `missed` with a banner. Runs under `zen-lock report`.
Pages updated: none (see scripts/README.md)

## [2026-11-18] feature | Phone access to the cockpit (#830)
`zen-cockpit` runs a second `zen-inbox watch` over SSH (Tailscale); `SSH_CONNECTION` silences banner, bell and ntfy there. The desk panel POSTs a content-free ntfy alert when `ZEN_NTFY_TOPIC` is set. 44x24 panel goldens added.
Pages updated: architecture/decision-inbox.md

## [2026-11-18] feature | Many replies per note (#857)
Schema v9 adds `note_replies`; a note takes any number of replies, delivered as `Reply 2 to your note …` from the second on, listed in order on the note screen. A reply waits while the previous one is sending or failed.
Pages updated: architecture/decision-inbox.md

## [2026-11-18] feature | Board rules: checklist tasks, weekly sweep, rolling sink task (#839)
`zen-board` gains `wontdo` (Status + Conclusion Date + note), `checklist` (append or `--check` a to-do; prints open count and oldest age) and `stale --days N`. Prod-gated and Human Only steps collect in one checklist task per repo / project+kind; chief files the prod release ask at 5 open items or a 14-day-old one. `zen-telemetry` keeps sinks on one rolling task (`sink-task`, `entry add|close`; report `checklist` closes an entry at a 50% week-over-week drop). The Monday `board-sweep` zen-report job has chief file one cockpit Won't Do/fold ask from `zen-board stale`.
Pages updated: architecture/agent-telemetry.md

## [2026-11-18] feature | Cockpit threads (#861)
One collapsible `#task` thread per task replaces the Asks and Notes groups; task-less notes sit in `No task`. `enter` opens a timeline of the task's notes, replies, decisions and chats. `zen-inbox refile` / `T` move a note between threads. Schema v10 adds `chats`; `c` from a thread sends `[#task title] …` and stores it.
Pages updated: architecture/decision-inbox.md

## [2026-11-20] feature | agents/link covers Codex and Antigravity (#918)
`agents/link [--dry-run] [pi] [codex] [agy]` links `.claude/CLAUDE.md` as `AGENTS.md` and the shared skills into `~/.codex` and `~/.gemini/config`, and mirrors the stdio servers in `agents/mcp.json` via `codex mcp add` / `agy mcp add` (never `agent-manager`, never `config.toml`). Existing files move to `.bak.<epoch>`; reruns print `unchanged`. Test: `agents/test/link.sh`.
Pages updated: overview.md, manjaroi3/fresh-install.md

## [2026-11-20] feature | pi skill (#923)
`.claude/skills/pi/`: SKILL.md core (pi 1.6.0 vs Claude Code/Codex/agy, modes, agent dir, native MCP exposure, sessions, trust, pi-box) plus paraphrased `references/` per topic. `scripts/refresh.py` re-scrapes docs.pi.dev/latest and diffs page hashes against `references/SOURCES.json` (exit 3 on drift; `--write` records). Linked as a shared skill by `agents/link`; `pi-box/link` copies it into the box. Tests: `agents/test/link.sh`, `pi-box/test/link.sh`, `uv run agents/test/test_pi_refresh.py`.
Pages updated: overview.md

## [2026-11-20] feature | zen-lock is quiet by default (#912)
`zen-lock` writes the command's full output to `~/.cache/zen/lock-logs/` (pruned past 7 days), prints the last 40 lines plus `exit · waited · ran · log`, and appends a run line to `~/.cache/zen/lock-stats.tsv`. The `worker-rules` rule 10 now says: targeted runs while iterating, about 2 full runs per task, no `test` after a green `check`, never pipe `zen-lock` through grep/head/tail. Re-import the preset with `agent-manager/link`.
Pages updated: none

## [2026-11-20] feature | Telemetry report charges chained Bash calls to the heaviest exe (#913)
`jobs.json` gains a `primary` precedence list; `groupKey` picks the first match among the call's `exes` (else the main exe), so `python3 … && zen-lock …` counts as `bash:zen-lock`. Sink-key format and stored rows are unchanged, but regrouped calls leave old `bash:python3` entries/filed keys unmatched (one-time shift).
Pages updated: architecture/agent-telemetry.md

## 2026-11-20 — zen-await: pending background run is not idle (#914)

zen-await keeps waiting on a claude session whose last turn ended with a Bash
background run lacking its `<task-notification>` (parsed in
`scripts/lib/sessions.py`), up to `--bg-grace` (45m); worker rule 10 now says to
end the turn instead of polling, and bans pgrep/load-average waits.

## [2026-11-20] feature | zen-inbox asks take a markdown body; run commands copy as blocks (#928)
`zen-inbox ask|amend --body <md>|-` stores `decisions.body` (schema v11, one additive `ALTER TABLE`), shown under the question on every ask screen. A `--prod run` ask shows its `--cmd` as a numbered code block; `y` + number also works on the session and Review all screens. Code lines longer than the pane now break only at the pane edge.
Pages updated: architecture/decision-inbox.md

## [2026-11-20] feature | zen-inbox manual-step asks: Done takes a typed y (#929)
`zen-inbox ask <task> --manual -q …` files a step the user runs by hand with fixed options Done/Later (schema v12: `decisions.kind`, `decisions.confirmed_at`, additive). In the panel Done opens a confirm showing the step again; only `y` stages it. The CLI refuses Done on one, the answer is delivered as `a: Done (confirmed)`, and rows carry a `MANUAL` marker. The chief and orchestrator presets and the zen-flow skill file Human Only steps this way.
Pages updated: architecture/decision-inbox.md

## [2026-11-21] ingest | Agent roles (zen-role), overlay mode
Added `agent-manager/roles.json`, `scripts/role.py` (`zen-role list|show|check|build`) and the `agent-manager/shim/claude` launcher: each agent-manager role gets its own model, effort, compaction window, skills, output style and plugins through an env profile `role-<name>`. Overlay mode only; isolate mode is rejected by `check` until it lands. Found that the CLI keeps only the last `--settings`, so the shim merges agent-manager's file with the role overlay, and that a spawn naming no profile inherits its spawner's, so the presets name one on every `create_session` line.
Pages created: architecture/agent-roles.md

## [2026-11-21] feature | zen-inbox queues messages for a session that is down (#933)
Answers, note replies and `c` chats whose target is down (no live `chief`; an asker still listed, not archived, dead) are stored `waiting` and sent by `inbox.Pass`: the panel at start and every 15 s, or `zen-inbox retry --waiting`. One message per target per pass, each item claimed in its own transaction (schema v13: `chats.claimed_at`, additive). Answers fall back to the one live session with the asker's name. `zen-chief` exits 3 for "no live chief". The panel gains a `Waiting` group and header, red plus one banner after 15 minutes; late chats and replies say when they were written.
Pages updated: architecture/decision-inbox.md

## [2026-11-21] update | Agent roles: isolate mode
`"isolate": true` on a role now builds its settings, instructions and a skills plugin at launch and passes `--setting-sources local`. Found with the real CLI that this source restriction drops the user-scope MCP servers but not the account connectors or auto-memory, and that `--mcp-config agents/mcp.json` restores the servers; kept skills are listed as `role:<name>`. Off for all five roles.
Pages updated: architecture/agent-roles.md

## [2026-11-21] feature | zen-rotate: chief and the orchestrator restart in place from their own handoff note (#940)
New `scripts/rotate.py` (`zen-rotate tick|status|now|check-note|resume`), ticked by `zen-resume-watch`: when a role session is 6 h old and at rest it is asked for a handoff note, cleared with a typed `/clear` (same session id) and resumed from the note plus its preset. `zen-inbox approval open` (read-only) blocks a restart while an approved prod action is open; `zen-wrapup hook` skips a rotation's clear. Both roles ship off. A live probe on a throwaway session confirmed the id change, the same process and model, and that a background run left alive notifies the cleared conversation.
Pages created: architecture/agent-rotation.md
Pages updated: architecture/decision-inbox.md

## [2026-11-24] feature | one claim order for chief, the orchestrator and zen-board next (#998)
`zen-board next` ranks To Do by Priority, then the vault's `next_order` projects (unlisted tie after), then due date, then age; `--agent` keeps To Do without Human Only, and `--json` names the deciding `rule`. The chief and orchestrator presets and the zen-flow skill state the same order, Approva's 2 reserved worker slots and the hourly `QUEUE_EMPTY <free slots>` signal that lets chief start one proactive task.
Pages updated: none (rule lives in the zen-flow skill and presets)

## [2026-11-24] feature | Delivery log for agent-manager drops (#1007)
zen-inbox schema v15 adds `delivery_log`: a read-only scan of agent-manager's `state.db` (panel every 60 s, `zen-resume-watch` every 5 min) classifies dropped, held and refused messages, and the recipient's Claude transcript decides lost vs false drop. `zen-inbox delivery scan|list|check|dismiss|resend`; the cockpit gets a Delivery row and screen; chief's status line stops calling a delivered message dropped. Presets: run `delivery check` before resending a dropped message.
Pages updated: architecture/decision-inbox.md

## [2026-11-24] feature | Explore and explorer on Haiku, token telemetry (#1009)
`.claude/agents/Explore.md` shadows the built-in Explore subagent with `model: haiku` and the edit tools denied; a sixth role, `explorer` (`role-explorer`, Haiku, Edit/Write/NotebookEdit denied), takes chief's question-only support and research sessions, and chief's step 12 names it. `zen-telemetry import` fills a new `tool_usage` table (model and tokens per session and subagent) and `report --by-model` compares windows.
Pages updated: architecture/agent-roles.md, architecture/agent-telemetry.md

## [2026-11-26] fix | zen-inbox asks with a command say who runs it (#1092)
A fenced block in `--body` needs `--manual` or the new `--agent-runs` (exit 2 otherwise, `--prod` exempt); an `--agent-runs` ask banners "The agent runs this after you answer" and a copied block asks "Did you run it? type y", recorded in `confirmed_at` and the answer line.
Pages updated: architecture/decision-inbox.md

## [2026-11-27] feat | zen-inbox leads each decision and note with its board project (#1094)
`zen-board project` reads the task's project (vault `projects[].tag` as display name); `task_projects` (schema v16) stores it; asks and notes file first, a detached `zen-inbox projects` and the panel's retry resolve it; `zen-inbox projects` is the one-off backfill. A failing board leaves the row untagged.
Pages updated: architecture/decision-inbox.md

## [2026-11-27] feat | zen-inbox delete and chats commands (#1110)
`zen-inbox delete` hides (or `--purge`s) notes, chats and closed decisions behind state guards, in one `BEGIN IMMEDIATE`; schema v17 adds `deleted_at` and `decision_seq` so purged IDs are never reused; `zen-inbox chats` lists chat IDs. A v16 reader shows hidden rows.
Pages updated: architecture/decision-inbox.md

## [2026-11-27] fix | zen-inbox delivery log (#1012)
`am.Transcripts` skips cwd-dir jsonl files claimed by another session (a sibling in the same cwd no longer turns a lost message into `false_drop`). A clean chat or note send closes the open `chat:*` / `note:SID:*` refusals as `retried`. Retry entries carry a per-message key (`retry:TARGET:FIRST:MSGKEY`) so two refused messages in one chain no longer overwrite each other. No schema change.
Pages updated: architecture/decision-inbox.md

## [2026-12-04] fix | CodeArtifact npm login stays scoped (#1172)
`zsh/codeartifact.zsh` wraps `aws codeartifact login --tool npm` to add `--namespace @approva` and runs `scripts/npmrc-unscope.sh` afterwards to drop a CodeArtifact default `registry=`; `agents/mcp.json` and `opencode.json` pin `NPM_CONFIG_REGISTRY` on their npx servers.
Pages created: architecture/npm-registry-guard.md. Pages updated: index.md

## [2026-12-04] feat | pi vim mode (#1127)
`agents/pi/extensions/vim-mode/`: setEditorComponent + CustomEditor extension with Claude Code's vim command set (visual mode deferred). Pure core, controller over a BufferPort, adapter on the public Editor API; unit tests include the real pi-tui Editor. `agents/link pi` links the directory.
Pages updated: architecture/pi-vim-mode.md

## [2026-12-04] fix | clawd-status quota temp leak (#1173)
statusline.sh's quota write now has an EXIT trap, and the 10 s-gated block sweeps `claude-quota.json.*` older than 5 min (SIGKILL cover). Tests in test_statusline.sh.
Pages updated: none

## [2026-12-04] feat | pi vim visual mode (#1176)
`v`/`V` in the pi vim-mode extension: anchor + cursor selection, motions, `o`, `y d x X D c s S C Y > <`. No highlight (pi's Editor allows none through its public API); the border label shows `VISUAL 12c` / `V-LINE 3L`. Visual operators leave the `.` record alone.
Pages updated: architecture/pi-vim-mode.md

## [2026-12-07] update | zen-report one-shots (#1203)
`zen-report at|list|cancel` store dated one-shot messages in `~/.cache/zen/report/once.json`; `tick` (now every minute, lock-free when idle) sends them with `agent-manager send`. Late jobs are delivered, `--expires` marks them `missed`, an unresolvable target falls back to chief after 1 h. `lib/sessions.py` gains `send_message`, shared with `zen-chief`.
Pages created: architecture/zen-report-oneshots.md

## [2026-12-17] feat | chief delegates by default (#1258)
`zen-report tick` spawns each scheduled job as a `routine` session `<job>-<MMDD>` (group me, role-worker, per-job `spawn` config in zen.json) and issues report sessions a one-use `zen-inbox note-grant` (schema v18 `note_grants`); a failed spawn falls back to `zen-chief`. Presets: new `routine`; chief step 12 is a hard delegate-first rule and step 11 only spawns on a fallback; spec-writers send `SPEC_READY` to the orchestrator, which sets In Progress and puts FYIs on the task page.
Pages updated: architecture/zen-report-oneshots.md, architecture/decision-inbox.md, index.md

## [2026-12-18] feat | zen telemetry in Rust (#1274 phase 4a)
`zen telemetry` ports every subcommand of the Go `zen-telemetry` (hook, import, fill, report, filed, mark-done, sink-task, entry). The new `zen-flowdb` crate opens `zen-flow.db` in WAL mode, runs no DDL and never creates the file. 70 parity cases recorded from Go compare the rows of every table. A test runs concurrent writers on a temp WAL DB, and import and usage writes use IMMEDIATE transactions. Redaction compiles a rule only when its literals are present. LINKS and the hook are not switched yet.
Pages updated: architecture/agent-telemetry.md

## [2026-12-21] feat | quota at a glance (#1325)
`zen quota collect` writes `~/.cache/zen/quota.json` for the providers enabled in `agents/routing.json` that have a collector (Claude from the statusline file, Codex from rollout `rate_limits`). The cockpit header shows each provider's windows, reset times, stale and limit-hit warnings and collects at most every 30 s.
Pages updated: architecture/decision-inbox.md

## [2026-12-21] fix | Guard agent-manager config sync (#1341)
`am` syncs on launch and quit using canonical file and daemon hashes in `~/.cache/zen/am-sync.json`. File-only changes import, app-only changes export atomically, and conflicts leave both sides intact. Explicit `link import` records the baseline; `link export --force` takes the app version.

## [2026-12-21] feat | agents propose tasks, the user picks (#1384)
An agent's `zen-board add` now stores a proposal in `task_proposals` unless `--asked` quotes the user. `zen-board proposals` triages them and asks through `zen-inbox`; `zen-merge` files shortcut follow-ups as one proposal; `zen-board counts` shows board growth; all six roles deny the Notion create-pages tool.
Pages updated: architecture/decision-inbox.md

## [2026-12-21] fix | CodeArtifact cleanup in agent shells (#1338)
The `aws` wrapper finds `npmrc-unscope.sh` even when a shell snapshot drops `_CODEARTIFACT_SCRIPTS`. `--check` now lists the lines it would remove, masked.
Pages updated: architecture/npm-registry-guard.md

## [2026-12-22] feat | the remaining zen tools in Rust (#1274)
`zen wrapup`, `doc`, `env`, `ytdl`, `pgp`, `cava` and `cockpit` run from the binary when asked for by name, with parity goldens recorded from the scripts. `zen-env` reads SSM through the aws CLI. Their `LINKS` stay on the scripts until the soak.
Pages updated: architecture/zen-rust-rest.md

## [2026-12-22] docs | agents attach pictures by default (#1399)
The chief, orchestrator, spec-writer and worker presets and the zen-flow skill now say when to attach a picture to a note or ask, that screenshots are real captures without personal data, who attaches a worker's captures from `~/.cache/zen/proof/<task>/`, and how to treat an `[Attached: <path>]` line. Guidance only; presets take effect after import.
Pages updated: architecture/decision-inbox.md

## [2026-12-22] docs | local reversible steps run without an ask (#1408)
Link scripts, installs of rebuilt tools and local database migrations or seeds no longer need an ask (a database is copied first). Workers list them under `Local steps`; the orchestrator runs them after the merge. Installs left the Human Approval lists. Presets take effect after import.
Pages updated: architecture/agent-roles.md, architecture/harness-routing.md

## [2026-12-22] feat | first use of changed screens (#1408)
A branch that changes a screen gets one pass by a session that did not write it (preset `first-use`). `zen-first-use record` stores its checks and proofs under a content id that survives a rebase, and `check` exits 9 when it is missing, failed or older than the code. Specs carry a `Real call:` line. Presets take effect after import; nothing refuses a merge yet.
Pages updated: architecture/agent-roles.md

## [2026-12-23] feat | zen-merge lands in the background (#1408)
`zen-merge` rebases a branch whose base moved, runs the repo's checks (`just merge-gate` or the vault's `config/zen-merge.json`) and merges exactly the commit that passed. `--background` does it in a detached copy: a failure messages the caller, a green landing messages chief. `--status` lists landings and how to resume an interrupted one. Presets take effect after import.
Pages updated: architecture/release-tooling.md

## [2026-12-23] feat | merge checks for dotfiles (#1408)
`scripts/merge-check.sh` runs only the checks the changed paths need and names every path with none. `test_merge.py` runs its tests in parallel, and its waiting recipes end on their own when pytest is killed. The recipes for the other repos live in the vault's `config/zen-merge.json`.
Pages updated: none

## [2026-12-23] feat | limit switch to Codex, off by default (#1404)
With `resume.limit_switch` true, `zen-resume-watch` prints the command that moves a limited session to Codex; `zen-resume-watch switch <id>` runs it for the user only, and the watcher then does not resume that session.
Pages updated: architecture/limit-switch.md

## [2026-12-23] chore | Go inbox deleted (#1409)
`inbox/` is gone: `zen-inbox` is the Rust `zen` binary only, with no fallback script. Its user docs moved to `zen/README.md`, and its parity cases check against recorded goldens. The way back is `git revert` of the delete and the switch, `./link-bin` and a cockpit restart.
Pages updated: architecture/decision-inbox.md, architecture/agent-rotation.md, architecture/zen-rust-rest.md

## [2026-12-23] feat | one open push ask per branch, release asks checked (#1408)
A new `--prod push` ask replaces the open one for its repo and branch in one transaction (schema v20, `decisions.replaced_by`) and tells the other asker. `--prod release` for a branch the repo does not release to exits 2.
Pages updated: architecture/decision-inbox.md

## [2026-12-23] feat | Approvals expire after 12 hours (#1408)
An approved prod ask can be used until 12 hours after its answer; a release used in time has 12 hours from its use to push. Refusals name the ask and when it was approved.
Pages updated: architecture/decision-inbox.md

## [2026-12-24] feature | core-heavy takes two repos at once; parity on threads (#858)
`zen-lock core-heavy` has 2 slots, one run per repo, in `lock.sh` and `zen lock`. Parity cases run on `PARITY_JOBS` threads (default 4; `merge-check.sh` shards use 1). Telemetry keys a chained `cargo` command as `bash:cargo`, and the weekly report no longer writes its list to the board.

## [2026-12-24] feature | night shift texts (#1420)
The `night-shift` skill says what chief, the orchestrator and the report session do with `zen-night`. chief and the orchestrator lift the one-at-a-time and once-an-hour limits during a shift, and `report-06` writes the night report when a shift ran in the last 12 h. Presets take effect after import.
Pages updated: architecture/night-shift.md, index.md

## [2026-12-24] feat | an ask can wait for a step (#1408)
`zen-inbox ask --after <id>` hides an ask until that step has run (schema v21, status `blocked`), and `zen-inbox ran <id>` reports an approved `--agent-runs` step. If the step never runs, the asker gets one message.
Pages updated: architecture/decision-inbox.md

## [2026-12-26] feature | a form for the would-be ask (#1274)
`.claude/skills/zen-flow/would-be-ask.md` is the form of the ask that offers a group of would-be finds as one new task: bugs apart from new things, each line with what is seen, what right looks like, how sure and what size. The chief preset points at it; presets take effect after import.
Pages updated: none

## [2026-12-30] fix | what is sent to a stopped chief waits, and B brings it back (#1444)
A send nanduti refuses because the agent has exited now waits in silence instead of failing, `B` in the panel revives chief on that key only, and `R` in Delivery sends to chief at once, or keeps the message for chief when it has stopped. Reasons in the panel name sessions, not ids. `zen-resume-watch` revives chief only after two readings agree and tmux has no pane for it, never beside a running chief, and wakes a sleeping one.
Pages updated: architecture/decision-inbox.md
