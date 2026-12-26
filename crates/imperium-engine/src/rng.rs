//! Portable seeded PRNG backed by `ChaCha8Rng` with serializable cursor state.

use rand::SeedableRng;
use rand_chacha::ChaCha8Rng;
use serde::{Deserialize, Serialize};

/// Serializable snapshot of [`SimRng`] ensuring bit-exact restore and replay.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct SimRngState {
    /// Canonical 256-bit seed derived deterministically from session seed.
    pub seed: [u8; 32],
    /// Exact stream word position inside `ChaCha8Rng`.
    #[serde(with = "crate::snapshot::serde_u128_str")]
    pub word_pos: u128,
}

/// Deterministic portable pseudo-random number generator for IMPERIUM.
#[derive(Debug, Clone)]
pub struct SimRng {
    seed: [u8; 32],
    inner: ChaCha8Rng,
}

impl SimRng {
    /// Seed deterministically from a `u64` session seed.
    pub fn from_u64(seed_u64: u64) -> Self {
        let mut seed = [0u8; 32];
        seed[..8].copy_from_slice(&seed_u64.to_le_bytes());
        let inner = ChaCha8Rng::from_seed(seed);
        Self { seed, inner }
    }

    /// Seed deterministically from a full 256-bit seed.
    pub fn from_seed_bytes(seed: [u8; 32]) -> Self {
        Self {
            seed,
            inner: ChaCha8Rng::from_seed(seed),
        }
    }

    /// Capture serializable RNG state.
    pub fn snapshot(&self) -> SimRngState {
        SimRngState {
            seed: self.seed,
            word_pos: self.inner.get_word_pos(),
        }
    }

    /// Restore an RNG to its exact prior stream position.
    pub fn restore(state: SimRngState) -> Self {
        let mut inner = ChaCha8Rng::from_seed(state.seed);
        inner.set_word_pos(state.word_pos);
        Self {
            seed: state.seed,
            inner,
        }
    }

    /// Draw a uniform pseudo-random `u64`.
    pub fn next_u64(&mut self) -> u64 {
        use rand::Rng;
        self.inner.next_u64()
    }

    /// Draw an unbiased uniform integer in `0..upper_exclusive`.
    ///
    /// Uses rejection sampling over `u64` so results are strictly identical across
    /// architectures and immune to `rand` range-method changes.
    pub fn next_u64_below(&mut self, upper_exclusive: u64) -> u64 {
        if upper_exclusive <= 1 {
            return 0;
        }
        let zone = u64::MAX - (u64::MAX % upper_exclusive);
        loop {
            let candidate = self.next_u64();
            if candidate < zone {
                return candidate % upper_exclusive;
            }
        }
    }
}
