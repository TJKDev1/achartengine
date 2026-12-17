use achart_host_wasmtime::testing::plugin_node;
use achart_sdk::Settings;
use achart_sdk::SettingsCodec;
use achart_sdk::core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, ConnectError, Context, Dataset, Graph,
    Input, Node, NodeDescription, NodeError, NodeId, Schema, SchemaMismatch, Timestamp,
};

const FUEL: u64 = 10_000_000;

/// Two bars, at times 1 and 2, with a `close` and a `quantity`.
fn bars() -> Dataset {
    Dataset::new(
        vec![
            Column::new(
                "time",
                ColumnValues::Timestamp(vec![Timestamp(1), Timestamp(2)]),
            ),
            Column::new("close", ColumnValues::F64(vec![10.0, 11.0])),
            Column::new("quantity", ColumnValues::F64(vec![1.0, -1.0])),
        ],
        Some("time"),
    )
    .unwrap()
}

/// `columns`, keyed by time, with `tags`.
fn schema(columns: &[&str], tags: &[&str]) -> Schema {
    Schema {
        columns: columns
            .iter()
            .map(|&name| ColumnSpec::new(name, ColumnType::F64))
            .collect(),
        key: Some(ColumnType::Timestamp),
        tags: tags.iter().map(|&tag| tag.into()).collect(),
    }
}

/// Sends [`bars`] once, under a schema with their `close` and `quantity` and its `tags`.
#[derive(Debug)]
struct Source {
    tags: &'static [&'static str],
}

impl Node for Source {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![schema(&["close", "quantity"], self.tags)]
    }

    fn update(
        &mut self,
        _: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(vec![vec![Change::Reset(bars())]])
    }
}

/// Needs `input`, and does nothing with it.
#[derive(Debug)]
struct Reader {
    input: Schema,
}

impl Node for Reader {
    fn inputs(&self) -> Vec<Schema> {
        vec![self.input.clone()]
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

fn described(kind: &str) -> NodeDescription {
    NodeDescription {
        kind: kind.into(),
        settings: Vec::new(),
        settings_version: 1,
    }
}

/// A graph with a source of bars tagged `tags`, wired into the replay plugin.
fn source_into_replay(tags: &'static [&'static str]) -> (Graph, NodeId) {
    let wasm = achart_host_wasmtime::build_plugin!("achart-test-plugin-bar-replay").unwrap();
    let replay = plugin_node(&wasm, &Settings::new().encode().unwrap(), FUEL).unwrap();
    let mut graph = Graph::with_seed(1);
    let source = graph.add_node(Box::new(Source { tags }), described("source"));
    let replay = graph.add_node(replay, described("test.bar-replay"));
    graph.connect(source.output(0), replay.input(0)).unwrap();
    (graph, replay)
}

fn add_reader(graph: &mut Graph, input: Schema) -> NodeId {
    graph.add_node(Box::new(Reader { input }), described("reader"))
}

#[test]
fn the_plugin_passes_its_inputs_columns_on() {
    let (mut graph, replay) = source_into_replay(&[]);
    assert_eq!(
        graph.output_schema(replay.output(0)),
        Some(&schema(&["close", "quantity"], &[])),
        "the plugin derived its output from its input"
    );
    let reader = add_reader(&mut graph, schema(&["quantity"], &[]));
    graph.connect(replay.output(0), reader.input(0)).unwrap();
    graph.step(Timestamp(2)).unwrap();
    assert_eq!(
        graph.output(replay.output(0)),
        Some(&bars()),
        "the rows carry the column the plugin was never told about"
    );
}

#[test]
fn the_plugin_cant_pass_on_a_tag_it_wasnt_granted() {
    let (mut graph, replay) = source_into_replay(&["orders"]);
    assert_eq!(
        graph.output_schema(replay.output(0)),
        Some(&schema(&["close", "quantity"], &[])),
        "the plugin, without the orders grant, has no tag"
    );
    let broker = add_reader(&mut graph, schema(&["quantity"], &["orders"]));
    assert_eq!(
        graph.connect(replay.output(0), broker.input(0)),
        Err(ConnectError::Mismatch {
            from: replay.output(0),
            to: broker.input(0),
            mismatch: SchemaMismatch::MissingTag {
                tag: "orders".into(),
            },
        }),
        "a broker can't take orders through it"
    );
}
