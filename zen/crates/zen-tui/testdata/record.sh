#!/usr/bin/env bash
# Records frames/*.ansi from the Go panel, which stays untouched: the recorder
# is overlaid onto its package.
set -e

DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
INBOX="$(cd "$DIR/../../../../inbox" && pwd)"
overlay="$(mktemp)"
trap 'rm -f "$overlay"' EXIT
printf '{"Replace": {"%s": "%s"}}' "$INBOX/internal/tui/zz_record_test.go" "$DIR/record_test.go" >"$overlay"
cd "$INBOX"
TZ=UTC ZEN_FRAMES="$DIR" ZEN_INBOX_NOW=2026-12-01T12:00:00Z \
    go test -count=1 -overlay "$overlay" -run TestRecordFrames ./internal/tui
