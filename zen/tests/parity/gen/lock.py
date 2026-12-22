"""Writes the zen-lock parity cases into zen/tests/parity/cases (stdlib only).

    python3 zen/tests/parity/gen/lock.py
    cd zen && cargo test --test parity -- --record lock-   # goldens from lock.sh

scripts/test_lock.sh (ZEN_BIN=...) covers waiting, takeover and signals.
"""
import json
import pathlib

CASES = pathlib.Path(__file__).resolve().parents[1] / "cases"
for old in CASES.glob("lock-*.json"):
    old.unlink()

BASE = "home/.cache/zen"
HAND = "task-1 Mon Dec 21 10:00:00 -03 2026\n"
GONE = "old Mon\npid=99999999\nhost=elsewhere\n"


def case(name, args, files=None, stdin=None, stdout=None, stderr=None, env=None):
    c = {"tool": "zen-lock", "args": args, "env": {"ZEN_LOCK_POLL": "0.1", **(env or {})}}
    if files:
        c["files"] = files
    if stdin:
        c["stdin"] = stdin
    cmp = {k: v for k, v in (("stdout", stdout), ("stderr", stderr)) if v}
    if cmp:
        c["compare"] = cmp
    path = CASES / f"lock-{name}.json"
    assert not path.exists(), name
    path.write_text(json.dumps(c, indent=1) + "\n")


case("no-args", [])
case("help", ["--help"])
case("bad-name", ["a/b", "--", "true"])
case("dot-name", ["status", ".x"])
case("no-command", ["t", "--"])
case("no-separator", ["t", "true"])
case("bad-wait", ["t", "--wait", "1.5", "--", "true"])
case("wait-missing", ["t", "--wait"])
case("status-extra", ["status", "t", "u"])
case("status-free", ["status", "t"])
case("status-held", ["status", "t"], {f"{BASE}/t.lock/owner": HAND})
case("status-no-owner", ["status", "t"], {f"{BASE}/t.lock/keep": ""})
case("status-dead-ticket", ["status", "t"], {f"{BASE}/t.queue/0001.5": "session=x\n"})
case("status-other-host", ["status", "t"], {f"{BASE}/t.lock/owner": GONE})
case("break-held", ["break", "t"], {f"{BASE}/t.lock/owner": HAND})
case("break-free", ["break", "t"], {f"{BASE}/t.lock.reap/owner": "pid=1\n"})
case("run", ["t", "--", "bash", "-c", "printf 'a\\nb\\n'; exit 3"])
case("run-no-newline", ["t", "--", "bash", "-c", "printf partial"])
case("run-silent", ["t", "--", "bash", "-c", ":"])
case("run-tail", ["t", "--", "bash", "-c", "for i in {1..50}; do echo line $i; done; echo err >&2"])
case("run-blank-tail", ["t", "--", "bash", "-c", "for i in {1..45}; do echo; done"])
case("run-stdin", ["t", "--wait", "5", "--", "cat"], stdin="piped\n")
case("run-not-found", ["t", "--", "no-such-command"], stdout="ignore")
case("timeout", ["t", "--wait", "0", "--", "true"], {f"{BASE}/t.lock/owner": HAND})
case("timeout-env-dir", ["t", "--wait", "1", "--", "true"], {"home/d/t.lock/owner": HAND},
     env={"ZEN_LOCK_DIR": "$TMP/home/d"})
