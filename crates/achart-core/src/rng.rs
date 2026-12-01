//! The seeded random number generator that the engine hands to nodes (DESIGN §7).

/// A seeded pseudo-random number generator: xoshiro256\*\*, seeded through SplitMix64.
///
/// The same seed gives the same numbers on every platform, which is what replays and backtests
/// need. It is not cryptographic: don't use it for keys or nonces.
///
/// Nodes get one from [`Context::rng`](crate::Context::rng). Each node has its own, seeded from
/// the graph's seed and the node's id, so adding a node doesn't change the numbers the others
/// draw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rng {
    // Invariant: not all zero, or every output would be 0. SplitMix64 never gives four zeros.
    state: [u64; 4],
}

impl Rng {
    /// A generator seeded with `seed`. Any `u64` is a good seed, 0 included.
    #[must_use]
    pub fn new(seed: u64) -> Self {
        let mut splitmix = seed;
        let mut next = || {
            splitmix = splitmix.wrapping_add(GOLDEN_GAMMA);
            splitmix_output(splitmix)
        };
        Self {
            state: [next(), next(), next(), next()],
        }
    }

    /// The generator's state, which [`from_state`](Self::from_state) turns back into the same
    /// generator. A plugin node sends it across the ABI, so the plugin draws the numbers the
    /// node would.
    #[must_use]
    pub fn state(&self) -> [u64; 4] {
        self.state
    }

    /// The generator with this state, as [`state`](Self::state) gave it, or `None` for the
    /// all-zero state, from which xoshiro256\*\* only ever gives 0.
    #[must_use]
    pub fn from_state(state: [u64; 4]) -> Option<Self> {
        (state != [0; 4]).then_some(Self { state })
    }

    /// The next number, uniform over all of `u64`.
    pub fn next_u64(&mut self) -> u64 {
        let [s0, s1, s2, s3] = &mut self.state;
        let result = s1.wrapping_mul(5).rotate_left(7).wrapping_mul(9);
        let shifted = *s1 << 17;
        *s2 ^= *s0;
        *s3 ^= *s1;
        *s1 ^= *s2;
        *s0 ^= *s3;
        *s2 ^= shifted;
        *s3 = s3.rotate_left(45);
        result
    }

    /// The next number in `[0, 1)`, uniform over the 2⁵³ multiples of 2⁻⁵³ in that range.
    pub fn next_f64(&mut self) -> f64 {
        // The top 53 bits, the precision of an f64.
        let bits = self.next_u64() >> 11;
        #[expect(
            clippy::cast_precision_loss,
            reason = "bits has 53 significant bits, which an f64 holds exactly"
        )]
        let value = bits as f64;
        value * TWO_TO_MINUS_53
    }
}

/// The seed of node number `stream` in a graph seeded with `seed`.
///
/// Seeds `seed + stream` would give neighbouring nodes overlapping SplitMix64 sequences, so
/// both numbers are mixed. The increment is added before each mix because
/// `splitmix_output(0)` is 0.
pub(crate) fn stream_seed(seed: u64, stream: u64) -> u64 {
    let mix = |z: u64| splitmix_output(z.wrapping_add(GOLDEN_GAMMA));
    mix(seed ^ mix(stream))
}

/// SplitMix64's increment, 2⁶⁴ divided by the golden ratio.
const GOLDEN_GAMMA: u64 = 0x9E37_79B9_7F4A_7C15;

/// 2⁻⁵³, the gap between neighbouring outputs of [`Rng::next_f64`].
const TWO_TO_MINUS_53: f64 = 1.0 / 9_007_199_254_740_992.0;

/// SplitMix64's output function, which spreads every input bit over the whole result.
fn splitmix_output(z: u64) -> u64 {
    let z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    let z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[cfg(test)]
mod tests {
    use super::{Rng, stream_seed};

    #[test]
    fn outputs_match_the_reference_implementation() {
        // From a Python port of the reference C code (prng.di.unimi.it). Seed 0 gives the first
        // output published for xoshiro256** seeded by SplitMix64.
        let cases: [(u64, [u64; 3]); 2] = [
            (
                0,
                [
                    0x99ec_5f36_cb75_f2b4,
                    0xbf6e_1f78_4956_452a,
                    0x1a5f_849d_4933_e6e0,
                ],
            ),
            (
                42,
                [
                    0x1578_0b2e_0c2e_c716,
                    0x6104_d986_6d11_3a7e,
                    0xae17_5332_39e4_99a1,
                ],
            ),
        ];
        for (seed, expected) in cases {
            let mut rng = Rng::new(seed);
            let outputs = [rng.next_u64(), rng.next_u64(), rng.next_u64()];
            assert_eq!(outputs, expected, "seed {seed}");
        }
    }

    #[test]
    fn floats_are_the_top_53_bits_scaled_into_0_to_1() {
        let mut rng = Rng::new(0);
        // 0x99ec5f36cb75f2b4 >> 11, divided by 2⁵³.
        assert_eq!(
            rng.next_f64().to_bits(),
            0.601_262_999_417_904_8_f64.to_bits(),
            "seed 0"
        );
        let mut rng = Rng::new(42);
        assert_eq!(
            rng.next_f64().to_bits(),
            0.083_862_971_059_882_16_f64.to_bits(),
            "seed 42"
        );
        for _ in 0..10_000 {
            let value = rng.next_f64();
            assert!((0.0..1.0).contains(&value), "{value} is in [0, 1)");
        }
    }

    #[test]
    fn a_generator_rebuilt_from_its_state_continues_the_same_numbers() {
        let mut rng = Rng::new(42);
        rng.next_u64();
        let mut rebuilt = Rng::from_state(rng.state()).unwrap();
        assert_eq!(rebuilt, rng, "the same state");
        assert_eq!(
            rebuilt.next_u64(),
            0x6104_d986_6d11_3a7e,
            "seed 42's second number"
        );
        assert_eq!(Rng::from_state([0; 4]), None, "all zeros is refused");
        assert!(
            Rng::from_state([0, 0, 0, 1]).is_some(),
            "one bit set is a state"
        );
    }

    #[test]
    fn neighbouring_streams_differ() {
        // Graph seeds and node ids 0/0 and 42/7, worked out with the same port.
        assert_eq!(
            Rng::new(stream_seed(0, 0)).next_u64(),
            0x8c49_86f3_f0e5_65d5,
            "graph seed 0, node 0"
        );
        assert_eq!(
            Rng::new(stream_seed(42, 7)).next_u64(),
            0x03ed_ac21_2096_32e8,
            "graph seed 42, node 7"
        );
        let firsts: alloc::vec::Vec<u64> = (0..4)
            .map(|stream| Rng::new(stream_seed(1, stream)).next_u64())
            .collect();
        for (i, a) in firsts.iter().enumerate() {
            for b in firsts.iter().skip(i + 1) {
                assert_ne!(a, b, "streams of one graph start differently");
            }
        }
    }
}
