//! Detector error model.

use crate::circuit::fmt_f64;

/// One independent error mechanism: with probability `p` it flips the listed
/// detectors and the observables in `obs` (bit k = observable k).
/// `components` optionally splits the symptom into graph-like parts (each
/// with at most two detectors); empty means the symptom itself is graph-like.
#[derive(Clone, Debug, PartialEq)]
pub struct DemError {
    pub p: f64,
    pub dets: Vec<u32>,
    pub obs: u64,
    pub components: Vec<(Vec<u32>, u64)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Dem {
    pub num_detectors: usize,
    pub num_observables: usize,
    pub errors: Vec<DemError>,
    pub detector_coords: Vec<Vec<f64>>,
}

/// Combine two independent flips of the same symptom.
#[inline]
pub fn xor_prob(a: f64, b: f64) -> f64 {
    a * (1.0 - b) + b * (1.0 - a)
}

impl Dem {
    /// Stim DEM text. With `decomposed`, components are joined by `^` like
    /// Stim's `decompose_errors=True` output.
    pub fn to_text(&self, decomposed: bool) -> String {
        let mut s = String::new();
        let sym = |dets: &[u32], obs: u64, s: &mut String| {
            for d in dets {
                s.push_str(&format!(" D{}", d));
            }
            for k in 0..64 {
                if obs >> k & 1 == 1 {
                    s.push_str(&format!(" L{}", k));
                }
            }
        };
        for e in &self.errors {
            s.push_str(&format!("error({})", fmt_f64(e.p)));
            if decomposed && !e.components.is_empty() {
                for (i, (d, o)) in e.components.iter().enumerate() {
                    if i > 0 {
                        s.push_str(" ^");
                    }
                    sym(d, *o, &mut s);
                }
            } else {
                sym(&e.dets, e.obs, &mut s);
            }
            s.push('\n');
        }
        for (i, c) in self.detector_coords.iter().enumerate() {
            if !c.is_empty() {
                let cs: Vec<String> = c.iter().map(|x| fmt_f64(*x)).collect();
                s.push_str(&format!("detector({}) D{}\n", cs.join(", "), i));
            }
        }
        if self.num_detectors > 0 && self.detector_coords.iter().all(|c| c.is_empty()) {
            s.push_str(&format!("detector D{}\n", self.num_detectors - 1));
        }
        for k in 0..self.num_observables {
            s.push_str(&format!("logical_observable L{}\n", k));
        }
        s
    }
}
