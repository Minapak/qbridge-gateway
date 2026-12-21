# Invariants

Rules the gateway keeps for every input, and how each one is checked. The
tests run with the normal suite (`python -m pytest tests -q`).

- **Enumerated**: every element of the listed domain is run.
- **Machine check**: a mechanical comparison of files.
- **Counterexample, kept as a test**: an input that broke the rule before
  2026-12-22; the rule holds for it now.
- **Argued + property tested**: the argument is in the test or below, and
  Hypothesis runs the listed number of generated examples per test run.

| Id | Invariant | Where | Method | Test | Domain | Result |
|---|---|---|---|---|---|---|
| A1 | Without a key and outside an explicit dev environment, only the health and docs paths answer; every other route is 503 | `GatewayAuthRateLimitMiddleware` | Enumerated | `test_invariants.py::test_a1_*` | all routes × 6 `ENVIRONMENT` values | holds |
| A2 | An unset `${VAR}` in the config file is never accepted as the API key | `_create_app` | Counterexample, kept as a test | `test_invariants.py::test_a2_*` | 1 | holds |
| A3 | With a key, a request without the exact `Bearer` key is 401 or 403, never 500 | same middleware | Enumerated (routes) and property tested (token text) | `test_property_fix_commits.py::test_0c9f13e_*` | all routes × 5 header forms; 100 tokens | holds |
| A4 | A client gets exactly `max_requests` per sliding window | `_SlidingWindowRateLimiter` | Argued + property tested against a list of timestamps | `test_property_fix_commits.py::test_0c9f13e_limiter_*` | 100 | holds |
| P1 | A proxied path stays under `/v1/` on the Q-Logos host | `_qlogos_target` | Argued (dot segments refused, everything else quoted) + property tested | `test_invariants.py::test_p1_*` | 100 | holds |
| P2 | Every query parameter reaches Q-Logos, repeated ones included | `qlogos_proxy` | Counterexample, kept as a test | `test_invariants.py::test_p2_*` | 1 | holds |
| P3 | The gateway key is never sent to Q-Logos | `_qlogos_upstream_headers` | Argued (three allowed output headers) + property tested | `test_property_fix_commits.py::test_4ce327c_*` | 100 | holds |
| M1 | Every reply to `/gateway/message` carries the request's correlation id | `handle_message` | Enumerated | `test_invariants.py::test_m1_*` | every message type and one unknown × 2 payloads | holds |
| M2 | A message survives `to_dict` / `from_dict` | `GatewayMessage` | Argued + property tested | `test_invariants.py::test_m2_*` | 100 | holds |
| S1 | The simulator state is the product of the gate matrices | `LocalSimulator._statevector` | Argued + property tested against matrices built from the definitions | `test_invariants.py::test_s1_*` | 300 circuits of 3 qubits | holds |
| S2 | `transpile` changes at most the global phase | `LocalSimulator.transpile` | Argued + property tested | `test_invariants.py::test_s2_*` | 300 | holds |
| S3 | Counts add up to the shots, and the same circuit gives the same counts | `LocalSimulator.execute` | Argued (seed is a hash of the circuit) + property tested | `test_invariants.py::test_s3_*` | 60 | holds |
| S4 | A circuit that cannot run is a failure with a reason and no counts | `LocalSimulator.execute` | Enumerated | `test_invariants.py::test_s4_*` | 7 malformed kinds | holds |
| S5 | Stored results are bounded | `LocalSimulator._store` | Counterexample, kept as a test | `test_invariants.py::test_s5_*` | 1 | holds |
| B1 | The BB-code estimate is in [0, 0.5] and never falls when noise or rounds grow | `qec_bb_decoder` | Enumerated | `test_invariants.py::test_b1_*` | 4 families × 4 decoders × 31 error rates × 3 rounds | holds |
| E1 | `gateway_agent/qec_engine/` is byte-identical to `app/qec_engine/` in Q-Bridge_Backend | `qec_engine/MANIFEST.sha256` | Machine check | `test_qec_engine_gateway.py` | every file of the engine | holds |
| E2 | The array union-find core gives the corrections of the earlier dictionary core | `qec_engine/decoders.py` | Enumerated for small codes, property tested beyond | `test_qec_uf_core_equivalence.py` | every syndrome of 10 small graphs; 3,000 random graphs | holds |

## Known limits

- `/gateway/execute` answers 200 with `success: false` when a circuit fails; the
  reason is only in `GET /gateway/job/{job_id}`.
- The BB-code numbers are an analytic estimate. Q-Bridge_Backend uses a different
  formula when it computes locally, so the same request gives a different number
  (its `INVARIANTS.md`, row G2).
