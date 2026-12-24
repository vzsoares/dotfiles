---
name: night-shift
description: The night shift, agents working the board until the morning. Use on "night shift" (any hour); between 21:00 and 05:00 also on "im going to sleep", "build a queue to work", "im out", "work through the night", "execute stuff during the night" or the same in Portuguese ("vou dormir", "tô saindo", "monta uma fila", "trabalha durante a noite"). Also on a "[night-shift]" message, while `zen-night status` says running, and for the night report.
---

# Night shift

Finish as much board work as the rules allow. The state is in a `zen-night` file: after a
compaction or `/clear`, run `zen-night status`.

## Start and stop (chief)

Start:

1. `zen-night start`, with `--until HH:MM` (on :00 or :30) when the user named an hour, else 09:00.
   - `already running`: say so and start nothing twice. `--until` is ignored then;
     to move the end on the user's word, `zen-night stop` and start again.
   - `missing rounds`: run `zen-night start` again.
   - Exit 2: only chief or a shell outside the agent manager can start a shift. Say so.
2. Run a first round (below).
3. One note: the queue, the end hour, what cannot run tonight and why (the check lines
   of `start`). A queued task needs an expired login: file its ask now.

By day the leaving phrases start nothing: only "night shift" does.

Stop, with `zen-night stop`, on whichever comes first (running workers then finish under
the day rules):

- the user says stop;
- the user's first chat message after the shift's first 06:00. Before that, answer it
  and go on. An answered ask never ends a shift.
- the end hour: the last round stops the shift by itself.

## A round (chief)

A `[night-shift] round` message: run `zen-night round --json` (the text view leaves out
each task's project). Several waiting rounds count as one. `stopped`: nothing to do.
A list marked `unknown` is not empty: start nothing from it.

Close before starting, in this order:

1. **`in_flight`**: a worker finished, idle or dead and not merged goes in your one line
   to the orchestrator.
2. **`forgotten`** (In Progress, no live session):
   - agent work left: spawn its spec-writer; when the spec exists, the orchestrator
     spawns the worker;
   - only user steps left: back to To Do, a dated note and an ask;
   - `open_ask` already true: no second ask; mark it `parked`.
3. **`stale`**, once a night: one explorer (name it `stale-check`, no number) reads up to
   5 pages and gives one verdict each. Act, then mark:
   - finished, with proof (tag or commit): Done with that proof;
   - agent work left: start it like a `new` task;
   - waits for a person or a date: a dated note saying who or when;
   - unclear or unwanted: one ask (Won't Do / fold / keep), unless the Monday sweep has
     one open.
4. **`new`**: already filtered and ordered; take from the top. Empty in the last hour.

Then:

- Spawn one session per free place. In a spec-writer's prompt add: "Night shift. Take the
  recommended option on a choice that is easy to undo and list it. If the page holds a
  written wait, send chief `SKIP <id> <why>` instead of a spec." Mark `SKIP` as `skipped`.
- `zen-night mark <id> started|done|parked|failed|skipped "<why>"` (the last three need
  the why). One try per task per night: a marked task leaves lists 2 to 4.
  Mark `started` on spawn and `done` on the orchestrator's merge line.
- `orchestrator` is `dead`: revive it (chief step 6).
- `closing` true (05:30, or an hour before an earlier end), once, when `closing_since` is
  this round's time: your orchestrator line is `[night-shift] closing: file the sha asks`
  (one push ask per single-branch repo, one release ask per repo), and you file the login
  asks still missing. A merge after that files its ask again.
- `report_missing` true at the 06:30 round or later: post the night report (at 06:00 the
  report session may still be writing).
- Send the orchestrator at most one line, starting `[night-shift]`, and end the turn.
  Never wait or poll.

Free places:

- `slots.free` does not subtract the 2 places Approva keeps. Hold back
  `2 - approva_live` (never below 0) for Approva tasks.
- Start a `core` task only while `core_live` is below `core_cap`.
- `stop_new`: start nothing. Running work finishes.

## Limits

| What | Rule |
| --- | --- |
| Live workers | 5 while the 5-minute load is 60 or less, 3 above; core 3 (2 over 150); Approva keeps 2 |
| Free disk | under 10 GB (`builds: false`): specs and text work only, one disk ask |
| Usage | new starts stop at 85% of the 5-hour window and 85% of the week (`USAGE_STOP` in `scripts/night.py`) |
| Unknown | a limit that cannot be read also sets `stop_new` |
| Models, browser | default provider only (no `--provider codex` while its limit is out, no pi); hidden browser only |
| Noise | every prompt for a session that starts a panel, `zen-inbox`, `zen-bell` or `nanduti`: silent stand-ins first on PATH, `ZEN_NTFY_TOPIC` unset, silence proven first |

Under 10 GB, agents clear only build output that agents made, with the tool's own command
(`cargo clean`, `go clean` in agent worktrees). Anything else is the user's pick in an ask.

## Keeping the places full (orchestrator)

- Send `QUEUE_EMPTY <free slots>` at once, not once an hour.
- A finished reviewer's or tester's window keeps running after an archive and fills memory
  and disk: `archive_session`, then `kill_session`.
- The next item waits only for a branch that is finished and in its last test: start it on
  top of that branch rather than leave the place empty.
- A failed worker gets one retry, then `zen-night mark <id> failed "<why>"`.
- In each worker's prompt: "Take the recommended option on a choice that is easy to undo
  and list it under Settled overnight." Only choices costly to undo become asks.

## What waits for the user

Every approval, prod, permission, settings, deletion and paid-run rule holds unchanged at
night (chief step 5; zen-flow Tags and Write permissions): never answer an ask or a prompt,
never work around a flagged delete. An approval the user gave before leaving still counts
for that exact action, within its own time limit. Prepare the step, then ask:

| Waiting step | Do first |
| --- | --- |
| Prod push or release | merge to dev, run the checks; ask at closing with the final sha |
| Script or migration on prod | rehearse on local or dev; ask with the exact command |
| Device or paper test | put pictures on dev; a check ask |
| Database or other deletion | make a copy and open it; one ask per deletion |
| Message to a person | write the text into a `--manual` ask |
| Password, login, code, terms | one `--manual` ask per login; park the tasks that need it |
| Payment, new cloud resource, paid model run | ask with the amount or monthly price, and what happens without it |
| Reopen a task the user closed, or a new task | an ask; a proposal |
| Permissions, settings, agent manager or cockpit restart | an `--agent-runs` ask |

Every decision and approval ask carries `--rec`. Wording: `zen-flow/human-part.md`.

## What the user sees

- The start note, one finish note per finished task (with "Settled overnight"), and asks
  as they come up. No "Started on my own" notes during a shift.
- Asks and notes ring the Mac and the phone as they are filed. Nothing is held back.

## Night report

The `report-06` session writes it in place of the day plan. One note, titled
`Night report · <YYYY-MM-DD>` (the round finds it by those first words).

Sources: `zen-night report --json` (stores the night's row; a rerun adds none),
`zen-night status --json` (marks), `zen-inbox list --json` (asks), `zen-board check --json`,
and `~/.cache/zen/night/<start date>.jsonl` for why the loop stood still. Do not run
`zen-night round`.

Sections in this order, empty ones left out: (1) `closed · opened · asks waiting · empty slot
hours with no reason`, for tonight and the last 7 nights (`history`); (2) Done; (3) Live on
dev; (4) Waiting on you, each line with its ask number and minutes; (5) Failed, and why;
(6) Not started, and why; (7) When the loop stood still, and why (`gaps`).
Work that ends after 06:00 gets its finish note only.
