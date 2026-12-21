"""Invariants of the gateway agent. INVARIANTS.md is the ledger."""

import math
from urllib.parse import urlsplit

import httpx
import numpy as np
import pytest
from fastapi import HTTPException
from hypothesis import given, settings
from hypothesis import strategies as st
from starlette.testclient import TestClient

import gateway_agent.server as server_mod
from gateway_agent.device_interface import LocalSimulator
from gateway_agent.protocol import GatewayMessage, MessageType
from gateway_agent.server import GatewayServer, _qlogos_target


@pytest.fixture
def client(monkeypatch):
    monkeypatch.setattr(server_mod, "_GATEWAY_API_KEY", "")
    return TestClient(GatewayServer().app)


# ── A: access ─────────────────────────────────────────────────────────────


@pytest.mark.parametrize("env", ["production", "staging", "", "qa", "PROD", "tests"])
def test_a1_without_a_key_only_health_and_docs_answer(monkeypatch, env):
    monkeypatch.setenv("ENVIRONMENT", env)
    monkeypatch.delenv("APP_ENV", raising=False)
    monkeypatch.setattr(server_mod, "_GATEWAY_API_KEY", "")
    client = TestClient(GatewayServer().app)
    closed = 0
    for route in client.app.routes:
        for method in (getattr(route, "methods", None) or set()) - {"HEAD", "OPTIONS"}:
            path = route.path.replace("{path:path}", "x").replace("{job_id}", "x")
            if path in ("/gateway/health", "/health", "/docs", "/openapi.json"):
                assert client.request(method, path).status_code == 200
            else:
                assert client.request(method, path).status_code == 503, path
                closed += 1
    assert closed >= 15


def test_a2_an_unset_placeholder_is_not_a_key(monkeypatch, tmp_path):
    monkeypatch.setenv("ENVIRONMENT", "production")
    monkeypatch.delenv("NO_SUCH_KEY", raising=False)
    monkeypatch.setattr(server_mod, "_GATEWAY_API_KEY", "")
    config = tmp_path / "c.json"
    config.write_text('{"server": {"api_key": "${NO_SUCH_KEY}"}}')
    client = TestClient(GatewayServer(config_path=str(config)).app)
    headers = {"Authorization": "Bearer ${NO_SUCH_KEY}"}
    assert client.get("/gateway/backends", headers=headers).status_code == 503


# ── P: proxy ──────────────────────────────────────────────────────────────


@given(
    path=st.lists(
        st.one_of(st.sampled_from(["..", ".", "", "a", "%2e%2e", "..\\"]), st.text()),
        max_size=5,
    ).map("/".join)
)
def test_p1_the_proxy_never_leaves_v1(path):
    try:
        url = httpx.URL(_qlogos_target("https://q.example", path))
    except HTTPException as exc:
        assert exc.status_code == 400
        return
    parts = urlsplit(str(url))
    assert (parts.scheme, parts.netloc) == ("https", "q.example")
    assert parts.path.startswith("/v1/") and not (parts.query or parts.fragment)


def test_p2_repeated_query_parameters_are_all_forwarded(client, monkeypatch):
    seen = {}

    async def request(self, method, url, **kw):
        seen["url"] = str(httpx.URL(url, params=kw["params"]))
        return httpx.Response(200, json={})

    monkeypatch.setattr(httpx.AsyncClient, "request", request)
    client.get("/gateway/qlogos/items?tag=a&tag=b&q=1")
    assert seen["url"].endswith("/v1/items?tag=a&tag=b&q=1")


# ── M: messages ───────────────────────────────────────────────────────────


@pytest.mark.parametrize("kind", [t.value for t in MessageType] + ["no-such-type"])
@pytest.mark.parametrize("payload", [{}, {"code_family": "no-such-code"}])
def test_m1_every_reply_carries_the_request_correlation_id(client, kind, payload):
    body = {"type": kind, "payload": payload, "correlation_id": "corr-7"}
    r = client.post("/gateway/message", json=body)
    assert r.status_code == 200 and r.json()["correlation_id"] == "corr-7"


@given(
    kind=st.sampled_from(list(MessageType)),
    payload=st.dictionaries(st.text(max_size=5), st.integers(), max_size=3),
    fields=st.tuples(*[st.text(min_size=1, max_size=8)] * 5),
)
def test_m2_messages_survive_a_round_trip(kind, payload, fields):
    names = ("version", "timestamp", "source", "target", "correlation_id")
    msg = GatewayMessage(type=kind, payload=payload, **dict(zip(names, fields)))
    assert GatewayMessage.from_dict(msg.to_dict()) == msg


# ── S: local simulator ────────────────────────────────────────────────────

N = 3
_X = np.array([[0, 1], [1, 0]])
_ONE = {
    "h": np.array([[1, 1], [1, -1]]) / math.sqrt(2),
    "x": _X,
    "y": np.array([[0, -1j], [1j, 0]]),
    "z": np.diag([1, -1]),
    "s": np.diag([1, 1j]),
    "sdg": np.diag([1, -1j]),
    "t": np.diag([1, np.exp(0.25j * np.pi)]),
    "tdg": np.diag([1, np.exp(-0.25j * np.pi)]),
    "id": np.eye(2),
}
_ROT = {"rx": "x", "ry": "y", "rz": "z"}
_angle = st.floats(-7, 7, allow_nan=False)
_wires = st.permutations(range(N))
_gates = st.lists(
    st.one_of(
        st.tuples(st.sampled_from(sorted(_ONE)), _wires).map(
            lambda t: {"gate": t[0], "qubits": t[1][:1]}
        ),
        st.tuples(st.sampled_from(sorted(_ROT)), _wires, _angle).map(
            lambda t: {"gate": t[0], "qubits": t[1][:1], "params": [t[2]]}
        ),
        st.tuples(st.sampled_from(["cx", "cnot", "cz", "swap"]), _wires).map(
            lambda t: {"gate": t[0], "qubits": t[1][:2]}
        ),
        _wires.map(lambda w: {"gate": "ccx", "qubits": w}),
    ),
    max_size=12,
)


def _matrix(gate):
    """The 2^N matrix of ``gate``, built entry by entry from its definition."""
    name, wires = gate["gate"], gate["qubits"]
    if name in _ROT:
        half = gate["params"][0] / 2
        u = math.cos(half) * np.eye(2) - 1j * math.sin(half) * _ONE[_ROT[name]]
    else:
        u = _ONE.get(name, _ONE["z"] if name == "cz" else _X)
    out = np.zeros((2**N, 2**N), dtype=complex)
    for col in range(2**N):
        bits = [col >> q & 1 for q in range(N)]
        if name == "swap":
            a, b = wires
            row = col & ~(1 << a | 1 << b) | bits[b] << a | bits[a] << b
            out[row, col] = 1
        elif all(bits[c] for c in wires[:-1]):
            for new in (0, 1):
                row = col & ~(1 << wires[-1]) | new << wires[-1]
                out[row, col] += u[new, bits[wires[-1]]]
        else:
            out[col, col] = 1
    return out


@settings(deadline=None, max_examples=300)
@given(gates=_gates)
def test_s1_statevector_is_the_product_of_the_gate_matrices(gates):
    want = np.eye(2**N)[0].astype(complex)
    for gate in gates:
        want = _matrix(gate) @ want
    got = LocalSimulator()._statevector({"num_qubits": N, "gates": gates})
    assert np.allclose(got, want, atol=1e-9)


@settings(deadline=None, max_examples=300)
@given(gates=_gates)
def test_s2_transpiling_changes_only_the_global_phase(gates):
    sim = LocalSimulator()
    circuit = {"num_qubits": N, "gates": gates}
    a = sim._statevector(circuit)
    b = sim._statevector(sim.transpile(circuit))
    assert abs(abs(np.vdot(a, b)) - 1) < 1e-9


@settings(deadline=None, max_examples=60)
@given(gates=_gates, shots=st.integers(1, 500))
def test_s3_counts_add_up_to_shots_and_repeat(gates, shots):
    circuit = {"num_qubits": N, "gates": gates}
    first = LocalSimulator().execute(circuit, shots)
    assert first.success and sum(first.counts.values()) == shots
    assert LocalSimulator().execute(circuit, shots).counts == first.counts


@pytest.mark.parametrize(
    "circuit,shots",
    [
        ({"gates": [{"gate": "h", "qubits": [0]}]}, 10),
        ({"num_qubits": 1, "gates": [{"gate": "h", "qubits": [3]}]}, 10),
        ({"num_qubits": 1, "gates": [{"gate": "rx", "qubits": [0]}]}, 10),
        ({"num_qubits": 2, "gates": [{"gate": "cx", "qubits": [0, 0]}]}, 10),
        ({"num_qubits": 2, "gates": [{"gate": "cx", "qubits": [0]}]}, 10),
        ({"num_qubits": 1, "gates": []}, -1),
        ({"num_qubits": 1, "gates": []}, 1_000_001),
    ],
)
def test_s4_a_circuit_that_cannot_run_is_a_failure_without_counts(circuit, shots):
    result = LocalSimulator().execute(circuit, shots)
    assert not result.success and result.error and not result.counts


def test_s5_stored_results_are_bounded(monkeypatch):
    monkeypatch.setattr(LocalSimulator, "MAX_STORED_JOBS", 3)
    sim = LocalSimulator()
    ids = [sim.execute({"num_qubits": 1, "gates": []}, 1).job_id for _ in range(8)]
    assert [i for i in ids if sim.get_job(i)] == ids[-3:]
    assert sim.get_status()["jobs_completed"] == 8


# ── B: BB-code estimate ───────────────────────────────────────────────────

_FAMILIES = ["bb_72_12_6", "bb_90_8_10", "bb_144_12_12", "bb_288_12_18"]
_DECODERS = ["bp_osd", "mwpm", "union_find", "lookup_table"]


@pytest.mark.parametrize("family", _FAMILIES)
@pytest.mark.parametrize("decoder", _DECODERS)
def test_b1_bb_estimate_is_a_probability_and_grows_with_noise(client, family, decoder):
    client.app.user_middleware.clear()
    last = {}
    for step in range(0, 31):
        for rounds in (1, 5, 50):
            body = {
                "code_family": family,
                "decoder": decoder,
                "error_rate": step / 1000,
                "rounds": rounds,
            }
            r = client.post("/gateway/qec/bb-decoder", json=body)
            assert r.status_code == 200, r.text
            p = r.json()["logical_error_rate"]
            assert 0 <= p <= 0.5
            assert p >= last.get(rounds, 0)
            last[rounds] = p
        assert last[1] <= last[5] <= last[50]
