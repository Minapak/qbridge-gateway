"""Decoding graphs.

A ``DecodingGraph`` is the matching graph every decoder in this package
works on: nodes are detectors, each edge is one independent fault mechanism
that flips one detector (boundary edge, ``v == BOUNDARY``) or two detectors.
Each edge records which logical observables it flips and, when it comes from
a data-qubit fault, which qubit it is (for the correction list returned by
``decode-syndrome``).

Three constructors cover the three noise models:

* ``code_capacity_graph`` — one round of perfect stabiliser measurement.
* ``phenomenological_graph`` — ``rounds`` noisy measurement rounds plus a
  final noisy transversal read-out; space edges per layer and time edges for
  measurement errors.
* ``graph_from_dem`` — any Stim ``DetectorErrorModel`` (circuit-level noise),
  using Stim's own graph-like decomposition of hyper-edges.
"""

from __future__ import annotations

import math
from collections.abc import Sequence
from dataclasses import dataclass

import numpy as np

BOUNDARY = -1


@dataclass(frozen=True)
class Edge:
    u: int
    v: int  # BOUNDARY for a boundary edge
    prob: float
    observables: tuple[int, ...]
    qubit: int | None = None  # data qubit for space edges
    layer: int | None = None  # measurement round (1-based) for space edges
    kind: str = "space"  # space | time | readout | dem

    @property
    def weight(self) -> float:
        p = min(max(self.prob, 1e-15), 0.5 - 1e-12)
        return math.log((1.0 - p) / p)


class DecodingGraph:
    def __init__(
        self,
        num_detectors: int,
        num_observables: int,
        edges: Sequence[Edge],
        detector_coords: list[tuple[float, ...]] | None = None,
        description: str = "",
    ):
        self.num_detectors = int(num_detectors)
        self.num_observables = int(num_observables)
        self.edges: list[Edge] = list(edges)
        self.detector_coords = detector_coords
        self.description = description
        for e in self.edges:
            if not (0 <= e.u < self.num_detectors):
                raise ValueError(f"edge endpoint {e.u} out of range")
            if e.v != BOUNDARY and not (0 <= e.v < self.num_detectors):
                raise ValueError(f"edge endpoint {e.v} out of range")
        self._obs_matrix = np.zeros(
            (len(self.edges), max(self.num_observables, 1)), dtype=np.uint8
        )
        for i, e in enumerate(self.edges):
            for o in e.observables:
                self._obs_matrix[i, o] = 1

    def observables_of(self, edge_ids: Sequence[int]) -> np.ndarray:
        out = np.zeros(self.num_observables, dtype=np.uint8)
        for i in edge_ids:
            out ^= self._obs_matrix[i, : self.num_observables]
        return out

    def syndrome_of(self, edge_ids: Sequence[int]) -> np.ndarray:
        s = np.zeros(self.num_detectors, dtype=np.uint8)
        for i in edge_ids:
            e = self.edges[i]
            s[e.u] ^= 1
            if e.v != BOUNDARY:
                s[e.v] ^= 1
        return s

    def edge_lengths(self) -> list[int]:
        """Integer growth lengths for Union-Find.

        Uniform-probability graphs (code-capacity, phenomenological) get length
        2 everywhere: the textbook unweighted UF with half-edge growth steps.
        Non-uniform graphs (circuit-level) get lengths proportional to the edge
        weight log((1-p)/p), with the cheapest edge at length 4 and a cap of 32.
        The resolution matters: with the cheapest edge at length 2 the rounding
        made d=3 circuit-level UF miss 5 of 78 single faults; at 4 it corrects
        all of them (tests/test_qec_engine_validation.py).
        """
        ws = [e.weight for e in self.edges]
        if not ws:
            return []
        wmin, wmax = min(ws), max(ws)
        if wmin <= 0 or wmax - wmin <= 1e-9 * max(1.0, wmax):
            return [2] * len(ws)
        return [max(2, min(32, round(4.0 * w / wmin))) for w in ws]


def _merge_parallel(raw: list[Edge]) -> list[Edge]:
    """Merge independent mechanisms on the same detector pair.

    Same observables → probabilities combine as an XOR of independent events.
    Different observables on the same pair → keep the more likely mechanism
    (the same rule PyMatching applies).
    """
    return _merge_records(
        (e.u, e.v, e.prob, e.observables, e.qubit, e.layer, e.kind) for e in raw
    )


def _merge_records(records) -> list[Edge]:
    """``_merge_parallel`` on plain ``(u, v, prob, observables, qubit, layer,
    kind)`` tuples: the running value of each detector pair is kept in a list
    and one ``Edge`` is built per pair at the end (a Stim DEM of a d=7, 7-round
    memory circuit has about 12,000 components for 1,558 edges). The merge
    rule and the order of the floating-point updates are unchanged."""
    by_key: dict[tuple[int, int], list] = {}
    for u, v, prob, observables, qubit, layer, kind in records:
        a, b = (u, v) if v == BOUNDARY or u < v else (v, u)
        if b == BOUNDARY and a == BOUNDARY:
            continue
        key = (a, b)
        old = by_key.get(key)
        if old is None:
            by_key[key] = [prob, observables, qubit, layer, kind]
        elif old[1] == observables:
            old[0] = old[0] * (1 - prob) + prob * (1 - old[0])
        elif prob > old[0]:
            by_key[key] = [prob, observables, qubit, layer, kind]
    return [
        Edge(a, b, prob, observables, qubit, layer, kind)
        for (a, b), (prob, observables, qubit, layer, kind) in by_key.items()
    ]


def _space_edges(
    h: np.ndarray,
    logical: np.ndarray,
    p: float,
    offset: int,
    layer: int | None,
    kind: str,
) -> list[Edge]:
    edges = []
    for q in range(h.shape[1]):
        checks = np.flatnonzero(h[:, q])
        obs = (0,) if logical[q] else ()
        if len(checks) == 1:
            edges.append(
                Edge(offset + int(checks[0]), BOUNDARY, p, obs, q, layer, kind)
            )
        elif len(checks) == 2:
            edges.append(
                Edge(
                    offset + int(checks[0]),
                    offset + int(checks[1]),
                    p,
                    obs,
                    q,
                    layer,
                    kind,
                )
            )
        elif len(checks) == 0:
            continue
        else:
            raise ValueError(
                "qubit in more than two checks of one type: not graph-like"
            )
    return edges


def code_capacity_graph(h: np.ndarray, logical: np.ndarray, p: float) -> DecodingGraph:
    """X errors (rate p) on data qubits, one perfect round of Z checks."""
    edges = _merge_parallel(_space_edges(h, logical, p, 0, 1, "space"))
    return DecodingGraph(h.shape[0], 1, edges, description="code-capacity")


def phenomenological_graph(
    h: np.ndarray, logical: np.ndarray, p: float, q: float, rounds: int
) -> DecodingGraph:
    """``rounds`` noisy rounds + a final noisy transversal read-out.

    Layer t (1..rounds+1) holds detectors D_t = S_t xor S_{t-1}. A data flip in
    round t lights layer t only; a measurement flip of check s in round t
    lights (t, s) and (t+1, s); a read-out flip of qubit j lights layer
    rounds+1 like a data flip and is also part of the measured observable.
    """
    ns = h.shape[0]
    edges: list[Edge] = []
    for t in range(1, rounds + 1):
        edges += _space_edges(h, logical, p, (t - 1) * ns, t, "space")
    edges += _space_edges(h, logical, q, rounds * ns, rounds + 1, "readout")
    for t in range(1, rounds + 1):
        for s in range(ns):
            edges.append(Edge((t - 1) * ns + s, t * ns + s, q, (), None, t, "time"))
    return DecodingGraph(
        ns * (rounds + 1),
        1,
        _merge_parallel(edges),
        description=f"phenomenological rounds={rounds}",
    )


def graph_from_dem(dem) -> DecodingGraph:
    """Build the matching graph of a Stim DetectorErrorModel.

    The DEM must come from ``circuit.detector_error_model(decompose_errors=True)``
    so every error is a ``^``-separated list of graph-like components (one or
    two detectors each). Each component becomes an edge with the mechanism's
    probability; components that flip only observables are undetectable and
    therefore not part of the graph.
    """
    raw: list[tuple] = []
    for inst in dem.flattened():
        if inst.type != "error":
            continue
        p = float(inst.args_copy()[0])
        if p <= 0:
            continue
        components: list[tuple[list[int], list[int]]] = [([], [])]
        for t in inst.targets_copy():
            if t.is_separator():
                components.append(([], []))
            elif t.is_relative_detector_id():
                components[-1][0].append(t.val)
            elif t.is_logical_observable_id():
                components[-1][1].append(t.val)
        for dets, obs_list in components:
            if not dets:
                continue  # flips only observables: undetectable, not an edge
            if len(dets) > 2:
                raise ValueError(
                    "DEM component with more than two detectors (not decomposed)"
                )
            obs = tuple(sorted({o for o in obs_list if obs_list.count(o) % 2 == 1}))
            v = dets[1] if len(dets) == 2 else BOUNDARY
            raw.append((dets[0], v, p, obs, None, None, "dem"))
    c = dem.get_detector_coordinates()
    coords = [tuple(c.get(i, ())) for i in range(dem.num_detectors)]
    return DecodingGraph(
        dem.num_detectors,
        dem.num_observables,
        _merge_records(raw),
        detector_coords=coords,
        description="circuit-level (stim DEM)",
    )
