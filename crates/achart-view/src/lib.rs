//! View layer of AChartEngine: what places data on screen (ADR 0013).
//!
//! Today that is the scales, which map data values to pixels and back and choose the ticks an
//! axis shows, among them the [`SessionScale`] that leaves out the closed time between
//! [`Sessions`], the [`Viewport`], which says which keys are visible and fits the y range to
//! them, the [`ChartRange`], which says whether a chart follows new rows, the [`PaneLayout`], which stacks the chart's panes and gives each y-axis its pixels,
//! the [`ChartLayout`], which splits a window into charts and links their crosshairs and
//! symbols, the [`Crosshair`], which finds the row under the cursor and its values, and
//! [`pixel_columns`], which groups rows by pixel column so a series draws millions of them as a
//! few marks per column. A [`Frame`] holds the scales a drawing tool or a series draws with. An
//! [`AxisFit`] is what a series asks its axis to fit. A [`Locale`] writes the numbers and times
//! that tick labels and tooltips show, and [`hit_test`] finds the series row, drawing or handle
//! under a point.
//!
//! It is `no_std` + `alloc` under the same rules as `achart-core` (ADR 0002).

#![no_std]

extern crate alloc;

mod crosshair;
mod decimal;
mod detail;
mod fit;
mod format;
mod frame;
mod hit;
mod layout;
mod panes;
mod range;
mod readout;
mod scale;
mod session;
mod viewport;
mod zone;

pub use achart_core::{AxisId, DrawingId, PaneId, SeriesId};
pub use crosshair::{Crosshair, Snap};
pub use detail::{Extremes, PixelColumns, pixel_columns};
pub use fit::{AxisFit, AxisScale, FitColumn, SeriesFit};
pub use format::{
    Clock, ClockPrecision, DateOrder, Grouping, Locale, Notation, NumberFormat, TimeParts,
};
pub use frame::{ChartPoint, Frame, XScale, YScale};
pub use hit::{ControlId, Hit, HitShape, Shape, Target, hit_test};
pub use layout::{
    Area, Beside, Chart, ChartId, ChartLayout, ChartLayoutError, Direction, Divider, LayoutNode,
    LinkGroup, Place, Split, SplitChild, SplitId,
};
pub use panes::{AxisMargins, AxisSide, LayoutError, Pane, PaneLayout, YAxis};
pub use range::{ChartRange, Latest, LatestError};
pub use readout::{ChangeDirection, ChangeSince, Readout, ReadoutChange};
pub use scale::{
    BandScale, LinearScale, LogScale, ScaleError, SessionScale, Span, Tick, TimeScale,
};
pub use session::{Session, SessionError, Sessions};
pub use viewport::{Viewport, ViewportError, YRange};
pub use zone::{OffsetChange, ZoneError, ZoneOffsets};

/// Version of this crate, as set in `Cargo.toml`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
