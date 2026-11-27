"""Offline smoke test for the snippets in SKILL.md and references/.

    uv run --with beautifulsoup4 --with lxml --with html5lib python smoke.py
"""

import json
from pathlib import Path

from bs4 import BeautifulSoup, SoupStrainer, UnicodeDammit
from bs4.element import NavigableString, Tag

HTML = (Path(__file__).parent / "fixture.html").read_bytes()
MAX_TEXT = 200


def structured(soup):
    out = []
    for tag in soup.select('script[type="application/ld+json"]'):
        try:
            data = json.loads(tag.string or "")
        except json.JSONDecodeError:
            continue
        for d in data if isinstance(data, list) else [data]:
            if isinstance(d, dict):
                out.extend(d.get("@graph", [d]))
    return out


def squash(text):
    return " ".join(text.split())


def extract(html, parser="lxml"):
    soup = BeautifulSoup(html, parser)
    ld = next((d for d in structured(soup) if d.get("@type") == "Product"), {})
    title = soup.select_one('[data-testid="title"]')
    price = soup.select_one(".price")
    for t in soup(["script", "style", "nav", "footer"]):
        t.decompose()
    desc = soup.select_one('[itemprop="description"]')
    return {
        "name": ld.get("name") or (title.get_text(strip=True) if title else None),
        "price": price.get("data-price") if price else None,
        "description": squash(desc.get_text(" ", strip=True))[:MAX_TEXT] if desc else None,
        "links": [a["href"] for a in soup.select("a[href]")],
    }


def test_extract():
    rec = extract(HTML)
    assert rec == {
        "name": "Widget One",
        "price": "10.50",
        "description": "A small widget. Ships in 2 days.",
        "links": ["/p/2"],
    }, rec
    json.dumps(rec)


def test_strainer():
    only = BeautifulSoup(HTML, "lxml", parse_only=SoupStrainer("h1"))
    assert only.get_text(strip=True) == "Widget One"
    assert only.find("p") is None


def test_structured_first():
    soup = BeautifulSoup(HTML, "lxml")
    assert structured(soup)[0]["offers"]["price"] == "10.50"
    og = {m["property"]: m["content"] for m in soup.select('meta[property^="og:"]')}
    assert og["og:title"] == "Widget One"
    nd = json.loads(soup.select_one("script#__NEXT_DATA__").string)
    assert nd["props"]["stock"] == 7


def test_pitfalls():
    soup = BeautifulSoup(HTML, "lxml")
    p = soup.select_one("p")
    assert p.string is None  # has children
    assert p.get_text(" ", strip=True).startswith("A small")
    a = soup.select_one("a.related")
    assert a["class"] == ["related", "link"]  # multi-valued, a list
    assert soup.find("table") is None
    no_href = soup.select("li a")[1]
    assert no_href.get("href") is None
    try:
        no_href["href"]
    except KeyError:
        pass
    else:
        raise AssertionError
    assert isinstance(p.contents[0], NavigableString)
    assert not isinstance(p.contents[0], Tag)


def test_parsers_on_broken_html():
    broken = "<p>one<p>two <b>bold"
    got = {
        p: BeautifulSoup(broken, p).decode()
        for p in ("lxml", "html.parser", "html5lib")
    }
    assert got["lxml"] == "<html><body><p>one</p><p>two <b>bold</b></p></body></html>"
    assert got["html.parser"] == "<p>one<p>two <b>bold</b></p></p>"
    assert got["html5lib"].startswith("<html><head></head><body><p>one</p>")


def test_encoding():
    raw = "<p>caf\u00e9</p>".encode("latin-1")
    # decode first, using the charset from the HTTP header when there is one
    dammit = UnicodeDammit(raw, ["utf-8", "latin-1"])
    assert dammit.original_encoding == "latin-1"
    soup = BeautifulSoup(dammit.unicode_markup, "lxml")
    assert soup.p.get_text() == "caf\u00e9"
    # passing raw bytes to lxml with a wrong guess gives U+FFFD, not an error
    assert "\ufffd" in BeautifulSoup(raw, "lxml").p.get_text()


if __name__ == "__main__":
    test_extract()
    test_strainer()
    test_structured_first()
    test_pitfalls()
    test_parsers_on_broken_html()
    test_encoding()
    print("beautifulsoup smoke OK")
