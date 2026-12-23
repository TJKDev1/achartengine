//! Panes: a chart as a stack of plots that share the x-axis and the viewport, each with its own
//! height and y-axes. Like the viewport, the layout is app state the journal doesn't record
//! (DESIGN §4.1).

use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

use achart_core::{AxisId, PaneId};

use crate::fit::{AxisScale, SeriesFit};
use crate::frame::YScale;
use crate::scale::{LinearScale, LogScale, Span};
use crate::viewport::{Viewport, YRange};

/// A pane: one plot of the chart, with its share of the height and its y-axes.
#[derive(Clone, Debug, PartialEq)]
pub struct Pane {
    /// Names the pane.
    pub id: PaneId,
    /// The pane's share of the chart's height, finite and above zero. A pane of height 2 is
    /// twice as tall as one of height 1, so panes keep their proportions when the window
    /// resizes.
    pub height: f64,
    /// The pane's y-axes, at least one. Each has its own scale, so price and volume can share
    /// a pane, and the order is the app's: the order to draw labels on a side, say.
    pub axes: Vec<YAxis>,
}

/// A y-axis: a scale of its own for the series on it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct YAxis {
    /// Names the axis.
    pub id: AxisId,
    /// Where the axis draws its labels.
    pub side: AxisSide,
    /// Whether the axis fits its series or shows a fixed range.
    pub y: YRange,
    /// Whether the axis is linear or logarithmic. A log axis fits and draws only values above
    /// zero.
    pub scale: AxisScale,
    /// The room the axis leaves free in its pane.
    pub margins: AxisMargins,
}

/// The room a y-axis leaves free at the top and the bottom of its pane, as shares of the pane's
/// height. Both are 0 by default, so the axis fills its pane.
///
/// The axis's range covers what is left, so with `top: 0.8` a hidden axis keeps volume in the
/// lowest fifth of the price's pane. Values outside the range still map onto pixels, in the
/// margins or past them, and the pane clips what its series draw.
///
/// `top` and `bottom` are at least 0 and add up to less than 1. [`PaneLayout`] refuses others
/// with [`LayoutError::InvalidMargins`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AxisMargins {
    /// The share above the axis's range.
    pub top: f64,
    /// The share below it.
    pub bottom: f64,
}

/// Where a y-axis draws its labels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AxisSide {
    /// On the left of the plot.
    Left,
    /// On the right of the plot, where trading charts put the price.
    Right,
    /// Nowhere: the axis scales its series without labels, as volume under the price does.
    Hidden,
}

/// The panes of one chart, from top to bottom.
///
/// The panes share the x-axis, so one [`Viewport`] says which keys all of them show. Each pane
/// gets a share of the chart's pixels in proportion to its [`height`](Pane::height), and each of
/// its axes maps values onto the pane's pixels, inside the axis's margins. A series is drawn
/// with the chart's x scale and the y scale of its axis.
///
/// The edits return what they replaced or removed, so the app can take them back: a removed
/// pane goes back with [`insert_pane`](Self::insert_pane) at the index it came from, a move with
/// another move, and a new height or axis with the old one. A dragged divider changes two
/// heights, which [`set_height`](Self::set_height) sets back.
///
/// To save the layout, write out [`panes`](Self::panes); [`PaneLayout::new`] builds it again.
/// The rebuilt layout may hand out the ids of panes and axes removed before it was saved.
#[derive(Clone, Debug, PartialEq)]
pub struct PaneLayout {
    // Invariant: at least one pane; every pane has a finite height above zero and at least one
    // axis; pane ids are unique, and so are axis ids across all panes.
    panes: Vec<Pane>,
    /// The next id to hand out to a new pane or axis: above every id in use or used before.
    next_id: u64,
}

/// Why a pane layout couldn't be built or changed. The layout is left as it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutError {
    /// The layout would have no panes, and a chart needs one to show anything.
    NoPanes,
    /// The pane would have no y-axis, so nothing in it could be placed.
    NoAxes,
    /// A height or a minimum height is zero, negative, NaN or infinite.
    InvalidHeight,
    /// Two panes would have this id.
    DuplicatePane(PaneId),
    /// Two axes would have this id.
    DuplicateAxis(AxisId),
    /// No pane has this id.
    NoSuchPane(PaneId),
    /// No axis has this id.
    NoSuchAxis(AxisId),
    /// The axis would be on a log scale with a fixed range whose end is zero or below, or not
    /// finite, which a log scale can't map.
    NotPositive(AxisId),
    /// A margin of the axis is negative or not finite, or the two leave no room between them.
    InvalidMargins(AxisId),
    /// Every id has been handed out. An id is below `u64::MAX`, so the layout always has a next
    /// one to give.
    OutOfIds,
}

impl fmt::Display for LayoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoPanes => write!(f, "a chart needs at least one pane"),
            Self::NoAxes => write!(f, "a pane needs at least one y-axis"),
            Self::InvalidHeight => write!(f, "a height must be a finite number above zero"),
            Self::DuplicatePane(PaneId(id)) => write!(f, "two panes have the id {id}"),
            Self::DuplicateAxis(AxisId(id)) => write!(f, "two axes have the id {id}"),
            Self::NoSuchPane(PaneId(id)) => write!(f, "no pane has the id {id}"),
            Self::NoSuchAxis(AxisId(id)) => write!(f, "no axis has the id {id}"),
            Self::NotPositive(AxisId(id)) => write!(
                f,
                "axis {id} can't be on a log scale with a fixed range that isn't above zero"
            ),
            Self::InvalidMargins(AxisId(id)) => write!(
                f,
                "axis {id}'s margins must be at least 0 and add up to less than 1"
            ),
            Self::OutOfIds => write!(f, "every id has been handed out"),
        }
    }
}

impl core::error::Error for LayoutError {}

impl YAxis {
    /// The y range to show: [`YRange::Fixed`] as it is, or for [`YRange::Auto`] the lowest to
    /// the highest value every series on the axis asks it to fit in `viewport`, as
    /// [`SeriesFit::extent`] reads them for the axis's [`scale`](Self::scale).
    ///
    /// Each series is fitted over its own rows in view, so series with different keys can share
    /// an axis. With no values to fit the answer is `None`, as it is on a log axis whose values
    /// are all at or below zero. Equal lowest and highest values are widened as
    /// [`Span::widened`] widens them, which keeps a positive value above zero. A fixed span
    /// is the user's and comes back as it is on a log axis too, where an end at or below zero
    /// makes [`LogScale::new`] fail.
    #[must_use]
    pub fn y_span(&self, viewport: &Viewport, series: &[SeriesFit<'_>]) -> Option<Span> {
        match self.y {
            YRange::Fixed(span) => Some(span),
            YRange::Auto => self.y_extent(viewport, series).map(Span::widened),
        }
    }

    /// The lowest to the highest value that `series` ask the axis to fit in `viewport`, whatever
    /// its [`y`](Self::y) range. The two are equal when there is one value, which
    /// [`y_span`](Self::y_span) widens.
    #[must_use]
    pub fn y_extent(&self, viewport: &Viewport, series: &[SeriesFit<'_>]) -> Option<Span> {
        let (low, high) = series
            .iter()
            .filter_map(|one| one.extent(viewport, self.scale))
            .reduce(|(low, high), (other_low, other_high)| {
                (low.min(other_low), high.max(other_high))
            })?;
        Some(Span::new(low, high))
    }

    /// The pixels the axis maps its values onto, inside its [`margins`](Self::margins).
    ///
    /// `pane` is the pane's pixels from top to bottom. The result runs the other way, from the
    /// lowest value's pixel to the highest's, so the lowest value is at the bottom.
    #[must_use]
    pub fn pixels(&self, pane: Span) -> Span {
        let height = pane.end - pane.start;
        Span::new(
            pane.end - height * self.margins.bottom,
            pane.start + height * self.margins.top,
        )
    }

    /// The y scale that places the series on the axis: its [`y_span`](Self::y_span) mapped
    /// onto `pixels`, which [`PaneLayout::axis_pixels`] gives, on a [`LinearScale`] or a
    /// [`LogScale`] as the axis's [`scale`](Self::scale) says.
    ///
    /// `None` if the axis has nothing to fit, or if [`LinearScale::new`] or [`LogScale::new`]
    /// refuses its span. The axis then draws nothing.
    #[must_use]
    pub fn y_scale(
        &self,
        viewport: &Viewport,
        series: &[SeriesFit<'_>],
        pixels: Span,
    ) -> Option<YScale> {
        let values = self.y_span(viewport, series)?;
        match self.scale {
            AxisScale::Linear => LinearScale::new(values, pixels).ok().map(YScale::Linear),
            AxisScale::Log => LogScale::new(values, pixels).ok().map(YScale::Log),
        }
    }
}

impl Default for PaneLayout {
    /// One pane with one y-axis on the right that fits its series: pane 0 and axis 1.
    fn default() -> Self {
        Self {
            panes: vec![Pane {
                id: PaneId(0),
                height: 1.0,
                axes: vec![YAxis {
                    id: AxisId(1),
                    side: AxisSide::Right,
                    y: YRange::Auto,
                    scale: AxisScale::Linear,
                    margins: AxisMargins::default(),
                }],
            }],
            next_id: 2,
        }
    }
}

impl PaneLayout {
    /// A layout of `panes`, from top to bottom, as [`panes`](Self::panes) gave them.
    ///
    /// # Errors
    ///
    /// [`LayoutError::NoPanes`] if `panes` is empty, and otherwise the first error
    /// [`insert_pane`](Self::insert_pane) would give adding the panes one by one.
    pub fn new(panes: Vec<Pane>) -> Result<Self, LayoutError> {
        if panes.is_empty() {
            return Err(LayoutError::NoPanes);
        }
        let mut layout = Self {
            panes: Vec::with_capacity(panes.len()),
            next_id: 0,
        };
        for pane in panes {
            layout.insert_pane(usize::MAX, pane)?;
        }
        Ok(layout)
    }

    /// The panes, from top to bottom.
    #[must_use]
    pub fn panes(&self) -> &[Pane] {
        &self.panes
    }

    /// The pane named `id`.
    #[must_use]
    pub fn pane(&self, id: PaneId) -> Option<&Pane> {
        self.panes.iter().find(|pane| pane.id == id)
    }

    /// The axis named `id`, in whichever pane it is.
    #[must_use]
    pub fn axis(&self, id: AxisId) -> Option<&YAxis> {
        self.panes
            .iter()
            .flat_map(|pane| &pane.axes)
            .find(|axis| axis.id == id)
    }

    /// The pane that holds the axis named `axis`.
    #[must_use]
    pub fn pane_of(&self, axis: AxisId) -> Option<PaneId> {
        self.panes
            .iter()
            .find(|pane| pane.axes.iter().any(|one| one.id == axis))
            .map(|pane| pane.id)
    }

    /// Adds a pane of `height` at `index` from the top, with one y-axis on the right that fits
    /// its series, and returns their ids. An index past the bottom adds the pane at the bottom.
    ///
    /// # Errors
    ///
    /// [`LayoutError::InvalidHeight`] if `height` isn't finite and above zero or the heights
    /// would add up to infinity, and [`LayoutError::OutOfIds`] if every id has been handed out.
    pub fn add_pane(&mut self, index: usize, height: f64) -> Result<(PaneId, AxisId), LayoutError> {
        let pane_id = PaneId(self.next_id);
        let axis_id = AxisId(self.next_id.saturating_add(1));
        let axis = YAxis {
            id: axis_id,
            side: AxisSide::Right,
            y: YRange::Auto,
            scale: AxisScale::Linear,
            margins: AxisMargins::default(),
        };
        let pane = Pane {
            id: pane_id,
            height,
            axes: vec![axis],
        };
        self.insert_pane(index, pane)?;
        Ok((pane_id, axis_id))
    }

    /// Puts `pane` at `index` from the top, keeping its ids, as when an undo brings back a
    /// removed pane. An index past the bottom puts it at the bottom.
    ///
    /// # Errors
    ///
    /// [`LayoutError::InvalidHeight`] if its height isn't finite and above zero or the heights
    /// would add up to infinity, [`LayoutError::NoAxes`] if it has no axis,
    /// [`LayoutError::DuplicatePane`] or [`LayoutError::DuplicateAxis`] if an id is already in
    /// use, [`LayoutError::OutOfIds`] if an id is `u64::MAX`, and
    /// [`LayoutError::InvalidMargins`] if an axis's [`margins`](YAxis::margins) are invalid.
    pub fn insert_pane(&mut self, index: usize, pane: Pane) -> Result<(), LayoutError> {
        self.check_total(None, pane.height)?;
        check_id(pane.id.0)?;
        if pane.axes.is_empty() {
            return Err(LayoutError::NoAxes);
        }
        if self.pane(pane.id).is_some() {
            return Err(LayoutError::DuplicatePane(pane.id));
        }
        for (i, axis) in pane.axes.iter().enumerate() {
            let mut earlier = pane.axes.iter().take(i);
            if self.axis(axis.id).is_some() || earlier.any(|one| one.id == axis.id) {
                return Err(LayoutError::DuplicateAxis(axis.id));
            }
            check_id(axis.id.0)?;
            check_margins(axis)?;
        }
        self.use_id(pane.id.0);
        for axis in &pane.axes {
            self.use_id(axis.id.0);
        }
        self.panes.insert(index.min(self.panes.len()), pane);
        Ok(())
    }

    /// Removes the pane named `id` and returns it with the index it had, to put it back with
    /// [`insert_pane`](Self::insert_pane). The app hands the graph the removal with
    /// [`Graph::remove_pane`](achart_core::Graph::remove_pane), which takes the pane out of the
    /// series' placements in the same undo step.
    ///
    /// # Errors
    ///
    /// [`LayoutError::NoSuchPane`] if no pane has the id, and [`LayoutError::NoPanes`] if it is
    /// the last pane.
    pub fn remove_pane(&mut self, id: PaneId) -> Result<(usize, Pane), LayoutError> {
        let index = self.pane_index(id)?;
        if self.panes.len() == 1 {
            return Err(LayoutError::NoPanes);
        }
        Ok((index, self.panes.remove(index)))
    }

    /// Moves the pane named `id` to `index` from the top, and returns the index it had. An index
    /// past the bottom moves it to the bottom.
    ///
    /// # Errors
    ///
    /// [`LayoutError::NoSuchPane`] if no pane has the id.
    pub fn move_pane(&mut self, id: PaneId, index: usize) -> Result<usize, LayoutError> {
        let from = self.pane_index(id)?;
        let pane = self.panes.remove(from);
        self.panes.insert(index.min(self.panes.len()), pane);
        Ok(from)
    }

    /// Sets the height of the pane named `id` and returns the height it had.
    ///
    /// # Errors
    ///
    /// [`LayoutError::NoSuchPane`] if no pane has the id, and [`LayoutError::InvalidHeight`] if
    /// `height` isn't finite and above zero or the heights would add up to infinity.
    pub fn set_height(&mut self, id: PaneId, height: f64) -> Result<f64, LayoutError> {
        let index = self.pane_index(id)?;
        self.check_total(Some(index), height)?;
        let pane = self
            .panes
            .get_mut(index)
            .ok_or(LayoutError::NoSuchPane(id))?;
        Ok(core::mem::replace(&mut pane.height, height))
    }

    /// Moves the divider under the pane named `above` by `by` pixels, as when the user drags it.
    ///
    /// `pixels` is the chart's height as given to [`pane_spans`](Self::pane_spans), and `by`
    /// counts from its start towards its end, so with a span from top to bottom a positive `by`
    /// moves the divider down. Only the panes on either side of the divider change, and each
    /// keeps at least `min_height` pixels. Returns each of the two panes with the height it had,
    /// to set back with [`set_height`](Self::set_height). Returns `None` if the divider stays
    /// where it is: when the panes can't both keep `min_height` or are at it already, when
    /// `above` is the bottom pane, when `by` is NaN or infinite, or when `pixels` has no height.
    ///
    /// # Errors
    ///
    /// [`LayoutError::NoSuchPane`] if no pane has the id, and [`LayoutError::InvalidHeight`] if
    /// `min_height` isn't finite and above zero.
    pub fn move_divider(
        &mut self,
        above: PaneId,
        by: f64,
        pixels: Span,
        min_height: f64,
    ) -> Result<Option<[(PaneId, f64); 2]>, LayoutError> {
        check_height(min_height)?;
        let index = self.pane_index(above)?;
        let total_pixels = (pixels.end - pixels.start).abs();
        let pixels_per_height = total_pixels / self.total_height();
        let pair = self.panes.get_mut(index..=index.saturating_add(1));
        let Some([upper, lower]) = pair else {
            return Ok(None);
        };
        // With no pixels, no pane can keep `min_height`, which is above zero, so nothing moves.
        if !(by.is_finite() && pixels_per_height.is_finite()) {
            return Ok(None);
        }
        let pair_height = upper.height + lower.height;
        let highest = pair_height * pixels_per_height - min_height;
        if min_height > highest {
            return Ok(None);
        }
        let raw = upper.height * pixels_per_height + by;
        let upper_pixels = raw.max(min_height).min(highest);
        let new_upper = upper_pixels / pixels_per_height;
        #[expect(
            clippy::float_cmp,
            reason = "any change at all is a move the app may want to take back"
        )]
        if new_upper == upper.height {
            return Ok(None);
        }
        let old = [(upper.id, upper.height), (lower.id, lower.height)];
        upper.height = new_upper;
        // Taken from the pair's total rather than from pixels, so the pair keeps its share of
        // the chart however many times the divider is dragged.
        lower.height = pair_height - new_upper;
        Ok(Some(old))
    }

    /// Adds a y-axis that fits its series to the pane named `pane`, after its other axes, and
    /// returns its id.
    ///
    /// # Errors
    ///
    /// [`LayoutError::NoSuchPane`] if no pane has the id, and [`LayoutError::OutOfIds`] if every
    /// id has been handed out.
    pub fn add_axis(&mut self, pane: PaneId, side: AxisSide) -> Result<AxisId, LayoutError> {
        let axis = YAxis {
            id: AxisId(self.next_id),
            side,
            y: YRange::Auto,
            scale: AxisScale::Linear,
            margins: AxisMargins::default(),
        };
        self.insert_axis(pane, usize::MAX, axis)?;
        Ok(axis.id)
    }

    /// Puts `axis` in the pane named `pane` at `index` among its axes, keeping its id, as when
    /// an undo brings back a removed axis. An index past the last axis puts it last.
    ///
    /// # Errors
    ///
    /// [`LayoutError::NoSuchPane`] if no pane has the id, [`LayoutError::DuplicateAxis`] if the
    /// axis's id is already in use, [`LayoutError::InvalidMargins`] if its
    /// [`margins`](YAxis::margins) are invalid, and [`LayoutError::OutOfIds`] if its id is
    /// `u64::MAX`.
    pub fn insert_axis(
        &mut self,
        pane: PaneId,
        index: usize,
        axis: YAxis,
    ) -> Result<(), LayoutError> {
        check_id(axis.id.0)?;
        if self.axis(axis.id).is_some() {
            return Err(LayoutError::DuplicateAxis(axis.id));
        }
        check_margins(&axis)?;
        let pane_index = self.pane_index(pane)?;
        self.use_id(axis.id.0);
        let target = &mut self
            .panes
            .get_mut(pane_index)
            .ok_or(LayoutError::NoSuchPane(pane))?
            .axes;
        target.insert(index.min(target.len()), axis);
        Ok(())
    }

    /// Removes the axis named `id` and returns its pane, its index among the pane's axes and
    /// the axis, to put it back with [`insert_axis`](Self::insert_axis).
    ///
    /// # Errors
    ///
    /// [`LayoutError::NoSuchAxis`] if no axis has the id, and [`LayoutError::NoAxes`] if it is
    /// its pane's last axis.
    pub fn remove_axis(&mut self, id: AxisId) -> Result<(PaneId, usize, YAxis), LayoutError> {
        let (pane, index) = self.axis_place(id)?;
        if pane.axes.len() == 1 {
            return Err(LayoutError::NoAxes);
        }
        Ok((pane.id, index, pane.axes.remove(index)))
    }

    /// Replaces the axis with `axis`'s id by `axis`, as when the user fixes its range or moves
    /// its labels, and returns the axis it replaced.
    ///
    /// # Errors
    ///
    /// [`LayoutError::NoSuchAxis`] if no axis has the id, [`LayoutError::NotPositive`] if
    /// `axis` is on a log scale with a fixed range that isn't finite and above zero, and
    /// [`LayoutError::InvalidMargins`] if its [`margins`](YAxis::margins) are invalid.
    pub fn set_axis(&mut self, axis: YAxis) -> Result<YAxis, LayoutError> {
        check_log_range(&axis)?;
        check_margins(&axis)?;
        let (pane, index) = self.axis_place(axis.id)?;
        let slot = pane
            .axes
            .get_mut(index)
            .ok_or(LayoutError::NoSuchAxis(axis.id))?;
        Ok(core::mem::replace(slot, axis))
    }

    /// Puts the axis named `id` on `scale`, as when the user switches it to a log scale, and
    /// returns the scale it had, to set back the same way.
    ///
    /// # Errors
    ///
    /// [`LayoutError::NoSuchAxis`] if no axis has the id, and [`LayoutError::NotPositive`] if
    /// `scale` is log and the axis has a fixed range that isn't finite and above zero.
    pub fn set_axis_scale(
        &mut self,
        id: AxisId,
        scale: AxisScale,
    ) -> Result<AxisScale, LayoutError> {
        let (pane, index) = self.axis_place(id)?;
        let axis = pane
            .axes
            .get_mut(index)
            .ok_or(LayoutError::NoSuchAxis(id))?;
        check_log_range(&YAxis { scale, ..*axis })?;
        Ok(core::mem::replace(&mut axis.scale, scale))
    }

    /// The pixels of each pane, in the order of [`panes`](Self::panes), when the chart's plots
    /// take up `pixels`.
    ///
    /// The panes stack from `pixels.start` to `pixels.end`, so with a span from the top pixel to
    /// the bottom one the first pane is at the top. Each gets a share in proportion to its
    /// height. Neighbours share their edge, and the first pane starts and the last ends exactly
    /// at the ends of `pixels`, so the panes cover it without gaps; an app that draws dividers
    /// insets the panes itself.
    #[must_use]
    pub fn pane_spans(&self, pixels: Span) -> Vec<Span> {
        let total = self.total_height();
        let last = self.panes.len().saturating_sub(1);
        let mut above = 0.0;
        let mut start = pixels.start;
        let mut spans = Vec::with_capacity(self.panes.len());
        for (i, pane) in self.panes.iter().enumerate() {
            above += pane.height;
            let end = if i == last {
                pixels.end
            } else {
                pixels.start + (pixels.end - pixels.start) * (above / total)
            };
            spans.push(Span::new(start, end));
            start = end;
        }
        spans
    }

    /// The pixels of the pane named `id`, as [`pane_spans`](Self::pane_spans) gives them.
    #[must_use]
    pub fn pane_span(&self, id: PaneId, pixels: Span) -> Option<Span> {
        let index = self.pane_index(id).ok()?;
        self.pane_spans(pixels).get(index).copied()
    }

    /// The pixels the axis named `axis` maps its values onto, as [`YAxis::pixels`] gives them for
    /// its pane. The axis's [`y_scale`](YAxis::y_scale) onto these pixels places the series on the
    /// axis, and its `value_at` gives the value under the crosshair, on a linear or a log axis
    /// alike.
    #[must_use]
    pub fn axis_pixels(&self, axis: AxisId, pixels: Span) -> Option<Span> {
        let pane = self.pane_span(self.pane_of(axis)?, pixels)?;
        Some(self.axis(axis)?.pixels(pane))
    }

    /// The pane under pixel `y`, where the crosshair draws its horizontal line and reads a
    /// value. `pixels` is the chart's height as given to [`pane_spans`](Self::pane_spans).
    ///
    /// An edge two panes share belongs to the one listed first. Returns `None` if `y` is NaN or
    /// outside `pixels`, as when the cursor is over the time axis.
    #[must_use]
    pub fn pane_at(&self, y: f64, pixels: Span) -> Option<PaneId> {
        self.panes
            .iter()
            .zip(self.pane_spans(pixels))
            .find(|(_, span)| (span.min()..=span.max()).contains(&y))
            .map(|(pane, _)| pane.id)
    }

    fn pane_index(&self, id: PaneId) -> Result<usize, LayoutError> {
        self.panes
            .iter()
            .position(|pane| pane.id == id)
            .ok_or(LayoutError::NoSuchPane(id))
    }

    /// The pane that holds the axis named `id`, and the axis's index among its axes.
    fn axis_place(&mut self, id: AxisId) -> Result<(&mut Pane, usize), LayoutError> {
        self.panes
            .iter_mut()
            .find_map(|pane| {
                let index = pane.axes.iter().position(|axis| axis.id == id)?;
                Some((pane, index))
            })
            .ok_or(LayoutError::NoSuchAxis(id))
    }

    fn total_height(&self) -> f64 {
        self.panes.iter().map(|pane| pane.height).sum()
    }

    /// Checks `height` for a new pane, or for the pane at `replacing`, and that the heights
    /// would still add up to a finite total.
    fn check_total(&self, replacing: Option<usize>, height: f64) -> Result<(), LayoutError> {
        check_height(height)?;
        let others: f64 = self
            .panes
            .iter()
            .enumerate()
            .filter(|&(i, _)| Some(i) != replacing)
            .map(|(_, pane)| pane.height)
            .sum();
        if (others + height).is_finite() {
            Ok(())
        } else {
            Err(LayoutError::InvalidHeight)
        }
    }

    /// Keeps `id` from being handed out again. [`check_id`] keeps `id` below `u64::MAX`, so the
    /// next id is always one no pane or axis has had.
    fn use_id(&mut self, id: u64) {
        self.next_id = self.next_id.max(id.saturating_add(1));
    }
}

fn check_height(height: f64) -> Result<(), LayoutError> {
    if height.is_finite() && height > 0.0 {
        Ok(())
    } else {
        Err(LayoutError::InvalidHeight)
    }
}

/// Refuses a log axis with a fixed range a log scale can't map. A layout built from a file keeps
/// such an axis, which draws nothing, so only the edits check it.
fn check_log_range(axis: &YAxis) -> Result<(), LayoutError> {
    let mappable = |end: f64| end.is_finite() && end > 0.0;
    match (axis.scale, axis.y) {
        (AxisScale::Log, YRange::Fixed(span)) if !(mappable(span.start) && mappable(span.end)) => {
            Err(LayoutError::NotPositive(axis.id))
        }
        (AxisScale::Linear | AxisScale::Log, YRange::Auto | YRange::Fixed(_)) => Ok(()),
    }
}

/// Refuses margins that are negative or not finite, or that leave the axis no room.
fn check_margins(axis: &YAxis) -> Result<(), LayoutError> {
    let AxisMargins { top, bottom } = axis.margins;
    // NaN fails each comparison, and an infinite margin the last.
    if top >= 0.0 && bottom >= 0.0 && top + bottom < 1.0 {
        Ok(())
    } else {
        Err(LayoutError::InvalidMargins(axis.id))
    }
}

/// `u64::MAX` is never an id, so that every id in a layout has a next one.
fn check_id(id: u64) -> Result<(), LayoutError> {
    if id == u64::MAX {
        Err(LayoutError::OutOfIds)
    } else {
        Ok(())
    }
}

#[cfg(test)]
#[expect(clippy::float_cmp, reason = "the expected values are exact")]
mod tests {
    use super::{AxisId, AxisMargins, AxisSide, LayoutError, Pane, PaneId, PaneLayout, YAxis};
    use crate::fit::AxisScale;
    use crate::scale::{LinearScale, Span};
    use crate::viewport::{Viewport, YRange};
    use achart_core::Timestamp;
    use alloc::string::ToString;
    use alloc::vec;
    use alloc::vec::Vec;

    fn axis(id: u64) -> YAxis {
        YAxis {
            id: AxisId(id),
            side: AxisSide::Right,
            y: YRange::Auto,
            scale: AxisScale::Linear,
            margins: AxisMargins::default(),
        }
    }

    fn pane(id: u64, height: f64, axes: &[u64]) -> Pane {
        Pane {
            id: PaneId(id),
            height,
            axes: axes.iter().copied().map(axis).collect(),
        }
    }

    /// Panes 10, 20 and 30 from the top, with heights 1, 1 and 2 and axes 11, 21 and 22, 31.
    fn three_panes() -> PaneLayout {
        PaneLayout::new(vec![
            pane(10, 1.0, &[11]),
            pane(20, 1.0, &[21, 22]),
            pane(30, 2.0, &[31]),
        ])
        .unwrap()
    }

    fn ids(layout: &PaneLayout) -> Vec<u64> {
        layout.panes().iter().map(|pane| pane.id.0).collect()
    }

    fn heights(layout: &PaneLayout) -> Vec<f64> {
        layout.panes().iter().map(|pane| pane.height).collect()
    }

    fn ends(spans: &[Span]) -> Vec<(f64, f64)> {
        spans.iter().map(|span| (span.start, span.end)).collect()
    }

    /// Pixels 0 to 400 from the top down.
    const CHART: Span = Span::new(0.0, 400.0);

    #[test]
    fn the_default_is_one_pane_with_a_fitted_right_axis() {
        let mut layout = PaneLayout::default();
        assert_eq!(
            layout.panes(),
            [pane(0, 1.0, &[1])],
            "one pane, one axis on the right"
        );
        assert_eq!(
            layout.add_pane(1, 1.0),
            Ok((PaneId(2), AxisId(3))),
            "new ids come after the default's"
        );
    }

    #[test]
    fn a_layout_checks_its_panes() {
        let cases = [
            (vec![], LayoutError::NoPanes, "no panes"),
            (vec![pane(1, 1.0, &[])], LayoutError::NoAxes, "no axes"),
            (vec![pane(1, 0.0, &[2])], LayoutError::InvalidHeight, "0"),
            (vec![pane(1, -1.0, &[2])], LayoutError::InvalidHeight, "-1"),
            (
                vec![pane(1, f64::NAN, &[2])],
                LayoutError::InvalidHeight,
                "NaN",
            ),
            (
                vec![pane(1, f64::INFINITY, &[2])],
                LayoutError::InvalidHeight,
                "infinite",
            ),
            (
                vec![pane(1, 1.0, &[2]), pane(1, 1.0, &[3])],
                LayoutError::DuplicatePane(PaneId(1)),
                "two panes with one id",
            ),
            (
                vec![pane(1, 1.0, &[2]), pane(3, 1.0, &[2])],
                LayoutError::DuplicateAxis(AxisId(2)),
                "an axis id in two panes",
            ),
            (
                vec![pane(1, 1.0, &[2, 2])],
                LayoutError::DuplicateAxis(AxisId(2)),
                "an axis id twice in a pane",
            ),
            (
                vec![pane(1, 1.0, &[2, 3, 2])],
                LayoutError::DuplicateAxis(AxisId(2)),
                "a repeat after another axis",
            ),
        ];
        for (panes, error, case) in cases {
            assert_eq!(PaneLayout::new(panes), Err(error), "{case}");
        }
        assert!(
            PaneLayout::new(vec![pane(1, 1.0, &[1])]).is_ok(),
            "a pane and an axis may share a number"
        );
    }

    #[test]
    fn a_saved_layout_builds_again() {
        let layout = three_panes();
        let mut rebuilt = PaneLayout::new(layout.panes().to_vec()).unwrap();
        assert_eq!(rebuilt, layout, "the same panes");
        assert_eq!(
            rebuilt.add_pane(0, 1.0),
            Ok((PaneId(32), AxisId(33))),
            "new ids come after the highest in use"
        );
    }

    #[test]
    fn panes_share_the_pixels_by_height() {
        let cases = [
            (
                CHART,
                vec![(0.0, 100.0), (100.0, 200.0), (200.0, 400.0)],
                "top down",
            ),
            (
                Span::new(400.0, 0.0),
                vec![(400.0, 300.0), (300.0, 200.0), (200.0, 0.0)],
                "bottom up",
            ),
            (
                Span::new(50.0, 50.0),
                vec![(50.0, 50.0), (50.0, 50.0), (50.0, 50.0)],
                "no height",
            ),
        ];
        for (pixels, expected, case) in cases {
            assert_eq!(ends(&three_panes().pane_spans(pixels)), expected, "{case}");
        }
        let thirds = PaneLayout::new(vec![
            pane(1, 1.0, &[2]),
            pane(3, 1.0, &[4]),
            pane(5, 1.0, &[6]),
        ])
        .unwrap();
        let spans = thirds.pane_spans(Span::new(0.0, 0.7));
        assert_eq!(
            spans.last().map(|span| span.end),
            Some(0.7),
            "the last pane ends at the chart's end, whatever the rounding"
        );
        assert_eq!(
            ends(&PaneLayout::default().pane_spans(CHART)),
            [(0.0, 400.0)],
            "one pane takes everything"
        );
    }

    #[test]
    fn one_panes_pixels() {
        let layout = three_panes();
        assert_eq!(
            layout.pane_span(PaneId(20), CHART),
            Some(Span::new(100.0, 200.0)),
            "the middle pane"
        );
        assert_eq!(layout.pane_span(PaneId(99), CHART), None, "no such pane");
    }

    #[test]
    fn the_pane_under_the_cursor() {
        let layout = three_panes();
        // (y, pane, case)
        let cases = [
            (0.0, Some(10), "the top edge"),
            (50.0, Some(10), "inside the top pane"),
            (100.0, Some(10), "a shared edge belongs to the pane above"),
            (100.5, Some(20), "just below it"),
            (250.0, Some(30), "the bottom pane"),
            (400.0, Some(30), "the bottom edge"),
            (-0.5, None, "above the chart"),
            (400.5, None, "below the chart, over the time axis"),
            (f64::NAN, None, "NaN"),
        ];
        for (y, expected, case) in cases {
            assert_eq!(layout.pane_at(y, CHART).map(|id| id.0), expected, "{case}");
        }
        assert_eq!(
            layout.pane_at(350.0, Span::new(400.0, 0.0)).map(|id| id.0),
            Some(10),
            "panes stacked bottom up"
        );
    }

    #[test]
    fn panes_are_added_where_asked() {
        let mut layout = three_panes();
        assert_eq!(
            layout.add_pane(1, 2.0),
            Ok((PaneId(32), AxisId(33))),
            "fresh ids"
        );
        assert_eq!(ids(&layout), [10, 32, 20, 30], "at index 1");
        assert_eq!(
            layout.pane(PaneId(32)),
            Some(&pane(32, 2.0, &[33])),
            "with its height and one fitted axis on the right"
        );
        assert_eq!(
            layout.add_pane(99, 1.0),
            Ok((PaneId(34), AxisId(35))),
            "past the bottom"
        );
        assert_eq!(ids(&layout), [10, 32, 20, 30, 34], "at the bottom");
        let before = layout.clone();
        assert_eq!(
            layout.add_pane(0, 0.0),
            Err(LayoutError::InvalidHeight),
            "a bad height"
        );
        assert_eq!(
            layout.panes(),
            before.panes(),
            "a failed add changes nothing"
        );
    }

    #[test]
    fn a_removed_pane_goes_back() {
        let mut layout = three_panes();
        let before = layout.clone();
        let (index, removed) = layout.remove_pane(PaneId(20)).unwrap();
        assert_eq!(
            (index, &removed),
            (1, &pane(20, 1.0, &[21, 22])),
            "the index and the pane"
        );
        assert_eq!(ids(&layout), [10, 30], "the rest keep their order");
        assert_eq!(layout.axis(AxisId(21)), None, "its axes go with it");
        assert_eq!(layout.insert_pane(index, removed), Ok(()), "put back");
        assert_eq!(layout, before, "as it was");
    }

    #[test]
    fn ids_of_removed_panes_are_not_reused() {
        let mut layout = PaneLayout::default();
        let (id, _) = layout.add_pane(1, 1.0).unwrap();
        layout.remove_pane(id).unwrap();
        assert_eq!(
            layout.add_pane(1, 1.0),
            Ok((PaneId(4), AxisId(5))),
            "after 2 and 3"
        );
    }

    #[test]
    fn removing_a_pane_can_fail() {
        let mut layout = three_panes();
        assert_eq!(
            layout.remove_pane(PaneId(99)),
            Err(LayoutError::NoSuchPane(PaneId(99))),
            "no such pane"
        );
        let mut one = PaneLayout::default();
        assert_eq!(
            one.remove_pane(PaneId(0)),
            Err(LayoutError::NoPanes),
            "the only pane"
        );
        assert_eq!(one, PaneLayout::default(), "still there");
        layout.remove_pane(PaneId(10)).unwrap();
        layout.remove_pane(PaneId(30)).unwrap();
        assert_eq!(
            layout.remove_pane(PaneId(20)),
            Err(LayoutError::NoPanes),
            "the last of three"
        );
    }

    #[test]
    fn inserting_a_pane_checks_it() {
        let mut layout = three_panes();
        let cases = [
            (
                pane(40, 0.0, &[41]),
                LayoutError::InvalidHeight,
                "a bad height",
            ),
            (pane(40, 1.0, &[]), LayoutError::NoAxes, "no axes"),
            (
                pane(20, 1.0, &[41]),
                LayoutError::DuplicatePane(PaneId(20)),
                "a pane id in use",
            ),
            (
                pane(40, 1.0, &[22]),
                LayoutError::DuplicateAxis(AxisId(22)),
                "an axis id in use",
            ),
        ];
        for (new, error, case) in cases {
            assert_eq!(layout.insert_pane(0, new), Err(error), "{case}");
            assert_eq!(layout, three_panes(), "{case} changes nothing");
        }
        layout.insert_pane(0, pane(100, 1.0, &[200])).unwrap();
        assert_eq!(
            layout.add_axis(PaneId(100), AxisSide::Left),
            Ok(AxisId(201)),
            "ids continue after an inserted one"
        );
    }

    #[test]
    fn panes_move_and_move_back() {
        let mut layout = three_panes();
        // (pane, index, index it had, order after, case)
        let cases = [
            (30, 0, 2, [30, 10, 20], "bottom to top"),
            (30, 1, 0, [10, 30, 20], "down one"),
            (10, 99, 0, [30, 20, 10], "past the bottom"),
            (20, 1, 1, [30, 20, 10], "where it is"),
        ];
        for (id, to, from, order, case) in cases {
            assert_eq!(layout.move_pane(PaneId(id), to), Ok(from), "{case}");
            assert_eq!(ids(&layout), order, "{case}");
        }
        assert_eq!(
            layout.move_pane(PaneId(99), 0),
            Err(LayoutError::NoSuchPane(PaneId(99))),
            "no such pane"
        );
        let mut moved = three_panes();
        let from = moved.move_pane(PaneId(10), 2).unwrap();
        moved.move_pane(PaneId(10), from).unwrap();
        assert_eq!(moved, three_panes(), "a move back undoes a move");
    }

    #[test]
    fn set_height_returns_the_old_one() {
        let mut layout = three_panes();
        assert_eq!(
            layout.set_height(PaneId(20), 3.0),
            Ok(1.0),
            "the old height"
        );
        assert_eq!(heights(&layout), [1.0, 3.0, 2.0], "only that pane");
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(
                layout.set_height(PaneId(20), bad),
                Err(LayoutError::InvalidHeight),
                "height {bad}"
            );
        }
        assert_eq!(
            layout.set_height(PaneId(99), 1.0),
            Err(LayoutError::NoSuchPane(PaneId(99))),
            "no such pane"
        );
        assert_eq!(heights(&layout), [1.0, 3.0, 2.0], "failures change nothing");
    }

    #[test]
    fn dragging_a_divider_resizes_the_panes_beside_it() {
        // Heights 1, 1 and 2 on 400 pixels: 100, 100 and 200 pixels.
        // (pane above, pixels to move, chart, heights after, case); the
        // bottom pane has no divider below, and a pane stops 20 pixels from
        // the next divider. The lower pane gets what is left of the pair, 2 - 1.8 in floats.
        let top_up = Span::new(400.0, 0.0);
        let half = Span::new(0.0, 200.0);
        let lower = Span::new(100.0, 500.0);
        let flat = Span::new(9.0, 9.0);
        let cases = [
            (10, 50.0, CHART, [1.5, 0.5, 2.0], "down 50 pixels"),
            (10, -30.0, CHART, [0.7, 1.3, 2.0], "up 30 pixels"),
            (20, 50.0, CHART, [1.0, 1.5, 1.5], "the second divider"),
            (
                10,
                500.0,
                CHART,
                [1.8, 2.0 - 1.8, 2.0],
                "stops above the next",
            ),
            (10, -500.0, CHART, [0.2, 1.8, 2.0], "stops below the top"),
            (
                10,
                50.0,
                top_up,
                [1.5, 0.5, 2.0],
                "a span from the bottom up",
            ),
            (10, 25.0, half, [1.5, 0.5, 2.0], "half the pixels"),
            (10, 50.0, lower, [1.5, 0.5, 2.0], "a chart below the top"),
            (30, 50.0, CHART, [1.0, 1.0, 2.0], "the bottom pane"),
            (10, f64::NAN, CHART, [1.0, 1.0, 2.0], "NaN"),
            (10, f64::INFINITY, CHART, [1.0, 1.0, 2.0], "infinite"),
            (10, 50.0, flat, [1.0, 1.0, 2.0], "a chart with no height"),
        ];
        for (above, by, chart, expected, case) in cases {
            let before = three_panes();
            let mut layout = before.clone();
            let moved = layout.move_divider(PaneId(above), by, chart, 20.0).unwrap();
            assert_eq!(heights(&layout), expected, "{case}");
            assert_eq!(
                moved.is_some(),
                heights(&layout) != heights(&before),
                "{case}: says whether it moved"
            );
            for (id, height) in moved.into_iter().flatten() {
                layout.set_height(id, height).unwrap();
            }
            assert_eq!(layout, before, "{case}: set back");
        }
    }

    #[test]
    fn dragging_a_divider_keeps_the_pair_share() {
        // Thirds don't divide evenly into pixels, so heights recomputed from pixels would
        // drift away from a total of 2.
        let mut layout = three_panes();
        for by in [33.3, -71.9, 12.7, 5.1, -40.0, 66.6, -0.3] {
            layout.move_divider(PaneId(10), by, CHART, 20.0).unwrap();
        }
        let [upper, lower, last] = heights(&layout)[..] else {
            panic!("three panes");
        };
        assert_eq!(upper + lower, 2.0, "the pair");
        assert_eq!(last, 2.0, "the pane below");
    }

    #[test]
    fn heights_that_add_up_to_infinity_are_refused() {
        let huge = f64::MAX;
        assert_eq!(
            PaneLayout::new(vec![pane(1, huge, &[2]), pane(3, huge, &[4])]),
            Err(LayoutError::InvalidHeight),
            "a saved layout"
        );
        let mut layout = PaneLayout::new(vec![pane(1, huge, &[2]), pane(3, 1.0, &[4])]).unwrap();
        let before = layout.clone();
        assert_eq!(
            layout.add_pane(0, huge),
            Err(LayoutError::InvalidHeight),
            "a new pane"
        );
        assert_eq!(
            layout.set_height(PaneId(3), huge),
            Err(LayoutError::InvalidHeight),
            "a new height"
        );
        assert_eq!(layout, before, "failures change nothing");
        assert_eq!(
            layout.set_height(PaneId(1), huge),
            Ok(huge),
            "the same height again fits"
        );
        let big = 1e200;
        assert!(
            PaneLayout::new(vec![pane(1, big, &[2]), pane(3, big, &[4])]).is_ok(),
            "large heights with a finite total"
        );
    }

    #[test]
    fn ids_run_out_without_being_reused() {
        let last = u64::MAX - 1;
        assert_eq!(
            PaneLayout::new(vec![pane(u64::MAX, 1.0, &[1])]),
            Err(LayoutError::OutOfIds),
            "a pane at the last id"
        );
        assert_eq!(
            PaneLayout::new(vec![pane(1, 1.0, &[u64::MAX])]),
            Err(LayoutError::OutOfIds),
            "an axis at the last id"
        );
        let mut layout = PaneLayout::new(vec![pane(1, 1.0, &[last])]).unwrap();
        let before = layout.clone();
        assert_eq!(layout.add_pane(0, 1.0), Err(LayoutError::OutOfIds), "pane");
        assert_eq!(
            layout.add_axis(PaneId(1), AxisSide::Left),
            Err(LayoutError::OutOfIds),
            "axis"
        );
        assert_eq!(
            layout.insert_axis(PaneId(1), 0, axis(u64::MAX)),
            Err(LayoutError::OutOfIds),
            "an axis put back at the last id"
        );
        assert_eq!(layout, before, "failures change nothing");
        let mut layout = PaneLayout::new(vec![pane(1, 1.0, &[last - 2])]).unwrap();
        assert_eq!(
            layout.add_pane(0, 1.0),
            Ok((PaneId(last - 1), AxisId(last))),
            "the last two ids"
        );
    }

    #[test]
    fn a_divider_stays_if_the_panes_are_too_small() {
        let mut layout = three_panes();
        assert_eq!(
            layout.move_divider(PaneId(10), 10.0, CHART, 100.0),
            Ok(None),
            "both at the minimum already"
        );
        assert_eq!(
            layout.move_divider(PaneId(10), 10.0, CHART, 101.0),
            Ok(None),
            "both below the minimum"
        );
        assert_eq!(heights(&layout), [1.0, 1.0, 2.0], "nothing moved");
        // The second pair has 100 and 200 pixels: just room for both at 150.
        assert_eq!(
            layout.move_divider(PaneId(20), 10.0, CHART, 150.0),
            Ok(Some([(PaneId(20), 1.0), (PaneId(30), 2.0)])),
            "room for both at the minimum"
        );
        assert_eq!(heights(&layout), [1.0, 1.5, 1.5], "both at the minimum");
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(
                layout.move_divider(PaneId(10), 10.0, CHART, bad),
                Err(LayoutError::InvalidHeight),
                "minimum {bad}"
            );
        }
        assert_eq!(
            layout.move_divider(PaneId(99), 10.0, CHART, 1.0),
            Err(LayoutError::NoSuchPane(PaneId(99))),
            "no such pane"
        );
    }

    #[test]
    fn axes_are_added_removed_and_put_back() {
        let mut layout = three_panes();
        assert_eq!(
            layout.add_axis(PaneId(10), AxisSide::Hidden),
            Ok(AxisId(32)),
            "a fresh id"
        );
        let added = YAxis {
            id: AxisId(32),
            side: AxisSide::Hidden,
            y: YRange::Auto,
            scale: AxisScale::Linear,
            margins: AxisMargins::default(),
        };
        assert_eq!(
            layout.pane(PaneId(10)).map(|pane| pane.axes.clone()),
            Some(vec![axis(11), added]),
            "after the pane's other axes"
        );
        assert_eq!(layout.pane_of(AxisId(32)), Some(PaneId(10)), "in pane 10");
        assert_eq!(layout.pane_of(AxisId(22)), Some(PaneId(20)), "in pane 20");
        assert_eq!(layout.pane_of(AxisId(99)), None, "no such axis");
        let before = layout.clone();
        let removed = layout.remove_axis(AxisId(11)).unwrap();
        assert_eq!(
            removed,
            (PaneId(10), 0, axis(11)),
            "its pane, index and axis"
        );
        assert_eq!(layout.axis(AxisId(11)), None, "gone");
        let (pane, index, old) = removed;
        assert_eq!(layout.insert_axis(pane, index, old), Ok(()), "put back");
        assert_eq!(layout, before, "as it was");
    }

    #[test]
    fn axis_edits_can_fail() {
        let mut layout = three_panes();
        assert_eq!(
            layout.remove_axis(AxisId(11)),
            Err(LayoutError::NoAxes),
            "a pane's last axis"
        );
        assert_eq!(
            layout.remove_axis(AxisId(99)),
            Err(LayoutError::NoSuchAxis(AxisId(99))),
            "no such axis"
        );
        assert_eq!(
            layout.add_axis(PaneId(99), AxisSide::Left),
            Err(LayoutError::NoSuchPane(PaneId(99))),
            "no such pane to add to"
        );
        assert_eq!(
            layout.insert_axis(PaneId(10), 0, axis(31)),
            Err(LayoutError::DuplicateAxis(AxisId(31))),
            "an id in another pane"
        );
        assert_eq!(
            layout.insert_axis(PaneId(99), 0, axis(50)),
            Err(LayoutError::NoSuchPane(PaneId(99))),
            "no such pane to insert into"
        );
        assert_eq!(
            layout.set_axis(axis(99)),
            Err(LayoutError::NoSuchAxis(AxisId(99))),
            "no such axis to set"
        );
        assert_eq!(
            layout.set_axis_scale(AxisId(99), AxisScale::Log),
            Err(LayoutError::NoSuchAxis(AxisId(99))),
            "no such axis to put on a scale"
        );
        assert_eq!(layout, three_panes(), "failures change nothing");
    }

    #[test]
    fn insert_axis_puts_it_at_the_index() {
        let mut layout = three_panes();
        layout.insert_axis(PaneId(20), 1, axis(40)).unwrap();
        layout.insert_axis(PaneId(20), 99, axis(41)).unwrap();
        let order: Vec<u64> = layout
            .pane(PaneId(20))
            .map(|pane| pane.axes.iter().map(|one| one.id.0).collect())
            .unwrap_or_default();
        assert_eq!(order, [21, 40, 22, 41], "at 1, then past the end");
        assert_eq!(
            layout.add_pane(0, 1.0),
            Ok((PaneId(42), AxisId(43))),
            "ids continue after an inserted axis"
        );
    }

    #[test]
    fn set_axis_returns_the_old_one() {
        let mut layout = three_panes();
        let fixed = YAxis {
            id: AxisId(22),
            side: AxisSide::Left,
            y: YRange::Fixed(Span::new(0.0, 100.0)),
            scale: AxisScale::Linear,
            margins: AxisMargins::default(),
        };
        assert_eq!(layout.set_axis(fixed), Ok(axis(22)), "the old axis");
        assert_eq!(layout.axis(AxisId(22)), Some(&fixed), "the new one");
        assert_eq!(
            layout.axis(AxisId(21)),
            Some(&axis(21)),
            "its neighbour stays"
        );
    }

    #[test]
    fn set_axis_scale_returns_the_old_scale() {
        let mut layout = three_panes();
        let log = YAxis {
            scale: AxisScale::Log,
            ..axis(22)
        };
        assert_eq!(
            layout.set_axis_scale(AxisId(22), AxisScale::Log),
            Ok(AxisScale::Linear),
            "the old scale"
        );
        assert_eq!(
            layout.axis(AxisId(22)),
            Some(&log),
            "only the scale changed"
        );
        assert_eq!(
            layout.axis(AxisId(21)),
            Some(&axis(21)),
            "its neighbour stays"
        );
        assert_eq!(
            layout.set_axis_scale(AxisId(22), AxisScale::Linear),
            Ok(AxisScale::Log),
            "setting the old scale back takes the edit back"
        );
        assert_eq!(layout, three_panes(), "as it was");
    }

    #[test]
    fn a_log_axis_refuses_a_fixed_range_it_cant_map() {
        let mut layout = three_panes();
        let fixed = |start: f64, end: f64, scale: AxisScale| YAxis {
            y: YRange::Fixed(Span::new(start, end)),
            scale,
            ..axis(22)
        };
        let unmappable = [
            (0.0, 100.0),
            (10.0, -1.0),
            (f64::NAN, 10.0),
            (1.0, f64::NAN),
            (1.0, f64::INFINITY),
        ];
        for (start, end) in unmappable {
            assert_eq!(
                layout.set_axis(fixed(start, end, AxisScale::Log)),
                Err(LayoutError::NotPositive(AxisId(22))),
                "a log axis from {start} to {end}"
            );
            layout
                .set_axis(fixed(start, end, AxisScale::Linear))
                .unwrap();
            assert_eq!(
                layout.set_axis_scale(AxisId(22), AxisScale::Log),
                Err(LayoutError::NotPositive(AxisId(22))),
                "a linear axis from {start} to {end} switched to log"
            );
            assert_eq!(
                layout.axis(AxisId(22)).map(|axis| axis.scale),
                Some(AxisScale::Linear),
                "a refusal changes nothing"
            );
        }
        let positive = fixed(0.5, 100.0, AxisScale::Log);
        assert_eq!(
            layout.set_axis(positive).map(|_| ()),
            Ok(()),
            "a fixed range above zero"
        );
        assert_eq!(
            layout.set_axis_scale(AxisId(22), AxisScale::Linear),
            Ok(AxisScale::Log),
            "back to linear"
        );
        layout
            .set_axis(fixed(0.0, 100.0, AxisScale::Linear))
            .unwrap();
        assert_eq!(
            layout.set_axis_scale(AxisId(22), AxisScale::Linear),
            Ok(AxisScale::Linear),
            "a linear axis takes any range"
        );
    }

    fn view(start: i64, end: i64) -> Viewport {
        Viewport::new(Timestamp(start), Timestamp(end)).unwrap()
    }

    #[test]
    fn values_map_through_their_own_axis() {
        // Price above, and RSI below on a fixed 0 to 100 scale.
        let mut layout = PaneLayout::default();
        let (rsi_pane, rsi) = layout.add_pane(1, 1.0).unwrap();
        let rsi_axis = YAxis {
            id: rsi,
            side: AxisSide::Right,
            y: YRange::Fixed(Span::new(0.0, 100.0)),
            scale: AxisScale::Linear,
            margins: AxisMargins::default(),
        };
        layout.set_axis(rsi_axis).unwrap();
        assert_eq!(
            layout.axis_pixels(AxisId(1), CHART),
            Some(Span::new(200.0, 0.0)),
            "the price is in the top pane, lowest value at the bottom"
        );
        assert_eq!(
            layout.axis_pixels(rsi, CHART),
            Some(Span::new(400.0, 200.0)),
            "the RSI is in the bottom pane"
        );
        assert_eq!(layout.axis_pixels(AxisId(99), CHART), None, "no such axis");

        let rsi_scale = LinearScale::new(
            rsi_axis.y_span(&view(0, 10), &[]).unwrap(),
            layout.axis_pixels(rsi, CHART).unwrap(),
        )
        .unwrap();
        assert_eq!(
            [0.0, 70.0, 100.0].map(|value| rsi_scale.pixel_of(value)),
            [400.0, 260.0, 200.0],
            "RSI 70 is 30% of the way down its pane"
        );

        // The crosshair at y = 260 is over the RSI pane and reads 70 there.
        assert_eq!(layout.pane_at(260.0, CHART), Some(rsi_pane), "over the RSI");
        assert_eq!(
            rsi_scale.value_at(260.0),
            70.0,
            "the value under the cursor"
        );
    }

    /// [`axis`] 22 with these margins.
    fn with_margins(top: f64, bottom: f64) -> YAxis {
        YAxis {
            margins: AxisMargins { top, bottom },
            ..axis(22)
        }
    }

    #[test]
    fn margins_leave_part_of_the_pane_free() {
        let mut layout = three_panes();
        // Axis 22's pane fills pixels 100 to 200, and its lowest value goes at the bottom.
        for (top, bottom, expected, case) in [
            (0.0, 0.0, Span::new(200.0, 100.0), "no margins"),
            (0.75, 0.0, Span::new(200.0, 175.0), "at the top"),
            (0.0, 0.25, Span::new(175.0, 100.0), "at the bottom"),
            (0.5, 0.25, Span::new(175.0, 150.0), "both"),
        ] {
            layout.set_axis(with_margins(top, bottom)).unwrap();
            assert_eq!(
                layout.axis_pixels(AxisId(22), CHART),
                Some(expected),
                "{case}"
            );
            assert_eq!(
                layout.axis_pixels(AxisId(21), CHART),
                Some(Span::new(200.0, 100.0)),
                "{case}: the pane's other axis"
            );
        }
    }

    #[test]
    fn invalid_margins_are_refused() {
        let refused = Err(LayoutError::InvalidMargins(AxisId(22)));
        for (top, bottom) in [
            (-0.1, 0.0),
            (0.0, -0.1),
            (1.0, 0.0),
            (0.5, 0.5),
            (0.25, 1.0),
            (f64::NAN, 0.0),
            (0.0, f64::NAN),
            (f64::INFINITY, 0.0),
        ] {
            let bad = with_margins(top, bottom);
            let mut layout = three_panes();
            assert_eq!(layout.set_axis(bad).map(drop), refused, "{top}, {bottom}");
            // Free the id, or the inserts would be refused as duplicates.
            layout.remove_axis(AxisId(22)).unwrap();
            let before = layout.clone();
            assert_eq!(
                layout.insert_axis(PaneId(20), 0, bad),
                refused,
                "inserted with {top}, {bottom}"
            );
            let pane = Pane {
                id: PaneId(40),
                height: 1.0,
                axes: vec![bad],
            };
            assert_eq!(
                layout.insert_pane(0, pane),
                refused,
                "in a pane with {top}, {bottom}"
            );
            assert_eq!(layout, before, "the refused inserts changed nothing");
        }
    }

    #[test]
    fn errors_explain_themselves() {
        let cases = [
            (LayoutError::NoPanes, "a chart needs at least one pane"),
            (LayoutError::NoAxes, "a pane needs at least one y-axis"),
            (
                LayoutError::InvalidHeight,
                "a height must be a finite number above zero",
            ),
            (
                LayoutError::DuplicatePane(PaneId(3)),
                "two panes have the id 3",
            ),
            (
                LayoutError::DuplicateAxis(AxisId(4)),
                "two axes have the id 4",
            ),
            (LayoutError::NoSuchPane(PaneId(5)), "no pane has the id 5"),
            (LayoutError::NoSuchAxis(AxisId(6)), "no axis has the id 6"),
            (
                LayoutError::NotPositive(AxisId(7)),
                "axis 7 can't be on a log scale with a fixed range that isn't above zero",
            ),
            (
                LayoutError::InvalidMargins(AxisId(8)),
                "axis 8's margins must be at least 0 and add up to less than 1",
            ),
        ];
        for (error, message) in cases {
            assert_eq!(error.to_string(), message, "message for {error:?}");
        }
    }
}
