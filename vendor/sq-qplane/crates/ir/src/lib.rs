//! sq-qplane shared intermediate representation.
//!
//! * [`Circuit`] — a flat list of [`Instruction`]s. The text form is the Stim
//!   circuit dialect (so circuits can be cross-checked against Stim directly)
//!   plus a few non-Clifford extension gates used by the state-vector path.
//! * [`Dem`] — a detector error model (error mechanisms → detector/observable
//!   symptoms), printed in Stim's DEM text format.
//! * [`rng::Rng`] — xoshiro256** seeded through splitmix64. Every sampler in the
//!   workspace takes an explicit seed so native, wasm and Python bindings return
//!   bit-identical results for the same seed.

pub mod circuit;
pub mod dem;
pub mod op;
pub mod rng;

pub use circuit::{Circuit, Instruction, ParseError, Target};
pub use dem::{Dem, DemError};
pub use op::{Op, OpKind};
pub use rng::Rng;

/// Pauli encoding used everywhere: bit0 = X component, bit1 = Z component.
/// 0 = I, 1 = X, 2 = Z, 3 = Y.
pub mod pauli {
    pub const I: u8 = 0;
    pub const X: u8 = 1;
    pub const Z: u8 = 2;
    pub const Y: u8 = 3;

    pub fn from_char(c: char) -> Option<u8> {
        match c.to_ascii_uppercase() {
            'I' => Some(I),
            'X' => Some(X),
            'Y' => Some(Y),
            'Z' => Some(Z),
            _ => None,
        }
    }

    pub fn to_char(p: u8) -> char {
        match p & 3 {
            0 => 'I',
            1 => 'X',
            2 => 'Z',
            _ => 'Y',
        }
    }
}
