---
name: scrapy
description: "Write, run and test Scrapy spiders correctly and cheaply. Use before writing any crawler or scraper in Python with Scrapy: uv setup, standalone spider vs project, CSS/XPath selectors (parsel), items and validating pipelines, feed exports, robots.txt/delay/AutoThrottle/retry settings, CLOSESPIDER stop rules, JOBDIR incremental runs, offline tests on saved HTML, and fitting Scrapy into a project that already owns its HTTP client. Also for scrapy shell, scrapy check, runspider."
---

# scrapy

Covers **Scrapy 2.20.0** (docs read 2026-11-27; see `references/SOURCES.json`).
Check `uv run scrapy version` before trusting a setting name from memory.
For the pi-box sandbox, its own `crawl`, `fetch` and `extract` skills apply
instead. For parsing one already-fetched page, see the `beautifulsoup` skill.

| Topic | File |
|---|---|
| Selectors, items, loaders, pipelines, feeds | `references/extraction.md` |
| Politeness, retries, caching, stop rules, resume | `references/politeness-and-runs.md` |
| Project that owns its HTTP client | `references/own-http-client.md` |
| Offline tests, contracts, shell | `references/testing.md` |

Runnable examples: `scripts/smoke.py` (+ `scripts/fixture.html`):
`uv run --with scrapy python scripts/smoke.py` (no network).

## Rules for any scraping job

1. **Decide the output fields first.** Write the item class before the spider.
2. **Trim before the model sees it.** Spiders yield a few typed fields as
   JSON lines; never paste raw HTML into an LLM context. Cap long text.
3. **Set stop rules** (`CLOSESPIDER_*`) on every run, even a test run.
4. **Run incrementally**: dev HTTP cache, `JOBDIR`, dedupe on a stable key.
5. **Validate output** in a pipeline; drop and count bad items.
6. **Report run metadata**: pages checked, items, drops, finish reason.
7. Follow the project's fetch policy: robots.txt, rate limits, budgets,
   dry runs. Do not write code to evade CAPTCHAs or bot detection; if a site
   blocks you, stop and report.
8. No credentials in code, logs, URLs or cache keys. Tests never touch the
   network.

## Setup (uv)

```bash
uv add scrapy                     # inside a uv project
uv run scrapy version
uv run --with scrapy scrapy shell "file:///abs/path/page.html"   # throwaway
```

- **Standalone spider**: one file, no project. `uv run scrapy runspider
  spider.py -O items.jsonl -s CLOSESPIDER_PAGECOUNT=20`. Per-spider settings
  go in `custom_settings`. Default choice for one-off jobs.
- **Project**: `uv run scrapy startproject shop && cd shop && uv run scrapy
  genspider catalog example.com`. Use when you need several spiders, shared
  pipelines or middlewares in `settings.py`.
- **From Python**: `CrawlerProcess(settings).crawl(Spider, **kw)` then
  `.start()` (blocks; the reactor cannot restart in one process). For
  embedding in an app, run it as a subprocess and read its JSONL.

## Minimal spider

```python
import scrapy

class ProductItem(scrapy.Item):
    sku = scrapy.Field()
    name = scrapy.Field()
    price = scrapy.Field()

class CatalogSpider(scrapy.Spider):
    name = "catalog"
    custom_settings = {
        "ROBOTSTXT_OBEY": True,
        "CLOSESPIDER_PAGECOUNT": 50,
        "CLOSESPIDER_TIMEOUT": 300,
    }

    def __init__(self, start=None, **kw):
        super().__init__(**kw)
        self.start_urls = [start] if start else []
        self.pages = 0

    def parse(self, response):
        self.pages += 1
        for li in response.css("li.product"):
            yield ProductItem(
                sku=li.attrib["data-sku"],
                name=li.css("a::text").get(),
                price=li.css(".price::text").get(),
            )
        yield from response.follow_all(css="a[rel=next]::attr(href)")

    def closed(self, reason):
        self.logger.info("pages=%d reason=%s", self.pages, reason)
```

`start_urls` is the simple form; override `async def start(self)` (2.13+) to
yield custom `Request`s. `response.follow_all` accepts a missing link (no
requests, no error). Pass `-a start=https://example.com/` on the command line.

## Selectors in one screen

- `response.css("a::attr(href)").getall()`, `.get()` (first or `None`),
  `.re_first(r"\d+")`; `response.xpath("//li[@data-sku]/@data-sku")`.
- Prefer stable hooks: ids, `data-*`, ARIA, `itemprop`, not generated class
  names. Check JSON-LD / embedded JSON before walking the DOM (see
  `beautifulsoup` skill, "Structured data first").
- `response.urljoin(href)` for absolute URLs; `response.follow(href)` to
  request relative links.
- Without a response: `parsel.Selector(text=html)` (a Scrapy dependency).

Details, loaders, pipelines, feeds: `references/extraction.md`.

## Politeness and stop rules (must set)

```python
custom_settings = {
    "ROBOTSTXT_OBEY": True,               # default False; the project template sets True
    "DOWNLOAD_DELAY": 1.0,                # per domain; randomized 0.5x-1.5x
    "CONCURRENT_REQUESTS_PER_DOMAIN": 2,  # default 8
    "AUTOTHROTTLE_ENABLED": True,
    "RETRY_TIMES": 2,
    "CLOSESPIDER_PAGECOUNT": 100,
    "CLOSESPIDER_ITEMCOUNT": 500,
    "CLOSESPIDER_TIMEOUT": 600,
    "CLOSESPIDER_ERRORCOUNT": 10,
    "HTTPCACHE_ENABLED": True,            # development only
}
```

**429 and `Retry-After`**: in 2.20.0, `RetryMiddleware` retries 429 (it is in
`RETRY_HTTP_CODES`) but nothing in Scrapy reads `Retry-After`. Throttling
comes from AutoThrottle's latency feedback. If the site sends `Retry-After`,
honor it in a small custom downloader middleware. Re-check on upgrade.

Raise `scrapy.exceptions.CloseSpider("found")` from a callback once the data
you need is in. `JOBDIR=crawls/run1` makes a run pausable (Ctrl-C once) and
resumable. See `references/politeness-and-runs.md`.

## Pipelines that validate

```python
from scrapy.exceptions import DropItem

class ValidatePipeline:
    def process_item(self, item, spider=None):
        try:
            price = float((item.get("price") or "").lstrip("$"))
        except ValueError:
            raise DropItem(f"bad price: {item.get('price')!r}")
        if not 0 < price < 10_000:
            raise DropItem(f"price out of range: {price}")
        item["price"] = price
        return item
```

Enable with `ITEM_PIPELINES = {"myproj.pipelines.ValidatePipeline": 300}`.
Drops are counted in stats (`item_dropped_count`); put them in the summary.
Export with `-O items.jsonl` (overwrite) or `FEEDS` (see references).

## JavaScript-rendered pages

Scrapy does not run JavaScript. First look for the JSON endpoint the page
calls, or JSON embedded in the HTML. Only then consider `scrapy-playwright`
(a separate dependency and a heavier setup).

## When the project already has an HTTP client

If a project owns rate limiting, budgets or proxy rules, Scrapy's downloader
must not open a second network path. Either parse responses that client
already fetched (`Selector(text=...)` or an `HtmlResponse`), or route Scrapy
through a custom `DOWNLOAD_HANDLERS` entry that calls that client. Both are
in `references/own-http-client.md`.

## Testing

Offline only: build an `HtmlResponse` from a saved fixture and call the
callback; test pipelines as plain functions; `scrapy check` runs
docstring contracts (they need the network, so keep them for CI that
allows it). See `references/testing.md` and `scripts/smoke.py`.
