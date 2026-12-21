"""Oracles for tests/test_qec_uf_core_equivalence.py.

The QEC engine code as it was before the 2026-12-22 speed work, kept
verbatim (only the names changed) so the faster versions can be compared
with it input by input:

- ``DictUnionFindCore``           was ``decoders.PythonUnionFindCore``
- ``merge_parallel_reference``    was ``graph._merge_parallel``
- ``decode_batch_reference``      was ``decoders.Decoder.decode_batch``

Not a test module (pytest does not collect ``_*.py``); do not import it from
application code.
"""

from __future__ import annotations

from collections import deque
from collections.abc import Sequence

import numpy as np

try:  # bridge-service layout
    from app.qec_engine.graph import BOUNDARY, Edge
except ImportError:  # qbridge-gateway layout
    from gateway_agent.qec_engine.graph import BOUNDARY, Edge


class DictUnionFindCore:
    """The Union-Find core as it was before 2026-12-22 (dict-backed state).

    ``edges`` are ``(u, v, length)`` with ``v == -1`` for a boundary edge.
    All boundary edges end on one virtual vertex ``B = num_nodes``. A cluster
    that contains ``B`` is neutral (its parity can be absorbed by the
    boundary); only odd clusters without ``B`` grow.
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

    # -- union-find primitives (dict-backed, only touched vertices) ----------
    def _find(self, parent: dict[int, int], x: int) -> int:
        root = x
        while parent.get(root, root) != root:
            root = parent[root]
        while parent.get(x, x) != root:  # path compression
            nxt = parent[x]
            parent[x] = root
            x = nxt
        return root

    def decode_edges(self, defects: Sequence[int]) -> list[int]:
        defects = [int(d) for d in defects]
        if not defects:
            return []
        B = self.B
        parent: dict[int, int] = {}
        size: dict[int, int] = {}
        parity: dict[int, int] = {}
        has_b: dict[int, bool] = {}
        frontier: dict[int, list[int]] = {}  # root -> vertices that may still grow
        support: dict[int, int] = {}
        seen = set()

        def make(v: int) -> None:
            if v not in seen:
                seen.add(v)
                size[v] = 1
                parity[v] = 0
                has_b[v] = v == B
                frontier[v] = [v]

        for d in defects:
            make(d)
            parity[d] ^= 1

        def odd(r: int) -> bool:
            return parity[r] == 1 and not has_b[r]

        active = {r for r in defects if odd(r)}
        # Every round grows at least one edge by one unit, so the total edge
        # length bounds the number of rounds; exceeding it means a bug.
        max_rounds = sum(self.length) + 1
        rounds = 0
        while active:
            rounds += 1
            if rounds > max_rounds:
                raise RuntimeError("union-find growth did not converge")
            fully_grown: list[int] = []
            # 1) growth: every odd cluster grows each incident edge by one step
            for r in active:
                keep: list[int] = []
                for v in frontier[r]:
                    grew = False
                    for e in self.adj[v]:
                        s = support.get(e, 0)
                        L = self.length[e]
                        if s >= L:
                            continue
                        s += 1
                        support[e] = s
                        grew = True
                        if s >= L:
                            fully_grown.append(e)
                    if grew:
                        keep.append(v)
                frontier[r] = keep
            # 2) merge along fully-grown edges
            for e in fully_grown:
                u, v = self.ends[e]
                make(u)
                make(v)
                ru, rv = self._find(parent, u), self._find(parent, v)
                if ru == rv:
                    continue
                if size[ru] < size[rv]:
                    ru, rv = rv, ru
                parent[rv] = ru
                size[ru] += size.pop(rv)
                parity[ru] ^= parity.pop(rv)
                has_b[ru] = has_b[ru] or has_b.pop(rv)
                frontier[ru].extend(frontier.pop(rv))
            # 3) the odd clusters for the next round
            active = {self._find(parent, r) for r in active}
            active = {r for r in active if odd(r)}
            if fully_grown == [] and active and all(not frontier[r] for r in active):
                raise RuntimeError(
                    "odd cluster cannot grow: syndrome has no valid correction"
                )
        return self._peel(support, defects)

    def _peel(self, support: dict[int, int], defects: Sequence[int]) -> list[int]:
        grown = [e for e, s in support.items() if s >= self.length[e]]
        nbrs: dict[int, list[tuple[int, int]]] = {}
        for e in grown:
            u, v = self.ends[e]
            nbrs.setdefault(u, []).append((v, e))
            nbrs.setdefault(v, []).append((u, e))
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
            # spanning tree (BFS) of this cluster, rooted at B when present
            order: list[int] = []
            via: dict[int, tuple[int, int]] = {}
            visited.add(root)
            dq = deque([root])
            while dq:
                x = dq.popleft()
                order.append(x)
                for y, e in nbrs.get(x, ()):
                    if y not in visited:
                        visited.add(y)
                        via[y] = (x, e)
                        dq.append(y)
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


def merge_parallel_reference(raw: list[Edge]) -> list[Edge]:
    """Merge independent mechanisms on the same detector pair.

    Same observables → probabilities combine as an XOR of independent events.
    Different observables on the same pair → keep the more likely mechanism
    (the same rule PyMatching applies).
    """
    by_key: dict[tuple[int, int], Edge] = {}
    order: list[tuple[int, int]] = []
    for e in raw:
        a, b = (e.u, e.v) if e.v == BOUNDARY or e.u < e.v else (e.v, e.u)
        if b == BOUNDARY and a == BOUNDARY:
            continue
        key = (a, b)
        if key not in by_key:
            by_key[key] = Edge(a, b, e.prob, e.observables, e.qubit, e.layer, e.kind)
            order.append(key)
            continue
        old = by_key[key]
        if old.observables == e.observables:
            p = old.prob * (1 - e.prob) + e.prob * (1 - old.prob)
            by_key[key] = Edge(a, b, p, old.observables, old.qubit, old.layer, old.kind)
        elif e.prob > old.prob:
            by_key[key] = Edge(a, b, e.prob, e.observables, e.qubit, e.layer, e.kind)
    return [by_key[k] for k in order]


def decode_batch_reference(decoder, dets: np.ndarray) -> np.ndarray:
    dets = np.asarray(dets, dtype=np.uint8)
    out = np.zeros((dets.shape[0], decoder.graph.num_observables), dtype=np.uint8)
    if dets.shape[0] == 0:
        return out
    # Identical syndromes decode identically: decode each distinct one once.
    uniq, inverse = np.unique(dets, axis=0, return_inverse=True)
    inverse = np.asarray(inverse).reshape(-1)
    preds = np.zeros((uniq.shape[0], decoder.graph.num_observables), dtype=np.uint8)
    for i in range(uniq.shape[0]):
        if uniq[i].any():
            preds[i] = decoder.graph.observables_of(
                decoder.decode_to_edges(np.asarray(uniq[i], dtype=np.uint8))
            )
    out[:] = preds[inverse]
    return out
