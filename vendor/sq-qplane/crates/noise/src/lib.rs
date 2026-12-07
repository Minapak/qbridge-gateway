//! Circuit-level Pauli noise.
//!
//! * [`channel`] — the stochastic channels the IR supports (X/Y/Z_ERROR,
//!   DEPOLARIZE1, DEPOLARIZE2, measurement result flips): how to sample them
//!   shot by shot, and how to expand them into independent Pauli components
//!   for detector-error-model extraction (same conversion Stim uses).
//! * [`NoiseModel`] — inserts those channels into a noiseless circuit
//!   (after-Clifford depolarization, measurement flips, reset flips, idle
//!   depolarization), parameter names matching `stim.Circuit.generated`.

use ir::op::{Op, OpKind};
use ir::{pauli, Circuit, Instruction, Rng};

pub mod channel {
    use super::*;

    /// The 15 non-identity two-qubit Paulis in Stim's DEPOLARIZE2 order
    /// (first qubit major, I X Y Z ordering, skipping II).
    pub const PAULI2: [(u8, u8); 15] = {
        const ORDER: [u8; 4] = [pauli::I, pauli::X, pauli::Y, pauli::Z];
        let mut out = [(0u8, 0u8); 15];
        let mut k = 0;
        let mut a = 0;
        while a < 4 {
            let mut b = 0;
            while b < 4 {
                if a != 0 || b != 0 {
                    out[k] = (ORDER[a], ORDER[b]);
                    k += 1;
                }
                b += 1;
            }
            a += 1;
        }
        out
    };
    const PAULI1: [u8; 3] = [pauli::X, pauli::Y, pauli::Z];

    /// Sample a single-qubit Pauli for a one-qubit channel (0 = no error).
    #[inline]
    pub fn sample1(op: Op, thr: u64, rng: &mut Rng) -> u8 {
        if !ir::rng::hit(rng, thr) || thr == 0 {
            return pauli::I;
        }
        match op {
            Op::XError => pauli::X,
            Op::YError => pauli::Y,
            Op::ZError => pauli::Z,
            Op::Depolarize1 => PAULI1[rng.below(3) as usize],
            _ => pauli::I,
        }
    }

    /// Sample a two-qubit Pauli for DEPOLARIZE2.
    #[inline]
    pub fn sample2(thr: u64, rng: &mut Rng) -> (u8, u8) {
        if thr == 0 || !ir::rng::hit(rng, thr) {
            return (pauli::I, pauli::I);
        }
        PAULI2[rng.below(15) as usize]
    }

    /// Independent-component probability equivalent to DEPOLARIZE1(p):
    /// three independent X, Y, Z errors each with q reproduce the disjoint
    /// channel exactly: (1-2q)^2 = 1 - 4p/3.
    pub fn depolarize1_independent(p: f64) -> f64 {
        0.5 - 0.5 * (1.0 - 4.0 * p / 3.0).max(0.0).sqrt()
    }

    /// Same for DEPOLARIZE2: (1-2q)^8 = 1 - 16p/15.
    pub fn depolarize2_independent(p: f64) -> f64 {
        0.5 - 0.5 * (1.0 - 16.0 * p / 15.0).max(0.0).powf(0.125)
    }

    /// Independent Pauli components of a channel: list of (Paulis on the
    /// channel's qubits, probability).
    pub fn components(op: Op, p: f64) -> Vec<(Vec<u8>, f64)> {
        match op {
            Op::XError => vec![(vec![pauli::X], p)],
            Op::YError => vec![(vec![pauli::Y], p)],
            Op::ZError => vec![(vec![pauli::Z], p)],
            Op::Depolarize1 => {
                let q = depolarize1_independent(p);
                PAULI1.iter().map(|&a| (vec![a], q)).collect()
            }
            Op::Depolarize2 => {
                let q = depolarize2_independent(p);
                PAULI2.iter().map(|&(a, b)| (vec![a, b], q)).collect()
            }
            _ => vec![],
        }
    }
}

/// Uniform circuit-level noise model. All probabilities default to 0.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NoiseModel {
    /// DEPOLARIZE1(p) after every 1-qubit unitary, DEPOLARIZE2(p) after every
    /// 2-qubit unitary (3-qubit gates: DEPOLARIZE1 on each qubit).
    pub after_clifford_depolarization: f64,
    /// Pauli error anticommuting with the measured basis just before each
    /// single-qubit measurement; result-flip probability for MPP/MXX/MYY/MZZ.
    pub before_measure_flip_probability: f64,
    /// Pauli error anticommuting with the reset basis right after resets.
    pub after_reset_flip_probability: f64,
    /// DEPOLARIZE1(p) on every qubit idle during a TICK-delimited layer.
    pub idle_depolarization: f64,
}

impl NoiseModel {
    /// Standard "uniform depolarizing" (SD6-like) model at strength p.
    pub fn uniform(p: f64) -> Self {
        NoiseModel {
            after_clifford_depolarization: p,
            before_measure_flip_probability: p,
            after_reset_flip_probability: p,
            idle_depolarization: 0.0,
        }
    }

    pub fn is_noiseless(&self) -> bool {
        self.after_clifford_depolarization == 0.0
            && self.before_measure_flip_probability == 0.0
            && self.after_reset_flip_probability == 0.0
            && self.idle_depolarization == 0.0
    }

    /// Return a copy of `circuit` with noise channels inserted.
    pub fn apply(&self, circuit: &Circuit) -> Circuit {
        let n = circuit.num_qubits();
        let mut out = Circuit::new();
        let mut busy = vec![false; n];
        let p1 = self.after_clifford_depolarization;
        let pm = self.before_measure_flip_probability;
        let pr = self.after_reset_flip_probability;
        let flush_idle = |out: &mut Circuit, busy: &mut Vec<bool>| {
            if self.idle_depolarization > 0.0 {
                let idle: Vec<u32> = (0..busy.len() as u32).filter(|&q| !busy[q as usize]).collect();
                out.append(Op::Depolarize1, &idle, &[self.idle_depolarization]);
            }
            busy.iter_mut().for_each(|b| *b = false);
        };
        for ins in &circuit.instructions {
            for q in ins.qubit_targets() {
                if ins.op.kind() == OpKind::Unitary || ins.op.kind() == OpKind::Collapse {
                    busy[q as usize] = true;
                }
            }
            match ins.op.kind() {
                OpKind::Unitary => {
                    out.push(ins.clone());
                    if p1 > 0.0 && ins.op != Op::I {
                        let qs: Vec<u32> = ins.qubit_targets().collect();
                        match ins.op.arity() {
                            2 => out.append(Op::Depolarize2, &qs, &[p1]),
                            _ => out.append(Op::Depolarize1, &qs, &[p1]),
                        }
                    }
                }
                OpKind::Collapse => {
                    let qs: Vec<u32> = ins.qubit_targets().collect();
                    let pre = match ins.op {
                        Op::M | Op::MR | Op::MY | Op::MRY => Some(Op::XError),
                        Op::MX | Op::MRX => Some(Op::ZError),
                        _ => None,
                    };
                    let mut ins2 = ins.clone();
                    if pm > 0.0 {
                        match pre {
                            Some(e) => out.append(e, &qs, &[pm]),
                            None if ins.op.is_measurement() => {
                                let prev = ins2.args.first().copied().unwrap_or(0.0);
                                ins2.args = vec![ir::dem::xor_prob(prev, pm)];
                            }
                            None => {}
                        }
                    }
                    out.push(ins2);
                    let post = match ins.op {
                        Op::R | Op::MR | Op::RY | Op::MRY => Some(Op::XError),
                        Op::RX | Op::MRX => Some(Op::ZError),
                        _ => None,
                    };
                    if let (Some(e), true) = (post, pr > 0.0) {
                        out.append(e, &qs, &[pr]);
                    }
                }
                OpKind::Noise => out.push(ins.clone()),
                OpKind::Annotation => {
                    if ins.op == Op::Tick {
                        flush_idle(&mut out, &mut busy);
                    }
                    out.push(ins.clone());
                }
            }
        }
        let _ = Instruction::qubits;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pauli2_order_matches_stim() {
        // Stim: IX IY IZ XI XX XY XZ YI ... ZZ
        assert_eq!(channel::PAULI2[0], (pauli::I, pauli::X));
        assert_eq!(channel::PAULI2[3], (pauli::X, pauli::I));
        assert_eq!(channel::PAULI2[14], (pauli::Z, pauli::Z));
    }

    #[test]
    fn independent_conversion_is_exact() {
        // Composing three independent q-errors gives total error p = 1-(1-q)^3 - ... check
        // via the closed form: P(no net error) = ((1+(1-2q)^2*3)/4).
        let p = 0.03;
        let q = channel::depolarize1_independent(p);
        let f = 1.0 - 2.0 * q;
        let p_identity = (1.0 + 3.0 * f * f) / 4.0;
        assert!((1.0 - p_identity - p).abs() < 1e-15);
        let q2 = channel::depolarize2_independent(p);
        let f2 = (1.0 - 2.0 * q2).powi(8);
        let p_identity2 = (1.0 + 15.0 * f2) / 16.0;
        assert!((1.0 - p_identity2 - p).abs() < 1e-15);
    }

    #[test]
    fn sampling_rates() {
        let mut rng = Rng::new(1);
        let thr = ir::rng::threshold(0.3);
        let n = 300_000;
        let mut counts = [0usize; 4];
        for _ in 0..n {
            counts[channel::sample1(Op::Depolarize1, thr, &mut rng) as usize] += 1;
        }
        for c in &counts[1..] {
            assert!(((*c as f64 / n as f64) - 0.1).abs() < 0.003);
        }
        let mut c2 = 0;
        for _ in 0..n {
            if channel::sample2(thr, &mut rng) != (0, 0) {
                c2 += 1;
            }
        }
        assert!(((c2 as f64 / n as f64) - 0.3).abs() < 0.004);
    }

    #[test]
    fn model_inserts_channels() {
        let c = Circuit::parse("R 0 1\nTICK\nH 0\nTICK\nCX 0 1\nTICK\nM 0 1\nMPP X0*X1").unwrap();
        let m = NoiseModel { idle_depolarization: 0.01, ..NoiseModel::uniform(0.001) };
        let t = m.apply(&c).to_text();
        assert!(t.contains("R 0 1\nX_ERROR(0.001) 0 1\n"));
        assert!(t.contains("H 0\nDEPOLARIZE1(0.001) 0\nDEPOLARIZE1(0.01) 1\nTICK"));
        assert!(t.contains("CX 0 1\nDEPOLARIZE2(0.001) 0 1\n"));
        assert!(t.contains("X_ERROR(0.001) 0 1\nM 0 1\n"));
        assert!(t.contains("MPP(0.001) X0*X1"));
    }
}
