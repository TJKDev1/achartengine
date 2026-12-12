//! Tests of restarting a node and everything downstream of it (#156).

use super::replay_tests::{Jitter, bar, bars_schema, describe};
use super::{Context, Graph, Input, Node, NodeError, NodeId, ReplayError, RestartError, UndoError};
use crate::change::Change;
use crate::column::Timestamp;
use crate::dataset::Dataset;
use crate::description::NodeDescription;
use crate::journal::{HostEdit, JournalStep};
use crate::meta::{ColumnMeta, Licence, LicenceRule};
use crate::schema::Schema;
use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::format;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

const NO_EXPORT: Licence = Licence {
    export: LicenceRule::Forbidden,
    redistribute: LicenceRule::Allowed,
};

/// A journaled source whose first reset is licensed and whose later ones are free, like a
/// chart switched from a licensed feed to a free one.
#[derive(Debug, Default)]
struct Feed {
    sent: bool,
}

impl Node for Feed {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![bars_schema()]
    }
    fn journaled(&self) -> bool {
        true
    }
    fn update(
        &mut self,
        context: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let licence = if self.sent {
            Licence::default()
        } else {
            NO_EXPORT
        };
        self.sent = true;
        Ok(vec![vec![Change::Reset(licensed_bar(
            context.now(),
            licence,
        ))]])
    }
}

/// [`bar`] whose `close` column has `licence`.
fn licensed_bar(t: Timestamp, licence: Licence) -> Dataset {
    let columns = bar(t, 1.0)
        .columns()
        .iter()
        .cloned()
        .map(|column| {
            if column.name == "close" {
                column.with_meta(ColumnMeta {
                    licence,
                    ..ColumnMeta::default()
                })
            } else {
                column
            }
        })
        .collect();
    Dataset::new(columns, Some("t")).unwrap()
}

/// Builds a `feed` or a `jitter`.
fn nodes(description: &NodeDescription) -> Result<Box<dyn Node>, NodeError> {
    match description.kind.as_str() {
        "feed" => Ok(Box::<Feed>::default()),
        "jitter" => Ok(Box::<Jitter>::default()),
        other => Err(NodeError {
            message: format!("there is no {other} node"),
        }),
    }
}

/// What a [`faulty`] factory does once it has built its share of nodes.
#[derive(Clone, Copy, Debug)]
enum Fault {
    Refuses,
    BuildsOtherPorts,
}

/// A factory like [`nodes`] that builds `working` nodes, then shows `fault` for every one after.
fn faulty(
    working: usize,
    fault: Fault,
) -> impl FnMut(&NodeDescription) -> Result<Box<dyn Node>, NodeError> {
    let mut built = 0;
    move |description| {
        built += 1;
        if built <= working {
            return nodes(description);
        }
        match fault {
            Fault::Refuses => Err(NodeError {
                message: "out of memory".to_owned(),
            }),
            // A feed has no inputs, so it can't stand for a jitter.
            Fault::BuildsOtherPorts => Ok(Box::<Feed>::default()),
        }
    }
}

/// The nodes of [`switched_chain`].
struct Chain {
    feed: NodeId,
    /// Fed by the feed.
    first: NodeId,
    /// Fed by `first`.
    second: NodeId,
    /// Fed by the feed too, so outside a restart from `first`.
    other: NodeId,
}

/// `feed → first → second` and `feed → other`, all jitters but the feed, after two steps: one
/// with the feed licensed, then one with it free. Every jitter has read the licensed rows.
fn switched_chain() -> (Graph, Chain) {
    let mut graph = Graph::with_seed(3);
    let mut add = |kind| graph.add_described(describe(kind), &mut nodes).unwrap();
    let chain = Chain {
        feed: add("feed"),
        first: add("jitter"),
        second: add("jitter"),
        other: add("jitter"),
    };
    let wires = [
        (chain.feed, chain.first),
        (chain.first, chain.second),
        (chain.feed, chain.other),
    ];
    for (from, to) in wires {
        graph.connect(from.output(0), to.input(0)).unwrap();
    }
    graph.step(Timestamp(10)).unwrap();
    graph.wake(chain.feed);
    graph.step(Timestamp(20)).unwrap();
    (graph, chain)
}

/// Replays every step of `recorded`'s journal into an empty graph with its seed.
fn replay(recorded: &Graph) -> Graph {
    let mut replayed = Graph::with_seed(recorded.journal().seed);
    for step in &recorded.journal().steps {
        replayed.replay(step, &mut nodes).unwrap();
    }
    replayed
}

/// Each listed node's record and its output's licence.
fn licences(graph: &Graph, nodes: &[NodeId]) -> Vec<(Option<Licence>, Option<Licence>)> {
    nodes
        .iter()
        .map(|&node| (graph.read_licence(node), graph.licence(node.output(0))))
        .collect()
}

#[test]
fn restarting_the_feeds_consumer_relaxes_what_is_downstream() {
    let (
        mut graph,
        Chain {
            feed,
            first,
            second,
            other,
        },
    ) = switched_chain();
    for (name, node) in [("first", first), ("second", second), ("other", other)] {
        assert_eq!(graph.read_licence(node), Some(NO_EXPORT), "{name} before");
    }
    graph.restart(first, &mut nodes).unwrap();
    for (name, node) in [("first", first), ("second", second)] {
        assert_eq!(
            graph.read_licence(node),
            Some(Licence::default()),
            "{name} restarted"
        );
        assert_eq!(graph.output(node.output(0)), None, "{name}'s output");
    }
    assert!(
        graph.output(feed.output(0)).is_some(),
        "the feed is upstream"
    );
    assert!(graph.output(other.output(0)).is_some(), "other is outside");
    graph.step(Timestamp(30)).unwrap();
    for (name, node) in [("first", first), ("second", second)] {
        assert_eq!(
            graph.read_licence(node),
            Some(Licence::default()),
            "{name} has read only free rows"
        );
        assert_eq!(
            graph.licence(node.output(0)),
            Some(Licence::default()),
            "{name} ran again with its connections"
        );
    }
    assert_eq!(graph.read_licence(other), Some(NO_EXPORT), "other");
    assert_eq!(graph.licence(other.output(0)), Some(NO_EXPORT), "other");
    let last = graph.journal().steps.last().unwrap();
    assert_eq!(last.edits, [HostEdit::Restart { node: first }], "one edit");
}

#[test]
fn a_replay_restarts_the_same_nodes() {
    let (mut recorded, chain) = switched_chain();
    recorded.restart(chain.first, &mut nodes).unwrap();
    recorded.step(Timestamp(30)).unwrap();
    let replayed = replay(&recorded);
    let all = [chain.feed, chain.first, chain.second, chain.other];
    assert_eq!(licences(&replayed, &all), licences(&recorded, &all));
    assert_eq!(replayed.outputs_hash(), recorded.outputs_hash(), "outputs");
}

#[test]
fn a_restart_that_cant_build_every_node_changes_nothing() {
    // The restart builds `first`, then `second`: the factory builds one and fails the other.
    let cases = [
        (
            "the factory refuses the second",
            Fault::Refuses,
            RestartError::Build {
                node: NodeId(2),
                error: NodeError {
                    message: "out of memory".to_owned(),
                },
            },
        ),
        (
            "the second gets other ports",
            Fault::BuildsOtherPorts,
            RestartError::OtherPorts { node: NodeId(2) },
        ),
    ];
    let (untouched, chain) = switched_chain();
    let all = [chain.feed, chain.first, chain.second, chain.other];
    for (case, fault, expected) in cases {
        let (mut graph, _) = switched_chain();
        // Only the restart could be a step to undo.
        graph.set_undo_limit(0);
        graph.set_undo_limit(10);
        assert_eq!(
            graph.restart(chain.first, &mut faulty(1, fault)),
            Err(expected),
            "{case}"
        );
        assert_eq!(
            licences(&graph, &all),
            licences(&untouched, &all),
            "{case}: the records and licences"
        );
        assert_eq!(graph.read_licence(chain.first), Some(NO_EXPORT), "{case}");
        assert!(
            graph.output(chain.first.output(0)).is_some(),
            "{case}: first wasn't put in place"
        );
        assert!(graph.edits.is_empty(), "{case}: nothing journaled");
        assert!(!graph.can_undo(), "{case}: nothing to undo");
    }
    let (mut graph, _) = switched_chain();
    assert_eq!(
        graph.restart(NodeId(9), &mut nodes),
        Err(RestartError::NoSuchNode { node: NodeId(9) })
    );
}

/// `chain` after `first` is restarted and the graph has stepped, with the restart the only step
/// to undo.
fn restarted_chain() -> (Graph, Chain) {
    let (mut graph, chain) = switched_chain();
    graph.set_undo_limit(0);
    graph.set_undo_limit(10);
    graph.restart(chain.first, &mut nodes).unwrap();
    graph.step(Timestamp(30)).unwrap();
    (graph, chain)
}

/// Whether each node of `chain` has a dataset on its output.
fn outputs(graph: &Graph, chain: &Chain) -> Vec<bool> {
    [chain.feed, chain.first, chain.second, chain.other]
        .iter()
        .map(|node| graph.output(node.output(0)).is_some())
        .collect()
}

#[test]
fn an_undo_that_cant_build_every_node_changes_nothing() {
    let (mut graph, chain) = restarted_chain();
    let outputs = |graph: &Graph| outputs(graph, &chain);
    assert_eq!(outputs(&graph), [true; 4], "ran again");
    // The undo builds `first`, then `second`. Failing on either changes nothing, so an undo
    // that put each node in place as it built it would fail the second cases.
    let edit = HostEdit::Restart { node: chain.first };
    let refused = |edit: &HostEdit| UndoError::Build {
        edit: edit.clone(),
        error: NodeError {
            message: "out of memory".to_owned(),
        },
    };
    let cases = [
        ("the first refused", 0, Fault::Refuses, refused(&edit)),
        ("the second refused", 1, Fault::Refuses, refused(&edit)),
        (
            "the first with other ports",
            0,
            Fault::BuildsOtherPorts,
            UndoError::OtherPorts { edit: edit.clone() },
        ),
        (
            "the second with other ports",
            1,
            Fault::BuildsOtherPorts,
            UndoError::OtherPorts { edit: edit.clone() },
        ),
    ];
    for (case, working, fault, expected) in cases {
        assert_eq!(
            graph.undo(&mut faulty(working, fault)),
            Err(expected),
            "{case}"
        );
        assert_eq!(outputs(&graph), [true; 4], "{case}: changed nothing");
        assert!(graph.edits.is_empty(), "{case}: nothing journaled");
        assert!(graph.can_undo(), "{case}: still a step to undo");
    }
}

#[test]
fn undo_and_redo_restart_the_same_nodes_again() {
    let (mut graph, chain) = restarted_chain();
    let restarted = [chain.first, chain.second];
    let outputs = |graph: &Graph| outputs(graph, &chain);
    assert_eq!(outputs(&graph), [true; 4], "ran again");
    assert_eq!(
        graph.undo(&mut nodes).map(|walked| walked.is_step()),
        Ok(true),
        "undo"
    );
    assert_eq!(outputs(&graph), [true, false, false, true], "undone");
    assert!(!graph.can_undo(), "the restart was one step");
    graph.step(Timestamp(40)).unwrap();
    assert_eq!(
        graph.redo(&mut nodes).map(|walked| walked.is_step()),
        Ok(true),
        "redo"
    );
    assert_eq!(outputs(&graph), [true, false, false, true], "redone");
    assert!(graph.can_undo() && !graph.can_redo(), "redone");
    graph.step(Timestamp(50)).unwrap();
    for node in restarted {
        assert_eq!(graph.read_licence(node), Some(Licence::default()), "{node}");
    }
    let edits: Vec<&HostEdit> = graph
        .journal()
        .steps
        .iter()
        .flat_map(|step| &step.edits)
        .filter(|edit| !matches!(edit, HostEdit::Add { .. } | HostEdit::Connect { .. }))
        .filter(|edit| !matches!(edit, HostEdit::Wake { .. }))
        .collect();
    let restart = HostEdit::Restart { node: chain.first };
    assert_eq!(
        edits,
        [
            &restart,
            &HostEdit::Undo {
                edits: vec![restart.clone()]
            },
            &HostEdit::Redo {
                edits: vec![restart.clone()]
            },
        ],
        "the restart, its undo and its redo"
    );
}

#[test]
fn a_replayed_restart_that_cant_build_its_nodes_is_reported() {
    let (mut recorded, chain) = switched_chain();
    recorded.restart(chain.first, &mut nodes).unwrap();
    recorded.step(Timestamp(30)).unwrap();
    let steps = &recorded.journal().steps;
    let restart = HostEdit::Restart { node: chain.first };
    let cases = [
        (Fault::Refuses, "a factory that fails"),
        (Fault::BuildsOtherPorts, "a factory that builds other ports"),
    ];
    for (fault, case) in cases {
        let mut replayed = Graph::with_seed(recorded.journal().seed);
        // The four adds build with the factory, then the restart.
        let mut factory = faulty(4, fault);
        let (last, earlier) = steps.split_last().unwrap();
        for step in earlier {
            replayed.replay(step, &mut factory).unwrap();
        }
        let expected = match fault {
            Fault::Refuses => ReplayError::Build {
                error: NodeError {
                    message: "out of memory".to_owned(),
                },
            },
            Fault::BuildsOtherPorts => ReplayError::OtherPorts {
                edit: restart.clone(),
            },
        };
        assert_eq!(replayed.replay(last, &mut factory), Err(expected), "{case}");
        assert!(
            replayed.output(chain.first.output(0)).is_some(),
            "{case}: no node was put in place"
        );
    }
    let missing = JournalStep {
        edits: vec![HostEdit::Restart { node: NodeId(0) }],
        now: Timestamp(0),
        entries: Vec::new(),
    };
    assert_eq!(
        Graph::new().replay(&missing, &mut nodes),
        Err(ReplayError::Diverged {
            edit: HostEdit::Restart { node: NodeId(0) },
        }),
        "a restart of a node that isn't there"
    );
}

#[test]
fn error_messages() {
    let node = NodeId(1);
    let error = NodeError {
        message: "out of memory".to_owned(),
    };
    let messages = [
        (
            RestartError::NoSuchNode { node }.to_string(),
            "there is no node 1",
        ),
        (
            RestartError::Build { node, error }.to_string(),
            "can't build node 1 again: out of memory",
        ),
        (
            RestartError::OtherPorts { node }.to_string(),
            "can't restart node 1, because the factory built it with other ports than before",
        ),
        (
            ReplayError::OtherPorts {
                edit: HostEdit::Restart { node },
            }
            .to_string(),
            "can't restart node 1 and the nodes downstream of it, because the factory built a \
             node with other ports than before",
        ),
    ];
    for (found, expected) in messages {
        assert_eq!(found, expected);
    }
}
