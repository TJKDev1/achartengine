//! The trendline: a segment between two chart points, with a handle at each end.

use achart_core::Timestamp;
use achart_draw::theme::{ColorToken, DashToken, LengthToken};
use achart_draw::{Color, Command, Paint, Point, Rect, Stroke};
use achart_view::Shape;
use alloc::vec;
use alloc::vec::Vec;
use core::convert::Infallible;
use rmp::decode::{self, Bytes};
use rmp::encode::{self, ByteBuf, ValueWriteError};

use crate::{ChartPoint, Created, Drag, Drawn, Frame, Look, Part, PartShape, Tool, ToolError};

/// The trendline tool. Its drawings are [`TrendlineState`]s.
///
/// A line is drawn in [`ColorToken::Drawing`], or in the colour its state holds, and in
/// [`ColorToken::DrawingSelected`] while it is selected. Its width is
/// [`LengthToken::DrawingWidth`].
///
/// Handle 0 is the end the user pressed first, handle 1 the other. A selected line shows its
/// handles as squares [`HANDLE_SIZE`](Self::HANDLE_SIZE) pixels wide, filled
/// [`ColorToken::HandleFill`] inside a [`HANDLE_OUTLINE`](Self::HANDLE_OUTLINE) border of
/// [`ColorToken::HandleOutline`]. The handles can be grabbed whether or not the line is
/// selected.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Trendline;

impl Trendline {
    /// The tool's kind, which the graph stores with its drawings.
    pub const KIND: &'static str = "trendline";

    /// The width of a handle's square, in pixels. A press grabs an end when it lands within
    /// half this size plus the editor's tolerance.
    pub const HANDLE_SIZE: f32 = 8.0;

    /// The width of the border around a handle's fill, in pixels. The fill is
    /// [`HANDLE_SIZE`](Self::HANDLE_SIZE) less twice this, so a theme can't set it: a border of 4
    /// pixels would leave no fill.
    pub const HANDLE_OUTLINE: f32 = 1.0;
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
            color: None,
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

    /// Draws nothing, and offers nothing to press, while an end has no pixel, as an end at or
    /// below zero has none on a log scale.
    fn draw(&self, state: &[u8], frame: &Frame, look: Look) -> Result<Drawn, ToolError> {
        let line = TrendlineState::decode(state)?;
        let ends = [frame.pixel_of(line.start), frame.pixel_of(line.end)];
        if !ends.iter().all(|end| end.y.is_finite()) {
            return Ok(Drawn {
                commands: Vec::new(),
                parts: Vec::new(),
            });
        }
        let color = match look {
            Look::Plain => line.plain_paint(),
            Look::Selected => ColorToken::DrawingSelected.into(),
        };
        let mut commands = vec![Command::Segments {
            stroke: Stroke {
                color,
                width: LengthToken::DrawingWidth.into(),
                dash: DashToken::Drawing.into(),
            },
            segments: vec![ends],
        }];
        match look {
            Look::Plain => {}
            Look::Selected => commands.extend(handles(ends)),
        }
        Ok(Drawn {
            commands,
            parts: hit_parts(ends),
        })
    }
}

/// A trendline's two ends and the colour the user gave it, which its tool saves as MessagePack.
///
/// The encoding is an array of the start's time (an integer of nanoseconds) and value (an
/// `f64`), then the end's, then the colour if there is one, as the unsigned integer
/// `0xRRGGBBAA`. A line without a colour is four items, so states saved before lines had colours
/// still read.
///
/// A reader ignores items after the fifth, so a later version can add fields at the end. Such a
/// version writes nil as the fifth item for a line without a colour. A reader from before
/// colours ignores the fifth item and draws the line in the theme's colour. [`decode`] keeps only
/// the fields it knows, so a line this version moves loses the fields a later version added.
///
/// [`decode`]: Self::decode
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrendlineState {
    /// The end the user pressed first, handle 0.
    pub start: ChartPoint,
    /// The other end, handle 1.
    pub end: ChartPoint,
    /// The colour the user picked for this line, which no theme changes. `None` draws it in
    /// [`ColorToken::Drawing`].
    pub color: Option<Color>,
}

impl TrendlineState {
    /// How many items the encoding's array holds without a colour.
    const POINT_FIELDS: u32 = 4;

    /// The state as MessagePack.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut bytes = ByteBuf::new();
        let fields = Self::POINT_FIELDS + u32::from(self.color.is_some());
        ignore_infallible_value(&encode::write_array_len(&mut bytes, fields));
        for point in [self.start, self.end] {
            ignore_infallible_value(&encode::write_sint(&mut bytes, point.time.0));
            ignore_infallible_value(&encode::write_f64(&mut bytes, point.value));
        }
        if let Some(color) = self.color {
            ignore_infallible_value(&encode::write_uint(&mut bytes, rgba(color).into()));
        }
        bytes.into_vec()
    }

    /// Reads a state that [`encode`](Self::encode) wrote.
    ///
    /// # Errors
    ///
    /// [`ToolError::Malformed`] if the bytes aren't an array of at least four items that start
    /// with an integer, an `f64`, an integer and an `f64`, or if a fifth item is neither a colour
    /// nor nil.
    pub fn decode(state: &[u8]) -> Result<Self, ToolError> {
        let mut reader = Reader {
            bytes: Bytes::new(state),
            total: state.len(),
        };
        let fields = reader.read("an array", decode::read_array_len)?;
        if fields < Self::POINT_FIELDS {
            return Err(ToolError::Malformed {
                expected: "an array of four items",
                at: 0,
            });
        }
        let start = reader.point()?;
        let end = reader.point()?;
        let color = if fields > Self::POINT_FIELDS {
            reader.color()?
        } else {
            None
        };
        Ok(Self { start, end, color })
    }

    /// The colour to draw the line in when it isn't selected.
    fn plain_paint(&self) -> Paint {
        self.color.map_or(ColorToken::Drawing.into(), Paint::Color)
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

/// The handles drawn on a selected trendline's `ends`: an outline square on each, then its fill
/// over the middle.
fn handles(ends: [Point; 2]) -> [Command; 2] {
    let squares = |size: f32| ends.iter().map(|&end| square(end, size)).collect();
    let fill_size = Trendline::HANDLE_SIZE - Trendline::HANDLE_OUTLINE - Trendline::HANDLE_OUTLINE;
    [
        Command::FillRects {
            color: ColorToken::HandleOutline.into(),
            rects: squares(Trendline::HANDLE_SIZE),
        },
        Command::FillRects {
            color: ColorToken::HandleFill.into(),
            rects: squares(fill_size),
        },
    ]
}

/// A square `size` pixels wide around `center`.
fn square(center: Point, size: f32) -> Rect {
    let half = size / 2.0;
    Rect {
        x: center.x - half,
        y: center.y - half,
        width: size,
        height: size,
    }
}

/// `color` as the integer `0xRRGGBBAA`.
fn rgba(color: Color) -> u32 {
    u32::from_be_bytes([color.r, color.g, color.b, color.a])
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

    /// A colour as the integer `0xRRGGBBAA`, or nil for none.
    fn color(&mut self) -> Result<Option<Color>, ToolError> {
        // A failed read leaves the reader where it was, so the colour is read from the same item.
        if self.read("nil", decode::read_nil).is_ok() {
            return Ok(None);
        }
        let [r, g, b, a] = self
            .read("a colour as 0xRRGGBBAA", decode::read_int::<u32, _>)?
            .to_be_bytes();
        Ok(Some(Color { r, g, b, a }))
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
