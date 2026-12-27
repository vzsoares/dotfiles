"""Writes the zen-inbox parity cases into zen/tests/parity/cases (stdlib only).

    python3 zen/tests/parity/gen/inbox.py

The goldens have no tool to record from: after an intended change, edit them by hand.
"""
import json
import pathlib

ROOT = pathlib.Path(__file__).resolve().parents[4]
CASES = ROOT / "zen/tests/parity/cases"
NOW = "2026-11-10T12:00:00Z"
T0 = "2026-11-10T11:00:00+00:00"   # an hour ago
T1 = "2026-11-10T11:30:00+00:00"
OLD = "2026-11-08T12:00:00+00:00"  # two days ago
ANCIENT = "2026-09-01T12:00:00+00:00"
FRESH = "2026-11-10T11:59:40+00:00"  # inside the 60 s claim window
SHA = "0123456789abcdef0123456789abcdef01234567"
SHA2 = "fedcba9876543210fedcba9876543210fedcba98"

for old in CASES.glob("inbox-*.json"):
    old.unlink()

SESSIONS = json.dumps([
    {"id": "s1", "name": "spec-s1", "status": "idle", "running": True},
    {"id": "s2", "name": "", "status": "idle", "running": True},
    {"id": "s3", "name": None, "status": "dead", "running": False, "archived": True},
    {"id": "c1", "name": "chief", "status": "idle", "running": True},
    {"id": "w1", "name": "worker-1", "status": "busy", "running": True},
])
AM = {"agent-manager": [{"match": "sessions", "stdout": SESSIONS}]}

n = 0


def case(name, args, db=(), env=None, stdin=None, stubs=None, stderr=None, stdout=None,
         files=None, me="s1", seed=True, setup=None):
    global n
    c = {"tool": "zen-inbox", "args": args}
    if stdin is not None:
        c["stdin"] = stdin
    e = {"ZEN_INBOX_NOW": NOW, "ZEN_INBOX_NO_SPAWN": "1"}
    if me:
        e["AGENT_MANAGER_SESSION_ID"] = me
    e.update(env or {})
    c["env"] = e
    if seed:
        c["schema"] = "inbox"
        c["db"] = list(db)
    if files:
        c["files"] = files
    if setup:
        c["setup"] = setup
    c["stubs"] = AM if stubs is None else stubs
    cmp = {}
    if stderr:
        cmp["stderr"] = stderr
    if stdout:
        cmp["stdout"] = stdout
    if cmp:
        c["compare"] = cmp
    path = CASES / f"inbox-{name}.json"
    assert not path.exists(), name
    path.write_text(json.dumps(c, indent=2, ensure_ascii=False) + "\n")
    n += 1


def q(v):
    if isinstance(v, int):
        return str(v)
    return "'" + str(v).replace("'", "''") + "'"


def ins(table, **cols):
    return f"INSERT INTO {table} ({', '.join(cols)}) VALUES ({', '.join(q(v) for v in cols.values())});"


def D(id, sid="s1", name="spec-s1", question="Ship it?", options=("Yes", "No"), status="open",
      created=T0, **kw):
    task, suffix = id.rsplit(".", 1)
    gate = 1 if suffix.startswith("g") else 0
    seq = int(suffix[1:] or 1) if gate else int(suffix)
    cols = {"id": id, "task": task, "seq": seq, "gate": gate, "session_id": sid, "session_name": name,
            "question": question, "status": status, "created_at": created, "updated_at": created}
    cols.update(kw)
    rows = [ins("decisions", **cols)]
    for i, t in enumerate(options):
        rows.append(ins("decision_options", decision_id=id, letter="abcd"[i], text=t))
    return rows


def PROD(id, action="release", repo="dotfiles", branch="master", sha=SHA, cmd="", answer=None,
         used_at="", used_by="", pushed_at="", pushed_by="", pushed_sha="", created=T0,
         answered_at=T1, **kw):
    """A prod ask; answer is 'a' (Approve), 'b' (Hold), or a dict of decision columns."""
    if action == "run":
        question = f"run in {repo}: {cmd}?"
    else:
        question = f"{action} {repo} {branch}@{sha[:12]}?"
    extra = {"rec": "a"}
    if answer == "a" or answer == "b":
        extra.update(status="answered", answer_kind="pick", answer_option=answer,
                     answered_at=answered_at, delivery="sent")
    elif isinstance(answer, dict):
        extra.update(answer)
    extra.update(kw)
    rows = D(id, question=question, options=("Approve", "Hold"), created=created, **extra)
    rows.append(ins("prod_actions", decision_id=id, action=action, repo=repo, branch=branch, sha=sha,
                    cmd=cmd, used_at=used_at, used_by=used_by, pushed_sha=pushed_sha,
                    pushed_at=pushed_at, pushed_by=pushed_by))
    return rows


def BRIEF(sid, task, title="", brief="", at=T0):
    return [ins("decision_briefs", session_id=sid, task=task, title=title, brief=brief, updated_at=at)]


def NOTE(id, title="Heads up", task="", sid="c1", name="chief", body="", created=T0, replies=(), **kw):
    rows = [ins("notes", id=id, task=task, session_id=sid, session_name=name, title=title, body=body,
                created_at=created, **kw)]
    for text, at in replies:
        rows.append(ins("note_replies", note_id=id, text=text, replied_at=at))
    return rows


def CHAT(id, text="hello chief", task="", sent=T0, status="delivered", **kw):
    return [ins("chats", id=id, task=task, text=text, sent_at=sent, status=status, **kw)]


def GRANT(id, sid="w1", task="", issued_by="chief", created=T0, expires="2026-11-10T20:00:00+00:00", **kw):
    return [ins("note_grants", id=id, session_id=sid, task=task, issued_by=issued_by, created_at=created,
                expires_at=expires, **kw)]


def ask(*a):
    return ["ask", *a]


def prod(action, *a):
    return ["ask", "7", "--prod", action, *a]


REL = ["--repo", "dotfiles", "--branch", "master", "--sha", SHA]
SUSAGE = "nonempty"

# ---------------------------------------------------------------- root / usage
case("root-no-args", [], stdout="ignore")
case("root-unknown-command", ["bogus"], stderr=SUSAGE)
case("root-unknown-flag", ["--bogus"], stderr=SUSAGE)

# ---------------------------------------------------------------- ask
case("ask-plain", ask("7", "-q", "Ship it?", "-o", "Yes", "-o", "No", "--rec", "a"))
case("ask-json", ask("7", "-q", "Which <db>?", "-o", "Postgres", "-o", "SQLite", "-o", "Dynamo",
                     "--rec", "b", "--context", "ctx & more", "--body", "Some **markdown**",
                     "--title", "Pick a DB", "--brief", "two lines\nof brief", "--json"))
case("ask-inline-flags", ask("7", "-qShip?", "--option=Yes", "-oNo", "--rec=b"))
case("ask-flag-after-dash-dash", ask("7", "-q", "Q?", "--", "extra"), stderr=SUSAGE)
case("ask-free-text", ask("7", "-q", "What name?", "--json"))
case("ask-four-options", ask("7", "-q", "Q?", "-o", "a1", "-o", "b2", "-o", "c3", "-o", "d4", "--rec", "d"))
case("ask-gate-first", ask("7", "-q", "Gate?", "-o", "Go", "-o", "Stop", "--gate"))
case("ask-gate-second", ask("7", "-q", "Gate?", "-o", "Go", "-o", "Stop", "--gate"),
     db=D("7.g") + D("7.1"))
case("ask-gate-third", ask("7", "-q", "Gate?", "--gate", "--json"), db=D("7.g") + D("7.g2"))
case("ask-seq-after-max", ask("7", "-q", "Next?"), db=D("7.1") + D("7.3") + D("8.9"))
case("ask-seq-after-purge", ask("7", "-q", "Next?"),
     db=D("7.2") + ["INSERT INTO decision_seq (task, gate, seq) VALUES ('7', 0, 5);"])
case("ask-seq-deleted-counts", ask("7", "-q", "Next?"), db=D("7.4", deleted_at=T1))
case("ask-seq-gate-purged", ask("7", "-q", "G?", "--gate"),
     db=["INSERT INTO decision_seq (task, gate, seq) VALUES ('7', 1, 1);"])
case("ask-word-task", ask("zen_rust-x", "-q", "Q?"))
case("ask-bad-task-space", ask("7 x", "-q", "Q?"))
case("ask-bad-task-dot", ask("7.1", "-q", "Q?"))
case("ask-bad-task-unicode", ask("tâsk", "-q", "Q?"))
case("ask-one-option", ask("7", "-q", "Q?", "-o", "Only"))
case("ask-five-options", ask("7", "-q", "Q?", "-o", "1", "-o", "2", "-o", "3", "-o", "4", "-o", "5"))
case("ask-blank-option", ask("7", "-q", "Q?", "-o", "Yes", "-o", "  \t"))
case("ask-rec-bad", ask("7", "-q", "Q?", "-o", "Yes", "-o", "No", "--rec", "c"))
case("ask-rec-substring", ask("7", "-q", "Q?", "-o", "x", "-o", "y", "-o", "z", "--rec", "ab", "--json"))
case("ask-rec-no-options", ask("7", "-q", "Q?", "--rec", "a"))
case("ask-rec-quote", ask("7", "-q", "Q?", "-o", "x", "-o", "y", "--rec", "it's"))
case("ask-blank-question", ask("7", "-q", " \n "))
case("ask-no-question", ask("7", "-o", "Yes", "-o", "No"))
case("ask-no-question-no-session", ask("7"), me=None)
case("ask-no-session", ask("7", "-q", "Q?"), me=None)
case("ask-session-flag", ask("7", "-q", "Q?", "--session", "s2", "--json"), me=None)
case("ask-session-null-name", ask("7", "-q", "Q?", "--session", "s3", "--json"))
case("ask-session-unknown", ask("7", "-q", "Q?", "--session", "zz", "--json"))
case("ask-session-flag-wins", ask("7", "-q", "Q?", "--session", "w1", "--json"))
case("ask-am-missing", ask("7", "-q", "Q?", "--json"), stubs={})
case("ask-am-fails", ask("7", "-q", "Q?", "--json"),
     stubs={"agent-manager": [{"match": "sessions", "stdout": "boom", "exit": 1}]})
case("ask-am-bad-json", ask("7", "-q", "Q?", "--json"),
     stubs={"agent-manager": [{"match": "sessions", "stdout": "{\"id\": 1}"}]})
case("ask-body-stdin", ask("7", "-q", "Q?", "--body", "-", "--json"), stdin="from\nstdin ✓\n")
case("ask-body-max", ask("7", "-q", "Q?", "--body", "-"), stdin="x" * 16384)
case("ask-body-too-big", ask("7", "-q", "Q?", "--body", "-"), stdin="x" * 16385)
case("ask-body-blank", ask("7", "-q", "Q?", "--body", "  \n\t", "--json"))
case("ask-fence-untagged", ask("7", "-q", "Run it?", "--body", "Run:\n```\nmake deploy\n```"))
case("ask-fence-bash", ask("7", "-q", "Run it?", "--body", "```bash\nls\n```"))
case("ask-fence-console-caps", ask("7", "-q", "Run it?", "--body", "```Console title\n$ ls\n```"))
case("ask-fence-tilde-zsh", ask("7", "-q", "Run it?", "--body", "  ~~~zsh\nls\n~~~"))
case("ask-fence-tab-indent", ask("7", "-q", "Run it?", "--body", "\t```sh\nls\n```"))
case("ask-fence-sql-ok", ask("7", "-q", "Look?", "--body", "```sql\nselect 1;\n```", "--json"))
case("ask-fence-json-then-sh", ask("7", "-q", "Look?", "--body", "```json\n{}\n```\n\n```sh\nls\n```"))
case("ask-fence-nested-tilde", ask("7", "-q", "Look?", "--body", "```go\n~~~\n```", "--json"))
case("ask-fence-inline-ok", ask("7", "-q", "Look?", "--body", "run `ls` later", "--json"))
case("ask-fence-stdin", ask("7", "-q", "Run it?", "--body", "-"), stdin="```\nls\n```\n")
case("ask-manual", ask("7", "-q", "Run the migration by hand", "--manual", "--body", "```\njust migrate\n```", "--json"))
case("ask-manual-rec-b", ask("7", "-q", "Later?", "--manual", "--rec", "b", "--json"))
case("ask-manual-rec-bad", ask("7", "-q", "Later?", "--manual", "--rec", "c"))
case("ask-manual-with-option", ask("7", "-q", "Q?", "--manual", "-o", "x", "-o", "y"))
case("ask-manual-gate", ask("7", "-q", "Q?", "--manual", "--gate"))
case("ask-agent-runs", ask("7", "-q", "May I run it?", "--agent-runs", "-o", "Run", "-o", "Skip",
                           "--body", "```\nrm -rf build\n```", "--json"))
case("ask-agent-runs-default", ask("7", "-q", "May I run it?", "--agent-runs", "--body", "```\nmake x\n```", "--json"))
case("ask-agent-runs-default-rec-b", ask("7", "-q", "May I run it?", "--agent-runs", "--rec", "b", "--json"))
case("ask-agent-runs-default-rec-bad", ask("7", "-q", "May I run it?", "--agent-runs", "--rec", "c"))
case("ask-agent-runs-explicit-options", ask("7", "-q", "Run?", "--agent-runs", "-o", "x", "-o", "y", "-o", "z", "--json"))
case("ask-manual-and-agent-runs", ask("7", "-q", "Q?", "--manual", "--agent-runs"))
case("ask-agent-runs-bad-task", ask("bad task", "-q", "Q?", "--manual", "--agent-runs"))
case("ask-unknown-flag", ask("7", "-q", "Q?", "--bogus"), stderr=SUSAGE)
case("ask-unknown-short", ask("7", "-x"), stderr=SUSAGE)
case("ask-q-no-value", ask("7", "-q"), stderr=SUSAGE)
case("ask-no-task", ask("-q", "Q?"), stderr=SUSAGE)
case("ask-two-tasks", ask("7", "8", "-q", "Q?"), stderr=SUSAGE)
case("ask-bool-value", ask("7", "-q", "Q?", "--gate=true", "--json"))
case("ask-bool-bad-value", ask("7", "-q", "Q?", "--gate=maybe"), stderr=SUSAGE)
case("ask-repeat-question", ask("7", "-q", "first", "-q", "second"))

# ---------------------------------------------------------------- ask --prod
case("prod-release", prod("release", *REL))
case("prod-release-json", prod("release", *REL, "--json", "--title", "Ship", "--brief", "b"))
case("prod-push", prod("push", "--repo", "dotfiles", "--branch", "main", "--sha", SHA, "--json"))
case("prod-tag", prod("tag", *REL))
case("prod-deploy", prod("deploy", "--repo", "core", "--branch", "prod", "--sha", SHA))
case("prod-custom-action", prod("db-migrate2", *REL, "--json"))
case("prod-run", prod("run", "--repo", "core", "--cmd", "STAGE=prod just deploy", "--json"))
case("prod-run-unicode", prod("run", "--repo", "core", "--cmd", "echo 'olá ✓'"))
case("prod-body-fence-ok", prod("release", *REL, "--body", "```\nzen-release\n```", "--json"))
case("prod-seq", prod("release", *REL), db=D("7.1") + D("7.2"))
case("prod-with-question", prod("release", *REL, "-q", "Q?"))
case("prod-with-option", prod("release", *REL, "-o", "x"))
case("prod-with-rec", prod("release", *REL, "--rec", "a"))
case("prod-with-gate", prod("release", *REL, "--gate"))
case("prod-with-gate-false", prod("release", *REL, "--gate=false"))
case("prod-with-manual", prod("release", *REL, "--manual"))
case("prod-agent-runs", prod("release", *REL, "--agent-runs"))
case("prod-repo-without-prod", ask("7", "-q", "Q?", "--repo", "dotfiles"))
case("prod-branch-without-prod", ask("7", "-q", "Q?", "--branch", "master"))
case("prod-sha-without-prod", ask("7", "-q", "Q?", "--sha", SHA))
case("prod-cmd-without-prod", ask("7", "-q", "Q?", "--cmd", "ls"))
case("prod-without-prod-no-question", ask("7", "--repo", "x"))
case("prod-bad-action-caps", prod("Release", *REL))
case("prod-bad-action-digit", prod("1release", *REL))
case("prod-bad-action-empty", prod("", *REL))
case("prod-bad-action-space", prod("re lease", *REL))
case("prod-no-repo", prod("release", "--branch", "master", "--sha", SHA))
case("prod-blank-repo", prod("release", "--repo", "  ", "--branch", "master", "--sha", SHA))
case("prod-no-branch", prod("release", "--repo", "dotfiles", "--sha", SHA))
case("prod-no-sha", prod("release", "--repo", "dotfiles", "--branch", "master"))
case("prod-short-sha", prod("release", "--repo", "dotfiles", "--branch", "master", "--sha", SHA[:12]))
case("prod-upper-sha", prod("release", "--repo", "dotfiles", "--branch", "master", "--sha", SHA.upper()))
case("prod-sha-newline", prod("release", "--repo", "dotfiles", "--branch", "master", "--sha", SHA[:39] + "\n"))
case("prod-cmd-on-release", prod("release", *REL, "--cmd", "ls"))
case("prod-run-no-cmd", prod("run", "--repo", "core"))
case("prod-run-no-repo", prod("run", "--cmd", "ls"))
case("prod-run-blank-cmd", prod("run", "--repo", "core", "--cmd", " "))
case("prod-run-branch", prod("run", "--repo", "core", "--cmd", "ls", "--branch", "main"))
case("prod-run-sha", prod("run", "--repo", "core", "--cmd", "ls", "--sha", SHA))
case("prod-run-newline", prod("run", "--repo", "core", "--cmd", "ls\nrm -rf /"))
case("prod-run-tab", prod("run", "--repo", "core", "--cmd", "ls\t-l"))
case("prod-run-line-sep", prod("run", "--repo", "core", "--cmd", "ls\u2028rm"))
case("prod-run-zero-width", prod("run", "--repo", "core", "--cmd", "l\u200bs"))
case("prod-run-nbsp", prod("run", "--repo", "core", "--cmd", "ls\u00a0-l"))
# Format and unassigned characters: U+0378 has no name in Unicode 15.
for cp in (0x378, 0x110BD, 0x13430, 0x1BCA0, 0x1D173):
    case(f"prod-run-hidden-{cp:x}", prod("run", "--repo", "core", "--cmd", f"l{chr(cp)}s"))
case("prod-run-bad-repo", prod("run", "--repo", "co\x1bre", "--cmd", "ls"))
case("prod-bad-task", ["ask", "x y", "--prod", "release", *REL])
case("prod-no-session", prod("release", *REL), me=None)

# ---------------------------------------------------------------- db and vault
case("vault-config-missing", ["list", "--json"], env={"ZEN_FLOW_DB": None}, seed=False)
case("vault-config-bad-json", ["list", "--json"], env={"ZEN_FLOW_DB": None}, seed=False,
     files={"home/.claude/second-brain.json": "{nope"}, stderr=SUSAGE)
case("vault-no-vault-key", ["list", "--json"], env={"ZEN_FLOW_DB": None}, seed=False,
     files={"home/.claude/second-brain.json": "{\"other\": 1}"})
case("vault-dir-missing", ["list", "--json"], env={"ZEN_FLOW_DB": None}, seed=False,
     files={"home/.claude/second-brain.json": "{\"vault\": \"$TMP/vault\"}"})
case("vault-tilde-dir-missing", ["list", "--json"], env={"ZEN_FLOW_DB": None}, seed=False,
     files={"home/.claude/second-brain.json": "{\"vault\": \"~/valt\"}"})

# ---------------------------------------------------------------- brief
case("brief-set", ["brief", "7", "--title", "Port inbox", "--text", "phase 4b"])
case("brief-json", ["brief", "7", "--title", "Port <inbox>", "--text", "a\nb", "--json"])
case("brief-title-keeps-text", ["brief", "7", "--title", "New", "--json"], db=BRIEF("s1", "7", "Old", "keep me"))
case("brief-empty-title", ["brief", "7", "--title", "", "--json"], db=BRIEF("s1", "7", "Old", "keep"))
case("brief-other-session", ["brief", "7", "--text", "x", "--session", "w1", "--json"], db=BRIEF("s1", "7", "Mine", ""))
case("brief-nothing", ["brief", "7"])
case("brief-bad-task", ["brief", "7 7", "--title", "x"])
case("brief-no-session", ["brief", "7", "--title", "x"], me=None)
case("brief-no-task", ["brief", "--title", "x"], stderr=SUSAGE)
case("brief-shows-in-ask", ask("7", "-q", "Q?", "--json"), db=BRIEF("s1", "7", "T", "B"))

# ---------------------------------------------------------------- amend
case("amend-question", ["amend", "7.1", "-q", "Ship it now?"], db=D("7.1", rec="a"))
case("amend-options-keep-rec", ["amend", "7.1", "-o", "A", "-o", "B", "-o", "C"], db=D("7.1", rec="b"))
case("amend-options-clear-rec", ["amend", "7.1", "-o", "A", "-o", "B"],
     db=D("7.1", options=("x", "y", "z"), rec="c"))
case("amend-options-and-rec", ["amend", "7.1", "-o", "A", "-o", "B", "--rec", "b"], db=D("7.1", rec="a"))
case("amend-rec-bad", ["amend", "7.1", "--rec", "d"], db=D("7.1"))
case("amend-one-option", ["amend", "7.1", "-o", "A"], db=D("7.1"))
case("amend-context", ["amend", "7.1", "--context", "more"], db=D("7.1", context="old"))
case("amend-body-stdin", ["amend", "7.1", "--body", "-"], stdin="new body", db=D("7.1", body="old"))
case("amend-body-clear", ["amend", "7.1", "--body", ""], db=D("7.1", body="old"))
case("amend-body-too-big", ["amend", "7.1", "--body", "-"], stdin="y" * 16385, db=D("7.1"))
case("amend-body-fence", ["amend", "7.1", "--body", "```\nls\n```"], db=D("7.1"))
case("amend-old-fence-kept", ["amend", "7.1", "-q", "New?"], db=D("7.1", body="```\nls\n```"))
case("amend-nothing", ["amend", "7.1"], db=D("7.1"))
case("amend-blank-question", ["amend", "7.1", "-q", "  "], db=D("7.1"))
case("amend-answered", ["amend", "7.1", "-q", "x"], db=D("7.1", status="answered", answer_kind="pick", answer_option="a"))
case("amend-withdrawn", ["amend", "7.1", "-q", "x"], db=D("7.1", status="withdrawn"))
case("amend-other-session", ["amend", "7.1", "-q", "x"], db=D("7.1", sid="w1", name="worker-1"))
case("amend-no-caller", ["amend", "7.1", "-q", "x"], db=D("7.1"), me=None)
case("amend-force", ["amend", "7.1", "-q", "x", "--force"], db=D("7.1", sid="w1", name="worker-1"))
case("amend-prod", ["amend", "7.1", "--context", "x"], db=PROD("7.1"))
case("amend-manual-options", ["amend", "7.1", "-o", "a", "-o", "b"], db=D("7.1", options=("Done", "Later"), kind="manual", rec="a"))
case("amend-manual-question", ["amend", "7.1", "-q", "Now?", "--body", "```\nls\n```"],
     db=D("7.1", options=("Done", "Later"), kind="manual", rec="a"))
case("amend-agent-runs-body", ["amend", "7.1", "--body", "```\nls -la\n```"],
     db=D("7.1", kind="agent-runs", body="```\nls\n```", confirmed_at=T1))
case("amend-agent-runs-same-body", ["amend", "7.1", "--body", "```\nls\n```"],
     db=D("7.1", kind="agent-runs", body="```\nls\n```", confirmed_at=T1))
case("amend-unknown", ["amend", "9.9", "-q", "x"])
case("amend-deleted", ["amend", "7.1", "-q", "x"], db=D("7.1", deleted_at=T1))
case("amend-rev-twice", ["amend", "7.1", "-q", "x"], db=D("7.1", rev=3, amended=1))
case("amend-no-id", ["amend", "-q", "x"], stderr=SUSAGE)

# ---------------------------------------------------------------- list / show
LISTDB = (D("7.1") + D("7.2", status="answered", answer_kind="pick", answer_option="a", delivery="held")
          + D("7.3", status="answered", answer_kind="text", answer_text="hi", delivery="sent")
          + D("7.4", status="answered", answer_kind="pick", answer_option="b", delivery="failed",
              delivery_error="boom")
          + D("10.1", sid="w1", name="worker-1") + D("9.g") + D("9.g2") + D("9.10") + D("9.2")
          + D("x.1", status="withdrawn") + D("7.5", deleted_at=T1)
          + D("8.1", status="answered", answer_kind="pick", answer_option="a", delivery="waiting")
          + D("8.2", status="answered", answer_kind="pick", answer_option="a", delivery="sending")
          + BRIEF("s1", "7", "Seven", "brief 7"))
case("list-json", ["list", "--json"], db=LISTDB)
case("list-json-empty", ["list", "--json"])
case("list-all", ["list", "--all"], db=LISTDB)
case("list-all-json", ["list", "--all", "--json"], db=LISTDB)
case("list-arg", ["list", "x", "--json"], stderr=SUSAGE)
SHOWDB = (D("7.1", rec="b", context="ctx", body="body **md**")
          + D("7.2", status="answered", answer_kind="pick", answer_option="a", note="go ahead",
              delivery="sent", message_id="m-9", answered_at=T1)
          + D("7.3", status="answered", answer_kind="text", answer_text="my words", delivery="failed",
              delivery_error="session gone", answered_at=T1, options=())
          + D("7.4", status="answered", answer_kind="talk", note="n3", delivery="none", answered_at=T1)
          + D("7.5", status="answered", answer_kind="note", note="n4", delivery="none", answered_at=T1)
          + D("7.6", status="answered", answer_kind="pick", answer_option="a", kind="agent-runs",
              confirmed_at=T1, delivery="sent", options=("Run", "Skip"))
          + D("7.7", status="answered", answer_kind="pick", answer_option="a", kind="manual",
              confirmed_at=T1, delivery="sent", options=("Done", "Later"))
          + D("7.8", status="withdrawn")
          + D("7.9", deleted_at=T1)
          + D("7.10", question="", status="answered", answer_kind="pick", answer_option="b", delivery="held")
          + BRIEF("s1", "7", "Seven", "the brief"))
for i in range(1, 11):
    if i == 9:
        continue
    case(f"show-7-{i}", ["show", f"7.{i}"], db=SHOWDB)
case("show-7-1-json", ["show", "7.1", "--json"], db=SHOWDB)
case("show-7-6-json", ["show", "7.6", "--json"], db=SHOWDB)
case("show-prod-json", ["show", "7.1", "--json"], db=PROD("7.1", answer="a", used_at=T1, used_by="zen-release"))
case("show-no-title", ["show", "7.1"], db=D("7.1"))
case("show-deleted", ["show", "7.9"], db=SHOWDB)
case("show-unknown", ["show", "7.99"], db=SHOWDB)
case("show-no-id", ["show"], stderr=SUSAGE)

# ---------------------------------------------------------------- approval use / check
USE = ["approval", "use"]
CHECK = ["approval", "check"]
RELW = ["--action", "release", "--repo", "dotfiles", "--branch", "master", "--sha", SHA]
APPROVED = PROD("7.1", answer="a")
case("approval-use", [*USE, "7.1", *RELW], db=APPROVED)
case("approval-use-by", [*USE, "7.1", *RELW, "--by", "zen-release"], db=APPROVED)
case("approval-use-no-caller", [*USE, "7.1", *RELW], db=APPROVED, me=None)
case("approval-check", [*CHECK, "7.1", *RELW], db=APPROVED)
case("approval-check-by-flag", [*CHECK, "7.1", *RELW, "--by", "x"], db=APPROVED, stderr=SUSAGE)
case("approval-use-twice", [*USE, "7.1", *RELW], db=PROD("7.1", answer="a", used_at=T1, used_by="zen-release"))
case("approval-check-used", [*CHECK, "7.1", *RELW], db=PROD("7.1", answer="a", used_at=T1, used_by="s9"))
case("approval-unknown", [*USE, "7.9", *RELW], db=APPROVED)
case("approval-deleted", [*USE, "7.1", *RELW], db=PROD("7.1", answer="a", deleted_at=T1))
case("approval-not-prod", [*USE, "7.1", *RELW], db=D("7.1", status="answered", answer_kind="pick", answer_option="a"))
case("approval-open", [*USE, "7.1", *RELW], db=PROD("7.1"))
case("approval-hold", [*USE, "7.1", *RELW], db=PROD("7.1", answer="b"))
case("approval-withdrawn", [*USE, "7.1", *RELW], db=PROD("7.1", answer={"status": "withdrawn"}))
case("approval-talk", [*USE, "7.1", *RELW],
     db=PROD("7.1", answer={"status": "answered", "answer_kind": "talk", "note": "n1"}))
case("approval-note", [*USE, "7.1", *RELW],
     db=PROD("7.1", answer={"status": "answered", "answer_kind": "note", "note": "n1"}))
case("approval-free-text", [*USE, "7.1", *RELW],
     db=PROD("7.1", answer={"status": "answered", "answer_kind": "text", "answer_text": "yes"}))
case("approval-action-mismatch", [*USE, "7.1", "--action", "push", "--repo", "dotfiles", "--branch", "master", "--sha", SHA], db=APPROVED)
case("approval-repo-mismatch", [*USE, "7.1", "--action", "release", "--repo", "core", "--branch", "master", "--sha", SHA], db=APPROVED)
case("approval-branch-mismatch", [*USE, "7.1", "--action", "release", "--repo", "dotfiles", "--branch", "dev", "--sha", SHA], db=APPROVED)
case("approval-sha-mismatch", [*USE, "7.1", "--action", "release", "--repo", "dotfiles", "--branch", "master", "--sha", SHA2], db=APPROVED)
case("approval-mismatch-order", [*USE, "7.1", "--action", "push", "--repo", "core", "--branch", "dev", "--sha", SHA2], db=APPROVED)
case("approval-used-before-mismatch", [*USE, "7.1", "--action", "push", "--repo", "core", "--branch", "dev", "--sha", SHA2],
     db=PROD("7.1", answer="a", used_at=T1, used_by="x"))
case("approval-hold-before-used", [*USE, "7.1", *RELW], db=PROD("7.1", answer="b", used_at=T1, used_by="x"))
RUNP = PROD("7.1", action="run", repo="core", branch="", sha="", cmd="STAGE=prod just deploy", answer="a")
case("approval-run-use", [*USE, "7.1", "--action", "run", "--repo", "core", "--cmd", "STAGE=prod just deploy"], db=RUNP)
case("approval-run-cmd-mismatch", [*USE, "7.1", "--action", "run", "--repo", "core", "--cmd", "STAGE=prod just  deploy"], db=RUNP)
case("approval-run-vs-release", [*USE, "7.1", *RELW], db=RUNP)
case("approval-release-vs-run", [*USE, "7.1", "--action", "run", "--repo", "dotfiles", "--cmd", "zen-release"], db=APPROVED)
case("approval-run-with-branch", [*USE, "7.1", "--action", "run", "--repo", "core", "--cmd", "x", "--branch", "m"], db=RUNP)
case("approval-cmd-on-release", [*USE, "7.1", *RELW, "--cmd", "x"], db=APPROVED)
case("approval-bad-sha", [*USE, "7.1", "--action", "release", "--repo", "dotfiles", "--branch", "master", "--sha", "abc"], db=APPROVED)
case("approval-no-sha", [*USE, "7.1", "--action", "release", "--repo", "dotfiles", "--branch", "master"], db=APPROVED)
case("approval-no-action", [*USE, "7.1", "--repo", "dotfiles", "--branch", "master", "--sha", SHA], db=APPROVED)
case("approval-no-repo", [*USE, "7.1", "--action", "release", "--branch", "master", "--sha", SHA], db=APPROVED)
case("approval-id-and-match", [*USE, "7.1", "--match", *RELW], db=APPROVED)
case("approval-neither", [*USE, *RELW], db=APPROVED)
case("approval-two-ids", [*USE, "7.1", "7.2", *RELW], db=APPROVED, stderr=SUSAGE)
case("approval-bad-check-first", [*USE, "7.1", "7.2"], db=APPROVED, stderr=SUSAGE)
MATCHDB = (PROD("7.1", answer="a", created="2026-11-10T10:00:00+00:00", used_at=T0, used_by="x")
           + PROD("7.2", answer="a", created="2026-11-10T10:30:00+00:00")
           + PROD("7.3", answer="a", created="2026-11-10T10:10:00+00:00")
           + PROD("7.4", answer="b", created="2026-11-10T09:00:00+00:00")
           + PROD("7.5", created="2026-11-10T09:00:00+00:00")
           + PROD("7.6", answer="a", created="2026-11-10T09:00:00+00:00", sha=SHA2))
case("approval-match-use", [*USE, "--match", *RELW], db=MATCHDB)
case("approval-match-check", [*CHECK, "--match", *RELW], db=MATCHDB)
case("approval-match-none", [*USE, "--match", "--action", "release", "--repo", "core", "--branch", "main", "--sha", SHA], db=MATCHDB)
case("approval-match-run-none", [*USE, "--match", "--action", "run", "--repo", "core", "--cmd", "ls"], db=MATCHDB)
case("approval-match-run", [*USE, "--match", "--action", "run", "--repo", "core", "--cmd", "STAGE=prod just deploy"], db=RUNP)
case("approval-match-deleted", [*USE, "--match", *RELW], db=PROD("7.1", answer="a", deleted_at=T1))
case("approval-no-sub", ["approval"], stdout="ignore")
case("approval-unknown-sub", ["approval", "bogus"], stderr=SUSAGE)

# pending
PEND = (PROD("7.1", answer="a", answered_at=T0, used_at=T0, used_by="zen-release", created="2026-11-10T10:00:00+00:00")
        + PROD("7.2", answer="a", used_at=T1, used_by="zen-release", sha=SHA2, created="2026-11-10T09:00:00+00:00")
        + PROD("7.3", answer="a", used_at=T1, used_by="zen-release", pushed_at=T1, pushed_sha=SHA, pushed_by="x")
        + PROD("7.4", answer="a")
        + PROD("7.5", action="push", answer="a", used_at=T1, used_by="hook")
        + PROD("7.6", answer="a", used_at=T1, used_by="zen-release", branch="dev"))
case("approval-pending", ["approval", "pending", "--repo", "dotfiles", "--branch", "master"], db=PEND)
case("approval-pending-none", ["approval", "pending", "--repo", "core", "--branch", "master"], db=PEND)
case("approval-pending-no-branch", ["approval", "pending", "--repo", "dotfiles"], db=PEND)
case("approval-pending-blank-repo", ["approval", "pending", "--repo", " ", "--branch", "master"], db=PEND)
case("approval-pending-arg", ["approval", "pending", "x", "--repo", "a", "--branch", "b"], db=PEND, stderr=SUSAGE)

# push
PUSHW = ["--repo", "dotfiles", "--branch", "master", "--sha", SHA2]
case("approval-push", ["approval", "push", "7.1", *PUSHW], db=PEND)
case("approval-push-by", ["approval", "push", "7.1", *PUSHW, "--by", "pre-push"], db=PEND)
case("approval-push-no-caller", ["approval", "push", "7.1", *PUSHW], db=PEND, me=None)
case("approval-push-not-used", ["approval", "push", "7.4", *PUSHW], db=PEND)
case("approval-push-already", ["approval", "push", "7.3", *PUSHW], db=PEND)
case("approval-push-wrong-action", ["approval", "push", "7.5", *PUSHW], db=PEND)
case("approval-push-wrong-branch", ["approval", "push", "7.6", *PUSHW], db=PEND)
case("approval-push-wrong-repo", ["approval", "push", "7.1", "--repo", "core", "--branch", "master", "--sha", SHA2], db=PEND)
case("approval-push-hold", ["approval", "push", "7.1", *PUSHW], db=PROD("7.1", answer="b", used_at=T1, used_by="x"))
case("approval-push-open", ["approval", "push", "7.1", *PUSHW], db=PROD("7.1"))
case("approval-push-unknown", ["approval", "push", "7.9", *PUSHW], db=PEND)
case("approval-push-not-prod", ["approval", "push", "7.1", *PUSHW], db=D("7.1"))
case("approval-push-bad-sha", ["approval", "push", "7.1", "--repo", "dotfiles", "--branch", "master", "--sha", "HEAD"], db=PEND)
case("approval-push-no-sha", ["approval", "push", "7.1", "--repo", "dotfiles", "--branch", "master"], db=PEND)
case("approval-push-no-id", ["approval", "push", *PUSHW], db=PEND, stderr=SUSAGE)

# open
OPENDB = (PROD("7.1", answer="a", answered_at="2026-11-10T01:00:00+00:00", created="2026-11-10T00:30:00+00:00")
          + PROD("7.2", answer="a", answered_at="2026-11-09T23:00:00+00:00")
          + PROD("7.3", answer="a", used_at=T1, used_by="zen-release", created="2026-11-10T01:00:00+00:00")
          + PROD("7.4", answer="a", used_at=T1, used_by="zen-release", pushed_at=T1, pushed_sha=SHA)
          + PROD("7.5", action="push", answer="a", used_at=T1, used_by="hook")
          + PROD("7.6", action="run", repo="core", branch="", sha="", cmd="just deploy", answer="a",
                 created="2026-11-10T02:00:00+00:00")
          + PROD("7.7", answer="b") + PROD("7.8"))
case("approval-open-list", ["approval", "open"], db=OPENDB)
case("approval-open-json", ["approval", "open", "--json"], db=OPENDB)
case("approval-open-empty", ["approval", "open"], db=PROD("7.8"))
case("approval-open-empty-json", ["approval", "open", "--json"])

# ---------------------------------------------------------------- notes
case("note-chief", ["note", "7", "--title", "Look at this", "--body", "**body**"], me="c1")
case("note-no-task", ["note", "--title", "General"], me="c1")
case("note-body-stdin", ["note", "--title", "T", "--body", "-"], stdin="piped ✓", me="c1")
case("note-body-too-big", ["note", "--title", "T", "--body", "-"], stdin="z" * 16385, me="c1")
case("note-no-title", ["note", "7"], me="c1")
case("note-two-line-title", ["note", "--title", "a\nb"], me="c1")
case("note-cr-title", ["note", "--title", "a\rb"], me="c1")
case("note-long-title", ["note", "--title", "é" * 121], me="c1")
case("note-max-title", ["note", "--title", "é" * 120], me="c1")
case("note-bad-task", ["note", "7.1", "--title", "x"], me="c1")
case("note-two-args", ["note", "7", "8", "--title", "x"], me="c1", stderr=SUSAGE)
case("note-no-grant", ["note", "--title", "x"], me="w1")
case("note-grant-used", ["note", "7", "--title", "x"], me="w1", db=GRANT(1, task="7") + GRANT(2, expires=T1))
case("note-grant-wrong-task", ["note", "8", "--title", "x"], me="w1", db=GRANT(1, task="7"))
case("note-grant-any-task", ["note", "8", "--title", "x"], me="w1", db=GRANT(3) + GRANT(1, task="9"))
case("note-grant-expired", ["note", "--title", "x"], me="w1", db=GRANT(1, expires=NOW.replace("Z", "+00:00")))
case("note-grant-spent", ["note", "--title", "x"], me="w1", db=GRANT(1, used_at=T0, note_id=4))
case("note-prunes", ["note", "--title", "new"], me="c1",
     db=NOTE(1, read_at=ANCIENT, replies=[("r", ANCIENT)]) + NOTE(2, read_at=ANCIENT, delivery="failed")
     + NOTE(3, read_at=OLD) + NOTE(4) + GRANT(1, used_at=T0) + GRANT(2, expires=T0) + GRANT(3))
case("note-session-flag-own", ["note", "--title", "x", "--session", "c1"], me="c1")
case("note-session-flag-other", ["note", "--title", "x", "--session", "s1"], me="c1")
case("note-session-flag-no-caller", ["note", "--title", "x", "--session", "c1"], me=None)
case("note-no-session", ["note", "--title", "x"], me=None)
case("note-unnamed-session", ["note", "--title", "x"], me="s2", db=GRANT(1, sid="s2"))

NOTESDB = (NOTE(1, "Old read", read_at=OLD, created="2026-11-07T00:00:00+00:00")
           + NOTE(2, "Recent read", task="7", read_at=T1, created="2026-11-09T00:00:00+00:00")
           + NOTE(3, "Unread", task="8", body="body", created=T0)
           + NOTE(4, "Reply failed", read_at=OLD, delivery="failed", reply="r2",
                  replies=[("r1", OLD), ("r2", T0)], created="2026-11-06T00:00:00+00:00")
           + NOTE(5, "Hidden", deleted_at=T1, created=T1)
           + NOTE(6, "Same time", created=T0, sid="w1", name="worker-1", delivery="sent", reply="ok",
                  replies=[("ok", T1)], read_at=T1))
case("notes-list", ["notes"], db=NOTESDB)
case("notes-all", ["notes", "--all"], db=NOTESDB)
case("notes-json", ["notes", "--json"], db=NOTESDB)
case("notes-all-json", ["notes", "--all", "--json"], db=NOTESDB)
case("notes-empty-json", ["notes", "--json"])
case("read-one", ["read", "n3"], db=NOTESDB)
case("read-bare-id", ["read", "3", "n2"], db=NOTESDB)
case("read-unread", ["read", "n2", "n3", "--unread"], db=NOTESDB)
case("read-all", ["read", "--all"], db=NOTESDB)
case("read-all-unread", ["read", "--all", "--unread"], db=NOTESDB)
case("read-unknown", ["read", "n3", "n99"], db=NOTESDB)
case("read-hidden", ["read", "n5"], db=NOTESDB)
case("read-bad-id", ["read", "x3"], db=NOTESDB)
case("read-zero", ["read", "n0"], db=NOTESDB)
case("read-plus", ["read", "+3"], db=NOTESDB)
case("read-none", ["read"], db=NOTESDB)
case("read-ids-and-all", ["read", "n3", "--all"], db=NOTESDB)
case("read-bad-id-no-db", ["read", "nx"], seed=False)
case("refile", ["refile", "n3", "#12"], db=NOTESDB)
case("refile-bare", ["refile", "3", "12"], db=NOTESDB)
case("refile-clear", ["refile", "n2", "-"], db=NOTESDB)
case("refile-clear-hash", ["refile", "n2", "#-"], db=NOTESDB)
case("refile-bad-task", ["refile", "n2", "abc"], db=NOTESDB)
case("refile-unknown", ["refile", "n42", "7"], db=NOTESDB)
case("refile-bad-id", ["refile", "x", "7"], db=NOTESDB)
case("refile-one-arg", ["refile", "n2"], db=NOTESDB, stderr=SUSAGE)

# grants
case("grant-user", ["note-grant", "w1"], me=None)
case("grant-chief", ["note-grant", "w1", "--task", "7", "--expires", "90m"], me="c1", db=GRANT(4))
case("grant-not-chief", ["note-grant", "w1"], me="s1")
case("grant-unknown-caller", ["note-grant", "w1"], me="zz")
case("grant-bad-expires", ["note-grant", "w1", "--expires", "5d"], me=None)
case("grant-no-unit", ["note-grant", "w1", "--expires", "5"], me=None)
case("grant-empty-expires", ["note-grant", "w1", "--expires", ""], me=None)
case("grant-zero", ["note-grant", "w1", "--expires", "0s"], me=None)
case("grant-negative", ["note-grant", "w1", "--expires", "-1h"], me=None)
case("grant-fraction", ["note-grant", "w1", "--expires", "1.5h30s"], me=None)
case("grant-blank-sid", ["note-grant", " "], me=None)
case("grant-bad-task", ["note-grant", "w1", "--task", "a b"], me=None)
case("grant-no-sid", ["note-grant"], me=None, stderr=SUSAGE)
case("grant-bad-expires-before-caller", ["note-grant", "w1", "--expires", "x"], me="s1")

# ---------------------------------------------------------------- chats
CHATDB = (CHAT(1, "first", sent="2026-11-08T12:00:00+00:00")
          + CHAT(2, "second line one\nline two", task="7", sent=T0, status="sending", claimed_at=T0)
          + CHAT(3, "x" * 70, task="7", sent=FRESH, status="failed", error="chief down")
          + CHAT(4, "hidden", deleted_at=T1)
          + CHAT(5, "ünïcödé " * 10, task="8", sent="2026-11-10T11:59:58+00:00", message_id="m-1"))
case("chats", ["chats"], db=CHATDB)
case("chats-task", ["chats", "7"], db=CHATDB)
case("chats-json", ["chats", "--json"], db=CHATDB)
case("chats-task-json", ["chats", "8", "--json"], db=CHATDB)
case("chats-empty", ["chats"])
case("chats-two-args", ["chats", "7", "8"], db=CHATDB, stderr=SUSAGE)

# ---------------------------------------------------------------- delete
DELDB = (D("7.1", status="answered", answer_kind="pick", answer_option="a", delivery="sent")
         + D("7.2")
         + D("7.3", status="answered", answer_kind="pick", answer_option="a", delivery="held")
         + D("7.g", status="withdrawn", gate=1)
         + D("7.4", status="withdrawn", deleted_at=T0)
         + PROD("7.5", answer="a") + PROD("7.6", answer="b")
         + D("8.1", status="withdrawn")
         + ["INSERT INTO decision_drafts (decision_id, kind, option, text, rev, updated_at) VALUES ('7.1', 'pick', 'a', '', 0, '" + T0 + "');"]
         + NOTE(1, task="7", replies=[("r", T0)]) + NOTE(2, task="7", delivery="sending", claimed_at=FRESH)
         + NOTE(3, task="7", delivery="sending", claimed_at=T0) + NOTE(4, task="8")
         + NOTE(5, task="7", deleted_at=T0)
         + CHAT(1, task="7") + CHAT(2, task="7", status="sending", claimed_at=FRESH) + CHAT(3, task="9"))
case("delete-decision", ["delete", "7.1"], db=DELDB)
case("delete-purge-decision", ["delete", "7.1", "--purge"], db=DELDB)
case("delete-gate-g01", ["delete", "7.g01", "--json"], db=DELDB)
case("delete-note-chat", ["delete", "n1", "c1"], db=DELDB)
case("delete-purge-note", ["delete", "n1", "--purge", "--json"], db=DELDB)
case("delete-open", ["delete", "7.2"], db=DELDB)
case("delete-held", ["delete", "7.3"], db=DELDB)
case("delete-approved-prod", ["delete", "7.5"], db=DELDB)
case("delete-hold-prod", ["delete", "7.6", "--purge"], db=DELDB)
case("delete-note-in-flight", ["delete", "n2"], db=DELDB)
case("delete-note-stale-claim", ["delete", "n3"], db=DELDB)
case("delete-chat-in-flight", ["delete", "c2", "--json"], db=DELDB)
case("delete-already", ["delete", "7.4"], db=DELDB)
case("delete-already-purge", ["delete", "7.4", "--purge"], db=DELDB)
case("delete-not-found", ["delete", "7.99", "n99", "c99"], db=DELDB)
case("delete-not-found-json", ["delete", "7.99", "7.1", "--json"], db=DELDB)
case("delete-dup", ["delete", "7.1", "7.1", "n1"], db=DELDB)
case("delete-mixed-refused", ["delete", "7.1", "7.2"], db=DELDB)
case("delete-task", ["delete", "--task", "7"], db=DELDB)
case("delete-task-json", ["delete", "--task", "7", "--json"], db=DELDB)
case("delete-task-purge", ["delete", "--task", "7", "--purge"], db=DELDB)
case("delete-task-dry-run", ["delete", "--task", "7", "--dry-run", "--json"], db=DELDB)
case("delete-dry-run-text", ["delete", "7.1", "n1", "--dry-run", "--purge"], db=DELDB)
case("delete-task-and-id", ["delete", "8.1", "--task", "7"], db=DELDB)
case("delete-task-and-bad-id", ["delete", "7.2", "--task", "8"], db=DELDB)
case("delete-task-empty", ["delete", "--task", "42", "--json"], db=DELDB)
case("delete-bad-task", ["delete", "--task", "7a"], db=DELDB)
case("delete-nothing", ["delete"], db=DELDB)
case("delete-bare-number", ["delete", "7"], db=DELDB)
case("delete-bad-id", ["delete", "7.x"], db=DELDB)
case("delete-n-only", ["delete", "n"], db=DELDB)
case("delete-word-task-id", ["delete", "zen-x.2"], db=DELDB + D("zen-x.2", status="withdrawn"))
case("delete-purge-seq", ["delete", "8.1", "--purge"], db=DELDB + ["INSERT INTO decision_seq (task, gate, seq) VALUES ('8', 0, 0);"])

# ---------------------------------------------------------------- projects
BOARD = {"agent-manager": AM["agent-manager"], "zen-board": [
    {"match": "project 7 ", "stdout": "{\"tag\": \" zen \"}"},
    {"match": "project 8 ", "exit": 2},
    {"match": "project 9 ", "exit": 1, "stdout": "down"},
    {"match": "project 10 ", "stdout": "not json"},
    {"match": "project 11 ", "stdout": "{\"other\": 1}"},
    {"match": "project 12 ", "stdout": "{\"tag\": 5}"},
]}
PROJDB = (D("7.1") + D("8.1") + D("9.1") + D("13.1", status="withdrawn") + D("14.1", deleted_at=T0)
          + D("15.1") + NOTE(1, task="10") + NOTE(2, task="16", read_at=OLD) + NOTE(3, task="11")
          + ["INSERT INTO task_projects (task, project, checked_at) VALUES ('15', 'old', '" + T0 + "');",
             "INSERT INTO task_projects (task, project, checked_at) VALUES ('9', 'stale', '" + OLD + "');"])
case("projects-args", ["projects", "7", "8", "9", "10", "11", "12"], db=PROJDB, stubs=BOARD)
case("projects-unresolved", ["projects"], db=PROJDB, stubs=BOARD)
case("projects-board-env", ["projects", "7"], db=PROJDB, stubs=BOARD, env={"ZEN_BOARD_BIN": "zen-board"})
case("projects-no-board", ["projects", "7"], db=PROJDB)
case("projects-none", ["projects"])

# ---------------------------------------------------------------- delivery (part 2a)
def sessions(*extra, s1=None):
    base = [{"id": "s1", "name": "spec-s1", "status": "idle", "running": True},
            {"id": "s3", "name": None, "status": "dead", "running": False, "archived": True},
            {"id": "c1", "name": "chief", "status": "idle", "running": True},
            {"id": "w1", "name": "worker-1", "status": "busy", "running": True}]
    if s1 is not None:
        base[0] = s1
    return json.dumps(base + list(extra))


def am(*rules, sess=SESSIONS, limits=None):
    r = [{"match": "sessions", "stdout": sess}]
    if limits is not None:
        r.append({"match": "limits", "stdout": limits})
    return {"agent-manager": r + list(rules) + [{"match": "send ", "stdout": "{\"message_id\": \"m-9\"}"}]}


UTC = {"TZ": "UTC"}
DOWN = sessions(s1={"id": "s1", "name": "spec-s1", "status": "idle", "running": False})
MOVED = sessions({"id": "s9", "name": "spec-s1", "status": "idle", "running": True},
                 s1={"id": "s1", "name": "spec-s1", "status": "dead", "running": False, "archived": True})
TWIN = sessions({"id": "s8", "name": "spec-s1", "status": "idle", "running": True},
                {"id": "s9", "name": "spec-s1", "status": "idle", "running": True},
                s1={"id": "s1", "name": "spec-s1", "status": "dead", "running": False, "archived": True})
GONE = sessions(s1={"id": "s1", "name": "spec-s1", "status": "dead", "running": False, "archived": True})
NOCHIEF = sessions(s1={"id": "s1", "name": "spec-s1", "status": "idle", "running": True}).replace("\"chief\"", "\"x\"")
OK = am()
FAIL = {"agent-manager": [{"match": "sessions", "stdout": SESSIONS}, {"match": "send ", "exit": 1}]}
REFUSED = am()
REFUSED["agent-manager"][1:1] = [{"match": "send ", "exit": 1, "stdout": "too many messages to s1"}]
SENDER = {"agent-manager": [{"match": "sessions", "stdout": SESSIONS},
                            {"match": "--from", "exit": 2, "stdout": ""},
                            {"match": "send ", "stdout": "{\"id\": \"m-7\"}"}]}
HELD = (D("7.1", status="answered", answer_kind="pick", answer_option="a", delivery="held", answered_at=T1, note="go")
        + D("7.2") + D("7.3", question="Port it?", options=("Now", "Later", "Never"))
        + D("8.1") + BRIEF("s1", "7", title="Port"))
HB = (D("7.1", status="answered", answer_kind="pick", answer_option="a", delivery="held", answered_at=T1, note="go")
      + D("7.2") + D("7.3", status="withdrawn") + PROD("7.5"))
case("withdraw-own-hands-back", ["withdraw", "7.2"], db=HB, stubs=OK)
case("withdraw-own-held-until", ["withdraw", "7.3"], db=HELD, stubs=OK)
case("withdraw-other-refused", ["withdraw", "8.1"], db=HELD, stubs=OK, me="w1")
case("withdraw-force-sends", ["withdraw", "7.2", "--force"], db=HB, stubs=OK, me="w1")
case("withdraw-force-fails", ["withdraw", "7.2", "--force"], db=HB, stubs=FAIL, me="w1")
case("withdraw-not-found", ["withdraw", "7.99"], db=HELD, stubs=OK)
case("withdraw-closed", ["withdraw", "7.1"], db=HELD, stubs=OK)
case("withdraw-no-args", ["withdraw"], db=HELD, stderr=SUSAGE)
case("withdraw-no-caller", ["withdraw", "8.1"], db=HELD, stubs=OK, me=None)
ONE = D("7.1", question="Ship it?" + " now" * 3, options=("Yes", "No")) + D("7.2", status="answered", answer_kind="text",
      answer_text="later", delivery="held", answered_at=T1, note="go") + BRIEF("s1", "7", title="Port")
case("answer-pick-sends", ["answer", "7.1", "a", "--note", "go"], db=ONE, stubs=OK, me="w1")
case("answer-text-sends", ["answer", "7.1", "--text", "ship it\nnow"], db=ONE, stubs=OK, me="w1")
case("answer-json", ["answer", "7.1", "b", "--json"], db=ONE, stubs=OK, me="w1")
case("answer-limits", ["answer", "7.1", "a"], db=ONE, stubs=am(limits="{\"max_message_bytes\": 65536}"), me="w1")
case("answer-sender-refused", ["answer", "7.1", "a"], db=ONE, stubs=SENDER, me="w1")
case("answer-held-until", ["answer", "7.2", "a"], db=HELD, stubs=OK, me="w1")
case("answer-both", ["answer", "7.1", "a", "--text", "x"], db=ONE, stubs=OK)
case("answer-neither", ["answer", "7.1"], db=ONE, stubs=OK)
case("answer-empty-text", ["answer", "7.1", "--text", "  "], db=ONE, stubs=OK)
case("answer-bad-option", ["answer", "7.1", "z"], db=ONE, stubs=OK)
case("answer-closed", ["answer", "7.2", "a"], db=ONE, stubs=OK)
case("answer-prod", ["answer", "7.5", "a"], db=PROD("7.5"), stubs=OK)
case("answer-manual-done", ["answer", "7.1", "a"], db=D("7.1", kind="manual", options=("Done", "Skip")), stubs=OK)
case("answer-manual-skip", ["answer", "7.1", "b"], db=D("7.1", kind="manual", options=("Done", "Skip")), stubs=OK, me="w1")
case("answer-agent-runs", ["answer", "7.1", "a", "--json"], db=D("7.1", kind="agent-runs", confirmed_at=T1), stubs=OK, me="w1")
case("answer-self", ["answer", "7.1", "a"], db=ONE, stubs=OK)
case("answer-send-fails", ["answer", "7.1", "a"], db=ONE, stubs=FAIL, me="w1")
case("answer-send-fails-json", ["answer", "7.1", "a", "--json"], db=ONE, stubs=FAIL, me="w1")
case("answer-refused-defers", ["answer", "7.1", "a"], db=ONE, stubs=REFUSED, me="w1", env=UTC)
case("answer-asker-down", ["answer", "7.1", "a"], db=ONE, stubs=am(sess=DOWN), me="w1")
case("answer-asker-moved", ["answer", "7.1", "a"], db=ONE, stubs=am(sess=MOVED), me="w1")
case("answer-asker-twins", ["answer", "7.1", "a"], db=ONE, stubs=am(sess=TWIN), me="w1")
case("answer-asker-gone", ["answer", "7.1", "a"], db=ONE, stubs=am(sess=GONE), me="w1")
case("answer-am-missing", ["answer", "7.1", "a"], db=ONE, stubs={}, me="w1")
case("answer-am-broken", ["answer", "7.1", "a"], db=ONE, stubs={"agent-manager": [{"match": "sessions", "stdout": "nope"}]}, me="w1")
case("answer-left-open", ["answer", "7.1", "a"], db=ONE + PROD("7.5"), stubs=OK, me="w1")
case("answer-other-task-open", ["answer", "7.1", "a"], db=ONE + D("8.1"), stubs=OK, me="w1")
case("answer-shared-note", ["answer", "7.1", "a", "--note", "go"], db=ONE, stubs=OK, me="w1")
BIG = D("7.1", question="Q" * 3000) + D("7.2", status="answered", answer_kind="text", answer_text="t" * 5000,
        delivery="held", answered_at=T1, note="n" * 4000) + D("7.3", status="answered", answer_kind="pick",
        answer_option="a", delivery="held", answered_at=T1)
case("answer-packs-groups", ["answer", "7.1", "--text", "x" * 3000], db=BIG, stubs=OK, me="w1")
case("answer-packs-fail", ["answer", "7.1", "--text", "x" * 3000], db=BIG, stubs=FAIL, me="w1")
PACED = ONE + [ins("send_log", target="s1", at=f"2026-11-10T11:59:{s}+00:00") for s in ("10", "20", "30", "40")]
case("answer-paced", ["answer", "7.1", "a"], db=PACED, stubs=OK, me="w1", env=UTC)
case("answer-pace-off", ["answer", "7.1", "a"], db=PACED, stubs=OK, me="w1", env={"ZEN_INBOX_PACE": "off", "TZ": "UTC"})
BACKOFF = ONE + [ins("send_retry", target="s1", attempts=2, first_at=T1, next_at="2026-11-10T12:00:20+00:00", error="too many messages")]
case("answer-backoff", ["answer", "7.1", "a"], db=BACKOFF, stubs=OK, me="w1", env=UTC)
EXPIRED = ONE + [ins("send_retry", target="s1", attempts=2, first_at=T1, next_at="2026-11-10T11:59:00+00:00", error="too many messages")]
case("answer-retry-expired-ok", ["answer", "7.1", "a"], db=EXPIRED, stubs=OK, me="w1", env=UTC)
case("answer-retry-again", ["answer", "7.1", "a"], db=EXPIRED, stubs=REFUSED, me="w1", env=UTC)
GIVEUP = ONE + [ins("send_retry", target="s1", attempts=6, first_at=T0, next_at="2026-11-10T11:59:00+00:00", error="too many messages")]
case("answer-gives-up", ["answer", "7.1", "a"], db=GIVEUP, stubs=REFUSED, me="w1", env=UTC)
IDLE = ONE + [ins("send_retry", target="s1", attempts=4, first_at=T0, next_at=T1, error="too many messages")]
case("answer-stale-chain", ["answer", "7.1", "a"], db=IDLE, stubs=REFUSED, me="w1", env=UTC)
REFLOG = ONE + [ins("delivery_log", kind="refused", source="zen_inbox_send", source_id="answers:s1:7.0", sender="zen-inbox",
                    recipient_id="s1", recipient_name="spec-s1", body="b", reason="r", sent_at=T0, first_seen=T0,
                    last_seen=T0, state="open"),
                ins("delivery_log", kind="refused", source="zen_inbox_send", source_id="retry:s1:" + T0 + ":x", sender="zen-inbox",
                    recipient_id="s1", recipient_name="spec-s1", body="b", reason="attempt 1", sent_at=T0, first_seen=T0,
                    last_seen=T0, state="open"),
                ins("delivery_log", kind="refused", source="zen_inbox_send", source_id="retry:s1:" + OLD + ":y", sender="zen-inbox",
                    recipient_id="s1", recipient_name="spec-s1", body="b", reason="gave up after 9 attempts: x", sent_at=T0,
                    first_seen=T0, last_seen=T0, state="open")]
case("answer-closes-refusals", ["answer", "7.1", "a"], db=REFLOG, stubs=OK, me="w1")
case("answer-logs-refusal", ["answer", "7.1", "a"], db=REFLOG, stubs=FAIL, me="w1")
case("resolve", ["resolve", "7.1", "--note", "talked"], db=ONE, stubs=OK, me="w1")
case("resolve-held-until", ["resolve", "7.2"], db=HELD, stubs=OK, me="w1")
case("resolve-prod", ["resolve", "7.5"], db=PROD("7.5"), stubs=OK, me="w1")
case("resolve-closed", ["resolve", "7.1"], db=HELD, stubs=OK, me="w1")
case("resolve-no-args", ["resolve"], db=HELD, stderr=SUSAGE)

UNDELIVERED = (D("7.1", status="answered", answer_kind="pick", answer_option="a", delivery="failed", answered_at=T1,
                 delivery_error="boom")
               + D("7.2", status="answered", answer_kind="text", answer_text="t", delivery="waiting", answered_at=T1)
               + D("7.3", status="answered", answer_kind="pick", answer_option="b", delivery="sending", updated_at=T0)
               + D("7.4", status="answered", answer_kind="pick", answer_option="b", delivery="sending", updated_at=FRESH)
               + D("7.5", status="answered", answer_kind="pick", answer_option="a", delivery="sent")
               + D("8.1", status="answered", answer_kind="pick", answer_option="a", delivery="held", answered_at=T1)
               + D("9.1", sid="w1", name="worker-1", status="answered", answer_kind="pick", answer_option="a", delivery="failed")
               + PROD("10.1", answer={"status": "answered", "answer_kind": "pick", "answer_option": "a", "delivery": "failed"})
               + D("7.6") + BRIEF("s1", "7", title="Port"))
case("retry-session", ["retry", "s1"], db=UNDELIVERED, stubs=OK, me="w1")
case("retry-by-name", ["retry", "worker-1"], db=UNDELIVERED, stubs=OK, me="c1")
case("retry-own", ["retry", "s1"], db=UNDELIVERED, stubs=OK)
case("retry-fails", ["retry", "s1"], db=UNDELIVERED, stubs=FAIL, me="w1")
case("retry-none", ["retry", "s2"], db=UNDELIVERED, stubs=OK, me="w1")
case("retry-usage-none", ["retry"], db=UNDELIVERED, stderr=SUSAGE)
case("retry-usage-both", ["retry", "s1", "--waiting"], db=UNDELIVERED, stderr=SUSAGE)
case("retry-two-args", ["retry", "s1", "s2"], db=UNDELIVERED, stderr=SUSAGE)
case("retry-to-chief", ["retry", "s1", "--to-chief"], db=UNDELIVERED, stubs=am(sess=GONE), me="w1")
case("retry-to-chief-prod", ["retry", "s1", "--to-chief"], db=PROD("10.1", answer={"status": "answered", "answer_kind": "pick",
     "answer_option": "a", "delivery": "failed"}), stubs=am(sess=GONE), me="w1")
case("retry-to-chief-none", ["retry", "s1", "--to-chief"], db=UNDELIVERED, stubs=am(sess=NOCHIEF), me="w1")
case("retry-to-chief-am-down", ["retry", "s1", "--to-chief"], db=UNDELIVERED, stubs={}, me="w1")
case("retry-to-chief-nothing", ["retry", "s2", "--to-chief"], db=UNDELIVERED, stubs=OK, me="w1")
case("retry-to-chief-fails", ["retry", "s1", "--to-chief"], db=UNDELIVERED, stubs=FAIL, me="w1")

GONE_REPLIES = (NOTE(5, title="Plan", task="7", sid="s1", name="spec-s1", replies=[("do it", T0)], delivery="waiting",
                     replied_at=T0, delivery_error="no live session named spec-s1")
                + NOTE(6, sid="s1", name="spec-s1", replies=[("later", T1)], delivery="failed", replied_at=T1,
                       delivery_error="x")
                + NOTE(7, sid="s1", name="spec-s1", replies=[("done", T0)], delivery="sent", replied_at=T0))
case("retry-to-chief-replies-only", ["retry", "s1", "--to-chief"], db=GONE_REPLIES, stubs=am(sess=GONE), me="w1")
case("retry-to-chief-replies-by-name", ["retry", "spec-s1", "--to-chief"], db=GONE_REPLIES, stubs=am(sess=GONE), me="w1")
case("retry-to-chief-answers-and-replies", ["retry", "s1", "--to-chief"], db=UNDELIVERED + GONE_REPLIES,
     stubs=am(sess=GONE), me="w1")
case("retry-to-chief-replies-none", ["retry", "s1", "--to-chief"], db=GONE_REPLIES, stubs=am(sess=NOCHIEF), me="w1")
case("retry-to-chief-replies-fails", ["retry", "s1", "--to-chief"], db=GONE_REPLIES, stubs=FAIL, me="w1")

REPLIES = (NOTE(1, title="Plan", task="7", sid="w1", name="worker-1", replies=[("do it", T0)], delivery="failed",
                delivery_error="x", replied_at=T0)
           + NOTE(2, title="More", sid="w1", name="worker-1", replies=[("a", OLD), ("b", T1)], delivery="waiting",
                  replied_at=T1, message_id="m-1")
           + NOTE(3, sid="w1", name="worker-1", replies=[("c", FRESH)], delivery="sending", replied_at=FRESH,
                  claimed_at=FRESH)
           + NOTE(4, sid="w1", name="worker-1", replies=[("d", T0)], delivery="sent", replied_at=T0)
           + BRIEF("w1", "7", title="Port"))
STATUS = [{"match": "message-status m-1", "stdout": "{\"state\": \"delivered\"}"}]
case("retry-notes", ["retry", "w1"], db=REPLIES, stubs=OK, me="s1")
case("retry-notes-accepted", ["retry", "worker-1"], db=REPLIES, stubs=am(*STATUS), me="s1")
case("retry-notes-dropped", ["retry", "w1"], db=REPLIES, stubs=am({"match": "message-status", "stdout": "{\"state\": \"dropped\"}"}), me="s1")
case("retry-notes-status-in-session", ["retry", "w1"], db=REPLIES, me="s1", stubs=am(
    {"match": "--from zen-inbox", "exit": 1,
     "stderr": "a sender name is for a caller with no session\n"},
    {"match": "message-status", "stdout": "{\"state\": \"dropped\"}"}))
case("retry-notes-fail", ["retry", "w1"], db=REPLIES, stubs=FAIL, me="s1")
case("retry-notes-down", ["retry", "w1"], db=REPLIES,
     stubs=am(sess=SESSIONS.replace("\"busy\", \"running\": true", "\"busy\", \"running\": false")), me="s1")
case("retry-answers-and-notes", ["retry", "s1"], db=UNDELIVERED + NOTE(5, sid="s1", name="spec-s1", replies=[("e", T0)],
     delivery="failed", replied_at=T0), stubs=OK, me="w1")

WAITING = (D("7.1", status="answered", answer_kind="pick", answer_option="a", delivery="waiting", answered_at=T1)
           + D("7.2")
           + D("9.1", sid="w1", name="worker-1", status="answered", answer_kind="pick", answer_option="b", delivery="waiting")
           + NOTE(1, sid="w1", name="worker-1", replies=[("r", T0)], delivery="waiting", replied_at=T0)
           + NOTE(2, sid="s2", name="", replies=[("r2", OLD)], delivery="waiting", replied_at=OLD)
           + CHAT(1, task="7", sent=OLD, status="waiting", error="no live session named chief")
           + CHAT(2, sent=T1, status="waiting")
           + BRIEF("s1", "7", title="Port"))
CHIEF = {"zen-chief": [{"match": "--json", "stdout": "{\"id\": \"q-1\"}"}]}
case("pass-nothing", ["retry", "--waiting"], stubs=OK)
case("pass-all", ["retry", "--waiting"], db=WAITING, stubs={**OK, **CHIEF}, me="c1")
case("pass-self", ["retry", "--waiting"], db=WAITING, stubs={**OK, **CHIEF}, me="s1")
case("pass-am-down", ["retry", "--waiting"], db=WAITING, stubs={"agent-manager": [{"match": "sessions", "exit": 1}]}, me="c1")
case("pass-no-chief", ["retry", "--waiting"], db=WAITING, stubs={**am(sess=NOCHIEF), **CHIEF}, me="w1")
case("pass-chief-down", ["retry", "--waiting"], db=WAITING,
     stubs={**OK, "zen-chief": [{"match": "--json", "exit": 3, "stdout": "{\"error\": \"chief is down\"}"}]}, me="w1")
case("pass-chief-fails", ["retry", "--waiting"], db=WAITING,
     stubs={**OK, "zen-chief": [{"match": "--json", "exit": 1, "stdout": "boom"}]}, me="w1")
case("pass-send-fails", ["retry", "--waiting"], db=WAITING, stubs={**FAIL, **CHIEF}, me="c1")
case("pass-paced", ["retry", "--waiting"], db=WAITING + [ins("send_log", target="w1", at=f"2026-11-10T11:59:{s}+00:00")
     for s in ("10", "20", "30", "40")], stubs={**OK, **CHIEF}, me="c1", env=UTC)
case("pass-chat-only", ["retry", "--waiting"], db=CHAT(1, task="7", sent=OLD, status="sending", claimed_at=T0)
     + BRIEF("s1", "7", title="Port"), stubs={**OK, **CHIEF}, me="w1")
case("pass-asker-down", ["retry", "--waiting"], db=WAITING, stubs={**am(sess=DOWN), **CHIEF}, me="c1")

for cmd in ("withdraw", "answer", "resolve", "retry"):
    case(f"help-{cmd}", [cmd, "--help"], stubs={}, stdout="ignore")
case("answer-three-args", ["answer", "7.1", "a", "b"], db=ONE, stderr=SUSAGE)
case("answer-text-flag-no-value", ["answer", "7.1", "--text"], db=ONE, stderr=SUSAGE)
case("retry-unknown-flag", ["retry", "s1", "--bogus"], db=ONE, stderr=SUSAGE)

# Delivery log and list summary.
case("list-summary-empty", ["list"])
case("list-summary-mixed", ["list"], db=LISTDB, env={"COLUMNS": "45"})
case("list-summary-failures", ["list"], db=UNDELIVERED, env={"COLUMNS": "32"})
case("list-summary-details", ["list"], db=D("7.1", question="A long question " * 5,
     body="line one\n  two  spaces\n\n" + "abcdefgh" * 10, context="context\nsecond", rec="a",
     amended=1) + D("7.g", question="Gate?") + BRIEF("s1", "7", title="**Port**",
     brief="A brief with tabs\tand multiple spaces"), env={"COLUMNS":"28"},
     stubs=am(sess=json.dumps([{"id":"s1","name":"spec-s1","group":"me","directory":"/repo/project/","status":"waiting","running":True}])))

def E(id, kind="lost", state="open", **kw):
    cols = dict(id=id, kind=kind, source="am_inbox", source_id=str(id+20), sender="worker",
                recipient_id="s1", recipient_name="spec-s1", body="synthetic body\nsecond line",
                reason="dropped; not in its transcripts", sent_at=T0, first_seen=T1,
                last_seen=T1, state=state)
    cols.update(kw)
    return ins("delivery_log", **cols)

ENTRIES = [E(1), E(2, "false_drop", "resolved", body="", resolution="auto", closed_at=T1),
           E(3, "held", reason="a dialog on screen", recipient_name="")]
MISSING_STATE = {"ZEN_AM_STATE_DB": "$TMP/missing.db"}
STATE_ENV = {"ZEN_AM_STATE_DB": "$TMP/home/zen-flow.db", "ZEN_CLAUDE_PROJECTS": "$TMP/home/projects", **UTC}
STATE = [
    "CREATE TABLE sessions (id TEXT PRIMARY KEY, name TEXT, tool TEXT, cwd TEXT, status TEXT, archived INTEGER, agent_session_id TEXT, retired_agent_session_id TEXT, released_agent_session_id TEXT);",
    "CREATE TABLE session_inbox (id INTEGER PRIMARY KEY, session_id TEXT, sender_id TEXT, sender_name TEXT, body TEXT, sent_at INTEGER, delivered_at INTEGER, dropped_at INTEGER);",
]
def S(sid, name, tool="claude", status="idle", archived=0, agent="", cwd=""):
    return ins("sessions", id=sid, name=name, tool=tool, cwd=cwd, status=status, archived=archived,
               agent_session_id=agent, retired_agent_session_id="", released_agent_session_id="")
def M(id, sid, body, sent=1794308400, delivered=0, dropped=0, by="w1"):
    return ins("session_inbox", id=id, session_id=sid, sender_id=by, sender_name="worker",
               body=body, sent_at=sent, delivered_at=delivered, dropped_at=dropped)
TRANSCRIPT = {"home/projects/-w-s1/a-s1.jsonl": json.dumps({"type":"user","timestamp":T1,
              "message":{"content":[{"type":"text","text":"[agent-manager] Message from worker: synthetic arrived"}]}})}
STATE += [S("s1","spec-s1",agent="a-s1",cwd="/w/s1"), S("s2","spec-s2",status="waiting"),
          S("s3","codex-worker",tool="codex"), S("r1","audit-1110",archived=1),
          M(21,"s1","synthetic arrived",dropped=1), M(22,"s1","synthetic vanished",dropped=1),
          M(23,"s2","synthetic waiting"), M(24,"gone","synthetic lost"), M(25,"s3","synthetic codex",dropped=1),
          M(26,"s1","delivered",delivered=1), M(27,"s1","pending",sent=1794311980),
          M(28,"r1","routine result",by="s2")]
for name, args in [("list",["list"]),("list-all",["list","--all"]),("list-json",["list","--json"]),
                   ("list-all-json",["list","--all","--json"]),("dismiss",["dismiss","1"]),("dismiss-json",["dismiss","1","--json"]),
                   ("dismiss-closed",["dismiss","2"]),("dismiss-missing",["dismiss","99"]),("dismiss-bad-id",["dismiss","x"]),
                   ("resend",["resend","1"]),("resend-json",["resend","1","--json"]),
                   ("resend-chief",["resend","1","--to-chief"]),("resend-closed",["resend","2"]),
                   ("resend-missing",["resend","99"])]:
    case("delivery-"+name, ["delivery", *args], db=ENTRIES, stubs=OK, env=UTC)
case("delivery-list-empty", ["delivery","list"])
case("delivery-resend-no-body", ["delivery","resend","1"], db=[E(1,body="")])
case("delivery-resend-down", ["delivery","resend","1"], db=ENTRIES, stubs=am(sess=DOWN))
case("delivery-resend-failed", ["delivery","resend","1"], db=ENTRIES, stubs=FAIL)
case("delivery-scan-missing", ["delivery","scan"], env=MISSING_STATE)
case("delivery-scan-missing-json", ["delivery","scan","--json"], db=ENTRIES, env=MISSING_STATE)
case("delivery-scan-schema-missing", ["delivery","scan"], env=STATE_ENV)
case("delivery-scan-state", ["delivery","scan","--json"], db=STATE, files=TRANSCRIPT, env=STATE_ENV, stubs=OK)
case("delivery-scan-prune-close", ["delivery","scan"], db=STATE + [E(8,source_id="26"),E(9,state="dismissed",closed_at=ANCIENT),E(10,source_id="22",state="dismissed",closed_at=T1)], files=TRANSCRIPT, env=STATE_ENV, stubs=OK)
for mid in ("21","22","23","24","25","26","27","28","99","not-id"):
    case("delivery-check-"+mid, ["delivery","check",mid,"--json"], db=STATE, files=TRANSCRIPT, env=STATE_ENV)
case("delivery-check-fallback", ["delivery","check","21","--json"], db=ENTRIES, env=MISSING_STATE)
case("delivery-check-unavailable", ["delivery","check","99"], env=MISSING_STATE)
case("delivery-check-delivered-late", ["delivery","check","26"], db=STATE+[E(1,source_id="26")], env=STATE_ENV)
calls = [ins("tool_calls", id=i, session_id="a", tool_use_id=str(i), am_session="s1",
             ts=ts, tool="send_session", mcp_server="agent-manager", ok=ok, error="synthetic refusal", source="hook")
         for i,ts,ok in [(1,"2026-11-10T11:00:00.000Z",0),(2,"2026-11-10T11:05:00.000Z",1),
                         (3,"2026-11-10T11:30:00.000Z",0),(4,"2026-11-08T11:00:00.000Z",0)]]
case("delivery-scan-telemetry", ["delivery","scan","--json"], db=calls, env=MISSING_STATE)
for cmd in ("scan","list","check","dismiss","resend"):
    case("delivery-help-"+cmd, ["delivery",cmd,"--help"], stubs={}, stdout="ignore")
case("delivery-help", ["delivery","--help"], stubs={}, stdout="ignore")
case("delivery-no-args", ["delivery"], stubs={}, stdout="ignore")

# ---------------------------------------------------------------- attachments
def ATT(id, owner, name, bytes=1, kind="image", path=None):
    return [ins("attachments", id=id, owner=owner, kind=kind, name=name,
                path=path or f"$TMP/home/.cache/zen/attach/{owner}/{name}", bytes=bytes, created_at=T0)]


SRC = {"src/a.png": "A", "src/other/a.png": "A2", "src/dir/b.mmd": "graph TD", "src/dir/c.PNG": "C",
       "src/dir/.png": "dot", "src/dir/notes.txt": "no", "src/dir/sub/deep.png": "no", "src/x.txt": "no"}
ASKS = D("7.1") + D("7.2", status="withdrawn") + PROD("7.3") + NOTE(12) + CHAT(1)
case("attach-ask", ask("7", "-q", "Q?", "--attach", "src/a.png", "--attach", "src/dir"), files=SRC)
case("attach-ask-prod", ["ask", "7", "--prod", "release", *REL, "--attach", "src/a.png"], files=SRC)
case("attach-note", ["note", "7", "--title", "done", "--attach", "src/dir", "--attach", "src/a.png",
                     "--attach", "src/other/a.png"], files=SRC, me="c1")
case("attach-amend", ["amend", "7.1", "--attach", "src/a.png"], db=ASKS, files=SRC)
case("attach-add-ask", ["attach", "7.1", "src/a.png", "src/other/a.png"], db=ASKS, files=SRC)
case("attach-add-note-number", ["attach", "12", "src/a.png"], db=ASKS, files=SRC, me="c1")
case("attach-add-taken-name", ["attach", "n12", "src/a.png"], db=ASKS, me="c1",
     files={**SRC, "home/.cache/zen/attach/n12/a.png": "old"})
case("attach-add-force", ["attach", "n12", "src/a.png", "--force"], db=ASKS, files=SRC)
case("attach-refuse-note-owner", ["attach", "n12", "src/a.png"], db=ASKS, files=SRC)
case("attach-refuse-ask-owner", ["attach", "7.1", "src/a.png"], db=ASKS, files=SRC, me="w1")
case("attach-refuse-closed", ["attach", "7.2", "src/a.png"], db=ASKS, files=SRC)
case("attach-refuse-prod", ["attach", "7.3", "src/a.png"], db=ASKS, files=SRC)
case("attach-refuse-prod-amend", ["amend", "7.3", "--attach", "src/a.png"], db=ASKS, files=SRC)
case("attach-refuse-chat", ["attach", "c1", "src/a.png"], db=ASKS, files=SRC)
case("attach-refuse-unknown", ["attach", "9.9", "src/a.png"], db=ASKS, files=SRC)
case("attach-refuse-type", ask("7", "-q", "Q?", "--attach", "src/a.png", "--attach", "src/x.txt"), files=SRC)
case("attach-refuse-missing", ["note", "--title", "t", "--attach", "src/gone.png"], me="c1")
case("attach-refuse-empty-dir", ask("7", "-q", "Q?", "--attach", "src/empty"), setup="mkdir -p src/empty")
case("attach-refuse-unreadable", ask("7", "-q", "Q?", "--attach", "src/a.png"), files=SRC,
     setup="chmod 000 src/a.png")
case("attach-refuse-too-big", ask("7", "-q", "Q?", "--attach", "src/big.png"),
     setup="mkdir -p src && head -c 10485761 /dev/zero > src/big.png")
case("attach-refuse-count", ["attach", "n12", "src/a.png"], files=SRC, me="c1",
     db=ASKS + [r for i in range(1, 13) for r in ATT(i, "n12", f"{i}.png")])
case("attach-refuse-total", ["amend", "7.1", "--attach", "src/a.png"], files=SRC,
     db=ASKS + ATT(1, "d7.1", "big.png", bytes=25 * 1024 * 1024))
case("attach-copy-fails", ask("7", "-q", "Q?", "--attach", "src/a.png"),
     files={**SRC, "home/.cache/zen": "a file"})
case("attach-add-no-path", ["attach", "7.1"], db=ASKS, stderr=SUSAGE)
HELD_FILES = (ASKS + ATT(1, "n12", "a.png") + ATT(2, "n12", "gone.png")
              + ATT(3, "d7.2", "m.mmd", kind="diagram"))
ON_DISK = {"home/.cache/zen/attach/n12/a.png": "A", "home/.cache/zen/attach/d7.2/m.mmd": "graph TD"}
case("attachments-list", ["attachments", "12"], db=HELD_FILES, files=ON_DISK)
case("attachments-json", ["attachments", "n12", "--json"], db=HELD_FILES, files=ON_DISK)
case("attachments-empty", ["attachments", "7.1", "--json"], db=HELD_FILES, files=ON_DISK)
case("attachments-unknown", ["attachments", "n40"], db=HELD_FILES)
case("attachments-purge", ["delete", "--purge", "n12", "7.2"], db=HELD_FILES,
     files={**ON_DISK, "home/.cache/zen/attach/n12/unlisted.png": "stays"})
case("attachments-hide-keeps", ["delete", "n12"], db=HELD_FILES, files=ON_DISK)
case("attachments-purge-dry", ["delete", "--purge", "n12", "--dry-run"], db=HELD_FILES, files=ON_DISK)
case("attachments-purge-linked-folder", ["delete", "--purge", "n12"], db=ASKS + ATT(1, "n12", "r.png"),
     files={"home/real/r.png": "keep"},
     setup="mkdir -p home/.cache/zen/attach && ln -s ../../../real home/.cache/zen/attach/n12")
case("attachments-purge-outside", ["delete", "--purge", "n12"], files={"home/keep.png": "keep"},
     db=ASKS + ATT(1, "n12", "keep.png", path="$TMP/home/keep.png"))
case("attachments-note-prune", ["note", "--title", "new"], me="c1", files=ON_DISK,
     db=NOTE(12, read_at=ANCIENT) + ATT(1, "n12", "a.png"))

# ---------------------------------------------------------------- creating and migrating
case("db-created", ["list"], seed=False, env={"ZEN_FLOW_DB": "$TMP/new/deep/zen-flow.db"})
tele = json.loads((CASES / "inbox-projects-none.json").read_text())
del tele["schema"]
(CASES / "inbox-db-telemetry-only.json").write_text(
    json.dumps({**tele, "args": ["ask", "7", "-q", "Q?"]}, indent=2) + "\n")
n += 1

print(n, "cases")
