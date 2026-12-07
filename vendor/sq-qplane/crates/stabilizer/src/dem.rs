//! Detector-error-model extraction by fault propagation.
//!
//! Every noise channel is split into its independent Pauli components (using
//! the same disjoint→independent probability conversion as Stim). Each
//! single-qubit basis fault (X or Z on one qubit after one instruction) and each
//! measurement-result flip is propagated through the remainder of the circuit
//! with the bit-parallel frame machinery (one fault per bit lane), giving its
//! detector/observable symptom. A component's symptom is the XOR of its basis
//! faults' symptoms. Identical symptoms are merged with p ← p1(1-p2)+p2(1-p1).
//!
//! For matching-style decoders each error also gets a graph-like
//! decomposition (parts with ≤ 2 detectors), like Stim's `decompose_errors`.

use crate::frame::{detector_tables, propagate, Propagation};
use ir::dem::xor_prob;
use ir::op::OpKind;
use ir::{Circuit, Dem, DemError, Rng};
use std::collections::HashMap;

type Symptom = (Vec<u32>, u64);

fn xor_sym(a: &Symptom, b: &Symptom) -> Symptom {
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::with_capacity(a.0.len() + b.0.len());
    while i < a.0.len() || j < b.0.len() {
        if j >= b.0.len() || (i < a.0.len() && a.0[i] < b.0[j]) {
            out.push(a.0[i]);
            i += 1;
        } else if i >= a.0.len() || b.0[j] < a.0[i] {
            out.push(b.0[j]);
            j += 1;
        } else {
            i += 1;
            j += 1;
        }
    }
    (out, a.1 ^ b.1)
}

fn is_empty(s: &Symptom) -> bool {
    s.0.is_empty() && s.1 == 0
}

enum Fault {
    Basis { ins: usize, q: usize, x: bool },
    Meas { m: usize },
}

/// Options for [`extract`].
#[derive(Clone, Copy, Debug)]
pub struct DemOptions {
    /// Compute graph-like decompositions (needed by matching / UF decoders).
    pub decompose: bool,
}

impl Default for DemOptions {
    fn default() -> Self {
        DemOptions { decompose: true }
    }
}

/// Number of errors whose symptom could not be split into graph-like parts.
pub fn undecomposed_count(dem: &Dem) -> usize {
    dem.errors
        .iter()
        .filter(|e| {
            if e.components.is_empty() {
                e.dets.len() > 2
            } else {
                e.components.iter().any(|c| c.0.len() > 2)
            }
        })
        .count()
}

pub fn extract(c: &Circuit, opts: DemOptions) -> Result<Dem, String> {
    // 1. enumerate basis faults and channel instances
    let mut faults: Vec<Fault> = Vec::new();
    // channel instance: list of (component basis-fault indices, prob)
    let mut instances: Vec<Vec<(Vec<usize>, f64)>> = Vec::new();
    let mut m = 0usize;
    for (ii, ins) in c.instructions.iter().enumerate() {
        match ins.op.kind() {
            OpKind::Noise => {
                let p = ins.args[0];
                if p == 0.0 {
                    continue;
                }
                let qs: Vec<usize> = ins.qubit_targets().map(|q| q as usize).collect();
                let ar = ins.op.arity();
                for group in qs.chunks(ar) {
                    // basis fault indices: [q0X, q0Z, q1X, q1Z]
                    let base = faults.len();
                    for &q in group {
                        faults.push(Fault::Basis { ins: ii, q, x: true });
                        faults.push(Fault::Basis { ins: ii, q, x: false });
                    }
                    let mut comps = Vec::new();
                    for (paulis, prob) in noise::channel::components(ins.op, p) {
                        let mut idx = Vec::new();
                        for (k, &pa) in paulis.iter().enumerate() {
                            if pa & 1 != 0 {
                                idx.push(base + 2 * k);
                            }
                            if pa & 2 != 0 {
                                idx.push(base + 2 * k + 1);
                            }
                        }
                        comps.push((idx, prob));
                    }
                    instances.push(comps);
                }
            }
            _ => {
                let nm = ins.num_measurements();
                if ins.op.is_measurement() {
                    let p = ins.args.first().copied().unwrap_or(0.0);
                    if p > 0.0 {
                        for k in 0..nm {
                            let f = faults.len();
                            faults.push(Fault::Meas { m: m + k });
                            instances.push(vec![(vec![f], p)]);
                        }
                    }
                }
                m += nm;
            }
        }
    }

    // 2. propagate in chunks of 4096 faults
    let mut symptoms: Vec<Symptom> = Vec::with_capacity(faults.len());
    const CHUNK: usize = 4096;
    let mut rng = Rng::new(0);
    for start in (0..faults.len()).step_by(CHUNK) {
        let end = (start + CHUNK).min(faults.len());
        let lanes = (end - start).div_ceil(64);
        let mut by_ins: HashMap<usize, Vec<(usize, bool, bool, usize)>> = HashMap::new();
        let mut by_meas: HashMap<usize, Vec<usize>> = HashMap::new();
        for (bit, f) in faults[start..end].iter().enumerate() {
            match *f {
                Fault::Basis { ins, q, x } => by_ins.entry(ins).or_default().push((q, x, !x, bit)),
                Fault::Meas { m } => by_meas.entry(m).or_default().push(bit),
            }
        }
        let inject = |ii: usize, apply: &mut dyn FnMut(usize, bool, bool, usize)| {
            if let Some(v) = by_ins.get(&ii) {
                for &(q, x, z, bit) in v {
                    apply(q, x, z, bit);
                }
            }
        };
        let inject_meas = |mi: usize, apply: &mut dyn FnMut(usize)| {
            if let Some(v) = by_meas.get(&mi) {
                for &bit in v {
                    apply(bit);
                }
            }
        };
        let flips = propagate(
            &Propagation { circuit: c, lanes, stochastic: false, inject: Some(&inject), inject_meas: Some(&inject_meas) },
            &mut rng,
        )?;
        let (dt, ot) = detector_tables(c, &flips)?;
        let mut chunk_syms: Vec<Symptom> = vec![(Vec::new(), 0); end - start];
        for d in 0..dt.rows {
            for (k, &w) in dt.row(d).iter().enumerate() {
                let mut w = w;
                while w != 0 {
                    let b = w.trailing_zeros() as usize;
                    w &= w - 1;
                    let bit = k * 64 + b;
                    if bit < end - start {
                        chunk_syms[bit].0.push(d as u32);
                    }
                }
            }
        }
        for o in 0..ot.rows {
            for (bit, s) in chunk_syms.iter_mut().enumerate() {
                if ot.get(o, bit) {
                    s.1 ^= 1u64 << o;
                }
            }
        }
        symptoms.extend(chunk_syms);
    }

    // 3. build merged errors
    let mut index: HashMap<Symptom, usize> = HashMap::new();
    let mut errors: Vec<DemError> = Vec::new();
    for inst in &instances {
        for (idx, prob) in inst {
            let parts: Vec<Symptom> = idx.iter().map(|&i| symptoms[i].clone()).collect();
            let full = parts.iter().fold((Vec::new(), 0u64), |a, b| xor_sym(&a, b));
            if is_empty(&full) {
                continue;
            }
            match index.get(&full) {
                Some(&e) => errors[e].p = xor_prob(errors[e].p, *prob),
                None => {
                    // cancel identical parts pairwise, drop empty parts
                    let mut comps: Vec<Symptom> = Vec::new();
                    for p in parts {
                        if is_empty(&p) {
                            continue;
                        }
                        if let Some(pos) = comps.iter().position(|c| *c == p) {
                            comps.remove(pos);
                        } else {
                            comps.push(p);
                        }
                    }
                    index.insert(full.clone(), errors.len());
                    errors.push(DemError { p: *prob, dets: full.0, obs: full.1, components: comps.into_iter().map(|s| (s.0, s.1)).collect() });
                }
            }
        }
    }

    // 4. graph-like decomposition
    if opts.decompose {
        let mut graphlike: HashMap<Vec<u32>, Vec<u64>> = HashMap::new();
        for e in &errors {
            if e.dets.len() <= 2 {
                graphlike.entry(e.dets.clone()).or_default().push(e.obs);
            }
            for comp in &e.components {
                if comp.0.len() <= 2 && !comp.0.is_empty() {
                    graphlike.entry(comp.0.clone()).or_default().push(comp.1);
                }
            }
        }
        for e in errors.iter_mut() {
            if e.dets.len() <= 2 {
                e.components.clear();
                continue;
            }
            let mut out: Vec<(Vec<u32>, u64)> = Vec::new();
            for comp in std::mem::take(&mut e.components) {
                if comp.0.len() <= 2 {
                    out.push(comp);
                } else {
                    match split_graphlike(&comp, &graphlike) {
                        Some((a, b)) => {
                            out.push(a);
                            out.push(b);
                        }
                        None => out.push(comp),
                    }
                }
            }
            if out.is_empty() {
                out.push((e.dets.clone(), e.obs));
            }
            e.components = out;
        }
    }

    Ok(Dem {
        num_detectors: c.num_detectors(),
        num_observables: c.num_observables(),
        errors,
        detector_coords: c.detector_coords(),
    })
}

fn split_graphlike(comp: &(Vec<u32>, u64), g: &HashMap<Vec<u32>, Vec<u64>>) -> Option<((Vec<u32>, u64), (Vec<u32>, u64))> {
    let d = &comp.0;
    if d.len() > 4 {
        return None;
    }
    let n = d.len();
    for mask in 1u32..(1 << n) - 1 {
        let a: Vec<u32> = (0..n).filter(|i| mask >> i & 1 == 1).map(|i| d[i]).collect();
        let b: Vec<u32> = (0..n).filter(|i| mask >> i & 1 == 0).map(|i| d[i]).collect();
        if a.len() > 2 || b.len() > 2 {
            continue;
        }
        if let (Some(oa), Some(ob)) = (g.get(&a), g.get(&b)) {
            for &x in oa {
                if ob.contains(&(x ^ comp.1)) {
                    return Some(((a, x), (b.clone(), x ^ comp.1)));
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repetition_dem() {
        // 3-qubit bit-flip code, one round, data X_ERROR(0.1).
        let c = Circuit::parse(
            "R 0 1 2 3 4\nX_ERROR(0.1) 0 2 4\nCX 0 1 2 1 2 3 4 3\nMR 1 3\nDETECTOR rec[-2]\nDETECTOR rec[-1]\nM 0 2 4\nDETECTOR rec[-3] rec[-2] rec[-5]\nDETECTOR rec[-2] rec[-1] rec[-4]\nOBSERVABLE_INCLUDE(0) rec[-1]",
        )
        .unwrap();
        let dem = extract(&c, DemOptions::default()).unwrap();
        let mut errs: Vec<(Vec<u32>, u64)> = dem.errors.iter().map(|e| (e.dets.clone(), e.obs)).collect();
        errs.sort();
        // data 0 flips D0 only; data 2 flips D0,D1; data 4 flips D1 and L0. (final dets cancel)
        assert_eq!(errs, vec![(vec![0], 0), (vec![0, 1], 0), (vec![1], 1)]);
        for e in &dem.errors {
            assert!((e.p - 0.1).abs() < 1e-15);
        }
    }

    #[test]
    fn measurement_flip_and_merge() {
        let c = Circuit::parse("M(0.1) 0\nX_ERROR(0.2) 0\nM 0\nDETECTOR rec[-1] rec[-2]").unwrap();
        let dem = extract(&c, DemOptions::default()).unwrap();
        assert_eq!(dem.errors.len(), 1);
        assert!((dem.errors[0].p - (0.1 * 0.8 + 0.2 * 0.9)).abs() < 1e-15);
    }
}
