//! The trendline: a segment between two chart points, with a handle at each end.

use achart_core::Timestamp;
use achart_draw::{Color, Command, Point, Rect, Stroke};
use achart_view::Shape;
use alloc::vec;
use alloc::vec::Vec;
use core::convert::Infallible;
use rmp::decode::{self, Bytes};
use rmp::encode::{self, ByteBuf, ValueWriteError};

use crate::{ChartPoint, Created, Drag, Drawn, Frame, Look, Part, PartShape, Tool, ToolError};

/// The trendline tool. Its drawings are [`TrendlineState`]s.
///
/// Handle 0 is the end the user pressed first, handle 1 the other. A selected line shows its
/// handles as squares [`HANDLE_SIZE`](Self::HANDLE_SIZE) pixels wide. The handles can be
/// grabbed whether or not the line is selected.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trendline {
    /// How the line looks. The handles are filled in its colour.
    pub stroke: Stroke,
}

impl Trendline {
    /// The tool's kind, which the graph stores with its drawings.
    pub const KIND: &'static str = "trendline";

    /// The width of a handle's square, in pixels. A press grabs an end when it lands within
    /// half this size plus the editor's tolerance.
    pub const HANDLE_SIZE: f32 = 8.0;
}

impl Default for Trendline {
    /// An orange line 2 pixels wide.
    fn default() -> Self {
        Self {
            stroke: Stroke {
                color: Color::rgb(255, 152, 0).into(),
                width: 2.0.into(),
            },
        }
    }
}

impl Tool for Trendline {
    fn kind(&self) -> &str {
        Self::KIND
    }

    /// A line with both ends at `at`, dragging the second.
    fn create(&self, at: Point, frame: &Frame) -> Result<Created, ToolError> {
        let point = frame.point_at(at);
        let state = TrendlineState {
            start: point,
            end: point,
        };
        Ok(Created {
            state: state.encode(),
            dragging: Part::Handle(1),
        })
    }

    /// Moves one end for a handle and both for the body, by the pointer's move in pixels.
    fn drag(&self, state: &[u8], drag: Drag, frame: &Frame) -> Result<Vec<u8>, ToolError> {
        let mut line = TrendlineState::decode(state)?;
        let moved = |point: &mut ChartPoint| *point = frame.moved(*point, drag.from, drag.to);
        match drag.part {
            Part::Body => {
                moved(&mut line.start);
                moved(&mut line.end);
            }
            Part::Handle(0) => moved(&mut line.start),
            Part::Handle(1) => moved(&mut line.end),
            Part::Handle(_) => return Err(ToolError::NoSuchPart(drag.part)),
        }
        Ok(line.encode())
    }

    fn draw(&self, state: &[u8], frame: &Frame, look: Look) -> Result<Drawn, ToolError> {
        let line = TrendlineState::decode(state)?;
        let ends = [frame.pixel_of(line.start), frame.pixel_of(line.end)];
        let mut commands = vec![Command::Segments {
            stroke: self.stroke,
            segments: vec![ends],
        }];
        match look {
            Look::Plain => {}
            Look::Selected => commands.push(Command::FillRects {
                color: self.stroke.color,
                rects: ends.iter().map(|&end| handle_square(end)).collect(),
            }),
        }
        Ok(Drawn {
            commands,
            parts: hit_parts(ends),
        })
    }
}

/// A trendline's two ends, which its tool saves as MessagePack.
///
/// The encoding is an array of the start's time (an integer of nanoseconds) and value (an
/// `f64`), then the end's. A reader ignores anything after the fourth item, so a later version
/// can add fields, such as a colour, at the end and still be read by this one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrendlineState {
    /// The end the user pressed first, handle 0.
    pub start: ChartPoint,
    /// The other end, handle 1.
    pub end: ChartPoint,
}

impl TrendlineState {
    /// How many items the encoding's array holds.
    const FIELDS: u32 = 4;

    /// The state as MessagePack.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut bytes = ByteBuf::new();
        ignore_infallible_value(&encode::write_array_len(&mut bytes, Self::FIELDS));
        for point in [self.start, self.end] {
            ignore_infallible_value(&encode::write_sint(&mut bytes, point.time.0));
            ignore_infallible_value(&encode::write_f64(&mut bytes, point.value));
        }
        bytes.into_vec()
    }

    /// Reads a state that [`encode`](Self::encode) wrote.
    ///
    /// # Errors
    ///
    /// [`ToolError::Malformed`] if the bytes aren't an array of at least four items that start
    /// with an integer, an `f64`, an integer and an `f64`.
    pub fn decode(state: &[u8]) -> Result<Self, ToolError> {
        let mut reader = Reader {
            bytes: Bytes::new(state),
            total: state.len(),
        };
        let fields = reader.read("an array", decode::read_array_len)?;
        if fields < Self::FIELDS {
            return Err(ToolError::Malformed {
                expected: "an array of four items",
                at: 0,
            });
        }
        let start = reader.point()?;
        let end = reader.point()?;
        Ok(Self { start, end })
    }
}

/// The shapes of a line between `ends`: its segment, then a disc on each end for its handles.
fn hit_parts(ends: [Point; 2]) -> Vec<PartShape> {
    let [start, end] = ends;
    let handle = |center| Shape::Disc {
        center,
        radius: Trendline::HANDLE_SIZE / 2.0,
    };
    vec![
        PartShape {
            part: Part::Body,
            shape: Shape::Segment(ends),
        },
        PartShape {
            part: Part::Handle(0),
            shape: handle(start),
        },
        PartShape {
            part: Part::Handle(1),
            shape: handle(end),
        },
    ]
}

/// The square drawn on a selected trendline's end.
fn handle_square(center: Point) -> Rect {
    let half = Trendline::HANDLE_SIZE / 2.0;
    Rect {
        x: center.x - half,
        y: center.y - half,
        width: Trendline::HANDLE_SIZE,
        height: Trendline::HANDLE_SIZE,
    }
}

/// A state being read, from the front.
struct Reader<'a> {
    bytes: Bytes<'a>,
    /// The state's full length, to give errors an offset.
    total: usize,
}

impl<'a> Reader<'a> {
    /// A time and a value.
    fn point(&mut self) -> Result<ChartPoint, ToolError> {
        let time = self.read("an integer time", decode::read_int)?;
        let value = self.read("an f64 value", decode::read_f64)?;
        Ok(ChartPoint {
            time: Timestamp(time),
            value,
        })
    }

    /// Runs an `rmp` read, and names `expected` and the offset if it fails.
    fn read<T, E>(
        &mut self,
        expected: &'static str,
        decode_one: impl FnOnce(&mut Bytes<'a>) -> Result<T, E>,
    ) -> Result<T, ToolError> {
        let at = self.total - self.bytes.remaining_slice().len();
        // A failed read may have moved past part of the value, so read a copy.
        let mut bytes = self.bytes;
        let value =
            decode_one(&mut bytes).map_err(|_wrong_value| ToolError::Malformed { expected, at })?;
        self.bytes = bytes;
        Ok(value)
    }
}

/// Discards the result of a write to a `ByteBuf`, which can't fail: its error type is
/// `Infallible`, so the error arm is empty. This stands in for `unwrap`, which library code may
/// not call.
fn ignore_infallible_value<T>(result: &Result<T, ValueWriteError<Infallible>>) {
    match result {
        Ok(_) => {}
        Err(
            ValueWriteError::InvalidMarkerWrite(never) | ValueWriteError::InvalidDataWrite(never),
        ) => match *never {},
    }
}

#[cfg(test)]
mod tests;
