//! WebAssembly surface of sq-qplane.
//!
//! Every export is a plain `extern "C"` function (no wasm-bindgen), like
//! `sq_turbo`. Strings/bytes go in through buffers obtained from
//! [`sqp_alloc`]; every call that produces data stores it in one result buffer
//! read with [`sqp_result_ptr`] / [`sqp_result_len`] (valid until the next
//! call). Return codes: >= 0 success (meaning documented per function),
//! -1 error (the result buffer then holds a UTF-8 message).
//!
//! Qubit order is little-endian (qubit 0 = least-significant bit of the
//! basis index). The web IDE's JS engines are big-endian; the JS bridge must
//! remap `q → n-1-q` exactly as `sq_turbo`'s `turbo.ts` does.

use std::cell::RefCell;

thread_local! {
    static RESULT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

fn set_result(v: Vec<u8>) {
    RESULT.with(|r| *r.borrow_mut() = v);
}

fn fail(msg: impl Into<String>) -> i32 {
    set_result(msg.into().into_bytes());
    -1
}

unsafe fn input<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
    if len == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(ptr, len)
    }
}

unsafe fn input_str<'a>(ptr: *const u8, len: usize) -> Result<&'a str, i32> {
    std::str::from_utf8(input(ptr, len)).map_err(|_| fail("input is not UTF-8"))
}

#[no_mangle]
pub extern "C" fn sqp_alloc(len: usize) -> *mut u8 {
    let mut v = Vec::<u8>::with_capacity(len.max(1));
    let p = v.as_mut_ptr();
    std::mem::forget(v);
    p
}

/// # Safety
/// `ptr`/`len` must come from `sqp_alloc(len)`.
#[no_mangle]
pub unsafe extern "C" fn sqp_free(ptr: *mut u8, len: usize) {
    drop(Vec::from_raw_parts(ptr, 0, len.max(1)));
}

#[no_mangle]
pub extern "C" fn sqp_result_ptr() -> *const u8 {
    RESULT.with(|r| r.borrow().as_ptr())
}

#[no_mangle]
pub extern "C" fn sqp_result_len() -> usize {
    RESULT.with(|r| r.borrow().len())
}

#[no_mangle]
pub extern "C" fn sqp_max_statevector_qubits() -> u32 {
    statevector::MAX_QUBITS as u32
}

fn parse_circuit(text: &str, qasm: bool) -> Result<(ir::Circuit, Option<usize>), String> {
    if qasm {
        let p = qasm3::parse(text).map_err(|e| e.to_string())?;
        Ok((p.circuit, Some(p.num_qubits)))
    } else {
        ir::Circuit::parse(text).map(|c| (c, None)).map_err(|e| e.to_string())
    }
}

/// Final state of a unitary circuit. Result: f64 pairs (re, im), little-endian
/// qubit order. Returns the number of qubits.
///
/// # Safety
/// `ptr`/`len` must describe a readable buffer.
#[no_mangle]
pub unsafe extern "C" fn sqp_statevector(ptr: *const u8, len: usize, is_qasm: u32, num_qubits: i32) -> i32 {
    let text = match input_str(ptr, len) {
        Ok(t) => t,
        Err(e) => return e,
    };
    let (c, n) = match parse_circuit(text, is_qasm != 0) {
        Ok(x) => x,
        Err(e) => return fail(e),
    };
    let n = if num_qubits >= 0 { Some(num_qubits as usize) } else { n };
    match statevector::simulate_unitary(&c, n) {
        Ok(sv) => {
            let amps = sv.amplitudes();
            let mut out = Vec::new();
            if out.try_reserve_exact(amps.len() * 16).is_err() {
                return fail("out of memory copying the state");
            }
            for a in amps {
                out.extend_from_slice(&a.re.to_le_bytes());
                out.extend_from_slice(&a.im.to_le_bytes());
            }
            let nq = sv.num_qubits() as i32;
            drop(sv);
            set_result(out);
            nq
        }
        Err(e) => fail(e),
    }
}

/// OpenQASM 3 → IR text (result). Error message format "line:col: message".
///
/// # Safety
/// `ptr`/`len` must describe a readable buffer.
#[no_mangle]
pub unsafe extern "C" fn sqp_parse_qasm3(ptr: *const u8, len: usize) -> i32 {
    let text = match input_str(ptr, len) {
        Ok(t) => t,
        Err(e) => return e,
    };
    match qasm3::parse(text) {
        Ok(p) => {
            set_result(p.circuit.to_text().into_bytes());
            p.num_qubits as i32
        }
        Err(e) => fail(e.to_string()),
    }
}

fn noise(kind: u32, p: f64) -> qec::Noise {
    match kind {
        1 => qec::Noise::CodeCapacity { p },
        2 => qec::Noise::Phenomenological { p },
        3 => qec::Noise::uniform_circuit(p),
        _ => qec::Noise::None,
    }
}

/// Rotated surface code memory circuit (result: Stim-dialect text).
/// basis 0 = Z, 1 = X; noise 0 none, 1 code capacity, 2 phenomenological, 3 circuit.
#[no_mangle]
pub extern "C" fn sqp_generate_surface(d: u32, rounds: u32, basis: u32, noise_kind: u32, p: f64) -> i32 {
    let b = if basis == 1 { qec::Basis::X } else { qec::Basis::Z };
    match qec::rotated_surface_code_memory(d as usize, rounds as usize, b, &noise(noise_kind, p)) {
        Ok(c) => {
            let n = c.num_detectors() as i32;
            set_result(c.to_text().into_bytes());
            n
        }
        Err(e) => fail(e),
    }
}

/// Repetition code memory circuit (result: text). Returns number of detectors.
#[no_mangle]
pub extern "C" fn sqp_generate_repetition(d: u32, rounds: u32, noise_kind: u32, p: f64) -> i32 {
    match qec::repetition_code_memory(d as usize, rounds as usize, &noise(noise_kind, p)) {
        Ok(c) => {
            let n = c.num_detectors() as i32;
            set_result(c.to_text().into_bytes());
            n
        }
        Err(e) => fail(e),
    }
}

/// Decomposed DEM text of a circuit. Returns number of error mechanisms.
///
/// # Safety
/// `ptr`/`len` must describe a readable buffer.
#[no_mangle]
pub unsafe extern "C" fn sqp_dem(ptr: *const u8, len: usize) -> i32 {
    let text = match input_str(ptr, len) {
        Ok(t) => t,
        Err(e) => return e,
    };
    let c = match ir::Circuit::parse(text) {
        Ok(c) => c,
        Err(e) => return fail(e.to_string()),
    };
    match stabilizer::extract_dem(&c, Default::default()) {
        Ok(d) => {
            let n = d.errors.len() as i32;
            set_result(d.to_text(true).into_bytes());
            n
        }
        Err(e) => fail(e),
    }
}

/// Sample detection events. Result: dets b8 (shot-major) followed by obs b8.
/// Returns the number of detectors.
///
/// # Safety
/// `ptr`/`len` must describe a readable buffer.
#[no_mangle]
pub unsafe extern "C" fn sqp_sample_detectors(ptr: *const u8, len: usize, shots: u32, seed: u32) -> i32 {
    let text = match input_str(ptr, len) {
        Ok(t) => t,
        Err(e) => return e,
    };
    let c = match ir::Circuit::parse(text) {
        Ok(c) => c,
        Err(e) => return fail(e.to_string()),
    };
    match stabilizer::sample_detectors(&c, shots as usize, seed as u64) {
        Ok(s) => {
            let mut out = s.detectors.to_b8_shot_major();
            out.extend(s.observables.to_b8_shot_major());
            set_result(out);
            c.num_detectors() as i32
        }
        Err(e) => fail(e),
    }
}

/// UF-decode b8 detection events. Result: u64 little-endian prediction per shot.
///
/// # Safety
/// Both buffers must be readable.
#[no_mangle]
pub unsafe extern "C" fn sqp_uf_decode(cptr: *const u8, clen: usize, dptr: *const u8, dlen: usize, shots: u32) -> i32 {
    let text = match input_str(cptr, clen) {
        Ok(t) => t,
        Err(e) => return e,
    };
    let c = match ir::Circuit::parse(text) {
        Ok(c) => c,
        Err(e) => return fail(e.to_string()),
    };
    let dem = match stabilizer::extract_dem(&c, Default::default()) {
        Ok(d) => d,
        Err(e) => return fail(e),
    };
    let mut uf = match uf_decoder::UnionFindDecoder::from_dem(&dem) {
        Ok(u) => u,
        Err(e) => return fail(e),
    };
    let need = dem.num_detectors.div_ceil(8) * shots as usize;
    let data = input(dptr, dlen);
    if data.len() < need {
        return fail(format!("expected {} bytes of detection events, got {}", need, data.len()));
    }
    let preds = uf.decode_b8(data, shots as usize);
    let mut out = Vec::with_capacity(preds.len() * 8);
    for p in preds {
        out.extend_from_slice(&p.to_le_bytes());
    }
    set_result(out);
    shots as i32
}

/// Sample → UF decode. Result: JSON {"shots","logical_errors","logical_error_rate",...}.
/// Returns the number of logical errors.
///
/// # Safety
/// `ptr`/`len` must describe a readable buffer.
#[no_mangle]
pub unsafe extern "C" fn sqp_memory_experiment(ptr: *const u8, len: usize, shots: u32, seed: u32) -> i32 {
    let text = match input_str(ptr, len) {
        Ok(t) => t,
        Err(e) => return e,
    };
    let c = match ir::Circuit::parse(text) {
        Ok(c) => c,
        Err(e) => return fail(e.to_string()),
    };
    match qec::run_memory_experiment(&c, shots as usize, seed as u64, false) {
        Ok(r) => {
            set_result(
                format!(
                    "{{\"shots\":{},\"logical_errors\":{},\"logical_error_rate\":{},\"std_error\":{},\"num_detectors\":{},\"num_edges\":{},\"decoder\":\"union_find\"}}",
                    r.shots, r.logical_errors, r.logical_error_rate, r.std_error, r.num_detectors, r.num_edges
                )
                .into_bytes(),
            );
            r.logical_errors as i32
        }
        Err(e) => fail(e),
    }
}

fn decoder_for(text: &str) -> Result<(uf_decoder::UnionFindDecoder, Vec<Vec<f64>>), String> {
    let c = ir::Circuit::parse(text).map_err(|e| e.to_string())?;
    let dem = stabilizer::extract_dem(&c, Default::default())?;
    let coords = c.detector_coords();
    Ok((uf_decoder::UnionFindDecoder::from_dem(&dem)?, coords))
}

/// Decoding graph of a circuit's DEM, as JSON
/// `{num_nodes, num_observables, coords: [[x,y,t]...], edges: [{u, v (-1 = boundary), p, w, obs}]}`.
/// Returns the number of edges. (Added in W4 for the step-by-step decoder views.)
///
/// # Safety
/// `ptr`/`len` must describe a readable buffer.
#[no_mangle]
pub unsafe extern "C" fn sqp_decoding_graph(ptr: *const u8, len: usize) -> i32 {
    let text = match input_str(ptr, len) {
        Ok(t) => t,
        Err(e) => return e,
    };
    match decoder_for(text) {
        Ok((uf, coords)) => {
            let n = uf.graph().edges.len() as i32;
            set_result(uf.graph().to_json(&coords).into_bytes());
            n
        }
        Err(e) => fail(e),
    }
}

/// Union-Find decode of ONE shot with the full cluster-growth record.
/// `fired` = `count` little-endian u32 detector indices. Result: JSON
/// `{fired, steps: [{dt, active_roots, edges: [[edge, growth, weight]], newly_grown,
/// merges: [[a,b]], boundary_hits, cluster_of: [[node, root]]}], correction, prediction}`.
/// Returns the predicted observable mask (low 31 bits). Same decoder and same
/// answer as `sqp_uf_decode` — the trace only records what it did.
///
/// # Safety
/// Both buffers must be readable; `fptr` must hold `count * 4` bytes.
#[no_mangle]
pub unsafe extern "C" fn sqp_uf_trace(cptr: *const u8, clen: usize, fptr: *const u8, count: u32) -> i32 {
    let text = match input_str(cptr, clen) {
        Ok(t) => t,
        Err(e) => return e,
    };
    let (mut uf, _) = match decoder_for(text) {
        Ok(x) => x,
        Err(e) => return fail(e),
    };
    let raw = input(fptr, count as usize * 4);
    let n = uf.graph().num_nodes as u32;
    let mut fired = Vec::with_capacity(count as usize);
    for k in 0..count as usize {
        let d = u32::from_le_bytes([raw[4 * k], raw[4 * k + 1], raw[4 * k + 2], raw[4 * k + 3]]);
        if d >= n {
            return fail(format!("detector {} out of range (circuit has {})", d, n));
        }
        fired.push(d);
    }
    let t = uf.decode_traced(&fired);
    let pred = (t.prediction & 0x7fff_ffff) as i32;
    set_result(t.to_json().into_bytes());
    pred
}
