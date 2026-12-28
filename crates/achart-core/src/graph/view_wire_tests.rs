//! Tests of view wires, which feed a panel what the app shows in it now and are in no undo step
//! and no save (#1147).

use super::replay_tests::{bar, bars_schema, closes, describe};
use super::unbuilt_tests::TestFactory;
use super::undo_tests::shape;
use super::{
    ConnectError, Connection, Context, Edge, Graph, HistoryDropped, Input, Node, NodeError, NodeId,
    NodeMigration, SavedEdit, SavedNode, SavedStep, wiring,
};
use crate::change::Change;
use crate::chart::Owner;
use crate::column::Timestamp;
use crate::dataset::Dataset;
use crate::description::NodeDescription;
use crate::journal::HostEdit;
use crate::layer::{LayerScope, SettingsLayer};
use crate::schema::{Schema, SchemaMismatch};
use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::format;
use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

/// A journaled source with a bar for each step it is woken in, whose closes are its number. With
/// the number 0 it has none.
#[derive(Debug)]
struct Account {
    number: f64,
    /// Whether its bars have the `close` that a panel needs.
    has_close: bool,
}

/// [`bars_schema`] with only its key.
fn times_schema() -> Schema {
    let mut schema = bars_schema();
    schema.columns.truncate(1);
    schema
}

impl Node for Account {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![if self.has_close {
            bars_schema()
        } else {
            times_schema()
        }]
    }

    fn journaled(&self) -> bool {
        true
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        if self.number < 0.5 {
            return Ok(vec![Vec::new()]);
        }
        let row = bar(context.now(), self.number);
        let row = if self.has_close {
            row
        } else {
            let mut columns = row.columns().to_vec();
            columns.truncate(1);
            Dataset::new(columns, Some("t")).unwrap()
        };
        Ok(vec![vec![if context.starting_over() {
            Change::Reset(row)
        } else {
            Change::Append(row)
        }]])
    }
}

/// Passes its input on, and declares only the key, so that whether a panel fits it depends on
/// what feeds it.
#[derive(Debug)]
struct Pass;

impl Node for Pass {
    fn inputs(&self) -> Vec<Schema> {
        vec![times_schema()]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![times_schema()]
    }

    fn outputs_for(&self, inputs: &[Schema]) -> Vec<Schema> {
        inputs.to_vec()
    }

    fn update(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(inputs.iter().map(|input| input.changes.to_vec()).collect())
    }
}

/// What a panel read in one update.
#[derive(Clone, Debug, PartialEq)]
struct Shown {
    now: i64,
    starting_over: bool,
    /// The closes on each input.
    closes: Vec<Vec<f64>>,
}

type Log = Rc<RefCell<Vec<Shown>>>;

/// Reads bars on three inputs, and has no outputs.
#[derive(Debug)]
struct Panel {
    log: Log,
    /// Whether it needs its input 0. The others may always be empty.
    needs_first: bool,
}

impl Node for Panel {
    fn inputs(&self) -> Vec<Schema> {
        vec![bars_schema(); 3]
    }

    fn input_is_optional(&self, port: usize) -> bool {
        port > 0 || !self.needs_first
    }

    fn outputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let resets = |input: &Input<'_>| matches!(input.changes, [Change::Reset(_)]);
        if context.starting_over() {
            assert!(inputs.iter().all(resets), "a reset on every input");
        }
        self.log.borrow_mut().push(Shown {
            now: context.now().0,
            starting_over: context.starting_over(),
            closes: inputs
                .iter()
                .map(|input| closes(Some(input.dataset)))
                .collect(),
        });
        Ok(Vec::new())
    }
}

/// Builds this file's nodes. An account's number is its settings.
fn nodes(log: &Log) -> impl FnMut(&NodeDescription) -> Result<Box<dyn Node>, NodeError> + use<> {
    let log = Rc::clone(log);
    move |description| {
        let number = f64::from(description.settings.first().copied().unwrap_or_default());
        match description.kind.as_str() {
            "account" => Ok(Box::new(Account {
                number,
                has_close: true,
            })),
            "times" => Ok(Box::new(Account {
                number,
                has_close: false,
            })),
            "pass" => Ok(Box::new(Pass)),
            kind @ ("panel" | "strict") => Ok(Box::new(Panel {
                log: Rc::clone(&log),
                needs_first: kind == "strict",
            })),
            other => Err(NodeError {
                message: format!("there is no {other} node"),
            }),
        }
    }
}

fn account(number: u8) -> NodeDescription {
    NodeDescription {
        settings: vec![number],
        ..describe("account")
    }
}

/// A panel and the accounts 1 and 2, each added by the user.
struct Desk {
    graph: Graph,
    log: Log,
    panel: NodeId,
    first: NodeId,
    second: NodeId,
    now: i64,
}

impl Desk {
    /// The history has three steps, an add for each node.
    fn new() -> Self {
        let log = Log::default();
        let mut build = nodes(&log);
        let mut graph = Graph::with_seed(5);
        // The panel is first, so only a wire makes it run after the accounts.
        let panel = graph.add_described(describe("panel"), &mut build).unwrap();
        let first = graph.add_described(account(1), &mut build).unwrap();
        let second = graph.add_described(account(2), &mut build).unwrap();
        Self {
            graph,
            log,
            panel,
            first,
            second,
            now: 0,
        }
    }

    /// Shows `account` in the panel's input 0.
    fn show(&mut self, account: NodeId) {
        self.graph
            .connect_view(account.output(0), self.panel.input(0))
            .unwrap();
    }

    /// One step in which every account has news.
    fn step(&mut self) {
        self.now += 1;
        for account in [self.first, self.second] {
            self.graph.wake(account);
        }
        self.graph.step(Timestamp(self.now)).unwrap();
    }

    /// The account whose rows the panel has on `port` after another step, or `None` for no rows.
    fn shown(&mut self, port: usize) -> Option<NodeId> {
        self.step();
        let log = self.log.borrow();
        let last = log.last().expect("the panel ran");
        let closes = last.closes.get(port).expect("the panel has the port");
        let number = closes.first()?;
        let is_first = |close: &f64| *close < 1.5;
        let first = closes.iter().filter(|close| is_first(close)).count();
        assert!(first == 0 || first == closes.len(), "one account");
        Some(if is_first(number) {
            self.first
        } else {
            self.second
        })
    }

    /// An edit of the user's that touches neither the panel nor an account.
    fn edit(&mut self, value: u8) {
        let layer = SettingsLayer {
            scope: LayerScope::Workspace,
            version: 1,
            values: vec![value],
        };
        self.graph.set_layer(vec![1], layer).unwrap();
    }

    /// The value the last [`edit`](Self::edit) set, or `None` before the first.
    fn edited(&self) -> Option<u8> {
        self.graph.layer(&[1])?.values.first().copied()
    }

    fn undo(&mut self) {
        let walked = self.graph.undo(&mut nodes(&self.log)).unwrap();
        assert!(walked.is_step(), "there is a step to undo");
    }

    fn redo(&mut self) {
        let walked = self.graph.redo(&mut nodes(&self.log)).unwrap();
        assert!(walked.is_step(), "there is a step to redo");
    }

    /// Abandons the open group.
    fn abandon(&mut self) {
        let walked = self.graph.abandon_group(&mut nodes(&self.log)).unwrap();
        assert!(walked.is_step(), "there is something to take back");
    }

    /// Builds `node` anew from `description`, as an upgrade of its plugin does.
    fn migrate(&mut self, id: NodeId, description: NodeDescription) {
        let plan = NodeMigration {
            replace: vec![SavedNode { id, description }],
            ..NodeMigration::default()
        };
        let mut build = nodes(&self.log);
        self.graph
            .migrate_nodes(&plan, &mut build, |_, _| None)
            .unwrap();
    }

    /// What feeds the panel's `port`.
    fn wire(&self, port: usize) -> Option<Connection> {
        wiring::connection_into(&self.graph.ports, self.panel.input(port))
    }
}

/// The steps to undo and to redo.
fn steps(graph: &Graph) -> (usize, usize) {
    let history = graph.save().history;
    (history.undo.len(), history.redo.len())
}

#[test]
fn a_redo_after_a_move_brings_the_edit_back_and_leaves_the_wire() {
    let mut desk = Desk::new();
    desk.show(desk.first);
    desk.edit(1);
    desk.undo();
    assert_eq!(desk.shown(0), Some(desk.first));

    desk.show(desk.second);
    assert_eq!(desk.shown(0), Some(desk.second));
    desk.redo();
    assert_eq!(desk.edited(), Some(1), "the edit is back");
    assert_eq!(desk.shown(0), Some(desk.second), "as the app set it last");
    desk.undo();
    assert_eq!(desk.edited(), None);
    assert_eq!(desk.shown(0), Some(desk.second));
}

#[test]
fn many_moves_leave_the_history_the_revision_and_the_save() {
    let mut desk = Desk::new();
    desk.edit(1);
    desk.edit(2);
    desk.undo();
    let revision = desk.graph.revision();
    let saved = desk.graph.save();
    assert_eq!(steps(&desk.graph), (4, 1));
    for turn in 0..600 {
        desk.show([desk.first, desk.second][turn % 2]);
    }
    assert!(
        desk.graph.disconnect_view(desk.panel.input(0)).is_some(),
        "and an empty input"
    );
    desk.show(desk.first);
    assert_eq!(desk.graph.revision(), revision);
    assert_eq!(desk.graph.save(), saved);
    desk.redo();
    assert_eq!(desk.edited(), Some(2));
    for value in [Some(1), None] {
        desk.undo();
        assert_eq!(desk.edited(), value);
    }
}

#[test]
fn the_same_view_wire_again_changes_nothing() {
    let mut desk = Desk::new();
    desk.show(desk.first);
    desk.step();
    assert!(desk.log.borrow().last().unwrap().starting_over);
    desk.show(desk.first);
    assert_eq!(desk.graph.edits, [], "no edit in the journal");
    desk.step();
    let last = desk.log.borrow().last().cloned();
    assert_eq!(
        last,
        Some(Shown {
            now: 2,
            starting_over: false,
            closes: vec![vec![1.0; 2], vec![], vec![]],
        }),
        "the panel goes on"
    );
    desk.show(desk.second);
    desk.step();
    let last = desk.log.borrow().last().cloned();
    assert_eq!(
        last,
        Some(Shown {
            now: 3,
            starting_over: true,
            closes: vec![vec![2.0; 3], vec![], vec![]],
        }),
        "a move starts it over"
    );
}

#[test]
fn an_undo_brings_a_removed_node_back_without_its_view_wire() {
    for removes_panel in [true, false] {
        let mut desk = Desk::new();
        desk.show(desk.first);
        desk.step();
        let gone = if removes_panel {
            desk.panel
        } else {
            desk.first
        };
        assert!(desk.graph.remove(gone));
        assert_eq!(desk.graph.take_dropped(), [], "panel: {removes_panel}");
        if !removes_panel {
            assert_eq!(desk.wire(0), None, "the wire went with the account");
            assert_eq!(desk.shown(0), None);
        }
        desk.undo();
        assert!(desk.graph.description(gone).is_some());
        assert_eq!(desk.wire(0), None, "panel: {removes_panel}");
        assert_eq!(desk.shown(0), None, "panel: {removes_panel}");
        desk.show(desk.first);
        assert_eq!(desk.shown(0), Some(desk.first), "panel: {removes_panel}");
        desk.redo();
        assert!(desk.graph.description(gone).is_none());
    }
}

#[test]
fn a_move_in_an_open_group_is_no_part_of_it() {
    for abandons in [true, false] {
        let mut desk = Desk::new();
        desk.show(desk.first);
        desk.graph.begin_group();
        desk.edit(1);
        desk.show(desk.second);
        if abandons {
            desk.abandon();
        } else {
            desk.graph.end_group();
        }
        assert_eq!(desk.edited(), (!abandons).then_some(1));
        assert_eq!(steps(&desk.graph), (if abandons { 3 } else { 4 }, 0));
        assert_eq!(desk.shown(0), Some(desk.second), "abandons: {abandons}");
    }

    let mut desk = Desk::new();
    desk.edit(1);
    desk.undo();
    desk.graph.begin_group();
    desk.show(desk.first);
    desk.graph.end_group();
    assert_eq!(steps(&desk.graph), (3, 1), "a move alone makes no step");
}

#[test]
fn a_group_that_tried_a_wire_of_the_users_leaves_the_input_empty() {
    let mut desk = Desk::new();
    desk.show(desk.first);
    desk.graph.begin_group();
    let input = desk.panel.input(0);
    desk.graph.connect(desk.second.output(0), input).unwrap();
    desk.abandon();
    assert_eq!(desk.wire(0), None);
    assert_eq!(desk.shown(0), None);
}

#[test]
fn a_loaded_graph_has_no_view_wires() {
    let mut desk = Desk::new();
    desk.edit(1);
    let mut saved = desk.graph.save();
    desk.show(desk.first);
    assert_eq!(desk.graph.save(), saved);
    // Nor does it take one that somebody wrote into a save.
    let view = Connection::view(desk.first.output(0), desk.panel.input(0));
    saved.connections.push(view);
    saved.history.undo.push(SavedStep {
        edits: vec![SavedEdit::Connect(view)],
        label: None,
    });
    let loaded = Graph::load(&saved, &mut nodes(&desk.log)).unwrap();
    assert_eq!(loaded.unconnected, []);
    assert_eq!(
        loaded.history_dropped,
        Some(HistoryDropped::Mismatched { undo: 5, redo: 0 }),
        "the step with the wire, and those before it"
    );
    desk.graph = loaded.graph;
    assert_eq!(desk.wire(0), None);
}

#[test]
fn a_schema_that_no_longer_fits_takes_the_wire_without_a_step() {
    let mut desk = Desk::new();
    let mut build = nodes(&desk.log);
    let pass = desk
        .graph
        .add_described(describe("pass"), &mut build)
        .unwrap();
    desk.graph
        .connect(desk.first.output(0), pass.input(0))
        .unwrap();
    for (port, from) in [(0, desk.first), (1, pass), (2, desk.second)] {
        let input = desk.panel.input(port);
        desk.graph.connect_view(from.output(0), input).unwrap();
    }
    desk.step();
    let (undo, _) = steps(&desk.graph);
    desk.graph
        .replace(desk.first, describe("times"), &mut build)
        .unwrap();
    assert_eq!(steps(&desk.graph), (undo + 1, 0), "the replace alone");
    assert_eq!(desk.graph.take_dropped(), [], "the user made none of them");
    assert_eq!(desk.wire(0), None, "the replaced account's");
    assert_eq!(desk.wire(1), None, "the one that derived from it");
    assert_eq!(desk.shown(2), Some(desk.second), "the other stays");
    assert_eq!(desk.shown(1), None);

    desk.undo();
    assert_eq!((desk.wire(0), desk.wire(1)), (None, None));
    assert_eq!(desk.shown(2), Some(desk.second));
}

#[test]
fn a_node_built_again_keeps_a_view_wire_that_fits() {
    type Rebuild = fn(&mut Desk, NodeId);
    let restart: Rebuild = |desk, node| desk.graph.restart(node, &mut nodes(&desk.log)).unwrap();
    let replace: Rebuild = |desk, node| {
        let description = desk.graph.description(node).unwrap().clone();
        let mut build = nodes(&desk.log);
        desk.graph.replace(node, description, &mut build).unwrap();
    };
    let migrate: Rebuild = |desk, node| {
        let description = desk.graph.description(node).unwrap().clone();
        desk.migrate(node, description);
    };
    for (case, rebuild) in [
        ("restart", restart),
        ("replace", replace),
        ("migrate", migrate),
    ] {
        for of_panel in [true, false] {
            let mut desk = Desk::new();
            desk.show(desk.first);
            desk.step();
            let wire = desk.wire(0);
            let node = if of_panel { desk.panel } else { desk.first };
            rebuild(&mut desk, node);
            assert_eq!(desk.wire(0), wire, "{case}, panel: {of_panel}");
            assert_eq!(desk.shown(0), Some(desk.first), "{case}");
            assert!(desk.log.borrow().last().unwrap().starting_over, "{case}");
        }
    }
}

#[test]
fn a_restart_and_its_undo_dont_follow_a_view_wire() {
    let mut desk = Desk::new();
    desk.show(desk.first);
    desk.step();
    let mut kinds = Vec::new();
    let mut build = nodes(&desk.log);
    let mut counted = |description: &NodeDescription| {
        kinds.push(description.kind.clone());
        build(description)
    };
    desk.graph.restart(desk.first, &mut counted).unwrap();
    desk.graph
        .connect_view(desk.second.output(0), desk.panel.input(0))
        .unwrap();
    assert!(desk.graph.undo(&mut counted).unwrap().is_step());
    assert_eq!(kinds, ["account"; 2], "the panel isn't built again");
    assert_eq!(desk.shown(0), Some(desk.second));
}

/// A run with every way in which a view wire comes, moves and goes, by the app's calls and by the
/// user's edits, their undos and their redos.
fn busy_run() -> Desk {
    let mut desk = users_edits();
    // Bars without a close don't fit the panel.
    desk.show(desk.first);
    desk.step();
    let times = describe("times");
    desk.graph
        .replace(desk.first, times.clone(), &mut nodes(&desk.log))
        .unwrap();
    assert_eq!(desk.wire(0), None);
    desk.step();
    desk.undo();
    // An upgrade keeps the wire that fits, and drops the one that doesn't.
    desk.show(desk.first);
    desk.step();
    desk.migrate(desk.first, account(1));
    assert!(desk.wire(0).is_some());
    desk.step();
    desk.migrate(desk.first, times);
    assert_eq!(desk.wire(0), None);
    desk.step();
    assert!(desk.graph.remove(desk.panel));
    desk.step();
    desk.undo();
    desk.show(desk.second);
    desk.step();
    desk
}

/// The first part of [`busy_run`]: wires, a group, a restart and a removed account.
fn users_edits() -> Desk {
    let mut desk = Desk::new();
    let input = desk.panel.input(0);
    desk.show(desk.first);
    desk.step();
    desk.show(desk.second);
    desk.edit(1);
    desk.step();
    desk.graph.connect(desk.first.output(0), input).unwrap();
    desk.step();
    desk.undo();
    desk.show(desk.second);
    desk.step();
    desk.redo();
    desk.step();
    desk.undo();
    desk.graph.begin_group();
    desk.show(desk.first);
    desk.graph
        .connect_feedback(desk.second.output(0), desk.panel.input(1))
        .unwrap();
    desk.step();
    desk.abandon();
    desk.show(desk.first);
    desk.step();
    desk.graph
        .restart(desk.first, &mut nodes(&desk.log))
        .unwrap();
    desk.step();
    desk.graph.disconnect_view(input).unwrap();
    desk.step();
    desk.show(desk.second);
    desk.step();
    assert!(desk.graph.remove(desk.second));
    desk.step();
    desk.undo();
    desk.step();
    desk
}

#[test]
fn a_replay_gives_the_same_panel_and_outputs() {
    let desk = busy_run();
    let log = Log::default();
    let mut build = nodes(&log);
    let mut replayed = Graph::with_seed(desk.graph.journal().seed);
    for (at, step) in desk.graph.journal().steps.iter().enumerate() {
        assert_eq!(replayed.replay(step, &mut build), Ok(()), "step {at}");
    }
    assert_eq!(replayed.outputs_hash(), desk.graph.outputs_hash());
    assert_eq!(*log.borrow(), *desk.log.borrow(), "what the panel read");
    assert_eq!(shape(&replayed), shape(&desk.graph));
    assert_eq!(replayed.save(), desk.graph.save());
    assert_eq!(replayed.journal(), desk.graph.journal());
}

#[test]
fn a_replay_refuses_a_view_wire_it_cant_make_or_take_away() {
    let desk = Desk::new();
    let edits = [
        HostEdit::ConnectView {
            from: desk.panel.output(0),
            to: desk.panel.input(0),
        },
        HostEdit::DisconnectView {
            input: desk.panel.input(0),
        },
    ];
    for edit in edits {
        let mut desk = Desk::new();
        desk.step();
        let mut step = desk.graph.journal().steps.last().unwrap().clone();
        step.edits = vec![edit.clone()];
        assert_eq!(
            desk.graph.replay(&step, &mut nodes(&desk.log)),
            Err(super::ReplayError::Diverged { edit })
        );
    }
}

#[test]
fn the_users_wire_takes_the_input_and_leaves_it_empty() {
    let mut desk = Desk::new();
    let input = desk.panel.input(0);
    desk.show(desk.first);
    let users = Connection::forward(desk.second.output(0), input);
    desk.graph.connect(users.from, input).unwrap();
    assert_eq!(desk.wire(0), Some(users));
    assert_eq!(desk.graph.take_dropped(), []);
    assert_eq!(desk.shown(0), Some(desk.second));
    let feeds = desk.graph.connections(desk.first);
    assert_eq!(feeds, [], "nothing is left of the view wire");

    assert_eq!(
        desk.graph.connect_view(desk.first.output(0), input),
        Err(ConnectError::InputTaken { input })
    );
    assert_eq!(desk.graph.disconnect_view(input), None);
    assert_eq!(desk.wire(0), Some(users));

    desk.undo();
    assert_eq!(desk.wire(0), None);
    assert_eq!(desk.shown(0), None);
}

#[test]
fn an_undo_brings_the_users_wire_back_onto_a_view_wire() {
    let mut desk = Desk::new();
    let input = desk.panel.input(0);
    let users = Connection::forward(desk.second.output(0), input);
    desk.graph.connect(users.from, input).unwrap();
    desk.graph.disconnect(input).unwrap();
    desk.show(desk.first);
    desk.step();

    desk.undo();
    assert_eq!(desk.wire(0), Some(users));
    assert_eq!(desk.shown(0), Some(desk.second));
    desk.redo();
    assert_eq!(desk.wire(0), None, "empty until the app connects it");
    desk.show(desk.first);
    assert_eq!(desk.shown(0), Some(desk.first));
    desk.undo();
    desk.undo();
    assert_eq!(desk.wire(0), None, "the user's connect undone too");
    desk.show(desk.first);
    desk.redo();
    assert_eq!(desk.wire(0), Some(users));
}

#[test]
fn an_undo_brings_a_feedback_wire_back_into_a_panel_with_view_wires() {
    let mut desk = Desk::new();
    let feedback = Connection::feedback(desk.first.output(0), desk.panel.input(1));
    desk.graph
        .connect_feedback(feedback.from, feedback.to)
        .unwrap();
    desk.graph.disconnect(feedback.to).unwrap();
    // The feedback wire's source runs after the panel, and a view wire's before it.
    desk.show(desk.first);
    let third = desk.panel.input(2);
    desk.graph
        .connect_view(desk.second.output(0), third)
        .unwrap();
    desk.step();

    desk.undo();
    assert_eq!(desk.graph.connections(desk.panel), [feedback], "both went");
    assert_eq!(desk.shown(0), None);
    assert_eq!(desk.shown(1), Some(desk.first));
    assert_eq!(
        desk.graph.connect_view(desk.second.output(0), third),
        Err(ConnectError::NotForViews { input: third })
    );
    desk.redo();
    assert_eq!(desk.graph.connections(desk.panel), []);
    desk.show(desk.first);
    assert_eq!(desk.shown(0), Some(desk.first));
}

#[test]
fn connect_view_refuses_what_it_cant_feed() {
    let mut desk = Desk::new();
    let mut build = nodes(&desk.log);
    let pass = desk
        .graph
        .add_described(describe("pass"), &mut build)
        .unwrap();
    let times = desk
        .graph
        .add_described(describe("times"), &mut build)
        .unwrap();
    desk.show(desk.first);
    let (from, to) = (desk.first.output(0), desk.panel.input(0));
    let cases = [
        (
            from,
            desk.panel.input(3),
            ConnectError::NoSuchInput {
                input: desk.panel.input(3),
            },
        ),
        (
            desk.first.output(1),
            to,
            ConnectError::NoSuchOutput {
                output: desk.first.output(1),
            },
        ),
        (
            from,
            pass.input(0),
            ConnectError::NotForViews {
                input: pass.input(0),
            },
        ),
        (
            times.output(0),
            to,
            ConnectError::Mismatch {
                from: times.output(0),
                to,
                mismatch: SchemaMismatch::MissingColumn {
                    column: "close".to_owned(),
                },
            },
        ),
    ];
    for (from, to, error) in cases {
        assert_eq!(desk.graph.connect_view(from, to), Err(error));
    }
    assert_eq!(desk.shown(0), Some(desk.first), "the old one stays");
}

#[test]
fn nothing_of_the_old_account_stays_while_there_are_no_new_rows() {
    type Edit = fn(&mut Desk);
    let move_on: Edit = |desk| {
        let mut build = nodes(&desk.log);
        let silent = desk.graph.add_described(account(0), &mut build).unwrap();
        desk.show(silent);
    };
    let disconnect: Edit = |desk| {
        let input = desk.panel.input(0);
        assert!(desk.graph.disconnect_view(input).is_some());
    };
    let remove: Edit = |desk| assert!(desk.graph.remove(desk.first));
    let cases = [
        ("an account without rows", move_on),
        ("disconnect_view", disconnect),
        ("the account removed", remove),
    ];
    for (case, edit) in cases {
        let mut desk = Desk::new();
        desk.show(desk.first);
        let third = desk.panel.input(2);
        desk.graph
            .connect_view(desk.second.output(0), third)
            .unwrap();
        assert_eq!(desk.shown(0), Some(desk.first));
        edit(&mut desk);
        // No account has news, so only the edit makes the panel run.
        desk.graph.step(Timestamp(2)).unwrap();
        let expected = Shown {
            now: 2,
            starting_over: true,
            closes: vec![vec![], vec![], vec![2.0]],
        };
        assert_eq!(desk.log.borrow().last(), Some(&expected), "{case}");
    }
}

#[test]
fn a_node_with_a_required_input_takes_no_view_wire() {
    let mut desk = Desk::new();
    let mut build = nodes(&desk.log);
    let strict = desk
        .graph
        .add_described(describe("strict"), &mut build)
        .unwrap();
    let from = desk.first.output(0);
    // The user feeds the required one. If its rows go away, the node waits with the old view.
    desk.graph
        .connect(desk.second.output(0), strict.input(0))
        .unwrap();
    let input = strict.input(0);
    let refused = Err(ConnectError::ViewIntoRequired { input });
    assert_eq!(desk.graph.connect_view(from, strict.input(1)), refused);
    desk.graph.disconnect(input).unwrap();
    assert_eq!(desk.graph.connect_view(from, input), refused);

    // A panel whose new build needs an input loses all its view wires.
    desk.show(desk.first);
    desk.graph.connect_view(from, desk.panel.input(1)).unwrap();
    desk.graph
        .replace(desk.panel, describe("strict"), &mut build)
        .unwrap();
    assert_eq!(desk.graph.connections(desk.panel), []);
}

#[test]
fn disconnect_leaves_a_view_wire_to_the_app() {
    let mut desk = Desk::new();
    let input = desk.panel.input(0);
    desk.show(desk.first);
    assert_eq!(desk.graph.disconnect(input), None);
    assert_eq!(steps(&desk.graph), (3, 0), "no step");
    assert_eq!(desk.shown(0), Some(desk.first));
}

#[test]
fn connections_tell_a_view_wire_from_the_users() {
    let mut desk = Desk::new();
    let from = desk.first.output(0);
    let users = Connection::forward(from, desk.panel.input(1));
    desk.graph.connect(from, users.to).unwrap();
    desk.show(desk.first);
    let view = Connection::view(from, desk.panel.input(0));
    assert_eq!(desk.graph.connections(desk.panel), [view, users]);
    assert_eq!(desk.graph.user_connections_from(desk.first), [users]);
    assert_eq!(desk.graph.user_connections_from(desk.panel), []);
    let kinds = [Edge::Forward, Edge::Feedback, Edge::View];
    assert_eq!(kinds.map(Edge::is_users), [true, true, false]);
}

#[test]
fn disconnect_view_empties_an_input_that_has_a_view_wire() {
    let mut desk = Desk::new();
    let input = desk.panel.input(0);
    assert_eq!(desk.graph.disconnect_view(input), None);
    assert_eq!(desk.graph.disconnect_view(desk.panel.input(3)), None);
    desk.show(desk.first);
    desk.step();
    assert_eq!(
        desk.graph.disconnect_view(input),
        Some(desk.first.output(0))
    );
    assert_eq!(desk.shown(0), None);
    assert!(desk.log.borrow().last().unwrap().starting_over);
}

#[test]
fn a_view_wire_keeps_no_node_that_the_user_removes() {
    let mut desk = Desk::new();
    let mut build = nodes(&desk.log);
    let owner = desk
        .graph
        .add_described(describe("panel"), &mut build)
        .unwrap();
    let node = Some(Owner::Node(owner));
    desk.graph.set_owner(desk.first, node).unwrap();
    desk.show(desk.first);
    assert_eq!(desk.graph.fed_by(desk.first), []);
    assert!(desk.graph.remove(owner));
    assert!(
        desk.graph.description(desk.first).is_none(),
        "as without the view wire"
    );
    desk.undo();
    assert_eq!(desk.graph.owner(desk.first), node);
    assert_eq!(desk.wire(0), None);
}

#[test]
fn a_wire_of_the_users_kept_for_an_unloaded_plugin_leaves_the_view_wire() {
    let mut both = TestFactory::with(&["walk", "plugin_a", "sink"]);
    let mut unloaded = TestFactory::with(&["walk", "sink"]);
    let mut graph = Graph::new();
    let mut add = |graph: &mut Graph, kind| graph.add_described(describe(kind), &mut both).unwrap();
    let [walk, gone, panel] = ["walk", "plugin_a", "sink"].map(|kind| add(&mut graph, kind));
    let input = panel.input(0);
    graph.connect(gone.output(0), input).unwrap();
    assert!(graph.remove(gone));
    graph.connect_view(walk.output(0), input).unwrap();

    let (mut unbuilt, mut unconnected) = (Vec::new(), Vec::new());
    let walked = graph.undo_keeping_unbuilt(&mut unloaded, &mut unbuilt, &mut unconnected);
    assert!(walked.unwrap().is_step());
    let kept: Vec<_> = unconnected.iter().map(|wire| wire.connection).collect();
    assert_eq!(kept, [Connection::forward(gone.output(0), input)]);
    let view = Connection::view(walk.output(0), input);
    assert_eq!(graph.connections(panel), [view]);

    let walked = graph.redo_keeping_unbuilt(&mut unloaded, &mut unbuilt, &mut unconnected);
    assert!(walked.unwrap().is_step());
    assert!(unbuilt.is_empty() && unconnected.is_empty());
    assert_eq!(graph.connections(panel), [view]);
}

#[test]
fn a_node_that_was_unbuilt_takes_its_input_back_from_a_view_wire() {
    let mut both = TestFactory::with(&["walk", "plugin_a", "sink"]);
    let mut graph = Graph::new();
    let mut add = |graph: &mut Graph, kind| graph.add_described(describe(kind), &mut both).unwrap();
    let [walk, own, panel] = ["walk", "plugin_a", "sink"].map(|kind| add(&mut graph, kind));
    let input = panel.input(0);
    graph.connect(own.output(0), input).unwrap();
    let (mut unbuilt, mut unconnected) = (Vec::new(), Vec::new());
    let take_out = |graph: &mut Graph, unbuilt: &mut _, unconnected: &mut _| {
        let error = NodeError {
            message: "removed".to_owned(),
        };
        assert!(graph.unbuild(own, error, unbuilt, unconnected));
    };
    take_out(&mut graph, &mut unbuilt, &mut unconnected);
    graph.connect_view(walk.output(0), input).unwrap();
    let back = graph.rebuild_unbuilt("plugin_a", &mut both, &mut unbuilt, &mut unconnected);
    assert_eq!(back, [own]);
    let users = Connection::forward(own.output(0), input);
    assert_eq!(graph.connections(panel), [users]);

    // A view wire from it goes with it, and nothing keeps that one.
    graph.disconnect(input).unwrap();
    graph.connect_view(own.output(0), input).unwrap();
    take_out(&mut graph, &mut unbuilt, &mut unconnected);
    assert_eq!(graph.connections(panel), []);
    assert_eq!(unconnected, []);
}
