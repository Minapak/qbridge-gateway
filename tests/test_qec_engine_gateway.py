"""Gateway copy of the QEC engine (2026-12-07).

gateway_agent/qec_engine is a byte-identical copy of Q-Bridge_Backend
app/qec_engine; both carry the same MANIFEST.sha256. The full validation
suite lives in Q-Bridge_Backend/tests/test_qec_engine_validation.py; these
are the same checks at smaller scale so the gateway image is verified on its
own.
"""

import numpy as np
import pytest

from gateway_agent.qec_engine import (
    ENGINE_VERSION,
    build_experiment,
    make_decoder,
    manifest,
    rotated_surface_code,
    run,
)
from gateway_agent.qec_engine.graph import code_capacity_graph
from gateway_agent.qec_engine.reference import reference_logical_error_rate
from gateway_agent.qec_engine.validation import (
    qubit_error_failures,
    single_fault_failures,
    two_proportion_z,
)


def test_manifest_pins_the_engine_copy():
    assert ENGINE_VERSION == "1.0.0"
    assert manifest.check()


@pytest.mark.parametrize("name", ["mwpm", "union_find", "lookup"])
def test_d3_corrects_every_single_error(name):
    c = rotated_surface_code(3)
    dec = make_decoder(name, code_capacity_graph(c.hz, c.lz, 0.01), distance=3)
    assert qubit_error_failures(c, dec, 1) == (0, 9)


@pytest.mark.parametrize("name", ["mwpm", "union_find"])
def test_circuit_level_single_faults(name):
    exp = build_experiment("surface", 3, "circuit_level", 0.005, 3)
    assert single_fault_failures(exp.graph, make_decoder(name, exp.graph)) == []


def test_matches_stim_pymatching_reference():
    n = 20000
    exp = build_experiment("surface", 5, "code_capacity", 0.06, 1)
    ours = run(exp, make_decoder("mwpm", exp.graph), n, seed=101)
    k, m = reference_logical_error_rate(
        "surface", 5, "code_capacity", 0.06, 1, n, seed=202
    )
    assert abs(two_proportion_z(ours.failures, n, k, m)) < 4.0


def test_union_find_slightly_worse_than_mwpm():
    exp = build_experiment("surface", 7, "code_capacity", 0.06, 1)
    dets, obs = exp.sampler(20000, 31)
    fm = np.any(make_decoder("mwpm", exp.graph).decode_batch(dets) != obs, axis=1).sum()
    fu = np.any(
        make_decoder("union_find", exp.graph).decode_batch(dets) != obs, axis=1
    ).sum()
    assert 1.0 < fu / fm < 1.8
