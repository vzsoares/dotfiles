# Harness routing

`agents/routing.json` is the routing policy: a top-level `default` provider, the
`read_only_roles` list, and per provider `enabled`, `enforces_roles`, an availability
source and routine/normal/complex tiers. Several providers can be enabled at once;
switching the default is the one `default` line. Claude (the default) and Codex are
enabled; Pi, OpenCode and agy are present but disabled.

Use `zen-route spawn routine|normal|complex [--provider <name>]` with Nanduti's
usual named-session arguments. Without `--provider` the default is used, so parallel
sessions can run on different providers. A disabled or unknown provider is refused.
Before launching, the command checks that the provider's CLI is on PATH and that the
tier's model and effort are available: Codex reads its local `models_cache.json`
(under `CODEX_HOME` or `~/.codex`); Claude has no local catalog, so
the documented `allowlist` in `agents/routing.json` stands in. It then launches Nanduti
with explicit flags and rejects model, tool, effort and launch overrides. An unavailable
route blocks; there is no automatic substitute or paid availability probe.
`zen-route resolve normal [--provider <name>]` prints the resolved flags without
launching anything. A missing provider CLI exits 3; unavailable models or efforts
and other routing errors exit 2.

`--model <id>` (on `spawn` and `resolve`) pins one session to another allowlisted
model of the same provider and keeps the tier's effort, so `normal` plus
`claude-opus-5-6` is `claude-opus-5-6` at medium. It is refused on providers that are not
allowlist-based (Codex), for ids outside the allowlist, when repeated, and without
a value. It never changes a tier or the default, so the weekly review is unchanged.
Using it needs the user's approval each time a model above the current complex tier is
involved (one session per approval); a model at or below it (the tier defaults and the
5.5 ids) is a plain pin. Claude defaults are haiku-5-5 (routine), sonnet-5-6 (normal)
and opus-5-6 (complex), the older 5.5 ids stay allowlisted. Opus 5.6 (`claude-opus-5-6`, see
<https://platform.claude.com/docs/en/models/opus-5-6/overview>) is allowlisted from
2026-12-22 on the user's answer to ask 329.7. Sonnet 5.6 (`claude-sonnet-5-6`, see
<https://platform.claude.com/docs/en/models/sonnet-5-6/overview>) is allowlisted the
same way (task 1400).

Read-only roles (`explorer`, `reviewer`) are enforced by the role env profile
(`role-<name>`, applied by the Claude shim). They must pass `--env role-<name>`, and a
provider with `enforces_roles: false` (Codex) refuses them, whether named by `--env`
or `--saved`.

`--no-worktree` (alias `--worktree=false`) disables the worktree for a spawn.
Spec-writer, explorer, routine and reviewer sessions default to worktree off
when named by `--saved` or `--env role-<name>`. Explicit `--worktree` overrides
that default, and conflicts with `--no-worktree`. Other roles inherit their
group default when neither flag is given.

Chief, spec-writer, orchestrator, worker, designer, explorer and routine presets
share this command. Existing sessions keep their model at handoff. Legacy queue
tiers haiku/sonnet/opus resolve to routine/normal/complex respectively.
Use routine for bounded lookups and scheduled summaries, normal for
implementation and ordinary reviews, complex for architecture and difficult
blocked steps. Direct deterministic checks avoid extra model calls. Delegate
only through Nanduti and reuse a named worker for its own task.

Both Rust and Python zen-report use the normal tier (the old sonnet jobs); chief's fallback uses the
same command. Legacy model/effort keys in machine-local `report.jobs[].spawn`
overrides are ignored, with warnings in `report.log` when a job is attempted
and on stderr during `zen-report status`. Group, directory, note and `spawn: false`
continue to work. A failed spawn follows the existing chief fallback and
never changes provider or effort.

At chief's first start each ISO week, the existing telemetry step calls
`zen-route review`. The command records one JSON report per local ISO week
in `~/.cache/zen/routing/` under a file lock. It compares cached model
availability, current and previous token/run counts, and aggregate tool
failures/retries. Only numerical aggregates and configured tier names are
stored. Missing or incomplete telemetry and the limits of cached availability
are explicit. The report recommends investigation or retaining the route;
it never changes configuration, permissions or budgets. Exit 10 means the
week has already been reviewed.

## Provider setup

Pi, OpenCode and agy are disabled and carry no routing model IDs. Their existing
tool-specific settings remain available for user-directed setup. Before enabling
another provider, verify its installed CLI and local model/effort catalog (or document
an allowlist), document tiers and costs, decide whether it can enforce role profiles,
have the user approve the change, and extend the tests. Native agent delegation stays
disabled.

After the branch is landed, importing presets and linking binaries requires
approval. From the main dotfiles checkout run:

```sh
./link-bin
nanduti import --presets agent-manager/config.json
nanduti settings set default_tool claude
zen-route resolve routine
```

Expected flags: `--tool claude --model claude-haiku-5-5 --effort low`; keep
`default_tool` equal to `default` in `agents/routing.json`. These commands
do not change permission settings. Existing sessions adopt saved prompt updates
when relaunched, so use the shared AGENTS guidance until their next handoff.
