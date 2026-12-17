#![expect(clippy::float_cmp, reason = "the values compared are exact in f64")]

use alloc::vec;

use achart_draw::DashPattern;

use super::{Bounds, Dashes, Dots, Run, visible, wrap};

fn dashes(lengths: &[f32], width: f64) -> Option<Dashes> {
    Dashes::new(DashPattern::new(lengths).unwrap(), width)
}

const SURFACE: Bounds = Bounds {
    left: 0.0,
    top: 0.0,
    right: 100.0,
    bottom: 100.0,
};

fn run(from: (f64, f64), to: (f64, f64)) -> Run {
    Run::new(from, to).unwrap()
}

#[test]
fn a_pattern_scales_by_the_width() {
    let four_three = dashes(&[4.0, 3.0], 2.0).unwrap();
    assert_eq!(four_three.lengths, [8.0, 6.0], "lengths");
    assert_eq!(four_three.period, 14.0, "period");
    assert_eq!(four_three.dots, None, "no dots");
}

#[test]
fn solid_and_too_fine_patterns_draw_solid() {
    assert_eq!(dashes(&[], 1.0), None, "solid");
    assert_eq!(dashes(&[1.0, 2.0], 0.5), None, "a 1.5 pixel repeat");
    assert!(dashes(&[1.0, 3.0], 0.5).is_some(), "a 2 pixel repeat");
    assert_eq!(
        dashes(&[1.0, 3.0], f64::NAN),
        None,
        "a width that isn't a number"
    );
    assert_eq!(
        dashes(&[1.0, 3.0], f64::INFINITY),
        None,
        "an infinite width"
    );
}

#[test]
fn dots_get_a_pattern_of_their_own() {
    let cases = [
        (
            vec![6.0, 2.0, 0.0, 2.0],
            Dots {
                lengths: vec![0.0, 10.0],
                start: 8.0,
            },
            "dash and dot",
        ),
        (
            vec![0.0, 2.0],
            Dots {
                lengths: vec![0.0, 2.0],
                start: 0.0,
            },
            "dots only",
        ),
        (
            vec![0.0, 2.0, 3.0, 1.0, 0.0, 4.0],
            Dots {
                lengths: vec![0.0, 6.0, 0.0, 4.0],
                start: 0.0,
            },
            "two dots and a dash",
        ),
    ];
    for (lengths, dots, case) in cases {
        let dashes = dashes(&lengths, 1.0).unwrap();
        assert_eq!(dashes.dots, Some(dots), "{case}");
    }
}

#[test]
fn a_cut_starts_at_a_whole_repeat() {
    let four_three = dashes(&[4.0, 3.0], 2.0).unwrap();
    let cases = [
        (0.0, (0.0, 30.0), (0.0, 30.0), "from the start"),
        (0.0, (30.0, 50.0), (28.0, 50.0), "the repeat 30 lies in"),
        (
            10.0,
            (30.0, 50.0),
            (18.0, 50.0),
            "10 pixels into the pattern",
        ),
        (-4.0, (8.0, 20.0), (4.0, 20.0), "a phase below 0"),
        (
            0.0,
            (0.0, 1.0e9),
            (0.0, 65_536.0 * 14.0),
            "at most 65,536 repeats",
        ),
    ];
    for (phase, near, cut, case) in cases {
        assert_eq!(four_three.cut(phase, near), cut, "{case}");
    }
}

#[test]
fn a_run_ends_exactly_at_its_end() {
    let slanted = run((0.1, 0.2), (3.7, 9.3));
    assert_eq!(slanted.at(slanted.length), (3.7, 9.3), "at its length");
    assert_eq!(slanted.at(slanted.length + 1.0), (3.7, 9.3), "past it");
    assert_eq!(slanted.at(0.0), (0.1, 0.2), "at its start");
    let three_four = run((1.0, 1.0), (4.0, 5.0));
    assert_eq!(three_four.at(2.5), (2.5, 3.0), "halfway along a slant");
    let across = run((0.0, 5.0), (10.0, 5.0));
    assert_eq!(across.at(4.0), (4.0, 5.0), "along it");
}

#[test]
fn a_run_needs_a_length() {
    assert_eq!(Run::new((1.0, 1.0), (1.0, 1.0)), None, "none");
    assert_eq!(
        Run::new((-f64::MAX, 0.0), (f64::MAX, 0.0)),
        None,
        "too long"
    );
    assert!(Run::new((0.0, 0.0), (0.0, 1.0)).is_some(), "a pixel");
}

#[test]
fn the_visible_part_is_inside_the_clip_or_the_margin() {
    let cases = [
        (
            run((-50.0, 10.0), (150.0, 10.0)),
            Some((48.0, 152.0)),
            "across",
        ),
        (
            run((150.0, 10.0), (-50.0, 10.0)),
            Some((48.0, 152.0)),
            "back",
        ),
        (
            run((10.0, -50.0), (10.0, 150.0)),
            Some((48.0, 152.0)),
            "down",
        ),
        (run((10.0, 10.0), (20.0, 10.0)), Some((0.0, 10.0)), "inside"),
        (
            run((0.0, -1.0), (20.0, -1.0)),
            Some((0.0, 20.0)),
            "in the margin",
        ),
        (run((0.0, -3.0), (20.0, -3.0)), None, "past the margin"),
        (run((-10.0, 6.0), (6.0, -10.0)), None, "touching a corner"),
    ];
    for (run, part, case) in cases {
        assert_eq!(visible(&run, (0.0, 0.0), SURFACE, 2.0), part, "{case}");
    }
}

#[test]
fn the_visible_part_is_measured_where_the_run_lands() {
    let moved = run((-1000.0, -950.0), (-960.0, -950.0));
    assert_eq!(
        visible(&moved, (1000.0, 1000.0), SURFACE, 2.0),
        Some((0.0, 40.0)),
        "on the surface once moved"
    );
    assert_eq!(visible(&moved, (0.0, 0.0), SURFACE, 2.0), None, "off it");
    let empty = Bounds {
        right: 0.0,
        ..SURFACE
    };
    // The run crosses the clip's edges widened by the margin, so only the clip's own edges
    // keep it out.
    let inside = run((-5.0, 10.0), (5.0, 10.0));
    assert_eq!(
        visible(&inside, (0.0, 0.0), empty, 2.0),
        None,
        "a clip with no width"
    );
    let flat = Bounds {
        bottom: 0.0,
        ..SURFACE
    };
    assert_eq!(
        visible(&inside, (0.0, 0.0), flat, 20.0),
        None,
        "a clip with no height"
    );
}

#[test]
fn bounds_intersect() {
    let right = Bounds {
        left: 50.0,
        top: -10.0,
        right: 150.0,
        bottom: 60.0,
    };
    assert_eq!(
        SURFACE.intersect(right),
        Bounds {
            left: 50.0,
            top: 0.0,
            right: 100.0,
            bottom: 60.0
        }
    );
}

#[test]
fn wrapping_stays_within_one_repeat() {
    let cases = [
        (0.0, 0.0),
        (5.5, 5.5),
        (14.0, 0.0),
        (15.0, 1.0),
        (-1.0, 13.0),
        (-28.0, 0.0),
        (1.0e8, 2.0),
    ];
    for (value, wrapped) in cases {
        assert_eq!(wrap(value, 14.0), wrapped, "{value}");
    }
    assert_eq!(
        wrap(1.5 * f64::MIN_POSITIVE, f64::MIN_POSITIVE),
        0.5 * f64::MIN_POSITIVE,
        "smallest normal period"
    );
    for (value, period, case) in [
        (f64::INFINITY, 14.0, "infinite value"),
        (f64::NEG_INFINITY, 14.0, "neg infinite value"),
        (f64::NAN, 14.0, "nan value"),
        (1.0, 0.0, "zero period"),
        (1.0, -14.0, "negative period"),
        (1.0, f64::INFINITY, "infinite period"),
        (1.0, f64::from_bits(1), "subnormal period"),
    ] {
        assert!(wrap(value, period).is_nan(), "{case}");
    }
}
