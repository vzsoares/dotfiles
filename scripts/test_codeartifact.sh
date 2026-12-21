#!/usr/bin/env bash
# Tests for zsh/codeartifact.zsh and scripts/npmrc-unscope.sh. Run with:
#   bash scripts/test_codeartifact.sh
# aws is a stub on PATH; HOME and NPM_CONFIG_USERCONFIG are temp. No network.

# shellcheck disable=SC2016,SC2034  # check bodies are eval'd on purpose
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CLEAN="$HERE/npmrc-unscope.sh"
WRAP="$HERE/../zsh/codeartifact.zsh"
TMP="$(mktemp -d)"
FAILS=0
trap 'rm -rf "$TMP"' EXIT

mkdir "$TMP/bin"
cat >"$TMP/bin/aws" <<'STUB'
#!/usr/bin/env bash
printf '%s\n' "$*" >>"$STUB_DIR/argv"
exit "${FAKE_AWS_EXIT:-0}"
STUB
chmod +x "$TMP/bin/aws"

export STUB_DIR="$TMP/stub"
export PATH="$TMP/bin:$PATH"
export HOME="$TMP/home"
export NPM_CONFIG_USERCONFIG="$HOME/.npmrc"
unset CODEARTIFACT_NPM_NAMESPACE FAKE_AWS_EXIT

HOST="example.d.codeartifact.us-east-1.amazonaws.com"
ok() { echo "ok   $1"; }
bad() { echo "FAIL $1"; FAILS=$((FAILS + 1)); }
check() { if eval "$2"; then ok "$1"; else bad "$1"; fi; }

poison() {
	mkdir -p "$HOME" "$STUB_DIR"
	: >"$STUB_DIR/argv"
	cat >"$NPM_CONFIG_USERCONFIG" <<NPMRC
registry=https://$HOST/npm/approva-node/
@approva:registry=https://$HOST/npm/approva-node/
//$HOST/npm/approva-node/:_authToken=FAKE-TOKEN-0000
//other.d.codeartifact.us-east-1.amazonaws.com/npm/x/:_authToken=FAKE-TOKEN-0000
foo=bar
NPMRC
	chmod 600 "$NPM_CONFIG_USERCONFIG"
}
rm -rf "$HOME" "$STUB_DIR"
poison

# wrap <args...>: runs the zsh aws function; stderr to $TMP/err
wrap() { zsh -c 'source "$1"; shift; aws "$@"' _ "$WRAP" "$@" 2>"$TMP/err"; }
argv() { cat "$STUB_DIR/argv"; }
mode() { stat -f %Lp "$1" 2>/dev/null || stat -c %a "$1"; }

# --- wrapper argv ---
poison
wrap codeartifact login --tool npm --domain d
check "adds namespace" '[ "$(argv)" = "codeartifact login --tool npm --domain d --namespace @approva" ]'
check "prints notice" 'grep -q "added --namespace @approva" "$TMP/err"'

poison
wrap codeartifact login --tool npm --namespace @x
check "keeps --namespace @x" '[ "$(argv)" = "codeartifact login --tool npm --namespace @x" ]'
check "no notice for --namespace" '! grep -q "added --namespace" "$TMP/err"'
poison
wrap codeartifact login --tool=npm --namespace=@x
check "keeps --namespace=@x" '[ "$(argv)" = "codeartifact login --tool=npm --namespace=@x" ]'
check "no notice for --namespace=" '! grep -q "added --namespace" "$TMP/err"'

poison
wrap codeartifact login --tool pip --domain d
check "pip untouched" '[ "$(argv)" = "codeartifact login --tool pip --domain d" ]'
check "pip leaves npmrc" 'grep -q "^registry=" "$NPM_CONFIG_USERCONFIG"'
poison
wrap sts get-caller-identity
check "sts untouched" '[ "$(argv)" = "sts get-caller-identity" ]'

poison
wrap --profile p codeartifact login --tool npm
check "global option before codeartifact" '[ "$(argv)" = "--profile p codeartifact login --tool npm --namespace @approva" ]'

poison
CODEARTIFACT_NPM_NAMESPACE=@other wrap codeartifact login --tool npm
check "namespace override" '[ "$(argv)" = "codeartifact login --tool npm --namespace @other" ]'

for code in 0 3; do
	poison
	FAKE_AWS_EXIT=$code wrap codeartifact login --tool npm
	check "exit status $code passes through" '[ $? -eq '"$code"' ]'
done
poison
FAKE_AWS_EXIT=3 wrap sts get-caller-identity
check "exit status 3 passes through (other cmd)" '[ $? -eq 3 ]'

# --- wrapper + cleaner ---
poison
wrap codeartifact login --tool npm
check "success cleans file" '! grep -q "^registry=" "$NPM_CONFIG_USERCONFIG"'
check "success keeps scoped line" 'grep -q "^@approva:registry=" "$NPM_CONFIG_USERCONFIG"'
poison
FAKE_AWS_EXIT=3 wrap codeartifact login --tool npm
check "failed login leaves file" 'grep -q "^registry=" "$NPM_CONFIG_USERCONFIG"'
poison
wrap codeartifact login --tool npm --dry-run
check "dry-run leaves file" 'grep -q "^registry=" "$NPM_CONFIG_USERCONFIG"'

# Agent shell snapshots copy the function but not its globals.
mkdir -p "$HOME/code/personal/dotfiles"
ln -s "$HERE" "$HOME/code/personal/dotfiles/scripts"
for state in "unset _CODEARTIFACT_SCRIPTS" "_CODEARTIFACT_SCRIPTS="; do
	poison
	zsh -c 'source "$1"; eval "$2"; aws codeartifact login --tool npm' _ "$WRAP" "$state" 2>"$TMP/err"
	check "cleans after '$state'" '! grep -q "^registry=" "$NPM_CONFIG_USERCONFIG"'
done

# --- cleaner ---
poison
echo "registry=https://registry.npmjs.org/" >>"$NPM_CONFIG_USERCONFIG"
out=$("$CLEAN" 2>&1)
check "cleaner exit 0" '[ $? -eq 0 ]'
check "removes default registry" '! grep -q "^registry=https://$HOST" "$NPM_CONFIG_USERCONFIG"'
check "keeps scoped registry" 'grep -q "^@approva:registry=" "$NPM_CONFIG_USERCONFIG"'
check "keeps both tokens" '[ "$(grep -c "_authToken=FAKE-TOKEN-0000" "$NPM_CONFIG_USERCONFIG")" = 2 ]'
check "keeps foo=bar" 'grep -q "^foo=bar$" "$NPM_CONFIG_USERCONFIG"'
check "keeps npmjs registry" 'grep -q "^registry=https://registry.npmjs.org/$" "$NPM_CONFIG_USERCONFIG"'
check "mode stays 600" '[ "$(mode "$NPM_CONFIG_USERCONFIG")" = 600 ]'
check "output has no token or host" '! printf %s "$out" | grep -qE "FAKE-TOKEN|codeartifact"'
check "output names count" '[ "$out" = "npmrc-unscope: removed 1 default-registry line(s) pointing at CodeArtifact" ]'
check "no temp files left" '[ -z "$(ls -A "$HOME" | grep unscope)" ]'
before=$(cat "$NPM_CONFIG_USERCONFIG")
"$CLEAN" >/dev/null 2>&1
check "second run changes nothing" '[ "$(cat "$NPM_CONFIG_USERCONFIG")" = "$before" ]'

poison
before=$(cat "$NPM_CONFIG_USERCONFIG")
out=$("$CLEAN" --check 2>&1)
rc=$?
check "--check exits 10" '[ $rc -eq 10 ]'
check "--check never edits" '[ "$(cat "$NPM_CONFIG_USERCONFIG")" = "$before" ]'
check "--check prints the line" 'printf "%s\n" "$out" | grep -qx "registry=https://$HOST/npm/approva-node/"'
check "--check output has no token" '! printf %s "$out" | grep -q "FAKE-TOKEN"'

poison
acct=$(printf '1%.0s' {1..12})
acct_host="d-$acct.d.codeartifact.us-east-1.amazonaws.com"
cat >"$NPM_CONFIG_USERCONFIG" <<NPMRC
registry=https://FAKEUSER:FAKEPASS@$acct_host/npm/x/
registry=https://$acct_host/npm/x/:_authToken=FAKE-TOKEN-0000
NPMRC
before=$(cat "$NPM_CONFIG_USERCONFIG")
out=$("$CLEAN" --check 2>&1)
rc=$?
masked="npmrc-unscope: 2 default-registry line(s) pointing at CodeArtifact
registry=https://***@d-<acct>.d.codeartifact.us-east-1.amazonaws.com/npm/x/
registry=https://d-<acct>.d.codeartifact.us-east-1.amazonaws.com/npm/x/:_authToken=***"
check "--check masks token, userinfo and account id" '[ "$out" = "$masked" ]'
check "--check masked run exits 10" '[ $rc -eq 10 ]'
check "--check masked run never edits" '[ "$(cat "$NPM_CONFIG_USERCONFIG")" = "$before" ]'
for url in "https://u:FAKE/PASS@$HOST/" "https://u:FAKE@PASS@$HOST/" "https://$HOST/ https://u:FAKEPASS@$HOST/"; do
	echo "registry=$url" >"$NPM_CONFIG_USERCONFIG"
	out=$("$CLEAN" --check 2>&1)
	check "--check masks userinfo in '$url'" '! printf %s "$out" | grep -qE "FAKE|PASS"'
done
"$CLEAN" >/dev/null 2>&1
"$CLEAN" --check >/dev/null 2>&1
check "--check exits 0 when clean" '[ $? -eq 0 ]'

rm -f "$NPM_CONFIG_USERCONFIG"
"$CLEAN" >/dev/null 2>&1
check "missing file exits 0" '[ $? -eq 0 ]'
"$CLEAN" --bogus >/dev/null 2>&1
check "usage error exits 2" '[ $? -eq 2 ]'

poison
mkdir -p "$TMP/real"
mv "$NPM_CONFIG_USERCONFIG" "$TMP/real/npmrc"
ln -s "$TMP/real/npmrc" "$NPM_CONFIG_USERCONFIG"
"$CLEAN" >/dev/null 2>&1
check "symlink survives" '[ -L "$NPM_CONFIG_USERCONFIG" ]'
check "symlink target cleaned" '! grep -q "^registry=" "$TMP/real/npmrc"'

echo
if [ "$FAILS" -eq 0 ]; then echo "all passed"; else echo "$FAILS failed"; exit 1; fi
