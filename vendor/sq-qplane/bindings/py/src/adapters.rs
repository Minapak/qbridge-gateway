//! Product-facing adapters (step 5 W5).
//!
//! * `sample_qasm3(source, shots, seed) -> list[str]` — the hook contract of
//!   Q-Alpha_Backend `app/engines/sim_backends.py`: one bitstring per shot in
//!   Qiskit `get_memory()` order (classical bit n-1 … bit 0, registers
//!   separated by a space, last-declared register leftmost).
//! * `UnionFindCore(num_nodes, [(u, v_or_-1, length)])` with
//!   `decode_edges(defects) -> list[int]` — the swappable-core contract of
//!   Q-Bridge_Backend `app/qec_engine/decoders.py` (indices into the edge list
//!   the core was built with). The graph algorithm is the `uf-decoder` crate;
//!   integer growth lengths are used as the edge weights unchanged.
//! * `statevector_top(text, num_qubits, k, eps) -> (list[(index, re, im)], nnz)`
//!   — the k most probable basis states of a unitary circuit, sorted by
//!   probability (descending; ties by index ascending), plus the number of
//!   states with |amplitude|^2 > eps. For callers that only keep a bounded
//!   histogram (QuantumNative sandbox): no 2^n Python objects are created.

use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;

fn verr<E: std::fmt::Display>(e: E) -> PyErr {
    PyValueError::new_err(e.to_string())
}

/// OpenQASM 3 → per-shot bitstrings (seeded). Clifford circuits (incl. noise,
/// mid-circuit measurement, reset) use the stabilizer Pauli-frame sampler, so
/// width is not limited by memory (like Aer `method="stabilizer"`); anything
/// else uses state-vector trajectories (≤ `statevector::MAX_QUBITS`).
#[pyfunction]
pub fn sample_qasm3(py: Python<'_>, source: &str, shots: usize, seed: u64) -> PyResult<Vec<String>> {
    let prog = qasm3::parse(source).map_err(verr)?;
    let n = prog.num_qubits;
    let circuit = prog.circuit.clone();
    let m = circuit.num_measurements();
    let clifford = circuit.instructions.iter().all(|i| {
        i.op.kind() != ir::op::OpKind::Unitary || i.op.is_clifford_unitary()
    });
    let recs: Vec<Vec<bool>> = if clifford {
        let t = py.allow_threads(|| stabilizer::sample_measurements(&circuit, shots, seed)).map_err(verr)?;
        (0..shots).map(|s| (0..m).map(|k| t.get(k, s)).collect()).collect()
    } else {
        if n > ::statevector::MAX_QUBITS {
            return Err(PyValueError::new_err(format!(
                "{} qubits exceeds the state-vector limit of {} (non-Clifford circuit)",
                n,
                ::statevector::MAX_QUBITS
            )));
        }
        let mut circuit = circuit;
        // Declared-but-idle qubits do not change the outcome; make sure the
        // state covers every declared qubit so indices stay valid.
        if circuit.num_qubits() < n && n > 0 {
            circuit = ir::Circuit::parse(&format!("I {}\n{}", n - 1, circuit.to_text())).map_err(verr)?;
        }
        py.allow_threads(|| ::statevector::sample(&circuit, shots, seed)).map_err(verr)?
    };
    let clbits = &prog.measurement_clbits;
    let width = prog.num_clbits;
    // Register boundaries, last register leftmost (Qiskit memory format).
    let mut regs: Vec<(usize, usize)> = prog.cregs.iter().map(|r| (r.offset, r.size)).collect();
    regs.sort();
    let covered: usize = regs.iter().map(|r| r.1).sum();
    if regs.is_empty() || covered != width {
        regs = vec![(0, width)];
    }
    let mut out = Vec::with_capacity(shots);
    let mut bits = vec![false; width];
    for r in &recs {
        bits.iter_mut().for_each(|b| *b = false);
        for (k, &v) in r.iter().enumerate() {
            if let Some(&c) = clbits.get(k) {
                if c < width {
                    bits[c] = v; // a later write to the same bit overwrites it
                }
            }
        }
        let mut s = String::with_capacity(width + regs.len());
        for (i, &(off, size)) in regs.iter().rev().enumerate() {
            if i > 0 {
                s.push(' ');
            }
            for c in (off..off + size).rev() {
                s.push(if bits[c] { '1' } else { '0' });
            }
        }
        out.push(s);
    }
    Ok(out)
}

/// Top-k basis states of a unitary circuit (see module docs).
#[pyfunction]
#[pyo3(signature = (text, num_qubits, k, eps=1e-12))]
pub fn statevector_top(py: Python<'_>, text: &str, num_qubits: usize, k: usize, eps: f64) -> PyResult<(Vec<(u64, f64, f64)>, u64)> {
    let c = ir::Circuit::parse(text).map_err(verr)?;
    if c.num_qubits() > num_qubits {
        return Err(PyValueError::new_err(format!("circuit uses {} qubits, num_qubits = {}", c.num_qubits(), num_qubits)));
    }
    py.allow_threads(|| -> Result<(Vec<(u64, f64, f64)>, u64), String> {
        let sv = ::statevector::simulate_unitary(&c, Some(num_qubits))?;
        // Min-heap of the k best (probability, Reverse(index)) seen so far.
        use std::cmp::{Ordering, Reverse};
        #[derive(PartialEq)]
        struct Key(f64, Reverse<u64>);
        impl Eq for Key {}
        impl PartialOrd for Key {
            fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
                Some(self.cmp(o))
            }
        }
        impl Ord for Key {
            fn cmp(&self, o: &Self) -> Ordering {
                self.0.total_cmp(&o.0).then(self.1.cmp(&o.1))
            }
        }
        let mut heap: std::collections::BinaryHeap<Reverse<Key>> = std::collections::BinaryHeap::with_capacity(k + 1);
        let mut nnz = 0u64;
        for (i, a) in sv.amplitudes().iter().enumerate() {
            let p = a.re * a.re + a.im * a.im;
            if p <= eps {
                continue;
            }
            nnz += 1;
            if k == 0 {
                continue;
            }
            heap.push(Reverse(Key(p, Reverse(i as u64))));
            if heap.len() > k {
                heap.pop();
            }
        }
        let mut top: Vec<Key> = heap.into_iter().map(|r| r.0).collect();
        top.sort_by(|a, b| b.cmp(a));
        let amps = sv.amplitudes();
        Ok((top.into_iter().map(|Key(_, Reverse(i))| (i, amps[i as usize].re, amps[i as usize].im)).collect(), nnz))
    })
    .map_err(verr)
}

/// Union-Find core over an integer-length graph (Q-Bridge contract).
#[pyclass(module = "sq_qplane")]
pub struct UnionFindCore {
    dec: uf_decoder::UnionFindDecoder,
    /// internal edge index → caller's edge index
    to_caller: Vec<usize>,
    /// caller's edge endpoints (v = None for the boundary)
    ends: Vec<(u32, Option<u32>)>,
    num_nodes: usize,
}

#[pymethods]
impl UnionFindCore {
    #[classattr]
    #[allow(non_upper_case_globals)]
    const backend: &'static str = "rust";

    #[new]
    fn new(num_nodes: usize, edges: Vec<(i64, i64, f64)>) -> PyResult<Self> {
        let mut g = uf_decoder::DecodingGraph::new(num_nodes, 0);
        let mut to_caller: Vec<usize> = Vec::new();
        let mut ends = Vec::with_capacity(edges.len());
        let mut seen: std::collections::HashMap<(u32, u32), usize> = std::collections::HashMap::new();
        for (idx, &(u, v, length)) in edges.iter().enumerate() {
            if u < 0 || u as usize >= num_nodes || v < -1 || v >= num_nodes as i64 {
                return Err(PyValueError::new_err(format!("edge {} ({}, {}) outside 0..{} (boundary = -1)", idx, u, v, num_nodes)));
            }
            if v == u {
                return Err(PyValueError::new_err(format!("edge {} is a self-loop", idx)));
            }
            if !length.is_finite() {
                return Err(PyValueError::new_err(format!("edge {} has a non-finite length", idx)));
            }
            let length = length.max(1.0); // same clamp as PythonUnionFindCore
            let vv = if v < 0 { None } else { Some(v as u32) };
            ends.push((u as u32, vv));
            let (a, b) = match vv {
                None => (u as u32, uf_decoder::BOUNDARY),
                Some(w) => ((u as u32).min(w), (u as u32).max(w)),
            };
            if let Some(&ie) = seen.get(&(a, b)) {
                // Parallel edge: the shorter (likelier) one is the correction to use.
                if length < g.edges[ie].weight {
                    g.edges[ie].weight = length;
                    to_caller[ie] = idx;
                }
                continue;
            }
            // The probability argument only seeds `p`; the weight is set from the length.
            g.add_edge(u as u32, vv, 0.25, 0);
            let ie = g.edges.len() - 1;
            g.edges[ie].weight = length;
            seen.insert((a, b), ie);
            to_caller.push(idx);
        }
        Ok(UnionFindCore { dec: uf_decoder::UnionFindDecoder::new(g), to_caller, ends, num_nodes })
    }

    /// Correction edges (caller indices) whose boundary is exactly `defects`.
    fn decode_edges(&mut self, py: Python<'_>, defects: Vec<i64>) -> PyResult<Vec<usize>> {
        let mut parity = vec![false; self.num_nodes];
        let mut fired: Vec<u32> = Vec::with_capacity(defects.len());
        for &d in &defects {
            if d < 0 || d as usize >= self.num_nodes {
                return Err(PyValueError::new_err(format!("defect {} outside 0..{}", d, self.num_nodes)));
            }
            parity[d as usize] ^= true;
            fired.push(d as u32);
        }
        if fired.is_empty() {
            return Ok(Vec::new());
        }
        let dec = &mut self.dec;
        let (_, corr) = py.allow_threads(|| dec.decode_with_correction(&fired));
        let out: Vec<usize> = corr.iter().map(|&e| self.to_caller[e as usize]).collect();
        // Post-condition (the Python core raises in the same situations): the
        // correction must reproduce the syndrome exactly.
        for &e in &out {
            let (u, v) = self.ends[e];
            parity[u as usize] ^= true;
            if let Some(w) = v {
                parity[w as usize] ^= true;
            }
        }
        if parity.iter().any(|&p| p) {
            return Err(PyRuntimeError::new_err("union-find: syndrome has no valid correction on this graph"));
        }
        Ok(out)
    }

    #[getter]
    fn num_nodes(&self) -> usize {
        self.num_nodes
    }

    #[getter]
    fn num_edges(&self) -> usize {
        self.ends.len()
    }
}

pub fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(sample_qasm3, m)?)?;
    m.add_function(wrap_pyfunction!(statevector_top, m)?)?;
    m.add_class::<UnionFindCore>()?;
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    Ok(())
}
