//! The [`Series`] trait: what a series reads, and how it draws a frame (ADR 0065).

use achart_core::settings::{Settings, StaticSettingsSchema};
use achart_core::{Dataset, Schema};
use achart_draw::{Command, Paint};
use achart_view::{AxisFit, Frame, Shape};
use alloc::string::String;
use alloc::vec::Vec;

use crate::SeriesError;

/// A kind of series, such as candles or a line, as the graph holds it: a function of its
/// settings, the datasets of its inputs and a frame (ADR 0065).
///
/// A series keeps nothing between calls. [`bind`](Self::bind) says what it reads, and
/// [`draw`](Self::draw) draws the rows of its inputs on a frame. A series plugin answers the
/// same two calls over the ABI, so a plugin build of a native series binds the same inputs and
/// draws the same commands and shapes, to the bit.
///
/// The first input is the main one, keyed by time; the others may be keyed by anything, as a
/// volume profile is keyed by price.
pub trait Series {
    /// The settings the series takes, which an app shows as a form (ADR 0040, ADR 0062).
    /// [`StaticSettingsSchema::defaults`] gives the settings it draws with until the user
    /// changes something.
    fn settings(&self) -> StaticSettingsSchema;

    /// What the series reads with `settings`: a schema for each input, what its axis fits, and
    /// the values its legend shows.
    ///
    /// # Errors
    ///
    /// [`SeriesError::Setting`] if a setting is missing or has another type.
    fn bind(&self, settings: &Settings) -> Result<Bound, SeriesError>;

    /// Draws the rows of `inputs`, one dataset for each input [`bind`](Self::bind) declared, on
    /// `frame`, and returns the commands and the shapes a pointer may hit.
    ///
    /// A series draws only the rows of its main input in the frame's x domain, and one past
    /// each end, so a line reaches the plot's edges. On a session-time frame, closed time takes
    /// no room, and rows merge by open time.
    ///
    /// # Errors
    ///
    /// [`SeriesError::Setting`] if a setting is missing or has another type,
    /// [`SeriesError::MissingInput`] if `inputs` has fewer datasets than `bind` declared, and
    /// the errors of reading a dataset, such as [`SeriesError::MissingColumn`].
    fn draw(
        &self,
        settings: &Settings,
        inputs: &[&Dataset],
        frame: &Frame,
    ) -> Result<Drawn, SeriesError>;
}

/// What a series reads, as [`Series::bind`] returns it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bound {
    /// A schema for each input, the main one first: the columns, key type and tags the input
    /// needs. The host checks each bound output against it as a connection is checked
    /// (DESIGN §6.2).
    pub inputs: Vec<Schema>,
    /// The columns the series' axis fits, and values it must include.
    pub fit: AxisFit,
    /// The values a legend shows at the crosshair, in order.
    pub legend: Vec<LegendValue>,
}

/// A value a legend shows for a series: a column of one of its inputs, with a label and a
/// paint.
#[derive(Clone, Debug, PartialEq)]
pub struct LegendValue {
    /// The input, by its position in [`Bound::inputs`].
    pub input: usize,
    /// The column's name in the input's dataset.
    pub column: String,
    /// What the legend writes before the value, such as `O` for a candle's open.
    pub label: String,
    /// The colour the legend writes the value in.
    pub paint: Paint,
}

/// What [`Series::draw`] drew.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Drawn {
    /// The commands, in draw order.
    pub commands: Vec<Command>,
    /// The shapes a pointer may hit, each naming a row of the main input.
    pub shapes: Vec<RowShape>,
}

/// A shape on screen and the row of the main input it shows.
///
/// A mark that merges several rows, such as a candle zoomed out, names the last of them, the
/// latest value it shows (ADR 0065).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowShape {
    /// The row of the main input.
    pub row: usize,
    /// Where it is, in pixels.
    pub shape: Shape,
}
