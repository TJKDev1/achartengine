use super::{
    MAX_SEARCHED_CHROMA, Oklab, Oklch, byte_from_linear, cbrt, fits, largest_fitting_chroma,
    pow_unit, rem_deg360_pos, sin_cos_deg,
};
use crate::Color;

/// Checks that `measured` lies within `tolerance` of `expected`.
fn assert_near(measured: f64, expected: f64, tolerance: f64, case: &str) {
    assert!(
        (measured - expected).abs() <= tolerance,
        "{case}: {measured}, expected {expected}"
    );
}

#[test]
fn colours_match_the_css_reference_values() {
    // OKLCH of CSS's named colours, as browsers and oklch.com give them.
    let cases = [
        (Color::rgb(255, 0, 0), 0.627_96, 0.257_68, 29.234, "red"),
        (Color::rgb(0, 255, 0), 0.866_44, 0.294_83, 142.495, "lime"),
        (Color::rgb(0, 0, 255), 0.452_01, 0.313_21, 264.052, "blue"),
        (
            Color::rgb(255, 255, 0),
            0.967_98,
            0.211_01,
            109.769,
            "yellow",
        ),
        (Color::rgb(0, 255, 255), 0.905_40, 0.154_55, 194.769, "cyan"),
        (
            Color::rgb(255, 0, 255),
            0.701_67,
            0.322_49,
            328.363,
            "magenta",
        ),
        (Color::rgb(128, 0, 0), 0.376_69, 0.154_58, 29.234, "maroon"),
    ];
    for (color, lightness, chroma, hue, case) in cases {
        let oklch = color.to_oklch();
        assert_near(oklch.lightness, lightness, 1e-4, case);
        assert_near(oklch.chroma, chroma, 1e-4, case);
        assert_near(oklch.hue, hue, 0.01, case);
        assert_near(oklch.alpha, 1.0, 0.0, case);
    }
}

#[test]
fn greys_have_no_chroma_and_hue_0() {
    for level in 0..=255 {
        let oklch = Color::rgb(level, level, level).to_oklch();
        let case = alloc::format!("grey {level}");
        assert_near(oklch.chroma, 0.0, 0.0, &case);
        assert_near(oklch.hue, 0.0, 0.0, &case);
    }
    let lightness = |level| Color::rgb(level, level, level).to_oklch().lightness;
    assert_near(lightness(0), 0.0, 0.0, "black");
    assert_near(lightness(128), 0.599_87, 1e-4, "gray");
    assert_near(lightness(255), 1.0, 1e-12, "white");
}

#[test]
fn chroma_below_a_millionth_is_a_grey() {
    let at = |a| {
        Oklab {
            lightness: 0.5,
            a,
            b: 0.0,
            alpha: 1.0,
        }
        .to_oklch()
    };
    assert_near(at(1e-6).chroma, 1e-6, 0.0, "a millionth stays");
    assert_near(at(-1e-6).hue, 180.0, 0.0, "with its hue");
    assert_near(at(0.9e-6).chroma, 0.0, 0.0, "less is a grey");
    assert_near(at(-0.9e-6).hue, 0.0, 0.0, "with hue 0");
    // The least colourful colour that isn't a grey.
    let near_white = Color::rgb(254, 255, 255).to_oklch();
    assert!(near_white.chroma > 1e-3, "#feffff: {}", near_white.chroma);
}

#[test]
fn oklab_leans_toward_the_named_hues() {
    let lean = |color: Color| {
        let lab = color.to_oklab();
        (lab.a.signum(), lab.b.signum())
    };
    assert_eq!(lean(Color::rgb(255, 0, 0)), (1.0, 1.0), "red");
    assert_eq!(lean(Color::rgb(0, 255, 0)), (-1.0, 1.0), "green");
    assert_eq!(lean(Color::rgb(0, 0, 255)), (-1.0, -1.0), "blue");
    assert_eq!(lean(Color::rgb(255, 0, 255)), (1.0, -1.0), "magenta");
}

#[test]
fn every_colour_survives_a_round_trip() {
    // Every fifth level of each channel, which includes 0 and 255, covers both pieces of the
    // sRGB curve and every edge of the cube in under a second.
    let levels = || (0..=255).step_by(5);
    for r in levels() {
        for g in levels() {
            for b in levels() {
                let color = Color::rgb(r, g, b);
                assert_eq!(Color::from_oklch(color.to_oklch()), color, "OKLCH");
                assert_eq!(Color::from_oklab(color.to_oklab()), color, "OKLab");
            }
        }
    }
    for level in 0..=255 {
        let grey = Color::rgb(level, level, level);
        assert_eq!(Color::from_oklch(grey.to_oklch()), grey, "grey {level}");
        let see_through = Color { a: level, ..grey };
        assert_eq!(
            Color::from_oklch(see_through.to_oklch()),
            see_through,
            "opacity {level}"
        );
    }
}

#[test]
fn oklch_and_oklab_convert_both_ways() {
    let cases = [
        (0.5, 0.1, 0.0, "hue 0"),
        (0.7, 0.2, 90.0, "hue 90"),
        (0.3, 0.05, 200.0, "hue 200"),
        (0.6, 0.15, 300.0, "hue 300"),
    ];
    for (lightness, chroma, hue, case) in cases {
        let oklch = Oklch {
            lightness,
            chroma,
            hue,
            alpha: 0.25,
        };
        let back = oklch.to_oklab().to_oklch();
        assert_near(back.lightness, lightness, 1e-12, case);
        assert_near(back.chroma, chroma, 1e-12, case);
        assert_near(back.hue, hue, 1e-9, case);
        assert_near(back.alpha, 0.25, 0.0, case);
    }
    let lab = Oklch {
        lightness: 0.5,
        chroma: 0.2,
        hue: 90.0,
        alpha: 1.0,
    }
    .to_oklab();
    assert_near(lab.a, 0.0, 1e-12, "hue 90 has no a");
    assert_near(lab.b, 0.2, 1e-12, "hue 90 is all b");
}

#[test]
fn colours_outside_srgb_lose_chroma_only() {
    let cases = [
        (0.7, 0.4, 150.0, "a green beyond sRGB"),
        (0.5, 1.0, 30.0, "a red far beyond sRGB"),
        (0.9, 0.3, 250.0, "a light blue"),
    ];
    for (lightness, chroma, hue, case) in cases {
        let wanted = Oklch {
            lightness,
            chroma,
            hue,
            alpha: 1.0,
        };
        let shown = Color::from_oklch(wanted).to_oklch();
        // Rounding to bytes moves lightness by up to about 0.002 and hue by about a degree.
        assert_near(shown.lightness, lightness, 0.003, case);
        assert_near(shown.hue, hue, 1.5, case);
        assert!(shown.chroma < chroma, "{case}: chroma {}", shown.chroma);

        let linear_at = |chroma| Oklch { chroma, ..wanted }.to_oklab().to_linear_srgb();
        let start = chroma.min(MAX_SEARCHED_CHROMA);
        let found = largest_fitting_chroma(start, |c| fits(linear_at(c)));
        let step = start / f64::from(1 << 20);
        assert!(fits(linear_at(found)), "{case}: the chroma found fits");
        assert!(
            !fits(linear_at(found + step)),
            "{case}: one step more doesn't"
        );
    }
}

#[test]
fn gamut_mapping_gives_the_same_colour_everywhere() {
    // A change to these bytes changes every theme with an OKLCH colour outside sRGB.
    let cases = [
        (0.7, 0.4, 150.0, Color::rgb(0, 190, 88), "green"),
        (0.5, 1.0, 30.0, Color::rgb(187, 12, 0), "red"),
        (0.9, 0.3, 250.0, Color::rgb(198, 225, 255), "light blue"),
    ];
    for (lightness, chroma, hue, color, case) in cases {
        let wanted = Oklch {
            lightness,
            chroma,
            hue,
            alpha: 1.0,
        };
        assert_eq!(Color::from_oklch(wanted), color, "{case}");
    }
}

#[test]
fn the_search_halves_its_step_twenty_times() {
    let found = largest_fitting_chroma(1.0, |chroma| chroma <= 0.3);
    assert!(found <= 0.3, "fits: {found}");
    assert!(0.3 - found < 1.0 / f64::from(1 << 20), "close: {found}");
    assert!(
        0.3 - found > 1.0 / f64::from(1 << 21),
        "no more than 20 steps: {found}"
    );
    assert_near(
        largest_fitting_chroma(1.0, |_| false),
        0.0,
        0.0,
        "nothing fits",
    );
}

#[test]
fn values_out_of_range_give_the_nearest_colour() {
    let at = |lightness, chroma, alpha| {
        Color::from_oklch(Oklch {
            lightness,
            chroma,
            hue: 30.0,
            alpha,
        })
    };
    let white = Color::rgb(255, 255, 255);
    let black = Color::rgb(0, 0, 0);
    assert_eq!(at(1.5, 0.1, 1.0), white, "lightness above 1");
    assert_eq!(at(-0.5, 0.1, 1.0), black, "lightness below 0");
    assert_eq!(at(0.6, -0.1, 1.0), at(0.6, 0.0, 1.0), "negative chroma");
    assert_eq!(at(1.0, 0.0, 2.0).a, 255, "opacity above 1");
    assert_eq!(at(1.0, 0.0, -1.0).a, 0, "opacity below 0");
    assert_eq!(at(1.0, 0.0, 0.5).a, 128, "half opacity rounds up");
    assert_eq!(
        Color::from_oklab(Oklab {
            lightness: 0.5,
            a: 0.0,
            b: 0.0,
            alpha: 1.0,
        }),
        Color::rgb(99, 99, 99),
        "OKLab grey"
    );
}

#[test]
fn a_huge_chroma_gives_the_most_colourful_colour() {
    let at = |chroma| {
        Color::from_oklch(Oklch {
            lightness: 0.5,
            chroma,
            hue: 30.0,
            alpha: 1.0,
        })
    };
    let most = at(1.0);
    for chroma in [1e5, 1e6, f64::INFINITY] {
        assert_eq!(at(chroma), most, "chroma {chroma}");
    }
}

#[test]
#[expect(
    clippy::float_cmp,
    reason = "each part is exactly 0 or passes through unchanged"
)]
fn parts_that_are_not_numbers_count_as_0() {
    let at = |lightness, chroma, hue| {
        Color::from_oklch(Oklch {
            lightness,
            chroma,
            hue,
            alpha: 1.0,
        })
    };
    let grey = at(0.6, 0.0, 0.0);
    assert_eq!(at(0.6, 0.0, f64::NAN), grey, "a grey with a NaN hue");
    assert_eq!(at(0.6, 0.1, f64::NAN), at(0.6, 0.1, 0.0), "a NaN hue");
    assert_eq!(
        at(0.6, 0.1, f64::INFINITY),
        at(0.6, 0.1, 0.0),
        "an infinite hue"
    );
    assert_eq!(at(0.6, f64::NAN, 30.0), grey, "a NaN chroma");
    assert_eq!(
        at(f64::NAN, 0.1, 30.0),
        at(0.0, 0.1, 30.0),
        "a NaN lightness"
    );
    assert_eq!(
        at(f64::NAN, 0.0, 0.0),
        Color::rgb(0, 0, 0),
        "which is black"
    );
    let lab = |lightness, chroma, hue| {
        let lab = Oklch {
            lightness,
            chroma,
            hue,
            alpha: 1.0,
        }
        .to_oklab();
        [lab.lightness, lab.a, lab.b]
    };
    assert_eq!(lab(0.6, 0.0, f64::NAN), [0.6, 0.0, 0.0], "OKLab: a NaN hue");
    assert_eq!(
        lab(0.6, f64::NAN, 30.0),
        [0.6, 0.0, 0.0],
        "OKLab: a NaN chroma"
    );
    assert_eq!(lab(f64::NAN, 0.0, 0.0), [0.0; 3], "OKLab: a NaN lightness");
}

#[test]
fn in_srgb_is_from_oklch_before_rounding() {
    let colors = [
        (0.7, 0.4, 150.0, 1.0, "outside sRGB"),
        (0.62, 0.1, 200.0, 0.3, "inside, see-through"),
        (1.5, 0.2, 30.0, 1.0, "past white"),
        (-0.5, 0.2, 30.0, 1.0, "past black"),
        (0.5, 0.0, 0.0, 2.0, "more than opaque"),
        (f64::NAN, 0.1, 90.0, -1.0, "no lightness, less than clear"),
    ];
    for (lightness, chroma, hue, alpha, case) in colors {
        let color = Oklch {
            lightness,
            chroma,
            hue,
            alpha,
        };
        let lab = color.in_srgb();
        assert_eq!(Color::from_oklab(lab), Color::from_oklch(color), "{case}");
        assert!((0.0..=1.0).contains(&lab.lightness), "{case}: {lab:?}");
        assert!((0.0..=1.0).contains(&lab.alpha), "{case}: {lab:?}");
        assert!(fits(lab.to_linear_srgb()), "{case}: {lab:?}");
    }
    let see_through = Oklch {
        lightness: 0.6,
        chroma: 0.1,
        hue: 200.0,
        alpha: 0.3,
    };
    assert_near(
        see_through.in_srgb().alpha,
        0.3,
        0.0,
        "opacity isn't rounded",
    );
    let kept = see_through.in_srgb().to_oklch();
    assert_near(
        kept.chroma,
        0.1,
        1e-12,
        "a colour inside sRGB keeps its chroma",
    );
}

#[test]
fn oklab_to_oklch_normalizes_negative_zero_and_tiny_negative_hue() {
    let neg_zero = Oklab {
        lightness: 0.5,
        a: 0.1,
        b: -0.0,
        alpha: 1.0,
    }
    .to_oklch();
    assert_eq!(neg_zero.hue.to_bits(), 0, "negative zero becomes +0");

    let tiny_neg = Oklab {
        lightness: 0.5,
        a: 0.1,
        b: -1e-25,
        alpha: 1.0,
    }
    .to_oklch();
    assert_eq!(
        tiny_neg.hue.to_bits(),
        0,
        "underflowing negative angle wraps to 0"
    );
}

#[test]
fn byte_from_linear_guards_nan_and_out_of_range() {
    assert_eq!(byte_from_linear(f64::NAN), 0, "nan");
    assert_eq!(byte_from_linear(-0.5), 0, "below zero");
    assert_eq!(byte_from_linear(2.0), 255, "above one");
}

#[test]
fn sin_cos_deg_matches_libm_and_handles_huge_hues() {
    let (s0, c0) = sin_cos_deg(0.0);
    assert_eq!(s0.to_bits(), 0, "sin(0) is +0");
    assert_near(c0, 1.0, 1e-15, "cos(0)");

    assert_eq!(rem_deg360_pos(360.0).to_bits(), 0, "360 mod 360 is 0");
    assert_near(rem_deg360_pos(720.5), 0.5, 0.0, "720.5 mod 360");

    for &deg in &[
        -765.0, -405.0, -360.0, -315.0, -135.0, -45.0, -44.5, 44.5, 45.0, 90.0, 134.5, 180.0,
        224.5, 270.0, 314.5, 360.0, 404.5, 765.0,
    ] {
        let (got_s, got_c) = sin_cos_deg(deg);
        let rad = deg * (core::f64::consts::PI / 180.0);
        let (ref_s, ref_c) = libm::sincos(rad);
        assert_near(got_s, ref_s, 1e-14, &alloc::format!("sin({deg})"));
        assert_near(got_c, ref_c, 1e-14, &alloc::format!("cos({deg})"));
    }

    // Large finite hues reduce cleanly in [0, 360) without NaN or catastrophic cancellation.
    for &huge in &[9.999_999_999_999_996e29, 1e30, f64::MAX, -f64::MAX] {
        let wrapped = rem_deg360_pos(huge);
        assert!(
            wrapped.is_finite() && (0.0..360.0).contains(&wrapped),
            "wrapped({huge}) = {wrapped}"
        );
        let (s, c) = sin_cos_deg(huge);
        assert!(s.is_finite() && c.is_finite(), "sin_cos({huge}) finite");
        assert_near(s * s + c * c, 1.0, 1e-14, &alloc::format!("unit({huge})"));

        let lab = Oklch {
            lightness: 0.6,
            chroma: 0.15,
            hue: huge,
            alpha: 1.0,
        }
        .to_oklab();
        assert!(
            lab.a.is_finite() && lab.b.is_finite(),
            "oklab finite for {huge}"
        );
    }

    // Exact mod-360 value for 2^56 (64-bit integer multiple of 8): 2^56 % 360 == 256.
    assert_near(
        rem_deg360_pos(libm::ldexp(1.0, 56)),
        256.0,
        0.0,
        "2^56 mod 360",
    );
}

#[test]
fn cbrt_matches_libm_across_signs_subnormals_and_extremes() {
    assert_eq!(cbrt(0.0).to_bits(), 0.0_f64.to_bits(), "+0");
    assert_eq!(cbrt(-0.0).to_bits(), (-0.0_f64).to_bits(), "-0");
    assert!(cbrt(f64::NAN).is_nan(), "nan");
    assert_eq!(
        cbrt(f64::INFINITY).to_bits(),
        f64::INFINITY.to_bits(),
        "+inf"
    );
    assert_eq!(
        cbrt(f64::NEG_INFINITY).to_bits(),
        f64::NEG_INFINITY.to_bits(),
        "-inf"
    );

    for &value in &[
        f64::from_bits(1),
        -f64::from_bits(1),
        f64::MIN_POSITIVE * 0.5,
        f64::MIN_POSITIVE,
        -8.0,
        -27.0,
        0.125,
        1.0,
        2.0,
        4.0,
        7.5,
        27.0,
        1e200,
        f64::MAX,
        -f64::MAX,
    ] {
        let got = cbrt(value);
        let expected = libm::cbrt(value);
        assert!(got.is_finite(), "cbrt({value}) finite");
        assert_eq!(
            got.is_sign_negative(),
            expected.is_sign_negative(),
            "sign of cbrt({value})"
        );
        let tol = expected.abs() * 1e-14;
        assert_near(got, expected, tol, &alloc::format!("cbrt({value})"));
    }
}

#[test]
fn pow_unit_matches_libm_to_full_precision() {
    for &base in &[
        0.003_130_9,
        0.040_46,
        0.1,
        0.25,
        0.374_9,
        0.5,
        0.625,
        0.749_9,
        0.75,
        0.875,
        0.999_9,
        1.0,
    ] {
        for &exp in &[1.0 / 2.4, 2.4] {
            let got = pow_unit(base, exp);
            let expected = libm::pow(base, exp);
            assert_near(
                got,
                expected,
                expected * 1e-14 + 1e-15,
                &alloc::format!("{base}^{exp}"),
            );
        }
    }
}

#[test]
fn atan2_rad_matches_libm_across_all_octants() {
    for &x in &[-1.0, -0.5, -0.1, 0.0, 0.1, 0.5, 1.0] {
        for &y in &[-1.0, -0.5, -0.1, 0.0, 0.1, 0.5, 1.0] {
            if x == 0.0 && y == 0.0 {
                continue;
            }
            let got = super::atan2_rad(y, x);
            let expected = libm::atan2(y, x);
            assert_near(got, expected, 1e-15, &alloc::format!("atan2({y}, {x})"));
        }
    }
}
