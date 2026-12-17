//! OKLCH and OKLab, the engine's colour space (ADR 0060).
//!
//! OKLab describes a colour by its lightness and two axes, green to red and blue to yellow,
//! scaled so that equal distances look about equally different. OKLCH is the same space with the
//! two axes written as a chroma, how colourful the colour is, and a hue angle. Mixing, the app's
//! hue checks and its colour picker all convert through here, so they agree on what a colour's
//! lightness and hue are.
//!
//! The conversions are Björn Ottosson's, with the matrices CSS Color 4 computes to 16 digits.
//! White's lightness then lies within 1e-15 of 1, and every grey's chroma below 1e-15, where
//! Ottosson's published 10-digit matrices miss by up to 4e-8. They run in `f64` with deterministic
//! pure-Rust IEEE-754 arithmetic and `libm`, so every platform gets the same bits.

use core::f64::consts::{LN_2, PI, SQRT_2};

use crate::Color;

/// A colour in OKLCH: lightness, chroma and hue.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Oklch {
    /// From 0 (black) to 1 (white).
    pub lightness: f64,
    /// How colourful the colour is, 0 for a grey. sRGB's most colourful blue reaches 0.31.
    pub chroma: f64,
    /// The hue angle in degrees, from 0 to 360: red is about 29, yellow 110, green 142 and blue
    /// 264.
    pub hue: f64,
    /// Opacity, from 0 (invisible) to 1 (opaque).
    pub alpha: f64,
}

/// A colour in OKLab: lightness, and how far the colour leans toward red or green and toward
/// yellow or blue.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Oklab {
    /// From 0 (black) to 1 (white).
    pub lightness: f64,
    /// Toward red when positive, toward green when negative.
    pub a: f64,
    /// Toward yellow when positive, toward blue when negative.
    pub b: f64,
    /// Opacity, from 0 (invisible) to 1 (opaque).
    pub alpha: f64,
}

impl Color {
    /// This colour in OKLCH.
    #[must_use]
    pub fn to_oklch(self) -> Oklch {
        self.to_oklab().to_oklch()
    }

    /// This colour in OKLab.
    #[must_use]
    pub fn to_oklab(self) -> Oklab {
        let linear = [
            linear_from_byte(self.r),
            linear_from_byte(self.g),
            linear_from_byte(self.b),
        ];
        let [cone_l, cone_m, cone_s] = multiply(&LINEAR_SRGB_TO_LMS, linear);
        let cone = [cbrt(cone_l), cbrt(cone_m), cbrt(cone_s)];
        let [lightness, a, b] = multiply(&LMS_TO_OKLAB, cone);
        Oklab {
            lightness,
            a,
            b,
            alpha: f64::from(self.a) / 255.0,
        }
    }

    /// The sRGB colour for `color`.
    ///
    /// A colour outside sRGB keeps its lightness and hue and loses chroma until it fits. The
    /// search starts from a chroma of 0.5, above sRGB's largest of about 0.32, and halves its
    /// step 20 times, so the chroma it finds lies below the edge of sRGB by less than
    /// 0.5 / 2^20, about 5e-7, and every platform finds the same colour.
    ///
    /// A lightness above 1 gives white and one below 0 black, and a negative chroma counts as 0.
    /// A NaN lightness or chroma counts as 0, as does a hue that isn't finite
    /// ([`Oklch::to_oklab`]), so a NaN lightness gives black and a NaN chroma a grey.
    #[must_use]
    pub fn from_oklch(color: Oklch) -> Self {
        let chroma = srgb_chroma(color);
        let [lr, lg, lb] = Oklch { chroma, ..color }.to_oklab().to_linear_srgb();
        Self {
            r: byte_from_linear(lr),
            g: byte_from_linear(lg),
            b: byte_from_linear(lb),
            a: byte_from_fraction(color.alpha),
        }
    }

    /// The sRGB colour for `color`, brought into sRGB as [`Color::from_oklch`] does.
    #[must_use]
    pub fn from_oklab(color: Oklab) -> Self {
        Self::from_oklch(color.to_oklch())
    }
}

impl Oklch {
    /// This colour brought into sRGB as [`Color::from_oklch`] brings it, but kept in OKLab
    /// without rounding to bytes, so that a colour computed from it is rounded once, at the end.
    ///
    /// Lightness and opacity are clamped to 0 to 1, and a NaN lightness counts as 0.
    #[must_use]
    pub fn in_srgb(self) -> Oklab {
        let lightness = if self.lightness.is_nan() {
            0.0
        } else {
            self.lightness.clamp(0.0, 1.0)
        };
        let color = Self { lightness, ..self };
        Self {
            chroma: srgb_chroma(color),
            alpha: self.alpha.clamp(0.0, 1.0),
            ..color
        }
        .to_oklab()
    }

    /// The same colour in OKLab.
    ///
    /// A NaN lightness or chroma counts as 0, as does a hue that isn't finite, so no NaN reaches
    /// the result and a grey with a NaN hue stays a grey.
    #[must_use]
    pub fn to_oklab(self) -> Oklab {
        let zero_if_nan = |part: f64| if part.is_nan() { 0.0 } else { part };
        let chroma = zero_if_nan(self.chroma);
        let hue = if self.hue.is_finite() { self.hue } else { 0.0 };
        let (sin_h, cos_h) = sin_cos_deg(hue);
        Oklab {
            lightness: zero_if_nan(self.lightness),
            a: chroma * cos_h,
            b: chroma * sin_h,
            alpha: self.alpha,
        }
    }
}

impl Oklab {
    /// The same colour in OKLCH, with the hue from 0 up to 360.
    ///
    /// A chroma below 1e-6 becomes 0 with a hue of 0, so every grey reads as a grey. A grey's
    /// chroma from rounding is at most about 1e-15, and the least colourful colour that isn't
    /// a grey, `#feffff`, has a chroma of about 1e-3.
    #[must_use]
    pub fn to_oklch(self) -> Oklch {
        let chroma = libm::hypot(self.a, self.b);
        if chroma < GREY_CHROMA {
            return Oklch {
                lightness: self.lightness,
                chroma: 0.0,
                hue: 0.0,
                alpha: self.alpha,
            };
        }
        let degrees = libm::atan2(self.b, self.a) * 180.0 / PI;
        let hue = if degrees < 0.0 {
            let shifted = degrees + 360.0;
            if shifted >= 360.0 { 0.0 } else { shifted }
        } else if degrees == 0.0 {
            0.0
        } else {
            degrees
        };
        Oklch {
            lightness: self.lightness,
            chroma,
            hue,
            alpha: self.alpha,
        }
    }

    /// The red, green and blue light of this colour, from 0 to 1 inside sRGB.
    fn to_linear_srgb(self) -> [f64; 3] {
        let [l, m, s] = multiply(&OKLAB_TO_LMS, [self.lightness, self.a, self.b]);
        multiply(&LMS_TO_LINEAR_SRGB, [l * l * l, m * m * m, s * s * s])
    }
}

/// The chroma `color` keeps in sRGB: its own if it fits, or else the largest that fits, found by
/// halving the step 20 times.
fn srgb_chroma(color: Oklch) -> f64 {
    let linear_at = |chroma| Oklch { chroma, ..color }.to_oklab().to_linear_srgb();
    // `max` returns 0 for a NaN chroma.
    let chroma = color.chroma.max(0.0);
    if fits(linear_at(chroma)) {
        return chroma;
    }
    largest_fitting_chroma(chroma.min(MAX_SEARCHED_CHROMA), |c| fits(linear_at(c)))
}

/// Below this chroma, [`Oklab::to_oklch`] calls a colour a grey.
const GREY_CHROMA: f64 = 1e-6;

/// Where the search for a chroma that fits sRGB starts, above sRGB's largest of about 0.32. A
/// larger start, such as an infinite chroma, would spend the 20 halvings far outside sRGB.
const MAX_SEARCHED_CHROMA: f64 = 0.5;

/// Linear sRGB to the cone responses OKLab starts from, before their cube roots.
const LINEAR_SRGB_TO_LMS: [[f64; 3]; 3] = [
    [
        0.412_221_469_470_762_9,
        0.536_332_537_261_734_9,
        0.051_445_993_267_502_2,
    ],
    [
        0.211_903_495_817_825_1,
        0.680_699_550_645_234_4,
        0.107_396_953_536_940_5,
    ],
    [
        0.088_302_459_190_056_4,
        0.281_718_839_136_121_5,
        0.629_978_701_673_822_2,
    ],
];

/// The cube roots of the cone responses to OKLab.
const LMS_TO_OKLAB: [[f64; 3]; 3] = [
    [
        0.210_454_268_309_314,
        0.793_617_774_702_305_4,
        -0.004_072_043_011_619_3,
    ],
    [
        1.977_998_532_431_168_4,
        -2.428_592_242_048_58,
        0.450_593_709_617_411,
    ],
    [
        0.025_904_042_465_547_8,
        0.782_771_712_457_529_6,
        -0.808_675_754_923_077_4,
    ],
];

/// OKLab to the cube roots of the cone responses.
const OKLAB_TO_LMS: [[f64; 3]; 3] = [
    [1.0, 0.396_337_777_376_174_9, 0.215_803_757_309_913_6],
    [1.0, -0.105_561_345_815_658_6, -0.063_854_172_825_813_3],
    [1.0, -0.089_484_177_529_811_9, -1.291_485_548_019_409_2],
];

/// The cone responses to linear sRGB.
const LMS_TO_LINEAR_SRGB: [[f64; 3]; 3] = [
    [
        4.076_741_636_075_958,
        -3.307_711_539_258_063,
        0.230_969_903_182_104_3,
    ],
    [
        -1.268_437_973_285_031_5,
        2.609_757_349_287_688,
        -0.341_319_376_002_657,
    ],
    [
        -0.004_196_076_138_675_6,
        -0.703_418_617_935_936_2,
        1.707_614_694_074_611_7,
    ],
];

/// `matrix` times the column `vector`.
fn multiply(matrix: &[[f64; 3]; 3], vector: [f64; 3]) -> [f64; 3] {
    let [x, y, z] = vector;
    let [r0, r1, r2] = *matrix;
    [
        r0[0] * x + r0[1] * y + r0[2] * z,
        r1[0] * x + r1[1] * y + r1[2] * z,
        r2[0] * x + r2[1] * y + r2[2] * z,
    ]
}

/// Whether linear red, green and blue light all lie in sRGB, give or take [`ROUNDING`].
fn fits(linear: [f64; 3]) -> bool {
    linear
        .iter()
        .all(|c| (-ROUNDING..=1.0 + ROUNDING).contains(c))
}

/// How far outside 0 to 1 a channel of linear light may lie and still count as in sRGB.
///
/// Some hues run along a face of sRGB, such as `#000005`'s along the face where red is 0. On
/// one, rounding puts a channel a few times 1e-19 either side of 0, and without this margin the
/// search for the largest chroma that fits would stop far short of the face. Half a byte is at
/// least 1.5e-4 of linear light, so the margin never changes a byte.
const ROUNDING: f64 = 1e-9;

/// The largest chroma up to `chroma` that `fits`, found by halving the step 20 times from
/// `chroma`. The result is below the true edge by less than `chroma` / 2^20.
fn largest_fitting_chroma(chroma: f64, fits: impl Fn(f64) -> bool) -> f64 {
    let mut found = 0.0;
    let mut step = chroma;
    for _ in 0..20 {
        step /= 2.0;
        if fits(found + step) {
            found += step;
        }
    }
    found
}

/// The linear light of an sRGB channel, from 0 to 1.
fn linear_from_byte(byte: u8) -> f64 {
    let c = f64::from(byte) / 255.0;
    if c <= 0.040_45 {
        c / 12.92
    } else {
        pow_unit((c + 0.055) / 1.055, 2.4)
    }
}

/// The sRGB channel for linear light, which is clamped to 0 to 1 first.
fn byte_from_linear(linear: f64) -> u8 {
    let c = linear.clamp(0.0, 1.0);
    let encoded = if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * pow_unit(c, 1.0 / 2.4) - 0.055
    };
    byte_from_fraction(encoded)
}

/// `(sin(hue), cos(hue))` for a finite angle in degrees, reduced directly in degrees to
/// `[-45, 45]` so the lite `.wasm` skips `libm`'s `rem_pio2_large` tables (#527).
fn sin_cos_deg(hue: f64) -> (f64, f64) {
    const SIN_COEFFS: [f64; 8] = [
        -1.0 / 1_307_674_368_000.0,
        1.0 / 6_227_020_800.0,
        -1.0 / 39_916_800.0,
        1.0 / 362_880.0,
        -1.0 / 5_040.0,
        1.0 / 120.0,
        -1.0 / 6.0,
        1.0,
    ];
    const COS_COEFFS: [f64; 9] = [
        1.0 / 20_922_789_888_000.0,
        -1.0 / 87_178_291_200.0,
        1.0 / 479_001_600.0,
        -1.0 / 3_628_800.0,
        1.0 / 40_320.0,
        -1.0 / 720.0,
        1.0 / 24.0,
        -0.5,
        1.0,
    ];
    let wrapped = hue - libm::floor(hue / 360.0) * 360.0;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "wrapped is in [0, 360], so round(wrapped / 90) is in 0..=4"
    )]
    let quadrant = libm::round(wrapped / 90.0) as i32;
    let rad = (wrapped - f64::from(quadrant) * 90.0) * (PI / 180.0);
    let sq = rad * rad;
    let sin_val = rad * horner(sq, &SIN_COEFFS);
    let cos_val = horner(sq, &COS_COEFFS);
    match quadrant & 3 {
        0 => (sin_val, cos_val),
        1 => (cos_val, -sin_val),
        2 => (-sin_val, -cos_val),
        _ => (-cos_val, sin_val),
    }
}

/// Evaluates a polynomial with coefficients ordered from highest degree down to the constant term.
fn horner(value: f64, coeffs: &[f64]) -> f64 {
    let mut acc = 0.0;
    for &coeff in coeffs {
        acc = acc * value + coeff;
    }
    acc
}

/// Cube root to full `f64` precision via Halley's iteration, avoiding `libm::cbrt` + `libm::fma`.
fn cbrt(value: f64) -> f64 {
    if value == 0.0 || !value.is_finite() {
        return value;
    }
    let sign = if value < 0.0 { -1.0 } else { 1.0 };
    let mag = value.abs();
    // Scale subnormals by 2^54 (cube root 2^18) before extracting the exponent.
    let (scaled, undo) = if mag < f64::MIN_POSITIVE {
        (
            mag * f64::from_bits(0x4350_0000_0000_0000),
            f64::from_bits(0x3ed0_0000_0000_0000),
        )
    } else {
        (mag, 1.0)
    };
    let mut root = f64::from_bits(scaled.to_bits() / 3 + (682_u64 << 52));
    for _ in 0..4 {
        let cubed = root * root * root;
        root *= (cubed + 2.0 * scaled) / (2.0 * cubed + scaled);
    }
    sign * root * undo
}

/// `base^exp` for positive `base` in `(0, 1]` and small positive `exp` (the sRGB transfer curve),
/// avoiding `libm::pow` (#527).
fn pow_unit(base: f64, exp: f64) -> f64 {
    const LOG_COEFFS: [f64; 9] = [
        1.0 / 17.0,
        1.0 / 15.0,
        1.0 / 13.0,
        1.0 / 11.0,
        1.0 / 9.0,
        1.0 / 7.0,
        1.0 / 5.0,
        1.0 / 3.0,
        1.0,
    ];
    const EXP_COEFFS: [f64; 13] = [
        1.0 / 479_001_600.0,
        1.0 / 39_916_800.0,
        1.0 / 3_628_800.0,
        1.0 / 362_880.0,
        1.0 / 40_320.0,
        1.0 / 5_040.0,
        1.0 / 720.0,
        1.0 / 120.0,
        1.0 / 24.0,
        1.0 / 6.0,
        0.5,
        1.0,
        1.0,
    ];
    // Split base = mantissa * 2^exponent with mantissa in [sqrt(0.5), sqrt(2)].
    let bits = base.to_bits();
    let mut exponent = i32::try_from((bits >> 52) & 0x7ff).unwrap_or(0) - 1023;
    let mut mantissa = f64::from_bits((bits & ((1_u64 << 52) - 1)) | (1023_u64 << 52));
    if mantissa > SQRT_2 {
        mantissa *= 0.5;
        exponent += 1;
    }
    // ln(mantissa) via 2u * sum(u^(2k)/(2k+1)) with |u| <= (sqrt(2)-1)/(sqrt(2)+1) < 0.1716.
    let ratio = (mantissa - 1.0) / (mantissa + 1.0);
    let ln_mantissa = 2.0 * ratio * horner(ratio * ratio, &LOG_COEFFS);
    let power = exp * (f64::from(exponent) + ln_mantissa / LN_2);
    // 2^power = 2^whole * exp(frac * ln 2) with |frac| <= 0.5.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "base is in [0.003, 1.0] and exp <= 2.4, so power lies in [-25, 0]"
    )]
    let whole = libm::round(power) as i32;
    let scaled_frac = (power - f64::from(whole)) * LN_2;
    let exp_frac = horner(scaled_frac, &EXP_COEFFS);
    let scale_bits = u64::try_from(whole + 1023).unwrap_or(0) << 52;
    exp_frac * f64::from_bits(scale_bits)
}

/// `fraction` of 255, clamped to 0 to 1 and rounded with halves up, so 0.5 gives 128.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the value is rounded and lies from 0 to 255"
)]
fn byte_from_fraction(fraction: f64) -> u8 {
    libm::round(fraction.clamp(0.0, 1.0) * 255.0) as u8
}

#[cfg(test)]
mod tests;
