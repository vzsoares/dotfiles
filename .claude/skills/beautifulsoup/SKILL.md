---
name: beautifulsoup
description: Parse and extract from HTML with BeautifulSoup (bs4) leanly and correctly. Use before writing Python that reads fetched HTML or XML — choosing lxml vs html.parser vs html5lib, SoupStrainer parse_only, select/select_one, decompose, get_text, JSON-LD/OpenGraph/__NEXT_DATA__ before DOM walking, stable selectors, bs4 pitfalls (.string None, multi-valued class, find returning None, encodings), and returning a small capped JSON record instead of raw pages to a model.
---

# beautifulsoup

Covers **beautifulsoup4 4.15.0** with **lxml 6.2.0** (docs read 2026-11-27;
see `references/SOURCES.json`). bs4 only parses; it fetches nothing. Fetch
with the project's own client (respecting its robots.txt, rate limits and
budgets), or use the `scrapy` skill for a whole crawl. In pi-box, its
`fetch` and `extract` skills apply instead.

| Topic | File |
|---|---|
| Parsers compared, encodings, XML | `references/parsers-and-encoding.md` |
| Search API, selectors, tree navigation, pitfalls | `references/api-and-pitfalls.md` |

Runnable examples: `scripts/smoke.py` (+ `scripts/fixture.html`):
`uv run --with beautifulsoup4 --with lxml --with html5lib python scripts/smoke.py`
(no network).

## Rules for any extraction job

1. **Decide the output fields first**; return only those, as JSON.
2. **Trim before the model sees it.** Never hand raw HTML to an LLM. Strip
   noise, extract fields, cap text length.
3. **Structured data first**, DOM second.
4. **Validate the output**: required fields present, types right, counts
   plausible; report what was missing instead of guessing.
5. **Report run metadata** (pages parsed, fields missing, parser used).
6. Follow the project's fetch policy. Do not write code to evade CAPTCHAs or
   bot detection. No credentials in code, logs or cache keys. Tests never
   touch the network: parse saved fixtures.

## Install

```bash
uv add beautifulsoup4 lxml            # in a project
uv run --with beautifulsoup4 --with lxml python script.py   # throwaway
```

`from bs4 import BeautifulSoup`. The PyPI name is `beautifulsoup4`.

## Always name the parser

`BeautifulSoup(html, "lxml")`. Without the argument bs4 picks whatever is
installed and warns, so results differ between machines.

| Parser | Speed | Broken HTML |
|---|---|---|
| `lxml` | fast | repairs; wraps in `<html><body>`; drops unmatched junk. Default choice. |
| `html.parser` | medium, stdlib (no install) | lenient but does not repair structure; `<p>one<p>two` nests the second `<p>` inside the first |
| `html5lib` | slow | builds the tree like a browser does; the most faithful on very broken markup |
| `"xml"` (lxml) | fast | XML only; case-sensitive, keeps namespaces |

Checked on `<p>one<p>two <b>bold`: lxml gives two sibling `<p>`s,
`html.parser` nests them, html5lib gives two siblings plus `<head>`. If a
selector works in the browser but not in bs4, try `html5lib`.

## Lean extraction

```python
import json
from bs4 import BeautifulSoup, SoupStrainer

MAX_TEXT = 200

def squash(text):
    return " ".join(text.split())   # get_text keeps newlines inside a text node

def extract(html):
    soup = BeautifulSoup(html, "lxml")
    ld = next((d for d in structured(soup) if d.get("@type") == "Product"), {})
    title = soup.select_one('[data-testid="title"]')
    price = soup.select_one(".price")
    for t in soup(["script", "style", "nav", "footer"]):
        t.decompose()                       # after reading JSON from <script>
    desc = soup.select_one('[itemprop="description"]')
    return {
        "name": ld.get("name") or (title.get_text(strip=True) if title else None),
        "price": price.get("data-price") if price else None,
        "description": squash(desc.get_text(" ", strip=True))[:MAX_TEXT] if desc else None,
        "links": [a["href"] for a in soup.select("a[href]")],
    }
```

- `SoupStrainer` parses only what you need, which saves time and memory on
  big pages: `BeautifulSoup(html, "lxml", parse_only=SoupStrainer("h1"))`.
  It cannot be used with `html5lib` (which ignores `parse_only`).
- `select_one(css)` returns a Tag or `None`; `select(css)` returns a list.
  Selectors run on soupsieve: quote attribute values containing `:` or
  spaces: `meta[property^="og:"]`.
- `decompose()` deletes a tag and its subtree for good; read any
  `<script>` JSON before removing scripts.
- `get_text(" ", strip=True)` joins text nodes with a space and strips each,
  but newlines inside one node survive; run `squash` for a single line.
- Cap lengths at the end (`[:MAX_TEXT]`) and return `json.dumps(record)`,
  not the soup.

## Structured data first

Check these before walking the DOM; they are stabler than markup:

```python
def structured(soup):
    out = []
    for tag in soup.select('script[type="application/ld+json"]'):
        try:
            data = json.loads(tag.string or "")
        except json.JSONDecodeError:
            continue                        # sites ship invalid JSON-LD
        for d in data if isinstance(data, list) else [data]:
            if isinstance(d, dict):
                out.extend(d.get("@graph", [d]))
    return out

og = {m["property"]: m["content"]
      for m in soup.select('meta[property^="og:"]') if m.get("content")}
state = json.loads(soup.select_one("script#__NEXT_DATA__").string)  # Next.js
```

- JSON-LD can be one object, a list, or wrapped in `@graph`; normalize
  before indexing.
- Microdata: `[itemscope] [itemprop]`; read `content` attr first, then text.
- Other app state: `window.__INITIAL_STATE__ = {...}` in a script; slice
  the JSON out with a bounded regex and `json.loads` it.

## Stable selectors

Prefer, in order: `id`, `data-*` (`data-testid`), `itemprop`, ARIA
(`[role=...]`, `aria-label`), semantic tags (`main h1`, `table th`).
Avoid generated class names (`css-1x2y3z`) and positions
(`div > div:nth-child(3)`); they break on the next deploy. When a field is
missing, return `None` and count it; do not fall back to a looser selector
that can grab the wrong element.

## Pitfalls (each is tested in `scripts/smoke.py`)

- `tag.string` is `None` when a tag has more than one child; use
  `get_text()`.
- `tag["class"]` is a **list** (`["related", "link"]`); `tag.get("id")` is
  a string. Compare with `"link" in tag["class"]`, or select with `.link`.
- `find`/`select_one` return `None`; chaining `.get_text()` on it raises
  `AttributeError`. Guard each hop.
- `tag["href"]` raises `KeyError` when absent; use `tag.get("href")`.
- `.contents` mixes `Tag` and `NavigableString`; a `NavigableString` has no
  `.find`/`.select`. Use `.children` with `isinstance(x, Tag)`.
- `href` values are often relative: `urllib.parse.urljoin(base_url, href)`.
- Encodings: pass bytes and let bs4 detect only when the charset is
  unknown; with a known charset (HTTP header, `<meta charset>`) decode
  first: `UnicodeDammit(raw, ["utf-8", "latin-1"]).unicode_markup`. Wrong
  guesses give `U+FFFD`, not an error. See references.
- Text with HTML entities is already unescaped; do not `html.unescape` again.

## Testing

Save a representative page as a fixture and assert on the extracted record,
including a case for every field missing. See `scripts/smoke.py`.
