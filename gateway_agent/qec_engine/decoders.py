"""Decoders: PyMatching MWPM, Union-Find (Python, swappable core), d=3 lookup.

All decoders share one interface (``Decoder``):

    decode_to_edges(detectors) -> list[int]   # indices into graph.edges
    decode(detectors)          -> np.ndarray  # predicted observable flips
    decode_batch(dets[shots,n])-> np.ndarray  # (shots, num_observables)

Union-Find swap point
---------------------
``UnionFindDecoder`` delegates the graph algorithm to a *core* object that
only knows integers::

    core = Core(num_nodes, [(u, v_or_-1, length), ...])
    core.decode_edges(defects: list[int]) -> list[int]

``PythonUnionFindCore`` below is the reference implementation (Delfosse &
Nickerson, "Almost-linear time decoding algorithm for topological codes",
Quantum 5, 595 (2021)): cluster growth in half-edge steps, merge with
union-by-size and path compression, then peeling (Delfosse & Zémor 2020) on
the spanning forest of fully-grown edges. A Rust core with the same two
methods (sq-qplane ``uf-decoder`` via PyO3) can be selected with
``QBRIDGE_UF_BACKEND=rust`` once it is installed; until then requesting it
raises instead of silently falling back.
"""

from __future__ import annotations

import heapq
import os
import time
from collections.abc import Sequence

import numpy as np

from .graph import BOUNDARY, DecodingGraph

DECODER_MWPM = "mwpm"
DECODER_UNION_FIND = "union_find"
DECODER_LOOKUP = "lookup"
SUPPORTED_DECODERS = (DECODER_MWPM, DECODER_UNION_FIND, DECODER_LOOKUP)

LOOKUP_MAX_DETECTORS = 12


class DecoderUnavailable(ValueError):
    """The requested decoder cannot run on this graph (maps to HTTP 422)."""


class Decoder:
    name = "decoder"
    implementation = ""

    def __init__(self, graph: DecodingGraph):
        self.graph = graph

    def decode_to_edges(self, detectors: np.ndarray) -> list[int]:  # pragma: no cover
        raise NotImplementedError

    def decode(self, detectors: np.ndarray) -> np.ndarray:
        return self.graph.observables_of(
            self.decode_to_edges(np.asarray(detectors, dtype=np.uint8))
        )

    def decode_batch(self, dets: np.ndarray) -> np.ndarray:
        dets = np.asarray(dets, dtype=np.uint8)
        out = np.zeros((dets.shape[0], self.graph.num_observables), dtype=np.uint8)
        if dets.shape[0] == 0:
            return out
        # Identical syndromes decode identically: decode each distinct one once.
        uniq, inverse = unique_rows(dets)
        preds = np.zeros((uniq.shape[0], self.graph.num_observables), dtype=np.uint8)
        for i in range(uniq.shape[0]):
            if uniq[i].any():
                preds[i] = self.decode(uniq[i])
        out[:] = preds[inverse]
        return out


def unique_rows(dets: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
    """Distinct rows of a uint8 matrix and, per row, the index of its distinct row.

    Same pair as ``np.unique(dets, axis=0, return_inverse=True)`` (rows in
    lexicographic order), but each row is compared as one block of bytes
    instead of column by column, which is what makes the batch decoders
    cheap for wide syndromes.
    """
    dets = np.ascontiguousarray(dets, dtype=np.uint8)
    if dets.ndim != 2 or dets.shape[1] == 0:
        uniq, inverse = np.unique(dets, axis=0, return_inverse=True)
        return uniq, np.asarray(inverse).reshape(-1)
    width = dets.shape[1]
    keys = dets.view(np.dtype((np.void, width))).reshape(-1)
    _, first, inverse = np.unique(keys, return_index=True, return_inverse=True)
    return dets[first], np.asarray(inverse).reshape(-1)


# ─────────────────────────────── MWPM ────────────────────────────────────────


class MWPMDecoder(Decoder):
    """Minimum-weight perfect matching via PyMatching (sparse blossom)."""

    name = DECODER_MWPM

    def __init__(self, graph: DecodingGraph):
        super().__init__(graph)
        import pymatching

        self.implementation = f"pymatching {pymatching.__version__} (sparse blossom)"
        m = pymatching.Matching()
        self._edge_of: dict[tuple[int, int], int] = {}
        for i, e in enumerate(graph.edges):
            fault_ids = set(e.observables)
            if e.v == BOUNDARY:
                m.add_boundary_edge(
                    e.u, fault_ids=fault_ids, weight=e.weight, error_probability=e.prob
                )
                self._edge_of[(e.u, -1)] = i
            else:
                m.add_edge(
                    e.u,
                    e.v,
                    fault_ids=fault_ids,
                    weight=e.weight,
                    error_probability=e.prob,
                )
                self._edge_of[(min(e.u, e.v), max(e.u, e.v))] = i
        self._m = m
        self._n = graph.num_detectors

    def _pad(self, dets: np.ndarray) -> np.ndarray:
        nd = self._m.num_detectors
        if dets.shape[-1] == nd:
            return dets
        if dets.shape[-1] > nd:
            if np.any(dets[..., nd:]):
                raise ValueError("detector with no incident fault was flipped")
            return dets[..., :nd]
        pad = [(0, 0)] * (dets.ndim - 1) + [(0, nd - dets.shape[-1])]
        return np.pad(dets, pad)

    def decode_to_edges(self, detectors: np.ndarray) -> list[int]:
        pairs = self._m.decode_to_edges_array(
            self._pad(np.asarray(detectors, dtype=np.uint8))
        )
        out = []
        for a, b in pairs:
            a, b = int(a), int(b)
            key = (
                (a, -1) if b == -1 else ((b, -1) if a == -1 else (min(a, b), max(a, b)))
            )
            out.append(self._edge_of[key])
        return out

    def decode(self, detectors: np.ndarray) -> np.ndarray:
        pred = self._m.decode(self._pad(np.asarray(detectors, dtype=np.uint8)))
        return np.asarray(pred[: self.graph.num_observables], dtype=np.uint8)

    def decode_batch(self, dets: np.ndarray) -> np.ndarray:
        dets = np.asarray(dets, dtype=np.uint8)
        if dets.shape[0] == 0:
            return np.zeros((0, self.graph.num_observables), dtype=np.uint8)
        pred = self._m.decode_batch(self._pad(dets))
        return np.asarray(pred[:, : self.graph.num_observables], dtype=np.uint8)


# ─────────────────────────────── Union-Find ──────────────────────────────────


class PythonUnionFindCore:
    """Reference Union-Find decoder core (pure Python, integer graph).

    ``edges`` are ``(u, v, length)`` with ``v == -1`` for a boundary edge.
    All boundary edges end on one virtual vertex ``B = num_nodes``. A cluster
    that contains ``B`` is neutral (its parity can be absorbed by the
    boundary); only odd clusters without ``B`` grow.

    State is kept in flat lists indexed by vertex / edge (allocated per call,
    so the core stays stateless between syndromes); the steps and their order
    are those of the dict-based version this replaced, which the tests keep as
    an oracle (``tests/test_qec_uf_core_equivalence.py``: same edge list for
    every syndrome).
    """

    backend = "python"

    def __init__(self, num_nodes: int, edges: Sequence[tuple[int, int, int]]):
        self.n = int(num_nodes)
        self.B = self.n
        self.ends: list[tuple[int, int]] = []
        self.length: list[int] = []
        self.adj: list[list[int]] = [[] for _ in range(self.n + 1)]
        for idx, (u, v, L) in enumerate(edges):
            v2 = self.B if v == -1 else int(v)
            self.ends.append((int(u), v2))
            self.length.append(max(1, int(L)))
            self.adj[int(u)].append(idx)
            self.adj[v2].append(idx)
        # Every round grows at least one edge by one unit, so the total edge
        # length bounds the number of rounds; exceeding it means a bug.
        self.max_rounds = sum(self.length) + 1

    def decode_edges(self, defects: Sequence[int]) -> list[int]:
        defects = [int(d) for d in defects]
        if not defects:
            return []
        if min(defects) < 0:
            # a list would read a negative index from its end
            raise RuntimeError(
                "negative defect index: syndrome has no valid correction"
            )
        B = self.B
        n1 = self.n + 1
        adj = self.adj
        ends = self.ends
        parent = list(range(n1))
        size = [1] * n1
        parity = [0] * n1
        has_b = [False] * n1
        has_b[B] = True
        # root -> vertices that may still grow; None = not touched yet ([root])
        frontier: list[list[int] | None] = [None] * n1
        # growth still missing per edge (length - support); 0 = fully grown
        missing = self.length[:]
        grown: list[int] = []  # fully-grown edges, in the order they filled up

        for d in defects:
            parity[d] ^= 1
            frontier[d] = [d]

        active = {r for r in defects if parity[r] == 1 and not has_b[r]}
        max_rounds = self.max_rounds
        rounds = 0
        while active:
            rounds += 1
            if rounds > max_rounds:
                raise RuntimeError("union-find growth did not converge")
            fully_grown: list[int] = []
            # 1) growth: every odd cluster grows each incident edge by one step
            for r in active:
                keep: list[int] = []
                for v in frontier[r]:  # type: ignore[union-attr]
                    grew = False
                    for e in adj[v]:
                        s = missing[e]
                        if not s:
                            continue
                        s -= 1
                        missing[e] = s
                        grew = True
                        if not s:
                            fully_grown.append(e)
                    if grew:
                        keep.append(v)
                frontier[r] = keep
            # 2) merge along fully-grown edges (union by size, path compression)
            for e in fully_grown:
                u, v = ends[e]
                ru = u
                while parent[ru] != ru:
                    ru = parent[ru]
                while parent[u] != ru:
                    parent[u], u = ru, parent[u]
                rv = v
                while parent[rv] != rv:
                    rv = parent[rv]
                while parent[v] != rv:
                    parent[v], v = rv, parent[v]
                if ru == rv:
                    continue
                if size[ru] < size[rv]:
                    ru, rv = rv, ru
                parent[rv] = ru
                size[ru] += size[rv]
                parity[ru] ^= parity[rv]
                has_b[ru] = has_b[ru] or has_b[rv]
                fu = frontier[ru]
                if fu is None:
                    fu = frontier[ru] = [ru]
                fv = frontier[rv]
                fu.extend([rv] if fv is None else fv)
                frontier[rv] = None
            grown.extend(fully_grown)
            # 3) the odd clusters for the next round
            roots = set()
            for r in active:
                root = r
                while parent[root] != root:
                    root = parent[root]
                while parent[r] != root:
                    parent[r], r = root, parent[r]
                roots.add(root)
            active = {r for r in roots if parity[r] == 1 and not has_b[r]}
            if fully_grown == [] and active and all(not frontier[r] for r in active):
                raise RuntimeError(
                    "odd cluster cannot grow: syndrome has no valid correction"
                )
        return self._peel(grown, defects)

    def _peel(self, grown: Sequence[int], defects: Sequence[int]) -> list[int]:
        ends = self.ends
        nbrs: dict[int, list[tuple[int, int]]] = {}
        for e in grown:
            u, v = ends[e]
            if u in nbrs:
                nbrs[u].append((v, e))
            else:
                nbrs[u] = [(v, e)]
            if v in nbrs:
                nbrs[v].append((u, e))
            else:
                nbrs[v] = [(u, e)]
        for lst in nbrs.values():
            lst.sort()  # deterministic tree
        marked: set[int] = set()
        for d in defects:
            marked ^= {d}
        visited = set()
        correction: list[int] = []
        roots = ([self.B] if self.B in nbrs else []) + sorted(
            v for v in nbrs if v != self.B
        )
        for root in roots:
            if root in visited:
                continue
            # spanning tree (BFS) of this cluster, rooted at B when present;
            # ``order`` is both the queue and the visiting order
            order: list[int] = [root]
            via: dict[int, tuple[int, int]] = {}
            visited.add(root)
            i = 0
            while i < len(order):
                x = order[i]
                i += 1
                for y, e in nbrs.get(x, ()):
                    if y not in visited:
                        visited.add(y)
                        via[y] = (x, e)
                        order.append(y)
            # peel leaves towards the root
            for x in reversed(order[1:]):
                if x in marked:
                    px, e = via[x]
                    correction.append(e)
                    marked.discard(x)
                    marked ^= {px}
            if root in marked:
                if root != self.B:
                    raise RuntimeError("peeling left an unmatched defect")
                marked.discard(root)
        if marked:
            raise RuntimeError("defect outside every grown cluster")
        return correction


def _load_uf_core_class():
    backend = os.environ.get("QBRIDGE_UF_BACKEND", "python").strip().lower()
    if backend in ("", "python"):
        return PythonUnionFindCore
    if backend == "rust":
        try:
            from sq_qplane import UnionFindCore as RustCore  # type: ignore
        except ImportError as exc:  # explicit: never silently fall back
            raise DecoderUnavailable(
                "QBRIDGE_UF_BACKEND=rust but the sq_qplane extension is not installed"
            ) from exc
        return RustCore
    raise DecoderUnavailable(f"unknown QBRIDGE_UF_BACKEND {backend!r}")


class UnionFindDecoder(Decoder):
    name = DECODER_UNION_FIND

    def __init__(self, graph: DecodingGraph, core_cls=None):
        super().__init__(graph)
        core_cls = core_cls or _load_uf_core_class()
        lengths = graph.edge_lengths()
        self.core = core_cls(
            graph.num_detectors,
            [(e.u, e.v, lengths[i]) for i, e in enumerate(graph.edges)],
        )
        self.implementation = (
            f"union-find ({getattr(self.core, 'backend', core_cls.__name__)}; "
            f"growth+merge+peeling)"
        )
        # observables flipped by each edge, as a bit mask (bit o = observable o)
        self._obs_mask = [sum(1 << o for o in set(e.observables)) for e in graph.edges]

    def decode_to_edges(self, detectors: np.ndarray) -> list[int]:
        defects = np.flatnonzero(np.asarray(detectors, dtype=np.uint8)).tolist()
        return list(self.core.decode_edges(defects))

    def decode_batch(self, dets: np.ndarray) -> np.ndarray:
        """Same result as ``Decoder.decode_batch`` (each distinct syndrome is
        decoded once and its observables are the XOR over the returned edges);
        the defect lists are taken from the whole batch in one numpy pass and
        the XOR runs on integer bit masks instead of one array per edge."""
        dets = np.asarray(dets, dtype=np.uint8)
        nobs = self.graph.num_observables
        if dets.shape[0] == 0 or not 0 < nobs <= 62:
            return super().decode_batch(dets)
        uniq, inverse = unique_rows(dets)
        rows, cols = np.nonzero(uniq)
        bounds = np.searchsorted(rows, np.arange(uniq.shape[0] + 1)).tolist()
        defects = cols.tolist()
        obs_mask = self._obs_mask
        decode_edges = self.core.decode_edges
        flips = [0] * uniq.shape[0]
        for i in range(uniq.shape[0]):
            lo, hi = bounds[i], bounds[i + 1]
            if lo == hi:
                continue
            m = 0
            for e in decode_edges(defects[lo:hi]):
                m ^= obs_mask[e]
            flips[i] = m
        bits = np.array(flips, dtype=np.int64)[:, None] >> np.arange(
            nobs, dtype=np.int64
        )
        return (bits & 1).astype(np.uint8)[inverse]


# ─────────────────────────────── Lookup ──────────────────────────────────────


class LookupDecoder(Decoder):
    """Exhaustive syndrome → minimum-weight correction table (small codes).

    The table is built once with Dijkstra over the 2^n syndrome space, the
    generators being the graph's edges with weight log((1-p)/p). Every
    syndrome reachable from the edges gets its most-likely correction; ties
    are broken by edge order, so the table is deterministic.
    """

    name = DECODER_LOOKUP

    def __init__(self, graph: DecodingGraph, max_detectors: int = LOOKUP_MAX_DETECTORS):
        super().__init__(graph)
        n = graph.num_detectors
        if n > max_detectors:
            raise DecoderUnavailable(
                f"lookup table supports at most {max_detectors} detectors (this graph has {n}); "
                f"use d=3 code-capacity, or mwpm / union_find"
            )
        masks = []
        for e in graph.edges:
            m = 1 << e.u
            if e.v != BOUNDARY:
                m ^= 1 << e.v
            masks.append(m)
        size = 1 << n
        dist = [float("inf")] * size
        prev: list[tuple[int, int] | None] = [None] * size
        dist[0] = 0.0
        heap = [(0.0, 0)]
        while heap:
            dcur, s = heapq.heappop(heap)
            if dcur > dist[s]:
                continue
            for i, m in enumerate(masks):
                t = s ^ m
                nd = dcur + graph.edges[i].weight
                if nd < dist[t] - 1e-12:
                    dist[t] = nd
                    prev[t] = (s, i)
                    heapq.heappush(heap, (nd, t))
        self._table: dict[int, tuple[int, ...]] = {0: ()}
        for s in range(1, size):
            if prev[s] is None:
                continue
            path = []
            cur = s
            while cur != 0:
                ps, i = prev[cur]  # type: ignore[misc]
                path.append(i)
                cur = ps
            self._table[s] = tuple(sorted(path))
        self.implementation = (
            f"lookup table ({len(self._table)} syndromes, {n} detectors)"
        )

    @property
    def table_size(self) -> int:
        return len(self._table)

    def decode_to_edges(self, detectors: np.ndarray) -> list[int]:
        key = 0
        for i in np.flatnonzero(np.asarray(detectors, dtype=np.uint8)):
            key |= 1 << int(i)
        if key not in self._table:
            raise DecoderUnavailable(
                "syndrome not in lookup table (unreachable by any fault)"
            )
        return list(self._table[key])


# ─────────────────────────────── factory ─────────────────────────────────────


def make_decoder(
    name: str, graph: DecodingGraph, *, distance: int | None = None
) -> Decoder:
    if name == DECODER_MWPM:
        return MWPMDecoder(graph)
    if name == DECODER_UNION_FIND:
        return UnionFindDecoder(graph)
    if name == DECODER_LOOKUP:
        if distance is not None and distance != 3:
            raise DecoderUnavailable("lookup decoder is provided for d=3 only")
        return LookupDecoder(graph)
    raise DecoderUnavailable(
        f"unknown decoder {name!r}; supported: {SUPPORTED_DECODERS}"
    )


def timed_decode_batch(decoder: Decoder, dets: np.ndarray) -> tuple[np.ndarray, float]:
    t0 = time.perf_counter()
    pred = decoder.decode_batch(dets)
    return pred, (time.perf_counter() - t0) * 1000.0
