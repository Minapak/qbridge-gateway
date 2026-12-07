"""Measured threshold curves (Monte-Carlo snapshot) and crossing estimate.

``GET /qec/threshold-data`` is too expensive to compute per request on a
0.5 vCPU task, so it serves ``data/threshold_snapshot.json``, produced by
``scripts/qec_threshold_snapshot.py`` with this engine (MWPM, fixed seeds).
``tests/test_qec_engine_validation.py`` re-runs one snapshot point with its
recorded seed and requires the identical failure count.
"""

from __future__ import annotations

import json
import math
import os
from collections.abc import Sequence
from functools import lru_cache
from typing import Any

from .decoders import make_decoder
from .experiments import (
    MODEL_CIRCUIT_LEVEL,
    MODEL_CODE_CAPACITY,
    MODEL_PHENOMENOLOGICAL,
    build_experiment,
    derive_seed,
    run,
)

SNAPSHOT_PATH = os.path.join(
    os.path.dirname(__file__), "data", "threshold_snapshot.json"
)

SNAPSHOT_GRID = {
    ("surface", MODEL_CODE_CAPACITY): (0.04, 0.06, 0.08, 0.09, 0.10, 0.11, 0.12, 0.14),
    ("surface", MODEL_PHENOMENOLOGICAL): (
        0.01,
        0.015,
        0.02,
        0.025,
        0.03,
        0.035,
        0.04,
        0.05,
    ),
    ("surface", MODEL_CIRCUIT_LEVEL): (
        0.002,
        0.003,
        0.004,
        0.005,
        0.006,
        0.007,
        0.008,
        0.010,
    ),
    ("repetition", MODEL_CODE_CAPACITY): (0.1, 0.2, 0.3, 0.4, 0.45),
    ("repetition", MODEL_PHENOMENOLOGICAL): (0.02, 0.04, 0.06, 0.08, 0.1, 0.12),
    ("repetition", MODEL_CIRCUIT_LEVEL): (0.01, 0.02, 0.04, 0.06, 0.08, 0.10, 0.12),
}
SNAPSHOT_DISTANCES = (3, 5, 7)


def snapshot_point(
    code: str, model: str, d: int, p: float, shots: int, decoder: str = "mwpm"
) -> dict[str, Any]:
    rounds = 1 if model == MODEL_CODE_CAPACITY else d
    exp = build_experiment(code, d, model, p, rounds)
    seed = derive_seed("threshold-snapshot", code, model, d, p, shots, decoder)
    r = run(exp, make_decoder(decoder, exp.graph, distance=d), shots, seed)
    return {
        "code_distance": d,
        "physical_error_rate": p,
        "rounds": rounds,
        "shots": shots,
        "failures": r.failures,
        "logical_error_rate": r.logical_error_rate,
        "seed": seed,
    }


def crossing(
    points: Sequence[dict[str, Any]], d_small: int, d_large: int
) -> float | None:
    """p where the d_small and d_large curves cross (log-log interpolation)."""
    a = {
        pt["physical_error_rate"]: pt["logical_error_rate"]
        for pt in points
        if pt["code_distance"] == d_small
    }
    b = {
        pt["physical_error_rate"]: pt["logical_error_rate"]
        for pt in points
        if pt["code_distance"] == d_large
    }
    ps = sorted(set(a) & set(b))
    prev: tuple[float, float] | None = None
    for p in ps:
        if a[p] <= 0 or b[p] <= 0:
            prev = None
            continue
        diff = math.log(b[p]) - math.log(a[p])
        if prev is not None and prev[1] < 0 <= diff:
            p0, d0 = prev
            t = -d0 / (diff - d0)
            return math.exp(math.log(p0) + t * (math.log(p) - math.log(p0)))
        prev = (p, diff)
    return None


@lru_cache(maxsize=1)
def load_snapshot() -> dict[str, Any]:
    with open(SNAPSHOT_PATH, "r", encoding="utf-8") as fh:
        return json.load(fh)


def threshold_data(code: str, model: str, distances: Sequence[int]) -> dict[str, Any]:
    snap = load_snapshot()
    key = f"{code}/{model}"
    if key not in snap["curves"]:
        raise ValueError(f"no snapshot for {key}")
    entry = snap["curves"][key]
    pts: list[dict[str, Any]] = [
        pt for pt in entry["points"] if pt["code_distance"] in distances
    ]
    ds = sorted({pt["code_distance"] for pt in pts})
    est = crossing(pts, ds[0], ds[-1]) if len(ds) >= 2 else None
    return {
        "points": pts,
        "threshold_estimate": est,
        "decoder": snap["decoder"],
        "generated": snap["generated"],
        "engine_version": snap["engine_version"],
    }
