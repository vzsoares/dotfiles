---
title: Night shift
category: architecture
updated: 2026-12-24
related: [zen-report-oneshots, agent-roles, decision-inbox]
---

# Night shift

Agents work the board until the morning (#1420). The command keeps the state and
measures; the sessions act.

| Part | Where | Does |
| --- | --- | --- |
| `zen-night` | `scripts/night.py` | checks, arms the rounds, lists the work and the limits, counts the night |
| skill | `.claude/skills/night-shift/SKILL.md` | what chief, the orchestrator and the report session do |
| rounds | `zen-report at --to chief` | one one-shot per :00 and :30, all armed at the start |
| role texts | `agent-manager/config.json`, `roles.json` | trigger phrases, lifted limits, the skill in three roles |
| report | zen.json `report-06` | writes the night report when a shift ran |

- No session polls or sleeps. The orchestrator's `zen-await` waiters move work on; the
  rounds are the safety net, so one lost round does not stop the night.
- `zen-night round` never writes to the board or touches a session.
- chief reads no task page in a round. One read-only `night-pages` explorer judges the
  forgotten, new and stale tasks and answers once; chief acts on that message.
- `report-06` picks with `zen-night status --json | jq -e`: a shift running, stopped or
  ended in the last 12 h. Anything else, a missing `zen-night` included, gives the day
  plan.
- Approval, prod, permission and settings rules do not change at night.
- Asks and notes ring as they are filed. The weekly usage stop is `USAGE_STOP` in
  `scripts/night.py`, the same number as the 5-hour one.

## After a merge

`./agent-manager/link` and `./nanduti/link`. Running sessions keep their old skill list
and role text until restarted.
