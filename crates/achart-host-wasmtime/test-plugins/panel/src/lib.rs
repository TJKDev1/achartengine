//! A panel plugin for `achart-host-wasmtime`'s tests: a button that counts its clicks, built
//! with `panel_plugin!` (ADR 0063).
//!
//! It lays the button out with the theme's lengths and the measured width of its label. A press
//! on the button counts a click and wakes the panel's node, whose next update writes the count
//! on its one output. The key `m` opens and closes a menu, drawn as the popover, and text the
//! input method commits goes onto the label.
//!
//! With the setting `probe` set to true, the panel tries a storage call and a clipboard write in
//! each View and Input, and a text measure and a clipboard write in each update, and its title
//! lists what the host answered, so a test can see which calls the host takes when. With `buttons`
//! set to a number, it draws that many buttons in rows of ten, each with a label it measures, and
//! only the first counts clicks, so a benchmark can view a panel of 100 widgets (ADR 0070). With
//! `fail` set to `trap`, each View and Input traps, and with `spin`, each View measures text until
//! the host stops it, so a host's tests fail a panel without depending on the machine's speed. The
//! probe also notes where the pointer left the panel, and asks for a redraw to show it.

use achart_sdk::core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Input, Node, NodeError,
    Schema,
};
use achart_sdk::draw::input::{Button, Input as Event, Key, KeyState, PointerAction, TextEvent};
use achart_sdk::draw::text::{Measure, Metrics, Run};
use achart_sdk::draw::theme::{ColorToken, FontToken, LengthToken, Lengths, WeightToken};
use achart_sdk::draw::{Command, Font, Length, Point, Rect, Weight};
use achart_sdk::host::{measure_text, storage, write_clipboard};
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
    /// How many buttons the panel draws, at least one.
    buttons: usize,
    /// Where the last View put the buttons, which Input hit-tests until the next View.
    placed: Vec<Rect>,
    /// How each View fails, if it does.
    fail: Fail,
}

/// How a View fails, for a host's tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fail {
    /// It doesn't.
    Never,
    /// A View or an Input traps.
    Trap,
    /// It measures text until the host stops it, by fuel or a deadline.
    Spin,
}

/// The width of each button's cell after the first, in pixels.
const CELL_WIDTH: f32 = 160.0;
/// The buttons in a row.
const ROW: usize = 10;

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

    /// Keeps where the first button is, at `first`, and places the others after it, and returns
    /// what draws the others.
    fn place(
        &mut self,
        first: Rect,
        padding: f32,
        size: f32,
        measure: &dyn Measure,
    ) -> Vec<Command> {
        self.placed = vec![first];
        let mut commands = Vec::new();
        for index in 1..self.buttons {
            let (rect, drawn) = extra_button(index, first, padding, size, measure);
            self.placed.push(rect);
            commands.extend(drawn);
        }
        commands
    }

    /// Where the first button is: where the last View put it, or laid out now before one.
    fn first_button(&self, lengths: &Lengths, measure: &dyn Measure) -> Rect {
        match self.placed.first() {
            Some(&button) => button,
            None => self.layout(lengths, measure).button,
        }
    }

    /// Whether `point` is over a button the last View placed.
    fn over_button(&self, point: Point) -> bool {
        self.placed.iter().any(|&rect| contains(rect, point))
    }

    /// Traps or probes before an Input, as the settings ask, and returns the answer to the
    /// event if that settled it.
    fn before_input(&mut self, event: &panel::Event) -> Result<Option<Handled>, String> {
        if self.fail == Fail::Trap {
            trap()?;
        }
        self.probe_calls("input");
        Ok(self.probe_left(event).then(|| Handled {
            redraw: true,
            ..Handled::default()
        }))
    }

    /// Notes where the pointer left the panel, when the settings ask, and says whether it did,
    /// so the panel asks for a redraw to show the note.
    fn probe_left(&mut self, event: &panel::Event) -> bool {
        if let panel::Event::Input(Event::Pointer(pointer)) = event
            && self.probe
            && pointer.action == PointerAction::Left
        {
            let Point { x, y } = pointer.point;
            self.answers.push(format!("left at {x} {y}"));
            return true;
        }
        false
    }

    /// Tries a storage call and a clipboard write, when the settings ask, and notes what the
    /// host answered.
    fn probe_calls(&mut self, during: &str) {
        if self.probe {
            let answer = match storage::get("key") {
                Ok(_token) => "took the call".into(),
                Err(error) => error.to_string(),
            };
            self.answers.push(format!("{during}: {answer}"));
            self.probe_copy(during);
        }
    }

    /// Writes the label to the clipboard and notes what the host answered.
    fn probe_copy(&mut self, during: &str) {
        let answer = match write_clipboard(&self.label) {
            Ok(()) => "copied".into(),
            Err(error) => error.to_string(),
        };
        self.answers.push(format!("{during} copy: {answer}"));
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
            self.probe_copy("update");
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
        self.probe_calls("view");
        fail(self.fail, measure)?;
        let layout = self.layout(lengths, measure);
        let Layout {
            button,
            padding,
            size,
            ..
        } = layout;
        let text_x = button.x + padding;
        let text_y = button.y + padding;
        let mut commands = vec![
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
        let popover = (self.menu && view.focused).then(|| menu(button, size));
        commands.extend(self.place(button, padding, size, measure));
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
        if let Some(handled) = self.before_input(event)? {
            return Ok(handled);
        }
        let button = self.first_button(lengths, measure);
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
            panel::Event::Input(Event::Pointer(pointer)) if self.over_button(pointer.point) => {
                Handled {
                    cursor: Cursor::Hand,
                    ..Handled::default()
                }
            }
            panel::Event::Input(_) | panel::Event::Text(TextEvent::Preedit { .. }) => {
                Handled::default()
            }
        })
    }
}

/// The menu, drawn as the popover below `button`, two text sizes high.
fn menu(button: Rect, size: f32) -> Popover {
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
}

/// Fails a View as `how` says. Natively a trap is an error, since only a wasm build can trap.
fn fail(how: Fail, measure: &dyn Measure) -> Result<(), String> {
    match how {
        Fail::Never => Ok(()),
        Fail::Trap => trap(),
        Fail::Spin => loop {
            let _metrics = measure.measure(&run("spin", 10.0));
        },
    }
}

#[cfg(target_arch = "wasm32")]
fn trap() -> Result<(), String> {
    core::arch::wasm32::unreachable()
}

#[cfg(not(target_arch = "wasm32"))]
fn trap() -> Result<(), String> {
    Err("a View traps in a wasm build".into())
}

/// Button `index` after the first, which sits at `first`, in rows of [`ROW`] cells
/// [`CELL_WIDTH`] wide: its rect and its fill and label, which it measures.
fn extra_button(
    index: usize,
    first: Rect,
    padding: f32,
    size: f32,
    measure: &dyn Measure,
) -> (Rect, [Command; 2]) {
    let label = format!("Button {index}");
    let metrics = measure.measure(&run(&label, size));
    let (column, row) = (index % ROW, index / ROW);
    let rect = Rect {
        x: first.x + cells(column) * CELL_WIDTH,
        y: first.y + cells(row) * (first.height + padding),
        width: metrics.advance + 2.0 * padding,
        height: first.height,
    };
    let drawn = [
        Command::FillRects {
            color: ColorToken::Surface2.into(),
            rects: vec![rect],
        },
        Command::Text {
            origin: Point::new(rect.x + padding, rect.y + padding + metrics.ascent),
            content: label,
            size: Length::Pixels(size),
            color: ColorToken::Text.into(),
            font: Font::Token(FontToken::Ui),
            weight: Weight::Token(WeightToken::Text),
        },
    ];
    (rect, drawn)
}

/// `count` cells as a distance in cells: a row holds ten, and a panel a few hundred rows.
#[expect(
    clippy::cast_precision_loss,
    reason = "a panel holds far fewer than 2^24 buttons, which an f32 counts exactly"
)]
fn cells(count: usize) -> f32 {
    count as f32
}

/// Builds the button, labelled "Clicks", from the settings: `probe`, if true, tries host calls,
/// and `buttons`, if set, is how many buttons to draw. `fail`, if set, is `trap` or `spin`. A
/// `probe` that isn't a bool, a `buttons` that isn't a number from 1 to 10,000, or another
/// `fail`, refuses the settings.
fn clicker(settings: &Settings) -> Result<Clicker, String> {
    let probe = settings.get("probe").is_some() && settings.bool("probe")?;
    let buttons = match settings.get("buttons") {
        None => 1,
        Some(_) => usize::try_from(settings.int("buttons")?)
            .ok()
            .filter(|buttons| (1..=10_000).contains(buttons))
            .ok_or("buttons must be from 1 to 10,000")?,
    };
    let fail = match settings.get("fail") {
        None => Fail::Never,
        Some(_) => match settings.str("fail")? {
            "trap" => Fail::Trap,
            "spin" => Fail::Spin,
            _ => return Err("fail must be trap or spin".into()),
        },
    };
    Ok(Clicker {
        label: "Clicks".into(),
        clicks: 0,
        written: None,
        menu: false,
        typing: false,
        probe,
        answers: Vec::new(),
        buttons,
        placed: Vec::new(),
        fail,
    })
}

achart_sdk::panel_plugin!(
    clicker,
    id = "test.panel",
    permissions = [Permission::Storage, Permission::Clipboard]
);

#[cfg(test)]
mod tests;
