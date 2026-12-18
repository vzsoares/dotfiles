#!/usr/bin/env bash
# State hook, concurrency and the bash fallback. Run with:
#   bash .claude/skills/clawd-status/scripts/test_state.sh
# CLAWD_IMPL=bash|rust picks the implementation; unset runs bash, then rust
# when bin/clawd is built. Uses a temp HOME and XDG_RUNTIME_DIR.
# shellcheck disable=SC2319 # check reads the [ ] result on purpose

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/.." && pwd)"
BIN=${CLAWD_BIN:-$ROOT/bin/clawd}
if [ -z "${CLAWD_IMPL:-}" ]; then
    rc=0
    CLAWD_IMPL=bash bash "$0" || rc=1
    [ -x "$BIN" ] && { CLAWD_IMPL=rust bash "$0" || rc=1; }
    exit $rc
fi
IMPL=$CLAWD_IMPL
TMP="$(mktemp -d)"
FAILS=0
trap 'rm -rf "$TMP"' EXIT

ok() { echo "ok   [$IMPL] $1"; }
bad() { echo "FAIL [$IMPL] $1"; FAILS=$((FAILS + 1)); }
check() { if [ "$2" = 0 ]; then ok "$1"; else bad "$1"; fi; }

hook() { if [ "$IMPL" = rust ]; then "$BIN" state "$1"; else bash "$HERE/state-hook.sh" "$1"; fi; }
statusline() { if [ "$IMPL" = rust ]; then "$BIN" statusline; else bash "$HERE/statusline.sh"; fi; }

export HOME="$TMP/home" XDG_RUNTIME_DIR="$TMP/run" CLAWD_HIDDEN=0 COLUMNS=100
D="$XDG_RUNTIME_DIR/clawd-status"
mkdir -p "$HOME"

# --- state hook ------------------------------------------------------------

out=$(printf '{"session_id":"abc","x":1}' | hook working 2>&1)
rc=$?
[ "$rc" = 0 ] && [ -z "$out" ] && [ "$(cat "$D/abc.state")" = working ]
check "hook writes <session>.state, prints nothing, exits 0" $?

printf '{{{ not json' | hook waiting
[ "$(cat "$D/default.state")" = waiting ]
check "malformed JSON writes default.state" $?

printf '{"other":1}' | hook idle
[ "$(cat "$D/default.state")" = idle ]
check "missing session_id writes default.state" $?

hook working </dev/null
[ "$(cat "$D/default.state")" = working ]
check "empty stdin writes default.state" $?

printf '{"a":\n"b","session_id"  :\n  "spaced id"}' | hook working
[ "$(cat "$D/spaced id.state")" = working ]
check "whitespace around the key and value is accepted" $?

{ head -c 1000000 /dev/zero | tr '\0' 'x'; printf ',"session_id":"late"}'; } | hook idle
[ "$(cat "$D/late.state")" = idle ]
check "a 1 MB payload still finds session_id" $?

printf '{"session_id":""}' | hook working
[ "$(cat "$D/default.state")" = working ]
check "an empty session_id falls back to default" $?

[ -z "$(find "$D" -name '*.tmp')" ]
check "no temp file left behind" $?

# A path that cannot be a directory: nothing to write, still silent and 0.
touch "$TMP/file"
out=$(printf '{"session_id":"abc"}' | XDG_RUNTIME_DIR="$TMP/file" hook working 2>&1)
rc=$?
[ "$rc" = 0 ] && [ -z "$out" ]
check "unwritable CLAWD_DIR exits 0 with no output" $?

# --- concurrency (rust writes atomically; the bash hook truncates in place) --

if [ "$IMPL" = rust ]; then
    rm -rf "$D"
    mkdir -p "$D" "$TMP/plain"
    printf 3 >"$D/s.tick"
    printf idle >"$D/s.state"
    json='{"cwd":"'"$TMP"'/plain","session_id":"s"}'
    stop="$TMP/stop"
    : >"$TMP/bad"
    (
        while [ ! -e "$stop" ]; do
            st=$(cat "$D/s.state" 2>/dev/null)
            case "$st" in idle | working | waiting) ;; *) echo "state:$st" >>"$TMP/bad" ;; esac
            tk=$(cat "$D/s.tick" 2>/dev/null)
            [[ $tk =~ ^[0-9]+$ ]] || echo "tick:$tk" >>"$TMP/bad"
        done
    ) &
    sampler=$!
    pids=()
    for _ in 1 2 3 4 5 6 7 8; do
        (
            for _ in $(seq 25); do
                printf '%s' "$json" | "$BIN" statusline >/dev/null || echo "exit" >>"$TMP/bad"
            done
        ) &
        pids+=($!)
    done
    for i in $(seq 100); do
        s=(idle working waiting)
        printf '{"session_id":"s"}' | "$BIN" state "${s[i % 3]}"
    done
    wait "${pids[@]}"
    : >"$stop"
    wait "$sampler"
    [ ! -s "$TMP/bad" ]
    check "8 status lines vs 100 state writes: state and tick never torn" $?
fi

# --- fallback: both command strings render through bash without bin/clawd ---

P="$HOME/.claude/skills/clawd-status"
mkdir -p "$P/bin" "$P/hooks" "$HOME/.claude"
cp -R "$ROOT/lib" "$ROOT/scripts" "$P/"
cp "$ROOT/hooks/hooks.json" "$P/hooks/"
cp "$ROOT/bin/clawd-status" "$P/bin/"
echo '{}' >"$HOME/.claude/settings.json"
bash "$P/bin/clawd-status" install >/dev/null
SL=$(jq -r .statusLine.command "$HOME/.claude/settings.json")
HK=$(jq -r '.hooks.PostToolUse[0].hooks[0].command' "$P/hooks/hooks.json")
[[ $SL == *bin/clawd\"\ statusline* ]] && [[ $HK == *bin/clawd\ state* ]]
check "install and hooks.json call bin/clawd" $?

IN='{"cwd":"'"$TMP"'/plain","session_id":"fb","model":{"display_name":"M"}}'
export CLAUDE_PLUGIN_ROOT="$P"
# bash reads mtimes through GNU `stat -c %Y` only; BSD stat would show idle.
mkdir -p "$TMP/gnu"
cat >"$TMP/gnu/stat" <<'STAT'
#!/bin/sh
[ "$1 $2" = "-c %Y" ] || exit 1
shift 2
perl -e 'print((stat $ARGV[0])[9], "\n")' "$1"
STAT
chmod +x "$TMP/gnu/stat"
export PATH="$TMP/gnu:$PATH"
run_cmds() {
    rm -rf "$D"
    printf '%s' "$IN" | sh -c "$HK"
    printf '%s' "$IN" | sh -c "$SL" >"$TMP/sl.out"
    printf '%s' "$(cat "$D/fb.state")"
}
if [ -x "$BIN" ]; then cp "$BIN" "$P/bin/clawd"; fi
with=$(run_cmds)
with_out=$(sed 's/^[^ ]*  //' "$TMP/sl.out" | tail -n 3)
rm -f "$P/bin/clawd"
without=$(run_cmds)
without_out=$(sed 's/^[^ ]*  //' "$TMP/sl.out" | tail -n 3)
[ "$without" = working ] && [ -s "$TMP/sl.out" ]
check "without bin/clawd the hook and status line still run (bash)" $?
[ "$with" = "$without" ] && [ "$with_out" = "$without_out" ]
check "same state and text with and without bin/clawd" $?

if [ "$FAILS" != 0 ]; then
    echo "$FAILS failed"
    exit 1
fi
echo "all passed"
