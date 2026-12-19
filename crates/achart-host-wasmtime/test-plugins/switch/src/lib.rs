//! A compute plugin for `achart-desktop`'s tests: a contained plugin whose toggle may be a step of
//! a palette plan (#512).
//!
//! It asks for no permission and offers two toggles that start off: `labels`, which it marks
//! undoable and plannable, and `flip`, which it doesn't. It reports each toggle's state when the
//! node is built and each time the command runs (ADR 0078), and outputs `labels` as one row,
//! `on` at the update's time, `1.0` or `0.0`. It has no settings and no inputs, so it updates
//! only when it's woken, as the app does when a command arrives.

use achart_sdk::Settings;
use achart_sdk::commands::{Command, CommandFlags, Commands};
use achart_sdk::core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Input, Node, NodeError,
    Schema,
};
use achart_sdk::host::HostError;
use achart_sdk::host::command::{self, Handling};

const COMMANDS: Commands = Commands {
    commands: &[
        Command::new("labels", "Labels").with_flags(CommandFlags::PLANNABLE_TOGGLE),
        Command::new("flip", "Flip").with_flags(CommandFlags::TOGGLE),
    ],
    keybindings: &[],
    menu: &[],
};

/// Flips its toggles on command.
#[derive(Debug)]
struct Switch {
    commands: Handling,
    labels: bool,
    flip: bool,
}

impl Switch {
    /// Flips the toggle `command` names and reports its state.
    fn run(&mut self, command: &str) -> Result<(), NodeError> {
        let state = match command {
            "labels" => &mut self.labels,
            "flip" => &mut self.flip,
            other => {
                return Err(NodeError {
                    message: format!("no command `{other}`"),
                });
            }
        };
        *state = !*state;
        command::set_state(command, *state).map_err(node_error)
    }
}

impl Node for Switch {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![Schema {
            columns: vec![ColumnSpec::new("on", ColumnType::F64)],
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        }]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let mut ran = false;
        while let Some(invocation) = self.commands.next_invocation() {
            self.run(&invocation.map_err(node_error)?.command)?;
            ran = true;
        }
        if !ran {
            return Ok(vec![Vec::new()]);
        }
        let on = if self.labels { 1.0 } else { 0.0 };
        let row = Dataset::new(
            vec![
                Column::new("time", ColumnValues::Timestamp(vec![context.now()])),
                Column::new("on", ColumnValues::F64(vec![on])),
            ],
            Some("time"),
        )
        .map_err(|error| NodeError {
            message: error.to_string(),
        })?;
        Ok(vec![vec![Change::Reset(row)]])
    }
}

fn node_error(error: HostError) -> NodeError {
    NodeError {
        message: error.message,
    }
}

/// Starts taking commands, with both toggles off.
fn switch(_settings: &Settings) -> Result<Switch, String> {
    let switch = Switch {
        commands: command::handle().map_err(|error| error.message)?,
        labels: false,
        flip: false,
    };
    // A host that keeps no states refuses the reports, and the switch runs without them.
    let _reported = command::set_state("labels", switch.labels);
    let _reported = command::set_state("flip", switch.flip);
    Ok(switch)
}

achart_sdk::compute_plugin!(switch, id = "test.switch", commands = COMMANDS);

#[cfg(test)]
mod tests;
