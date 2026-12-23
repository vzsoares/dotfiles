#!/usr/bin/env bash
# Tests for scripts/merge-check.sh. Run with:  bash scripts/test_merge_check.sh
# A temp repo of stub files; uv, go and cargo are fakes, shellcheck is real.
# shellcheck disable=SC2016,SC2181,SC2319 # literal stub bodies; check reads $? on purpose

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
TMP="$(cd "$(mktemp -d)" && pwd -P)"
FAILS=0
trap 'rm -rf "$TMP"' EXIT

ok() { echo "ok   $1"; }
bad() {
  echo "FAIL $1"
  sed 's/^/     /' "$TMP/out"
  FAILS=$((FAILS + 1))
}
check() { if [ "$2" = 0 ]; then ok "$1"; else bad "$1"; fi; }

mkdir "$TMP/bin"
cat >"$TMP/bin/uv" <<'FAKE'
#!/usr/bin/env bash
echo "uv $*" >>"$FAKE_LOG"
case "$*" in
  *"${FAKE_RED:-never}"*) echo "boom from uv"; exit 1 ;;
  *"${FAKE_KILL:-never}"*) kill -9 "$PPID" ;;
esac
FAKE
for tool in go cargo; do
  printf '#!/bin/sh\necho "%s $*" >>"$FAKE_LOG"\n' "$tool" >"$TMP/bin/$tool"
done
chmod +x "$TMP"/bin/*

export PATH="$TMP/bin:$PATH" FAKE_LOG="$TMP/log" GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t

REPO="$TMP/repo"
file() {
  mkdir -p "$(dirname "$REPO/$1")"
  printf '%s\n' "${2:-x}" >"$REPO/$1"
}
git init -q -b dev "$REPO"
for t in merge gate role route report release prepush first_use commit; do
  file "scripts/test_$t.py" 'if __name__ == "__main__": pass'
done
file scripts/test_bench.py
file scripts/lib/test_sessions.py '__main__'
for t in scripts/test_link_bin.sh scripts/test_lock.sh scripts/test_resume_watch.sh \
  scripts/test_codeartifact.sh scripts/test_bell.sh scripts/test_wrapup.sh pi-box/test/wrapper.sh agent-manager/test/link.sh agent-manager/test/shim.sh \
  agents/test/link.sh agents/test/mcp-env.sh nanduti/test/link.sh pi-box/test/link.sh; do
  file "$t" "#!/usr/bin/env bash
echo \"$t\" >>\"\$FAKE_LOG\""
done
file inbox/go.mod
file agents/test/test_pi_refresh.py
for t in scripts/lock.sh scripts/config.sh scripts/resume-watch.sh scripts/npmrc-unscope.sh aerospace/link.sh \
  pi-box/doctor/doctor.sh; do
  file "$t" '#!/usr/bin/env bash'
done
file zen/crates/zen/tests/env_ssm.rs
# A finding the base already has.
file old.sh '#!/bin/sh
echo $1'
git -C "$REPO" add -A
git -C "$REPO" commit -q -m base
git -C "$REPO" tag start

# run <path>...: change the paths on a fresh tree and run the checks.
run() {
  git -C "$REPO" reset -q --hard start
  git -C "$REPO" clean -qfd
  : >"$FAKE_LOG"
  local p
  for p in "$@"; do
    mkdir -p "$(dirname "$REPO/$p")"
    echo "# changed" >>"$REPO/$p"
  done
  (cd "$REPO" && bash "$HERE/merge-check.sh" start) >"$TMP/out" 2>&1
}
# The part names that ran, sorted, joined with "|".
parts() { sed -n 's/^ *[0-9]*s  \(.*\)  ok$/\1/p' "$TMP/out" | sort | paste -sd '|' -; }
maps() { # path, expected parts
  run "$1"
  local code=$? got
  got="$(parts)"
  [ "$code" = 0 ] && [ "$got" = "$2" ]
  check "$1 -> ${2:-nothing}" $?
}
has() { grep -qF -- "$1" "$TMP/out"; }

maps scripts/gate.py "scripts/test_gate.py|scripts/test_merge.py"
maps scripts/test_gate.py "scripts/test_gate.py"
maps scripts/first_use.py "scripts/test_first_use.py|scripts/test_merge.py"
maps scripts/bench.py "scripts/test_bench.py"
grep -q "python -m pytest test_bench.py" "$FAKE_LOG"
check "a test with no __main__ runs under pytest" $?
maps scripts/merge.py "scripts/test_merge.py"
maps scripts/lock.sh "scripts/test_lock.sh|scripts/test_merge.py|scripts/test_report.py|shellcheck"
maps scripts/config.sh \
  "scripts/test_bell.sh|scripts/test_commit.py|scripts/test_wrapup.sh|shellcheck"
maps scripts/route.py "scripts/test_report.py|scripts/test_route.py"
maps scripts/resume-watch.sh "scripts/test_resume_watch.sh|shellcheck"
maps scripts/npmrc-unscope.sh "scripts/test_codeartifact.sh|shellcheck"
maps zsh/codeartifact.zsh "scripts/test_codeartifact.sh"
maps link-bin "scripts/test_link_bin.sh"
maps git/hooks/pre-push "scripts/test_prepush.py"
maps agents/routing.json "scripts/test_route.py"
maps agents/mcp.json "agents/test/link.sh|agents/test/mcp-env.sh"
maps nanduti/config.json "nanduti/test/link.sh|scripts/test_route.py"
maps agents/settings.json "agents/test/link.sh|pi-box/test/link.sh"
maps pi-box/agent/mcp.json "pi-box/test/link.sh|pi-box/test/wrapper.sh"
maps pi-box/bin/abb-mcp "pi-box/test/link.sh"
maps pi-box/doctor/doctor.sh "pi-box/test/wrapper.sh|shellcheck"
maps .claude/skills/pi/references/SOURCES.json "agents/test/test_pi_refresh.py"
roles="agent-manager/test/link.sh|agent-manager/test/shim.sh|scripts/test_role.py"
maps agent-manager/roles.json "$roles|zen-role check"
maps agent-manager/config.json \
  "agent-manager/test/link.sh|agent-manager/test/shim.sh|scripts/test_merge.py -k preset|scripts/test_role.py|scripts/test_route.py|zen-role check"

run agent-manager/config.json scripts/merge.py
has "  scripts/test_merge.py  ok" && ! has "-k preset"
check "a full test_merge replaces the preset run" $?

all="scripts/test_*.py scripts/lib/test_*.py agents/test/test_*.py"
run scripts/lib/sessions.py
[ "$(parts)" = "$(cd "$REPO" && for t in $all; do echo "$t"; done | sort | paste -sd '|' -)" ]
check "scripts/lib runs every Python test" $?

shards="zen: parity 0/6|zen: parity 1/6|zen: parity 2/6|zen: parity 3/6|zen: parity 4/6|zen: parity 5/6"
maps zen/crates/a/src/lib.rs "zen: clippy|zen: fmt|$shards|zen: unit"
grep -q -- "--lib --bins --test env_ssm$" "$FAKE_LOG"
check "zen unit takes the integration tests, not parity" $?
maps inbox/main.go \
  "inbox: go test|inbox: go vet|scripts/test_link_bin.sh|scripts/test_prepush.py|scripts/test_release.py|$shards"
maps scripts/telemetry/db.go "scripts/telemetry: go test|scripts/telemetry: go vet"
maps scripts/telemetry/jobs.json \
  "scripts/telemetry: go test|scripts/telemetry: go vet|zen: clippy|zen: fmt|$shards|zen: unit"

maps docs/note.md ""
has "no check: docs/note.md" && has "nothing to run"
check "a path with no check is named" $?
maps scripts/none.py ""
has "no check: scripts/none.py"
check "a script with no test is named" $?
run aerospace/link.sh
[ $? = 0 ] && has "no test, shellcheck only: aerospace/link.sh"
check "a shell script with no test is named" $?

run
[ $? = 0 ] && has "nothing changed against start"
check "no change" $?
(cd "$REPO" && bash "$HERE/merge-check.sh" nosuchref) >"$TMP/out" 2>&1
[ $? = 2 ] && has "no merge base"
check "an unknown base is an error, not an empty run" $?

run scripts/gate.py # leave a change
git -C "$REPO" add -A && git -C "$REPO" commit -q -m c
(cd "$REPO" && bash "$HERE/merge-check.sh" start) >"$TMP/out" 2>&1
has "scripts/test_gate.py  ok"
check "a committed change is seen" $?
git -C "$REPO" rm -q scripts/test_lock.sh && git -C "$REPO" commit -q -m rm
(cd "$REPO" && bash "$HERE/merge-check.sh" HEAD~1) >"$TMP/out" 2>&1
has "no check: scripts/test_lock.sh"
check "a deleted test is named" $?

FAKE_RED=test_gate run scripts/gate.py scripts/route.py
[ $? = 1 ] && has "boom from uv" && has "1 of 4 parts FAILED" &&
  [ "$(tail -n 1 "$TMP/out")" = "  scripts/test_gate.py" ] && has "scripts/test_route.py  ok"
check "a failing test exits 1, shows its output, and stays last" $?

FAKE_KILL=test_gate run scripts/gate.py
[ $? = 1 ] && has "FAILED" && has "--- FAIL scripts/test_gate.py"
check "a part that dies without a result is a failure" $?

run old.sh
[ $? = 0 ] && has "shellcheck  ok"
check "an old shellcheck finding does not fail" $?
git -C "$REPO" reset -q --hard start
printf 'echo $2 $(ls)\n' >>"$REPO/old.sh"
(cd "$REPO" && bash "$HERE/merge-check.sh" start) >"$TMP/out" 2>&1
[ $? = 1 ] && has "old.sh: new findings:" && has "SC2046"
check "a new shellcheck finding fails" $?
git -C "$REPO" reset -q --hard start
printf '#!/bin/sh\necho $1\n' >"$REPO/new.sh"
(cd "$REPO" && bash "$HERE/merge-check.sh" start) >"$TMP/out" 2>&1
[ $? = 1 ] && has "new.sh: new findings:"
check "a finding in an untracked new script fails" $?

git -C "$REPO" reset -q --hard start && git -C "$REPO" clean -qfd
git -C "$REPO" mv old.sh moved.sh
(cd "$REPO" && bash "$HERE/merge-check.sh" start) >"$TMP/out" 2>&1
[ $? = 0 ] && has "shellcheck  ok"
check "a renamed file keeps its old findings" $?

git -C "$REPO" reset -q --hard start && git -C "$REPO" clean -qfd
(cd "$REPO" && bash "$HERE/merge-check.sh" --all) >"$TMP/out" 2>&1
[ $? = 0 ] && has "scripts/test_merge.py  ok" && has "zen: parity 5/6  ok" && has "shellcheck  ok"
check "--all runs every part" $?

if [ "$FAILS" -gt 0 ]; then
  echo "$FAILS failed"
  exit 1
fi
echo "all passed"
