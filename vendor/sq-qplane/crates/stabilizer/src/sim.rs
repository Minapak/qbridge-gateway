//! Shot-by-shot tableau simulation of a full circuit (gates, measurements,
//! resets, MPP/MXX/MYY/MZZ, noise channels).

use crate::tableau::Tableau;
use ir::op::{Op, OpKind};
use ir::rng::{hit, threshold};
use ir::{pauli, Circuit, Instruction, Rng};
use noise::channel;

pub struct TableauSimulator {
    pub tab: Tableau,
    pub record: Vec<bool>,
    rng: Rng,
}

impl TableauSimulator {
    pub fn new(num_qubits: usize, seed: u64) -> Self {
        TableauSimulator { tab: Tableau::new(num_qubits), record: Vec::new(), rng: Rng::new(seed) }
    }

    fn pauli_gate(&mut self, p: u8, q: usize) {
        match p {
            pauli::X => self.tab.x(q),
            pauli::Y => self.tab.y(q),
            pauli::Z => self.tab.z(q),
            _ => {}
        }
    }

    fn measure_z(&mut self, q: usize) -> bool {
        self.tab.measure_z(q, &mut self.rng).value
    }

    /// Z measurement of one qubit that also reports whether the outcome was
    /// random (true) or fixed by the state (false). Appends to `record`.
    pub fn measure_z_flagged(&mut self, q: usize) -> Result<(bool, bool), String> {
        if q >= self.tab.num_qubits() {
            return Err(format!("qubit {} out of range", q));
        }
        let o = self.tab.measure_z(q, &mut self.rng);
        self.record.push(o.value);
        Ok((o.value, !o.deterministic))
    }

    fn reset_z(&mut self, q: usize) {
        if self.measure_z(q) {
            self.tab.x(q);
        }
    }

    fn to_z_basis(&mut self, p: u8, q: usize) {
        match p {
            pauli::X => self.tab.h(q),
            pauli::Y => {
                self.tab.s_dag(q);
                self.tab.h(q);
            }
            _ => {}
        }
    }

    fn from_z_basis(&mut self, p: u8, q: usize) {
        match p {
            pauli::X => self.tab.h(q),
            pauli::Y => {
                self.tab.h(q);
                self.tab.s(q);
            }
            _ => {}
        }
    }

    /// Measure a Pauli product (distinct qubits). Returns the +1/-1 eigenvalue as bit.
    pub fn measure_product(&mut self, terms: &[(u8, u32)]) -> Result<bool, String> {
        let mut seen: Vec<u32> = terms.iter().map(|t| t.1).collect();
        seen.sort_unstable();
        seen.dedup();
        if seen.len() != terms.len() {
            return Err("Pauli product repeats a qubit".into());
        }
        let terms: Vec<(u8, u32)> = terms.iter().copied().filter(|t| t.0 != pauli::I).collect();
        if terms.is_empty() {
            return Ok(false);
        }
        for &(p, q) in &terms {
            self.to_z_basis(p, q as usize);
        }
        let q0 = terms[0].1 as usize;
        for &(_, q) in &terms[1..] {
            self.tab.cx(q as usize, q0);
        }
        let v = self.measure_z(q0);
        for &(_, q) in terms[1..].iter().rev() {
            self.tab.cx(q as usize, q0);
        }
        for &(p, q) in &terms {
            self.from_z_basis(p, q as usize);
        }
        Ok(v)
    }

    fn push_result(&mut self, v: bool, inv: bool, flip_thr: u64) {
        let flip = flip_thr != 0 && hit(&mut self.rng, flip_thr);
        self.record.push(v ^ inv ^ flip);
    }

    pub fn do_instruction(&mut self, ins: &Instruction) -> Result<(), String> {
        let qs: Vec<usize> = ins.qubit_targets().map(|q| q as usize).collect();
        if let Some(&m) = qs.iter().max() {
            if m >= self.tab.num_qubits() {
                return Err(format!("qubit {} out of range", m));
            }
        }
        match ins.op.kind() {
            OpKind::Unitary => {
                if !ins.op.is_clifford_unitary() {
                    return Err(format!("{} is not a Clifford gate (use the state-vector engine)", ins.op.name()));
                }
                let t = &mut self.tab;
                match ins.op {
                    Op::I => {}
                    Op::X => qs.iter().for_each(|&q| t.x(q)),
                    Op::Y => qs.iter().for_each(|&q| t.y(q)),
                    Op::Z => qs.iter().for_each(|&q| t.z(q)),
                    Op::H => qs.iter().for_each(|&q| t.h(q)),
                    Op::S => qs.iter().for_each(|&q| t.s(q)),
                    Op::SDag => qs.iter().for_each(|&q| t.s_dag(q)),
                    Op::SqrtX => qs.iter().for_each(|&q| t.sqrt_x(q)),
                    Op::SqrtXDag => qs.iter().for_each(|&q| t.sqrt_x_dag(q)),
                    Op::SqrtY => qs.iter().for_each(|&q| t.sqrt_y(q)),
                    Op::SqrtYDag => qs.iter().for_each(|&q| t.sqrt_y_dag(q)),
                    Op::CX => qs.chunks(2).for_each(|c| t.cx(c[0], c[1])),
                    Op::CY => qs.chunks(2).for_each(|c| t.cy(c[0], c[1])),
                    Op::CZ => qs.chunks(2).for_each(|c| t.cz(c[0], c[1])),
                    Op::Swap => qs.chunks(2).for_each(|c| t.swap(c[0], c[1])),
                    _ => unreachable!(),
                }
            }
            OpKind::Collapse => {
                let thr = threshold(ins.args.first().copied().unwrap_or(0.0));
                match ins.op {
                    Op::MPP | Op::MXX | Op::MYY | Op::MZZ => {
                        for (terms, inv) in ins.pauli_products() {
                            let v = self.measure_product(&terms)?;
                            self.push_result(v, inv, thr);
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
                        for t in &ins.targets {
                            let q = t.qubit().unwrap() as usize;
                            self.to_z_basis(basis, q);
                            if measures {
                                let v = self.measure_z(q);
                                self.push_result(v, t.inverted(), thr);
                                if resets && v {
                                    self.tab.x(q);
                                }
                            } else if resets {
                                self.reset_z(q);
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
                        let (a, b) = channel::sample2(thr, &mut self.rng);
                        self.pauli_gate(a, c[0]);
                        self.pauli_gate(b, c[1]);
                    }
                } else {
                    for &q in &qs {
                        let p = channel::sample1(ins.op, thr, &mut self.rng);
                        self.pauli_gate(p, q);
                    }
                }
            }
            OpKind::Annotation => {}
        }
        Ok(())
    }

    pub fn run(&mut self, c: &Circuit) -> Result<(), String> {
        for ins in &c.instructions {
            self.do_instruction(ins)?;
        }
        Ok(())
    }
}

/// Measurement record of one shot.
pub fn run_shot(c: &Circuit, seed: u64) -> Result<Vec<bool>, String> {
    let mut sim = TableauSimulator::new(c.num_qubits(), seed);
    sim.run(c)?;
    Ok(sim.record)
}

/// Shot-major measurement samples via repeated tableau simulation (slow
/// reference path; the frame sampler is the fast path).
pub fn sample_measurements(c: &Circuit, shots: usize, seed: u64) -> Result<Vec<Vec<bool>>, String> {
    let mut master = Rng::new(seed);
    (0..shots).map(|_| run_shot(c, master.next_u64())).collect()
}

/// Detector and observable values (absolute parities) of one measurement record.
pub fn parities(c: &Circuit, record: &[bool]) -> Result<(Vec<bool>, Vec<bool>), String> {
    let (dets, obs) = c.detector_and_observable_records()?;
    let f = |recs: &Vec<usize>| recs.iter().fold(false, |a, &m| a ^ record[m]);
    Ok((dets.iter().map(f).collect(), obs.iter().map(f).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mpp_matches_decomposition() {
        // GHZ: X0X1X2 = +1, Z0Z1 = +1, so MPP results are deterministic.
        let c = Circuit::parse("H 0\nCX 0 1 0 2\nMPP X0*X1*X2 Z0*Z1 !Z1*Z2\nMZZ 1 2\nMXX 0 1\nMYY 0 1").unwrap();
        for s in 0..20 {
            let r = run_shot(&c, s).unwrap();
            assert_eq!(&r[..3], &[false, false, true]);
            assert_eq!(r[3], false);
            assert_eq!(r[5], !r[4]); // Y0Y1 = -(X0X1)(Z0Z1)
        }
    }

    #[test]
    fn resets_and_bases() {
        let c = Circuit::parse("RX 0\nMX 0\nRY 1\nMY 1\nR 2\nX 2\nMR 2\nM 2\nMRX 0\nMX 0").unwrap();
        for s in 0..20 {
            assert_eq!(run_shot(&c, s).unwrap(), vec![false, false, true, false, false, false]);
        }
    }

    #[test]
    fn noise_rates() {
        let c = Circuit::parse("X_ERROR(0.2) 0\nM 0\nM(0.1) 1").unwrap();
        let s = sample_measurements(&c, 20000, 5).unwrap();
        let r0 = s.iter().filter(|r| r[0]).count() as f64 / 20000.0;
        let r1 = s.iter().filter(|r| r[1]).count() as f64 / 20000.0;
        assert!((r0 - 0.2).abs() < 0.015);
        assert!((r1 - 0.1).abs() < 0.012);
    }

    #[test]
    fn rejects_non_clifford() {
        let c = Circuit::parse("T 0\nM 0").unwrap();
        assert!(run_shot(&c, 0).is_err());
    }
}
