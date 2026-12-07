#!/usr/bin/env node
/**
 * verify.mjs — sq_qplane.wasm vs the native build.
 *
 *   SQP_BIN=<native sqp binary> node verify.mjs [path/to/sq_qplane.wasm]
 *
 * 1. Amplitudes: a battery of random circuits (full gate set, n = 1..16) and
 *    OpenQASM 3 programs is run through the wasm module and through the native
 *    `sqp sv`; max |re/im difference| must be <= 1e-12.
 * 2. QEC: detection-event samples, Union-Find predictions and memory-experiment
 *    results for the same seed must be bit-identical between wasm and native.
 * 3. Memory: largest state vector the wasm instance can hold (linear memory
 *    reported per n) — feeds the "memory measurement table".
 * Exits non-zero on any mismatch.
 */
import { readFileSync, writeFileSync, mkdtempSync } from 'node:fs';
import { execFileSync } from 'node:child_process';
import { tmpdir } from 'node:os';
import { join, dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const wasmPath = process.argv[2] ?? resolve(here, 'pkg/sq_qplane.wasm');
const SQP = process.env.SQP_BIN;
if (!SQP) { console.error('set SQP_BIN to the native sqp binary'); process.exit(2); }
const work = mkdtempSync(join(tmpdir(), 'sqp-verify-'));

async function instantiate() {
  const { instance } = await WebAssembly.instantiate(readFileSync(wasmPath), {});
  return instance.exports;
}
let e = await instantiate();
const enc = new TextEncoder(), dec = new TextDecoder();
function withBytes(bytes, fn) {
  const p = e.sqp_alloc(bytes.length);
  new Uint8Array(e.memory.buffer, p, bytes.length).set(bytes);
  try { return fn(p, bytes.length); } finally { e.sqp_free(p, bytes.length); }
}
const result = () => new Uint8Array(e.memory.buffer, e.sqp_result_ptr(), e.sqp_result_len()).slice();
const resultText = () => dec.decode(result());
function call(fn, ...args) {
  const rc = fn(...args);
  if (rc < 0) throw new Error(resultText());
  return rc;
}

// deterministic JS PRNG for the battery
let s = 0x2026_1207;
const rnd = () => { s ^= s << 13; s >>>= 0; s ^= s >>> 17; s ^= s << 5; s >>>= 0; return s / 2 ** 32; };
const pick = (a) => a[Math.floor(rnd() * a.length)];
const sample = (n, k) => { const a = [...Array(n).keys()]; for (let i = n - 1; i > 0; i--) { const j = Math.floor(rnd() * (i + 1)); [a[i], a[j]] = [a[j], a[i]]; } return a.slice(0, k); };
function randomCircuit(n, depth) {
  const one = ['H', 'X', 'Y', 'Z', 'S', 'S_DAG', 'T', 'T_DAG', 'SQRT_X', 'SQRT_X_DAG', 'SQRT_Y', 'SQRT_Y_DAG'];
  const rot = ['ROT_X', 'ROT_Y', 'ROT_Z', 'PHASE'];
  const lines = [];
  for (let i = 0; i < depth; i++) {
    const r = rnd();
    if (r < 0.3 || n < 2) lines.push(`${pick(one)} ${Math.floor(rnd() * n)}`);
    else if (r < 0.5) lines.push(`${pick(rot)}(${(rnd() * 12 - 6).toString()}) ${Math.floor(rnd() * n)}`);
    else if (r < 0.58) lines.push(`U3(${rnd() * 6 - 3}, ${rnd() * 6 - 3}, ${rnd() * 6 - 3}) ${Math.floor(rnd() * n)}`);
    else if (r < 0.85) { const [a, b] = sample(n, 2); lines.push(`${pick(['CX', 'CY', 'CZ', 'SWAP'])} ${a} ${b}`); }
    else if (r < 0.93) { const [a, b] = sample(n, 2); lines.push(`${pick(['CPHASE', 'CROT_Z'])}(${rnd() * 6 - 3}) ${a} ${b}`); }
    else if (n >= 3) { const [a, b, c] = sample(n, 3); lines.push(`${pick(['CCX', 'CSWAP'])} ${a} ${b} ${c}`); }
  }
  return lines.join('\n') + '\n';
}

function wasmAmps(text, qasm, n) {
  const nq = withBytes(enc.encode(text), (p, l) => call(e.sqp_statevector, p, l, qasm ? 1 : 0, qasm ? -1 : n));
  return { nq, amps: new Float64Array(result().buffer) };
}
function nativeAmps(text, qasm, n) {
  const f = join(work, qasm ? 'c.qasm' : 'c.stim');
  writeFileSync(f, text);
  const out = execFileSync(SQP, qasm ? ['sv', f] : ['sv', f, String(n)], { maxBuffer: 1 << 30 }).toString();
  return Float64Array.from(JSON.parse(out).flat());
}

let failures = 0, worst = 0, circuits = 0;
for (let i = 0; i < 300; i++) {
  const n = 1 + (i % 16);
  const text = randomCircuit(n, 5 + Math.floor(rnd() * 10 * n));
  const a = wasmAmps(text, false, n).amps, b = nativeAmps(text, false, n);
  let d = 0;
  for (let k = 0; k < b.length; k++) d = Math.max(d, Math.abs(a[k] - b[k]));
  if (a.length !== b.length || !(d <= 1e-12)) { failures++; console.error(`amplitude mismatch circuit ${i} n=${n}: ${d}`); }
  worst = Math.max(worst, d); circuits++;
}
const qasm = `OPENQASM 3.0;\ninclude "stdgates.inc";\nconst float[64] t = pi/5;\ngate g(a) x, y { h x; cx x, y; rz(a) y; }\nqubit[5] q;\ng(t) q[0], q[1];\ng(-t) q[3], q[4];\nh q;\nccx q[0], q[2], q[4];\ncp(pi/9) q[1], q[3];\nu3(0.1, 0.2, 0.3) q[2];\n`;
{
  const a = wasmAmps(qasm, true).amps, b = nativeAmps(qasm, true);
  let d = 0; for (let k = 0; k < b.length; k++) d = Math.max(d, Math.abs(a[k] - b[k]));
  if (!(d <= 1e-12)) { failures++; console.error(`qasm3 mismatch ${d}`); }
  worst = Math.max(worst, d); circuits++;
}
// diagnostics come back with line:col
try { withBytes(enc.encode('qubit[2] q;\ncx q[0], q[7];'), (p, l) => call(e.sqp_parse_qasm3, p, l)); failures++; }
catch (err) { if (!String(err.message).startsWith('2:10:')) { failures++; console.error('bad diagnostic', err.message); } }
console.log(`amplitudes: ${circuits} circuits, max |diff| wasm vs native = ${worst.toExponential(3)}`);

// ---- QEC bit-identity
const qecRows = [];
for (const [d, p] of [[3, 0.004], [5, 0.006], [7, 0.008]]) {
  call(e.sqp_generate_surface, d, d, 0, 3, p);
  const circ = resultText();
  const f = join(work, `s${d}.stim`);
  writeFileSync(f, circ);
  const nativeCirc = execFileSync(SQP, ['gen-surface', String(d), String(d), 'z', 'circuit', String(p)]).toString();
  if (nativeCirc !== circ) { failures++; console.error(`generated circuit differs d=${d}`); }
  const shots = 20000, seed = 77 + d;
  const ndet = withBytes(enc.encode(circ), (pp, l) => call(e.sqp_sample_detectors, pp, l, shots, seed));
  const both = result();
  const detBytes = both.slice(0, Math.ceil(ndet / 8) * shots);
  execFileSync(SQP, ['sample-dets', f, String(shots), String(seed), join(work, `n${d}`)]);
  const nDet = readFileSync(join(work, `n${d}.dets.b8`));
  const samplesEqual = Buffer.compare(Buffer.from(detBytes), nDet) === 0;
  if (!samplesEqual) { failures++; console.error(`detector samples differ d=${d}`); }
  // UF predictions
  const cb = enc.encode(circ);
  const cp = e.sqp_alloc(cb.length); new Uint8Array(e.memory.buffer, cp, cb.length).set(cb);
  const dp = e.sqp_alloc(detBytes.length); new Uint8Array(e.memory.buffer, dp, detBytes.length).set(detBytes);
  call(e.sqp_uf_decode, cp, cb.length, dp, detBytes.length, shots);
  e.sqp_free(cp, cb.length); e.sqp_free(dp, detBytes.length);
  const preds = new BigUint64Array(result().buffer);
  // W4: the cluster-growth trace export must give the same prediction as the
  // batch decoder for every shot (first 2000 shots: one call per shot).
  let traceMismatch = 0;
  const bps = Math.ceil(ndet / 8);
  for (let sh = 0; sh < 2000; sh++) {
    const fired = [];
    for (let k = 0; k < ndet; k++) if (detBytes[sh * bps + (k >> 3)] & (1 << (k & 7))) fired.push(k);
    const fb = new Uint8Array(new Uint32Array(fired).buffer);
    const cp2 = e.sqp_alloc(cb.length); new Uint8Array(e.memory.buffer, cp2, cb.length).set(cb);
    const fp = e.sqp_alloc(Math.max(fb.length, 1)); new Uint8Array(e.memory.buffer, fp, fb.length).set(fb);
    const rc = e.sqp_uf_trace(cp2, cb.length, fp, fired.length);
    e.sqp_free(cp2, cb.length); e.sqp_free(fp, Math.max(fb.length, 1));
    if (rc < 0) throw new Error(resultText());
    const tr = JSON.parse(resultText());
    if (BigInt(tr.prediction) !== preds[sh] || tr.fired.length !== fired.length) traceMismatch++;
  }
  if (traceMismatch) { failures++; console.error(`UF trace disagrees with batch decode on ${traceMismatch} shots d=${d}`); }
  const ge = withBytes(cb, (pp, l) => call(e.sqp_decoding_graph, pp, l));
  const graph = JSON.parse(resultText());
  if (graph.num_nodes !== ndet || graph.edges.length !== ge || graph.coords.length !== ndet) { failures++; console.error(`decoding graph JSON inconsistent d=${d}`); }
  const nPreds = execFileSync(SQP, ['decode', f, join(work, `n${d}.dets.b8`), String(shots)], { maxBuffer: 1 << 28 }).toString().trim().split('\n').map((x) => BigInt('0b' + x));
  const predsEqual = preds.length === nPreds.length && preds.every((v, k) => v === nPreds[k]);
  if (!predsEqual) { failures++; console.error(`UF predictions differ d=${d}`); }
  const errs = withBytes(cb, (pp, l) => call(e.sqp_memory_experiment, pp, l, shots, seed));
  const wasmExp = JSON.parse(resultText());
  const natExp = JSON.parse(execFileSync(SQP, ['ler', f, String(shots), String(seed)]).toString());
  if (natExp.errors !== errs) { failures++; console.error(`LER differs d=${d}: wasm ${errs} native ${natExp.errors}`); }
  qecRows.push({ d, p, shots, samplesEqual, predsEqual, traceShots: 2000, traceMismatch, graphEdges: ge, wasmErrors: errs, nativeErrors: natExp.errors, ler: wasmExp.logical_error_rate });
  console.log(`QEC d=${d} p=${p}: samples identical=${samplesEqual}, UF predictions identical=${predsEqual}, trace mismatches ${traceMismatch}/2000, logical errors wasm ${errs} / native ${natExp.errors} of ${shots}`);
}

// ---- memory: largest state vector per fresh instance
const mem = [];
for (const n of [20, 22, 23, 24, 25]) {
  e = await instantiate();
  const text = Array.from({ length: n }, (_, q) => `H ${q}`).join('\n');
  const t0 = performance.now();
  let ok = true, err = '';
  try { wasmAmps(text, false, n); } catch (x) { ok = false; err = String(x.message ?? x); }
  mem.push({ n, ok, linear_memory_bytes: e.memory.buffer.byteLength, ms: Math.round(performance.now() - t0), err });
  console.log(`wasm statevector n=${n}: ${ok ? 'ok' : 'FAILED ' + err} linear memory ${(e.memory.buffer.byteLength / 2 ** 20).toFixed(0)} MiB`);
}
writeFileSync(join(here, 'verify-result.json'), JSON.stringify({ circuits, worst, qecRows, mem, failures }, null, 2));
if (failures) { console.error(`FAIL: ${failures} mismatches`); process.exit(1); }
console.log('PASS: wasm matches native');
