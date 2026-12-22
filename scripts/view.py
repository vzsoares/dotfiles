#!/usr/bin/env python3
"""zen-view: one self-contained HTML page for an inbox item's pictures.

    zen-view <d1399.1|1399.1|n12> [--no-open] [--out FILE]

Reads `zen-inbox attachments <id> --json` plus the item text from
`zen-inbox show|notes --json`, embeds every image as a data URI and draws
mermaid diagrams with the library installed by ./link-bin. The page makes no
network request: a CSP forbids it.
"""

from __future__ import annotations

import argparse
import base64
import html
import json
import os
import re
import subprocess
import sys
from pathlib import Path

IMAGE_MIME = {
    ".png": "image/png",
    ".jpg": "image/jpeg",
    ".jpeg": "image/jpeg",
    ".gif": "image/gif",
    ".webp": "image/webp",
    ".svg": "image/svg+xml",
}
PAIR_RE = re.compile(r"^(?P<stem>.+?)[-_](?P<side>before|after)$", re.IGNORECASE)
FENCE_RE = re.compile(
    r"^[ \t]*```mermaid[^\n]*\n(?P<src>.*?)^[ \t]*```[ \t]*$\n?",
    re.DOTALL | re.MULTILINE,
)
NOT_INSTALLED = "mermaid not installed: run ./link-bin"


class ViewError(Exception):
    pass


def cache_root() -> Path:
    xdg = os.environ.get("XDG_CACHE_HOME")
    return (Path(xdg) if xdg else Path.home() / ".cache") / "zen"


def mermaid_lib() -> str | None:
    """Text of the pinned mermaid library, or None when not installed."""
    path = cache_root() / "vendor" / "mermaid" / "mermaid.min.js"
    try:
        return path.read_text(encoding="utf-8")
    except OSError:
        return None


def inbox(*args: str) -> str:
    try:
        r = subprocess.run(
            ["zen-inbox", *args], check=False, capture_output=True, text=True
        )
    except OSError as e:
        raise ViewError(f"zen-inbox not runnable: {e}") from e
    if r.returncode != 0:
        msg = r.stderr.strip() or f"exit {r.returncode}"
        raise ViewError(f"zen-inbox {' '.join(args)}: {msg}")
    return r.stdout


def parse_id(raw: str) -> tuple[str, str]:
    """Return (kind, inbox id): ("ask", "1399.1") or ("note", "n12")."""
    s = raw.strip()
    if re.fullmatch(r"n\d+", s):
        return "note", s
    if re.fullmatch(r"d?\d[\w.-]*\.\d+", s):
        return "ask", s.removeprefix("d")
    if re.fullmatch(r"\d+", s):
        return "note", "n" + s
    raise ViewError(f"bad id {raw!r}: use d1399.1 or n12")


def owner_key(kind: str, inbox_id: str) -> str:
    return inbox_id if kind == "note" else "d" + inbox_id


def load_json(text: str, what: str) -> object:
    try:
        return json.loads(text)
    except json.JSONDecodeError as e:
        raise ViewError(f"{what}: not JSON ({e})") from e


def fetch_attachments(inbox_id: str) -> list[dict[str, object]]:
    data = load_json(inbox("attachments", inbox_id, "--json"), "attachments")
    if not isinstance(data, list):
        raise ViewError("attachments: expected a JSON list")
    return [a for a in data if isinstance(a, dict)]


def fetch_item(kind: str, inbox_id: str) -> dict[str, object]:
    """The item's own fields; empty when it cannot be read."""
    try:
        if kind == "ask":
            data = load_json(inbox("show", inbox_id, "--json"), "show")
            return data if isinstance(data, dict) else {}
        notes = load_json(inbox("notes", "--all", "--json"), "notes")
    except ViewError as e:
        print(f"zen-view: {e}", file=sys.stderr)
        return {}
    if isinstance(notes, list):
        for n in notes:
            if isinstance(n, dict) and n.get("id") == inbox_id:
                return n
    return {}


def text_of(item: dict[str, object], key: str) -> str:
    v = item.get(key)
    return v if isinstance(v, str) else ""


def split_fences(body: str) -> tuple[str, list[str]]:
    """Body without mermaid fences, and the fence sources in order."""
    body = body.replace("\r\n", "\n")
    sources = [m.group("src").rstrip("\n") for m in FENCE_RE.finditer(body)]
    return FENCE_RE.sub("", body).strip(), sources


def esc(s: str) -> str:
    return html.escape(s, quote=True)


def label(stem: str) -> str:
    return re.sub(r"[-_]+", " ", stem).strip() or stem


def read_image(att: dict[str, object]) -> str | None:
    """Data URI of an image attachment, or None when the file is gone."""
    if att.get("missing") is True:
        return None
    name = str(att.get("name", ""))
    mime = IMAGE_MIME.get(Path(name).suffix.lower())
    path = att.get("path")
    if mime is None or not isinstance(path, str):
        return None
    try:
        data = Path(path).read_bytes()
    except OSError:
        return None
    return f"data:{mime};base64,{base64.b64encode(data).decode('ascii')}"


def read_diagram(att: dict[str, object]) -> str | None:
    path = att.get("path")
    if att.get("missing") is True or not isinstance(path, str):
        return None
    try:
        return Path(path).read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError):
        return None


def missing_box(name: str) -> str:
    return f'<div class="missing">missing: {esc(name)}</div>'


def image_html(att: dict[str, object]) -> str:
    name = str(att.get("name", ""))
    if Path(name).suffix.lower() not in IMAGE_MIME:
        return f'<div class="missing">unsupported: {esc(name)}</div>'
    uri = read_image(att)
    if uri is None:
        return missing_box(name)
    return f'<img src="{uri}" alt="{esc(label(Path(name).stem))}">'


def pair_parts(name: str) -> tuple[str, str] | None:
    m = PAIR_RE.match(Path(name).stem)
    return (m.group("stem"), m.group("side").lower()) if m else None


def diagram_html(src: str | None, name: str, has_lib: bool) -> str:
    if src is None:
        return missing_box(name)
    if has_lib:
        return f'<pre class="mermaid">{esc(src)}</pre>'
    return f'<pre class="src">{esc(src)}</pre><p class="note">{NOT_INSTALLED}</p>'


def figure(inner: str, caption: str) -> str:
    return f"<figure>{inner}<figcaption>{esc(caption)}</figcaption></figure>"


def build_figures(
    atts: list[dict[str, object]], fences: list[str], has_lib: bool
) -> list[str]:
    pairs: dict[str, dict[str, int]] = {}
    for i, a in enumerate(atts):
        if a.get("kind") != "image":
            continue
        parts = pair_parts(str(a.get("name", "")))
        if parts:
            pairs.setdefault(parts[0].lower(), {}).setdefault(parts[1], i)
    out: list[str] = []
    done: set[int] = set()
    for i, a in enumerate(atts):
        if i in done:
            continue
        name = str(a.get("name", ""))
        if a.get("kind") == "diagram":
            out.append(
                figure(
                    diagram_html(read_diagram(a), name, has_lib),
                    label(Path(name).stem),
                )
            )
            continue
        parts = pair_parts(name) if a.get("kind") == "image" else None
        sides = pairs.get(parts[0].lower(), {}) if parts else {}
        if parts and sides.get(parts[1]) == i and len(sides) == 2:
            b, f = sides["before"], sides["after"]
            done.update((b, f))
            cells = "".join(
                f'<div class="side"><span class="tag">{tag}</span>'
                f"{image_html(atts[idx])}</div>"
                for tag, idx in (("before", b), ("after", f))
            )
            out.append(
                f'<figure><div class="pair">{cells}</div>'
                f"<figcaption>{esc(label(parts[0]))}</figcaption></figure>"
            )
            continue
        out.append(figure(image_html(a), label(Path(name).stem)))
    for n, src in enumerate(fences, 1):
        out.append(figure(diagram_html(src, "", has_lib), f"diagram {n}"))
    return out


def escape_script(js: str) -> str:
    """Keep a library or diagram from ending or confusing the script block."""
    js = re.sub(r"</(script)", r"<\\/\1", js, flags=re.IGNORECASE)
    return js.replace("<!--", "<\\!--")


DRAW_JS = """
(async () => {
  const dark = matchMedia('(prefers-color-scheme: dark)').matches;
  if (typeof mermaid === 'undefined') {
    for (const el of document.querySelectorAll('pre.mermaid')) {
      el.className = 'src';
      el.insertAdjacentHTML('afterend',
        '<p class="note">the diagram library did not load; source shown</p>');
    }
    return;
  }
  mermaid.initialize({startOnLoad: false, securityLevel: 'strict',
    theme: dark ? 'dark' : 'default'});
  let n = 0;
  for (const el of document.querySelectorAll('pre.mermaid')) {
    const id = 'zv' + n++;
    try {
      const {svg} = await mermaid.render(id, el.textContent);
      const d = document.createElement('div');
      d.className = 'drawn';
      d.innerHTML = svg;
      el.replaceWith(d);
    } catch (e) {
      document.getElementById('d' + id)?.remove();
      el.className = 'src';
      el.insertAdjacentHTML('afterend',
        '<p class="note">could not draw this diagram; source shown</p>');
    }
  }
})();
"""

CSS = """
:root { color-scheme: light dark; --bg: #fafafa; --fg: #1d1d1f; --mute: #6b6b70;
  --line: #d8d8dc; --card: #fff; --warn: #8a5a00; }
@media (prefers-color-scheme: dark) {
  :root { --bg: #17171a; --fg: #ececef; --mute: #9a9aa3; --line: #34343a;
    --card: #1f1f23; --warn: #e0b060; } }
* { box-sizing: border-box; }
body { margin: 0; background: var(--bg); color: var(--fg);
  font: 16px/1.5 system-ui, -apple-system, "Segoe UI", sans-serif; }
main { max-width: 1400px; margin: 0 auto; padding: 32px 24px 64px; }
header { margin-bottom: 32px; }
.meta { color: var(--mute); font-size: 14px; margin: 0 0 4px; }
h1 { font-size: 28px; line-height: 1.25; margin: 0 0 12px; }
.text { max-width: 75ch; white-space: pre-wrap; margin: 0 0 8px; }
figure { margin: 0 0 40px; }
figcaption { color: var(--mute); font-size: 14px; margin-top: 8px; }
img { display: block; max-width: 100%; height: auto; background: var(--card);
  border: 1px solid var(--line); border-radius: 6px; }
.pair { display: grid; grid-template-columns: 1fr; gap: 16px; }
@media (min-width: 900px) { .pair { grid-template-columns: 1fr 1fr; } }
.side { min-width: 0; }
.tag { display: block; color: var(--mute); font-size: 13px;
  text-transform: uppercase; letter-spacing: .06em; margin-bottom: 6px; }
.missing { border: 2px dashed var(--line); border-radius: 6px; padding: 48px 16px;
  text-align: center; color: var(--mute); overflow-wrap: anywhere; }
pre.src { background: var(--card); border: 1px solid var(--line);
  border-radius: 6px; padding: 12px 16px; overflow-x: auto; margin: 0;
  font: 14px/1.45 ui-monospace, Menlo, Consolas, monospace; }
.note { color: var(--warn); font-size: 14px; margin: 8px 0 0; }
.drawn { background: var(--card); border: 1px solid var(--line);
  border-radius: 6px; padding: 16px; overflow-x: auto; }
.drawn svg { display: block; margin: 0 auto; max-width: 100%; height: auto; }
.empty { color: var(--mute); }
"""


def build_page(
    owner: str,
    kind: str,
    item: dict[str, object],
    atts: list[dict[str, object]],
    lib: str | None,
) -> str:
    body = text_of(item, "body")
    rest, fences = split_fences(body)
    figures = build_figures(atts, fences, lib is not None)
    has_diagram = bool(fences) or any(a.get("kind") == "diagram" for a in atts)
    use_lib = lib if has_diagram else None

    title = text_of(item, "title") or owner
    task = text_of(item, "task")
    meta = [("#" + task) if task else "", f"{kind} {owner}"]
    meta += [text_of(item, "session_name"), text_of(item, "created_at")]
    meta_line = " · ".join(m for m in meta if m)
    texts = [text_of(item, "question"), rest] if kind == "ask" else [rest]
    text_html = "".join(f'<p class="text">{esc(t)}</p>' for t in texts if t)
    main = "".join(figures) or '<p class="empty">no pictures on this item</p>'

    script = ""
    script_src = "'none'"
    if use_lib is not None:
        script = f"<script>{escape_script(use_lib)}\n{escape_script(DRAW_JS)}</script>"
        script_src = "'unsafe-inline'"
    csp = (
        "default-src 'none'; img-src data:; style-src 'unsafe-inline'; "
        f"script-src {script_src}"
    )
    return (
        "<!DOCTYPE html>\n"
        '<html lang="en"><head><meta charset="utf-8">'
        f'<meta http-equiv="Content-Security-Policy" content="{csp}">'
        '<meta name="viewport" content="width=device-width, initial-scale=1">'
        f"<title>{esc(title)}</title><style>{CSS}</style></head><body><main>"
        f'<header><p class="meta">{esc(meta_line)}</p><h1>{esc(title)}</h1>'
        f"{text_html}</header>{main}</main>{script}</body></html>\n"
    )


def open_page(path: Path) -> None:
    opener = "open" if sys.platform == "darwin" else "xdg-open"
    try:
        r = subprocess.run(
            [opener, str(path)], check=False, capture_output=True, text=True
        )
    except OSError as e:
        raise ViewError(f"{opener} not runnable: {e}") from e
    if r.returncode != 0:
        raise ViewError(f"{opener} failed: {r.stderr.strip() or r.returncode}")


def write_atomic(path: Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(f".{path.name}.{os.getpid()}")
    try:
        tmp.write_text(text, encoding="utf-8")
        tmp.replace(path)
    finally:
        tmp.unlink(missing_ok=True)


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(
        prog="zen-view",
        description="Open an inbox item's pictures as one offline page.",
    )
    p.add_argument("id", help="d1399.1 (ask) or n12 (note)")
    p.add_argument("--no-open", action="store_true", help="build, do not open")
    p.add_argument("--out", type=Path, help="write here instead of the cache")
    args = p.parse_args(argv)
    try:
        kind, inbox_id = parse_id(args.id)
        owner = owner_key(kind, inbox_id)
        atts = fetch_attachments(inbox_id)
        page = build_page(owner, kind, fetch_item(kind, inbox_id), atts, mermaid_lib())
        out = args.out or cache_root() / "view" / f"{owner}.html"
        write_atomic(out, page)
        print(out)
        if not args.no_open:
            open_page(out)
    except ViewError as e:
        print(f"zen-view: {e}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
