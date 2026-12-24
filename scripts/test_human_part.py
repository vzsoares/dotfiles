"""The weekly count in human-part.md, run as written on a made-up inbox."""

import json
import os
import shutil
import subprocess
from pathlib import Path

import pytest

DOC = Path(__file__).resolve().parents[1] / ".claude/skills/zen-flow/human-part.md"
ASKS = [
    {
        "status": "answered",
        "kind": "",
        "question": "Check the demo page: all right?",
        "answer_option": "c",
        "answer_text": "",
        "created_at": "2026-12-21T10:00:00+00:00",
        "answered_at": "2026-12-21T10:30:00+00:00",
    },
    {
        "status": "open",
        "kind": "manual",
        "question": "Press the demo button",
        "answer_option": "",
        "answer_text": "",
        "created_at": "2026-12-22T10:00:00+00:00",
        "answered_at": "",
    },
]


@pytest.mark.parametrize("shell", ["bash", "zsh"])
def test_the_weekly_block_counts_open_and_answered_asks(tmp_path, shell):
    if not shutil.which(shell) or not shutil.which("jq"):
        pytest.skip(f"{shell} or jq not installed")
    section = DOC.read_text().split("## The weekly count", 1)[1]
    block = section.split("```zsh\n", 1)[1].split("\n```", 1)[0]
    (tmp_path / "asks.json").write_text(json.dumps(ASKS))
    stub = tmp_path / "zen-inbox"
    stub.write_text(f'#!/bin/sh\ncat "{tmp_path}/asks.json"\n')
    stub.chmod(0o755)
    env = {**os.environ, "PATH": f"{tmp_path}:{os.environ['PATH']}"}
    done = subprocess.run(
        [shell, "-c", block], env=env, capture_output=True, text=True, check=False
    )
    assert done.returncode == 0, done.stderr
    # week, asked, done, skip, later, won't, blocked, words, open, minutes
    assert done.stdout.split() == [
        "2026-W52",
        "2",
        "0",
        "0",
        "1",
        "0",
        "0",
        "0",
        "1",
        "30",
    ]
