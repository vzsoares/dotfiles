"""Writes the zen-gate parity cases into zen/tests/parity/cases (stdlib only).

    python3 zen/tests/parity/gen/gate.py
    cd zen && cargo test --test parity -- --record gate-   # goldens from gate.py
"""
import json
import pathlib

CASES = pathlib.Path(__file__).resolve().parents[1] / "cases"
for old in CASES.glob("gate-*.json"):
    old.unlink()


def diff(path, added=(), removed=(), status="M", start=1):
    head = [f"diff --git a/{path} b/{path}"]
    if status == "D":
        head += ["deleted file mode 100644", "--- a/" + path, "+++ /dev/null"]
    elif status == "A":
        head += ["new file mode 100644", "--- /dev/null", "+++ b/" + path]
    else:
        head += ["--- a/" + path, "+++ b/" + path]
    head.append(f"@@ -1,{len(removed)} +{start},{len(added)} @@")
    return "\n".join(head + ["-" + r for r in removed] + ["+" + a for a in added]) + "\n"


def case(name, args, out="", exit=0, allow=None, stderr=None):
    c = {"tool": "zen-gate", "args": args, "cwd": "repo",
         "stubs": {"git": [{"match": "diff", "stdout": out, "exit": exit}]}}
    if allow is not None:
        c["files"] = {"repo/.zen-gate-allow": allow}
    if stderr:
        c["compare"] = {"stderr": stderr}
    path = CASES / f"gate-{name}.json"
    assert not path.exists(), name
    path.write_text(json.dumps(c, indent=1) + "\n")


SKIPS = [
    "it.only('x', f)", "describe.skip('y')", "  .skip (z)", "xit('a')", "xdescribe (b)",
    "@pytest.mark.skip(reason='r')", "t.Skip(\"why\")", "t.Skipf(\"%d\", 1)", "#[ignore]",
    "items.skip(1)", "const skipped = 1", "exit(1)",
]
OTHER = [
    "testTimeout: 5000,", "jest.setTimeout(100)", "run --timeout 5", "--timeouts x",
    "const k = SERVICE_ROLE_KEY", "bypassRLS: true", "set row_security=OFF;",
    "await systemCtx()", "const c = supabaseAdminClient()", "getAdminDb()",
    "try {} catch {}", "} catch (e) { }", "except Exception: pass",
    "    except BaseException as e:  pass", "except ValueError: pass",
    "// shortcut: one page only, paginate later", "Shortcut: also .only( here",
]
case("clean", ["--base", "master"], diff("src/a.ts", ["const a = 1"]))
case("empty", [], "")
case("skips", [], diff("src/a.test.ts", SKIPS, start=10))
case("rules", [], diff("src/b.ts", OTHER))
case("rules-json", ["--json"], diff("src/b.ts", OTHER + ["caf\u00e9 service_role"]))
case("fixture-admin", [], diff("db/seeds/x.ts", ["systemDb.insert()"]) + diff("tests/fixtures/a.py", ["adminClient"]) + diff("conftest.py", ["AdminDbThing", "service_role"]))
case("docs-ignored", [], diff("docs/a.md", ["it.only(", "service_role"]) + diff("X.TXT", ["xit("]))
case("multiline-catch", [], diff("src/c.ts", ["try {", "} catch (e) {", "}", "x() } catch {", "  log()", "}"])
     + diff("s.py", ["try:", "except:", "  pass", "except Exception as e:", "pass", "except OSError:", "pass"]))
case("multiline-gap", [], "diff --git a/g.ts b/g.ts\n+++ b/g.ts\n@@ -0,0 +1 @@\n+catch {\n@@ -0,0 +5 @@\n+}\n")
case("test-deleted", [], diff("tests/test_a.py", removed=["def test_a():", "def test_b():"], status="D"))
case("test-deleted-empty", [], diff("a_test.go", removed=["package a"], status="D"))
case("tests-removed", [], diff("test_x.py", ["def test_new():"], ["def test_a():", "async def test_b():"])
     + diff("y.spec.tsx", removed=["  it('z', () => {})", "test.each(rows)('t', f)", "func TestA(t)", "#[tokio::test]"]))
case("tests-moved", [], diff("tests/a.rs", removed=["#[test]"]) + diff("tests/b.rs", ["#[test]"], status="A"))
case("mocks", [], diff("src/user/repo.ts", ["x"]) + diff("src/lib/index.ts", ["y"]) + diff("src/gone.ts", status="D")
     + diff("src/user/repo.test.ts", [
         "vi.mock('./repo')", "jest.mock(\"../lib\", f)", "vi.mock('@/user/repo'); vi.mock('src/lib')",
         "vi.mock('lodash')", "vi.mock('../gone')", "vi.mock('./repo.js')", "vi.mock('~/other')"]))
case("tests-moved-same-name", [], diff("old/test_a.py", removed=["def test_a():", "def test_b():"], status="D")
     + diff("new/test_a.py", ["def test_a():", "def test_b():", "def test_c():"], status="A"))
case("tests-moved-shrunk", [], diff("old/test_a.py", removed=["def test_a():", "def test_b():"], status="D")
     + diff("new/test_a.py", ["def test_a():"], status="A"))
case("tests-moved-ambiguous", [], diff("old/test_a.py", removed=["def test_a():"], status="D")
     + diff("x/test_a.py", ["def test_a():"], status="A") + diff("y/test_a.py", ["def test_a():"], status="A"))
case("tests-renamed-git", [], "diff --git a/old/test_a.py b/new/test_a.py\nsimilarity index 90%\nrename from old/test_a.py\nrename to new/test_a.py\n--- a/old/test_a.py\n+++ b/new/test_a.py\n@@ -1 +1,2 @@\n-def test_a():\n+def test_a():\n+def test_b():\n")
case("not-test-mock", [], diff("src/a.ts", ["x"]) + diff("src/b.ts", ["vi.mock('./a')"]))
ALLOW = "# why\nsrc/*.ts skip-focus # all depths\n\ngen/*\nsrc/[ab].py\nsrc/[!a-c]?.go auth-bypass\n[bad\n"
ALLOWED = (diff("src/deep/a.ts", [".only(", "service_role", "shortcut: x"]) + diff("gen/z.py", ["service_role", "shortcut: y"])
           + diff("src/a.py", ["service_role"]) + diff("src/d.py", ["service_role"])
           + diff("src/xy.go", ["service_role", "it.only("]) + diff("src/ay.go", ["service_role"]) + diff("[bad", ["service_role"]))
case("allow", [], ALLOWED, allow=ALLOW)
case("allow-all", ["--json"], diff("src/a.ts", ["service_role"]), allow="*\n")
case("renamed-path", [], "diff --git a/old.ts b/new name.ts\nrename from old.ts\nrename to new name.ts\n")
case("git-error", ["--base", "nope"], exit=128)
case("bad-option", ["--wat"], stderr="nonempty")
case("base-equals", ["--base=main"], diff("a.ts", ["xit("]))
