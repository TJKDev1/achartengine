//! A panel plugin for `achart-host-wasmtime`'s tests: a button that counts its clicks, built
//! with `panel_plugin!` (ADR 0063).
//!
//! It lays the button out with the theme's lengths and the measured width of its label. A press
//! on the button counts a click and wakes the panel's node, whose next update writes the count
//! on its one output. The key `m` opens and closes a menu, drawn as the popover, and text the
//! input method commits goes onto the label.
//!
//! With the setting `probe` set to true, the panel tries a storage call in each View and Input
//! and a text measure in each update, and its title lists what the host answered, so a test
//! can see which calls the host takes when.

use achart_sdk::core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Input, Node, NodeError,
    Schema,
};
use achart_sdk::draw::input::{Button, Input as Event, Key, KeyState, PointerAction, TextEvent};
use achart_sdk::draw::text::{Measure, Metrics, Run};
use achart_sdk::draw::theme::{ColorToken, FontToken, LengthToken, Lengths, WeightToken};
use achart_sdk::draw::{Command, Font, Length, Point, Rect, Weight};
use achart_sdk::host::{measure_text, storage};
use achart_sdk::panel::{self, Cursor, Handled, Popover, TextArea, View, Viewed};
use achart_sdk::{Panel, Permission, Settings};

/// The button and what it counted.
#[derive(Debug)]
struct Clicker {
    label: String,
    clicks: u32,
    /// The count the node last wrote, or `None` before its first update.
    written: Option<u32>,
    menu: bool,
    typing: bool,
    probe: bool,
    /// What the host answered each call the probe made, oldest first.
    answers: Vec<String>,
}

/// Where the button is and how its label measures.
struct Layout {
    button: Rect,
    label: String,
    size: f32,
    padding: f32,
    metrics: Metrics,
}

impl Clicker {
    fn layout(&self, lengths: &Lengths, measure: &dyn Measure) -> Layout {
        let gap = lengths.length(LengthToken::MediumSpace);
        let padding = lengths.length(LengthToken::SmallSpace);
        let size = lengths.length(LengthToken::TextMd);
        let label = format!("{} {}", self.label, self.clicks);
        let metrics = measure.measure(&run(&label, size));
        let button = Rect {
            x: gap,
            y: gap,
            width: metrics.advance + 2.0 * padding,
            height: metrics.height() + 2.0 * padding,
        };
        Layout {
            button,
            label,
            size,
            padding,
            metrics,
        }
    }

    /// Tries a storage call, when the settings ask, and notes what the host answered.
    fn probe_storage(&mut self, during: &str) {
        if self.probe {
            let answer = match storage::get("key") {
                Ok(_token) => "took the call".into(),
                Err(error) => error.to_string(),
            };
            self.answers.push(format!("{during}: {answer}"));
        }
    }
}

fn run(content: &str, size: f32) -> Run<'_> {
    Run {
        content,
        size,
        font: Font::Token(FontToken::Ui),
        weight: Weight::Token(WeightToken::Text),
    }
}

fn contains(rect: Rect, point: Point) -> bool {
    point.x >= rect.x
        && point.x < rect.x + rect.width
        && point.y >= rect.y
        && point.y < rect.y + rect.height
}

fn clicks_schema() -> Schema {
    Schema {
        columns: vec![ColumnSpec::new("clicks", ColumnType::F64)],
        key: None,
        tags: Vec::new(),
    }
}

impl Node for Clicker {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![clicks_schema()]
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        if self.probe {
            let answer = match measure_text(&run("x", 10.0)) {
                Ok(_metrics) => "measured".into(),
                Err(error) => error.to_string(),
            };
            self.answers.push(format!("update: {answer}"));
        }
        if self.written == Some(self.clicks) {
            return Ok(vec![Vec::new()]);
        }
        self.written = Some(self.clicks);
        let clicks = Dataset::new(
            vec![Column::new(
                "clicks",
                ColumnValues::F64(vec![f64::from(self.clicks)]),
            )],
            None,
        )
        .map_err(|error| NodeError {
            message: error.to_string(),
        })?;
        Ok(vec![vec![Change::Reset(clicks)]])
    }
}

impl Panel for Clicker {
    fn view(
        &mut self,
        view: &View,
        lengths: &Lengths,
        measure: &dyn Measure,
    ) -> Result<Viewed, String> {
        self.probe_storage("view");
        let layout = self.layout(lengths, measure);
        let Layout {
            button,
            padding,
            size,
            ..
        } = layout;
        let text_x = button.x + padding;
        let text_y = button.y + padding;
        let commands = vec![
            Command::FillRects {
                color: ColorToken::Accent.into(),
                rects: vec![button],
            },
            Command::Text {
                origin: Point::new(text_x, text_y + layout.metrics.ascent),
                content: layout.label,
                size: Length::Pixels(size),
                color: ColorToken::OnAccent.into(),
                font: Font::Token(FontToken::Ui),
                weight: Weight::Token(WeightToken::Text),
            },
        ];
        let text_area = self.typing.then(|| TextArea {
            field: button,
            caret: Rect {
                x: text_x + layout.metrics.advance,
                y: text_y,
                width: 1.0,
                height: layout.metrics.height(),
            },
        });
        let popover = (self.menu && view.focused).then(|| {
            let rect = Rect {
                x: button.x,
                y: button.y + button.height,
                width: button.width,
                height: 2.0 * size,
            };
            Popover {
                rect,
                commands: vec![Command::FillRects {
                    color: ColorToken::Surface2.into(),
                    rects: vec![rect],
                }],
            }
        });
        let title = if self.probe {
            self.answers.join("; ")
        } else {
            "Clicks".into()
        };
        Ok(Viewed {
            commands,
            title,
            text_area,
            popover,
        })
    }

    fn input(
        &mut self,
        event: &panel::Event,
        lengths: &Lengths,
        measure: &dyn Measure,
    ) -> Result<Handled, String> {
        self.probe_storage("input");
        let button = self.layout(lengths, measure).button;
        let redrawn = |cursor| Handled {
            used: true,
            redraw: true,
            wake: false,
            cursor,
        };
        Ok(match event {
            panel::Event::Input(Event::Pointer(pointer)) if contains(button, pointer.point) => {
                match pointer.action {
                    PointerAction::Pressed(Button::Primary) => {
                        self.clicks += 1;
                        Handled {
                            wake: true,
                            ..redrawn(Cursor::Hand)
                        }
                    }
                    PointerAction::Moved
                    | PointerAction::Pressed(_)
                    | PointerAction::Released(_)
                    | PointerAction::Left => Handled {
                        cursor: Cursor::Hand,
                        ..Handled::default()
                    },
                }
            }
            panel::Event::Input(Event::Key(key))
                if key.state == KeyState::Pressed && key.key == Key::Character("m".into()) =>
            {
                self.menu = !self.menu;
                redrawn(Cursor::Arrow)
            }
            panel::Event::Text(TextEvent::FocusGained) => {
                self.typing = true;
                redrawn(Cursor::Text)
            }
            panel::Event::Text(TextEvent::FocusLost) => {
                self.typing = false;
                redrawn(Cursor::Arrow)
            }
            panel::Event::Text(TextEvent::Commit(text)) => {
                self.label.push_str(text);
                redrawn(Cursor::Text)
            }
            panel::Event::Input(_) | panel::Event::Text(TextEvent::Preedit { .. }) => {
                Handled::default()
            }
        })
    }
}

/// Builds the button, labelled "Clicks", from the settings: `probe`, if true, tries host calls.
/// A `probe` that isn't a bool refuses the settings.
fn clicker(settings: &Settings) -> Result<Clicker, String> {
    let probe = settings.get("probe").is_some() && settings.bool("probe")?;
    Ok(Clicker {
        label: "Clicks".into(),
        clicks: 0,
        written: None,
        menu: false,
        typing: false,
        probe,
        answers: Vec::new(),
    })
}

achart_sdk::panel_plugin!(
    clicker,
    id = "test.panel",
    permissions = [Permission::Storage]
);

#[cfg(test)]
mod tests;
