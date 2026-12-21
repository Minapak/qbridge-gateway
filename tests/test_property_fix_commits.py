"""Property tests derived from fix commits: each names the commit whose bug it
generalises, states the rule, and lets Hypothesis (or an enumeration) look for
another input that breaks it."""

import json
from pathlib import Path

import pytest
import yaml
from hypothesis import HealthCheck, given, settings
from hypothesis import strategies as st
from starlette.testclient import TestClient

import gateway_agent.server as server_mod
from gateway_agent.server import (
    UPSTREAM_AUTH_HEADER,
    GatewayServer,
    _qlogos_upstream_headers,
    _SlidingWindowRateLimiter,
)

KEY = "gw-secret-key-123"
ROOT = Path(__file__).parent.parent
PUBLIC = {"/gateway/health", "/health", "/docs", "/openapi.json"}


@pytest.fixture
def keyed(monkeypatch):
    monkeypatch.setenv("ENVIRONMENT", "production")
    monkeypatch.setattr(server_mod, "_GATEWAY_API_KEY", KEY)
    return TestClient(GatewayServer().app, raise_server_exceptions=False)


# ── 4ce327c: the gateway key never travels to Q-Logos ────────────────────

_NAMES = st.sampled_from(
    [
        "authorization",
        UPSTREAM_AUTH_HEADER,
        "x-pqc-signature",
        "cookie",
        "x-api-key",
        "x-forwarded-for",
        "content-type",
        "accept-language",
        "proxy-authorization",
    ]
)


@given(headers=st.dictionaries(_NAMES, st.text(max_size=20)), user=st.text(max_size=20))
def test_4ce327c_only_the_upstream_identity_is_forwarded(headers, user):
    headers["authorization"] = f"Bearer {KEY}"
    headers[UPSTREAM_AUTH_HEADER] = user
    out = _qlogos_upstream_headers(headers)
    assert out.get("authorization", "") == user
    assert set(out) <= {"authorization", "content-type", "accept-language"}
    assert not any(KEY in v for v in out.values())


# ── 0c9f13e: authentication and rate limiting ─────────────────────────────


def _calls(client):
    for route in client.app.routes:
        for method in getattr(route, "methods", None) or ():
            if route.path not in PUBLIC and method not in ("HEAD", "OPTIONS"):
                yield method, route.path.replace("{path:path}", "x").replace(
                    "{job_id}", "x"
                )


def test_0c9f13e_every_other_route_needs_the_key(keyed):
    calls = [c for c in _calls(keyed) if not c[1].startswith(("/docs", "/redoc"))]
    assert len(calls) >= 15
    for method, path in calls:
        assert keyed.request(method, path).status_code == 401, path
        for header in (f"Basic {KEY}", KEY, "bearer", f"bearer {KEY}"):
            r = keyed.request(method, path, headers={"Authorization": header})
            assert r.status_code == 401, (path, header)


@settings(
    deadline=None,
    max_examples=100,
    suppress_health_check=[HealthCheck.function_scoped_fixture],
)
@given(
    token=st.text(
        st.characters(min_codepoint=32, max_codepoint=255), max_size=30
    ).filter(lambda t: t.strip() != KEY)
)
def test_0c9f13e_a_wrong_key_is_refused_whatever_it_contains(keyed, token):
    header = f"Bearer x{token}".encode("latin-1")
    r = keyed.get("/gateway/backends", headers={b"Authorization": header})
    assert r.status_code == 403


@given(
    limit=st.integers(1, 5),
    window=st.integers(1, 10),
    steps=st.lists(
        st.tuples(st.sampled_from("ab"), st.floats(0, 6, allow_nan=False)), max_size=40
    ),
)
def test_0c9f13e_limiter_allows_exactly_limit_per_window(limit, window, steps):
    limiter = _SlidingWindowRateLimiter(max_requests=limit, window_seconds=window)
    now, passed = 1000.0, {"a": [], "b": []}
    clock = server_mod.time.time
    try:
        for client, wait in steps:
            now += wait
            server_mod.time.time = lambda: now  # noqa: B023
            recent = [t for t in passed[client] if t > now - window]
            allowed, remaining, retry_after = limiter.is_allowed(client)
            assert allowed == (len(recent) < limit)
            if allowed:
                passed[client].append(now)
                assert (remaining, retry_after) == (limit - len(recent) - 1, 0)
            else:
                assert recent[0] + window <= now + retry_after
    finally:
        server_mod.time.time = clock


# ── 56b4e1f: browsers are let in by name, never by wildcard ───────────────


@pytest.mark.parametrize("config", [None, "config.json", "device_config.yaml"])
def test_56b4e1f_cors_answers_only_listed_origins(config, monkeypatch):
    monkeypatch.setattr(server_mod, "_GATEWAY_API_KEY", "")
    path = str(ROOT / config) if config else None
    client = TestClient(GatewayServer(config_path=path).app)
    if config:
        text = (ROOT / config).read_text()
        data = json.loads(text) if config.endswith("json") else yaml.safe_load(text)
        assert "*" not in data["server"]["cors_origins"]
    for origin, ok in [
        ("https://bridge.swiftquantum.tech", True),
        ("https://evil.example", False),
        ("https://bridge.swiftquantum.tech.evil.example", False),
        ("null", False),
    ]:
        r = client.get("/health", headers={"Origin": origin})
        assert (r.headers.get("access-control-allow-origin") == origin) is ok
