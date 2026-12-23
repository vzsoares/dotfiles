# Limit switch: moving a limited session to Codex

`zen-resume-watch` (Rust, `zen/crates/zen/src/resume_watch/switch.rs`). Off by
default. Turn it on with `"resume": {"limit_switch": true}` in `zen.json` or
`~/.config/zen/config.json`; both sides read it on each run. With the key false
or missing the watcher runs the same commands as without the feature.

## What happens

1. The watcher confirms a limit (screen match, then a failed haiku probe).
2. For each session that qualifies it prints one line with the screen's reset
   time and `zen-resume-watch switch <id>`, once per limit, restarts included.
3. Doing nothing is waiting: at the reset the session is told to continue.
4. You run the command: it runs `agent-manager switch <id> --tool codex` with the
   model and effort of `zen-route resolve <tier> --provider codex`. The watcher
   then sends that session nothing.

## Who qualifies

- Not chief, the orchestrator (by name or `role-` profile) or a `read_only_roles`
  profile of `agents/routing.json`.
- Its Claude model maps to a tier (exact id, else haiku/sonnet/opus). A session
  with no recorded model, or a Fable one, is not offered.
- `zen-route` accepts Codex (enabled, CLI on PATH, model in its catalog) and the
  local Codex rollouts show no used-up window still to reset (`zen quota`'s data).

`switch` rechecks all of it, plus: the watcher offered this limit, the session is
running on Claude, its screen still shows the limit and the probe still fails.

## Only you run it

`switch` refuses when `CLAUDECODE` or `AGENT_MANAGER_AGENT_PID` is set, or
`AGENT_MANAGER_SESSION_ID` names a listed session (user terminals carry an id
too, but are not listed). This guards against mistakes; it is not a security
wall.

## Never both, never neither

- State lives in `~/.cache/zen/resume-watch/`: `offer-<id>` (time and reset text)
  and `lock-<id>`. The watcher's resume and `switch` hold the same lock.
- An offer ends at the reset or the switch, when a later scan finds the screen
  without the limit, or after 8 days.
- At the reset the watcher rereads the session: on another tool it is not
  messaged; on another tool and not running, it prints the `revive` command.
- A restarted watcher that finds the limit already cleared still resumes a
  session it had offered.
- If agent-manager cannot list sessions, the message is queued for the retry,
  which only messages running Claude sessions.

## Limits

- A switch is not atomic: it can fail after the session changed tool. The command
  says so and names the `revive`.
- Changing tool drops the session's own yolo setting.
- A session that hits the limit while the watcher is already waiting gets no
  offer; the scan after the reset finds a passing probe and ignores it.
- The shell fallback (`scripts/resume-watch.sh`) has no switch and says so when
  the key is true.

Tests: `cargo test -p zen --test resume_switch` (stub commands only).
