# Extraction: selectors, items, loaders, feeds

Source: https://docs.scrapy.org/en/latest/topics/selectors.html,
https://docs.scrapy.org/en/latest/topics/items.html,
https://docs.scrapy.org/en/latest/topics/loaders.html,
https://docs.scrapy.org/en/latest/topics/feed-exports.html

## Selectors (parsel)

```python
r.css("li.product")                    # SelectorList
r.css("a::text").get()                 # first text or None
r.css("a::attr(href)").getall()
r.xpath("//li[@data-sku='W-2']//span/text()").get()
r.css(".price::text").re_first(r"[\d.]+")
li.attrib["data-sku"]                  # attribute of a single selector
r.css("a").get(default="")             # explicit default instead of None
```

- `.get()` returns `None` on no match; `.getall()` returns `[]`. Guard
  before `.strip()`.
- Nested queries: use relative selectors inside a loop (`li.css("a::text")`;
  in XPath start with `.//`, since `//` searches the whole document).
- `::text` returns only the element's own text nodes. For all descendant
  text: `" ".join(sel.css("*::text").getall())`, or
  `sel.xpath("string(.)").get()`.
- Class matching in XPath: `contains(concat(' ', normalize-space(@class), ' '),
  ' product ')`. CSS `.product` already handles multi-valued class.
- Selector from a string: `from scrapy.selector import Selector;
  Selector(text=html)`.

## Items

`scrapy.Item` with `Field()`s (dict-like, typo-safe: unknown keys raise).
`dataclass` and `attrs` classes also work as items. Decide the fields
first; every field is part of the contract with whoever reads the output.

## Item loaders

Useful when many fields need the same cleanup:

```python
from itemloaders.processors import MapCompose, TakeFirst
from scrapy.loader import ItemLoader

class ProductLoader(ItemLoader):
    default_output_processor = TakeFirst()
    name_in = MapCompose(str.strip)

def parse(self, response):
    for li in response.css("li.product"):
        l = ProductLoader(item=ProductItem(), selector=li)
        l.add_css("name", "a::text")
        l.add_css("price", ".price::text")
        l.add_value("sku", li.attrib["data-sku"])
        yield l.load_item()
```

For two or three fields, plain `Item(...)` with `.get()` is simpler.

## Pipelines

`process_item(self, item, spider)` returns the item or raises `DropItem`.
Order by number (lower first). In 2.20 the `spider` argument is optional in
the signature. Put validation (types, ranges, required fields) in a
pipeline, not in the callback; a dedupe pipeline keeps a `set` of seen keys.
`open_spider` / `close_spider` hooks exist for setup and teardown. Do not do
blocking network or file I/O per item.

## Feed exports

```bash
scrapy crawl catalog -O items.jsonl     # -O overwrite, -o append
```

```python
FEEDS = {
    "out/items.jsonl": {"format": "jsonlines", "overwrite": True,
                        "fields": ["sku", "name", "price"]},
}
```

JSON Lines is the default choice for agents: streaming, one record per line,
greppable. Set `FEED_EXPORT_ENCODING = "utf-8"` for JSON (it escapes
non-ASCII by default). `FEED_MODE = "create"` silences a 2.20 deprecation
warning when a feed target may already exist.
