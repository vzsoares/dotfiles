# Dotfiles

Personal dotfiles for vzsoares. Shared across **two** machines: Manjaro Linux
(i3, X11) and macOS (Apple Silicon).

Every change must work on both. Never put OS-specific settings in a shared
file assuming they're a harmless no-op elsewhere — use the per-OS split
(`alacritty/macos.toml` / `linux.toml`), a guard
(`[ -x /opt/homebrew/bin/brew ] && …`), or the untracked `~/.zshrc.local`.

## Structure

```
alacritty/    # terminal emulator config; .alacritty.toml is shared, and
              #   macos.toml / linux.toml hold OS-only keys (linked to
              #   local.toml by ./link). Shell must stay a login shell.
agent-manager/ # agent-manager (parallel AI agents over tmux) settings +
              #   saved prompts as JSON; ./link imports (or `export`s back)
              #   since it stores config in SQLite. Groups live in the vault.
              #   The `am` zsh function syncs with the daemon on launch/quit;
              #   `./link export` guards unseen file changes. roles.json gives each
              #   agent role its Claude Code config (model, effort, window,
              #   skills, settings overlay; `isolate` loads only what the
              #   role names); `zen-role build` (run by ./link)
              #   sets one env profile `role-<name>` per role, whose PATH
              #   starts at shim/, and shim/claude applies the role at launch.
              #   tests: `bash agent-manager/test/shim.sh`, `bash agent-manager/test/link.sh`
              #   Only role-worker's overlay carries the rtk Bash PreToolUse
              #   hook (guarded: a missing rtk is a no-op); hooks merge with the
              #   global ones.
agents/       # agent-neutral config for Claude, pi, Codex and agy (not
              #   .claude/agents/, Claude's subagents): mcp.json is the one
              #   MCP server list (./link-claude registers it with
              #   `claude mcp add-json`); pi's settings/models.json.
              #   `agents/link [--dry-run] [pi] [codex] [agy]` links
              #   .claude/CLAUDE.md as AGENTS.md (~/.pi/agent, ~/.codex,
              #   ~/.gemini/config) and the shared skills (~/.agents/skills,
              #   ~/.codex/skills, ~/.gemini/config/skills), and adds the
              #   mcp.json servers via `codex mcp add` / `agy mcp add`.
              #   File by file, existing files backed up to .bak.<epoch>;
              #   test: `bash agents/test/link.sh`
              #   pi/extensions/vim-mode/: vim modes for pi's prompt editor
              #   (linked by `agents/link pi`; `bun test` there)
aerospace/    # AeroSpace window manager config (macOS); mirrors i3/'s
              #   keybindings and workflow — mod is alt, not i3's Mod4/Super
cava/         # console audio visualizer (Rose Piné, tuned for a narrow pane)
i3/           # i3 window manager config (linux)
git/hooks/    # global core.hooksPath (.gitconfig): pre-push refuses an agent,
              #   force or delete push to prod/main/master without an approved zen-inbox
              #   --prod push ask; every other hook name runs the repo's own
git/gitleaks.toml # tuned global gitleaks config; git/secret-scan.sh runs it
              #   (and ggshield) over the pushed commits from pre-push
flameshot/    # screenshot tool (Catppuccin Mocha); i3 binds Print / mod+Shift+Print
gnupg/        # gpg-agent.conf; macos.conf / linux.conf are full per-OS files
              #   (gpg-agent.conf has no import directive, unlike alacritty's
              #   toml), linked to ~/.gnupg/gpg-agent.conf by ./link
launchd/      # macOS launchd agent for zen-report (local.zen.report, every minute);
              #   `launchd/link` renders the plist into ~/Library/LaunchAgents;
              #   zen-relay.plist is rendered by `zen-relay install` instead
nanduti/      # nanduti (Rust agent-manager) config: settings, launch
              #   options (claude yolo) and startup terminals (cockpit,
              #   resume-watch) in config.json; ./link
              #   imports them with agent-manager/config.json's prompts, the
              #   vault groups and `zen-role build --manager nanduti`.
              #   Terminals only with --terminals (cutover). nanduti keeps
              #   its default home and -L agentmgr; ./link refuses until
              #   agent-manager on PATH is nanduti (~/.local/bin alias,
              #   nanduti repo docs/cutover.md); test: `bash nanduti/test/link.sh`
mermaid/      # zen-diagram: themed mermaid renderer (bun); screenshots and
              #   custom HTML in diagram nodes — see its README.
              #   Driven by the `diagram` skill in .claude/skills/
nvim/         # neovim config (lua)
pi-box/       # pi inside a Docker box (no host repos, secrets or services):
              #   Dockerfile, entrypoint (egress rules, drops to host uid),
              #   bin/abb-mcp (pi drives the user's Chrome through the paired
              #   agent-browser-bridge extension; first run holds port 9242),
              #   wrapper (pi-box on PATH via link-bin), agent/ templates
              #   that ./link copies into ~/pi-box, plus the shim/pi and
              #   agent-manager env profile + group that box agent-manager's
              #   pi; eval/ is the Venice model eval (dry run by default);
              #   spend.py is the $10/month ledger + cap, contract.py the
              #   zen-flow handoff and RESULT.md check -- see its README
tmux/         # tmux config
typst/        # long-form writing (books, TCC): tinymist LSP in nvim +
              #   a book template with citations, figures and quotes.
              #   `cp -r typst/template ~/my-book && just` -- see its README
zsh/          # zsh aliases, plugins, themes; codeartifact.zsh wraps `aws`
              #   so npm CodeArtifact logins stay scoped (scripts/npmrc-unscope.sh)
.claude/      # Claude Code settings & skills
              #   agents/Explore.md — user-level Explore subagent on Haiku
              #   (shadows the built-in; read-only)
              #   skills/clawd-status/ — status line sprite plugin (auto-loads
              #   as clawd-status@skills-dir; see its README); rs/ is its
              #   Rust status line + state hook (bin/clawd, built by
              #   ./link-bin; the bash scripts stay as fallback)
              #   output-styles/adhd.md — commands + why, numbered
              #   decisions; select with /output-style adhd
scripts/      # utility scripts (release.py, commit.py, run.sh, ...)
zen/          # Rust workspace: one `zen` binary for the ported zen-* tools
              #   (zen-config, zen-hash, zen-bell, zen-report, zen-rotate,
              #   zen-resume-watch, zen-await so far;
              #   zen-git runs git for opt-in zen commit/merge/release.
              #   Keep LINKS on Python until each approved switch.
              #   Tests, 7-day soak and rollback in zen/README.md.
              #   `zen telemetry` built, LINKS still on Go until the soak ends.
              #   zen-inbox is `zen inbox` (CLI and `watch` cockpit; no
              #   fallback script, docs in zen/README.md, parity cases from
              #   gen/inbox.py check against goldens only). zen-am is its
              #   agent-manager client crate, zen-flowdb its zen-flow.db
              #   access, zen-inbox the inbox store and CLI, zen-tui the
              #   cockpit (recorded screens: zen/crates/zen-tui/testdata/).
              #   ./link-bin builds it to ~/.cache/zen/bin/zen and links
              #   `name:zen[:<script>]` LINKS entries to it; `ZEN_RUST=0
              #   ./link-bin` relinks the scripts.
              #   test: `cd zen && cargo test` (parity vs the old scripts);
              #   `bash scripts/test_link_bin.sh`
zen-relay/    # CONNECT relay (macOS, launchd local.zen.relay) for apps on
              #   the tailnet: a secret and allowed hosts per app, kept in
              #   ~/.config/zen-relay/; `zen-relay` command, one bun file
              #   test: `bun test ./zen-relay/` -- see its README
zen.json      # personal settings (bell, git fetch, wrapup) read via
              #   `zen-config`; per-machine overrides go in
              #   ~/.config/zen/config.json (untracked)
```

Config dirs (agent-manager, agents, aerospace, alacritty, cava, flameshot,
gnupg, i3, launchd, nanduti, nvim, pi-box, tmux) each have their own `link` script.

## Linking

Each config directory that needs symlinking has its own `link` script.
Root-level link scripts:

- `./link` — symlinks `.zshrc`, `.gitconfig`, `biome.json` to `~`
- `./link-claude` — symlinks `.claude/` contents to `~/.claude/`: `CLAUDE.md`,
  `settings.json`, `skills/`, `output-styles/`, `agents/`, `statusline-command.sh`;
  then registers each server in `agents/mcp.json` (needs `claude` and `jq`)
- `scripts/claude-cloud-setup.sh` — Claude Code **web** setup script (paste into the
  cloud environment). Fetches `.claude/CLAUDE.cloud.md` (cloud-safe variant of
  `CLAUDE.md`: no zen-* tools, vault, or Playwright) and `output-styles/adhd.md`
  via raw.githubusercontent. Skills reach the cloud via claude.ai account sync,
  not this repo. Keep `CLAUDE.cloud.md` in step with `CLAUDE.md`.
- `./link-bin` — symlinks the `zen-*` commands into `~/.local/bin`. The `LINKS`
  table at the top of that script is the authoritative list — read it there
  rather than duplicating it. `./link-bin --check` reports drift (missing,
  dangling, or unmanaged links) and exits non-zero.
  (`zen-diagram` needs `bun install` in `mermaid/` first)

Run from the repo root.

## Public repo — no sensitive info

This repo is public on GitHub. Before writing to any tracked file here (including
`.claude/CLAUDE.md` and `.claude/skills/`), check it contains none of:

- secrets, tokens, keys, or credentials
- IDs of private resources (Notion pages/databases, AWS accounts, tenant/app IDs)
- personal details: job search, health, finances, family, private project names
- employer internals beyond what's already public (hostnames, customer data, prices)

Put that data in the private vault instead — config in
`<vault>/config/<name>.json`, knowledge in `<vault>/wiki/` — and have the public file
point to it. Untracked `~/.zshrc.local` is the place for machine-local secrets.

## Conventions

- Shell scripts use `bash` with `set -e`
- Symlinks always use absolute paths
- Zsh config: `.zshrc` at root sources files from `zsh/` (aliases, custom, plugins, themes)
- Oh-my-zsh is required for zsh setup (theme: zenha)
- Git: no fast-forward merges, pull with rebase, auto setup remote
- Editor: neovim

# Second Brain

This project is connected to the personal second brain at `~/code/personal/valt`.
Use the `/second-brain` skill to file project knowledge, query cross-project context, or ingest sources.
When completing significant features or making architectural decisions, suggest filing them in the second brain if they have cross-project value.
