//! OKLCH and OKLab, the engine's colour space (ADR 0060).
//!
//! OKLab describes a colour by its lightness and two axes, green to red and blue to yellow,
//! scaled so that equal distances look about equally different. OKLCH is the same space with the
//! two axes written as a chroma, how colourful the colour is, and a hue angle. Mixing, the app's
//! hue checks and its colour picker all convert through here, so they agree on what a colour's
//! lightness and hue are.
//!
//! The conversions are Björn Ottosson's, which CSS Color 4 uses. They run in `f64` with `libm`
//! for the cube root, the sRGB curve and the trigonometry, so every platform gets the same bits.

use core::f64::consts::PI;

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
        let linear = [self.r, self.g, self.b].map(linear_from_byte);
        let cone = multiply(&LINEAR_SRGB_TO_LMS, linear).map(libm::cbrt);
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
    /// chroma is found by halving the step 20 times, so it lies below the edge of sRGB by less
    /// than a millionth of the original chroma, and every platform finds the same colour. A
    /// lightness above 1 gives white and one below 0 black, and a negative chroma counts as 0.
    #[must_use]
    pub fn from_oklch(color: Oklch) -> Self {
        let linear_at = |chroma| Oklch { chroma, ..color }.to_oklab().to_linear_srgb();
        let chroma = color.chroma.max(0.0);
        let mut linear = linear_at(chroma);
        if !fits(linear) {
            linear = linear_at(largest_fitting_chroma(chroma, |c| fits(linear_at(c))));
        }
        let [r, g, b] = linear.map(byte_from_linear);
        Self {
            r,
            g,
            b,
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
    /// The same colour in OKLab.
    #[must_use]
    pub fn to_oklab(self) -> Oklab {
        let radians = self.hue * PI / 180.0;
        Oklab {
            lightness: self.lightness,
            a: self.chroma * libm::cos(radians),
            b: self.chroma * libm::sin(radians),
            alpha: self.alpha,
        }
    }
}

impl Oklab {
    /// The same colour in OKLCH, with the hue from 0 up to 360.
    #[must_use]
    pub fn to_oklch(self) -> Oklch {
        let degrees = libm::atan2(self.b, self.a) * 180.0 / PI;
        Oklch {
            lightness: self.lightness,
            chroma: libm::hypot(self.a, self.b),
            hue: libm::fmod(degrees + 360.0, 360.0),
            alpha: self.alpha,
        }
    }

    /// The red, green and blue light of this colour, from 0 to 1 inside sRGB.
    fn to_linear_srgb(self) -> [f64; 3] {
        let cone = multiply(&OKLAB_TO_LMS, [self.lightness, self.a, self.b]);
        multiply(&LMS_TO_LINEAR_SRGB, cone.map(|c| c * c * c))
    }
}

/// Linear sRGB to the cone responses OKLab starts from, before their cube roots.
const LINEAR_SRGB_TO_LMS: [[f64; 3]; 3] = [
    [0.412_221_470_8, 0.536_332_536_3, 0.051_445_992_9],
    [0.211_903_498_2, 0.680_699_545_1, 0.107_396_956_6],
    [0.088_302_461_9, 0.281_718_837_6, 0.629_978_700_5],
];

/// The cube roots of the cone responses to OKLab.
const LMS_TO_OKLAB: [[f64; 3]; 3] = [
    [0.210_454_255_3, 0.793_617_785, -0.004_072_046_8],
    [1.977_998_495_1, -2.428_592_205, 0.450_593_709_9],
    [0.025_904_037_1, 0.782_771_766_2, -0.808_675_766],
];

/// OKLab to the cube roots of the cone responses.
const OKLAB_TO_LMS: [[f64; 3]; 3] = [
    [1.0, 0.396_337_777_4, 0.215_803_757_3],
    [1.0, -0.105_561_345_8, -0.063_854_172_8],
    [1.0, -0.089_484_177_5, -1.291_485_548],
];

/// The cone responses to linear sRGB.
const LMS_TO_LINEAR_SRGB: [[f64; 3]; 3] = [
    [4.076_741_662_1, -3.307_711_591_3, 0.230_969_929_2],
    [-1.268_438_004_6, 2.609_757_401_1, -0.341_319_396_5],
    [-0.004_196_086_3, -0.703_418_614_7, 1.707_614_701],
];

/// `matrix` times the column `vector`.
fn multiply(matrix: &[[f64; 3]; 3], vector: [f64; 3]) -> [f64; 3] {
    let [x, y, z] = vector;
    matrix.map(|[a, b, c]| a * x + b * y + c * z)
}

/// Whether linear red, green and blue light all lie in sRGB.
fn fits(linear: [f64; 3]) -> bool {
    linear.iter().all(|c| (0.0..=1.0).contains(c))
}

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
        libm::pow((c + 0.055) / 1.055, 2.4)
    }
}

/// The sRGB channel for linear light, which is clamped to 0 to 1 first.
fn byte_from_linear(linear: f64) -> u8 {
    let c = linear.clamp(0.0, 1.0);
    let encoded = if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * libm::pow(c, 1.0 / 2.4) - 0.055
    };
    byte_from_fraction(encoded)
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
