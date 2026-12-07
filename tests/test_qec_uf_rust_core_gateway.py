"""QBRIDGE_UF_BACKEND=rust on the gateway's engine copy (step 5 W5, 2026-12-07).

The gateway image builds sq-qplane from vendor/sq-qplane like bridge-service.
Same checks as tests/test_qec_engine_gateway.py, with the Rust Union-Find core;
the full Rust-core suite is Q-Bridge_Backend/tests/test_qec_uf_rust_core.py.
The engine copy itself is not changed (MANIFEST.sha256 still matches).
"""

import numpy as np
import pytest
import sq_qplane

from gateway_agent.qec_engine import (
    build_experiment,
    make_decoder,
    manifest,
    rotated_surface_code,
)
from gateway_agent.qec_engine.decoders import (
    PythonUnionFindCore,
    UnionFindDecoder,
    _load_uf_core_class,
)
from gateway_agent.qec_engine.graph import code_capacity_graph
from gateway_agent.qec_engine.validation import (
    qubit_error_failures,
    single_fault_failures,
    two_proportion_z,
)


@pytest.fixture(autouse=True)
def rust_core(monkeypatch):
    monkeypatch.setenv("QBRIDGE_UF_BACKEND", "rust")


def test_rust_core_selected_and_engine_copy_unchanged():
    assert _load_uf_core_class() is sq_qplane.UnionFindCore
    assert manifest.check()


@pytest.mark.parametrize("d", [3, 5, 7])
def test_every_single_error_corrected(d):
    c = rotated_surface_code(d)
    dec = make_decoder("union_find", code_capacity_graph(c.hz, c.lz, 0.01))
    assert isinstance(dec.core, sq_qplane.UnionFindCore)
    assert qubit_error_failures(c, dec, 1) == (0, d * d)


def test_circuit_level_single_faults():
    for d in (3, 5):
        exp = build_experiment("surface", d, "circuit_level", 0.005, 3)
        assert (
            single_fault_failures(exp.graph, make_decoder("union_find", exp.graph))
            == []
        )


def test_slightly_worse_than_mwpm_and_agrees_with_python_core():
    exp = build_experiment("surface", 7, "code_capacity", 0.06, 1)
    dets, obs = exp.sampler(20000, 31)
    fm = np.any(make_decoder("mwpm", exp.graph).decode_batch(dets) != obs, axis=1).sum()
    fr = np.any(
        make_decoder("union_find", exp.graph).decode_batch(dets) != obs, axis=1
    ).sum()
    fp = np.any(
        UnionFindDecoder(exp.graph, core_cls=PythonUnionFindCore).decode_batch(dets)
        != obs,
        axis=1,
    ).sum()
    assert 1.0 < fr / fm < 1.8
    assert abs(two_proportion_z(int(fr), 20000, int(fp), 20000)) < 4.0
