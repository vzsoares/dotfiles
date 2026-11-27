# Testing spiders offline

Source: https://docs.scrapy.org/en/latest/topics/contracts.html,
https://docs.scrapy.org/en/latest/topics/shell.html,
https://docs.scrapy.org/en/latest/topics/debug.html

## Callback tests on a fixture (no network)

Save one real page as `tests/fixtures/catalog.html` and test the callback:

```python
from pathlib import Path
from scrapy.http import HtmlResponse

def fixture(name, url="https://example.com/catalog"):
    body = (Path(__file__).parent / "fixtures" / name).read_bytes()
    return HtmlResponse(url=url, body=body, encoding="utf-8")

def test_parse_items_and_next_link():
    out = list(CatalogSpider().parse(fixture("catalog.html")))
    items = [o for o in out if not hasattr(o, "url")]  # Requests have .url
    assert [i["sku"] for i in items] == ["W-1", "W-2", "W-3"]
```

Set the response `url` realistically: `urljoin` and `follow` depend on it.
Test pipelines as plain objects. Keep a fixture for each failure case:
missing field, empty list, last page (no next link).

## Whole-spider run against file://

`CrawlerProcess` + `Path.as_uri()` runs the engine, middlewares, pipelines,
stop rules and feeds with no network (`ROBOTSTXT_OBEY=False`, since file://
has no robots.txt). One crawl per Python process: the Twisted reactor
cannot restart. See `scripts/smoke.py::test_offline_crawl`.

## scrapy shell

```bash
uv run scrapy shell "file:///abs/path/page.html"
>>> response.css("li.product a::text").getall()
>>> view(response)    # opens a browser; skip it in agent runs
uv run scrapy parse --spider=catalog -c parse file:///abs/page.html
```

`scrapy shell -c "response.css('title::text').get()" URL` runs one
expression and exits, which suits scripts.

## Contracts

Docstring annotations on callbacks, run with `uv run scrapy check`:

```python
def parse(self, response):
    """
    @url https://example.com/catalog
    @returns items 1 3
    @returns requests 0 1
    @scrapes sku name price
    """
```

`scrapy check` fetches the `@url`, so it hits the network: run it only
where fetching is allowed, with the politeness settings on. Offline tests
are the default.
