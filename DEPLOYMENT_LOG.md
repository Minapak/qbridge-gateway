## 2026-12-07 — v1.6.5 — ⏳ **PENDING — 코드 전용, 배포 안 됨** (ECS 서비스 없음)

- **상태**: `main` 에 커밋됨, 미배포. `qbridge-gateway-service` 는 존재하지 않는다(`describe-services` MISSING, 2026-12-22 확인). 마지막 TD 는 `qbridge-gateway:6`(v1.6.0). 이 항목은 배포를 뜻하지 않는다.
- **기대값(재가동할 경우)**: `/gateway/health`·`/health` → `"version": "1.6.5"`.
- **변경**: QEC 엔드포인트가 bridge-service 10.4.2 와 같은 실제 디코더 엔진 사용(휴리스틱 삭제), 이미지에 stim/pymatching 휠 단계 + sq-qplane Rust 단계.
- **재가동 전제(변경 없음)**: 사용자 결정 필요(2026-12-07 메모 §0.2). TD 에 `GATEWAY_API_KEY` 시크릿 + `ENVIRONMENT=production`. TD 는 0.25 vCPU / 512 MB — QEC 최악 요청 시간은 미측정(0.5 vCPU 에서 3.8 s).
- 결과: _(재가동 시 기입)_

## 2026-09-23 — v1.6.1 코드 전용 (배포 없음 · 서비스 desired=0 유지)

- **커밋**: v1.6.1 fail-closed 기본값(아래 CHANGELOG). main 푸시만 수행.
- **배포**: 하지 않음. `qbridge-gateway-service` 는 desiredCount **0** / running 0, 서비스 TD 는 여전히 `qbridge-gateway:6`
  (이미지 `86892c8-arm64-20260712-121236`, v1.6.0) — 2026-09-23 `aws ecs describe-services` 로 확인.
- **주의**: `:6` 은 `ENVIRONMENT` 미설정이라 v1.6.0 코드가 dev-open 으로 동작한다. 서비스를 다시 켜려면 먼저 v1.6.1 이미지로
  새 TD 를 만들고 `GATEWAY_API_KEY` 시크릿(+ 선택적으로 `ENVIRONMENT=production`)을 넣을 것.

## 2026-07-12 — v1.6.0 배포 (ECS `qbridge-gateway:6`) — production fail-closed 인증(휴면) + /health parity alias

- **버전** `1.6.0`, 커밋 `86892c8` (main). 이미지 `swiftquantum/qbridge-gateway:86892c8-arm64-20260712-121236` (linux/arm64).
- **변경**: ① 빈 `GATEWAY_API_KEY` 시 인증 비활성이 전 환경에 적용되던 것을 수정 — key-less 운영은 `ENVIRONMENT/APP_ENV=development`에서만 허용, production/staging은 fail-closed(위임 엔드포인트 503 `auth_not_configured`). ② `/health`를 `/gateway/health`와 함께 공개 경로에 추가(sq-unified-alb parity, 인증 강제 시에도 헬스 매트릭스 유지). Test 231 passing.
- **배포**: 직접 AWS(GitHub Actions 미사용). `docker buildx --platform linux/arm64 --push` → ECR → task-def `:5` clone+image-swap → **`:6`** → `update-service qbridge-gateway-service` → `wait services-stable` **OK** (1/1).
- **검증**: rollout **COMPLETED** · `qbridge-api.swiftquantum.tech/gateway/health` **200** `version:1.6.0` · 신규 `/health` alias **200**.
- **중요(휴면 상태·사람 조치 필요)**: 라이브 task-def(`:6`)에 `ENVIRONMENT`도 `GATEWAY_API_KEY`도 미설정 → 코드상 dev 판정 → **fail-closed 인증은 아직 비활성(dev-open)**. 실제 활성화하려면 (a) `qbridge-gateway` task-def에 `ENVIRONMENT=production` + `GATEWAY_API_KEY` 시크릿, (b) `swiftquantum-bridge-service` task-def에 동일 `GATEWAY_API_KEY`(registry.py가 Bearer로 전송) 를 함께 설정해야 함. 비파괴 배포(현재는 종전과 동일 동작).

# Gateway Agent 배포 기록 가이드

## 2026-06-11 — v1.4.0 real-compute deploy (ECS `qbridge-gateway:4`)

Shipped the real-compute build: real numpy statevector simulator + real QEC
repetition-code Monte-Carlo + honest analytic BB qLDPC estimate. git HEAD
`5d294da`, pyproject `1.4.0`. All bare `random.*` removed from compute paths;
`numpy>=1.24` added as a hard dependency. Test suite: **221 passing** (5 tests
that asserted the old mock behaviour updated to assert the real behaviour).

Steps performed:
  1. `docker buildx build --platform linux/arm64` → pushed to ECR
     `swiftquantum/qbridge-gateway` (ARM64).
  2. Registered a new task def revision → **`qbridge-gateway:4`**, pointing the
     service at the new image.
  3. `aws ecs update-service … --force-new-deployment` → rollout to
     `services-stable`.

Post-deploy verification (2026-06-11):
  - `GET https://qbridge-api.swiftquantum.tech/gateway/health` → **200**.
  - **Bell execute live-verified**: `POST /gateway/execute` with `H 0; CX 0,1`
    returned counts over `{00, 11}` only at ~50/50, reproducible across
    identical requests (seeded RNG).
  - `services-stable` reached; 1 ARM64 task healthy on the
    `uni-qbridge-gw-tg` target group.

Notes:
  - 20-qubit cap (`MAX_STATEVECTOR_QUBITS`) on the statevector engine;
    >20 qubits → validation error, no fabricated output.
  - BB decoder remains an **analytic estimate** (`method =
    analytic_threshold_estimate`), explicitly NOT a full BP-OSD Monte-Carlo —
    the `notes` field in the response documents this.

## 2026-05-23 — verification sweep · gateway local boot OK on dev box

Part of the eleven-project cross-stack verification sweep. No code
change. Verified:

- `python -m gateway_agent.cli init --config=/tmp/qbridge.json` writes
  a working LocalSimulator config.
- `python -m gateway_agent.cli start --config=/tmp/qbridge.json --port 8090`
  serves 13 endpoints under `/gateway/*`: `/health`, `/backends`,
  `/execute`, `/transpile`, `/job/{id}`, `/job/{id}/cancel`,
  `/message`, `/providers`, `/qec/simulate`, `/qec/decode-syndrome`,
  `/qec/bb-decoder`, `/qlogos/{path}` + the root `/health`.
- `/gateway/health` returns `local_simulator` + 20 qubit caps + the
  `GATEWAY_API_KEY`-gated `/gateway/config` endpoint stays 403 without
  a Bearer token (constant-time `hmac.compare_digest` path).
- Dev-only artefact: had to recreate the venv because the bundled one
  had a shebang from a different `eunmin` user account — `rm -rf venv
  && /usr/bin/python3 -m venv venv && pip install -e . uvicorn fastapi`
  restored a working install.

## 2026-05-11 — v1.3.0 release artifacts staged on S3 + iOS pairing UI shipped

This session prepared the qbridge-gateway 1.3.0 release for distribution
without exposing any new code surface (the gateway code itself is
unchanged from `4f507d4`).

Build artifacts:
- `python3 -m build` produced
  `dist/qbridge_gateway-1.3.0-py3-none-any.whl` (26 KB) and
  `dist/qbridge_gateway-1.3.0.tar.gz` (41 KB).

S3 upload — new bucket `sq-gateway-releases` (ap-northeast-2):
- `s3://sq-gateway-releases/gateway/qbridge_gateway-1.3.0-py3-none-any.whl`
- `s3://sq-gateway-releases/gateway/qbridge_gateway-1.3.0.tar.gz`
- `s3://sq-gateway-releases/gateway/latest` (alias for the wheel)

iOS / macOS Q-Bridge app (commit `bd9450e` in `Minapak/Q-Bridge`):
- New `QBGatewayPairingService` `@MainActor` singleton — POST
  `/api/v1/pair/exchange` exchanges a 6-digit OTP for a long-lived
  device token + canonical gateway URL. UserDefaults-persisted.
- New `QBQRScannerView` — AVFoundation back-camera scanner on iOS,
  paste-payload fallback on macOS.
- `QBGatewaySetupView` gains a `pairingSection` with Scan QR / manual
  URL + 6-digit OTP form / paired-device card with Unpair.

After the user completes `twine upload dist/*` (PyPI API token is
user-owned), end-users can `pip install qbridge-gateway`, run the agent
locally, and the iOS app pairs in seconds via OTP/QR.

Optional next step (infra owner): CloudFront distribution + Route53
alias `releases.swiftquantum.tech` → `sq-gateway-releases`. Not required
— PyPI publish alone unblocks the install path.

See sister guide `~/Desktop/REAL/Q-Bridge_PyPI_publish_가이드.html`
for the full step-by-step (steps 2-5 + 8 are auto-completed in this
session; 0, 1, 6, 7, 9 require user PyPI credentials).

## v1.4.0-session -- 2026-04-06

### Auth & Rate Limiting Middleware + CORS Hardening
- **GatewayAuthRateLimitMiddleware**: Bearer token auth + sliding-window rate limiter (60 req/min default)
- **CORS restricted**: `["*"]` → swiftquantum.tech domains only
- **allow_methods**: GET/POST/OPTIONS only
- **GATEWAY_API_KEY**: Environment variable + config file support
- **hmac.compare_digest**: Constant-time token comparison
- **Result:** (pending)

---

## v1.3.0-patch -- 2026-04-02

### 버전 동기화 + Pydantic 수정 + CI/CD 파이프라인 생성
- cli.py 버전 표시 v1.2.0 → v1.3.0 동기화
- test_init.py 기대값 1.2.0 → 1.3.0 동기화
- Pydantic deprecated API 수정: `request.dict()` → `request.model_dump()`
- GitHub Actions CI/CD 파이프라인 생성 (`.github/workflows/ci.yml`)
  - Python 3.10, 3.11, 3.12 매트릭스 테스트
  - ruff, black, mypy 코드 품질 검사
  - Docker 빌드 검증
- **Tests**: 221 passed (100%)
- **Build**: Success

---

## v1.3.0 -- 2026-03-05

### i18n 모듈 추가
- `gateway_agent/i18n/__init__.py` 신규 생성 (44 translation keys, 7 languages)
- `get_translation()` 함수: 3-tier fallback (요청 언어 → 영어 → 키)
- 8개 카테고리: server, connection, protocol, device, auth, error, cli, status
- 문서 6개 업데이트

---

## 배포 인프라

| 항목 | 값 |
|------|-----|
| 플랫폼 | AWS ECS Fargate (`swiftquantum-production-cluster`, ap-northeast-2) — **서비스 없음(`describe-services` MISSING, 2026-12-22 확인)**, 마지막 TD `qbridge-gateway:6` = v1.6.0(2026-07-12), 코드 v1.6.1–1.6.5 미배포; v1.4.0 real-compute 빌드는 `qbridge-gateway:4`(2026-06-11). 로컬/Docker 독립 실행도 가능 |
| 기본 포트 | 8090 |
| 프로토콜 | FastAPI REST (`/gateway/*`) + Q-Logos 백엔드 프록시. compute 경로는 real numpy(statevector + QEC Monte-Carlo) |
| 이미지 | ECR `swiftquantum/qbridge-gateway` (ARM64, 256 CPU / 512 MB, 1 task), task def `qbridge-gateway:6` |
| ALB | `sq-unified-alb` 타깃그룹 `uni-qbridge-gw-tg` (port 8090, healthcheck `/gateway/health`), 리스너 룰 priority 21 → `qbridge-api.swiftquantum.tech` |
| 패키지 | `pip install -e .` (pyproject.toml 기반) |
| CI/CD | GitHub Actions (ci.yml: Python 3.10/3.11/3.12 매트릭스) |
| 연동 | SwiftQuantumBackend → Gateway Agent → 양자 백엔드 |

---

## 배포 기록

### [v1.1.0] - 2026-02-11

#### 성공 여부: 성공
- `afb8efb` 커밋으로 배포
- QEC Delegation 전용 엔드포인트 추가
- SwiftQuantumBackend에서 Gateway Agent로 QEC 시뮬레이션 위임 구조 완성

#### 변경 사항
- `gateway_agent/protocol.py`: QEC 관련 MessageType 6개 추가
  - `QEC_SIMULATE`, `QEC_SIMULATE_RESULT`
  - `QEC_DECODE_SYNDROME`, `QEC_DECODE_RESULT`
  - `BB_DECODER`, `BB_DECODER_RESULT`
- `gateway_agent/server.py`: QEC 전용 엔드포인트 3개 추가
  - `POST /gateway/qec/simulate` — QEC 시뮬레이션
  - `POST /gateway/qec/decode-syndrome` — 신드롬 디코딩
  - `POST /gateway/qec/bb-decoder` — BB 코드 디코더
- `gateway_agent/handlers/__init__.py`: QEC 핸들러 등록

#### 연동 검증 결과
- `GET /gateway/health` → 200 OK
- `POST /gateway/execute` → 200 OK (회로 실행)
- `POST /gateway/qec/simulate` → 200 OK (QEC 시뮬레이션)
- `POST /gateway/qec/decode-syndrome` → 200 OK (신드롬 디코딩)
- `POST /gateway/qec/bb-decoder` → 200 OK (BB 디코더)

---

### [v1.0.0] - 2026-02-10

#### 성공 여부: 성공
- `cc32f0a` 커밋으로 배포
- gRPC device gateway agent 초기 버전
- LocalSimulator 기반 양자 회로 실행
- WebSocket 실시간 통신 지원
- 디바이스 설정 (`device_config.yaml`) 관리

---

## 배포 체크리스트

### 배포 전
- [ ] 패키지 설치: `pip install -e .`
- [ ] 의존성 확인: `pip install -r requirements.txt`
- [ ] 문법 검증: `python3 -c "from gateway_agent.server import app"`
- [ ] 로컬 서버 시작 테스트: `python3 -m gateway_agent.cli start --port 8090`
- [ ] `/gateway/health` (및 `/health` alias) 엔드포인트 응답 확인
- [ ] QEC 엔드포인트 테스트: `POST /gateway/qec/simulate`
- [ ] `config.json` 디바이스 설정 확인

### 배포 후
- [ ] 서버 프로세스 실행 확인: `ps aux | grep gateway_agent`
- [ ] 포트 리스닝 확인: `lsof -i :8090`
- [ ] 헬스 체크: `curl http://localhost:8090/gateway/health`
- [ ] SwiftQuantumBackend에서 연동 확인: custom provider 상태 체크

### 롤백
```bash
# 이전 버전으로 롤백
git checkout <PREVIOUS_COMMIT>
pip install -e .
# 서버 재시작
pkill -f gateway_agent
python3 -m gateway_agent.cli start --port 8090 &
```

---

## 주요 교훈

1. **배포 형태 진화** — 초기에는 독립 프로세스(별도 서버/컨테이너)로 운영했으나, v1.5.0(2026-05-19)부터 ECS Fargate 프로덕션 서비스(`qbridge-gateway-service`)로 전환. 로컬/Docker 독립 실행도 여전히 가능
2. **포트 설정 일치** — Gateway Agent 포트(8090)와 SwiftQuantumBackend `backend_config.json`의 `endpoint_url` 포트가 일치해야 함
3. **MessageType 추가 시 양쪽 동기화** — `protocol.py`에 새 MessageType 추가 시, `server.py`의 `handle_message()`에도 라우팅 추가 필수
4. **FastAPI REST 표면** — 모든 엔드포인트는 `/gateway/*` 하위 REST + Q-Logos 프록시(`/gateway/qlogos/{path}`)로 노출
5. **LocalSimulator 실연산 + 큐빗 캡** — v1.4.0부터 `LocalSimulator`는 real numpy dense statevector 엔진(mock 아님). dense statevector는 `MAX_STATEVECTOR_QUBITS=20`에서 캡(20큐빗 complex128 ≈16 MB), 21큐빗+는 검증 에러로 거부(날조 출력 없음). 미지원 게이트는 ValueError. QEC도 seeded numpy RNG로 재현 가능
6. **BB 디코더는 analytic estimate** — `/gateway/qec/bb-decoder`는 결정론적 analytic threshold 추정(`method=analytic_threshold_estimate`)이며 full BP-OSD Monte-Carlo가 아님. 응답 `notes`에 명시. 정직성 유지 필수

## 2026-05-17 — v1.4.0 code shipped (manual deploy required)

Code merged to main. qbridge-gateway runs as a sidecar / standalone server (no ECS service yet on
the SwiftQuantum production cluster — `aws ecs list-services` shows no matching service). To
roll out, redeploy the gateway host with the new code and the env var
`QLOGOS_BACKEND_URL=https://qlogos-api.swiftquantum.tech` (default applies if unset).

## 2026-05-19 16:55 KST — v1.5.0 FIRST PRODUCTION DEPLOY

ECS service brought up for the first time. Steps performed:
  1. ECR repo created
  2. docker buildx build --platform linux/arm64 + push (image 20260519-163721)
  3. CloudWatch log group /ecs/qbridge-gateway + 30d retention
  4. ALB target group uni-qbridge-gw-tg (port 8090, healthcheck /gateway/health)
  5. ECS task def revision 1 + service qbridge-gateway-service
  6. ALB listener rule priority 21 for qbridge-api.swiftquantum.tech (host
     `qbridge.swiftquantum.tech` is taken by Q-Bridge web app rule at 330)
  7. SG sg-003b9967a09935103 opened inbound 8090 from ALB SG
  8. QLOGOS_BACKEND_URL env wired in task def so /gateway/qlogos/{path} proxy
     reaches the production Q-Logos backend automatically

Smoke tests post-deploy: /gateway/health, /gateway/backends both 200.

## 2026-05-23 — v1.5.1 `/health` alias deploy (sq-unified-alb 9/9 parity)

`qbridge-api.swiftquantum.tech/health` returned 404 because only
`/gateway/health` was registered, leaving qbridge-api the only host
failing the sq-unified-alb health matrix (8/9 → 9/9 ask).

  1. Added a second `@app.get("/health")` decorator on the existing
     `health_check()` handler (same payload as `/gateway/health`).
  2. Image `qbridge-gateway:7639a57-20260523-121027-health-alias` pushed
     → ECS task def revision `qbridge-gateway:2`, service redeployed.

Live verification 2026-05-23: `curl -m 6 https://qbridge-api.swiftquantum.tech/health`
→ 200 with full JSON body. Production 9/9 health matrix green.

Note: `/health` alias is intentionally NOT in `PUBLIC_PATHS` (only
`/gateway/health`, `/docs`, `/openapi.json`).
