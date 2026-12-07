//! Aaronson–Gottesman stabilizer tableau (CHP with destabilizers), bit-packed.
//!
//! Rows 0..n are destabilizers, n..2n stabilizers, row 2n is scratch.
//! Each row stores X bits, Z bits (n bits each, packed into u64 words) and a
//! sign bit. Gates update columns; measurements use the standard rowsum.

use ir::Rng;

#[derive(Clone, Debug)]
pub struct Tableau {
    n: usize,
    w: usize,
    x: Vec<u64>,
    z: Vec<u64>,
    r: Vec<bool>,
}

/// Result of a single-qubit Z-basis measurement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub value: bool,
    pub deterministic: bool,
}

impl Tableau {
    /// |0…0⟩ on `n` qubits.
    pub fn new(n: usize) -> Self {
        let w = n.div_ceil(64).max(1);
        let rows = 2 * n + 1;
        let mut t = Tableau { n, w, x: vec![0; rows * w], z: vec![0; rows * w], r: vec![false; rows] };
        for i in 0..n {
            t.x[i * w + i / 64] |= 1u64 << (i % 64); // destabilizer X_i
            t.z[(n + i) * w + i / 64] |= 1u64 << (i % 64); // stabilizer Z_i
        }
        t
    }

    pub fn num_qubits(&self) -> usize {
        self.n
    }

    /// Bytes held by the tableau (for the memory table).
    pub fn heap_bytes(&self) -> usize {
        (self.x.len() + self.z.len()) * 8 + self.r.len()
    }

    #[inline]
    fn get(v: &[u64], w: usize, row: usize, q: usize) -> bool {
        v[row * w + q / 64] >> (q % 64) & 1 == 1
    }

    /// Apply a single-qubit Clifford given as a map on (x, z) bits that
    /// returns (x', z', sign_flip).
    #[inline]
    fn apply1(&mut self, a: usize, f: impl Fn(bool, bool) -> (bool, bool, bool)) {
        let (wi, bit) = (a / 64, 1u64 << (a % 64));
        for row in 0..2 * self.n {
            let idx = row * self.w + wi;
            let xb = self.x[idx] & bit != 0;
            let zb = self.z[idx] & bit != 0;
            let (nx, nz, flip) = f(xb, zb);
            if nx { self.x[idx] |= bit } else { self.x[idx] &= !bit }
            if nz { self.z[idx] |= bit } else { self.z[idx] &= !bit }
            self.r[row] ^= flip;
        }
    }

    pub fn h(&mut self, a: usize) { self.apply1(a, |x, z| (z, x, x & z)) }
    pub fn s(&mut self, a: usize) { self.apply1(a, |x, z| (x, z ^ x, x & z)) }
    pub fn s_dag(&mut self, a: usize) { self.apply1(a, |x, z| (x, z ^ x, x & !z)) }
    pub fn x(&mut self, a: usize) { self.apply1(a, |x, z| (x, z, z)) }
    pub fn y(&mut self, a: usize) { self.apply1(a, |x, z| (x, z, x ^ z)) }
    pub fn z(&mut self, a: usize) { self.apply1(a, |x, z| (x, z, x)) }
    pub fn sqrt_x(&mut self, a: usize) { self.apply1(a, |x, z| (x ^ z, z, z & !x)) }
    pub fn sqrt_x_dag(&mut self, a: usize) { self.apply1(a, |x, z| (x ^ z, z, x & z)) }
    pub fn sqrt_y(&mut self, a: usize) { self.apply1(a, |x, z| (z, x, x & !z)) }
    pub fn sqrt_y_dag(&mut self, a: usize) { self.apply1(a, |x, z| (z, x, z & !x)) }

    pub fn cx(&mut self, a: usize, b: usize) {
        let (wa, ba) = (a / 64, 1u64 << (a % 64));
        let (wb, bb) = (b / 64, 1u64 << (b % 64));
        for row in 0..2 * self.n {
            let o = row * self.w;
            let xa = self.x[o + wa] & ba != 0;
            let za = self.z[o + wa] & ba != 0;
            let xb = self.x[o + wb] & bb != 0;
            let zb = self.z[o + wb] & bb != 0;
            self.r[row] ^= xa & zb & !(xb ^ za);
            if xa { self.x[o + wb] ^= bb; }
            if zb { self.z[o + wa] ^= ba; }
        }
    }

    pub fn cz(&mut self, a: usize, b: usize) {
        let (wa, ba) = (a / 64, 1u64 << (a % 64));
        let (wb, bb) = (b / 64, 1u64 << (b % 64));
        for row in 0..2 * self.n {
            let o = row * self.w;
            let xa = self.x[o + wa] & ba != 0;
            let za = self.z[o + wa] & ba != 0;
            let xb = self.x[o + wb] & bb != 0;
            let zb = self.z[o + wb] & bb != 0;
            self.r[row] ^= xa & xb & (za ^ zb);
            if xb { self.z[o + wa] ^= ba; }
            if xa { self.z[o + wb] ^= bb; }
        }
    }

    pub fn cy(&mut self, a: usize, b: usize) {
        self.s_dag(b);
        self.cx(a, b);
        self.s(b);
    }

    pub fn swap(&mut self, a: usize, b: usize) {
        self.cx(a, b);
        self.cx(b, a);
        self.cx(a, b);
    }

    /// rowsum(h, i): row h ← row i · row h with the correct sign.
    fn rowsum(&mut self, h: usize, i: usize) {
        let w = self.w;
        let mut sum: i64 = 0;
        for k in 0..w {
            let x1 = self.x[i * w + k];
            let z1 = self.z[i * w + k];
            let x2 = self.x[h * w + k];
            let z2 = self.z[h * w + k];
            let plus = (x1 & z1 & z2 & !x2) | (x1 & !z1 & z2 & x2) | (!x1 & z1 & x2 & !z2);
            let minus = (x1 & z1 & x2 & !z2) | (x1 & !z1 & z2 & !x2) | (!x1 & z1 & x2 & z2);
            sum += plus.count_ones() as i64 - minus.count_ones() as i64;
            self.x[h * w + k] = x1 ^ x2;
            self.z[h * w + k] = z1 ^ z2;
        }
        let total = (2 * self.r[h] as i64 + 2 * self.r[i] as i64 + sum).rem_euclid(4);
        debug_assert!(total == 0 || total == 2);
        self.r[h] = total == 2;
    }

    /// Z-basis measurement of qubit `a`. Random outcomes draw one bit from `rng`.
    pub fn measure_z(&mut self, a: usize, rng: &mut Rng) -> Outcome {
        let n = self.n;
        let p = (n..2 * n).find(|&row| Self::get(&self.x, self.w, row, a));
        match p {
            Some(p) => {
                for row in 0..2 * n {
                    if row != p && row != p - n && Self::get(&self.x, self.w, row, a) {
                        self.rowsum(row, p);
                    }
                }
                // destabilizer p-n ← stabilizer p; stabilizer p ← ±Z_a
                let w = self.w;
                let d = p - n;
                for k in 0..w {
                    self.x[d * w + k] = self.x[p * w + k];
                    self.z[d * w + k] = self.z[p * w + k];
                    self.x[p * w + k] = 0;
                    self.z[p * w + k] = 0;
                }
                self.r[d] = self.r[p];
                self.z[p * w + a / 64] |= 1u64 << (a % 64);
                let v = rng.bit();
                self.r[p] = v;
                Outcome { value: v, deterministic: false }
            }
            None => {
                let s = 2 * n;
                let w = self.w;
                for k in 0..w {
                    self.x[s * w + k] = 0;
                    self.z[s * w + k] = 0;
                }
                self.r[s] = false;
                for i in 0..n {
                    if Self::get(&self.x, w, i, a) {
                        self.rowsum(s, i + n);
                    }
                }
                Outcome { value: self.r[s], deterministic: true }
            }
        }
    }

    /// Would a Z measurement of `a` be deterministic (and what value)?
    pub fn peek_z(&self, a: usize) -> Option<bool> {
        let mut t = self.clone();
        let mut rng = Rng::new(0);
        let o = t.measure_z(a, &mut rng);
        if o.deterministic { Some(o.value) } else { None }
    }

    /// Stabilizer generators as Stim-style strings ("+X_Z", "-YY").
    pub fn stabilizers(&self) -> Vec<String> {
        (self.n..2 * self.n)
            .map(|row| {
                let mut s = String::with_capacity(self.n + 1);
                s.push(if self.r[row] { '-' } else { '+' });
                for q in 0..self.n {
                    let xb = Self::get(&self.x, self.w, row, q);
                    let zb = Self::get(&self.z, self.w, row, q);
                    s.push(match (xb, zb) {
                        (false, false) => '_',
                        (true, false) => 'X',
                        (false, true) => 'Z',
                        (true, true) => 'Y',
                    });
                }
                s
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bell_pair_correlated() {
        let mut rng = Rng::new(3);
        for _ in 0..50 {
            let mut t = Tableau::new(2);
            t.h(0);
            t.cx(0, 1);
            let a = t.measure_z(0, &mut rng);
            let b = t.measure_z(1, &mut rng);
            assert!(!a.deterministic);
            assert!(b.deterministic);
            assert_eq!(a.value, b.value);
        }
    }

    #[test]
    fn stabilizer_strings() {
        let mut t = Tableau::new(2);
        t.h(0);
        t.cx(0, 1);
        assert_eq!(t.stabilizers(), vec!["+XX", "+ZZ"]);
        t.y(0);
        // Y⊗I anticommutes with XX and ZZ.
        assert_eq!(t.stabilizers(), vec!["-XX", "-ZZ"]);
    }

    #[test]
    fn gate_identities() {
        // S·S = Z, SQRT_X·SQRT_X = X, H S H = SQRT_X; check via stabilizer of |0>, |+>.
        let mut a = Tableau::new(1);
        a.h(0);
        a.s(0);
        a.s(0);
        assert_eq!(a.stabilizers(), vec!["-X"]);
        let mut b = Tableau::new(1);
        b.sqrt_x(0);
        b.sqrt_x(0);
        assert_eq!(b.stabilizers(), vec!["-Z"]);
        let mut c = Tableau::new(1);
        c.sqrt_x(0);
        let mut d = Tableau::new(1);
        d.h(0);
        d.s(0);
        d.h(0);
        assert_eq!(c.stabilizers(), d.stabilizers());
        let mut e = Tableau::new(1);
        e.sqrt_y(0);
        assert_eq!(e.stabilizers(), vec!["+X"]);
        let mut f = Tableau::new(1);
        f.sqrt_y_dag(0);
        assert_eq!(f.stabilizers(), vec!["-X"]);
        let mut g = Tableau::new(1);
        g.sqrt_x_dag(0);
        assert_eq!(g.stabilizers(), vec!["+Y"]);
    }
}
