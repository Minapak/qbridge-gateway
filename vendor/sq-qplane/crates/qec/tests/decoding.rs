//! Decoder acceptance tests (§8.2 criteria that can be checked without Python).

use qec::*;
use stabilizer::{extract_dem, DemOptions};
use uf_decoder::{Mutation, UnionFindDecoder};

fn uf_for(c: &ir::Circuit) -> UnionFindDecoder {
    let dem = extract_dem(c, DemOptions::default()).unwrap();
    assert_eq!(stabilizer::dem::undecomposed_count(&dem), 0, "DEM must be graph-like");
    UnionFindDecoder::from_dem(&dem).unwrap()
}

fn d3_circuits() -> Vec<(&'static str, ir::Circuit)> {
    vec![
        ("code-capacity Z", rotated_surface_code_memory(3, 1, Basis::Z, &Noise::CodeCapacity { p: 0.01 }).unwrap()),
        ("code-capacity X", rotated_surface_code_memory(3, 1, Basis::X, &Noise::CodeCapacity { p: 0.01 }).unwrap()),
        ("phenomenological Z", rotated_surface_code_memory(3, 3, Basis::Z, &Noise::Phenomenological { p: 0.01 }).unwrap()),
        ("circuit-level Z", rotated_surface_code_memory(3, 3, Basis::Z, &Noise::uniform_circuit(0.001)).unwrap()),
        ("circuit-level X", rotated_surface_code_memory(3, 3, Basis::X, &Noise::uniform_circuit(0.001)).unwrap()),
        ("repetition d=3 circuit", repetition_code_memory(3, 3, &Noise::uniform_circuit(0.001)).unwrap()),
    ]
}

#[test]
fn d3_corrects_every_single_fault() {
    for (name, c) in d3_circuits() {
        let mut uf = uf_for(&c);
        let (total, fails) = single_fault_failures(&c, &mut uf).unwrap();
        println!("{name}: {total} single-fault mechanisms, {fails} mis-corrected");
        assert!(total > 0);
        assert_eq!(fails, 0, "{name}");
    }
}

#[test]
fn d5_corrects_every_single_fault_too() {
    let c = rotated_surface_code_memory(5, 5, Basis::Z, &Noise::uniform_circuit(0.001)).unwrap();
    let mut uf = uf_for(&c);
    let (total, fails) = single_fault_failures(&c, &mut uf).unwrap();
    assert_eq!(fails, 0, "{total}");
}

#[test]
fn mutations_are_caught() {
    for m in [Mutation::SkipParentFlip, Mutation::IgnoreBoundary] {
        let mut caught = false;
        for (_, c) in d3_circuits() {
            let mut uf = uf_for(&c);
            uf.set_mutation(m);
            let (_, fails) = single_fault_failures(&c, &mut uf).unwrap();
            caught |= fails > 0;
        }
        assert!(caught, "mutation {m:?} survived the exhaustive single-fault test");
    }
    // An unweighted decoder is not wrong on single faults, but it is measurably
    // worse at circuit level: compare logical error counts on the same samples.
    let c = rotated_surface_code_memory(5, 5, Basis::Z, &Noise::uniform_circuit(0.006)).unwrap();
    let dem = extract_dem(&c, DemOptions::default()).unwrap();
    let s = stabilizer::sample_detectors(&c, 20000, 7).unwrap();
    let fired = fired_lists(&s);
    let obs = observable_masks(&s);
    let count = |uf: &mut UnionFindDecoder| (0..fired.len()).filter(|&i| uf.decode(&fired[i]) != obs[i]).count();
    let mut good = UnionFindDecoder::from_dem(&dem).unwrap();
    let mut bad = UnionFindDecoder::from_dem(&dem).unwrap();
    bad.set_mutation(Mutation::Unweighted);
    let (g, b) = (count(&mut good), count(&mut bad));
    println!("weighted {g} vs unweighted {b} logical errors / 20000");
    assert!(b > g, "unweighted mutation not detected: {b} <= {g}");
}

#[test]
fn seeded_runs_are_deterministic() {
    let c = rotated_surface_code_memory(5, 5, Basis::Z, &Noise::uniform_circuit(0.005)).unwrap();
    let a = run_memory_experiment(&c, 5000, 1234, true).unwrap();
    let b = run_memory_experiment(&c, 5000, 1234, true).unwrap();
    assert_eq!(a, b);
    let other = run_memory_experiment(&c, 5000, 1235, true).unwrap();
    assert_ne!(a.predictions, other.predictions);
}

#[test]
fn threshold_crossing_code_capacity() {
    // Bit-flip code capacity: UF threshold ≈ 9.9 %. Below it larger d is better,
    // above it larger d is worse.
    let ler = |d: usize, p: f64| {
        let c = rotated_surface_code_memory(d, 1, Basis::Z, &Noise::CodeCapacity { p }).unwrap();
        run_memory_experiment(&c, 20000, 99, false).unwrap().logical_error_rate
    };
    let below: Vec<f64> = [3, 5, 7].iter().map(|&d| ler(d, 0.05)).collect();
    let above: Vec<f64> = [3, 5, 7].iter().map(|&d| ler(d, 0.15)).collect();
    println!("p=0.05 {below:?}  p=0.15 {above:?}");
    assert!(below[0] > below[1] && below[1] > below[2]);
    assert!(above[0] < above[1] && above[1] < above[2]);
}

/// W4: the cluster-growth trace (`decode_traced`, used by the web step-by-step
/// views) must be the same decoder — identical prediction and correction on
/// real circuit-level samples, and a self-consistent record.
#[test]
fn traced_decode_is_the_same_decoder() {
    for (d, p) in [(3usize, 0.006), (5, 0.006), (7, 0.004)] {
        let c = rotated_surface_code_memory(d, d, Basis::Z, &Noise::uniform_circuit(p)).unwrap();
        let mut uf = uf_for(&c);
        let s = stabilizer::sample_detectors(&c, 2000, 11 + d as u64).unwrap();
        for fired in fired_lists(&s) {
            let plain = uf.decode_with_correction(&fired);
            let t = uf.decode_traced(&fired);
            assert_eq!((t.prediction, t.correction.clone()), plain, "d={d} fired={fired:?}");
            let n = uf.graph().num_nodes as u32;
            let mut grown = std::collections::HashSet::new();
            for st in &t.steps {
                assert!(!st.active_roots.is_empty());
                grown.extend(st.newly_grown.iter().copied());
                for &(a, r) in &st.cluster_of {
                    assert!(a < n && r < n);
                }
            }
            // every correction edge was fully grown during the growth phase
            for e in &t.correction {
                assert!(grown.contains(e), "correction edge {e} never grown");
            }
        }
    }
}
