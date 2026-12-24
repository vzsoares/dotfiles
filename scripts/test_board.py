#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = [
#     "typer>=0.12",
#     "pytest>=8.0",
# ]
# ///
"""Tests for scripts/board.py. The HTTP transport is a fake; nothing hits Notion.

Run with:  uv run scripts/test_board.py
"""

from __future__ import annotations

import importlib.util
import json
import sqlite3
import sys
from dataclasses import dataclass, field
from datetime import date, timedelta
from pathlib import Path

import pytest
from typer.testing import CliRunner

_spec = importlib.util.spec_from_file_location(
    "board", Path(__file__).parent / "board.py"
)
assert _spec is not None and _spec.loader is not None
board = importlib.util.module_from_spec(_spec)
sys.modules["board"] = board
_spec.loader.exec_module(board)

Json = dict[str, object]

# Built at runtime so no literal Notion-shaped ID sits in this public file.
PAGE = "ab" * 16
DASHED = "-".join((PAGE[:8], PAGE[8:12], PAGE[12:16], PAGE[16:20], PAGE[20:]))
ME = "11" * 16
WORK = "22" * 16
APPROVA = "44" * 16
OTHER = "cd" * 16
TOKEN = "secret-" + "token-value"
TODAY = date.today().isoformat()


@pytest.mark.parametrize(
    ("base", "used"),
    [
        ("http://127.0.0.1:8080", True),
        ("http://localhost:1@evil.example", False),
        ("http://localhost:1.evil.example", False),
    ],
)
def test_api_override_is_loopback_only(
    monkeypatch: pytest.MonkeyPatch, base: str, used: bool
) -> None:
    monkeypatch.setenv("ZEN_NOTION_API", base)
    assert (board.api_base() == base + "/v1") is used


# == Fixtures ================================================================ #


@dataclass
class Fake:
    """A scripted Notion: answers requests in order and records them."""

    responses: list[tuple[int, Json, dict[str, str]]] = field(default_factory=list)
    calls: list[tuple[str, str, Json]] = field(default_factory=list)
    auth: list[str] = field(default_factory=list)

    def push(self, body: Json, status: int = 200, **headers: str) -> None:
        self.responses.append((status, body, headers))

    def __call__(
        self, method: str, url: str, data: bytes | None, headers: dict[str, str]
    ) -> tuple[int, dict[str, str], bytes]:
        body = board.obj(json.loads(data)) if data else {}
        self.calls.append((method, url.removeprefix(board.API), body))
        self.auth.append(headers["Authorization"])
        status, payload, hdrs = self.responses.pop(0)
        return status, hdrs, json.dumps(payload).encode()


def write_vault(
    home: Path, groups: bool = True, next_order: list[str] | None = None
) -> None:
    vault = home / "vault"
    (vault / "config").mkdir(parents=True)
    (home / ".claude").mkdir()
    (home / ".claude" / "second-brain.json").write_text(
        json.dumps({"vault": str(vault)})
    )
    config: Json = {
        "board": {"tasks_data_source": "collection://ds-tasks"},
        "projects": [
            {"name": "Me", "page_id": ME},
            {"name": "Work", "page_id": WORK},
            {"name": "Approva", "page_id": APPROVA},
        ],
    }
    if groups:
        config["agent_groups"] = {"office": "Work"}
    if next_order is not None:
        config["next_order"] = next_order
    (vault / "config" / "zen-flow.json").write_text(json.dumps(config))


@pytest.fixture
def fake(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Fake:
    write_vault(tmp_path)
    monkeypatch.setenv("HOME", str(tmp_path))
    monkeypatch.setenv("NOTION_TOKEN", TOKEN)
    for name in (*board.AGENT_ENV, "ZEN_ROLE", "ZEN_FLOW_DB"):
        monkeypatch.delenv(name, raising=False)
    f = Fake()
    monkeypatch.setattr(board, "transport", f)
    monkeypatch.setattr(board, "sleep", lambda _s: None)
    return f


def page(
    num: int,
    status: str = "",
    *,
    page_id: str = PAGE,
    project: str = ME,
    due: str = "",
    edited: str = "2026-11-01T00:00:00.000Z",
    created: str = "2026-10-01T00:00:00.000Z",
    tags: tuple[str, ...] = (),
    priority: str = "",
    related: tuple[str, ...] = (),
) -> Json:
    return {
        "id": page_id,
        "url": f"https://app.notion.com/p/{page_id}",
        "last_edited_time": edited,
        "created_time": created,
        "properties": {
            board.TITLE: {"title": [{"plain_text": f"task {num}"}]},
            board.STATUS: {"select": {"name": status} if status else None},
            board.UNIQUE_ID: {"unique_id": {"number": num, "prefix": None}},
            board.PROJECT: {"relation": [{"id": project}]},
            board.TAGS: {"multi_select": [{"name": t} for t in tags]},
            board.DUE: {"date": {"start": due} if due else None},
            board.PRIORITY: {"select": {"name": priority} if priority else None},
            board.RELATED: {"relation": [{"id": r} for r in related]},
        },
    }


def results(*pages: Json, cursor: str = "") -> Json:
    return {"results": list(pages), "has_more": bool(cursor), "next_cursor": cursor}


def run(*args: str) -> tuple[int, str, str]:
    res = CliRunner().invoke(board.app, list(args))
    return res.exit_code, res.stdout, res.stderr


# == Task resolution ========================================================= #


@pytest.mark.parametrize("ref", ["570", "#570"])
def test_resolves_task_numbers_by_unique_id(fake: Fake, ref: str) -> None:
    fake.push(results(page(570)))
    client, cfg = board.connect()
    assert board.resolve(client, cfg, ref) == PAGE
    method, path, body = fake.calls[0]
    assert (method, path) == ("POST", "/data_sources/ds-tasks/query")
    assert body["filter"] == {"property": "ID", "unique_id": {"equals": 570}}


@pytest.mark.parametrize(
    "ref",
    [
        f"https://app.notion.com/p/{PAGE}?pvs=204",
        f"https://www.notion.so/Fix-deadbeef-cafe-{PAGE}",
        f"https://www.notion.so/ws/{WORK}?v={ME}&p={PAGE}",
        f"www.notion.so/Fix-{PAGE}",
        DASHED,
        PAGE,
        PAGE.upper(),
    ],
)
def test_resolves_urls_and_uuids_without_http(fake: Fake, ref: str) -> None:
    client, cfg = board.connect()
    assert board.resolve(client, cfg, ref) == PAGE
    assert fake.calls == []


def test_unknown_number_exits_2(fake: Fake) -> None:
    fake.push(results())
    code, _, err = run("start", "999")
    assert code == board.EXIT_USAGE
    assert "no task #999" in err


def test_garbage_ref_exits_2(fake: Fake) -> None:
    code, _, _ = run("start", "not-a-task")
    assert code == board.EXIT_USAGE


# == check =================================================================== #


def statuses_in(filter_: object) -> list[object]:
    return [
        board.obj(board.obj(c).get("select")).get("equals")
        for c in board.arr(board.obj(filter_).get("or"))
    ]


def test_check_filters_open_statuses_without_urgent(fake: Fake) -> None:
    for _ in range(3):
        fake.push(results())
    code, out, _ = run("check")
    assert (code, out.splitlines()[0]) == (0, "nothing open")
    names = statuses_in(fake.calls[0][2]["filter"])
    assert {board.IN_PROGRESS, board.TODO, board.BLOCKED, None} <= set(names)
    assert len(fake.calls) == 3


def test_check_follows_pagination(fake: Fake) -> None:
    fake.push(results(page(1, board.TODO, due="2026-12-01"), cursor="c2"))
    fake.push(results(page(2, board.IN_PROGRESS, project=WORK)))
    fake.push(results())
    fake.push(results())
    code, out, _ = run("check")
    assert code == 0
    assert fake.calls[1][2]["start_cursor"] == "c2"
    assert "start_cursor" not in fake.calls[0][2]
    assert out.splitlines()[:2] == [
        "#2  In Progress  Work  task 2",
        f"#1  {board.TODO}  Me  task 1  (due 2026-12-01)",
    ]


def test_check_json_shape_and_unmapped_project(fake: Fake) -> None:
    fake.push(results(page(3, project="33" * 16, tags=("Human Only",))))
    code, out, _ = run("check", "--json")
    assert code == 0
    (task,) = json.loads(out)
    assert set(task) == {
        "id",
        "title",
        "status",
        "project",
        "tags",
        "priority",
        "related",
        "due",
        "last_edited",
        "url",
    }
    assert (task["status"], task["project"], task["tags"]) == (
        "Inbox",
        "?",
        ["Human Only"],
    )
    assert (task["priority"], task["related"]) == (None, [])


def test_check_shows_priority_and_related_ids(fake: Fake) -> None:
    fake.push(results(page(4, board.TODO, priority="High", related=(WORK,))))
    fake.push(results())
    fake.push(results())
    code, out, _ = run("check")
    assert (code, out.splitlines()[0]) == (0, f"#4  {board.TODO}  Me  [High]  task 4")
    fake.push(results(page(4, board.TODO, priority="Low", related=(WORK, ME))))
    (task,) = json.loads(run("check", "--json")[1])
    assert (task["priority"], task["related"]) == ("Low", [WORK, ME])


# == next ==================================================================== #


def pick(fake: Fake, *pages: Json) -> tuple[int, str]:
    fake.push(results(*pages))
    code, out, _ = run("next", "--json")
    assert code == 0
    data = board.obj(json.loads(out))
    task = board.obj(data.get("task"))
    num = task.get("id")
    return (num if isinstance(num, int) else 0), board.text(data.get("reason"))


def test_next_in_progress_beats_todo_even_when_high(fake: Fake) -> None:
    todo = page(1, board.TODO, due="2026-11-11", priority="High")
    doing = page(2, board.IN_PROGRESS)
    assert pick(fake, todo, doing)[0] == 2


def test_next_todo_orders_by_priority_then_due_then_oldest(fake: Fake) -> None:
    none = page(1, board.TODO, due="2026-11-01")
    low = page(2, board.TODO, priority="Low", due="2026-11-01")
    med_late = page(3, board.TODO, priority="Medium", due="2026-12-01")
    med_soon = page(4, board.TODO, priority="Medium", due="2026-11-05")
    high = page(5, board.TODO, priority="High")
    assert pick(fake, none, low, med_late, med_soon)[0] == 4
    assert pick(fake, none, low, med_late)[0] == 3
    assert pick(fake, none, low)[0] == 2
    assert pick(fake, none, low, high) == (
        5,
        "High priority; oldest To Do; none has a due date",
    )
    old = page(6, board.TODO, priority="Low", created="2026-01-01T00:00:00.000Z")
    assert pick(fake, low, old)[0] == 2


def test_next_in_progress_prefers_latest_edit(fake: Fake) -> None:
    old = page(1, board.IN_PROGRESS, edited="2026-11-01T00:00:00.000Z")
    new = page(2, board.IN_PROGRESS, edited="2026-11-09T00:00:00.000Z")
    assert pick(fake, old, new)[0] == 2


def test_next_todo_nearest_due_then_undated_last(fake: Fake) -> None:
    undated = page(1, board.TODO, created="2026-01-01T00:00:00.000Z")
    later = page(2, board.TODO, due="2026-12-20")
    sooner = page(3, board.TODO, due="2026-11-20")
    assert pick(fake, undated, later, sooner) == (3, "nearest due date (2026-11-20)")
    newer = page(4, board.TODO, created="2026-06-01T00:00:00.000Z")
    assert pick(fake, newer, undated)[0] == 1


def test_next_never_picks_blocked_or_inbox(fake: Fake) -> None:
    blocked = page(1, board.BLOCKED, edited="2026-11-09T00:00:00.000Z")
    inbox = page(2)
    assert pick(fake, blocked, inbox) == (0, "nothing open")


def test_next_empty_board_prints_nothing_open(fake: Fake) -> None:
    fake.push(results())
    assert run("next") == (0, "nothing open\n", "")


# == next_order and --agent ================================================= #

OLD = "2026-01-01T00:00:00.000Z"
MID = "2026-05-01T00:00:00.000Z"
NEW = "2026-09-01T00:00:00.000Z"


def set_order(home: Path, order: list[str] | None) -> None:
    config = home / "vault" / "config" / "zen-flow.json"
    data = board.obj(json.loads(config.read_text()))
    if order is None:
        data.pop("next_order", None)
    else:
        data["next_order"] = order
    config.write_text(json.dumps(data))


def order_of(fake: Fake, *pages: Json) -> list[object]:
    fake.push(results(*pages))
    code, out, _ = run("check", "--json")
    assert code == 0
    return [board.obj(t).get("id") for t in board.arr(json.loads(out))]


def test_priority_beats_next_order(fake: Fake, tmp_path: Path) -> None:
    set_order(tmp_path, ["approva"])
    me_high = page(1, board.TODO, priority="High", created=NEW)
    approva_med = page(2, board.TODO, priority="Medium", project=APPROVA, created=NEW)
    me_med = page(3, board.TODO, priority="Medium", created=OLD)
    assert order_of(fake, me_med, approva_med, me_high) == [1, 2, 3]


def test_next_order_beats_due_and_age(fake: Fake, tmp_path: Path) -> None:
    set_order(tmp_path, ["Approva"])
    approva = page(1, board.TODO, priority="Medium", project=APPROVA, created=NEW)
    me = page(2, board.TODO, priority="Medium", due="2026-11-01", created=OLD)
    assert pick(fake, me, approva) == (
        1,
        (
            "Medium priority; Approva first at equal priority (next_order); "
            "oldest To Do; none has a due date"
        ),
    )
    fake.push(results(me, approva))
    data = board.obj(json.loads(run("next", "--json")[1]))
    assert data["rule"] == "next_order"


def test_next_order_ties_then_due(fake: Fake, tmp_path: Path) -> None:
    set_order(tmp_path, ["Approva"])
    late = page(1, board.TODO, project=APPROVA, due="2026-12-20", created=OLD)
    soon = page(2, board.TODO, project=APPROVA, due="2026-11-20", created=NEW)
    me_sooner = page(3, board.TODO, due="2026-11-02", created=OLD)
    assert order_of(fake, me_sooner, late, soon) == [2, 1, 3]


def test_next_order_ties_then_oldest(fake: Fake, tmp_path: Path) -> None:
    set_order(tmp_path, ["Approva"])
    new = page(1, board.TODO, project=APPROVA, created=NEW)
    mid = page(2, board.TODO, project=APPROVA, created=MID)
    me_oldest = page(3, board.TODO, created=OLD)
    assert order_of(fake, me_oldest, new, mid) == [2, 1, 3]


def test_unlisted_projects_tie_after_listed(fake: Fake, tmp_path: Path) -> None:
    set_order(tmp_path, ["Approva"])
    work = page(1, board.TODO, project=WORK, created=MID)
    me = page(2, board.TODO, created=OLD)
    approva = page(3, board.TODO, project=APPROVA, created=NEW)
    assert order_of(fake, work, me, approva) == [3, 2, 1]


def test_next_order_accepts_agent_group_keys(fake: Fake, tmp_path: Path) -> None:
    set_order(tmp_path, ["office"])
    me = page(1, board.TODO, created=OLD)
    work = page(2, board.TODO, project=WORK, created=NEW)
    assert order_of(fake, me, work) == [2, 1]


def test_without_next_order_project_is_ignored(fake: Fake, tmp_path: Path) -> None:
    set_order(tmp_path, None)
    approva = page(1, board.TODO, priority="Medium", project=APPROVA, created=NEW)
    me = page(2, board.TODO, priority="Medium", created=OLD)
    assert order_of(fake, approva, me) == [2, 1]


def test_next_json_names_the_deciding_rule(fake: Fake) -> None:
    def rule(*pages: Json) -> object:
        fake.push(results(*pages))
        return board.obj(json.loads(run("next", "--json")[1])).get("rule")

    assert rule(page(1, board.TODO)) == "only"
    assert rule(page(1, board.TODO), page(2, board.IN_PROGRESS)) == "in_progress"
    assert rule(
        page(1, board.IN_PROGRESS, edited=OLD), page(2, board.IN_PROGRESS, edited=NEW)
    ) == ("latest_edit")
    assert rule(page(1, board.TODO, priority="Low"), page(2, board.TODO)) == (
        "priority"
    )
    assert rule(
        page(1, board.TODO, due="2026-11-02"), page(2, board.TODO, created=OLD)
    ) == ("due")
    assert rule(page(1, board.TODO, created=NEW), page(2, board.TODO, created=OLD)) == (
        "oldest"
    )
    fake.push(results())
    assert board.obj(json.loads(run("next", "--json")[1])).get("rule") is None


def test_next_agent_takes_only_todo_without_human_only(fake: Fake) -> None:
    doing = page(1, board.IN_PROGRESS)
    blocked = page(2, board.BLOCKED)
    inbox = page(3)
    human = page(4, board.TODO, priority="High", tags=(board.HUMAN_ONLY,))
    todo = page(5, board.TODO, created=NEW)
    fake.push(results(doing, blocked, inbox, human, todo))
    code, out, _ = run("next", "--agent", "--json")
    assert code == 0
    assert board.obj(board.obj(json.loads(out)).get("task")).get("id") == 5
    fake.push(results(doing, blocked, inbox, human))
    code, out, _ = run("next", "--agent", "--json")
    assert (code, board.obj(json.loads(out)).get("task")) == (0, None)


# == Writes ================================================================== #


def note_text(body: Json) -> tuple[list[object], list[object]]:
    (block,) = board.arr(body["children"])
    paragraph = board.obj(board.obj(block).get("paragraph"))
    rich = board.arr(paragraph.get("rich_text"))
    return [board.obj(board.obj(r).get("text")).get("content") for r in rich], [
        board.obj(board.obj(r).get("annotations")).get("bold") for r in rich
    ]


def test_done_is_one_patch_then_note(fake: Fake) -> None:
    fake.push(results(page(570, board.IN_PROGRESS)))
    fake.push(page(570, board.DONE))
    fake.push({})
    code, out, _ = run("done", "#570", "--note", "v1.2.3-dev.0 · abc1234")
    assert code == 0
    assert out.startswith("#570  ✅ Done")
    patches = [c for c in fake.calls if c[0] == "PATCH" and c[1].startswith("/pages")]
    assert len(patches) == 1
    assert patches[0] == (
        "PATCH",
        f"/pages/{PAGE}",
        {
            "properties": {
                "Status": {"select": {"name": board.DONE}},
                "Conclusion Date": {"date": {"start": TODAY}},
            }
        },
    )
    method, path, body = fake.calls[2]
    assert (method, path) == ("PATCH", f"/blocks/{PAGE}/children")
    assert note_text(body) == (
        [f"{TODAY}:", " v1.2.3-dev.0 · abc1234"],
        [True, None],
    )


def test_done_without_note_skips_the_append(fake: Fake) -> None:
    fake.push(page(570, board.DONE))
    assert run("done", PAGE)[0] == 0
    assert [c[0] for c in fake.calls] == ["PATCH"]


def test_start_sets_in_progress(fake: Fake) -> None:
    fake.push(page(570, board.IN_PROGRESS))
    assert run("start", DASHED)[0] == 0
    assert fake.calls[0][2] == {
        "properties": {"Status": {"select": {"name": board.IN_PROGRESS}}}
    }


def test_note_is_one_bold_dated_paragraph(fake: Fake) -> None:
    fake.push({})
    code, _, _ = run("note", PAGE, "waiting on review")
    assert code == 0
    method, path, body = fake.calls[0]
    assert (method, path) == ("PATCH", f"/blocks/{PAGE}/children")
    assert note_text(body) == ([f"{TODAY}:", " waiting on review"], [True, None])


def test_project_prints_the_mapped_name(fake: Fake) -> None:
    fake.push(results(page(570, project=WORK)))
    assert run("project", "#570") == (0, "Work\n", "")


def test_project_prefers_the_vault_tag(
    fake: Fake, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    path = tmp_path / "vault" / "config" / "zen-flow.json"
    config = json.loads(path.read_text())
    config["projects"][1]["tag"] = "WK"
    path.write_text(json.dumps(config))
    fake.push(results(page(570, project=WORK)))
    code, out, _ = run("project", "570", "--json")
    assert (code, json.loads(out)) == (0, {"id": 570, "project": "Work", "tag": "WK"})


def test_project_is_empty_when_unmapped(fake: Fake) -> None:
    fake.push(results(page(570, project=OTHER)))
    assert run("project", "570") == (0, "\n", "")


def test_project_fails_on_an_api_error(fake: Fake) -> None:
    fake.push({"message": "down"}, status=500)
    fake.push({"message": "down"}, status=500)
    fake.push({"message": "down"}, status=500)
    assert run("project", "570")[0] == board.EXIT_API


@pytest.mark.parametrize(
    ("project", "page_id"), [("me", ME), ("Work", WORK), ("OFFICE", WORK)]
)
def test_add_maps_project_and_prints_id(fake: Fake, project: str, page_id: str) -> None:
    fake.push(page(601, board.TODO))
    code, out, _ = run("add", "new thing", "--project", project)
    assert (code, out) == (0, "601\n")
    method, path, body = fake.calls[0]
    assert (method, path) == ("POST", "/pages")
    assert body["parent"] == {"type": "data_source_id", "data_source_id": "ds-tasks"}
    props = board.obj(body["properties"])
    assert props["☢️ Projeto"] == {"relation": [{"id": page_id}]}
    assert props["Status"] == {"select": {"name": board.TODO}}
    assert "Tags" not in props


def test_add_inbox_and_human_only(fake: Fake) -> None:
    fake.push(page(602))
    code, _, _ = run("add", "idea", "--project", "Me", "--inbox", "--human-only")
    assert code == 0
    props = board.obj(fake.calls[0][2]["properties"])
    assert "Status" not in props
    assert props["Tags"] == {"multi_select": [{"name": "Human Only"}]}


def test_add_human_approval_and_both_tags(fake: Fake) -> None:
    fake.push(page(603))
    code, _, _ = run("add", "ship it", "--project", "Me", "--human-approval")
    assert code == 0
    props = board.obj(fake.calls[0][2]["properties"])
    assert props["Tags"] == {"multi_select": [{"name": "Human Approval"}]}
    fake.push(page(604))
    run("add", "both", "--project", "Me", "--human-only", "--human-approval")
    props = board.obj(fake.calls[1][2]["properties"])
    assert props["Tags"] == {
        "multi_select": [{"name": "Human Only"}, {"name": "Human Approval"}]
    }


def test_check_json_lists_human_approval_tag(fake: Fake) -> None:
    fake.push(results(page(5, tags=("Human Approval",))))
    (task,) = json.loads(run("check", "--json")[1])
    assert task["tags"] == ["Human Approval"]


def test_add_priority_and_related(fake: Fake) -> None:
    fake.push(results(page(570, page_id=PAGE)))
    fake.push(results(page(571, page_id=WORK)))
    fake.push(page(602, board.TODO))
    code, _, _ = run(
        "add", "follow-up", "--project", "Me",
        "--priority", "Medium", "--related", "570", "--related", "#571",
    )  # fmt: skip
    assert code == 0
    props = board.obj(fake.calls[2][2]["properties"])
    assert props["Priority"] == {"select": {"name": "Medium"}}
    assert props["Related Tasks"] == {"relation": [{"id": PAGE}, {"id": WORK}]}


@pytest.mark.parametrize("value", ["high", "HIGH", "urgent"])
def test_add_refuses_high_and_junk_before_any_call(fake: Fake, value: str) -> None:
    code, _, err = run("add", "x", "--project", "Me", "--priority", value)
    assert code == board.EXIT_USAGE
    assert fake.calls == []
    if value != "urgent":
        assert "High is the user's; set it in Notion" in err


def test_add_unknown_project_lists_valid_names(fake: Fake) -> None:
    code, _, err = run("add", "x", "--project", "nope")
    assert code == board.EXIT_USAGE
    assert "valid: Approva, Me, office, Work" in err
    assert fake.calls == []


def test_add_without_agent_groups_takes_names_only(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    write_vault(tmp_path, groups=False)
    monkeypatch.setenv("HOME", str(tmp_path))
    cfg = board.load_config()
    assert cfg.project_id("work") == WORK
    with pytest.raises(board.BoardError):
        cfg.project_id("office")


# == The gate on add ========================================================= #


@pytest.fixture
def db(tmp_path: Path, monkeypatch: pytest.MonkeyPatch, fake: Fake) -> Path:
    path = tmp_path / "zen-flow.db"
    with sqlite3.connect(path) as conn:
        conn.execute("PRAGMA user_version = 18")
    monkeypatch.setenv("ZEN_FLOW_DB", str(path))
    return path


def rows(path: Path) -> list[Json]:
    conn = sqlite3.connect(path)
    conn.row_factory = sqlite3.Row
    try:
        found = conn.execute("SELECT * FROM task_proposals ORDER BY id")
        return [dict(r) for r in found]
    except sqlite3.OperationalError:
        return []
    finally:
        conn.close()


def as_agent(monkeypatch: pytest.MonkeyPatch, role: str = "worker") -> None:
    monkeypatch.setenv("CLAUDECODE", "1")
    if role:
        monkeypatch.setenv("ZEN_ROLE", role)


def propose(title: str, *extra: str, project: str = "Me") -> None:
    args = ["add", title, "--project", project, "--why", "w", *extra]
    res = CliRunner().invoke(board.app, args, env={"CLAUDECODE": "1"})
    assert res.exit_code == 0, res.stderr


def test_user_shell_creates_and_leaves_the_db_alone(fake: Fake, db: Path) -> None:
    before = db.read_bytes()
    fake.push(page(601, board.TODO))
    assert run("add", "x", "--project", "Me")[:2] == (0, "601\n")
    assert db.read_bytes() == before


@pytest.mark.parametrize("name", board.AGENT_ENV)
def test_each_agent_variable_alone_only_proposes(
    fake: Fake, db: Path, monkeypatch: pytest.MonkeyPatch, name: str
) -> None:
    monkeypatch.setenv(name, "1")
    monkeypatch.delenv("NOTION_TOKEN")
    code, out, _ = run(
        "add", " New thing ", "--project", "office", "--why", "it breaks",
        "--related", "#570", "--priority", "low", "--human-only", "--inbox",
    )  # fmt: skip
    assert (code, out) == (0, "proposed p1 (no task created; the user picks)\n")
    assert fake.calls == []
    (row,) = rows(db)
    assert (row["title"], row["project"], row["origin"], row["why"]) == (
        "New thing",
        "Work",
        "570",
        "it breaks",
    )
    assert (row["status"], row["priority"], row["human_only"]) == ("open", "Low", 1)


def test_proposal_json(fake: Fake, db: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    as_agent(monkeypatch)
    code, out, _ = run("add", "x", "--project", "Me", "--why", "w", "--json")
    assert (code, json.loads(out)) == (
        0,
        {"proposal": 1, "status": "open", "id": None},
    )


@pytest.mark.parametrize("role", ["chief", ""])
def test_asked_creates_with_the_quote_and_a_direct_row(
    fake: Fake, db: Path, monkeypatch: pytest.MonkeyPatch, role: str
) -> None:
    as_agent(monkeypatch, role)
    fake.push(page(610, board.TODO))
    code, out, _ = run("add", "x", "--project", "Me", "--asked", "add a task for x")
    assert (code, out) == (0, "610\n")
    assert note_text(fake.calls[0][2]) == (
        [f"{TODAY}:", ' Asked by the user: "add a task for x"'],
        [True, None],
    )
    (row,) = rows(db)
    assert (row["status"], row["task_id"], row["asked"]) == (
        "direct",
        "610",
        "add a task for x",
    )


def test_a_failed_asked_create_leaves_no_row(
    fake: Fake, db: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    as_agent(monkeypatch, "chief")
    fake.push({"message": "down"}, status=500)
    assert run("add", "x", "--project", "Me", "--asked", "do")[0] == board.EXIT_API
    assert rows(db) == []


@pytest.mark.parametrize(
    "role", ["orchestrator", "worker", "spec-writer", "designer", "explorer"]
)
def test_asked_is_refused_for_other_roles(
    fake: Fake, db: Path, monkeypatch: pytest.MonkeyPatch, role: str
) -> None:
    as_agent(monkeypatch, role)
    code, _, err = run("add", "x", "--project", "Me", "--asked", "do it")
    assert code == board.EXIT_USAGE
    assert "only chief or a session the user talks to may pass --asked" in err
    assert fake.calls == [] and rows(db) == []


def test_blank_asked_exits_2(
    fake: Fake, db: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    as_agent(monkeypatch, "chief")
    assert run("add", "x", "--project", "Me", "--asked", "  ")[0] == board.EXIT_USAGE
    assert fake.calls == []


@pytest.mark.parametrize(
    "extra", [(), ("--why", " "), ("--why", "a\nb"), ("--why", "y" * 301)]
)
def test_proposal_needs_a_one_line_why(
    fake: Fake,
    db: Path,
    monkeypatch: pytest.MonkeyPatch,
    extra: tuple[str, ...],
) -> None:
    as_agent(monkeypatch)
    code, _, err = run("add", "x", "--project", "Me", *extra)
    assert code == board.EXIT_USAGE
    assert ("fix, fold or drop" in err) == (not extra)
    assert fake.calls == [] and rows(db) == []


def test_proposal_origin_must_be_a_number(
    fake: Fake, db: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    as_agent(monkeypatch)
    code, _, _ = run("add", "x", "--project", "Me", "--why", "w", "--related", PAGE)
    assert code == board.EXIT_USAGE


def test_leftover_from_a_user_shell_proposes(fake: Fake, db: Path) -> None:
    propose("s", "--leftover")
    assert fake.calls == []
    assert rows(db)[0]["leftover"] == 1


def test_missing_db_fails_closed(
    fake: Fake, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    as_agent(monkeypatch, "chief")
    monkeypatch.setenv("ZEN_FLOW_DB", str(tmp_path / "absent.db"))
    for flag in ("--why", "--asked"):
        assert run("add", "x", "--project", "Me", flag, "w")[0] == board.EXIT_CONFIG
    assert fake.calls == []
    assert not (tmp_path / "absent.db").exists()


def test_store_keeps_user_version_and_merges_a_repeat(
    fake: Fake, db: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    as_agent(monkeypatch)
    propose("Same Title")
    _, out, _ = run("add", " same title", "--project", "Me", "--why", "again")
    assert out.startswith("proposed p1 ")
    assert [r["why"] for r in rows(db)] == ["w · again"]
    assert run("add", "same title", "--project", "Me", "--why", "z" * 300)[0] == 0
    (row,) = rows(db)
    assert isinstance(row["why"], str) and len(row["why"]) == 300
    propose("same title", project="Work")
    assert len(rows(db)) == 2
    with sqlite3.connect(db) as conn:
        assert conn.execute("PRAGMA user_version").fetchone() == (18,)


# == Triage, ask, apply ====================================================== #


@dataclass
class FakeInbox:
    decisions: dict[str, Json] = field(default_factory=dict)
    calls: list[list[str]] = field(default_factory=list)
    withdraw_code: int = 0
    ask_limit: int = 100

    def __call__(self, args: list[str]) -> tuple[int, str, str]:
        self.calls.append(args)
        if args[0] == "ask":
            if len(self.decisions) >= self.ask_limit:
                return 4, "", "zen-inbox: database is locked"
            ident = f"proposals.{len(self.decisions) + 1}"
            self.decisions[ident] = {"status": "open"}
            return 0, json.dumps({"id": ident}), ""
        if args[1] not in self.decisions:
            return 1, "", f"zen-inbox: no decision {args[1]}"
        if args[0] == "withdraw":
            self.decisions[args[1]] = {"status": "withdrawn"}
            return self.withdraw_code, "", ""
        return 0, json.dumps(self.decisions[args[1]]), ""

    def asks(self) -> list[list[str]]:
        return [c for c in self.calls if c[0] == "ask"]

    def pick(self, ident: str, letter: str, note: str = "") -> None:
        self.decisions[ident] = {
            "status": "answered",
            "answer_kind": "pick",
            "answer_option": letter,
            "note": note,
        }


@pytest.fixture
def inbox(monkeypatch: pytest.MonkeyPatch) -> FakeInbox:
    fake_inbox = FakeInbox()
    monkeypatch.setattr(board, "inbox_runner", fake_inbox)
    return fake_inbox


def named(num: int, title: str, created: str = "2026-10-01T00:00:00.000Z") -> Json:
    out = page(num, board.TODO, page_id=f"a{num:031x}", created=created)
    props = board.obj(out["properties"])
    props[board.TITLE] = {"title": [{"plain_text": title}]}
    out["properties"] = props
    return out


def options(call: list[str]) -> list[str]:
    return [call[i + 1] for i, a in enumerate(call) if a == "-o"]


def writes(fake: Fake) -> list[tuple[str, str, Json]]:
    return [
        c
        for c in fake.calls
        if c[0] == "PATCH" or (c[0] == "POST" and c[1] == "/pages")
    ]


def test_ask_picks_fold_targets(fake: Fake, db: Path, inbox: FakeInbox) -> None:
    assert run("proposals")[0] == 0  # creates the table
    for title, origin, project in (
        ("a", "7", "Me"),
        ("b", "999", "Me"),
        ("c", "999", "Work"),
    ):
        with sqlite3.connect(db) as conn:
            conn.execute(
                "INSERT INTO task_proposals (title, project, origin, why, status,"
                " created_at) VALUES (?, ?, ?, 'w', 'open', 'x')",
                (title, project, origin),
            )
    fake.push(
        results(
            named(7, "origin"),
            named(9, "new Leftovers", created=NEW),
            named(8, "old LEFTOVERS", created=OLD),
        )
    )
    code, _, err = run("proposals", "ask")
    assert code == 0, err
    a, b, c = inbox.asks()
    assert a[:4] == ["ask", "proposals", "-q", "a"]
    assert options(a) == [
        "Make it a task",
        "Fold into #7 as a checklist line",
        "Drop it",
    ]
    assert options(b)[1] == "Fold into #8 as a checklist line"
    assert options(c) == ["Make it a task", "Drop it"]
    assert "--rec" in a and "--rec" not in c
    assert a[a.index("--context") + 1] == "Me · from #7 · by session: w"
    assert [(r["status"], r["choices"], r["fold_into"]) for r in rows(db)][-3:] == [
        ("asked", "mfd", "7"),
        ("asked", "mfd", "8"),
        ("asked", "md", ""),
    ]


def seed(db: Path, inbox: FakeInbox, fake: Fake, count: int = 1) -> None:
    """`count` proposals, asked with #7 as the fold target."""
    for n in range(count):
        propose(f"item {n}", "--related", "7")
    fake.push(results(named(7, "origin")))
    assert run("proposals", "ask")[0] == 0
    fake.calls.clear()


def test_ask_takes_ten_and_waits_for_the_group(
    fake: Fake, db: Path, inbox: FakeInbox
) -> None:
    seed(db, inbox, fake, 12)
    assert len(inbox.asks()) == 10
    assert inbox.asks()[0][inbox.asks()[0].index("--brief") + 1] == (
        "10 to pick, 2 more wait"
    )
    code, out, _ = run("proposals", "ask")
    assert (code, out) == (0, "10 proposals still wait for your pick\n")
    assert len(inbox.asks()) == 10 and fake.calls == []


def test_ask_reports_what_it_filed_before_a_failed_ask(
    fake: Fake, db: Path, inbox: FakeInbox
) -> None:
    for title in ("a", "b", "c"):
        propose(title)
    inbox.ask_limit = 1
    fake.push(results())
    code, out, err = run("proposals", "ask")
    assert code == board.EXIT_API
    assert out == "p1 asked: proposals.1\n"
    assert "p2: zen-inbox ask" in err
    assert [r["status"] for r in rows(db)] == ["asked", "open", "open"]


def test_triage_drop_needs_no_notion(
    fake: Fake, db: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    propose("a")
    monkeypatch.delenv("NOTION_TOKEN")
    assert run("proposals", "triage", "p1", "drop", "--why", "w")[0] == 0
    assert rows(db)[0]["status"] == "dropped"


def test_check_survives_a_failed_count(fake: Fake, db: Path) -> None:
    fake.push(results(page(1, board.TODO)))
    fake.push({"message": "down"}, status=500)
    code, out, err = run("check")
    assert (code, out) == (0, f"#1  {board.TODO}  Me  task 1\n")
    assert "counts:" in err


def test_ask_with_nothing_open(fake: Fake, db: Path, inbox: FakeInbox) -> None:
    assert run("proposals", "ask") == (0, "no proposals\n", "")
    assert fake.calls == [] and inbox.calls == []


def test_ask_files_nothing_on_a_notion_error(
    fake: Fake, db: Path, inbox: FakeInbox
) -> None:
    propose("x", "--related", "7")
    fake.push({"message": "down"}, status=500)
    assert run("proposals", "ask")[0] == board.EXIT_API
    assert inbox.asks() == []
    assert rows(db)[0]["status"] == "open"


@pytest.mark.parametrize(("days", "expired"), [(7, True), (6, False)])
@pytest.mark.parametrize("code", [0, 3])
def test_ask_expires_after_seven_days(
    fake: Fake, db: Path, inbox: FakeInbox, days: int, expired: bool, code: int
) -> None:
    seed(db, inbox, fake)
    old = board.stamp(board.datetime.now(board.UTC) - timedelta(days=days))
    with sqlite3.connect(db) as conn:
        conn.execute("UPDATE task_proposals SET asked_at = ?", (old,))
    inbox.withdraw_code = code
    assert run("proposals", "ask")[0] == 0
    assert rows(db)[0]["status"] == ("expired" if expired else "asked")
    assert (["withdraw", "proposals.1", "--force"] in inbox.calls) == expired


@pytest.mark.parametrize("has_target", [True, False])
def test_ask_settles_leftovers_without_asking(
    fake: Fake, db: Path, inbox: FakeInbox, has_target: bool
) -> None:
    propose("shortcuts", "--leftover", "--related", "7")
    target = [named(7, "origin")] if has_target else []
    fake.push(results(*target))
    if has_target:
        fake.push(results(named(7, "origin")))
        fake.push({})
    code, _, err = run("proposals", "ask")
    assert code == 0, err
    assert inbox.asks() == []
    (row,) = rows(db)
    assert (row["status"], row["settled_by"]) == (
        "folded" if has_target else "dropped",
        "triage",
    )
    assert all(c[0] != "POST" or c[1] != "/pages" for c in fake.calls)


def answer_and_apply(inbox: FakeInbox, letter: str, note: str = "") -> str:
    inbox.pick("proposals.1", letter, note)
    code, out, err = run("proposals", "apply")
    assert code == 0, err
    return out


def test_apply_makes_a_task_once(fake: Fake, db: Path, inbox: FakeInbox) -> None:
    seed(db, inbox, fake)
    fake.push(results(named(7, "origin")))
    fake.push(page(620, board.TODO))
    assert answer_and_apply(inbox, "a", "soon") == "p1 made #620: item 0\n"
    ((_, path, body),) = writes(fake)
    assert path == "/pages"
    props = board.obj(body["properties"])
    assert props["Status"] == {"select": {"name": board.TODO}}
    assert props["Related Tasks"] == {"relation": [{"id": f"a{7:031x}"}]}
    texts = [
        board.obj(board.obj(r).get("text")).get("content")
        for b in board.arr(body["children"])
        for r in board.arr(board.obj(board.obj(b).get("paragraph")).get("rich_text"))
    ]
    assert " Proposed from #7: w" in texts and " Note: soon" in texts
    assert (rows(db)[0]["status"], rows(db)[0]["task_id"]) == ("made", "620")
    fake.calls.clear()
    assert run("proposals", "apply")[:2] == (0, "")
    assert fake.calls == []


def test_apply_folds_into_the_named_task(
    fake: Fake, db: Path, inbox: FakeInbox
) -> None:
    seed(db, inbox, fake)
    fake.push(results(named(7, "origin")))
    fake.push({})
    assert answer_and_apply(inbox, "b", "n") == "p1 folded into #7: item 0\n"
    ((_, path, body),) = writes(fake)
    assert path == f"/blocks/a{7:031x}/children"
    (block,) = board.arr(body["children"])
    assert board.obj(board.arr(board.obj(board.obj(block)["to_do"])["rich_text"])[0])[
        "text"
    ] == {"content": "item 0: w (n)"}
    assert (rows(db)[0]["status"], rows(db)[0]["task_id"]) == ("folded", "7")


def test_apply_drops_without_notion(fake: Fake, db: Path, inbox: FakeInbox) -> None:
    seed(db, inbox, fake)
    answer_and_apply(inbox, "c")
    assert fake.calls == []
    assert rows(db)[0]["status"] == "dropped"


def test_b_means_drop_without_a_fold_option(
    fake: Fake, db: Path, inbox: FakeInbox
) -> None:
    propose("x")
    fake.push(results())
    assert run("proposals", "ask")[0] == 0
    fake.calls.clear()
    answer_and_apply(inbox, "b")
    assert fake.calls == []
    assert rows(db)[0]["status"] == "dropped"


def test_apply_leaves_free_text_unsettled(
    fake: Fake, db: Path, inbox: FakeInbox
) -> None:
    seed(db, inbox, fake)
    assert run("proposals", "settle", "p1", "drop")[0] == board.EXIT_USAGE
    inbox.decisions["proposals.1"] = {
        "status": "answered",
        "answer_kind": "text",
        "answer_text": "later maybe",
    }
    assert run("proposals", "apply")[1] == "p1 unsettled: later maybe\n"
    assert rows(db)[0]["status"] == "asked"
    assert run("proposals", "settle", "p1", "drop")[0] == 0
    assert (rows(db)[0]["status"], rows(db)[0]["settled_by"]) == ("dropped", "user")


def test_apply_returns_the_row_on_a_notion_error(
    fake: Fake, db: Path, inbox: FakeInbox
) -> None:
    seed(db, inbox, fake, 2)
    inbox.pick("proposals.1", "a")
    inbox.pick("proposals.2", "c")
    fake.push({"message": "down"}, status=500)
    assert run("proposals", "apply")[0] == board.EXIT_API
    assert [r["status"] for r in rows(db)] == ["asked", "dropped"]


def test_apply_reopens_on_a_closed_fold_target_or_a_gone_ask(
    fake: Fake, db: Path, inbox: FakeInbox
) -> None:
    seed(db, inbox, fake, 2)
    inbox.pick("proposals.1", "b")
    del inbox.decisions["proposals.2"]
    fake.push(results(page(7, board.DONE)))
    assert run("proposals", "apply")[0] == 0
    assert writes(fake) == []
    assert [(r["status"], r["decision_id"]) for r in rows(db)] == [("open", "")] * 2


def test_interrupted_row_is_reported_not_retried(
    fake: Fake, db: Path, inbox: FakeInbox
) -> None:
    seed(db, inbox, fake)
    inbox.pick("proposals.1", "a")
    with sqlite3.connect(db) as conn:
        conn.execute("UPDATE task_proposals SET status = 'applying'")
    out = run("proposals", "apply")[1]
    assert out == "p1 interrupted: check the board, then settle it\n"
    assert fake.calls == []
    assert run("proposals", "settle", "p1", "drop")[0] == 0


def test_triage_fold_drop_merge(fake: Fake, db: Path, inbox: FakeInbox) -> None:
    for title in ("a", "b", "c", "d"):
        propose(title, "--related", "7")
    fake.push(results(named(7, "origin")))
    fake.push(results(named(7, "origin")))
    fake.push({})
    code, _, err = run("proposals", "triage", "p1", "fold", "--why", "small")
    assert code == 0, err
    assert run("proposals", "triage", "p2", "drop", "--why", "done already")[0] == 0
    assert (
        run("proposals", "triage", "p3", "merge", "--into", "p4", "--why", "same")[0]
        == 0
    )
    assert [(r["status"], r["settled_by"], r["settled_why"]) for r in rows(db)] == [
        ("folded", "triage", "small"),
        ("dropped", "triage", "done already"),
        ("merged", "triage", "same"),
        ("open", "", ""),
    ]
    assert rows(db)[3]["why"] == "w · c"
    assert [c[1] for c in writes(fake)] == [f"/blocks/a{7:031x}/children"]
    assert inbox.calls == []


def test_triage_refusals(fake: Fake, db: Path, inbox: FakeInbox) -> None:
    propose("a")
    assert run("proposals", "triage", "p1", "drop")[0] == board.EXIT_USAGE
    for args in (
        ("p1", "make"),
        ("1", "drop"),
        ("p9", "drop"),
        ("p1", "merge", "--into", "p1"),
    ):
        assert run("proposals", "triage", *args, "--why", "w")[0] == board.EXIT_USAGE
    fake.push(results(page(8, board.DONE)))
    named_target = ("p1", "fold", "--into", "8", "--why", "w")
    assert run("proposals", "triage", *named_target)[0] == board.EXIT_USAGE
    fake.push(results())
    bare = ("p1", "fold", "--why", "w")
    assert run("proposals", "triage", *bare)[0] == board.EXIT_USAGE
    assert rows(db)[0]["status"] == "open"
    with sqlite3.connect(db) as conn:
        conn.execute("UPDATE task_proposals SET status = 'asked'")
    assert run("proposals", "triage", "p1", "drop", "--why", "w")[0] == 2
    assert writes(fake) == []


def test_proposals_lists_open_by_default(fake: Fake, db: Path) -> None:
    assert run("proposals") == (0, "no proposals\n", "")
    propose("a", "--leftover")
    propose("b", "--leftover")
    assert run("proposals", "triage", "p1", "drop", "--why", "w")[0] == 0
    assert run("proposals")[1].splitlines() == ["p2  open  Me  b  : w"]
    listed = json.loads(run("proposals", "--all", "--json")[1])
    assert [p["id"] for p in listed] == [1, 2]


# == counts ================================================================== #


def test_counts_per_project(
    fake: Fake, db: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    as_agent(monkeypatch, "chief")
    fake.push(page(610, board.TODO))
    run("add", "asked one", "--project", "Me", "--asked", "do")
    propose("waiting")
    fake.calls.clear()
    fake.push(results(page(1, board.TODO), page(2, board.TODO, project=WORK)))
    fake.push(results(page(1, board.TODO)))
    fake.push(results(page(3, board.DONE), page(4, board.TODO)))
    code, out, _ = run("counts")
    assert code == 0
    assert out.splitlines() == [
        "open 2 · today +1 −1 · proposals waiting 1 · made on your words 1",
        "  Me              1   +1 −1",
        "  Work            1   +0 −0",
    ]
    since = board.obj(board.obj(fake.calls[1][2]["filter"])["created_time"])
    midnight = board.datetime.fromisoformat(board.text(since["on_or_after"]))
    assert (midnight.date().isoformat(), midnight.hour) == (TODAY, 0)
    assert midnight.tzinfo is not None
    assert board.obj(fake.calls[2][2]["filter"]) == {
        "property": "Conclusion Date",
        "date": {"equals": TODAY},
    }


def test_counts_without_a_db(fake: Fake) -> None:
    for _ in range(3):
        fake.push(results())
    code, out, _ = run("counts")
    assert (code, out) == (0, "open 0 · today +0 −0 · proposals ?\n")
    for _ in range(3):
        fake.push(results())
    assert json.loads(run("counts", "--json")[1])["proposals"] is None


# == priority and relate ===================================================== #


@pytest.mark.parametrize(
    ("value", "expected"),
    [("low", {"name": "Low"}), ("Medium", {"name": "Medium"}), ("none", None)],
)
def test_priority_sets_or_clears(fake: Fake, value: str, expected: Json | None) -> None:
    fake.push(page(5, board.TODO, priority="Low"))
    fake.push(page(5, board.TODO))
    code, _, _ = run("priority", PAGE, value)
    assert code == 0
    assert fake.calls[0][:2] == ("GET", f"/pages/{PAGE}")
    assert fake.calls[1] == (
        "PATCH",
        f"/pages/{PAGE}",
        {"properties": {"Priority": {"select": expected}}},
    )


def test_priority_refuses_high_without_calls(fake: Fake) -> None:
    code, _, err = run("priority", PAGE, "high")
    assert code == board.EXIT_USAGE
    assert "High is the user's; set it in Notion" in err
    assert fake.calls == []


@pytest.mark.parametrize("value", ["low", "none"])
def test_priority_will_not_touch_a_high_task(fake: Fake, value: str) -> None:
    fake.push(page(5, board.TODO, priority="High"))
    code, _, err = run("priority", PAGE, value)
    assert code == board.EXIT_USAGE
    assert "#5 is High" in err
    assert [c[0] for c in fake.calls] == ["GET"]


def test_relate_writes_the_union_and_keeps_old_links(fake: Fake) -> None:
    fake.push(results(page(570, page_id=WORK)))
    fake.push(page(5, board.TODO, related=(OTHER, WORK)))
    fake.push(page(5, board.TODO))
    code, _, _ = run("relate", PAGE, "570", OTHER)
    assert code == 0
    method, path, body = fake.calls[2]
    assert (method, path) == ("PATCH", f"/pages/{PAGE}")
    assert body == {
        "properties": {"Related Tasks": {"relation": [{"id": OTHER}, {"id": WORK}]}}
    }


def test_relate_skips_self_and_refuses_truncated_links(fake: Fake) -> None:
    fake.push(page(5, board.TODO))
    fake.push(page(5, board.TODO))
    assert run("relate", PAGE, PAGE)[0] == 0
    assert fake.calls[1][2] == {"properties": {"Related Tasks": {"relation": []}}}
    truncated = page(5, board.TODO)
    props = board.obj(truncated["properties"])
    props[board.RELATED] = {"relation": [], "has_more": True}
    truncated["properties"] = props
    fake.push(truncated)
    code, _, err = run("relate", PAGE, OTHER)
    assert code == board.EXIT_API
    assert "too many" in err
    assert len(fake.calls) == 3


# == wontdo / checklist / stale ============================================= #


def days_ago(n: int) -> str:
    return (date.today() - timedelta(days=n)).isoformat()


def todo(text_: str, checked: bool = False, age: int = 0, bid: str = "b") -> Json:
    return {
        "id": bid,
        "type": "to_do",
        "created_time": f"{days_ago(age)}T10:00:00.000Z",
        "to_do": {"rich_text": [{"plain_text": text_}], "checked": checked},
    }


def para(text_: str) -> Json:
    return {"type": "paragraph", "paragraph": {"rich_text": [{"plain_text": text_}]}}


def test_wontdo_sets_status_date_then_note(fake: Fake) -> None:
    fake.push(results(page(12, board.TODO)))
    fake.push(page(12, board.WONT_DO))
    fake.push({})
    code, out, _ = run("wontdo", "12", "--note", "folded into #697")
    assert code == 0
    assert out.startswith(f"#12  {board.WONT_DO}")
    _, path, body = fake.calls[1]
    assert path == f"/pages/{PAGE}"
    assert body["properties"] == {
        board.STATUS: {"select": {"name": board.WONT_DO}},
        board.CONCLUSION: {"date": {"start": TODAY}},
    }
    assert fake.calls[2][1] == f"/blocks/{PAGE}/children"
    assert note_text(fake.calls[2][2])[0] == [f"{TODAY}:", " folded into #697"]


def test_wontdo_needs_a_note_before_any_call(fake: Fake) -> None:
    assert run("wontdo", "12")[0] == board.EXIT_USAGE
    assert run("wontdo", "12", "--note", "  ")[0] == board.EXIT_USAGE
    assert fake.calls == []


def test_checklist_appends_and_reports_open_count_and_oldest(fake: Fake) -> None:
    fake.push(results(page(697, board.TODO)))
    fake.push({})
    fake.push(page(697, board.TODO))
    fake.push(
        results(
            todo("old", age=20),
            todo("done", checked=True, age=40),
            para(f"{TODAY}: note"),
            cursor="c2",
        )
    )
    fake.push(results(todo("new item", age=0)))
    code, out, _ = run("checklist", "697", "new item")
    assert (code, out.strip()) == (0, "#697  open 2  oldest 20d")
    _, path, body = fake.calls[1]
    assert path == f"/blocks/{PAGE}/children"
    (block,) = board.arr(body["children"])
    to_do = board.obj(board.obj(block).get("to_do"))
    assert to_do["checked"] is False
    assert board.obj(board.arr(to_do["rich_text"])[0])["text"] == {
        "content": "new item"
    }
    assert fake.calls[4][1].endswith("start_cursor=c2")


def test_checklist_json_on_empty_list(fake: Fake) -> None:
    fake.push(results(page(697, board.TODO)))
    fake.push({})
    fake.push(page(697, board.TODO))
    fake.push(results())
    code, out, _ = run("checklist", "697", "x", "--json")
    assert code == 0
    assert json.loads(out) == {"id": 697, "open": 0, "oldest_days": None, "checked": ""}


def test_checklist_check_ticks_the_open_match(fake: Fake) -> None:
    fake.push(results(page(900, board.TODO)))
    fake.push(
        results(
            todo("bash:python3 done", checked=True, bid="b0"),
            todo("bash:python3 · 2h", age=8, bid="b1"),
            todo("bash:for · 1h", age=3, bid="b2"),
        )
    )
    fake.push({})
    fake.push(page(900, board.TODO))
    fake.push(results(todo("bash:for · 1h", age=3, bid="b2")))
    code, out, _ = run("checklist", "900", "bash:python3", "--check", "--json")
    assert code == 0
    assert json.loads(out) == {
        "id": 900,
        "open": 1,
        "oldest_days": 3,
        "checked": "bash:python3 · 2h",
    }
    assert fake.calls[2][:2] == ("PATCH", "/blocks/b1")
    assert fake.calls[2][2] == {"to_do": {"checked": True}}


def test_checklist_check_without_match_exits_2(fake: Fake) -> None:
    fake.push(results(page(900, board.TODO)))
    fake.push(results(todo("bash:for", checked=True)))
    assert run("checklist", "900", "bash:for", "--check")[0] == board.EXIT_USAGE


def head(level: int, text_: str, bid: str) -> Json:
    kind = f"heading_{level}"
    return {"id": bid, "type": kind, kind: {"rich_text": [{"plain_text": text_}]}}


def line(bid: str) -> Json:
    return {**para("x"), "id": bid}


PART = head(2, "Your part (Human Only)", "part")


@pytest.mark.parametrize(
    ("blocks", "after", "makes_now"),
    [
        # The end of the Now group, before a divider and the next group.
        (
            [
                PART,
                line("sum"),
                head(3, "Now", "now"),
                todo("a", bid="t1"),
                {"id": "d", "type": "divider", "divider": {}},
                head(3, "Waiting", "w"),
            ],
            "t1",
            False,
        ),
        ([PART, head(3, "Now", "now"), head(2, "History", "h")], "now", False),
        # No Now: made before the section's next heading.
        (
            [PART, line("sum"), head(3, "Waiting", "w"), todo("a", bid="t1")],
            "sum",
            True,
        ),
        (
            [line("i"), PART, head(2, "History", "h"), head(3, "Now", "old")],
            "part",
            True,
        ),
        ([PART], "part", True),
    ],
)
def test_checklist_mine_goes_under_now(
    fake: Fake, blocks: list[Json], after: str, makes_now: bool
) -> None:
    fake.push(results(page(697, board.TODO)))
    fake.push(results(*blocks))
    fake.push({})
    fake.push(page(697, board.TODO))
    fake.push(results(todo("new item")))
    code, out, _ = run("checklist", "697", "new item", "--mine")
    assert (code, out.strip()) == (0, "#697  open 1  oldest 0d")
    method, path, body = fake.calls[2]
    assert (method, path) == ("PATCH", f"/blocks/{PAGE}/children")
    assert body["position"] == {"type": "after_block", "after_block": {"id": after}}
    kinds = [board.obj(b)["type"] for b in board.arr(body["children"])]
    assert kinds == (["heading_3", "to_do"] if makes_now else ["to_do"])


@pytest.mark.parametrize(
    "blocks",
    [[], [para("Your part (Human Only)")], [head(2, "History", "h")]],
)
def test_checklist_mine_without_the_section_appends_at_the_end(
    fake: Fake, blocks: list[Json]
) -> None:
    fake.push(results(page(697, board.TODO)))
    fake.push(results(*blocks))
    fake.push({})
    fake.push(page(697, board.TODO))
    fake.push(results(todo("x")))
    assert run("checklist", "697", "x", "--mine")[0] == 0
    assert set(fake.calls[2][2]) == {"children"}


def test_checklist_mine_refuses_check(fake: Fake) -> None:
    assert run("checklist", "697", "x", "--mine", "--check")[0] == board.EXIT_USAGE
    assert fake.calls == []


def created(n: int) -> str:
    return f"{days_ago(n)}T00:00:00.000Z"


def test_stale_filters_by_newest_dated_note(fake: Fake) -> None:
    fresh = page(1, board.TODO, page_id="01" * 16, created=created(60))
    stale_ = page(2, board.BLOCKED, page_id="02" * 16, created=created(60))
    silent = page(3, board.IN_PROGRESS, page_id="03" * 16, created=created(30))
    young = page(4, board.TODO, page_id="04" * 16, created=created(3))
    fake.push(results(fresh, stale_, silent, young))
    fake.push(results(para(f"{days_ago(40)}: old"), para(f"{days_ago(2)}: new")))
    fake.push(
        results(
            para(f"{days_ago(20)}: last"),
            para(f"see {days_ago(1)}: not a dated note"),
            todo(f"{days_ago(1)}: a to-do, not a note", age=25),
        )
    )
    fake.push(results())
    code, out, _ = run("stale", "--days", "14", "--json")
    assert code == 0
    rows = json.loads(out)
    assert [(r["id"], r["last_note"], r["age_days"]) for r in rows] == [
        (3, None, 30),
        (2, days_ago(20), 20),
    ]
    names = statuses_in(fake.calls[0][2]["filter"])
    assert names == [board.IN_PROGRESS, board.TODO, board.BLOCKED]
    assert len(fake.calls) == 4  # the young page is never fetched


def test_stale_counts_a_new_checklist_item_as_activity(fake: Fake) -> None:
    fake.push(results(page(697, board.TODO, created=created(40))))
    fake.push(results(para(f"{days_ago(30)}: old"), todo("step", age=2)))
    assert run("stale", "--days", "14")[1].strip() == "nothing stale"


def test_stale_boundary_is_inclusive(fake: Fake) -> None:
    fake.push(results(page(5, board.TODO, created=created(30))))
    fake.push(results(para(f"{days_ago(14)}: x")))
    assert run("stale", "--days", "14")[1].startswith("#5")
    fake.push(results(page(5, board.TODO, created=created(30))))
    fake.push(results(para(f"{days_ago(13)}: x")))
    assert run("stale", "--days", "14")[1].strip() == "nothing stale"


# == Token and config ======================================================== #


def test_env_token_wins(fake: Fake, tmp_path: Path) -> None:
    (tmp_path / ".zshrc.local").write_text("export NOTION_TOKEN=from-file\n")
    fake.push(page(570, board.DONE))
    run("done", PAGE)
    assert fake.auth == [f"Bearer {TOKEN}"]


@pytest.mark.parametrize(
    "line",
    [
        "export NOTION_TOKEN=tok-123",
        "export NOTION_TOKEN='tok-123'",
        'export NOTION_TOKEN="tok-123"',
        "NOTION_TOKEN=tok-123",
        'export NOTION_TOKEN="tok-123"  # board integration',
    ],
)
def test_token_falls_back_to_zshrc_local(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, line: str
) -> None:
    monkeypatch.setenv("HOME", str(tmp_path))
    monkeypatch.delenv("NOTION_TOKEN", raising=False)
    (tmp_path / ".zshrc.local").write_text(f"export OTHER=1\n{line}\n")
    assert board.load_token() == "tok-123"


def test_missing_token_exits_3_with_hint(
    fake: Fake, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.delenv("NOTION_TOKEN")
    code, _, err = run("check")
    assert code == board.EXIT_CONFIG
    assert "~/.zshrc.local" in err


def test_missing_vault_config_exits_3(
    fake: Fake, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    (tmp_path / "vault" / "config" / "zen-flow.json").unlink()
    code, _, err = run("check")
    assert code == board.EXIT_CONFIG
    assert "zen-flow.json" in err


def test_api_error_exits_1_without_leaking_token(fake: Fake) -> None:
    fake.push({"message": "Could not find page"}, status=404)
    code, out, err = run("start", PAGE)
    assert code == board.EXIT_API
    assert "HTTP 404 Could not find page" in err
    assert TOKEN not in out + err


# == Rate limit ============================================================== #


def test_429_retries_then_succeeds(fake: Fake, monkeypatch: pytest.MonkeyPatch) -> None:
    waits: list[float] = []
    monkeypatch.setattr(board, "sleep", waits.append)
    fake.push({}, status=429, **{"retry-after": "2"})
    fake.push({}, status=429)
    fake.push(page(570, board.IN_PROGRESS))
    assert run("start", PAGE)[0] == 0
    assert waits == [2.0, 1.0]
    assert len(fake.calls) == 3


def test_three_429s_exit_1(fake: Fake) -> None:
    for _ in range(3):
        fake.push({}, status=429, **{"retry-after": "0"})
    code, _, err = run("start", PAGE)
    assert code == board.EXIT_API
    assert "HTTP 429" in err
    assert len(fake.calls) == 3


if __name__ == "__main__":
    sys.exit(pytest.main([__file__, "-q"]))


# == page ==================================================================== #


def block(kind: str, value: str = "", *, ident: str = "", **data: object) -> Json:
    payload: Json = {"rich_text": [{"plain_text": value}], **data}
    out: Json = {"id": ident or "b", "type": kind, kind: payload}
    if ident:
        out["has_children"] = True
    return out


def row(*cells: str) -> Json:
    return block("table_row", cells=[[{"plain_text": c}] for c in cells])


def test_page_prints_nested_blocks_tables_and_what_it_left_out(fake: Fake) -> None:
    fake.push(page(570, board.TODO))
    fake.push(
        results(
            block("heading_2", "Goal"),
            block("bulleted_list_item", "outer", ident="list"),
            block("to_do", "open"),
            block("to_do", "shut", checked=True),
            block("numbered_list_item", "one"),
            block("numbered_list_item", "two"),
            block("image"),
            block("table", ident="tab"),
            cursor="next",
        )
    )
    fake.push(
        results(
            block("code", "a\nb", language="python"),
            block("quote", "said"),
            block("toggle", "more", ident="tog"),
            block("child_page", ident="sub"),
        )
    )
    # Both pages of the body first, then children in the order of their parents.
    fake.push(results(block("paragraph", "inner")))
    fake.push(results(row("k", "v"), row("a|b", "1")))
    fake.push(results(block("paragraph", "hidden")))
    code, out, _ = run("page", PAGE)
    assert code == 0
    assert out == (
        "# task 570\n"
        f"status: {board.TODO}\n"
        f"url: https://app.notion.com/p/{PAGE}\n\n"
        "## Goal\n\n"
        "- outer\n  inner\n- [ ] open\n- [x] shut\n1. one\n2. two\n\n"
        "| k | v |\n| --- | --- |\n| a\\|b | 1 |\n\n"
        "```python\na\nb\n```\n\n"
        "> said\n\n"
        "- more\n  hidden\n\n"
        "left out: child_page x1, image x1\n"
    )
    assert {method for method, _, _ in fake.calls} == {"GET"}
    assert "start_cursor=next" in fake.calls[2][1]


def test_page_json_and_an_empty_page(fake: Fake) -> None:
    for _ in range(2):
        fake.push(page(570))
        fake.push(results())
    data = board.obj(json.loads(run("page", PAGE, "--json")[1]))
    assert (data["status"], data["body"], data["left_out"]) == ("Inbox", "", {})
    assert "(the page has no text)" in run("page", PAGE)[1]


def test_page_prints_nothing_when_a_read_fails(fake: Fake) -> None:
    fake.push(page(570))
    fake.push(results(block("paragraph", "first"), block("toggle", "t", ident="x")))
    fake.push({"message": "boom"}, status=500)
    code, out, err = run("page", PAGE)
    assert (code, out) == (board.EXIT_API, "")
    assert "boom" in err


def test_page_unknown_number_exits_2(fake: Fake) -> None:
    fake.push(results())
    code, out, err = run("page", "999")
    assert (code, out) == (board.EXIT_USAGE, "")
    assert "no task #999" in err
