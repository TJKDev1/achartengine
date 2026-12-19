//! Tests of the host's edits to the graph, and of how the journal records and replays them
//! (#77).

use super::replay_tests::{RandomWalk, closes, describe, factory, replay_all, run};
use super::{Graph, Node, NodeError, NodeId, ReplaceError, ReplayError, RunError};
use crate::column::Timestamp;
use crate::description::NodeDescription;
use crate::journal::HostEdit;
use crate::{ConnectError, InputPort, OutputPort};
use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

/// A factory that fails for every description.
fn broken(_: &NodeDescription) -> Result<Box<dyn Node>, NodeError> {
    Err(NodeError {
        message: "out of memory".to_owned(),
    })
}

/// `walk → jitter`, built through the test factory with seed 5.
fn walk_into_jitter() -> (Graph, NodeId, NodeId) {
    let mut graph = Graph::with_seed(5);
    let mut nodes = factory(RandomWalk::new(100.0));
    let walk = graph.add_described(describe("walk"), &mut nodes).unwrap();
    let jitter = graph.add_described(describe("jitter"), &mut nodes).unwrap();
    graph.connect(walk.output(0), jitter.input(0)).unwrap();
    (graph, walk, jitter)
}

/// What feeds each of `node`'s input ports.
fn sources(graph: &Graph, node: NodeId) -> Vec<Option<OutputPort>> {
    graph.ports[node.0]
        .sources
        .iter()
        .map(|source| source.map(|source| source.from))
        .collect()
}

#[test]
fn every_host_edit_replays() {
    let (mut recorded, walk, jitter) = walk_into_jitter();
    let mut nodes = factory(RandomWalk::new(100.0));
    run(&mut recorded, walk, 2);
    // The jitter draws new numbers when woken on its own, which a replay has to repeat.
    recorded.wake(jitter);
    recorded.step(Timestamp(30)).unwrap();
    let second = recorded
        .add_described(describe("jitter"), &mut nodes)
        .unwrap();
    recorded.connect(walk.output(0), second.input(0)).unwrap();
    recorded.step(Timestamp(40)).unwrap();
    recorded.disconnect(jitter.input(0));
    recorded.connect(walk.output(0), jitter.input(0)).unwrap();
    recorded.step(Timestamp(50)).unwrap();
    recorded
        .replace(jitter, describe("jitter"), &mut nodes)
        .unwrap();
    recorded.remove(second);
    recorded.wake(walk);
    recorded.step(Timestamp(60)).unwrap();

    let (replayed, results) = replay_all(&recorded, RandomWalk::new(100.0));
    assert_eq!(results, vec![Ok(()); 6], "every step replays");
    assert_eq!(
        replayed.outputs_hash(),
        recorded.outputs_hash(),
        "the same outputs"
    );
    assert_eq!(
        replayed.journal(),
        recorded.journal(),
        "a replay records the same journal"
    );
}

#[test]
fn steps_record_the_edits_that_succeeded_before_them() {
    let (mut graph, walk, jitter) = walk_into_jitter();
    let mut nodes = factory(RandomWalk::new(100.0));
    let missing = NodeId(9);
    graph.step(Timestamp(1)).unwrap();
    // None of these change the graph, so none is recorded.
    assert!(graph.connect(walk.output(0), jitter.input(0)).is_err());
    assert!(!graph.wake(missing));
    assert!(!graph.remove(missing));
    assert!(graph.disconnect(walk.input(0)).is_none());
    assert!(
        graph
            .replace(missing, describe("walk"), &mut nodes)
            .is_err()
    );
    assert!(graph.add_described(describe("walk"), &mut broken).is_err());
    // Replacing the jitter takes its wire down and puts it back, which isn't recorded either.
    graph
        .replace(jitter, describe("jitter"), &mut nodes)
        .unwrap();
    graph.wake(walk);
    graph.step(Timestamp(2)).unwrap();

    let edits: Vec<&[HostEdit]> = graph
        .journal()
        .steps
        .iter()
        .map(|step| step.edits.as_slice())
        .collect();
    assert_eq!(
        edits,
        [
            &[
                HostEdit::Add {
                    node: walk,
                    description: describe("walk")
                },
                HostEdit::Add {
                    node: jitter,
                    description: describe("jitter")
                },
                HostEdit::Connect {
                    from: walk.output(0),
                    to: jitter.input(0)
                },
            ][..],
            &[
                HostEdit::Replace {
                    node: jitter,
                    description: describe("jitter")
                },
                HostEdit::Wake { node: walk },
            ],
        ],
        "the edits of each step"
    );
}

#[test]
fn edits_after_the_last_step_wait_for_the_next() {
    let (mut graph, walk, _) = walk_into_jitter();
    graph.step(Timestamp(1)).unwrap();
    graph.wake(walk);
    let first = graph.take_journal();
    assert_eq!(first.steps.len(), 1, "the wake isn't in a step yet");
    graph.step(Timestamp(2)).unwrap();
    assert_eq!(
        graph.journal().steps[0].edits,
        [HostEdit::Wake { node: walk }],
        "the next step has it"
    );
}

#[test]
fn a_replaced_node_keeps_its_id_and_the_wires_that_fit() {
    let (mut graph, walk, jitter) = walk_into_jitter();
    let mut nodes = factory(RandomWalk::new(100.0));
    let last = graph.add_described(describe("jitter"), &mut nodes).unwrap();
    graph.connect(jitter.output(0), last.input(0)).unwrap();
    run(&mut graph, walk, 1);

    // The new walk has no input, so the wire from `walk` goes. It makes bars, which `last`
    // takes, so that wire stays.
    graph.replace(jitter, describe("walk"), &mut nodes).unwrap();
    assert_eq!(sources(&graph, jitter), [], "the new node's inputs");
    assert_eq!(
        sources(&graph, last),
        [Some(jitter.output(0))],
        "the last jitter is still fed"
    );
    assert_eq!(
        graph.ports[walk.0].consumers,
        [vec![]],
        "the walk feeds nobody"
    );
    assert!(
        graph.output(jitter.output(0)).is_none(),
        "no dataset until a reset"
    );

    // Orders make nothing, so the wire to the last jitter goes.
    graph
        .replace(jitter, describe("orders"), &mut nodes)
        .unwrap();
    assert_eq!(sources(&graph, last), [None], "the last jitter isn't fed");

    // Orders take bars, so a wire from `walk` into them stays when they are replaced.
    graph.connect(walk.output(0), jitter.input(0)).unwrap();
    graph
        .replace(jitter, describe("orders"), &mut nodes)
        .unwrap();
    assert_eq!(
        sources(&graph, jitter),
        [Some(walk.output(0))],
        "the orders are still fed"
    );
}

#[test]
fn a_replaced_node_starts_over_from_its_seed() {
    let mut graph = Graph::with_seed(5);
    let mut nodes = factory(RandomWalk::new(100.0));
    let walk = graph.add_described(describe("walk"), &mut nodes).unwrap();
    let jitter = graph.add_described(describe("jitter"), &mut nodes).unwrap();
    run(&mut graph, walk, 3);
    let first_close = closes(graph.output(walk.output(0)))[0];

    graph.replace(walk, describe("walk"), &mut nodes).unwrap();
    graph.step(Timestamp(40)).unwrap();
    assert_eq!(
        closes(graph.output(walk.output(0))),
        [first_close],
        "the new walk sends a reset with the first bar's close"
    );
    assert!(
        graph.output(jitter.output(0)).is_none(),
        "the unconnected jitter didn't run"
    );
}

#[test]
fn the_nodes_a_replaced_node_feeds_start_over() {
    let (mut graph, walk, jitter) = walk_into_jitter();
    let mut nodes = factory(RandomWalk::new(100.0));
    run(&mut graph, walk, 2);
    graph.replace(walk, describe("walk"), &mut nodes).unwrap();
    graph.step(Timestamp(30)).unwrap();
    assert_eq!(
        graph.output(jitter.output(0)).unwrap().row_count(),
        1,
        "the jitter has only the new walk's one bar"
    );
}

#[test]
fn removed_nodes_are_gone_and_the_others_keep_their_ids() {
    let (mut graph, walk, jitter) = walk_into_jitter();
    let mut nodes = factory(RandomWalk::new(100.0));
    run(&mut graph, walk, 1);
    let jittered = graph.output(jitter.output(0)).cloned();

    assert!(graph.remove(walk), "the walk was there");
    assert!(!graph.remove(walk), "and isn't any more");
    assert!(!graph.wake(walk), "it can't be woken");
    assert_eq!(
        graph.replace(walk, describe("walk"), &mut nodes),
        Err(ReplaceError::NoSuchNode { node: walk }),
        "or replaced"
    );
    assert_eq!(
        graph.connect(walk.output(0), jitter.input(0)),
        Err(ConnectError::NoSuchOutput {
            output: walk.output(0)
        }),
        "or connected"
    );
    assert!(graph.output(walk.output(0)).is_none(), "its output is gone");
    assert_eq!(sources(&graph, jitter), [None], "the jitter isn't fed");

    graph.wake(jitter);
    graph.step(Timestamp(20)).unwrap();
    assert_eq!(
        graph.output(jitter.output(0)).cloned(),
        jittered,
        "the jitter waits with its last output"
    );
    let next = graph.add_described(describe("walk"), &mut nodes).unwrap();
    assert_eq!(next, NodeId(2), "a new node gets a new id");
}

#[test]
fn replays_report_edits_that_dont_apply() {
    let (mut recorded, walk, _) = walk_into_jitter();
    run(&mut recorded, walk, 2);
    // The second step alone wakes a walk that an empty graph doesn't have.
    let mut replayed = Graph::with_seed(5);
    let second = &recorded.journal().steps[1];
    assert_eq!(
        replayed.replay(second, &mut factory(RandomWalk::new(100.0))),
        Err(ReplayError::Diverged {
            edit: HostEdit::Wake { node: walk }
        })
    );
}

#[test]
fn replays_need_an_empty_graph() {
    let (mut recorded, walk, _) = walk_into_jitter();
    run(&mut recorded, walk, 1);
    let mut nodes = factory(RandomWalk::new(100.0));
    let mut replayed = Graph::with_seed(5);
    replayed
        .add_described(describe("walk"), &mut nodes)
        .unwrap();
    assert_eq!(
        replayed.replay(&recorded.journal().steps[0], &mut nodes),
        Err(ReplayError::Diverged {
            edit: HostEdit::Add {
                node: walk,
                description: describe("walk")
            }
        })
    );
}

#[test]
fn replays_report_nodes_the_factory_cant_build() {
    let (mut recorded, walk, jitter) = walk_into_jitter();
    let failure = ReplayError::Build {
        error: broken(&describe("walk")).unwrap_err(),
    };
    run(&mut recorded, walk, 1);
    let mut replayed = Graph::with_seed(5);
    assert_eq!(
        replayed.replay(&recorded.journal().steps[0], &mut broken),
        Err(failure.clone()),
        "adding"
    );

    // A replace reports the same error. The first step replays with a working factory, so
    // the node to replace is there.
    let mut nodes = factory(RandomWalk::new(100.0));
    recorded
        .replace(jitter, describe("jitter"), &mut nodes)
        .unwrap();
    recorded.step(Timestamp(20)).unwrap();
    let mut replayed = Graph::with_seed(5);
    let steps = &recorded.journal().steps;
    replayed.replay(&steps[0], &mut nodes).unwrap();
    assert_eq!(
        replayed.replay(&steps[1], &mut broken),
        Err(failure),
        "replacing"
    );
}

#[test]
fn a_failed_add_leaves_the_graph_alone() {
    let mut graph = Graph::new();
    assert_eq!(
        graph.add_described(describe("walk"), &mut broken),
        Err(NodeError {
            message: "out of memory".to_owned()
        })
    );
    let added = graph
        .add_described(describe("walk"), &mut factory(RandomWalk::new(100.0)))
        .unwrap();
    assert_eq!(added, NodeId(0), "the first node is still node 0");
}

#[test]
fn error_messages() {
    let error = NodeError {
        message: "no such plugin".to_owned(),
    };
    let node = NodeId(1);
    let to = InputPort { node, port: 0 };
    let from = NodeId(0).output(0);
    let messages = [
        (
            ReplaceError::NoSuchNode { node }.to_string(),
            "there is no node 1",
        ),
        (
            ReplaceError::Build {
                error: error.clone(),
            }
            .to_string(),
            "can't build the new node: no such plugin",
        ),
        (
            ReplayError::Build { error }.to_string(),
            "can't build a recorded node: no such plugin",
        ),
        (
            ReplayError::Diverged {
                edit: HostEdit::Connect { from, to },
            }
            .to_string(),
            "can't feed output 0 of node 0 into input 0 of node 1, so this isn't the graph that \
             was recorded",
        ),
        (
            ReplayError::Run(vec![
                RunError::MissingReset { output: from },
                RunError::UnansweredReset { output: from },
            ])
            .to_string(),
            "output 0 of node 0 was changed before its first reset; output 0 of node 0 didn't \
             start with a reset, which its node had to send after getting resets",
        ),
    ];
    for (found, expected) in messages {
        assert_eq!(found, expected);
    }
}

#[test]
fn edits_say_what_they_do() {
    let node = NodeId(1);
    let to = InputPort { node, port: 0 };
    let messages = [
        (
            HostEdit::Add {
                node,
                description: describe("sma"),
            }
            .to_string(),
            "add node 1 of kind sma",
        ),
        (
            HostEdit::Connect {
                from: NodeId(0).output(0),
                to,
            }
            .to_string(),
            "feed output 0 of node 0 into input 0 of node 1",
        ),
        (
            HostEdit::Replace {
                node,
                description: describe("ema"),
            }
            .to_string(),
            "replace node 1 with a node of kind ema",
        ),
        (HostEdit::Remove { node }.to_string(), "remove node 1"),
        (
            HostEdit::Restore {
                node,
                description: describe("sma"),
            }
            .to_string(),
            "put node 1 back as a node of kind sma",
        ),
        (
            HostEdit::Disconnect { input: to }.to_string(),
            "disconnect input 0 of node 1",
        ),
        (HostEdit::Wake { node }.to_string(), "wake node 1"),
    ];
    for (found, expected) in messages {
        assert_eq!(found, expected);
    }
}

#[test]
fn descriptions_list_the_nodes_in_the_graph() {
    let (mut graph, walk, jitter) = walk_into_jitter();
    let mut nodes = factory(RandomWalk::new(100.0));
    let second = graph.add_described(describe("jitter"), &mut nodes).unwrap();
    graph.remove(jitter);
    let listed: Vec<(NodeId, NodeDescription)> = graph
        .descriptions()
        .map(|(node, description)| (node, description.clone()))
        .collect();
    assert_eq!(
        listed,
        [(walk, describe("walk")), (second, describe("jitter"))],
        "every node but the removed one, in the order of their ids"
    );
}

#[test]
fn a_description_is_found_by_its_node() {
    let (mut graph, walk, jitter) = walk_into_jitter();
    assert_eq!(graph.description(walk), Some(&describe("walk")));
    assert_eq!(graph.description(jitter), Some(&describe("jitter")));
    graph.remove(jitter);
    assert_eq!(graph.description(jitter), None, "a removed node has none");
    assert_eq!(graph.description(NodeId::from_index(9)), None);
}

#[test]
fn connections_lists_the_wires_into_and_out_of_a_node() {
    let (mut graph, walk, jitter) = walk_into_jitter();
    let mut nodes = factory(RandomWalk::new(100.0));
    let second = graph.add_described(describe("jitter"), &mut nodes).unwrap();
    graph.connect(jitter.output(0), second.input(0)).unwrap();
    let into = crate::Connection::forward(walk.output(0), jitter.input(0));
    let out = crate::Connection::forward(jitter.output(0), second.input(0));
    assert_eq!(
        graph.connections(jitter),
        [into, out],
        "into it, then out of it"
    );
    assert_eq!(
        graph.connections(walk),
        [into],
        "a source has only wires out"
    );
    graph.remove(jitter);
    assert_eq!(graph.connections(jitter), [], "a removed node has none");
    assert_eq!(graph.connections(walk), [], "its wire went with it");
}

#[test]
fn inputs_lists_the_schemas_a_node_declared() {
    let (mut graph, walk, jitter) = walk_into_jitter();
    assert_eq!(
        graph.inputs(walk).map(<[_]>::len),
        Some(0),
        "a source has none"
    );
    assert_eq!(graph.inputs(jitter).map(<[_]>::len), Some(1));
    graph.remove(jitter);
    assert_eq!(graph.inputs(jitter), None, "a removed node has none");
}

#[test]
fn outputs_lists_the_schemas_of_a_nodes_ports() {
    let (mut graph, walk, jitter) = walk_into_jitter();
    assert_eq!(graph.outputs(walk).map(<[_]>::len), Some(1), "the walk's");
    assert_eq!(
        graph.outputs(jitter).map(<[_]>::len),
        Some(1),
        "the jitter's"
    );
    graph.remove(jitter);
    assert_eq!(graph.outputs(jitter), None, "a removed node has none");
}
