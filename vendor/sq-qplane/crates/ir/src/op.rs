//! Instruction set.

/// Every operation the IR knows. Names follow Stim where Stim has the gate;
/// non-Clifford extensions use names Stim does not define (`T`, `ROT_X`, `U3`…).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Op {
    // single-qubit Clifford
    I,
    X,
    Y,
    Z,
    H,
    S,
    SDag,
    SqrtX,
    SqrtXDag,
    SqrtY,
    SqrtYDag,
    // single-qubit non-Clifford (state-vector only)
    T,
    TDag,
    RotX,
    RotY,
    RotZ,
    Phase,
    U3,
    // two-qubit Clifford
    CX,
    CY,
    CZ,
    Swap,
    // two/three-qubit non-Clifford
    CPhase,
    CRotZ,
    CCX,
    CSwap,
    // collapsing
    M,
    MX,
    MY,
    R,
    RX,
    RY,
    MR,
    MRX,
    MRY,
    MPP,
    MXX,
    MYY,
    MZZ,
    // noise
    XError,
    YError,
    ZError,
    Depolarize1,
    Depolarize2,
    // annotations
    Detector,
    ObservableInclude,
    Tick,
    QubitCoords,
    ShiftCoords,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpKind {
    /// Unitary acting on `arity` qubits per application (targets are grouped).
    Unitary,
    /// Measurements / resets (targets are qubits, or Pauli products for MPP).
    Collapse,
    /// Stochastic Pauli channel.
    Noise,
    /// Detector / observable / tick / coordinates.
    Annotation,
}

pub const ALL_OPS: &[Op] = &[
    Op::I,
    Op::X,
    Op::Y,
    Op::Z,
    Op::H,
    Op::S,
    Op::SDag,
    Op::SqrtX,
    Op::SqrtXDag,
    Op::SqrtY,
    Op::SqrtYDag,
    Op::T,
    Op::TDag,
    Op::RotX,
    Op::RotY,
    Op::RotZ,
    Op::Phase,
    Op::U3,
    Op::CX,
    Op::CY,
    Op::CZ,
    Op::Swap,
    Op::CPhase,
    Op::CRotZ,
    Op::CCX,
    Op::CSwap,
    Op::M,
    Op::MX,
    Op::MY,
    Op::R,
    Op::RX,
    Op::RY,
    Op::MR,
    Op::MRX,
    Op::MRY,
    Op::MPP,
    Op::MXX,
    Op::MYY,
    Op::MZZ,
    Op::XError,
    Op::YError,
    Op::ZError,
    Op::Depolarize1,
    Op::Depolarize2,
    Op::Detector,
    Op::ObservableInclude,
    Op::Tick,
    Op::QubitCoords,
    Op::ShiftCoords,
];

impl Op {
    /// Canonical (Stim-dialect) name.
    pub fn name(self) -> &'static str {
        use Op::*;
        match self {
            I => "I",
            X => "X",
            Y => "Y",
            Z => "Z",
            H => "H",
            S => "S",
            SDag => "S_DAG",
            SqrtX => "SQRT_X",
            SqrtXDag => "SQRT_X_DAG",
            SqrtY => "SQRT_Y",
            SqrtYDag => "SQRT_Y_DAG",
            T => "T",
            TDag => "T_DAG",
            RotX => "ROT_X",
            RotY => "ROT_Y",
            RotZ => "ROT_Z",
            Phase => "PHASE",
            U3 => "U3",
            CX => "CX",
            CY => "CY",
            CZ => "CZ",
            Swap => "SWAP",
            CPhase => "CPHASE",
            CRotZ => "CROT_Z",
            CCX => "CCX",
            CSwap => "CSWAP",
            M => "M",
            MX => "MX",
            MY => "MY",
            R => "R",
            RX => "RX",
            RY => "RY",
            MR => "MR",
            MRX => "MRX",
            MRY => "MRY",
            MPP => "MPP",
            MXX => "MXX",
            MYY => "MYY",
            MZZ => "MZZ",
            XError => "X_ERROR",
            YError => "Y_ERROR",
            ZError => "Z_ERROR",
            Depolarize1 => "DEPOLARIZE1",
            Depolarize2 => "DEPOLARIZE2",
            Detector => "DETECTOR",
            ObservableInclude => "OBSERVABLE_INCLUDE",
            Tick => "TICK",
            QubitCoords => "QUBIT_COORDS",
            ShiftCoords => "SHIFT_COORDS",
        }
    }

    /// Parse a Stim-dialect name (case-insensitive, Stim aliases accepted).
    /// Note: in the Stim dialect `RX`/`RY`/`RZ` are *resets*; rotations are
    /// `ROT_X`/`ROT_Y`/`ROT_Z`.
    pub fn from_name(name: &str) -> Option<Op> {
        let up = name.to_ascii_uppercase();
        let alias = match up.as_str() {
            "CNOT" | "ZCX" => Some(Op::CX),
            "ZCY" => Some(Op::CY),
            "ZCZ" => Some(Op::CZ),
            "MZ" => Some(Op::M),
            "RZ" => Some(Op::R),
            "MRZ" => Some(Op::MR),
            "TOFFOLI" => Some(Op::CCX),
            "FREDKIN" => Some(Op::CSwap),
            "SQRT_Z" => Some(Op::S),
            "SQRT_Z_DAG" => Some(Op::SDag),
            "DEPOLARIZE_1" => Some(Op::Depolarize1),
            _ => None,
        };
        if alias.is_some() {
            return alias;
        }
        ALL_OPS.iter().copied().find(|op| op.name() == up)
    }

    pub fn kind(self) -> OpKind {
        use Op::*;
        match self {
            M | MX | MY | R | RX | RY | MR | MRX | MRY | MPP | MXX | MYY | MZZ => OpKind::Collapse,
            XError | YError | ZError | Depolarize1 | Depolarize2 => OpKind::Noise,
            Detector | ObservableInclude | Tick | QubitCoords | ShiftCoords => OpKind::Annotation,
            _ => OpKind::Unitary,
        }
    }

    /// Number of qubit targets consumed per application.
    pub fn arity(self) -> usize {
        use Op::*;
        match self {
            CX | CY | CZ | Swap | CPhase | CRotZ | Depolarize2 | MXX | MYY | MZZ => 2,
            CCX | CSwap => 3,
            _ => 1,
        }
    }

    /// Number of gate parameters (rotation angles) for unitaries.
    pub fn num_params(self) -> usize {
        use Op::*;
        match self {
            RotX | RotY | RotZ | Phase | CPhase | CRotZ => 1,
            U3 => 3,
            _ => 0,
        }
    }

    /// Unitary in the Clifford group (tableau / frame simulators accept it).
    pub fn is_clifford_unitary(self) -> bool {
        use Op::*;
        matches!(
            self,
            I | X | Y | Z | H | S | SDag | SqrtX | SqrtXDag | SqrtY | SqrtYDag | CX | CY | CZ | Swap
        )
    }

    /// Produces measurement-record entries.
    pub fn is_measurement(self) -> bool {
        use Op::*;
        matches!(self, M | MX | MY | MR | MRX | MRY | MPP | MXX | MYY | MZZ)
    }

    /// Accepts an optional result-flip probability argument, e.g. `M(0.01)`.
    pub fn takes_flip_probability(self) -> bool {
        self.is_measurement()
    }
}
