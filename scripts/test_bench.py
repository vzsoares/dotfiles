"""Tests for scripts/bench.py."""

from __future__ import annotations

import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).parent))
import bench


def test_measure_reports_cpu_and_rss_of_the_child() -> None:
    spin = [sys.executable, "-c", "sum(range(2_000_000))"]
    samples = bench.measure(spin, runs=3, warmup=1)
    assert len(samples) == 3
    s = bench.summarize(samples)
    assert s["cpu_ms_p50"] > 5
    assert s["wall_ms_p50"] >= s["cpu_ms_p50"] * 0.5
    assert 1 < s["rss_mb_p50"] < 2000


def test_prepare_runs_before_every_run_including_warmup() -> None:
    calls: list[int] = []
    bench.measure(["true"], runs=2, warmup=3, prepare=lambda: calls.append(1))
    assert len(calls) == 5


def test_percentiles() -> None:
    assert bench.pct([1, 2, 3, 4, 100], 0.95) == 100
    assert bench.pct([5], 0.5) == 5


def test_cpu_per_hour_model() -> None:
    # 7 sessions * 3600 ticks of 1 ms plus 482 hooks of 1 ms
    assert bench.cpu_per_hour(1, 1, 1) == pytest.approx((7 * 3600 + 482) / 1000)


def test_clawd_needs_a_binary(tmp_path: Path) -> None:
    assert bench.main(["clawd", "--bin", str(tmp_path / "missing")]) == 1
