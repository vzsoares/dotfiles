#!/usr/bin/env bash
# Golden output of statusline.sh for fixed input, under the host stat and
# under fake GNU-only and BSD-only stat. Run with:
#   bash .claude/skills/clawd-status/scripts/test_statusline_golden.sh [--update]
# --update rewrites testdata/golden/*.out from the current script.
# shellcheck disable=SC2319 # check reads the [ ] result on purpose

set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
GOLDEN="$HERE/testdata/golden"
UPDATE=${1:-}
TMP="$(mktemp -d)"
FAILS=0
trap 'rm -rf "$TMP"' EXIT

ok() { echo "ok   $1"; }
bad() { echo "FAIL $1"; FAILS=$((FAILS + 1)); }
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

MODEL='"model":{"display_name":"Opus 5.5"},"context_window":{"used_percentage":37.9},"effort":{"level":"high"},"fast_mode":true'
RATE='"rate_limits":{"five_hour":{"used_percentage":12.4,"resets_at":1},"seven_day":{"used_percentage":3,"resets_at":2}}'

# run <case> <state|-> <tick> <hidden> <columns> <json>
run() {
    local name=$1 state=$2 tick=$3 hidden=$4 cols=$5 json=$6
    export HOME="$TMP/home" XDG_RUNTIME_DIR="$TMP/run" CLAWD_HIDDEN=$hidden COLUMNS=$cols
    rm -rf "$XDG_RUNTIME_DIR"
    mkdir -p "$XDG_RUNTIME_DIR/clawd-status"
    printf '%s' "$tick" >"$XDG_RUNTIME_DIR/clawd-status/s1.tick"
    if [ "$state" != - ]; then
        printf '%s' "$state" >"$XDG_RUNTIME_DIR/clawd-status/s1.state"
        # A stale working state decays to idle on every stat flavor.
        touch -t 202001010000 "$XDG_RUNTIME_DIR/clawd-status/s1.state"
    fi
    (cd "$TMP/work/plain" && printf '%s' "$json" | bash "$HERE/statusline.sh") 2>"$TMP/err"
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
)

golden() {
    local flavor=$1 spec name rest out
    for spec in "${CASES[@]}"; do
        name=${spec%%|*}
        rest=${spec#*|}
        IFS='|' read -r st tk hd cl js <<<"$rest"
        out=$(run "$name" "$st" "$tk" "$hd" "$cl" "$js"; echo x)
        out=${out%x}
        out=${out//"$TMP"/TMP}
        if [ "$UPDATE" = --update ] && [ "$flavor" = host ]; then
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
    out=$(cd "$TMP/work/plain" && printf '%s' "{\"cwd\":\"$REPO\",\"session_id\":\"s1\"}" | bash "$HERE/statusline.sh")
    [[ $out == *git:*from-cache* ]]
    check "$flavor: fresh git cache is reused" $?
    touch -t 202001010000 "$cache"
    out=$(cd "$TMP/work/plain" && printf '%s' "{\"cwd\":\"$REPO\",\"session_id\":\"s1\"}" | bash "$HERE/statusline.sh")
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

if [ "$FAILS" != 0 ]; then
    echo "$FAILS failed"
    exit 1
fi
echo "all passed"
