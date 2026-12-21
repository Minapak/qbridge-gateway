# Gateway Agent Architecture

**Version:** 1.6.5 (real QEC decoder engine shared with bridge-service; real numpy statevector; auth fail-closed by default; httpx runtime dependency; ALB-aware rate limit — code only, no ECS service deployed) | **Last Updated:** 2026-12-07

## Overview

The Gateway Agent is a FastAPI REST device gateway that bridges the SwiftQuantum ecosystem with quantum hardware backends (or simulators). It provides provider discovery, backend management, real circuit execution, QEC delegation, and a Q-Logos backend pass-through proxy. It is not currently deployed (`aws ecs describe-services` answers MISSING for `qbridge-gateway-service`, checked 2026-12-22); the last deployed build is v1.6.0, behind the shared `sq-unified-alb`. It has no database and no user accounts: callers authenticate with one shared API key.

As of **v1.4.0 (2026-06-11)** the compute paths are no longer mocked. The `LocalSimulator` is a real dense numpy statevector engine; since **v1.6.5** QEC runs the real decoder engine shared with bridge-service (before: a seeded repetition-code heuristic), and the BB qLDPC endpoint is an honest deterministic analytic threshold estimate (clearly labelled, not a full BP-OSD simulation).

## Compute Engines (v1.4.0)

### Real statevector simulator (`device_interface.py` → `LocalSimulator`)
- Builds the exact complex statevector on `|0…0⟩` by applying real numpy gate unitaries: H, X, Y, Z, S, Sdg, T, Tdg, RX/RY/RZ (with angle), CX/CNOT, CZ, SWAP, CCX/Toffoli; measure/barrier/id are no-ops for state evolution.
- Little-endian bit ordering (qubit 0 = least-significant bit of the basis index).
- Computes Born-rule `|amplitude|²` probabilities and samples `shots` outcomes with a numpy RNG **seeded** from the SHA-256 of a canonical JSON encoding of `{circuit, shots}` → reproducible (same circuit + shots = identical counts).
- Capped at **20 qubits** (`MAX_STATEVECTOR_QUBITS`; a 20-qubit complex128 statevector is ≈16 MB). Unsupported gates raise `ValueError` — no fabricated output.
- `transpile()` is a real basis-decomposition pass (SWAP → 3×CX, Sdg/Tdg → RZ, CNOT → CX) that reports real single-/two-qubit gate counts, basis-gate list, and depth (greedy per-qubit layering).

### QEC engine (`gateway_agent/qec_engine/`, v1.6.5)
- Byte-identical copy of Q-Bridge_Backend `app/qec_engine/` (engine 1.0.0), pinned by `MANIFEST.sha256` and `tests/test_qec_engine_gateway.py`.
  Change both copies together.
- Codes: repetition (d 3–11), rotated surface (d 3/5/7). Noise: code-capacity, phenomenological, circuit-level (Stim memory circuit + DEM).
- Decoders run on every sampled syndrome: PyMatching MWPM, `PythonUnionFindCore` (growth, merge, peeling; `QBRIDGE_UF_BACKEND=rust` →
  sq-qplane `UnionFindCore`, compiled into the image from `vendor/sq-qplane/`), exact lookup (≤12 detectors, d=3).
- Seeded (sha256 of the request unless `seed` is given), Wilson 95 % interval, work cap `QEC_MAX_WORK` (default 15,000,000).
- `server.py` `_qec_simulate_payload` / `_qec_decode_payload` validate the body (422 on unsupported combinations) and call the engine via
  `asyncio.to_thread`. Responses = bridge-service 10.4.2 schema + `delegated`, `server`. The v1.4.0 repetition-chain heuristic
  (`_qec_monte_carlo`, `_qec_seed`) was deleted in v1.6.5.

### Honest BB analytic model (`server.py` → `/gateway/qec/bb-decoder`)
- Bivariate-Bicycle qLDPC analysis for 4 families: `bb_72_12_6`, `bb_90_8_10`, `bb_144_12_12`, `bb_288_12_18`.
- **Deterministic analytic** sub-threshold scaling `p_L = 0.03·(p/p_th)^ceil(d/2)`, accumulated over `rounds` (saturating toward 0.5 above threshold). Example: `bb_144_12_12` at `p=0.001` (bp_osd, d=12, p_th=0.0110) → per-round `p_L ≈ 1.6934e-08` (`1.69342e-07` over 10 rounds).
- Response carries `method = "analytic_threshold_estimate"` and a `notes` field stating it is **NOT** a full BP-OSD Monte-Carlo. Full-name-only validation: short forms / unknown families → 400.
- Requires `numpy>=1.24` (hard dependency).

## Architecture

```
+-------------------------------------------------------------+
|                    Gateway Agent                              |
+-------------------------------------------------------------+
|                                                              |
|  +--------------+  +--------------+  +------------------+   |
|  |  Provider     |  |  Backend     |  |  Job Execution   |   |
|  |  Discovery    |  |  Management  |  |  Engine          |   |
|  |  - List       |  |  - List      |  |  - Submit        |   |
|  |  - Filter     |  |  - Status    |  |  - Execute       |   |
|  |  - Resolve    |  |  - Health    |  |  - Monitor       |   |
|  +--------------+  +--------------+  +------------------+   |
|                                                              |
|  +------------------------------------------------------+    |
|  |              Device Configuration                     |    |
|  |  - JSON/YAML config (config.json or device_config.yaml)|    |
|  |  - Provider type, endpoint, auth token                |    |
|  |  - Protocol (REST)                                    |    |
|  |  - Qubit count, native gate set, topology             |    |
|  +------------------------------------------------------+    |
|                                                              |
+-------------------------------------------------------------+
                            |
                            v
+-------------------------------------------------------------+
|                  Quantum Hardware Backends                    |
+----------+----------+----------+-----------+----------------+
|   IBM    |   IonQ   | Rigetti  |Quantinuum |  Custom Lab    |
+----------+----------+----------+-----------+----------------+
```

## QEC Delegation Flow (v8.1.0)

```
┌──────────┐  HTTPS   ┌──────────────────┐  HTTP   ┌──────────────────┐
│ iOS App  │ ────────▶│ Fargate Backend  │ ───────▶│  Gateway Agent   │
│(Q-Bridge)│          │ (routing layer)  │         │  (computation)   │
└──────────┘          └──────────────────┘         │                  │
                                                   │ /qec/simulate    │
                                                   │ /qec/decode      │
                                                   │ /qec/bb-decoder  │
                                                   └──────────────────┘
```

Gateway Agent serves as the **real computation engine** for the Q-Bridge backend (bridge-service). The backend delegates to this gateway via the `QUANTUMBRIDGE_GATEWAY_URL` env var (pointing at `qbridge-api.swiftquantum.tech`); it does not compute QEC/BB locally. The gateway runs:
- **QEC Simulation** (v1.6.5): Monte-Carlo + PyMatching MWPM / Union-Find / d=3 lookup on repetition and surface codes — the same engine as bridge-service 10.4.2
- **Syndrome Decoding**: deterministic single-syndrome decode with correction proposals
- **BB Code Decoding**: honest deterministic **analytic** qLDPC threshold estimate (4 code families) — explicitly labelled, NOT a full BP-OSD Monte-Carlo

## API Endpoints

| Endpoint | Method | Description |
|----------|--------|-------------|
| `/gateway/providers` | GET | List available quantum providers |
| `/gateway/backends` | GET | List available backends |
| `/gateway/execute` | POST | Execute quantum job on backend |
| `/gateway/transpile` | POST | Transpile circuit for device-native gates |
| `/gateway/job/{job_id}` | GET | Get job status and results |
| `/gateway/job/{job_id}/cancel` | POST | Returns `cancelled: true` for a known job id (404 otherwise); execution is synchronous, so nothing is actually stopped |
| `/gateway/qec/simulate` | POST | Monte-Carlo + real decoders (shared engine, v1.6.5) |
| `/gateway/qec/decode-syndrome` | POST | Real decoder on one syndrome grid (v1.6.5) |
| `/gateway/qec/bb-decoder` | POST | Honest analytic BB qLDPC threshold estimate |
| `/gateway/qlogos/{path:path}` | ANY | Q-Logos backend pass-through proxy (needs `httpx`, a runtime dependency since v1.6.4); a `.` or `..` path segment is 400 |
| `/gateway/message` | POST | Generic gateway protocol message |

> Note: there is no `/gateway/submit` endpoint — job submission is done via `/gateway/execute`.

## Configuration

### Device Config (`device_config.yaml`)
```yaml
devices:
  - name: "device_name"
    provider: "custom"
    endpoint: "https://..."
    auth_token: "..."
    protocol: "rest"
    qubits: 20
    native_gates: ["h", "x", "y", "z", "cx", "rx", "ry", "rz", "measure"]
    topology: "full"
```

### Environment Variables (read by `gateway_agent/server.py`)
- `GATEWAY_API_KEY` — the shared Bearer key (empty → see auth rules below)
- `ENVIRONMENT` (fallback `APP_ENV`) — only `development`/`dev`/`local`/`test` allow an empty key
- `QLOGOS_BACKEND_URL` — Q-Logos proxy upstream (default `https://qlogos-api.swiftquantum.tech`)
- `QLOGOS_PROXY_TIMEOUT_SEC` — proxy timeout (default `10.0`)
- Any `${ENV_VAR}` placeholder in the JSON/YAML config is resolved at startup. `.env.example` also lists
  `GATEWAY_AUTH_TOKEN`, `SWIFTQUANTUM_API_KEY`, `CUSTOM_HARDWARE_URL` for config placeholders and CLI registration.

## Auth & Rate Limiting Middleware

```
Request → GatewayAuthRateLimitMiddleware
           ├── Bearer token validation (hmac.compare_digest, constant-time)
           ├── Sliding-window rate limiter (60 req/min default, configurable)
           └── CORS: swiftquantum.tech domains (+ localhost) only, GET/POST/OPTIONS
```

- **GATEWAY_API_KEY**: Loaded from environment variable or config file. An empty key is permitted only when `ENVIRONMENT`/`APP_ENV` is explicitly `development`/`dev`/`local`/`test` (v1.6.1; before that an *unset* environment counted as development); in every other case — production, staging, unknown or unset — an empty key **fails closed** — every non-public (delegated) endpoint returns `503 auth_not_configured` while health stays public (v1.6.0). The environment is read from `ENVIRONMENT` (or the `APP_ENV` fallback).
- **Rate limit**: 60 requests/minute default, configurable per deployment. Client key (v1.6.4): the last `X-Forwarded-For` entry (the hop the ALB appends) when the direct peer is a private/loopback address, otherwise the peer address. The in-memory limiter drops idle clients once it tracks more than 10,000; stored job results keep the latest 1,000.
- **CORS**: Restricted from `["*"]` to swiftquantum.tech production domains (+ localhost)
- **Allowed methods**: GET, POST, OPTIONS only (CORS)
- **PUBLIC_PATHS** (no auth): `/gateway/health`, `/health`, `/docs`, `/openapi.json` (the `/health` alias was added to PUBLIC_PATHS in v1.6.0 so the sq-unified-alb health matrix keeps passing once auth is enforced)

## Production Deployment (AWS ECS Fargate)

Nothing runs in production now: `aws ecs describe-services` answers MISSING for `qbridge-gateway-service` (checked 2026-12-22). When deployed it ran on AWS ECS Fargate, region ap-northeast-2, account 470485006174, as drawn below. The last deployed release is v1.6.0, task def `qbridge-gateway:6` on 2026-07-12 (the v1.4.0 real-compute build shipped earlier as `qbridge-gateway:4` on 2026-06-11). v1.6.1–1.6.5 are code only. A new service needs ≥ v1.6.1 with `GATEWAY_API_KEY` and `ENVIRONMENT=production` set.

```
qbridge-api.swiftquantum.tech ──▶ sq-unified-alb (listener rule priority 21)
                                       │
                                       ▼  uni-qbridge-gw-tg (port 8090, hc /gateway/health)
                                  ECS service qbridge-gateway-service
                                  (cluster swiftquantum-production-cluster)
                                  task def qbridge-gateway:6 · ARM64 256 CPU / 512 MB · service MISSING (2026-12-22)
                                       │  image: ECR swiftquantum/qbridge-gateway
                                       ▼
                                  CloudWatch /ecs/qbridge-gateway (30d)
```

- The `qbridge.swiftquantum.tech` host routes the web app via `uni-bridge-web-tg`.
- A `/health` alias is registered so `qbridge-api` passes the 9/9 sq-unified-alb health matrix.
- Env: `QLOGOS_BACKEND_URL=https://qlogos-api.swiftquantum.tech` (used by the `/gateway/qlogos/{path}` proxy).
- The Q-Bridge backend (bridge-service) reaches this gateway via `QUANTUMBRIDGE_GATEWAY_URL` for QEC/BB delegation.

---

## Integration

The Gateway Agent integrates with:
- **SwiftQuantumBackend**: Registered as gateway router in main.py
- **Q-Bridge iOS App**: Consumed via QBJobService gateway endpoints
- **QuantumBridge**: Plugin-based hardware tools integration
- **swiftquantum-java**: HardwareConfigAdapter interface
- **swiftquantum-link-python**: XanaduHUDAdapter for photonic backends
