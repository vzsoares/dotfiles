# Search API, navigation, pitfalls

Source: https://www.crummy.com/software/BeautifulSoup/bs4/doc/,
https://facelessuser.github.io/soupsieve/selectors/

## Finding

```python
soup.find("a", class_="related")        # first match or None
soup.find_all("li", limit=5)            # list; [] when none
soup.find_all(attrs={"data-sku": True})
soup.find_all("a", string=re.compile("Widget"))
soup("a")                                # shorthand for find_all
soup.select("ul > li a[href]")           # CSS (soupsieve)
soup.select_one("#products .price")
```

`class_` has an underscore (`class` is a keyword). A multi-class string
`class_="related link"` matches the exact attribute string; use CSS
`.related.link` for "has both".

soupsieve supports `:-soup-contains("text")` (older `:contains`),
`:nth-of-type`, `:not()`, `:is()`, attribute operators `^= $= *= ~= |=`.
Quote values containing special characters.

## Navigating

`tag.parent`, `.children` (iterator), `.contents` (list),
`.next_sibling` (often whitespace; use `find_next_sibling(name)`),
`.find_next("p")`, `.find_parent("div")`, `.stripped_strings` (generator of
cleaned text nodes).

## Attributes

`tag.get("href")`, `tag.attrs` (dict), `tag.has_attr("x")`. Multi-valued
attributes (`class`, `rel`, `rev`, `accept-charset`, `headers`, `accesskey`,
`dropzone`) are lists; all others are strings.

## Text

- `get_text(separator="", strip=False)`: all descendant text.
- `.string`: the single child string, recursively; `None` for several
  children (comments count as strings in some trees).
- `.stripped_strings`: `" ".join(tag.stripped_strings)` is the usual
  one-line flatten (still run `split()` if a node has inner newlines).
- Script and style contents are included by `get_text()`; decompose them
  first (`for t in soup(["script", "style"]): t.decompose()`).

## Editing

`decompose()` destroys, `extract()` removes and returns the subtree,
`replace_with()`, `unwrap()` (drop the tag, keep the children). Only edit
when you need cleaned output; extraction does not require it.

## Tables

```python
rows = [
    [c.get_text(" ", strip=True) for c in tr.select("th, td")]
    for tr in soup.select("table#t tr")
]
```

Spans (`rowspan`/`colspan`) are not expanded; for a real table use
`pandas.read_html` or handle spans explicitly.

## Failure checklist

1. Selector matches nothing: print `len(soup.select(...))` for each hop;
   the content may be JavaScript-rendered (look for JSON in scripts, or the
   JSON endpoint the page calls) or the parser restructured the markup
   (try another parser).
2. Works in the browser, not in bs4: the DevTools DOM is post-JavaScript.
   Test on the fetched HTML, not the inspector view.
3. Duplicated text: you called `get_text()` on a container that includes
   its children's text twice (nested selectors); select the leaf.
