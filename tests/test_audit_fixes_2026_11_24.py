"""2026-11-24 audit fixes: httpx is a runtime dependency (G1); rate-limit key
behind the ALB and bounded in-memory tables (G3)."""

import re
from pathlib import Path

from gateway_agent.server import (
    GatewayServer,
    _rate_limit_client_id,
    _SlidingWindowRateLimiter,
)

ROOT = Path(__file__).resolve().parent.parent


def _runtime_deps() -> str:
    text = (ROOT / "pyproject.toml").read_text(encoding="utf-8")
    m = re.search(r"^dependencies = \[(.*?)^\]", text, re.S | re.M)
    assert m, "pyproject [project].dependencies not found"
    return m.group(1)


def test_httpx_is_a_runtime_dependency():
    # The Docker image runs `pip install .` (no dev extra); the Q-Logos proxy
    # answered 503 "httpx not installed" without it.
    assert '"httpx' in _runtime_deps()
    reqs = (ROOT / "requirements.txt").read_text(encoding="utf-8")
    assert re.search(r"^httpx", reqs, re.M)


def test_rate_limit_key_uses_alb_appended_hop_from_private_peer():
    assert _rate_limit_client_id("10.0.3.7", "spoofed, 203.0.113.9") == "203.0.113.9"
    assert _rate_limit_client_id("10.0.3.7", "198.51.100.2") == "198.51.100.2"


def test_rate_limit_key_ignores_forwarded_for_from_public_peer():
    assert _rate_limit_client_id("8.8.8.8", "1.2.3.4") == "8.8.8.8"
    assert _rate_limit_client_id("testclient", "1.2.3.4") == "testclient"
    assert _rate_limit_client_id("10.0.3.7", None) == "10.0.3.7"
    assert _rate_limit_client_id(None, "1.2.3.4") == "unknown"


def test_rate_limiter_drops_idle_clients_past_the_cap(monkeypatch):
    rl = _SlidingWindowRateLimiter(max_requests=5, window_seconds=60)
    rl.MAX_TRACKED_CLIENTS = 3
    now = [1000.0]
    monkeypatch.setattr("gateway_agent.server.time.time", lambda: now[0])
    for c in ("a", "b", "c"):
        rl.is_allowed(c)
    now[0] += 120  # a, b, c are now outside the window
    rl.is_allowed("d")
    assert "d" in rl._requests and len(rl._requests) <= 3
    rl.is_allowed("e")
    assert set(rl._requests) <= {"d", "e"}


def test_job_store_keeps_only_the_most_recent():
    server = GatewayServer()
    server.max_stored_jobs = 2
    for i in range(4):
        server._store_job(f"j{i}", {"job_id": f"j{i}"})
    assert list(server._jobs) == ["j2", "j3"]
