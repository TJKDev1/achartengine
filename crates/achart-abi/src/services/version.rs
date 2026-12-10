//! Versions of service contracts, and the ranges of them a plugin needs (ADR 0046).
//!
//! A version is `major.minor.patch`, and a range follows Cargo's rules, so a plugin's author
//! writes a need as they would a dependency. Both are parsed in `const`, so the SDK refuses a
//! plugin whose versions don't parse at compile time.

use alloc::vec::Vec;
use core::fmt;

/// A version of a service contract, `major.minor.patch`, compared part by part.
///
/// A provider raises `major` when it changes or removes something a caller relies on, and
/// `minor` when it adds something, as DESIGN §6.5 asks of role interfaces. Below 1.0, `minor`
/// counts as the major version, so `0.2.0` breaks what `0.1.0` promised.
///
/// There are no pre-release or build parts, such as `1.0.0-beta`: a contract that isn't
/// settled stays below 1.0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    /// Raised by a change that breaks callers.
    pub major: u64,
    /// Raised by a change that adds something.
    pub minor: u64,
    /// Raised by a fix.
    pub patch: u64,
}

impl Version {
    /// The version `major.minor.patch`.
    #[must_use]
    pub const fn new(major: u64, minor: u64, patch: u64) -> Self {
        Self {
            major,
            minor,
            patch,
        }
    }

    /// Reads a version such as `1.2.3`: three numbers without leading zeros, separated by dots,
    /// and nothing else.
    #[must_use]
    pub const fn parse(text: &str) -> Option<Self> {
        let Ok((parts, rest)) = read_parts(text.as_bytes()) else {
            return None;
        };
        match parts {
            Parts {
                minor: Some(minor),
                patch: Some(patch),
                wildcard: false,
                major,
            } if rest.is_empty() => Some(Self::new(major, minor, patch)),
            Parts { .. } => None,
        }
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// The versions of a service a plugin accepts, such as `^1.2` or `>=1.2, <1.5`.
///
/// It is a list of comparators separated by commas, and a version is in the range if every
/// comparator matches it. `*` alone takes every version. A comparator is an operator and a
/// version whose minor and patch parts may be left out:
///
/// | Comparator | Takes | Example |
/// |------------|-------|---------|
/// | `^1.2.3`, or `1.2.3` with no operator | up to the next major version | `^1.2` is `>=1.2.0, <2.0.0` |
/// | `^0.2.3` | below 1.0, up to the next minor | `^0.2` is `>=0.2.0, <0.3.0` |
/// | `^0.0.3` | below 0.1, only that patch | `^0.0.3` is `=0.0.3`, but `^0.0` is `>=0.0.0, <0.1.0` |
/// | `~1.2.3` | up to the next minor, or the next major if the minor is left out | `~1.2` is `>=1.2.0, <1.3.0` and `~1` is `>=1.0.0, <2.0.0` |
/// | `=1.2.3` | the parts it gives, any value of those it leaves out | `=1.2` is `>=1.2.0, <1.3.0` |
/// | `1.*`, `1.2.*` | as `=` | `1.*` is `>=1.0.0, <2.0.0` |
/// | `>1.2.3`, `>=1.2.3`, `<1.2.3`, `<=1.2.3` | the versions above or below, comparing only the parts it gives | `>1.2` is `>=1.3.0` and `<=1` is `<2.0.0` |
///
/// These are Cargo's rules. Spaces may surround an operator, a version and a comma.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionRange {
    /// Empty for `*`, which takes every version.
    comparators: Vec<Comparator>,
}

impl VersionRange {
    /// Reads a range, or says why it isn't one.
    ///
    /// # Errors
    ///
    /// A message naming what is wrong, as [`check_range`] gives it.
    pub fn parse(text: &str) -> Result<Self, &'static str> {
        let mut rest = match range_start(text.as_bytes()) {
            Ok(Some(rest)) => rest,
            Ok(None) => return Ok(Self::any()),
            Err(message) => return Err(message),
        };
        let mut comparators = Vec::new();
        // Each comparator takes at least one byte of `rest`, so this ends.
        while !rest.is_empty() {
            let (comparator, after) = next_comparator(rest)?;
            comparators.push(comparator);
            rest = after;
        }
        Ok(Self { comparators })
    }

    /// `*`, the range that takes every version.
    #[must_use]
    pub const fn any() -> Self {
        Self {
            comparators: Vec::new(),
        }
    }

    /// Whether `version` is in the range.
    #[must_use]
    pub fn contains(&self, version: Version) -> bool {
        self.comparators
            .iter()
            .all(|comparator| comparator.matches(version))
    }
}

impl fmt::Display for VersionRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Some((first, rest)) = self.comparators.split_first() else {
            return f.write_str("*");
        };
        write!(f, "{first}")?;
        for comparator in rest {
            write!(f, ", {comparator}")?;
        }
        Ok(())
    }
}

/// Checks that `text` is a [`VersionRange`], in `const`.
///
/// # Errors
///
/// A message naming what is wrong, such as an operator with no version after it.
pub const fn check_range(text: &str) -> Result<(), &'static str> {
    let mut rest = match range_start(text.as_bytes()) {
        Ok(Some(rest)) => rest,
        Ok(None) => return Ok(()),
        Err(message) => return Err(message),
    };
    // As in `VersionRange::parse`, each comparator takes at least one byte.
    while !rest.is_empty() {
        match next_comparator(rest) {
            Ok((_, after)) => rest = after,
            Err(message) => return Err(message),
        }
    }
    Ok(())
}

/// One comparator of a range, such as `>=1.2`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Comparator {
    op: Op,
    major: u64,
    /// `None` where the comparator leaves the part out, or has a wildcard there.
    minor: Option<u64>,
    patch: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    /// `=`.
    Exact,
    /// `>`.
    Greater,
    /// `>=`.
    GreaterEq,
    /// `<`.
    Less,
    /// `<=`.
    LessEq,
    /// `~`.
    Tilde,
    /// `^`, and a version with no operator.
    Caret,
    /// A version ending in `*`, such as `1.*`. It matches as [`Op::Exact`] does, and is
    /// written without `=`.
    Wildcard,
}

impl Comparator {
    fn matches(self, version: Version) -> bool {
        let Self {
            op,
            major,
            minor,
            patch,
        } = self;
        // The lowest version the comparator names: the parts it leaves out are 0.
        let lowest = Version::new(major, minor.unwrap_or(0), patch.unwrap_or(0));
        match op {
            Op::Exact | Op::Wildcard => same_parts(self, version),
            Op::GreaterEq => version >= lowest,
            Op::Less => version < lowest,
            // `>1.2` takes `1.3.0` and above, and `<=1.2` takes everything below it. Past the
            // largest version there is nothing above.
            Op::Greater => next_up(self).is_some_and(|next| version >= next),
            Op::LessEq => next_up(self).is_none_or(|next| version < next),
            Op::Tilde => {
                version >= lowest
                    && version.major == major
                    && minor.is_none_or(|minor| version.minor == minor)
            }
            Op::Caret => version >= lowest && caret_keeps_promises(self, version),
        }
    }
}

/// The lowest version above every one with the parts `comparator` gives: `1.3.0` for `1.2`,
/// and `1.3.0` for `1.2.18446744073709551615` too, since a full part carries into the one before
/// it. `None` when every part is full, as nothing is above that.
fn next_up(comparator: Comparator) -> Option<Version> {
    let Comparator {
        major,
        minor,
        patch,
        ..
    } = comparator;
    let next_major = || Some(Version::new(major.checked_add(1)?, 0, 0));
    let next_minor = |minor: u64| match minor.checked_add(1) {
        Some(minor) => Some(Version::new(major, minor, 0)),
        None => next_major(),
    };
    match (minor, patch) {
        (Some(minor), Some(patch)) => match patch.checked_add(1) {
            Some(patch) => Some(Version::new(major, minor, patch)),
            None => next_minor(minor),
        },
        (Some(minor), None) => next_minor(minor),
        (None, Some(_) | None) => next_major(),
    }
}

/// Whether `version` has each part `comparator` gives: `1.2` matches `1.2.0` and `1.2.9`.
fn same_parts(comparator: Comparator, version: Version) -> bool {
    version.major == comparator.major
        && comparator.minor.is_none_or(|minor| version.minor == minor)
        && comparator.patch.is_none_or(|patch| version.patch == patch)
}

/// Whether `version` is below the next version that may break what `comparator`'s version
/// promised: the leftmost part it gives that isn't 0 counts as the major version, or the last
/// part it gives if every one is 0.
fn caret_keeps_promises(comparator: Comparator, version: Version) -> bool {
    let Comparator {
        major,
        minor,
        patch,
        ..
    } = comparator;
    match (major, minor, patch) {
        // `^1.2.3` and `^0`: the major version.
        (1.., _, _) | (0, None, _) => version.major == major,
        // `^0.2.3` and `^0.0`: the minor version.
        (0, Some(minor), None) | (0, Some(minor @ 1..), _) => {
            version.major == 0 && version.minor == minor
        }
        // `^0.0.3`: the patch.
        (0, Some(0), Some(patch)) => version == Version::new(0, 0, patch),
    }
}

impl fmt::Display for Comparator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let op = match self.op {
            Op::Exact => "=",
            Op::Greater => ">",
            Op::GreaterEq => ">=",
            Op::Less => "<",
            Op::LessEq => "<=",
            Op::Tilde => "~",
            Op::Caret => "^",
            Op::Wildcard => "",
        };
        write!(f, "{op}{}", self.major)?;
        if let Some(minor) = self.minor {
            write!(f, ".{minor}")?;
        }
        if let Some(patch) = self.patch {
            write!(f, ".{patch}")?;
        }
        if self.op == Op::Wildcard {
            f.write_str(".*")?;
        }
        Ok(())
    }
}

/// The comparators of the range `bytes`, or `None` if it is `*`.
const fn range_start(bytes: &[u8]) -> Result<Option<&[u8]>, &'static str> {
    match trim_start(bytes) {
        [] => Err("a range has at least one comparator, or is `*`"),
        [b'*', rest @ ..] if trim_start(rest).is_empty() => Ok(None),
        rest => Ok(Some(rest)),
    }
}

/// The comparator at the start of `bytes`, which is the rest of a range, with the bytes after
/// it and its comma.
const fn next_comparator(bytes: &[u8]) -> Result<(Comparator, &[u8]), &'static str> {
    let bytes = trim_start(bytes);
    let (op, rest) = read_op(bytes);
    let rest = trim_start(rest);
    let (parts, rest) = match read_parts(rest) {
        Ok(parsed) => parsed,
        Err(message) => return Err(message),
    };
    let op = match (op, parts.wildcard) {
        (Some(_), true) => return Err("a version with a `*` takes no operator"),
        (None, true) => Op::Wildcard,
        (None, false) => Op::Caret,
        (Some(op), false) => op,
    };
    let comparator = Comparator {
        op,
        major: parts.major,
        minor: parts.minor,
        patch: parts.patch,
    };
    match trim_start(rest) {
        [] => Ok((comparator, &[])),
        [b',', after @ ..] if trim_start(after).is_empty() => {
            Err("a comma must have a comparator after it")
        }
        [b',', after @ ..] => Ok((comparator, after)),
        [_, ..] => Err("comparators are separated by commas, and `*` stands alone"),
    }
}

/// The operator at the start of `bytes`, or `None` if it starts with a version, with the bytes
/// after it.
const fn read_op(bytes: &[u8]) -> (Option<Op>, &[u8]) {
    match bytes {
        [b'>', b'=', rest @ ..] => (Some(Op::GreaterEq), rest),
        [b'<', b'=', rest @ ..] => (Some(Op::LessEq), rest),
        [b'>', rest @ ..] => (Some(Op::Greater), rest),
        [b'<', rest @ ..] => (Some(Op::Less), rest),
        [b'=', rest @ ..] => (Some(Op::Exact), rest),
        [b'~', rest @ ..] => (Some(Op::Tilde), rest),
        [b'^', rest @ ..] => (Some(Op::Caret), rest),
        _ => (None, bytes),
    }
}

/// A version whose minor and patch parts may be left out or be a wildcard.
#[derive(Clone, Copy)]
struct Parts {
    major: u64,
    minor: Option<u64>,
    patch: Option<u64>,
    /// Whether the part after the last one given is `*`.
    wildcard: bool,
}

/// The version at the start of `bytes`, such as `1`, `1.2`, `1.2.3`, `1.*` or `1.2.*`, with
/// the bytes after it.
const fn read_parts(bytes: &[u8]) -> Result<(Parts, &[u8]), &'static str> {
    let mut parts = Parts {
        major: 0,
        minor: None,
        patch: None,
        wildcard: false,
    };
    let Some((major, mut rest)) = read_number(bytes) else {
        return Err("a version starts with a number without leading zeros");
    };
    parts.major = major;
    // At most the minor and the patch follow, so this runs twice at most.
    let mut index = 0;
    while index < 2 {
        let [b'.', after_dot @ ..] = rest else {
            break;
        };
        if let [b'*', after @ ..] = after_dot {
            parts.wildcard = true;
            return Ok((parts, after));
        }
        let Some((number, after)) = read_number(after_dot) else {
            return Err("each part of a version is a number without leading zeros, or a `*`");
        };
        if index == 0 {
            parts.minor = Some(number);
        } else {
            parts.patch = Some(number);
        }
        rest = after;
        index += 1;
    }
    Ok((parts, rest))
}

/// The number at the start of `bytes`, at most `u64::MAX` and without leading zeros, with the
/// bytes after it.
const fn read_number(bytes: &[u8]) -> Option<(u64, &[u8])> {
    let [first @ b'0'..=b'9', rest @ ..] = bytes else {
        return None;
    };
    if *first == b'0' {
        return match rest {
            [b'0'..=b'9', ..] => None,
            _ => Some((0, rest)),
        };
    }
    let mut value = (*first - b'0') as u64;
    let mut rest = rest;
    while let [digit @ b'0'..=b'9', tail @ ..] = rest {
        let Some(times_ten) = value.checked_mul(10) else {
            return None;
        };
        let Some(sum) = times_ten.checked_add((*digit - b'0') as u64) else {
            return None;
        };
        value = sum;
        rest = tail;
    }
    Some((value, rest))
}

/// `bytes` without the spaces at its start.
const fn trim_start(bytes: &[u8]) -> &[u8] {
    let mut rest = bytes;
    while let [b' ', tail @ ..] = rest {
        rest = tail;
    }
    rest
}

#[cfg(test)]
mod tests;
