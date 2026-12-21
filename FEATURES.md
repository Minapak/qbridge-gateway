# Gateway Agent Features

**Version:** 1.6.5 (real QEC decoder engine shared with bridge-service, code only; real numpy compute; auth fail-closed by default; Q-Logos proxy credential separation; claim registry + CI version contract; httpx runtime dependency; ALB-aware rate limit — code only, no ECS service deployed) | **Last Updated:** 2026-11-24

## Core Features

### Provider Discovery
- Dynamic quantum provider listing
- Provider metadata (technology, connectivity, native gates)
- Pluggable `DeviceInterface` with a built-in `LocalSimulator`; researchers attach their own hardware backend

### Backend Management
- Backend listing with status monitoring
- Health check and connectivity testing
- Qubit count and topology information
- Native gate set reporting

### Job Execution
- **Real quantum circuit execution** on the connected backend (`/gateway/execute`). The built-in `LocalSimulator` is a real dense numpy statevector engine: it applies real gate unitaries (H/X/Y/Z/S/T/RX/RY/RZ, CX/CZ/SWAP/CCX), computes Born-rule probabilities, and samples outcomes with a **seeded** numpy RNG (same circuit + shots → identical counts). Capped at **20 qubits**; unsupported gates raise an error rather than fabricating output. A Bell circuit yields a reproducible ~50/50 over `{00, 11}`.
- **Real transpilation** (`/gateway/transpile`): a basis-decomposition pass (SWAP → 3×CX, etc.) reporting real gate counts and circuit depth — not a no-op passthrough.
- Job status monitoring and result retrieval (the latest 1,000 jobs are kept in memory). The cancel route only acknowledges a known job id: execution is synchronous, so the job has already finished
- REST API over FastAPI

### Q-Logos Proxy
- `ANY /gateway/qlogos/{path}` pass-through proxy to the Q-Logos backend. v1.6.2: the gateway API key in `Authorization` is never forwarded; the caller's Q-Logos JWT goes in `X-Upstream-Authorization` and is sent upstream as `Authorization`; only `Content-Type`/`Accept-Language` are relayed (no `X-PQC-*`).
- Forwards GET/POST/PUT/PATCH/DELETE to `QLOGOS_BACKEND_URL` (added v1.4.0)
- Uses `httpx`, a runtime dependency since v1.6.4; images built from v1.6.3 or older answer 503 "httpx not installed"

### Device Configuration
- JSON/YAML-based device configuration
- `${ENV_VAR}` placeholder resolution at startup
- Dynamic device discovery

### QEC Delegation (real decoders, v1.6.5)
- **QEC simulation** (`/gateway/qec/simulate`): Monte-Carlo error sampling + real decoding — PyMatching MWPM, Python Union-Find (optional sq-qplane
  Rust core via `QBRIDGE_UF_BACKEND=rust`), exact d=3 lookup — on repetition (d 3–11) and rotated surface (d 3/5/7) codes under code-capacity,
  phenomenological or circuit-level (Stim) noise. Same engine and fields as bridge-service 10.4.2 (+ `delegated`, `server`); seeded; Wilson 95 %
  interval; work cap. Unsupported combinations → 422. A simulation, not a hardware measurement.
- **Syndrome decoding** (`/gateway/qec/decode-syndrome`): decodes one grid ((d+1)×(d+1) for the surface code) with a real decoder and checks the
  correction reproduces the syndrome.
- **BB Code decoding**: honest, **deterministic analytic** qLDPC threshold estimate (`/gateway/qec/bb-decoder`) for 4 families (bb_72_12_6, bb_90_8_10, bb_144_12_12, bb_288_12_18). Uses `p_L = 0.03·(p/p_th)^ceil(d/2)` accumulated over rounds; the response carries `method = analytic_threshold_estimate` and a `notes` field stating it is **NOT** a full BP-OSD Monte-Carlo. Full-name-only validation (short forms → 400).
- 6 protocol MessageTypes for QEC communication via `/gateway/message`
- The Q-Bridge backend (bridge-service) delegates this compute to the gateway via `QUANTUMBRIDGE_GATEWAY_URL`

## API Reference

| Endpoint | Method | Description | Auth Required |
|----------|--------|-------------|---------------|
| `/gateway/health` (+ `/health` alias) | GET | Health check | No (public) |
| `/gateway/providers` | GET | List providers | Yes |
| `/gateway/backends` | GET | List backends | Yes |
| `/gateway/execute` | POST | Execute job | Yes |
| `/gateway/transpile` | POST | Transpile circuit | Yes |
| `/gateway/job/{job_id}` | GET | Job status | Yes |
| `/gateway/job/{job_id}/cancel` | POST | Acknowledge cancel (job already finished) | Yes |
| `/gateway/qec/simulate` | POST | Monte-Carlo + real decoders (v1.6.5) | Yes |
| `/gateway/qec/decode-syndrome` | POST | Real decoder on one syndrome grid (v1.6.5) | Yes |
| `/gateway/qec/bb-decoder` | POST | Honest analytic BB qLDPC estimate (not BP-OSD) | Yes |
| `/gateway/qlogos/{path}` | ANY | Q-Logos proxy | Yes |
| `/gateway/message` | POST | Protocol message | Yes |

> There is no `/gateway/submit` endpoint; use `/gateway/execute`.

## Supported Providers

Hardware is connected through a single pluggable `DeviceInterface` exposed over
the REST API. Any of the technologies below can be wired in by implementing that
interface; the gateway itself speaks REST.

| Provider | Technology | Protocol |
|----------|-----------|----------|
| IBM Quantum | Superconducting | REST (via DeviceInterface) |
| IonQ | Trapped Ion | REST (via DeviceInterface) |
| Rigetti | Superconducting | REST (via DeviceInterface) |
| Quantinuum | QCCD | REST (via DeviceInterface) |
| Custom Lab | Configurable | REST (via DeviceInterface) |
| Xanadu | Photonic (CV) | REST (via DeviceInterface) |
| Local Simulator | Built-in | In-process |

### Auth & Rate Limiting
- **GatewayAuthRateLimitMiddleware**: Bearer token authentication with sliding-window rate limiter
- CORS restricted to swiftquantum.tech domains (+ localhost; previously `["*"]`)
- Allowed methods: GET, POST, OPTIONS only
- 60 req/min default rate limit, configurable; behind the ALB the client is the last `X-Forwarded-For` hop (only trusted from a private/loopback peer, v1.6.4); idle clients are evicted past 10,000 tracked
- GATEWAY_API_KEY support via env var and config file; empty key allowed only when `ENVIRONMENT` is explicitly `development`/`dev`/`local`/`test` (v1.6.1). Any other value, including unset, **fails closed** — delegated endpoints return `503 auth_not_configured`, health stays public (v1.6.0)
- hmac.compare_digest constant-time token comparison
- Public paths (no auth): `/gateway/health`, `/health`, `/docs`, `/openapi.json`

### Production Deployment (v1.6.0)
- Not currently deployed (`aws ecs describe-services` answers MISSING for `qbridge-gateway-service`, checked 2026-12-22). Task def `:6` carries the v1.6.0 build that ran from 2026-07-12; v1.6.1–1.6.5 are code only
- Cluster `swiftquantum-production-cluster`, service `qbridge-gateway-service`, task def `qbridge-gateway:6` (ARM64, 256 CPU / 512 MB)
- Behind `sq-unified-alb` (target group `uni-qbridge-gw-tg`, port 8090) for host `qbridge-api.swiftquantum.tech`
- `/health` alias present for the 9/9 sq-unified-alb health matrix
- Hard dependencies: `numpy>=1.24` (statevector + QEC compute), `httpx>=0.25` (Q-Logos proxy, since v1.6.4)

## Integration Points

- SwiftQuantumBackend gateway router
- Q-Bridge iOS QBJobService
- QuantumBridge hardware tools plugin
- swiftquantum-java HardwareConfigAdapter
- swiftquantum-link-python XanaduHUDAdapter
