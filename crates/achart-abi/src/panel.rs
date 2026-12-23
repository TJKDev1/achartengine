//! The panel role's messages: what the host sends a panel between steps, and what it answers
//! (ADR 0063).
//!
//! A panel is a graph node: it answers the compute messages, [`Request`](crate::Request) and
//! [`Response`](crate::Response), as any node does. Between steps the host also sends it a
//! [`PanelRequest`], which it answers with a [`PanelResponse`]:
//!
//! - **Theme**, with the theme's resolved lengths and durations as [`ThemeValues`], answered
//!   with Done;
//! - **View**, with a [`View`], answered with a [`Viewed`];
//! - **Input**, with one [`Event`], answered with a [`Handled`];
//! - **App data**, with bytes the app sets for the panel as [`AppData`], answered with Done
//!   (ADR 0102).
//!
//! They are types of their own, apart from the compute messages, so a plugin of another role
//! doesn't link their codec: only a panel's decodes a panel request. A panel tells the two kinds
//! of request apart with [`PanelRequest::is_panel_request`].
//!
//! The text-measure host call that a panel lays out text with is
//! [`HostRequest::MeasureText`](crate::HostRequest::MeasureText). Draw commands and rectangles
//! are encoded as the tool role encodes them (ADR 0048).

use achart_draw::input::{
    Button, Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, PointerAction, PointerEvent,
    TextEvent, TouchEvent, TouchPhase, WheelDelta, WheelEvent,
};
use achart_draw::theme::{LengthToken, Lengths, MotionToken, Theme};
use achart_draw::{Command, Rect};
use alloc::string::String;
use alloc::vec::Vec;

use crate::manifest::valid_id;
use crate::message::ERROR;
use crate::read::{Reader, malformed};
use crate::tool::{
    read_commands, read_list, read_point, read_rect, write_command, write_point, write_rect,
};
use crate::write::Writer;
use crate::{DecodeError, TooLarge};

// The tags of `PanelRequest`'s variants, after the series role's (#314).
pub(crate) const THEME: u64 = 9;
pub(crate) const VIEW: u64 = 10;
/// `[11, window or nil, event]`, the window nil for a panel.
pub(crate) const INPUT: u64 = 11;
/// After the requests that set up an instance outside the graph (ADR 0102).
pub(crate) const APP_DATA: u64 = 20;

/// The most bytes of [`AppData::data`]: 256 KiB, room for 2,000 rows of 128 bytes.
pub const MAX_APP_DATA_BYTES: usize = 256 * 1024;

// The tags of `PanelResponse`'s variants, beside the compute messages' error, 2.
/// The answer to Theme and App data, and to the shell's Start, Installed and Command.
pub(crate) const DONE: u64 = 10;
pub(crate) const VIEWED: u64 = 11;
/// `[12, used, redraw, wake, cursor]`, wake always false for a shell.
pub(crate) const HANDLED: u64 = 12;

/// A message from the host to a panel between steps.
#[derive(Clone, Debug, PartialEq)]
pub enum PanelRequest {
    /// The theme's resolved lengths and durations, which the panel lays out with. The host
    /// sends it before the panel's first View and whenever one of them changes, then asks for a
    /// View. The panel answers [`PanelResponse::Done`].
    Theme(ThemeValues),
    /// Asks the panel what to draw in its area, answered with [`PanelResponse::Viewed`].
    View(View),
    /// One input event, answered with [`PanelResponse::Handled`]. It crosses as
    /// `[11, nil, event]`: a panel's input names no window, and the shell's, which does, is
    /// [`ShellRequest::Input`](crate::shell::ShellRequest::Input).
    Input(Event),
    /// What the app sets for the panel to show, such as a watchlist's rows, which no node of the
    /// graph has (ADR 0102). The host sends it before the next View or Input after it changed.
    /// The panel answers [`PanelResponse::Done`].
    AppData(AppData),
}

/// Bytes the app hands a panel, in a layout the app defines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppData {
    /// What the bytes are, such as `watchlist.rows.1`: 1 to 64 bytes of `a-z`, `0-9`, `.`, `-`
    /// and `_`, as a bus topic. The app that defines a name defines the layout of its bytes, and
    /// picks a new name when it changes the layout so that older panels can't read it. A panel
    /// ignores a name it doesn't know.
    pub name: String,
    /// The bytes, at most [`MAX_APP_DATA_BYTES`].
    pub data: Vec<u8>,
}

impl PanelRequest {
    /// Whether `bytes` start as a panel request: an array whose first element is the tag of
    /// Theme, View, Input or App data. A panel decodes such a request with
    /// [`decode`](Self::decode) and any other with [`Request::decode`](crate::Request::decode).
    #[must_use]
    pub fn is_panel_request(bytes: &[u8]) -> bool {
        let mut reader = Reader::new(bytes);
        reader.array("a request: an array").is_ok()
            && reader
                .uint("a request's tag")
                .is_ok_and(|tag| (THEME..=INPUT).contains(&tag) || tag == APP_DATA)
    }

    /// Encodes the request.
    ///
    /// # Errors
    ///
    /// [`TooLarge`] if a length doesn't fit in a `u32`.
    pub fn encode(&self) -> Result<Vec<u8>, TooLarge> {
        let mut writer = Writer::new();
        match self {
            Self::Theme(theme) => {
                writer.array(5);
                writer.uint(THEME);
                write_theme(&mut writer, theme);
            }
            Self::View(view) => {
                writer.array(4);
                writer.uint(VIEW);
                write_view(&mut writer, view);
            }
            Self::Input(event) => {
                writer.array(3);
                writer.uint(INPUT);
                // A panel's input names no window.
                writer.nil();
                write_event(&mut writer, event);
            }
            Self::AppData(AppData { name, data }) => {
                writer.array(3);
                writer.uint(APP_DATA);
                writer.str(name);
                writer.bin_len(data.len());
                writer.raw(data);
            }
        }
        writer.finish()
    }

    /// Decodes a request.
    ///
    /// # Errors
    ///
    /// A [`DecodeError`] if `bytes` isn't exactly one panel request.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        let fields = reader.array("a panel request: an array")?;
        let tag = reader.uint("a panel request's tag: 9 to 11 or 20")?;
        let request = match (tag, fields) {
            (THEME, 5) => Self::Theme(read_theme(&mut reader)?),
            (VIEW, 4) => Self::View(read_view(&mut reader)?),
            (INPUT, 3) => Self::Input(read_input(&mut reader)?),
            (APP_DATA, 3) => Self::AppData(read_app_data(&mut reader)?),
            _ => {
                return Err(malformed(
                    "a panel request: tag 9 to 11 or 20, with its fields",
                    0,
                ));
            }
        };
        reader.end()?;
        Ok(request)
    }
}

fn read_app_data(reader: &mut Reader<'_>) -> Result<AppData, DecodeError> {
    const NAME: &str = "a name of app data: 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'";
    const DATA: &str = "app data: a bin of at most 256 KiB";
    let at = reader.at();
    let name = reader.str(NAME)?;
    if !valid_id(name) {
        return Err(malformed(NAME, at));
    }
    let at = reader.at();
    let data = reader.bin(DATA)?;
    if data.len() > MAX_APP_DATA_BYTES {
        return Err(malformed(DATA, at));
    }
    Ok(AppData {
        name: name.into(),
        data: data.to_vec(),
    })
}

/// A panel's answer to a [`PanelRequest`].
#[derive(Clone, Debug, PartialEq)]
pub enum PanelResponse {
    /// The answer to [`PanelRequest::Theme`] and [`PanelRequest::AppData`]: the panel took them.
    Done,
    /// The answer to [`PanelRequest::View`]: what the panel draws.
    Viewed(Viewed),
    /// The answer to [`PanelRequest::Input`]: what the event did to the panel.
    Handled(Handled),
    /// Why the panel couldn't do what the request asked. It crosses as the compute messages'
    /// error does, `[2, message: str]`.
    Error(String),
}

impl PanelResponse {
    /// Encodes the response.
    ///
    /// # Errors
    ///
    /// [`TooLarge`] if a length doesn't fit in a `u32`.
    pub fn encode(&self) -> Result<Vec<u8>, TooLarge> {
        let mut writer = Writer::new();
        match self {
            Self::Done => {
                writer.array(1);
                writer.uint(DONE);
            }
            Self::Viewed(viewed) => {
                writer.array(5);
                writer.uint(VIEWED);
                write_viewed(&mut writer, viewed);
            }
            Self::Handled(handled) => {
                writer.array(5);
                writer.uint(HANDLED);
                write_handled(&mut writer, *handled);
            }
            Self::Error(message) => {
                writer.array(2);
                writer.uint(ERROR);
                writer.str(message);
            }
        }
        writer.finish()
    }

    /// Decodes a response.
    ///
    /// # Errors
    ///
    /// A [`DecodeError`] if `bytes` isn't exactly one panel response.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        let fields = reader.array("a panel response: an array")?;
        let tag = reader.uint("a panel response's tag: 2 or 10 to 12")?;
        let response = match (tag, fields) {
            (DONE, 1) => Self::Done,
            (VIEWED, 5) => Self::Viewed(read_viewed(&mut reader)?),
            (HANDLED, 5) => Self::Handled(read_handled(&mut reader)?),
            (ERROR, 2) => Self::Error(reader.str("an error message: a str")?.into()),
            _ => {
                return Err(malformed(
                    "a panel response: tag 2 or 10 to 12, with its fields",
                    0,
                ));
            }
        };
        reader.end()?;
        Ok(response)
    }
}

/// The resolved length and duration tokens a panel lays out with, by name, which the host
/// sends in a Theme request before the first View and whenever one of them changes.
///
/// The engine's tokens go by the names theme files use, such as `space.medium`, and the
/// plugin's own by their short names (ADR 0060). They are in lists apart, so a plugin token
/// can't stand in for an engine token of the same name. Names aren't checked when they're read,
/// so a host from a newer engine can send tokens this build doesn't know: [`lengths`] skips
/// them.
///
/// [`lengths`]: Self::lengths
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ThemeValues {
    /// The engine's lengths, each a name and pixels.
    pub lengths: Vec<(String, f32)>,
    /// The engine's durations, each a name and milliseconds.
    pub durations: Vec<(String, u32)>,
    /// The plugin's lengths, each a short name and pixels.
    pub plugin_lengths: Vec<(String, f32)>,
    /// The plugin's durations, each a short name and milliseconds.
    pub plugin_durations: Vec<(String, u32)>,
}

impl ThemeValues {
    /// Every engine length and duration as `theme` resolves them, and no plugin tokens.
    #[must_use]
    pub fn of(theme: &Theme) -> Self {
        Self {
            lengths: LengthToken::ALL
                .into_iter()
                .map(|token| (token.name().into(), theme.length(token)))
                .collect(),
            durations: MotionToken::ALL
                .into_iter()
                .map(|token| (token.name().into(), theme.motion(token)))
                .collect(),
            plugin_lengths: Vec::new(),
            plugin_durations: Vec::new(),
        }
    }

    /// The table these values make: the base with each value set on it. An engine name this
    /// build doesn't know is skipped, and an engine token the host didn't send keeps its base
    /// value, so neither side refuses the other (ADR 0063).
    #[must_use]
    pub fn lengths(&self) -> Lengths {
        let mut lengths = Lengths::base();
        for (name, pixels) in &self.lengths {
            if let Some(token) = LengthToken::from_name(name) {
                lengths.set_length(token, *pixels);
            }
        }
        for (name, millis) in &self.durations {
            if let Some(token) = MotionToken::from_name(name) {
                lengths.set_duration(token, *millis);
            }
        }
        for (name, pixels) in &self.plugin_lengths {
            lengths.set_plugin_length(name.as_str(), *pixels);
        }
        for (name, millis) in &self.plugin_durations {
            lengths.set_plugin_duration(name.as_str(), *millis);
        }
        lengths
    }
}

/// What a View request asks a panel to draw for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// The panel's width, in pixels.
    pub width: f32,
    /// The panel's height, in pixels.
    pub height: f32,
    /// The step of the ladder of surfaces the panel sits on, 0 to
    /// [`Theme::TOP_STEP`] (ADR 0061).
    pub step: u8,
    /// Whether the panel has keyboard focus.
    pub focused: bool,
}

/// A panel's answer to a View: what to draw in its area, in its own pixels with (0, 0) at its
/// top left.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Viewed {
    /// The draw list, on the surface step the View gave. The host draws it inside a clip to the
    /// panel's area.
    pub commands: Vec<Command>,
    /// A short title, which the shell shows on the panel's tab or header.
    pub title: String,
    /// Where the focused text field is, or `None` when no field has focus.
    pub text_area: Option<TextArea>,
    /// An open menu or dropdown, or `None`.
    pub popover: Option<Popover>,
}

/// The focused text field and its caret, by which the host places the input method's candidate
/// window (ADR 0009).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextArea {
    /// The text field.
    pub field: Rect,
    /// The caret.
    pub caret: Rect,
}

/// A menu or dropdown a panel draws above every panel, on surface step 2, clipped to the window
/// rather than to the panel. The host draws it only while the panel has keyboard focus.
#[derive(Clone, Debug, PartialEq)]
pub struct Popover {
    /// Where it is, in the panel's pixels. Pointer events inside it go to the panel.
    pub rect: Rect,
    /// Its draw list, in the panel's pixels.
    pub commands: Vec<Command>,
}

/// One event an Input request carries, in the panel's pixels.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// A pointer, wheel, key or touch event (ADR 0033).
    Input(Input),
    /// An event of the input method for the panel's text field (ADR 0009).
    Text(TextEvent),
}

/// A panel's answer to an Input. The default is an event the panel didn't use, which changes
/// nothing, under the arrow.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Handled {
    /// Whether the panel used the event. A key it didn't use goes on to the app's keymap.
    pub used: bool,
    /// Whether the panel looks different now, so the host asks for a View.
    pub redraw: bool,
    /// Whether the host should wake the panel's node, so its next Update runs (`Graph::wake`).
    pub wake: bool,
    /// The pointer's cursor over the panel from now on.
    pub cursor: Cursor,
}

/// Which cursor the host shows over a panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cursor {
    /// The arrow.
    #[default]
    Arrow,
    /// A pointing hand, over something to click.
    Hand,
    /// A text beam, over text to select or type in.
    Text,
    /// An arrow pointing left and right, to resize sideways.
    ResizeLeftRight,
    /// An arrow pointing up and down, to resize vertically.
    ResizeUpDown,
}

impl Cursor {
    pub(crate) const ALL: [Self; 5] = [
        Self::Arrow,
        Self::Hand,
        Self::Text,
        Self::ResizeLeftRight,
        Self::ResizeUpDown,
    ];

    const fn tag(self) -> u64 {
        match self {
            Self::Arrow => 0,
            Self::Hand => 1,
            Self::Text => 2,
            Self::ResizeLeftRight => 3,
            Self::ResizeUpDown => 4,
        }
    }
}

/// Writes `lengths, durations, plugin lengths, plugin durations` into the caller's array.
pub(crate) fn write_theme(writer: &mut Writer, theme: &ThemeValues) {
    write_named(writer, &theme.lengths, |writer, &pixels| writer.f32(pixels));
    write_named(writer, &theme.durations, |writer, &millis| {
        writer.uint(millis.into());
    });
    write_named(writer, &theme.plugin_lengths, |writer, &pixels| {
        writer.f32(pixels);
    });
    write_named(writer, &theme.plugin_durations, |writer, &millis| {
        writer.uint(millis.into());
    });
}

/// Reads what [`write_theme`] wrote.
pub(crate) fn read_theme(reader: &mut Reader<'_>) -> Result<ThemeValues, DecodeError> {
    Ok(ThemeValues {
        lengths: read_named(reader, read_pixels)?,
        durations: read_named(reader, read_millis)?,
        plugin_lengths: read_named(reader, read_pixels)?,
        plugin_durations: read_named(reader, read_millis)?,
    })
}

/// Writes `[[name: str, value], ...]`.
fn write_named<T>(writer: &mut Writer, values: &[(String, T)], write: impl Fn(&mut Writer, &T)) {
    writer.array(values.len());
    for (name, value) in values {
        writer.array(2);
        writer.str(name);
        write(writer, value);
    }
}

fn read_named<T>(
    reader: &mut Reader<'_>,
    read: impl Fn(&mut Reader<'_>) -> Result<T, DecodeError>,
) -> Result<Vec<(String, T)>, DecodeError> {
    read_list(reader, "tokens: an array", |reader| {
        reader.fields(2, "a token: [name, value]")?;
        let name = reader.str("a token's name: a str")?.into();
        Ok((name, read(reader)?))
    })
}

fn read_pixels(reader: &mut Reader<'_>) -> Result<f32, DecodeError> {
    reader.f32("a length: an f32 of pixels")
}

fn read_millis(reader: &mut Reader<'_>) -> Result<u32, DecodeError> {
    const EXPECTED: &str = "a duration: milliseconds that fit in u32";
    let at = reader.at();
    u32::try_from(reader.uint(EXPECTED)?).map_err(|_overflow| malformed(EXPECTED, at))
}

/// Writes `size: [width, height], step, focused` into the caller's array.
fn write_view(writer: &mut Writer, view: &View) {
    writer.array(2);
    writer.f32(view.width);
    writer.f32(view.height);
    writer.uint(view.step.into());
    writer.bool(view.focused);
}

/// Reads what [`write_view`] wrote. A step past [`Theme::TOP_STEP`] doesn't decode.
fn read_view(reader: &mut Reader<'_>) -> Result<View, DecodeError> {
    reader.fields(2, "a panel's size: [width: f32, height: f32]")?;
    let width = reader.f32("a width: an f32")?;
    let height = reader.f32("a height: an f32")?;
    let step = read_step(reader)?;
    Ok(View {
        width,
        height,
        step,
        focused: reader.bool("whether the panel has focus: a bool")?,
    })
}

/// Reads a step of the ladder of surfaces. A step past [`Theme::TOP_STEP`] doesn't decode.
pub(crate) fn read_step(reader: &mut Reader<'_>) -> Result<u8, DecodeError> {
    const EXPECTED: &str = "a surface step: 0 to 3";
    let at = reader.at();
    u8::try_from(reader.uint(EXPECTED)?)
        .ok()
        .filter(|&step| step <= Theme::TOP_STEP)
        .ok_or(malformed(EXPECTED, at))
}

/// Writes `commands, title, text area or nil, popover or nil` into the caller's array.
fn write_viewed(writer: &mut Writer, viewed: &Viewed) {
    write_commands(writer, &viewed.commands);
    writer.str(&viewed.title);
    write_text_area(writer, viewed.text_area);
    match &viewed.popover {
        Some(popover) => {
            writer.array(2);
            write_rect(writer, popover.rect);
            write_commands(writer, &popover.commands);
        }
        None => writer.nil(),
    }
}

/// Reads what [`write_viewed`] wrote.
fn read_viewed(reader: &mut Reader<'_>) -> Result<Viewed, DecodeError> {
    let commands = read_commands(reader)?;
    let title = reader.str("a panel's title: a str")?.into();
    let text_area = read_text_area(reader)?;
    let popover = if reader.nil() {
        None
    } else {
        reader.fields(2, "a popover: nil or [rect, commands]")?;
        Some(Popover {
            rect: read_rect(reader)?,
            commands: read_commands(reader)?,
        })
    };
    Ok(Viewed {
        commands,
        title,
        text_area,
        popover,
    })
}

/// Writes a text area as `[field: rect, caret: rect]`, or nil.
pub(crate) fn write_text_area(writer: &mut Writer, text_area: Option<TextArea>) {
    match text_area {
        Some(area) => {
            writer.array(2);
            write_rect(writer, area.field);
            write_rect(writer, area.caret);
        }
        None => writer.nil(),
    }
}

/// Reads what [`write_text_area`] wrote.
pub(crate) fn read_text_area(reader: &mut Reader<'_>) -> Result<Option<TextArea>, DecodeError> {
    if reader.nil() {
        return Ok(None);
    }
    reader.fields(2, "a text area: nil or [field: rect, caret: rect]")?;
    Ok(Some(TextArea {
        field: read_rect(reader)?,
        caret: read_rect(reader)?,
    }))
}

pub(crate) fn write_commands(writer: &mut Writer, commands: &[Command]) {
    writer.array(commands.len());
    for command in commands {
        write_command(writer, command);
    }
}

/// Writes `handled, redraw, wake, cursor` into the caller's array.
pub(crate) fn write_handled(writer: &mut Writer, handled: Handled) {
    writer.bool(handled.used);
    writer.bool(handled.redraw);
    writer.bool(handled.wake);
    writer.uint(handled.cursor.tag());
}

/// Reads what [`write_handled`] wrote.
pub(crate) fn read_handled(reader: &mut Reader<'_>) -> Result<Handled, DecodeError> {
    const EXPECTED_CURSOR: &str = "a cursor: 0 to 4";
    let used = reader.bool("whether the panel used the event: a bool")?;
    let redraw = reader.bool("whether the panel needs a View: a bool")?;
    let wake = reader.bool("whether to wake the panel's node: a bool")?;
    let at = reader.at();
    let tag = reader.uint(EXPECTED_CURSOR)?;
    let cursor = Cursor::ALL
        .into_iter()
        .find(|cursor| cursor.tag() == tag)
        .ok_or(malformed(EXPECTED_CURSOR, at))?;
    Ok(Handled {
        used,
        redraw,
        wake,
        cursor,
    })
}

// The tags of an event.
const POINTER: u64 = 0;
const WHEEL: u64 = 1;
const KEY: u64 = 2;
const TOUCH: u64 = 3;
const FOCUS_GAINED: u64 = 4;
const FOCUS_LOST: u64 = 5;
const PREEDIT: u64 = 6;
const COMMIT: u64 = 7;

/// Writes an event as an array of its tag and its fields.
pub(crate) fn write_event(writer: &mut Writer, event: &Event) {
    match event {
        Event::Input(input) => write_input_event(writer, input),
        Event::Text(text) => write_text_event(writer, text),
    }
}

/// Writes a pointer, wheel, key or touch event.
fn write_input_event(writer: &mut Writer, input: &Input) {
    match input {
        Input::Pointer(pointer) => {
            writer.array(4);
            writer.uint(POINTER);
            write_pointer_action(writer, pointer.action);
            write_point(writer, pointer.point);
            write_modifiers(writer, pointer.modifiers);
        }
        Input::Wheel(wheel) => {
            writer.array(4);
            writer.uint(WHEEL);
            write_point(writer, wheel.point);
            let (tag, x, y) = match wheel.delta {
                WheelDelta::Lines { x, y } => (0, x, y),
                WheelDelta::Pixels { x, y } => (1, x, y),
            };
            writer.array(3);
            writer.uint(tag);
            writer.f32(x);
            writer.f32(y);
            write_modifiers(writer, wheel.modifiers);
        }
        Input::Key(key) => {
            writer.array(5);
            writer.uint(KEY);
            write_key(writer, &key.key);
            write_key(writer, &key.unmodified);
            writer.uint(match key.state {
                KeyState::Pressed => 0,
                KeyState::Repeated => 1,
                KeyState::Released => 2,
            });
            write_modifiers(writer, key.modifiers);
        }
        Input::Touch(touch) => {
            writer.array(4);
            writer.uint(TOUCH);
            writer.uint(match touch.phase {
                TouchPhase::Started => 0,
                TouchPhase::Moved => 1,
                TouchPhase::Ended => 2,
                TouchPhase::Cancelled => 3,
            });
            writer.uint(touch.finger);
            write_point(writer, touch.point);
        }
    }
}

/// Writes an event of the input method.
fn write_text_event(writer: &mut Writer, text: &TextEvent) {
    match text {
        TextEvent::FocusGained => {
            writer.array(1);
            writer.uint(FOCUS_GAINED);
        }
        TextEvent::FocusLost => {
            writer.array(1);
            writer.uint(FOCUS_LOST);
        }
        TextEvent::Preedit { text, cursor } => {
            writer.array(3);
            writer.uint(PREEDIT);
            writer.str(text);
            match cursor {
                Some((start, end)) => {
                    writer.array(2);
                    writer.uint(offset(*start));
                    writer.uint(offset(*end));
                }
                None => writer.nil(),
            }
        }
        TextEvent::Commit(text) => {
            writer.array(2);
            writer.uint(COMMIT);
            writer.str(text);
        }
    }
}

/// Reads an Input request's window, which must be nil for a panel, and its event.
fn read_input(reader: &mut Reader<'_>) -> Result<Event, DecodeError> {
    if !reader.nil() {
        return Err(reader.malformed("a panel's window: nil"));
    }
    read_event(reader)
}

/// Reads what [`write_event`] wrote.
pub(crate) fn read_event(reader: &mut Reader<'_>) -> Result<Event, DecodeError> {
    const EXPECTED: &str = "an event: tag 0 to 7, with its fields";
    let at = reader.at();
    let fields = reader.array(EXPECTED)?;
    let tag = reader.uint(EXPECTED)?;
    Ok(match (tag, fields) {
        (POINTER, 4) => Event::Input(Input::Pointer(PointerEvent {
            action: read_pointer_action(reader)?,
            point: read_point(reader)?,
            modifiers: read_modifiers(reader)?,
        })),
        (WHEEL, 4) => Event::Input(Input::Wheel(WheelEvent {
            point: read_point(reader)?,
            delta: read_wheel_delta(reader)?,
            modifiers: read_modifiers(reader)?,
        })),
        (KEY, 5) => Event::Input(Input::Key(KeyEvent {
            key: read_key(reader)?,
            unmodified: read_key(reader)?,
            state: read_key_state(reader)?,
            modifiers: read_modifiers(reader)?,
        })),
        (TOUCH, 4) => Event::Input(Input::Touch(TouchEvent {
            phase: read_touch_phase(reader)?,
            finger: reader.uint("a finger: an integer")?,
            point: read_point(reader)?,
        })),
        (FOCUS_GAINED, 1) => Event::Text(TextEvent::FocusGained),
        (FOCUS_LOST, 1) => Event::Text(TextEvent::FocusLost),
        (PREEDIT, 3) => read_preedit(reader)?,
        (COMMIT, 2) => Event::Text(TextEvent::Commit(
            reader.str("committed text: a str")?.into(),
        )),
        _ => return Err(malformed(EXPECTED, at)),
    })
}

/// A byte offset as the wire holds it. Offsets fit in a `u64` on every target Rust supports.
fn offset(offset: usize) -> u64 {
    u64::try_from(offset).unwrap_or(u64::MAX)
}

/// Reads a preedit's text and cursor, whose offsets must be in order, inside the text and on
/// the boundaries of its characters.
fn read_preedit(reader: &mut Reader<'_>) -> Result<Event, DecodeError> {
    const EXPECTED_CURSOR: &str =
        "a preedit's cursor: nil or [start, end], in order and on the text's character boundaries";
    let text = reader.str("a preedit's text: a str")?;
    let at = reader.at();
    let cursor = if reader.nil() {
        None
    } else {
        reader.fields(2, EXPECTED_CURSOR)?;
        let mut read = || {
            usize::try_from(reader.uint(EXPECTED_CURSOR)?)
                .map_err(|_overflow| malformed(EXPECTED_CURSOR, at))
        };
        let start = read()?;
        let end = read()?;
        let valid = start <= end && text.is_char_boundary(start) && text.is_char_boundary(end);
        if !valid {
            return Err(malformed(EXPECTED_CURSOR, at));
        }
        Some((start, end))
    };
    Ok(Event::Text(TextEvent::Preedit {
        text: text.into(),
        cursor,
    }))
}

fn write_pointer_action(writer: &mut Writer, action: PointerAction) {
    match action {
        PointerAction::Moved => {
            writer.array(1);
            writer.uint(0);
        }
        PointerAction::Pressed(button) => {
            writer.array(2);
            writer.uint(1);
            write_button(writer, button);
        }
        PointerAction::Released(button) => {
            writer.array(2);
            writer.uint(2);
            write_button(writer, button);
        }
        PointerAction::Left => {
            writer.array(1);
            writer.uint(3);
        }
    }
}

fn read_pointer_action(reader: &mut Reader<'_>) -> Result<PointerAction, DecodeError> {
    const EXPECTED: &str = "a pointer's action: [0] moved, [1, button], [2, button] or [3] left";
    let at = reader.at();
    let fields = reader.array(EXPECTED)?;
    Ok(match (reader.uint(EXPECTED)?, fields) {
        (0, 1) => PointerAction::Moved,
        (1, 2) => PointerAction::Pressed(read_button(reader)?),
        (2, 2) => PointerAction::Released(read_button(reader)?),
        (3, 1) => PointerAction::Left,
        _ => return Err(malformed(EXPECTED, at)),
    })
}

/// Writes a button as `[0]` to `[4]` for a named one, or `[5, number]`.
fn write_button(writer: &mut Writer, button: Button) {
    let tag = match button {
        Button::Primary => 0,
        Button::Secondary => 1,
        Button::Middle => 2,
        Button::Back => 3,
        Button::Forward => 4,
        Button::Other(number) => {
            writer.array(2);
            writer.uint(5);
            writer.uint(number.into());
            return;
        }
    };
    writer.array(1);
    writer.uint(tag);
}

fn read_button(reader: &mut Reader<'_>) -> Result<Button, DecodeError> {
    const EXPECTED: &str = "a button: [0] to [4], or [5, a number up to 65535]";
    let at = reader.at();
    let fields = reader.array(EXPECTED)?;
    Ok(match (reader.uint(EXPECTED)?, fields) {
        (0, 1) => Button::Primary,
        (1, 1) => Button::Secondary,
        (2, 1) => Button::Middle,
        (3, 1) => Button::Back,
        (4, 1) => Button::Forward,
        (5, 2) => Button::Other(
            u16::try_from(reader.uint(EXPECTED)?).map_err(|_overflow| malformed(EXPECTED, at))?,
        ),
        _ => return Err(malformed(EXPECTED, at)),
    })
}

fn read_wheel_delta(reader: &mut Reader<'_>) -> Result<WheelDelta, DecodeError> {
    const EXPECTED: &str = "a wheel's delta: [0, x, y] in lines or [1, x, y] in pixels";
    let at = reader.at();
    reader.fields(3, EXPECTED)?;
    let tag = reader.uint(EXPECTED)?;
    let x = reader.f32(EXPECTED)?;
    let y = reader.f32(EXPECTED)?;
    match tag {
        0 => Ok(WheelDelta::Lines { x, y }),
        1 => Ok(WheelDelta::Pixels { x, y }),
        _ => Err(malformed(EXPECTED, at)),
    }
}

/// The bits of [`Modifiers`] on the wire.
const SHIFT: u64 = 1;
const CONTROL: u64 = 2;
const ALT: u64 = 4;
const META: u64 = 8;

/// Writes the modifiers as one integer, a bit for each key held.
fn write_modifiers(writer: &mut Writer, modifiers: Modifiers) {
    let bit = |held: bool, bit: u64| if held { bit } else { 0 };
    writer.uint(
        bit(modifiers.shift, SHIFT)
            + bit(modifiers.control, CONTROL)
            + bit(modifiers.alt, ALT)
            + bit(modifiers.meta, META),
    );
}

fn read_modifiers(reader: &mut Reader<'_>) -> Result<Modifiers, DecodeError> {
    const EXPECTED: &str = "modifiers: an integer of bits 1 shift, 2 control, 4 alt, 8 meta";
    let at = reader.at();
    let bits = reader.uint(EXPECTED)?;
    if bits > SHIFT + CONTROL + ALT + META {
        return Err(malformed(EXPECTED, at));
    }
    Ok(Modifiers {
        shift: bits & SHIFT != 0,
        control: bits & CONTROL != 0,
        alt: bits & ALT != 0,
        meta: bits & META != 0,
    })
}

/// Every named key, at the place of its tag on the wire, so a tag reads back as its key.
const NAMED_KEYS: [NamedKey; 31] = [
    NamedKey::Enter,
    NamedKey::Escape,
    NamedKey::Tab,
    NamedKey::Space,
    NamedKey::Backspace,
    NamedKey::Delete,
    NamedKey::ArrowLeft,
    NamedKey::ArrowRight,
    NamedKey::ArrowUp,
    NamedKey::ArrowDown,
    NamedKey::Home,
    NamedKey::End,
    NamedKey::PageUp,
    NamedKey::PageDown,
    NamedKey::Shift,
    NamedKey::Control,
    NamedKey::Alt,
    NamedKey::Meta,
    NamedKey::F1,
    NamedKey::F2,
    NamedKey::F3,
    NamedKey::F4,
    NamedKey::F5,
    NamedKey::F6,
    NamedKey::F7,
    NamedKey::F8,
    NamedKey::F9,
    NamedKey::F10,
    NamedKey::F11,
    NamedKey::F12,
    NamedKey::ContextMenu,
];

/// A named key's tag on the wire, its place in [`NAMED_KEYS`].
const fn named_key_tag(key: NamedKey) -> u64 {
    match key {
        NamedKey::Enter => 0,
        NamedKey::Escape => 1,
        NamedKey::Tab => 2,
        NamedKey::Space => 3,
        NamedKey::Backspace => 4,
        NamedKey::Delete => 5,
        NamedKey::ArrowLeft => 6,
        NamedKey::ArrowRight => 7,
        NamedKey::ArrowUp => 8,
        NamedKey::ArrowDown => 9,
        NamedKey::Home => 10,
        NamedKey::End => 11,
        NamedKey::PageUp => 12,
        NamedKey::PageDown => 13,
        NamedKey::Shift => 14,
        NamedKey::Control => 15,
        NamedKey::Alt => 16,
        NamedKey::Meta => 17,
        NamedKey::F1 => 18,
        NamedKey::F2 => 19,
        NamedKey::F3 => 20,
        NamedKey::F4 => 21,
        NamedKey::F5 => 22,
        NamedKey::F6 => 23,
        NamedKey::F7 => 24,
        NamedKey::F8 => 25,
        NamedKey::F9 => 26,
        NamedKey::F10 => 27,
        NamedKey::F11 => 28,
        NamedKey::F12 => 29,
        NamedKey::ContextMenu => 30,
    }
}

/// Writes a key as `[0, named key]`, `[1, text: str]` or `[2]` for another.
fn write_key(writer: &mut Writer, key: &Key) {
    match key {
        Key::Named(named) => {
            writer.array(2);
            writer.uint(0);
            writer.uint(named_key_tag(*named));
        }
        Key::Character(text) => {
            writer.array(2);
            writer.uint(1);
            writer.str(text);
        }
        Key::Other => {
            writer.array(1);
            writer.uint(2);
        }
    }
}

fn read_key(reader: &mut Reader<'_>) -> Result<Key, DecodeError> {
    const EXPECTED: &str = "a key: [0, a named key 0 to 30], [1, text: str] or [2]";
    let at = reader.at();
    let fields = reader.array(EXPECTED)?;
    Ok(match (reader.uint(EXPECTED)?, fields) {
        (0, 2) => {
            let tag = reader.uint(EXPECTED)?;
            let named = usize::try_from(tag)
                .ok()
                .and_then(|tag| NAMED_KEYS.get(tag))
                .ok_or(malformed(EXPECTED, at))?;
            Key::Named(*named)
        }
        (1, 2) => Key::Character(reader.str(EXPECTED)?.into()),
        (2, 1) => Key::Other,
        _ => return Err(malformed(EXPECTED, at)),
    })
}

fn read_key_state(reader: &mut Reader<'_>) -> Result<KeyState, DecodeError> {
    const EXPECTED: &str = "a key's state: 0 pressed, 1 repeated or 2 released";
    let at = reader.at();
    match reader.uint(EXPECTED)? {
        0 => Ok(KeyState::Pressed),
        1 => Ok(KeyState::Repeated),
        2 => Ok(KeyState::Released),
        _ => Err(malformed(EXPECTED, at)),
    }
}

fn read_touch_phase(reader: &mut Reader<'_>) -> Result<TouchPhase, DecodeError> {
    const EXPECTED: &str = "a touch's phase: 0 started, 1 moved, 2 ended or 3 cancelled";
    let at = reader.at();
    match reader.uint(EXPECTED)? {
        0 => Ok(TouchPhase::Started),
        1 => Ok(TouchPhase::Moved),
        2 => Ok(TouchPhase::Ended),
        3 => Ok(TouchPhase::Cancelled),
        _ => Err(malformed(EXPECTED, at)),
    }
}

#[cfg(test)]
pub(crate) mod tests;
