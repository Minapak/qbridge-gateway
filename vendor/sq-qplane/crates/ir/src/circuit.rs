//! Circuit container and Stim-dialect text I/O.

use crate::op::{Op, OpKind};
use crate::pauli;
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// Qubit index, optionally result-inverted (`!3`) for measurements.
    Qubit { q: u32, inv: bool },
    /// Measurement record lookback, `rec[-k]` stored as `-k` (always < 0).
    Rec(i32),
    /// Pauli target for MPP (`X3`, `!Z2`).
    Pauli { p: u8, q: u32, inv: bool },
    /// `*` joining Pauli targets of one MPP product.
    Combiner,
}

impl Target {
    pub fn q(q: u32) -> Target {
        Target::Qubit { q, inv: false }
    }
    pub fn qubit(&self) -> Option<u32> {
        match *self {
            Target::Qubit { q, .. } | Target::Pauli { q, .. } => Some(q),
            _ => None,
        }
    }
    pub fn inverted(&self) -> bool {
        match *self {
            Target::Qubit { inv, .. } | Target::Pauli { inv, .. } => inv,
            _ => false,
        }
    }
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Target::Qubit { q, inv } => write!(f, "{}{}", if inv { "!" } else { "" }, q),
            Target::Rec(k) => write!(f, "rec[{}]", k),
            Target::Pauli { p, q, inv } => {
                write!(f, "{}{}{}", if inv { "!" } else { "" }, pauli::to_char(p), q)
            }
            Target::Combiner => write!(f, "*"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Instruction {
    pub op: Op,
    pub args: Vec<f64>,
    pub targets: Vec<Target>,
}

impl Instruction {
    pub fn new(op: Op, args: Vec<f64>, targets: Vec<Target>) -> Self {
        Instruction { op, args, targets }
    }
    pub fn qubits(op: Op, qs: &[u32]) -> Self {
        Instruction { op, args: vec![], targets: qs.iter().map(|&q| Target::q(q)).collect() }
    }

    /// Qubit indices of all qubit/Pauli targets in order.
    pub fn qubit_targets(&self) -> impl Iterator<Item = u32> + '_ {
        self.targets.iter().filter_map(|t| t.qubit())
    }

    /// For MPP: the list of products, each `(Vec<(pauli, qubit)>, inverted)`.
    /// For MXX/MYY/MZZ: the pairs expanded into two-term products.
    pub fn pauli_products(&self) -> Vec<(Vec<(u8, u32)>, bool)> {
        match self.op {
            Op::MPP => {
                let mut out = Vec::new();
                let mut cur: Vec<(u8, u32)> = Vec::new();
                let mut inv = false;
                let mut expect_term = true;
                for t in &self.targets {
                    match *t {
                        Target::Pauli { p, q, inv: i } => {
                            if !expect_term {
                                out.push((std::mem::take(&mut cur), inv));
                                inv = false;
                            }
                            cur.push((p, q));
                            inv ^= i;
                            expect_term = false;
                        }
                        Target::Combiner => expect_term = true,
                        _ => {}
                    }
                }
                if !cur.is_empty() {
                    out.push((cur, inv));
                }
                out
            }
            Op::MXX | Op::MYY | Op::MZZ => {
                let p = match self.op {
                    Op::MXX => pauli::X,
                    Op::MYY => pauli::Y,
                    _ => pauli::Z,
                };
                self.targets
                    .chunks(2)
                    .map(|c| {
                        let a = c[0];
                        let b = c[1];
                        (vec![(p, a.qubit().unwrap()), (p, b.qubit().unwrap())], a.inverted() ^ b.inverted())
                    })
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    /// Number of measurement-record entries this instruction appends.
    pub fn num_measurements(&self) -> usize {
        match self.op {
            Op::MPP | Op::MXX | Op::MYY | Op::MZZ => self.pauli_products().len(),
            op if op.is_measurement() => self.targets.len(),
            _ => 0,
        }
    }
}

impl fmt::Display for Instruction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.op.name())?;
        if !self.args.is_empty() {
            write!(f, "(")?;
            for (i, a) in self.args.iter().enumerate() {
                if i > 0 {
                    write!(f, ", ")?;
                }
                write!(f, "{}", fmt_f64(*a))?;
            }
            write!(f, ")")?;
        }
        let mut prev_combiner = false;
        for t in &self.targets {
            match t {
                Target::Combiner => {
                    write!(f, "*")?;
                    prev_combiner = true;
                }
                _ => {
                    if prev_combiner {
                        write!(f, "{}", t)?;
                    } else {
                        write!(f, " {}", t)?;
                    }
                    prev_combiner = false;
                }
            }
        }
        Ok(())
    }
}

/// Shortest round-trip representation of an f64 (Rust's `{}` already is).
pub fn fmt_f64(x: f64) -> String {
    if x == x.trunc() && x.abs() < 1e15 {
        format!("{}", x as i64)
    } else {
        format!("{}", x)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Circuit {
    pub instructions: Vec<Instruction>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}
impl std::error::Error for ParseError {}

impl Circuit {
    pub fn new() -> Self {
        Circuit::default()
    }

    pub fn push(&mut self, ins: Instruction) {
        self.instructions.push(ins);
    }

    /// Append `op` on `qs` with optional args; empty target lists are dropped
    /// (except TICK).
    pub fn append(&mut self, op: Op, qs: &[u32], args: &[f64]) {
        if qs.is_empty() && op != Op::Tick {
            return;
        }
        self.instructions.push(Instruction {
            op,
            args: args.to_vec(),
            targets: qs.iter().map(|&q| Target::q(q)).collect(),
        });
    }

    pub fn tick(&mut self) {
        self.instructions.push(Instruction::new(Op::Tick, vec![], vec![]));
    }

    pub fn num_qubits(&self) -> usize {
        self.instructions
            .iter()
            .flat_map(|i| i.qubit_targets())
            .map(|q| q as usize + 1)
            .max()
            .unwrap_or(0)
    }

    pub fn num_measurements(&self) -> usize {
        self.instructions.iter().map(|i| i.num_measurements()).sum()
    }

    pub fn num_detectors(&self) -> usize {
        self.instructions.iter().filter(|i| i.op == Op::Detector).count()
    }

    pub fn num_observables(&self) -> usize {
        self.instructions
            .iter()
            .filter(|i| i.op == Op::ObservableInclude)
            .map(|i| i.args.first().copied().unwrap_or(0.0) as usize + 1)
            .max()
            .unwrap_or(0)
    }

    pub fn has_noise(&self) -> bool {
        self.instructions.iter().any(|i| {
            i.op.kind() == OpKind::Noise || (i.op.is_measurement() && i.args.first().copied().unwrap_or(0.0) > 0.0)
        })
    }

    /// Copy without any noise channels or measurement flip probabilities.
    pub fn without_noise(&self) -> Circuit {
        let mut c = Circuit::new();
        for ins in &self.instructions {
            if ins.op.kind() == OpKind::Noise {
                continue;
            }
            let mut ins = ins.clone();
            if ins.op.is_measurement() {
                ins.args.clear();
            }
            c.push(ins);
        }
        c
    }

    /// Resolve every DETECTOR / OBSERVABLE_INCLUDE into absolute measurement
    /// indices. Returns (detectors, observables) where observables[k] lists the
    /// measurements XORed into observable k.
    pub fn detector_and_observable_records(&self) -> Result<(Vec<Vec<usize>>, Vec<Vec<usize>>), String> {
        let mut m = 0usize;
        let mut dets = Vec::new();
        let mut obs: Vec<Vec<usize>> = vec![Vec::new(); self.num_observables()];
        for ins in &self.instructions {
            match ins.op {
                Op::Detector | Op::ObservableInclude => {
                    let mut recs = Vec::new();
                    for t in &ins.targets {
                        if let Target::Rec(k) = *t {
                            let idx = m as i64 + k as i64;
                            if idx < 0 {
                                return Err(format!("{} refers to rec[{}] before the first measurement", ins.op.name(), k));
                            }
                            recs.push(idx as usize);
                        }
                    }
                    if ins.op == Op::Detector {
                        dets.push(recs);
                    } else {
                        let k = ins.args.first().copied().unwrap_or(0.0) as usize;
                        obs[k].extend(recs);
                    }
                }
                _ => m += ins.num_measurements(),
            }
        }
        Ok((dets, obs))
    }

    /// Detector coordinates (after SHIFT_COORDS), empty vec when none given.
    pub fn detector_coords(&self) -> Vec<Vec<f64>> {
        let mut shift: Vec<f64> = Vec::new();
        let mut out = Vec::new();
        for ins in &self.instructions {
            match ins.op {
                Op::ShiftCoords => {
                    if shift.len() < ins.args.len() {
                        shift.resize(ins.args.len(), 0.0);
                    }
                    for (i, a) in ins.args.iter().enumerate() {
                        shift[i] += a;
                    }
                }
                Op::Detector => out.push(
                    ins.args.iter().enumerate().map(|(i, a)| a + shift.get(i).copied().unwrap_or(0.0)).collect(),
                ),
                _ => {}
            }
        }
        out
    }

    /// Parse Stim-dialect text. `REPEAT n { ... }` blocks are unrolled.
    pub fn parse(text: &str) -> Result<Circuit, ParseError> {
        let lines: Vec<&str> = text.lines().collect();
        let mut pos = 0usize;
        let body = parse_block(&lines, &mut pos, false)?;
        Ok(Circuit { instructions: body })
    }

    pub fn to_text(&self) -> String {
        let mut s = String::new();
        for ins in &self.instructions {
            s.push_str(&ins.to_string());
            s.push('\n');
        }
        s
    }
}

impl fmt::Display for Circuit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.to_text())
    }
}

fn parse_block(lines: &[&str], pos: &mut usize, nested: bool) -> Result<Vec<Instruction>, ParseError> {
    let mut out = Vec::new();
    while *pos < lines.len() {
        let line_no = *pos + 1;
        let raw = lines[*pos];
        *pos += 1;
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line == "}" {
            if nested {
                return Ok(out);
            }
            return Err(ParseError { line: line_no, message: "unmatched '}'".into() });
        }
        let upper = line.to_ascii_uppercase();
        if upper.starts_with("REPEAT") {
            let rest = line[6..].trim();
            let rest = rest.strip_suffix('{').ok_or(ParseError { line: line_no, message: "REPEAT needs '{'".into() })?;
            let n: u64 = rest
                .trim()
                .parse()
                .map_err(|_| ParseError { line: line_no, message: format!("bad REPEAT count '{}'", rest.trim()) })?;
            let start = *pos;
            let body = parse_block(lines, pos, true)?;
            let _ = start;
            for _ in 0..n {
                out.extend(body.iter().cloned());
            }
            continue;
        }
        out.push(parse_instruction(line).map_err(|m| ParseError { line: line_no, message: m })?);
    }
    if nested {
        return Err(ParseError { line: lines.len(), message: "unterminated REPEAT block".into() });
    }
    Ok(out)
}

fn parse_instruction(line: &str) -> Result<Instruction, String> {
    // name[(args)] targets...
    let name_end = line.find(|c: char| c == '(' || c.is_whitespace()).unwrap_or(line.len());
    let name = &line[..name_end];
    let op = Op::from_name(name).ok_or_else(|| format!("unknown instruction '{}'", name))?;
    let mut rest = line[name_end..].trim_start();
    let mut args = Vec::new();
    if rest.starts_with('(') {
        let close = rest.find(')').ok_or("missing ')'")?;
        for a in rest[1..close].split(',') {
            let a = a.trim();
            if a.is_empty() {
                continue;
            }
            args.push(a.parse::<f64>().map_err(|_| format!("bad argument '{}'", a))?);
        }
        rest = rest[close + 1..].trim_start();
    }
    let mut targets = Vec::new();
    // MPP products may be written "X0*Z1" without spaces.
    let spaced = rest.replace('*', " * ");
    for tok in spaced.split_whitespace() {
        targets.push(parse_target(tok, op)?);
    }
    validate(op, &args, &targets)?;
    Ok(Instruction { op, args, targets })
}

fn parse_target(tok: &str, op: Op) -> Result<Target, String> {
    if tok == "*" {
        return Ok(Target::Combiner);
    }
    let lower = tok.to_ascii_lowercase();
    if let Some(inner) = lower.strip_prefix("rec[").and_then(|s| s.strip_suffix(']')) {
        let k: i32 = inner.parse().map_err(|_| format!("bad record target '{}'", tok))?;
        if k >= 0 {
            return Err(format!("record target must be negative: '{}'", tok));
        }
        return Ok(Target::Rec(k));
    }
    let (inv, body) = match tok.strip_prefix('!') {
        Some(b) => (true, b),
        None => (false, tok),
    };
    let first = body.chars().next().ok_or("empty target")?;
    if first.is_ascii_digit() {
        let q: u32 = body.parse().map_err(|_| format!("bad qubit target '{}'", tok))?;
        return Ok(Target::Qubit { q, inv });
    }
    if op == Op::MPP {
        if let Some(p) = pauli::from_char(first) {
            let q: u32 = body[1..].parse().map_err(|_| format!("bad Pauli target '{}'", tok))?;
            return Ok(Target::Pauli { p, q, inv });
        }
    }
    Err(format!("bad target '{}'", tok))
}

fn validate(op: Op, args: &[f64], targets: &[Target]) -> Result<(), String> {
    match op.kind() {
        OpKind::Unitary => {
            if args.len() != op.num_params() {
                return Err(format!("{} takes {} parameter(s), got {}", op.name(), op.num_params(), args.len()));
            }
            if targets.len() % op.arity() != 0 {
                return Err(format!("{} needs a multiple of {} targets", op.name(), op.arity()));
            }
            for t in targets {
                match t {
                    Target::Qubit { inv: false, .. } => {}
                    _ => return Err(format!("{} takes plain qubit targets", op.name())),
                }
            }
            for c in targets.chunks(op.arity()) {
                let mut qs: Vec<u32> = c.iter().filter_map(|t| t.qubit()).collect();
                qs.sort_unstable();
                qs.dedup();
                if qs.len() != c.len() {
                    return Err(format!("{} applied to the same qubit twice", op.name()));
                }
            }
        }
        OpKind::Collapse => {
            if args.len() > 1 || (!op.is_measurement() && !args.is_empty()) {
                return Err(format!("{} takes at most a flip probability", op.name()));
            }
            if let Some(&p) = args.first() {
                if !(0.0..=1.0).contains(&p) {
                    return Err(format!("probability {} out of range", p));
                }
            }
            if op == Op::MPP {
                let mut expect_term = true;
                for t in targets {
                    match t {
                        Target::Pauli { .. } => expect_term = false,
                        Target::Combiner => {
                            if expect_term {
                                return Err("dangling '*' in MPP".into());
                            }
                            expect_term = true;
                        }
                        _ => return Err("MPP takes Pauli targets like X0*Z1".into()),
                    }
                }
                if expect_term && !targets.is_empty() {
                    return Err("dangling '*' in MPP".into());
                }
            } else {
                for t in targets {
                    if !matches!(t, Target::Qubit { .. }) {
                        return Err(format!("{} takes qubit targets", op.name()));
                    }
                    if !op.is_measurement() && t.inverted() {
                        return Err(format!("{} cannot invert", op.name()));
                    }
                }
                if op.arity() == 2 && targets.len() % 2 != 0 {
                    return Err(format!("{} needs pairs of targets", op.name()));
                }
            }
        }
        OpKind::Noise => {
            if args.len() != 1 {
                return Err(format!("{} takes one probability", op.name()));
            }
            let max = match op {
                Op::Depolarize1 => 0.75,
                Op::Depolarize2 => 15.0 / 16.0,
                _ => 1.0,
            };
            if !(0.0..=max).contains(&args[0]) {
                return Err(format!("{} probability {} out of range", op.name(), args[0]));
            }
            if targets.iter().any(|t| !matches!(t, Target::Qubit { inv: false, .. })) {
                return Err(format!("{} takes plain qubit targets", op.name()));
            }
            if op.arity() == 2 && targets.len() % 2 != 0 {
                return Err(format!("{} needs pairs of targets", op.name()));
            }
        }
        OpKind::Annotation => match op {
            Op::Detector | Op::ObservableInclude => {
                if targets.iter().any(|t| !matches!(t, Target::Rec(_))) {
                    return Err(format!("{} takes rec[-k] targets", op.name()));
                }
                if op == Op::ObservableInclude && (args.len() != 1 || args[0] < 0.0 || args[0] != args[0].trunc()) {
                    return Err("OBSERVABLE_INCLUDE needs one integer index".into());
                }
                if op == Op::ObservableInclude && args[0] >= 64.0 {
                    return Err("at most 64 observables are supported".into());
                }
            }
            Op::Tick => {
                if !targets.is_empty() {
                    return Err("TICK takes no targets".into());
                }
            }
            _ => {}
        },
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_text() {
        let src = "R 0 1 2\nH 0\nCX 0 1 1 2\nX_ERROR(0.125) 0\nM(0.01) 0 !1\nMPP X0*Z1 !Y2\nMXX 0 1\nDETECTOR(1, 2) rec[-1] rec[-2]\nOBSERVABLE_INCLUDE(0) rec[-3]\nTICK\n";
        let c = Circuit::parse(src).unwrap();
        assert_eq!(c.to_text(), src);
        assert_eq!(c.num_measurements(), 2 + 2 + 1);
        assert_eq!(c.num_qubits(), 3);
        assert_eq!(c.num_detectors(), 1);
        assert_eq!(c.num_observables(), 1);
    }

    #[test]
    fn repeat_unrolls() {
        let c = Circuit::parse("REPEAT 3 {\n  H 0\n  REPEAT 2 {\n M 0\n }\n}\n").unwrap();
        assert_eq!(c.instructions.len(), 9);
        assert_eq!(c.num_measurements(), 6);
    }

    #[test]
    fn mpp_products() {
        let c = Circuit::parse("MPP X0*Z1 !Y2 Z3*!X4*Y5").unwrap();
        let p = c.instructions[0].pauli_products();
        assert_eq!(p.len(), 3);
        assert_eq!(p[0], (vec![(pauli::X, 0), (pauli::Z, 1)], false));
        assert_eq!(p[1], (vec![(pauli::Y, 2)], true));
        assert_eq!(p[2].0.len(), 3);
        assert!(p[2].1);
    }

    #[test]
    fn errors_have_line_numbers() {
        let e = Circuit::parse("H 0\nCX 0\n").unwrap_err();
        assert_eq!(e.line, 2);
        assert!(Circuit::parse("FOO 1").is_err());
        assert!(Circuit::parse("CX 1 1").is_err());
        assert!(Circuit::parse("DEPOLARIZE1(0.9) 1").is_err());
        assert!(Circuit::parse("DETECTOR rec[0]").is_err());
    }

    #[test]
    fn record_resolution() {
        let c = Circuit::parse("M 0 1\nDETECTOR rec[-1]\nM 2\nDETECTOR rec[-1] rec[-3]\nOBSERVABLE_INCLUDE(1) rec[-2]").unwrap();
        let (d, o) = c.detector_and_observable_records().unwrap();
        assert_eq!(d, vec![vec![1], vec![2, 0]]);
        assert_eq!(o, vec![vec![], vec![1]]);
    }
}
