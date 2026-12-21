#!/usr/bin/env bash
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
TMP="$(cd "$(mktemp -d)" && pwd -P)"
trap 'rm -rf "$TMP"' EXIT
mkdir -p "$TMP/repo/agent-manager" "$TMP/repo/scripts" "$TMP/bin"
cp "$HERE/../link" "$HERE/../sync.py" "$TMP/repo/agent-manager/"
ln -s "$(command -v python3)" "$TMP/bin/python3"
export HOME="$TMP/home" PATH="$TMP/bin:/usr/bin:/bin"
export DAEMON="$TMP/daemon"
config="$TMP/repo/agent-manager/config.json"
groups="$TMP/vault/config/agent-manager-groups.json"
stamp="$HOME/.cache/zen/am-sync.json"
link="$TMP/repo/agent-manager/link"

cat >"$TMP/bin/agent-manager" <<'FAKE'
#!/usr/bin/env python3
import json
import os
import sys
from pathlib import Path

args = sys.argv[1:]
groups = "--groups" in args
state = Path(os.environ["DAEMON"]) / ("groups.json" if groups else "config.json")
if args[0] == "export":
    print("warning: exported values are not redacted", file=sys.stderr)
    if (state.parent / (state.stem + ".fail")).exists():
        print(f"export of {state.stem} broke", file=sys.stderr)
        sys.exit(1)
    if groups:
        print(state.read_text(), end="")
    else:
        with open(args[-1], "x") as target:
            target.write(state.read_text())
elif args[0] == "import":
    incoming = json.load(sys.stdin) if groups else json.loads(Path(args[-1]).read_text())
    current = json.loads(state.read_text())
    key = "groups" if groups else "presets"
    entries = {entry["name"]: entry for entry in current[key]}
    entries.update({entry["name"]: entry for entry in incoming[key]})
    current.update(incoming)
    current[key] = list(entries.values())
    if not groups:
        current[key].sort(key=lambda entry: entry["name"])
    state.write_text(json.dumps(current, indent=2) + "\n")
else:
    sys.exit(1)
FAKE
cat >"$TMP/repo/scripts/role.py" <<'FAKE'
#!/usr/bin/env bash
[ "$*" = build ] || exit 1
touch "$DAEMON/roles-built"
FAKE
chmod +x "$TMP/bin/agent-manager" "$TMP/repo/scripts/role.py"

preset() {
  printf '{"version":1,"settings":{},"presets":[{"name":"a","instructions":"%s"}]}\n' "$1"
}

reset() {
  rm -rf "$HOME" "$DAEMON" "$TMP/vault"
  mkdir -p "$HOME/.claude" "$DAEMON" "$(dirname "$groups")"
  printf '{"vault": "%s"}\n' "$TMP/vault" >"$HOME/.claude/second-brain.json"
  preset old >"$config"
  cp "$config" "$DAEMON/config.json"
  # shellcheck disable=SC2016 # portable group path
  echo '{"version":1,"groups":[{"name":"g","path":"$HOME/x"}]}' >"$groups"
  printf '{"version":1,"groups":[{"name":"g","path":"%s/x"}]}\n' "$HOME" >"$DAEMON/groups.json"
}

run() {
  local expected=$1 rc=0
  shift
  "$link" "$@" >"$TMP/out" 2>"$TMP/err" || rc=$?
  if [ "$rc" != "$expected" ]; then
    cat "$TMP/out" "$TMP/err"
    echo "FAIL: link $* returned $rc, expected $expected" >&2
    exit 1
  fi
}

silent() { [ ! -s "$TMP/out" ] && [ ! -s "$TMP/err" ]; }
unchanged() {
  cmp "$TMP/saved-file" "$config"
  cmp "$TMP/saved-daemon" "$DAEMON/config.json"
  cmp "$TMP/saved-stamp" "$stamp"
}
snapshot() {
  cp "$config" "$TMP/saved-file"
  cp "$DAEMON/config.json" "$TMP/saved-daemon"
  cp "$stamp" "$TMP/saved-stamp"
}

reset
run 0 sync
silent
[ -s "$stamp" ]
python3 - "$stamp" "$config" "$groups" <<'PY'
import json
import sys
from pathlib import Path

stamp = json.loads(Path(sys.argv[1]).read_text())
assert set(stamp) == set(sys.argv[2:])
for entry in stamp.values():
    assert set(entry) == {"file", "daemon"}
    assert entry["file"] == entry["daemon"]
    assert len(entry["file"]) == 64
PY
echo 'ok   equal without stamp records silently'

preset app >"$DAEMON/config.json"
run 0 export
cmp "$config" "$DAEMON/config.json"
grep -q 'exported app changes' "$TMP/out"
run 0 sync
silent
echo 'ok   daemon-only exports and stamps'

preset merged >"$config"
snapshot
run 3 export
unchanged
grep -q 'file changed' "$TMP/err"
run 0 sync
grep -q 'imported agent-manager/config.json' "$TMP/out"
grep -q 'merged' "$DAEMON/config.json"
cmp "$config" "$TMP/saved-file"
run 0 sync
silent
echo 'ok   file-only change survives old export and imports on sync'

preset changed >"$config"
preset other >"$DAEMON/config.json"
snapshot
for action in sync export; do
  run 3 "$action"
  unchanged
  grep -q 'changed both' "$TMP/err"
  grep -q 'BOTH config.json and the vault groups file' "$TMP/err"
done
run 0 export --force
cmp "$config" "$DAEMON/config.json"
run 0 sync
silent
echo 'ok   both changed skips; force exports and stamps'

reset
preset different >"$config"
cp "$config" "$TMP/saved-file"
cp "$DAEMON/config.json" "$TMP/saved-daemon"
run 3 sync
cmp "$config" "$TMP/saved-file"
cmp "$DAEMON/config.json" "$TMP/saved-daemon"
grep -q 'no sync stamp' "$TMP/err"
run 3 export
grep -q 'no sync stamp' "$TMP/err"
python3 - "$stamp" "$groups" <<'PY'
import json
import sys
from pathlib import Path
assert list(json.loads(Path(sys.argv[1]).read_text())) == [sys.argv[2]]
PY
echo 'ok   missing stamp with differences skips only that entry'

reset
run 0 sync
echo '<<<<<<< conflict' >"$config"
snapshot
run 3 sync
unchanged
grep -q 'not valid JSON' "$TMP/err"
run 3 export
unchanged
echo 'ok   invalid JSON skips'

reset
run 0 sync
snapshot
touch "$DAEMON/config.fail"
run 3 export
unchanged
run 3 export --force
unchanged
# Force can export the groups entry independently, without changing its stamp.
grep -q 'export of config broke' "$TMP/err"
echo 'ok   failed export preserves original file and stamp'

reset
run 0 sync
echo '{"version":1,"settings":{},"presets":[{"name":"a","instructions":"old"},{"name":"b","instructions":"extra"}]}' >"$DAEMON/config.json"
run 0 sync
preset newer >"$config"
run 0 sync
grep -q 'extra presets in the app: b' "$TMP/out"
grep -q '"name": "b"' "$DAEMON/config.json"
snapshot
run 0 export
silent
unchanged
run 0 sync
silent
unchanged
echo 'ok   import with extra daemon preset records unequal baseline'

reset
run 0 sync
# shellcheck disable=SC2016 # portable group path
printf '%s\n' '{"version":1,"groups":[{"name":"g","path":"$HOME/new"}]}' >"$groups"
cp "$groups" "$TMP/saved-group"
run 3 export
cmp "$groups" "$TMP/saved-group"
grep -q 'file changed' "$TMP/err"
run 0 sync
grep -Fq "$HOME/new" "$DAEMON/groups.json"
# shellcheck disable=SC2016 # daemon paths must be portable when exported
grep -Fq '$HOME' "$DAEMON/groups.json" && exit 1
printf '{"version":1,"groups":[{"name":"g","path":"%s/app"}]}\n' "$HOME" >"$DAEMON/groups.json"
run 0 sync
# shellcheck disable=SC2016 # portable group path
grep -Fq '$HOME/app' "$groups"
grep -Fq "$HOME" "$groups" && exit 1
run 0 sync
silent
echo 'ok   groups HOME round trip and guarded export'

reset
run 0 sync
# shellcheck disable=SC2016 # portable group path
printf '%s\n' '{"version":1,"groups":[{"name":"g","path":"$HOME/file"}]}' >"$groups"
printf '{"version":1,"groups":[{"name":"g","path":"%s/app"}]}\n' "$HOME" >"$DAEMON/groups.json"
cp "$groups" "$TMP/saved-group"
cp "$DAEMON/groups.json" "$TMP/saved-groups-daemon"
cp "$stamp" "$TMP/saved-stamp"
run 3 sync
cmp "$groups" "$TMP/saved-group"
cmp "$DAEMON/groups.json" "$TMP/saved-groups-daemon"
cmp "$stamp" "$TMP/saved-stamp"
grep -q 'changed both' "$TMP/err"
run 3 export
cmp "$groups" "$TMP/saved-group"
run 0 export --force
# shellcheck disable=SC2016 # portable group path
grep -Fq '$HOME/app' "$groups"
run 0 sync
silent
printf '%s\n' '<<<<<<< conflict' >"$groups"
cp "$groups" "$TMP/saved-group"
cp "$stamp" "$TMP/saved-stamp"
run 3 sync
cmp "$groups" "$TMP/saved-group"
cmp "$stamp" "$TMP/saved-stamp"
grep -q 'not valid JSON' "$TMP/err"
touch "$DAEMON/groups.fail"
run 3 export --force
cmp "$groups" "$TMP/saved-group"
cmp "$stamp" "$TMP/saved-stamp"
echo 'ok   groups conflicts, invalid JSON and failed forced export preserve files'

reset
printf '%s\n' '{"version":1,"groups":[{"name":"g"},{"name":"h"}]}' >"$groups"
cp "$groups" "$TMP/saved-group"
printf '%s\n' '{"groups":[{"name":"h"},{"name":"g"}],"version":1}' >"$DAEMON/groups.json"
run 3 sync
cmp "$groups" "$TMP/saved-group"
grep -q 'no sync stamp' "$TMP/err"
echo 'ok   group order is meaningful'

reset
run 0 sync
preset changed >"$config"
printf '{"version":1,"groups":[{"name":"g","path":"%s/app"}]}\n' "$HOME" >"$DAEMON/groups.json"
cp "$config" "$TMP/saved-file"
run 3 export
cmp "$config" "$TMP/saved-file"
# shellcheck disable=SC2016 # portable group path
grep -Fq '$HOME/app' "$groups"
run 0 sync
grep -q 'changed' "$DAEMON/config.json"
echo 'ok   skip does not stop independent entry'

reset
rm "$HOME/.claude/second-brain.json"
run 0 sync
silent
preset app >"$DAEMON/config.json"
run 0 sync
cmp "$config" "$DAEMON/config.json"
echo 'ok   no vault'

reset
preset explicit >"$config"
# shellcheck disable=SC2016 # portable group path
printf '%s\n' '{"version":1,"groups":[{"name":"g","path":"$HOME/explicit"}]}' >"$groups"
run 0
[ -f "$DAEMON/roles-built" ]
grep -q 'explicit' "$DAEMON/config.json"
grep -Fq "$HOME/explicit" "$DAEMON/groups.json"
[ -s "$stamp" ]
run 0 sync
silent
echo 'ok   explicit import builds profiles and records stamp'

reset
printf '%s\n' '{"version":1,"settings":{},"presets":[{"name":"b","instructions":"2"},{"name":"a","instructions":"1"}]}' >"$config"
printf '%s\n' '{ "presets": [ {"instructions":"1","name":"a"}, {"instructions":"2","name":"b"} ], "settings":{}, "version":1 }' >"$DAEMON/config.json"
cp "$config" "$TMP/saved-file"
run 0 sync
silent
cmp "$config" "$TMP/saved-file"
run 0 export
silent
cmp "$config" "$TMP/saved-file"
echo 'ok   preset ordering and JSON whitespace are canonicalized'

reset
rm "$config" "$groups"
run 0 sync
cmp "$config" "$DAEMON/config.json"
# shellcheck disable=SC2016 # portable group path
grep -Fq '$HOME/x' "$groups"
python3 - "$config" "$groups" <<'PY'
import stat
import sys
from pathlib import Path
for path in sys.argv[1:]:
    assert stat.S_IMODE(Path(path).stat().st_mode) == 0o644
PY
run 0 sync
silent
echo 'ok   missing files exported with mode 0644'

reset
rm "$groups"
run 0
[ ! -e "$groups" ]
python3 - "$stamp" "$config" <<'PY'
import json
import sys
from pathlib import Path
assert list(json.loads(Path(sys.argv[1]).read_text())) == [sys.argv[2]]
PY
echo 'ok   import with a vault lacking a groups file succeeds'

reset
rm -rf "$TMP/vault"
run 0 sync
silent
[ ! -e "$TMP/vault" ]
echo 'ok   absent vault directory is not created'

reset
echo '{"vault": "relative/vault"}' >"$HOME/.claude/second-brain.json"
run 3 sync
grep -q 'not absolute' "$TMP/err"
[ ! -e "$TMP/repo/agent-manager/relative" ]
echo 'ok   relative vault path is refused'

reset
mkdir -p "$HOME/vault/config"
echo '{"vault": "~/vault"}' >"$HOME/.claude/second-brain.json"
echo '{"version":1,"groups":[{"name":"tilde"}]}' >"$HOME/vault/config/agent-manager-groups.json"
run 0
grep -q 'tilde' "$DAEMON/groups.json"
[ ! -e "$TMP/repo/agent-manager/~" ]
echo 'ok   tilde vault path is expanded'

reset
run 0 sync
echo '{"version":1,"groups":[{"name":"h"}]}' >"$groups"
run 0 sync
grep -q 'extra groups in the app: g' "$TMP/out"
echo 'ok   group removed from the file is named'

run 1 bogus
grep -q 'BOTH config.json and the vault groups file' "$TMP/err"
run 1 sync --force
run 1 export --unknown
echo 'ok   invalid usage'
echo 'all passed'
