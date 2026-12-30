#!/usr/bin/env bash
# Tests for scripts/resume-watch.sh. Run with:  bash scripts/test_resume_watch.sh
# agent-manager and claude are stubs on PATH; the real ones are never called.
# ZEN_BIN=<zen> runs the same cases against the binary.

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
WATCH=(bash "$HERE/resume-watch.sh")
[ -z "${ZEN_BIN:-}" ] || WATCH=("$ZEN_BIN" resume-watch)
# The loop (it sleeps in-process in the binary) and the refused switch are the
# script's own.
script_only() { [ -z "${ZEN_BIN:-}" ]; }
TMP="$(mktemp -d)"
FAILS=0

trap 'rm -rf "$TMP"' EXIT

mkdir "$TMP/bin"
cat >"$TMP/bin/agent-manager" <<'STUB'
#!/usr/bin/env bash
case "$1" in
sessions)
	cat "$STUB_DIR/sessions.json"
	[ ! -e "$STUB_DIR/next.json" ] || mv "$STUB_DIR/next.json" "$STUB_DIR/sessions.json"
	;;
revive)
	echo "$*" >>"$STUB_DIR/calls"
	[ ! -e "$STUB_DIR/revive-error" ] || { cat "$STUB_DIR/revive-error" >&2; exit 1; }
	;;
read) cat "$STUB_DIR/screen-$2" 2>/dev/null ;;
send)
	echo "$*" >>"$STUB_DIR/calls"
	n=$(cat "$STUB_DIR/sends" 2>/dev/null || echo 0)
	echo $((n + 1)) >"$STUB_DIR/sends"
	[ "$n" -ge "${STUB_SEND_FAILS:-0}" ]
	;;
*) echo "$*" >>"$STUB_DIR/calls" ;;
esac
STUB
# Fails the first STUB_PROBE_FAILS probes, then passes. At probe STUB_LATE_AT
# (from 0) session w2 starts showing the limit, and with STUB_LATE_STOP (a
# transcript line, default a limit stop) its conversation ends on it. At probe
# STUB_MOVE_AT session w1's conversation moves on.
cat >"$TMP/bin/claude" <<'STUB'
#!/usr/bin/env bash
n=$(cat "$STUB_DIR/probes" 2>/dev/null || echo 0)
echo $((n + 1)) >"$STUB_DIR/probes"
if [ "$n" = "${STUB_MOVE_AT:-}" ]; then
	echo '{"type":"user","message":{"content":"never mind"}}' >"$HOME/.claude/projects/p/c-w1.jsonl"
fi
if [ "$n" = "${STUB_LATE_AT:-}" ]; then
	echo "usage limit reached" >"$STUB_DIR/screen-w2"
	echo "$STUB_LATE_STOP" >"$HOME/.claude/projects/p/c-w2.jsonl"
fi
if [ "$n" -lt "${STUB_PROBE_FAILS:-0}" ]; then echo "usage limit reached"; else echo OK; fi
STUB
# Has a pane for every session while $STUB_DIR/pane exists; else says what
# $STUB_DIR/tmux-error holds, by default that there is none.
cat >"$TMP/bin/tmux" <<'STUB'
#!/usr/bin/env bash
echo "$*" >>"$STUB_DIR/tmux"
[ ! -e "$STUB_DIR/pane" ] || exit 0
cat "$STUB_DIR/tmux-error" >&2 2>/dev/null || echo "can't find session: ${5#=}" >&2
exit 1
STUB
# Records the probe count at each tick; STUB_ROTATE_FAIL makes it fail.
cat >"$TMP/bin/zen-rotate" <<'STUB'
#!/usr/bin/env bash
echo "$* probes=$(cat "$STUB_DIR/probes" 2>/dev/null || echo 0)" >>"$STUB_DIR/rotate"
if [ -n "${STUB_ROTATE_FAIL:-}" ]; then
	echo "zen-rotate: boom" >&2
	exit 1
fi
[ -z "${STUB_ROTATE_OUT:-}" ] || echo "$STUB_ROTATE_OUT"
STUB
# Never sleeps; with STUB_PASSES set it ends the watcher's loop after that many.
cat >"$TMP/bin/sleep" <<'STUB'
#!/usr/bin/env bash
[ -n "${STUB_PASSES:-}" ] || exit 0
n=$(cat "$STUB_DIR/sleeps" 2>/dev/null || echo 0)
echo $((n + 1)) >"$STUB_DIR/sleeps"
[ $((n + 1)) -lt "$STUB_PASSES" ] || kill -TERM "$PPID"
STUB
# Records each call; STUB_INBOX_FAIL makes it fail. Never the real zen-inbox,
# which would scan the live db.
cat >"$TMP/bin/zen-inbox" <<'STUB'
#!/usr/bin/env bash
echo "$*" >>"$STUB_DIR/inbox"
if [ -n "${STUB_INBOX_FAIL:-}" ]; then
	echo "zen-inbox: db unavailable" >&2
	exit 4
fi
echo "scanned 3 messages · 0 open entries · 0 false drops this week"
STUB
cat >"$TMP/bin/zen-config" <<'STUB'
#!/usr/bin/env bash
echo "${STUB_LIMIT_SWITCH:-false}"
STUB
chmod +x "$TMP/bin/agent-manager" "$TMP/bin/claude" "$TMP/bin/zen-rotate" "$TMP/bin/sleep" "$TMP/bin/zen-inbox" "$TMP/bin/zen-config" "$TMP/bin/tmux"

export STUB_DIR="$TMP/state"
# Transcripts are read from here, never the real ones.
export HOME="$TMP/home"
unset ZEN_CLAUDE_PROJECTS
mkdir -p "$HOME/.claude/projects/p"
export PATH="$TMP/bin:$PATH"
export ZEN_RESUME_PROBE_WAIT=0 ZEN_RESUME_RECHECK_WAIT=0
unset NANDUTI_TMUX_SOCKET

ok() { echo "ok   $1"; }
bad() { echo "FAIL $1"; FAILS=$((FAILS + 1)); }
check() { if [ "$2" = 0 ]; then ok "$1"; else bad "$1"; fi; }
reset() { rm -rf "$STUB_DIR"; mkdir -p "$STUB_DIR"; }
calls() { cat "$STUB_DIR/calls" 2>/dev/null; }
ticks() { cat "$STUB_DIR/rotate" 2>/dev/null; }
scans() { grep -c '^delivery scan$' "$STUB_DIR/inbox" 2>/dev/null || echo 0; }

LIMIT_SCREEN="You've hit your usage limit. Your limit will reset at 3pm."

"${WATCH[@]}" --help | grep -q '^usage: zen-resume-watch'
check "--help prints usage" $?
"${WATCH[@]}" --bogus >/dev/null 2>&1
if [ $? = 2 ]; then ok "unknown flag exits 2"; else bad "unknown flag exits 2"; fi

reset
echo '{"sessions":[{"id":"c1","name":"chief","tool":"claude","running":false,"archived":false}]}' >"$STUB_DIR/sessions.json"
"${WATCH[@]}" --once >/dev/null
if [ "$(calls)" = "revive c1" ]; then ok "dead chief is revived"; else bad "dead chief is revived"; fi
if [ "$(cat "$STUB_DIR/tmux")" = "-L agentmgr has-session -t =am_c1" ]; then ok "tmux is asked for the exact session"; else bad "tmux is asked for the exact session"; fi

DEAD='[{"id":"c1","name":"chief","tool":"claude","running":false,"status":"dead","archived":false}]'
echo "$DEAD" >"$TMP/dead.json"
# Runs one pass over DEAD: expects no revive and a stamped line with $2.
left_alone() {
	"${WATCH[@]}" --once >"$TMP/out"
	if [ -z "$(calls)" ] && grep -qE "^[0-9]{2}:[0-9]{2} chief c1 read as not running, but $2: left alone\$" "$TMP/out"; then ok "$1"; else bad "$1"; fi
}

reset
echo "$DEAD" >"$STUB_DIR/sessions.json"
sed 's/false,"status":"dead"/true,"status":"working"/' "$TMP/dead.json" >"$STUB_DIR/next.json"
left_alone "one false reading revives nothing" "the next reading did not say so"
if [ ! -e "$STUB_DIR/tmux" ]; then ok "a second reading that disagrees is enough"; else bad "a second reading that disagrees is enough"; fi

reset
echo "$DEAD" >"$STUB_DIR/sessions.json"
touch "$STUB_DIR/pane"
left_alone "a chief whose pane is there is not revived" "tmux still has its pane"

reset
echo "$DEAD" >"$STUB_DIR/sessions.json"
echo "server exited unexpectedly" >"$STUB_DIR/tmux-error"
left_alone "an unclear tmux revives nothing" "tmux does not say whether its pane is gone \\(server exited unexpectedly\\)"

reset
sed 's/"dead"/"starting"/' "$TMP/dead.json" >"$STUB_DIR/sessions.json"
left_alone "a chief that is starting is not revived" "its status is starting"

reset
sed 's/"dead"/"idle","sleeping":true/' "$TMP/dead.json" >"$STUB_DIR/sessions.json"
"${WATCH[@]}" --once >"$TMP/out"
if [ "$(calls)" = "revive c1" ]; then ok "a sleeping chief is woken"; else bad "a sleeping chief is woken"; fi

reset
sed 's/\]$/,{"id":"c2","name":"chief","tool":"codex","running":true,"status":"idle","archived":false}]/' "$TMP/dead.json" >"$STUB_DIR/sessions.json"
"${WATCH[@]}" --once >"$TMP/out"
if grep -q c2 "$STUB_DIR/sessions.json" && [ -z "$(calls)" ] && [ ! -s "$TMP/out" ]; then ok "an old chief is not revived beside a running one"; else bad "an old chief is not revived beside a running one"; fi

for gone in "no server running on /tmp/s" "error connecting to /tmp/s (No such file or directory)"; do
	reset
	echo "$DEAD" >"$STUB_DIR/sessions.json"
	echo "$gone" >"$STUB_DIR/tmux-error"
	"${WATCH[@]}" --once >/dev/null
	if [ "$(calls)" = "revive c1" ]; then ok "chief is revived with no tmux server: $gone"; else bad "chief is revived with no tmux server: $gone"; fi
done

reset
echo "$DEAD" >"$STUB_DIR/sessions.json"
printf 'session c1 was left as it is:\nanother program runs there\n' >"$STUB_DIR/revive-error"
"${WATCH[@]}" --once >"$TMP/out"
if grep -qE '^[0-9]{2}:[0-9]{2} chief c1 read as dead twice, and revive failed: session c1 was left as it is: another program runs there; trying again in 5 min$' "$TMP/out"; then ok "a failed revive says why"; else bad "a failed revive says why"; fi

reset
echo '[{"id":"c1","name":"chief","tool":"claude","running":false,"archived":true},
{"id":"c2","name":"chief","tool":"claude","running":true,"archived":false},
{"id":"w1","name":"worker","tool":"claude","running":false,"archived":false}]' >"$STUB_DIR/sessions.json"
"${WATCH[@]}" --once >/dev/null
if [ -z "$(calls)" ]; then ok "archived, live and non-chief sessions are left alone"; else bad "archived, live and non-chief sessions are left alone"; fi

reset
echo '[{"id":"w1","name":"worker","tool":"claude","running":true,"archived":false}]' >"$STUB_DIR/sessions.json"
echo "$LIMIT_SCREEN" >"$STUB_DIR/screen-w1"
"${WATCH[@]}" --once >"$TMP/out"
if [ -z "$(calls)" ] && grep -q 'probe passed' "$TMP/out"; then ok "limit screen with a passing probe sends nothing"; else bad "limit screen with a passing probe sends nothing"; fi

reset
echo '[{"id":"w1","name":"worker","tool":"claude","running":true,"archived":false},
{"id":"w2","name":"worker","tool":"claude","running":true,"archived":false}]' >"$STUB_DIR/sessions.json"
echo "$LIMIT_SCREEN" >"$STUB_DIR/screen-w1"
echo "all quiet" >"$STUB_DIR/screen-w2"
STUB_PROBE_FAILS=2 "${WATCH[@]}" --once >/dev/null
if [ "$(calls)" = "send w1 The Claude usage limit has reset. Continue exactly where you left off." ]; then ok "failing then passing probe resumes only the limited session"; else bad "failing then passing probe resumes only the limited session"; fi

SEND="send w1 The Claude usage limit has reset. Continue exactly where you left off."
# While the watcher waits (1), and between its last failed probe and the pass (2).
TWO='[{"id":"w1","name":"worker","tool":"claude","running":true,"archived":false,"agent_session_id":"c-w1"},
{"id":"w2","name":"worker","tool":"claude","running":true,"archived":false,"agent_session_id":"c-w2"}]'
STOPPED='{"type":"assistant","isApiErrorMessage":true,"error":"rate_limit","message":{}}'
QUOTED='{"type":"assistant","message":{"content":[{"type":"text","text":"The log says: usage limit reached"}]}}'
late() { # $1 = probe, $2 = w2's last transcript line
	reset
	rm -f "$HOME/.claude/projects/p/c-w2.jsonl"
	echo "$TWO" >"$STUB_DIR/sessions.json"
	echo "$LIMIT_SCREEN" >"$STUB_DIR/screen-w1"
	echo "all quiet" >"$STUB_DIR/screen-w2"
	STUB_PROBE_FAILS=2 STUB_LATE_AT=$1 STUB_LATE_STOP=$2 "${WATCH[@]}" --once >/dev/null
}
for at in 1 2; do
	late "$at" "$STOPPED"
	if [ "$(calls)" = "$SEND
${SEND/w1/w2}" ]; then ok "a session limited at probe $at of a wait is resumed too"; else bad "a session limited at probe $at of a wait is resumed too"; fi
	late "$at" "$QUOTED"
	if [ "$(calls)" = "$SEND" ]; then ok "a session only quoting the limit at probe $at is left alone"; else bad "a session only quoting the limit at probe $at is left alone"; fi
done
late 1 "$STOPPED
{\"type\":\"user\",\"message\":{\"content\":\"never mind\"}}"
if [ "$(calls)" = "$SEND" ]; then ok "a session that moved on after the limit is left alone"; else bad "a session that moved on after the limit is left alone"; fi

# The limit texts current transcripts hold, and the older ones.
ONE='[{"id":"w1","name":"worker","tool":"claude","running":true,"archived":false,"agent_session_id":"c-w1"}]'
for text in "You've hit your 5-hour limit · resets 4pm (America/Sao_Paulo)" \
	"You've hit your session limit · resets 12:20pm (America/Sao_Paulo)" \
	"You've hit your Opus 5.6 limit · resets Nov 24 at 4pm (America/Sao_Paulo)" \
	"You've hit your limit" "You've hit your usage limit" "Claude usage limit reached"; do
	reset
	rm -f "$HOME"/.claude/projects/p/*.jsonl
	echo "$ONE" >"$STUB_DIR/sessions.json"
	echo "$text" >"$STUB_DIR/screen-w1"
	STUB_PROBE_FAILS=1 "${WATCH[@]}" --once >/dev/null
	if [ "$(calls)" = "$SEND" ]; then ok "resumes on: $text"; else bad "resumes on: $text"; fi
done

# The first scan too: the transcript decides, the screen only without one.
reset
echo "$ONE" >"$STUB_DIR/sessions.json"
echo "$LIMIT_SCREEN" >"$STUB_DIR/screen-w1"
echo "$QUOTED" >"$HOME/.claude/projects/p/c-w1.jsonl"
STUB_PROBE_FAILS=1 "${WATCH[@]}" --once >"$TMP/out"
if [ -z "$(calls)" ] && [ ! -s "$TMP/out" ] && [ ! -e "$STUB_DIR/probes" ]; then ok "a screen only quoting the limit is no limited session"; else bad "a screen only quoting the limit is no limited session"; fi
reset
echo "$ONE" >"$STUB_DIR/sessions.json"
echo "$LIMIT_SCREEN" >"$STUB_DIR/screen-w1"
echo "$STOPPED" >"$HOME/.claude/projects/p/c-w1.jsonl"
STUB_PROBE_FAILS=1 "${WATCH[@]}" --once >/dev/null
if [ "$(calls)" = "$SEND" ]; then ok "a screen and transcript both stopped are resumed"; else bad "a screen and transcript both stopped are resumed"; fi
rm -f "$HOME"/.claude/projects/p/*.jsonl

# A limit the probe does not see (one model's): the reset time in the
# transcript decides.
clock() { python3 -c 'import datetime,sys; n=datetime.datetime.now()+datetime.timedelta(hours=float(sys.argv[1])); print(n.strftime("%I:%M%p").lstrip("0").lower())' "$1"; }
ago() { python3 -c 'import datetime,sys; n=datetime.datetime.now(datetime.timezone.utc)-datetime.timedelta(hours=float(sys.argv[1])); print(n.strftime("%Y-%m-%dT%H:%M:%S.000Z"))' "$1"; }
stop_at() { # $1 = hours since the stop, $2 = the error text
	echo "{\"type\":\"assistant\",\"isApiErrorMessage\":true,\"error\":\"rate_limit\",\"timestamp\":\"$(ago "$1")\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"$2\"}]}}" >"$HOME/.claude/projects/p/c-w1.jsonl"
}
model_limit() { # $1 = hours since the stop, $2 = the error text
	reset
	rm -rf "$TMP/watch-state"
	echo "$ONE" >"$STUB_DIR/sessions.json"
	echo "You've hit your Opus 5.6 limit" >"$STUB_DIR/screen-w1"
	stop_at "$1" "$2"
}
export ZEN_RESUME_STATE="$TMP/watch-state"
export TZ=America/Sao_Paulo

model_limit 0 "You've hit your Opus 5.6 limit · resets $(clock 2) (America/Sao_Paulo)"
"${WATCH[@]}" --once >"$TMP/out"
if [ -z "$(calls)" ] && grep -q 'w1 stopped on a limit the probe does not see; it resets at .*: resuming then' "$TMP/out" \
	&& ! grep -q ignored "$TMP/out" && grep -q '^w1 ' "$ZEN_RESUME_STATE/waiting"; then ok "a model limit waits for its reset time"; else bad "a model limit waits for its reset time"; fi
# Due: sent once, and not again.
stop_at 3 "You've hit your Opus 5.6 limit · resets $(clock -2) (America/Sao_Paulo)"
echo "w1 1" >"$ZEN_RESUME_STATE/waiting"
"${WATCH[@]}" --once >/dev/null
"${WATCH[@]}" --once >/dev/null
if [ "$(calls)" = "$SEND" ]; then ok "a due wait is sent once"; else bad "a due wait is sent once"; fi

reset
echo "$ONE" >"$STUB_DIR/sessions.json"
echo "all quiet" >"$STUB_DIR/screen-w1"
echo '{"type":"user","message":{"content":"never mind"}}' >"$HOME/.claude/projects/p/c-w1.jsonl"
echo "w1 1" >"$ZEN_RESUME_STATE/waiting"
"${WATCH[@]}" --once >"$TMP/out"
if [ -z "$(calls)" ] && grep -q 'w1 moved on since the limit: not messaged' "$TMP/out"; then ok "a due wait for a session that moved on sends nothing"; else bad "a due wait for a session that moved on sends nothing"; fi

model_limit 3 "You've hit your Opus 5.6 limit · resets $(clock -2) (America/Sao_Paulo)"
"${WATCH[@]}" --once >/dev/null
"${WATCH[@]}" --once >/dev/null
if [ "$(calls)" = "$SEND" ]; then ok "a reset already past is resumed once"; else bad "a reset already past is resumed once"; fi

model_limit 0 "You've hit your Opus 5.6 limit"
"${WATCH[@]}" --once >"$TMP/out"
echo "You've hit your Opus 5.6 limit (redrawn)" >"$STUB_DIR/screen-w1"
"${WATCH[@]}" --once >>"$TMP/out"
if [ -z "$(calls)" ] && ! grep -q ignored "$TMP/out" \
	&& [ "$(grep -c 'w1 stopped on a limit the probe does not see and shows no reset time: it needs you' "$TMP/out")" = 1 ]; then ok "a limit with no reset time is said once and not sent"; else bad "a limit with no reset time is said once and not sent"; fi

# The user moves the session on while the limit is waited out.
model_limit 1 "You've hit your limit"
STUB_PROBE_FAILS=2 STUB_MOVE_AT=2 "${WATCH[@]}" --once >"$TMP/out"
if [ -z "$(calls)" ] && grep -q 'w1 moved on since the limit: not messaged' "$TMP/out"; then ok "a session that moved on during the wait gets nothing"; else bad "a session that moved on during the wait gets nothing"; fi
# And between a failed send and its retry.
model_limit 1 "You've hit your limit"
STUB_PROBE_FAILS=1 STUB_SEND_FAILS=1 "${WATCH[@]}" --once >/dev/null
echo '{"type":"user","message":{"content":"never mind"}}' >"$HOME/.claude/projects/p/c-w1.jsonl"
echo "all quiet" >"$STUB_DIR/screen-w1"
"${WATCH[@]}" --once >"$TMP/out"
if [ "$(calls)" = "$SEND" ] && grep -q 'w1 moved on since the limit: not messaged' "$TMP/out"; then ok "a retry for a session that moved on sends nothing"; else bad "a retry for a session that moved on sends nothing"; fi
# Sent but still queued: the transcript has not moved, the screen has.
model_limit 3 "You've hit your Opus 5.6 limit · resets $(clock -2) (America/Sao_Paulo)"
bash_run() { "${WATCH[@]}" --once >>"$TMP/out"; }
: >"$TMP/out"
for n in 1 2 3 4; do
	echo "You've hit your Opus 5.6 limit (screen $n)" >"$STUB_DIR/screen-w1"
	bash_run
done
if [ "$(calls)" = "$SEND" ]; then ok "one stop is answered once"; else bad "one stop is answered once"; fi

# After a confirmed wait only a model limit still waits for its printed time.
for text in "5-hour limit" "session limit" "weekly limit" "usage limit" "limit"; do
	model_limit 0 "You've hit your $text · resets $(clock 2) (America/Sao_Paulo)"
	STUB_PROBE_FAILS=1 "${WATCH[@]}" --once >/dev/null
	if [ "$(calls)" = "$SEND" ]; then ok "after a wait: $text is resumed at once"; else bad "after a wait: $text is resumed at once"; fi
done
model_limit 0 "You've hit your Opus 5.6 limit · resets $(clock 2) (America/Sao_Paulo)"
STUB_PROBE_FAILS=1 "${WATCH[@]}" --once >"$TMP/out"
if [ -z "$(calls)" ] && grep -q 'resuming then' "$TMP/out"; then ok "after a wait: a model limit still waits"; else bad "after a wait: a model limit still waits"; fi

# A stop from long ago is named once and left alone.
for text in "Opus 5.6 limit · resets $(clock -20) (America/Sao_Paulo)" "Opus 5.6 limit" "5-hour limit · resets $(clock -20)"; do
	model_limit 30 "You've hit your $text"
	: >"$TMP/out"
	bash_run
	echo "You've hit your limit (redrawn)" >"$STUB_DIR/screen-w1"
	STUB_PROBE_FAILS=1 bash_run
	if [ -z "$(calls)" ] && [ "$(grep -c 'w1 stopped 30h ago, not resumed: it needs you' "$TMP/out")" = 1 ]; then ok "an old stop is not resumed: $text"; else bad "an old stop is not resumed: $text"; fi
done

# A due wait looks again: a newer stop is waited for.
model_limit 0 "You've hit your Opus 5.6 limit · resets $(clock 2) (America/Sao_Paulo)"
echo "all quiet" >"$STUB_DIR/screen-w1"
mkdir -p "$ZEN_RESUME_STATE"
echo "w1 1" >"$ZEN_RESUME_STATE/waiting"
"${WATCH[@]}" --once >"$TMP/out"
if [ -z "$(calls)" ] && grep -q 'resuming then' "$TMP/out" && grep -q '^w1 ..' "$ZEN_RESUME_STATE/waiting"; then ok "a due wait waits again for a newer stop"; else bad "a due wait waits again for a newer stop"; fi

# A time in another zone than this machine's cannot be read.
model_limit 0 "You've hit your Opus 5.6 limit · resets $(clock 2) (Europe/Paris)"
: >"$TMP/out"
bash_run
echo "You've hit your limit (redrawn)" >"$STUB_DIR/screen-w1"
bash_run
if [ -z "$(calls)" ] && [ "$(grep -c "w1 stopped on a limit that resets on Europe/Paris time, not this machine's: it needs you" "$TMP/out")" = 1 ]; then ok "a reset time in another zone needs the user"; else bad "a reset time in another zone needs the user"; fi

# Stamped just after its own reset minute: already reset, not tomorrow's.
model_limit 0 "You've hit your Opus 5.6 limit · resets $(clock -0.05) (America/Sao_Paulo)"
"${WATCH[@]}" --once >/dev/null
if [ "$(calls)" = "$SEND" ]; then ok "a stop stamped after its reset minute is resumed"; else bad "a stop stamped after its reset minute is resumed"; fi

# The time shown is the reset time; one daylight saving skips moves an hour on.
# $1 = stamp, $2 = text's time, $3 = shown, $4 = the reset as UTC.
shown() {
	model_limit 0 "x"
	echo "{\"type\":\"assistant\",\"isApiErrorMessage\":true,\"error\":\"rate_limit\",\"timestamp\":\"$1\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"You've hit your Opus 5.6 limit · resets $2\"}]}}" >"$HOME/.claude/projects/p/c-w1.jsonl"
	"${WATCH[@]}" --once >"$TMP/out"
	due=$(python3 -c 'import datetime,sys; print(int(datetime.datetime.fromisoformat(sys.argv[1]).timestamp())+60)' "$4")
	if grep -q "it resets at $3: resuming then" "$TMP/out" && [ "$(cat "$ZEN_RESUME_STATE/waiting")" = "w1 $due" ]; then ok "the reset shown: $3"; else bad "the reset shown: $3"; fi
}
shown 2031-05-06T12:00:00.000Z "4pm (America/Sao_Paulo)" "May 06 16:00" 2031-05-06T19:00:00+00:00
TZ=America/New_York shown 2031-03-09T05:00:00.000Z "2:30am (America/New_York)" "Mar 09 03:30" 2031-03-09T07:30:00+00:00
unset ZEN_RESUME_STATE TZ
rm -f "$HOME"/.claude/projects/p/*.jsonl

RUNNING='[{"id":"w1","name":"worker","tool":"claude","running":true,"archived":false}]'

reset
echo "$RUNNING" >"$STUB_DIR/sessions.json"
echo "$LIMIT_SCREEN" >"$STUB_DIR/screen-w1"
export ZEN_RESUME_STATE="$TMP/watch-state"
rm -rf "$ZEN_RESUME_STATE"
STUB_PROBE_FAILS=1 STUB_SEND_FAILS=1 "${WATCH[@]}" --once >"$TMP/out1"
STUB_PROBE_FAILS=1 STUB_SEND_FAILS=1 "${WATCH[@]}" --once >"$TMP/out2"
if grep -q 'could not message w1' "$TMP/out1" && grep -q 'resumed w1' "$TMP/out2" \
	&& [ "$(calls)" = "$SEND
$SEND" ] && [ "$(cat "$STUB_DIR/probes")" = 2 ]; then ok "failed send is retried without a new probe"; else bad "failed send is retried without a new probe"; fi

reset
echo "$RUNNING" >"$STUB_DIR/sessions.json"
echo "$LIMIT_SCREEN" >"$STUB_DIR/screen-w1"
rm -rf "$ZEN_RESUME_STATE"
STUB_PROBE_FAILS=1 STUB_SEND_FAILS=1 "${WATCH[@]}" --once >/dev/null
echo '[{"id":"w9","name":"other","tool":"claude","running":true,"archived":false}]' >"$STUB_DIR/sessions.json"
STUB_SEND_FAILS=1 "${WATCH[@]}" --once >"$TMP/out"
if grep -q 'dropped w1: not running' "$TMP/out" && [ "$(calls)" = "$SEND" ]; then ok "pending id that stopped running is dropped"; else bad "pending id that stopped running is dropped"; fi

reset
echo "$RUNNING" >"$STUB_DIR/sessions.json"
echo "$LIMIT_SCREEN" >"$STUB_DIR/screen-w1"
rm -rf "$ZEN_RESUME_STATE"
export STUB_SEND_FAILS=99
STUB_PROBE_FAILS=1 "${WATCH[@]}" --once >/dev/null
for _ in 1 2 3; do "${WATCH[@]}" --once >>"$TMP/out3"; done
"${WATCH[@]}" --once >>"$TMP/out3"
if [ "$(grep -c 'giving up on w1' "$TMP/out3")" = 1 ] && [ "$(calls | wc -l | tr -d ' ')" = 4 ]; then ok "gives up after 3 retries and sends nothing more"; else bad "gives up after 3 retries and sends nothing more"; fi
unset STUB_SEND_FAILS ZEN_RESUME_STATE

IDLE='[{"id":"w1","name":"worker","tool":"claude","running":true,"archived":false}]'

reset
echo "$IDLE" >"$STUB_DIR/sessions.json"
STUB_ROTATE_OUT="12:00 rotated orchestrator" "${WATCH[@]}" --once >"$TMP/out"
if [ "$(ticks)" = "tick probes=0" ] && grep -qx '12:00 rotated orchestrator' "$TMP/out"; then ok "--once runs zen-rotate tick once and shows its output"; else bad "--once runs zen-rotate tick once and shows its output"; fi

if script_only; then
reset
echo "$IDLE" >"$STUB_DIR/sessions.json"
STUB_PASSES=3 "${WATCH[@]}" >/dev/null
if [ "$(ticks | wc -l | tr -d ' ')" = 3 ] && [ "$(cat "$STUB_DIR/sleeps")" = 3 ]; then ok "the loop ticks once per minute pass"; else bad "the loop ticks once per minute pass"; fi

reset
echo "$IDLE" >"$STUB_DIR/sessions.json"
echo "$LIMIT_SCREEN" >"$STUB_DIR/screen-w1"
STUB_PROBE_FAILS=3 "${WATCH[@]}" --once >/dev/null
if [ "$(ticks)" = "tick probes=4" ]; then ok "no tick while a confirmed limit is waited out"; else bad "no tick while a confirmed limit is waited out"; fi

reset
echo '{"sessions":[{"id":"c1","name":"chief","tool":"claude","running":false,"archived":false}]}' >"$STUB_DIR/sessions.json"
STUB_ROTATE_FAIL=1 STUB_PASSES=2 "${WATCH[@]}" >"$TMP/out"
rc=$?
if [ "$rc" = 0 ] && [ "$(grep -c 'zen-rotate tick failed (exit 1): zen-rotate: boom$' "$TMP/out")" = 2 ] \
	&& [ "$(calls)" = "revive c1" ]; then ok "a failing tick prints one line per pass and the loop goes on"; else bad "a failing tick prints one line per pass and the loop goes on"; fi

reset
echo "$DEAD" >"$STUB_DIR/sessions.json"
touch "$STUB_DIR/pane"
STUB_PASSES=3 "${WATCH[@]}" >"$TMP/out"
if [ -z "$(calls)" ] && [ "$(grep -c 'left alone' "$TMP/out")" = 1 ]; then ok "a chief left alone is named once, not each minute"; else bad "a chief left alone is named once, not each minute"; fi

reset
echo "$IDLE" >"$STUB_DIR/sessions.json"
mv "$TMP/bin/zen-rotate" "$TMP/zen-rotate.off"
PATH="$TMP/bin:/usr/bin:/bin" "${WATCH[@]}" --once >"$TMP/out"
rc=$?
mv "$TMP/zen-rotate.off" "$TMP/bin/zen-rotate"
if [ "$rc" = 0 ] && [ "$(grep -c 'zen-rotate tick failed (exit 127)' "$TMP/out")" = 1 ] \
	&& [ "$(wc -l <"$TMP/out" | tr -d ' ')" = 1 ]; then ok "a missing zen-rotate prints one line"; else bad "a missing zen-rotate prints one line"; fi

reset
echo "$IDLE" >"$STUB_DIR/sessions.json"
"${WATCH[@]}" --once >"$TMP/out"
if [ "$(scans)" = 1 ] && [ ! -s "$TMP/out" ]; then ok "--once runs one quiet delivery scan"; else bad "--once runs one quiet delivery scan"; fi

reset
echo "$IDLE" >"$STUB_DIR/sessions.json"
STUB_PASSES=11 "${WATCH[@]}" >/dev/null
if [ "$(scans)" = 3 ] && [ "$(ticks | wc -l | tr -d ' ')" = 11 ]; then ok "the loop scans deliveries every 5th pass"; else bad "the loop scans deliveries every 5th pass ($(scans) scans)"; fi

reset
echo "$IDLE" >"$STUB_DIR/sessions.json"
STUB_INBOX_FAIL=1 STUB_PASSES=6 "${WATCH[@]}" >"$TMP/out"
rc=$?
if [ "$rc" = 0 ] && [ "$(grep -c 'zen-inbox delivery scan failed (exit 4): zen-inbox: db unavailable$' "$TMP/out")" = 2 ] \
	&& [ "$(ticks | wc -l | tr -d ' ')" = 6 ]; then ok "a failing scan prints one line and the loop goes on"; else bad "a failing scan prints one line and the loop goes on"; fi

reset
echo "$IDLE" >"$STUB_DIR/sessions.json"
mv "$TMP/bin/zen-inbox" "$TMP/zen-inbox.off"
PATH="$TMP/bin:/usr/bin:/bin" "${WATCH[@]}" --once >"$TMP/out"
rc=$?
mv "$TMP/zen-inbox.off" "$TMP/bin/zen-inbox"
if [ "$rc" = 0 ] && [ "$(grep -c 'zen-inbox delivery scan failed (exit 127)' "$TMP/out")" = 1 ] \
	&& [ "$(wc -l <"$TMP/out" | tr -d ' ')" = 1 ]; then ok "a missing zen-inbox prints one line"; else bad "a missing zen-inbox prints one line"; fi

reset
echo "$IDLE" >"$STUB_DIR/sessions.json"
STUB_LIMIT_SWITCH=true "${WATCH[@]}" --once >"$TMP/out"
if grep -q 'shell fallback offers no Codex switch' "$TMP/out"; then ok "a true limit_switch is named, not ignored"; else bad "a true limit_switch is named, not ignored"; fi

reset
rc=0
"${WATCH[@]}" switch w1 >"$TMP/out" 2>&1 || rc=$?
if [ "$rc" = 1 ] && grep -q 'not in this shell fallback' "$TMP/out" && [ -z "$(calls)" ]; then ok "switch is refused and runs nothing"; else bad "switch is refused and runs nothing"; fi
fi

echo
if [ "$FAILS" = 0 ]; then
    echo "all passed"
else
    echo "$FAILS failed"
    exit 1
fi
