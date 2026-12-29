//! Seeded Gaussian noise for the flow-matching start latent (D6: the same text
//! and voice always sound the same).  SplitMix64 + Box–Muller, no crates.

/// FNV-1a over the parts, separated so ("ab","c") ≠ ("a","bc").
pub fn seed_from(parts: &[&[u8]]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for &b in *part {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h ^= 0xff;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

pub struct Gaussian {
    state: u64,
    spare: Option<f32>,
}

impl Gaussian {
    pub fn new(seed: u64) -> Self {
        Self { state: seed, spare: None }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// Uniform in (0, 1].
    fn uniform(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64 + 1.0) / (1u64 << 53) as f64
    }

    /// Standard normal sample.
    pub fn sample(&mut self) -> f32 {
        if let Some(s) = self.spare.take() {
            return s;
        }
        let u1 = self.uniform();
        let u2 = self.uniform();
        let r = (-2.0 * u1.ln()).sqrt();
        let theta = std::f64::consts::TAU * u2;
        self.spare = Some((r * theta.sin()) as f32);
        (r * theta.cos()) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_seed_same_sequence() {
        let a: Vec<f32> = (0..64).scan(Gaussian::new(7), |g, _| Some(g.sample())).collect();
        let b: Vec<f32> = (0..64).scan(Gaussian::new(7), |g, _| Some(g.sample())).collect();
        assert_eq!(a, b);
        let c: Vec<f32> = (0..64).scan(Gaussian::new(8), |g, _| Some(g.sample())).collect();
        assert_ne!(a, c);
    }

    #[test]
    fn samples_look_standard_normal() {
        let mut g = Gaussian::new(42);
        let n = 200_000;
        let xs: Vec<f64> = (0..n).map(|_| f64::from(g.sample())).collect();
        let mean = xs.iter().sum::<f64>() / n as f64;
        let var = xs.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / n as f64;
        assert!(mean.abs() < 0.01, "mean {mean}");
        assert!((var - 1.0).abs() < 0.02, "var {var}");
        assert!(xs.iter().all(|x| x.is_finite()));
    }

    #[test]
    fn seed_separates_parts() {
        assert_ne!(seed_from(&[b"ab", b"c"]), seed_from(&[b"a", b"bc"]));
        assert_eq!(seed_from(&[b"x"]), seed_from(&[b"x"]));
    }
}
