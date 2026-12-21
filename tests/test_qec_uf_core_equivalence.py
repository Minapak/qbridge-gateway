"""The faster QEC engine code returns exactly what the code it replaced returned.

2026-12-22 speed work (scripts/bench_qec_uf.py has the numbers):

- ``decoders.PythonUnionFindCore`` keeps its state in flat lists instead of dicts;
- ``decoders.UnionFindDecoder.decode_batch`` takes all defect lists in one numpy
  pass and XORs observables as bit masks;
- ``decoders.unique_rows`` replaces ``np.unique(axis=0)`` in every batch decoder;
- ``graph._merge_records`` merges parallel edges without one ``Edge`` per component.

``tests/_qec_reference.py`` keeps the replaced code verbatim. Every test here
compares the two on the same input and asks for equality: the same edge list in
the same order (or the same error), the same uint8 array, the same floats bit for
bit. No tolerance is used anywhere.

Why equality is expected (the argument the property tests back up): the set of
fully grown edges does not depend on the order in which odd clusters grow or
merge, because an edge's growth in a round is the number of active frontier
vertices on it, capped at its length; a vertex leaves a frontier only when all
its edges are full, so it could not have grown anything later. Peeling reads
only that set, with sorted neighbours and sorted roots.
"""

from __future__ import annotations

import itertools

import numpy as np
import pytest
from hypothesis import given, settings
from hypothesis import strategies as st

from tests._qec_reference import (
    DictUnionFindCore,
    decode_batch_reference,
    merge_parallel_reference,
)

try:  # bridge-service layout
    from app import qec_engine as q
    from app.qec_engine import decoders as dec_mod
    from app.qec_engine import graph as graph_mod
except ImportError:  # qbridge-gateway layout
    from gateway_agent import qec_engine as q
    from gateway_agent.qec_engine import decoders as dec_mod
    from gateway_agent.qec_engine import graph as graph_mod

PythonUnionFindCore = dec_mod.PythonUnionFindCore
SETTINGS = dict(deadline=None, database=None, derandomize=True)


def outcome(core, defects):
    """("ok", edges) or ("error", exception type name, message)."""
    try:
        return ("ok", list(core.decode_edges(list(defects))))
    except Exception as exc:  # noqa: BLE001 - the error itself is the result compared
        return ("error", type(exc).__name__, str(exc))


def uf_edges(graph):
    lengths = graph.edge_lengths()
    return [(e.u, e.v, lengths[i]) for i, e in enumerate(graph.edges)]


# ── the core on arbitrary graphs ────────────────────────────────────────────


@st.composite
def graphs_and_defects(draw, min_defect=0, past_end=0):
    n = draw(st.integers(1, 9))
    edge = st.tuples(
        st.integers(0, n - 1),
        st.one_of(st.just(-1), st.integers(0, n - 1)),  # -1 = boundary; u == v allowed
        st.integers(-1, 5),  # the core clamps lengths below 1 to 1
    )
    edges = draw(st.lists(edge, max_size=24))
    # index n is the boundary vertex itself: not a detector, and the old core
    # answered it with an error, so the new one must too; repeats are allowed
    defects = draw(st.lists(st.integers(min_defect, n + past_end), max_size=12))
    return n, edges, defects


@settings(max_examples=3000, **SETTINGS)
@given(graphs_and_defects())
def test_core_matches_dict_core_on_random_graphs(case):
    n, edges, defects = case
    assert outcome(PythonUnionFindCore(n, edges), defects) == outcome(
        DictUnionFindCore(n, edges), defects
    )


@settings(max_examples=1000, **SETTINGS)
@given(graphs_and_defects(past_end=3))
def test_index_past_the_end_is_an_index_error(case):
    """Indices above the boundary vertex are outside the graph. The list core
    refuses every one (IndexError). The dict core did the same, except that it
    overlooked such an index when it was listed an even number of times
    (``[2, 2]`` on a one-detector graph gave ``[]``). ``decode_to_edges``
    builds defect lists with ``np.flatnonzero``, which never repeats an index,
    so no caller can tell the difference."""
    n, edges, defects = case
    if not any(d > n for d in defects):
        return
    new = outcome(PythonUnionFindCore(n, edges), defects)
    assert new[:2] == ("error", "IndexError")
    if all(defects.count(d) % 2 == 1 for d in set(defects) if d > n):
        assert outcome(DictUnionFindCore(n, edges), defects)[:2] == (
            "error",
            "IndexError",
        )


@settings(max_examples=1000, **SETTINGS)
@given(graphs_and_defects(min_defect=-12))
def test_negative_defect_index_is_an_error(case):
    """A list would read a negative index from its end and decode a different
    syndrome, so the list core refuses it (RuntimeError, as the dict core did:
    there the phantom vertex could never merge). The dict core overlooked a
    negative index listed an even number of times, like one past the end."""
    n, edges, defects = case
    if not any(-(n + 1) <= d < 0 for d in defects) or any(
        d < -(n + 1) for d in defects
    ):
        return
    new = outcome(PythonUnionFindCore(n, edges), defects)
    assert new[:2] == ("error", "RuntimeError")
    if all(defects.count(d) % 2 == 1 for d in set(defects) if d < 0):
        assert outcome(DictUnionFindCore(n, edges), defects)[:2] == (
            "error",
            "RuntimeError",
        )


def test_core_is_stateless_between_calls():
    exp = q.build_experiment("surface", 5, "phenomenological", 0.03, 5)
    core = PythonUnionFindCore(exp.num_detectors, uf_edges(exp.graph))
    dets, _ = exp.sampler(200, 9)
    rows = [np.flatnonzero(r).tolist() for r in dets]
    first = [core.decode_edges(r) for r in rows]
    assert [core.decode_edges(r) for r in reversed(rows)] == first[::-1]


# ── the core on the engine's own graphs: every syndrome where that is finite ──

EXHAUSTIVE = [
    ("repetition", 3, "code_capacity", 0.05, 1),
    ("repetition", 5, "code_capacity", 0.05, 1),
    ("repetition", 11, "code_capacity", 0.05, 1),
    ("surface", 3, "code_capacity", 0.05, 1),
    ("surface", 5, "code_capacity", 0.05, 1),
    ("repetition", 3, "phenomenological", 0.03, 3),
    ("repetition", 5, "phenomenological", 0.03, 2),
    ("surface", 3, "phenomenological", 0.03, 2),
    ("repetition", 3, "circuit_level", 0.01, 3),
    ("surface", 3, "circuit_level", 0.005, 2),
]


@pytest.mark.parametrize("code,d,model,p,rounds", EXHAUSTIVE)
def test_core_matches_dict_core_on_every_syndrome(code, d, model, p, rounds):
    exp = q.build_experiment(code, d, model, p, rounds)
    n = exp.num_detectors
    assert n <= 16, "exhaustive only up to 65,536 syndromes"
    edges = uf_edges(exp.graph)
    new, old = PythonUnionFindCore(n, edges), DictUnionFindCore(n, edges)
    count = 0
    for bits in itertools.product((0, 1), repeat=n):
        defects = [i for i, b in enumerate(bits) if b]
        assert outcome(new, defects) == outcome(old, defects), defects
        count += 1
    assert count == 2**n


SAMPLED = [
    ("surface", 5, "phenomenological", 0.02, 5),
    ("surface", 7, "phenomenological", 0.03, 7),
    ("surface", 7, "code_capacity", 0.08, 1),
    ("surface", 3, "circuit_level", 0.01, 3),
    ("surface", 5, "circuit_level", 0.006, 5),
    ("surface", 7, "circuit_level", 0.004, 3),
    ("repetition", 11, "circuit_level", 0.02, 6),
    ("repetition", 9, "phenomenological", 0.05, 20),
]


@pytest.mark.parametrize("code,d,model,p,rounds", SAMPLED)
def test_core_matches_dict_core_on_sampled_syndromes(code, d, model, p, rounds):
    exp = q.build_experiment(code, d, model, p, rounds)
    edges = uf_edges(exp.graph)
    new, old = PythonUnionFindCore(exp.num_detectors, edges), DictUnionFindCore(
        exp.num_detectors, edges
    )
    dets, _ = exp.sampler(1500, 20261222)
    rng = np.random.default_rng(7)
    dense = (rng.random((300, exp.num_detectors)) < 0.5).astype(
        np.uint8
    )  # far from any real fault pattern
    for row in np.vstack([dets, dense]):
        defects = np.flatnonzero(row).tolist()
        assert outcome(new, defects) == outcome(old, defects), defects


# ── batch decoding ──────────────────────────────────────────────────────────


@settings(max_examples=400, **SETTINGS)
@given(st.data())
def test_unique_rows_is_numpy_unique_by_row(data):
    shots = data.draw(st.integers(0, 30))
    width = data.draw(st.integers(0, 9))
    alphabet = data.draw(st.sampled_from([(0, 1), (0, 1, 2, 255)]))
    rows = data.draw(
        st.lists(
            st.lists(st.sampled_from(alphabet), min_size=width, max_size=width),
            min_size=shots,
            max_size=shots,
        )
    )
    dets = np.array(rows, dtype=np.uint8).reshape(shots, width)
    uniq, inverse = dec_mod.unique_rows(dets)
    ref_uniq, ref_inverse = np.unique(dets, axis=0, return_inverse=True)
    assert uniq.dtype == np.uint8 and uniq.shape == ref_uniq.shape
    assert np.array_equal(uniq, ref_uniq)
    assert np.array_equal(inverse, np.asarray(ref_inverse).reshape(-1))


BATCH = [
    ("union_find", "surface", 5, "code_capacity", 0.06, 1),
    ("union_find", "surface", 5, "phenomenological", 0.02, 5),
    ("union_find", "surface", 3, "circuit_level", 0.01, 3),
    ("union_find", "repetition", 7, "circuit_level", 0.02, 4),
    ("mwpm", "surface", 5, "phenomenological", 0.02, 5),
    ("mwpm", "surface", 3, "circuit_level", 0.01, 3),
    ("lookup", "surface", 3, "code_capacity", 0.06, 1),
    ("lookup", "repetition", 3, "code_capacity", 0.06, 1),
]


@pytest.mark.parametrize("name,code,d,model,p,rounds", BATCH)
def test_decode_batch_matches_previous_batch_path(name, code, d, model, p, rounds):
    exp = q.build_experiment(code, d, model, p, rounds)
    decoder = q.make_decoder(name, exp.graph, distance=d)
    for shots, seed in ((0, 1), (1, 2), (700, 3)):
        dets, _ = exp.sampler(shots, seed)
        got = decoder.decode_batch(dets)
        want = decode_batch_reference(decoder, dets)
        assert got.dtype == want.dtype == np.uint8
        assert got.shape == want.shape
        assert np.array_equal(got, want)
    zeros = np.zeros((5, exp.num_detectors), dtype=np.uint8)
    assert np.array_equal(
        decoder.decode_batch(zeros), decode_batch_reference(decoder, zeros)
    )


@settings(max_examples=150, **SETTINGS)
@given(st.integers(0, 2**32 - 1), st.integers(1, 40), st.floats(0.0, 0.6))
def test_union_find_batch_equals_row_by_row_on_any_bits(seed, shots, density):
    """Not only sampled syndromes: any 0/1 matrix, including rows no fault produces."""
    exp = _d3_phenomenological()
    decoder = _d3_decoder()
    rng = np.random.default_rng(seed)
    dets = (rng.random((shots, exp.num_detectors)) < density).astype(np.uint8)
    try:
        want = decode_batch_reference(decoder, dets)
    except RuntimeError as exc:
        with pytest.raises(RuntimeError) as got:
            decoder.decode_batch(dets)
        assert str(got.value) == str(exc)
        return
    assert np.array_equal(decoder.decode_batch(dets), want)


_CACHE: dict = {}


def _d3_phenomenological():
    if "exp" not in _CACHE:
        _CACHE["exp"] = q.build_experiment("surface", 3, "phenomenological", 0.03, 3)
    return _CACHE["exp"]


def _d3_decoder():
    if "dec" not in _CACHE:
        _CACHE["dec"] = q.make_decoder(
            "union_find", _d3_phenomenological().graph, distance=3
        )
    return _CACHE["dec"]


def test_simulate_result_is_the_one_the_previous_code_gave(monkeypatch):
    """End to end: the engine's JSON result with the old core, the old batch
    path and the old edge merge patched back in equals the result without the
    patches, field for field (wall-clock fields aside)."""
    args = ("surface", 5, "circuit_level", 0.006, 3, "union_find", 1200)

    def stable(out):
        return {
            k: v
            for k, v in out.items()
            if k not in ("avg_decoding_time_ms", "execution_time_ms")
        }

    new = stable(q.simulate(*args, seed=5))
    monkeypatch.setattr(dec_mod, "PythonUnionFindCore", DictUnionFindCore)
    monkeypatch.setattr(
        dec_mod.UnionFindDecoder, "decode_batch", decode_batch_reference
    )
    monkeypatch.setattr(
        graph_mod,
        "_merge_records",
        lambda records: merge_parallel_reference([graph_mod.Edge(*r) for r in records]),
    )
    old = stable(q.simulate(*args, seed=5))
    patched = q.make_decoder("union_find", _d3_phenomenological().graph, distance=3)
    assert isinstance(patched.core, DictUnionFindCore)  # the patches were in effect
    assert new == old


# ── parallel-edge merge ─────────────────────────────────────────────────────

_raw_edge = st.builds(
    graph_mod.Edge,
    st.integers(0, 5),
    st.one_of(st.just(graph_mod.BOUNDARY), st.integers(0, 5)),
    st.floats(1e-9, 0.5, allow_nan=False),
    st.sampled_from([(), (0,), (1,), (0, 1)]),
    st.one_of(st.none(), st.integers(0, 3)),
    st.one_of(st.none(), st.integers(1, 3)),
    st.sampled_from(["space", "time", "readout", "dem"]),
)


@settings(max_examples=1500, **SETTINGS)
@given(st.lists(_raw_edge, max_size=40))
def test_merge_parallel_matches_reference_bit_for_bit(raw):
    got = graph_mod._merge_parallel(raw)
    want = merge_parallel_reference(raw)
    assert [
        (e.u, e.v, e.prob.hex(), e.observables, e.qubit, e.layer, e.kind) for e in got
    ] == [
        (e.u, e.v, e.prob.hex(), e.observables, e.qubit, e.layer, e.kind) for e in want
    ]


@pytest.mark.parametrize(
    "code,d,rounds,p",
    [
        ("surface", 3, 3, 0.005),
        ("surface", 5, 5, 0.004),
        ("surface", 7, 2, 0.004),
        ("repetition", 9, 5, 0.01),
    ],
)
def test_circuit_level_graph_matches_reference_merge(code, d, rounds, p, monkeypatch):
    new = q.build_experiment(code, d, "circuit_level", p, rounds).graph
    monkeypatch.setattr(
        graph_mod,
        "_merge_records",
        lambda records: merge_parallel_reference([graph_mod.Edge(*r) for r in records]),
    )
    old = q.build_experiment(code, d, "circuit_level", p, rounds).graph
    assert len(new.edges) == len(old.edges) > 0
    assert [(e.u, e.v, e.prob.hex(), e.observables, e.kind) for e in new.edges] == [
        (e.u, e.v, e.prob.hex(), e.observables, e.kind) for e in old.edges
    ]
    assert new.edge_lengths() == old.edge_lengths()
