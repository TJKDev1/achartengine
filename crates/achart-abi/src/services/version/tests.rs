use alloc::format;
use alloc::string::ToString;

use super::{Version, VersionRange, check_range};

fn v(text: &str) -> Version {
    Version::parse(text).unwrap_or_else(|| panic!("{text} is a version"))
}

/// Checks that `range` takes each of `inside` and none of `outside`.
fn assert_range(range: &str, inside: &[&str], outside: &[&str]) {
    let parsed = VersionRange::parse(range).unwrap_or_else(|error| panic!("{range}: {error}"));
    assert_eq!(
        check_range(range),
        Ok(()),
        "{range}: the const check agrees"
    );
    for version in inside {
        assert!(parsed.contains(v(version)), "{range} takes {version}");
    }
    for version in outside {
        assert!(!parsed.contains(v(version)), "{range} refuses {version}");
    }
}

#[test]
fn a_version_is_three_numbers() {
    assert_eq!(Version::parse("1.2.3"), Some(Version::new(1, 2, 3)));
    assert_eq!(Version::parse("0.0.0"), Some(Version::new(0, 0, 0)));
    assert_eq!(Version::parse("10.20.30"), Some(Version::new(10, 20, 30)));
    assert_eq!(
        Version::parse("18446744073709551615.0.0"),
        Some(Version::new(u64::MAX, 0, 0)),
        "u64::MAX"
    );
    for text in [
        "",
        "1",
        "1.2",
        "1.2.",
        "1.2.3.4",
        "01.2.3",
        "1.02.3",
        "1.2.03",
        "1.2.*",
        "v1.2.3",
        " 1.2.3",
        "1.2.3 ",
        "1.2.3-beta",
        "1.2.3+build",
        "18446744073709551616.0.0",
        "1..3",
        "a.b.c",
    ] {
        assert_eq!(Version::parse(text), None, "{text:?} isn't a version");
    }
}

#[test]
fn versions_compare_part_by_part() {
    let ordered = [
        "0.0.1", "0.1.0", "0.1.9", "0.2.0", "1.0.0", "1.0.10", "1.9.0", "1.10.0",
    ];
    for (lower, higher) in ordered.iter().zip(ordered.iter().skip(1)) {
        assert!(v(lower) < v(higher), "{lower} < {higher}");
    }
    assert_eq!(v("1.2.3").to_string(), "1.2.3");
}

#[test]
fn a_bare_version_or_caret_keeps_to_the_major() {
    for range in ["1.2.3", "^1.2.3", " ^ 1.2.3 "] {
        assert_range(
            range,
            &["1.2.3", "1.2.4", "1.3.0", "1.99.99"],
            &["1.2.2", "1.0.0", "2.0.0", "0.9.9"],
        );
    }
    assert_range("^1.2", &["1.2.0", "1.9.9"], &["1.1.9", "2.0.0"]);
    assert_range("^1", &["1.0.0", "1.9.9"], &["0.9.9", "2.0.0"]);
}

#[test]
fn below_1_0_a_caret_keeps_to_the_first_part_that_isnt_0() {
    assert_range(
        "^0.2.3",
        &["0.2.3", "0.2.9"],
        &["0.2.2", "0.3.0", "1.0.0", "0.1.9"],
    );
    assert_range("^0.2", &["0.2.0", "0.2.9"], &["0.1.9", "0.3.0"]);
    assert_range("^0.0.3", &["0.0.3"], &["0.0.2", "0.0.4", "0.1.0"]);
    assert_range("^0.0", &["0.0.0", "0.0.9"], &["0.1.0", "1.0.0"]);
    assert_range("^0", &["0.0.0", "0.9.9"], &["1.0.0"]);
    assert_range("0.0.0", &["0.0.0"], &["0.0.1"]);
}

#[test]
fn a_tilde_keeps_to_the_minor_it_gives() {
    assert_range("~1.2.3", &["1.2.3", "1.2.9"], &["1.2.2", "1.3.0", "2.0.0"]);
    assert_range("~1.2", &["1.2.0", "1.2.9"], &["1.1.9", "1.3.0"]);
    assert_range("~1", &["1.0.0", "1.9.9"], &["0.9.9", "2.0.0"]);
    assert_range("~0.2", &["0.2.0", "0.2.9"], &["0.3.0"]);
}

#[test]
fn exact_and_wildcard_match_the_parts_they_give() {
    assert_range("=1.2.3", &["1.2.3"], &["1.2.4", "1.2.2"]);
    assert_range("=1.2", &["1.2.0", "1.2.9"], &["1.3.0", "1.1.9"]);
    assert_range("=1", &["1.0.0", "1.9.9"], &["2.0.0", "0.9.9"]);
    assert_range("1.2.*", &["1.2.0", "1.2.9"], &["1.3.0", "1.1.0"]);
    assert_range("1.*", &["1.0.0", "1.9.9"], &["2.0.0", "0.9.0"]);
    assert_range("*", &["0.0.0", "1.2.3", "99.0.0"], &[]);
}

#[test]
fn comparisons_compare_the_parts_they_give() {
    assert_range(">1.2.3", &["1.2.4", "2.0.0"], &["1.2.3", "1.0.0"]);
    assert_range(">1.2", &["1.3.0"], &["1.2.9", "1.2.0"]);
    assert_range(">1", &["2.0.0"], &["1.9.9"]);
    assert_range(">=1.2.3", &["1.2.3", "9.0.0"], &["1.2.2"]);
    assert_range(">=1.2", &["1.2.0"], &["1.1.9"]);
    assert_range("<1.2.3", &["1.2.2", "0.0.0"], &["1.2.3"]);
    assert_range("<1.2", &["1.1.9"], &["1.2.0"]);
    assert_range("<1", &["0.9.9"], &["1.0.0"]);
    assert_range("<=1.2.3", &["1.2.3", "1.0.0"], &["1.2.4"]);
    assert_range("<=1.2", &["1.2.9", "1.1.0"], &["1.3.0"]);
    assert_range("<=1", &["1.9.9"], &["2.0.0"]);
    // A full part carries into the one before it, and nothing is above the largest version.
    let max = "18446744073709551615";
    assert_range(&format!(">1.2.{max}"), &["1.3.0"], &[&format!("1.2.{max}")]);
    assert_range(
        &format!("<=1.2.{max}"),
        &[&format!("1.2.{max}")],
        &["1.3.0"],
    );
    assert_range(
        &format!(">1.{max}.{max}"),
        &["2.0.0"],
        &[&format!("1.{max}.{max}")],
    );
    assert_range(&format!(">1.{max}"), &["2.0.0"], &[&format!("1.{max}.0")]);
    assert_range(&format!("<=1.{max}"), &[&format!("1.{max}.9")], &["2.0.0"]);
    assert_range(&format!(">{max}"), &[], &[&format!("{max}.1.0")]);
    assert_range(
        &format!(">{max}.{max}.{max}"),
        &[],
        &[&format!("{max}.{max}.{max}")],
    );
    assert_range(&format!("<={max}"), &[&format!("{max}.9.9")], &[]);
}

#[test]
fn every_comparator_of_a_range_must_match() {
    assert_range(
        ">=1.2, <1.5",
        &["1.2.0", "1.4.9"],
        &["1.1.9", "1.5.0", "2.0.0"],
    );
    assert_range(">= 1.2 ,< 1.5", &["1.3.0"], &["1.5.0"]);
    assert_range(
        "^1.2, <1.4, >1.2.5",
        &["1.2.6", "1.3.9"],
        &["1.2.5", "1.4.0"],
    );
    assert_range(">2, <1", &[], &["0.5.0", "1.5.0", "2.5.0"]);
}

#[test]
fn a_range_reads_back_from_its_text() {
    for (text, shown) in [
        ("1.2", "^1.2"),
        (" >= 1.2 , <1.5.0", ">=1.2, <1.5.0"),
        ("1.*", "1.*"),
        ("1.2.*", "1.2.*"),
        ("*", "*"),
        ("=1", "=1"),
        ("~0.1.2", "~0.1.2"),
        (">1, <=2", ">1, <=2"),
    ] {
        let range = VersionRange::parse(text).unwrap();
        assert_eq!(range.to_string(), shown, "{text}");
        assert_eq!(
            VersionRange::parse(shown),
            Ok(range),
            "{shown} parses to the same range"
        );
    }
    assert_eq!(VersionRange::any().to_string(), "*");
}

/// Ranges that don't parse, each with the error it gives.
const MALFORMED: &[(&str, &str)] = &[
    ("", "a range has at least one comparator, or is `*`"),
    ("  ", "a range has at least one comparator, or is `*`"),
    (">=", "a version starts with a number without leading zeros"),
    (
        "^v1",
        "a version starts with a number without leading zeros",
    ),
    (
        "1.0, *",
        "a version starts with a number without leading zeros",
    ),
    (
        "* , 1.0",
        "a version starts with a number without leading zeros",
    ),
    ("01", "a version starts with a number without leading zeros"),
    (
        "1.01",
        "each part of a version is a number without leading zeros, or a `*`",
    ),
    (
        "1.",
        "each part of a version is a number without leading zeros, or a `*`",
    ),
    (
        "1.x",
        "each part of a version is a number without leading zeros, or a `*`",
    ),
    ("^1.*", "a version with a `*` takes no operator"),
    (">=1.2.*", "a version with a `*` takes no operator"),
    ("1.0,", "a comma must have a comparator after it"),
    ("1.0, ", "a comma must have a comparator after it"),
    (
        ">=1.0 <2.0",
        "comparators are separated by commas, and `*` stands alone",
    ),
    (
        "1.2.3.4",
        "comparators are separated by commas, and `*` stands alone",
    ),
    (
        "1.*.3",
        "comparators are separated by commas, and `*` stands alone",
    ),
    (
        "1.2.3-beta",
        "comparators are separated by commas, and `*` stands alone",
    ),
    (
        "99999999999999999999",
        "a version starts with a number without leading zeros",
    ),
];

#[test]
fn a_malformed_range_says_why() {
    for &(text, error) in MALFORMED {
        assert_eq!(VersionRange::parse(text), Err(error), "{text:?}");
        assert_eq!(
            check_range(text),
            Err(error),
            "{text:?}: the const check agrees"
        );
    }
}

#[test]
fn the_const_check_runs_at_compile_time() {
    const CHECKED: Result<(), &str> = check_range(">=1.2, <2");
    const PARSED: Option<Version> = Version::parse("1.2.3");
    assert_eq!(CHECKED, Ok(()));
    assert_eq!(PARSED, Some(Version::new(1, 2, 3)));
}
