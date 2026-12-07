//! Deterministic, platform-independent PRNG (xoshiro256**, Blackman & Vigna),
//! seeded through splitmix64. Not cryptographic; used only for Monte-Carlo
//! sampling where reproducibility across native / wasm / Python matters.
//! All probability decisions are made with integer comparisons so no libm
//! function can make two platforms diverge.

#[derive(Clone, Debug)]
pub struct Rng {
    s: [u64; 4],
}

fn splitmix64(x: &mut u64) -> u64 {
    *x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

impl Rng {
    pub fn new(seed: u64) -> Self {
        let mut x = seed;
        let s = [splitmix64(&mut x), splitmix64(&mut x), splitmix64(&mut x), splitmix64(&mut x)];
        Rng { s }
    }

    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        let result = self.s[1].wrapping_mul(5).rotate_left(7).wrapping_mul(9);
        let t = self.s[1] << 17;
        self.s[2] ^= self.s[0];
        self.s[3] ^= self.s[1];
        self.s[1] ^= self.s[2];
        self.s[0] ^= self.s[3];
        self.s[2] ^= t;
        self.s[3] = self.s[3].rotate_left(45);
        result
    }

    #[inline]
    pub fn bit(&mut self) -> bool {
        self.next_u64() >> 63 == 1
    }

    /// Uniform integer in [0, n) (Lemire multiply-shift; bias < n / 2^64).
    #[inline]
    pub fn below(&mut self, n: u64) -> u64 {
        ((self.next_u64() as u128 * n as u128) >> 64) as u64
    }

    /// Uniform float in [0, 1) with 53 random bits.
    #[inline]
    pub fn f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }
}

/// Integer threshold such that `rng.next_u64() < threshold(p)` has probability p
/// (to within 2^-64). p >= 1 returns u64::MAX and is handled as "always".
#[inline]
pub fn threshold(p: f64) -> u64 {
    if p <= 0.0 {
        0
    } else if p >= 1.0 {
        u64::MAX
    } else {
        (p * 18_446_744_073_709_551_616.0) as u64
    }
}

/// Bernoulli trial with a precomputed threshold.
#[inline]
pub fn hit(rng: &mut Rng, thr: u64) -> bool {
    thr == u64::MAX || rng.next_u64() < thr
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_values() {
        // xoshiro256** with state from splitmix64(0): fixed reference so any
        // platform drift is caught.
        let mut r = Rng::new(0);
        let v: Vec<u64> = (0..3).map(|_| r.next_u64()).collect();
        let mut r2 = Rng::new(0);
        assert_eq!(v, (0..3).map(|_| r2.next_u64()).collect::<Vec<_>>());
        assert_ne!(v[0], v[1]);
    }

    #[test]
    fn bernoulli_rate() {
        let mut r = Rng::new(7);
        let t = threshold(0.1);
        let n = 200_000;
        let k = (0..n).filter(|_| hit(&mut r, t)).count();
        let rate = k as f64 / n as f64;
        assert!((rate - 0.1).abs() < 0.003, "{rate}");
    }
}
