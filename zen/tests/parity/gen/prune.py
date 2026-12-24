"""Writes the zen-am-prune and zen-sweep parity cases (stdlib only).

    python3 zen/tests/parity/gen/prune.py
    cd zen && cargo test --test parity -- --record am-prune-   # goldens from am_prune.py
    cd zen && cargo test --test parity -- --record sweep-      # goldens from sweep.py
"""
import json
import pathlib

CASES = pathlib.Path(__file__).resolve().parents[1] / "cases"
for old in [*CASES.glob("am-prune-*.json"), *CASES.glob("sweep-*.json")]:
    old.unlink()


def write(name, c):
    path = CASES / f"{name}.json"
    assert not path.exists(), name
    path.write_text(json.dumps(c, indent=1, ensure_ascii=False) + "\n")


# == zen-am-prune ============================================================ #

OLD_NS = 1_700_000_000_000_000_000  # 2023, in ns
FUTURE = 4_000_000_000  # in s: always "within N days"


def session(ident, name="w", archived=True, status="dead", **kw):
    return {"id": ident, "name": name, "archived": archived, "status": status,
            "running": False, "group": "g", **kw}


def state(*rows):
    return "CREATE TABLE sessions (id TEXT, last_status_at);" + "".join(
        f"INSERT INTO sessions VALUES ('{i}', {at});" for i, at in rows)


ROWS = [session("old"), session("ms"), session("s"), session("recent"), session("live", archived=False),
        session("busy", status="idle"), session("run", running=True), session("c", "Chief"),
        session("o", "orchestrator"), session("noat"), session("dec"), session("hid"), session("ans"),
        session("note"), session("gone-note"), session("log"), session("meta"), session("has-meta")]
AT = [(r["id"], OLD_NS) for r in ROWS if r["id"] not in ("recent", "noat", "ms", "s")]
STATE = state(*AT, ("ms", 1_700_000_000_000), ("s", 1_700_000_000), ("recent", FUTURE))
DEC = ("INSERT INTO decisions (id, task, seq, session_id, session_name, status, delivery,"
       " question, created_at, updated_at) VALUES ('{i}', 't', {n}, '{s}', 'n', '{st}', '{d}',"
       " 'q', 'now', 'now');")
NOTE = ("INSERT INTO notes (session_id, session_name, title, delivery, created_at, deleted_at)"
        " VALUES ('{s}', 'n', 't', 'held', 'now', '{gone}');")
CALL = "INSERT INTO tool_calls (session_id, tool_use_id, am_session, tool, ts, ok, source) VALUES ('{c}', '{c}', '{a}', 'Bash', 'now', 1, 'hook');"
FLOW = [
    DEC.format(i="t.1", n=1, s="dec", st="open", d="none"),
    DEC.format(i="t.2", n=2, s="ans", st="answered", d="waiting"),
    DEC.format(i="t.3", n=3, s="old", st="answered", d="sent"),
    DEC.format(i="t.4", n=4, s="hid", st="blocked", d="none"),
    NOTE.format(s="note", gone=""),
    NOTE.format(s="gone-note", gone="x"),
    "INSERT INTO delivery_log (kind, source, source_id, recipient_id, first_seen, last_seen)"
    " VALUES ('k', 's', '1', 'log', 'now', 'now');",
    CALL.format(c="c1", a="meta"),
    CALL.format(c="c2", a="has-meta"),
    "INSERT INTO tool_sessions (session_id, updated) VALUES ('c2', 'now');",
]


def prune(name, args, rows=ROWS, flow=FLOW, st=STATE, stubs=None, env=None, stderr=None,
          drop=()):
    am = [{"match": "sessions", "stdout": json.dumps(rows)}]
    s = {"agent-manager": am, "zen-telemetry": [{"match": "fill", "stdout": "filled 0\n"}]}
    for tool, rules in (stubs or {}).items():
        s[tool] = rules + (s.get(tool, []) if tool == "agent-manager" else [])
    for tool in drop:
        s.pop(tool)
    c = {"tool": "zen-am-prune", "args": args, "schema": "inbox", "db": flow, "stubs": s,
         "env": {"ZEN_AM_STATE_DB": "$TMP/home/state.db", **(env or {})}}
    if st is not None:
        c["sqlite"] = {"home/state.db": st}
    if stderr:
        c["compare"] = {"stderr": stderr}
    write(f"am-prune-{name}", c)


prune("dry", [])
prune("days-zero", ["--days", "0"])
prune("days-frac", ["--days=100000.5"])
prune("apply", ["--apply"])
prune("apply-already-gone", ["--apply"], stubs={"agent-manager": [
    {"match": "delete old", "exit": 1, "stdout": "error: session old does not exist"}]})
prune("apply-fails", ["--apply"], stubs={"agent-manager": [
    {"match": "delete ms", "exit": 1, "stdout": "db locked"}]})
prune("apply-fails-silent", ["--apply"], stubs={"agent-manager": [{"match": "delete", "exit": 3}]})
prune("apply-vanished", ["--apply"], stubs={"agent-manager": [
    {"match": "sessions", "stdout": json.dumps(ROWS), "count": 1},
    {"match": "sessions", "stdout": json.dumps([session("ms", archived=False)])}]})
prune("apply-fill-fails", ["--apply"], stubs={"zen-telemetry": [{"match": "fill", "exit": 1, "stdout": "bad db"}]})
prune("apply-no-telemetry", ["--apply"], drop=("zen-telemetry",))
prune("sessions-fail", [], stubs={"agent-manager": [{"match": "sessions", "exit": 1}]})
prune("no-state-db", [], st=None)
prune("state-db-bad", [], st="CREATE TABLE other (x);")
prune("nan-days", ["--days", "nan", "--apply"], stderr="nonempty")
prune("no-archive-time", [], rows=[session("null"), session("zero"), session("word")],
      st=state(("null", "NULL"), ("zero", 0), ("word", "'x'")))
prune("negative-days", ["--days", "-1"], stderr="nonempty")
prune("bad-days", ["--days", "x"], stderr="nonempty")
prune("bad-option", ["--nope"], stderr="nonempty")
prune("extra", ["x"], stderr="nonempty")
prune("empty", [], rows=[])

# == zen-sweep =============================================================== #

P = "home/code/personal"
GIT = 'export GIT_CONFIG_GLOBAL=/dev/null; new() { git init -q -b "$2" "$1"; git -C "$1" commit -q --allow-empty -m a; }; '
clean = f"new {P}/clean main"
messy = f"""new {P}/messy main; cd {P}/messy
echo x > untracked; echo y > t; git add t; git commit -qm t; echo z >> t; git stash -q; echo w >> t
git branch merged-one; git branch am/orphan-1; git branch ahead
git worktree add -q ../../../wt-live am/live >/dev/null 2>&1 || git worktree add -q -b am/live $TMP/home/wt-live
git worktree add -q -b am/dead $TMP/home/wt-dead; echo d > $TMP/home/wt-dead/f
git worktree add -q -b am/gone $TMP/home/wt-gone; rm -rf $TMP/home/wt-gone
git config core.hooksPath .githooks; cd $TMP"""
remote = f"""new origin main; git clone -q origin {P}/remote; cd {P}/remote
git checkout -q -b local-only; git commit -q --allow-empty -m l
git checkout -q main; git commit -q --allow-empty -m ahead; git config core.hooksPath .husky/_
cd $TMP"""
models = f"""new {P}/dev-only dev
new {P}/prod-only prod
new {P}/both dev; git -C {P}/both branch prod; git -C {P}/both branch master
new up dev; git -C up branch prod; git clone -q up {P}/bothremote; git -C {P}/bothremote branch -q prod origin/prod
git -C {P}/bothremote remote set-head origin prod
new {P}/two-stash main; cd {P}/two-stash; echo a > f; git add f; git stash -q; echo b > f; git add f; git stash -q; cd $TMP"""
VAULT = {"home/.claude/second-brain.json": json.dumps({"vault": "$TMP/home/vault"}),
         "home/vault/config/zen-flow.json": json.dumps({"repos": {
             "release_routine": ["$TMP/home/work/routine/", "$TMP/home/code/personal/clean", "$TMP/home/missing"],
             "root": "~/work"}})}
work = f"""new home/work/routine main; new home/work/root/deep main; new home/work/root/.hidden main
new home/work/top dev; git -C home/work/top branch prod; git -C home/work/top branch master
new home/work/a/b/toodeep main; {clean}
echo x > home/work/root/deep/untracked"""


def sweep(name, setup, args=(), sessions=None, files=None, am_exit=0):
    am = [{"match": "sessions", "stdout": json.dumps(sessions or []), "exit": am_exit}]
    c = {"tool": "zen-sweep", "args": list(args), "real": ["git"], "setup": GIT + setup,
         "stubs": {"agent-manager": am}, "env": {"GIT_CONFIG_NOSYSTEM": "1"},
         "compare": {"files": "ignore"}}
    if files:
        c["files"] = files
    if "--nope" in args or name == "brain-broken":
        c["compare"]["stderr"] = "nonempty"
    write(f"sweep-{name}", c)


def live(directory, **kw):
    return {"id": "s", "directory": directory, "status": "busy", "running": True, **kw}


SESS = [live("$TMP/home/wt-live"), live("$TMP/home/wt-dead", status="dead"),
        live(f"$TMP/{P}/messy"), {"id": "n", "status": "idle"}]
sweep("clean", clean)
sweep("clean-json", clean, ["--json"])
sweep("nothing", "true")
sweep("messy", messy, sessions=SESS)
sweep("messy-json", messy, ["--json"], sessions=SESS)
sweep("messy-no-manager", messy, am_exit=1)
sweep("remote", remote)
sweep("models", models)
sweep("vault", work, ["--json"], files=VAULT)
sweep("brain-broken", clean, files={"home/.claude/second-brain.json": "{"})
sweep("brain-no-vault", clean, files={"home/.claude/second-brain.json": "{}"})
sweep("bad-option", "true", ["--nope"])
