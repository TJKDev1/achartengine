//! Measuring text with Canvas2D's `measureText`, for layout to know a label's size before it is
//! drawn (ADR 0068).

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

use achart_draw::text::{Boundary, Measure, Metrics, Run};
use achart_draw::theme::Theme;

use crate::Canvas2d;
use crate::font::css_font;

/// Measures text on a [`Canvas2d`] in the fonts a [`Theme`] gives, as [`draw`](crate::draw)
/// draws it.
///
/// Each result is kept, keyed by the CSS font and the text, since layout measures the same
/// labels every frame and a text of `n` chars takes `n + 1` calls to `measure_text`. When a web
/// font finishes loading, the same key measures differently, so the page's wrapper calls
/// [`CanvasMeasure::clear`] and redraws. A label that changes as the pointer moves, such as the
/// crosshair's price, is a new text each frame, so the results are forgotten each time
/// [`MAX_KEPT`] of them are kept, rather than piling up for as long as the page is open.
///
/// A caret may stand at every `char` boundary. That is wrong only inside characters made of
/// several `char`s, which the lite build never puts a caret in, as it has no text fields.
#[derive(Debug)]
pub struct CanvasMeasure<C> {
    /// `measure` takes `&self`, as a [`Measure`] is shared by the code laying out, and the
    /// canvas needs `&mut` to set the font.
    canvas: RefCell<C>,
    theme: Theme,
    cache: RefCell<BTreeMap<(String, String), Metrics>>,
}

/// The most results a [`CanvasMeasure`] keeps, a few times the labels one frame measures.
const MAX_KEPT: usize = 4096;

impl<C: Canvas2d> CanvasMeasure<C> {
    /// Measures on `canvas` in the fonts of `theme`. Measuring sets the canvas's font.
    pub fn new(canvas: C, theme: Theme) -> Self {
        Self {
            canvas: RefCell::new(canvas),
            theme,
            cache: RefCell::new(BTreeMap::new()),
        }
    }

    /// Measures in the fonts of `theme` from now on. The results kept stay, as they are keyed by
    /// the font itself.
    pub fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
    }

    /// Forgets every result kept, so each text is measured again.
    pub fn clear(&mut self) {
        self.cache.get_mut().clear();
    }

    /// The canvas measured on.
    pub fn canvas_mut(&mut self) -> &mut C {
        self.canvas.get_mut()
    }
}

impl<C: Canvas2d> Measure for CanvasMeasure<C> {
    /// The run's size from `measure_text`: its `width` is the advance, and the font's ascent
    /// and descent are the ascent and descent. A size that isn't a finite number above 0
    /// measures as `Metrics::default()`.
    fn measure(&self, run: &Run<'_>) -> Metrics {
        if !(run.size > 0.0 && run.size.is_finite()) {
            return Metrics::default();
        }
        let weight = self.theme.weight(run.weight);
        let font = css_font(weight, run.size, self.theme.families(run.font));
        let key = (font, String::from(run.content));
        // The borrows fail only if `measure_text` measured through this again, which a canvas
        // doesn't do.
        let kept = self
            .cache
            .try_borrow()
            .ok()
            .and_then(|cache| cache.get(&key).cloned());
        if let Some(metrics) = kept {
            return metrics;
        }
        let Ok(mut canvas) = self.canvas.try_borrow_mut() else {
            return Metrics::default();
        };
        let metrics = measure_text(&mut *canvas, &key.0, run.content);
        if let Ok(mut cache) = self.cache.try_borrow_mut() {
            if cache.len() >= MAX_KEPT {
                cache.clear();
            }
            cache.insert(key, metrics.clone());
        }
        metrics
    }
}

/// Measures `text` in `font` on `canvas`, with a caret boundary at every `char`, whose x is
/// the width of the text before it.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a text's size is a few hundred pixels, which an f32 holds"
)]
fn measure_text(canvas: &mut impl Canvas2d, font: &str, text: &str) -> Metrics {
    canvas.set_font(font);
    let whole = canvas.measure_text(text);
    let mut boundaries = Vec::new();
    for (offset, _) in text.char_indices() {
        let before = text.get(..offset).unwrap_or_default();
        let x = if before.is_empty() {
            0.0
        } else {
            canvas.measure_text(before).width
        };
        boundaries.push(Boundary {
            offset,
            x: x as f32,
        });
    }
    boundaries.push(Boundary {
        offset: text.len(),
        x: whole.width as f32,
    });
    Metrics {
        advance: whole.width as f32,
        ascent: whole.ascent.max(0.0) as f32,
        descent: whole.descent.max(0.0) as f32,
        boundaries,
    }
}

#[cfg(test)]
mod tests;
