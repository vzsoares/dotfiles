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

`spawn --effort <level> --asked "<the user's words>"` sets the effort of one run.
`--effort` without `--asked` (or the reverse) is refused, as is a level the model
does not offer; that refusal names the levels the model does offer. The command
adds an `effort <provider>/<tier> <default> -> <level>` line with the session name
and the words to `~/.cache/zen/routing/overlay.log`. Tiers, defaults and role
profiles do not change.

Claude models offer low, medium and high; `claude-opus-5-6` and
`claude-sonnet-5-6` also offer `xhigh` and `max` (ask 1431.2). No tier or
fallback uses those two, so a claude session gets them from `zen-route` only
through `--effort` with `--asked`. A newer model applied by `zen-route models`
does not inherit them: listing them is a new approval. `agent-manager switch`
does not take them.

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

## New models

`zen-route models [--json]` compares each enabled provider's source with its
routes. No model call, no paid probe.

| Provider | Source |
|---|---|
| claude | the [models overview page](https://platform.claude.com/docs/en/models/overview), plain HTTP, 10 s |
| codex | codex's own `models_cache.json` |

A higher version of a family a tier already routes is applied at once, keeping
the tier's effort. Anything else is only reported: a new family (never applied),
a routed or allowlisted id `gone` from the source (never removed), an
`unreachable` source (nothing changes). Dated, preview and latest ids are
ignored. report-06 quotes the `note` lines; the weekly review records a
check-only run.

Switches live in `~/.cache/zen/routing/overlay.json`, merged over `routing.json`;
`overlay.log` beside it has one line per switch, revert and fallback.
`routing.json` and settings files are not edited; pins left behind are listed in
the note.

```sh
zen-route models --revert claude/normal  # back to the previous id, and stay there
zen-route models --apply claude/normal   # take the newest id, also after a failure
zen-route models --fold                  # write the switches into routing.json
rm ~/.cache/zen/routing/overlay.json     # drop every switch
```

Fallback: nanduti exits 0 even when the CLI rejects the model, so a failed spawn
never touches the overlay. While a claude switch is unconfirmed, `spawn` and
`models` read the transcripts of sessions on the new id: the CLI's "issue with
the selected model" error reverts it (`failed before`, not re-applied), a real
reply confirms it. The session that hit the error stays stuck: the log and the
note name it (`stuck:`) until it is restarted on another model or removed. Codex ids come
from the account's own cache and are confirmed by telemetry.

## Provider setup

Pi, OpenCode and agy are disabled and carry no routing model IDs. Their existing
tool-specific settings remain available for user-directed setup. Before enabling
another provider, verify its installed CLI and local model/effort catalog (or document
an allowlist), document tiers and costs, decide whether it can enforce role profiles,
have the user approve the change, and extend the tests. Native agent delegation stays
disabled.

After the branch is landed, importing presets and linking binaries runs without an
ask ([[agent-roles]] → Local steps); `nanduti settings set` changes a setting and
needs approval. From the main dotfiles checkout run:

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
