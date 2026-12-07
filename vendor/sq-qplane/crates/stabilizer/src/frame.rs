//! Bit-parallel Pauli-frame sampler (the technique Stim uses).
//!
//! One noiseless reference shot is taken with the tableau simulator. Every
//! other shot is represented as a Pauli frame relative to that reference;
//! 64 shots share one u64 word per qubit and per X/Z component. Gates
//! conjugate the frame, noise multiplies random Paulis into it, measurements
//! record the frame's anticommutation with the measured observable, and
//! resets/measurements multiply the newly fixed stabilizer into the frame with
//! probability 1/2 so non-deterministic outcomes are sampled uniformly.

use crate::sim::run_shot;
use ir::op::{Op, OpKind};
use ir::rng::{hit, threshold};
use ir::{pauli, Circuit, Rng};

/// Dense bit matrix: `rows` × `cols` bits, row-major, each row padded to u64.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BitTable {
    pub rows: usize,
    pub cols: usize,
    pub words: usize,
    pub data: Vec<u64>,
}

impl BitTable {
    pub fn new(rows: usize, cols: usize) -> Self {
        let words = cols.div_ceil(64);
        BitTable { rows, cols, words, data: vec![0; rows * words] }
    }
    #[inline]
    pub fn get(&self, row: usize, col: usize) -> bool {
        self.data[row * self.words + col / 64] >> (col % 64) & 1 == 1
    }
    #[inline]
    pub fn set(&mut self, row: usize, col: usize, v: bool) {
        let i = row * self.words + col / 64;
        let b = 1u64 << (col % 64);
        if v { self.data[i] |= b } else { self.data[i] &= !b }
    }
    pub fn row(&self, row: usize) -> &[u64] {
        &self.data[row * self.words..(row + 1) * self.words]
    }
    /// Number of set bits in a row (e.g. how many shots flipped a detector).
    pub fn row_count(&self, row: usize) -> u64 {
        self.row(row).iter().map(|w| w.count_ones() as u64).sum()
    }
    /// Transpose into shot-major packed bytes (Stim's "b8" layout): for each
    /// column (shot), ceil(rows/8) bytes, row i at bit i%8 of byte i/8.
    pub fn to_b8_shot_major(&self) -> Vec<u8> {
        let bpr = self.rows.div_ceil(8);
        let mut out = vec![0u8; bpr * self.cols];
        for r in 0..self.rows {
            for c in 0..self.cols {
                if self.get(r, c) {
                    out[c * bpr + r / 8] |= 1 << (r % 8);
                }
            }
        }
        out
    }
    /// Bits of one column (shot) as a Vec<bool>.
    pub fn column(&self, col: usize) -> Vec<bool> {
        (0..self.rows).map(|r| self.get(r, col)).collect()
    }
}

/// Detector / observable samples, row = detector (observable), column = shot.
#[derive(Clone, Debug)]
pub struct DetectorSamples {
    pub detectors: BitTable,
    pub observables: BitTable,
}

struct Frames {
    lanes: usize,
    x: Vec<u64>,
    z: Vec<u64>,
}

impl Frames {
    #[inline]
    fn xr(&mut self, q: usize) -> &mut [u64] {
        let l = self.lanes;
        &mut self.x[q * l..(q + 1) * l]
    }
    #[inline]
    fn zr(&mut self, q: usize) -> &mut [u64] {
        let l = self.lanes;
        &mut self.z[q * l..(q + 1) * l]
    }
    fn two(v: &mut [u64], lanes: usize, a: usize, b: usize) -> (&mut [u64], &mut [u64]) {
        assert_ne!(a, b);
        if a < b {
            let (lo, hi) = v.split_at_mut(b * lanes);
            (&mut lo[a * lanes..(a + 1) * lanes], &mut hi[..lanes])
        } else {
            let (lo, hi) = v.split_at_mut(a * lanes);
            let (bb, aa) = (&mut lo[b * lanes..(b + 1) * lanes], &mut hi[..lanes]);
            (aa, bb)
        }
    }
}

fn random_words(rng: &mut Rng, out: &mut [u64]) {
    for w in out.iter_mut() {
        *w = rng.next_u64();
    }
}

fn bernoulli_words(rng: &mut Rng, thr: u64, out: &mut [u64]) {
    for w in out.iter_mut() {
        let mut m = 0u64;
        if thr != 0 {
            for b in 0..64 {
                if hit(rng, thr) {
                    m |= 1u64 << b;
                }
            }
        }
        *w = m;
    }
}

/// Options for the propagation core (shared by sampling and DEM extraction).
pub(crate) struct Propagation<'a> {
    pub circuit: &'a Circuit,
    pub lanes: usize,
    /// Sample noise channels and randomize at collapses (sampling mode).
    pub stochastic: bool,
    /// DEM mode: (instruction index) → list of (qubit, x?, z?, lane-bit) faults injected
    /// right after that instruction; measurement-flip faults keyed by record index.
    pub inject: Option<&'a dyn Fn(usize, &mut dyn FnMut(usize, bool, bool, usize))>,
    pub inject_meas: Option<&'a dyn Fn(usize, &mut dyn FnMut(usize))>,
}

/// Run frame propagation; returns the measurement-flip table (rows = record index).
pub(crate) fn propagate(cfg: &Propagation, rng: &mut Rng) -> Result<BitTable, String> {
    let c = cfg.circuit;
    let n = c.num_qubits();
    let lanes = cfg.lanes;
    let mut f = Frames { lanes, x: vec![0; n * lanes], z: vec![0; n * lanes] };
    let num_m = c.num_measurements();
    let mut rec = BitTable::new(num_m, lanes * 64);
    let mut m_idx = 0usize;
    let mut tmp = vec![0u64; lanes];
    let mut tmp2 = vec![0u64; lanes];
    if cfg.stochastic {
        random_words(rng, &mut f.z); // all qubits start in |0>: Z is a free stabilizer
    }
    for (ii, ins) in c.instructions.iter().enumerate() {
        let qs: Vec<usize> = ins.qubit_targets().map(|q| q as usize).collect();
        match ins.op.kind() {
            OpKind::Unitary => {
                if !ins.op.is_clifford_unitary() {
                    return Err(format!("{} is not a Clifford gate", ins.op.name()));
                }
                match ins.op {
                    Op::I | Op::X | Op::Y | Op::Z => {}
                    Op::H | Op::SqrtY | Op::SqrtYDag => {
                        for &q in &qs {
                            let (xs, zs) = (&mut f.x[q * lanes..(q + 1) * lanes], &mut f.z[q * lanes..(q + 1) * lanes]);
                            xs.swap_with_slice(zs);
                        }
                    }
                    Op::S | Op::SDag => {
                        for &q in &qs {
                            for l in 0..lanes {
                                f.z[q * lanes + l] ^= f.x[q * lanes + l];
                            }
                        }
                    }
                    Op::SqrtX | Op::SqrtXDag => {
                        for &q in &qs {
                            for l in 0..lanes {
                                f.x[q * lanes + l] ^= f.z[q * lanes + l];
                            }
                        }
                    }
                    Op::CX | Op::CY | Op::CZ | Op::Swap => {
                        for ch in qs.chunks(2) {
                            let (a, b) = (ch[0], ch[1]);
                            match ins.op {
                                Op::CX => {
                                    let (xa, xb) = Frames::two(&mut f.x, lanes, a, b);
                                    for l in 0..lanes {
                                        xb[l] ^= xa[l];
                                    }
                                    let (za, zb) = Frames::two(&mut f.z, lanes, a, b);
                                    for l in 0..lanes {
                                        za[l] ^= zb[l];
                                    }
                                }
                                Op::CZ => {
                                    for l in 0..lanes {
                                        let xa = f.x[a * lanes + l];
                                        let xb = f.x[b * lanes + l];
                                        f.z[a * lanes + l] ^= xb;
                                        f.z[b * lanes + l] ^= xa;
                                    }
                                }
                                Op::CY => {
                                    // CY = S_b · CX · S_dag_b ; frame: z_b ^= x_b, CX, z_b ^= x_b
                                    for l in 0..lanes {
                                        let (xa, za) = (f.x[a * lanes + l], f.z[a * lanes + l]);
                                        let (xb, zb) = (f.x[b * lanes + l], f.z[b * lanes + l]);
                                        let zb1 = zb ^ xb;
                                        let xb2 = xb ^ xa;
                                        let za2 = za ^ zb1;
                                        let zb3 = zb1 ^ xb2;
                                        f.x[b * lanes + l] = xb2;
                                        f.z[a * lanes + l] = za2;
                                        f.z[b * lanes + l] = zb3;
                                    }
                                }
                                _ => {
                                    let (xa, xb) = Frames::two(&mut f.x, lanes, a, b);
                                    xa.swap_with_slice(xb);
                                    let (za, zb) = Frames::two(&mut f.z, lanes, a, b);
                                    za.swap_with_slice(zb);
                                }
                            }
                        }
                    }
                    _ => unreachable!(),
                }
            }
            OpKind::Collapse => {
                let thr = threshold(ins.args.first().copied().unwrap_or(0.0));
                let push = |row_src: &[u64], rng: &mut Rng, rec: &mut BitTable, m_idx: &mut usize, tmp2: &mut Vec<u64>| {
                    let o = *m_idx * rec.words;
                    rec.data[o..o + lanes].copy_from_slice(row_src);
                    if cfg.stochastic && thr != 0 {
                        bernoulli_words(rng, thr, tmp2);
                        for l in 0..lanes {
                            rec.data[o + l] ^= tmp2[l];
                        }
                    }
                    if let Some(inj) = cfg.inject_meas {
                        inj(*m_idx, &mut |bit| rec.data[o + bit / 64] ^= 1u64 << (bit % 64));
                    }
                    *m_idx += 1;
                };
                match ins.op {
                    Op::MPP | Op::MXX | Op::MYY | Op::MZZ => {
                        for (terms, _inv) in ins.pauli_products() {
                            tmp.iter_mut().for_each(|w| *w = 0);
                            for &(p, q) in &terms {
                                let q = q as usize;
                                for l in 0..lanes {
                                    let xw = f.x[q * lanes + l];
                                    let zw = f.z[q * lanes + l];
                                    tmp[l] ^= match p {
                                        pauli::X => zw,
                                        pauli::Z => xw,
                                        pauli::Y => xw ^ zw,
                                        _ => 0,
                                    };
                                }
                            }
                            push(&tmp, rng, &mut rec, &mut m_idx, &mut tmp2);
                            if cfg.stochastic {
                                random_words(rng, &mut tmp);
                                for &(p, q) in &terms {
                                    let q = q as usize;
                                    for l in 0..lanes {
                                        if p & 1 != 0 {
                                            f.x[q * lanes + l] ^= tmp[l];
                                        }
                                        if p & 2 != 0 {
                                            f.z[q * lanes + l] ^= tmp[l];
                                        }
                                    }
                                }
                            }
                        }
                    }
                    _ => {
                        let basis = match ins.op {
                            Op::MX | Op::RX | Op::MRX => pauli::X,
                            Op::MY | Op::RY | Op::MRY => pauli::Y,
                            _ => pauli::Z,
                        };
                        let measures = ins.op.is_measurement();
                        let resets = matches!(ins.op, Op::R | Op::RX | Op::RY | Op::MR | Op::MRX | Op::MRY);
                        for &q in &qs {
                            if measures {
                                for l in 0..lanes {
                                    let xw = f.x[q * lanes + l];
                                    let zw = f.z[q * lanes + l];
                                    tmp[l] = match basis {
                                        pauli::X => zw,
                                        pauli::Y => xw ^ zw,
                                        _ => xw,
                                    };
                                }
                                push(&tmp, rng, &mut rec, &mut m_idx, &mut tmp2);
                            }
                            if resets {
                                f.xr(q).iter_mut().for_each(|w| *w = 0);
                                f.zr(q).iter_mut().for_each(|w| *w = 0);
                            }
                            if cfg.stochastic {
                                random_words(rng, &mut tmp);
                                for l in 0..lanes {
                                    if basis & 1 != 0 {
                                        f.x[q * lanes + l] ^= tmp[l];
                                    }
                                    if basis & 2 != 0 {
                                        f.z[q * lanes + l] ^= tmp[l];
                                    }
                                }
                            }
                        }
                    }
                }
            }
            OpKind::Noise => {
                if cfg.stochastic {
                    let thr = threshold(ins.args[0]);
                    if thr != 0 {
                        if ins.op == Op::Depolarize2 {
                            for ch in qs.chunks(2) {
                                let (a, b) = (ch[0], ch[1]);
                                for l in 0..lanes {
                                    let (mut xa, mut za, mut xb, mut zb) = (0u64, 0u64, 0u64, 0u64);
                                    for bit in 0..64 {
                                        let (pa, pb) = noise::channel::sample2(thr, rng);
                                        let m = 1u64 << bit;
                                        if pa & 1 != 0 { xa |= m; }
                                        if pa & 2 != 0 { za |= m; }
                                        if pb & 1 != 0 { xb |= m; }
                                        if pb & 2 != 0 { zb |= m; }
                                    }
                                    f.x[a * lanes + l] ^= xa;
                                    f.z[a * lanes + l] ^= za;
                                    f.x[b * lanes + l] ^= xb;
                                    f.z[b * lanes + l] ^= zb;
                                }
                            }
                        } else {
                            for &q in &qs {
                                for l in 0..lanes {
                                    let (mut xm, mut zm) = (0u64, 0u64);
                                    for bit in 0..64 {
                                        let p = noise::channel::sample1(ins.op, thr, rng);
                                        let m = 1u64 << bit;
                                        if p & 1 != 0 { xm |= m; }
                                        if p & 2 != 0 { zm |= m; }
                                    }
                                    f.x[q * lanes + l] ^= xm;
                                    f.z[q * lanes + l] ^= zm;
                                }
                            }
                        }
                    }
                }
            }
            OpKind::Annotation => {}
        }
        if let Some(inj) = cfg.inject {
            inj(ii, &mut |q, xb, zb, bit| {
                let (w, m) = (bit / 64, 1u64 << (bit % 64));
                if xb {
                    f.x[q * lanes + w] ^= m;
                }
                if zb {
                    f.z[q * lanes + w] ^= m;
                }
            });
        }
    }
    let _ = hit;
    Ok(rec)
}

/// Compute detector/observable flip tables from a measurement-flip table.
pub(crate) fn detector_tables(c: &Circuit, flips: &BitTable) -> Result<(BitTable, BitTable), String> {
    let (dets, obs) = c.detector_and_observable_records()?;
    let words = flips.words;
    let mk = |list: &Vec<Vec<usize>>| {
        let mut t = BitTable::new(list.len(), flips.cols);
        for (i, recs) in list.iter().enumerate() {
            for &m in recs {
                for k in 0..words {
                    t.data[i * words + k] ^= flips.data[m * words + k];
                }
            }
        }
        t
    };
    Ok((mk(&dets), mk(&obs)))
}

/// Shots per internal batch (multiple of 64) — bounds memory, does not change results.
const BATCH_LANES: usize = 256;

/// Frame-sample `shots` measurement records. Returns rows = measurement, cols = shot,
/// already XORed with the noiseless reference sample.
pub fn sample_measurements(c: &Circuit, shots: usize, seed: u64) -> Result<BitTable, String> {
    let mut rng = Rng::new(seed);
    let reference = run_shot(&c.without_noise(), rng.next_u64())?;
    let mut out = BitTable::new(c.num_measurements(), shots);
    let mut done = 0;
    while done < shots {
        let lanes = (shots - done).div_ceil(64).min(BATCH_LANES);
        let flips = propagate(&Propagation { circuit: c, lanes, stochastic: true, inject: None, inject_meas: None }, &mut rng)?;
        let take = (lanes * 64).min(shots - done);
        for m in 0..out.rows {
            for s in 0..take {
                out.set(m, done + s, flips.get(m, s) ^ reference[m]);
            }
        }
        done += take;
    }
    Ok(out)
}

/// Frame-sample detection events and observable flips (relative to the
/// noiseless reference, as Stim's detector sampler reports them).
pub fn sample_detectors(c: &Circuit, shots: usize, seed: u64) -> Result<DetectorSamples, String> {
    let mut rng = Rng::new(seed);
    // Reference sample: consumes one draw so the seed stream matches sample_measurements.
    let _ = rng.next_u64();
    let nd = c.num_detectors();
    let no = c.num_observables();
    let mut detectors = BitTable::new(nd, shots);
    let mut observables = BitTable::new(no, shots);
    let mut done = 0;
    while done < shots {
        let lanes = (shots - done).div_ceil(64).min(BATCH_LANES);
        let flips = propagate(&Propagation { circuit: c, lanes, stochastic: true, inject: None, inject_meas: None }, &mut rng)?;
        let (d, o) = detector_tables(c, &flips)?;
        let take = (lanes * 64).min(shots - done);
        if done % 64 == 0 {
            // fast path: whole words
            let w0 = done / 64;
            let nw = take.div_ceil(64);
            for (src, dst) in [(&d, &mut detectors), (&o, &mut observables)] {
                for r in 0..src.rows {
                    for k in 0..nw {
                        let mut v = src.data[r * src.words + k];
                        if k == nw - 1 && take % 64 != 0 {
                            v &= (1u64 << (take % 64)) - 1;
                        }
                        dst.data[r * dst.words + w0 + k] = v;
                    }
                }
            }
        }
        done += take;
    }
    Ok(DetectorSamples { detectors, observables })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_matches_reference_semantics() {
        let c = Circuit::parse("H 0\nCX 0 1\nM 0 1\nRX 2\nMX 2\nMPP X0*X1 Z0*Z1").unwrap();
        let s = sample_measurements(&c, 2000, 9).unwrap();
        let mut ones = 0;
        for shot in 0..2000 {
            assert_eq!(s.get(0, shot), s.get(1, shot));
            assert!(!s.get(2, shot));
            assert!(!s.get(4, shot)); // ZZ after measuring Z0, Z1 equal
            ones += s.get(0, shot) as usize;
        }
        // first measurement is a fair coin
        assert!((ones as f64 / 2000.0 - 0.5).abs() < 0.05);
        // X0X1 after Z measurements is random
        let xx = (0..2000).filter(|&k| s.get(3, k)).count();
        assert!((xx as f64 / 2000.0 - 0.5).abs() < 0.05);
    }

    #[test]
    fn noiseless_detectors_are_quiet_and_seed_deterministic() {
        let c = Circuit::parse("R 0 1 2\nH 0\nCX 0 1 1 2\nMPP Z0*Z1 Z1*Z2\nDETECTOR rec[-1]\nDETECTOR rec[-2]\nM 0 1 2\nDETECTOR rec[-1] rec[-2]\nOBSERVABLE_INCLUDE(0) rec[-1] rec[-2] rec[-3]").unwrap();
        let d = sample_detectors(&c, 1000, 1).unwrap();
        assert!(d.detectors.data.iter().all(|&w| w == 0));
        let noisy = Circuit::parse(&format!("X_ERROR(0.1) 0 1 2\n{}", c.to_text())).unwrap();
        let a = sample_detectors(&noisy, 777, 42).unwrap();
        let b = sample_detectors(&noisy, 777, 42).unwrap();
        assert_eq!(a.detectors, b.detectors);
        assert_eq!(a.observables, b.observables);
    }
}
