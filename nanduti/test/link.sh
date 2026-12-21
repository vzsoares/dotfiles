#!/usr/bin/env bash
# shellcheck disable=SC2319
# nanduti/link in a temp tree with fake nanduti, agent-manager and role.py;
# nothing live changes. Run with:  bash nanduti/test/link.sh

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
TMP="$(cd "$(mktemp -d)" && pwd -P)"
FAILS=0
trap 'rm -rf "$TMP"' EXIT

ok() { echo "ok   $1"; }
bad() { echo "FAIL $1"; FAILS=$((FAILS + 1)); }
check() { if [ "$2" = 0 ]; then ok "$1"; else bad "$1"; fi; }

mkdir -p "$TMP/repo/nanduti" "$TMP/repo/scripts" "$TMP/repo/agent-manager" \
  "$TMP/bin" "$TMP/home/.claude" "$TMP/vault/config"
cp "$HERE/../link" "$HERE/../config.json" "$TMP/repo/nanduti/"
echo '{"version": 1}' >"$TMP/repo/agent-manager/config.json"
printf '{"vault": "%s"}\n' "$TMP/vault" >"$TMP/home/.claude/second-brain.json"
# shellcheck disable=SC2016 # the vault file stores a literal $HOME
echo '{"version": 1, "groups": [{"name": "g", "path": "$HOME/x"}]}' \
  >"$TMP/vault/config/agent-manager-groups.json"
for f in nanduti agent-manager scripts/role.py; do
  dest="$TMP/bin/$(basename "$f")"
  [ "$f" = scripts/role.py ] && dest="$TMP/repo/scripts/role.py"
  cat >"$dest" <<FAKE
#!/usr/bin/env bash
echo "$(basename "$f") \$* \$(cat 2>/dev/null)" >>"$TMP/log"
FAKE
  chmod +x "$dest"
done
cat >"$TMP/repo/agent-manager/sync.py" <<FAKE
import sys
with open("$TMP/log", "a") as log:
    log.write("sync.py " + " ".join(sys.argv[1:]) + "\\n")
FAKE

run() {
  : >"$TMP/log"
  env HOME="$TMP/home" PATH="$TMP/bin:/usr/bin:/bin" NANDUTI_HOME="$TMP/nh" "$@" \
    "$TMP/repo/nanduti/link" "${LINK_ARGS[@]}" >"$TMP/out" 2>&1 </dev/null
}

LINK_ARGS=()
run env -u NANDUTI_TMUX_SOCKET
rc=$?
check "refuses on agent-manager's socket" "$([ $rc = 1 ] && [ ! -s "$TMP/log" ] && grep -q 'link agent-manager to nanduti first' "$TMP/out"; echo $?)"

run env NANDUTI_TMUX_SOCKET=agentmgr
rc=$?
check "refuses an explicit agentmgr" "$([ $rc = 1 ] && [ ! -s "$TMP/log" ]; echo $?)"

LINK_ARGS=(--help)
run env NANDUTI_TMUX_SOCKET=t
rc=$?
check "--help prints usage and runs nothing" "$([ $rc = 1 ] && [ ! -s "$TMP/log" ] && grep -q usage "$TMP/out"; echo $?)"

LINK_ARGS=()
run env NANDUTI_TMUX_SOCKET=t
check "default run exits 0" "$?"
check "imports settings and launch options" "$(grep -qx 'nanduti import --settings --launch config.json ' "$TMP/log"; echo $?)"
check "imports agent-manager's prompts" "$(grep -qx 'nanduti import --presets ../agent-manager/config.json ' "$TMP/log"; echo $?)"
check "imports vault groups with \$HOME expanded" "$(grep -q "nanduti import --groups - .*\"$TMP/home/x\"" "$TMP/log"; echo $?)"
check "builds role profiles into nanduti" "$(grep -qx 'role.py build --manager nanduti ' "$TMP/log"; echo $?)"
check "does not record before alias" "$(! grep -q 'sync.py' "$TMP/log"; echo $?)"
check "leaves terminals out" "$(! grep -q -- --terminals "$TMP/log"; echo $?)"

LINK_ARGS=(--terminals)
run env NANDUTI_TMUX_SOCKET=t
check "--terminals imports them last" "$(tail -1 "$TMP/log" | grep -qx 'nanduti import --terminals config.json '; echo $?)"

ln -sf nanduti "$TMP/bin/agent-manager"
LINK_ARGS=()
run env -u NANDUTI_TMUX_SOCKET -u NANDUTI_HOME
check "after install-alias agentmgr is allowed, default home" "$?"
check "records after importing through alias" "$(tail -1 "$TMP/log" | grep -qx 'sync.py record'; echo $?)"

if [ "$FAILS" != 0 ]; then
  echo "$FAILS failed"
  exit 1
fi
echo "all passed"
