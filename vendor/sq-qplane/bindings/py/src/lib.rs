//! Python module `sq_qplane`.
//!
//! Circuits are passed as Stim-dialect text (see `ir`), or OpenQASM 3 where
//! noted. Bit tables are returned in Stim's shot-major "b8" layout, so
//! `numpy.unpackbits(np.frombuffer(b, np.uint8).reshape(shots, -1), axis=1, bitorder="little")`
//! recovers a bool matrix. Heavy calls release the GIL.

use ir::Circuit;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyDict};
use qec::{Basis, Noise};

mod adapters; // step 5 W5: Q-Alpha sample_qasm3, Q-Bridge UnionFindCore

fn verr<E: std::fmt::Display>(e: E) -> PyErr {
    PyValueError::new_err(e.to_string())
}

fn circuit(text: &str) -> PyResult<Circuit> {
    Circuit::parse(text).map_err(verr)
}

fn noise_of(kind: &str, p: f64) -> PyResult<Noise> {
    Ok(match kind {
        "none" => Noise::None,
        "code_capacity" | "cc" => Noise::CodeCapacity { p },
        "phenomenological" | "phenom" => Noise::Phenomenological { p },
        "circuit" => Noise::uniform_circuit(p),
        _ => return Err(PyValueError::new_err("noise must be none|code_capacity|phenomenological|circuit")),
    })
}

#[pyfunction]
fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[pyfunction]
fn max_statevector_qubits() -> usize {
    ::statevector::MAX_QUBITS
}

/// OpenQASM 3 → IR (Stim-dialect text). Raises ValueError("line:col: message").
#[pyfunction]
fn parse_qasm3(src: &str) -> PyResult<String> {
    Ok(qasm3::parse(src).map_err(verr)?.circuit.to_text())
}

/// IR (unitary/M/R) → OpenQASM 3 text.
#[pyfunction]
fn to_qasm3(text: &str, num_qubits: usize) -> PyResult<String> {
    qasm3::to_qasm3(&circuit(text)?, num_qubits).map_err(verr)
}

/// Final state of a unitary circuit as little-endian complex128 bytes.
#[pyfunction]
#[pyo3(signature = (text, num_qubits=None, qasm=false))]
#[pyo3(name = "statevector")]
fn py_statevector<'py>(py: Python<'py>, text: &str, num_qubits: Option<usize>, qasm: bool) -> PyResult<Bound<'py, PyBytes>> {
    let c = if qasm { qasm3::parse(text).map_err(verr)?.circuit } else { circuit(text)? };
    let n = if qasm && num_qubits.is_none() { Some(qasm3::parse(text).map_err(verr)?.num_qubits) } else { num_qubits };
    let sv = py.allow_threads(|| ::statevector::simulate_unitary(&c, n)).map_err(verr)?;
    // Write straight into the Python bytes object: peak memory = state + one copy.
    let amps = sv.amplitudes();
    PyBytes::new_bound_with(py, amps.len() * 16, |buf| {
        for (chunk, a) in buf.chunks_exact_mut(16).zip(amps) {
            chunk[..8].copy_from_slice(&a.re.to_le_bytes());
            chunk[8..].copy_from_slice(&a.im.to_le_bytes());
        }
        Ok(())
    })
}

/// Measurement samples (b8, shot-major). engine = "frame" (fast) or "tableau".
#[pyfunction]
#[pyo3(signature = (text, shots, seed, engine="frame"))]
fn sample_measurements<'py>(py: Python<'py>, text: &str, shots: usize, seed: u64, engine: &str) -> PyResult<Bound<'py, PyBytes>> {
    let c = circuit(text)?;
    let t = match engine {
        "frame" => py.allow_threads(|| stabilizer::sample_measurements(&c, shots, seed)).map_err(verr)?,
        "tableau" => {
            let recs = py.allow_threads(|| stabilizer::sim::sample_measurements(&c, shots, seed)).map_err(verr)?;
            let mut t = stabilizer::BitTable::new(c.num_measurements(), shots);
            for (s, r) in recs.iter().enumerate() {
                for (m, &b) in r.iter().enumerate() {
                    t.set(m, s, b);
                }
            }
            t
        }
        "statevector" => {
            let recs = py.allow_threads(|| ::statevector::sample(&c, shots, seed)).map_err(verr)?;
            let mut t = stabilizer::BitTable::new(c.num_measurements(), shots);
            for (s, r) in recs.iter().enumerate() {
                for (m, &b) in r.iter().enumerate() {
                    t.set(m, s, b);
                }
            }
            t
        }
        _ => return Err(PyValueError::new_err("engine must be frame|tableau|statevector")),
    };
    Ok(PyBytes::new_bound(py, &t.to_b8_shot_major()))
}

/// Detection events and observable flips: (dets_b8, obs_b8).
#[pyfunction]
fn sample_detectors<'py>(py: Python<'py>, text: &str, shots: usize, seed: u64) -> PyResult<(Bound<'py, PyBytes>, Bound<'py, PyBytes>)> {
    let c = circuit(text)?;
    let s = py.allow_threads(|| stabilizer::sample_detectors(&c, shots, seed)).map_err(verr)?;
    Ok((PyBytes::new_bound(py, &s.detectors.to_b8_shot_major()), PyBytes::new_bound(py, &s.observables.to_b8_shot_major())))
}

/// Detector error model in Stim DEM text format.
#[pyfunction]
#[pyo3(signature = (text, decomposed=true))]
fn detector_error_model(py: Python<'_>, text: &str, decomposed: bool) -> PyResult<String> {
    let c = circuit(text)?;
    let dem = py.allow_threads(|| stabilizer::extract_dem(&c, stabilizer::DemOptions { decompose: decomposed })).map_err(verr)?;
    Ok(dem.to_text(decomposed))
}

/// Stabilizer generators after running a (Clifford, collapse-free or not) circuit.
#[pyfunction]
#[pyo3(signature = (text, seed=0))]
fn stabilizers(text: &str, seed: u64) -> PyResult<Vec<String>> {
    let c = circuit(text)?;
    let mut sim = stabilizer::TableauSimulator::new(c.num_qubits(), seed);
    sim.run(&c).map_err(verr)?;
    Ok(sim.tab.stabilizers())
}

#[pyfunction]
#[pyo3(signature = (d, rounds, basis="z", noise="circuit", p=0.001))]
fn generate_surface_code(d: usize, rounds: usize, basis: &str, noise: &str, p: f64) -> PyResult<String> {
    let b = match basis {
        "z" | "Z" => Basis::Z,
        "x" | "X" => Basis::X,
        _ => return Err(PyValueError::new_err("basis must be z or x")),
    };
    Ok(qec::rotated_surface_code_memory(d, rounds, b, &noise_of(noise, p)?).map_err(verr)?.to_text())
}

#[pyfunction]
#[pyo3(signature = (d, rounds, noise="circuit", p=0.001))]
fn generate_repetition_code(d: usize, rounds: usize, noise: &str, p: f64) -> PyResult<String> {
    Ok(qec::repetition_code_memory(d, rounds, &noise_of(noise, p)?).map_err(verr)?.to_text())
}

/// Union-Find decode b8 detection events against the circuit's own DEM.
/// Returns one observable mask (int) per shot.
#[pyfunction]
fn uf_decode(py: Python<'_>, text: &str, dets_b8: &[u8], shots: usize) -> PyResult<Vec<u64>> {
    let c = circuit(text)?;
    py.allow_threads(|| {
        let dem = stabilizer::extract_dem(&c, Default::default())?;
        let mut uf = uf_decoder::UnionFindDecoder::from_dem(&dem)?;
        let bps = dem.num_detectors.div_ceil(8);
        if dets_b8.len() < bps * shots {
            return Err(format!("expected {} bytes of detection events, got {}", bps * shots, dets_b8.len()));
        }
        Ok(uf.decode_b8(dets_b8, shots))
    })
    .map_err(verr)
}

/// Sample → UF decode → logical error rate.
#[pyfunction]
fn memory_experiment<'py>(py: Python<'py>, text: &str, shots: usize, seed: u64) -> PyResult<Bound<'py, PyDict>> {
    let c = circuit(text)?;
    let r = py.allow_threads(|| qec::run_memory_experiment(&c, shots, seed, false)).map_err(verr)?;
    let d = PyDict::new_bound(py);
    d.set_item("shots", r.shots)?;
    d.set_item("logical_errors", r.logical_errors)?;
    d.set_item("logical_error_rate", r.logical_error_rate)?;
    d.set_item("std_error", r.std_error)?;
    d.set_item("num_detectors", r.num_detectors)?;
    d.set_item("num_edges", r.num_edges)?;
    d.set_item("decoder", "union_find")?;
    Ok(d)
}

/// (number of single-fault mechanisms, number mis-corrected by UF).
#[pyfunction]
fn single_fault_check(py: Python<'_>, text: &str) -> PyResult<(usize, usize)> {
    let c = circuit(text)?;
    py.allow_threads(|| {
        let dem = stabilizer::extract_dem(&c, Default::default())?;
        let mut uf = uf_decoder::UnionFindDecoder::from_dem(&dem)?;
        qec::single_fault_failures(&c, &mut uf)
    })
    .map_err(verr)
}

/// Measurement counts keyed MSB-first: key[0] is the LAST measurement result,
/// key[-1] the first (for `M 0 1 .. n-1` that is Qiskit's qubit order).
/// engine = "frame" | "tableau" | "statevector" (as in `sample_measurements`).
#[pyfunction]
#[pyo3(signature = (text, shots, seed, engine="statevector"))]
fn sample_counts(py: Python<'_>, text: &str, shots: usize, seed: u64, engine: &str) -> PyResult<std::collections::HashMap<String, usize>> {
    let c = circuit(text)?;
    let m = c.num_measurements();
    let recs: Vec<Vec<bool>> = py
        .allow_threads(|| -> Result<Vec<Vec<bool>>, String> {
            match engine {
                "frame" => {
                    let t = stabilizer::sample_measurements(&c, shots, seed)?;
                    Ok((0..shots).map(|s| (0..m).map(|k| t.get(k, s)).collect()).collect())
                }
                "tableau" => stabilizer::sim::sample_measurements(&c, shots, seed),
                "statevector" => ::statevector::sample(&c, shots, seed),
                _ => Err("engine must be frame|tableau|statevector".to_string()),
            }
        })
        .map_err(verr)?;
    let mut counts = std::collections::HashMap::new();
    for r in recs {
        let key: String = r.iter().rev().map(|&b| if b { '1' } else { '0' }).collect();
        *counts.entry(key).or_insert(0usize) += 1;
    }
    Ok(counts)
}

/// Insert noise channels into a circuit (see `noise::NoiseModel`).
#[pyfunction]
#[pyo3(signature = (text, after_clifford_depolarization=0.0, before_measure_flip_probability=0.0, after_reset_flip_probability=0.0, idle_depolarization=0.0))]
fn apply_noise(text: &str, after_clifford_depolarization: f64, before_measure_flip_probability: f64, after_reset_flip_probability: f64, idle_depolarization: f64) -> PyResult<String> {
    for (name, p) in [
        ("after_clifford_depolarization", after_clifford_depolarization),
        ("before_measure_flip_probability", before_measure_flip_probability),
        ("after_reset_flip_probability", after_reset_flip_probability),
        ("idle_depolarization", idle_depolarization),
    ] {
        if !(0.0..=0.5).contains(&p) {
            return Err(PyValueError::new_err(format!("{} must be in [0, 0.5]", name)));
        }
    }
    let m = noise::NoiseModel { after_clifford_depolarization, before_measure_flip_probability, after_reset_flip_probability, idle_depolarization };
    Ok(m.apply(&circuit(text)?).to_text())
}

type PyEdge = (u32, i64, f64, u64);

fn graph_of(num_detectors: usize, edges: &[PyEdge]) -> PyResult<uf_decoder::DecodingGraph> {
    let num_obs = edges.iter().map(|e| 64 - e.3.leading_zeros() as usize).max().unwrap_or(0);
    let mut g = uf_decoder::DecodingGraph::new(num_detectors, num_obs);
    for &(u, v, p, obs) in edges {
        if u as usize >= num_detectors || v >= num_detectors as i64 || v < -1 {
            return Err(PyValueError::new_err(format!("edge ({}, {}) outside 0..{} (boundary = -1)", u, v, num_detectors)));
        }
        if !(p > 0.0 && p < 0.5) {
            return Err(PyValueError::new_err("edge probability must be in (0, 0.5)"));
        }
        g.add_edge(u, if v < 0 { None } else { Some(v as u32) }, p, obs);
    }
    Ok(g)
}

/// Union-Find decode b8 detection events on an explicit graph.
/// edges: [(u, v or -1 for boundary, p, observable_mask)]. Parallel edges are
/// merged like `DecodingGraph::add_edge`. Returns one observable mask per shot.
#[pyfunction]
fn uf_decode_graph(py: Python<'_>, num_detectors: usize, edges: Vec<PyEdge>, dets_b8: &[u8], shots: usize) -> PyResult<Vec<u64>> {
    let g = graph_of(num_detectors, &edges)?;
    let bps = num_detectors.div_ceil(8);
    if dets_b8.len() < bps * shots {
        return Err(PyValueError::new_err(format!("expected {} bytes of detection events, got {}", bps * shots, dets_b8.len())));
    }
    Ok(py.allow_threads(|| uf_decoder::UnionFindDecoder::new(g).decode_b8(dets_b8, shots)))
}

/// Decode one set of fired detectors on an explicit graph and return
/// (observable mask, correction edges as (u, v or -1, observable_mask)).
#[pyfunction]
fn uf_correction_graph(num_detectors: usize, edges: Vec<PyEdge>, fired: Vec<u32>) -> PyResult<(u64, Vec<(u32, i64, u64)>)> {
    let g = graph_of(num_detectors, &edges)?;
    if let Some(&d) = fired.iter().find(|&&d| d as usize >= num_detectors) {
        return Err(PyValueError::new_err(format!("detector {} outside 0..{}", d, num_detectors)));
    }
    let mut uf = uf_decoder::UnionFindDecoder::new(g);
    let (mask, corr) = uf.decode_with_correction(&fired);
    let out = corr
        .iter()
        .map(|&e| {
            let ed = &uf.graph().edges[e as usize];
            (ed.u, if ed.v == uf_decoder::BOUNDARY { -1 } else { ed.v as i64 }, ed.obs)
        })
        .collect();
    Ok((mask, out))
}

/// One shot on the tableau simulator. Returns (measurement record,
/// was_random per measurement). Only unitary Clifford gates and plain `M`
/// (Z, no flip probability) are accepted.
#[pyfunction]
#[pyo3(signature = (text, num_qubits, seed))]
fn tableau_shot(py: Python<'_>, text: &str, num_qubits: usize, seed: u64) -> PyResult<(Vec<bool>, Vec<bool>)> {
    let c = circuit(text)?;
    py.allow_threads(|| -> Result<(Vec<bool>, Vec<bool>), String> {
        let mut sim = stabilizer::TableauSimulator::new(num_qubits.max(c.num_qubits()), seed);
        let (mut rec, mut rnd) = (Vec::new(), Vec::new());
        for ins in &c.instructions {
            match ins.op {
                ir::op::Op::M if ins.args.is_empty() => {
                    for t in &ins.targets {
                        let q = t.qubit().ok_or("M takes qubit targets")? as usize;
                        let (v, r) = sim.measure_z_flagged(q)?;
                        rec.push(v ^ t.inverted());
                        rnd.push(r);
                    }
                }
                _ if ins.op.kind() == ir::op::OpKind::Unitary || ins.op.kind() == ir::op::OpKind::Annotation => sim.do_instruction(ins)?,
                _ => return Err(format!("{} is not supported in tableau_shot", ins.op.name())),
            }
        }
        Ok((rec, rnd))
    })
    .map_err(verr)
}

#[pymodule]
fn sq_qplane(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(version, m)?)?;
    m.add_function(wrap_pyfunction!(max_statevector_qubits, m)?)?;
    m.add_function(wrap_pyfunction!(parse_qasm3, m)?)?;
    m.add_function(wrap_pyfunction!(to_qasm3, m)?)?;
    m.add_function(wrap_pyfunction!(py_statevector, m)?)?;
    m.add_function(wrap_pyfunction!(sample_measurements, m)?)?;
    m.add_function(wrap_pyfunction!(sample_detectors, m)?)?;
    m.add_function(wrap_pyfunction!(detector_error_model, m)?)?;
    m.add_function(wrap_pyfunction!(stabilizers, m)?)?;
    m.add_function(wrap_pyfunction!(generate_surface_code, m)?)?;
    m.add_function(wrap_pyfunction!(generate_repetition_code, m)?)?;
    m.add_function(wrap_pyfunction!(uf_decode, m)?)?;
    m.add_function(wrap_pyfunction!(memory_experiment, m)?)?;
    m.add_function(wrap_pyfunction!(single_fault_check, m)?)?;
    m.add_function(wrap_pyfunction!(sample_counts, m)?)?;
    m.add_function(wrap_pyfunction!(apply_noise, m)?)?;
    m.add_function(wrap_pyfunction!(uf_decode_graph, m)?)?;
    m.add_function(wrap_pyfunction!(uf_correction_graph, m)?)?;
    m.add_function(wrap_pyfunction!(tableau_shot, m)?)?;
    adapters::register(m)?;
    Ok(())
}
