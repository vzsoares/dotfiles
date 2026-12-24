#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = [
#     "typer>=0.12",
# ]
# ///
#
# ==============================================================================
#
#      _                         _
#     | |__   ___   __ _ _ __ __| |     z e n - b o a r d
#     | '_ \ / _ \ / _` | '__/ _` |
#     | |_) | (_) | (_| | | | (_| |
#     |_.__/ \___/ \__,_|_|  \__,_|
#
# ==============================================================================
#
#  NAME
#      board.py  --  the everyday zen-flow board ops over the Notion REST API
#
#  SYNOPSIS
#      zen-board check [--json]
#      zen-board next [--agent] [--json]
#      zen-board start <task> [--json]
#      zen-board done <task> [--note TEXT] [--json]
#      zen-board add <title> --project P [--inbox] [--human-only]
#                    [--human-approval] [--priority low|medium]
#                    [--related <task>]... [--why LINE] [--asked WORDS]
#                    [--leftover] [--json]
#      zen-board proposals [--all] [--json]
#      zen-board proposals triage <p> fold|drop|merge [--into X] --why LINE
#      zen-board proposals ask [--json]
#      zen-board proposals apply [--json]
#      zen-board proposals settle <p> make|fold|drop
#      zen-board counts [--json]
#      zen-board priority <task> low|medium|none [--json]
#      zen-board relate <task> <task>... [--json]
#      zen-board note <task> <text> [--json]
#      zen-board wontdo <task> --note TEXT [--json]
#      zen-board checklist <task> <item> [--check] [--json]
#      zen-board stale [--days N] [--json]
#      zen-board project <task> [--json]
#      zen-board page <task> [--json]
#
#  OPTIONS
#      <task>         570, #570, a Notion page URL, or a page UUID.
#      --project P    A vault projects[].name or agent_groups key (any case).
#      --inbox        add: leave Status empty instead of To Do.
#      --human-only   add: set the Human Only tag.
#      --human-approval  add: set the Human Approval tag; with --human-only
#                     both tags are set.
#      --priority P   add: set Priority (low or medium; High is the user's).
#      --related T    add: link T in Related Tasks (repeatable); the first one
#                     is a proposal's origin.
#      --why LINE     add: why a proposal matters (required, one line, <= 300).
#      --asked WORDS  add: the user's words asking for the task; chief or a
#                     session the user talks to only.
#      --leftover     add: propose a shortcut left by a merge; never asked.
#      --into X       triage: fold target task, or the proposal merged into.
#      --note TEXT    done: append a dated note after the status change;
#                     wontdo: required, the reason.
#      --check        checklist: tick the open item starting with <item>
#                     instead of appending one.
#      --mine         checklist: put the item under "Now" in the page's "Your
#                     part (Human Only)" section; no section: at the end.
#      --days N       stale: notes older than N days (default 14) count as stale.
#      --agent        next: To Do tasks only, skipping Human Only ones.
#      --json         Print the outcome as JSON.
#
#  DESCRIPTION
#      check   open tasks: In Progress, To Do, Blocked, Inbox; with Priority
#      next    one recommendation and why: In Progress (latest edit), then
#              To Do by Priority (High, Medium, Low, none), the vault's
#              next_order projects (unlisted tie after), nearest due, oldest;
#              never Blocked/Inbox. --json adds "rule": the key that put it
#              ahead of the runner-up (in_progress, latest_edit, priority,
#              next_order, due, oldest), or "only"
#      start   Status = In Progress
#      done    Status = Done and Conclusion Date = today in one PATCH
#      add     new task (To Do unless --inbox); prints its numeric ID. From an
#              agent session (or with --leftover) it only stores a proposal
#              (p12), unless --asked quotes the user.
#      proposals  lists open, asked and applying ones. triage folds, drops or
#              merges an open one; ask files up to 10 zen-inbox asks (one group
#              at a time, unanswered ones expire after 7 days); apply acts on the
#              answers; settle does one outcome by hand. Only a pick creates a
#              task.
#      counts  per project: open, opened today, closed today; waiting
#              proposals and tasks made with --asked. check prints it too.
#      note    appends "**YYYY-MM-DD:** text" to the page body
#      priority  sets Low, Medium or none; refuses High, and refuses to change
#              a task that is already High (exit 2)
#      relate  links the tasks in Related Tasks, keeping the existing links
#      wontdo  Status = Won't Do and Conclusion Date = today, then the note
#      checklist  appends a to-do item; prints the task, its open items and
#              the oldest open item's age in days
#      stale   In Progress, To Do and Blocked tasks whose newest dated note or
#              checklist item (or creation, with none) is N or more days old
#      project the task's board project: prints its display tag (the vault
#              projects[].tag, else the project name); empty when the task
#              has no mapped project. --json: {id, project, tag}
#      page    read-only: title, status, url and the page body as markdown
#              (nested blocks and tables too), then the block kinds left out.
#              --json: {id, title, status, url, body, left_out}
#
#      NOTION_TOKEN comes from the env, else from ~/.zshrc.local. Board and
#      project IDs and next_order come from the vault config/zen-flow.json,
#      never this repo. Proposals live in the task_proposals table of
#      $ZEN_FLOW_DB, else the vault config/zen-flow.db.
#
#  EXIT CODES
#      0 ok   1 API, network or zen-inbox error   2 bad usage, task or project
#      not found   3 token, vault config or zen-flow db missing
#
#  AUTHOR
#      vzsoares.
#
# ==============================================================================
"""Run the everyday zen-flow board ops (check, next, start, done, add, note, ...)."""

from __future__ import annotations

import json
import os
import re
import shlex
import sqlite3
import subprocess
import sys
import time
import urllib.error
import urllib.request
from collections.abc import Callable, Iterator
from contextlib import contextmanager
from dataclasses import asdict, dataclass, field
from datetime import UTC, date, datetime, timedelta
from pathlib import Path
from urllib.parse import parse_qs, urlparse

import typer

EXIT_API = 1
EXIT_USAGE = 2
EXIT_CONFIG = 3


def api_base() -> str:
    """ZEN_NOTION_API overrides the host, loopback only: the token goes with it."""
    base = os.environ.get("ZEN_NOTION_API", "")
    if re.fullmatch(r"http://(127\.0\.0\.1|localhost):[0-9]+", base):
        return base + "/v1"
    return "https://api.notion.com/v1"


API = api_base()


def now() -> datetime:
    """ZEN_BOARD_NOW (RFC 3339) pins the clock, for tests."""
    pinned = os.environ.get("ZEN_BOARD_NOW", "")
    return datetime.fromisoformat(pinned) if pinned else datetime.now(UTC)


def today() -> date:
    if os.environ.get("ZEN_BOARD_NOW"):
        return now().astimezone().date()
    return date.today()


NOTION_VERSION = "2025-09-03"
RETRIES = 2

TITLE = "Write a task"
STATUS = "Status"
UNIQUE_ID = "ID"
PROJECT = "☢️ Projeto"
TAGS = "Tags"
DUE = "Due Date"
CONCLUSION = "Conclusion Date"
PRIORITY = "Priority"
RELATED = "Related Tasks"

IN_PROGRESS = "In Progress"
TODO = "🧱 To Do"
BLOCKED = "Blocked"
DONE = "✅ Done"
WONT_DO = "🗑️ Won't Do"
INBOX = ""
HUMAN_ONLY = "Human Only"
HUMAN_APPROVAL = "Human Approval"
HIGH = "High"
AGENT_PRIORITIES = {"low": "Low", "medium": "Medium"}
PRIORITY_ORDER = [HIGH, "Medium", "Low"]

# Same variables as zen-tui's guard.rs: this stops habit, not an attacker.
AGENT_ENV = ("AGENT_MANAGER_SESSION_ID", "AGENT_MANAGER_AGENT_PID", "CLAUDECODE")
ASKING_ROLES = ("", "chief")
WHY_LIMIT = 300
ASK_LIMIT = 10
EXPIRY_DAYS = 7
PSEUDO_TASK = "proposals"

Json = dict[str, object]
Transport = Callable[
    [str, str, bytes | None, dict[str, str]], tuple[int, dict[str, str], bytes]
]

sleep: Callable[[float], None] = time.sleep


class BoardError(Exception):
    def __init__(self, code: int, message: str) -> None:
        super().__init__(message)
        self.code = code


def obj(value: object) -> Json:
    return {str(k): v for k, v in value.items()} if isinstance(value, dict) else {}


def arr(value: object) -> list[object]:
    return list(value) if isinstance(value, list) else []


def text(value: object) -> str:
    return value if isinstance(value, str) else ""


# =========================================================================== #
# Token and vault config                                                       #
# =========================================================================== #


def load_token() -> str:
    token = os.environ.get("NOTION_TOKEN", "").strip()
    if token:
        return token
    rc = Path.home() / ".zshrc.local"
    if rc.exists():
        for line in rc.read_text().splitlines():
            m = re.match(r"\s*(?:export\s+)?NOTION_TOKEN=(.*)$", line)
            if m:
                try:
                    words = shlex.split(m.group(1), comments=True)
                except ValueError:
                    words = []
                token = (words[0] if words else "") or token
    if token:
        return token
    raise BoardError(
        EXIT_CONFIG,
        "NOTION_TOKEN is not set: export it, or add "
        "`export NOTION_TOKEN=...` to ~/.zshrc.local",
    )


def read_json(path: Path) -> Json:
    try:
        return obj(json.loads(path.read_text()))
    except (OSError, ValueError) as exc:
        raise BoardError(EXIT_CONFIG, f"cannot read {path}: {exc}") from exc


@dataclass
class Config:
    data_source: str
    projects: dict[str, str]  # name -> page id without dashes
    groups: dict[str, str]  # agent group key -> project name
    next_order: list[str] = field(default_factory=list)  # project or group names
    tags: dict[str, str] = field(default_factory=dict)  # name -> display tag

    def project_name(self, page_id: str) -> str:
        bare = page_id.replace("-", "")
        return next((n for n, p in self.projects.items() if p == bare), "?")

    def project_id(self, name: str) -> str:
        wanted = name.lower()
        groups = {k.lower(): v.lower() for k, v in self.groups.items()}
        for key in (wanted, groups.get(wanted, "")):
            for project, page_id in self.projects.items():
                if project.lower() == key:
                    return page_id
        valid = ", ".join(sorted({*self.projects, *self.groups}, key=str.lower))
        raise BoardError(EXIT_USAGE, f"unknown project {name!r}; valid: {valid}")


def vault_config_dir() -> Path:
    brain = Path.home() / ".claude" / "second-brain.json"
    vault = text(read_json(brain).get("vault"))
    if not vault:
        raise BoardError(EXIT_CONFIG, f"no vault path in {brain}")
    return Path(vault).expanduser() / "config"


def load_config() -> Config:
    path = vault_config_dir() / "zen-flow.json"
    raw = read_json(path)
    source = text(obj(raw.get("board")).get("tasks_data_source"))
    source = source.removeprefix("collection://")
    if not source:
        raise BoardError(EXIT_CONFIG, f"no board.tasks_data_source in {path}")
    projects = {
        text(p.get("name")): text(p.get("page_id")).replace("-", "")
        for p in map(obj, arr(raw.get("projects")))
        if text(p.get("name")) and text(p.get("page_id"))
    }
    groups = {k: text(v) for k, v in obj(raw.get("agent_groups")).items() if text(v)}
    by_group = {k.lower(): v for k, v in groups.items()}
    order = [text(n) for n in arr(raw.get("next_order")) if text(n)]
    order = [n if n in projects else by_group.get(n.lower(), n) for n in order]
    tags = {
        text(p.get("name")): text(p.get("tag"))
        for p in map(obj, arr(raw.get("projects")))
        if text(p.get("name")) and text(p.get("tag"))
    }
    return Config(
        data_source=source,
        projects=projects,
        groups=groups,
        next_order=order,
        tags=tags,
    )


# =========================================================================== #
# HTTP                                                                         #
# =========================================================================== #


def urllib_transport(
    method: str, url: str, data: bytes | None, headers: dict[str, str]
) -> tuple[int, dict[str, str], bytes]:
    req = urllib.request.Request(url, data=data, headers=headers, method=method)
    try:
        with urllib.request.urlopen(req, timeout=30) as resp:
            hdrs = {k.lower(): v for k, v in resp.headers.items()}
            body: bytes = resp.read()
            return resp.status, hdrs, body
    except urllib.error.HTTPError as exc:
        return exc.code, {k.lower(): v for k, v in exc.headers.items()}, exc.read()


transport: Transport = urllib_transport


def retry_after(headers: dict[str, str]) -> float:
    try:
        return max(0.0, float(headers.get("retry-after", "1")))
    except ValueError:
        return 1.0


class Notion:
    def __init__(self, token: str, send: Transport) -> None:
        self.token = token
        self.send = send

    def request(self, method: str, path: str, body: Json | None = None) -> Json:
        data = json.dumps(body).encode() if body is not None else None
        headers = {
            "Authorization": f"Bearer {self.token}",
            "Notion-Version": NOTION_VERSION,
            "Content-Type": "application/json",
        }
        attempt = 0
        while True:
            try:
                status, hdrs, raw = self.send(method, API + path, data, headers)
            except OSError as exc:
                raise BoardError(EXIT_API, f"{method} {path}: {exc}") from exc
            if status == 429 and attempt < RETRIES:
                attempt += 1
                sleep(retry_after(hdrs))
                continue
            try:
                payload = obj(json.loads(raw or b"{}"))
            except ValueError:
                payload = {}
            if status >= 400:
                detail = text(payload.get("message"))
                raise BoardError(
                    EXIT_API, f"{method} {path}: HTTP {status} {detail}".rstrip()
                )
            return payload


# =========================================================================== #
# Tasks                                                                        #
# =========================================================================== #


@dataclass
class Task:
    id: int | None
    title: str
    status: str
    project: str
    tags: list[str]
    priority: str
    related: list[str]  # page IDs without dashes
    due: str
    last_edited: str
    created: str
    url: str
    page_id: str

    def line(self) -> str:
        num = f"#{self.id}" if self.id is not None else "#?"
        due = f"  (due {self.due})" if self.due else ""
        prio = f"  [{self.priority}]" if self.priority else ""
        return (
            f"{num}  {self.status or 'Inbox'}  {self.project}{prio}  {self.title}{due}"
        )

    def to_json(self) -> Json:
        out: Json = asdict(self)
        out["status"] = self.status or "Inbox"
        out["priority"] = self.priority or None
        del out["created"], out["page_id"]
        return out


def relation_ids(prop: object) -> list[str]:
    return [
        text(obj(r).get("id")).replace("-", "")
        for r in arr(obj(prop).get("relation"))
        if text(obj(r).get("id"))
    ]


def parse_task(page: Json, cfg: Config) -> Task:
    props = obj(page.get("properties"))
    title = "".join(
        text(obj(t).get("plain_text")) for t in arr(obj(props.get(TITLE)).get("title"))
    )
    number = obj(obj(props.get(UNIQUE_ID)).get("unique_id")).get("number")
    relation = arr(obj(props.get(PROJECT)).get("relation"))
    project = cfg.project_name(text(obj(relation[0]).get("id"))) if relation else "-"
    return Task(
        id=number if isinstance(number, int) else None,
        title=title,
        status=text(obj(obj(props.get(STATUS)).get("select")).get("name")),
        project=project,
        tags=[
            text(obj(t).get("name"))
            for t in arr(obj(props.get(TAGS)).get("multi_select"))
        ],
        priority=text(obj(obj(props.get(PRIORITY)).get("select")).get("name")),
        related=relation_ids(props.get(RELATED)),
        due=text(obj(obj(props.get(DUE)).get("date")).get("start"))[:10],
        last_edited=text(page.get("last_edited_time")),
        created=text(page.get("created_time")),
        url=text(page.get("url")),
        page_id=text(page.get("id")),
    )


def query(client: Notion, cfg: Config, filter_: Json) -> list[Json]:
    pages: list[Json] = []
    cursor = ""
    while True:
        body: Json = {"filter": filter_, "page_size": 100}
        if cursor:
            body["start_cursor"] = cursor
        res = client.request("POST", f"/data_sources/{cfg.data_source}/query", body)
        pages.extend(obj(p) for p in arr(res.get("results")))
        cursor = text(res.get("next_cursor"))
        if res.get("has_more") is not True or not cursor:
            return pages


STATUS_ORDER = [IN_PROGRESS, TODO, BLOCKED, INBOX]


def open_filter(order: list[str]) -> Json:
    clauses: list[object] = [
        {"property": STATUS, "select": {"equals": s}} for s in order if s
    ]
    clauses.append({"property": STATUS, "select": {"is_empty": True}})
    return {"or": clauses}


def timestamp(iso: str) -> float:
    try:
        return datetime.fromisoformat(iso).timestamp()
    except ValueError:
        return 0.0


def priority_rank(priority: str) -> int:
    return (
        PRIORITY_ORDER.index(priority)
        if priority in PRIORITY_ORDER
        else len(PRIORITY_ORDER)
    )


def project_rank(project: str, order: list[str]) -> int:
    names = [n.lower() for n in order]
    return names.index(project.lower()) if project.lower() in names else len(names)


# Names each rank() key, in order, for `next --json`'s "rule".
RANK_RULES = ["in_progress", "priority", "next_order", "due", "oldest"]


def rank(task: Task, order: list[str]) -> tuple[int, int, int, str, float]:
    group = (
        STATUS_ORDER.index(task.status)
        if task.status in STATUS_ORDER
        else len(STATUS_ORDER)
    )
    if task.status == TODO:
        due = task.due or "9999-99-99"
        return (
            group,
            priority_rank(task.priority),
            project_rank(task.project, order),
            due,
            timestamp(task.created),
        )
    return group, 0, 0, "", -timestamp(task.last_edited)


def open_tasks(client: Notion, cfg: Config) -> list[Task]:
    tasks = [parse_task(p, cfg) for p in query(client, cfg, open_filter(STATUS_ORDER))]
    return sorted(tasks, key=lambda t: rank(t, cfg.next_order))


def deciding_rule(pick: Task, runner_up: Task | None, order: list[str]) -> str:
    if runner_up is None:
        return "only"
    if pick.status == IN_PROGRESS:
        return "latest_edit" if runner_up.status == IN_PROGRESS else "in_progress"
    pairs = zip(rank(pick, order), rank(runner_up, order), RANK_RULES)
    return next((rule for a, b, rule in pairs if a != b), "oldest")


def recommend(
    tasks: list[Task], order: list[str], agent: bool = False
) -> tuple[Task | None, str, str]:
    """`tasks` must already be in rank order. Returns (pick, reason, rule)."""
    if agent:
        ready = [t for t in tasks if t.status == TODO and HUMAN_ONLY not in t.tags]
    else:
        ready = [t for t in tasks if t.status not in (BLOCKED, INBOX)]
    if not ready:
        return None, "nothing open", ""
    pick, runner_up = ready[0], (ready[1] if len(ready) > 1 else None)
    rule = deciding_rule(pick, runner_up, order)
    if pick.status == IN_PROGRESS:
        return pick, "already in progress: finish it before starting new work", rule
    if pick.due:
        reason = f"nearest due date ({pick.due})"
    else:
        reason = "oldest To Do; none has a due date"
    if rule == "next_order":
        reason = f"{pick.project} first at equal priority (next_order); {reason}"
    if pick.priority:
        reason = f"{pick.priority} priority; {reason}"
    return pick, reason, rule


UUID = re.compile(r"[0-9a-f]{8}-?[0-9a-f]{4}-?[0-9a-f]{4}-?[0-9a-f]{4}-?[0-9a-f]{12}")


def trailing_uuid(value: str) -> str:
    for tail in (value[-36:], value[-32:]):
        if UUID.fullmatch(tail):
            return tail.replace("-", "")
    return ""


def page_id_from(ref: str) -> str:
    ref = ref.strip().lower()
    if "://" not in ref:
        if "/" not in ref:
            return ref.replace("-", "") if UUID.fullmatch(ref) else ""
        ref = "https://" + ref
    url = urlparse(ref)
    # A database view URL names the open page in ?p=, not the path.
    for candidate in [*parse_qs(url.query).get("p", []), url.path.rstrip("/")]:
        page_id = trailing_uuid(candidate)
        if page_id:
            return page_id
    return ""


def resolve(client: Notion, cfg: Config, ref: str) -> str:
    m = re.fullmatch(r"#?(\d+)", ref.strip())
    if m:
        number = int(m.group(1))
        pages = query(
            client, cfg, {"property": UNIQUE_ID, "unique_id": {"equals": number}}
        )
        if not pages:
            raise BoardError(EXIT_USAGE, f"no task #{number} on the board")
        return text(pages[0].get("id")).replace("-", "")
    page_id = page_id_from(ref)
    if not page_id:
        raise BoardError(
            EXIT_USAGE, f"{ref!r} is not a task number, page URL or page UUID"
        )
    return page_id


def set_status(client: Notion, cfg: Config, page_id: str, props: Json) -> Task:
    page = client.request("PATCH", f"/pages/{page_id}", {"properties": props})
    return parse_task(page, cfg)


def dated_paragraph(note: str) -> Json:
    rich_text = [
        {
            "type": "text",
            "text": {"content": f"{today().isoformat()}:"},
            "annotations": {"bold": True},
        },
        {"type": "text", "text": {"content": f" {note}"}},
    ]
    return {
        "object": "block",
        "type": "paragraph",
        "paragraph": {"rich_text": rich_text},
    }


def append_note(client: Notion, page_id: str, note: str) -> None:
    block = dated_paragraph(note)
    client.request("PATCH", f"/blocks/{page_id}/children", {"children": [block]})


MINE_SECTION = "Your part (Human Only)"


def heading_level(block: Json) -> int:
    """1 to 3 for a heading, else 0."""
    kind = text(block.get("type"))
    return int(kind[-1]) if kind in ("heading_1", "heading_2", "heading_3") else 0


def mine_spot(blocks: list[Json]) -> tuple[str, bool] | None:
    """(block to append after, "Now" is missing); None without the section."""

    def named(i: int, title: str) -> bool:
        return heading_level(blocks[i]) > 0 and plain(blocks[i]).strip() == title

    total = len(blocks)
    start = next((i for i in range(total) if named(i, MINE_SECTION)), None)
    if start is None:
        return None
    level = heading_level(blocks[start])
    end = next(
        (i for i in range(start + 1, total) if 0 < heading_level(blocks[i]) <= level),
        total,
    )
    now = next((i for i in range(start + 1, end) if named(i, "Now")), None)
    anchor = start if now is None else now
    stop = next((i for i in range(anchor + 1, end) if heading_level(blocks[i])), end)
    while stop - 1 > anchor and blocks[stop - 1].get("type") == "divider":
        stop -= 1
    return text(blocks[stop - 1].get("id")), now is None


def append_todo(client: Notion, page_id: str, item: str, mine: bool = False) -> None:
    rich_text = [{"type": "text", "text": {"content": item}}]
    block = {
        "object": "block",
        "type": "to_do",
        "to_do": {"rich_text": rich_text, "checked": False},
    }
    body: Json = {"children": [block]}
    spot = mine_spot(children(client, page_id)) if mine else None
    if spot:
        after, make_now = spot
        if make_now:
            title = [{"type": "text", "text": {"content": "Now"}}]
            now = {"type": "heading_3", "heading_3": {"rich_text": title}}
            body["children"] = [{"object": "block", **now}, block]
        body["position"] = {"type": "after_block", "after_block": {"id": after}}
    client.request("PATCH", f"/blocks/{page_id}/children", body)


def conclude(client: Notion, cfg: Config, page_id: str, status: str) -> Task:
    props: Json = {
        STATUS: {"select": {"name": status}},
        CONCLUSION: {"date": {"start": today().isoformat()}},
    }
    return set_status(client, cfg, page_id, props)


def children(client: Notion, page_id: str) -> list[Json]:
    blocks: list[Json] = []
    cursor = ""
    while True:
        path = f"/blocks/{page_id}/children?page_size=100"
        if cursor:
            path += f"&start_cursor={cursor}"
        res = client.request("GET", path)
        blocks.extend(obj(b) for b in arr(res.get("results")))
        cursor = text(res.get("next_cursor"))
        if res.get("has_more") is not True or not cursor:
            return blocks


def plain(block: Json) -> str:
    body = obj(block.get(text(block.get("type"))))
    return "".join(
        text(obj(t).get("plain_text")) or text(obj(obj(t).get("text")).get("content"))
        for t in arr(body.get("rich_text"))
    )


def day_of(iso: str) -> date | None:
    try:
        return date.fromisoformat(iso[:10])
    except ValueError:
        return None


LIST_KINDS = ("bulleted_list_item", "numbered_list_item", "to_do", "toggle")
TEXT_KINDS = ("paragraph", "quote", "callout", "code", "divider", "table", *LIST_KINDS)
# Layout only: their children are the content.
CONTAINERS = ("column_list", "column", "synced_block")


def table_lines(rows: list[Json]) -> list[str]:
    def cell(value: object) -> str:
        joined = plain({"type": "c", "c": {"rich_text": value}})
        return joined.replace("|", "\\|").replace("\n", " ")

    out: list[str] = []
    for row in rows:
        cells = [cell(c) for c in arr(obj(row.get("table_row")).get("cells"))]
        out.append(f"| {' | '.join(cells)} |")
        if len(out) == 1:
            out.append(f"|{' --- |' * len(cells)}")
    return out


def block_lines(block: Json, kind: str, number: int, nested: list[str]) -> list[str]:
    """One block and its already rendered children."""
    body = plain(block)
    data = obj(block.get(kind))
    if kind == "code":
        fence = "```"
        while fence in body:
            fence += "`"
        language = text(data.get("language")).replace("plain text", "")
        return [f"{fence}{language}", *body.split("\n"), fence, *nested]
    if kind in ("quote", "callout"):
        inner = [*body.split("\n"), *nested]
        return [f"> {line}".rstrip() for line in inner]
    if kind == "divider":
        return ["---"]
    mark = ""
    if kind.startswith("heading_"):
        mark = "#" * int(kind.removeprefix("heading_")) + " "
    elif kind == "numbered_list_item":
        mark = f"{number}. "
    elif kind == "to_do":
        mark = "- [x] " if data.get("checked") is True else "- [ ] "
    elif kind in LIST_KINDS:
        mark = "- "
    pad = " " * (3 if kind == "numbered_list_item" else 2)
    first, *rest = body.split("\n")
    own = [f"{mark}{first}".rstrip(), *(f"{pad}{line}" for line in rest)]
    return [*own, *(f"{pad}{line}".rstrip() for line in nested)]


def markdown(client: Notion, blocks: list[Json], left_out: dict[str, int]) -> list[str]:
    """The blocks as markdown lines; counts what it cannot render in `left_out`."""
    out: list[str] = []
    number, previous = 0, ""
    for block in blocks:
        kind = text(block.get("type"))
        known = kind in TEXT_KINDS or re.fullmatch(r"heading_\d", kind)
        container = kind in CONTAINERS and block.get("has_children") is True
        if not known and not container:
            left_out[kind] = left_out.get(kind, 0) + 1
            continue
        below = (
            children(client, text(block.get("id")))
            if block.get("has_children") is True
            else []
        )
        if kind == "table":
            lines = table_lines(below)
        else:
            nested = markdown(client, below, left_out)
            number = number + 1 if kind == "numbered_list_item" else 0
            lines = nested if container else block_lines(block, kind, number, nested)
        if not any(lines):
            continue
        if out and not (kind in LIST_KINDS and previous in LIST_KINDS):
            out.append("")
        out.extend(lines)
        previous = kind
    return out


@dataclass
class Checklist:
    id: int | None
    open: int
    oldest_days: int | None
    checked: str


def open_items(blocks: list[Json]) -> list[Json]:
    return [
        b
        for b in blocks
        if b.get("type") == "to_do" and obj(b.get("to_do")).get("checked") is not True
    ]


def checklist_item(
    client: Notion,
    cfg: Config,
    page_id: str,
    item: str,
    check: bool,
    mine: bool = False,
) -> Checklist:
    checked = ""
    if check:
        match = next(
            (
                b
                for b in open_items(children(client, page_id))
                if plain(b).startswith(item)
            ),
            None,
        )
        if match is None:
            raise BoardError(EXIT_USAGE, f"no open item starting with {item!r}")
        checked = plain(match)
        client.request(
            "PATCH", f"/blocks/{text(match.get('id'))}", {"to_do": {"checked": True}}
        )
    else:
        append_todo(client, page_id, item, mine)
    task = parse_task(client.request("GET", f"/pages/{page_id}"), cfg)
    items = open_items(children(client, page_id))
    days = [d for d in (day_of(text(b.get("created_time"))) for b in items) if d]
    oldest = (today() - min(days)).days if days else None
    return Checklist(task.id, len(items), oldest, checked)


DATED = re.compile(r"(\d{4}-\d{2}-\d{2}):")
STALE_STATUSES = [IN_PROGRESS, TODO, BLOCKED]


def newest_note(blocks: list[Json]) -> date | None:
    """Newest dated note, or checklist item added, so a live checklist isn't stale."""
    dates = [
        d
        for b in blocks
        if b.get("type") == "paragraph" and (m := DATED.match(plain(b)))
        for d in [day_of(m.group(1))]
        if d
    ] + [
        d
        for b in blocks
        if b.get("type") == "to_do"
        for d in [day_of(text(b.get("created_time")))]
        if d
    ]
    return max(dates) if dates else None


def stale_tasks(client: Notion, cfg: Config, days: int) -> list[tuple[Task, str, int]]:
    """(task, newest note date or "", age in days), oldest first."""
    status_filter: Json = {
        "or": [{"property": STATUS, "select": {"equals": s}} for s in STALE_STATUSES]
    }
    day = today()
    out: list[tuple[Task, str, int]] = []
    for task in (parse_task(p, cfg) for p in query(client, cfg, status_filter)):
        created = day_of(task.created) or day
        # A note can't predate the page, so a young page can't be stale.
        if (day - created).days < days:
            continue
        note = newest_note(children(client, task.page_id))
        age = (day - (note or created)).days
        if age >= days:
            out.append((task, note.isoformat() if note else "", age))
    return sorted(out, key=lambda t: -t[2])


def agent_priority(value: str) -> str:
    """Option name for `value`; "" clears. High is the user's to set."""
    key = value.strip().lower()
    if key == HIGH.lower():
        raise BoardError(EXIT_USAGE, "High is the user's; set it in Notion")
    if key == "none":
        return ""
    if key not in AGENT_PRIORITIES:
        raise BoardError(EXIT_USAGE, f"priority must be low, medium or none: {value!r}")
    return AGENT_PRIORITIES[key]


def relation(page_ids: list[str]) -> Json:
    return {"relation": [{"id": i} for i in page_ids]}


def set_priority(client: Notion, cfg: Config, page_id: str, value: str) -> Task:
    name = agent_priority(value)
    current = parse_task(client.request("GET", f"/pages/{page_id}"), cfg)
    if current.priority == HIGH:
        raise BoardError(
            EXIT_USAGE, f"#{current.id} is High: only the user changes it in Notion"
        )
    props: Json = {PRIORITY: {"select": {"name": name} if name else None}}
    return set_status(client, cfg, page_id, props)


def relate_tasks(client: Notion, cfg: Config, page_id: str, others: list[str]) -> Task:
    page = client.request("GET", f"/pages/{page_id}")
    links = obj(obj(page.get("properties")).get(RELATED))
    if links.get("has_more") is True:
        raise BoardError(EXIT_API, "too many Related Tasks to read; link in Notion")
    existing = parse_task(page, cfg).related
    union = [*existing, *(o for o in others if o != page_id)]
    props: Json = {RELATED: relation(list(dict.fromkeys(union)))}
    return set_status(client, cfg, page_id, props)


def add_task(
    client: Notion,
    cfg: Config,
    title: str,
    project: str,
    inbox: bool,
    human_only: bool,
    human_approval: bool = False,
    priority: str = "",
    related: list[str] | None = None,
    paragraphs: list[str] | None = None,
) -> Task:
    name = agent_priority(priority) if priority else ""
    links = [resolve(client, cfg, ref) for ref in related or []]
    props: Json = {
        TITLE: {"title": [{"type": "text", "text": {"content": title}}]},
        PROJECT: {"relation": [{"id": cfg.project_id(project)}]},
    }
    if not inbox:
        props[STATUS] = {"select": {"name": TODO}}
    tags = [
        name
        for name, on in ((HUMAN_ONLY, human_only), (HUMAN_APPROVAL, human_approval))
        if on
    ]
    if tags:
        props[TAGS] = {"multi_select": [{"name": t} for t in tags]}
    if name:
        props[PRIORITY] = {"select": {"name": name}}
    if links:
        props[RELATED] = relation(list(dict.fromkeys(links)))
    body: Json = {
        "parent": {"type": "data_source_id", "data_source_id": cfg.data_source},
        "properties": props,
    }
    if paragraphs:
        body["children"] = [dated_paragraph(p) for p in paragraphs]
    task = parse_task(client.request("POST", "/pages", body), cfg)
    if task.id is None:
        raise BoardError(EXIT_API, f"created {task.url} but the response has no ID")
    return task


# =========================================================================== #
# Proposals store                                                              #
# =========================================================================== #

# zen-inbox owns user_version on this db: never set it here.
SCHEMA = """
CREATE TABLE IF NOT EXISTS task_proposals (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  title TEXT NOT NULL,
  project TEXT NOT NULL,
  origin TEXT NOT NULL DEFAULT '',
  why TEXT NOT NULL DEFAULT '',
  asked TEXT NOT NULL DEFAULT '',
  priority TEXT NOT NULL DEFAULT '',
  human_only INTEGER NOT NULL DEFAULT 0,
  human_approval INTEGER NOT NULL DEFAULT 0,
  session_id TEXT NOT NULL DEFAULT '',
  role TEXT NOT NULL DEFAULT '',
  leftover INTEGER NOT NULL DEFAULT 0,
  status TEXT NOT NULL,
  choices TEXT NOT NULL DEFAULT '',
  fold_into TEXT NOT NULL DEFAULT '',
  decision_id TEXT NOT NULL DEFAULT '',
  task_id TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL,
  asked_at TEXT NOT NULL DEFAULT '',
  settled_at TEXT NOT NULL DEFAULT '',
  settled_by TEXT NOT NULL DEFAULT '',
  settled_why TEXT NOT NULL DEFAULT ''
)
"""


def stamp(moment: datetime | None = None) -> str:
    """UTC ISO as zen-inbox's Stamp, so stored times compare as text."""
    at = moment or now()
    return at.astimezone(UTC).strftime("%Y-%m-%dT%H:%M:%S+00:00")


def local_midnight() -> datetime:
    day = today()
    return datetime(day.year, day.month, day.day).astimezone()


def db_path() -> Path:
    override = os.environ.get("ZEN_FLOW_DB")
    return Path(override) if override else vault_config_dir() / "zen-flow.db"


@contextmanager
def store() -> Iterator[sqlite3.Connection]:
    """The existing zen-flow db; never creates one."""
    path = db_path()
    try:
        db = sqlite3.connect(
            path.resolve().as_uri() + "?mode=rw", uri=True, isolation_level=None
        )
        try:
            db.row_factory = sqlite3.Row
            db.execute("PRAGMA busy_timeout = 5000")
            db.execute(SCHEMA)
            yield db
        finally:
            db.close()
    except sqlite3.Error as exc:
        raise BoardError(EXIT_CONFIG, f"zen-flow db {path}: {exc}") from exc


@dataclass
class Proposal:
    id: int
    title: str
    project: str
    origin: str
    why: str
    priority: str
    human_only: bool
    human_approval: bool
    role: str
    leftover: bool
    status: str
    choices: str
    fold_into: str
    decision_id: str
    task_id: str
    created_at: str
    asked_at: str
    settled_by: str
    settled_why: str

    def line(self) -> str:
        origin = f"  from #{self.origin}" if self.origin else ""
        return (
            f"p{self.id}  {self.status}  {self.project}  {self.title}{origin}"
            f"  : {self.why}"
        )


def to_proposal(row: sqlite3.Row) -> Proposal:
    def value(key: str) -> str:
        return str(row[key])

    return Proposal(
        id=int(row["id"]),
        title=value("title"),
        project=value("project"),
        origin=value("origin"),
        why=value("why"),
        priority=value("priority"),
        human_only=bool(row["human_only"]),
        human_approval=bool(row["human_approval"]),
        role=value("role"),
        leftover=bool(row["leftover"]),
        status=value("status"),
        choices=value("choices"),
        fold_into=value("fold_into"),
        decision_id=value("decision_id"),
        task_id=value("task_id"),
        created_at=value("created_at"),
        asked_at=value("asked_at"),
        settled_by=value("settled_by"),
        settled_why=value("settled_why"),
    )


def select(db: sqlite3.Connection, *statuses: str) -> list[Proposal]:
    """Oldest first; every row when no status is given."""
    where = ""
    if statuses:
        where = f" WHERE status IN ({', '.join('?' * len(statuses))})"
    sql = f"SELECT * FROM task_proposals{where} ORDER BY id"
    return [to_proposal(r) for r in db.execute(sql, statuses)]


def update(db: sqlite3.Connection, ident: int, **values: str) -> None:
    columns = ", ".join(f"{name} = ?" for name in values)
    db.execute(
        f"UPDATE task_proposals SET {columns} WHERE id = ?", (*values.values(), ident)
    )


def claim(db: sqlite3.Connection, proposal: Proposal) -> bool:
    """Move the row to `applying` only if nobody moved it since it was read."""
    cursor = db.execute(
        "UPDATE task_proposals SET status = 'applying'"
        " WHERE id = ? AND status = ? AND decision_id = ?",
        (proposal.id, proposal.status, proposal.decision_id),
    )
    return cursor.rowcount == 1


def reopen(db: sqlite3.Connection, ident: int) -> None:
    update(
        db,
        ident,
        status="open",
        decision_id="",
        choices="",
        fold_into="",
        asked_at="",
    )


def settle_row(
    db: sqlite3.Connection,
    ident: int,
    status: str,
    by: str,
    reason: str = "",
    task_id: str = "",
) -> None:
    update(
        db,
        ident,
        status=status,
        settled_at=stamp(),
        settled_by=by,
        settled_why=reason,
        task_id=task_id,
    )


def is_agent() -> bool:
    return any(os.environ.get(name) for name in AGENT_ENV)


def one_line(value: str, flag: str) -> str:
    line = value.strip()
    if not line or "\n" in line or "\r" in line or len(line) > WHY_LIMIT:
        raise BoardError(
            EXIT_USAGE, f"{flag} takes one non-empty line of at most {WHY_LIMIT}"
        )
    return line


def clip(value: str) -> str:
    return value if len(value) <= WHY_LIMIT else value[: WHY_LIMIT - 1] + "…"


def propose(
    cfg: Config,
    title: str,
    project: str,
    why: str | None,
    related: list[str],
    priority: str = "",
    human_only: bool = False,
    human_approval: bool = False,
    leftover: bool = False,
) -> tuple[int, str]:
    """Store a proposal without touching Notion; returns (id, status)."""
    if why is None:
        raise BoardError(
            EXIT_USAGE,
            'agents do not create tasks: pass --why "<one line>" to propose it,'
            " or fix, fold or drop it",
        )
    why = one_line(why, "--why")
    title = title.strip()
    if not title:
        raise BoardError(EXIT_USAGE, "title is empty")
    origin = ""
    if related:
        match = re.fullmatch(r"#?(\d+)", related[0].strip())
        if not match:
            raise BoardError(EXIT_USAGE, "a proposal's --related takes a task number")
        origin = match[1]
    name = cfg.project_name(cfg.project_id(project))
    level = agent_priority(priority) if priority else ""
    with store() as db:
        # Write lock first, so two sessions cannot both insert the same title.
        db.execute("BEGIN IMMEDIATE")
        for row in select(db, "open", "asked"):
            if row.project == name and row.title.casefold() == title.casefold():
                if row.status == "open":
                    update(db, row.id, why=clip(f"{row.why} · {why}"))
                db.execute("COMMIT")
                return row.id, row.status
        cursor = db.execute(
            "INSERT INTO task_proposals (title, project, origin, why, priority,"
            " human_only, human_approval, session_id, role, leftover, status,"
            " created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'open', ?)",
            (
                title,
                name,
                origin,
                why,
                level,
                int(human_only),
                int(human_approval),
                os.environ.get("AGENT_MANAGER_SESSION_ID", ""),
                os.environ.get("ZEN_ROLE", ""),
                int(leftover),
                stamp(),
            ),
        )
        ident = cursor.lastrowid or 0
        db.execute("COMMIT")
    return ident, "open"


def add_asked(
    client: Notion,
    cfg: Config,
    title: str,
    project: str,
    words: str,
    create: Callable[[list[str]], Task],
) -> Task:
    """Create a task on the user's words and keep a `direct` row of it."""
    name = cfg.project_name(cfg.project_id(project))
    with store() as db:
        cursor = db.execute(
            "INSERT INTO task_proposals (title, project, asked, session_id, role,"
            " status, created_at) VALUES (?, ?, ?, ?, ?, 'direct', ?)",
            (
                title,
                name,
                words,
                os.environ.get("AGENT_MANAGER_SESSION_ID", ""),
                os.environ.get("ZEN_ROLE", ""),
                stamp(),
            ),
        )
        ident = cursor.lastrowid or 0
        try:
            task = create([f'Asked by the user: "{words}"'])
        except BoardError:
            db.execute("DELETE FROM task_proposals WHERE id = ?", (ident,))
            raise
        update(db, ident, task_id=str(task.id))
    return task


# =========================================================================== #
# Proposals: triage, ask, apply                                                #
# =========================================================================== #


def run_inbox(args: list[str]) -> tuple[int, str, str]:
    try:
        done = subprocess.run(
            ["zen-inbox", *args], capture_output=True, text=True, check=False
        )
    except OSError as exc:
        raise BoardError(EXIT_API, f"zen-inbox: {exc}") from exc
    return done.returncode, done.stdout, done.stderr


inbox_runner: Callable[[list[str]], tuple[int, str, str]] = run_inbox


def inbox_json(args: list[str]) -> Json:
    code, out, err = inbox_runner(args)
    if code != 0:
        raise BoardError(EXIT_API, f"zen-inbox {args[0]}: {err.strip()}")
    try:
        return obj(json.loads(out))
    except ValueError as exc:
        raise BoardError(EXIT_API, f"zen-inbox {args[0]}: bad JSON") from exc


def show_decision(decision_id: str) -> Json | None:
    """None when zen-inbox has no such decision."""
    code, out, err = inbox_runner(["show", decision_id, "--json"])
    if code != 0:
        if "no decision" in err:
            return None
        raise BoardError(EXIT_API, f"zen-inbox show: {err.strip()}")
    try:
        return obj(json.loads(out))
    except ValueError as exc:
        raise BoardError(EXIT_API, "zen-inbox show: bad JSON") from exc


def open_page(client: Notion, cfg: Config, number: str) -> str:
    """The page id of an open task, "" when it is closed or gone."""
    try:
        found = task_of(client, cfg, number)
    except BoardError as exc:
        if exc.code != EXIT_USAGE:
            raise
        return ""
    return found.page_id.replace("-", "") if found.status in STATUS_ORDER else ""


def fold_target(proposal: Proposal, tasks: list[Task]) -> str:
    """The open origin, else the project's oldest open leftovers task, else ""."""
    if any(str(t.id) == proposal.origin for t in tasks):
        return proposal.origin
    lists = [
        t
        for t in tasks
        if t.id is not None
        and t.project == proposal.project
        and "leftovers" in t.title.lower()
    ]
    if not lists:
        return ""
    return str(min(lists, key=lambda t: timestamp(t.created)).id)


def perform(
    db: sqlite3.Connection,
    client: Notion,
    cfg: Config,
    proposal: Proposal,
    outcome: str,
    by: str,
    note: str = "",
    reason: str = "",
    target: str = "",
) -> str:
    """Run a claimed row's outcome and return the change line. A Notion error
    puts the row back as it was read."""
    ident = proposal.id
    target = target or proposal.fold_into
    try:
        if outcome == "drop":
            settle_row(db, ident, "dropped", by, reason)
            return f"p{ident} dropped: {proposal.title}"
        if outcome == "fold":
            page_id = open_page(client, cfg, target)
            if not page_id:
                reopen(db, ident)
                return f"p{ident} reopened: #{target} is closed"
            item = f"{proposal.title}: {proposal.why}"
            if note:
                item += f" ({note})"
            append_todo(client, page_id, item)
            settle_row(db, ident, "folded", by, reason, target)
            return f"p{ident} folded into #{target}: {proposal.title}"
        origin = f" from #{proposal.origin}" if proposal.origin else ""
        paragraphs = [f"Proposed{origin}: {proposal.why}"]
        if note:
            paragraphs.append(f"Note: {note}")
        related: list[str] = []
        if proposal.origin:
            try:
                related = [resolve(client, cfg, proposal.origin)]
            except BoardError as exc:
                if exc.code != EXIT_USAGE:
                    raise
        task = add_task(
            client,
            cfg,
            proposal.title,
            proposal.project,
            False,
            proposal.human_only,
            proposal.human_approval,
            proposal.priority,
            related,
            paragraphs,
        )
        settle_row(db, ident, "made", by, reason, str(task.id))
        return f"p{ident} made #{task.id}: {proposal.title}"
    except BoardError:
        update(db, ident, status=proposal.status)
        raise


OUTCOMES = {"m": "make", "f": "fold", "d": "drop"}


def picked(proposal: Proposal, decision: Json) -> str:
    """The outcome of a pick answer, "" for any other answer."""
    if text(decision.get("answer_kind")) != "pick":
        return ""
    index = "abcd".find(text(decision.get("answer_option")) or "?")
    if not 0 <= index < len(proposal.choices):
        return ""
    return OUTCOMES.get(proposal.choices[index], "")


def apply_answers(
    db: sqlite3.Connection, client: Notion, cfg: Config
) -> tuple[list[str], bool]:
    """Act on answered asks; returns (change lines, whether something failed)."""
    lines: list[str] = []
    failed = False
    for proposal in select(db, "asked", "applying"):
        ident = proposal.id
        if proposal.status == "applying":
            lines.append(f"p{ident} interrupted: check the board, then settle it")
            continue
        try:
            decision = show_decision(proposal.decision_id)
            status = text(decision.get("status")) if decision else "withdrawn"
            if status == "open":
                continue
            if decision is None or status == "withdrawn":
                reopen(db, ident)
                lines.append(f"p{ident} back to open: its ask is gone")
                continue
            outcome = picked(proposal, decision)
            if not outcome:
                said = (
                    text(decision.get("answer_text"))
                    or text(decision.get("note"))
                    or text(decision.get("answer_kind"))
                )
                lines.append(f"p{ident} unsettled: {said}")
                continue
            if claim(db, proposal):
                note = text(decision.get("note"))
                lines.append(
                    perform(db, client, cfg, proposal, outcome, "user", note=note)
                )
        except BoardError as exc:
            print(f"zen-board: p{ident}: {exc}", file=sys.stderr)
            failed = True
    return lines, failed


def expire_old(db: sqlite3.Connection) -> list[str]:
    cutoff = stamp(now() - timedelta(days=EXPIRY_DAYS))
    lines: list[str] = []
    for proposal in select(db, "asked"):
        if proposal.asked_at > cutoff:
            continue
        decision = show_decision(proposal.decision_id)
        if decision is None or text(decision.get("status")) != "open":
            continue
        code, _, err = inbox_runner(["withdraw", proposal.decision_id, "--force"])
        # 3: withdrawn, but the gone session could not be told.
        if code not in (0, 3):
            print(f"zen-board: p{proposal.id}: {err.strip()}", file=sys.stderr)
            continue
        settle_row(db, proposal.id, "expired", "")
        lines.append(f"p{proposal.id} expired: {proposal.title}")
    return lines


def file_ask(
    db: sqlite3.Connection,
    proposal: Proposal,
    target: str,
    brief: str,
) -> str:
    choices = "mfd" if target else "md"
    args = ["ask", PSEUDO_TASK, "-q", proposal.title, "-o", "Make it a task"]
    if target:
        args += ["-o", f"Fold into #{target} as a checklist line"]
    args += ["-o", "Drop it"]
    if target:
        args += ["--rec", "b"]
    context = [proposal.project]
    if proposal.origin:
        context.append(f"from #{proposal.origin}")
    context.append(f"by {proposal.role or 'session'}: {proposal.why}")
    args += ["--context", " · ".join(context)]
    args += ["--title", "New task proposals", "--brief", brief, "--json"]
    decision_id = text(inbox_json(args).get("id"))
    if not decision_id:
        raise BoardError(EXIT_API, "zen-inbox ask returned no id")
    update(
        db,
        proposal.id,
        status="asked",
        decision_id=decision_id,
        choices=choices,
        fold_into=target,
        asked_at=stamp(),
    )
    return decision_id


@dataclass
class Asked:
    changes: list[str]
    asked: list[str]
    waiting: int
    failed: bool


def ask_user(db: sqlite3.Connection, client: Notion, cfg: Config) -> Asked:
    changes, failed = apply_answers(db, client, cfg)
    changes += expire_old(db)
    leftovers = [p for p in select(db, "open") if p.leftover]
    waiting = len(select(db, "asked"))
    queued = [p for p in select(db, "open") if not p.leftover]
    tasks = open_tasks(client, cfg) if leftovers or (queued and not waiting) else []
    for proposal in leftovers:
        if not claim(db, proposal):
            continue
        target = fold_target(proposal, tasks)
        outcome = "fold" if target else "drop"
        try:
            changes.append(
                perform(
                    db, client, cfg, proposal, outcome, "triage",
                    reason="merge leftover", target=target,
                )
            )  # fmt: skip
        except BoardError as exc:
            print(f"zen-board: p{proposal.id}: {exc}", file=sys.stderr)
            failed = True
    asked: list[str] = []
    if not waiting:
        batch = queued[:ASK_LIMIT]
        brief = f"{len(batch)} to pick, {len(queued) - len(batch)} more wait"
        for proposal in batch:
            target = fold_target(proposal, tasks)
            try:
                decision_id = file_ask(db, proposal, target, brief)
            except BoardError as exc:
                print(f"zen-board: p{proposal.id}: {exc}", file=sys.stderr)
                failed = True
                break
            asked.append(f"p{proposal.id} asked: {decision_id}")
    return Asked(changes, asked, waiting, failed)


def proposal_id(ref: str) -> int:
    match = re.fullmatch(r"p(\d+)", ref.strip().lower())
    if not match:
        raise BoardError(EXIT_USAGE, f"{ref!r} is not a proposal id like p12")
    return int(match[1])


def find_proposal(db: sqlite3.Connection, ref: str) -> Proposal:
    ident = proposal_id(ref)
    found = next((p for p in select(db) if p.id == ident), None)
    if found is None:
        raise BoardError(EXIT_USAGE, f"no proposal p{ident}")
    return found


def merge_proposal(
    db: sqlite3.Connection, proposal: Proposal, into: str, reason: str
) -> str:
    db.execute("BEGIN IMMEDIATE")
    source = find_proposal(db, f"p{proposal.id}")
    other = find_proposal(db, into)
    if (
        source.status != "open"
        or other.status != "open"
        or other.id == source.id
        or other.project != source.project
    ):
        db.execute("ROLLBACK")
        raise BoardError(
            EXIT_USAGE, "merge --into takes another open proposal of the same project"
        )
    update(db, other.id, why=clip(f"{other.why} · {source.title}"))
    settle_row(db, source.id, "merged", "triage", reason)
    db.execute("COMMIT")
    return f"p{source.id} merged into p{other.id}: {source.title}"


def triage_proposal(
    db: sqlite3.Connection, ref: str, verb: str, into: str, why: str
) -> str:
    if verb not in ("fold", "drop", "merge"):
        raise BoardError(EXIT_USAGE, "triage takes fold, drop or merge")
    reason = one_line(why, "--why")
    proposal = find_proposal(db, ref)
    if proposal.status != "open":
        raise BoardError(
            EXIT_USAGE, f"p{proposal.id} is {proposal.status}: triage takes open ones"
        )
    if verb == "merge":
        return merge_proposal(db, proposal, into, reason)
    if verb == "drop":
        if not claim(db, proposal):
            raise BoardError(EXIT_USAGE, f"p{proposal.id} changed meanwhile")
        settle_row(db, proposal.id, "dropped", "triage", reason)
        return f"p{proposal.id} dropped: {proposal.title}"
    client, cfg = connect()
    if into:
        match = re.fullmatch(r"#?(\d+)", into.strip())
        if not match or not open_page(client, cfg, match[1]):
            raise BoardError(EXIT_USAGE, f"--into {into!r} is not an open task")
        target = match[1]
    else:
        target = fold_target(proposal, open_tasks(client, cfg))
    if not target:
        raise BoardError(EXIT_USAGE, "no open task to fold into: pass --into")
    if not claim(db, proposal):
        raise BoardError(EXIT_USAGE, f"p{proposal.id} changed meanwhile")
    return perform(
        db, client, cfg, proposal, verb, "triage", reason=reason, target=target
    )


def settle_by_hand(db: sqlite3.Connection, ref: str, outcome: str) -> str:
    if outcome not in OUTCOMES.values():
        raise BoardError(EXIT_USAGE, "settle takes make, fold or drop")
    proposal = find_proposal(db, ref)
    closed_without_pick = False
    if proposal.status == "asked":
        decision = show_decision(proposal.decision_id) or {}
        closed_without_pick = (
            text(decision.get("status")) == "answered"
            and text(decision.get("answer_kind")) != "pick"
        )
    if proposal.status != "applying" and not closed_without_pick:
        raise BoardError(
            EXIT_USAGE,
            f"p{proposal.id} is not interrupted or answered in words: not settled",
        )
    client, cfg = connect()
    target = proposal.fold_into
    if outcome == "fold" and not target:
        target = fold_target(proposal, open_tasks(client, cfg))
        if not target:
            raise BoardError(EXIT_USAGE, "no open task to fold into")
    if not claim(db, proposal):
        raise BoardError(EXIT_USAGE, f"p{proposal.id} changed meanwhile")
    return perform(db, client, cfg, proposal, outcome, "user", target=target)


# =========================================================================== #
# Counts                                                                       #
# =========================================================================== #


@dataclass
class ProjectCount:
    project: str
    open: int = 0
    opened: int = 0
    closed: int = 0


@dataclass
class Counts:
    open: int
    opened: int
    closed: int
    proposals: int | None
    asked: int | None
    projects: list[ProjectCount]

    def block(self) -> str:
        waiting = "?" if self.proposals is None else str(self.proposals)
        head = (
            f"open {self.open} · today +{self.opened} −{self.closed}"
            f" · proposals {'' if self.proposals is None else 'waiting '}{waiting}"
        )
        if self.asked is not None:
            head += f" · made on your words {self.asked}"
        rows = [
            f"  {p.project:<12}{p.open:>5}   +{p.opened} −{p.closed}"
            for p in self.projects
        ]
        return "\n".join([head, *rows])


def stored_counts() -> tuple[int | None, int | None]:
    """(waiting proposals, today's --asked tasks); Nones without a usable db."""
    try:
        with store() as db:
            waiting = len(select(db, "open", "asked", "applying"))
            since = stamp(local_midnight())
            asked = sum(p.created_at >= since for p in select(db, "direct"))
    except BoardError as exc:
        print(f"zen-board: {exc}", file=sys.stderr)
        return None, None
    return waiting, asked


def board_counts(client: Notion, cfg: Config, tasks: list[Task]) -> Counts:
    rows: dict[str, ProjectCount] = {}

    def row(project: str) -> ProjectCount:
        return rows.setdefault(project, ProjectCount(project))

    for task in tasks:
        row(task.project).open += 1
    created: Json = {
        "timestamp": "created_time",
        "created_time": {"on_or_after": local_midnight().isoformat()},
    }
    opened = [parse_task(p, cfg) for p in query(client, cfg, created)]
    for task in opened:
        row(task.project).opened += 1
    concluded: Json = {
        "property": CONCLUSION,
        "date": {"equals": today().isoformat()},
    }
    closed = [
        t
        for t in (parse_task(p, cfg) for p in query(client, cfg, concluded))
        if t.status in (DONE, WONT_DO)
    ]
    for task in closed:
        row(task.project).closed += 1
    waiting, asked = stored_counts()
    return Counts(
        open=len(tasks),
        opened=len(opened),
        closed=len(closed),
        proposals=waiting,
        asked=asked,
        projects=sorted(rows.values(), key=lambda r: (-r.open, r.project)),
    )


# =========================================================================== #
# CLI                                                                          #
# =========================================================================== #

app = typer.Typer(add_completion=False, help=__doc__, no_args_is_help=True)


def connect() -> tuple[Notion, Config]:
    cfg = load_config()
    return Notion(load_token(), transport), cfg


def fail(exc: BoardError) -> typer.Exit:
    print(f"zen-board: {exc}", file=sys.stderr)
    return typer.Exit(exc.code)


def emit(data: object) -> None:
    print(json.dumps(data, ensure_ascii=False))


JSON_OPT = typer.Option(False, "--json", help="JSON output.")
RELATED_OPT = typer.Option([], "--related", help="Task to link (repeatable).")
OTHERS_ARG = typer.Argument(..., help="Tasks to link.")


@app.command()
def check(as_json: bool = JSON_OPT) -> None:
    """List open tasks: In Progress, To Do, Blocked, Inbox."""
    try:
        client, cfg = connect()
        tasks = open_tasks(client, cfg)
        if as_json:
            emit([t.to_json() for t in tasks])
            return
        for task in tasks:
            print(task.line())
        if not tasks:
            print("nothing open")
    except BoardError as exc:
        raise fail(exc) from exc
    try:
        print(board_counts(client, cfg, tasks).block())
    except BoardError as exc:
        # The list above is the answer; the summary must not fail it.
        print(f"zen-board: counts: {exc}", file=sys.stderr)


@app.command()
def counts(as_json: bool = JSON_OPT) -> None:
    """Per project: open, opened today, closed today; waiting proposals."""
    try:
        client, cfg = connect()
        result = board_counts(client, cfg, open_tasks(client, cfg))
    except BoardError as exc:
        raise fail(exc) from exc
    emit(asdict(result)) if as_json else print(result.block())


@app.command("next")
def next_(
    agent: bool = typer.Option(
        False, "--agent", help="To Do only, skipping Human Only tasks."
    ),
    as_json: bool = JSON_OPT,
) -> None:
    """Recommend one task and say why."""
    try:
        client, cfg = connect()
        tasks = open_tasks(client, cfg)
    except BoardError as exc:
        raise fail(exc) from exc
    pick, reason, rule = recommend(tasks, cfg.next_order, agent)
    if as_json:
        task = pick.to_json() if pick else None
        emit({"task": task, "reason": reason, "rule": rule or None})
    elif pick is None:
        print(reason)
    else:
        print(pick.line())
        print(f"  why: {reason}")


@app.command()
def start(task: str, as_json: bool = JSON_OPT) -> None:
    """Set Status = In Progress."""
    try:
        client, cfg = connect()
        page_id = resolve(client, cfg, task)
        updated = set_status(
            client, cfg, page_id, {STATUS: {"select": {"name": IN_PROGRESS}}}
        )
    except BoardError as exc:
        raise fail(exc) from exc
    emit(updated.to_json()) if as_json else print(updated.line())


@app.command()
def done(
    task: str,
    note: str = typer.Option("", "--note", help="Append a dated note."),
    as_json: bool = JSON_OPT,
) -> None:
    """Set Status = Done and Conclusion Date = today, then append --note."""
    try:
        client, cfg = connect()
        page_id = resolve(client, cfg, task)
        updated = conclude(client, cfg, page_id, DONE)
        if note:
            append_note(client, page_id, note)
    except BoardError as exc:
        raise fail(exc) from exc
    emit(updated.to_json()) if as_json else print(updated.line())


@app.command()
def add(
    title: str,
    project: str = typer.Option(..., "--project", help="Project name or group."),
    inbox: bool = typer.Option(False, "--inbox", help="Leave Status empty."),
    human_only: bool = typer.Option(False, "--human-only", help="Tag Human Only."),
    human_approval: bool = typer.Option(
        False, "--human-approval", help="Tag Human Approval."
    ),
    priority: str = typer.Option("", "--priority", help="low or medium."),
    related: list[str] = RELATED_OPT,
    why: str | None = typer.Option(None, "--why", help="Why a proposal matters."),
    asked: str | None = typer.Option(
        None, "--asked", help="The user's words asking for this task."
    ),
    leftover: bool = typer.Option(False, "--leftover", help="Merge shortcut."),
    as_json: bool = JSON_OPT,
) -> None:
    """Create a task and print its ID; from an agent, only propose it."""
    try:
        agent = is_agent()
        words = None
        if asked is not None:
            words = asked.strip()
            if agent and os.environ.get("ZEN_ROLE", "") not in ASKING_ROLES:
                raise BoardError(
                    EXIT_USAGE,
                    "only chief or a session the user talks to may pass --asked",
                )
            if not words:
                raise BoardError(EXIT_USAGE, "--asked needs the user's words")
        if leftover or (agent and words is None):
            ident, status = propose(
                load_config(),
                title,
                project,
                why,
                related,
                priority,
                human_only,
                human_approval,
                leftover,
            )
            if as_json:
                emit({"proposal": ident, "status": status, "id": None})
            else:
                print(f"proposed p{ident} (no task created; the user picks)")
            return
        client, cfg = connect()

        def create(paragraphs: list[str]) -> Task:
            return add_task(
                client,
                cfg,
                title,
                project,
                inbox,
                human_only,
                human_approval,
                priority,
                related,
                paragraphs,
            )

        if words is None:
            created = create([])
        elif agent:
            created = add_asked(client, cfg, title, project, words, create)
        else:
            created = create([f'Asked by the user: "{words}"'])
    except BoardError as exc:
        raise fail(exc) from exc
    emit(created.to_json()) if as_json else print(created.id)


proposals_app = typer.Typer(add_completion=False)
app.add_typer(proposals_app, name="proposals", help="Proposed tasks the user picks.")


@proposals_app.callback(invoke_without_command=True)
def proposals(
    ctx: typer.Context,
    show_all: bool = typer.Option(False, "--all", help="Include settled ones."),
    as_json: bool = JSON_OPT,
) -> None:
    """List open, asked and applying proposals."""
    if ctx.invoked_subcommand:
        return
    try:
        with store() as db:
            rows = select(db, *(() if show_all else ("open", "asked", "applying")))
    except BoardError as exc:
        raise fail(exc) from exc
    if as_json:
        emit([asdict(p) for p in rows])
        return
    for row in rows:
        print(row.line())
    if not rows:
        print("no proposals")


@proposals_app.command()
def triage(
    proposal: str,
    verb: str = typer.Argument(..., help="fold, drop or merge."),
    into: str = typer.Option("", "--into", help="Task, or proposal for merge."),
    why: str = typer.Option(..., "--why", help="Triage reason."),
) -> None:
    """Fold, drop or merge an open proposal before the user sees it."""
    try:
        with store() as db:
            print(triage_proposal(db, proposal, verb, into, why))
    except BoardError as exc:
        raise fail(exc) from exc


@proposals_app.command()
def ask(as_json: bool = JSON_OPT) -> None:
    """Apply answers, expire old asks, then file up to 10 new ones."""
    try:
        with store() as db:
            client, cfg = connect()
            result = ask_user(db, client, cfg)
    except BoardError as exc:
        raise fail(exc) from exc
    if as_json:
        emit(asdict(result))
    else:
        for line in [*result.changes, *result.asked]:
            print(line)
        if result.waiting:
            print(f"{result.waiting} proposals still wait for your pick")
        elif not result.asked:
            print("no proposals")
    if result.failed:
        raise typer.Exit(EXIT_API)


@proposals_app.command()
def apply(as_json: bool = JSON_OPT) -> None:
    """Act on the answered asks; safe to run twice."""
    try:
        with store() as db:
            client, cfg = connect()
            lines, failed = apply_answers(db, client, cfg)
    except BoardError as exc:
        raise fail(exc) from exc
    if as_json:
        emit(lines)
    else:
        for line in lines:
            print(line)
    if failed:
        raise typer.Exit(EXIT_API)


@proposals_app.command()
def settle(
    proposal: str, outcome: str = typer.Argument(..., help="make, fold or drop.")
) -> None:
    """Do one outcome by hand for an unsettled or interrupted proposal."""
    try:
        with store() as db:
            print(settle_by_hand(db, proposal, outcome))
    except BoardError as exc:
        raise fail(exc) from exc


@app.command("priority")
def priority_(task: str, value: str, as_json: bool = JSON_OPT) -> None:
    """Set Priority to low, medium or none; High is the user's."""
    try:
        client, cfg = connect()
        updated = set_priority(client, cfg, resolve(client, cfg, task), value)
    except BoardError as exc:
        raise fail(exc) from exc
    emit(updated.to_json()) if as_json else print(updated.line())


@app.command()
def relate(
    task: str,
    others: list[str] = OTHERS_ARG,
    as_json: bool = JSON_OPT,
) -> None:
    """Link tasks in Related Tasks, keeping the existing links."""
    try:
        client, cfg = connect()
        page_id = resolve(client, cfg, task)
        linked = [resolve(client, cfg, o) for o in others]
        updated = relate_tasks(client, cfg, page_id, linked)
    except BoardError as exc:
        raise fail(exc) from exc
    emit(updated.to_json()) if as_json else print(updated.line())


@app.command("note")
def note_(task: str, body: str, as_json: bool = JSON_OPT) -> None:
    """Append "**YYYY-MM-DD:** text" to the task page."""
    try:
        client, cfg = connect()
        page_id = resolve(client, cfg, task)
        append_note(client, page_id, body)
    except BoardError as exc:
        raise fail(exc) from exc
    if as_json:
        emit({"page_id": page_id, "note": body})
    else:
        print(f"noted {task}")


@app.command()
def wontdo(
    task: str,
    note: str = typer.Option(..., "--note", help="Why it is dropped."),
    as_json: bool = JSON_OPT,
) -> None:
    """Set Status = Won't Do and Conclusion Date = today, then append --note."""
    if not note.strip():
        raise fail(BoardError(EXIT_USAGE, "--note must say why"))
    try:
        client, cfg = connect()
        page_id = resolve(client, cfg, task)
        updated = conclude(client, cfg, page_id, WONT_DO)
        append_note(client, page_id, note)
    except BoardError as exc:
        raise fail(exc) from exc
    emit(updated.to_json()) if as_json else print(updated.line())


@app.command()
def checklist(
    task: str,
    item: str,
    check: bool = typer.Option(False, "--check", help="Tick the open item."),
    mine: bool = typer.Option(False, "--mine", help='Add under "Your part" > Now.'),
    as_json: bool = JSON_OPT,
) -> None:
    """Append a to-do item (or --check one); print open count and oldest age."""
    if not item.strip():
        raise fail(BoardError(EXIT_USAGE, "item is empty"))
    if mine and check:
        raise fail(BoardError(EXIT_USAGE, "--mine adds an item; not with --check"))
    try:
        client, cfg = connect()
        page_id = resolve(client, cfg, task)
        result = checklist_item(client, cfg, page_id, item, check, mine)
    except BoardError as exc:
        raise fail(exc) from exc
    if as_json:
        emit(asdict(result))
        return
    num = f"#{result.id}" if result.id is not None else "#?"
    oldest = f"{result.oldest_days}d" if result.oldest_days is not None else "-"
    print(f"{num}  open {result.open}  oldest {oldest}")


def task_of(client: Notion, cfg: Config, ref: str) -> Task:
    m = re.fullmatch(r"#?(\d+)", ref.strip())
    if m:
        pages = query(
            client, cfg, {"property": UNIQUE_ID, "unique_id": {"equals": int(m[1])}}
        )
        if not pages:
            raise BoardError(EXIT_USAGE, f"no task #{m[1]} on the board")
        return parse_task(pages[0], cfg)
    page_id = resolve(client, cfg, ref)
    return parse_task(client.request("GET", f"/pages/{page_id}"), cfg)


@app.command()
def project(task: str, as_json: bool = JSON_OPT) -> None:
    """Print the task's board project tag (empty when it has none)."""
    try:
        client, cfg = connect()
        found = task_of(client, cfg, task)
    except BoardError as exc:
        raise fail(exc) from exc
    mapped = found.project in cfg.projects
    name = found.project if mapped else ""
    tag = cfg.tags.get(name, name)
    if as_json:
        emit({"id": found.id, "project": name, "tag": tag})
    else:
        print(tag)


@app.command("page")
def page_(task: str, as_json: bool = JSON_OPT) -> None:
    """Print the task's title, status, url and page body as markdown."""
    left_out: dict[str, int] = {}
    try:
        client, cfg = connect()
        found = task_of(client, cfg, task)
        # All of it is read before anything prints: never half a page.
        lines = markdown(client, children(client, found.page_id), left_out)
    except BoardError as exc:
        raise fail(exc) from exc
    status = found.status or "Inbox"
    body = "\n".join(lines)
    if as_json:
        emit(
            {
                "id": found.id,
                "title": found.title,
                "status": status,
                "url": found.url,
                "body": body,
                "left_out": left_out,
            }
        )
        return
    print(f"# {found.title}\nstatus: {status}\nurl: {found.url}\n")
    print(body or "(the page has no text)")
    if left_out:
        kinds = ", ".join(f"{k} x{n}" for k, n in sorted(left_out.items()))
        print(f"\nleft out: {kinds}")


@app.command()
def stale(
    days: int = typer.Option(14, "--days", min=1, help="Age threshold in days."),
    as_json: bool = JSON_OPT,
) -> None:
    """List open tasks with no dated note or checklist item in N days."""
    try:
        client, cfg = connect()
        rows = stale_tasks(client, cfg, days)
    except BoardError as exc:
        raise fail(exc) from exc
    if as_json:
        emit(
            [
                {**t.to_json(), "last_note": note or None, "age_days": age}
                for t, note, age in rows
            ]
        )
        return
    for t, note, age in rows:
        print(f"{t.line()}  ({age}d, {'note ' + note if note else 'no note'})")
    if not rows:
        print("nothing stale")


if __name__ == "__main__":
    app()
