---
title: npm Registry Guard — CodeArtifact scoping
category: architecture
updated: 2026-12-21
related: [overview]
---

# npm Registry Guard

`aws codeartifact login --tool npm` without `--namespace` writes a bare
`registry=` line to `~/.npmrc`, making CodeArtifact npm's default registry. Once
its 12 h token expires, every `npx` / `npm i` fails with E401, including the
agents' `npx` MCP servers. `--namespace` writes `@scope:registry=` instead, but
never removes an existing `registry=` line.

## Pieces

- `zsh/codeartifact.zsh` — an `aws` function. It covers only zsh with the function
  loaded; bash and `package.json` scripts call `aws` directly. For
  `codeartifact login --tool npm` (global options like `--profile` may precede it)
  without `--namespace`, it appends `--namespace "${CODEARTIFACT_NPM_NAMESPACE:-@approva}"`
  and prints a one-line notice on stderr. After a zero exit without `--dry-run` it
  runs `scripts/npmrc-unscope.sh`; a cleaner failure never changes the exit status.
  Agent shell snapshots copy the function but not `_CODEARTIFACT_SCRIPTS`, so it
  falls back to `~/code/personal/dotfiles/scripts`.
  Every other `aws` call passes through unchanged.
- `scripts/npmrc-unscope.sh [--check] [file]` — removes only a bare `registry=`
  line whose URL contains `.codeartifact.` and `.amazonaws.com`. Scoped registries,
  `_authToken` lines, other keys and a plain npmjs `registry=` stay. It rewrites
  through `cat tmp > file` (inode, mode and symlink survive), prints only a count,
  and keeps no backup (a copy would duplicate tokens). `--check` never edits and
  also lists each line it would remove, with `_authToken` values, URL userinfo and
  account ids masked. Exit 0 clean/cleaned, 10 with `--check` when a target line
  exists, 2 on usage error.
- `agents/mcp.json` and `agents/opencode.json` — each `npx` server sets
  `NPM_CONFIG_REGISTRY=https://registry.npmjs.org/` (`env` / `environment`), so a
  bad default cannot break agents while `@approva/*` installs keep the scoped line.
  Per server, not global: a global variable would also redirect the user's own npm.
- `.claude/settings.json` `docs-mcp-server` needs the same env by hand (user-owned file).

No account ID, host or token lives in the repo; users pass them to `aws` as before.

## Tests

`bash scripts/test_codeartifact.sh`, `bash agents/test/mcp-env.sh`, `bash agents/test/link.sh`.
