//! What the kernels' tests share: series to feed them, and the checks every kernel must pass.

use crate::{Indicator, LengthError, MAX_LENGTH};
use alloc::format;
use alloc::vec::Vec;
use core::{any, fmt};

/// An output as a list of numbers, so one check fits kernels that give one number and those that
/// give a record of several.
pub(crate) trait Numbers {
    fn numbers(&self) -> Vec<Option<f64>>;
}

impl Numbers for Option<f64> {
    fn numbers(&self) -> Vec<Option<f64>> {
        Vec::from([*self])
    }
}

/// SplitMix64: the same numbers on every machine.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A whole number from 0 to `n - 1`.
    fn below(&mut self, n: u32) -> u32 {
        u32::try_from(self.next() % u64::from(n)).unwrap()
    }
}

/// `count` prices from 90 to 110 with uneven binary fractions, one in ten missing.
pub(crate) fn prices(seed: u64, count: usize) -> Vec<Option<f64>> {
    let mut random = Random(seed);
    (0..count)
        .map(|_| {
            let price = 90.0 + f64::from(random.below(20_000)) / 999.0;
            (random.below(10) > 0).then_some(price)
        })
        .collect()
}

/// The last `count` values of `history`, or `None` if there are fewer or one is missing.
pub(crate) fn last(history: &[Option<f64>], count: usize) -> Option<Vec<f64>> {
    let start = history.len().checked_sub(count)?;
    history[start..].iter().copied().collect()
}

/// Checks that `new` takes lengths from `min` to [`MAX_LENGTH`], and says so when it refuses one.
pub(crate) fn check_lengths<K>(min: u32, new: impl Fn(u32) -> Result<K, LengthError>)
where
    K: fmt::Debug,
{
    let name = any::type_name::<K>();
    for length in [min, MAX_LENGTH] {
        assert!(new(length).is_ok(), "{name} with {length}");
    }
    for got in [min.checked_sub(1), Some(MAX_LENGTH + 1)]
        .into_iter()
        .flatten()
    {
        let refused = LengthError {
            min,
            max: MAX_LENGTH,
            got,
        };
        assert_eq!(new(got).unwrap_err(), refused, "{name} with {got}");
    }
}

/// What `kernel` gives for each of `inputs`, checking on the way that a tick changes nothing and
/// that `push` returns what `peek` did.
pub(crate) fn run<K>(mut kernel: K, inputs: &[K::Input]) -> Vec<K::Output>
where
    K: Indicator<Input: Copy, Output: PartialEq + fmt::Debug>,
{
    let mut outputs = Vec::new();
    for (bar, &input) in inputs.iter().enumerate() {
        // Peek with another bar's input first, so a `peek` that changes the kernel spoils the
        // outputs.
        kernel.peek(inputs[inputs.len() - 1 - bar]);
        let peeked = kernel.peek(input);
        let pushed = kernel.push(input);
        assert_eq!(
            pushed,
            peeked,
            "{}: push against peek on bar {bar}",
            any::type_name::<K>()
        );
        outputs.push(pushed);
    }
    outputs
}

/// Checks what `new` builds against `from_scratch`, which works out a bar's output from all the
/// inputs up to that bar, over random inputs.
pub(crate) fn check_against<K>(
    new: impl Fn() -> K,
    inputs: impl Fn(u64, usize) -> Vec<K::Input>,
    from_scratch: impl Fn(&[K::Input]) -> K::Output,
) where
    K: Indicator<Input: Copy, Output: PartialEq + fmt::Debug + Numbers>,
{
    for seed in 0..20 {
        let inputs = inputs(seed, 60);
        for (bar, output) in run(new(), &inputs).iter().enumerate() {
            let expected = from_scratch(&inputs[..=bar]);
            assert_close(
                &output.numbers(),
                &expected.numbers(),
                &format!("{}, seed {seed}, bar {bar}", any::type_name::<K>()),
            );
        }
    }
}

/// Checks that `actual` has the values of `expected`, within a rounding error, and is missing
/// where it is.
pub(crate) fn assert_close(actual: &[Option<f64>], expected: &[Option<f64>], case: &str) {
    let close = |(actual, expected): (&Option<f64>, &Option<f64>)| match (actual, expected) {
        (Some(actual), Some(expected)) => {
            (actual - expected).abs() <= 1e-9 * expected.abs().max(1.0)
        }
        (None, None) => true,
        (Some(_), None) | (None, Some(_)) => false,
    };
    assert!(
        actual.len() == expected.len() && actual.iter().zip(expected).all(close),
        "{case}: got {actual:?}, expected {expected:?}"
    );
}

/// Checks the FNV-1a hash of the bits of every number `kernel` gives for `inputs`.
///
/// A change of one bit changes what scripts compute, so a commit that changes a pinned hash cites
/// a ChartScript issue (ADR 0094).
pub(crate) fn check_bits<K>(kernel: K, inputs: &[K::Input], pinned: u64)
where
    K: Indicator<Input: Copy, Output: PartialEq + fmt::Debug + Numbers>,
{
    // No kernel returns this NaN, so a missing value hashes unlike any number.
    let missing = f64::NAN.to_bits();
    let hash = run(kernel, inputs)
        .iter()
        .flat_map(Numbers::numbers)
        .flat_map(|number| number.map_or(missing, f64::to_bits).to_le_bytes())
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    assert_eq!(
        hash,
        pinned,
        "{} gives other bits, hash {hash:#018x}",
        any::type_name::<K>()
    );
}

/// The column `name` of `reference/values.csv`, whose values `reference/reference.py` works out
/// in exact fractions from the definitions in BUILTINS.md.
pub(crate) fn reference(name: &str) -> Vec<Option<f64>> {
    let mut lines = include_str!("../reference/values.csv").lines();
    let column = lines
        .next()
        .and_then(|header| header.split(',').position(|cell| cell == name))
        .unwrap_or_else(|| panic!("no reference column {name}"));
    lines
        .map(|line| match line.split(',').nth(column) {
            Some("") => None,
            Some(cell) => Some(cell.parse().unwrap()),
            None => panic!("a short line in the reference values: {line}"),
        })
        .collect()
}

/// Checks what `kernel` gives for `inputs` against the reference columns `names`, one for each
/// number of its output.
pub(crate) fn check_reference<K>(kernel: K, inputs: &[K::Input], names: &[&str])
where
    K: Indicator<Input: Copy, Output: PartialEq + fmt::Debug + Numbers>,
{
    let expected: Vec<Vec<Option<f64>>> = names.iter().map(|name| reference(name)).collect();
    let outputs = run(kernel, inputs);
    assert_eq!(outputs.len(), expected[0].len(), "{names:?}: bars");
    for (bar, output) in outputs.iter().enumerate() {
        let expected: Vec<Option<f64>> = expected.iter().map(|column| column[bar]).collect();
        let case = format!("{names:?}, bar {bar}");
        assert_close(&output.numbers(), &expected, &case);
    }
}
