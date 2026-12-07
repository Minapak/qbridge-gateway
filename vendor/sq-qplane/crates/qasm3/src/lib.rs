//! OpenQASM 3 front-end (subset) → sq-qplane IR.
//!
//! Supported:
//! * `OPENQASM 3[.0];` / `OPENQASM 2.0;`, `include "stdgates.inc";` (and `qelib1.inc`)
//! * `qubit[n] q;`, `qubit q;`, `bit[n] c;`, `bit c;`, legacy `qreg q[n];`, `creg c[n];`
//! * `const <type> name = expr;`
//! * stdgates: id x y z h s sdg t tdg sx sxdg rx ry rz p phase u1 u2 u3 u U
//!   cx CX cnot cy cz cp cphase crz swap ccx cswap
//! * user `gate name(params) a, b { ... }` definitions (expanded inline)
//! * register broadcasting (`h q;`, `cx a, b;` with equal sizes)
//! * `c[i] = measure q[j];`, `c = measure q;`, `measure q -> c;`, `reset q;`, `barrier …;`
//! * expressions: + - * / ** unary -, parentheses, pi π tau euler, sin cos tan
//!   exp ln sqrt arcsin arccos arctan, constants and gate parameters
//!
//! Anything else (classical control flow, `ctrl @`/`inv @` modifiers, timing,
//! `gphase`) is rejected with a line/column diagnostic rather than ignored.

use ir::op::Op;
use ir::{Circuit, Instruction, Target};
use std::collections::HashMap;
use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub line: usize,
    pub col: usize,
    pub message: String,
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}: {}", self.line, self.col, self.message)
    }
}
impl std::error::Error for Diagnostic {}

#[derive(Clone, Debug, PartialEq)]
pub struct Register {
    pub name: String,
    pub size: usize,
    pub offset: usize,
}

/// Result of parsing a program.
#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    pub circuit: Circuit,
    pub num_qubits: usize,
    pub num_clbits: usize,
    pub qregs: Vec<Register>,
    pub cregs: Vec<Register>,
    /// For each measurement-record entry, the classical bit it is written to.
    pub measurement_clbits: Vec<usize>,
}

// ---------------------------------------------------------------- lexer

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Ident(String),
    Num(f64),
    Str(String),
    Sym(&'static str),
}

#[derive(Clone, Debug)]
struct Token {
    tok: Tok,
    line: usize,
    col: usize,
}

const SYMS: &[&str] = &["->", "**", "==", "{", "}", "(", ")", "[", "]", ";", ",", "=", "+", "-", "*", "/", "@", ":"];

fn lex(src: &str) -> Result<Vec<Token>, Diagnostic> {
    let chars: Vec<char> = src.chars().collect();
    let mut i = 0;
    let (mut line, mut col) = (1usize, 1usize);
    let mut out = Vec::new();
    let adv = |i: &mut usize, line: &mut usize, col: &mut usize, chars: &[char]| {
        if chars[*i] == '\n' {
            *line += 1;
            *col = 1;
        } else {
            *col += 1;
        }
        *i += 1;
    };
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            adv(&mut i, &mut line, &mut col, &chars);
            continue;
        }
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            while i < chars.len() && chars[i] != '\n' {
                adv(&mut i, &mut line, &mut col, &chars);
            }
            continue;
        }
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            let (l0, c0) = (line, col);
            adv(&mut i, &mut line, &mut col, &chars);
            adv(&mut i, &mut line, &mut col, &chars);
            loop {
                if i + 1 >= chars.len() {
                    return Err(Diagnostic { line: l0, col: c0, message: "unterminated block comment".into() });
                }
                if chars[i] == '*' && chars[i + 1] == '/' {
                    adv(&mut i, &mut line, &mut col, &chars);
                    adv(&mut i, &mut line, &mut col, &chars);
                    break;
                }
                adv(&mut i, &mut line, &mut col, &chars);
            }
            continue;
        }
        let (l0, c0) = (line, col);
        if c.is_ascii_digit() || (c == '.' && i + 1 < chars.len() && chars[i + 1].is_ascii_digit()) {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.' || chars[i] == '_') {
                adv(&mut i, &mut line, &mut col, &chars);
            }
            if i < chars.len() && (chars[i] == 'e' || chars[i] == 'E') {
                adv(&mut i, &mut line, &mut col, &chars);
                if i < chars.len() && (chars[i] == '+' || chars[i] == '-') {
                    adv(&mut i, &mut line, &mut col, &chars);
                }
                while i < chars.len() && chars[i].is_ascii_digit() {
                    adv(&mut i, &mut line, &mut col, &chars);
                }
            }
            let s: String = chars[start..i].iter().filter(|&&ch| ch != '_').collect();
            let v = s.parse::<f64>().map_err(|_| Diagnostic { line: l0, col: c0, message: format!("bad number '{}'", s) })?;
            out.push(Token { tok: Tok::Num(v), line: l0, col: c0 });
            continue;
        }
        if c.is_alphabetic() || c == '_' || c == '$' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == '$') {
                adv(&mut i, &mut line, &mut col, &chars);
            }
            let s: String = chars[start..i].iter().collect();
            out.push(Token { tok: Tok::Ident(s), line: l0, col: c0 });
            continue;
        }
        if c == '"' {
            adv(&mut i, &mut line, &mut col, &chars);
            let start = i;
            while i < chars.len() && chars[i] != '"' {
                adv(&mut i, &mut line, &mut col, &chars);
            }
            if i >= chars.len() {
                return Err(Diagnostic { line: l0, col: c0, message: "unterminated string".into() });
            }
            let s: String = chars[start..i].iter().collect();
            adv(&mut i, &mut line, &mut col, &chars);
            out.push(Token { tok: Tok::Str(s), line: l0, col: c0 });
            continue;
        }
        let rest: String = chars[i..(i + 2).min(chars.len())].iter().collect();
        if let Some(s) = SYMS.iter().find(|s| rest.starts_with(**s)) {
            for _ in 0..s.chars().count() {
                adv(&mut i, &mut line, &mut col, &chars);
            }
            out.push(Token { tok: Tok::Sym(s), line: l0, col: c0 });
            continue;
        }
        return Err(Diagnostic { line: l0, col: c0, message: format!("unexpected character '{}'", c) });
    }
    Ok(out)
}

// ---------------------------------------------------------------- expressions

#[derive(Clone, Debug)]
enum Expr {
    Num(f64),
    Var(String, usize, usize),
    Neg(Box<Expr>),
    Bin(char, Box<Expr>, Box<Expr>),
    Call(String, Box<Expr>, usize, usize),
}

impl Expr {
    fn eval(&self, env: &HashMap<String, f64>) -> Result<f64, Diagnostic> {
        Ok(match self {
            Expr::Num(v) => *v,
            Expr::Var(n, l, c) => match n.as_str() {
                "pi" | "π" => std::f64::consts::PI,
                "tau" | "τ" => std::f64::consts::TAU,
                "euler" | "ℇ" => std::f64::consts::E,
                _ => *env.get(n).ok_or_else(|| Diagnostic { line: *l, col: *c, message: format!("unknown identifier '{}'", n) })?,
            },
            Expr::Neg(e) => -e.eval(env)?,
            Expr::Bin(op, a, b) => {
                let (x, y) = (a.eval(env)?, b.eval(env)?);
                match op {
                    '+' => x + y,
                    '-' => x - y,
                    '*' => x * y,
                    '/' => x / y,
                    _ => x.powf(y),
                }
            }
            Expr::Call(f, a, l, c) => {
                let x = a.eval(env)?;
                match f.as_str() {
                    "sin" => x.sin(),
                    "cos" => x.cos(),
                    "tan" => x.tan(),
                    "exp" => x.exp(),
                    "ln" | "log" => x.ln(),
                    "sqrt" => x.sqrt(),
                    "arcsin" | "asin" => x.asin(),
                    "arccos" | "acos" => x.acos(),
                    "arctan" | "atan" => x.atan(),
                    _ => return Err(Diagnostic { line: *l, col: *c, message: format!("unknown function '{}'", f) }),
                }
            }
        })
    }
}

// ---------------------------------------------------------------- parser

#[derive(Clone, Debug)]
struct GateDef {
    params: Vec<String>,
    qargs: Vec<String>,
    body: Vec<Token>,
}

/// A gate operand: register (whole) or indexed bit.
#[derive(Clone, Debug)]
enum Operand {
    Whole(String, usize, usize),
    Index(String, usize, usize, usize),
}

struct Parser<'a> {
    t: &'a [Token],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&Tok> {
        self.t.get(self.pos).map(|t| &t.tok)
    }
    fn here(&self) -> (usize, usize) {
        match self.t.get(self.pos).or_else(|| self.t.last()) {
            Some(t) => (t.line, t.col),
            None => (1, 1),
        }
    }
    fn err<T>(&self, msg: impl Into<String>) -> Result<T, Diagnostic> {
        let (line, col) = self.here();
        Err(Diagnostic { line, col, message: msg.into() })
    }
    fn next(&mut self) -> Option<Token> {
        let t = self.t.get(self.pos).cloned();
        self.pos += 1;
        t
    }
    fn is_sym(&self, s: &str) -> bool {
        matches!(self.peek(), Some(Tok::Sym(x)) if *x == s)
    }
    fn expect_sym(&mut self, s: &str) -> Result<(), Diagnostic> {
        if self.is_sym(s) {
            self.pos += 1;
            Ok(())
        } else {
            self.err(format!("expected '{}'", s))
        }
    }
    fn ident(&mut self) -> Result<(String, usize, usize), Diagnostic> {
        match self.t.get(self.pos) {
            Some(Token { tok: Tok::Ident(s), line, col }) => {
                let r = (s.clone(), *line, *col);
                self.pos += 1;
                Ok(r)
            }
            _ => self.err("expected identifier"),
        }
    }
    fn int(&mut self) -> Result<usize, Diagnostic> {
        match self.peek() {
            Some(Tok::Num(v)) if *v >= 0.0 && v.fract() == 0.0 => {
                let v = *v as usize;
                self.pos += 1;
                Ok(v)
            }
            _ => self.err("expected non-negative integer"),
        }
    }

    // sum := prod (('+'|'-') prod)* ; prod := unary (('*'|'/') unary)* ;
    // unary := '-' unary | pow ; pow := atom ('**' unary)?
    fn expr(&mut self) -> Result<Expr, Diagnostic> {
        let mut a = self.prod()?;
        while self.is_sym("+") || self.is_sym("-") {
            let op = if self.is_sym("+") { '+' } else { '-' };
            self.pos += 1;
            let b = self.prod()?;
            a = Expr::Bin(op, Box::new(a), Box::new(b));
        }
        Ok(a)
    }
    fn prod(&mut self) -> Result<Expr, Diagnostic> {
        let mut a = self.unary()?;
        while self.is_sym("*") || self.is_sym("/") {
            let op = if self.is_sym("*") { '*' } else { '/' };
            self.pos += 1;
            let b = self.unary()?;
            a = Expr::Bin(op, Box::new(a), Box::new(b));
        }
        Ok(a)
    }
    fn unary(&mut self) -> Result<Expr, Diagnostic> {
        if self.is_sym("-") {
            self.pos += 1;
            return Ok(Expr::Neg(Box::new(self.unary()?)));
        }
        if self.is_sym("+") {
            self.pos += 1;
            return self.unary();
        }
        let a = self.atom()?;
        if self.is_sym("**") {
            self.pos += 1;
            let b = self.unary()?;
            return Ok(Expr::Bin('^', Box::new(a), Box::new(b)));
        }
        Ok(a)
    }
    fn atom(&mut self) -> Result<Expr, Diagnostic> {
        match self.next() {
            Some(Token { tok: Tok::Num(v), .. }) => Ok(Expr::Num(v)),
            Some(Token { tok: Tok::Ident(s), line, col }) => {
                if self.is_sym("(") {
                    self.pos += 1;
                    let a = self.expr()?;
                    self.expect_sym(")")?;
                    Ok(Expr::Call(s, Box::new(a), line, col))
                } else {
                    Ok(Expr::Var(s, line, col))
                }
            }
            Some(Token { tok: Tok::Sym("("), .. }) => {
                let e = self.expr()?;
                self.expect_sym(")")?;
                Ok(e)
            }
            _ => {
                self.pos -= 1;
                self.err("expected expression")
            }
        }
    }

    fn operand(&mut self) -> Result<Operand, Diagnostic> {
        let (name, l, c) = self.ident()?;
        if self.is_sym("[") {
            self.pos += 1;
            let i = self.int()?;
            self.expect_sym("]")?;
            Ok(Operand::Index(name, i, l, c))
        } else {
            Ok(Operand::Whole(name, l, c))
        }
    }

    fn param_list(&mut self, env: &HashMap<String, f64>) -> Result<Vec<f64>, Diagnostic> {
        let mut params = Vec::new();
        if self.is_sym("(") {
            self.pos += 1;
            if !self.is_sym(")") {
                loop {
                    params.push(self.expr()?.eval(env)?);
                    if self.is_sym(",") {
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
            }
            self.expect_sym(")")?;
        }
        Ok(params)
    }
}

/// Names defined by stdgates.inc (plus the builtin `U`/`CX`); these cannot be
/// redefined. Extra builtins we accept (`sxdg`, `cnot`, `u`) may be redefined by
/// a program's own `gate` declaration (Qiskit's exporter declares `sxdg`), and
/// the program's definition then wins.
const STD_GATES: &[&str] = &[
    "id", "x", "y", "z", "h", "s", "sdg", "t", "tdg", "sx", "rx", "ry", "rz", "p", "phase", "u1", "u2", "u3", "U", "cx", "CX", "cy",
    "cz", "cp", "cphase", "crz", "swap", "ccx", "cswap",
];

fn builtin(name: &str) -> Option<(usize, usize)> {
    // (num params, num qubits)
    Some(match name {
        "id" | "x" | "y" | "z" | "h" | "s" | "sdg" | "t" | "tdg" | "sx" | "sxdg" => (0, 1),
        "rx" | "ry" | "rz" | "p" | "phase" | "u1" => (1, 1),
        "u2" => (2, 1),
        "u3" | "u" | "U" => (3, 1),
        "cx" | "CX" | "cnot" | "cy" | "cz" | "swap" => (0, 2),
        "cp" | "cphase" | "crz" => (1, 2),
        "ccx" | "cswap" => (0, 3),
        _ => return None,
    })
}

fn emit_builtin(c: &mut Circuit, name: &str, p: &[f64], qs: &[u32]) {
    let pi = std::f64::consts::PI;
    let (op, args): (Op, Vec<f64>) = match name {
        "id" => (Op::I, vec![]),
        "x" => (Op::X, vec![]),
        "y" => (Op::Y, vec![]),
        "z" => (Op::Z, vec![]),
        "h" => (Op::H, vec![]),
        "s" => (Op::S, vec![]),
        "sdg" => (Op::SDag, vec![]),
        "t" => (Op::T, vec![]),
        "tdg" => (Op::TDag, vec![]),
        "sx" => (Op::SqrtX, vec![]),
        "sxdg" => (Op::SqrtXDag, vec![]),
        "rx" => (Op::RotX, p.to_vec()),
        "ry" => (Op::RotY, p.to_vec()),
        "rz" => (Op::RotZ, p.to_vec()),
        "p" | "phase" | "u1" => (Op::Phase, p.to_vec()),
        "u2" => (Op::U3, vec![pi / 2.0, p[0], p[1]]),
        "u3" | "u" | "U" => (Op::U3, p.to_vec()),
        "cx" | "CX" | "cnot" => (Op::CX, vec![]),
        "cy" => (Op::CY, vec![]),
        "cz" => (Op::CZ, vec![]),
        "cp" | "cphase" => (Op::CPhase, p.to_vec()),
        "crz" => (Op::CRotZ, p.to_vec()),
        "swap" => (Op::Swap, vec![]),
        "ccx" => (Op::CCX, vec![]),
        "cswap" => (Op::CSwap, vec![]),
        _ => unreachable!(),
    };
    c.push(Instruction { op, args, targets: qs.iter().map(|&q| Target::q(q)).collect() });
}

struct Ctx {
    qregs: Vec<Register>,
    cregs: Vec<Register>,
    consts: HashMap<String, f64>,
    gates: HashMap<String, GateDef>,
    circuit: Circuit,
    meas_clbits: Vec<usize>,
}

impl Ctx {
    fn qreg(&self, name: &str) -> Option<&Register> {
        self.qregs.iter().find(|r| r.name == name)
    }
    fn creg(&self, name: &str) -> Option<&Register> {
        self.cregs.iter().find(|r| r.name == name)
    }
    fn declared(&self, name: &str) -> bool {
        self.qreg(name).is_some() || self.creg(name).is_some() || self.consts.contains_key(name)
    }
    fn resolve(&self, o: &Operand, quantum: bool) -> Result<Vec<usize>, Diagnostic> {
        let (n, idx, l, c) = match o {
            Operand::Whole(n, l, c) => (n, None, *l, *c),
            Operand::Index(n, i, l, c) => (n, Some(*i), *l, *c),
        };
        let r = if quantum { self.qreg(n) } else { self.creg(n) };
        let kind = if quantum { "qubit" } else { "bit" };
        let r = r.ok_or_else(|| Diagnostic { line: l, col: c, message: format!("unknown {} register '{}'", kind, n) })?;
        match idx {
            None => Ok((r.offset..r.offset + r.size).collect()),
            Some(i) if i < r.size => Ok(vec![r.offset + i]),
            Some(i) => Err(Diagnostic { line: l, col: c, message: format!("index {} out of range for '{}[{}]'", i, n, r.size) }),
        }
    }
    fn resolve_q(&self, o: &Operand) -> Result<Vec<u32>, Diagnostic> {
        Ok(self.resolve(o, true)?.into_iter().map(|q| q as u32).collect())
    }
    fn resolve_c(&self, o: &Operand) -> Result<Vec<usize>, Diagnostic> {
        self.resolve(o, false)
    }

    /// Apply gate `name` with evaluated params to qubit groups (broadcast).
    fn call(&mut self, name: &str, params: &[f64], operands: &[Vec<u32>], at: (usize, usize), depth: usize) -> Result<(), Diagnostic> {
        let d = |m: String| Diagnostic { line: at.0, col: at.1, message: m };
        if depth > 64 {
            return Err(d("gate definitions nest too deeply (recursive gate?)".into()));
        }
        let (np, nq) = if let Some(g) = self.gates.get(name) {
            (g.params.len(), g.qargs.len())
        } else if let Some(b) = builtin(name) {
            b
        } else if name == "gphase" {
            return Err(d("gphase is not supported".into()));
        } else {
            return Err(d(format!("unknown gate '{}'", name)));
        };
        if params.len() != np {
            return Err(d(format!("gate '{}' takes {} parameter(s), got {}", name, np, params.len())));
        }
        if operands.len() != nq {
            return Err(d(format!("gate '{}' takes {} qubit argument(s), got {}", name, nq, operands.len())));
        }
        let width = operands.iter().map(|o| o.len()).max().unwrap_or(1);
        for o in operands {
            if o.len() != 1 && o.len() != width {
                return Err(d("register sizes do not match for broadcast".into()));
            }
        }
        for k in 0..width {
            let qs: Vec<u32> = operands.iter().map(|o| if o.len() == 1 { o[0] } else { o[k] }).collect();
            let mut sorted = qs.clone();
            sorted.sort_unstable();
            sorted.dedup();
            if sorted.len() != qs.len() {
                return Err(d(format!("gate '{}' applied to the same qubit twice", name)));
            }
            if let Some(g) = self.gates.get(name).cloned() {
                let mut env = self.consts.clone();
                for (pn, pv) in g.params.iter().zip(params) {
                    env.insert(pn.clone(), *pv);
                }
                let qmap: HashMap<String, u32> = g.qargs.iter().cloned().zip(qs.iter().copied()).collect();
                self.expand_body(&g.body, &env, &qmap, depth + 1)?;
            } else {
                emit_builtin(&mut self.circuit, name, params, &qs);
            }
        }
        Ok(())
    }

    fn expand_body(&mut self, body: &[Token], env: &HashMap<String, f64>, qmap: &HashMap<String, u32>, depth: usize) -> Result<(), Diagnostic> {
        let mut p = Parser { t: body, pos: 0 };
        while p.pos < body.len() {
            let (name, l, c) = p.ident()?;
            if name == "barrier" {
                while !p.is_sym(";") && p.pos < body.len() {
                    p.pos += 1;
                }
                p.expect_sym(";")?;
                continue;
            }
            let params = p.param_list(env)?;
            let mut ops = Vec::new();
            loop {
                let (a, al, ac) = p.ident()?;
                let q = *qmap.get(&a).ok_or(Diagnostic { line: al, col: ac, message: format!("unknown gate argument '{}'", a) })?;
                ops.push(vec![q]);
                if p.is_sym(",") {
                    p.pos += 1;
                } else {
                    break;
                }
            }
            p.expect_sym(";")?;
            self.call(&name, &params, &ops, (l, c), depth)?;
        }
        Ok(())
    }

    fn declare(&mut self, quantum: bool, name: String, size: usize, at: (usize, usize), nq: &mut usize, nc: &mut usize) -> Result<(), Diagnostic> {
        if self.declared(&name) {
            return Err(Diagnostic { line: at.0, col: at.1, message: format!("'{}' is already declared", name) });
        }
        if quantum {
            self.qregs.push(Register { name, size, offset: *nq });
            *nq += size;
        } else {
            self.cregs.push(Register { name, size, offset: *nc });
            *nc += size;
        }
        Ok(())
    }
}

/// Parse an OpenQASM 3 (or 2.0) program.
pub fn parse(src: &str) -> Result<Program, Diagnostic> {
    let toks = lex(src)?;
    let mut p = Parser { t: &toks, pos: 0 };
    let mut ctx = Ctx { qregs: vec![], cregs: vec![], consts: HashMap::new(), gates: HashMap::new(), circuit: Circuit::new(), meas_clbits: vec![] };
    let mut nq = 0usize;
    let mut nc = 0usize;
    while p.pos < toks.len() {
        let start = p.pos;
        let (kw, l, c) = match p.t[p.pos].tok.clone() {
            Tok::Ident(s) => {
                p.pos += 1;
                (s, p.t[start].line, p.t[start].col)
            }
            _ => return p.err("expected a statement"),
        };
        match kw.as_str() {
            "OPENQASM" => {
                match p.next() {
                    Some(Token { tok: Tok::Num(v), line, col }) => {
                        if v != 3.0 && v != 2.0 {
                            return Err(Diagnostic { line, col, message: format!("unsupported OpenQASM version {}", v) });
                        }
                    }
                    _ => return p.err("expected version number"),
                }
                p.expect_sym(";")?;
            }
            "include" => {
                match p.next() {
                    Some(Token { tok: Tok::Str(s), line, col }) => {
                        if s != "stdgates.inc" && s != "qelib1.inc" {
                            return Err(Diagnostic { line, col, message: format!("only stdgates.inc / qelib1.inc can be included, not '{}'", s) });
                        }
                    }
                    _ => return p.err("expected include file name"),
                }
                p.expect_sym(";")?;
            }
            "qubit" | "bit" => {
                let mut size = 1;
                if p.is_sym("[") {
                    p.pos += 1;
                    size = p.int()?;
                    p.expect_sym("]")?;
                }
                let (name, nl, ncol) = p.ident()?;
                if p.is_sym("=") {
                    return p.err("initialisers are not supported");
                }
                p.expect_sym(";")?;
                ctx.declare(kw == "qubit", name, size, (nl, ncol), &mut nq, &mut nc)?;
            }
            "qreg" | "creg" => {
                let (name, nl, ncol) = p.ident()?;
                p.expect_sym("[")?;
                let size = p.int()?;
                p.expect_sym("]")?;
                p.expect_sym(";")?;
                ctx.declare(kw == "qreg", name, size, (nl, ncol), &mut nq, &mut nc)?;
            }
            "const" => {
                let _ty = p.ident()?;
                if p.is_sym("[") {
                    p.pos += 1;
                    p.int()?;
                    p.expect_sym("]")?;
                }
                let (name, nl, ncol) = p.ident()?;
                p.expect_sym("=")?;
                let v = p.expr()?.eval(&ctx.consts)?;
                p.expect_sym(";")?;
                if ctx.declared(&name) {
                    return Err(Diagnostic { line: nl, col: ncol, message: format!("'{}' is already declared", name) });
                }
                ctx.consts.insert(name, v);
            }
            "gate" => {
                let (name, nl, ncol) = p.ident()?;
                if STD_GATES.contains(&name.as_str()) || ctx.gates.contains_key(&name) {
                    return Err(Diagnostic { line: nl, col: ncol, message: format!("gate '{}' is already defined", name) });
                }
                let mut params = Vec::new();
                if p.is_sym("(") {
                    p.pos += 1;
                    if !p.is_sym(")") {
                        loop {
                            params.push(p.ident()?.0);
                            if p.is_sym(",") {
                                p.pos += 1;
                            } else {
                                break;
                            }
                        }
                    }
                    p.expect_sym(")")?;
                }
                let mut qargs = Vec::new();
                loop {
                    qargs.push(p.ident()?.0);
                    if p.is_sym(",") {
                        p.pos += 1;
                    } else {
                        break;
                    }
                }
                p.expect_sym("{")?;
                let b0 = p.pos;
                let mut depth = 1;
                while depth > 0 {
                    match p.next() {
                        Some(Token { tok: Tok::Sym("{"), .. }) => depth += 1,
                        Some(Token { tok: Tok::Sym("}"), .. }) => depth -= 1,
                        Some(_) => {}
                        None => return Err(Diagnostic { line: nl, col: ncol, message: "unterminated gate body".into() }),
                    }
                }
                let body = toks[b0..p.pos - 1].to_vec();
                ctx.gates.insert(name, GateDef { params, qargs, body });
            }
            "measure" => {
                let qo = p.operand()?;
                let qs = ctx.resolve_q(&qo)?;
                p.expect_sym("->")?;
                let co = p.operand()?;
                let cs = ctx.resolve_c(&co)?;
                p.expect_sym(";")?;
                if qs.len() != cs.len() {
                    return Err(Diagnostic { line: l, col: c, message: "measure: register sizes differ".into() });
                }
                ctx.circuit.append(Op::M, &qs, &[]);
                ctx.meas_clbits.extend(cs);
            }
            "reset" => {
                let qo = p.operand()?;
                let qs = ctx.resolve_q(&qo)?;
                p.expect_sym(";")?;
                ctx.circuit.append(Op::R, &qs, &[]);
            }
            "barrier" => {
                while !p.is_sym(";") && p.pos < toks.len() {
                    p.pos += 1;
                }
                p.expect_sym(";")?;
                ctx.circuit.tick();
            }
            "if" | "else" | "while" | "for" | "def" | "box" | "delay" | "input" | "output" | "let" | "ctrl" | "negctrl" | "inv" | "pow" | "gphase"
            | "defcal" | "cal" | "stretch" | "duration" | "switch" | "return" | "break" | "continue" => {
                return Err(Diagnostic { line: l, col: c, message: format!("'{}' is not supported by this OpenQASM 3 subset", kw) });
            }
            _ => {
                if p.is_sym("[") || p.is_sym("=") {
                    // c[i] = measure q[j];
                    p.pos = start;
                    let co = p.operand()?;
                    let cs = ctx.resolve_c(&co)?;
                    p.expect_sym("=")?;
                    match p.ident()? {
                        (m, _, _) if m == "measure" => {}
                        (_, ml, mc) => return Err(Diagnostic { line: ml, col: mc, message: "only `= measure` assignments are supported".into() }),
                    }
                    let qo = p.operand()?;
                    let qs = ctx.resolve_q(&qo)?;
                    p.expect_sym(";")?;
                    if qs.len() != cs.len() {
                        return Err(Diagnostic { line: l, col: c, message: "measure: register sizes differ".into() });
                    }
                    ctx.circuit.append(Op::M, &qs, &[]);
                    ctx.meas_clbits.extend(cs);
                    continue;
                }
                if p.is_sym("@") {
                    return Err(Diagnostic { line: l, col: c, message: "gate modifiers are not supported".into() });
                }
                let consts = ctx.consts.clone();
                let params = p.param_list(&consts)?;
                let mut ops = Vec::new();
                loop {
                    let o = p.operand()?;
                    ops.push(ctx.resolve_q(&o)?);
                    if p.is_sym(",") {
                        p.pos += 1;
                    } else {
                        break;
                    }
                }
                p.expect_sym(";")?;
                ctx.call(&kw, &params, &ops, (l, c), 0)?;
            }
        }
    }
    Ok(Program {
        circuit: ctx.circuit,
        num_qubits: nq,
        num_clbits: nc,
        qregs: ctx.qregs,
        cregs: ctx.cregs,
        measurement_clbits: ctx.meas_clbits,
    })
}

/// Emit an IR circuit (unitaries, M, R, TICK) as OpenQASM 3 with one register `q`.
pub fn to_qasm3(c: &Circuit, num_qubits: usize) -> Result<String, String> {
    let mut s = String::from("OPENQASM 3.0;\ninclude \"stdgates.inc\";\n");
    if c.instructions.iter().any(|i| i.op == Op::SqrtXDag) {
        // not in stdgates.inc; exact definition (H·S†·H = √X†)
        s += "gate sxdg a { h a; sdg a; h a; }\n";
    }
    s += &format!("qubit[{}] q;\n", num_qubits);
    let nm = c.num_measurements();
    if nm > 0 {
        s += &format!("bit[{}] c;\n", nm);
    }
    let mut m = 0;
    for ins in &c.instructions {
        let qs: Vec<u32> = ins.qubit_targets().collect();
        let name = match ins.op {
            Op::I => "id",
            Op::X => "x",
            Op::Y => "y",
            Op::Z => "z",
            Op::H => "h",
            Op::S => "s",
            Op::SDag => "sdg",
            Op::T => "t",
            Op::TDag => "tdg",
            Op::SqrtX => "sx",
            Op::SqrtXDag => "sxdg",
            Op::RotX => "rx",
            Op::RotY => "ry",
            Op::RotZ => "rz",
            Op::Phase => "p",
            Op::U3 => "U",
            Op::CX => "cx",
            Op::CY => "cy",
            Op::CZ => "cz",
            Op::CPhase => "cp",
            Op::CRotZ => "crz",
            Op::Swap => "swap",
            Op::CCX => "ccx",
            Op::CSwap => "cswap",
            Op::M => {
                for q in qs {
                    s += &format!("c[{}] = measure q[{}];\n", m, q);
                    m += 1;
                }
                continue;
            }
            Op::R => {
                for q in qs {
                    s += &format!("reset q[{}];\n", q);
                }
                continue;
            }
            Op::Tick => {
                s += "barrier q;\n";
                continue;
            }
            Op::QubitCoords | Op::ShiftCoords => continue,
            other => return Err(format!("{} has no OpenQASM 3 stdgates equivalent", other.name())),
        };
        let params = if ins.args.is_empty() {
            String::new()
        } else {
            format!("({})", ins.args.iter().map(|a| format!("{:?}", a)).collect::<Vec<_>>().join(", "))
        };
        for g in qs.chunks(ins.op.arity()) {
            let args: Vec<String> = g.iter().map(|q| format!("q[{}]", q)).collect();
            s += &format!("{}{} {};\n", name, params, args.join(", "));
        }
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use statevector::simulate_unitary;

    #[test]
    fn bell_program() {
        let p = parse("OPENQASM 3.0;\ninclude \"stdgates.inc\";\nqubit[2] q;\nbit[2] c;\nh q[0];\ncx q[0], q[1];\nc = measure q;\n").unwrap();
        assert_eq!(p.num_qubits, 2);
        assert_eq!(p.circuit.to_text(), "H 0\nCX 0 1\nM 0 1\n");
        assert_eq!(p.measurement_clbits, vec![0, 1]);
    }

    #[test]
    fn expressions_consts_and_custom_gates() {
        let src = r#"
            OPENQASM 3;
            include "stdgates.inc";
            const float[64] theta = pi / 4;
            gate rot2(a, b) x, y { rx(a) x; ry(b * 2) y; cx x, y; }
            qubit[3] q;
            rot2(theta, -pi/8) q[0], q[2];   // comment
            /* block
               comment */
            u2(0, pi) q[1];
            p(2 ** 0.5) q[1];
        "#;
        let p = parse(src).unwrap();
        let t = p.circuit.to_text();
        assert!(
            t.starts_with("ROT_X(0.7853981633974483) 0\nROT_Y(-0.7853981633974483) 2\nCX 0 2\nU3(1.5707963267948966, 0, 3.141592653589793) 1\n"),
            "{t}"
        );
        assert!(t.contains("PHASE(1.4142135623730951) 1"));
    }

    #[test]
    fn broadcast_and_qasm2() {
        let p = parse("OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg a[3];\nqreg b[3];\ncreg c[3];\nh a;\ncx a, b;\nmeasure b -> c;\nreset a[1];\nbarrier a, b;").unwrap();
        assert_eq!(p.circuit.to_text(), "H 0\nH 1\nH 2\nCX 0 3\nCX 1 4\nCX 2 5\nM 3 4 5\nR 1\nTICK\n");
    }

    #[test]
    fn diagnostics_point_at_the_problem() {
        let e = parse("OPENQASM 3;\nqubit[2] q;\ncx q[0], q[5];\n").unwrap_err();
        assert_eq!((e.line, e.col), (3, 10));
        let e = parse("qubit q;\nfoo q;").unwrap_err();
        assert_eq!(e.line, 2);
        assert!(e.message.contains("unknown gate"));
        let e = parse("qubit[2] q;\nif (c == 1) x q[0];").unwrap_err();
        assert!(e.message.contains("not supported"));
        let e = parse("qubit[2] q;\nrx q[0];").unwrap_err();
        assert!(e.message.contains("parameter"));
        let e = parse("qubit[2] q;\ncx q[0], q[0];").unwrap_err();
        assert!(e.message.contains("same qubit"));
        assert!(parse("qubit[2] q;\nh q[0]").is_err()); // missing ';'
    }

    #[test]
    fn emit_and_reparse_preserves_state() {
        let c = ir::Circuit::parse("H 0\nU3(0.3, 0.2, 0.1) 1\nCPHASE(0.4) 0 1\nCROT_Z(1.1) 1 2\nCCX 0 1 2\nCSWAP 2 0 1\nSQRT_X_DAG 2\nT_DAG 0").unwrap();
        let text = to_qasm3(&c, 3).unwrap();
        let back = parse(&text).unwrap().circuit;
        let a = simulate_unitary(&c, Some(3)).unwrap();
        let b = simulate_unitary(&back, Some(3)).unwrap();
        for (x, y) in a.amplitudes().iter().zip(b.amplitudes()) {
            assert!((x.re - y.re).abs() < 1e-15 && (x.im - y.im).abs() < 1e-15);
        }
    }
}
