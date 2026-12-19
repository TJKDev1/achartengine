//! A compute plugin for `achart-host-wasmtime`'s tests, which marks the crosshair when the app
//! runs its command (ADR 0052, ADR 0075).
//!
//! It offers four commands: `mark` (with an alias and keyword, bound to Control+M and in a
//! chart's context menu), `clear` (plain, bound to Escape and in its node's menu), `mark-at`
//! (with parameters `time` and `price`), and `show-marks`, a toggle that starts on and reports
//! its state when the node is built and each time the command runs (ADR 0078). It follows
//! the crosshair on `crosshair.1`.
//! `mark` adds a row at the point the menu gives, or else where the crosshair is, and
//! publishes that row's time as the selection on `selection.1`; with neither it does nothing.
//! `mark-at` marks the time and price from its arguments, or the schema's defaults when run
//! without arguments. `clear` removes the marks. Each change resets its one output, `price`
//! keyed by time. It has no settings and no inputs, so it updates only when it's woken, as the
//! app does when a message or a command arrives.

use achart_sdk::Settings;
use achart_sdk::commands::{
    Chord, Command, CommandFlags, Commands, Key, Keybinding, MenuContext, MenuEntry, Modifiers,
    NamedKey,
};
use achart_sdk::core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Input, Node, NodeError,
    Schema, Timestamp,
};
use achart_sdk::host::HostError;
use achart_sdk::host::bus::{self, Crosshair, Messages, Selected, Selection};
use achart_sdk::host::command::{self, Handling, Invocation};
use achart_sdk::settings_schema::{Field, Group, SettingsSchema};

/// The plugin's id, which it publishes its selections as.
const ID: &str = "test.marker";

const MARK_AT_PARAMS: SettingsSchema = SettingsSchema::new(&[Group::inputs(
    "Mark",
    &[
        Field::int("time", "Time", 0, 0..=1_000_000, 1),
        Field::f64("price", "Price", 0.0, 0.0..=1_000_000.0, 0.5),
    ],
)]);

const COMMANDS: Commands = Commands {
    commands: &[
        Command::new("mark", "Mark the crosshair")
            .with_aliases(&["m"])
            .with_keywords(&["crosshair"]),
        Command::new("clear", "Clear the marks"),
        Command::new("mark-at", "Mark at a point")
            .with_flags(CommandFlags::SENSITIVE)
            .with_parameters(MARK_AT_PARAMS),
        Command::new("show-marks", "Show marks").with_flags(CommandFlags::TOGGLE),
    ],
    keybindings: &[
        Keybinding {
            chord: Chord {
                modifiers: Modifiers::CONTROL,
                primary: false,
                key: Key::Character("m"),
            },
            command: "mark",
        },
        Keybinding {
            chord: Chord {
                modifiers: Modifiers::NONE,
                primary: false,
                key: Key::Named(NamedKey::Escape),
            },
            command: "clear",
        },
    ],
    menu: &[
        MenuEntry {
            context: MenuContext::Chart,
            command: "mark",
        },
        MenuEntry {
            context: MenuContext::Node,
            command: "clear",
        },
    ],
};

/// Marks the crosshair on command.
#[derive(Debug)]
struct Marker {
    commands: Handling,
    crosshairs: Messages<Crosshair>,
    /// Where the crosshair is, as time and price, if it's over a chart's prices.
    crosshair: Option<(Timestamp, f64)>,
    /// The marks, sorted by time, one mark per time.
    marks: Vec<(Timestamp, f64)>,
    /// Whether `show-marks` is on. It changes no output: it is there to report.
    shown: bool,
}

impl Marker {
    /// Follows the crosshair messages that arrived since the last update.
    fn follow_crosshair(&mut self) -> Result<(), NodeError> {
        while let Some(crosshair) = self.crosshairs.next_message() {
            let crosshair = crosshair.map_err(node_error)?;
            self.crosshair = crosshair.at.and_then(|at| Some((at.time, at.price?)));
        }
        Ok(())
    }

    /// Runs `invocation`, and returns whether the marks changed.
    fn run(&mut self, invocation: &Invocation) -> Result<bool, NodeError> {
        match invocation.command.as_str() {
            "mark" => self.mark(invocation),
            "mark-at" => self.mark_at(invocation),
            "clear" => {
                let had_marks = !self.marks.is_empty();
                self.marks.clear();
                Ok(had_marks)
            }
            "show-marks" => {
                self.shown = !self.shown;
                command::set_state("show-marks", self.shown).map_err(node_error)?;
                Ok(false)
            }
            other => Err(NodeError {
                message: format!("no command `{other}`"),
            }),
        }
    }

    /// Marks the point given in `invocation.arguments`, or the schema's defaults when none
    /// arrived.
    fn mark_at(&mut self, invocation: &Invocation) -> Result<bool, NodeError> {
        let arguments = invocation
            .arguments
            .clone()
            .unwrap_or_else(|| MARK_AT_PARAMS.defaults());
        let time = Timestamp(arguments.int("time").map_err(|error| NodeError {
            message: error.to_string(),
        })?);
        let price = arguments.f64("price").map_err(|error| NodeError {
            message: error.to_string(),
        })?;
        self.record_mark(time, price)
    }

    /// Marks the point a chart's menu gives, or else the crosshair, and selects the mark's
    /// row. Returns whether the marks changed.
    fn mark(&mut self, invocation: &Invocation) -> Result<bool, NodeError> {
        let point = invocation
            .point
            .map(|point| (point.time, point.price))
            .or(self.crosshair);
        let Some((time, price)) = point else {
            return Ok(false);
        };
        self.record_mark(time, price)
    }

    fn record_mark(&mut self, time: Timestamp, price: f64) -> Result<bool, NodeError> {
        match self
            .marks
            .binary_search_by(|&(marked, _)| marked.cmp(&time))
        {
            Ok(slot) => {
                if let Some(mark) = self.marks.get_mut(slot) {
                    *mark = (time, price);
                }
            }
            Err(slot) => self.marks.insert(slot, (time, price)),
        }
        let selection = Selection {
            source: ID.into(),
            selected: Selected::Rows {
                from: time,
                to: time,
            },
        };
        bus::publish_message(&selection).map_err(node_error)?;
        Ok(true)
    }

    /// The marks as a dataset.
    fn dataset(&self) -> Result<Dataset, NodeError> {
        let (times, prices) = self.marks.iter().copied().unzip();
        Dataset::new(
            vec![
                Column::new("time", ColumnValues::Timestamp(times)),
                Column::new("price", ColumnValues::F64(prices)),
            ],
            Some("time"),
        )
        .map_err(|error| NodeError {
            message: error.to_string(),
        })
    }
}

impl Node for Marker {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![Schema {
            columns: vec![ColumnSpec::new("price", ColumnType::F64)],
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        }]
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        self.follow_crosshair()?;
        let mut changed = false;
        while let Some(invocation) = self.commands.next_invocation() {
            changed |= self.run(&invocation.map_err(node_error)?)?;
        }
        if !changed {
            return Ok(vec![Vec::new()]);
        }
        Ok(vec![vec![Change::Reset(self.dataset()?)]])
    }
}

fn node_error(error: HostError) -> NodeError {
    NodeError {
        message: error.message,
    }
}

/// Starts taking commands and following the crosshair.
fn marker(_settings: &Settings) -> Result<Marker, String> {
    let marker = Marker {
        commands: command::handle().map_err(|error| error.message)?,
        crosshairs: bus::subscribe_to().map_err(|error| error.message)?,
        crosshair: None,
        marks: Vec::new(),
        shown: true,
    };
    // A host that keeps no states refuses the report, and the marker runs without it.
    let _reported = command::set_state("show-marks", marker.shown);
    Ok(marker)
}

achart_sdk::compute_plugin!(
    marker,
    id = "test.marker",
    commands = COMMANDS,
    permissions = [achart_sdk::Permission::Bus {
        publish: &[bus::SELECTION],
        subscribe: &[bus::CROSSHAIR],
    }]
);

#[cfg(test)]
mod tests;
