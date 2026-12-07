//! Stabilizer-circuit simulation for sq-qplane.
//!
//! * [`tableau::Tableau`] / [`sim::TableauSimulator`] — exact Aaronson–Gottesman
//!   simulation, one shot at a time, including MPP / MXX / MYY / MZZ.
//! * [`frame`] — bit-parallel Pauli-frame sampler (64 shots per word) for
//!   measurement and detector sampling.
//! * [`dem`] — detector-error-model extraction by fault propagation.

pub mod dem;
pub mod frame;
pub mod sim;
pub mod tableau;

pub use dem::{extract as extract_dem, DemOptions};
pub use frame::{sample_detectors, sample_measurements, BitTable, DetectorSamples};
pub use sim::{run_shot, TableauSimulator};
pub use tableau::Tableau;
