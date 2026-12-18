#!/usr/bin/env bash
# Golden output of statusline.sh for fixed input, under the host stat and
# under fake GNU-only and BSD-only stat. Run with:
#   bash .claude/skills/clawd-status/scripts/test_statusline_golden.sh [--update]
# CLAWD_IMPL=bash|rust picks the implementation (rust: bin/clawd, or CLAWD_BIN);
# unset runs bash, then rust when the binary is built.
# --update rewrites testdata/golden/*.out from the bash script.
# shellcheck disable=SC2319 # check reads the [ ] result on purpose

set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN=${CLAWD_BIN:-$HERE/../bin/clawd}
if [ -z "${CLAWD_IMPL:-}" ]; then
    rc=0
    CLAWD_IMPL=bash bash "$0" "$@" || rc=1
    if [ "${1:-}" != --update ] && [ -x "$BIN" ]; then
        CLAWD_IMPL=rust bash "$0" "$@" || rc=1
    fi
    exit $rc
fi
IMPL=$CLAWD_IMPL
if [ "$IMPL" = rust ] && [ ! -x "$BIN" ]; then
    echo "no binary at $BIN (run ./link-bin)" >&2
    exit 1
fi
statusline() { if [ "$IMPL" = rust ]; then "$BIN" statusline; else bash "$HERE/statusline.sh"; fi; }
GOLDEN="$HERE/testdata/golden"
UPDATE=${1:-}
TMP="$(mktemp -d)"
FAILS=0
trap 'rm -rf "$TMP"' EXIT

ok() { echo "ok   [$IMPL] $1"; }
bad() { echo "FAIL [$IMPL] $1"; FAILS=$((FAILS + 1)); }
check() { if [ "$2" = 0 ]; then ok "$1"; else bad "$1"; fi; }

# fakestat <gnu|bsd>: a stat that accepts only one flavor's mtime syntax.
fakestat() {
    mkdir -p "$TMP/$1"
    cat >"$TMP/$1/stat" <<EOF
#!/bin/sh
case "\$1 \$2" in
    "$([ "$1" = gnu ] && echo '-c %Y' || echo '-f %m')") shift 2 ;;
    *) echo "stat: illegal option" >&2; exit 1 ;;
esac
rc=0
for f; do
    if [ -e "\$f" ]; then perl -e 'print((stat \$ARGV[0])[9], "\n")' "\$f"
    else echo "stat: \$f: No such file" >&2; rc=1; fi
done
exit \$rc
EOF
    chmod +x "$TMP/$1/stat"
}
fakestat gnu
fakestat bsd

REPO="$TMP/work/proj"
mkdir -p "$REPO" "$TMP/work/plain"
git -C "$REPO" init -q -b feature/a-rather-long-branch-name
git -C "$REPO" -c user.name=t -c user.email=t@t commit -q --allow-empty -m init

# Fixed dates and identity: the detached short sha is part of a golden.
G=(-c user.name=t -c user.email=t@t)
export GIT_AUTHOR_DATE=2020-01-01T00:00:00Z GIT_COMMITTER_DATE=2020-01-01T00:00:00Z
git -C "$REPO" worktree add -q "$TMP/work/wt" -b wt-branch
mkdir -p "$TMP/work/detached" "$TMP/work/dirty"
git -C "$TMP/work/detached" init -q -b main
git -C "$TMP/work/detached" "${G[@]}" commit -q --allow-empty -m init
git -C "$TMP/work/detached" checkout -q --detach
git -C "$TMP/work/dirty" init -q -b main
echo a >"$TMP/work/dirty/f"
git -C "$TMP/work/dirty" add f
git -C "$TMP/work/dirty" "${G[@]}" commit -q -m init
echo b >>"$TMP/work/dirty/f"
unset GIT_AUTHOR_DATE GIT_COMMITTER_DATE

MODEL='"model":{"display_name":"Opus 5.5"},"context_window":{"used_percentage":37.9},"effort":{"level":"high"},"fast_mode":true'
RATE='"rate_limits":{"five_hour":{"used_percentage":12.4,"resets_at":1},"seven_day":{"used_percentage":3,"resets_at":2}}'

# run <case> <state|-> <tick> <hidden> <columns> <json>
run() {
    local name=$1 state=$2 tick=$3 hidden=$4 cols=$5 json=$6
    export HOME="$TMP/home" XDG_RUNTIME_DIR="$TMP/run" CLAWD_HIDDEN=$hidden COLUMNS=$cols
    rm -rf "$XDG_RUNTIME_DIR"
    mkdir -p "$XDG_RUNTIME_DIR/clawd-status"
    printf '%s' "$tick" >"$XDG_RUNTIME_DIR/clawd-status/s1.tick"
    rm -rf "$HOME/.claude"
    if [ "$name" = hidden-config ]; then
        mkdir -p "$HOME/.claude"
        printf '{\n  "hidden": true\n}\n' >"$HOME/.claude/clawd-status.json"
    fi
    if [ "$state" = fresh-working ]; then
        printf working >"$XDG_RUNTIME_DIR/clawd-status/s1.state"
    elif [ "$state" != - ]; then
        printf '%s' "$state" >"$XDG_RUNTIME_DIR/clawd-status/s1.state"
        # A stale working state decays to idle on every stat flavor.
        touch -t 202001010000 "$XDG_RUNTIME_DIR/clawd-status/s1.state"
    fi
    (cd "$TMP/work/plain" && printf '%s' "$json" | statusline) 2>"$TMP/err"
}

CASES=(
    "hidden-plain|-|0|1|100|{\"cwd\":\"$TMP/work/plain\",\"session_id\":\"s1\",$MODEL,$RATE}"
    "idle-repo|idle|41|0|100|{\"cwd\":\"$REPO\",\"session_id\":\"s1\",$MODEL,$RATE}"
    "waiting-repo|waiting|7|0|100|{\"cwd\":\"$REPO\",\"session_id\":\"s1\",$MODEL}"
    "stale-working|working|3|0|100|{\"cwd\":\"$REPO\",\"session_id\":\"s1\",$MODEL}"
    "narrow|idle|2|0|30|{\"cwd\":\"$REPO\",\"session_id\":\"s1\",$MODEL,$RATE}"
    "hidden-narrow|-|0|1|24|{\"cwd\":\"$REPO\",\"session_id\":\"s1\",$MODEL}"
    "trailing-slash|-|0|1|100|{\"workspace\":{\"current_dir\":\"$REPO/\"},\"session_id\":\"s1\"}"
    "root|-|0|1|100|{\"cwd\":\"/\",\"session_id\":\"s1\"}"
    "empty-input|-|0|1|100|{}"
    "worktree|idle|1|0|100|{\"cwd\":\"$TMP/work/wt\",\"session_id\":\"s1\",$MODEL}"
    "detached|idle|1|0|100|{\"cwd\":\"$TMP/work/detached\",\"session_id\":\"s1\",$MODEL}"
    "dirty|idle|1|0|100|{\"cwd\":\"$TMP/work/dirty\",\"session_id\":\"s1\",$MODEL}"
    "non-repo|idle|1|0|100|{\"cwd\":\"$TMP/work/plain\",\"session_id\":\"s1\",$MODEL}"
    "hidden-config|-|0||100|{\"cwd\":\"$REPO\",\"session_id\":\"s1\",$MODEL}"
    "hidden-env-over-config|-|0|1|100|{\"cwd\":\"$REPO\",\"session_id\":\"s1\",$MODEL}"
    "visible-env-over-config|idle|1|0|100|{\"cwd\":\"$REPO\",\"session_id\":\"s1\",$MODEL}"
)
# Every frame of every state: ticks 0..3 land on frames 1, 2, 3, 0.
for st in idle fresh-working waiting; do
    for tk in 0 1 2 3; do
        CASES+=("frame-$st-$tk|$st|$tk|0|100|{\"cwd\":\"$TMP/work/plain\",\"session_id\":\"s1\"}")
    done
done

golden() {
    local flavor=$1 spec name rest out
    for spec in "${CASES[@]}"; do
        name=${spec%%|*}
        rest=${spec#*|}
        IFS='|' read -r st tk hd cl js <<<"$rest"
        # bash reads a mtime only through GNU `stat -c`: a fresh "working"
        # state shows as idle under BSD stat, so those cases use the gnu flavor.
        if [ "$st" = fresh-working ] && [ "$IMPL" = bash ] && [ "$flavor" != gnu ]; then
            continue
        fi
        out=$(run "$name" "$st" "$tk" "$hd" "$cl" "$js"; echo x)
        out=${out%x}
        out=${out//"$TMP"/TMP}
        if [ "$UPDATE" = --update ]; then
            printf '%s' "$out" >"$GOLDEN/$name.out"
            continue
        fi
        cmp -s <(printf '%s' "$out") "$GOLDEN/$name.out" && [ ! -s "$TMP/err" ]
        check "$flavor: $name matches golden" $?
    done
}

mkdir -p "$GOLDEN"
PATH0=$PATH
golden host
if [ "$UPDATE" = --update ]; then
    PATH="$TMP/gnu:$PATH0" golden gnu
    echo "golden files updated"
    exit 0
fi
for flavor in gnu bsd; do
    PATH="$TMP/$flavor:$PATH0" golden "$flavor"

    # A fresh git cache is read, not recomputed.
    export PATH="$TMP/$flavor:$PATH0"
    run cache-warm - 0 1 100 "{\"cwd\":\"$REPO\",\"session_id\":\"s1\"}" >/dev/null
    cache=$(find "$TMP/run/clawd-status" -name 'git-*' | head -n1)
    printf 'from-cache\t\n' >"$cache"
    out=$(cd "$TMP/work/plain" && printf '%s' "{\"cwd\":\"$REPO\",\"session_id\":\"s1\"}" | statusline)
    [[ $out == *git:*from-cache* ]]
    check "$flavor: fresh git cache is reused" $?
    touch -t 202001010000 "$cache"
    out=$(cd "$TMP/work/plain" && printf '%s' "{\"cwd\":\"$REPO\",\"session_id\":\"s1\"}" | statusline)
    [[ $out == *feature/a-rather-long-branch-name* ]]
    check "$flavor: stale git cache is recomputed" $?

    # A fresh quota file is kept; a stale one is rewritten.
    q="$HOME/.cache/zen/claude-quota.json"
    mkdir -p "${q%/*}"
    echo '{"kept":true}' >"$q"
    run quota - 0 1 100 "{\"cwd\":\"$REPO\",\"session_id\":\"s1\",$RATE}" >/dev/null
    [ "$(cat "$q")" = '{"kept":true}' ]
    check "$flavor: fresh quota file is kept" $?
    touch -t 202001010000 "$q"
    run quota - 0 1 100 "{\"cwd\":\"$REPO\",\"session_id\":\"s1\",$RATE}" >/dev/null
    [ "$(jq -r .five_hour.used_percentage "$q")" = 12.4 ]
    check "$flavor: stale quota file is rewritten" $?
    rm -f "$q"
    export PATH=$PATH0
done

# A warm tick forks nothing: with an empty PATH it matches bash's output.
if [ "$IMPL" = rust ]; then
    mkdir -p "$TMP/empty"
    json="{\"cwd\":\"$REPO\",\"session_id\":\"s1\",$MODEL,$RATE}"
    export HOME="$TMP/home" XDG_RUNTIME_DIR="$TMP/run" CLAWD_HIDDEN=0 COLUMNS=100
    d="$XDG_RUNTIME_DIR/clawd-status"
    rm -rf "$XDG_RUNTIME_DIR" "$HOME/.cache"
    mkdir -p "$d"
    printf idle >"$d/s1.state"
    "$BIN" statusline <<<"$json" >/dev/null # fills the git cache and the quota file
    cache=$(find "$d" -name 'git-*' | head -n1)
    printf 5 >"$d/s1.tick"
    touch "$cache"
    want=$(printf '%s' "$json" | bash "$HERE/statusline.sh")
    printf 5 >"$d/s1.tick"
    touch "$cache"
    got=$(printf '%s' "$json" | PATH="$TMP/empty" "$BIN" statusline)
    [ -n "$got" ] && [ "$got" = "$want" ] && [[ $got == *git:* ]]
    check "warm tick with an empty PATH matches bash" $?
fi

if [ "$FAILS" != 0 ]; then
    echo "$FAILS failed"
    exit 1
fi
echo "all passed"
