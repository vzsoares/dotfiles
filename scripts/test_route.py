"""Routing launch and weekly review regression tests."""

import json
import os
import subprocess
import sys
from datetime import date
from pathlib import Path

import pytest
import route

SCRIPT = Path(route.__file__)

LISTED = [
    "claude-haiku-5-5",
    "claude-sonnet-5-5",
    "claude-sonnet-5-6",
    "claude-opus-5-5",
    "claude-opus-5-6",
]


@pytest.fixture(autouse=True)
def isolated(tmp_path, monkeypatch):
    """No test reads the real overlay, sessions or models page."""
    page = tmp_path / "models.html"
    page.write_text(" ".join(f"<code>{model}</code>" for model in LISTED))
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    monkeypatch.setenv("ZEN_ROUTE_MODELS_URL", page.as_uri())
    monkeypatch.delenv("CLAUDE_CONFIG_DIR", raising=False)
    route.WARNED.clear()
    return page


@pytest.fixture
def launch_env(tmp_path):
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    manager = bin_dir / "nanduti"
    manager.write_text('#!/bin/sh\nprintf "%s\\n" "$@"\n')
    manager.chmod(0o755)
    (bin_dir / "agent-manager").symlink_to(manager)
    (bin_dir / "codex").symlink_to("/usr/bin/true")
    (bin_dir / "claude").symlink_to("/usr/bin/true")
    catalog = tmp_path / "models_cache.json"
    catalog.write_text(
        json.dumps(
            {
                "models": [
                    {"slug": model, "supported_reasoning_levels": [{"effort": effort}]}
                    for model, effort in [
                        ("gpt-6-luna", "low"),
                        ("gpt-6.2-sol", "medium"),
                        ("gpt-6.3-astra", "high"),
                    ]
                ]
            }
        )
    )
    return {
        **os.environ,
        "PATH": f"{bin_dir}:/usr/bin:/bin",
        "CODEX_HOME": str(tmp_path),
    }


def spawn(env, *args):
    return subprocess.run(
        [sys.executable, str(SCRIPT), "spawn", *args],
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )


TIER_ROUTES = {
    "claude": {
        "routine": ("claude-haiku-5-5", "low"),
        "normal": ("claude-sonnet-5-6", "medium"),
        "complex": ("claude-opus-5-6", "high"),
    },
    "codex": {
        "routine": ("gpt-6-luna", "low"),
        "normal": ("gpt-6.2-sol", "medium"),
        "complex": ("gpt-6.3-astra", "high"),
    },
}


@pytest.mark.parametrize(
    ("provider", "tier", "alias"),
    [
        (provider, tier, alias)
        for provider in TIER_ROUTES
        for tier, alias in (("routine", None), ("normal", "sonnet"), ("complex", None))
    ],
)
def test_spawn_per_provider(launch_env, provider, tier, alias):
    model, effort = TIER_ROUTES[provider][tier]
    result = spawn(
        launch_env,
        alias or tier,
        "--provider",
        provider,
        "--saved",
        "worker-rules",
        "--json",
    )
    assert result.returncode == 0, result.stderr
    assert result.stdout.splitlines() == [
        "spawn",
        "--saved",
        "worker-rules",
        "--json",
        "--tool",
        provider,
        "--model",
        model,
        "--effort",
        effort,
    ]


def test_default_provider_is_claude(launch_env):
    result = spawn(launch_env, "normal", "--name", "x")
    assert result.returncode == 0, result.stderr
    assert result.stdout.splitlines()[-6:] == [
        "--tool",
        "claude",
        "--model",
        "claude-sonnet-5-6",
        "--effort",
        "medium",
    ]


def test_default_is_one_line_switch(tmp_path, monkeypatch, launch_env):
    policy = json.loads(route.CONFIG.read_text())
    policy["default"] = "codex"
    switched = tmp_path / "routing.json"
    switched.write_text(json.dumps(policy))
    monkeypatch.setenv("PATH", launch_env["PATH"])
    monkeypatch.setenv("CODEX_HOME", launch_env["CODEX_HOME"])
    monkeypatch.setattr(route, "CONFIG", switched)
    assert route.route_args("routine")[:2] == ["--tool", "codex"]
    assert route.route_args("routine", "claude")[:2] == ["--tool", "claude"]
    policy["default"] = "pi"
    switched.write_text(json.dumps(policy))
    with pytest.raises(route.RouteError, match="disabled"):
        route.route_args("routine")


@pytest.mark.parametrize("file", ["agent-manager/config.json", "nanduti/config.json"])
def test_default_tool_follows_routing_default(file):
    root = route.CONFIG.parents[1]
    settings = json.loads((root / file).read_text())["settings"]
    assert settings["default_tool"] == json.loads(route.CONFIG.read_text())["default"]


def test_presets_spawn_without_worktree_by_flag():
    config = route.CONFIG.parents[1] / "agent-manager/config.json"
    presets = {
        p["name"]: p["instructions"] for p in json.loads(config.read_text())["presets"]
    }
    step = next(s for s in presets["worker-rules"].split("\n") if s.startswith("8. "))
    assert "--no-worktree" in step and "--directory" in step
    assert not [n for n, text in presets.items() if "--worktree false" in text]


def test_parallel_providers(launch_env):
    tools = []
    for provider in ("claude", "codex", "claude"):
        result = spawn(launch_env, "routine", "--provider", provider)
        assert result.returncode == 0, result.stderr
        tools.append(result.stdout.splitlines()[2])
    assert tools == ["claude", "codex", "claude"]


@pytest.mark.parametrize(
    ("provider", "message"),
    [("pi", "disabled"), ("agy", "disabled"), ("nope", "unknown provider")],
)
def test_disabled_or_unknown_provider(launch_env, provider, message):
    result = spawn(launch_env, "routine", "--provider", provider)
    assert result.returncode == 2
    assert message in result.stderr
    assert not result.stdout


def test_unavailable_codex_model(launch_env):
    Path(launch_env["CODEX_HOME"], "models_cache.json").write_text('{"models":[]}')
    result = spawn(launch_env, "normal", "--provider", "codex")
    assert result.returncode == 2
    assert "unavailable" in result.stderr
    assert "not found on PATH" not in result.stderr
    assert not result.stdout
    assert spawn(launch_env, "normal").returncode == 0


def test_refused_tier_effort_names_the_offered_levels(launch_env):
    Path(launch_env["CODEX_HOME"], "models_cache.json").write_text('{"models":[]}')
    codex_cache(launch_env, ("gpt-6.2-sol", ["high", "low"]))
    result = spawn(launch_env, "normal", "--provider", "codex")
    assert result.returncode == 2
    assert "does not offer effort medium; it offers low, high;" in result.stderr
    assert "refresh the catalog" in result.stderr


@pytest.mark.parametrize("command", ["spawn", "resolve"])
def test_unavailable_claude_without_cli(launch_env, tmp_path, command):
    (tmp_path / "bin" / "claude").unlink()
    result = subprocess.run(
        [sys.executable, str(SCRIPT), command, "normal"],
        env=launch_env,
        capture_output=True,
        text=True,
        check=False,
    )
    assert result.returncode == 3
    assert "claude: CLI not found on PATH" in result.stderr
    assert not result.stdout
    assert spawn(launch_env, "normal", "--provider", "codex").returncode == 0


@pytest.mark.parametrize("option", ["--no-worktree", "--worktree=false"])
def test_worktree_off(launch_env, option):
    result = spawn(launch_env, "normal", "--saved", "worker-rules", option)
    assert result.returncode == 0, result.stderr
    assert "--worktree=false" in result.stdout.splitlines()
    assert "--no-worktree" not in result.stdout.splitlines()


@pytest.mark.parametrize("role", ["spec-writer", "explorer", "routine", "reviewer"])
@pytest.mark.parametrize("via", ["--saved", "--env"])
def test_no_code_roles_default_to_no_worktree(launch_env, role, via):
    args = [via, role if via == "--saved" else f"role-{role}"]
    if via == "--saved" and role in ("explorer", "reviewer"):
        args += ["--env", f"role-{role}"]
    result = spawn(launch_env, "normal", *args)
    assert result.returncode == 0, result.stderr
    assert "--worktree=false" in result.stdout.splitlines()


def test_explicit_worktree_wins(launch_env):
    result = spawn(launch_env, "normal", "--saved", "routine", "--worktree")
    assert result.returncode == 0, result.stderr
    assert "--worktree" in result.stdout.splitlines()
    assert "--worktree=false" not in result.stdout.splitlines()


@pytest.mark.parametrize("option", ["--no-worktree", "--worktree=false"])
def test_conflicting_worktree_flags(launch_env, option):
    result = spawn(launch_env, "normal", "--worktree", option)
    assert result.returncode == 2
    assert "conflicts" in result.stderr
    assert not result.stdout


@pytest.mark.parametrize("option", ["--no-worktree", "--worktree=false"])
def test_worktree_flags_not_consumed_as_values(launch_env, option):
    result = spawn(launch_env, "normal", "--name", option)
    assert result.returncode == 2
    assert "missing value for --name" in result.stderr


@pytest.mark.parametrize(
    "extra",
    [
        ["--tool", "codex"],
        ["--model", "gpt-6-luna"],
        ["--effort", "high"],
        ["--provider"],
    ],
)
def test_launch_overrides_rejected(launch_env, extra):
    result = spawn(launch_env, "routine", *extra)
    assert result.returncode == 2
    assert not result.stdout


ASKED = ("--asked", "use high for this one")


def route_log(env):
    path = Path(env["HOME"]) / ".cache/zen/routing/overlay.log"
    return path.read_text() if path.exists() else ""


def test_effort_for_one_run_is_passed_and_recorded(launch_env):
    result = spawn(launch_env, "normal", "--name", "w1", "--effort", "high", *ASKED)
    assert result.returncode == 0, result.stderr
    assert result.stdout.splitlines()[-2:] == ["--effort", "high"]
    assert "--asked" not in result.stdout
    (line,) = route_log(launch_env).splitlines()
    assert "effort claude/normal medium -> high" in line
    assert line.endswith('; session w1; asked: "use high for this one"')
    plain = spawn(launch_env, "normal", "--name", "w2")
    assert plain.stdout.splitlines()[-2:] == ["--effort", "medium"]
    assert len(route_log(launch_env).splitlines()) == 1


@pytest.mark.parametrize(
    ("extra", "message"),
    [
        (["--effort", "high"], "--effort needs --asked"),
        (["--effort", "", *ASKED], "--effort needs a level"),
        (["--effort=max", *ASKED], "write --effort <value> as two words"),
        (["--effort", "high", "--asked", "  "], "--effort needs --asked"),
        (["--asked", "why"], "--asked goes with --effort"),
        (
            ["--effort", "enormous", *ASKED],
            "does not offer effort enormous; it offers low, medium, high, xhigh, max",
        ),
        (["--effort", "high", "--effort", "low", *ASKED], "given more than once"),
    ],
)
def test_effort_is_refused(launch_env, extra, message):
    result = spawn(launch_env, "normal", *extra)
    assert result.returncode == 2
    assert message in result.stderr
    assert not result.stdout
    assert not route_log(launch_env)


@pytest.mark.parametrize("level", ["xhigh", "max"])
@pytest.mark.parametrize(
    ("tier", "model"),
    [("normal", "claude-sonnet-5-6"), ("complex", "claude-opus-5-6")],
)
def test_top_levels_need_the_users_words(launch_env, tier, model, level):
    asked = spawn(launch_env, tier, "--effort", level, *ASKED)
    assert asked.returncode == 0, asked.stderr
    assert asked.stdout.splitlines()[-4:] == ["--model", model, "--effort", level]
    silent = spawn(launch_env, tier, "--effort", level)
    assert silent.returncode == 2
    assert "--effort needs --asked" in silent.stderr
    assert not silent.stdout


@pytest.mark.parametrize(
    "model", ["claude-haiku-5-5", "claude-sonnet-5-5", "claude-opus-5-5"]
)
def test_top_levels_refused_on_other_models(launch_env, model):
    result = spawn(launch_env, "complex", "--model", model, "--effort", "max", *ASKED)
    assert result.returncode == 2
    assert (
        f"{model} does not offer effort max; it offers low, medium, high\n"
        in result.stderr
    )
    assert not result.stdout


def test_no_tier_defaults_to_a_top_level():
    assert not {r["effort"] for r in route.routes().values()} & {"xhigh", "max"}


@pytest.mark.parametrize("args", [["--help"], ["complex", "--help"]])
def test_spawn_help_names_effort_and_asked(launch_env, args):
    result = spawn(launch_env, *args)
    assert result.returncode == 0, result.stderr
    assert '--effort <level> --asked "<the user\'s words>"' in result.stdout


def test_prompt_may_start_with_dashes(launch_env):
    result = spawn(launch_env, "routine", "--prompt", "--help me debug")
    assert result.returncode == 0, result.stderr
    assert "--help me debug" in result.stdout.splitlines()


@pytest.mark.parametrize("role", ["explorer", "reviewer"])
@pytest.mark.parametrize("via", ["--saved", "--env"])
def test_read_only_role_refused_where_not_enforced(launch_env, role, via):
    value = role if via == "--saved" else f"role-{role}"
    result = spawn(launch_env, "routine", "--provider", "codex", via, value)
    assert result.returncode == 2
    assert "cannot be enforced" in result.stderr
    assert not result.stdout


@pytest.mark.parametrize("role", ["explorer", "reviewer"])
def test_read_only_role_needs_its_env_profile(launch_env, role):
    result = spawn(launch_env, "routine", "--saved", role)
    assert result.returncode == 2
    assert f"requires --env role-{role}" in result.stderr
    ok = spawn(launch_env, "routine", "--saved", role, "--env", f"role-{role}")
    assert ok.returncode == 0, ok.stderr
    assert "--env" in ok.stdout.splitlines()


def test_other_roles_run_on_every_provider(launch_env):
    for provider in ("claude", "codex"):
        result = spawn(
            launch_env,
            "routine",
            "--provider",
            provider,
            "--env",
            "role-worker",
            "--saved",
            "routine",
        )
        assert result.returncode == 0, result.stderr
        assert "--worktree=false" in result.stdout.splitlines()


def test_review_missing_cli(tmp_path, monkeypatch, launch_env):
    (tmp_path / "bin" / "claude").unlink()
    monkeypatch.setenv("PATH", launch_env["PATH"])
    monkeypatch.setenv("CODEX_HOME", launch_env["CODEX_HOME"])
    assert route.review(date(2026, 12, 28), tmp_path) == 0
    report = json.loads((tmp_path / "2026-W53.json").read_text())
    for tier in TIER_ROUTES["claude"]:
        key = f"claude/{tier}"
        assert report["availability"][key] is False
        assert (
            f"{key}: claude CLI not found on PATH; install it or review an approved comparable route"
        ) in report["recommendations"]
    assert not any("refresh local catalog" in row for row in report["recommendations"])


def test_iso_week(tmp_path, monkeypatch, launch_env):
    monkeypatch.setenv("PATH", launch_env["PATH"])
    monkeypatch.setenv("CODEX_HOME", launch_env["CODEX_HOME"])
    assert route.review(date(2026, 12, 27), tmp_path) == 0
    assert route.review(date(2026, 12, 27), tmp_path) == 10
    assert route.review(date(2026, 12, 28), tmp_path) == 0
    assert route.review(date(2027, 1, 1), tmp_path) == 10
    result = json.loads((tmp_path / "2026-W53.json").read_text())
    assert result["availability"] == dict.fromkeys(route.routes(), True)
    assert result["outcomes"]["tool_calls"] == 0
    assert result["recommendations"]


def test_review_records_evidence_without_raw_tool_data(
    tmp_path, monkeypatch, launch_env
):
    monkeypatch.setenv("PATH", launch_env["PATH"])
    monkeypatch.setenv("CODEX_HOME", launch_env["CODEX_HOME"])
    Path(launch_env["CODEX_HOME"], "models_cache.json").write_text('{"models":[]}')
    fake = tmp_path / "bin" / "zen-telemetry"
    fake.write_text(
        "#!/bin/sh\n"
        'case "$2" in\n'
        '--by-model) echo \'{"current":[{"model":"gpt-6-luna","runs":3,"input_tokens":60}],"previous":[{"model":"gpt-6-luna","runs":3,"input_tokens":30}]}\' ;;\n'
        '*) echo \'{"tools":[{"calls":10,"fail_pct":20,"retry_pct":10,"key":"private-tool-detail"}]}\' ;;\n'
        "esac\n"
    )
    fake.chmod(0o755)
    assert route.review(date(2026, 12, 28), tmp_path) == 0
    content = (tmp_path / "2026-W53.json").read_text()
    report = json.loads(content)
    expected = {key: key.startswith("claude/") for key in route.routes()}
    assert report["availability"] == expected
    assert report["usage"]["current"]["codex/routine"]["input_tokens"] == 60
    assert report["outcomes"] == {
        "tool_calls": 10,
        "estimated_failures": 2,
        "estimated_retries": 1,
    }
    assert "private-tool-detail" not in content
    assert "refresh local catalog" in content


PINNED_MODELS = [
    "claude-opus-5-5",
    "claude-opus-5-6",
    "claude-sonnet-5-5",
    "claude-sonnet-5-6",
]
EFFORTS = {tier: effort for tier, (_, effort) in TIER_ROUTES["claude"].items()}
TIERS = list(EFFORTS)


def pin(model, tier):
    return ["--tool", "claude", "--model", model, "--effort", EFFORTS[tier]]


def resolve(env, *args):
    return subprocess.run(
        [sys.executable, str(SCRIPT), "resolve", *args],
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )


@pytest.mark.parametrize("tier", TIERS)
@pytest.mark.parametrize("model", PINNED_MODELS)
def test_spawn_model_pins_one_session(launch_env, model, tier):
    result = spawn(launch_env, tier, "--model", model, "--json")
    assert result.returncode == 0, result.stderr
    lines = result.stdout.splitlines()
    assert lines == ["spawn", "--json", *pin(model, tier)]
    assert lines.count("--model") == 1


def test_spawn_without_model_keeps_default(launch_env):
    result = spawn(launch_env, "complex")
    assert result.stdout.splitlines()[-4:] == [
        "--model",
        "claude-opus-5-6",
        "--effort",
        "high",
    ]


@pytest.mark.parametrize(
    "extra",
    [
        ["--provider", "codex", "--model", "gpt-6.3-astra"],
        ["--model", "claude-opus-9"],
        ["--model", "claude-opus-5-6", "--model", "claude-opus-5-6"],
        ["--model"],
        ["--model", "--json"],
    ],
)
def test_spawn_model_refusals(launch_env, extra):
    result = spawn(launch_env, "complex", *extra)
    assert result.returncode == 2
    assert not result.stdout


@pytest.mark.parametrize("tier", TIERS)
@pytest.mark.parametrize("model", PINNED_MODELS)
def test_resolve_model(launch_env, model, tier):
    result = resolve(launch_env, tier, "--model", model)
    assert result.returncode == 0, result.stderr
    assert result.stdout.split() == pin(model, tier)


def test_resolve_without_model_keeps_default(launch_env):
    assert "claude-opus-5-6" in resolve(launch_env, "complex").stdout
    assert "claude-sonnet-5-6 --effort medium" in resolve(launch_env, "normal").stdout


@pytest.mark.parametrize(
    "extra",
    [
        ["--model", "claude-opus-9"],
        ["--provider", "codex", "--model", "gpt-6.3-astra"],
        ["--model", "claude-opus-5-6", "--model", "claude-opus-5-6"],
        ["--model"],
    ],
)
def test_resolve_model_refusals(launch_env, extra):
    result = resolve(launch_env, "complex", *extra)
    assert result.returncode == 2
    assert not result.stdout


@pytest.mark.parametrize("model", PINNED_MODELS)
def test_allowlist_is_the_gate(tmp_path, monkeypatch, launch_env, model):
    data = route.config()
    del data["providers"]["claude"]["allowlist"][model]
    copy = tmp_path / "routing.json"
    copy.write_text(json.dumps(data))
    monkeypatch.setattr(route, "CONFIG", copy)
    with pytest.raises(route.RouteError, match="not in the allowlist"):
        route.route_args("complex", "claude", [model])


def test_review_ignores_model_pins(tmp_path, monkeypatch, launch_env):
    monkeypatch.setenv("PATH", launch_env["PATH"])
    monkeypatch.setenv("CODEX_HOME", launch_env["CODEX_HOME"])
    assert route.review(date(2026, 12, 28), tmp_path) == 0
    report = json.loads((tmp_path / "2026-W53.json").read_text())
    assert not any("-5-6" in key for key in report["availability"])
    assert set(report["availability"]) == set(route.routes())


@pytest.mark.parametrize("tier", TIERS)
@pytest.mark.parametrize("model", PINNED_MODELS)
def test_spawn_model_with_read_only_role(launch_env, tier, model):
    result = spawn(
        launch_env,
        tier,
        "--saved",
        "explorer",
        "--env",
        "role-explorer",
        "--model",
        model,
    )
    assert result.returncode == 0, result.stderr
    lines = result.stdout.splitlines()
    assert lines[-6:] == pin(model, tier)
    assert lines.count("--model") == 1


def test_nanduti_off_path_found_in_cargo_bin(launch_env, tmp_path):
    home = tmp_path / "home"
    cargo = home / ".cargo" / "bin"
    cargo.mkdir(parents=True)
    real = cargo / "nanduti"
    real.write_text('#!/bin/sh\nprintf "%s\\n" "$@"\n')
    real.chmod(0o755)
    local = tmp_path / "local"
    local.mkdir()
    (local / "agent-manager").symlink_to(real)
    (local / "claude").symlink_to("/usr/bin/true")
    env = {**launch_env, "HOME": str(home), "PATH": f"{local}:/usr/bin:/bin"}
    result = spawn(env, "routine", "--name", "x")
    assert result.returncode == 0, result.stderr


def test_other_manager_refused_even_with_cargo_nanduti(launch_env, tmp_path):
    home = tmp_path / "home"
    cargo = home / ".cargo" / "bin"
    cargo.mkdir(parents=True)
    (cargo / "nanduti").write_text("#!/bin/sh\n")
    (cargo / "nanduti").chmod(0o755)
    other = tmp_path / "brew"
    other.mkdir()
    (other / "agent-manager").write_text("#!/bin/sh\n")
    (other / "agent-manager").chmod(0o755)
    (other / "claude").symlink_to("/usr/bin/true")
    env = {**launch_env, "HOME": str(home), "PATH": f"{other}:/usr/bin:/bin"}
    result = spawn(env, "routine", "--name", "x")
    assert result.returncode != 0
    assert "agent-manager must resolve to Nanduti" in result.stderr


NEXT = "claude-sonnet-5-7"


@pytest.fixture
def world(tmp_path, monkeypatch, launch_env, isolated):
    """In-process models run with a codex cache and recorded sessions."""
    monkeypatch.setenv("PATH", launch_env["PATH"])
    monkeypatch.setenv("CODEX_HOME", launch_env["CODEX_HOME"])
    return isolated


def list_models(page, *extra, drop=()):
    ids = [m for m in LISTED if m not in drop]
    page.write_text(" ".join(f'"{model}"' for model in (*ids, *extra)))


def overlay():
    path = route.cache_dir() / "overlay.json"
    return json.loads(path.read_text()) if path.exists() else {}


def normal():
    return route.config()["providers"]["claude"]["tiers"]["normal"]


def test_newer_version_is_applied(world):
    list_models(world, NEXT)
    report = route.models(apply=True)
    line = (
        f"switched: claude/normal: claude-sonnet-5-6 -> {NEXT}; "
        "back: zen-route models --revert claude/normal"
    )
    assert report["switched"] == [line]
    assert report["switched"][0] in report["note"]
    assert normal() == {"model": NEXT, "effort": "medium"}
    entry = route.config()["providers"]["claude"]
    # The routed model lists xhigh and max; its successor does not get them.
    assert "max" in entry["allowlist"]["claude-sonnet-5-6"]
    assert entry["allowlist"][NEXT] == ["low", "medium", "high"]
    assert "claude-sonnet-5-6" in entry["allowlist"]
    assert not list(route.cache_dir().glob(".overlay.json.*"))
    log = (route.cache_dir() / "overlay.log").read_text().split()
    assert log[1:] == ["switch", "claude/normal", "claude-sonnet-5-6", "->", NEXT]


def test_check_only_writes_nothing(world):
    list_models(world, NEXT)
    report = route.models(apply=False)
    assert report["new"] == [f"new: claude/normal: {NEXT} (now claude-sonnet-5-6)"]
    assert not (route.cache_dir() / "overlay.json").exists()


def test_nothing_new(world):
    report = route.models(apply=True)
    assert report["note"] == []
    assert report["skipped"] == [
        "pi: not enabled",
        "opencode: not enabled",
        "agy: not enabled",
    ]
    assert not (route.cache_dir() / "overlay.json").exists()


def test_disappeared_model_is_only_reported(world):
    before = route.config()
    list_models(world, drop=("claude-sonnet-5-5",))
    report = route.models(apply=True)
    assert report["gone"] == [
        "gone: claude: claude-sonnet-5-5 is no longer listed by the source"
    ]
    assert route.config() == before


@pytest.mark.parametrize("page", [None, "", "<html>maintenance</html>"])
def test_unreachable_source_changes_nothing(world, monkeypatch, page):
    if page is None:
        monkeypatch.setenv("ZEN_ROUTE_MODELS_URL", "file:///nonexistent/page")
    else:
        world.write_text(page)
    result = subprocess.run(
        [sys.executable, str(SCRIPT), "models", "--json"],
        capture_output=True,
        text=True,
        check=False,
    )
    assert result.returncode == 0, result.stderr
    report = json.loads(result.stdout)
    assert report["unreachable"][0].startswith("unreachable: claude: ")
    assert report["note"] == report["unreachable"]
    assert not (route.cache_dir() / "overlay.json").exists()


def test_new_family_is_never_applied(world):
    list_models(world, "claude-saga-6-0")
    report = route.models(apply=True)
    assert report["new"] == [
        "new: claude: claude-saga-6-0 is a different family; not applied"
    ]
    assert not (route.cache_dir() / "overlay.json").exists()


@pytest.mark.parametrize(
    "model",
    [
        "claude-sonnet-5-7-20261201",
        "claude-sonnet-5-7-preview",
        "claude-sonnet-5-7-latest",
        "claude-sonnet-5-4",
        "claude-sonnet-4-9",
        "anthropic.claude-sonnet-5-7",
        "gpt-9.9-sol",
    ],
)
def test_ignored_ids(world, model):
    list_models(world, model)
    assert route.models(apply=True)["note"] == []


def codex_cache(env, *rows):
    path = Path(env["CODEX_HOME"], "models_cache.json")
    data = json.loads(path.read_text())
    data["models"] += [
        {"slug": slug, "supported_reasoning_levels": [{"effort": e} for e in efforts]}
        for slug, efforts in rows
    ]
    path.write_text(json.dumps(data))


def test_codex_reads_the_cache(world, launch_env):
    codex_cache(launch_env, ("gpt-6.3-sol", ["medium"]), ("gpt-7-luna", ["high"]))
    report = route.models(apply=True)
    assert [line.split(";")[0] for line in report["switched"]] == [
        "switched: codex/normal: gpt-6.2-sol -> gpt-6.3-sol"
    ]
    assert report["new"] == [
        "new: codex/routine: gpt-7-luna does not support effort low; not applied"
    ]
    assert "allow" not in overlay()["codex"]


def test_disabled_provider_is_untouched(world, tmp_path, monkeypatch):
    list_models(world, NEXT)
    route.models(apply=True)
    data = route.base_config()
    data["providers"]["claude"]["enabled"] = False
    copy = tmp_path / "routing.json"
    copy.write_text(json.dumps(data))
    monkeypatch.setattr(route, "CONFIG", copy)
    assert route.config() == data
    assert "claude: not enabled" in route.models(apply=True)["skipped"]
    with pytest.raises(route.RouteError, match="disabled"):
        route.apply_one("claude/normal")


def change(model):
    fields = ("effort", "previous", "state", "at")
    return {"model": model, **dict.fromkeys(fields, "x")}


@pytest.mark.parametrize(
    "extra",
    [
        {"tiers": {"normal": change("claude-opus-9-0")}},
        {"tiers": {"normal": change("claude-sonnet-9-0")}},
        {"tiers": {"nope": change(NEXT)}},
        {"allow": {"claude-saga-6-0": ["low"]}},
        {"allow": {NEXT: ["max"]}},
    ],
)
def test_invalid_overlay_entry_is_ignored(world, capsys, extra):
    route.cache_dir().mkdir(parents=True)
    (route.cache_dir() / "overlay.json").write_text(json.dumps({"claude": extra}))
    assert route.config() == route.base_config()
    assert "overlay: ignored" in capsys.readouterr().err


def test_stale_overlay_never_downgrades(world):
    route.cache_dir().mkdir(parents=True)
    (route.cache_dir() / "overlay.json").write_text(
        json.dumps({"claude": {"tiers": {"normal": change("claude-sonnet-5-5")}}})
    )
    assert route.config() == route.base_config()


@pytest.mark.parametrize(
    "content", ["{nope", '{"claude":{"tiers":{"normal":{"model":"x"}}}}']
)
def test_corrupt_overlay_is_not_overwritten(world, launch_env, content):
    route.cache_dir().mkdir(parents=True)
    (route.cache_dir() / "overlay.json").write_text(content)
    assert route.config() == route.base_config()
    result = spawn(launch_env, "normal")
    assert result.returncode == 0
    assert "overlay ignored" in result.stderr
    list_models(world, NEXT)
    with pytest.raises(ValueError):
        route.models(apply=True)
    assert (route.cache_dir() / "overlay.json").read_text() == content


def test_revert_sticks_until_applied_by_hand(world):
    list_models(world, NEXT)
    route.models(apply=True)
    assert route.revert("claude/normal").endswith(f"{NEXT} -> claude-sonnet-5-6")
    assert route.config() == route.base_config()
    report = route.models(apply=True)
    assert report["note"] == []
    assert f"claude/normal: {NEXT} was reverted by hand" in report["skipped"]
    assert NEXT in route.apply_one("claude/normal")
    assert normal()["model"] == NEXT
    with pytest.raises(route.RouteError, match="no overlay switch"):
        route.revert("claude/complex")


def test_revert_returns_to_the_previous_switch(world):
    list_models(world, NEXT)
    route.models(apply=True)
    list_models(world, NEXT, "claude-sonnet-5-8")
    route.models(apply=True)
    route.revert("claude/normal")
    assert normal()["model"] == NEXT


def test_fold(world, tmp_path, monkeypatch, launch_env):
    copy = tmp_path / "routing.json"
    copy.write_text(route.CONFIG.read_text())
    monkeypatch.setattr(route, "CONFIG", copy)
    assert route.fold() == "nothing to fold"
    list_models(world, NEXT)
    codex_cache(launch_env, ("gpt-6.3-sol", ["medium"]))
    route.models(apply=True)
    merged = route.config()
    route.fold()
    assert route.base_config() == merged
    assert not {"tiers", "allow"} & set(overlay()["claude"])
    assert not {"tiers", "allow"} & set(overlay()["codex"])


@pytest.fixture
def pinned_repo(tmp_path, monkeypatch):
    repo = tmp_path / "repo"
    (repo / "agents").mkdir(parents=True)
    (repo / ".claude").mkdir()
    (repo / "agents/routing.json").write_text(route.CONFIG.read_text())
    (repo / "agents/settings.json").write_text('{"defaultModel":"claude-opus-5-6"}')
    settings = repo / ".claude/settings.json"
    settings.write_text(
        json.dumps(
            {
                "modelSettings": {"claude-sonnet-5-6": {}, "claude-opus-5-6": {}},
                "autoCompactWindow": 800000,
            }
        )
    )
    monkeypatch.setattr(route, "CONFIG", repo / "agents/routing.json")
    return settings


def test_missing_model_settings_is_reported(world, pinned_repo):
    before = pinned_repo.read_text()
    list_models(world, NEXT, "claude-haiku-5-6", "claude-opus-5-7")
    note = route.models(apply=True)["note"]
    lines = [line for line in note if "modelSettings" in line]
    assert [line.split()[0] for line in lines] == [NEXT, "claude-opus-5-7"]
    assert "global autoCompactWindow 800000" in lines[0]
    assert "agents/settings.json still pins claude-opus-5-6 (not edited)." in note
    assert pinned_repo.read_text() == before


def sessions(world, tmp_path, launch_env, model, row):
    """Fake nanduti listing one session on `model` with one transcript row."""
    manager = tmp_path / "bin" / "nanduti"
    listing = json.dumps(
        [{"id": "s1", "name": "w1", "model": model, "agent_session_id": "c1"}]
    )
    manager.write_text(
        '#!/bin/sh\nif [ "$1" = sessions ]; then\n'
        f"echo '{listing}'\n"
        'else printf "%s\\n" "$@"; fi\n'
    )
    project = tmp_path / "home/.claude/projects/p"
    project.mkdir(parents=True, exist_ok=True)
    (project / "c1.jsonl").write_text(json.dumps(row) + "\n")


def reply(model, at="2999-01-01T00:00:00Z"):
    return {"type": "assistant", "timestamp": at, "message": {"model": model}}


def rejected(model, text=None, at="2999-01-01T00:00:00Z"):
    text = text or (
        f"There's an issue with the selected model ({model}). It may not exist "
        "or you may not have access to it."
    )
    return {
        "type": "assistant",
        "timestamp": at,
        "isApiErrorMessage": True,
        "message": {"model": "<synthetic>", "content": [{"text": text}]},
    }


def test_rejected_model_falls_back(world, tmp_path, launch_env):
    list_models(world, NEXT)
    route.models(apply=True)
    sessions(world, tmp_path, launch_env, NEXT, rejected(NEXT))
    result = spawn(launch_env, "normal")
    assert result.returncode == 0, result.stderr
    assert result.stdout.splitlines()[-4:] == [
        "--model",
        "claude-sonnet-5-6",
        "--effort",
        "medium",
    ]
    assert f"{NEXT} failed to run, fell back to claude-sonnet-5-6" in result.stderr
    assert "session w1 (s1) needs a restart on claude-sonnet-5-6" in result.stderr
    log = (route.cache_dir() / "overlay.log").read_text()
    assert f"fallback claude/normal {NEXT} -> claude-sonnet-5-6; stuck: " in log
    report = route.models(apply=True)
    assert report["switched"] == []
    assert report["note"][1].startswith(f"failed before: claude/normal: {NEXT}")
    assert normal()["model"] == "claude-sonnet-5-6"
    route.apply_one("claude/normal")
    assert normal()["model"] == NEXT


def test_stuck_session_is_named_until_restarted(world, tmp_path, launch_env):
    list_models(world, NEXT)
    route.models(apply=True)
    sessions(world, tmp_path, launch_env, NEXT, rejected(NEXT))
    line = "stuck: session w1 (s1) needs a restart on claude-sonnet-5-6"
    result = subprocess.run(
        [sys.executable, str(SCRIPT), "models", "--json"],
        capture_output=True,
        text=True,
        check=False,
    )
    report = json.loads(result.stdout)
    assert report["stuck"] == [line]
    assert line in report["note"]
    assert line in (route.cache_dir() / "overlay.log").read_text()
    sessions(world, tmp_path, launch_env, "claude-sonnet-5-6", rejected(NEXT))
    assert route.models(apply=True)["stuck"] == []


def stuck_fleet(tmp_path, *rows, listing_only=False, **extra):
    """Fake nanduti listing s1, s2.. on NEXT, each with a rejected transcript."""
    manager = tmp_path / "bin" / "nanduti"
    listing = json.dumps(
        [
            {
                "id": i,
                "name": f"w{i[1:]}",
                "model": NEXT,
                "agent_session_id": i,
                **extra,
            }
            for i in rows
        ]
    )
    manager.write_text(
        '#!/bin/sh\nif [ "$1" = sessions ]; then\n'
        f"echo '{listing}'\n"
        'else printf "%s\\n" "$@"; fi\n'
    )
    project = tmp_path / "home/.claude/projects/p"
    project.mkdir(parents=True, exist_ok=True)
    for i in rows:
        (project / f"{i}.jsonl").write_text(json.dumps(rejected(NEXT)) + "\n")


def stuck(number):
    return f"stuck: session w{number} (s{number}) needs a restart on claude-sonnet-5-6"


def fell_back(world, tmp_path, *rows):
    list_models(world, NEXT)
    route.models(apply=True)
    stuck_fleet(tmp_path, *rows)
    assert route.settle()


def test_a_later_stuck_session_is_named_too(world, tmp_path, launch_env):
    fell_back(world, tmp_path, "s1")
    stuck_fleet(tmp_path, "s1", "s2")
    assert route.stuck_sessions() == [stuck(1), stuck(2)]


def test_a_retry_keeps_the_stuck_sessions(world, tmp_path, launch_env):
    fell_back(world, tmp_path, "s1")
    route.apply_one("claude/normal")
    assert route.stuck_sessions() == [stuck(1)]
    # Failing again names the old one with the new one.
    (tmp_path / "home/.claude/projects/p/s1.jsonl").unlink()
    stuck_fleet(tmp_path, "s2")
    (tmp_path / "bin/nanduti").write_text(
        (tmp_path / "bin/nanduti")
        .read_text()
        .replace(
            "echo '[",
            f'echo \'[{{"id": "s1", "model": "{NEXT}"}}, ',
        )
    )
    assert route.settle()
    assert route.stuck_sessions() == [stuck(1), stuck(2)]


def test_a_retry_that_runs_clears_the_stuck_line(world, tmp_path, launch_env):
    fell_back(world, tmp_path, "s1")
    route.apply_one("claude/normal")
    sessions(world, tmp_path, launch_env, NEXT, reply(NEXT))
    route.settle()
    assert route.stuck_sessions() == []


@pytest.mark.parametrize("left", [(), ("s1",)])
def test_no_line_once_no_session_is_left(world, tmp_path, launch_env, left):
    fell_back(world, tmp_path, "s1")
    stuck_fleet(tmp_path, *left, archived=True)
    assert route.stuck_sessions() == []


def test_the_line_stays_when_nanduti_does_not_answer(world, tmp_path, launch_env):
    fell_back(world, tmp_path, "s1")
    (tmp_path / "bin/nanduti").write_text("#!/bin/sh\nexit 1\n")
    assert route.stuck_sessions() == [stuck(1)]


@pytest.mark.parametrize(
    ("row", "state"),
    [
        (rejected(NEXT, "You've hit your 5-hour limit"), "pending"),
        (
            rejected(NEXT, "API Error: Can't reach the API server (ENOTFOUND)"),
            "pending",
        ),
        (rejected("claude-other-1-0"), "pending"),
        (rejected(NEXT, at="2000-01-01T00:00:00Z"), "pending"),
        (reply(NEXT), "confirmed"),
    ],
)
def test_other_outcomes_never_revert(world, tmp_path, launch_env, row, state):
    list_models(world, NEXT)
    route.models(apply=True)
    sessions(world, tmp_path, launch_env, NEXT, row)
    assert route.settle() == []
    assert overlay()["claude"]["tiers"]["normal"]["state"] == state


@pytest.mark.parametrize(
    "script",
    [
        "#!/bin/sh\necho 'agent-manager: daemon not reachable' >&2\nexit 1\n",
        None,
    ],
)
def test_failed_spawn_keeps_the_switch(world, tmp_path, launch_env, script):
    list_models(world, NEXT)
    route.models(apply=True)
    before = overlay()
    if script:
        (tmp_path / "bin" / "nanduti").write_text(script)
    else:
        (tmp_path / "bin" / "agent-manager").unlink()
    assert spawn(launch_env, "normal").returncode != 0
    assert spawn(launch_env, "normal", "--bogus").returncode == 2
    assert overlay() == before


def test_overlay_leaves_pins_and_role_checks(world, tmp_path, launch_env):
    list_models(world, NEXT)
    route.models(apply=True)
    sessions(world, tmp_path, launch_env, NEXT, rejected(NEXT))
    pinned = spawn(launch_env, "normal", "--model", "claude-sonnet-5-6")
    assert pinned.stdout.splitlines()[-4:] == [
        "--model",
        "claude-sonnet-5-6",
        "--effort",
        "medium",
    ]
    assert overlay()["claude"]["tiers"]["normal"]["state"] == "pending"
    assert spawn(launch_env, "normal", "--saved", "explorer").returncode == 2
    codex = spawn(launch_env, "normal", "--provider", "codex", "--saved", "reviewer")
    assert codex.returncode == 2
    off = spawn(launch_env, "normal", "--provider", "pi")
    assert "disabled" in off.stderr


def test_review_includes_models_once_a_week(world, tmp_path):
    list_models(world, NEXT)
    assert route.review(date(2026, 12, 28), tmp_path / "r") == 0
    assert route.review(date(2026, 12, 29), tmp_path / "r") == 10
    report = json.loads((tmp_path / "r/2026-W53.json").read_text())
    assert report["models"]["new"] == [
        f"new: claude/normal: {NEXT} (now claude-sonnet-5-6)"
    ]
    assert report["models"]["overlay"] == {}
