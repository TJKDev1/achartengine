//! How `Ui` answers sequences of events, as a panel sees it: each test drives a small panel
//! that applies its messages between events.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_draw::theme::ColorToken;
use achart_draw::{Command, Paint, Rect};

use crate::testing::Message;
use crate::widget::{Handler, NumberField};
use crate::{Key, Widget};

#[cfg(feature = "decorations")]
mod card;
mod choices;
mod chrome;
mod draw;
mod edges;
mod fields;
mod focus;
mod icons;
mod keys;
mod looks;
mod measuring;
mod menu;
mod roles;
mod rounded;
#[cfg(feature = "row-parts")]
mod rows;
mod search;
mod table;
mod touch;
mod undo;

/// The state of [`form`].
#[derive(Clone, Debug, Default, PartialEq)]
struct Form {
    name: String,
    period: f64,
    bands: bool,
    timeframe: usize,
    source: usize,
}

const NAME: Key = Key(10);
const PERIOD: Key = Key(11);
const BANDS: Key = Key(12);
const TIMEFRAME: Key = Key(13);
const SOURCE: Key = Key(14);
const APPLY: Key = Key(15);

/// A settings form, top to bottom: a name field at y 0, a period at 28, a checkbox at 56, a
/// segmented control at 76, a dropdown at 104 and a button at 132.
///
/// The period's minus is from 0 to 16, its number to 55, its unit to 85 and its plus to 101.
fn form(state: &Form) -> Widget<'_, Message> {
    Widget::column(vec![
        Widget::text_field(NAME, "Name", state.name.clone(), Message::Typed),
        Widget::NumberField(NumberField {
            key: PERIOD,
            value: state.period,
            sends_shown: false,
            min: 1.0,
            max: 500.0,
            step: 1.0,
            unit: "bars".into(),
            label: "Period".into(),
            on_change: Some(Handler::new(Message::Number)),
        }),
        Widget::checkbox(BANDS, "Bands", state.bands, Message::Toggled),
        Widget::segmented(
            TIMEFRAME,
            "Timeframe",
            strings(&["1m", "1h", "1D"]),
            state.timeframe,
            Message::Chose,
        ),
        Widget::dropdown(
            SOURCE,
            "Source",
            strings(&["close", "open", "high", "low"]),
            state.source,
            Message::Selected,
        ),
        Widget::button(APPLY, "Apply", Message::Pressed(15)),
    ])
}

fn apply(state: &mut Form, message: Message) {
    match message {
        Message::Typed(name) => state.name = name,
        Message::Number(period) => state.period = period,
        Message::Toggled(bands) => state.bands = bands,
        Message::Chose(timeframe) => state.timeframe = timeframe,
        Message::Selected(source) => state.source = source,
        Message::Pressed(_) | Message::Submitted | Message::Sorted(_) | Message::Resized(..) => {}
    }
}

fn form_panel() -> crate::testing::Panel<Form> {
    let state = Form {
        period: 14.0,
        ..Form::default()
    };
    crate::testing::Panel::new(state, form, apply)
}

fn strings(options: &[&'static str]) -> Vec<Cow<'static, str>> {
    options
        .iter()
        .map(|&option| Cow::Borrowed(option))
        .collect()
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

/// Where the pieces of an open list's shadow are drawn.
fn shadow_pieces(commands: &[Command]) -> Vec<Rect> {
    commands
        .iter()
        .map_while(|command| match command {
            Command::Clip { rect, commands, .. }
                if matches!(commands[..], [Command::Shadow { .. }]) =>
            {
                Some(*rect)
            }
            Command::Clip { .. }
            | Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Shadow { .. }
            | Command::Text { .. } => None,
        })
        .collect()
}

/// Every command in `commands`, with the ones inside clips, in drawing order.
fn flat(commands: &[Command]) -> Vec<&Command> {
    let mut all = Vec::new();
    for command in commands {
        all.push(command);
        if let Command::Clip { commands, .. } = command {
            all.extend(flat(commands));
        }
    }
    all
}

/// The rectangles filled with `token`.
fn filled(commands: &[Command], token: ColorToken) -> Vec<Rect> {
    flat(commands)
        .into_iter()
        .filter_map(|command| {
            if let Command::FillRects { color, rects } = command
                && *color == Paint::Token(token)
            {
                Some(rects.clone())
            } else {
                None
            }
        })
        .flatten()
        .collect()
}

/// The rectangles outlined with `token`.
fn outlined(commands: &[Command], token: ColorToken) -> Vec<Rect> {
    flat(commands)
        .into_iter()
        .filter_map(|command| {
            if let Command::StrokeRects { stroke, rects } = command
                && stroke.color == Paint::Token(token)
            {
                Some(rects.clone())
            } else {
                None
            }
        })
        .flatten()
        .collect()
}

/// The text drawn, in order.
fn texts(commands: &[Command]) -> Vec<String> {
    flat(commands)
        .into_iter()
        .filter_map(|command| {
            if let Command::Text { content, .. } = command {
                Some(content.clone())
            } else {
                None
            }
        })
        .collect()
}
