# Politeness, retries, caching, stop rules, incremental runs

Source: https://docs.scrapy.org/en/latest/topics/settings.html,
https://docs.scrapy.org/en/latest/topics/autothrottle.html,
https://docs.scrapy.org/en/latest/topics/downloader-middleware.html,
https://docs.scrapy.org/en/latest/topics/extensions.html,
https://docs.scrapy.org/en/latest/topics/jobs.html

Defaults in 2.20.0 (verify with `scrapy settings --get NAME`):
`ROBOTSTXT_OBEY=False`, `DOWNLOAD_DELAY=0`, `CONCURRENT_REQUESTS_PER_DOMAIN=8`,
`AUTOTHROTTLE_ENABLED=False`, `RETRY_TIMES=2`, `HTTPCACHE_ENABLED=False`,
`RANDOMIZE_DOWNLOAD_DELAY=True`, `RETRY_HTTP_CODES=[408,429,500,502,503,504,522,524]`.
A bare `runspider` is therefore impolite: always set the block above.

## Politeness

- `ROBOTSTXT_OBEY=True`: fetches robots.txt first and drops disallowed
  requests. Set a descriptive `USER_AGENT` with a contact URL.
- `DOWNLOAD_DELAY` is per download slot (domain). `CONCURRENT_REQUESTS_PER_DOMAIN=1`
  plus a delay is the gentle baseline.
- AutoThrottle adapts the delay to server latency. Tune with
  `AUTOTHROTTLE_START_DELAY`, `AUTOTHROTTLE_MAX_DELAY`,
  `AUTOTHROTTLE_TARGET_CONCURRENCY` (raise only if the site is yours).
  `DOWNLOAD_DELAY` is its floor.

## Retries and 429

`RetryMiddleware` re-requests the codes in `RETRY_HTTP_CODES` up to
`RETRY_TIMES`, plus network errors. In 2.20.0 it does not read
`Retry-After` (no reference to it in the package source); AutoThrottle slows
down from latency only. To honor the header, write a downloader middleware whose
`process_response` sees a 429/503 with `Retry-After` and raises
`CloseSpider("rate_limited")` (the safe default for an agent: stop and
report). Waiting is harder to get right, since the delay is per download
slot.

## HTTP cache (development)

`HTTPCACHE_ENABLED=True` stores responses under `.scrapy/httpcache`; reruns
replay them with no network. Keep it off in production runs. For stable
replay use `HTTPCACHE_POLICY="scrapy.extensions.httpcache.DummyPolicy"` and
`HTTPCACHE_EXPIRATION_SECS=0`. Never put tokens in URLs: they end up in
cache keys and logs.

## Stop rules (CloseSpider extension)

| Setting | Stops after |
|---|---|
| `CLOSESPIDER_PAGECOUNT` | N responses downloaded |
| `CLOSESPIDER_ITEMCOUNT` | N items passed the pipelines |
| `CLOSESPIDER_TIMEOUT` | N seconds |
| `CLOSESPIDER_ERRORCOUNT` | N errors |
| `CLOSESPIDER_PAGECOUNT_NO_ITEM` / `_TIMEOUT_NO_ITEM` | N pages / seconds without a new item |

`0` means no limit. The finish reason lands in stats
(`finish_reason`: `finished`, `closespider_pagecount`, ...). From a
callback: `raise CloseSpider("found")` when the data is in.

## Run summary

```python
def closed(self, reason):
    s = self.crawler.stats.get_stats()
    self.logger.info(
        "reason=%s pages=%s items=%s dropped=%s errors=%s",
        reason,
        s.get("response_received_count"),
        s.get("item_scraped_count"),
        s.get("item_dropped_count"),
        s.get("log_count/ERROR"),
    )
```

## Incremental runs

- `JOBDIR=crawls/run1`: persists the scheduler queue, the seen-requests set
  and `spider.state`. Ctrl-C once for a clean stop; rerun with the same
  JOBDIR to resume. One JOBDIR per run; do not share it across spiders.
- The dupefilter drops repeat URLs by request fingerprint. Canonicalize URLs
  so equal pages match: strip tracking params and fragments, sort query
  parameters (`w3lib.url.canonicalize_url` is what the fingerprint uses).
  Pass `dont_filter=True` only on purpose.
- For cross-run dedupe store seen keys (sku, canonical URL) in a file or
  SQLite and check them in a pipeline.
