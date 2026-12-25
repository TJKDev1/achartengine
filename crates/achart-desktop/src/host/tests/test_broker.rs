//! What the tests with the test broker (`achart-test-plugin-broker`) share, and a node that shows
//! something.

use std::cell::Cell;
use std::rc::Rc;

use achart_abi::{Settings, SettingsCodec as _};
use achart_core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Graph, Input, Node,
    NodeDescription, NodeError, NodeId, OutputPort, Schema, Timestamp,
};
use achart_host::read_manifest;

use super::wasm;
use crate::{Host, YourDefaults};

pub(in crate::host) const SECOND: i64 = 1_000_000_000;

/// A source of bars, one for each step it is woken in, with the close the test sets. If the clock
/// goes back, a bar has the time of the last one.
#[derive(Debug)]
pub(in crate::host) struct Bars {
    close: Rc<Cell<f64>>,
    last: Timestamp,
}

impl Bars {
    pub(in crate::host) fn new(close: &Rc<Cell<f64>>) -> Self {
        Self {
            close: Rc::clone(close),
            last: Timestamp(0),
        }
    }
}

impl Node for Bars {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![Schema {
            columns: vec![
                ColumnSpec::new("time", ColumnType::Timestamp),
                ColumnSpec::new("close", ColumnType::F64),
            ],
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        }]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        self.last = self.last.max(context.now());
        let row = Dataset::new(
            vec![
                Column::new("time", ColumnValues::Timestamp(vec![self.last])),
                Column::new("close", ColumnValues::F64(vec![self.close.get()])),
            ],
            Some("time"),
        );
        let row = row.map_err(|error| NodeError {
            message: error.to_string(),
        })?;
        Ok(vec![vec![sent(context.starting_over(), row)]])
    }
}

/// `rows` as a source sends them: with a reset when it starts over, and else appended.
pub(in crate::host) fn sent(starts_over: bool, rows: Dataset) -> Change {
    if starts_over {
        Change::Reset(rows)
    } else {
        Change::Append(rows)
    }
}

/// The description of a native node, which only names it.
pub(crate) fn native(kind: &str) -> NodeDescription {
    NodeDescription {
        kind: kind.into(),
        settings: Vec::new(),
        settings_version: 0,
    }
}

/// Loads the test broker with every permission it asks for.
pub(in crate::host) fn load_broker(host: &mut Host) {
    let wasm = wasm("achart-test-plugin-broker");
    let manifest = read_manifest(&wasm).unwrap();
    host.load_plugin(&wasm, &manifest.permissions).unwrap();
}

/// Adds a node of the test broker of `kind`.
pub(crate) fn add_broker(host: &mut Host, kind: &str) -> NodeId {
    let settings = broker_settings(kind);
    host.add_node("test.broker", settings, YourDefaults::none())
        .unwrap()
}

/// The settings of a test broker of `kind`.
pub(in crate::host) fn broker_settings(kind: &str) -> Vec<u8> {
    Settings::new().with("kind", kind).encode().unwrap()
}

/// A node without outputs that may go without its inputs, as a panel does.
#[derive(Debug)]
struct Viewer(Vec<Schema>);

impl Node for Viewer {
    fn inputs(&self) -> Vec<Schema> {
        self.0.clone()
    }

    fn input_is_optional(&self, _: usize) -> bool {
        true
    }

    fn outputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn update(
        &mut self,
        _: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(Vec::new())
    }
}

/// A node with the optional inputs `inputs` and no outputs.
pub(in crate::host) fn viewer(inputs: Vec<Schema>) -> Box<dyn Node> {
    Box::new(Viewer(inputs))
}

/// Adds a node with an input for each of `reads`, unconnected, that takes that output.
pub(in crate::host) fn add_viewer(graph: &mut Graph, reads: &[OutputPort]) -> NodeId {
    // With any key, since some of the test plugins don't name the column of theirs, and an empty
    // table needs it.
    let schema = |&port| Schema {
        key: None,
        ..graph.output_schema(port).unwrap().clone()
    };
    let inputs = reads.iter().map(schema).collect();
    graph.add_node(viewer(inputs), native("viewer"))
}
