//! A panel plugin for `achart-host-wasmtime`'s tests: a settings form built with `achart-ui`,
//! exported with `panel_plugin!` (ADR 0063).
//!
//! The form has a text field, a number field, a checkbox, a segmented control, a dropdown and
//! a button, so a test that sends it the same requests natively and on wasmtime goes through
//! layout, focus, the keyboard, the input method's events and the popover. A copy or a cut in
//! the text field goes to the clipboard, and a refusal to the log (ADR 0009). The button wakes the
//! node, whose next update writes the period on its one output. In its bottom right corner a
//! swatch shows the colour of the setting `swatch`, so a host's tests can trace a panel's pixel
//! to the setting that painted it (ADR 0093).

use std::borrow::Cow;

use achart_sdk::core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Input, Node, NodeError,
    Schema,
};
use achart_sdk::draw::text::Measure;
use achart_sdk::draw::theme::{ColorToken, Lengths};
use achart_sdk::draw::{Command, Paint, Rect};
use achart_sdk::host::{LogLevel, log, write_clipboard};
use achart_sdk::panel::{self, Cursor, Handled, Popover, TextArea, View, Viewed};
use achart_sdk::settings_schema::{Field, Group, SettingsSchema};
use achart_sdk::{Panel, Permission, Settings};
use achart_ui::{Area, Gap, Grid, Handler, Key, NumberField, Response, RowHeight, Ui, Widget};

/// What the form holds.
#[derive(Clone, Debug, PartialEq)]
struct Values {
    name: String,
    period: f64,
    bands: bool,
    timeframe: usize,
    source: usize,
}

/// What its widgets send.
#[derive(Clone, Debug, PartialEq)]
enum Message {
    Name(String),
    Period(f64),
    Bands(bool),
    Timeframe(usize),
    Source(usize),
    Apply,
}

/// The form, its widgets' state, and the period its node last wrote.
#[derive(Debug)]
struct Form {
    values: Values,
    /// The colour of the swatch.
    swatch: Paint,
    ui: Ui,
    applied: bool,
    written: Option<f64>,
}

/// The form for `values`.
fn tree(values: &Values) -> Widget<'_, Message> {
    let labelled = |label: &'static str, control| [Widget::text(label), control];
    let rows = [
        labelled(
            "Name",
            Widget::text_field(Key(1), "Name", values.name.clone(), Message::Name),
        ),
        labelled("Period", period(values.period)),
        labelled(
            "Bands",
            Widget::checkbox(Key(3), "Show", values.bands, Message::Bands),
        ),
        labelled(
            "Timeframe",
            Widget::segmented(
                Key(4),
                "Timeframe",
                strings(&["1m", "1h", "1D"]),
                values.timeframe,
                Message::Timeframe,
            ),
        ),
        labelled(
            "Source",
            Widget::dropdown(
                Key(5),
                "Source",
                strings(&["close", "open", "high", "low"]),
                values.source,
                Message::Source,
            ),
        ),
    ];
    Widget::column(vec![
        Widget::Grid(Grid {
            columns: 2,
            widths: Vec::new(),
            rows: RowHeight::Fit,
            gap: Gap::Medium,
            children: rows.into_iter().flatten().collect(),
        }),
        Widget::button(Key(6), "Apply", Message::Apply),
    ])
}

impl Form {
    fn apply(&mut self, message: Message) {
        match message {
            Message::Name(name) => self.values.name = name,
            Message::Period(period) => self.values.period = period,
            Message::Bands(bands) => self.values.bands = bands,
            Message::Timeframe(timeframe) => self.values.timeframe = timeframe,
            Message::Source(source) => self.values.source = source,
            Message::Apply => self.applied = true,
        }
    }

    /// Applies what the widgets sent, puts what they copied on the clipboard, and says what the
    /// event did.
    fn handled(&mut self, response: Response<Message>) -> Handled {
        if let Some(text) = &response.copied
            && let Err(error) = write_clipboard(text)
        {
            log(LogLevel::Warn, &format!("couldn't copy: {error}"));
        }
        let mut wake = false;
        for message in response.messages {
            wake |= message == Message::Apply;
            self.apply(message);
        }
        Handled {
            used: response.used,
            redraw: response.redraw,
            wake,
            cursor: abi_cursor(response.cursor),
        }
    }
}

fn abi_cursor(cursor: achart_ui::Cursor) -> Cursor {
    match cursor {
        achart_ui::Cursor::Arrow => Cursor::Arrow,
        achart_ui::Cursor::Hand => Cursor::Hand,
        achart_ui::Cursor::Text => Cursor::Text,
        achart_ui::Cursor::ResizeLeftRight => Cursor::ResizeLeftRight,
    }
}

fn period(value: f64) -> Widget<'static, Message> {
    Widget::NumberField(NumberField {
        key: Key(2),
        value,
        sends_shown: false,
        min: 1.0,
        max: 500.0,
        step: 1.0,
        unit: "bars".into(),
        label: "Period".into(),
        on_change: Some(Handler::new(Message::Period)),
    })
}

fn strings(options: &[&'static str]) -> Vec<Cow<'static, str>> {
    options
        .iter()
        .map(|&option| Cow::Borrowed(option))
        .collect()
}

fn period_schema() -> Schema {
    Schema {
        columns: vec![ColumnSpec::new("period", ColumnType::F64)],
        key: None,
        tags: Vec::new(),
    }
}

impl Node for Form {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![period_schema()]
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        if !self.applied || self.written == Some(self.values.period) {
            return Ok(vec![Vec::new()]);
        }
        self.written = Some(self.values.period);
        let period = Dataset::new(
            vec![Column::new(
                "period",
                ColumnValues::F64(vec![self.values.period]),
            )],
            None,
        )
        .map_err(|error| NodeError {
            message: error.to_string(),
        })?;
        Ok(vec![vec![Change::Reset(period)]])
    }
}

impl Panel for Form {
    fn view(
        &mut self,
        view: &View,
        lengths: &Lengths,
        measure: &dyn Measure,
    ) -> Result<Viewed, String> {
        let area = Area {
            width: view.width,
            height: view.height,
            focused: view.focused,
        };
        let frame = self.ui.view(&tree(&self.values), area, lengths, measure);
        let mut commands = frame.commands;
        commands.push(Command::FillRects {
            color: self.swatch,
            rects: vec![swatch(view)],
        });
        Ok(Viewed {
            commands,
            title: "Form".into(),
            text_area: frame.text_area.map(|area| TextArea {
                field: area.field,
                caret: area.caret,
            }),
            popover: frame.popover.map(|popover| Popover {
                rect: popover.rect,
                commands: popover.commands,
            }),
        })
    }

    fn input(
        &mut self,
        event: &panel::Event,
        lengths: &Lengths,
        measure: &dyn Measure,
    ) -> Result<Handled, String> {
        let tree = tree(&self.values);
        let response = match event {
            panel::Event::Input(input) => self.ui.input(&tree, input, lengths, measure),
            panel::Event::Text(text) => self.ui.text(&tree, text, lengths, measure),
        };
        drop(tree);
        Ok(self.handled(response))
    }
}

/// The side of the swatch, in pixels.
const SWATCH: f32 = 12.0;

/// Where the swatch is in a panel of `view`'s size: a square in the bottom right corner.
fn swatch(view: &View) -> Rect {
    Rect {
        x: view.width - SWATCH,
        y: view.height - SWATCH,
        width: SWATCH,
        height: SWATCH,
    }
}

/// The form's one setting: the swatch's colour. A panel's schema has no style groups, so it is
/// an input.
const SETTINGS: SettingsSchema = SettingsSchema::new(&[Group::inputs(
    "Swatch",
    &[Field::colour("swatch", "Swatch", "{color.accent}")],
)]);

/// Builds the form with a period of 14 and the rest empty, and the swatch in the colour of the
/// setting `swatch`, or the accent without one. A `swatch` that isn't a colour refuses the
/// settings.
fn form(settings: &Settings) -> Result<Form, String> {
    let swatch = match settings.get("swatch") {
        None => ColorToken::Accent.into(),
        Some(_) => Paint::from_setting(settings.str("swatch")?).ok_or("swatch isn't a colour")?,
    };
    Ok(Form {
        swatch,
        values: Values {
            name: String::new(),
            period: 14.0,
            bands: false,
            timeframe: 0,
            source: 0,
        },
        ui: Ui::new(),
        applied: false,
        written: None,
    })
}

achart_sdk::panel_plugin!(
    form,
    id = "test.form",
    settings = SETTINGS,
    permissions = [Permission::Clipboard]
);

#[cfg(test)]
mod tests;
