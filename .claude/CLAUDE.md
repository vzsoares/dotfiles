# User: zenha

- Editor: neovim
- Shell: zsh (oh-my-zsh)
- OS: Manjaro Linux (i3) on one machine, macOS (Apple Silicon) on the other
- Git: vzsoares

# Delegation and model usage

- Follow the zen-flow routing rules before delegation. Use Nanduti (AM) for every
  worker, including reviewers and explorers. Never use native subagents.
- Providers and the default live in `agents/routing.json`; several can be enabled at
  once. Use `zen-route spawn <routine|normal|complex> [--provider <name>] ...` for new
  sessions and the role profiles in `agent-manager/roles.json`. Older role prompts
  cannot authorize a different provider or a higher effort level.
- Run deterministic checks directly. Reuse a suitable named worker and pass only
  the relevant task, paths and evidence. Escalate only the step that needs it.
- Review model availability, usage and outcomes once per ISO week through
  zen-flow (`zen-route review`). Record missing evidence and proposed changes. Provider
  changes, higher budgets and permission changes require the user's explicit approval.

# Quality checks

- Always run lint, format, type check, and tests before delivering a change
- Fix any issues found before presenting the result
- Use the Playwright MCP to visually test frontend changes in the browser before delivering
- Never open a visible browser window: no `open <url|html>`, `--headed`, `--ui`,
  `show-report` or `--open`; pass `--no-open` to `remotion studio` and `zen-view`.
  Claude in Chrome only when the task needs my logged-in Chrome, after telling me
- Avoid type coercions (`as`) and the `any` type — use proper typing instead

# Terminal commands I will paste (zsh)

Run commands yourself; hand me one only when it needs my terminal (interactive
login, a secret, a TTY prompt). Those are pasted into an interactive zsh prompt
and must work on the first try:

- No nested-quote tricks (`'"'"'`, `tr -d \"\'`, `"$(... '...' ...)"`). If
  stripping quotes is needed, use `sed -n 's/^KEY=//p'` or a separate step.
- Never `source` a `.env`: values are often unquoted (`&`, `?`, spaces) and
  zsh aborts the whole file. Extract one var:
  `export KEY=$(sed -n 's/^KEY=//p' path/.env)`.
- Add a verification step with the expected output (`echo "${#KEY} chars"`,
  `curl -w "%{http_code}"`) so a silent empty variable is caught immediately.
- Secrets never pass through chat: have me export them in my terminal and
  reference `$VAR` in later commands.
- Long commands go in a fenced block with every line under ~70 chars, broken
  with ` \` continuations (one flag or pipe stage per line). The terminal
  hard-wraps longer lines and the copy pastes broken.

# Shell commands and deletes

- Write shell that bash and zsh both read: no zsh-only expansion flags such as
  `${(f)x}` or `${(k)x}`, and no nested `${${x}}`.
- `rm` goes alone in its own call with a literal absolute path: no `$VAR`,
  `$(...)`, glob or `bash -c` on that line. Run the substitution first, print the
  paths, then remove the printed paths.
- Never work around a flagged delete by splitting it, wrapping it in a script or
  reissuing it through another tool. If the check still asks, it waits for me.

# Code comments

- Comments are objective and minimal: state only what the code cannot show
  (a non-obvious constraint, invariant, or gotcha), in one or two lines
- Never narrate change history in comments ("previously this did X",
  "changed to fix Y") — that belongs in git, not the code
- No essays justifying that code exists or explaining what the next line does
- When editing commented code, trim stale or prolix comments instead of
  appending to them

# Workflow tooling

Two personal CLI commands are on PATH in my environments. Prefer them over
hand-rolling commits / releases.

- **`zen-commit`** — Conventional-Commit helper: stage (or `--all`), scan for
  secrets, AI-generate the message, commit. Headless: `zen-commit --all --yes`
  (AI message) or `zen-commit --all -m "feat: …"`; aborts on secret findings.
- **`zen-release`** — release orchestrator (version bump, tag, changelog, publish,
  GitHub release). `zen-release` (full) or `zen-release --dev` (quick `-dev.N`).
  Headless: add `--yes --bump <patch|minor|major>`.

Both are gum-driven; without the headless flags they prompt, so run those forms
in a real terminal.

**Prod needs my approval, every time.** A push, tag, release or deploy that
targets `prod`, `main` or `master` (`zen-release` without `--dev`,
`STAGE=prod just deploy`, pipelines, `git push` of those branches) is first filed as
`zen-inbox ask <task> --prod <push|tag|release|deploy> --repo <repo> --branch <branch> --sha <40-char sha>`.
I approve it once per action in the panel; `zen-release --approval <id>` consumes
it, and the global pre-push hook consumes a `--prod push` ask for that repo, branch
and sha before a `git push` lands. No standing permission. Agents never answer
a `--prod` ask. Workers never run one; the orchestrator or chief may after my
approval. Never ff-merge a worker branch into `prod`. Handing me prod commands
to run myself is fine. Dev releases (`zen-release --dev --yes --bump patch`)
and dev deploys are fine when I ask.

**Secret scan on push.** The global pre-push runs gitleaks
(`git/gitleaks.toml`) on the pushed commits, plus ggshield on my GitHub
remotes. A finding that could be real is never ignored: stop, tell me to rotate
it, and rewrite it out of the unpushed commits. Agents may ignore only a clear
false positive (test fixture, placeholder, doc example, hash): its fingerprint
goes in `.gitleaksignore` (and `ggshield secret ignore --last-found` into
`.gitguardian.yaml`) under a `# reason` line, with the reason in the commit
body; workers list each entry in their WORKER_DONE message. Anything unclear is
a `zen-inbox ask`.

# Task workflow — `/zen-flow` (always use)

All my tasks (Approva work and personal) live on the Notion **Main Board**. The
`zen-flow` skill holds its IDs, statuses, and operations — invoke it before any
board read or write; never guess IDs or status names.

Use it proactively, without being asked:

- **Session start / "what now?"** — when I ask what to do, plan the day, or start
  work without a clear target, run `next` and recommend one task.
- **Starting work** — when I begin something that matches a board task, set it to
  `In Progress`. If it matches nothing, offer to `add` it; my yes goes in
  `--asked "<my words>"`.
- **Finishing work** — after a commit or release (`zen-commit`, `zen-release`) that
  completes a task, mark it `✅ Done` with Conclusion Date.
- **New ideas mid-session** — when I mention a follow-up, bug, or "we should also…",
  offer to `add` it instead of letting it get lost in the chat; my yes goes in
  `--asked "<my words>"`.
- **Scope creep** — if I drift to something unrelated, name the current In Progress
  task and ask whether to park it or switch.

Keep the board truthful: nothing I finished should stay open. The skill grows with my routine — when a new habit or
tool becomes part of how I work, add a section to it rather than to this file.

# Where my config lives

Same paths on both machines:

- **`~/code/personal/dotfiles`** — **public** repo; home of all environment
  config (zsh, tmux, nvim, alacritty, i3/aerospace, git, Claude settings and
  skills). Live config in `~` is symlinked from it. To change my local env,
  edit the file there and run its `link` script — never edit or create config
  in `~` directly. Machine-local secrets go in untracked `~/.zshrc.local`.
- **`~/code/personal/valt`** — **private** vault (path also in
  `~/.claude/second-brain.json`). Anything private lives here: tool config with
  resource IDs in `config/<name>.json`, knowledge in `wiki/`.

This file, `~/.claude/skills/`, and `~/.claude/output-styles/` are symlinks into
the public dotfiles. Never write secrets, private resource IDs, or personal
details into them — put those in the vault and reference the vault file. See the
dotfiles `CLAUDE.md` for the full list.

# Package managers

- Python: use `uv`
- Node: use `bun`

# Automated memory rules

- After making an error, log a reference memory documenting what went wrong and the correct behavior, so it's not repeated in future conversations

# Knowledge bases

Two LLM-maintained knowledge bases are available — invoke their skills (`/wiki`, `/second-brain`) for full operations.

- **`/wiki`** — per-project wiki at `docs/wiki/`. Run `/wiki connect` to wire a project's `CLAUDE.md`. Use it for project architecture, modules, features, conventions, and ADRs.
- **`/second-brain`** — global personal knowledge base (Obsidian vault). Config at `~/.claude/second-brain.json`. Run `/second-brain connect` in a project to wire it. Use it for cross-project knowledge, work topics, people, research, and personal life.

Proactive triggers (suggest the relevant `ingest`):
- After completing a significant feature or architectural decision
- When the user mentions interesting sources, articles, or learnings
- When knowledge has cross-session or cross-project value worth persisting

Before answering project questions, check the project wiki first; before answering cross-project questions, query the second brain.

## Search them with qmd

Both are indexed by qmd (MCP `mcp__qmd__*`, CLI `qmd`): the vault is collection `valt`, each project wiki is `<repo-dir>-wiki`. qmd is the default way to find anything in them, not Grep/Read across vault paths.

- **Before a spec, bug fix, or design**, query qmd for prior work (session logs, specs, decisions) in `valt` and the project's `-wiki` collection.
- **Before answering** "what do I know about X / did we do Y / how does Z work", query qmd first; no skill load needed.
- Write typed sub-queries (`lex` for names/IDs, `vec` for meaning) and read hits with `get`. Grep only for a literal string in a known file.
- After a write: `zen-doc reindex` for the vault, `qmd update && qmd embed -c <repo-dir>-wiki` for a project wiki.
