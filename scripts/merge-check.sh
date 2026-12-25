#!/usr/bin/env bash
# The checks zen-merge runs for this repo: only what the changed paths need.
#
#   bash scripts/merge-check.sh <base>   paths changed since <base>, the
#                                        uncommitted and untracked ones too
#   bash scripts/merge-check.sh --all    every tracked path
#
# Every changed path runs a check or is listed as "no check". Exit 0 all green,
# 1 a part failed, 2 bad usage or base. Tests: bash scripts/test_merge_check.sh
set -euo pipefail

SELF="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/$(basename "${BASH_SOURCE[0]}")"
SLOTS=6
MERGE_WORKERS=4

# Fails only on shellcheck findings the branch adds, not on old ones in a touched file.
lint() {
  local mb=$1 old=0 bad=0 f was
  shift
  tmp="$(mktemp -d)"
  # Global: the trap runs after lint has returned.
  trap 'rm -rf "$tmp"' EXIT
  for f in "$@"; do
    : >"$tmp/base"
    # A renamed file is compared with what it was under its old name.
    was="$(git diff -M --name-status "$mb" | awk -F '\t' -v f="$f" '/^R/ && $3 == f { print $2 }')"
    if git cat-file -e "$mb:${was:-$f}" 2>/dev/null; then
      git show "$mb:${was:-$f}" | shellcheck -f gcc - >"$tmp/base" || [ $? = 1 ]
    fi
    shellcheck -f gcc - <"$f" >"$tmp/head" || [ $? = 1 ]
    sed 's/^[^:]*:[0-9]*:[0-9]*: //' "$tmp/base" | sort >"$tmp/a"
    sed 's/^[^:]*:[0-9]*:[0-9]*: //' "$tmp/head" | sort >"$tmp/b"
    comm -13 "$tmp/a" "$tmp/b" >"$tmp/new"
    if [ -s "$tmp/new" ]; then
      bad=1
      echo "$f: new findings:"
      cat "$tmp/new"
      echo "all findings of $f:"
      sed "s|^-:|$f:|" "$tmp/head"
    elif [ -s "$tmp/head" ]; then
      old=$((old + 1))
    fi
  done
  echo "$# shell files, $old with findings the base already has"
  return "$bad"
}
if [ "${1:-}" = --lint ]; then
  shift
  lint "$@"
  exit
fi

[ $# = 1 ] || { echo "usage: merge-check.sh <base> | --all" >&2; exit 2; }
ROOT="$(git rev-parse --show-toplevel)"
cd "$ROOT"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
mkdir "$TMP/s1" "$TMP/s2" "$TMP/run"
# macOS: /usr/bin/git is a shim that doubles the cost of every git call. Only git
# is exposed: its folder also holds a cc and a python3 that break other parts.
if [ "$(command -v git)" = /usr/bin/git ] && command -v xcrun >/dev/null 2>&1 &&
  real="$(xcrun -f git 2>/dev/null)"; then
  mkdir "$TMP/bin"
  ln -s "$real" "$TMP/bin/git"
  PATH="$TMP/bin:$PATH"
fi
: >"$TMP/names"
: >"$TMP/shell"
: >"$TMP/unchecked"

if [ "$1" = --all ]; then
  MB=HEAD
  git ls-files -z >"$TMP/changed"
else
  MB="$(git merge-base "$1" HEAD)" || { echo "merge-check: no merge base with '$1'" >&2; exit 2; }
  git diff --name-only --no-renames -z "$MB" >"$TMP/changed"
  git ls-files -z --others --exclude-standard >>"$TMP/changed"
fi

# add <stage> <job> <part name> <dir> <command...>: parts of one job run in turn.
add() {
  local file="$TMP/$1/$2" name=$3 dir=$4
  shift 4
  HIT=1
  if grep -qFx -- "$name" "$TMP/names"; then return 0; fi
  echo "$name" >>"$TMP/names"
  {
    printf 'part %q %q' "$name" "$dir"
    printf ' %q' "$@"
    echo
  } >>"$file"
}

slug() { printf %s "$1" | tr -c 'A-Za-z0-9_.-' '_'; }

sh_test() {
  [ -f "$1" ] || return 0
  add s1 "5-$(slug "$1")" "$1" . bash "$1"
}

py_test() {
  [ -f "$1" ] || return 0
  local order=5
  # The longest suite starts first.
  [ "$1" != scripts/test_merge.py ] || order=1
  if [ "$1" = scripts/test_merge.py ]; then
    add s1 "$order-$(slug "$1")" "$1" . uv run "$1" -n "$MERGE_WORKERS"
  elif grep -q __main__ "$1"; then
    add s1 "$order-$(slug "$1")" "$1" . uv run "$1"
  else
    add s1 "$order-$(slug "$1")" "$1" "$(dirname "$1")" uv run --with pytest --with typer \
      python -m pytest "$(basename "$1")" -q -p no:cacheprovider
  fi
}

all_py_tests() {
  local t
  for t in scripts/test_*.py scripts/lib/test_*.py agents/test/test_*.py \
    pi-box/test/test_*.py pi-box/eval/test_*.py; do
    py_test "$t"
  done
}

go_module() {
  add s1 "3-$(slug "$1")" "$1: go vet" "$1" go vet ./...
  add s1 "3-$(slug "$1")" "$1: go test" "$1" go test ./...
}

parity() {
  local i
  for i in 0 1 2 3 4 5; do
    # One thread each: the six shards already run side by side.
    add s2 "$i" "zen: parity $i/6" zen env PARITY_JOBS=1 cargo test --locked --test parity -- --shard "$i/6"
  done
}

zen_checks() {
  local t extra=()
  for t in zen/crates/*/tests/*.rs; do
    [ -f "$t" ] || continue
    t="${t##*/}"
    extra+=(--test "${t%.rs}")
  done
  add s1 0-zen "zen: fmt" zen cargo fmt --check
  add s1 0-zen "zen: clippy" zen cargo clippy --all-targets --locked -- -D warnings
  add s1 0-zen "zen: unit" zen cargo test --locked --workspace --lib --bins ${extra[@]+"${extra[@]}"}
  parity
}

# Preset and role edits.
roles() {
  add s1 5-zen-role "zen-role check" . uv run scripts/role.py check
  sh_test agent-manager/test/link.sh
  sh_test agent-manager/test/shim.sh
  py_test scripts/test_role.py
}

map_path() {
  local p=$1 base stem t
  base="${p##*/}"
  case "$p" in
    zen/*)
      zen_checks
      # Both drive the zen-inbox built from zen/.
      py_test scripts/test_prepush.py
      py_test scripts/test_release.py
      ;;
    scripts/telemetry/jobs.json | scripts/telemetry/testdata/*)
      # zen compiles these in too.
      go_module scripts/telemetry
      zen_checks
      ;;
    scripts/telemetry/*) go_module scripts/telemetry ;;
    scripts/lib/* | scripts/conftest.py) all_py_tests ;;
    scripts/test_*.py | agents/test/test_*.py | pi-box/*/test_*.py) py_test "$p" ;;
    scripts/test_*.sh | agents/test/*.sh | agent-manager/test/*.sh | nanduti/test/*.sh) sh_test "$p" ;;
    scripts/*.py)
      stem="${base%.py}"
      py_test "scripts/test_${stem//-/_}.py"
      # Tests of other scripts that run this one.
      case "$p" in
        scripts/role.py) roles ;;
        scripts/route.py) py_test scripts/test_report.py ;;
      esac
      ;;
    scripts/npmrc-unscope.sh | zsh/codeartifact.zsh) sh_test scripts/test_codeartifact.sh ;;
    scripts/*.sh)
      stem="${base%.sh}"
      sh_test "scripts/test_${stem//-/_}.sh"
      case "$p" in
        scripts/lock.sh) py_test scripts/test_report.py ;;
        scripts/config.sh)
          sh_test scripts/test_bell.sh
          sh_test scripts/test_wrapup.sh
          py_test scripts/test_commit.py
          ;;
      esac
      ;;
    agent-manager/config.json)
      roles
      py_test scripts/test_route.py
      # The preset tests only; a full run already planned covers them.
      if ! grep -qFx scripts/test_merge.py "$TMP/names"; then
        add s1 5-presets "scripts/test_merge.py -k preset" . uv run scripts/test_merge.py -k preset
      fi
      ;;
    agent-manager/roles.json | agent-manager/roles/* | agent-manager/shim/*) roles ;;
    agent-manager/link | agent-manager/sync.py) sh_test agent-manager/test/link.sh ;;
    agents/routing.json) py_test scripts/test_route.py ;;
    agents/mcp.json | agents/opencode.json)
      sh_test agents/test/mcp-env.sh
      sh_test agents/test/link.sh
      ;;
    agents/link) sh_test agents/test/link.sh ;;
    agents/settings.json)
      sh_test agents/test/link.sh
      sh_test pi-box/test/link.sh
      ;;
    nanduti/link) sh_test nanduti/test/link.sh ;;
    nanduti/config.json)
      sh_test nanduti/test/link.sh
      py_test scripts/test_route.py
      ;;
    pi-box/link | pi-box/bin/*) sh_test pi-box/test/link.sh ;;
    pi-box/agent/*)
      sh_test pi-box/test/link.sh
      sh_test pi-box/test/wrapper.sh
      ;;
    pi-box/doctor/*) sh_test pi-box/test/wrapper.sh ;;
    pi-box/wrapper) sh_test pi-box/test/wrapper.sh ;;
    pi-box/test/link.sh | pi-box/test/wrapper.sh) sh_test "$p" ;;
    pi-box/spend.py | pi-box/contract.py) py_test pi-box/test/test_spend.py ;;
    pi-box/eval/*) py_test pi-box/eval/test_eval.py ;;
    zen-relay/* | launchd/zen-relay.plist)
      add s1 5-zen-relay "zen-relay: bun test" . bun test ./zen-relay/
      ;;
    launchd/*) py_test scripts/test_report.py ;;
    git/*)
      py_test scripts/test_prepush.py
      # zen-night pins the text of the pre-push agent check.
      py_test scripts/test_night.py
      ;;
    link-bin | link-bin.pinned) sh_test scripts/test_link_bin.sh ;;
    .claude/skills/pi/*) py_test agents/test/test_pi_refresh.py ;;
    .claude/skills/zen-flow/human-part.md) py_test scripts/test_human_part.py ;;
    .claude/skills/clawd-status/rs/*) ;;
    .claude/skills/clawd-status/*)
      for t in .claude/skills/clawd-status/scripts/test_*.sh; do sh_test "$t"; done
      ;;
  esac
}

SHEBANG='^#!.*[ /](ba)?sh( |$)'
# Full test_merge first, so the preset rule above sees it. merge.py loads or runs
# the other scripts listed.
if grep -qzE '^scripts/((test_)?merge\.py|gate\.py|first_use\.py|lock\.sh|lib/|conftest\.py)' \
  "$TMP/changed"; then
  py_test scripts/test_merge.py
fi

while IFS= read -r -d '' path; do
  HIT=0
  map_path "$path"
  if [ -f "$path" ] && [ ! -L "$path" ]; then
    first="$(head -n 1 "$path" 2>/dev/null | tr -d '\0')" || first=""
    if [[ "$first" =~ $SHEBANG ]] || { [[ "$path" = *.sh ]] && [[ "$first" != '#!'* ]]; }; then
      printf '%s\0' "$path" >>"$TMP/shell"
      [ "$HIT" = 1 ] || echo "no test, shellcheck only: $path" >>"$TMP/unchecked"
      HIT=1
    fi
  fi
  [ "$HIT" = 1 ] || echo "no check: $path" >>"$TMP/unchecked"
done <"$TMP/changed"

if [ -s "$TMP/shell" ]; then
  files=()
  while IFS= read -r -d '' path; do files+=("$path"); done <"$TMP/shell"
  add s1 2-shellcheck shellcheck . bash "$SELF" --lint "$MB" "${files[@]}"
fi

sort -u "$TMP/unchecked"
if [ ! -s "$TMP/names" ]; then
  [ -s "$TMP/changed" ] && echo "merge-check: nothing to run for these paths" ||
    echo "merge-check: nothing changed against $1"
  exit 0
fi

cat >"$TMP/runner" <<'RUNNER'
root=$1 run=$2 job=$3
part() {
  local name=$1 dir=$2 n start code result
  shift 2
  n="$(printf %s "$name" | tr -c 'A-Za-z0-9_.-' '_')"
  start=$SECONDS
  (cd "$root/$dir" && "$@") >"$run/$n.out" 2>&1 </dev/null
  code=$?
  echo "$code" >"$run/$n.code"
  result=ok
  [ "$code" = 0 ] || result="FAIL (exit $code)"
  printf '%4ss  %s  %s\n' "$((SECONDS - start))" "$name" "$result" | tee "$run/$n.line"
}
. "$job"
RUNNER

# The workers of test_merge count against the slots.
slots=$SLOTS
! grep -qFx scripts/test_merge.py "$TMP/names" || slots=$((SLOTS - MERGE_WORKERS + 1))
start=$SECONDS
for stage in s1 s2; do
  jobs=("$TMP/$stage"/*)
  [ -f "${jobs[0]}" ] || continue
  # A missing result counts as a failure below, so xargs' own status is not used.
  printf '%s\n' "${jobs[@]}" | xargs -n 1 -P "$slots" bash "$TMP/runner" "$ROOT" "$TMP/run" || true
  slots=$SLOTS
done

failed=()
while IFS= read -r name; do
  n="$(slug "$name")"
  [ "$(cat "$TMP/run/$n.code" 2>/dev/null)" = 0 ] && continue
  failed+=("$name")
  echo
  echo "--- FAIL $name"
  cat "$TMP/run/$n.out" 2>/dev/null || echo "(it never ran)"
done <"$TMP/names"
echo
total="$(wc -l <"$TMP/names" | tr -d ' ')"
if [ ${#failed[@]} = 0 ]; then
  echo "merge-check: $total parts ok in $((SECONDS - start))s"
  exit 0
fi
cat "$TMP"/run/*.line 2>/dev/null | grep -F FAIL || true
echo "merge-check: ${#failed[@]} of $total parts FAILED in $((SECONDS - start))s:"
printf '  %s\n' "${failed[@]}"
exit 1
