//! The runs of text `Ui` has measured, kept so a View or an event measures each run at most
//! once, and a pointer move over an unchanged tree measures nothing.
//!
//! In a plugin every measure is a call to the host (ADR 0063), so a form of 100 widgets that
//! measured its labels on each event made over a thousand calls per pointer move. The cache keeps
//! a run's metrics by its text, size, font and weight. It is emptied when the theme's lengths change,
//! since sizes come from them, when the measurer's [`Measure::generation`] changes, as it does
//! when the fonts, the weights or the display's scale did, and when the panel asks with
//! [`Ui::forget_measures`](crate::Ui::forget_measures).
//!
//! A View keeps only the runs it used. An event lays out the tree it was given and adds only the
//! runs that tree has; an event that changes the panel's text sends a message, which asks for a
//! redraw, and the View the host then asks for keeps only what it draws. So the cache holds the
//! runs of the last View and of the events since it, which the host keeps few by asking for a
//! View after every event that changed something.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};

use achart_draw::text::{Measure, Metrics, Run};
use achart_draw::theme::{FontToken, Lengths, WeightToken};
use achart_draw::{Font, Weight};

/// Measured runs by their text, each with the size, font and weight it was measured at.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Measures {
    /// The lengths the runs were measured with; `None` before the first measure.
    lengths: Option<Lengths>,
    /// The measurer's generation the runs were measured in.
    generation: u64,
    runs: RefCell<BTreeMap<String, Vec<Entry>>>,
}

#[derive(Clone, Debug, PartialEq)]
struct Entry {
    /// The size's bits, so two sizes compare exactly.
    size: u32,
    font: FontToken,
    weight: WeightToken,
    metrics: Arc<Metrics>,
    /// Whether the current View used it.
    used: Cell<bool>,
}

impl Measures {
    /// Starts a pass with `lengths` and `measure`, forgetting every run if the lengths or the
    /// measurer's generation changed.
    pub(crate) fn begin(&mut self, lengths: &Lengths, measure: &dyn Measure) {
        let generation = measure.generation();
        if self.lengths.as_ref() != Some(lengths) || self.generation != generation {
            self.lengths = Some(lengths.clone());
            self.generation = generation;
            self.runs.get_mut().clear();
        }
    }

    /// Forgets every run.
    pub(crate) fn clear(&mut self) {
        self.runs.get_mut().clear();
    }

    /// Starts a View: every run is unused until the View measures it again.
    pub(crate) fn begin_view(&mut self) {
        for entry in self.runs.get_mut().values().flatten() {
            entry.used.set(false);
        }
    }

    /// Ends a View, forgetting the runs it didn't use.
    pub(crate) fn end_view(&mut self) {
        let runs = self.runs.get_mut();
        for entries in runs.values_mut() {
            entries.retain(|entry| entry.used.get());
        }
        runs.retain(|_, entries| !entries.is_empty());
    }

    /// `content` at `size` pixels in `font` and `weight`, from the cache or from `measure`.
    pub(crate) fn get(
        &self,
        measure: &dyn Measure,
        content: &str,
        size: f32,
        (font, weight): (FontToken, WeightToken),
    ) -> Arc<Metrics> {
        let bits = size.to_bits();
        let mut runs = self.runs.borrow_mut();
        if let Some(entry) = runs.get(content).and_then(|entries| {
            entries
                .iter()
                .find(|e| e.size == bits && e.font == font && e.weight == weight)
        }) {
            entry.used.set(true);
            return Arc::clone(&entry.metrics);
        }
        let metrics = Arc::new(measure.measure(&Run {
            content,
            size,
            font: Font::Token(font),
            weight: Weight::Token(weight),
        }));
        runs.entry(String::from(content)).or_default().push(Entry {
            size: bits,
            font,
            weight,
            metrics: Arc::clone(&metrics),
            used: Cell::new(true),
        });
        metrics
    }
}

#[cfg(test)]
mod tests {
    use achart_draw::theme::{FontToken, Lengths, WeightToken};

    use super::Measures;
    use crate::testing::HalfEm;

    #[test]
    fn a_run_is_kept_by_its_text_size_font_and_weight() {
        let measure = HalfEm::default();
        let mut measures = Measures::default();
        measures.begin(&Lengths::base(), &measure);
        let runs = [
            ("ab", 12.0, (FontToken::Ui, WeightToken::Text)),
            ("ab", 12.0, (FontToken::Ui, WeightToken::Strong)),
            ("ab", 12.0, (FontToken::Mono, WeightToken::Text)),
            ("ab", 14.0, (FontToken::Ui, WeightToken::Text)),
            ("cd", 12.0, (FontToken::Ui, WeightToken::Text)),
        ];
        for (content, size, look) in runs {
            measures.get(&measure, content, size, look);
        }
        assert_eq!(measure.runs.get(), 5, "each a run of its own");
        for (content, size, look) in runs {
            let metrics = measures.get(&measure, content, size, look);
            assert_eq!(
                metrics.advance.to_bits(),
                (size).to_bits(),
                "{content} at {size}"
            );
        }
        assert_eq!(measure.runs.get(), 5, "all kept");
    }
}
