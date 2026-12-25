use std::rc::Rc;

use achart_core::{
    Change, Context, Input, Node, NodeDescription, NodeError, NodeId, Schema, Timestamp,
};
use achart_host::{LogLevel, NodeLink};

use super::{Linked, Links, Tracked};
use crate::Host;
use crate::host::tests::{add, host, no_settings, wasm};
use crate::tests::empty_folder;

/// A host running the greeter, and the visitor's plugin loaded but no node of it yet.
fn greeter_host(test: &str) -> Host {
    let mut host = host(&empty_folder(test));
    let visitor = wasm("achart-test-plugin-visitor");
    host.load_plugin(&visitor, &[]).unwrap();
    add(&mut host, "achart-test-plugin-greeter");
    host
}

fn visitor() -> NodeDescription {
    NodeDescription {
        kind: "test.visitor".into(),
        settings: no_settings(),
        settings_version: 1,
    }
}

/// Whether a visitor's greeting arrives within three steps from `from` on. The answer comes
/// through the bus between steps, so the visitor logs it only if its link wakes it.
fn greets(host: &mut Host, from: i64) -> bool {
    for now in from..from + 3 {
        host.step(Timestamp(now)).unwrap();
    }
    host.logs()
        .take()
        .iter()
        .any(|line| line.level == LogLevel::Info && line.message == "hello, visitor")
}

fn linked_nodes(host: &Host) -> Vec<NodeId> {
    host.links.keys().copied().collect()
}

#[test]
fn a_node_added_through_the_factory_is_woken_by_its_results() {
    let mut host = greeter_host("factory-add");
    let node = host
        .with_factory(|graph, factory| graph.add_described(visitor(), factory))
        .unwrap();
    assert!(linked_nodes(&host).contains(&node), "its link is kept");
    assert!(greets(&mut host, 0), "the answer woke the visitor");
}

#[test]
fn an_undone_removal_puts_the_node_back_with_a_link() {
    let mut host = greeter_host("factory-undo");
    let node = host
        .with_factory(|graph, factory| graph.add_described(visitor(), factory))
        .unwrap();
    assert!(greets(&mut host, 0), "the first visitor is greeted");
    assert!(host.graph_mut().remove(node), "the visitor is removed");
    host.step(Timestamp(3)).unwrap();
    assert!(
        !linked_nodes(&host).contains(&node),
        "its link went with it"
    );

    assert!(host.undo().unwrap().is_step(), "the removal is undone");
    assert!(greets(&mut host, 4), "the visitor put back is greeted");
    assert!(host.redo().unwrap().is_step(), "the removal is made again");
    assert!(host.undo().unwrap().is_step(), "and undone again");
    assert!(greets(&mut host, 7), "and the visitor is greeted again");
}

#[test]
fn a_replaced_or_restarted_node_gets_a_new_link() {
    let mut host = greeter_host("factory-replace");
    let node = host
        .with_factory(|graph, factory| graph.add_described(visitor(), factory))
        .unwrap();
    assert!(greets(&mut host, 0), "the first visitor is greeted");
    host.replace(node, visitor()).unwrap();
    assert!(greets(&mut host, 3), "the replacing visitor is greeted");
    host.restart(node).unwrap();
    assert!(greets(&mut host, 6), "the restarted visitor is greeted");

    let error = host
        .replace(
            node,
            NodeDescription {
                kind: "test.none".into(),
                settings: no_settings(),
                settings_version: 1,
            },
        )
        .unwrap_err();
    assert!(
        error.to_string().contains("test.none"),
        "a plugin that isn't loaded: {error}"
    );
}

#[test]
fn a_replay_builds_nodes_with_links() {
    let mut recorded = greeter_host("factory-replay-recorded");
    recorded
        .with_factory(|graph, factory| graph.add_described(visitor(), factory))
        .unwrap();
    recorded.step(Timestamp(0)).unwrap();
    let journal = recorded.take_journal();

    let mut replayed = host(&empty_folder("factory-replay"));
    replayed
        .load_plugin(&wasm("achart-test-plugin-visitor"), &[])
        .unwrap();
    replayed
        .load_plugin(&wasm("achart-test-plugin-greeter"), &[])
        .unwrap();
    for step in &journal.steps {
        replayed.replay(step).unwrap();
    }
    assert_eq!(
        linked_nodes(&replayed),
        [NodeId::from_index(0), NodeId::from_index(1)],
        "the greeter and the visitor have links"
    );
}

#[test]
fn a_removed_nodes_link_goes_at_the_next_step_without_results() {
    let mut host = host(&empty_folder("factory-removed"));
    let walk = add(&mut host, "achart-test-plugin-random-walk");
    assert_eq!(linked_nodes(&host), [walk], "the walk's link");
    assert!(host.graph_mut().remove(walk), "the walk is removed");
    host.step(Timestamp(1)).unwrap();
    assert_eq!(linked_nodes(&host), [], "its link went");
}

#[test]
fn only_links_of_nodes_in_the_graph_are_kept() {
    let node = NodeId::from_index(0);
    let kept = Rc::new(());
    let linked = |alive: &Rc<()>| Linked {
        dev_store: None,
        link: NodeLink::default(),
        panel: None,
        description: NodeDescription {
            kind: "test.node".into(),
            settings: Vec::new(),
            settings_version: 1,
        },
        logs: achart_host::Logs::new(),
        alive: Rc::downgrade(alive),
    };
    let mut links = Links::default();
    links.keep(vec![(node, linked(&kept))]);
    let dropped = Rc::new(());
    let unplaced = linked(&dropped);
    drop(dropped);
    links.keep(vec![(node, unplaced)]);
    assert!(
        links
            .get(&node)
            .is_some_and(|linked| linked.alive.ptr_eq(&Rc::downgrade(&kept))),
        "a node built but not put in place leaves the link of the node it was for"
    );
    drop(kept);
    links.keep(Vec::new());
    assert!(links.is_empty(), "a link goes with its node");
}

/// A node that answers every method with something other than `Node`'s default.
#[derive(Debug)]
struct Unusual;

impl Node for Unusual {
    fn inputs(&self) -> Vec<Schema> {
        vec![Schema::default()]
    }

    fn outputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs_for(&self, inputs: &[Schema]) -> Vec<Schema> {
        inputs.to_vec()
    }

    fn input_is_optional(&self, port: usize) -> bool {
        port == 1
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(Vec::new())
    }

    fn journaled(&self) -> bool {
        true
    }

    fn live_window(&self) -> u64 {
        7
    }
}

#[test]
fn a_tracked_node_answers_as_the_node_it_holds() {
    let tracked = Tracked {
        node: Box::new(Unusual),
        _alive: Rc::new(()),
    };
    let schemas = [Schema::default()];
    assert_eq!(tracked.inputs(), Unusual.inputs(), "inputs");
    assert_eq!(tracked.outputs(), Unusual.outputs(), "outputs");
    assert_eq!(
        tracked.outputs_for(&schemas),
        Unusual.outputs_for(&schemas),
        "outputs_for"
    );
    assert_eq!(
        [0, 1].map(|port| tracked.input_is_optional(port)),
        [false, true],
        "input_is_optional"
    );
    assert!(tracked.journaled(), "journaled");
    assert_eq!(tracked.live_window(), 7, "live_window");
}

/// A node that keeps `Node`'s defaults, so it isn't journaled.
#[derive(Debug)]
struct Plain;

impl Node for Plain {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(Vec::new())
    }
}

#[test]
fn a_tracked_node_is_journaled_only_when_its_node_is() {
    let tracked = Tracked {
        node: Box::new(Plain),
        _alive: Rc::new(()),
    };
    assert!(!tracked.journaled(), "a node that isn't journaled stays so");
}
