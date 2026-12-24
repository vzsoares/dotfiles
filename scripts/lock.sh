#!/usr/bin/env bash
set -e

# zen-lock <name> [--wait SECS] -- <cmd...>   run cmd holding ~/.cache/zen/<name>.lock
#                                             full output goes to a log; prints its last
#                                             40 lines and an exit/waited/ran/log line
# zen-lock status <name>                      show the holder, then the queue in order
# zen-lock break <name>                       remove the lock by hand
#
# A slot is a directory taken with mkdir holding an `owner` file whose first line
# is "<session> <date>", the format of the hand-made locks. A lock without a pid
# line (hand-made) is never treated as stale. Slot 1 is <name>.lock, slot N is
# <name>.N.lock; core-heavy has 2 (ZEN_LOCK_SLOTS), other names 1.
#
# Waiters queue FIFO: each drops a ticket "<arrival>.<pid>" in <name>.queue/ and the
# oldest ticket allowed to run goes next. Two holders never share a repo= line; an
# empty or missing one is exclusive. A ticket whose pid is gone is pruned by the
# next poll of any waiter.

BASE="${ZEN_LOCK_DIR:-$HOME/.cache/zen}"
POLL="${ZEN_LOCK_POLL:-5}"
DEFAULT_WAIT=1800
EX_TIMEOUT=75
TAIL_LINES=40
LOG_KEEP_DAYS=7
# Sorts ahead of every ticket.
FIRST_TICKET=0000000000000000

usage() {
    cat >&2 <<'EOF'
usage: zen-lock <name> [--wait SECS] -- <cmd...>
       zen-lock status <name>
       zen-lock break <name>

  --wait SECS  give up after SECS seconds (default 1800); exit 75 on timeout
EOF
    exit 2
}

check_name() {
    case "$1" in
        "" | .* | *[!A-Za-z0-9._-]*)
            echo "zen-lock: invalid lock name '$1'" >&2
            exit 2
            ;;
    esac
}

field() { sed -n "s/^$2=//p" "$1" 2>/dev/null | head -n 1; }
owner_field() { field "$1/owner" "$2"; }

describe() {
    local line
    line=$(head -n 1 "$1/owner" 2>/dev/null) || true
    echo "${line:-unknown owner}"
}

# Owner pid on this host that no longer exists.
is_stale() {
    local pid host
    pid=$(owner_field "$1" pid)
    host=$(owner_field "$1" host)
    [ -n "$pid" ] && [ "$host" = "$(hostname)" ] && ! kill -0 "$pid" 2>/dev/null
}

GUARD_TTL=60

# A reap guard is stale when its owner is gone or it outlived the milliseconds the
# reap section takes. Without an owner file (killed right after mkdir) use its mtime.
guard_stale() {
    local started
    is_stale "$1" && return 0
    started=$(owner_field "$1" started)
    case "$started" in
        "" | *[!0-9]*) [ -z "$(owner_field "$1" pid)" ] && [ -n "$(find "$1" -maxdepth 0 -mmin +1 2>/dev/null)" ] ;;
        *) [ $(($(date +%s) - started)) -gt "$GUARD_TTL" ] ;;
    esac
}

# Serialised by a second mkdir lock so two waiters cannot remove a fresh lock.
# Remaining race: a stale guard removed by two waiters in the instant one re-creates it.
reap_stale() {
    local lock=$1 guard=$1.reap
    local reaped=1
    if ! mkdir "$guard" 2>/dev/null; then
        guard_stale "$guard" || return 1
        rm -rf "$guard" 9>&-
        mkdir "$guard" 2>/dev/null || return 1
    fi
    printf 'pid=%s\nhost=%s\nstarted=%s\n' "$$" "$(hostname)" "$(date +%s)" >"$guard/owner"
    if [ -d "$lock" ] && is_stale "$lock"; then
        echo "zen-lock: taking over stale lock: $(describe "$lock") (pid $(owner_field "$lock" pid) gone)" >&2
        rm -rf "$lock" 9>&-
        reaped=0
    fi
    rm -rf "$guard" 9>&-
    return "$reaped"
}

# A ticket is stale when its pid is gone on this host, or it is unreadable (tickets
# are written whole and renamed into place).
ticket_stale() {
    local pid host
    pid=$(field "$1" pid)
    host=$(field "$1" host)
    [ -z "$pid" ] || { [ "$host" = "$(hostname)" ] && ! kill -0 "$pid" 2>/dev/null; }
}

# Microseconds since the epoch, zero-padded so tickets sort by name.
arrival() {
    local t
    t=$(perl -MTime::HiRes=time -e 'printf "%016d", time * 1e6' 2>/dev/null) || t=
    [ -n "$t" ] || t=$(printf '%016d' $(($(date +%s) * 1000000)))
    echo "$t"
}

# Writes the ticket to $1, whole.
write_ticket() {
    local tmp="$QUEUE/.${1##*/}"
    {
        echo "session=${AGENT_MANAGER_SESSION_ID:-}"
        echo "pid=$$"
        echo "host=$(hostname)"
        echo "started=$(date +%s)"
        echo "repo=$REPO"
        echo "cmd=$(printf '%s' "$CMDLINE" | tr '\t\n' '  ' | cut -c1-200)"
    } >"$tmp"
    mv "$tmp" "$1"
}

enqueue() {
    mkdir -p "$QUEUE"
    TICKET="$QUEUE/$(arrival).$$"
    write_ticket "$TICKET"
}

# The git common dir of the cwd, the same for every worktree; empty outside git.
repo_id() {
    local d
    d=$(git rev-parse --git-common-dir 2>/dev/null) || return 0
    (CDPATH='' cd -- "$d" 2>/dev/null && pwd -P) || true
}

# Sets SLOT_DIRS to the held slots of lock $1.
slot_dirs() {
    local d
    SLOT_DIRS=()
    for d in "$BASE/$1.lock" "$BASE/$1".[2-9].lock; do
        if [ -d "$d" ]; then SLOT_DIRS+=("$d"); fi
    done
}

# Sets HOLDERS (" pid pid "), COUNT, EXCLUSIVE and REPOS from the held slots.
scan_holders() {
    local d pid repo
    HOLDERS=" "
    REPOS=$'\n'
    COUNT=0
    EXCLUSIVE=
    slot_dirs "$1"
    for d in ${SLOT_DIRS[@]+"${SLOT_DIRS[@]}"}; do
        if is_stale "$d" || [ -d "$d.reap" ]; then
            reap_stale "$d" || true
            [ -d "$d" ] || continue
        fi
        COUNT=$((COUNT + 1))
        pid=$(owner_field "$d" pid)
        [ -z "$pid" ] || HOLDERS="$HOLDERS$pid "
        repo=$(owner_field "$d" repo)
        if [ -z "$repo" ]; then EXCLUSIVE=1; else REPOS="$REPOS$repo"$'\n'; fi
    done
}

repo_held() { case "$REPOS" in *$'\n'"$1"$'\n'*) return 0 ;; *) return 1 ;; esac; }

# A nested run counts as its holder's repo, so it waits as it did with one slot.
inherited_repo() {
    local val=${!1-}
    [ -n "$val" ] || return 0
    case "$HOLDERS" in *" ${val%%:*} "*) REPO=${val#*:} ;; esac
}

# The admission lock: one waiter at a time reads the holders and takes a slot.
# A kernel flock on the lock folder (fd 9): no file left, dropped if its holder dies.
admit_lock() {
    exec 9<"$BASE"
    command -v perl >/dev/null 2>&1 || return 0
    perl -MFcntl=:flock -e '
        open(my $f, "<&=", 9) or exit 1;
        for (1 .. 40) {
            exit 0 if flock($f, LOCK_EX | LOCK_NB);
            select(undef, undef, undef, 0.025);
        }
        exit 1'
}

# Call with the admission lock held. Takes a slot when it is this waiter's turn.
take_slot() {
    local t repo found='' lock n=2
    scan_holders "$NAME"
    inherited_repo "$REPO_VAR"
    [ "$COUNT" -lt "$SLOTS" ] && [ -z "$EXCLUSIVE" ] || return 1
    if [ -z "$REPO" ]; then
        [ "$COUNT" = 0 ] || return 1
    elif repo_held "$REPO"; then
        return 1
    fi
    for t in "$QUEUE"/[0-9]*; do
        if [ "$t" = "$TICKET" ]; then
            found=1
            break
        fi
        [ -e "$t" ] || continue
        if ticket_stale "$t"; then
            rm -f "$t"
            continue
        fi
        # A holder of slot 2 keeps its tickets; it is not waiting.
        case "$HOLDERS" in *" $(field "$t" pid) "*) continue ;; esac
        repo=$(field "$t" repo)
        # Only a ticket blocked by its own repo may be passed.
        [ -n "$repo" ] && repo_held "$repo" || return 1
    done
    [ -n "$found" ] || return 1

    lock="$BASE/$NAME.lock"
    if [ -d "$lock" ]; then
        while [ -d "$BASE/$NAME.$n.lock" ]; do n=$((n + 1)); done
        lock="$BASE/$NAME.$n.lock"
    fi
    mkdir "$lock" 2>/dev/null && HELD=$lock || return 1
    {
        echo "${AGENT_MANAGER_SESSION_ID:-zen-lock} $(date)"
        echo "session=${AGENT_MANAGER_SESSION_ID:-}"
        echo "pid=$$"
        echo "host=$(hostname)"
        echo "started=$(date +%s)"
        echo "repo=$REPO"
        echo "cmd=$CMDLINE"
    } >"$lock/owner"
    if [ "$lock" = "$BASE/$NAME.lock" ]; then
        rm -f "$TICKET"
        TICKET=
    else
        # A zen-lock without slots only waits its turn in the queue: stay at its
        # head, so it cannot take slot 1 while this slot is held.
        BLOCKER="$QUEUE/$FIRST_TICKET.$$"
        write_ticket "$BLOCKER"
    fi
}

try_acquire() {
    local status=1
    if admit_lock; then
        take_slot && status=0
    fi
    exec 9>&-
    return "$status"
}

holders_line() {
    local d line=
    slot_dirs "$NAME"
    for d in ${SLOT_DIRS[@]+"${SLOT_DIRS[@]}"}; do
        line="$line${line:+, }$(describe "$d")"
    done
    echo "${line:-unknown owner}"
}

HELD=
TICKET=
BLOCKER=
QUEUE=
REPO=
REPO_VAR=
SLOTS=1
CHILD=
NAME=
LOG=
WAITED=0
RAN_FROM=0

# Tab-separated, one printf >> under PIPE_BUF, so concurrent writers never interleave.
record_run() {
    local status=$1 ran=$2 cmd
    cmd=$(printf '%s' "$3" | tr '\t\n' '  ' | cut -c1-200)
    printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$NAME" \
        "${AGENT_MANAGER_SESSION_ID:-}" "$WAITED" "$ran" "$status" "$cmd" \
        >>"$BASE/lock-stats.tsv" 2>/dev/null || true
}

finish() {
    local status=$1 ran=$((SECONDS - RAN_FROM))
    tail -n "$TAIL_LINES" "$LOG" 2>/dev/null || true
    # Output without a trailing newline would swallow the summary line.
    if [ -s "$LOG" ] && [ -n "$(tail -c 1 "$LOG")" ]; then echo; fi
    echo "zen-lock: $NAME exit $status · waited ${WAITED}s · ran ${ran}s · log $LOG"
    record_run "$status" "$ran" "$CMDLINE"
}

release() {
    # Never remove a lock someone else holds; an owner file not yet written is ours.
    local pid t
    for t in "$BLOCKER" "$TICKET"; do
        [ -z "$t" ] || rm -f "$t" "${t%/*}/.${t##*/}"
    done
    BLOCKER=
    TICKET=
    if [ -n "$HELD" ]; then
        pid=$(owner_field "$HELD" pid)
        if [ -z "$pid" ] || [ "$pid" = "$$" ]; then
            rm -rf "$HELD"
        fi
    fi
    HELD=
}

on_signal() {
    if [ -n "$CHILD" ]; then
        kill -s "$1" -- "-$CHILD" 2>/dev/null || true
        wait "$CHILD" 2>/dev/null || true
        CHILD=
        finish "$2"
    fi
    exit "$2"
}

print_slot() {
    cat "$1/owner" 2>/dev/null || echo "held, no owner file"
    if is_stale "$1"; then
        echo "stale: pid $(owner_field "$1" pid) is gone"
    fi
}

# " slot N" for every slot but the first.
slot_label() {
    local n=${1%.lock}
    [ "$1" = "$BASE/$2.lock" ] || echo " slot ${n##*.}"
}

cmd_status() {
    check_name "$1"
    local lock="$BASE/$1.lock" d pid holders=" " label
    slot_dirs "$1"
    [ ${#SLOT_DIRS[@]} != 0 ] || echo "free"
    for d in ${SLOT_DIRS[@]+"${SLOT_DIRS[@]}"}; do
        label=$(slot_label "$d" "$1")
        [ -z "$label" ] || echo "${label# }:"
        print_slot "$d"
        pid=$(owner_field "$d" pid)
        [ -z "$pid" ] || holders="$holders$pid "
    done
    local t n=0 started
    for t in "$BASE/$1.queue"/[0-9]*; do
        [ -e "$t" ] || continue
        ticket_stale "$t" && continue
        case "$holders" in *" $(field "$t" pid) "*) continue ;; esac
        n=$((n + 1))
        [ "$n" -gt 1 ] || echo "queue:"
        started=$(field "$t" started)
        echo "  $n. $(field "$t" session | sed 's/^$/-/') waiting $(($(date +%s) - ${started:-0}))s: $(field "$t" cmd)"
    done
    for d in "$lock.reap" "$BASE/$1".[2-9].lock.reap; do
        if [ -d "$d" ]; then
            echo "reap guard present$(guard_stale "$d" && echo " (stale)")"
        fi
    done
}

cmd_break() {
    check_name "$1"
    local lock="$BASE/$1.lock" d t pid
    slot_dirs "$1"
    [ -d "$lock" ] || echo "zen-lock: $1 is not held"
    for d in ${SLOT_DIRS[@]+"${SLOT_DIRS[@]}"}; do
        echo "zen-lock: breaking $1$(slot_label "$d" "$1") held by: $(describe "$d")"
        pid=$(owner_field "$d" pid)
        if [ -n "$pid" ]; then
            for t in "$BASE/$1.queue"/[0-9]*; do
                [ "${t##*.}" = "$pid" ] && rm -f "${t:?}"
            done
        fi
        rm -rf "${d:?}"
    done
    for d in "$lock.reap" "$BASE/$1".[2-9].lock.reap; do
        [ ! -d "$d" ] || rm -rf "${d:?}"
    done
}

cmd_run() {
    local name=$1 wait=$DEFAULT_WAIT
    shift
    while [ $# -gt 0 ]; do
        case "$1" in
            --wait)
                [ $# -ge 2 ] || usage
                wait=$2
                shift 2
                ;;
            --) shift; break ;;
            *) usage ;;
        esac
    done
    [ $# -gt 0 ] || usage
    case "$wait" in "" | *[!0-9]*) usage ;; esac
    check_name "$name"
    SLOTS=${ZEN_LOCK_SLOTS:-}
    if [ -z "$SLOTS" ]; then
        if [ "$name" = core-heavy ]; then SLOTS=2; else SLOTS=1; fi
    fi
    case "$SLOTS" in
        [1-9]) ;;
        *)
            echo "zen-lock: ZEN_LOCK_SLOTS wants 1 to 9, got '$SLOTS'" >&2
            exit 2
            ;;
    esac
    # Without the flock, two waiters could let one repo in twice.
    command -v perl >/dev/null 2>&1 || SLOTS=1

    mkdir -p "$BASE/lock-logs"
    NAME=$name
    CMDLINE=$*
    local last="" holder
    QUEUE="$BASE/$name.queue"
    REPO_VAR="ZEN_LOCK_REPO_${name//[.-]/_}"
    # One slot means every run is exclusive, which needs no repo.
    [ "$SLOTS" = 1 ] || REPO=$(repo_id)
    trap release EXIT
    trap 'on_signal INT 130' INT
    trap 'on_signal TERM 143' TERM
    trap 'on_signal HUP 129' HUP
    enqueue
    SECONDS=0
    until try_acquire; do
        holder=$(holders_line)
        if [ "$holder" != "$last" ]; then
            echo "zen-lock: waiting for $name, held by: $holder" >&2
            last=$holder
        fi
        if [ "$SECONDS" -ge "$wait" ]; then
            echo "zen-lock: timed out after ${wait}s waiting for $name" >&2
            exit "$EX_TIMEOUT"
        fi
        sleep "$POLL"
    done

    WAITED=$SECONDS
    RAN_FROM=$SECONDS
    find "$BASE/lock-logs" -type f -name '*.log' -mtime +"$LOG_KEEP_DAYS" -delete 2>/dev/null || true
    LOG=$(mktemp "$BASE/lock-logs/$name-$(date +%Y%m%d-%H%M%S).XXXXXX") || exit 1
    mv "$LOG" "$LOG.log"
    LOG=$LOG.log

    export "$REPO_VAR=$$:$REPO"

    # Own process group, so a forwarded signal reaches the whole command tree
    # and the trap runs while the command is still going.
    local status=0
    set -m
    # macOS race: any fork under set -m can print "child setpgid" to stderr.
    { "$@" 0<&0 >"$LOG" 2>&1 & } 2>/dev/null
    CHILD=$!
    set +m
    wait "$CHILD" || status=$?
    CHILD=
    finish "$status"
    exit "$status"
}

[ $# -gt 0 ] || usage
case "$1" in
    -h | --help) usage ;;
    status) [ $# -eq 2 ] || usage; cmd_status "$2" ;;
    break) [ $# -eq 2 ] || usage; cmd_break "$2" ;;
    *) cmd_run "$@" ;;
esac
