# Q-Bridge Gateway Agent

Self-hosted quantum hardware gateway for researchers. The Gateway Agent is a standalone FastAPI server that implements the SwiftQuantum Gateway Protocol, allowing researchers to expose their quantum hardware (or simulators) to the SwiftQuantum ecosystem through a standardized REST API.

## Overview

The Gateway Agent bridges researcher-owned quantum devices with the SwiftQuantum platform. Researchers run this agent alongside their quantum hardware, and the agent handles circuit execution, transpilation, job management, and health monitoring through a uniform API surface.

**Key Features:**
- 13 REST API endpoints conforming to the SwiftQuantum Gateway Protocol (including QEC delegation and a Q-Logos backend proxy; the proxy needs `httpx`, a runtime dependency since v1.6.4 — images built from v1.6.3 or older answer 503 on `/gateway/qlogos/*`)
- Pluggable `DeviceInterface` for connecting any quantum hardware
- Built-in `LocalSimulator` for testing and development
- JSON/YAML configuration with `${ENV_VAR}` placeholder resolution
- CLI tool for server management, status checking, and cloud registration
- Docker support for containerized deployment (an AWS ECS Fargate service exists but is stopped at desiredCount 0; its task def `qbridge-gateway:6` carries v1.6.0, and v1.6.1–1.6.5 are code only)
- Bearer-token auth (one shared `GATEWAY_API_KEY`; no user accounts, no database) + sliding-window rate limiting + restricted CORS

---

## Recent Session Changes (v1.6.5, 2026-12-07 — real QEC decoders, code only)

> **v1.6.5 (2026-12-07, code only — not deployed; as of 2026-12-08 `aws ecs describe-services` returns MISSING for `qbridge-gateway-service`, so the ECS service no longer exists (TD family `qbridge-gateway:1–6` remains). Restarting means creating a new service).** `/gateway/qec/simulate` and
> `/gateway/qec/decode-syndrome` now run `gateway_agent/qec_engine/` — a byte-identical copy of bridge-service 10.4.2's engine
> (`MANIFEST.sha256`): Monte-Carlo error sampling on repetition (d 3–11) or rotated surface (d 3/5/7) codes under
> code-capacity / phenomenological / circuit-level (Stim) noise, decoded by PyMatching MWPM, a Python Union-Find or an exact d=3
> lookup table. The old hash-seeded repetition-chain heuristic is deleted. Unsupported requests → 422. The image also builds the
> vendored sq-qplane Rust extension (`QBRIDGE_UF_BACKEND=rust`, opt-in; default `python`). `/gateway/qec/bb-decoder` is still an
> analytic estimate. `/health` reports `1.6.5`. Results are simulations, not hardware measurements.

## Recent Session Changes (v1.6.4, 2026-11-24 — httpx runtime dep, rate limit behind the ALB, CI lint, code only)

> **v1.6.4 (2026-11-24, code only — service still desired=0).** `httpx` is now a runtime dependency, so the
> Q-Logos proxy works in an image built with `pip install .` (before: 503 "httpx not installed"). The rate
> limiter keys clients by the last `X-Forwarded-For` hop (the one the ALB appends) when the peer is a
> private/loopback address, and by the peer address otherwise; it forgets idle clients past 10,000 tracked, and
> stored job results are capped at the latest 1,000. ruff / black / mypy findings fixed so CI's Code Quality
> job passes (no API change). **258 tests passing** (Python 3.11 and 3.12).

## Recent Session Changes (v1.6.3, 2026-09-25 — claim registry + CI version contract, code only)

> **v1.6.3 (2026-09-25, code only — service still desired=0).** Adds `_marketing/claims.yaml` (9 claims with
> test evidence — what the gateway really computes: seeded numpy statevector sampling, seeded Monte-Carlo
> *repetition*-code QEC, analytic BB threshold estimate; what it does not do: PQC, forwarding the gateway key,
> running open without a key) checked by `scripts/claims-check` in CI, plus a CI step asserting `/health`
> version == `gateway_agent.__version__` == `pyproject.toml` == CHANGELOG head. **253 tests passing.**
> No runtime change; the v1.6.2 deploy prerequisite (`GATEWAY_API_KEY` + `ENVIRONMENT=production`) stands.
>
> Not to be confused with unrelated "Q-BRIDGE" projects elsewhere (see Q-Bridge_Backend README, a717 note).

## Recent Session Changes (v1.6.2, 2026-09-25 — Q-Logos proxy credential separation, code only)

> **v1.6.2 (2026-09-25, code only — deploy queued, service still desired=0).** `/gateway/qlogos/{path}` no
> longer forwards the inbound `Authorization` (gateway API key) to Q-Logos. Send the user's JWT in
> **`X-Upstream-Authorization: Bearer <jwt>`**; the proxy relays it upstream as `Authorization`.
> `X-PQC-*` headers are not relayed. Before re-starting the ECS service the task definition must set
> **`GATEWAY_API_KEY` and `ENVIRONMENT=production`**.
- **250 tests passing** (`pytest`).

## Recent Session Changes (v1.6.1, 2026-09-23 — auth fail-closed by default, code only)

> **v1.6.1 (2026-09-23, code only — not deployed).** Auth now fails closed **by default**: a key-less
> gateway serves delegated endpoints only when `ENVIRONMENT`/`APP_ENV` is **explicitly** one of
> `development`, `dev`, `local`, `test`. Unset or unknown values are treated like production
> (`503 auth_not_configured`; health stays public). The ECS service `qbridge-gateway-service` is at
> **desiredCount 0** (stopped) and still points at task def `qbridge-gateway:6` (image v1.6.0, which
> would run *open* because that task def sets no `ENVIRONMENT`). Do not scale it up before deploying
> ≥ v1.6.1 with `GATEWAY_API_KEY` set.
- **242 tests passing** (`pytest`).

## Previous: (v1.6.0, 2026-07-12 — production fail-closed auth + `/health` in PUBLIC_PATHS)

- **Fail-closed auth on production/staging.** A key-less gateway is now allowed **only** when `ENVIRONMENT` (or the `APP_ENV` fallback) is `development`. On a `production`/`staging` host with an empty `GATEWAY_API_KEY`, every non-public (delegated) endpoint returns **`503 auth_not_configured`** instead of silently serving open; `/gateway/health` and `/health` stay public so the ALB target stays healthy and the misconfiguration is fixable via a task-def update.
- **`/health` added to `PUBLIC_PATHS`.** The sq-unified-alb parity alias `/health` is now public alongside `/gateway/health`, so the 9/9 health matrix keeps passing once auth is enforced.
- **231 tests passing.** Deployed as ECS task def `qbridge-gateway:6` (ARM64) on `qbridge-api.swiftquantum.tech` (commit `86892c8`).
- Note: on the live task def the fail-closed path is **dormant** until `ENVIRONMENT=production` + a `GATEWAY_API_KEY` secret are set — see `DEPLOYMENT_LOG.md`.

---

## Recent Session Changes (v1.4.0, 2026-06-11 — real compute)

- **Real numpy statevector simulator** (not a mock). `LocalSimulator` builds the exact complex statevector from real gate unitaries (H/X/Y/Z/S/T/RX/RY/RZ, CX/CZ/SWAP/CCX) and samples Born-rule outcomes with a **seeded** numpy RNG (same circuit + shots → identical counts). Capped at **20 qubits**. Unsupported gates raise an error — no fabricated output. A Bell circuit yields a reproducible ~50/50 over `{00, 11}`.
- **`/gateway/transpile`** is now a real basis-decomposition pass (SWAP→3×CX etc.) with real gate-count / depth analysis (was a no-op).
- *(Superseded in v1.6.5 by the shared real-decoder engine.)* **QEC is real**: `/gateway/qec/simulate` + `/gateway/qec/decode-syndrome` run a seeded distance-d repetition-code Monte-Carlo (inject X errors → parity-check syndromes → MWPM/union-find/lookup decode → empirical logical error rate). All `random.*` removed.
- **`/gateway/qec/bb-decoder`** is an honest, deterministic **analytic** qLDPC threshold estimate for the 4 BB families — `method = analytic_threshold_estimate`, with a `notes` field stating it is **NOT** a full BP-OSD Monte-Carlo.
- **numpy>=1.24** added as a hard dependency. **221 tests passing.**
- Deployed as ECS task def `qbridge-gateway:4` (ARM64) on `qbridge-api.swiftquantum.tech`.
- **AWS ECS Fargate service (region ap-northeast-2) behind shared `sq-unified-alb` — currently stopped (desiredCount 0, 2026-09-23).**
- **`/health` alias** present (second decorator on `health_check`) so `qbridge-api` passes the 9/9 sq-unified-alb health matrix.
- **Q-Logos backend proxy** (`ANY /gateway/qlogos/{path:path}`) pass-through. v1.6.2: `Authorization` = gateway key (never forwarded); user JWT in `X-Upstream-Authorization` → upstream `Authorization`.
- **GatewayAuthRateLimitMiddleware**: Bearer token auth + sliding-window rate limiter (60 req/min default; client keyed by the last `X-Forwarded-For` hop behind a private-address proxy since v1.6.4)
- **CORS restricted**: `["*"]` → swiftquantum.tech domains (+ localhost) only
- **allow_methods**: GET/POST/OPTIONS only
- **GATEWAY_API_KEY**: Env var + config file support; disabled (dev mode) when key empty
- **hmac.compare_digest**: Constant-time comparison for security
- **PUBLIC_PATHS** (no auth): `/gateway/health`, `/docs`, `/openapi.json`

---

## Quick Start

### Install

```bash
# From PyPI
pip install qbridge-gateway

# From source
git clone https://github.com/Minapak/qbridge-gateway.git
cd qbridge-gateway
pip install -e .
```

### Initialize Config

```bash
qbridge-gateway init --config=config.json
```

### Configure

Edit `config.json` to match your hardware setup:

```json
{
  "server": {
    "name": "my_lab_gateway",
    "id": "gw_001",
    "host": "0.0.0.0",
    "port": 8090
  },
  "device": {
    "name": "my_qpu",
    "num_qubits": 20,
    "technology": "superconducting",
    "connectivity": "grid",
    "supported_gates": ["h", "cx", "rx", "ry", "rz", "x", "y", "z", "measure"],
    "max_shots": 100000
  }
}
```

### Run

```bash
# Using the CLI
qbridge-gateway start --config=config.json

# Using Python directly
python -c "
from gateway_agent.server import GatewayServer
server = GatewayServer(config_path='config.json')
server.start(host='0.0.0.0', port=8090)
"
```

### Docker

```bash
# Build
docker build -t qbridge/gateway:latest .

# Run
docker run -d -p 8090:8090 \
  -v ./config.json:/app/config.json \
  qbridge/gateway:latest
```

### Verify

```bash
# Check server health
qbridge-gateway status --url http://localhost:8090

# Or with curl
curl http://localhost:8090/gateway/health
```

---

## Endpoint Documentation

The Gateway Agent exposes 13 REST API endpoints under the `/gateway/` prefix:

| Endpoint | Method | Description |
|----------|--------|-------------|
| `/gateway/health` (+ `/health` alias) | GET | Health check with uptime, device status, and protocol version |
| `/gateway/backends` | GET | List available quantum backends with qubit count, gates, and status |
| `/gateway/execute` | POST | Execute a quantum circuit on the device |
| `/gateway/transpile` | POST | Transpile a circuit for device-native gates |
| `/gateway/job/{job_id}` | GET | Get job status and results by job ID |
| `/gateway/job/{job_id}/cancel` | POST | Returns `cancelled: true` for a known job id (404 otherwise). Execution is synchronous, so the job has already finished and nothing is actually stopped |
| `/gateway/providers` | GET | List provider information (type, technology, backends) |
| `/gateway/message` | POST | Handle generic gateway protocol messages |
| `/gateway/qec/simulate` | POST | Monte-Carlo + real decoders (PyMatching MWPM / Union-Find / d=3 lookup) on repetition and surface codes — shared engine with bridge-service (v1.6.5) |
| `/gateway/qec/decode-syndrome` | POST | Decodes one syndrome grid with a real decoder ((d+1)×(d+1) surface layout) (v1.6.5) |
| `/gateway/qec/bb-decoder` | POST | Honest analytic BB qLDPC threshold estimate (4 families: bb_72_12_6, bb_90_8_10, bb_144_12_12, bb_288_12_18; not a full BP-OSD sim) |
| `/gateway/qlogos/{path:path}` | ANY | Q-Logos backend pass-through proxy (GET/POST/PUT/PATCH/DELETE) |

### POST /gateway/execute

Execute a quantum circuit on the real numpy statevector engine. The Bell
circuit below produces a reproducible ~50/50 over `{00, 11}` (seeded RNG).

**Request Body:**
```json
{
  "circuit": {
    "num_qubits": 2,
    "gates": [
      {"gate": "h", "qubits": [0]},
      {"gate": "cx", "qubits": [0, 1]},
      {"gate": "measure", "qubits": [0]},
      {"gate": "measure", "qubits": [1]}
    ]
  },
  "shots": 1024,
  "backend": "",
  "options": {}
}
```

**Response:**
```json
{
  "job_id": "sim_a1b2c3d4",
  "counts": {"00": 512, "11": 512},
  "shots": 1024,
  "execution_time_ms": 2.34,
  "success": true,
  "backend": "local_simulator",
  "provider": "custom",
  "server": "researcher_gateway",
  "metadata": {"simulator": "local_simulator", "evidence_hash": "sha256..."}
}
```

---

## Configuration Reference

The gateway supports both JSON (`config.json`) and YAML (`device_config.yaml`) configuration files.

```json
{
  "server": {
    "name": "researcher_gateway",
    "id": "gw_001",
    "host": "0.0.0.0",
    "port": 8090,
    "cors_origins": ["*"]
  },
  "device": {
    "name": "local_simulator",
    "num_qubits": 20,
    "technology": "simulator",
    "connectivity": "full",
    "supported_gates": ["h", "x", "y", "z", "cx", "rx", "ry", "rz", "measure"],
    "max_shots": 1000000
  },
  "auth": {
    "enabled": false,
    "token": "${GATEWAY_AUTH_TOKEN}"
  },
  "registration": {
    "auto_register": false,
    "swiftquantum_url": "https://api.swiftquantum.tech",
    "api_key": "${SWIFTQUANTUM_API_KEY}"
  }
}
```

**Environment Variable Resolution:** Any value in the format `${ENV_VAR}` is automatically resolved from the corresponding environment variable at startup.

---

## Custom Device Interface

To connect your own quantum hardware, implement the `DeviceInterface` abstract base class:

```python
from gateway_agent.device_interface import DeviceInterface, DeviceInfo, ExecutionResult

class MyLabDevice(DeviceInterface):
    def get_device_info(self) -> DeviceInfo:
        return DeviceInfo(
            name="my_lab_qpu", num_qubits=5,
            technology="superconducting", connectivity="linear",
            supported_gates=["h", "cx", "rx", "ry", "rz", "measure"],
            max_shots=10000,
        )

    def execute(self, circuit, shots, options=None):
        # Connect to your hardware here
        return ExecutionResult(job_id="lab_001", counts={"00": 512, "11": 512},
                               shots=shots, execution_time_ms=2.3, success=True)

    def get_status(self):
        return {"status": "online", "device": "my_lab_qpu", "num_qubits": 5}
```

```python
from gateway_agent.server import GatewayServer
device = MyLabDevice()
server = GatewayServer(config_path="config.json", device=device)
server.start(host="0.0.0.0", port=8090)
```

---

## CLI Reference

```bash
# Generate config file
qbridge-gateway init [--config PATH] [--force]

# Start the gateway server
qbridge-gateway start [--config PATH] [--host HOST] [--port PORT] [--reload] [--log-level LEVEL]

# Check server status
qbridge-gateway status [--url URL]

# Register with SwiftQuantum cloud
qbridge-gateway register --url API_URL [--token TOKEN] [--config PATH]
```

---

## Dependencies

| Package | Version | Purpose |
|---------|---------|---------|
| fastapi | >=0.104.0 | REST API framework |
| uvicorn | >=0.24.0 | ASGI server |
| pydantic | >=2.0.0 | Request/response validation |
| pyyaml | >=6.0 | YAML configuration parsing |
| numpy | >=1.24.0 | Statevector simulator + QEC engine |
| stim | >=1.14,<2 | QEC circuit-level noise (memory circuit + detector error model) (v1.6.5) |
| pymatching | >=2.2,<3 | QEC MWPM decoder (v1.6.5) |
| httpx | >=0.25 | Q-Logos proxy upstream client (runtime dependency since v1.6.4) |

**Python:** >=3.10

---

## Production Deployment (AWS ECS Fargate)

The gateway has an **AWS ECS Fargate** service, currently **stopped (desiredCount 0)**; its task def `qbridge-gateway:6` carries the v1.6.0 build deployed 2026-07-12. v1.6.1–1.6.4 (2026-09-23 → 2026-11-24) are committed but not deployed; v1.6.5 (2026-12-07) is in the working tree, not committed or deployed. Deploy path: local `docker buildx` (linux/arm64) → ECR → new task def revision → `aws ecs update-service` (see `OPS.md`); GitHub Actions is not the deploy path (CI only, and Actions is currently billing-blocked).

- **Region / account**: ap-northeast-2 / 470485006174
- **Cluster**: `swiftquantum-production-cluster`
- **ECR repo**: `swiftquantum/qbridge-gateway` (ARM64, 256 CPU / 512 MB, 1 task)
- **ECS service**: `qbridge-gateway-service` · task def `qbridge-gateway:6` (v1.6.0; `:4` was the v1.4.0 real-compute build)
- **ALB**: `sq-unified-alb` → target group `uni-qbridge-gw-tg` (port 8090), healthcheck `/gateway/health`, listener rule priority 21 for host `qbridge-api.swiftquantum.tech` (the `qbridge.swiftquantum.tech` host serves the web app via `uni-bridge-web-tg`)
- **Logs**: CloudWatch log group `/ecs/qbridge-gateway` (30-day retention)
- **Env**: `QLOGOS_BACKEND_URL=https://qlogos-api.swiftquantum.tech`

---

## License

MIT License

## Release Distribution (1.6.0)

Latest released version is **v1.6.0** (2026-07-12, production fail-closed auth +
`/health` in PUBLIC_PATHS, ECS `qbridge-gateway:6`). Build artifacts produced by
`python3 -m build` are staged on S3 (currently still the 1.3.0 packaging
artifacts — the S3 bundle has not been re-cut for 1.6.0):

- `s3://sq-gateway-releases/gateway/qbridge_gateway-1.3.0-py3-none-any.whl`
- `s3://sq-gateway-releases/gateway/qbridge_gateway-1.3.0.tar.gz`
- `s3://sq-gateway-releases/gateway/latest` (alias for the wheel)

PyPI publish requires the maintainer's API token —
`twine upload dist/qbridge_gateway-*` from
`~/Desktop/WORK/qbridge-gateway/`.

iOS / macOS Q-Bridge app pairs with a running gateway agent via
OTP/QR (Settings → Gateway, v9.14.1). After PyPI publish, end-users
can `pip install qbridge-gateway`, run the agent, and pair without
any further setup.
