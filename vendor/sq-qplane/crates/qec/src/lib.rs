//! QEC memory-experiment circuits and the sample → decode → logical-error loop.
//!
//! * [`repetition_code_memory`] — bit-flip repetition code, same layout as
//!   Stim's `repetition_code:memory` (data on even, measure qubits on odd indices).
//! * [`rotated_surface_code_memory`] — rotated surface code, any odd d ≥ 3,
//!   Z or X memory. X checks use the "Z" CNOT order (NW, NE, SW, SE) and Z checks
//!   the "N" order (NW, SW, NE, SE) so hook errors run perpendicular to the
//!   logical operator they could shorten (circuit distance stays d).
//! * Noise: [`Noise::CodeCapacity`] (data errors only, perfect extraction),
//!   [`Noise::Phenomenological`] (data errors every round + measurement flips),
//!   [`Noise::Circuit`] (gate/reset/measure/idle channels from `noise::NoiseModel`
//!   plus optional before-round data depolarization — parameter names match
//!   `stim.Circuit.generated`).

use ir::op::Op;
use ir::{Circuit, Instruction, Target};
use noise::NoiseModel;
use stabilizer::{extract_dem, sample_detectors, DemOptions};
use uf_decoder::UnionFindDecoder;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Basis {
    Z,
    X,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Noise {
    None,
    /// X_ERROR(p) (Z_ERROR for X memory) on every data qubit once; noiseless
    /// syndrome extraction.
    CodeCapacity { p: f64 },
    /// Data error with probability p before every round and syndrome
    /// measurement flips with probability p; final data readout perfect.
    Phenomenological { p: f64 },
    /// Circuit-level model.
    Circuit { model: NoiseModel, before_round_data_depolarization: f64 },
}

impl Noise {
    /// Uniform circuit-level noise at strength p on every channel
    /// (equivalent to Stim's generated circuits with all four parameters = p).
    pub fn uniform_circuit(p: f64) -> Noise {
        Noise::Circuit { model: NoiseModel::uniform(p), before_round_data_depolarization: p }
    }
}

fn rec(k: i32) -> Target {
    Target::Rec(k)
}

fn coords(c: &mut Circuit, q: u32, xy: &[f64]) {
    c.push(Instruction::new(Op::QubitCoords, xy.to_vec(), vec![Target::q(q)]));
}

fn detector(c: &mut Circuit, xyz: &[f64], recs: Vec<Target>) {
    c.push(Instruction::new(Op::Detector, xyz.to_vec(), recs));
}

/// Wraps generation: emits the noiseless skeleton, then applies the circuit model.
fn finish(skeleton: Circuit, noise: &Noise) -> Circuit {
    match noise {
        Noise::Circuit { model, .. } => model.apply(&skeleton),
        _ => skeleton,
    }
}

fn data_noise(c: &mut Circuit, data: &[u32], noise: &Noise, basis: Basis, round: usize) {
    let flip = if basis == Basis::Z { Op::XError } else { Op::ZError };
    match *noise {
        Noise::CodeCapacity { p } if round == 0 => c.append(flip, data, &[p]),
        Noise::Phenomenological { p } => c.append(flip, data, &[p]),
        Noise::Circuit { before_round_data_depolarization: p, .. } if p > 0.0 => c.append(Op::Depolarize1, data, &[p]),
        _ => {}
    }
}

fn syndrome_flip(noise: &Noise) -> Vec<f64> {
    match *noise {
        Noise::Phenomenological { p } => vec![p],
        _ => vec![],
    }
}

/// Repetition-code memory experiment: `d` data qubits, `rounds` ≥ 1 rounds.
/// Observable 0 = the last data qubit (as in Stim's generator).
pub fn repetition_code_memory(d: usize, rounds: usize, noise: &Noise) -> Result<Circuit, String> {
    if d < 2 || rounds < 1 {
        return Err("repetition code needs d >= 2 and rounds >= 1".into());
    }
    let data: Vec<u32> = (0..d as u32).map(|i| 2 * i).collect();
    let anc: Vec<u32> = (0..d as u32 - 1).map(|i| 2 * i + 1).collect();
    let na = anc.len() as i32;
    let mut c = Circuit::new();
    for q in 0..(2 * d - 1) as u32 {
        coords(&mut c, q, &[q as f64]);
    }
    let all: Vec<u32> = (0..(2 * d - 1) as u32).collect();
    c.append(Op::R, &all, &[]);
    c.tick();
    let flip = syndrome_flip(noise);
    for r in 0..rounds {
        data_noise(&mut c, &data, noise, Basis::Z, r);
        let l1: Vec<u32> = anc.iter().flat_map(|&a| [a - 1, a]).collect();
        c.append(Op::CX, &l1, &[]);
        c.tick();
        let l2: Vec<u32> = anc.iter().flat_map(|&a| [a + 1, a]).collect();
        c.append(Op::CX, &l2, &[]);
        c.tick();
        c.append(Op::MR, &anc, &flip);
        for (k, &a) in anc.iter().enumerate() {
            let back = na - k as i32;
            let mut recs = vec![rec(-back)];
            if r > 0 {
                recs.push(rec(-back - na));
            }
            detector(&mut c, &[a as f64, r as f64], recs);
        }
        c.tick();
    }
    c.append(Op::M, &data, &[]);
    let nd = d as i32;
    for (k, &a) in anc.iter().enumerate() {
        // data a-1 is index k, data a+1 is index k+1 in the final M
        let recs = vec![rec(-(nd - k as i32)), rec(-(nd - k as i32 - 1)), rec(-nd - (na - k as i32))];
        detector(&mut c, &[a as f64, rounds as f64], recs);
    }
    c.push(Instruction::new(Op::ObservableInclude, vec![0.0], vec![rec(-1)]));
    Ok(finish(c, noise))
}

/// One stabilizer of the rotated surface code.
#[derive(Clone, Debug)]
pub struct Plaquette {
    pub is_x: bool,
    /// Ancilla qubit index.
    pub ancilla: u32,
    /// Data qubits in CNOT order (None where the plaquette is cut by a boundary).
    pub order: [Option<u32>; 4],
    /// (x, y) coordinates of the ancilla.
    pub xy: (f64, f64),
}

/// Rotated surface code layout. Data (r, c) has index r*d + c and coordinates
/// (2c+1, 2r+1). Logical Z = Z on row 0, logical X = X on column 0.
#[derive(Clone, Debug)]
pub struct RotatedLayout {
    pub d: usize,
    pub plaquettes: Vec<Plaquette>,
}

impl RotatedLayout {
    pub fn new(d: usize) -> Result<Self, String> {
        if d < 3 || d % 2 == 0 {
            return Err("rotated surface code needs odd d >= 3".into());
        }
        let di = d as i64;
        let mut plaquettes = Vec::new();
        let mut next = (d * d) as u32;
        for pr in -1..di {
            for pc in -1..di {
                let is_x = (pr + pc).rem_euclid(2) == 0;
                let on = |r: i64, c: i64| -> Option<u32> {
                    if r >= 0 && r < di && c >= 0 && c < di {
                        Some((r * di + c) as u32)
                    } else {
                        None
                    }
                };
                let nw = on(pr, pc);
                let ne = on(pr, pc + 1);
                let sw = on(pr + 1, pc);
                let se = on(pr + 1, pc + 1);
                let count = [nw, ne, sw, se].iter().filter(|x| x.is_some()).count();
                let keep = match count {
                    4 => true,
                    2 => {
                        let top_bottom = pr == -1 || pr == di - 1;
                        let left_right = pc == -1 || pc == di - 1;
                        (top_bottom && is_x && !left_right) || (left_right && !is_x && !top_bottom)
                    }
                    _ => false,
                };
                if !keep {
                    continue;
                }
                let order = if is_x { [nw, ne, sw, se] } else { [nw, sw, ne, se] };
                plaquettes.push(Plaquette { is_x, ancilla: next, order, xy: (2.0 * pc as f64 + 2.0, 2.0 * pr as f64 + 2.0) });
                next += 1;
            }
        }
        Ok(RotatedLayout { d, plaquettes })
    }

    pub fn num_qubits(&self) -> usize {
        self.d * self.d + self.plaquettes.len()
    }

    pub fn logical(&self, basis: Basis) -> Vec<u32> {
        let d = self.d as u32;
        match basis {
            Basis::Z => (0..d).collect(),                // row 0
            Basis::X => (0..d).map(|r| r * d).collect(), // column 0
        }
    }
}

/// Rotated surface code memory experiment.
pub fn rotated_surface_code_memory(d: usize, rounds: usize, basis: Basis, noise: &Noise) -> Result<Circuit, String> {
    if rounds < 1 {
        return Err("rounds must be >= 1".into());
    }
    let lay = RotatedLayout::new(d)?;
    let nd2 = (d * d) as u32;
    let data: Vec<u32> = (0..nd2).collect();
    let anc: Vec<u32> = lay.plaquettes.iter().map(|p| p.ancilla).collect();
    let xanc: Vec<u32> = lay.plaquettes.iter().filter(|p| p.is_x).map(|p| p.ancilla).collect();
    let na = anc.len() as i32;
    let mut c = Circuit::new();
    for r in 0..d {
        for col in 0..d {
            coords(&mut c, (r * d + col) as u32, &[2.0 * col as f64 + 1.0, 2.0 * r as f64 + 1.0]);
        }
    }
    for p in &lay.plaquettes {
        coords(&mut c, p.ancilla, &[p.xy.0, p.xy.1]);
    }
    if basis == Basis::Z {
        c.append(Op::R, &data, &[]);
    } else {
        c.append(Op::RX, &data, &[]);
    }
    c.append(Op::R, &anc, &[]);
    c.tick();
    let flip = syndrome_flip(noise);
    for r in 0..rounds {
        data_noise(&mut c, &data, noise, basis, r);
        c.append(Op::H, &xanc, &[]);
        c.tick();
        for step in 0..4 {
            let mut pairs = Vec::new();
            for p in &lay.plaquettes {
                if let Some(dq) = p.order[step] {
                    if p.is_x {
                        pairs.extend([p.ancilla, dq]);
                    } else {
                        pairs.extend([dq, p.ancilla]);
                    }
                }
            }
            c.append(Op::CX, &pairs, &[]);
            c.tick();
        }
        c.append(Op::H, &xanc, &[]);
        c.tick();
        c.append(Op::MR, &anc, &flip);
        for (k, p) in lay.plaquettes.iter().enumerate() {
            let back = na - k as i32;
            let matches_basis = p.is_x == (basis == Basis::X);
            if r == 0 && !matches_basis {
                continue; // not deterministic in the first round
            }
            let mut recs = vec![rec(-back)];
            if r > 0 {
                recs.push(rec(-back - na));
            }
            detector(&mut c, &[p.xy.0, p.xy.1, r as f64], recs);
        }
        c.tick();
    }
    if basis == Basis::Z {
        c.append(Op::M, &data, &[]);
    } else {
        c.append(Op::MX, &data, &[]);
    }
    let ndata = nd2 as i32;
    for (k, p) in lay.plaquettes.iter().enumerate() {
        if p.is_x != (basis == Basis::X) {
            continue;
        }
        let mut recs: Vec<Target> = p.order.iter().flatten().map(|&dq| rec(dq as i32 - ndata)).collect();
        recs.push(rec(-ndata - (na - k as i32)));
        detector(&mut c, &[p.xy.0, p.xy.1, rounds as f64], recs);
    }
    let obs: Vec<Target> = lay.logical(basis).iter().map(|&dq| rec(dq as i32 - ndata)).collect();
    c.push(Instruction::new(Op::ObservableInclude, vec![0.0], obs));
    Ok(finish(c, noise))
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExperimentResult {
    pub shots: usize,
    pub logical_errors: usize,
    pub logical_error_rate: f64,
    /// 1σ binomial standard error.
    pub std_error: f64,
    pub num_detectors: usize,
    pub num_edges: usize,
    /// Per-shot predictions (bit k = observable k), only when requested.
    pub predictions: Option<Vec<u64>>,
}

/// Shot-major fired-detector lists from detector-major samples.
pub fn fired_lists(s: &stabilizer::DetectorSamples) -> Vec<Vec<u32>> {
    let t = &s.detectors;
    let mut out = vec![Vec::new(); t.cols];
    for d in 0..t.rows {
        for (k, &w) in t.row(d).iter().enumerate() {
            let mut w = w;
            while w != 0 {
                let b = w.trailing_zeros() as usize;
                w &= w - 1;
                let shot = k * 64 + b;
                if shot < t.cols {
                    out[shot].push(d as u32);
                }
            }
        }
    }
    out
}

/// Observable flip masks per shot.
pub fn observable_masks(s: &stabilizer::DetectorSamples) -> Vec<u64> {
    let t = &s.observables;
    (0..t.cols).map(|shot| (0..t.rows).fold(0u64, |m, o| m | ((t.get(o, shot) as u64) << o))).collect()
}

/// Sample `shots` with the frame simulator, decode with Union-Find, count
/// logical errors.
pub fn run_memory_experiment(c: &Circuit, shots: usize, seed: u64, keep_predictions: bool) -> Result<ExperimentResult, String> {
    let dem = extract_dem(c, DemOptions::default())?;
    let mut uf = UnionFindDecoder::from_dem(&dem)?;
    let samples = sample_detectors(c, shots, seed)?;
    let fired = fired_lists(&samples);
    let obs = observable_masks(&samples);
    let mut errors = 0;
    let mut preds = Vec::with_capacity(if keep_predictions { shots } else { 0 });
    for s in 0..shots {
        let p = uf.decode(&fired[s]);
        if p != obs[s] {
            errors += 1;
        }
        if keep_predictions {
            preds.push(p);
        }
    }
    let ler = errors as f64 / shots.max(1) as f64;
    Ok(ExperimentResult {
        shots,
        logical_errors: errors,
        logical_error_rate: ler,
        std_error: (ler * (1.0 - ler) / shots.max(1) as f64).sqrt(),
        num_detectors: dem.num_detectors,
        num_edges: uf.graph().edges.len(),
        predictions: if keep_predictions { Some(preds) } else { None },
    })
}

/// Decode every single fault mechanism of the circuit's DEM and report
/// (total mechanisms, mis-corrected mechanisms).
pub fn single_fault_failures(c: &Circuit, uf: &mut UnionFindDecoder) -> Result<(usize, usize), String> {
    let dem = extract_dem(c, DemOptions::default())?;
    let mut total = 0;
    let mut failures = 0;
    for e in &dem.errors {
        total += 1;
        if uf.decode(&e.dets) != e.obs {
            failures += 1;
        }
    }
    Ok((total, failures))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noiseless_detectors_deterministic() {
        for d in [3, 5, 7] {
            for basis in [Basis::Z, Basis::X] {
                let c = rotated_surface_code_memory(d, d, basis, &Noise::None).unwrap();
                let s = sample_detectors(&c, 256, d as u64).unwrap();
                assert!(s.detectors.data.iter().all(|&w| w == 0), "d={d} {basis:?}");
                assert!(s.observables.data.iter().all(|&w| w == 0));
                // one full tableau shot: absolute parities must be 0 too
                let rec = stabilizer::run_shot(&c, 11).unwrap();
                let (dets, obs) = stabilizer::sim::parities(&c, &rec).unwrap();
                assert!(dets.iter().all(|&b| !b) && obs.iter().all(|&b| !b));
            }
        }
        let c = repetition_code_memory(5, 4, &Noise::None).unwrap();
        let s = sample_detectors(&c, 256, 1).unwrap();
        assert!(s.detectors.data.iter().all(|&w| w == 0));
    }

    #[test]
    fn counts_match_stim_generator() {
        // stim surface_code:rotated_memory_z d=3 r=3: 17 qubits, 24 detectors, 1 observable
        let c = rotated_surface_code_memory(3, 3, Basis::Z, &Noise::uniform_circuit(0.001)).unwrap();
        assert_eq!(c.num_qubits(), 17);
        assert_eq!(c.num_detectors(), 4 + 8 * 2 + 4);
        let c5 = rotated_surface_code_memory(5, 5, Basis::Z, &Noise::None).unwrap();
        assert_eq!(c5.num_qubits(), 49);
        assert_eq!(c5.num_detectors(), 12 + 24 * 4 + 12);
        let r = repetition_code_memory(5, 3, &Noise::None).unwrap();
        assert_eq!(r.num_qubits(), 9);
        assert_eq!(r.num_detectors(), 4 * 3 + 4);
    }

    #[test]
    fn logical_operators_commute_with_opposite_checks() {
        for d in [3, 5, 7] {
            let lay = RotatedLayout::new(d).unwrap();
            let zl = lay.logical(Basis::Z);
            let xl = lay.logical(Basis::X);
            for p in &lay.plaquettes {
                let support: Vec<u32> = p.order.iter().flatten().copied().collect();
                let other = if p.is_x { &zl } else { &xl };
                let overlap = support.iter().filter(|q| other.contains(q)).count();
                assert_eq!(overlap % 2, 0);
            }
            assert_eq!(zl.iter().filter(|q| xl.contains(q)).count() % 2, 1);
            assert_eq!(lay.plaquettes.iter().filter(|p| p.is_x).count(), (d * d - 1) / 2);
        }
    }
}
