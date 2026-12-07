//! Dense state-vector simulator.
//!
//! * Little-endian: qubit q is bit q of the basis-state index (same as Qiskit),
//!   so amplitudes compare 1:1 with `qiskit_aer` statevectors.
//! * Gate matrices follow Qiskit's definitions exactly (no global-phase
//!   differences): RZ(θ) = diag(e^{-iθ/2}, e^{iθ/2}), U3 = Qiskit `U`, etc.
//! * Hard cap [`MAX_QUBITS`] = 25 (2^25 × 16 B = 512 MiB). Allocation is
//!   fallible: a state that does not fit returns an error instead of aborting.
//! * Mid-circuit measurement, reset, MPP/MXX/MYY/MZZ, Pauli noise channels
//!   (quantum trajectories) and detectors are supported for the IR.

use ir::op::{Op, OpKind};
use ir::rng::{hit, threshold};
use ir::{pauli, Circuit, Instruction, Rng};
use std::f64::consts::FRAC_1_SQRT_2;

pub const MAX_QUBITS: usize = 25;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct C64 {
    pub re: f64,
    pub im: f64,
}

impl C64 {
    pub const ZERO: C64 = C64 { re: 0.0, im: 0.0 };
    pub const ONE: C64 = C64 { re: 1.0, im: 0.0 };
    pub const I: C64 = C64 { re: 0.0, im: 1.0 };
    #[inline]
    pub const fn new(re: f64, im: f64) -> C64 {
        C64 { re, im }
    }
    #[inline]
    pub fn cis(t: f64) -> C64 {
        C64 { re: t.cos(), im: t.sin() }
    }
    #[inline]
    pub fn mul(self, o: C64) -> C64 {
        C64 { re: self.re * o.re - self.im * o.im, im: self.re * o.im + self.im * o.re }
    }
    #[inline]
    pub fn add(self, o: C64) -> C64 {
        C64 { re: self.re + o.re, im: self.im + o.im }
    }
    #[inline]
    pub fn scale(self, s: f64) -> C64 {
        C64 { re: self.re * s, im: self.im * s }
    }
    #[inline]
    pub fn norm_sqr(self) -> f64 {
        self.re * self.re + self.im * self.im
    }
}

pub type Mat2 = [[C64; 2]; 2];

/// 2×2 matrix of a single-qubit unitary (with params), Qiskit conventions.
pub fn matrix(op: Op, params: &[f64]) -> Option<Mat2> {
    let c = C64::new;
    let h = FRAC_1_SQRT_2;
    Some(match op {
        Op::I => [[C64::ONE, C64::ZERO], [C64::ZERO, C64::ONE]],
        Op::X => [[C64::ZERO, C64::ONE], [C64::ONE, C64::ZERO]],
        Op::Y => [[C64::ZERO, c(0.0, -1.0)], [C64::I, C64::ZERO]],
        Op::Z => [[C64::ONE, C64::ZERO], [C64::ZERO, c(-1.0, 0.0)]],
        Op::H => [[c(h, 0.0), c(h, 0.0)], [c(h, 0.0), c(-h, 0.0)]],
        Op::S => [[C64::ONE, C64::ZERO], [C64::ZERO, C64::I]],
        Op::SDag => [[C64::ONE, C64::ZERO], [C64::ZERO, c(0.0, -1.0)]],
        Op::T => [[C64::ONE, C64::ZERO], [C64::ZERO, c(h, h)]],
        Op::TDag => [[C64::ONE, C64::ZERO], [C64::ZERO, c(h, -h)]],
        Op::SqrtX => [[c(0.5, 0.5), c(0.5, -0.5)], [c(0.5, -0.5), c(0.5, 0.5)]],
        Op::SqrtXDag => [[c(0.5, -0.5), c(0.5, 0.5)], [c(0.5, 0.5), c(0.5, -0.5)]],
        Op::SqrtY => [[c(0.5, 0.5), c(-0.5, -0.5)], [c(0.5, 0.5), c(0.5, 0.5)]],
        Op::SqrtYDag => [[c(0.5, -0.5), c(0.5, -0.5)], [c(-0.5, 0.5), c(0.5, -0.5)]],
        Op::RotX => {
            let (s, co) = (params[0] / 2.0).sin_cos();
            [[c(co, 0.0), c(0.0, -s)], [c(0.0, -s), c(co, 0.0)]]
        }
        Op::RotY => {
            let (s, co) = (params[0] / 2.0).sin_cos();
            [[c(co, 0.0), c(-s, 0.0)], [c(s, 0.0), c(co, 0.0)]]
        }
        Op::RotZ | Op::CRotZ => [[C64::cis(-params[0] / 2.0), C64::ZERO], [C64::ZERO, C64::cis(params[0] / 2.0)]],
        Op::Phase | Op::CPhase => [[C64::ONE, C64::ZERO], [C64::ZERO, C64::cis(params[0])]],
        Op::U3 => {
            let (th, ph, la) = (params[0], params[1], params[2]);
            let (s, co) = (th / 2.0).sin_cos();
            [[c(co, 0.0), C64::cis(la).scale(-s)], [C64::cis(ph).scale(s), C64::cis(ph + la).scale(co)]]
        }
        _ => return None,
    })
}

#[derive(Clone, Debug)]
pub struct StateVector {
    n: usize,
    amps: Vec<C64>,
}

impl StateVector {
    /// |0…0⟩. Fails (without aborting) above MAX_QUBITS or if memory is short.
    pub fn new(n: usize) -> Result<Self, String> {
        if n > MAX_QUBITS {
            return Err(format!("{} qubits requested; the state-vector engine is limited to {}", n, MAX_QUBITS));
        }
        let dim = 1usize << n;
        let mut amps: Vec<C64> = Vec::new();
        amps.try_reserve_exact(dim)
            .map_err(|_| format!("cannot allocate {} bytes for a {}-qubit state", dim * 16, n))?;
        amps.resize(dim, C64::ZERO);
        amps[0] = C64::ONE;
        Ok(StateVector { n, amps })
    }

    pub fn num_qubits(&self) -> usize {
        self.n
    }
    pub fn amplitudes(&self) -> &[C64] {
        &self.amps
    }
    pub fn heap_bytes(&self) -> usize {
        self.amps.capacity() * 16
    }

    /// Apply `m` to `target`, conditioned on all bits in `ctrl_mask` being 1.
    pub fn apply_controlled(&mut self, ctrl_mask: usize, target: usize, m: &Mat2) {
        let step = 1usize << target;
        let dim = self.amps.len();
        let a = &mut self.amps;
        let mut base = 0;
        while base < dim {
            for i0 in base..base + step {
                if i0 & ctrl_mask != ctrl_mask {
                    continue;
                }
                let i1 = i0 | step;
                let (x0, x1) = (a[i0], a[i1]);
                a[i0] = m[0][0].mul(x0).add(m[0][1].mul(x1));
                a[i1] = m[1][0].mul(x0).add(m[1][1].mul(x1));
            }
            base += 2 * step;
        }
    }

    pub fn apply1(&mut self, target: usize, m: &Mat2) {
        self.apply_controlled(0, target, m);
    }

    /// Swap qubits a and b, conditioned on ctrl_mask.
    pub fn apply_swap(&mut self, ctrl_mask: usize, a: usize, b: usize) {
        let (ma, mb) = (1usize << a, 1usize << b);
        for i in 0..self.amps.len() {
            if i & ctrl_mask == ctrl_mask && i & ma != 0 && i & mb == 0 {
                let j = (i & !ma) | mb;
                self.amps.swap(i, j);
            }
        }
    }

    fn check(&self, qs: &[usize]) -> Result<(), String> {
        for &q in qs {
            if q >= self.n {
                return Err(format!("qubit {} out of range for {} qubits", q, self.n));
            }
        }
        Ok(())
    }

    /// Apply one unitary IR operation to its target group.
    pub fn apply_gate(&mut self, op: Op, params: &[f64], qs: &[usize]) -> Result<(), String> {
        self.check(qs)?;
        match op {
            Op::CX => self.apply_controlled(1 << qs[0], qs[1], &matrix(Op::X, &[]).unwrap()),
            Op::CY => self.apply_controlled(1 << qs[0], qs[1], &matrix(Op::Y, &[]).unwrap()),
            Op::CZ => self.apply_controlled(1 << qs[0], qs[1], &matrix(Op::Z, &[]).unwrap()),
            Op::CPhase | Op::CRotZ => self.apply_controlled(1 << qs[0], qs[1], &matrix(op, params).unwrap()),
            Op::Swap => self.apply_swap(0, qs[0], qs[1]),
            Op::CCX => self.apply_controlled((1 << qs[0]) | (1 << qs[1]), qs[2], &matrix(Op::X, &[]).unwrap()),
            Op::CSwap => self.apply_swap(1 << qs[0], qs[1], qs[2]),
            _ => {
                let m = matrix(op, params).ok_or_else(|| format!("{} is not a unitary gate", op.name()))?;
                self.apply1(qs[0], &m);
            }
        }
        Ok(())
    }

    /// Probability that qubit q reads 1.
    pub fn prob_one(&self, q: usize) -> f64 {
        let m = 1usize << q;
        self.amps.iter().enumerate().filter(|(i, _)| i & m != 0).map(|(_, a)| a.norm_sqr()).sum()
    }

    /// Projective Z measurement with collapse.
    pub fn measure_z(&mut self, q: usize, rng: &mut Rng) -> bool {
        let p1 = self.prob_one(q);
        let outcome = rng.f64() < p1;
        let keep_p = if outcome { p1 } else { 1.0 - p1 };
        let norm = 1.0 / keep_p.sqrt();
        let m = 1usize << q;
        for (i, a) in self.amps.iter_mut().enumerate() {
            if (i & m != 0) == outcome {
                *a = a.scale(norm);
            } else {
                *a = C64::ZERO;
            }
        }
        outcome
    }

    fn to_z_basis(&mut self, p: u8, q: usize) {
        match p {
            pauli::X => self.apply1(q, &matrix(Op::H, &[]).unwrap()),
            pauli::Y => {
                self.apply1(q, &matrix(Op::SDag, &[]).unwrap());
                self.apply1(q, &matrix(Op::H, &[]).unwrap());
            }
            _ => {}
        }
    }

    fn from_z_basis(&mut self, p: u8, q: usize) {
        match p {
            pauli::X => self.apply1(q, &matrix(Op::H, &[]).unwrap()),
            pauli::Y => {
                self.apply1(q, &matrix(Op::H, &[]).unwrap());
                self.apply1(q, &matrix(Op::S, &[]).unwrap());
            }
            _ => {}
        }
    }

    /// Measure a Pauli product on distinct qubits (eigenvalue -1 → true).
    pub fn measure_product(&mut self, terms: &[(u8, u32)], rng: &mut Rng) -> Result<bool, String> {
        let qs: Vec<usize> = terms.iter().map(|t| t.1 as usize).collect();
        self.check(&qs)?;
        let mut mask = 0usize;
        for &q in &qs {
            if mask & (1 << q) != 0 {
                return Err("Pauli product repeats a qubit".into());
            }
            mask |= 1 << q;
        }
        for &(p, q) in terms {
            self.to_z_basis(p, q as usize);
        }
        let zmask: usize = terms.iter().filter(|t| t.0 != pauli::I).fold(0, |a, t| a | (1 << t.1));
        let p1: f64 = self
            .amps
            .iter()
            .enumerate()
            .filter(|(i, _)| (i & zmask).count_ones() % 2 == 1)
            .map(|(_, a)| a.norm_sqr())
            .sum();
        let outcome = rng.f64() < p1;
        let keep = if outcome { p1 } else { 1.0 - p1 };
        let norm = 1.0 / keep.sqrt();
        for (i, a) in self.amps.iter_mut().enumerate() {
            if ((i & zmask).count_ones() % 2 == 1) == outcome {
                *a = a.scale(norm);
            } else {
                *a = C64::ZERO;
            }
        }
        for &(p, q) in terms {
            self.from_z_basis(p, q as usize);
        }
        Ok(outcome)
    }

    fn pauli(&mut self, p: u8, q: usize) {
        match p {
            pauli::X => self.apply1(q, &matrix(Op::X, &[]).unwrap()),
            pauli::Y => self.apply1(q, &matrix(Op::Y, &[]).unwrap()),
            pauli::Z => self.apply1(q, &matrix(Op::Z, &[]).unwrap()),
            _ => {}
        }
    }

    /// Execute one IR instruction (one trajectory). Measurement results are
    /// appended to `record`.
    pub fn do_instruction(&mut self, ins: &Instruction, rng: &mut Rng, record: &mut Vec<bool>) -> Result<(), String> {
        let qs: Vec<usize> = ins.qubit_targets().map(|q| q as usize).collect();
        self.check(&qs)?;
        match ins.op.kind() {
            OpKind::Unitary => {
                for g in qs.chunks(ins.op.arity()) {
                    self.apply_gate(ins.op, &ins.args, g)?;
                }
            }
            OpKind::Collapse => {
                let thr = threshold(ins.args.first().copied().unwrap_or(0.0));
                let flip = |rng: &mut Rng| thr != 0 && hit(rng, thr);
                match ins.op {
                    Op::MPP | Op::MXX | Op::MYY | Op::MZZ => {
                        for (terms, inv) in ins.pauli_products() {
                            let v = self.measure_product(&terms, rng)?;
                            record.push(v ^ inv ^ flip(rng));
                        }
                    }
                    _ => {
                        let basis = match ins.op {
                            Op::MX | Op::RX | Op::MRX => pauli::X,
                            Op::MY | Op::RY | Op::MRY => pauli::Y,
                            _ => pauli::Z,
                        };
                        let resets = matches!(ins.op, Op::R | Op::RX | Op::RY | Op::MR | Op::MRX | Op::MRY);
                        for t in &ins.targets {
                            let q = t.qubit().unwrap() as usize;
                            self.to_z_basis(basis, q);
                            let v = self.measure_z(q, rng);
                            if ins.op.is_measurement() {
                                record.push(v ^ t.inverted() ^ flip(rng));
                            }
                            if resets && v {
                                self.pauli(pauli::X, q);
                            }
                            self.from_z_basis(basis, q);
                        }
                    }
                }
            }
            OpKind::Noise => {
                let thr = threshold(ins.args[0]);
                if ins.op == Op::Depolarize2 {
                    for c in qs.chunks(2) {
                        let (a, b) = noise::channel::sample2(thr, rng);
                        self.pauli(a, c[0]);
                        self.pauli(b, c[1]);
                    }
                } else {
                    for &q in &qs {
                        let p = noise::channel::sample1(ins.op, thr, rng);
                        self.pauli(p, q);
                    }
                }
            }
            OpKind::Annotation => {}
        }
        Ok(())
    }

    /// Run a whole circuit (one trajectory) and return the measurement record.
    pub fn run(&mut self, c: &Circuit, rng: &mut Rng) -> Result<Vec<bool>, String> {
        let mut record = Vec::new();
        for ins in &c.instructions {
            self.do_instruction(ins, rng, &mut record)?;
        }
        Ok(record)
    }

    /// Sample `shots` basis states from the current state without collapse.
    pub fn sample_basis(&self, shots: usize, rng: &mut Rng) -> Vec<u64> {
        let mut cdf = Vec::with_capacity(self.amps.len());
        let mut acc = 0.0;
        for a in &self.amps {
            acc += a.norm_sqr();
            cdf.push(acc);
        }
        (0..shots)
            .map(|_| {
                let r = rng.f64() * acc;
                cdf.partition_point(|&x| x <= r).min(self.amps.len() - 1) as u64
            })
            .collect()
    }
}

/// Final state of a unitary-only circuit (no collapse, no noise).
pub fn simulate_unitary(c: &Circuit, num_qubits: Option<usize>) -> Result<StateVector, String> {
    let n = num_qubits.unwrap_or_else(|| c.num_qubits());
    let mut sv = StateVector::new(n)?;
    for ins in &c.instructions {
        match ins.op.kind() {
            OpKind::Unitary => {
                let qs: Vec<usize> = ins.qubit_targets().map(|q| q as usize).collect();
                for g in qs.chunks(ins.op.arity()) {
                    sv.apply_gate(ins.op, &ins.args, g)?;
                }
            }
            OpKind::Annotation => {}
            _ => return Err(format!("{} is not unitary; use StateVector::run", ins.op.name())),
        }
    }
    Ok(sv)
}

/// Measurement records for `shots` independent trajectories. When the only
/// collapses are terminal Z measurements and there is no noise, the state is
/// simulated once and sampled (fast path); otherwise each shot is a trajectory.
pub fn sample(c: &Circuit, shots: usize, seed: u64) -> Result<Vec<Vec<bool>>, String> {
    let mut rng = Rng::new(seed);
    let n = c.num_qubits();
    let first_collapse = c.instructions.iter().position(|i| i.op.kind() == OpKind::Collapse);
    let terminal = match first_collapse {
        None => true,
        Some(k) => c.instructions[k..]
            .iter()
            .all(|i| (i.op == Op::M && i.args.is_empty()) || i.op.kind() == OpKind::Annotation),
    } && !c.has_noise();
    if terminal {
        let k = first_collapse.unwrap_or(c.instructions.len());
        let prefix = Circuit { instructions: c.instructions[..k].to_vec() };
        let sv = simulate_unitary(&prefix, Some(n))?;
        let targets: Vec<(usize, bool)> = c.instructions[k..]
            .iter()
            .filter(|i| i.op == Op::M)
            .flat_map(|i| i.targets.iter().map(|t| (t.qubit().unwrap() as usize, t.inverted())))
            .collect();
        let basis = sv.sample_basis(shots, &mut rng);
        return Ok(basis.iter().map(|b| targets.iter().map(|&(q, inv)| (b >> q & 1 == 1) ^ inv).collect()).collect());
    }
    let mut out = Vec::with_capacity(shots);
    for _ in 0..shots {
        let mut sv = StateVector::new(n)?;
        out.push(sv.run(c, &mut rng)?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: C64, b: C64) -> bool {
        (a.re - b.re).abs() < 1e-12 && (a.im - b.im).abs() < 1e-12
    }

    #[test]
    fn bell_state() {
        let c = Circuit::parse("H 0\nCX 0 1").unwrap();
        let sv = simulate_unitary(&c, None).unwrap();
        let h = FRAC_1_SQRT_2;
        let a = sv.amplitudes();
        assert!(close(a[0], C64::new(h, 0.0)) && close(a[3], C64::new(h, 0.0)));
        assert!(close(a[1], C64::ZERO) && close(a[2], C64::ZERO));
    }

    #[test]
    fn little_endian_ordering() {
        let sv = simulate_unitary(&Circuit::parse("X 1").unwrap(), Some(3)).unwrap();
        assert!(close(sv.amplitudes()[2], C64::ONE));
    }

    #[test]
    fn gate_identities() {
        let a = simulate_unitary(&Circuit::parse("SQRT_X 0\nSQRT_X 0").unwrap(), None).unwrap();
        assert!(close(a.amplitudes()[1], C64::ONE));
        let b = simulate_unitary(&Circuit::parse("SQRT_Y 0\nSQRT_Y 0").unwrap(), None).unwrap();
        assert!(close(b.amplitudes()[1], C64::I)); // Y|0> = i|1>
        let t = simulate_unitary(&Circuit::parse("H 0\nT 0\nT 0").unwrap(), None).unwrap();
        let s = simulate_unitary(&Circuit::parse("H 0\nS 0").unwrap(), None).unwrap();
        assert!(close(t.amplitudes()[1], s.amplitudes()[1]));
        let u = simulate_unitary(&Circuit::parse("U3(0.7, -1.5707963267948966, 1.5707963267948966) 0").unwrap(), None).unwrap();
        let r = simulate_unitary(&Circuit::parse("ROT_X(0.7) 0").unwrap(), None).unwrap();
        assert!(close(u.amplitudes()[0], r.amplitudes()[0]) && close(u.amplitudes()[1], r.amplitudes()[1]));
    }

    #[test]
    fn cap_enforced() {
        assert!(StateVector::new(26).is_err());
    }

    #[test]
    fn measurement_and_mpp_agree_with_stabilizer_semantics() {
        let c = Circuit::parse("H 0\nCX 0 1 0 2\nMPP X0*X1*X2 !Z0*Z1\nMZZ 1 2\nM 0 1").unwrap();
        let s = sample(&c, 200, 3).unwrap();
        for r in &s {
            assert_eq!(&r[..3], &[false, true, false]);
            assert_eq!(r[3], r[4]);
        }
    }

    #[test]
    fn terminal_fast_path_statistics() {
        let c = Circuit::parse("ROT_Y(1.0) 0\nM 0").unwrap();
        let s = sample(&c, 40000, 1).unwrap();
        let p = s.iter().filter(|r| r[0]).count() as f64 / 40000.0;
        assert!((p - (0.5f64).sin().powi(2)).abs() < 0.01);
    }
}
