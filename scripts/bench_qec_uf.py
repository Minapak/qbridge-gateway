#!/usr/bin/env python3
"""Benchmark for the Union-Find decoder core (``qec_engine.decoders``).

Workloads = what ``POST /api/v1/qec/simulate`` decodes with ``decoder_type =
union_find``: memory experiments on the rotated surface code, sampled with a
fixed seed so two checkouts decode exactly the same syndromes.

    python scripts/bench_qec_uf.py [--runs 7] [--shots 4000] [--backend python|rust]

Three sections, each with the median and minimum over ``--runs`` runs and a
SHA-256 of the output, so "same output" can be compared between checkouts:

1. ``decoder.decode_batch`` on a fixed batch: time per distinct syndrome; the
   hash covers every correction (edge list per distinct syndrome, in order)
   and every predicted observable.
2. ``build_experiment`` for circuit-level noise (Stim detector error model →
   decoding graph); the hash covers every edge (ends, probability as float
   hex, observables).
3. ``simulate`` end to end (the main point plus the 5-point curve); the hash
   covers the whole result except the two wall-clock fields.

``--backend rust`` needs the ``sq_qplane`` extension.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import statistics
import sys
import time

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))

try:  # bridge-service layout
    from app import qec_engine as q
except ImportError:  # qbridge-gateway layout
    from gateway_agent import qec_engine as q

import numpy as np  # noqa: E402

WORKLOADS = [
    ("surface d=5 code_capacity p=0.06", "surface", 5, "code_capacity", 0.06, 1),
    ("surface d=7 code_capacity p=0.06", "surface", 7, "code_capacity", 0.06, 1),
    ("surface d=5 phenomenological p=0.02 r=5", "surface", 5, "phenomenological", 0.02, 5),
    ("surface d=7 phenomenological p=0.02 r=7", "surface", 7, "phenomenological", 0.02, 7),
    ("surface d=5 circuit_level p=0.004 r=5", "surface", 5, "circuit_level", 0.004, 5),
]

BUILDS = [
    ("surface d=5 circuit_level r=5", "surface", 5, "circuit_level", 0.004, 5),
    ("surface d=7 circuit_level r=7", "surface", 7, "circuit_level", 0.004, 7),
]

SIMULATIONS = [
    ("surface d=5 code_capacity", "surface", 5, "code_capacity", 0.06, 1, 10000),
    ("surface d=7 phenomenological r=7", "surface", 7, "phenomenological", 0.02, 7, 10000),
    ("surface d=7 circuit_level r=7", "surface", 7, "circuit_level", 0.004, 7, 10000),
]


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--runs", type=int, default=7)
    ap.add_argument("--shots", type=int, default=4000)
    ap.add_argument("--backend", default="python", choices=["python", "rust"])
    args = ap.parse_args()
    os.environ["QBRIDGE_UF_BACKEND"] = args.backend
    print(f"machine: {platform.machine()} {platform.system()} {platform.release()}, python {platform.python_version()}, "
          f"numpy {np.__version__}, engine {q.ENGINE_VERSION}, backend {args.backend}, runs={args.runs}, shots={args.shots}")
    total_median = 0.0
    for label, code, d, model, p, rounds in WORKLOADS:
        exp = q.build_experiment(code, d, model, p, rounds)
        dec = q.make_decoder("union_find", exp.graph, distance=d)
        dets, _obs = exp.sampler(args.shots, q.derive_seed("bench", label))
        uniq = np.unique(dets, axis=0)
        times = []
        pred = None
        for _ in range(args.runs):
            t0 = time.perf_counter()
            pred = dec.decode_batch(dets)
            times.append((time.perf_counter() - t0) * 1000.0)
        h = hashlib.sha256()
        for row in uniq:
            h.update(repr(dec.decode_to_edges(row)).encode())
        h.update(np.ascontiguousarray(pred).tobytes())
        med = statistics.median(times)
        total_median += med
        print(f"{label:42s} detectors {exp.num_detectors:4d} edges {len(exp.graph.edges):5d} distinct {len(uniq):5d}  "
              f"median {med:9.2f} ms  min {min(times):9.2f} ms  {1000.0 * med / max(len(uniq), 1):8.1f} us/syndrome  "
              f"sha256 {h.hexdigest()[:16]}")
    print(f"decode_batch, sum of medians: {total_median:.2f} ms")

    for label, code, d, model, p, rounds in BUILDS:
        times = []
        exp = None
        for _ in range(args.runs):
            t0 = time.perf_counter()
            exp = q.build_experiment(code, d, model, p, rounds)
            times.append((time.perf_counter() - t0) * 1000.0)
        h = hashlib.sha256()
        for e in exp.graph.edges:
            h.update(repr((e.u, e.v, float(e.prob).hex(), e.observables, e.qubit, e.layer, e.kind)).encode())
        print(f"build {label:36s} detectors {exp.num_detectors:4d} edges {len(exp.graph.edges):5d}                 "
              f"median {statistics.median(times):9.2f} ms  min {min(times):9.2f} ms                        "
              f"sha256 {h.hexdigest()[:16]}")

    for label, code, d, model, p, rounds, shots in SIMULATIONS:
        times = []
        out = None
        for _ in range(args.runs):
            t0 = time.perf_counter()
            out = q.simulate(code, d, model, p, rounds, "union_find", shots, seed=20261222)
            times.append((time.perf_counter() - t0) * 1000.0)
        stable = {k: v for k, v in out.items() if k not in ("avg_decoding_time_ms", "execution_time_ms")}
        h = hashlib.sha256(json.dumps(stable, sort_keys=True, default=str).encode())
        print(f"simulate {label:33s} shots {out['total_shots']:6d} + curve {out['curve_shots']:6d}             "
              f"median {statistics.median(times):9.2f} ms  min {min(times):9.2f} ms                        "
              f"sha256 {h.hexdigest()[:16]}")


if __name__ == "__main__":
    main()
