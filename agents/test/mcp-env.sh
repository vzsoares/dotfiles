#!/usr/bin/env bash
# Every npx/bunx MCP server must pin the registry so a poisoned ~/.npmrc
# default cannot break it. Run with: bash agents/test/mcp-env.sh
# shellcheck disable=SC2329  # missing_* are called as missing_$f
set -e
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
AGENTS="$HERE/.."
WANT="https://registry.npmjs.org/"
FAILS=0

# Prints the names of npx/bunx servers whose env lacks the registry.
missing_mcp() {
	jq -r --arg want "$WANT" '.mcpServers | to_entries[]
		| select(.value.command == "npx" or .value.command == "bunx")
		| select(.value.env.NPM_CONFIG_REGISTRY != $want) | .key' "$AGENTS/mcp.json"
}
missing_opencode() {
	jq -r --arg want "$WANT" '.mcp.servers | to_entries[]
		| select(.value.command[0] == "npx" or .value.command[0] == "bunx")
		| select(.value.environment.NPM_CONFIG_REGISTRY != $want) | .key' "$AGENTS/opencode.json"
}

npx_count=$(jq '[.mcpServers[] | select(.command == "npx" or .command == "bunx")] | length' "$AGENTS/mcp.json")
[ "$npx_count" -gt 0 ] || { echo "FAIL mcp.json: no npx server found"; FAILS=1; }

for f in mcp opencode; do
	bad=$(missing_$f)
	if [ -n "$bad" ]; then
		echo "FAIL $f: NPM_CONFIG_REGISTRY missing on: $bad"
		FAILS=1
	else
		echo "ok   $f: npx servers pin the registry"
	fi
done
exit "$FAILS"
