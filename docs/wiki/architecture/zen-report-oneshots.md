---
title: zen-report one-shots
category: architecture
updated: 2026-12-07
related: [agent-rotation, decision-inbox]
---

# zen-report one-shots

Dated agent actions (a soak-end check, a spawn after a usage reset) used to be
`CronCreate` crons, which live only in one Claude conversation and vanish on a
revive, rotation or reboot (#1203). `zen-report at` stores them on disk instead;
the launchd agent `local.zen.report` (`launchd/`, every 60 s) delivers them.

```
zen-report at <when> [--to <session>] [--expires <dur>] [--key <name>] "<prompt>"
zen-report list [--all] [--json]
zen-report cancel <id> [--json]
```

- `<when>`: `YYYY-MM-DD HH:MM`, `HH:MM` (today) or `+<dur>`, local time, at most
  60 days ahead. Ids are `o<n>`, never reused.
- Target: `--to` (id or name), else the caller's session
  (`$AGENT_MANAGER_SESSION_ID`), else `chief`. Stored as id plus name.
- Storage: `~/.cache/zen/report/once.json` (0600, machine-local: prompts carry
  private task details), written atomically under the `report` lock. `list` and
  `status` read lock-free; finished jobs are pruned after 14 days.
- `--key` replaces the pending job with that key and target, so a re-arm after a
  restart updates instead of piling up. An identical pending job is not added twice.

## Delivery (`tick`)

`tick` first peeks lock-free at `state.json` and `once.json`; with nothing due it
exits without taking the lock, so the per-minute tick leaves no lock stats.
Due jobs go out in due order through `agent-manager send --from zen-report`, as
`[zen-report] once <id> due <time>, set by <creator> at <time>: <prompt>`, with
` (late by <dur>)` from 10 minutes late. A job is `sent` only when the send
returns a message id.

- Late jobs are delivered whatever the delay. `--expires` counts from the due
  time: still undelivered then, the job is `missed`, logged, with a banner.
- The target is resolved when the job fires: the stored id if live, else the one
  live session with the stored name (an orchestrator re-created under a new id
  still gets it). Archived or dead sessions never receive.
- Unresolved targets retry every tick; after 1 h the job goes to the one live
  `chief` with an `undeliverable` line first and is recorded `sent` with
  `fallback: chief`. A failed send to a resolved target only retries.

Agents read the instructions in `agent-manager/config.json` (chief step 11, the
orchestrator's "Dated actions"); `zen-rotate` handoffs tell the session its
one-shots survive the restart and are not re-armed.
