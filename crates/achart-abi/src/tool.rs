//! The tool role's values: frames, drags, draw commands and hit shapes (ADR 0048).
//!
//! A tool plugin answers the three calls of `achart_tools::Tool` (ADR 0038). The requests and
//! responses that carry them are in the `message` module; this module writes and reads what
//! they hold, each value as the tools crate hands it to the editor. Each `write_` function is
//! followed by the `read_` function that reads what it wrote.

use achart_core::Timestamp;
use achart_draw::theme::{ColorToken, DashToken, FontToken, LengthToken, WeightToken};
use achart_draw::{
    Color, Command, Dash, DashPattern, Font, Length, Paint, Point, Rect, Stroke, Weight,
};
use achart_tools::{Created, Drag, Drawn, Look, Part, PartShape};
use achart_view::{
    Frame, LinearScale, LogScale, Session, SessionScale, Sessions, Shape, Span, TimeScale, XScale,
    YScale,
};
use alloc::vec::Vec;

use crate::DecodeError;
use crate::read::{Reader, malformed};
use crate::write::{
    F32_MARKER, FIXARRAY_2, FIXARRAY_4, Writer, array_len_bytes, str_bytes, uint_bytes,
};

/// Canonical and minimum wire bytes of a point (`[x, y]`), rectangle (`[x, y, w, h]`), segment
/// (`[a, b]`), and triangle (`[a, b, c]`).
pub(crate) const POINT_BYTES: usize = 11;
pub(crate) const RECT_BYTES: usize = 21;
pub(crate) const SEGMENT_BYTES: usize = 23;
const TRIANGLE_BYTES: usize = 34;

/// The tags of [`Command`]'s variants.
const FILL_RECTS: u64 = 0;
const FILL_TRIANGLES: u64 = 1;
const SEGMENTS: u64 = 2;
const POLYLINE: u64 = 3;
const TEXT: u64 = 4;
const CLIP: u64 = 5;
const STROKE_RECTS: u64 = 6;
const SHADOW: u64 = 7;

/// How deep clips may nest in a draw list a plugin sends. Each clip is a call deeper in the
/// decoder and the frontends, so the limit keeps a hostile list from running out of stack. A
/// widget tree needs a few levels, such as a scroll area in a panel in the host's clip.
pub const MAX_CLIP_DEPTH: usize = 32;

/// How many shadows one draw list a plugin sends may hold, inside its clips too. A frontend fills
/// up to 32 bands for each shadow, so a short command costs many fills, and a list of
/// thousands would stall the frame. A popover or a card draws its shadow in up to six pieces, to
/// leave out the control it opened from, so a card with an open list in it needs up to twelve.
pub const MAX_SHADOWS: usize = 32;

/// The tags of [`Shape`]'s variants.
const DISC: u64 = 0;
const SEGMENT_TAG: u8 = 1;
pub(crate) const RECT_TAG: u8 = 2;
const SEGMENT: u64 = SEGMENT_TAG as u64;
const RECT: u64 = RECT_TAG as u64;

/// The tags of the two forms of a [`Paint`], a [`Length`], a [`Weight`] or a [`Dash`]: a value,
/// or a theme token's name. A [`Font`] is always a token.
const VALUE: u64 = 0;
const TOKEN: u64 = 1;

/// The tags of the forms only a [`Paint`] has: a colour token raised some steps up the ladder of
/// surfaces, and a surface itself.
const RAISED: u64 = 2;
const SURFACE: u64 = 3;

/// The tags of [`Part`]'s variants.
const BODY: u64 = 0;
const HANDLE: u64 = 1;

/// The tags of [`XScale`]'s variants.
const TIME: u64 = 0;
const SESSION_TIME: u64 = 1;

/// The tags of [`YScale`]'s variants.
const LINEAR: u64 = 0;
const LOG: u64 = 1;

/// The tags of [`Look`]'s variants.
const PLAIN: u64 = 0;
const SELECTED: u64 = 1;

/// Writes a frame as `[x scale, y scale]`.
pub(crate) fn write_frame(writer: &mut Writer, frame: &Frame) {
    writer.array(2);
    write_x_scale(writer, &frame.x);
    let (tag, domain, pixels) = match frame.y {
        YScale::Linear(scale) => (LINEAR, scale.domain(), scale.pixels()),
        YScale::Log(scale) => (LOG, scale.domain(), scale.pixels()),
    };
    writer.array(3);
    writer.uint(tag);
    write_span(writer, domain);
    write_span(writer, pixels);
}

/// Reads a frame, building each scale with its constructor so its invariants hold.
pub(crate) fn read_frame(reader: &mut Reader<'_>) -> Result<Frame, DecodeError> {
    reader.fields(2, "a frame: an array of 2")?;
    Ok(Frame {
        x: read_x_scale(reader)?,
        y: read_y_scale(reader)?,
    })
}

/// Writes an x scale as `[0, start, end, pixels]` for a time scale, or
/// `[1, start, end, pixels, origin, sessions]` for a session-time scale, whose sessions are
/// `[open, close]` pairs and whose origin is the session time of the first one's open, 0 if
/// there are none.
fn write_x_scale(writer: &mut Writer, x: &XScale) {
    match x {
        XScale::Time(scale) => {
            writer.array(4);
            writer.uint(TIME);
            writer.int(scale.start().0);
            writer.int(scale.end().0);
            write_span(writer, scale.pixels());
        }
        XScale::Session(scale) => {
            let sessions = scale.sessions();
            writer.array(6);
            writer.uint(SESSION_TIME);
            writer.int(scale.start().0);
            writer.int(scale.end().0);
            write_span(writer, scale.pixels());
            writer.int(sessions.origin().unwrap_or(0));
            writer.array(sessions.iter().count());
            for session in sessions.iter() {
                writer.array(2);
                writer.int(session.open.0);
                writer.int(session.close.0);
            }
        }
    }
}

fn read_x_scale(reader: &mut Reader<'_>) -> Result<XScale, DecodeError> {
    const EXPECTED: &str = "an x scale: [0, start, end, pixels] or \
                            [1, start, end, pixels, origin, sessions], with a valid domain";
    let at = reader.at();
    let fields = reader.array(EXPECTED)?;
    let tag = reader.uint(EXPECTED)?;
    let start = Timestamp(reader.int(EXPECTED)?);
    let end = Timestamp(reader.int(EXPECTED)?);
    let pixels = read_span(reader)?;
    let scale = match (tag, fields) {
        (TIME, 4) => TimeScale::new(start, end, pixels).map(XScale::Time),
        (SESSION_TIME, 6) => {
            let sessions = read_sessions(reader)?;
            SessionScale::new(sessions, start, end, pixels).map(XScale::Session)
        }
        _ => return Err(malformed(EXPECTED, at)),
    };
    scale.map_err(|_invalid| malformed(EXPECTED, at))
}

/// Reads a session-time scale's `origin, sessions`.
fn read_sessions(reader: &mut Reader<'_>) -> Result<Sessions, DecodeError> {
    const EXPECTED: &str = "sessions: an origin at or before the first open, or 0 without \
                            sessions, then [open, close] pairs in order, each closing after it \
                            opens";
    let at = reader.at();
    let origin = reader.int(EXPECTED)?;
    let len = reader.array(EXPECTED)?;
    let mut sessions = reader.vec_for(len);
    for _ in 0..len {
        reader.fields(2, EXPECTED)?;
        sessions.push(Session {
            open: Timestamp(reader.int(EXPECTED)?),
            close: Timestamp(reader.int(EXPECTED)?),
        });
    }
    // A list without sessions has no origin, and writes 0: one form for each scale.
    if sessions.is_empty() && origin != 0 {
        return Err(malformed(EXPECTED, at));
    }
    Sessions::with_origin(sessions, origin).map_err(|_invalid| malformed(EXPECTED, at))
}

fn read_y_scale(reader: &mut Reader<'_>) -> Result<YScale, DecodeError> {
    const EXPECTED: &str = "a y scale: [0 or 1, domain, pixels] with a valid domain";
    let at = reader.at();
    reader.fields(3, EXPECTED)?;
    let tag = reader.uint(EXPECTED)?;
    let domain = read_span(reader)?;
    let pixels = read_span(reader)?;
    let scale = match tag {
        LINEAR => LinearScale::new(domain, pixels).map(YScale::Linear),
        LOG => LogScale::new(domain, pixels).map(YScale::Log),
        _ => return Err(malformed(EXPECTED, at)),
    };
    scale.map_err(|_invalid| malformed(EXPECTED, at))
}

fn write_span(writer: &mut Writer, span: Span) {
    writer.array(2);
    writer.f64(span.start);
    writer.f64(span.end);
}

fn read_span(reader: &mut Reader<'_>) -> Result<Span, DecodeError> {
    const EXPECTED: &str = "a span: an array of 2 f64s";
    reader.fields(2, EXPECTED)?;
    Ok(Span::new(reader.f64(EXPECTED)?, reader.f64(EXPECTED)?))
}

/// Writes a drag as `[part, from: point, to: point]`.
pub(crate) fn write_drag(writer: &mut Writer, drag: &Drag) {
    writer.array(3);
    write_part(writer, drag.part);
    write_point(writer, drag.from);
    write_point(writer, drag.to);
}

pub(crate) fn read_drag(reader: &mut Reader<'_>) -> Result<Drag, DecodeError> {
    reader.fields(3, "a drag: an array of 3")?;
    Ok(Drag {
        part: read_part(reader)?,
        from: read_point(reader)?,
        to: read_point(reader)?,
    })
}

/// Writes a look as `0` plain or `1` selected.
pub(crate) fn write_look(writer: &mut Writer, look: Look) {
    writer.uint(match look {
        Look::Plain => PLAIN,
        Look::Selected => SELECTED,
    });
}

pub(crate) fn read_look(reader: &mut Reader<'_>) -> Result<Look, DecodeError> {
    const EXPECTED: &str = "a look: 0 or 1";
    let at = reader.at();
    match reader.uint(EXPECTED)? {
        PLAIN => Ok(Look::Plain),
        SELECTED => Ok(Look::Selected),
        _ => Err(malformed(EXPECTED, at)),
    }
}

/// Writes `state: bin, dragging: part` into the caller's array.
pub(crate) fn write_created(writer: &mut Writer, created: &Created) {
    write_bin(writer, &created.state);
    write_part(writer, created.dragging);
}

pub(crate) fn read_created(reader: &mut Reader<'_>) -> Result<Created, DecodeError> {
    Ok(Created {
        state: reader.bin("a drawing's state: a bin")?.to_vec(),
        dragging: read_part(reader)?,
    })
}

/// Writes `commands: [command, ...], parts: [part shape, ...]` into the caller's array.
pub(crate) fn write_drawn(writer: &mut Writer, drawn: &Drawn) {
    writer.array(drawn.commands.len());
    for command in &drawn.commands {
        write_command(writer, command);
    }
    writer.array(drawn.parts.len());
    for &part in &drawn.parts {
        write_part_shape(writer, part);
    }
}

pub(crate) fn read_drawn(reader: &mut Reader<'_>) -> Result<Drawn, DecodeError> {
    Ok(Drawn {
        commands: read_commands(reader)?,
        parts: read_list(reader, "a drawing's parts: an array", read_part_shape)?,
    })
}

/// Writes a part's shape as `[part, shape]`.
fn write_part_shape(writer: &mut Writer, part: PartShape) {
    writer.array(2);
    write_part(writer, part.part);
    write_shape(writer, part.shape);
}

fn read_part_shape(reader: &mut Reader<'_>) -> Result<PartShape, DecodeError> {
    reader.fields(2, "a part's shape: [part, shape]")?;
    Ok(PartShape {
        part: read_part(reader)?,
        shape: read_shape(reader)?,
    })
}

/// Writes a drawing's state as a `bin`.
pub(crate) fn write_bin(writer: &mut Writer, bytes: &[u8]) {
    writer.bin_len(bytes.len());
    writer.raw(bytes);
}

fn write_part(writer: &mut Writer, part: Part) {
    match part {
        Part::Body => {
            writer.array(1);
            writer.uint(BODY);
        }
        Part::Handle(handle) => {
            writer.array(2);
            writer.uint(HANDLE);
            writer.uint(handle as u64);
        }
    }
}

fn read_part(reader: &mut Reader<'_>) -> Result<Part, DecodeError> {
    const EXPECTED: &str = "a part: [0] for the body or [1, handle]";
    let at = reader.at();
    let fields = reader.array(EXPECTED)?;
    let tag = reader.uint(EXPECTED)?;
    match (tag, fields) {
        (BODY, 1) => Ok(Part::Body),
        (HANDLE, 2) => {
            let handle = reader.uint(EXPECTED)?;
            let handle = usize::try_from(handle).map_err(|_overflow| malformed(EXPECTED, at))?;
            Ok(Part::Handle(handle))
        }
        _ => Err(malformed(EXPECTED, at)),
    }
}

pub(crate) fn write_command(writer: &mut Writer, command: &Command) {
    match command {
        Command::FillRects { color, rects } => {
            write_head(writer, 3, FILL_RECTS);
            write_paint(writer, *color);
            write_rects(writer, rects);
        }
        Command::FillTriangles { color, triangles } => {
            write_head(writer, 3, FILL_TRIANGLES);
            write_paint(writer, *color);
            writer.array(triangles.len());
            for triangle in triangles {
                write_points(writer, triangle);
            }
        }
        Command::Segments { stroke, segments } => {
            write_head(writer, 3, SEGMENTS);
            write_stroke(writer, *stroke);
            writer.array(segments.len());
            for &segment in segments {
                write_segment(writer, segment);
            }
        }
        Command::Polyline { stroke, points } => {
            write_head(writer, 3, POLYLINE);
            write_stroke(writer, *stroke);
            write_points(writer, points);
        }
        Command::StrokeRects { stroke, rects } => {
            write_head(writer, 3, STROKE_RECTS);
            write_stroke(writer, *stroke);
            write_rects(writer, rects);
        }
        Command::Text {
            origin,
            content,
            size,
            color,
            font,
            weight,
        } => write_text(writer, (*origin, content), *size, *color, (font, *weight)),
        Command::Shadow {
            rect,
            radius,
            color,
            offset,
            blur,
        } => write_shadow(writer, *rect, *color, [*radius, *offset, *blur]),
        Command::Clip {
            offset,
            rect,
            commands,
        } => write_clip(writer, *offset, *rect, commands),
    }
}

/// Writes the start of a command: an array of `fields`, the first of them its `tag`.
fn write_head(writer: &mut Writer, fields: usize, tag: u64) {
    writer.array(fields);
    writer.uint(tag);
}

/// Writes text as `[4, origin: point, content: str, size: length, color: paint, font, weight]`.
fn write_text(
    writer: &mut Writer,
    (origin, content): (Point, &str),
    size: Length,
    color: Paint,
    (font, weight): (&Font, Weight),
) {
    write_head(writer, 7, TEXT);
    write_point(writer, origin);
    writer.str(content);
    write_length(writer, size);
    write_paint(writer, color);
    write_font(writer, font);
    write_weight(writer, weight);
}

/// Writes a shadow as `[7, rect, radius: length, color: paint, offset: length, blur: length]`.
fn write_shadow(
    writer: &mut Writer,
    rect: Rect,
    color: Paint,
    [radius, offset, blur]: [Length; 3],
) {
    write_head(writer, 6, SHADOW);
    write_rect(writer, rect);
    write_length(writer, radius);
    write_paint(writer, color);
    write_length(writer, offset);
    write_length(writer, blur);
}

/// Writes a clip as `[5, offset: point, rect, [command, ...]]`.
fn write_clip(writer: &mut Writer, offset: Point, rect: Rect, commands: &[Command]) {
    writer.array(4);
    writer.uint(CLIP);
    write_point(writer, offset);
    write_rect(writer, rect);
    writer.array(commands.len());
    for command in commands {
        write_command(writer, command);
    }
}

/// Reads a list of draw commands, refusing one with more than [`MAX_SHADOWS`] shadows.
pub(crate) fn read_commands(reader: &mut Reader<'_>) -> Result<Vec<Command>, DecodeError> {
    const EXPECTED: &str = "draw commands: an array with at most 32 shadows";
    let at = reader.at();
    let commands = read_list(reader, "draw commands: an array", read_command)?;
    if shadows(&commands) > MAX_SHADOWS {
        return Err(malformed(EXPECTED, at));
    }
    Ok(commands)
}

/// How many shadows `commands` hold, inside their clips too.
fn shadows(commands: &[Command]) -> usize {
    commands
        .iter()
        .map(|command| match command {
            Command::Shadow { .. } => 1,
            Command::Clip { commands, .. } => shadows(commands),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Text { .. } => 0,
        })
        .fold(0, usize::saturating_add)
}

/// Reads a draw command.
pub(crate) fn read_command(reader: &mut Reader<'_>) -> Result<Command, DecodeError> {
    read_command_in(reader, 0)
}

/// Reads a command that sits inside `depth` clips.
fn read_command_in(reader: &mut Reader<'_>, depth: usize) -> Result<Command, DecodeError> {
    const EXPECTED: &str = "a draw command: tag 0 to 7, with its fields";
    let at = reader.at();
    let fields = reader.array(EXPECTED)?;
    let tag = reader.uint(EXPECTED)?;
    match (tag, fields) {
        (FILL_RECTS, 3) => Ok(Command::FillRects {
            color: read_paint(reader)?,
            rects: read_list_min_bytes(reader, "rectangles: an array", RECT_BYTES, read_rect)?,
        }),
        (FILL_TRIANGLES, 3) => Ok(Command::FillTriangles {
            color: read_paint(reader)?,
            triangles: read_list_min_bytes(
                reader,
                "triangles: an array",
                TRIANGLE_BYTES,
                read_points::<3>,
            )?,
        }),
        (SEGMENTS, 3) => Ok(Command::Segments {
            stroke: read_stroke(reader)?,
            segments: read_list_min_bytes(
                reader,
                "segments: an array",
                SEGMENT_BYTES,
                read_segment,
            )?,
        }),
        (POLYLINE, 3) => Ok(Command::Polyline {
            stroke: read_stroke(reader)?,
            points: read_list_min_bytes(reader, "points: an array", POINT_BYTES, read_point)?,
        }),
        (TEXT, 7) => Ok(Command::Text {
            origin: read_point(reader)?,
            content: reader.str("text: a str")?.into(),
            size: read_length(reader)?,
            color: read_paint(reader)?,
            font: read_font(reader)?,
            weight: read_weight(reader)?,
        }),
        (CLIP, 4) => read_clip(reader, depth + 1),
        (STROKE_RECTS, 3) => Ok(Command::StrokeRects {
            stroke: read_stroke(reader)?,
            rects: read_list_min_bytes(reader, "rectangles: an array", RECT_BYTES, read_rect)?,
        }),
        (SHADOW, 6) => Ok(Command::Shadow {
            rect: read_rect(reader)?,
            radius: read_length(reader)?,
            color: read_paint(reader)?,
            offset: read_length(reader)?,
            blur: read_length(reader)?,
        }),
        _ => Err(malformed(EXPECTED, at)),
    }
}

/// Reads a clip's fields. `depth` counts this clip and the clips around it.
fn read_clip(reader: &mut Reader<'_>, depth: usize) -> Result<Command, DecodeError> {
    const EXPECTED: &str = "a clip: at most 32 deep";
    if depth > MAX_CLIP_DEPTH {
        return Err(malformed(EXPECTED, reader.at()));
    }
    let offset = read_point(reader)?;
    let rect = read_rect(reader)?;
    let len = reader.array("a clip's commands: an array")?;
    let mut commands = reader.vec_for(len);
    for _ in 0..len {
        commands.push(read_command_in(reader, depth)?);
    }
    Ok(Command::Clip {
        offset,
        rect,
        commands,
    })
}

/// Reads an array whose items `read_item` reads.
pub(crate) fn read_list<T>(
    reader: &mut Reader<'_>,
    expected: &'static str,
    read_item: impl FnMut(&mut Reader<'_>) -> Result<T, DecodeError>,
) -> Result<Vec<T>, DecodeError> {
    read_list_min_bytes(reader, expected, size_of::<T>(), read_item)
}

/// Reads an array whose items each take at least `min_bytes` bytes on the wire.
#[inline]
pub(crate) fn read_list_min_bytes<T>(
    reader: &mut Reader<'_>,
    expected: &'static str,
    min_bytes: usize,
    mut read_item: impl FnMut(&mut Reader<'_>) -> Result<T, DecodeError>,
) -> Result<Vec<T>, DecodeError> {
    let len = reader.array(expected)?;
    let mut items = reader.vec_for_min_bytes(len, min_bytes);
    for _ in 0..len {
        items.push(read_item(reader)?);
    }
    Ok(items)
}

#[inline]
pub(crate) fn write_shape(writer: &mut Writer, shape: Shape) {
    match shape {
        Shape::Disc { center, radius } => {
            writer.array(3);
            writer.uint(DISC);
            write_point(writer, center);
            writer.f32(radius);
        }
        Shape::Segment([a, b]) => {
            let [ax0, ax1, ax2, ax3] = a.x.to_be_bytes();
            let [ay0, ay1, ay2, ay3] = a.y.to_be_bytes();
            let [bx0, bx1, bx2, bx3] = b.x.to_be_bytes();
            let [by0, by1, by2, by3] = b.y.to_be_bytes();
            writer.raw(&[
                FIXARRAY_2,
                SEGMENT_TAG,
                FIXARRAY_2,
                FIXARRAY_2,
                F32_MARKER,
                ax0,
                ax1,
                ax2,
                ax3,
                F32_MARKER,
                ay0,
                ay1,
                ay2,
                ay3,
                FIXARRAY_2,
                F32_MARKER,
                bx0,
                bx1,
                bx2,
                bx3,
                F32_MARKER,
                by0,
                by1,
                by2,
                by3,
            ]);
        }
        Shape::Rect(rect) => {
            let [x0, x1, x2, x3] = rect.x.to_be_bytes();
            let [y0, y1, y2, y3] = rect.y.to_be_bytes();
            let [w0, w1, w2, w3] = rect.width.to_be_bytes();
            let [h0, h1, h2, h3] = rect.height.to_be_bytes();
            writer.raw(&[
                FIXARRAY_2, RECT_TAG, FIXARRAY_4, F32_MARKER, x0, x1, x2, x3, F32_MARKER, y0, y1,
                y2, y3, F32_MARKER, w0, w1, w2, w3, F32_MARKER, h0, h1, h2, h3,
            ]);
        }
    }
}

#[inline]
pub(crate) fn read_shape(reader: &mut Reader<'_>) -> Result<Shape, DecodeError> {
    const EXPECTED: &str = "a hit shape: tag 0 to 2, with its fields";
    let at = reader.at();
    let fields = reader.array(EXPECTED)?;
    let tag = reader.uint(EXPECTED)?;
    match (tag, fields) {
        (DISC, 3) => Ok(Shape::Disc {
            center: read_point(reader)?,
            radius: reader.f32("a disc's radius: an f32")?,
        }),
        (SEGMENT, 2) => Ok(Shape::Segment(read_segment(reader)?)),
        (RECT, 2) => Ok(Shape::Rect(read_rect(reader)?)),
        _ => Err(malformed(EXPECTED, at)),
    }
}

/// Writes a paint as `[0, 0xRRGGBBAA]` for a colour, `[1, name: str]` for a token,
/// `[2, name: str, steps: uint]` for a raised token, or `[3, steps: uint]` for a surface.
pub(crate) fn write_paint(writer: &mut Writer, paint: Paint) {
    match paint {
        Paint::Color(color) => {
            writer.array(2);
            writer.uint(VALUE);
            writer.uint(u32::from_be_bytes([color.r, color.g, color.b, color.a]).into());
        }
        Paint::Token(token) => {
            writer.array(2);
            writer.uint(TOKEN);
            writer.str(token.name());
        }
        Paint::Raised(token, steps) => {
            writer.array(3);
            writer.uint(RAISED);
            writer.str(token.name());
            writer.uint(steps.into());
        }
        Paint::Surface(steps) => {
            writer.array(2);
            writer.uint(SURFACE);
            writer.uint(steps.into());
        }
    }
}

/// Reads a paint. A token name this build doesn't know is an error (ADR 0048), and so are a
/// host-only token, which only the host draws (ADR 0061), and a step count above 255.
pub(crate) fn read_paint(reader: &mut Reader<'_>) -> Result<Paint, DecodeError> {
    const EXPECTED: &str = "a paint: [0, 0xRRGGBBAA], [1, a colour token's name], \
                            [2, a colour token's name, steps] or [3, steps]";
    let at = reader.at();
    let fields = reader.array(EXPECTED)?;
    let token = |reader: &mut Reader<'_>| {
        ColorToken::from_name(reader.str(EXPECTED)?)
            .filter(|token| !token.is_host_only())
            .ok_or(malformed(EXPECTED, at))
    };
    let steps = |reader: &mut Reader<'_>| {
        u8::try_from(reader.uint(EXPECTED)?).map_err(|_overflow| malformed(EXPECTED, at))
    };
    match (reader.uint(EXPECTED)?, fields) {
        (VALUE, 2) => {
            let rgba = u32::try_from(reader.uint(EXPECTED)?)
                .map_err(|_overflow| malformed(EXPECTED, at))?;
            let [r, g, b, a] = rgba.to_be_bytes();
            Ok(Paint::Color(Color { r, g, b, a }))
        }
        (TOKEN, 2) => token(reader).map(Paint::Token),
        (RAISED, 3) => Ok(Paint::Raised(token(reader)?, steps(reader)?)),
        (SURFACE, 2) => steps(reader).map(Paint::Surface),
        _ => Err(malformed(EXPECTED, at)),
    }
}

/// Writes a length as `[0, pixels: f32]` or `[1, name: str]` for a token.
fn write_length(writer: &mut Writer, length: Length) {
    writer.array(2);
    match length {
        Length::Pixels(pixels) => {
            writer.uint(VALUE);
            writer.f32(pixels);
        }
        Length::Token(token) => {
            writer.uint(TOKEN);
            writer.str(token.name());
        }
    }
}

/// Reads a length. A token name this build doesn't know is an error (ADR 0048).
fn read_length(reader: &mut Reader<'_>) -> Result<Length, DecodeError> {
    const EXPECTED: &str = "a length: [0, pixels: f32] or [1, a length token's name]";
    let at = reader.at();
    reader.fields(2, EXPECTED)?;
    match reader.uint(EXPECTED)? {
        VALUE => Ok(Length::Pixels(reader.f32(EXPECTED)?)),
        TOKEN => LengthToken::from_name(reader.str(EXPECTED)?)
            .map(Length::Token)
            .ok_or(malformed(EXPECTED, at)),
        _ => Err(malformed(EXPECTED, at)),
    }
}

/// Writes a stroke as `[color: paint, width: length, dash]`.
fn write_stroke(writer: &mut Writer, stroke: Stroke) {
    writer.array(3);
    write_paint(writer, stroke.color);
    write_length(writer, stroke.width);
    write_dash(writer, stroke.dash);
}

/// Reads a stroke.
fn read_stroke(reader: &mut Reader<'_>) -> Result<Stroke, DecodeError> {
    reader.fields(3, "a stroke: [paint, length, dash]")?;
    Ok(Stroke {
        color: read_paint(reader)?,
        width: read_length(reader)?,
        dash: read_dash(reader)?,
    })
}

/// Writes a font as `[1, name: str]`.
pub(crate) fn write_font(writer: &mut Writer, font: &Font) {
    let token = font.token();
    writer.array(2);
    writer.uint(TOKEN);
    writer.str(token.name());
}

/// Reads a font. A token name this build doesn't know is an error (ADR 0048).
pub(crate) fn read_font(reader: &mut Reader<'_>) -> Result<Font, DecodeError> {
    const EXPECTED: &str = "a font: [1, a font token's name]";
    let at = reader.at();
    reader.fields(2, EXPECTED)?;
    match reader.uint(EXPECTED)? {
        TOKEN => FontToken::from_name(reader.str(EXPECTED)?)
            .map(Font::Token)
            .ok_or(malformed(EXPECTED, at)),
        _ => Err(malformed(EXPECTED, at)),
    }
}

/// Writes a weight as `[0, number: uint]` or `[1, name: str]` for a token.
pub(crate) fn write_weight(writer: &mut Writer, weight: Weight) {
    writer.array(2);
    match weight {
        Weight::Number(number) => {
            writer.uint(VALUE);
            writer.uint(number.into());
        }
        Weight::Token(token) => {
            writer.uint(TOKEN);
            writer.str(token.name());
        }
    }
}

/// Reads a weight. A token name this build doesn't know is an error (ADR 0048).
pub(crate) fn read_weight(reader: &mut Reader<'_>) -> Result<Weight, DecodeError> {
    const EXPECTED: &str = "a weight: [0, a number up to 65535] or [1, a weight token's name]";
    let at = reader.at();
    reader.fields(2, EXPECTED)?;
    match reader.uint(EXPECTED)? {
        VALUE => u16::try_from(reader.uint(EXPECTED)?)
            .map(Weight::Number)
            .map_err(|_overflow| malformed(EXPECTED, at)),
        TOKEN => WeightToken::from_name(reader.str(EXPECTED)?)
            .map(Weight::Token)
            .ok_or(malformed(EXPECTED, at)),
        _ => Err(malformed(EXPECTED, at)),
    }
}

/// Writes a dash as `[0, lengths: [f32]]` for a pattern, empty for a solid line, or
/// `[1, name: str]` for a token.
fn write_dash(writer: &mut Writer, dash: Dash) {
    writer.array(2);
    match dash {
        Dash::Pattern(pattern) => {
            writer.uint(VALUE);
            let lengths = pattern.lengths();
            writer.array(lengths.len());
            for &length in lengths {
                writer.f32(length);
            }
        }
        Dash::Token(token) => {
            writer.uint(TOKEN);
            writer.str(token.name());
        }
    }
}

/// Reads a dash. Lengths that make no [`DashPattern`] and a token name this build doesn't know
/// are errors.
fn read_dash(reader: &mut Reader<'_>) -> Result<Dash, DecodeError> {
    const EXPECTED: &str =
        "a dash: [0, up to 8 lengths that make a pattern] or [1, a dash token's name]";
    let at = reader.at();
    reader.fields(2, EXPECTED)?;
    match reader.uint(EXPECTED)? {
        VALUE => {
            // More lengths than a pattern holds fail at `get` below.
            let count = reader.array(EXPECTED)?;
            let mut lengths = [0.0; DashPattern::MAX_LENGTHS];
            for length in lengths.iter_mut().take(count) {
                *length = reader.f32(EXPECTED)?;
            }
            lengths
                .get(..count)
                .and_then(DashPattern::new)
                .map(Dash::Pattern)
                .ok_or(malformed(EXPECTED, at))
        }
        TOKEN => DashToken::from_name(reader.str(EXPECTED)?)
            .map(Dash::Token)
            .ok_or(malformed(EXPECTED, at)),
        _ => Err(malformed(EXPECTED, at)),
    }
}

/// Writes rectangles as `[rect, ...]`.
fn write_rects(writer: &mut Writer, rects: &[Rect]) {
    writer.array(rects.len());
    for &rect in rects {
        write_rect(writer, rect);
    }
}

/// Writes a rectangle as `[x, y, width, height]`, each an `f32`.
#[inline]
pub(crate) fn write_rect(writer: &mut Writer, rect: Rect) {
    let [x0, x1, x2, x3] = rect.x.to_be_bytes();
    let [y0, y1, y2, y3] = rect.y.to_be_bytes();
    let [w0, w1, w2, w3] = rect.width.to_be_bytes();
    let [h0, h1, h2, h3] = rect.height.to_be_bytes();
    writer.raw(&[
        FIXARRAY_4, F32_MARKER, x0, x1, x2, x3, F32_MARKER, y0, y1, y2, y3, F32_MARKER, w0, w1, w2,
        w3, F32_MARKER, h0, h1, h2, h3,
    ]);
}

#[inline]
pub(crate) fn read_rect(reader: &mut Reader<'_>) -> Result<Rect, DecodeError> {
    let [x, y, width, height] = reader.rect_f32s("a rectangle: an array of 4 f32s")?;
    Ok(Rect {
        x,
        y,
        width,
        height,
    })
}

/// Writes a point as `[x, y]`, each an `f32`.
#[inline]
pub(crate) fn write_point(writer: &mut Writer, point: Point) {
    let [x0, x1, x2, x3] = point.x.to_be_bytes();
    let [y0, y1, y2, y3] = point.y.to_be_bytes();
    writer.raw(&[
        FIXARRAY_2, F32_MARKER, x0, x1, x2, x3, F32_MARKER, y0, y1, y2, y3,
    ]);
}

/// Writes a segment of two points as `[[ax, ay], [bx, by]]`.
#[inline]
fn write_segment(writer: &mut Writer, [a, b]: [Point; 2]) {
    let [ax0, ax1, ax2, ax3] = a.x.to_be_bytes();
    let [ay0, ay1, ay2, ay3] = a.y.to_be_bytes();
    let [bx0, bx1, bx2, bx3] = b.x.to_be_bytes();
    let [by0, by1, by2, by3] = b.y.to_be_bytes();
    writer.raw(&[
        FIXARRAY_2, FIXARRAY_2, F32_MARKER, ax0, ax1, ax2, ax3, F32_MARKER, ay0, ay1, ay2, ay3,
        FIXARRAY_2, F32_MARKER, bx0, bx1, bx2, bx3, F32_MARKER, by0, by1, by2, by3,
    ]);
}

#[inline]
pub(crate) fn read_point(reader: &mut Reader<'_>) -> Result<Point, DecodeError> {
    let [x, y] = reader.point_f32s("a point: an array of 2 f32s")?;
    Ok(Point::new(x, y))
}

#[inline]
fn read_segment(reader: &mut Reader<'_>) -> Result<[Point; 2], DecodeError> {
    let [[ax, ay], [bx, by]] = reader.segment_f32s()?;
    Ok([Point::new(ax, ay), Point::new(bx, by)])
}

fn write_points(writer: &mut Writer, points: &[Point]) {
    writer.array(points.len());
    for &point in points {
        write_point(writer, point);
    }
}

/// Reads an array of exactly `N` points, such as a triangle's corners.
#[inline]
fn read_points<const N: usize>(reader: &mut Reader<'_>) -> Result<[Point; N], DecodeError> {
    reader.fields(N, "points: an array of 2 for a segment, 3 for a triangle")?;
    let mut points = [Point::new(0.0, 0.0); N];
    for point in &mut points {
        *point = read_point(reader)?;
    }
    Ok(points)
}

/// Exact encoded byte length of `command`.
pub(crate) fn command_bytes(command: &Command) -> usize {
    match command {
        Command::FillRects { color, rects } => 2_usize
            .saturating_add(paint_bytes(*color))
            .saturating_add(array_len_bytes(rects.len()))
            .saturating_add(rects.len().saturating_mul(RECT_BYTES)),
        Command::FillTriangles { color, triangles } => 2_usize
            .saturating_add(paint_bytes(*color))
            .saturating_add(array_len_bytes(triangles.len()))
            .saturating_add(triangles.len().saturating_mul(TRIANGLE_BYTES)),
        Command::Segments { stroke, segments } => 2_usize
            .saturating_add(stroke_bytes(*stroke))
            .saturating_add(array_len_bytes(segments.len()))
            .saturating_add(segments.len().saturating_mul(SEGMENT_BYTES)),
        Command::Polyline { stroke, points } => 2_usize
            .saturating_add(stroke_bytes(*stroke))
            .saturating_add(array_len_bytes(points.len()))
            .saturating_add(points.len().saturating_mul(POINT_BYTES)),
        Command::StrokeRects { stroke, rects } => 2_usize
            .saturating_add(stroke_bytes(*stroke))
            .saturating_add(array_len_bytes(rects.len()))
            .saturating_add(rects.len().saturating_mul(RECT_BYTES)),
        Command::Text {
            content,
            size,
            color,
            font,
            weight,
            ..
        } => (2 + POINT_BYTES)
            .saturating_add(str_bytes(content))
            .saturating_add(length_bytes(*size))
            .saturating_add(paint_bytes(*color))
            .saturating_add(font_bytes(font))
            .saturating_add(weight_bytes(*weight)),
        Command::Shadow {
            radius,
            color,
            offset,
            blur,
            ..
        } => (2 + RECT_BYTES)
            .saturating_add(length_bytes(*radius))
            .saturating_add(paint_bytes(*color))
            .saturating_add(length_bytes(*offset))
            .saturating_add(length_bytes(*blur)),
        Command::Clip { commands, .. } => (2 + POINT_BYTES + RECT_BYTES)
            .saturating_add(array_len_bytes(commands.len()))
            .saturating_add(
                commands
                    .iter()
                    .map(command_bytes)
                    .fold(0_usize, usize::saturating_add),
            ),
    }
}

/// Exact encoded byte length of `shape`.
#[inline]
pub(crate) const fn shape_bytes(shape: Shape) -> usize {
    match shape {
        Shape::Disc { .. } => 2 + POINT_BYTES + 5,
        Shape::Segment(_) => 2 + SEGMENT_BYTES,
        Shape::Rect(_) => 2 + RECT_BYTES,
    }
}

fn paint_bytes(paint: Paint) -> usize {
    match paint {
        Paint::Color(color) => {
            2 + uint_bytes(u32::from_be_bytes([color.r, color.g, color.b, color.a]).into())
        }
        Paint::Token(token) => 2 + str_bytes(token.name()),
        Paint::Raised(token, steps) => 2 + str_bytes(token.name()) + uint_bytes(steps.into()),
        Paint::Surface(steps) => 2 + uint_bytes(steps.into()),
    }
}

fn length_bytes(length: Length) -> usize {
    match length {
        Length::Pixels(_) => 2 + 5,
        Length::Token(token) => 2 + str_bytes(token.name()),
    }
}

fn stroke_bytes(stroke: Stroke) -> usize {
    1 + paint_bytes(stroke.color) + length_bytes(stroke.width) + dash_bytes(stroke.dash)
}

fn font_bytes(font: &Font) -> usize {
    let token = font.token();
    2 + str_bytes(token.name())
}

fn weight_bytes(weight: Weight) -> usize {
    match weight {
        Weight::Number(number) => 2 + uint_bytes(number.into()),
        Weight::Token(token) => 2 + str_bytes(token.name()),
    }
}

fn dash_bytes(dash: Dash) -> usize {
    match dash {
        Dash::Pattern(pattern) => {
            let count = pattern.lengths().len();
            2 + array_len_bytes(count) + count * 5
        }
        Dash::Token(token) => 2 + str_bytes(token.name()),
    }
}

#[cfg(test)]
mod tests;
