#!/usr/bin/env bash
set -e

# zen-doc — add documents (PDF, DOCX, PPTX, XLSX, HTML, EPUB, ...) to the
# second-brain vault as searchable Markdown, then refresh the qmd index.
#
#   zen-doc add <file...> [--notebook NAME] [--docling] [--url URL]
#   zen-doc fetch <url> --name SLUG [--notebook NAME] [--docling]
#   zen-doc reindex
#
# The original lands in <vault>/raw/docs/<notebook>/ with a converted
# <name>.md beside it. Vault path comes from ~/.claude/second-brain.json.

CONFIG="$HOME/.claude/second-brain.json"
COLLECTION="valt"

usage() {
    cat <<'EOF'
usage: zen-doc add <file...> [--notebook NAME] [--docling] [--url URL]
       zen-doc fetch <url> --name SLUG [--notebook NAME] [--docling]
       zen-doc reindex

  add        copy files into <vault>/raw/docs/<notebook>/, convert to .md, reindex
  fetch      download a URL as <SLUG>-<YYYY-MM-DD>.<ext>, then add it with --url
  reindex    re-scan the vault and refresh embeddings (qmd update + embed)

  -n, --notebook NAME   group sources under raw/docs/NAME (default: inbox)
  -d, --docling         convert with docling (tables, multi-column, scans);
                        default is markitdown (fast)
  -u, --url URL         record the page's address as `url:` (one file only)
  -N, --name SLUG       fetch: file name stem; today's date is appended
EOF
}

vault_path() {
    [ -f "$CONFIG" ] || { echo "zen-doc: missing $CONFIG" >&2; exit 1; }
    jq -r '.vault' "$CONFIG"
}

reindex() {
    command -v qmd &>/dev/null || { echo "zen-doc: qmd not installed (bun install -g @tobilu/qmd)" >&2; exit 1; }
    qmd update
    qmd embed -c "$COLLECTION"
}

convert() {
    local src="$1" out="$2" engine="$3" url="$4"
    case "$engine" in
        docling)
            # docling writes <stem>.md into --output; it cannot stream to stdout
            local tmp
            tmp="$(mktemp -d)"
            uvx docling "$src" --to md --output "$tmp" >&2
            cat "$tmp"/*.md
            rm -rf "$tmp"
            ;;
        *)
            uvx --from 'markitdown[all]' markitdown "$src"
            ;;
    esac > "$out.body"

    {
        echo "---"
        echo "source: $(basename "$src")"
        [ -n "$url" ] && echo "url: $url"
        echo "converter: $engine"
        echo "converted: $(date +%Y-%m-%d)"
        echo "---"
        echo
        cat "$out.body"
    } > "$out"
    rm "$out.body"
}

cmd_add() {
    local notebook="inbox" engine="markitdown" url="" files=()
    while [ "$#" -gt 0 ]; do
        case "$1" in
            -n|--notebook) notebook="$2"; shift 2 ;;
            -d|--docling) engine="docling"; shift ;;
            -u|--url) url="$2"; shift 2 ;;
            -h|--help) usage; exit 0 ;;
            *) files+=("$1"); shift ;;
        esac
    done
    [ "${#files[@]}" -gt 0 ] || { usage >&2; exit 1; }
    if [ -n "$url" ] && [ "${#files[@]}" -ne 1 ]; then
        echo "zen-doc: --url takes exactly one file" >&2; exit 1
    fi

    local dest
    dest="$(vault_path)/raw/docs/$notebook"
    mkdir -p "$dest"

    for f in "${files[@]}"; do
        [ -f "$f" ] || { echo "zen-doc: not a file: $f" >&2; exit 1; }
        local name stem
        name="$(basename "$f")"
        stem="${name%.*}"
        cp "$f" "$dest/$name"
        case "$name" in
            *.md|*.txt) echo "copied  $notebook/$name" ;;
            *)
                convert "$dest/$name" "$dest/$stem.md" "$engine" "$url"
                echo "converted  $notebook/$name -> $stem.md ($(wc -l < "$dest/$stem.md" | tr -d ' ') lines)"
                ;;
        esac
    done

    reindex
}

cmd_fetch() {
    local url="" slug="" pass=()
    while [ "$#" -gt 0 ]; do
        case "$1" in
            -N|--name) slug="$2"; shift 2 ;;
            -n|--notebook) pass+=("$1" "$2"); shift 2 ;;
            -d|--docling) pass+=("$1"); shift ;;
            -h|--help) usage; exit 0 ;;
            *) url="$1"; shift ;;
        esac
    done
    [ -n "$url" ] && [ -n "$slug" ] || { usage >&2; exit 1; }
    case "$slug" in
        *[!a-z0-9-]*) echo "zen-doc: --name must be lowercase a-z, 0-9 and -" >&2; exit 1 ;;
    esac

    local tmp ctype ext
    tmp="$(mktemp -d)"
    # Generic browser UA: some sites refuse curl's default; no personal details.
    ctype="$(curl -fsSL --max-time 60 \
        -A "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131 Safari/537.36" \
        -o "$tmp/download" -w '%{content_type}' "$url")" ||
        { rm -rf "$tmp"; echo "zen-doc: download failed: $url" >&2; exit 1; }
    case "$ctype" in
        *pdf*) ext="pdf" ;;
        *html*) ext="html" ;;
        *) rm -rf "$tmp"; echo "zen-doc: unsupported content type '$ctype'" >&2; exit 1 ;;
    esac

    local file
    file="$tmp/$slug-$(date +%Y-%m-%d).$ext"
    mv "$tmp/download" "$file"
    cmd_add "$file" --url "$url" "${pass[@]}"
    rm -rf "$tmp"
}

case "${1:-}" in
    add) shift; cmd_add "$@" ;;
    fetch) shift; cmd_fetch "$@" ;;
    reindex) reindex ;;
    -h|--help|"") usage ;;
    *) usage >&2; exit 1 ;;
esac
