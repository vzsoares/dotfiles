#!/usr/bin/env bash
# Tests for scripts/lock.sh. Run with:  bash scripts/test_lock.sh
# Uses a temp lock dir; never touches ~/.cache/zen.
# ZEN_BIN=<zen binary> runs the same checks against `zen lock`.

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
LOCK="$HERE/lock.sh"
TMP="$(mktemp -d)"
export ZEN_LOCK_DIR="$TMP/locks"
export ZEN_LOCK_POLL=0.1
FAILS=0

trap 'rm -rf "$TMP"' EXIT
if [ -n "${ZEN_BIN:-}" ]; then
    ln -s "$ZEN_BIN" "$TMP/zen-lock"
    RUN=("$TMP/zen-lock")
else
    RUN=(bash "$LOCK")
fi

# Keeps shellcheck quiet about $? after a test (SC2319).
holds() { "$@"; }
ok() { echo "ok   $1"; }
bad() { echo "FAIL $1"; FAILS=$((FAILS + 1)); }
check() { # name, condition result
    if [ "$2" = 0 ]; then ok "$1"; else bad "$1"; fi
}
reset() { rm -rf "$ZEN_LOCK_DIR"; mkdir -p "$ZEN_LOCK_DIR"; }
wait_for() { # path, tries of 0.1s
    local i=0
    while [ ! -e "$1" ] && [ "$i" -lt "${2:-50}" ]; do sleep 0.1; i=$((i + 1)); done
    [ -e "$1" ]
}

# acquire and release, exit code passthrough
reset
"${RUN[@]}" t -- test -d "$ZEN_LOCK_DIR/t.lock"
check "lock is held while the command runs" $?
[ ! -d "$ZEN_LOCK_DIR/t.lock" ]
check "lock is released after the command" $?
"${RUN[@]}" t -- bash -c 'exit 7'
[ $? = 7 ]
check "command exit code passes through" $?
[ ! -d "$ZEN_LOCK_DIR/t.lock" ]
check "lock is released after a failing command" $?

# owner file keeps the hand-made first-line format and adds fields
reset
AGENT_MANAGER_SESSION_ID=sess1 "${RUN[@]}" t -- cat "$ZEN_LOCK_DIR/t.lock/owner" >"$TMP/owner"
head -n 1 "$TMP/owner" | grep -Eq '^sess1 .+'
check "owner first line is '<session> <date>'" $?
grep -q '^pid=[0-9]' "$TMP/owner" && grep -q '^host=' "$TMP/owner" && grep -q '^cmd=cat ' "$TMP/owner"
check "owner file has pid, host and cmd" $?

# timeout while held by a live hand-made lock (no pid line: never stale)
reset
mkdir "$ZEN_LOCK_DIR/t.lock"
echo "task-1 $(date)" >"$ZEN_LOCK_DIR/t.lock/owner"
"${RUN[@]}" t --wait 1 -- true 2>"$TMP/err"
[ $? = 75 ]
check "exit 75 on timeout" $?
grep -q 'task-1' "$TMP/err"
check "waiting message names the holder" $?
[ -d "$ZEN_LOCK_DIR/t.lock" ]
check "hand-made lock is left alone" $?

# wait then acquire
reset
"${RUN[@]}" t -- sleep 1 &
wait_for "$ZEN_LOCK_DIR/t.lock/owner"
"${RUN[@]}" t --wait 10 -- touch "$TMP/got"
check "waiter acquires after the holder releases" $?
[ -e "$TMP/got" ]
check "waiter ran its command" $?
wait

# stale takeover: owner pid is gone
reset
mkdir "$ZEN_LOCK_DIR/t.lock"
sleep 0 &
DEAD=$!
wait "$DEAD"
printf 'old %s\npid=%s\nhost=%s\n' "$(date)" "$DEAD" "$(hostname)" >"$ZEN_LOCK_DIR/t.lock/owner"
"${RUN[@]}" t --wait 5 -- true 2>"$TMP/err"
check "stale lock is taken over" $?
grep -q 'stale' "$TMP/err"
check "takeover is announced" $?

# a live owner pid is not stale
reset
mkdir "$ZEN_LOCK_DIR/t.lock"
printf 'live %s\npid=%s\nhost=%s\n' "$(date)" "$$" "$(hostname)" >"$ZEN_LOCK_DIR/t.lock/owner"
"${RUN[@]}" t --wait 1 -- true 2>/dev/null
[ $? = 75 ]
check "lock held by a live pid is not taken over" $?

make_stale_lock() {
    reset
    mkdir "$ZEN_LOCK_DIR/t.lock"
    sleep 0 &
    DEAD=$!
    wait "$DEAD"
    printf 'old %s\npid=%s\nhost=%s\n' "$(date)" "$DEAD" "$(hostname)" >"$ZEN_LOCK_DIR/t.lock/owner"
}
make_guard() { # started offset in seconds, pid
    mkdir "$ZEN_LOCK_DIR/t.lock.reap"
    printf 'pid=%s\nhost=%s\nstarted=%s\n' "$2" "$(hostname)" "$(($(date +%s) - $1))" >"$ZEN_LOCK_DIR/t.lock.reap/owner"
}

# waiter SIGKILLed mid-takeover. The binary runs no rm to stub, so with ZEN_BIN
# the guard that kill would leave is planted instead.
if [ -n "${ZEN_BIN:-}" ]; then
    make_stale_lock
    make_guard 0 "$DEAD"
else
    mkdir "$TMP/fakebin"
    {
        echo '#!/bin/sh'
        echo "case \"\$*\" in *t.lock) echo \$\$ >\"$TMP/rmpid\"; sleep 30 ;; esac"
        echo 'exec /bin/rm "$@"'
    } >"$TMP/fakebin/rm"
    chmod +x "$TMP/fakebin/rm"
    make_stale_lock
    PATH="$TMP/fakebin:$PATH" "${RUN[@]}" t --wait 30 -- true 2>/dev/null &
    KILLED=$!
    wait_for "$TMP/rmpid"
    kill -9 "$KILLED"
    wait "$KILLED" 2>/dev/null
    kill "$(cat "$TMP/rmpid")" 2>/dev/null
fi
[ -d "$ZEN_LOCK_DIR/t.lock.reap" ]
check "SIGKILL mid-takeover leaves the reap guard" $?
"${RUN[@]}" status t | grep -q 'reap guard present (stale)'
check "status reports the stale guard" $?
"${RUN[@]}" t --wait 5 -- true 2>/dev/null
check "stale lock is taken over despite the leftover guard" $?
[ ! -d "$ZEN_LOCK_DIR/t.lock.reap" ]
check "reap guard is gone after the takeover" $?

# guard older than 60s held by a live pid
make_stale_lock
make_guard 120 "$$"
"${RUN[@]}" t --wait 5 -- true 2>/dev/null
check "guard older than 60s is removed" $?

# guard with no owner file (killed right after mkdir) and an old mtime
make_stale_lock
mkdir "$ZEN_LOCK_DIR/t.lock.reap"
touch -t 200001010000 "$ZEN_LOCK_DIR/t.lock.reap"
"${RUN[@]}" t --wait 5 -- true 2>/dev/null
check "ownerless guard with an old mtime is removed" $?

# fresh guard held by a live process is never removed
make_stale_lock
make_guard 0 "$$"
"${RUN[@]}" t --wait 1 -- true 2>/dev/null
[ $? = 75 ]
check "fresh live guard blocks the takeover (exit 75)" $?
[ -d "$ZEN_LOCK_DIR/t.lock.reap" ] && [ -d "$ZEN_LOCK_DIR/t.lock" ]
check "fresh live guard and stale lock are left alone" $?

# a stale guard never makes a hand-made lock stale
reset
mkdir "$ZEN_LOCK_DIR/t.lock"
echo "task-3 $(date)" >"$ZEN_LOCK_DIR/t.lock/owner"
make_guard 120 999999
"${RUN[@]}" t --wait 1 -- true 2>/dev/null
[ $? = 75 ] && [ -d "$ZEN_LOCK_DIR/t.lock" ]
check "hand-made lock stays with a stale guard around" $?

# status and break
reset
"${RUN[@]}" status t | grep -q free
check "status reports a free lock" $?
mkdir "$ZEN_LOCK_DIR/t.lock"
echo "task-2 now" >"$ZEN_LOCK_DIR/t.lock/owner"
"${RUN[@]}" status t | grep -q task-2
check "status shows the holder" $?
"${RUN[@]}" break t >/dev/null
[ ! -d "$ZEN_LOCK_DIR/t.lock" ]
check "break removes the lock" $?
mkdir "$ZEN_LOCK_DIR/t.lock" "$ZEN_LOCK_DIR/t.lock.reap"
"${RUN[@]}" break t >/dev/null
[ ! -d "$ZEN_LOCK_DIR/t.lock" ] && [ ! -d "$ZEN_LOCK_DIR/t.lock.reap" ]
check "break removes the reap guard too" $?
reset
mkdir "$ZEN_LOCK_DIR/t.lock.reap"
"${RUN[@]}" break t >/dev/null
[ ! -d "$ZEN_LOCK_DIR/t.lock.reap" ]
check "break removes a guard when the lock is free" $?

# FIFO: A, B, C queue behind a holder; C polls fastest but goes last
reset
"${RUN[@]}" t -- sleep 2 >/dev/null &
wait_for "$ZEN_LOCK_DIR/t.lock/owner"
: >"$TMP/order"
for w in A B C; do
    poll=1
    [ "$w" = C ] && poll=0.05
    ZEN_LOCK_POLL=$poll "${RUN[@]}" t --wait 30 -- bash -c "echo $w >>'$TMP/order'" >/dev/null &
    sleep 0.3
done
wait
[ "$(tr -d '\n' <"$TMP/order")" = ABC ]
check "waiters get the lock in arrival order" $?
ls "$ZEN_LOCK_DIR"/t.queue/[0-9]* >/dev/null 2>&1
[ $? != 0 ]
check "no tickets are left after the queue drains" $?

# a killed waiter drops out of the queue and never blocks it
reset
mkdir "$ZEN_LOCK_DIR/t.lock"
echo "task-4 $(date)" >"$ZEN_LOCK_DIR/t.lock/owner"
"${RUN[@]}" t --wait 30 -- true >/dev/null 2>&1 &
DEADW=$!
sleep 0.3
"${RUN[@]}" t --wait 30 -- touch "$TMP/after-kill" >/dev/null 2>&1 &
NEXTW=$!
sleep 0.3
kill -9 "$DEADW"
wait "$DEADW" 2>/dev/null
rm -rf "$ZEN_LOCK_DIR/t.lock"
wait "$NEXTW"
[ -e "$TMP/after-kill" ]
check "waiter behind a killed waiter still goes" $?
ls "$ZEN_LOCK_DIR"/t.queue/[0-9]* >/dev/null 2>&1
[ $? != 0 ]
check "killed waiter's ticket is pruned" $?

# a ticket left by a dead pid ahead of us does not block
reset
mkdir -p "$ZEN_LOCK_DIR/t.queue"
printf 'pid=%s\nhost=%s\n' "$DEAD" "$(hostname)" >"$ZEN_LOCK_DIR/t.queue/0000000000000001.$DEAD"
"${RUN[@]}" t --wait 5 -- true >/dev/null 2>&1
check "a dead ticket ahead of the waiter is skipped" $?

# timeout removes the ticket
reset
mkdir "$ZEN_LOCK_DIR/t.lock"
echo "task-5 $(date)" >"$ZEN_LOCK_DIR/t.lock/owner"
"${RUN[@]}" t --wait 1 -- true 2>/dev/null
ls "$ZEN_LOCK_DIR"/t.queue/[0-9]* >/dev/null 2>&1
[ $? != 0 ]
check "timeout removes the ticket" $?

# status lists the holder, then the queue in order
reset
mkdir "$ZEN_LOCK_DIR/t.lock"
echo "task-6 $(date)" >"$ZEN_LOCK_DIR/t.lock/owner"
AGENT_MANAGER_SESSION_ID=first "${RUN[@]}" t --wait 30 -- echo one >/dev/null 2>&1 &
P1=$!
sleep 0.3
AGENT_MANAGER_SESSION_ID=second "${RUN[@]}" t --wait 30 -- echo two >/dev/null 2>&1 &
P2=$!
sleep 0.3
"${RUN[@]}" status t >"$TMP/status"
kill -9 "$P1" "$P2"
wait "$P1" "$P2" 2>/dev/null
[ "$(sed -n 1p "$TMP/status" | cut -c1-6)" = task-6 ] &&
    grep -q '^queue:' "$TMP/status" &&
    grep -Eq '^  1\. first waiting [0-9]+s: echo one' "$TMP/status" &&
    grep -Eq '^  2\. second waiting [0-9]+s: echo two' "$TMP/status"
check "status shows the holder, then the queue in order" $?

# release on signals. Job control: an async job in a plain script ignores SIGINT.
set -m
for sig in INT TERM; do
    reset
    "${RUN[@]}" t -- sleep 30 &
    pid=$!
    wait_for "$ZEN_LOCK_DIR/t.lock/owner"
    kill -s "$sig" "$pid"
    wait "$pid" 2>/dev/null
    [ ! -d "$ZEN_LOCK_DIR/t.lock" ]
    check "lock released on SIG$sig" $?
done
for sig in INT TERM HUP; do
    reset
    mkdir "$ZEN_LOCK_DIR/t.lock"
    echo "task-7 $(date)" >"$ZEN_LOCK_DIR/t.lock/owner"
    "${RUN[@]}" t --wait 30 -- true >/dev/null 2>&1 &
    pid=$!
    wait_for "$ZEN_LOCK_DIR/t.queue"
    sleep 0.3
    kill -s "$sig" "$pid"
    wait "$pid" 2>/dev/null
    ls "$ZEN_LOCK_DIR"/t.queue/[0-9]* >/dev/null 2>&1
    [ $? != 0 ]
    check "waiting ticket removed on SIG$sig" $?
done

set +m

# concurrent pair: only one holds the lock at a time
reset
: >"$TMP/log"
for i in 1 2; do
    "${RUN[@]}" t --wait 30 -- bash -c "echo start $i >>'$TMP/log'; sleep 0.5; echo end $i >>'$TMP/log'" &
done
wait
[ "$(wc -l <"$TMP/log" | tr -d ' ')" = 4 ] &&
    [ "$(sed -n '1p' "$TMP/log" | cut -d' ' -f2)" = "$(sed -n '2p' "$TMP/log" | cut -d' ' -f2)" ] &&
    [ "$(sed -n '1p' "$TMP/log" | cut -d' ' -f1)" = start ] &&
    [ "$(sed -n '2p' "$TMP/log" | cut -d' ' -f1)" = end ]
check "concurrent runs do not overlap" $?

# stderr stays zen-lock's own; the command keeps stdin and logs its stderr
reset
for _ in $(seq 1 100); do "${RUN[@]}" t -- true >/dev/null; done 2>"$TMP/err"
[ ! -s "$TMP/err" ]
check "100 runs leave stderr empty" $?
reset
echo piped | "${RUN[@]}" t -- bash -c 'cat >&2' >/dev/null 2>"$TMP/err"
grep -qx piped "$(find "$ZEN_LOCK_DIR/lock-logs" -name 't-*.log' | head -n 1)" && [ ! -s "$TMP/err" ]
check "stdin reaches the command and its stderr lands in the log" $?

# quiet output: tail + summary on stdout, full output in the log
reset
"${RUN[@]}" t -- bash -c 'seq 1 100; echo oops >&2' >"$TMP/out"
LOGF=$(find "$ZEN_LOCK_DIR/lock-logs" -name 't-*.log' | head -n 1)
[ "$(wc -l <"$LOGF" | tr -d ' ')" = 101 ]
check "log holds the full output, stderr included" $?
[ "$(wc -l <"$TMP/out" | tr -d ' ')" = 41 ] && [ "$(head -n 1 "$TMP/out")" = 62 ]
check "stdout is the last 40 lines plus the summary" $?
tail -n 1 "$TMP/out" | grep -Eq "^zen-lock: t exit 0 · waited [01]s · ran [0-9]+s · log $LOGF\$"
check "summary line reports exit, waited, ran and log" $?
"${RUN[@]}" t -- bash -c 'echo boom; exit 3' >"$TMP/out"
[ $? = 3 ] && tail -n 1 "$TMP/out" | grep -q 'exit 3 '
check "non-zero exit passes through and is reported" $?

# waited > 0 behind a held lock
reset
"${RUN[@]}" t -- sleep 1.5 >/dev/null &
wait_for "$ZEN_LOCK_DIR/t.lock/owner"
"${RUN[@]}" t -- true 2>/dev/null | tail -n 1 | grep -Eq 'waited [1-9][0-9]*s'
check "waited is positive behind a held lock" $?
wait

# stats: concurrent runs append one well-formed line each
reset
for i in 1 2 3 4; do
    AGENT_MANAGER_SESSION_ID=s$i "${RUN[@]}" t --wait 30 -- bash -c 'true' >/dev/null &
done
wait
STATS="$ZEN_LOCK_DIR/lock-stats.tsv"
[ "$(wc -l <"$STATS" | tr -d ' ')" = 4 ] &&
    [ "$(awk -F'\t' 'NF == 7' "$STATS" | wc -l | tr -d ' ')" = 4 ] &&
    awk -F'\t' '$1 ~ /^[0-9-]+T[0-9:]+Z$/ && $2 == "t" && $3 ~ /^s[1-4]$/ && $4 ~ /^[0-9]+$/ && $5 ~ /^[0-9]+$/ && $6 == 0 && $7 == "bash -c true" { n++ } END { exit n != 4 }' "$STATS"
check "each concurrent run appends one 7-field stats line" $?
reset
"${RUN[@]}" t -- bash -c 'exit 5' >/dev/null
long=$(printf 'x%.0s' $(seq 1 300))
"${RUN[@]}" t -- echo "$long" >/dev/null
awk -F'\t' 'NR == 1 && $6 == 5 { a = 1 } NR == 2 && length($7) == 200 { b = 1 } END { exit !(a && b) }' "$ZEN_LOCK_DIR/lock-stats.tsv"
check "stats record the exit status and cut the command to 200 chars" $?

# logs older than 7 days are pruned, newer stay
reset
mkdir -p "$ZEN_LOCK_DIR/lock-logs"
touch -t 200001010000 "$ZEN_LOCK_DIR/lock-logs/old.log"
touch "$ZEN_LOCK_DIR/lock-logs/new.log"
"${RUN[@]}" t -- true >/dev/null
holds [ ! -e "$ZEN_LOCK_DIR/lock-logs/old.log" ] && [ -e "$ZEN_LOCK_DIR/lock-logs/new.log" ]
check "old logs are pruned, recent ones kept" $?

# bad usage
"${RUN[@]}" 2>/dev/null
holds [ $? = 2 ]
check "no args is a usage error" $?
"${RUN[@]}" ../x -- true 2>/dev/null
holds [ $? = 2 ]
check "path-like name is rejected" $?

# ---- slots: core-heavy has two, never two from one repo ----
for r in a b c; do git init -q "$TMP/repo-$r"; done
git -C "$TMP/repo-a" -c user.name=t -c user.email=t@example.com commit -q --allow-empty -m i
git -C "$TMP/repo-a" worktree add -q "$TMP/repo-a2" -b w 2>/dev/null
mkdir "$TMP/plain" "$TMP/gates"
export GIT_CEILING_DIRECTORIES="$TMP"
H="$ZEN_LOCK_DIR/core-heavy"

# start <tag> <dir> [command...]: a core-heavy run that lasts until `finish_run <tag>`.
start() {
    local tag=$1 dir=$2
    shift 2
    [ $# -gt 0 ] || set -- "${RUN[@]}"
    : >"$TMP/gates/$tag"
    (cd "$TMP/$dir" && AGENT_MANAGER_SESSION_ID=$tag exec "$@" core-heavy --wait 60 -- bash -c \
        "touch '$TMP/gates/$tag.in'; while [ -e '$TMP/gates/$tag' ]; do sleep 0.05; done") \
        >"$TMP/gates/$tag.out" 2>&1 &
    eval "PID_$tag=$!"
}
running() { wait_for "$TMP/gates/$1.in" 100; }
waiting() { sleep 0.8; [ ! -e "$TMP/gates/$1.in" ]; }
finish_run() {
    local v=PID_$1
    rm -f "$TMP/gates/$1"
    wait "${!v}" 2>/dev/null
}
fresh() { reset; rm -rf "$TMP/gates"; mkdir "$TMP/gates"; }
no_leftovers() {
    [ -z "$(find "$ZEN_LOCK_DIR" -maxdepth 2 \( -name '*.lock' -o -name '[0-9]*.*' \))" ]
}

fresh
start A repo-a; running A
start A2 repo-a2; waiting A2
check "a second run of one repo waits with a slot free, from a worktree too" $?
finish_run A; running A2
check "it goes when the first ends" $?
finish_run A2

fresh
start A repo-a; running A
start B repo-b; running B
check "a second repo starts at once beside the first" $?
grep -qx "repo=$(cd "$TMP/repo-b/.git" && pwd -P)" "$H.2.lock/owner"
check "slot 2 is <name>.2.lock and its owner names the repo" $?
start A2 repo-a2; waiting A2
check "a second run of one repo waits while both slots are held" $?
start C repo-c; waiting C
check "a third repo waits for a free slot" $?
"${RUN[@]}" status core-heavy >"$TMP/status"
grep -q '^A ' "$TMP/status" && grep -qx 'slot 2:' "$TMP/status" && grep -q '^B ' "$TMP/status" &&
    grep -q '1\. A2 ' "$TMP/status" && grep -q '2\. C ' "$TMP/status" && [ "$(grep -c '^  [0-9]' "$TMP/status")" = 2 ]
check "status shows both slots and only the waiters as the queue" $?
finish_run B
running C
check "a younger ticket of another repo passes one blocked by its repo" $?
holds [ ! -e "$TMP/gates/A2.in" ]
check "the passed ticket still waits for its repo" $?
start D repo-b; waiting D
finish_run A
running A2
check "the passed ticket takes the next slot its repo allows" $?
holds [ ! -e "$TMP/gates/D.in" ]
check "and goes before a younger one" $?
finish_run C
running D
check "the youngest goes last" $?
finish_run A2; finish_run D
no_leftovers
check "slots and tickets are all gone after the runs" $?

fresh
start P plain; running P
start B repo-b; waiting B
check "a run outside git is exclusive as a holder" $?
finish_run P; finish_run B
fresh
start A repo-a; running A
start P plain; waiting P
check "a run outside git is exclusive as a waiter" $?
start B repo-b; waiting B
check "nothing passes an exclusive ticket" $?
finish_run A; running P
check "the exclusive waiter gets its turn" $?
holds [ ! -e "$TMP/gates/B.in" ]
check "the exclusive holder is alone" $?
finish_run P; finish_run B

fresh
start A repo-a; running A
mkdir "$H.2.lock"
printf 'old now\npid=%s\nhost=%s\nrepo=/x\n' "$DEAD" "$(hostname)" >"$H.2.lock/owner"
"${RUN[@]}" status core-heavy | grep -q "stale: pid $DEAD"
check "status reports a stale slot 2" $?
start B repo-b; running B && grep -q 'taking over stale lock' "$TMP/gates/B.out"
check "a stale slot 2 is taken over" $?
"${RUN[@]}" break core-heavy >"$TMP/broke"
[ ! -d "$H.lock" ] && [ ! -d "$H.2.lock" ] && grep -q 'breaking core-heavy held by: A ' "$TMP/broke" &&
    grep -q 'breaking core-heavy slot 2 held by: B ' "$TMP/broke"
check "break removes both slots and says which" $?
holds [ -z "$(find "$H.queue" -name '[0-9]*')" ]
check "break removes the slot 2 holder's tickets" $?
finish_run A; finish_run B

fresh
start A repo-a; running A
start B repo-b; running B
kill -9 "$PID_B"
start C repo-c; running C
check "a kill -9'd holder of slot 2 frees its slot" $?
kill -9 "$PID_A"
start D repo-b; running D
check "a kill -9'd holder of slot 1 frees its slot" $?
# The killed runs' commands outlive them.
rm -f "$TMP/gates/A" "$TMP/gates/B"
finish_run C; finish_run D
no_leftovers
check "nothing is left of the killed holders" $?

fresh
ZEN_LOCK_SLOTS=1 start A repo-a; running A
start B repo-b; waiting B
check "ZEN_LOCK_SLOTS=1 holds the whole lock" $?
finish_run A; finish_run B
fresh
start A repo-a; running A
ZEN_LOCK_SLOTS=1 start B repo-b; waiting B
check "ZEN_LOCK_SLOTS=1 waits for every holder" $?
holds [ ! -d "$H.2.lock" ]
check "ZEN_LOCK_SLOTS=1 never takes slot 2" $?
finish_run A; finish_run B
"${RUN[@]}" t -- true >/dev/null && ZEN_LOCK_SLOTS=0 "${RUN[@]}" t -- true 2>/dev/null
holds [ $? = 2 ]
check "ZEN_LOCK_SLOTS outside 1-9 is a usage error" $?
fresh
: >"$TMP/gates/n1"
(cd "$TMP/repo-a" && ZEN_LOCK_SLOTS=2 "${RUN[@]}" t -- bash -c \
    "while [ -e '$TMP/gates/n1' ]; do sleep 0.05; done" >/dev/null) &
wait_for "$ZEN_LOCK_DIR/t.lock/owner"
(cd "$TMP/repo-b" && ZEN_LOCK_SLOTS=2 "${RUN[@]}" t --wait 5 -- test -d "$ZEN_LOCK_DIR/t.2.lock" >/dev/null)
check "ZEN_LOCK_SLOTS=2 gives any name a second slot" $?
rm -f "$TMP/gates/n1"; wait

# nested: the inner run waits as it did with one slot
LOCKCMD=$(printf '%q ' "${RUN[@]}")
for where in repo-a repo-b plain; do
    fresh
    (cd "$TMP/repo-a" && "${RUN[@]}" core-heavy -- bash -c \
        "cd '$TMP/$where' && $LOCKCMD core-heavy --wait 1 -- true" >"$TMP/nested" 2>&1)
    [ $? = 75 ] && no_leftovers
    check "a nested run from $where times out (exit 75)" $?
done
fresh
(cd "$TMP/repo-a" && "${RUN[@]}" core-heavy -- bash -c "$LOCKCMD merge-x --wait 1 -- $LOCKCMD merge-y -- true" >/dev/null 2>&1)
check "a nested run of another name is not blocked" $?

# ---- the switch: sessions still running the old script ----
OLD="$TMP/lock-old.sh"
if git -C "$HERE" show 90c495b:scripts/lock.sh >"$OLD" 2>/dev/null; then
    old=(bash "$OLD")
    fresh
    start O repo-a "${old[@]}"; running O
    start B repo-b; waiting B
    check "an old holder (no repo=) is exclusive" $?
    finish_run O; running B
    check "the new waiter follows an old holder" $?
    finish_run B

    fresh
    start A repo-a; running A
    start O repo-c "${old[@]}"; waiting O
    start B repo-b; waiting B
    check "an old ticket (no repo=) is exclusive and is not passed" $?
    finish_run A; running O
    check "the old waiter gets its turn" $?
    holds [ ! -e "$TMP/gates/B.in" ]
    check "alone" $?
    finish_run O; running B
    finish_run B

    fresh
    start A repo-a; running A
    start B repo-b; running B
    start O repo-c "${old[@]}"; waiting O
    finish_run A
    waiting O
    check "an old waiter stays out while a new run holds slot 2" $?
    start C repo-c; waiting C
    check "a new waiter behind the old one does not overtake it" $?
    finish_run B; running O
    check "the old waiter goes when slot 2 is free" $?
    holds [ ! -e "$TMP/gates/C.in" ]
    check "and again alone" $?
    finish_run O; running C
    finish_run C
    no_leftovers
    check "nothing is left after the mixed runs" $?

    fresh
    start A repo-a; running A
    start B repo-b; running B
    start O repo-c "${old[@]}"; waiting O
    finish_run A
    kill -9 "$PID_B"
    running O
    check "an old waiter goes after the slot 2 holder is killed" $?
    rm -f "$TMP/gates/B"
    finish_run O
else
    echo "skip old-script checks: commit 90c495b is not in this clone"
    old=()
fi

# ---- admission: no slot is taken while someone else holds the flock ----
fresh
: >"$TMP/gates/admit"
perl -MFcntl=:flock -e 'open(my $f, "<", $ARGV[0]) or die; flock($f, LOCK_EX) or die;
    open(my $r, ">", $ARGV[1]) or die; close $r;
    select(undef, undef, undef, 0.05) while -e $ARGV[2]' \
    "$ZEN_LOCK_DIR" "$TMP/gates/admit.held" "$TMP/gates/admit" &
wait_for "$TMP/gates/admit.held" 100
start A repo-a; waiting A
check "no slot is taken while another waiter is admitting" $?
rm -f "$TMP/gates/admit"
running A
check "it takes the slot once admission is free" $?
finish_run A; wait

# ---- stress: many short runs at once, each checks who else is in ----
fresh
mkdir "$TMP/active"
cat >"$TMP/probe" <<'PROBE'
dir=$1 kind=$2
me="$dir/$kind.$$"
: >"$me"
look() {
    local all same excl
    all=$(ls "$dir" | wc -l)
    same=$(ls "$dir" | grep -c "^$kind\.")
    excl=$(ls "$dir" | grep -c '^x')
    if [ "$all" -gt 2 ] || { [ "$same" -gt 1 ] && [ "${kind#x}" = "$kind" ]; } ||
        { [ "$excl" -gt 0 ] && [ "$all" -gt 1 ]; }; then
        echo "$kind saw: $(ls "$dir" | tr '\n' ' ')" >>"$dir.bad"
    fi
    [ "$all" -lt 2 ] || : >>"$dir.two"
}
look
# Until two have overlapped, hold for a partner: a slow handoff must not hide it.
i=0
while [ "${kind#x}" = "$kind" ] && [ ! -e "$dir.two" ] && [ "$i" -lt 100 ]; do
    sleep 0.1
    look
    i=$((i + 1))
done
sleep 0.3
look
rm -f "$me"
echo done >>"$dir.done"
PROBE
impls=(run)
[ -z "${ZEN_BIN:-}" ] || impls=(run sh)
n=0
for round in 1 2 3 4 5 6; do
    for spec in a:repo-a a2:repo-a2 b:repo-b b:repo-b c:repo-c xplain:plain xold:repo-c; do
        kind=${spec%%:*}
        [ "$kind" != a2 ] || kind=a
        cmd=("${RUN[@]}")
        if [ "$kind" = xold ]; then
            [ ${#old[@]} -gt 0 ] && [ $((round % 3)) = 0 ] || continue
            cmd=("${old[@]}")
        elif [ ${#impls[@]} = 2 ] && [ $(((round + n) % 2)) = 0 ]; then
            cmd=(bash "$LOCK")
        fi
        n=$((n + 1))
        (cd "$TMP/${spec#*:}" && ZEN_LOCK_POLL=0.1 "${cmd[@]}" core-heavy --wait 300 -- \
            bash "$TMP/probe" "$TMP/active" "$kind" >/dev/null 2>&1) &
    done
done
wait
[ "$(wc -l <"$TMP/active.done" | tr -d ' ')" = "$n" ]
check "stress: all $n runs finish" $?
[ ! -e "$TMP/active.bad" ] || head -n 5 "$TMP/active.bad"
[ ! -e "$TMP/active.bad" ]
check "stress: never two of one repo, never a third, exclusive runs alone" $?
[ -e "$TMP/active.two" ]
check "stress: two runs did overlap" $?
no_leftovers
check "stress: no slot or ticket is left" $?


[ "$FAILS" = 0 ] && echo "all passed" || { echo "$FAILS failed"; exit 1; }
