"""Memory experiments: build (graph, sampler) for a code × noise model, sample
errors, decode, and count logical failures.

Noise models (``p`` is the physical error rate):

* ``code_capacity`` — each data qubit suffers an X flip with probability p;
  one perfect round of Z-stabiliser measurement.
* ``phenomenological`` — ``rounds`` rounds; each round every data qubit
  flips with probability p and every Z-check outcome is misread with
  probability p; finally the data qubits are read out transversally, each
  read-out flipped with probability p.
* ``circuit_level`` — Stim's generated memory circuit
  (``surface_code:rotated_memory_z`` / ``repetition_code:memory``) with
  DEPOLARIZE1(p) on data before every round, DEPOLARIZE2(p) after every CNOT,
  X_ERROR(p) after reset and before measurement. Sampling uses Stim's
  detector sampler; the matching graph comes from Stim's detector error model.

The logical observable is always Z_L (memory-Z experiment, X-type errors).
"""

from __future__ import annotations

import hashlib
import math
import os
import time
from collections.abc import Callable
from dataclasses import dataclass, field
from typing import Any

import numpy as np

from .codes import (
    CODE_REPETITION,
    CODE_SURFACE,
    SUPPORTED_DISTANCES,
    CSSCode,
    build_code,
)
from .decoders import Decoder, DecoderUnavailable, make_decoder
from .graph import (
    DecodingGraph,
    code_capacity_graph,
    graph_from_dem,
    phenomenological_graph,
)

MODEL_CODE_CAPACITY = "code_capacity"
MODEL_PHENOMENOLOGICAL = "phenomenological"
MODEL_CIRCUIT_LEVEL = "circuit_level"
SUPPORTED_MODELS = (MODEL_CODE_CAPACITY, MODEL_PHENOMENOLOGICAL, MODEL_CIRCUIT_LEVEL)

# Work cap for a 0.5 vCPU / 1 GB task: shots × detectors × decoder factor.
# Factors are measured costs relative to PyMatching (see report / bench).
DECODER_COST = {"mwpm": 1.0, "lookup": 1.0, "union_find": 20.0}
DEFAULT_MAX_WORK = 15_000_000
MIN_SHOTS = 100


def max_work() -> int:
    try:
        return max(10_000, int(os.environ.get("QEC_MAX_WORK", DEFAULT_MAX_WORK)))
    except ValueError:
        return DEFAULT_MAX_WORK


def derive_seed(*parts: Any) -> int:
    digest = hashlib.sha256("|".join(str(p) for p in parts).encode()).digest()
    return int.from_bytes(digest[:8], "big") & ((1 << 63) - 1)


@dataclass
class Experiment:
    code_type: str
    distance: int
    model: str
    p: float
    rounds: int
    graph: DecodingGraph
    code: CSSCode
    sampler: Callable[[int, int], tuple[np.ndarray, np.ndarray]]
    circuit: Any = None
    layers: int = 1  # detector layers (rounds incl. final)
    detectors_per_layer: int = 0

    @property
    def num_detectors(self) -> int:
        return self.graph.num_detectors


def stim_memory_circuit(
    code_type: str,
    d: int,
    rounds: int,
    *,
    data_p: float = 0.0,
    clifford_p: float = 0.0,
    measure_p: float = 0.0,
    reset_p: float = 0.0,
):
    import stim

    task = (
        "surface_code:rotated_memory_z"
        if code_type == CODE_SURFACE
        else "repetition_code:memory"
    )
    return stim.Circuit.generated(
        task,
        distance=d,
        rounds=rounds,
        before_round_data_depolarization=data_p,
        after_clifford_depolarization=clifford_p,
        before_measure_flip_probability=measure_p,
        after_reset_flip_probability=reset_p,
    )


def _validate(code_type: str, d: int, model: str, p: float, rounds: int) -> None:
    if code_type not in SUPPORTED_DISTANCES:
        raise DecoderUnavailable(f"unsupported code_type {code_type!r}")
    if d not in SUPPORTED_DISTANCES[code_type]:
        raise DecoderUnavailable(
            f"d={d} not supported for {code_type}; supported: {SUPPORTED_DISTANCES[code_type]}"
        )
    if model not in SUPPORTED_MODELS:
        raise DecoderUnavailable(
            f"unsupported noise model {model!r}; supported: {SUPPORTED_MODELS}"
        )
    if not (0.0 < p < 0.5):
        raise DecoderUnavailable("physical error rate must be in (0, 0.5)")
    if rounds < 1:
        raise DecoderUnavailable("rounds must be >= 1")


def build_experiment(
    code_type: str, d: int, model: str, p: float, rounds: int = 1
) -> Experiment:
    _validate(code_type, d, model, p, rounds)
    code = build_code(code_type, d)
    hz, lz = code.hz, code.lz
    ns, n = hz.shape

    if model == MODEL_CODE_CAPACITY:
        graph = code_capacity_graph(hz, lz, p)

        def sample_code_capacity(shots: int, seed: int):
            rng = np.random.default_rng(seed)
            err = (rng.random((shots, n)) < p).astype(np.uint8)
            dets = (err @ hz.T) % 2
            obs = (err @ lz.reshape(-1, 1)) % 2
            return dets.astype(np.uint8), obs.astype(np.uint8)

        return Experiment(
            code_type,
            d,
            model,
            p,
            1,
            graph,
            code,
            sample_code_capacity,
            layers=1,
            detectors_per_layer=ns,
        )

    if model == MODEL_PHENOMENOLOGICAL:
        T = rounds
        graph = phenomenological_graph(hz, lz, p, p, T)

        def sample_phenomenological(shots: int, seed: int):
            rng = np.random.default_rng(seed)
            data = np.zeros((shots, n), dtype=np.uint8)
            prev = np.zeros((shots, ns), dtype=np.uint8)
            dets = np.zeros((shots, ns * (T + 1)), dtype=np.uint8)
            for t in range(T):
                data ^= (rng.random((shots, n)) < p).astype(np.uint8)
                meas = ((data @ hz.T) % 2).astype(np.uint8)
                meas ^= (rng.random((shots, ns)) < p).astype(np.uint8)
                dets[:, t * ns : (t + 1) * ns] = meas ^ prev
                prev = meas
            readout = data ^ (rng.random((shots, n)) < p).astype(np.uint8)
            final = ((readout @ hz.T) % 2).astype(np.uint8)
            dets[:, T * ns :] = final ^ prev
            obs = ((readout @ lz.reshape(-1, 1)) % 2).astype(np.uint8)
            return dets, obs

        return Experiment(
            code_type,
            d,
            model,
            p,
            T,
            graph,
            code,
            sample_phenomenological,
            layers=T + 1,
            detectors_per_layer=ns,
        )

    # circuit-level via Stim
    circuit = stim_memory_circuit(
        code_type, d, rounds, data_p=p, clifford_p=p, measure_p=p, reset_p=p
    )
    dem = circuit.detector_error_model(decompose_errors=True)
    graph = graph_from_dem(dem)

    def sample_circuit_level(shots: int, seed: int):
        s = circuit.compile_detector_sampler(seed=seed)
        dets, obs = s.sample(shots, separate_observables=True)
        return dets.astype(np.uint8), obs.astype(np.uint8)

    return Experiment(
        code_type,
        d,
        model,
        p,
        rounds,
        graph,
        code,
        sample_circuit_level,
        circuit=circuit,
        layers=rounds + 1,
        detectors_per_layer=ns,
    )


@dataclass
class RunResult:
    shots: int
    failures: int
    decode_ms: float
    dets: np.ndarray | None = field(repr=False, default=None)
    obs: np.ndarray | None = field(repr=False, default=None)
    pred: np.ndarray | None = field(repr=False, default=None)

    @property
    def logical_error_rate(self) -> float:
        return self.failures / self.shots if self.shots else 0.0


def run(
    exp: Experiment, decoder: Decoder, shots: int, seed: int, keep: bool = False
) -> RunResult:
    dets, obs = exp.sampler(shots, seed)
    t0 = time.perf_counter()
    pred = decoder.decode_batch(dets)
    decode_ms = (time.perf_counter() - t0) * 1000.0
    fail = np.any(pred != obs, axis=1)
    return RunResult(
        shots,
        int(fail.sum()),
        decode_ms,
        dets if keep else None,
        obs if keep else None,
        pred if keep else None,
    )


def wilson_interval(k: int, n: int, z: float = 1.96) -> tuple[float, float]:
    if n == 0:
        return 0.0, 1.0
    ph = k / n
    den = 1 + z * z / n
    centre = (ph + z * z / (2 * n)) / den
    half = z * math.sqrt(ph * (1 - ph) / n + z * z / (4 * n * n)) / den
    return max(0.0, centre - half), min(1.0, centre + half)


def capped_shots(
    requested: int, num_detectors: int, decoder: str, share: float = 1.0
) -> int:
    cost = max(1, num_detectors) * DECODER_COST.get(decoder, 1.0)
    allowed = int(max_work() * share // cost)
    return max(MIN_SHOTS, min(int(requested), allowed))


CURVE_P = {
    (CODE_SURFACE, MODEL_CODE_CAPACITY): (0.02, 0.05, 0.08, 0.11, 0.15),
    (CODE_SURFACE, MODEL_PHENOMENOLOGICAL): (0.005, 0.01, 0.02, 0.03, 0.05),
    (CODE_SURFACE, MODEL_CIRCUIT_LEVEL): (0.001, 0.002, 0.004, 0.007, 0.01),
    (CODE_REPETITION, MODEL_CODE_CAPACITY): (0.02, 0.05, 0.1, 0.2, 0.3),
    (CODE_REPETITION, MODEL_PHENOMENOLOGICAL): (0.01, 0.03, 0.05, 0.08, 0.12),
    (CODE_REPETITION, MODEL_CIRCUIT_LEVEL): (0.002, 0.005, 0.01, 0.02, 0.04),
}


def syndrome_history(
    exp: Experiment, dets_row: np.ndarray, max_layers: int = 20
) -> list[dict[str, Any]]:
    """Detection events of one sampled shot, one grid per measurement layer.

    For code-capacity / phenomenological graphs detector (t, s) is index
    t*ns + s. For circuit-level graphs Stim's detector coordinates are used:
    the surface-code ancilla at (x, y) maps to grid cell (y/2, d - x/2) — Stim's
    layout mirrored left-right, which is exactly the (d+1)×(d+1) plaquette grid
    of ``codes.rotated_surface_code`` (checked in the tests) — and the
    repetition-code ancilla at x maps to cell (0, (x-1)/2).
    """
    code = exp.code
    rows, cols = code.grid_shape
    out: list[dict[str, Any]] = []
    if exp.model != MODEL_CIRCUIT_LEVEL:
        ns = exp.detectors_per_layer
        for t in range(min(exp.layers, max_layers)):
            layer = dets_row[t * ns : (t + 1) * ns]
            grid = code.syndrome_to_grid(layer)
            fired = [code.z_check_coords[i] for i in np.flatnonzero(layer)]
            out.append(
                {
                    "cycle": t,
                    "syndrome_values": grid,
                    "detected_errors": [
                        f"Z-check at plaquette {c} fired in layer {t}" for c in fired
                    ],
                }
            )
        return out
    coords = exp.graph.detector_coords or []
    grids: dict[int, list[list[int]]] = {}
    notes: dict[int, list[str]] = {}
    for i in np.flatnonzero(dets_row):
        c = coords[i] if i < len(coords) else ()
        if not c:
            continue
        if exp.code_type == CODE_SURFACE:
            x, y, t = c[0], c[1], int(c[2])
            r, cc = round(y / 2), exp.distance - round(x / 2)
        else:
            x, t = c[0], int(c[1])
            r, cc = 0, round((x - 1) / 2)
        if t >= max_layers or not (0 <= r < rows and 0 <= cc < cols):
            continue
        grids.setdefault(t, [[0] * cols for _ in range(rows)])[r][cc] = 1
        notes.setdefault(t, []).append(f"detector {int(i)} at {tuple(c)} fired")
    for t in range(min(exp.layers, max_layers)):
        out.append(
            {
                "cycle": t,
                "syndrome_values": grids.get(t, [[0] * cols for _ in range(rows)]),
                "detected_errors": notes.get(t, []),
            }
        )
    return out


def simulate(
    code_type: str,
    d: int,
    model: str,
    p: float,
    rounds: int,
    decoder_name: str,
    shots: int,
    seed: int | None = None,
    include_curve: bool = True,
) -> dict[str, Any]:
    """Run a full memory experiment and return a JSON-ready dict."""
    t_start = time.perf_counter()
    if model == MODEL_CODE_CAPACITY:
        rounds = 1
    exp = build_experiment(code_type, d, model, p, rounds)
    decoder = make_decoder(decoder_name, exp.graph, distance=d)
    if seed is None:
        seed = derive_seed("qec", code_type, d, model, p, rounds, decoder_name, shots)
    shots_run = capped_shots(shots, exp.num_detectors, decoder_name, share=1.0)
    res = run(exp, decoder, shots_run, seed, keep=True)

    # a shot with at least one detection event, for the syndrome view
    assert res.dets is not None
    nz = np.flatnonzero(res.dets.any(axis=1))
    shown = res.dets[int(nz[0])] if len(nz) else res.dets[0]
    history = syndrome_history(exp, shown)

    curve = []
    curve_shots = 0
    if include_curve:
        pts = CURVE_P[(code_type, model)]
        for i, pc in enumerate(pts):
            exp_c = build_experiment(code_type, d, model, pc, rounds)
            dec_c = make_decoder(decoder_name, exp_c.graph, distance=d)
            n_c = capped_shots(
                max(MIN_SHOTS, shots_run // 2),
                exp_c.num_detectors,
                decoder_name,
                share=1.0 / len(pts),
            )
            r_c = run(exp_c, dec_c, n_c, derive_seed(seed, "curve", i))
            curve.append(
                {
                    "physical_error_rate": pc,
                    "logical_error_rate": r_c.logical_error_rate,
                    "code_distance": d,
                    "shots": n_c,
                    "failures": r_c.failures,
                }
            )
            curve_shots += n_c

    lo, hi = wilson_interval(res.failures, res.shots)
    return {
        "code_type": code_type,
        "decoder_type": decoder_name,
        "code_distance": d,
        "noise_model": model,
        "num_cycles": rounds,
        "logical_error_rate": res.logical_error_rate,
        "logical_error_rate_ci95": [lo, hi],
        "physical_error_rate": p,
        "success_count": res.shots - res.failures,
        "failure_count": res.failures,
        "total_shots": res.shots,
        "shots_requested": int(shots),
        "work_capped": res.shots < int(shots),
        "avg_decoding_time_ms": res.decode_ms / max(res.shots, 1),
        "syndrome_history": history,
        "error_rate_curve": curve,
        "curve_shots": curve_shots,
        "execution_time_ms": (time.perf_counter() - t_start) * 1000.0,
        "seed": int(seed),
        "num_detectors": exp.num_detectors,
        "num_graph_edges": len(exp.graph.edges),
        "decoder": decoder.implementation,
    }
