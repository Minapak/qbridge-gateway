# CLAUDE.md — qbridge-gateway

Q-Bridge 경량 게이트웨이 (FastAPI). ECS 서비스 `qbridge-gateway-service`는 존재하지만 desiredCount 0(정지) — TD `qbridge-gateway:6` = v1.6.0, 코드 v1.6.1–1.6.4는 미배포, v1.6.5(2026-12-07, 실제 QEC 디코더)는 작업 트리(미커밋·미배포). 재가동은 사용자 확인 필요.

## 이 저장소의 실제 구조 (아래 공통 규칙보다 우선하는 사실)
- **DB 없음, 사용자 계정 없음, JWT 검증 없음.** 인증은 공유 키 하나(`GATEWAY_API_KEY`)를 `Authorization: Bearer`로 받아
  `GatewayAuthRateLimitMiddleware`가 `hmac.compare_digest`로 비교한다. 빈 키는 `ENVIRONMENT`/`APP_ENV`가
  `development`/`dev`/`local`/`test`일 때만 허용, 그 외(미설정 포함)는 503 `auth_not_configured` (health 공개).
- `Depends` 의존성·SQLAlchemy 세션·`SessionLocal()`은 쓰지 않는다. 앱은 `GatewayServer`(`gateway_agent/server.py`)가 만든다.
- 사용자 JWT는 검증하지 않고, Q-Logos 프록시가 `X-Upstream-Authorization` 값을 upstream `Authorization`으로 전달만 한다(v1.6.2).
- 레이트 리밋: 인메모리 슬라이딩 윈도우. 클라이언트 키 = peer가 사설/루프백 주소일 때 `X-Forwarded-For` 마지막 hop, 아니면 peer(v1.6.4).
- 버전 단일 출처: `pyproject.toml` = `gateway_agent/__init__.py` = `/health` = CHANGELOG 첫 항목(CI 버전 계약 + `tests/test_version_contract.py`).
- QEC(v1.6.5): `gateway_agent/qec_engine/` 은 Q-Bridge_Backend `app/qec_engine/` 과 **바이트 동일**(`MANIFEST.sha256` + 테스트) — 한쪽만 고치지 말 것. 결과는 시뮬레이션(`is_measurement=false`). `vendor/sq-qplane/` 은 `sq-qplane/scripts/vendor_into.py` 로만 갱신.
- 테스트: `pip install -e ".[dev]" && scripts/build_sq_qplane.sh && pytest tests/ -q` (278 passed, 2026-12-08 사본 실행; Rust UF 테스트는 `sq_qplane` 필요). CI lint: `ruff check gateway_agent/`, `black --check gateway_agent/ tests/`, `mypy gateway_agent/ --ignore-missing-imports`.
- 배포: 이 서비스는 `docker buildx --platform linux/arm64` → ECR `swiftquantum/qbridge-gateway` → 새 TD 리비전 → `aws ecs update-service` (`OPS.md`). GitHub Actions는 CI 전용(배포 경로 아님).

아래 "공통 규칙"은 생태계 공통 발췌다. DB/JWT/`Depends` 항목은 이 저장소에 해당 코드가 없으므로, 그런 기능을 새로 넣을 때만 적용한다.

## 공통 규칙 (ECC 발췌 — Python/FastAPI)

관련 스킬(자동 로드): `fastapi-patterns`, `python-patterns`, `python-testing`, `postgres-patterns`, `redis-patterns`, `database-migrations`, `security-review`

### 스타일
- PEP 8 + 모든 함수 시그니처에 타입 어노테이션. 포맷팅: black + isort, 린트: ruff.
- DTO는 `@dataclass(frozen=True)` 등 불변 구조 우선. 인터페이스는 `typing.Protocol`.

### FastAPI 구조
- 앱 구성은 `create_app()`에. 라우터는 얇게 — 비즈니스 로직은 서비스/CRUD 헬퍼로.
- 요청/수정/응답 스키마 분리. DB 세션·인증은 `Depends` 의존성으로만.
- I/O 하는 엔드포인트는 `async def` + async 클라이언트. async 라우트에서 `requests`·동기 SQLAlchemy 세션·블로킹 I/O 호출 금지.
- 라우트 핸들러 안에서 `SessionLocal()`이나 장수명 클라이언트 생성 금지.

### 스키마/보안
- 응답 모델에 패스워드(해시 포함)·액세스/리프레시 토큰·내부 인증 상태 절대 포함 금지. `response_model` 명시.
- CORS origin은 환경별 분리, 와일드카드+credentials 조합 금지. 브라우저 직접 호출 앱은 `X-App-ID`/`X-App-Client` preflight allow_headers 필요.
- JWT는 만료·발급자·audience·알고리즘 검증. 인증·쓰기 엔드포인트 rate-limit.
- 로그에서 자격증명·쿠키·Authorization 헤더·토큰 마스킹. 정적 분석: `bandit -r`.

### 테스트
- pytest (+ async 테스트 클라이언트). `Depends`에 쓰인 정확한 의존성을 override하고 테스트 후 `app.dependency_overrides` 초기화.

### 배포 (SwiftQuantum 생태계 공통)
- 배포는 로컬에서 `SwiftQuantum-Architecture/scripts/deploy_from_docker.sh`로 ECR+ECS 직접 배포. GitHub Actions 배포 금지.
- ECS 클러스터는 mixed-arch — 푸시 전 TD `runtimePlatform` 확인, ARM64 서비스는 multi-arch 이미지 필요.
- 웹 클라이언트 티어 게이팅은 `*_web_tier`(X-App-Client 기반) — 네이티브 티어 필드로 게이팅 금지.
