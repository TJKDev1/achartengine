use achart_core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Graph, Input, Node,
    NodeDescription, NodeError, NodeFactory, NodeId, Schema, Timestamp,
};
use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

use super::{ReloadError, reload};

fn schema() -> Schema {
    Schema {
        columns: vec![ColumnSpec::new("value", ColumnType::I64)],
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

/// A source standing in for a plugin's module: each update it outputs one row, the
/// module's `version` times 100 plus its setting.
#[derive(Debug)]
struct Stamp {
    value: i64,
}

impl Node for Stamp {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![schema()]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let row = Dataset::new(
            vec![
                Column::new("time", ColumnValues::Timestamp(vec![context.now()])),
                Column::new("value", ColumnValues::I64(vec![self.value])),
            ],
            Some("time"),
        )
        .map_err(|error| NodeError {
            message: error.to_string(),
        })?;
        Ok(vec![vec![Change::Reset(row)]])
    }
}

/// Passes its input on as a reset of the whole dataset.
#[derive(Debug)]
struct Relay;

impl Node for Relay {
    fn inputs(&self) -> Vec<Schema> {
        vec![schema()]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![schema()]
    }

    fn update(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let changes = inputs
            .first()
            .map(|input| vec![Change::Reset(input.dataset.clone())])
            .unwrap_or_default();
        Ok(vec![changes])
    }
}

/// Builds `plugin#1` and `plugin#2` as two versions of a plugin, `other#1` as another plugin,
/// and `relay`. A plugin's setting is one byte.
fn factory(description: &NodeDescription) -> Result<Box<dyn Node>, NodeError> {
    let setting = i64::from(description.settings.first().copied().unwrap_or(0));
    let version = match description.kind.as_str() {
        "relay" => return Ok(Box::new(Relay)),
        "plugin#1" | "other#1" => 1,
        "plugin#2" => 2,
        unknown => {
            return Err(NodeError {
                message: alloc::format!("no module for {unknown}"),
            });
        }
    };
    Ok(Box::new(Stamp {
        value: version * 100 + setting,
    }))
}

/// A factory that knows only the first version of each plugin, as an app whose new module
/// didn't compile.
fn old_modules_only(description: &NodeDescription) -> Result<Box<dyn Node>, NodeError> {
    if description.kind == "plugin#2" {
        return Err(NodeError {
            message: "the new module doesn't compile".to_owned(),
        });
    }
    factory(description)
}

fn describe(kind: &str, setting: u8) -> NodeDescription {
    NodeDescription {
        kind: kind.to_owned(),
        settings: vec![setting],
        settings_version: 1,
    }
}

/// Two nodes of `plugin#1`, with settings 3 and 4, the first feeding a relay, and a node of
/// `other#1`, stepped once at time 1.
struct Fixture {
    graph: Graph,
    first: NodeId,
    second: NodeId,
    relay: NodeId,
    other: NodeId,
}

impl Fixture {
    fn new() -> Self {
        let mut graph = Graph::new();
        let first = graph
            .add_described(describe("plugin#1", 3), &mut factory)
            .unwrap();
        let relay = graph
            .add_described(describe("relay", 0), &mut factory)
            .unwrap();
        let other = graph
            .add_described(describe("other#1", 5), &mut factory)
            .unwrap();
        let second = graph
            .add_described(describe("plugin#1", 4), &mut factory)
            .unwrap();
        graph.connect(first.output(0), relay.input(0)).unwrap();
        let mut fixture = Self {
            graph,
            first,
            second,
            relay,
            other,
        };
        fixture.step(1);
        fixture
    }

    /// Wakes the sources and steps at `time`.
    fn step(&mut self, time: i64) {
        for node in [self.first, self.second, self.other] {
            self.graph.wake(node);
        }
        self.graph.step(Timestamp(time)).unwrap();
    }

    /// The value on `node`'s output.
    fn value(&self, node: NodeId) -> Option<i64> {
        let dataset = self.graph.output(node.output(0))?;
        match &dataset.column("value")?.values {
            ColumnValues::I64(values) => values.first().copied(),
            ColumnValues::F64(_)
            | ColumnValues::Timestamp(_)
            | ColumnValues::Str(_)
            | ColumnValues::Bool(_) => None,
        }
    }

    fn values(&self) -> [Option<i64>; 4] {
        [self.first, self.second, self.relay, self.other].map(|node| self.value(node))
    }

    fn kinds(&self) -> Vec<(NodeId, NodeDescription)> {
        self.graph
            .descriptions()
            .map(|(node, description)| (node, description.clone()))
            .collect()
    }
}

#[test]
fn reload_builds_the_plugins_nodes_from_the_new_module() {
    let mut fixture = Fixture::new();
    assert_eq!(
        fixture.values(),
        [Some(103), Some(104), Some(103), Some(105)],
        "before"
    );
    let reloaded = reload(&mut fixture.graph, "plugin#1", "plugin#2", &mut factory);
    assert_eq!(
        reloaded,
        Ok(vec![fixture.first, fixture.second]),
        "the nodes of plugin#1, by id"
    );
    assert_eq!(
        fixture.values(),
        [None, None, Some(103), Some(105)],
        "the reloaded nodes start over, and the others keep their outputs until the next step"
    );
    assert_eq!(
        fixture.kinds(),
        [
            (fixture.first, describe("plugin#2", 3)),
            (fixture.relay, describe("relay", 0)),
            (fixture.other, describe("other#1", 5)),
            (fixture.second, describe("plugin#2", 4)),
        ],
        "the reloaded nodes keep their settings under the new kind"
    );
    fixture.step(2);
    assert_eq!(
        fixture.values(),
        [Some(203), Some(204), Some(203), Some(105)],
        "the new module runs, and its output reaches the relay it still feeds"
    );
}

#[test]
fn a_failed_reload_leaves_the_graph_unchanged() {
    let mut fixture = Fixture::new();
    let before = fixture.kinds();
    assert_eq!(
        reload(
            &mut fixture.graph,
            "plugin#1",
            "plugin#2",
            &mut old_modules_only
        ),
        Err(ReloadError::Build {
            node: fixture.first,
            error: NodeError {
                message: "the new module doesn't compile".to_owned(),
            },
        }),
        "the first node the factory couldn't build"
    );
    assert_eq!(fixture.kinds(), before, "every node keeps its description");
    assert_eq!(
        fixture.values(),
        [Some(103), Some(104), Some(103), Some(105)],
        "and its outputs"
    );
    assert_eq!(
        fixture
            .graph
            .undo(&mut factory)
            .map(|walked| walked.is_step()),
        Ok(true),
        "the latest step to undo is still the connect"
    );
    assert_eq!(
        fixture.graph.descriptions().count(),
        4,
        "undoing the connect removes no node"
    );
}

#[test]
fn one_undo_takes_back_the_whole_reload() {
    let mut fixture = Fixture::new();
    let before = fixture.kinds();
    reload(&mut fixture.graph, "plugin#1", "plugin#2", &mut factory).unwrap();
    assert_eq!(
        fixture
            .graph
            .undo(&mut factory)
            .map(|walked| walked.is_step()),
        Ok(true),
        "undone"
    );
    assert_eq!(
        fixture.kinds(),
        before,
        "both nodes run the old module again"
    );
    fixture.step(2);
    assert_eq!(
        fixture.values(),
        [Some(103), Some(104), Some(103), Some(105)],
        "with its outputs, and the relay still fed"
    );
}

#[test]
fn a_replay_runs_the_module_each_step_ran() {
    let mut fixture = Fixture::new();
    reload(&mut fixture.graph, "plugin#1", "plugin#2", &mut factory).unwrap();
    fixture.step(2);
    let mut replayed = Graph::new();
    for step in &fixture.graph.journal().steps {
        replayed.replay(step, &mut factory).unwrap();
    }
    assert_eq!(
        replayed.outputs_hash(),
        fixture.graph.outputs_hash(),
        "the replay ends with the outputs of the recorded run"
    );
}

#[test]
fn reloading_a_plugin_without_nodes_changes_nothing() {
    let mut fixture = Fixture::new();
    let before = fixture.kinds();
    assert_eq!(
        reload(&mut fixture.graph, "missing#1", "missing#2", &mut factory),
        Ok(Vec::new()),
        "no nodes"
    );
    assert_eq!(fixture.kinds(), before, "no node changed");
}

#[test]
fn errors_say_which_node_failed() {
    let error = ReloadError::Build {
        node: Fixture::new().first,
        error: NodeError {
            message: "the new module doesn't compile".to_owned(),
        },
    };
    assert_eq!(
        error.to_string(),
        "couldn't build node 0 again: the new module doesn't compile"
    );
    let error = ReloadError::OtherSettingsVersion {
        node: NodeId::from_index(2),
        saved: 1,
        installed: 2,
    };
    assert_eq!(
        error.to_string(),
        "can't build node 2 again at settings version 2, since its settings are at version 1"
    );
}

/// The test factory, building `plugin#2` at settings version `0`.
struct NewModuleAt(u32);

impl NodeFactory for NewModuleAt {
    fn build(
        &mut self,
        _node: NodeId,
        description: &NodeDescription,
    ) -> Result<Box<dyn Node>, NodeError> {
        factory(description)
    }

    fn settings_version(&self, kind: &str) -> Option<u32> {
        (kind == "plugin#2").then_some(self.0)
    }
}

#[test]
fn a_reload_to_another_settings_version_is_refused() {
    let mut fixture = Fixture::new();
    let before = fixture.kinds();
    assert_eq!(
        reload(
            &mut fixture.graph,
            "plugin#1",
            "plugin#2",
            &mut NewModuleAt(2)
        ),
        Err(ReloadError::OtherSettingsVersion {
            node: fixture.first,
            saved: 1,
            installed: 2,
        })
    );
    assert_eq!(fixture.kinds(), before, "every node keeps its description");
    assert_eq!(
        reload(
            &mut fixture.graph,
            "plugin#1",
            "plugin#2",
            &mut NewModuleAt(1)
        ),
        Ok(vec![fixture.first, fixture.second]),
        "the same version"
    );
}

#[test]
fn a_reload_keeps_each_nodes_settings_version() {
    let at_3 = NodeDescription {
        settings_version: 3,
        ..describe("plugin#1", 3)
    };
    let factories: [(&str, Box<dyn NodeFactory>); 2] = [
        ("a factory at the version", Box::new(NewModuleAt(3))),
        ("a factory that knows none", Box::new(factory)),
    ];
    for (case, mut factory) in factories {
        let factory = &mut *factory;
        let mut graph = Graph::new();
        let node = graph.add_described(at_3.clone(), factory).unwrap();
        assert_eq!(
            reload(&mut graph, "plugin#1", "plugin#2", factory),
            Ok(vec![node]),
            "{case}"
        );
        let kept = graph
            .descriptions()
            .map(|(_, description)| description.clone());
        assert_eq!(
            kept.collect::<Vec<_>>(),
            vec![NodeDescription {
                kind: "plugin#2".to_owned(),
                ..at_3.clone()
            }],
            "{case}"
        );
    }
}
