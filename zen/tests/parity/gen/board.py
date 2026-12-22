"""Writes the zen-board parity cases into zen/tests/parity/cases (stdlib only).

    python3 zen/tests/parity/gen/board.py
    cd zen && cargo test --test parity -- --record board-   # goldens from board.py
"""
import json
import pathlib

CASES = pathlib.Path(__file__).resolve().parents[1] / "cases"
NOW = "2026-12-21T12:00:00+00:00"
DS = "ds-0001"
PAGE = "ab" * 16
ME, WORK, APP = "11" * 16, "22" * 16, "44" * 16
Q = f"/v1/data_sources/{DS}/query"

for old in CASES.glob("board-*.json"):
    old.unlink()

VAULT = {
    "board": {"tasks_data_source": f"collection://{DS}"},
    "projects": [
        {"name": "Personal", "page_id": ME},
        {"name": "Work", "page_id": WORK, "tag": "wk"},
        {"name": "App", "page_id": APP},
    ],
    "agent_groups": {"dot": "Personal", "core": "App", "empty": ""},
    "next_order": ["core", "Work"],
}
FILES = {
    "home/.claude/second-brain.json": json.dumps({"vault": "$TMP/home/vault"}),
    "home/vault/config/zen-flow.json": json.dumps(VAULT),
}


def page(num, status="🧱 To Do", title="Task", project=ME, priority="", due="",
         tags=(), created="2026-11-01T10:00:00.000Z",
         edited="2026-12-01T10:00:00.000Z", related=(), more=False):
    props = {
        "Write a task": {"title": [{"plain_text": title}]},
        "ID": {"unique_id": {"number": num}},
        "Status": {"select": {"name": status} if status else None},
        "☢️ Projeto": {"relation": [{"id": project}] if project else []},
        "Tags": {"multi_select": [{"name": t} for t in tags]},
        "Priority": {"select": {"name": priority} if priority else None},
        "Due Date": {"date": {"start": due} if due else None},
        "Related Tasks": {"relation": [{"id": r} for r in related], "has_more": more},
    }
    return {"id": f"{num:032x}", "url": f"https://notion.so/t-{num:032x}",
            "created_time": created, "last_edited_time": edited, "properties": props}


def block(kind, text, created="2026-12-01T10:00:00.000Z", checked=False, ident="b1"):
    body = {"rich_text": [{"plain_text": text}]}
    if kind == "to_do":
        body["checked"] = checked
    return {"id": ident, "type": kind, "created_time": created, kind: body}


def res(*pages, more=False, cursor=None):
    return {"results": list(pages), "has_more": more, "next_cursor": cursor}


def route(method, path, body, status=200, **extra):
    return {"method": method, "path": path, "status": status,
            "body": json.dumps(body), **extra}


def query(*pages, **extra):
    return route("POST", Q, res(*pages), **extra)


SCHEMA = """CREATE TABLE task_proposals (id INTEGER PRIMARY KEY AUTOINCREMENT,
 title TEXT NOT NULL, project TEXT NOT NULL, origin TEXT NOT NULL DEFAULT '',
 why TEXT NOT NULL DEFAULT '', asked TEXT NOT NULL DEFAULT '',
 priority TEXT NOT NULL DEFAULT '', human_only INTEGER NOT NULL DEFAULT 0,
 human_approval INTEGER NOT NULL DEFAULT 0, session_id TEXT NOT NULL DEFAULT '',
 role TEXT NOT NULL DEFAULT '', leftover INTEGER NOT NULL DEFAULT 0,
 status TEXT NOT NULL, choices TEXT NOT NULL DEFAULT '',
 fold_into TEXT NOT NULL DEFAULT '', decision_id TEXT NOT NULL DEFAULT '',
 task_id TEXT NOT NULL DEFAULT '', created_at TEXT NOT NULL,
 asked_at TEXT NOT NULL DEFAULT '', settled_at TEXT NOT NULL DEFAULT '',
 settled_by TEXT NOT NULL DEFAULT '', settled_why TEXT NOT NULL DEFAULT '')"""


def row(ident, title, status="open", project="Personal", **kw):
    cols = {"id": ident, "title": title, "project": project, "status": status,
            "created_at": "2026-12-20T10:00:00+00:00", "why": "because", **kw}
    keys = ", ".join(cols)
    vals = ", ".join(
        str(v) if isinstance(v, int) else "'" + v.replace("'", "''") + "'"
        for v in cols.values())
    return f"INSERT INTO task_proposals ({keys}) VALUES ({vals});"


def case(name, args, http=(), env=None, db=None, stubs=None, stderr=None,
         stdout=None, files=None):
    e = {"ZEN_BOARD_NOW": NOW, "TZ": "UTC", "NOTION_TOKEN": "test-token"}
    for k, v in (env or {}).items():
        e[k] = v
    c = {"tool": "zen-board", "args": args, "env": e,
         "files": FILES if files is None else files, "http": list(http)}
    if db is not None:
        c["db"] = [SCHEMA + ";", *db]
    if stubs:
        c["stubs"] = stubs
    cmp = {}
    if stderr:
        cmp["stderr"] = stderr
    if stdout:
        cmp["stdout"] = stdout
    if cmp:
        c["compare"] = cmp
    path = CASES / f"board-{name}.json"
    assert not path.exists(), name
    path.write_text(json.dumps(c, indent=1, ensure_ascii=False) + "\n")


AGENT = {"CLAUDECODE": "1", "AGENT_MANAGER_SESSION_ID": "s1", "ZEN_ROLE": "worker"}
OPEN = [
    page(1, "In Progress", "Old progress", edited="2026-12-01T10:00:00.000Z"),
    page(2, "In Progress", "New progress", WORK, edited="2026-12-19T10:00:00.000Z"),
    page(3, "🧱 To Do", "High one", APP, "High", "2026-12-30"),
    page(4, "🧱 To Do", "Low one", ME, "Low", related=["cd" * 16]),
    page(5, "Blocked", "Stuck", project=None, tags=["Human Only"]),
    page(6, "", "Inbox item \u00e9 \u2014 \U0001f600", "99" * 16),
]
TODOS = [
    page(10, title="plain", created="2026-11-02T10:00:00.000Z"),
    page(11, title="work first", project=WORK, created="2026-12-02T10:00:00.000Z"),
    page(12, title="app first", project=APP, created="2026-12-03T10:00:00.000Z"),
]
EMPTY = query()
# counts: the open query, then created-today, then concluded-today.
COUNTS = [
    query(*OPEN, match='"is_empty"'),
    query(page(7, title="today", project=WORK), match="created_time"),
    query(page(8, "✅ Done", "done today"), page(9, "In Progress", "reopened"),
          match="Conclusion Date"),
]

case("check", ["check"], COUNTS, db=[row(1, "p", "open"), row(
    2, "d", "direct", created_at="2026-12-21T01:00:00+00:00"),
    row(3, "o", "direct", created_at="2026-12-20T23:59:59+00:00")])
case("check-json", ["check", "--json"], [query(*OPEN)])
case("check-empty-no-db", ["check"], [EMPTY], stderr="nonempty")
case("check-counts-fail", ["check"], [query(*OPEN[:1], match='"is_empty"')], stderr="nonempty")
case("check-pages", ["check", "--json"], [
    route("POST", Q, res(OPEN[0], more=True, cursor="c2"), once=True),
    route("POST", Q, res(OPEN[2])),
])
case("counts", ["counts"], COUNTS, db=[])
case("counts-json", ["counts", "--json"], COUNTS, db=[row(1, "p", "asked")])
case("counts-no-db", ["counts", "--json"], COUNTS, stderr="nonempty")

case("next-progress", ["next"], [query(*OPEN)])
case("next-progress-json", ["next", "--json"], [query(*OPEN)])
case("next-todo", ["next", "--json"], [query(*TODOS)])
case("next-todo-text", ["next"], [query(*TODOS)])
case("next-priority", ["next"], [query(*TODOS, page(13, title="urgent", priority="High"))])
case("next-due", ["next", "--json"], [query(
    page(14, due="2026-12-28"), page(15, due="2026-12-24T09:00:00Z"), page(16))])
case("next-oldest", ["next", "--json"], [query(
    page(17, created="2026-11-05T10:00:00.000Z"), page(18, created="2026-11-04T10:00:00.000Z"))])
case("next-only", ["next", "--json"], [query(page(19))])
case("next-agent", ["next", "--agent"], [query(*OPEN, page(20, tags=["Human Only"], priority="High"))])
case("next-nothing", ["next"], [EMPTY])
case("next-nothing-json", ["next", "--json"], [query(page(5, "Blocked"))])

patched = route("PATCH", f"/v1/pages/{3:032x}", page(3, "In Progress", "High one", APP))
by_id = query(page(3))
case("start", ["start", "#3"], [by_id, patched])
case("start-json", ["start", "3", "--json"], [by_id, patched])
case("start-url", ["start", f"https://www.notion.so/w/Some-Task-{PAGE}?v=1"],
     [route("PATCH", f"/v1/pages/{PAGE}", page(3, "In Progress"))])
dashed = "-".join((PAGE[:8], PAGE[8:12], PAGE[12:16], PAGE[16:20], PAGE[20:]))
case("start-view-url", ["start", f"notion.so/w/db?v=2&p={dashed}"],
     [route("PATCH", f"/v1/pages/{PAGE}", page(3, "In Progress"))])
case("start-uuid", ["start", dashed.upper()],
     [route("PATCH", f"/v1/pages/{PAGE}", page(3, "In Progress"))])
case("start-unknown", ["start", "999"], [EMPTY])
case("start-garbage", ["start", "not-a-task"])
case("done", ["done", "3"], [by_id, route("PATCH", f"/v1/pages/{3:032x}", page(3, "✅ Done"))])
case("done-note", ["done", "3", "--note", "shipped \u2014 ok"], [
    by_id, route("PATCH", f"/v1/pages/{3:032x}", page(3, "✅ Done")),
    route("PATCH", f"/v1/blocks/{3:032x}/children", {})])
case("note", ["note", "3", "hello"], [by_id, route("PATCH", f"/v1/blocks/{3:032x}/children", {})])
case("note-json", ["note", "3", "--json", "hi \u00e9"], [by_id, route("PATCH", f"/v1/blocks/{3:032x}/children", {})])
case("wontdo", ["wontdo", "3", "--note", "not needed"], [
    by_id, route("PATCH", f"/v1/pages/{3:032x}", page(3, "🗑️ Won't Do")),
    route("PATCH", f"/v1/blocks/{3:032x}/children", {})])
case("wontdo-blank", ["wontdo", "3", "--note", "  "])
case("wontdo-no-note", ["wontdo", "3"], stderr="nonempty")

one = route("GET", f"/v1/pages/{3:032x}", page(3))
case("priority-set", ["priority", "3", "medium"], [by_id, one, patched])
case("priority-clear", ["priority", "3", "NONE", "--json"], [by_id, one, patched])
case("priority-high", ["priority", "3", "high"], [by_id])
case("priority-junk", ["priority", "3", "urgent"], [by_id])
case("priority-was-high", ["priority", "3", "low"], [
    by_id, route("GET", f"/v1/pages/{3:032x}", page(3, priority="High"))])
rel = route("GET", f"/v1/pages/{3:032x}", page(3, related=["ee" * 16]))
case("relate", ["relate", "3", "3", PAGE, PAGE], [by_id, by_id, rel, patched])
case("relate-truncated", ["relate", "3", PAGE], [
    by_id, route("GET", f"/v1/pages/{3:032x}", page(3, more=True))])
case("relate-one-arg", ["relate", "3"], stderr="nonempty")

blocks = lambda *b: route("GET", f"/v1/blocks/{3:032x}/children?page_size=100", res(*b))
kids = blocks(block("to_do", "first thing", "2026-12-11T10:00:00.000Z"),
              block("to_do", "done thing", checked=True, ident="b2"),
              block("to_do", "second", "2026-12-18T10:00:00.000Z", ident="b3"))
case("checklist-add", ["checklist", "3", "new item"], [
    by_id, route("PATCH", f"/v1/blocks/{3:032x}/children", {}), one, kids])
case("checklist-check", ["checklist", "3", "second", "--check", "--json"], [
    by_id, kids, route("PATCH", "/v1/blocks/b3", {}), one])
case("checklist-check-missing", ["checklist", "3", "nope", "--check"], [by_id, kids])
case("checklist-empty-list", ["checklist", "3", "x", "--json"], [
    by_id, route("PATCH", f"/v1/blocks/{3:032x}/children", {}), one, blocks()])
case("checklist-blank", ["checklist", "3", " "])


def kids_of(num, *b):
    return route("GET", f"/v1/blocks/{num:032x}/children?page_size=100", res(*b))


stale_http = [
    query(page(21, title="noted long ago"), page(22, "In Progress", "fresh note"),
          page(23, title="young", created="2026-12-15T10:00:00.000Z"),
          page(24, "Blocked", "never noted"), page(25, title="live checklist"),
          page(26, title="boundary", created="2026-12-07T23:00:00.000Z")),
    kids_of(21, block("paragraph", "2026-11-20: waiting"), block("paragraph", "no date here")),
    kids_of(22, block("paragraph", "2026-12-20: moving")),
    kids_of(24), kids_of(25, block("to_do", "x", "2026-12-19T10:00:00.000Z")),
    kids_of(26),
]
case("stale", ["stale"], stale_http)
case("stale-json", ["stale", "--json", "--days", "14"], stale_http)
case("stale-nothing", ["stale", "--days=400"], [query(page(21))])
case("stale-bad-days", ["stale", "--days", "0"], stderr="nonempty")

case("project", ["project", "3"], [query(page(3, project=WORK))])
case("project-json", ["project", "3", "--json"], [query(page(3, project=APP))])
case("project-unmapped", ["project", "3", "--json"], [query(page(3, project="99" * 16))])
case("project-uuid", ["project", PAGE], [route("GET", f"/v1/pages/{PAGE}", page(3))])
case("project-api-error", ["project", "3"], [route("POST", Q, {"message": "boom"}, 400)])

created = route("POST", "/v1/pages", page(30, title="New one"))
case("add", ["add", "New one", "--project", "dot"], [created])
case("add-all", ["add", "New \u00e9", "--project", "app", "--inbox", "--human-only",
                 "--human-approval", "--priority", "low", "--related", "3",
                 "--related", "#3", "--json"], [by_id, created])
case("add-user-asked", ["add", "New", "--project", "Work", "--asked", " add it "], [created])
case("add-high", ["add", "New", "--project", "Work", "--priority", "high"])
case("add-unknown-project", ["add", "New", "--project", "nope"])
case("add-no-id", ["add", "New", "--project", "dot"],
     [route("POST", "/v1/pages", {"url": "https://notion.so/x"})])
case("add-no-project", ["add", "New"], stderr="nonempty")
case("add-agent", ["add", "New", "--project", "dot", "--why", "it breaks", "--related", "#3",
                   "--priority", "medium", "--human-only"], env=AGENT, db=[])
case("add-agent-json", ["add", "New", "--project", "core", "--why", "x", "--json"], env=AGENT, db=[])
case("add-agent-repeat", ["add", "new", "--project", "Personal", "--why", "y" * 290], env=AGENT,
     db=[row(1, "New", why="z" * 20)])
case("add-agent-repeat-asked", ["add", "New", "--project", "dot", "--why", "again"], env=AGENT,
     db=[row(1, "NEW", "asked")])
case("add-agent-no-why", ["add", "New", "--project", "dot"], env=AGENT, db=[])
case("add-agent-long-why", ["add", "New", "--project", "dot", "--why", "w" * 301], env=AGENT, db=[])
case("add-agent-bad-origin", ["add", "New", "--project", "dot", "--why", "w", "--related", PAGE], env=AGENT, db=[])
case("add-agent-no-db", ["add", "New", "--project", "dot", "--why", "w"], env=AGENT, stderr="nonempty")
case("add-leftover", ["add", "Short cut", "--project", "dot", "--why", "w", "--leftover"], db=[])
case("add-asked-agent", ["add", "New", "--project", "dot", "--asked", "do it"],
     [created], env={**AGENT, "ZEN_ROLE": "chief"}, db=[])
case("add-asked-agent-fail", ["add", "New", "--project", "dot", "--asked", "do it"],
     [route("POST", "/v1/pages", {"message": "nope"}, 500)],
     env={**AGENT, "ZEN_ROLE": ""}, db=[])
case("add-asked-worker", ["add", "New", "--project", "dot", "--asked", "do it"], env=AGENT, db=[])
case("add-asked-blank", ["add", "New", "--project", "dot", "--asked", " "], env=AGENT, db=[])

case("token-rc", ["project", "3"], [query(page(3))], env={"NOTION_TOKEN": ""},
     files={**FILES, "home/.zshrc.local": "export NOTION_TOKEN=\"rc-token\" # x\n"})
case("token-missing", ["check"], env={"NOTION_TOKEN": ""})
case("vault-missing", ["check"], files={}, stderr="nonempty")
case("config-no-source", ["check"], files={
    **FILES, "home/vault/config/zen-flow.json": "{}"})
case("429-retry", ["project", "3"], [
    route("POST", Q, {}, 429, once=True), query(page(3, project=WORK))])
case("429-three", ["project", "3"], [route("POST", Q, {"message": "slow down"}, 429)])
case("api-400", ["check"], [route("POST", Q, {"message": "bad filter"}, 400)])
case("unknown-command", ["bogus"], stderr="nonempty", stdout="nonempty")
case("unknown-option", ["check", "--nope"], stderr="nonempty")
case("missing-task", ["start"], stderr="nonempty")
case("no-args", [], stdout="nonempty", stderr="nonempty")

# proposals
TWO = [row(1, "Fix thing", origin="3"), row(2, "Other", project="App", leftover=1),
       row(3, "Gone", "dropped"), row(4, "Waiting", "asked", decision_id="d4", choices="md",
       asked_at="2026-12-20T10:00:00+00:00")]
case("proposals", ["proposals"], db=TWO)
case("proposals-all-json", ["proposals", "--all", "--json"], db=TWO)
case("proposals-none", ["proposals"], db=[])
case("proposals-no-db", ["proposals"], stderr="nonempty")
case("triage-drop", ["proposals", "triage", "p1", "drop", "--why", "dup"], db=TWO)
case("triage-merge", ["proposals", "triage", "p1", "merge", "--into", "p5", "--why", "same"],
     db=TWO + [row(5, "Sibling")])
case("triage-merge-other-project", ["proposals", "triage", "p1", "merge", "--into", "p2", "--why", "x"], db=TWO)
case("triage-not-open", ["proposals", "triage", "p3", "drop", "--why", "x"], db=TWO)
case("triage-bad-verb", ["proposals", "triage", "p1", "make", "--why", "x"], db=TWO)
case("triage-bad-id", ["proposals", "triage", "1", "drop", "--why", "x"], db=TWO)
case("triage-unknown", ["proposals", "triage", "p99", "drop", "--why", "x"], db=TWO)
append = route("PATCH", f"/v1/blocks/{3:032x}/children", {})
case("triage-fold-origin", ["proposals", "triage", "p1", "fold", "--why", "x"],
     [query(page(3, title="origin"), match='"is_empty"'), by_id, append], db=TWO)
case("triage-fold-into", ["proposals", "triage", "p1", "fold", "--into", "#3", "--why", "x"],
     [by_id, append], db=TWO)
case("triage-fold-closed", ["proposals", "triage", "p1", "fold", "--into", "3", "--why", "x"],
     [query(page(3, "✅ Done"))], db=TWO)
case("triage-fold-none", ["proposals", "triage", "p1", "fold", "--why", "x"], [EMPTY], db=TWO)


def inbox(*rules):
    return {"zen-inbox": list(rules)}


def shows(ident, **decision):
    return {"match": f"show {ident}", "stdout": json.dumps(decision)}


ASKED = [
    row(1, "Make me", "asked", decision_id="d1", choices="mfd", fold_into="3", origin="3",
        priority="Low", human_only=1, asked_at="2026-12-20T10:00:00+00:00"),
    row(2, "Fold me", "asked", decision_id="d2", choices="mfd", fold_into="3",
        asked_at="2026-12-20T10:00:00+00:00"),
    row(3, "Drop me", "asked", decision_id="d3", choices="md",
        asked_at="2026-12-20T10:00:00+00:00"),
    row(4, "Words", "asked", decision_id="d4", choices="md",
        asked_at="2026-12-20T10:00:00+00:00"),
    row(5, "Still open", "asked", decision_id="d5", choices="md",
        asked_at="2026-12-01T10:00:00+00:00"),
    row(6, "Gone", "asked", decision_id="d6", choices="md",
        asked_at="2026-12-20T10:00:00+00:00"),
    row(7, "Stopped", "applying"),
]
answers = inbox(
    shows("d1", status="answered", answer_kind="pick", answer_option="a", note="yes"),
    shows("d2", status="answered", answer_kind="pick", answer_option="b"),
    shows("d3", status="answered", answer_kind="pick", answer_option="b"),
    shows("d4", status="answered", answer_kind="text", answer_text="maybe later"),
    shows("d5", status="open"),
    {"match": "show d6", "exit": 1, "stdout": ""},
    {"match": "withdraw", "stdout": ""},
)
apply_http = [by_id, route("POST", "/v1/pages", page(40, title="Make me")), append]
case("apply", ["proposals", "apply"], apply_http, db=ASKED, stubs=answers, stderr="nonempty")
case("apply-json", ["proposals", "apply", "--json"], apply_http, db=ASKED, stubs=answers,
     stderr="nonempty")
case("apply-notion-error", ["proposals", "apply"],
     [by_id, route("POST", "/v1/pages", {"message": "down"}, 500)],
     db=ASKED[:1], stubs=answers)
gone = inbox(shows("d6", status="withdrawn"), shows("d1", status="withdrawn"))
case("apply-withdrawn", ["proposals", "apply"], db=[ASKED[0], ASKED[5]], stubs=gone)

filed = inbox(
    shows("d5", status="open"),
    {"match": "withdraw", "stdout": "", "exit": 3},
    {"match": "ask", "stdout": json.dumps({"id": "proposals.1"})},
)
lists = query(page(3, title="origin"), page(50, title="App leftovers", project=APP))
NEW = [row(1, "Fix thing", origin="3", role="worker"), row(2, "Left", project="App", leftover=1),
       row(8, "Lonely", project="Work"), row(9, "Orphan left", project="Work", leftover=1)]
case("ask", ["proposals", "ask"], [
    query(page(50, title="App leftovers", project=APP), match="unique_id"), lists,
    append.copy() | {"path": f"/v1/blocks/{50:032x}/children"}], db=NEW, stubs=filed)
case("ask-expired", ["proposals", "ask", "--json"], [lists], db=[ASKED[4], NEW[0]], stubs=filed)
case("ask-waiting", ["proposals", "ask"], [], db=[ASKED[3], NEW[0]], stubs=inbox(shows("d4", status="open")))
case("ask-nothing", ["proposals", "ask"], db=[])
case("ask-ten", ["proposals", "ask"], [EMPTY], db=[row(i, f"T{i}") for i in range(1, 13)], stubs=filed)
case("ask-fails", ["proposals", "ask"], [EMPTY], db=NEW[2:3],
     stubs=inbox({"match": "ask", "exit": 1}), stderr="nonempty")
case("settle-make", ["proposals", "settle", "p7", "make"],
     [route("POST", "/v1/pages", page(41, title="Stopped"))], db=ASKED)
case("settle-words", ["proposals", "settle", "p4", "drop"], db=ASKED, stubs=answers)
case("settle-fold", ["proposals", "settle", "p7", "fold"],
     [query(page(50, title="leftovers")), append.copy() | {"path": f"/v1/blocks/{50:032x}/children"}],
     db=ASKED)
case("settle-refused", ["proposals", "settle", "p5", "make"], db=ASKED, stubs=answers)
case("settle-bad", ["proposals", "settle", "p7", "merge"], db=ASKED)
