# Parsers and encodings

Source: https://www.crummy.com/software/BeautifulSoup/bs4/doc/,
https://lxml.de/parsing.html

## Choosing

- Start with `lxml`. Fall back to `html5lib` when a browser sees structure
  that lxml dropped (deeply broken markup, misnested tables).
- `html.parser` avoids the C dependency; fine for clean pages and tiny
  scripts. It does not fix misnesting.
- `"xml"` for feeds and sitemaps (`BeautifulSoup(xml, "xml")`): tags keep
  case, and namespaced names are `ns:tag`; select with `find("ns:tag")`.
- `BeautifulSoup(html, "lxml-xml")` is the same as `"xml"`.

## Same input, three trees

`<p>one<p>two <b>bold` becomes:

- lxml: `<html><body><p>one</p><p>two <b>bold</b></p></body></html>`
- html.parser: `<p>one<p>two <b>bold</b></p></p>`
- html5lib: `<html><head></head><body><p>one</p><p>two <b>bold</b></p></body></html>`

(`scripts/smoke.py::test_parsers_on_broken_html` asserts these on the
current versions.) Always test selectors with the parser you ship.

## SoupStrainer

`SoupStrainer(name=None, attrs={}, string=None)`; examples:
`SoupStrainer("a", href=True)`, `SoupStrainer(id="products")`. It is applied
while parsing (`parse_only=`); the parse then contains only matches and
their subtrees. `html5lib` ignores it. If you need two disjoint parts, parse
once and `select` twice instead.

## Encodings

bs4 converts input to Unicode with `UnicodeDammit`, trying declared charsets
and detectors. Rules of thumb:

1. If the transport gave a charset (HTTP `Content-Type`), decode with it and
   pass `str` to `BeautifulSoup`.
2. Otherwise pass bytes and read `soup.original_encoding` to see what bs4
   chose; log it.
3. `UnicodeDammit(raw, known_definite_encodings=[...])` or a
   `["utf-8", "latin-1"]` attempts list for a controlled guess; check
   `.original_encoding`.
4. In this environment (bs4 4.15 + lxml 6.2), `from_encoding="latin-1"`
   with the `lxml` parser did not produce the right text for a latin-1
   byte; decoding first did. Do not rely on `from_encoding` with lxml
   without a test.
5. A `�` (U+FFFD) in the output means the wrong charset was used.

## Output

`soup.decode()` / `str(soup)` give markup; `soup.get_text()` gives text;
`soup.prettify()` is for humans, never for models (it adds tokens).
