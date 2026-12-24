//! Tests that [`Graph::will_start_over`] says what the next step does. The host writes an order
//! placed by hand only if its broker won't start over, since a reset's rows never reach a broker
//! (ADR 0105).

use super::replay_tests::{bar, bars_schema, describe};
use super::{Context, Graph, Input, Node, NodeError, NodeId};
use crate::change::Change;
use crate::column::Timestamp;
use crate::description::{NodeDescription, NodeFactory};
use crate::rng::Rng;
use crate::schema::Schema;
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

/// Whether each node that updated since the last look started over.
type Updated = Rc<RefCell<BTreeMap<NodeId, bool>>>;

/// A node that notes how it was updated, and sends a bar each time.
#[derive(Debug)]
struct Probe {
    id: NodeId,
    kind: Kind,
    updated: Updated,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// A source that fails at every third time.
    Flaky,
    /// A source that has no data before time 20.
    Late,
    /// Needs its one input.
    Relay,
    /// Needs input 0, and may go without input 1.
    Broker,
    /// May go without both inputs.
    Free,
}

impl Node for Probe {
    fn inputs(&self) -> Vec<Schema> {
        let ports = match self.kind {
            Kind::Flaky | Kind::Late => 0,
            Kind::Relay => 1,
            Kind::Broker | Kind::Free => 2,
        };
        vec![bars_schema(); ports]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![bars_schema()]
    }

    fn input_is_optional(&self, port: usize) -> bool {
        self.kind == Kind::Free || (self.kind == Kind::Broker && port == 1)
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let over = context.starting_over();
        self.updated.borrow_mut().insert(self.id, over);
        let now = context.now();
        match self.kind {
            Kind::Flaky if now.0 % 3 == 0 => Err(NodeError {
                message: "no feed now".into(),
            }),
            Kind::Late if now.0 < 20 => Ok(vec![Vec::new()]),
            Kind::Late if now.0 == 20 => Ok(vec![vec![Change::Reset(bar(now, 1.0))]]),
            Kind::Flaky | Kind::Late | Kind::Relay | Kind::Broker | Kind::Free => {
                let row = bar(now, 1.0);
                let change = if over {
                    Change::Reset(row)
                } else {
                    Change::Append(row)
                };
                Ok(vec![vec![change]])
            }
        }
    }
}

struct Probes(Updated);

impl NodeFactory for Probes {
    fn build(
        &mut self,
        node: NodeId,
        description: &NodeDescription,
    ) -> Result<Box<dyn Node>, NodeError> {
        let kind = match description.kind.as_str() {
            "flaky" => Kind::Flaky,
            "late" => Kind::Late,
            "relay" => Kind::Relay,
            "broker" => Kind::Broker,
            "free" => Kind::Free,
            other => {
                return Err(NodeError {
                    message: format!("there is no {other} node"),
                });
            }
        };
        Ok(Box::new(Probe {
            id: node,
            kind,
            updated: Rc::clone(&self.0),
        }))
    }
}

/// A graph under test, with what the graph said of each node before its last step.
struct Tried {
    graph: Graph,
    factory: Probes,
    /// The nodes woken since the last step.
    woken: Vec<NodeId>,
    now: i64,
}

impl Tried {
    fn new() -> Self {
        Self {
            graph: Graph::new(),
            factory: Probes(Updated::default()),
            woken: Vec::new(),
            now: 0,
        }
    }

    fn add(&mut self, kind: &str) -> NodeId {
        self.graph
            .add_described(describe(kind), &mut self.factory)
            .unwrap()
    }

    fn connect(&mut self, from: NodeId, to: NodeId, port: usize) {
        self.graph.connect(from.output(0), to.input(port)).unwrap();
    }

    fn wake(&mut self, node: NodeId) {
        if self.graph.wake(node) {
            self.woken.push(node);
        }
    }

    /// Steps the graph and checks what it said of each node that updated, and of each that was due
    /// and couldn't. Returns whether each of the updated ones started over.
    #[track_caller]
    fn step(&mut self, about: &str) -> BTreeMap<NodeId, bool> {
        let nodes: Vec<NodeId> = self.graph.descriptions().map(|(id, _)| id).collect();
        let said: Vec<_> = nodes
            .into_iter()
            .map(|id| (id, self.graph.will_start_over(id)))
            .collect();
        self.now += 1;
        let _failures = self.graph.step(Timestamp(self.now));
        let updated = core::mem::take(&mut *self.factory.0.borrow_mut());
        let woken = core::mem::take(&mut self.woken);
        for (id, said) in said {
            let did = match updated.get(&id) {
                Some(&over) => over,
                None if woken.contains(&id) => true,
                None => continue,
            };
            assert_eq!(said, Some(did), "{about}: {id:?} at {}", self.now);
        }
        updated
    }
}

/// A source feeding a broker through a relay, after two steps, with the source, the relay and the
/// broker.
fn running() -> (Tried, [NodeId; 3]) {
    let mut tried = Tried::new();
    let [source, relay, broker] = ["flaky", "relay", "broker"].map(|kind| tried.add(kind));
    tried.connect(source, relay, 0);
    tried.connect(relay, broker, 0);
    tried.step("the first step");
    tried.wake(source);
    tried.step("the second step");
    assert_eq!(tried.graph.will_start_over(broker), Some(false));
    (tried, [source, relay, broker])
}

/// Makes `edit` in the graph of [`running`], and checks that the graph then says `expected` of the
/// broker and that the next step does so.
#[track_caller]
fn after(about: &str, expected: bool, edit: impl FnOnce(&mut Tried, [NodeId; 3])) {
    let (mut tried, nodes) = running();
    edit(&mut tried, nodes);
    let [_, _, broker] = nodes;
    assert_eq!(
        tried.graph.will_start_over(broker),
        Some(expected),
        "{about}"
    );
    tried.wake(broker);
    tried.step(about);
}

#[test]
fn a_running_node_starts_over_after_an_edit_at_its_own_wires() {
    after("its optional input connected", true, |tried, nodes| {
        let strategy = tried.add("flaky");
        tried.connect(strategy, nodes[2], 1);
    });
    after("an undo of that", true, |tried, nodes| {
        let strategy = tried.add("flaky");
        tried.connect(strategy, nodes[2], 1);
        tried.step("connected");
        let _walked = tried.graph.undo(&mut tried.factory).unwrap();
    });
    after("itself replaced", true, |tried, nodes| {
        let next = describe("broker");
        let replaced = tried.graph.replace(nodes[2], next, &mut tried.factory);
        replaced.unwrap();
    });
    after("a required input gone", true, |tried, nodes| {
        tried.graph.disconnect(nodes[2].input(0)).unwrap();
    });
}

#[test]
fn a_running_node_starts_over_after_an_edit_upstream() {
    after("its source replaced", true, |tried, nodes| {
        let next = describe("relay");
        let replaced = tried.graph.replace(nodes[1], next, &mut tried.factory);
        replaced.unwrap();
    });
    after("an undo of that", true, |tried, nodes| {
        let next = describe("relay");
        let replaced = tried.graph.replace(nodes[1], next, &mut tried.factory);
        replaced.unwrap();
        tried.step("replaced");
        let _walked = tried.graph.undo(&mut tried.factory).unwrap();
    });
    after(
        "all restarted from the first source",
        true,
        |tried, nodes| {
            let restarted = tried.graph.restart(nodes[0], &mut tried.factory);
            restarted.unwrap();
        },
    );
}

#[test]
fn a_running_node_goes_on_after_an_edit_that_doesnt_concern_it() {
    after("a node added elsewhere", false, |tried, _| {
        tried.add("late");
    });
    after("a wake", false, |tried, nodes| tried.wake(nodes[2]));
    // The source two nodes up starts over, and the relay passes that on as a reset of its output,
    // which is a change like any other to the broker.
    after("the source's source rewired", false, |tried, nodes| {
        tried.graph.disconnect(nodes[1].input(0)).unwrap();
        tried.connect(nodes[0], nodes[1], 0);
    });
}

#[test]
fn a_node_that_failed_or_waits_starts_over_next_time() {
    let mut tried = Tried::new();
    let source = tried.add("flaky");
    let late = tried.add("late");
    let broker = tried.add("broker");
    tried.connect(late, broker, 0);
    assert_eq!(tried.graph.will_start_over(broker), Some(true), "new");
    tried.step("1");
    assert_eq!(tried.graph.will_start_over(broker), Some(true), "waiting");
    assert_eq!(tried.graph.will_start_over(source), Some(false), "running");
    for time in ["2", "3"] {
        tried.wake(source);
        tried.step(time);
    }
    assert_eq!(tried.graph.will_start_over(source), Some(true), "failed");
}

#[test]
fn there_is_no_answer_for_a_node_that_isnt_there() {
    let mut tried = Tried::new();
    let node = tried.add("free");
    assert!(tried.graph.remove(node));
    assert_eq!(tried.graph.will_start_over(node), None);
    let elsewhere = {
        let mut other = Tried::new();
        other.add("free");
        other.add("free")
    };
    assert_eq!(tried.graph.will_start_over(elsewhere), None);
}

/// Makes one random edit, some of which the graph refuses.
fn edit_at_random(tried: &mut Tried, rng: &mut Rng) {
    let mut below = |count: usize| {
        let count = u64::try_from(count.max(1)).unwrap();
        usize::try_from(rng.next_u64() % count).unwrap()
    };
    let nodes: Vec<NodeId> = tried.graph.descriptions().map(|(id, _)| id).collect();
    let kinds = ["flaky", "late", "relay", "broker", "free"];
    let kind = describe(kinds[below(kinds.len())]);
    let (graph, factory) = (&mut tried.graph, &mut tried.factory);
    let (Some(&a), Some(&b)) = (nodes.get(below(nodes.len())), nodes.get(below(nodes.len())))
    else {
        graph.add_described(kind, factory).unwrap();
        return;
    };
    let port = below(2);
    match below(12) {
        0 | 1 => drop(graph.add_described(kind, factory)),
        2..=4 => drop(graph.connect(a.output(0), b.input(port))),
        5 => drop(graph.connect_feedback(a.output(0), b.input(port))),
        6 => drop(graph.disconnect(b.input(port))),
        7 => drop(graph.replace(a, kind, factory)),
        8 => drop(graph.restart(a, factory)),
        9 if nodes.len() > 4 => _ = graph.remove(a),
        10 => drop(graph.undo(factory)),
        11 => drop(graph.redo(factory)),
        _ => tried.wake(a),
    }
}

#[test]
fn it_agrees_with_the_next_step_after_random_edits() {
    let mut seen = [0_u32; 2];
    for seed in 0..200 {
        let mut rng = Rng::new(seed);
        let mut tried = Tried::new();
        for _ in 0..60 {
            for _ in 0..rng.next_u64() % 3 {
                edit_at_random(&mut tried, &mut rng);
            }
            let nodes: Vec<NodeId> = tried.graph.descriptions().map(|(id, _)| id).collect();
            for node in nodes {
                if rng.next_u64().is_multiple_of(2) {
                    tried.wake(node);
                }
            }
            for over in tried.step(&format!("seed {seed}")).into_values() {
                seen[usize::from(over)] += 1;
            }
        }
    }
    assert!(
        seen.iter().all(|&count| count > 1000),
        "both ways: {seen:?}"
    );
}
