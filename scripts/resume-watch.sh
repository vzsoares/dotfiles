#!/usr/bin/env bash
set -u

# zen-resume-watch [--once]
# Revives chief when its process dies, resumes sessions a Claude usage limit
# stopped, runs `zen-rotate tick`, and backs up the cockpit's delivery scan. A screen match alone resumes nothing: a
# haiku probe must fail first.

usage() {
	cat <<'USAGE'
usage: zen-resume-watch [--once]
       zen-resume-watch switch <session>

  every minute   a session named chief that is not archived gets
                 `agent-manager revive` (at most once per 5 min) when two
                 readings some seconds apart say it is dead and tmux says it
                 has no pane;
                 `zen-rotate tick` runs (not while a confirmed usage limit
                 is waited out)
  every 5 min    running claude sessions whose screen tail shows a usage limit
                 are resumed once a `claude -p --model haiku` probe passes
                 (re-probed every 10 min); a failed send is retried at the
                 next 3 scans without a new probe;
                 `zen-inbox delivery scan` logs agent-manager's delivery
                 problems before its rows age out (the cockpit scans every
                 minute; this covers the cockpit being closed)

  switch <id>    move a session a usage limit stopped to Codex. Needs
                 `resume.limit_switch` true in zen.json (off by default); only
                 you, outside any agent session. The watcher prints the command
                 for each session that qualifies. The shell fallback has no
                 switch
  --once         one pass of each check, then exit
  -h, --help     show this help

Env: ZEN_RESUME_PROBE_WAIT  seconds between probes (default 600)
     ZEN_RESUME_STATE       dir for the seen/pending files, kept on exit
                            (default: a temp dir removed on exit)
     ZEN_RESUME_RECHECK_WAIT  seconds between the two readings before a
                            revive (default 10)
USAGE
}

case "${1:-}" in
-h | --help)
	usage
	exit 0
	;;
"" | --once) ;;
switch)
	case "${2:-}" in
	-h | --help)
		usage
		exit 0
		;;
	esac
	echo "zen-resume-watch: switch is not in this shell fallback; run ./link-bin for the Rust one" >&2
	exit 1
	;;
*)
	usage >&2
	exit 2
	;;
esac

LIMIT_RE='(usage|claude|5-hour|weekly|session) limit (reached|hit)|hit your ([^ ]+ ){0,3}limit|limit will reset at|limit reached.{0,40}reset'
PROBE_WAIT="${ZEN_RESUME_PROBE_WAIT:-600}"
RECHECK_WAIT="${ZEN_RESUME_RECHECK_WAIT:-10}"
if [ -n "${ZEN_RESUME_STATE:-}" ]; then
	STATE="$ZEN_RESUME_STATE"
	mkdir -p "$STATE"
else
	STATE=$(mktemp -d "${TMPDIR:-/tmp}/zen-resume-watch.XXXXXX")
	trap 'rm -rf "$STATE"' EXIT
fi
SEEN="$STATE/seen"
PENDING="$STATE/pending"
WAITING="$STATE/waiting"
touch "$SEEN" "$PENDING" "$WAITING"
MAX_RETRIES=3
trap 'exit 0' INT TERM
last_revive=-300
left_alone=""
left_alone_at=0

stamp() { date '+%H:%M'; }

sessions_where() {
	agent-manager sessions --json 2>/dev/null | python3 -I -c '
import json, sys
mode = sys.argv[1]
data = json.load(sys.stdin)
rows = data if isinstance(data, list) else data.get("sessions", [])
# A second chief would stop every message to chief.
one_runs = any(s.get("name") == "chief" and s.get("running") and not s.get("archived") for s in rows)
for s in rows:
    if s.get("archived") or s.get("tool") != "claude":
        continue
    if mode == "running" and s.get("running"):
        print(s["id"])
    if mode == "stopped-chief" and s.get("name") == "chief" and not one_runs:
        # zen-chief does not wake a sleeping one.
        print(s["id"], "dead" if s.get("sleeping") else s.get("status") or "dead")
' "$1"
}

limit_cleared() {
	claude -p --model haiku 'Reply with the single word OK.' 2>&1 | grep -qxE 'OK\.?'
}

# Whether tmux itself has the session: 0 yes, 1 no, 2 no clear answer, with
# what it said in TMUX_SAID.
has_pane() {
	TMUX_SAID=$(tmux -L "${NANDUTI_TMUX_SOCKET:-agentmgr}" has-session -t "=am_$1" 2>&1 </dev/null)
	local rc=$?
	[ "$rc" -ne 0 ] || return 0
	case "$TMUX_SAID" in
	*"can't find session"* | *"no server running on "*) return 1 ;;
	*"error connecting to "*"No such file or directory"*) return 1 ;;
	*"command not found"*) TMUX_SAID="tmux not found" ;;
	"") TMUX_SAID="exit $rc" ;;
	esac
	return 2
}

# Says why chief was not revived, the same line at most once per 5 min.
leave_chief() {
	[ "$1" != "$left_alone" ] || [ $((SECONDS - left_alone_at)) -ge 300 ] || return 0
	left_alone="$1"
	left_alone_at=$SECONDS
	echo "$(stamp) $1"
}

# Revives chief only when nothing speaks for a live one: a revive types into
# the pane it finds.
revive_chief() {
	local id status why="" out rc
	[ $((SECONDS - last_revive)) -ge 300 ] || return 0
	id=$(sessions_where stopped-chief | head -1)
	id=${id%% *}
	[ -n "$id" ] || return 0
	[ "$RECHECK_WAIT" = 0 ] || sleep "$RECHECK_WAIT"
	status=$(sessions_where stopped-chief | awk -v id="$id" '$1 == id { print $2; exit }')
	case "$status" in
	"") why="the next reading did not say so" ;;
	dead)
		has_pane "$id"
		case $? in
		0) why="tmux still has its pane" ;;
		2) why="tmux does not say whether its pane is gone ($TMUX_SAID)" ;;
		esac
		;;
	*) why="its status is $status" ;;
	esac
	if [ -n "$why" ]; then
		leave_chief "chief $id read as not running, but $why: left alone"
		return 0
	fi
	last_revive=$SECONDS
	out=$(agent-manager revive "$id" 2>&1)
	rc=$?
	if [ "$rc" -eq 0 ]; then
		echo "$(stamp) chief $id was dead: revived"
	else
		out=$(printf '%s' "$out" | tr -s '[:space:]' ' ')
		echo "$(stamp) chief $id read as dead twice, and revive failed: ${out:-exit $rc}; trying again in 5 min"
	fi
}

# A failing or missing zen-rotate never stops the watcher.
rotate_tick() {
	local out rc
	out=$(zen-rotate tick 2>&1)
	rc=$?
	if [ "$rc" -ne 0 ]; then
		echo "$(stamp) zen-rotate tick failed (exit $rc): $(printf '%s' "$out" | tail -1)"
	elif [ -n "$out" ]; then
		printf '%s\n' "$out"
	fi
}

# A failing or missing zen-inbox never stops the watcher.
delivery_scan() {
	local out rc
	out=$(zen-inbox delivery scan 2>&1)
	rc=$?
	if [ "$rc" -ne 0 ]; then
		echo "$(stamp) zen-inbox delivery scan failed (exit $rc): $(printf '%s' "$out" | tail -1)"
	fi
}

send_continue() {
	agent-manager send "$1" "The Claude usage limit has reset. Continue exactly where you left off." </dev/null >/dev/null 2>&1
}

# PENDING lines are "<id> <failed retries>"; the limit was already confirmed
# cleared, so retries skip the probe.
retry_pending() {
	[ -s "$PENDING" ] || return 0
	local running id n next="$PENDING.new"
	running=$(sessions_where running)
	[ -n "$running" ] || return 0
	: >"$next"
	while read -r id n; do
		if ! printf '%s\n' "$running" | grep -qxF "$id"; then
			echo "$(stamp) dropped $id: not running"
		elif attempt "$id" </dev/null; then
			:
		elif [ $((n + 1)) -ge "$MAX_RETRIES" ]; then
			echo "$(stamp) giving up on $id"
		else
			echo "$id $((n + 1))" >>"$next"
		fi
	done <"$PENDING"
	mv "$next" "$PENDING"
}

# What the session's transcript says, tab separated: "none" (no transcript),
# "moved" (it does not end on a limit stop) or "stopped" with: the epoch to
# send at, the reset time shown, the stop's timestamp, 1 for one model's limit,
# the stop's epoch, the epoch its age counts from, and another machine's zone.
# "-" for what there is none of.
limit_stop() {
	agent-manager sessions --json 2>/dev/null | python3 -I -c '
import datetime as dt, glob, json, os, re, sys
data = json.load(sys.stdin)
rows = data if isinstance(data, list) else data.get("sessions", [])
conv = next((s.get("agent_session_id") for s in rows if s.get("id") == sys.argv[1]), None)
root = os.environ.get("ZEN_CLAUDE_PROJECTS") or os.path.expanduser("~/.claude/projects")
paths = glob.glob(os.path.join(root, "*", glob.escape(conv) + ".jsonl")) if conv else []
stop = None
for path in paths:
    last = {}
    for line in open(path, errors="replace"):
        try:
            row = json.loads(line)
        except ValueError:
            continue
        if row.get("type") in ("user", "assistant") and not (row.get("isSidechain") or row.get("isMeta")):
            last = row
    if last.get("isApiErrorMessage") and last.get("error") == "rate_limit":
        stop = last
if stop is None:
    print("moved" if paths else "none")
    sys.exit(0)
content = (stop.get("message") or {}).get("content") or [{}]
text = content if isinstance(content, str) else content[0].get("text", "")
stamp = stop.get("timestamp") or "-"
due = shown = since = ref = zone = "-"
words = re.search(r"hit your ((?:\S+ ){0,3})limit", text, re.I)
model = int(bool(words) and words[1].strip().lower() not in ("", "5-hour", "session", "weekly", "usage"))
at = None
if stamp != "-":
    at = dt.datetime.fromisoformat(stamp.replace("Z", "+00:00"))
    since = ref = int(at.timestamp())
    at = at.astimezone().replace(tzinfo=None)
m = re.search(r"\bresets?(?:\s+at)?\s+(?:([A-Z][a-z]{2}) (\d{1,2}) at )?(\d{1,2})(?::(\d{2}))?\s*([ap])m(?:\s*\(([^)]+)\))?", text)
if m and at:
    local = os.environ.get("TZ", "").lstrip(":") or os.path.realpath("/etc/localtime").partition("zoneinfo/")[2]
    months = "Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec".split()
    hour = int(m[3]) % 12 + (12 if m[5] == "p" else 0)
    try:
        if m[6] and m[6] != local:
            zone = m[6]
        else:
            if m[1]:
                t = dt.datetime(at.year, months.index(m[1]) + 1, int(m[2]), hour, int(m[4] or 0))
                if t < at - dt.timedelta(days=1):
                    t = t.replace(year=t.year + 1)
            else:
                t = at.replace(hour=hour, minute=int(m[4] or 0), second=0, microsecond=0)
                # The stop may be stamped just after its own reset minute.
                if at - t > dt.timedelta(minutes=5):
                    t += dt.timedelta(days=1)
            # A time daylight saving skips lands an hour on.
            ref = int(t.timestamp())
            t = dt.datetime.fromtimestamp(ref)
            # A minute late rather than a second early.
            due = ref + 60
            shown = t.strftime("%H:%M" if t.date() == dt.date.today() else "%b %d %H:%M")
    except ValueError:
        pass
print("stopped", due, shown, stamp, model, since, ref, zone, sep="\t")
' "$1"
}

# Whether the screen of a session only quotes the limit text.
only_quotes_limit() {
	[ "$(limit_stop "$1")" = moved ]
}

# Whether this stop already got its "Continue".
answered() { # $1 = id, $2 = the stop's timestamp
	[ "${2:--}" != - ] && grep -qxF "sent $1 $2" "$SEEN"
}

# Sends once for a stop, and not once the session has moved on. 1 = the send
# failed.
attempt() {
	local state due shown at rest
	IFS=$'\t' read -r state due shown at rest <<<"$(limit_stop "$1")"
	if [ "$state" = moved ]; then
		echo "$(stamp) $1 moved on since the limit: not messaged"
	elif answered "$1" "$at"; then
		return 0
	elif send_continue "$1"; then
		echo "$(stamp) resumed $1"
		[ "${at:--}" = - ] || echo "sent $1 $at" >>"$SEEN"
	else
		return 1
	fi
}

# A failed send waits.
resume() {
	attempt "$1" && return 0
	echo "$(stamp) could not message $1"
	grep -q "^$1 " "$PENDING" || echo "$1 0" >>"$PENDING"
}

# WAITING lines are "<id> <due epoch>": a reset time still ahead.
defer() { # $1 = id, $2 = due, $3 = the time shown
	grep -qxF "$1 $2" "$WAITING" && return 0
	{ grep -v "^$1 " "$WAITING"; echo "$1 $2"; } >"$WAITING.new"
	mv "$WAITING.new" "$WAITING"
	echo "$(stamp) $1 stopped on a limit the probe does not see; it resets at $3: resuming then"
}

# Says a line about a stop once.
tell() { # $1 = id, $2 = the stop's timestamp, $3 = the line
	grep -qxF "told $1 $2" "$SEEN" && return 0
	echo "told $1 $2" >>"$SEEN"
	echo "$(stamp) $1 $3"
}

# What to do about one limited session; $2 = 1 after a confirmed wait.
dispose() {
	local id=$1 waited=$2 state due shown at model since ref zone now
	IFS=$'\t' read -r state due shown at model since ref zone <<<"$(limit_stop "$id")"
	case "$state" in
	stopped) ;;
	moved)
		echo "$(stamp) $id moved on since the limit: not messaged"
		return 0
		;;
	*)
		if [ "$waited" = 1 ]; then resume "$id"; else ignored+=("$id"); fi
		return 0
		;;
	esac
	answered "$id" "$at" && return 0
	now=$(date +%s)
	if [ "$ref" != - ] && [ $((now - ref)) -gt 43200 ]; then
		tell "$id" "$at" "stopped $(((now - since) / 3600))h ago, not resumed: it needs you"
	elif [ "$waited" = 1 ] && [ "$model" = 0 ]; then
		resume "$id"
	elif [ "$zone" != - ]; then
		tell "$id" "$at" "stopped on a limit that resets on $zone time, not this machine's: it needs you"
	elif [ "$due" != - ] && [ "$due" -gt "$now" ]; then
		defer "$id" "$due" "$shown"
	elif [ "$due" != - ]; then
		resume "$id"
	else
		tell "$id" "$at" "stopped on a limit the probe does not see and shows no reset time: it needs you"
	fi
}

resume_waiting() {
	[ -s "$WAITING" ] || return 0
	local running id due now ignored
	running=$(sessions_where running)
	[ -n "$running" ] || return 0
	now=$(date +%s)
	cp "$WAITING" "$WAITING.due"
	while read -r id due <&3; do
		[ "$due" -le "$now" ] || continue
		grep -v "^$id " "$WAITING" >"$WAITING.new"
		mv "$WAITING.new" "$WAITING"
		if printf '%s\n' "$running" | grep -qxF "$id"; then
			# Looked at again: a newer stop is waited for.
			ignored=()
			dispose "$id" 0
			# Its transcript is gone: the wait was for a confirmed stop.
			[ "${#ignored[@]}" -eq 0 ] || resume "$id"
		else
			echo "$(stamp) dropped $id: not running"
		fi
	done 3<"$WAITING.due"
	rm -f "$WAITING.due"
}

# Appends each newly limited session to the caller's `limited`.
find_limited() {
	local id tail_text key
	for id in $(sessions_where running); do
		case " ${limited[*]:-} " in *" $id "*) continue ;; esac
		tail_text=$(agent-manager read "$id" 2>/dev/null | tail -15)
		printf '%s' "$tail_text" | grep -qiE "$LIMIT_RE" || continue
		! only_quotes_limit "$id" || continue
		key="$id $(printf '%s' "$tail_text" | cksum | cut -d' ' -f1)"
		grep -qxF "$key" "$SEEN" && continue
		echo "$key" >>"$SEEN"
		limited+=("$id")
	done
}

# Says which sessions find_limited added since `limited` held $1.
say_added() {
	[ "${#limited[@]}" -le "$1" ] || echo "$(stamp) limit confirmed for ${limited[*]:$1}"
}

scan_limits() {
	local limited=() ignored=() id known
	retry_pending
	resume_waiting
	find_limited
	[ "${#limited[@]}" -gt 0 ] || return 0
	if limit_cleared; then
		for id in "${limited[@]}"; do
			dispose "$id" 0
		done
		[ "${#ignored[@]}" -eq 0 ] || echo "$(stamp) limit text in ${ignored[*]}, but the probe passed: ignored"
		return 0
	fi
	echo "$(stamp) limit confirmed for ${limited[*]}; probing every ${PROBE_WAIT}s"
	until limit_cleared; do
		sleep "$PROBE_WAIT"
		revive_chief
		known=${#limited[@]}
		find_limited
		say_added "$known"
	done
	echo "$(stamp) limit cleared"
	known=${#limited[@]}
	find_limited
	say_added "$known"
	for id in "${limited[@]}"; do
		dispose "$id" 1
	done
}

if [ "$(zen-config get resume.limit_switch 2>/dev/null)" = true ]; then
	echo "$(stamp) resume.limit_switch is on, but this shell fallback offers no Codex switch (run ./link-bin)"
fi

if [ "${1:-}" = "--once" ]; then
	revive_chief
	scan_limits
	rotate_tick
	delivery_scan
	exit 0
fi

echo "$(date '+%F %H:%M') resume-watch started: chief revive check every minute, limit scan and delivery scan every 5"
tick=0
while true; do
	revive_chief
	[ $((tick % 5)) -eq 0 ] && scan_limits
	rotate_tick
	[ $((tick % 5)) -eq 0 ] && delivery_scan
	tick=$((tick + 1))
	sleep 60
done
