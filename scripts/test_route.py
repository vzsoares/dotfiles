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
