//! C ABI for Swift. See `include/sq_qplane.h`. Panics never cross the
//! boundary: every entry point is wrapped in `catch_unwind`.

use std::ffi::{c_char, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};

pub struct SQPStateVector(statevector::StateVector);
pub struct SQPDecoder(uf_decoder::UnionFindDecoder);

#[repr(C)]
pub struct SQPComplex {
    pub real: f64,
    pub imag: f64,
}

#[repr(C)]
pub struct SQPExperimentResult {
    pub shots: u64,
    pub logical_errors: u64,
    pub logical_error_rate: f64,
    pub std_error: f64,
    pub num_detectors: u32,
    pub num_edges: u32,
}

fn guard<T>(fallback: T, f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(fallback)
}

unsafe fn cstr<'a>(p: *const c_char) -> Option<&'a str> {
    if p.is_null() {
        None
    } else {
        CStr::from_ptr(p).to_str().ok()
    }
}

fn to_c(s: String) -> *mut c_char {
    CString::new(s.replace('\0', " ")).map(|c| c.into_raw()).unwrap_or(std::ptr::null_mut())
}

unsafe fn set_err(err: *mut *mut c_char, msg: String) {
    if !err.is_null() {
        *err = to_c(msg);
    }
}

#[no_mangle]
pub extern "C" fn sqp_version() -> *const c_char {
    concat!(env!("CARGO_PKG_VERSION"), "\0").as_ptr() as *const c_char
}

#[no_mangle]
pub extern "C" fn sqp_max_statevector_qubits() -> u32 {
    statevector::MAX_QUBITS as u32
}

/// # Safety
/// `s` must come from this library (or be NULL).
#[no_mangle]
pub unsafe extern "C" fn sqp_string_free(s: *mut c_char) {
    if !s.is_null() {
        drop(CString::from_raw(s));
    }
}

#[no_mangle]
pub extern "C" fn sqp_self_test() -> i32 {
    guard(0, || {
        let bell = ir::Circuit::parse("H 0\nCX 0 1").unwrap();
        let sv = statevector::simulate_unitary(&bell, None).unwrap();
        let a = sv.amplitudes();
        let h = std::f64::consts::FRAC_1_SQRT_2;
        if (a[0].re - h).abs() > 1e-12 || (a[3].re - h).abs() > 1e-12 || a[1].norm_sqr() > 1e-24 {
            return 0;
        }
        let c = qec::rotated_surface_code_memory(3, 3, qec::Basis::Z, &qec::Noise::uniform_circuit(0.001)).unwrap();
        let dem = stabilizer::extract_dem(&c, Default::default()).unwrap();
        let mut uf = uf_decoder::UnionFindDecoder::from_dem(&dem).unwrap();
        match qec::single_fault_failures(&c, &mut uf) {
            Ok((t, 0)) if t > 0 => 1,
            _ => 0,
        }
    })
}

#[no_mangle]
pub extern "C" fn sqp_sv_create(num_qubits: u32) -> *mut SQPStateVector {
    guard(std::ptr::null_mut(), || match statevector::StateVector::new(num_qubits as usize) {
        Ok(sv) => Box::into_raw(Box::new(SQPStateVector(sv))),
        Err(_) => std::ptr::null_mut(),
    })
}

/// # Safety
/// `sv` must come from `sqp_sv_create` (or be NULL).
#[no_mangle]
pub unsafe extern "C" fn sqp_sv_destroy(sv: *mut SQPStateVector) {
    if !sv.is_null() {
        drop(Box::from_raw(sv));
    }
}

/// # Safety
/// `sv` must be a live handle.
#[no_mangle]
pub unsafe extern "C" fn sqp_sv_num_qubits(sv: *const SQPStateVector) -> u32 {
    sv.as_ref().map(|s| s.0.num_qubits() as u32).unwrap_or(0)
}

/// # Safety
/// `sv` must be a live handle.
#[no_mangle]
pub unsafe extern "C" fn sqp_sv_len(sv: *const SQPStateVector) -> usize {
    sv.as_ref().map(|s| s.0.amplitudes().len()).unwrap_or(0)
}

/// # Safety
/// Pointers must be valid for the given lengths.
#[no_mangle]
pub unsafe extern "C" fn sqp_sv_apply(sv: *mut SQPStateVector, gate: *const c_char, qubits: *const u32, nq: usize, params: *const f64, np: usize) -> i32 {
    guard(-1, || {
        let Some(sv) = sv.as_mut() else { return -1 };
        let Some(name) = cstr(gate) else { return -1 };
        let Some(op) = ir::Op::from_name(name) else { return -1 };
        if op.kind() != ir::OpKind::Unitary || nq != op.arity() || np != op.num_params() {
            return -1;
        }
        let qs: Vec<usize> = if nq == 0 { vec![] } else { std::slice::from_raw_parts(qubits, nq).iter().map(|&q| q as usize).collect() };
        let ps: &[f64] = if np == 0 { &[] } else { std::slice::from_raw_parts(params, np) };
        let mut uniq = qs.clone();
        uniq.sort_unstable();
        uniq.dedup();
        if uniq.len() != qs.len() {
            return -1;
        }
        match sv.0.apply_gate(op, ps, &qs) {
            Ok(()) => 0,
            Err(_) => -1,
        }
    })
}

/// # Safety
/// `sv` live, `program` NUL-terminated, `error` NULL or writable.
#[no_mangle]
pub unsafe extern "C" fn sqp_sv_run_program(sv: *mut SQPStateVector, program: *const c_char, is_qasm: i32, error: *mut *mut c_char) -> i32 {
    guard(-1, || {
        let Some(sv) = sv.as_mut() else { return -1 };
        let Some(text) = cstr(program) else {
            set_err(error, "program is not UTF-8".into());
            return -1;
        };
        let c = if is_qasm != 0 {
            match qasm3::parse(text) {
                Ok(p) => p.circuit,
                Err(e) => {
                    set_err(error, e.to_string());
                    return -1;
                }
            }
        } else {
            match ir::Circuit::parse(text) {
                Ok(c) => c,
                Err(e) => {
                    set_err(error, e.to_string());
                    return -1;
                }
            }
        };
        for ins in &c.instructions {
            if ins.op.kind() == ir::OpKind::Annotation {
                continue;
            }
            if ins.op.kind() != ir::OpKind::Unitary {
                set_err(error, format!("{} is not unitary", ins.op.name()));
                return -1;
            }
            let qs: Vec<usize> = ins.qubit_targets().map(|q| q as usize).collect();
            for g in qs.chunks(ins.op.arity()) {
                if let Err(e) = sv.0.apply_gate(ins.op, &ins.args, g) {
                    set_err(error, e);
                    return -1;
                }
            }
        }
        0
    })
}

/// # Safety
/// `out` must hold `out_len` elements.
#[no_mangle]
pub unsafe extern "C" fn sqp_sv_copy_amplitudes(sv: *const SQPStateVector, out: *mut SQPComplex, out_len: usize) -> i32 {
    let Some(sv) = sv.as_ref() else { return -1 };
    let a = sv.0.amplitudes();
    if out.is_null() || out_len < a.len() {
        return -1;
    }
    let dst = std::slice::from_raw_parts_mut(out, a.len());
    for (d, s) in dst.iter_mut().zip(a) {
        d.real = s.re;
        d.imag = s.im;
    }
    0
}

fn noise(kind: u32, p: f64) -> qec::Noise {
    match kind {
        1 => qec::Noise::CodeCapacity { p },
        2 => qec::Noise::Phenomenological { p },
        3 => qec::Noise::uniform_circuit(p),
        _ => qec::Noise::None,
    }
}

#[no_mangle]
pub extern "C" fn sqp_generate_surface_code(d: u32, rounds: u32, basis: u32, noise_kind: u32, p: f64) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        let b = if basis == 1 { qec::Basis::X } else { qec::Basis::Z };
        match qec::rotated_surface_code_memory(d as usize, rounds as usize, b, &noise(noise_kind, p)) {
            Ok(c) => to_c(c.to_text()),
            Err(_) => std::ptr::null_mut(),
        }
    })
}

#[no_mangle]
pub extern "C" fn sqp_generate_repetition_code(d: u32, rounds: u32, noise_kind: u32, p: f64) -> *mut c_char {
    guard(std::ptr::null_mut(), || match qec::repetition_code_memory(d as usize, rounds as usize, &noise(noise_kind, p)) {
        Ok(c) => to_c(c.to_text()),
        Err(_) => std::ptr::null_mut(),
    })
}

/// # Safety
/// `circuit` NUL-terminated, `out` writable.
#[no_mangle]
pub unsafe extern "C" fn sqp_memory_experiment(circuit: *const c_char, shots: u32, seed: u64, out: *mut SQPExperimentResult) -> i32 {
    guard(-1, || {
        let Some(text) = cstr(circuit) else { return -1 };
        let Ok(c) = ir::Circuit::parse(text) else { return -1 };
        match qec::run_memory_experiment(&c, shots as usize, seed, false) {
            Ok(r) => {
                if let Some(o) = out.as_mut() {
                    *o = SQPExperimentResult {
                        shots: r.shots as u64,
                        logical_errors: r.logical_errors as u64,
                        logical_error_rate: r.logical_error_rate,
                        std_error: r.std_error,
                        num_detectors: r.num_detectors as u32,
                        num_edges: r.num_edges as u32,
                    };
                }
                0
            }
            Err(_) => -1,
        }
    })
}

/// # Safety
/// `circuit` NUL-terminated, `error` NULL or writable.
#[no_mangle]
pub unsafe extern "C" fn sqp_decoder_create(circuit: *const c_char, error: *mut *mut c_char) -> *mut SQPDecoder {
    guard(std::ptr::null_mut(), || {
        let Some(text) = cstr(circuit) else { return std::ptr::null_mut() };
        let r = ir::Circuit::parse(text)
            .map_err(|e| e.to_string())
            .and_then(|c| stabilizer::extract_dem(&c, Default::default()))
            .and_then(|d| uf_decoder::UnionFindDecoder::from_dem(&d));
        match r {
            Ok(u) => Box::into_raw(Box::new(SQPDecoder(u))),
            Err(e) => {
                set_err(error, e);
                std::ptr::null_mut()
            }
        }
    })
}

/// # Safety
/// `dec` from `sqp_decoder_create` or NULL.
#[no_mangle]
pub unsafe extern "C" fn sqp_decoder_destroy(dec: *mut SQPDecoder) {
    if !dec.is_null() {
        drop(Box::from_raw(dec));
    }
}

/// # Safety
/// `dec` live.
#[no_mangle]
pub unsafe extern "C" fn sqp_decoder_num_detectors(dec: *const SQPDecoder) -> u32 {
    dec.as_ref().map(|d| d.0.graph().num_nodes as u32).unwrap_or(0)
}

/// # Safety
/// `dec` live, `fired` valid for `n` elements.
#[no_mangle]
pub unsafe extern "C" fn sqp_decoder_decode(dec: *mut SQPDecoder, fired: *const u32, n: usize) -> u64 {
    guard(0, || {
        let Some(d) = dec.as_mut() else { return 0 };
        let f: &[u32] = if n == 0 { &[] } else { std::slice::from_raw_parts(fired, n) };
        d.0.decode(f)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn self_test_passes() {
        assert_eq!(sqp_self_test(), 1);
    }

    #[test]
    fn sv_roundtrip() {
        unsafe {
            let sv = sqp_sv_create(2);
            let h = CString::new("H").unwrap();
            let cx = CString::new("CX").unwrap();
            assert_eq!(sqp_sv_apply(sv, h.as_ptr(), [0u32].as_ptr(), 1, std::ptr::null(), 0), 0);
            assert_eq!(sqp_sv_apply(sv, cx.as_ptr(), [0u32, 1].as_ptr(), 2, std::ptr::null(), 0), 0);
            assert_eq!(sqp_sv_apply(sv, cx.as_ptr(), [0u32, 0].as_ptr(), 2, std::ptr::null(), 0), -1);
            let mut out: Vec<SQPComplex> = (0..4).map(|_| SQPComplex { real: 0.0, imag: 0.0 }).collect();
            assert_eq!(sqp_sv_copy_amplitudes(sv, out.as_mut_ptr(), 4), 0);
            assert!((out[3].real - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-15);
            sqp_sv_destroy(sv);
            assert!(sqp_sv_create(26).is_null());
        }
    }
}
