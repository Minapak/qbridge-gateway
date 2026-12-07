"""Decode one syndrome grid (``/qec/decode-syndrome``).

The grid layout is the code's plaquette grid (``CSSCode.grid_shape``):
rotated surface code distance d → (d+1)×(d+1), cell (r+1, c+1) holds the
stabiliser whose top-left corner is (r, c); repetition code → 1×(d-1).
Z-check cells are decoded into X corrections, X-check cells into Z
corrections, each sector on its own code-capacity matching graph.

``confidence`` is the exact posterior probability, under independent
bit/phase flips with rate p, that the returned correction is in the right
logical class: P(C·S) / (P(C·S) + P(C·L·S)) summed over the stabiliser group
S. It is computed by enumeration when the group has at most 2^14 elements
(d ≤ 5) and is ``None`` otherwise.
"""

from __future__ import annotations

import time
from typing import Any

import numpy as np

from .codes import CSSCode, code_for_grid
from .decoders import make_decoder
from .graph import code_capacity_graph

MAX_POSTERIOR_GENERATORS = 14


def _gf2_rowspace(h: np.ndarray) -> np.ndarray:
    """Independent rows of h over GF(2)."""
    m = (h.copy() % 2).astype(np.uint8)
    r = 0
    for c in range(m.shape[1]):
        piv = None
        for i in range(r, m.shape[0]):
            if m[i, c]:
                piv = i
                break
        if piv is None:
            continue
        m[[r, piv]] = m[[piv, r]]
        for i in range(m.shape[0]):
            if i != r and m[i, c]:
                m[i] ^= m[r]
        r += 1
        if r == m.shape[0]:
            break
    return m[:r]


def class_posterior(
    correction: np.ndarray, stabilisers: np.ndarray, logical: np.ndarray, p: float
) -> float | None:
    """P(correction's logical class | syndrome) for i.i.d. flips at rate p."""
    gens = _gf2_rowspace(stabilisers) if stabilisers.shape[0] else stabilisers
    k = gens.shape[0]
    if k > MAX_POSTERIOR_GENERATORS:
        return None
    n = correction.shape[0]
    if k:
        coeffs = ((np.arange(1 << k)[:, None] >> np.arange(k)) & 1).astype(np.uint8)
        group = (coeffs @ gens) % 2
    else:
        group = np.zeros((1, n), dtype=np.uint8)
    lr = np.log(p) - np.log1p(-p)

    def class_logw(base: np.ndarray) -> float:
        errs = (group ^ base) % 2
        w = errs.sum(axis=1).astype(float)
        a = w * lr
        mx = a.max()
        return float(mx + np.log(np.exp(a - mx).sum()))

    same = class_logw(correction)
    other = class_logw(correction ^ logical)
    mx = max(same, other)
    return float(np.exp(same - mx) / (np.exp(same - mx) + np.exp(other - mx)))


def decode_grid(
    code_type: str, grid: list[list[int]], decoder_name: str, p: float = 0.01
) -> dict[str, Any]:
    t0 = time.perf_counter()
    code: CSSCode = code_for_grid(code_type, grid)
    z_syn, x_syn = code.grid_to_syndrome(grid)
    corrections: list[dict[str, Any]] = []
    flips: dict[str, bool] = {}
    implementation = ""
    conf_parts: list[float | None] = []

    sectors = [("X", code.hz, code.lz, code.hx, code.lx, z_syn, "Z_L")]
    if code.hx.shape[0]:
        sectors.append(("Z", code.hx, code.lx, code.hz, code.lz, x_syn, "X_L"))
    for err_type, h, logical_obs, stab, logical_op, syn, obs_name in sectors:
        graph = code_capacity_graph(h, logical_obs, p)
        dec = make_decoder(decoder_name, graph, distance=code.distance)
        implementation = dec.implementation
        edge_ids = dec.decode_to_edges(syn)
        corr = np.zeros(code.num_qubits, dtype=np.uint8)
        for i in edge_ids:
            qubit = graph.edges[i].qubit
            if qubit is None:
                raise RuntimeError("code-capacity edge without a data qubit")
            corr[qubit] ^= 1
        if np.any((h @ corr) % 2 != syn):
            raise RuntimeError(
                "decoder returned a correction that does not match the syndrome"
            )
        for q in np.flatnonzero(corr):
            corrections.append(
                {"qubit_index": int(q), "error_type": err_type, "cycle": 0}
            )
        flips[obs_name] = bool(int(corr @ logical_obs) % 2)
        conf_parts.append(
            class_posterior(corr, stab, logical_op, p) if syn.any() else 1.0
        )

    confidence: float | None
    if any(c is None for c in conf_parts):
        confidence = None
    else:
        confidence = float(np.prod([c for c in conf_parts if c is not None]))
    return {
        "code_type": code.name,
        "code_distance": code.distance,
        "corrections": corrections,
        "predicted_logical_flips": flips,
        "logical_error": any(flips.values()),
        "confidence": confidence,
        "decoding_time_ms": (time.perf_counter() - t0) * 1000.0,
        "decoder": implementation,
        "syndrome_weight": int(z_syn.sum() + x_syn.sum()),
    }
