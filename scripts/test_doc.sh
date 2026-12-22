#!/usr/bin/env bash
# Tests for scripts/doc.sh fetch / --url. Run with:  bash scripts/test_doc.sh
# ZEN_BIN=<zen binary> runs the same checks against `zen doc`.
# curl, uvx and qmd are stubs on PATH; the vault is a temp dir.

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DOC="$HERE/doc.sh"
TMP="$(mktemp -d)"
FAILS=0

trap 'rm -rf "$TMP"' EXIT
if [ -n "${ZEN_BIN:-}" ]; then
	ln -s "$ZEN_BIN" "$TMP/zen-doc"
	RUN=("$TMP/zen-doc")
else
	RUN=(bash "$DOC")
fi

mkdir -p "$TMP/bin" "$TMP/home/.claude" "$TMP/vault"
echo "{\"vault\": \"$TMP/vault\"}" >"$TMP/home/.claude/second-brain.json"

# curl stub: writes a body to -o, prints $STUB_CTYPE for -w, fails on STUB_FAIL.
cat >"$TMP/bin/curl" <<'STUB'
#!/usr/bin/env bash
[ -n "$STUB_FAIL" ] && exit 22
while [ "$#" -gt 0 ]; do
	case "$1" in
		-o) out="$2"; shift 2 ;;
		*) shift ;;
	esac
done
echo "<html><body>Contrato</body></html>" >"$out"
printf '%s' "$STUB_CTYPE"
STUB
cat >"$TMP/bin/uvx" <<'STUB'
#!/usr/bin/env bash
echo "# converted body"
STUB
cat >"$TMP/bin/qmd" <<'STUB'
#!/usr/bin/env bash
echo "qmd $*" >>"$STUB_LOG"
STUB
chmod +x "$TMP"/bin/*

export HOME="$TMP/home"
export PATH="$TMP/bin:$PATH"
export STUB_LOG="$TMP/qmd.log"
TODAY="$(date +%Y-%m-%d)"
NB="$TMP/vault/raw/docs/legal"

check() {
	if eval "$2"; then
		echo "ok   $1"
	else
		echo "FAIL $1"
		FAILS=$((FAILS + 1))
	fi
}

STUB_CTYPE="text/html;charset=UTF-8" "${RUN[@]}" fetch "https://example.com/terms?a=1" \
	--name amazon-terms --notebook legal >/dev/null 2>&1
check "fetch saves a dated html original" "[ -f '$NB/amazon-terms-$TODAY.html' ]"
check "fetch writes the md twin" "[ -f '$NB/amazon-terms-$TODAY.md' ]"
check "md twin records the url" \
	"grep -qx 'url: https://example.com/terms?a=1' '$NB/amazon-terms-$TODAY.md'"
check "fetch reindexes" "grep -q 'qmd embed -c valt' '$STUB_LOG'"

STUB_CTYPE="application/pdf" "${RUN[@]}" fetch "https://example.com/law.pdf" \
	--name some-law --notebook legal >/dev/null 2>&1
check "pdf content type keeps .pdf" "[ -f '$NB/some-law-$TODAY.pdf' ]"

STUB_CTYPE="image/png" "${RUN[@]}" fetch "https://example.com/x.png" \
	--name pic --notebook legal >/dev/null 2>&1
check "unsupported content type fails" "[ \$? -ne 0 ] && [ ! -e '$NB/pic-$TODAY.png' ]"

STUB_FAIL=1 "${RUN[@]}" fetch "https://example.com/gone" --name gone >/dev/null 2>&1
check "download failure exits non-zero" "[ \$? -ne 0 ]"

"${RUN[@]}" fetch "https://example.com/x" --name "Bad Name" >/dev/null 2>&1
check "slug with spaces is refused" "[ \$? -ne 0 ]"

"${RUN[@]}" fetch "https://example.com/x" >/dev/null 2>&1
check "fetch without --name is refused" "[ \$? -ne 0 ]"

echo "<p>saved</p>" >"$TMP/page.html"
"${RUN[@]}" add "$TMP/page.html" --notebook legal --url "https://example.com/p" >/dev/null 2>&1
check "add --url stamps the url" "grep -qx 'url: https://example.com/p' '$NB/page.md'"

"${RUN[@]}" add "$TMP/page.html" "$TMP/page.html" --url "https://example.com/p" >/dev/null 2>&1
check "add --url with two files is refused" "[ \$? -ne 0 ]"

"${RUN[@]}" add "$TMP/page.html" --notebook plain >/dev/null 2>&1
check "add without --url writes no url line" \
	"! grep -q '^url:' '$TMP/vault/raw/docs/plain/page.md'"

if [ "$FAILS" -ne 0 ]; then
	echo "$FAILS failed"
	exit 1
fi
echo "all passed"
