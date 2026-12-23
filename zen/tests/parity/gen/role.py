"""Writes the zen-role parity cases into zen/tests/parity/cases (stdlib only).

    python3 zen/tests/parity/gen/role.py
    cd zen && cargo test --test parity -- --record role-   # goldens from role.py
"""
import json
import pathlib

CASES = pathlib.Path(__file__).resolve().parents[1] / "cases"
for old in CASES.glob("role-*.json"):
    old.unlink()

SKILLS = "home/.claude/skills"
AM = "repo/agent-manager"
CLAUDE = """preamble, dropped
# Delegation \u2014 rules
body one

```sh
# not a title
```

# Quality
body two
~~~
# also not
~~~
# Package managers
last
"""
ROLES = {
    "chief": {"saved": "chief", "model": "opus", "effort": "high", "autocompact": 300000,
              "settings": {"env": {"A": "1", "B": "\u00e9"}, "permissions": {"allow": ["x"]}},
              "skills": {"off": ["wiki"]}, "tools": {"deny": ["Agent", "Bash"]},
              "append": "chief.md"},
    "solo": {"saved": "worker-rules", "isolate": True,
             "skills": {"only": ["zen-flow", "anthropic-skills:pdf", "ghost"]},
             "instructions": {"keep": ["Quality", "Delegation \u2014 rules"]},
             "settings": {"permissions": {"allow": ["y", "z"]}}},
    "bare": {"saved": "worker-rules"},
}
SETTINGS = {"model": "x", "permissions": {"allow": ["z"], "deny": []}, "ratio": 1.5,
            "modelSettings": {"m1": {"autoCompactWindow": 100000}, "m2": {"other": 1}, "m3": []}}
BASE = {
    f"{AM}/config.json": json.dumps({"presets": [{"name": "chief"}, {"name": "worker-rules"}, {"x": 1}]}),
    f"{AM}/roles.json": json.dumps(ROLES, ensure_ascii=False),
    f"{AM}/roles/chief.md": "chief rules\n\n\n",
    "repo/agents/mcp.json": "{}",
    "repo/CLAUDE.md": "# Project\nproject text\n\n",
    "home/.claude/settings.json": json.dumps(SETTINGS),
    "home/.claude/CLAUDE.md": CLAUDE,
    f"{SKILLS}/zen-flow/SKILL.md": "z",
    f"{SKILLS}/wiki/SKILL.md": "w",
    f"{SKILLS}/clawd-status/README.md": "no skill",
    f"{SKILLS}/synced/b1/pdf/SKILL.md": "p",
    f"{SKILLS}/synced/b1/.hidden/SKILL.md": "h",
    f"{SKILLS}/synced/.b2/nope/SKILL.md": "n",
}


def case(name, args, files=None, env=None, stubs=None, stderr=None, stdout=None, cwd="repo"):
    f = {**BASE, **(files or {})}
    f = {k: v for k, v in f.items() if v is not None}
    c = {"tool": "zen-role", "args": args, "cwd": cwd, "files": f,
         "stubs": stubs or {"claude": [{}]}}
    if env:
        c["env"] = env
    cmp = {k: v for k, v in (("stdout", stdout), ("stderr", stderr)) if v}
    if cmp:
        c["compare"] = cmp
    path = CASES / f"role-{name}.json"
    assert not path.exists(), name
    path.write_text(json.dumps(c, indent=1, ensure_ascii=False) + "\n")


def roles(**defs):
    return {f"{AM}/roles.json": json.dumps(defs)}


case("list", ["list"])
case("check", ["check"], files={f"{AM}/roles.json": json.dumps(
    {"chief": ROLES["chief"], "bare": ROLES["bare"]})})
case("check-ghost", ["check"])
BAD = {
    "notobj": [], "unknown": {"saved": "chief", "colour": 1}, "nosaved": {"model": "o"},
    "saved": {"saved": ""}, "model": {"saved": "chief", "model": 3},
    "effort": {"saved": "chief", "effort": "huge"},
    "window-text": {"saved": "chief", "autocompact": "300k"},
    "window-bool": {"saved": "chief", "autocompact": True},
    "window-float": {"saved": "chief", "autocompact": 200000.0},
    "window-small": {"saved": "chief", "autocompact": 99999},
    "settings": {"saved": "chief", "settings": []},
    "skills": {"saved": "chief", "skills": ["a"]},
    "only": {"saved": "chief", "skills": {"only": "a"}},
    "off": {"saved": "chief", "skills": {"off": [""]}},
    "skills-key": {"saved": "chief", "skills": {"keep": []}},
    "deny": {"saved": "chief", "tools": {"deny": [1]}},
    "deny-comma": {"saved": "chief", "tools": {"deny": ["A,B"]}},
    "append-out": {"saved": "chief", "append": "../config.json"},
    "append-abs": {"saved": "chief", "append": "/etc/hosts"},
    "append-missing": {"saved": "chief", "append": "nope.md"},
    "keep-missing": {"saved": "chief", "instructions": {}},
    "isolate-type": {"saved": "chief", "isolate": 1},
    "isolate-only": {"saved": "chief", "isolate": True},
    "isolate-instr": {"saved": "chief", "isolate": True, "skills": {"only": ["wiki"]}},
    "isolate-twin": {"saved": "chief", "isolate": True, "instructions": {"keep": []},
                     "skills": {"only": ["pdf", "anthropic-skills:pdf"]}},
    "isolate-section": {"saved": "chief", "isolate": True, "skills": {"only": ["wiki"]},
                        "instructions": {"keep": ["Nope"]}},
    "preset": {"saved": "nobody", "skills": {"only": ["ghost"]}},
    "chrome-type": {"saved": "chief", "chrome": 0},
}
case("check-bad", ["check"], files={**roles(**BAD), "repo/agents/mcp.json": None})
case("roles-missing", ["list"], files={f"{AM}/roles.json": None}, stderr="nonempty")
case("roles-not-json", ["list"], files={f"{AM}/roles.json": "{"}, stderr="nonempty")
case("roles-not-object", ["check"], files={f"{AM}/roles.json": "[]"})
case("presets-bad", ["check"], files={f"{AM}/config.json": "{}"})
for r in ("chief", "solo", "bare"):
    case(f"show-{r}", ["show", r])
    case(f"show-{r}-json", ["show", r, "--json"])
QUIET = roles(quiet={"saved": "worker-rules", "chrome": False, "tools": {"deny": ["Bash"]}})
case("show-quiet", ["show", "quiet"], files=QUIET)
case("show-unknown", ["show", "nope"])
case("no-command", [], stderr="nonempty")
case("bad-command", ["frob"], stderr="nonempty")
case("show-no-name", ["show"], stderr="nonempty")

LAUNCHER = {"home/launch/sess-1.json": json.dumps({"permissions": {"allow": ["x", "w"]}, "hooks": {}})}
CL = "$TMP/stubs/claude"


def launch(name, role, args, files=None, **kw):
    case(f"launch-{name}", ["launch", CL, *args], files={**LAUNCHER, **(files or {})},
         env={"ZEN_ROLE": role}, **kw)


FILE = "$TMP/home/launch/sess-1.json"
launch("chief", "chief", ["--settings", FILE, "do it"])
launch("chief-inline", "chief", [f"--settings={{\"a\": 2}}", "--model", "sonnet", "--effort=low",
                                  "--autocompact", "1", "p r\u00e9"])
launch("solo", "solo", ["--settings", FILE, "--verbose"])
launch("bare", "bare", [])
launch("quiet", "quiet", ["do it"], files=QUIET)
launch("quiet-chrome", "quiet", ["--chrome"], files=QUIET)
launch("unknown-role", "nope", [])
launch("no-role", "", [])
launch("bad-launcher", "bare", ["--settings", "/no/file"], stderr="nonempty")
launch("launcher-not-object", "bare", ["--settings", FILE],
       files={"home/launch/sess-1.json": "[]"})
launch("launcher-bad-inline", "bare", ["--settings", "{x"], stderr="nonempty")
launch("solo-no-mcp", "solo", [], files={"repo/agents/mcp.json": None})
launch("solo-no-global", "solo", [], files={"home/.claude/settings.json": None}, stderr="nonempty")
launch("append-missing", "chief", [], files={f"{AM}/roles/chief.md": None})
RUN = "home/.cache/zen/roles/run"
launch("prune", "bare", ["--settings", FILE], files={
    f"{RUN}/pid-99999999/settings.json": "{}",
    f"{RUN}/gone/launcher": "/no/such/file\n",
    f"{RUN}/gone/pid": "99999999\n",
    f"{RUN}/kept/launcher": "/etc/hosts\n",
    f"{RUN}/nolauncher/settings.json": "{}",
})
case("launch-no-path", ["launch"], env={"ZEN_ROLE": "bare"})


def manager(profiles, **rules):
    am = [{"match": f"env show {n}", "stdout": json.dumps({"name": n, "vars": v})}
          for n, v in profiles.items()]
    am.append({"match": "env list", "stdout": json.dumps([{"name": n} for n in profiles])})
    am += rules.get("extra", [])
    return {"agent-manager": am, "nanduti": am}


SHIM = "$TMP/repo/agent-manager/shim"
PROFILES = {"role-chief": {"ZEN_ROLE": "chief", "PATH": "/old"}, "role-gone": {}, "pi-box": {}}
case("build", ["build"], stubs=manager(PROFILES), env={"PATH": "$TMP/stubs:rel:$TMP/tools:" + SHIM + "/"})
case("build-nanduti", ["build", "--manager", "nanduti"], stubs=manager({}))
case("build-missing-manager", ["build", "--manager", "nope"])
case("build-worktree", ["build"], stubs=manager({}), files={"repo/.git": "gitdir: x\n"})
case("build-list-fails", ["build"], stubs={"agent-manager": [{"match": "env", "exit": 2}]})
case("build-not-list", ["build"], stubs={"agent-manager": [{"match": "env", "stdout": "{}"}]})
case("build-not-json", ["build"], stubs={"agent-manager": [{"match": "env", "stdout": "x"}]},
     stderr="nonempty")
