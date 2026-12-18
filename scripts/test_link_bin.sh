#!/usr/bin/env bash
# Tests for link-bin's zen entries: build, link, stale check, ZEN_RUST=0
# rollback and the no-cargo fallback. Runs on a copy of link-bin with fake
# sources and a fake cargo. Run with:  bash scripts/test_link_bin.sh
# shellcheck disable=SC2015 # ok() never fails, so A && ok || bad is if-then-else

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
TMP="$(mktemp -d)"
FAILS=0
trap 'rm -rf "$TMP"' EXIT

REPO="$TMP/repo"
mkdir -p "$REPO" "$TMP/home" "$TMP/stubs" "$REPO/zen/crates" "$REPO/mermaid/node_modules"
cp "$HERE/../link-bin" "$REPO/link-bin"
sed -n 's/^ *"[^:"]*:\(zen:\)\{0,1\}\([^"]*\)"$/\2/p' "$REPO/link-bin" | while read -r src; do
	[ "$src" = zen ] && continue
	mkdir -p "$REPO/$(dirname "$src")"
	printf '#!/bin/sh\n' >"$REPO/$src"
done
touch "$REPO/zen/Cargo.toml"

cat >"$TMP/stubs/cargo" <<'STUB'
#!/bin/bash
for a in "$@"; do case "$a" in */Cargo.toml) m=$a ;; esac; done
d="$(dirname "$m")/target/release"
mkdir -p "$d"
case "$m" in */zen/Cargo.toml) n=zen ;; *) n=clawd ;; esac
printf '#!/bin/sh\n' >"$d/$n" && chmod +x "$d/$n"
STUB
chmod +x "$TMP/stubs/cargo"

export HOME="$TMP/home" XDG_CACHE_HOME="$TMP/home/.cache"
ZEN="$XDG_CACHE_HOME/zen/bin/zen"
WITH_CARGO="$TMP/stubs:/usr/bin:/bin"
NO_CARGO="/usr/bin:/bin"

ok() { echo "ok   $1"; }
bad() { echo "FAIL $1"; FAILS=$((FAILS + 1)); }
target() { readlink "$HOME/.local/bin/$1"; }
check() { PATH=$1 ZEN_RUST=${2:-} "$REPO/link-bin" --check >"$TMP/out" 2>&1; }

PATH=$NO_CARGO "$REPO/link-bin" >/dev/null 2>&1
[ "$(target zen-config)" = "$REPO/scripts/config.sh" ] && ok "no cargo: old script linked" || bad "no cargo: $(target zen-config)"
if check "$NO_CARGO"; then bad "no cargo: --check passed"; else grep -q "zen not built" "$TMP/out" && ok "no cargo: --check reports zen not built" || bad "no cargo: $(cat "$TMP/out")"; fi

PATH=$WITH_CARGO "$REPO/link-bin" >/dev/null 2>&1
[ -x "$ZEN" ] && ok "zen installed" || bad "zen not installed"
[ "$(target zen-bell)" = "$ZEN" ] && ok "zen-bell -> zen" || bad "zen-bell -> $(target zen-bell)"
[ "$(target zen-commit)" = "$REPO/scripts/commit.py" ] && ok "unported tool untouched" || bad "zen-commit -> $(target zen-commit)"
check "$WITH_CARGO" && ok "--check clean" || bad "--check: $(cat "$TMP/out")"

sleep 1
touch "$REPO/zen/crates/new.rs"
if check "$WITH_CARGO"; then bad "stale: --check passed"; else grep -q "zen stale" "$TMP/out" && ok "stale source reported" || bad "stale: $(cat "$TMP/out")"; fi

PATH=$WITH_CARGO ZEN_RUST=0 "$REPO/link-bin" >/dev/null 2>&1
[ "$(target zen-hash)" = "$REPO/scripts/hash.sh" ] && ok "ZEN_RUST=0: old script linked" || bad "ZEN_RUST=0: $(target zen-hash)"
check "$WITH_CARGO" 0 && ok "ZEN_RUST=0: --check clean" || bad "ZEN_RUST=0 --check: $(cat "$TMP/out")"
if check "$WITH_CARGO"; then bad "rolled back but --check without ZEN_RUST=0 passed"; else grep -q "wrong target" "$TMP/out" && ok "rollback visible to a plain --check" || bad "plain --check: $(cat "$TMP/out")"; fi

G=(git -c user.name=t -c user.email=t@t)
"${G[@]}" -C "$REPO" init -q && "${G[@]}" -C "$REPO" commit -q --allow-empty -m i && "${G[@]}" -C "$REPO" worktree add -q "$TMP/wt" 2>/dev/null
(cd "$REPO" && find . -path ./.git -prune -o -type f -print | while read -r f; do mkdir -p "$TMP/wt/$(dirname "$f")" && cp "$f" "$TMP/wt/$f"; done)
rm -rf "$TMP/wt/zen/target" "$XDG_CACHE_HOME/zen"
PATH=$WITH_CARGO XDG_CACHE_HOME="$TMP/wtcache" "$TMP/wt/link-bin" >/dev/null 2>&1
[ ! -e "$TMP/wtcache/zen/bin/zen" ] && ok "worktree: zen not installed" || bad "worktree: zen installed from a linked worktree"
[ ! -e "$TMP/wt/zen/target/release/zen" ] && ok "worktree: zen not built" || bad "worktree: zen built"

echo
if [ "$FAILS" = 0 ]; then
	echo "all passed"
else
	echo "$FAILS failed"
	exit 1
fi
