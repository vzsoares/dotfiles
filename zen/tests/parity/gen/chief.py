"""Writes the zen-chief parity cases into zen/tests/parity/cases (stdlib only).

    python3 zen/tests/parity/gen/chief.py
    cd zen && cargo test --test parity -- --record chief-   # goldens from chief.py
"""
import json
import pathlib

CASES = pathlib.Path(__file__).resolve().parents[1] / "cases"
for old in CASES.glob("chief-*.json"):
    old.unlink()

REFUSED = "a sender name is for a caller with no session\n"


def session(ident, name="chief", **kw):
    return {"id": ident, "name": name, "status": "idle", "running": True, **kw}


def case(name, args, sessions=None, rules=(), stderr=None, stdout=None, missing=False):
    am = []
    if sessions is not None:
        am.append({"match": "sessions", "stdout": sessions if isinstance(sessions, str)
                   else json.dumps(sessions)})
    am += list(rules)
    c = {"tool": "zen-chief", "args": args}
    if not missing:
        c["stubs"] = {"agent-manager": am}
    cmp = {k: v for k, v in (("stdout", stdout), ("stderr", stderr)) if v}
    if cmp:
        c["compare"] = cmp
    path = CASES / f"chief-{name}.json"
    assert not path.exists(), name
    path.write_text(json.dumps(c, indent=1) + "\n")


ONE = [session("c1"), session("c0", archived=True), session("w", "worker"),
       session("d", status="dead"), session("off", running=False)]
sent = {"match": "send", "stdout": '{"message_id": 77}'}
case("send", ["hello there"], ONE, [sent])
case("send-json", ["h\u00e9", "--json"], ONE, [sent])
case("send-dashed", ["- done: x", "--json"], ONE, [sent])
case("send-dashed-number", ["-1 blocked"], ONE, [sent])
case("send-id-key", ["x"], ONE, [{"match": "send", "stdout": '{"id": "m9"}'}])
case("send-errored-chief-is-live", ["x"], [session("c2", status="errored")], [sent])
case("send-silent-failure", ["x"], ONE, [
    {"match": "--from", "exit": 1, "stdout": "", "count": 1}, sent])
case("send-fails", ["x"], ONE, [{"match": "send", "exit": 1, "stdout": "too many"}])
case("send-refused", ["x"], ONE, [{"match": "send", "stdout": '{"refused": "full"}'}])
case("send-no-id", ["x"], ONE, [{"match": "send", "stdout": "ok"}])
case("no-chief", ["x"], [session("w", "worker"), session("c0", archived=True)])
case("two-chiefs", ["x"], [session("a"), session("b")])
case("sessions-fail", ["x"], rules=[{"match": "sessions", "exit": 1}])
case("sessions-not-list", ["x"], "{}")
case("am-missing", ["x"], missing=True)
state = {"match": "message-status", "stdout": '{"state": "delivered"}'}
case("status", ["--status", "77"], rules=[state])
case("status-json", ["--status=77", "--json"], rules=[state])
case("status-fails", ["--status", "1"], rules=[{"match": "message-status", "exit": 4}])
case("status-fails-stdout", ["--status", "1"],
     rules=[{"match": "message-status", "exit": 1, "stdout": " no such id \n"}])
case("status-bad-json", ["--status", "1"], rules=[{"match": "message-status", "stdout": "x"}])
case("status-no-state", ["--status", "1"], rules=[{"match": "message-status", "stdout": '{"state": ""}'}])
case("no-args", [], stderr="nonempty")
case("both", ["x", "--status", "1"], stderr="nonempty")
case("two-messages", ["a", "b"], stderr="nonempty")
case("empty", ["  "], stderr="nonempty")
case("bad-option", ["--nope"], stderr="nonempty")
case("status-no-value", ["--status"], stderr="nonempty")
