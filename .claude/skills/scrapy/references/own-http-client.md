# A project that owns its HTTP client

Source: https://docs.scrapy.org/en/latest/topics/settings.html#download-handlers,
https://docs.scrapy.org/en/latest/topics/request-response.html,
https://docs.scrapy.org/en/latest/topics/selectors.html

If a codebase already has an HTTP client with its own rate limiter, budgets,
proxy or auth rules, Scrapy's downloader must not open a second path to the
network. Pick one.

## A. Parse what the client already fetched (simplest)

Do not run a crawl at all. Reuse Scrapy only for its selectors:

```python
from scrapy.selector import Selector

html = await client.get(url)            # the project's client
sel = Selector(text=html)
rows = [
    {"sku": li.attrib["data-sku"], "name": li.css("a::text").get()}
    for li in sel.css("li.product")
]
```

Or wrap it as a response to reuse a spider's callback unchanged:

```python
from scrapy.http import HtmlResponse
response = HtmlResponse(url=url, body=html_bytes, encoding="utf-8")
items = list(CatalogSpider().parse(response))
```

You keep the project's pacing; you lose Scrapy's scheduler, dedupe and
stop rules, so apply those in the calling code.

## B. Route Scrapy through the client (a download handler)

`DOWNLOAD_HANDLERS` maps a URL scheme to a handler class; the handler's
`download_request` returns the `Response`. All requests, including
robots.txt, then go through the project's client.

```python
from scrapy.core.downloader.handlers.base import BaseDownloadHandler
from scrapy.http import HtmlResponse, Request

class ClientHandler(BaseDownloadHandler):
    async def download_request(self, request: Request):
        body = await my_client.get(request.url)   # bytes
        return HtmlResponse(request.url, body=body, encoding="utf-8")

custom_settings = {
    "DOWNLOAD_HANDLERS": {
        "http": "myproj.scrapy_bridge.ClientHandler",
        "https": "myproj.scrapy_bridge.ClientHandler",
    },
    # the client owns pacing, so keep Scrapy from stacking its own on top:
    "DOWNLOAD_DELAY": 0,
    "AUTOTHROTTLE_ENABLED": False,
    "CONCURRENT_REQUESTS_PER_DOMAIN": 1,
}
```

Notes:
- `BaseDownloadHandler` exists in 2.20; the handler can also be any class
  with `from_crawler` and `async download_request(request)`.
- Map the client's errors to Scrapy ones (raise `scrapy.exceptions.IgnoreRequest`
  or let a `TimeoutError` through for the retry middleware).
- Scrapy runs on asyncio only if `TWISTED_REACTOR` is the asyncio reactor
  (the project template sets it). An `async` client that needs asyncio must
  have it. Check the reactor before mixing.
- A budget (max requests, spend) belongs in the client; also set
  `CLOSESPIDER_PAGECOUNT` so Scrapy stops first.

`scripts/smoke.py::test_custom_handler` exercises this shape offline.
