#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = [
#     "pytest>=8.0",
# ]
# ///
"""Tests for scripts/view.py.

Run with:  uv run scripts/test_view.py

A fake `zen-inbox` on PATH serves JSON from a temp folder; HOME and
XDG_CACHE_HOME point into the temp root, so nothing touches the real cache or
inbox database.
"""

from __future__ import annotations

import importlib.util
import json
import re
import sys
from pathlib import Path

import pytest

_spec = importlib.util.spec_from_file_location(
    "view", Path(__file__).parent / "view.py"
)
assert _spec is not None and _spec.loader is not None
view = importlib.util.module_from_spec(_spec)
sys.modules["view"] = view
_spec.loader.exec_module(view)

FAKE_INBOX = """#!/bin/sh
d="$FAKE_DIR"
case "$1" in
attachments) f="$d/att-$2.json" ;;
show) f="$d/show-$2.json" ;;
notes) f="$d/notes.json" ;;
*) echo "bad command" >&2; exit 64 ;;
esac
if [ ! -f "$f" ]; then echo "no such id $2" >&2; exit 2; fi
cat "$f"
"""

PNG = bytes.fromhex(
    "89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c489"
    "0000000d4944415478da63f8cfc0f01f0005000201a5f645400000000049454e44ae426082"
)


class Env:
    def __init__(self, root: Path, mp: pytest.MonkeyPatch) -> None:
        self.root = root
        self.fake = root / "fake"
        self.files = root / "files"
        self.fake.mkdir()
        self.files.mkdir()
        bindir = root / "bin"
        bindir.mkdir()
        exe = bindir / "zen-inbox"
        exe.write_text(FAKE_INBOX)
        exe.chmod(0o755)
        (root / "home").mkdir()
        mp.setenv("PATH", f"{bindir}:/usr/bin:/bin")
        mp.setenv("FAKE_DIR", str(self.fake))
        mp.setenv("HOME", str(root / "home"))
        mp.setenv("XDG_CACHE_HOME", str(root / "home" / ".cache"))
        mp.setenv("ZEN_FLOW_DB", str(root / "flow.db"))

    def attach(self, inbox_id: str, items: list[dict[str, object]]) -> None:
        (self.fake / f"att-{inbox_id}.json").write_text(json.dumps(items))

    def file(self, name: str, data: bytes | str = PNG) -> Path:
        p = self.files / name
        if isinstance(data, str):
            p.write_text(data, encoding="utf-8")
        else:
            p.write_bytes(data)
        return p

    def att(
        self, name: str, kind: str = "image", n: int = 1, **kw: object
    ) -> dict[str, object]:
        path = kw.pop("path", None) or str(self.files / name)
        return {
            "id": n,
            "kind": kind,
            "name": name,
            "path": path,
            "bytes": 1,
            "missing": False,
            **kw,
        }

    def lib(self, text: str) -> None:
        d = self.root / "home" / ".cache" / "zen" / "vendor" / "mermaid"
        d.mkdir(parents=True)
        (d / "mermaid.min.js").write_text(text, encoding="utf-8")

    def build(self, ident: str) -> str:
        out = self.root / "out.html"
        code = view.main([ident, "--no-open", "--out", str(out)])
        assert code == 0
        return out.read_text(encoding="utf-8")


@pytest.fixture
def env(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Env:
    return Env(tmp_path, monkeypatch)


def ask_json(**kw: object) -> str:
    base = {"id": "1399.1", "task": "1399", "title": "Pick one", "question": "Which?"}
    return json.dumps({**base, **kw})


def test_before_after_pair_side_by_side(env: Env) -> None:
    env.file("list-before.png")
    env.file("list-after.png")
    env.attach(
        "1399.1", [env.att("list-before.png", n=1), env.att("list-after.png", n=2)]
    )
    (env.fake / "show-1399.1.json").write_text(ask_json())
    page = env.build("d1399.1")
    assert page.count('class="pair"') == 1
    assert page.index("before") < page.index(">after<")
    assert "<figcaption>list</figcaption>" in page
    assert page.count("<img ") == 2


@pytest.mark.parametrize("sep", ["-", "_"])
def test_pair_separators_and_order(env: Env, sep: str) -> None:
    env.file(f"x{sep}after.png")
    env.file(f"x{sep}before.jpg")
    env.attach(
        "n3",
        [env.att(f"x{sep}after.png", n=1), env.att(f"x{sep}before.jpg", n=2)],
    )
    (env.fake / "notes.json").write_text("[]")
    page = env.build("n3")
    assert page.count('class="pair"') == 1
    assert page.index(">before<") < page.index(">after<")


def test_lone_before_is_a_plain_figure(env: Env) -> None:
    env.file("x-before.png")
    env.attach("n3", [env.att("x-before.png")])
    (env.fake / "notes.json").write_text("[]")
    page = env.build("n3")
    assert 'class="pair"' not in page
    assert "<figcaption>x before</figcaption>" in page


def test_caption_from_name_and_non_ascii_spaces(env: Env) -> None:
    name = "tela inicial_é ü.png"
    env.file(name)
    env.attach("n3", [env.att(name)])
    (env.fake / "notes.json").write_text("[]")
    page = env.build("n3")
    assert "<figcaption>tela inicial é ü</figcaption>" in page
    assert "data:image/png;base64," in page


def test_missing_file_is_a_placeholder_and_rest_renders(env: Env) -> None:
    env.file("ok.png")
    env.attach(
        "n3",
        [
            env.att("gone.png", n=1, missing=True),
            env.att("vanished.png", n=2),
            env.att("ok.png", n=3),
        ],
    )
    (env.fake / "notes.json").write_text("[]")
    page = env.build("n3")
    assert "missing: gone.png" in page
    assert "missing: vanished.png" in page
    assert page.count("<img ") == 1


def test_no_attachments_says_so(env: Env) -> None:
    env.attach("n3", [])
    (env.fake / "notes.json").write_text("[]")
    assert "no pictures on this item" in env.build("n3")


def test_mermaid_fence_in_note_body_extracted(env: Env) -> None:
    env.lib("window.mermaid={};/*LIB*/")
    body = "Intro\n\n```mermaid\ngraph TD\n  A-->B\n```\n\nOutro"
    (env.fake / "notes.json").write_text(
        json.dumps([{"id": "n3", "title": "T", "body": body}])
    )
    env.attach("n3", [])
    page = env.build("n3")
    assert '<pre class="mermaid">graph TD\n  A--&gt;B</pre>' in page
    assert "```" not in page
    assert "Intro" in page and "Outro" in page
    assert "/*LIB*/" in page


def test_mermaid_fence_in_ask_body(env: Env) -> None:
    env.lib("window.mermaid={};")
    body = "```mermaid\nflowchart LR\n A-->B\n```"
    (env.fake / "show-1399.1.json").write_text(ask_json(body=body))
    env.attach("1399.1", [])
    assert 'class="mermaid"' in env.build("d1399.1")


def test_unsupported_extension_is_not_called_missing(env: Env) -> None:
    env.file("scan.bmp")
    env.attach("n3", [env.att("scan.bmp")])
    (env.fake / "notes.json").write_text("[]")
    page = env.build("n3")
    assert "unsupported: scan.bmp" in page
    assert "missing:" not in page


def test_crlf_body_fence_extracted(env: Env) -> None:
    env.lib("window.mermaid={};")
    body = "A\r\n```mermaid\r\ngraph TD\r\n A-->B\r\n```\r\nB"
    (env.fake / "notes.json").write_text(json.dumps([{"id": "n3", "body": body}]))
    env.attach("n3", [])
    page = env.build("n3")
    assert 'class="mermaid"' in page
    assert "```" not in page


def test_diagram_attachment_without_lib_shows_source(env: Env) -> None:
    env.file("flow.mmd", "graph TD\n A-->B\n")
    env.attach("n3", [env.att("flow.mmd", kind="diagram")])
    (env.fake / "notes.json").write_text("[]")
    page = env.build("n3")
    assert '<pre class="src">graph TD' in page
    assert "mermaid not installed: run ./link-bin" in page
    assert "<script" not in page


def test_library_not_inlined_without_diagrams(env: Env) -> None:
    env.lib("window.mermaid={};/*LIB*/")
    env.file("a.png")
    env.attach("n3", [env.att("a.png")])
    (env.fake / "notes.json").write_text("[]")
    page = env.build("n3")
    assert "/*LIB*/" not in page
    assert "script-src 'none'" in page


def test_script_end_in_library_and_diagram_cannot_close_block(env: Env) -> None:
    env.lib('var s="</script><b>";var t="</SCRIPT >";/* <!-- <script> */')
    env.file("evil.mmd", 'graph TD\n A["</script><script>alert(1)</script>"]-->B\n')
    env.attach("n3", [env.att("evil.mmd", kind="diagram")])
    (env.fake / "notes.json").write_text("[]")
    page = env.build("n3")
    assert len(re.findall(r"</script", page, re.IGNORECASE)) == 1
    assert page.count("<script>") == 2  # the block and one inside the library text
    assert page.rstrip().endswith("</script></body></html>")
    assert "<!--" not in page


def test_hostile_title_and_names_are_escaped(env: Env) -> None:
    env.file("a.png")
    hostile = '<img src=x onerror=alert(1)>"&'
    (env.fake / "show-1399.1.json").write_text(
        ask_json(title=hostile, question="<script>x</script>", session_name="<b>")
    )
    env.attach("1399.1", [env.att("a.png"), env.att("<i>.png", n=2, missing=True)])
    page = env.build("d1399.1")
    assert "<img src=x" not in page
    assert "&lt;img src=x onerror=alert(1)&gt;&quot;&amp;" in page
    assert "<script>x" not in page
    assert "<i>.png" not in page
    assert "&lt;i&gt;.png" in page


def test_no_network_references_and_csp(env: Env) -> None:
    env.file("a.png")
    env.attach("n3", [env.att("a.png")])
    (env.fake / "notes.json").write_text("[]")
    page = env.build("n3")
    assert not re.search(r"""(src|href|action)\s*=\s*["']?(https?:)?//""", page)
    assert "default-src 'none'" in page
    assert "img-src data:" in page


def test_deterministic(env: Env) -> None:
    env.file("a-before.png")
    env.file("a-after.png")
    env.attach("n3", [env.att("a-before.png"), env.att("a-after.png", n=2)])
    (env.fake / "notes.json").write_text(
        json.dumps([{"id": "n3", "title": "T", "body": "b"}])
    )
    assert env.build("n3") == env.build("n3")


def test_default_output_path_and_stdout(
    env: Env, capsys: pytest.CaptureFixture[str]
) -> None:
    env.attach("1399.1", [])
    (env.fake / "show-1399.1.json").write_text(ask_json())
    assert view.main(["1399.1", "--no-open"]) == 0
    out = Path(capsys.readouterr().out.strip())
    assert out == env.root / "home" / ".cache" / "zen" / "view" / "d1399.1.html"
    assert out.read_text(encoding="utf-8").startswith("<!DOCTYPE html>")


def test_note_header_uses_note_fields(env: Env) -> None:
    (env.fake / "notes.json").write_text(
        json.dumps(
            [
                {"id": "n2", "title": "other"},
                {"id": "n3", "task": "77", "title": "Done", "body": "all good"},
            ]
        )
    )
    env.attach("n3", [])
    page = env.build("n3")
    assert "<h1>Done</h1>" in page
    assert "#77" in page and "all good" in page
    assert "other" not in page


def test_unreadable_show_still_builds_the_pictures(env: Env) -> None:
    env.file("a.png")
    env.attach("1399.1", [env.att("a.png")])
    page = env.build("d1399.1")
    assert "<img " in page
    assert "<h1>d1399.1</h1>" in page


def test_unknown_id_exits_2_with_message(
    env: Env, capsys: pytest.CaptureFixture[str]
) -> None:
    assert view.main(["n99", "--no-open", "--out", str(env.root / "o.html")]) == 2
    assert "no such id" in capsys.readouterr().err
    assert not (env.root / "o.html").exists()


def test_bad_id_exits_2(env: Env) -> None:
    assert view.main(["wat", "--no-open"]) == 2


def test_attachments_not_json_exits_2(env: Env) -> None:
    (env.fake / "att-n3.json").write_text("nope")
    assert view.main(["n3", "--no-open", "--out", str(env.root / "o.html")]) == 2


@pytest.mark.parametrize(
    ("raw", "want"),
    [
        ("d1399.1", ("ask", "1399.1")),
        ("1399.1", ("ask", "1399.1")),
        ("n12", ("note", "n12")),
        ("12", ("note", "n12")),
    ],
)
def test_parse_id(raw: str, want: tuple[str, str]) -> None:
    assert view.parse_id(raw) == want


def test_open_uses_single_argv(env: Env, monkeypatch: pytest.MonkeyPatch) -> None:
    calls: list[list[str]] = []

    class R:
        returncode = 0
        stderr = ""

    def fake_run(argv: list[str], **_: object) -> R:
        calls.append(argv)
        return R()

    monkeypatch.setattr(view.subprocess, "run", fake_run)
    out = env.root / "a b ü.html"
    view.open_page(out)
    assert calls == [[calls[0][0], str(out)]]


if __name__ == "__main__":
    sys.exit(pytest.main([__file__, "-q", *sys.argv[1:]]))
