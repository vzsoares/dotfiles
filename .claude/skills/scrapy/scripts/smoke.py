"""Offline smoke test for the snippets in SKILL.md and references/.

    uv run --with scrapy python smoke.py
"""

import asyncio
import tempfile
from pathlib import Path

import scrapy
from scrapy.crawler import CrawlerProcess
from scrapy.exceptions import DropItem
from scrapy.http import HtmlResponse, Request
from scrapy.selector import Selector

HERE = Path(__file__).parent
HTML = (HERE / "fixture.html").read_bytes()


def fixture_response(url="https://example.com/catalog"):
    return HtmlResponse(url=url, body=HTML, encoding="utf-8")


class ProductItem(scrapy.Item):
    sku = scrapy.Field()
    name = scrapy.Field()
    price = scrapy.Field()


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


class CatalogSpider(scrapy.Spider):
    name = "catalog"
    custom_settings = {
        "ROBOTSTXT_OBEY": False,  # file:// has no robots.txt
        "CLOSESPIDER_PAGECOUNT": 5,
        "CLOSESPIDER_ITEMCOUNT": 50,
        "CLOSESPIDER_TIMEOUT": 60,
        "ITEM_PIPELINES": {"__main__.ValidatePipeline": 300},
        "LOG_LEVEL": "WARNING",
        "TELNETCONSOLE_ENABLED": False,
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
        # rel="next" is absent on the last page: follow() ignores None
        yield from response.follow_all(css="a[rel=next]::attr(href)")

    def closed(self, reason):
        stats = self.crawler.stats.get_stats()
        self.logger.warning("pages=%d reason=%s", self.pages, reason)
        self.summary = {"pages": self.pages, "reason": reason, "stats": stats}


def test_selectors():
    r = fixture_response()
    assert r.css("title::text").get() == "Catalog"
    assert r.xpath("//li[@data-sku='W-2']//span/text()").get() == "$99.00"
    assert r.css("li.product::attr(data-sku)").getall() == ["W-1", "W-2", "W-3"]
    assert r.urljoin("item1.html") == "https://example.com/item1.html"
    sel = Selector(text=HTML.decode())  # parse HTML a project's own client fetched
    assert sel.css(".price::text").re_first(r"[\d.]+") == "10.50"


def test_pipeline():
    pipe = ValidatePipeline()
    assert pipe.process_item({"price": "$10.50"})["price"] == 10.5
    for bad in ("n/a", "$0", "$20000"):
        try:
            pipe.process_item({"price": bad})
        except DropItem:
            continue
        raise AssertionError(bad)


def test_offline_crawl():
    """Real crawl of a file:// URL: stop rules, pipeline, closed()."""
    with tempfile.TemporaryDirectory() as d:
        page = Path(d) / "page1.html"
        page.write_bytes(HTML)
        (Path(d) / "page2.html").write_bytes(
            HTML.replace(b'<a rel="next" href="page2.html">Next</a>', b"")
        )
        out = Path(d) / "items.jsonl"
        process = CrawlerProcess(
            {
                "FEEDS": {str(out): {"format": "jsonlines", "overwrite": True}},
                "FEED_MODE": "create",
                "LOG_LEVEL": "WARNING",
            }
        )
        crawler = process.create_crawler(CatalogSpider)
        process.crawl(crawler, start=page.as_uri())
        process.start()
        lines = out.read_text().splitlines()
        spider_pages = crawler.spider.pages
        reason = crawler.stats.get_value("finish_reason")
    assert spider_pages == 2, spider_pages
    assert len(lines) == 4, lines  # 2 valid items per page, "n/a" dropped
    assert reason == "finished", reason


def test_custom_handler():
    from scrapy.core.downloader.handlers.base import BaseDownloadHandler

    class ClientHandler(BaseDownloadHandler):
        """Routes Scrapy through the project's own HTTP client."""

        async def download_request(self, request: Request):
            body = HTML  # a real handler awaits client.get(request.url) here
            return HtmlResponse(request.url, body=body, encoding="utf-8")

    h = ClientHandler(crawler=None)
    resp = asyncio.run(h.download_request(Request("https://example.com/")))
    assert resp.css("title::text").get() == "Catalog"


if __name__ == "__main__":
    test_selectors()
    test_pipeline()
    test_custom_handler()
    test_offline_crawl()  # last: the reactor cannot restart
    print("scrapy smoke OK")
