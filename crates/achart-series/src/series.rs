//! The [`Series`] trait: what a series reads, and how it draws a frame (ADR 0065).

use achart_core::settings::{Settings, StaticSettingsSchema};
use achart_core::{Dataset, Schema, SchemaMismatch};
use achart_draw::{Command, Paint};
use achart_view::{AxisFit, Frame, Shape};
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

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
    /// The values a legend shows at the crosshair, in order. [`main_value`](Self::main_value)
    /// picks the one to show alone.
    pub legend: Vec<LegendValue>,
}

impl Bound {
    /// The legend value to show where a chart has room for only one, such as the corner readout.
    ///
    /// It is the value of the column named `close`, or the first value if the legend has no
    /// `close`: taking the first alone would give a candle's open. `None` if the legend is
    /// empty.
    ///
    /// A series plugin sets its main value the same way: it shows a `close`, or lists its main
    /// value first.
    #[must_use]
    pub fn main_value(&self) -> Option<&LegendValue> {
        self.legend
            .iter()
            .find(|value| value.column == "close")
            .or_else(|| self.legend.first())
    }

    /// Checks that `outputs`, the schemas of the outputs bound to the series' inputs in order,
    /// give what the series reads, with the rule a connection follows (DESIGN §6.2). A host
    /// checks after each bind and after each edit that changes the outputs' schemas, and draws
    /// no series that fails.
    ///
    /// # Errors
    ///
    /// [`Unfit::Inputs`] if the series reads another number of inputs than `outputs` holds,
    /// and [`Unfit::Input`] for the first output that doesn't satisfy its input's schema.
    pub fn check(&self, outputs: &[Schema]) -> Result<(), Unfit> {
        if outputs.len() != self.inputs.len() {
            return Err(Unfit::Inputs {
                reads: self.inputs.len(),
                outputs: outputs.len(),
            });
        }
        for (input, (output, needed)) in outputs.iter().zip(&self.inputs).enumerate() {
            output
                .satisfies(needed)
                .map_err(|mismatch| Unfit::Input { input, mismatch })?;
        }
        Ok(())
    }
}

/// Why the outputs bound to a series don't give what it reads, from [`Bound::check`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unfit {
    /// The series reads `reads` inputs, but `outputs` outputs are bound to it.
    Inputs {
        /// How many inputs the series reads.
        reads: usize,
        /// How many outputs are bound to the series.
        outputs: usize,
    },
    /// The output bound to input `input` lacks something the input needs.
    Input {
        /// The input, by its position in [`Bound::inputs`].
        input: usize,
        /// What the output lacks.
        mismatch: SchemaMismatch,
    },
}

impl fmt::Display for Unfit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Inputs { reads, outputs } => {
                let inputs = if *reads == 1 { "input" } else { "inputs" };
                let are = if *outputs == 1 {
                    "output is"
                } else {
                    "outputs are"
                };
                write!(
                    f,
                    "the series reads {reads} {inputs}, but {outputs} {are} bound to it"
                )
            }
            Self::Input { input, mismatch } => {
                write!(f, "the output bound to input {input} {mismatch}")
            }
        }
    }
}

impl core::error::Error for Unfit {}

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
