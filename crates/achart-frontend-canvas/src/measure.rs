//! Measuring text with Canvas2D's `measureText`, for layout to know a label's size before it is
//! drawn (ADR 0068).

use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

use achart_draw::text::{Boundary, Measure, Metrics, Run};
use achart_draw::theme::Theme;

use crate::font::FontKey;
use crate::{Canvas2d, CanvasFont};

/// The most results a [`MeasureCache`] keeps, a few times the labels one frame measures.
const MAX_KEPT: usize = 4096;

/// Keeps measured metrics across frames, keyed by CSS font, exact size and text (ADR 0068).
///
/// A host that borrows its [`Canvas2d`] for each frame keeps one cache and calls
/// [`measurer`](Self::measurer) during the frame. When a web font finishes loading, the same font
/// and text measure differently, so the host calls [`clear`](Self::clear) and redraws.
///
/// Results are forgotten each time 4096 are kept, so labels that change as the pointer moves,
/// such as the crosshair's price, don't grow the cache without bound.
#[derive(Clone, Debug, Default)]
pub struct MeasureCache {
    /// Sorted by `(font, text)` for binary-search lookup without allocating `text` on cache hits
    /// or pulling a `BTreeMap` monomorphization into the `.wasm` build.
    entries: Vec<Entry>,
    /// Moves on when [`clear`](Self::clear) drops kept results.
    generation: u64,
}

impl MeasureCache {
    /// An empty cache at generation 0.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
            generation: 0,
        }
    }

    /// Forgets every result kept and advances [`generation`](Self::generation), so the next frame
    /// measures each text again.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.generation = self.generation.wrapping_add(1);
    }

    /// How many font-and-text results are kept.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no results are kept.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The cache's generation, which advances on every [`clear`](Self::clear).
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// A [`Measure`] that measures on `canvas` in the fonts of `theme`, reading from and filling
    /// this cache. Measuring sets the canvas's font on a cache miss.
    #[must_use]
    pub fn measurer<'a, C: Canvas2d>(
        &'a mut self,
        canvas: &'a mut C,
        theme: &'a Theme,
    ) -> CachedMeasure<'a, C> {
        CachedMeasure {
            canvas: RefCell::new(canvas),
            theme,
            cache: RefCell::new(self),
        }
    }

    /// Moves the generation on without forgetting entries, as when a [`CanvasMeasure`]'s theme
    /// changes while kept entries stay valid under their own font keys.
    fn next_generation(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    /// Where `(font, text)` sits in `entries`, or where to insert it.
    fn find(&self, font: &FontKey, text: &str) -> Result<usize, usize> {
        self.entries.binary_search_by(|entry| {
            entry
                .font
                .cmp(font)
                .then_with(|| entry.text.as_str().cmp(text))
        })
    }
}

/// Measures text on a borrowed [`Canvas2d`] in a borrowed [`Theme`], keeping results in a
/// [`MeasureCache`] across frames (ADR 0068).
///
/// Built with [`MeasureCache::measurer`]. A caret may stand at every `char` boundary, as on
/// [`CanvasMeasure`].
#[derive(Debug)]
pub struct CachedMeasure<'a, C> {
    /// `measure` takes `&self`, as a [`Measure`] is shared by layout code, while the canvas and
    /// cache need `&mut`.
    canvas: RefCell<&'a mut C>,
    theme: &'a Theme,
    cache: RefCell<&'a mut MeasureCache>,
}

impl<C: Canvas2d> Measure for CachedMeasure<'_, C> {
    /// The run's size from `measure_text`, or from the cache when already measured in the same
    /// CSS font and exact size. Nonpositive or nonfinite sizes measure as `Metrics::default()`.
    fn measure(&self, run: &Run<'_>) -> Metrics {
        // The borrows fail only if `measure_text` measured through this again, which a canvas
        // doesn't do.
        let Ok(mut canvas) = self.canvas.try_borrow_mut() else {
            return Metrics::default();
        };
        let Ok(mut cache) = self.cache.try_borrow_mut() else {
            return Metrics::default();
        };
        measure_with_cache(&mut **canvas, self.theme, &mut cache, run)
    }

    fn generation(&self) -> u64 {
        self.cache
            .try_borrow()
            .map_or(0, |cache| cache.generation())
    }
}

/// Measures text on a [`Canvas2d`] in the fonts a [`Theme`] gives, as [`draw`](crate::draw)
/// draws it.
///
/// Each result is kept by CSS font, exact size and text, since layout measures the same
/// labels every frame and a text of `n` chars takes `n + 1` calls to `measure_text`. When a web
/// font finishes loading, the same key measures differently, so the page's wrapper calls
/// [`CanvasMeasure::clear`] and redraws. A label that changes as the pointer moves, such as the
/// crosshair's price, is a new text each frame, so the results are forgotten each time 4096 of
/// them are kept, rather than piling up for as long as the page is open.
///
/// A caret may stand at every `char` boundary. That is wrong only inside characters made of
/// several `char`s, which the lite build never puts a caret in, as it has no text fields.
#[derive(Debug)]
pub struct CanvasMeasure<C> {
    /// `measure` takes `&self`, as a [`Measure`] is shared by the code laying out, and the
    /// canvas needs `&mut` to set the font.
    canvas: RefCell<C>,
    theme: Theme,
    cache: RefCell<MeasureCache>,
}

impl<C: Canvas2d> CanvasMeasure<C> {
    /// Measures on `canvas` in the fonts of `theme`. Measuring sets the canvas's font.
    pub fn new(canvas: C, theme: Theme) -> Self {
        Self {
            canvas: RefCell::new(canvas),
            theme,
            cache: RefCell::new(MeasureCache::new()),
        }
    }

    /// Measures in the fonts of `theme` from now on, and advances [`Measure::generation`]. The
    /// results kept stay, as they are keyed by the font itself.
    pub fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
        self.cache.get_mut().next_generation();
    }

    /// Forgets every result kept and advances [`Measure::generation`], so each text is measured
    /// again.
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
        // The borrows fail only if `measure_text` measured through this again, which a canvas
        // doesn't do.
        let Ok(mut canvas) = self.canvas.try_borrow_mut() else {
            return Metrics::default();
        };
        let Ok(mut cache) = self.cache.try_borrow_mut() else {
            return Metrics::default();
        };
        measure_with_cache(&mut *canvas, &self.theme, &mut cache, run)
    }

    fn generation(&self) -> u64 {
        self.cache
            .try_borrow()
            .map_or(0, |cache| cache.generation())
    }
}

/// One cached measurement in a [`MeasureCache`].
#[derive(Clone, Debug)]
struct Entry {
    font: FontKey,
    text: String,
    metrics: Metrics,
}

/// Measures `run` in `theme`'s fonts on `canvas`, using and updating `cache`.
fn measure_with_cache(
    canvas: &mut impl Canvas2d,
    theme: &Theme,
    cache: &mut MeasureCache,
    run: &Run<'_>,
) -> Metrics {
    if !(run.size > 0.0 && run.size.is_finite()) {
        return Metrics::default();
    }
    let style = CanvasFont {
        theme,
        font: &run.font,
        weight: theme.weight(run.weight),
        size: run.size,
    };
    let font = style.key();
    let slot = match cache.find(&font, run.content) {
        Ok(index) => {
            if let Some(entry) = cache.entries.get(index) {
                return entry.metrics.clone();
            }
            0
        }
        Err(index) => index,
    };
    canvas.set_resolved_font(&font.css, style);
    let metrics = measure_text(canvas, run.content);
    let index = if cache.entries.len() >= MAX_KEPT {
        cache.entries.clear();
        0
    } else {
        slot
    };
    cache.entries.insert(
        index,
        Entry {
            font,
            text: String::from(run.content),
            metrics: metrics.clone(),
        },
    );
    metrics
}

/// Measures `text` in the current font. Each caret sits at the width of the text before it.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a text's size is a few hundred pixels, which an f32 holds"
)]
fn measure_text(canvas: &mut impl Canvas2d, text: &str) -> Metrics {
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
