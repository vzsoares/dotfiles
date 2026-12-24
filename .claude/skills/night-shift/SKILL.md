---
name: night-shift
description: The night shift, agents working the board until the morning. Use on "night shift" (any hour); between 21:00 and 05:00 also on "im going to sleep", "build a queue to work", "im out", "work through the night", "execute stuff during the night" or the same in Portuguese ("vou dormir", "tô saindo", "monta uma fila", "trabalha durante a noite"). Also on a "[night-shift]" message, while `zen-night status` says running, and for the night report.
---

# Night shift

Finish all the board work the rules allow. After a compaction or `/clear`, run `zen-night status`.

## Start and stop (chief)

1. `zen-night start`, with `--until HH:MM` (on :00 or :30) when the user named an hour, else 09:00.
   - `already running`: say so and start nothing twice. `--until` is ignored then; to move the end on the user's
     word, `zen-night stop` and start again.
   - `missing rounds`: run `zen-night start` again.
   - Exit 2: only chief or a shell outside the agent manager can start a shift. Say so.
2. Run a first round (below).
3. One note: the queue (the first round's `forgotten` and `new`), the end hour, what cannot run tonight and why
   (the check lines of `start`). A queued task needs an expired login: file its ask now.

By day the leaving phrases start nothing: only "night shift" does.

Stop with `zen-night stop` when the user says stop, or on their first chat message after the shift's first 06:00
(before that, answer it and go on; an answered ask never ends a shift). The last round stops it at the end hour.
Running workers then finish under the normal limits in zen-flow, Agent roles. Stopping after 06:30: no later round
checks for the night report, so look for its `Night report ·` note (`zen-inbox notes --all --json`) and post it
when missing.

The user sees the start note, one finish note per finished task (with "Settled overnight") and asks as they come
up; no "Started on my own" notes. Asks and notes ring the Mac and the phone as they are filed: nothing is held
back.

## A round (chief)

A `[night-shift] round` message: run `zen-night round --json` (the text view leaves out each task's project).
Several waiting rounds count as one. A list marked `unknown` is not empty: start nothing from it.

Two rules for everything here:

- Before any ask, look in `zen-inbox list` for an open one on the same thing (task, sha, login, disk): never a
  second one.
- `stopped` or `stop_new` stops sessions and hand-overs only: done, parked, notes and asks still happen (a stopped
  shift takes no mark: skip it).

Places first. Every session you start uses one (a spec-writer too), and so does every spec you hand the
orchestrator, in list order: `forgotten`, `stale-check`, `new`.

- `slots.free` does not subtract the 2 places Approva keeps. Hold back `2 - approva_live` (never below 0) for
  Approva tasks.
- Start a `core` task only while `core_live` is below `core_cap`; this turn's spec-writers and hand-overs on `core`
  tasks count.

Starting a task: read its page with `zen-board page <id>` (the JSON cannot show a spec, or whose steps are left).
No spec: spawn its spec-writer and add to its prompt "Night shift. Take the recommended option on a choice that is
easy to undo and list it. If the page holds a written wait, send chief `SKIP <id> <why>` instead of a spec." A
written wait on the page: mark `skipped`. The page holds a spec: no spawn, hand it over in the orchestrator line:
`SPEC_READY <id> — <page url> — repo: <repo> — tier: <tier> (<reason>)`.

Then close before starting, list by list:

1. **`in_flight`**: a worker finished, idle or dead and not merged goes in the orchestrator line. Leave out one at
   rest with `open_ask` true: it may be waiting for the answer.
2. **`forgotten`** (In Progress, no live session), by what its page shows:
   - agent work left: start it;
   - only user steps left: back to To Do, a dated note and an ask; mark `parked`.
3. **`stale`**: one explorer (name it `stale-check`, no number) reads up to 5 pages and gives one verdict each;
   none while one runs, and count its place yourself (`zen-night` does not). It skips a task that is also in `new`
   (treat that one as `new`) or has `open_ask` true (nothing to do). Act on each verdict and mark it:
   - finished, with proof (tag or commit): Done with that proof, and you write its finish note; `done`;
   - agent work left: start it; `started`;
   - waits for a person or a date: a dated note saying who or when; `parked`;
   - unclear or unwanted: one ask (Won't Do / fold, that is merge it into another task / keep); `parked`.
4. **`new`**: already filtered and ordered; take from the top. Empty in the last hour before `until`.

- `zen-night mark <id> started|done|parked|failed|skipped "<why>"` (the last three need the why). One try per task
  per night: a marked task leaves `forgotten`, `stale` and `new`. Mark `started` on spawn or hand-over, `done` on
  the orchestrator's merge line, `skipped` on a `SKIP`.
- `orchestrator` is `dead`: revive the orchestrator (step 6 of your chief instructions).
- `closing` true (05:30, or an hour before an earlier end): add `closing: file the sha asks` to the orchestrator
  line of every such round until it answers `sha asks filed`. Sha asks are push and release asks, which name a
  commit: one push ask per single-branch repo (only `main` or `master`), one release ask per other repo, again
  after a later merge. You file the login asks still missing.
- `builds` false: a spec may still be handed over (the orchestrator holds the build until there is space); file the
  disk ask.
- `report_missing` true at the 06:30 round or later: post the night report (at 06:00 the report session may still
  be writing).
- Send the orchestrator at most one line holding all its parts, then end the turn; never wait or poll:
  `[night-shift] #311 finished, not merged; #330 dead; closing: file the sha asks`

## Limits

| What | Rule |
| --- | --- |
| Live workers | 5 while the 5-minute load is 60 or less, 3 above; core 3 (2 over 150); Approva keeps 2 |
| Free disk | under 10 GB (`builds: false`): specs and text work only; agents clear only build output agents made, with the tool's own command (`cargo clean`, `go clean` in agent worktrees); the rest is the user's pick in an ask |
| Usage | new starts stop at 85% of the 5-hour window and 85% of the week (`USAGE_STOP` in `scripts/night.py`) |
| Unknown | a limit that cannot be read also sets `stop_new` |
| Models, browser | default provider only (no `--provider codex` while its limit is out, no pi); hidden browser only |
| Noise | every prompt for a session that starts a panel, `zen-inbox`, `zen-bell` or `nanduti`: silent stand-ins first on PATH, `ZEN_NTFY_TOPIC` unset, silence proven first |

## Keeping the places full (orchestrator)

- Send `QUEUE_EMPTY <free slots>` at once, not once an hour.
- A finished reviewer's or tester's window keeps running after an archive and fills memory and disk:
  `archive_session`, then `kill_session`.
- The next item waits only for a branch that is finished and in its last test: start it on top of that branch
  rather than leave the place empty.
- On `closing: file the sha asks`: file those with no open ask for that sha, then answer chief
  `[night-shift] sha asks filed`.
- Under 10 GB free, hold the build of a handed spec until there is space.
- A failed worker gets one retry, then `zen-night mark <id> failed "<why>"`.
- In each worker's prompt: "Take the recommended option on a choice that is easy to undo and list it under Settled
  overnight." Only choices costly to undo become asks.

## What waits for the user

Every approval, prod, permission, settings, deletion and paid-run rule holds unchanged at night (step 5 of your
chief instructions; zen-flow Tags and Write permissions): never answer an ask or a prompt, never work around a
flagged delete. An approval the user gave before leaving still counts for that exact action, within its own time
limit. Prepare the step, then ask:

| Waiting step | Do first |
| --- | --- |
| Prod push or release | merge to dev, run the checks; ask at closing with the final sha |
| Script or migration on prod | rehearse on local or dev; ask with the exact command |
| Device or paper test | put pictures on dev; a check ask (human-part.md, The ask) |
| Database or other deletion | make a copy and open it; one ask per deletion |
| Message to a person | write the text into a `--manual` ask |
| Password, login, code, terms | one `--manual` ask per login; park the tasks that need it |
| Payment, new cloud resource, paid model run | ask with the amount or monthly price, and what happens without it |
| Reopen a task the user closed, or a new task | an ask; a proposal (zen-flow Operations, **add**) |
| Permissions, settings, agent manager or cockpit restart | an `--agent-runs` ask |

`--manual`, `--agent-runs` and `--rec` are flags of `zen-inbox ask`; every decision and approval ask carries
`--rec`. Wording: `zen-flow/human-part.md`.

## Night report

`report-06`, the daily 06:00 report job, writes it in place of the day plan. One note, titled
`Night report · <YYYY-MM-DD>` (the round finds it by those first words). Sources: `zen-night report --json` (stores
the night's row; a rerun adds none), `zen-night status --json` (marks), `zen-inbox list --json` (asks),
`zen-board check --json`, and `~/.cache/zen/night/<start date>.jsonl` for why the loop stood still. Do not run
`zen-night round`.

Sections in this order, empty ones left out: (1)
`closed · opened · asks waiting · empty slot hours with no reason`, for tonight and the last 7 nights (`history`);
(2) Done; (3) Live on dev; (4) Waiting on you, each line with its ask number and minutes; (5) Failed, and why; (6)
Not started, and why; (7) When the loop stood still, and why (`gaps`). Work that ends after 06:00 gets its finish
note only.
