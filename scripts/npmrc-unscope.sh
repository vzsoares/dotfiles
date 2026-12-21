#!/usr/bin/env bash
# Removes a default `registry=` line that points at CodeArtifact from an npmrc.
# usage: npmrc-unscope.sh [--check] [file]
# Exit: 0 clean/cleaned, 10 --check found one, 2 usage. Only --check prints file
# lines, with tokens, URL userinfo and account ids masked.
set -e

check=0
file=""
for arg in "$@"; do
	case "$arg" in
	--check) check=1 ;;
	-*)
		echo "usage: npmrc-unscope.sh [--check] [file]" >&2
		exit 2
		;;
	*)
		if [ -n "$file" ]; then
			echo "usage: npmrc-unscope.sh [--check] [file]" >&2
			exit 2
		fi
		file="$arg"
		;;
	esac
done
file="${file:-${NPM_CONFIG_USERCONFIG:-$HOME/.npmrc}}"

[ -f "$file" ] || exit 0

# Matches only the bare `registry` key, never `@scope:registry`.
match='/^[[:space:]]*registry[[:space:]]*=/ && /\.codeartifact\./ && /\.amazonaws\.com/'

count=$(awk "$match"' { n++ } END { print n + 0 }' "$file")

if [ "$count" -eq 0 ]; then
	exit 0
fi
if [ "$check" -eq 1 ]; then
	echo "npmrc-unscope: $count default-registry line(s) pointing at CodeArtifact"
	# Greedy: a password with a raw / or @ must stay inside the mask.
	awk "$match" "$file" | sed -E \
		-e 's/(_authToken[[:space:]]*=).*/\1***/' \
		-e 's#//.*@#//***@#' \
		-e 's/[0-9]{12,}/<acct>/g'
	exit 10
fi

tmp=$(mktemp "$(dirname "$file")/.npmrc-unscope.XXXXXX")
trap 'rm -f "$tmp"' EXIT
chmod 600 "$tmp"
awk "$match"' { next } { print }' "$file" >"$tmp"
cat "$tmp" >"$file"
echo "npmrc-unscope: removed $count default-registry line(s) pointing at CodeArtifact"
