//! Tests of undo group labels across undo, redo, nesting, abandon, limits, reload, repair and
//! replay (#511).

use super::chart_tests::{LEFT, RIGHT, hourly};
use super::replay_tests::{RandomWalk, describe, factory, replay_all};
use super::undo_tests::{broken, chain, shape};
use super::{
    AbandonError, AppEdit, Graph, HistoryDropped, NodeId, SavedEdit, SavedGraph, SavedHistory,
    SavedStep, UndoError, Walked,
};
use crate::chart::{ChartId, Owner};
use crate::column::Timestamp;
use crate::journal::{HostEdit, JournalStep};
use crate::layer::{LayerScope, SettingsLayer};
use alloc::borrow::ToOwned;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

/// An app edit that applies `apply` and takes back `take_back`.
fn app_edit(apply: &str, take_back: &str) -> AppEdit {
    AppEdit {
        apply: apply.as_bytes().to_vec(),
        take_back: take_back.as_bytes().to_vec(),
    }
}

/// The standard test node factory.
fn nodes()
-> impl FnMut(&crate::NodeDescription) -> Result<alloc::boxed::Box<dyn super::Node>, super::NodeError>
{
    factory(RandomWalk::new(100.0))
}

#[test]
fn labeled_group_preserves_label_across_undo_and_redo() {
    let mut graph = Graph::with_seed(1);
    let mut built = nodes();
    assert_eq!(graph.undo_label(), None, "empty graph has no undo label");
    assert_eq!(graph.redo_label(), None, "empty graph has no redo label");
    assert_eq!(
        graph.undo(&mut built),
        Ok(Walked::Nothing),
        "empty undo returns Nothing"
    );
    assert_eq!(Walked::Nothing.label(), None, "Nothing has no label");

    let walk = graph.add_described(describe("walk"), &mut built).unwrap();
    assert_eq!(graph.undo_label(), None, "standalone add is unlabeled");

    graph.begin_group_with_label("RSI period 34");
    graph.app_edit(app_edit("add pane", "remove pane"));
    let rsi = graph.add_described(describe("jitter"), &mut built).unwrap();
    graph.connect(walk.output(0), rsi.input(0)).unwrap();
    graph.end_group();

    assert_eq!(graph.undo_label(), Some("RSI period 34"));
    assert_eq!(graph.redo_label(), None);

    let undone = graph.undo(&mut built).unwrap();
    assert_eq!(undone.label(), Some("RSI period 34"));
    assert_eq!(
        undone,
        Walked::Step {
            app_edits: vec![b"remove pane".to_vec()],
            label: Some("RSI period 34".to_owned()),
        }
    );
    assert_eq!(
        graph.undo_label(),
        None,
        "prior standalone add is unlabeled"
    );
    assert_eq!(graph.redo_label(), Some("RSI period 34"));

    let redone = graph.redo(&mut built).unwrap();
    assert_eq!(redone.label(), Some("RSI period 34"));
    assert_eq!(
        redone,
        Walked::Step {
            app_edits: vec![b"add pane".to_vec()],
            label: Some("RSI period 34".to_owned()),
        }
    );
    assert_eq!(graph.undo_label(), Some("RSI period 34"));
    assert_eq!(graph.redo_label(), None);

    // Undo again, then a new edit clears redo and its label.
    assert_eq!(
        graph.undo(&mut built).unwrap().label(),
        Some("RSI period 34")
    );
    assert_eq!(graph.redo_label(), Some("RSI period 34"));
    graph.app_edit(app_edit("split", "unsplit"));
    assert_eq!(graph.redo_label(), None, "new edit clears redo label");
    assert_eq!(graph.undo_label(), None, "new standalone edit is unlabeled");
}

#[test]
fn unlabeled_groups_and_standalone_edits_have_no_label() {
    let mut graph = Graph::with_seed(2);
    let mut built = nodes();

    graph.begin_group_with_label("First");
    graph.app_edit(app_edit("a", "undo a"));
    graph.end_group();

    graph.begin_group();
    graph.app_edit(app_edit("b", "undo b"));
    graph.end_group();

    graph.app_edit(app_edit("c", "undo c"));

    graph.begin_group_with_label(String::from("Last"));
    let walk = graph.add_described(describe("walk"), &mut built).unwrap();
    assert!(graph.exists(walk));
    graph.end_group();

    let expected = [Some("Last"), None, None, Some("First")];
    for expected_label in expected {
        assert_eq!(graph.undo_label(), expected_label, "before undo");
        let walked = graph.undo(&mut built).unwrap();
        assert_eq!(walked.label(), expected_label, "walked undo");
        assert_eq!(graph.redo_label(), expected_label, "after undo");
    }
    assert_eq!(graph.undo_label(), None);

    for expected_label in expected.into_iter().rev() {
        assert_eq!(graph.redo_label(), expected_label, "before redo");
        let walked = graph.redo(&mut built).unwrap();
        assert_eq!(walked.label(), expected_label, "walked redo");
        assert_eq!(graph.undo_label(), expected_label, "after redo");
    }
    assert_eq!(graph.redo_label(), None);
}

#[test]
fn empty_and_whitespace_labels_are_normalized() {
    let cases = [
        ("empty string", "", None),
        ("spaces only", "   ", None),
        ("tabs and newlines", "\t\n\r ", None),
        ("trimmed spaces", "  RSI period 34  ", Some("RSI period 34")),
        ("trimmed control whitespace", "\tAdd SMA\n", Some("Add SMA")),
    ];
    for (case, raw, expected) in cases {
        let mut graph = Graph::new();
        let mut built = nodes();
        graph.begin_group_with_label(raw);
        graph.app_edit(app_edit("do", "undo"));
        graph.end_group();

        assert_eq!(graph.undo_label(), expected, "{case}: undo_label");
        assert_eq!(
            graph.edits.first(),
            Some(&HostEdit::BeginGroup {
                label: expected.map(String::from),
            }),
            "{case}: journal records normalized label"
        );
        let walked = graph.undo(&mut built).unwrap();
        assert_eq!(walked.label(), expected, "{case}: walked undo");
        assert_eq!(graph.redo_label(), expected, "{case}: redo_label");
        let walked = graph.redo(&mut built).unwrap();
        assert_eq!(walked.label(), expected, "{case}: walked redo");
    }
}

#[test]
fn nested_groups_keep_the_outermost_label() {
    let cases = [
        (
            "outer labeled, inner unlabeled",
            Some("Add RSI"),
            None,
            Some("Add RSI"),
        ),
        (
            "outer labeled, inner labeled",
            Some("Run plan"),
            Some("Step 1"),
            Some("Run plan"),
        ),
        ("outer unlabeled, inner labeled", None, Some("Step 1"), None),
        (
            "outer whitespace, inner labeled",
            Some("   "),
            Some("Step 1"),
            None,
        ),
    ];
    for (case, outer, inner, expected) in cases {
        let mut graph = Graph::new();
        let mut built = nodes();
        match outer {
            Some(label) => graph.begin_group_with_label(label),
            None => graph.begin_group(),
        }
        match inner {
            Some(label) => graph.begin_group_with_label(label),
            None => graph.begin_group(),
        }
        graph.app_edit(app_edit("inner", "undo inner"));
        assert_eq!(
            graph.undo_label(),
            expected,
            "{case}: open nested group exposes outermost label"
        );
        graph.end_group();
        graph.app_edit(app_edit("outer", "undo outer"));
        graph.end_group();

        assert_eq!(graph.undo_label(), expected, "{case}: closed undo_label");
        let walked = graph.undo(&mut built).unwrap();
        assert_eq!(walked.label(), expected, "{case}: walked undo");
        assert_eq!(
            graph.undo(&mut built),
            Ok(Walked::Nothing),
            "{case}: single flattened step"
        );
    }
}

#[test]
fn internal_cascade_groups_stay_under_the_hosts_outer_label() {
    let mut graph = Graph::with_seed(3);
    let mut built = nodes();
    assert!(graph.add_window(LEFT));
    let chart = graph.add_chart(hourly("BTC", LEFT)).unwrap();
    let rsi = graph
        .add_described_owned(describe("walk"), Owner::Chart(chart), &mut built)
        .unwrap();
    graph
        .set_layer(
            b"rsi".to_vec(),
            SettingsLayer {
                scope: LayerScope::Node(rsi),
                version: 1,
                values: vec![1],
            },
        )
        .unwrap();

    graph.begin_group_with_label("Remove RSI");
    assert!(graph.remove(rsi));
    graph.end_group();

    assert_eq!(graph.undo_label(), Some("Remove RSI"));
    assert_eq!(graph.undo(&mut built).unwrap().label(), Some("Remove RSI"));
    assert!(graph.exists(rsi), "one undo restored the node");
    assert!(graph.layer(b"rsi").is_some(), "and its layer");
}

#[test]
fn empty_labeled_groups_leave_no_step() {
    let mut graph = Graph::new();
    let mut built = nodes();
    graph.begin_group_with_label("Empty");
    assert!(!graph.can_undo());
    assert_eq!(graph.undo_label(), None);
    graph.end_group();
    assert!(!graph.can_undo());
    assert_eq!(graph.undo_label(), None);
    assert_eq!(graph.undo(&mut built), Ok(Walked::Nothing));

    graph.begin_group_with_label("First");
    graph.app_edit(app_edit("a", "undo a"));
    graph.end_group();
    graph.begin_group_with_label("Second");
    graph.app_edit(app_edit("b", "undo b"));
    graph.end_group();
    assert_eq!(graph.undo(&mut built).unwrap().label(), Some("Second"));

    let revision = graph.revision();
    let saved = graph.save();
    graph.begin_group_with_label("No edits");
    assert_eq!(
        graph.undo_label(),
        Some("First"),
        "empty open group does not hide the step below it"
    );
    assert_eq!(graph.redo_label(), Some("Second"));
    graph.end_group();

    assert_eq!(graph.undo_label(), Some("First"));
    assert_eq!(graph.redo_label(), Some("Second"));
    assert_eq!(graph.revision(), revision, "empty group keeps revision");
    assert_eq!(graph.save(), saved, "empty group keeps saved graph");
}

#[test]
fn open_labeled_group_and_in_group_undo_preserve_label() {
    let mut graph = Graph::new();
    let mut built = nodes();

    graph.begin_group_with_label("Before");
    graph.app_edit(app_edit("before", "undo before"));
    graph.end_group();

    graph.begin_group_with_label("Drag RSI");
    assert_eq!(graph.undo_label(), Some("Before"), "no edits in group yet");
    graph.app_edit(app_edit("move 1", "undo move 1"));
    assert_eq!(graph.undo_label(), Some("Drag RSI"));

    // Undo while the group is still open takes back the group's edits so far with its label.
    let walked = graph.undo(&mut built).unwrap();
    assert_eq!(
        walked,
        Walked::Step {
            app_edits: vec![b"undo move 1".to_vec()],
            label: Some("Drag RSI".to_owned()),
        }
    );
    assert_eq!(graph.redo_label(), Some("Drag RSI"));
    assert_eq!(graph.undo_label(), Some("Before"));

    // Further edits before closing the group keep the still-open group's label.
    graph.app_edit(app_edit("move 2", "undo move 2"));
    assert_eq!(graph.redo_label(), None, "new edit cleared redo");
    assert_eq!(graph.undo_label(), Some("Drag RSI"));
    graph.end_group();

    assert_eq!(graph.undo_label(), Some("Drag RSI"));
    assert_eq!(graph.undo(&mut built).unwrap().label(), Some("Drag RSI"));
    assert_eq!(graph.undo_label(), Some("Before"));

    // Closing a group with no edits after an in-group undo leaves redo intact.
    graph.begin_group_with_label("Single shot");
    graph.app_edit(app_edit("x", "undo x"));
    assert_eq!(graph.undo(&mut built).unwrap().label(), Some("Single shot"));
    graph.end_group();
    assert_eq!(graph.redo_label(), Some("Single shot"));
    assert_eq!(graph.undo_label(), Some("Before"));
}

#[test]
fn abandon_group_discards_or_returns_labels_cleanly() {
    let mut graph = Graph::with_seed(4);
    let mut built = nodes();

    graph.begin_group_with_label("Keep me");
    let _walk = graph.add_described(describe("walk"), &mut built).unwrap();
    graph.end_group();

    // Empty labeled abandon returns Nothing and leaves prior label intact.
    graph.begin_group_with_label("Empty preview");
    assert_eq!(graph.abandon_group(&mut built), Ok(Walked::Nothing));
    assert_eq!(graph.undo_label(), Some("Keep me"));

    // Non-empty labeled outer abandon returns its label and drops it from history.
    graph.begin_group_with_label("Preview RSI");
    let preview = graph.add_described(describe("jitter"), &mut built).unwrap();
    graph.app_edit(app_edit("preview pane", "remove preview pane"));
    assert_eq!(graph.undo_label(), Some("Preview RSI"));
    assert_eq!(
        graph.abandon_group(&mut built),
        Ok(Walked::Step {
            app_edits: vec![b"remove preview pane".to_vec()],
            label: Some("Preview RSI".to_owned()),
        })
    );
    assert!(!graph.exists(preview));
    assert_eq!(graph.undo_label(), Some("Keep me"));
    assert_eq!(graph.redo_label(), None);

    // Abandoning a labeled inner group returns its own label and keeps the outer group's label.
    graph.begin_group_with_label("Outer plan");
    graph.app_edit(app_edit("outer", "undo outer"));
    graph.begin_group_with_label("Inner step");
    graph.app_edit(app_edit("inner", "undo inner"));
    assert_eq!(
        graph.abandon_group(&mut built),
        Ok(Walked::Step {
            app_edits: vec![b"undo inner".to_vec()],
            label: Some("Inner step".to_owned()),
        })
    );
    assert_eq!(graph.undo_label(), Some("Outer plan"));

    // Abandoning an unlabeled inner group returns None and still keeps the outer label.
    graph.begin_group();
    graph.app_edit(app_edit("scratch", "undo scratch"));
    assert_eq!(
        graph.abandon_group(&mut built),
        Ok(Walked::Step {
            app_edits: vec![b"undo scratch".to_vec()],
            label: None,
        })
    );
    graph.end_group();
    assert_eq!(graph.undo_label(), Some("Outer plan"));
    assert_eq!(graph.undo(&mut built).unwrap().label(), Some("Outer plan"));
    assert_eq!(graph.undo_label(), Some("Keep me"));
}

#[test]
fn failed_abandon_keeps_the_groups_label() {
    let mut graph = Graph::with_seed(4);
    let mut built = nodes();
    let walk = graph.add_described(describe("walk"), &mut built).unwrap();

    // When abandoning fails because a node can't be rebuilt, the group closes with its label.
    graph.begin_group_with_label("Remove walk");
    assert!(graph.remove(walk));
    assert!(matches!(
        graph.abandon_group(&mut broken),
        Err(AbandonError::Undo(UndoError::Build { .. }))
    ));
    assert_eq!(graph.undo_label(), Some("Remove walk"));
    assert_eq!(graph.undo(&mut built).unwrap().label(), Some("Remove walk"));
    assert!(graph.exists(walk));

    // When a nested labeled group's abandon fails, the outer group stays open with its label.
    graph.begin_group_with_label("Outer survives");
    graph.begin_group_with_label("Inner fails");
    assert!(graph.remove(walk));
    assert!(matches!(
        graph.abandon_group(&mut broken),
        Err(AbandonError::Undo(UndoError::Build { .. }))
    ));
    assert_eq!(graph.undo_label(), Some("Outer survives"));
    graph.end_group();
    assert_eq!(graph.undo_label(), Some("Outer survives"));
    assert_eq!(
        graph.undo(&mut built).unwrap().label(),
        Some("Outer survives")
    );
}

#[test]
fn undo_limit_eviction_drops_oldest_labels_cleanly() {
    let mut graph = Graph::new();
    let mut built = nodes();
    graph.set_undo_limit(2);

    for label in ["One", "Two", "Three"] {
        graph.begin_group_with_label(label);
        graph.app_edit(app_edit(label, label));
        graph.end_group();
    }

    assert_eq!(graph.undo_label(), Some("Three"));
    assert_eq!(graph.undo(&mut built).unwrap().label(), Some("Three"));
    assert_eq!(graph.undo_label(), Some("Two"));
    assert_eq!(graph.undo(&mut built).unwrap().label(), Some("Two"));
    assert_eq!(graph.undo_label(), None, "One was evicted");
    assert_eq!(graph.undo(&mut built), Ok(Walked::Nothing));

    assert_eq!(graph.redo_label(), Some("Two"));
    assert_eq!(graph.redo(&mut built).unwrap().label(), Some("Two"));
    assert_eq!(graph.redo_label(), Some("Three"));
    assert_eq!(graph.redo(&mut built).unwrap().label(), Some("Three"));
    assert_eq!(graph.redo_label(), None);

    // Lowering the limit trims the oldest undone step from redo too.
    let mut graph = Graph::new();
    for label in ["One", "Two", "Three"] {
        graph.begin_group_with_label(label);
        graph.app_edit(app_edit(label, label));
        graph.end_group();
    }
    for _ in 0..3 {
        assert!(graph.undo(&mut built).unwrap().is_step());
    }
    graph.set_undo_limit(2);
    assert_eq!(graph.redo_label(), Some("One"));
    assert_eq!(graph.redo(&mut built).unwrap().label(), Some("One"));
    assert_eq!(graph.redo_label(), Some("Two"));
    assert_eq!(graph.redo(&mut built).unwrap().label(), Some("Two"));
    assert_eq!(graph.redo_label(), None, "Three was trimmed from redo");

    // Limit 0 drops all labels and records none.
    graph.set_undo_limit(0);
    assert_eq!(graph.undo_label(), None);
    assert_eq!(graph.redo_label(), None);
    graph.begin_group_with_label("Dropped");
    graph.app_edit(app_edit("x", "y"));
    graph.end_group();
    assert_eq!(graph.undo_label(), None);
}

/// Records a multi-step session with labeled groups, nested groups, in-group undo and abandons.
fn recorded_labeled_session() -> Graph {
    let mut graph = Graph::with_seed(7);
    let mut built = nodes();

    let walk = graph.add_described(describe("walk"), &mut built).unwrap();
    graph.step(Timestamp(10)).unwrap();

    graph.begin_group_with_label("Add RSI");
    let rsi = graph.add_described(describe("jitter"), &mut built).unwrap();
    graph.connect(walk.output(0), rsi.input(0)).unwrap();
    graph.app_edit(app_edit("pane", "unpane"));
    graph.end_group();

    graph.begin_group_with_label("Preview EMA");
    let _ema = graph.add_described(describe("jitter"), &mut built).unwrap();
    assert_eq!(
        graph.abandon_group(&mut built).unwrap().label(),
        Some("Preview EMA")
    );

    graph.begin_group_with_label("Adjust RSI");
    graph.begin_group_with_label("Inner adjust");
    graph.replace(rsi, describe("walk"), &mut built).unwrap();
    assert_eq!(graph.undo(&mut built).unwrap().label(), Some("Adjust RSI"));
    graph.replace(rsi, describe("jitter"), &mut built).unwrap();
    graph.begin_group_with_label("Abandoned inner");
    graph.app_edit(app_edit("tmp", "untmp"));
    assert_eq!(
        graph.abandon_group(&mut built).unwrap().label(),
        Some("Abandoned inner")
    );
    graph.end_group();
    graph.end_group();

    assert_eq!(graph.undo(&mut built).unwrap().label(), Some("Adjust RSI"));
    graph.step(Timestamp(20)).unwrap();
    graph
}

#[test]
fn journal_replay_reproduces_exact_labels() {
    let mut graph = recorded_labeled_session();
    let mut built = nodes();

    let recorded = &graph.journal().steps[1].edits;
    assert!(
        recorded.contains(&HostEdit::BeginGroup {
            label: Some("Add RSI".to_owned()),
        }),
        "journal records labeled BeginGroup: {recorded:?}"
    );
    assert_eq!(
        HostEdit::BeginGroup {
            label: Some("Add RSI".to_owned()),
        }
        .to_string(),
        "start a group of edits: Add RSI"
    );

    let (mut replayed, results) = replay_all(&graph, RandomWalk::new(100.0));
    assert_eq!(results, vec![Ok(()), Ok(())], "every step replays");
    assert_eq!(replayed.journal(), graph.journal(), "identical journal");
    assert_eq!(
        replayed.save().history,
        graph.save().history,
        "identical saved history"
    );
    assert_eq!(replayed.undo_label(), graph.undo_label());
    assert_eq!(replayed.redo_label(), graph.redo_label());

    assert_eq!(
        replayed.redo(&mut built).unwrap(),
        graph.redo(&mut built).unwrap(),
        "replayed redo matches live redo including label"
    );
    for step in 0..5 {
        assert_eq!(
            replayed.undo_label(),
            graph.undo_label(),
            "undo_label before step {step}"
        );
        let live_walked = graph.undo(&mut built).unwrap();
        let replay_walked = replayed.undo(&mut built).unwrap();
        assert_eq!(replay_walked, live_walked, "undo step {step}");
        assert_eq!(
            replayed.redo_label(),
            graph.redo_label(),
            "redo_label after step {step}"
        );
        if !live_walked.is_step() {
            break;
        }
    }
    assert_eq!(shape(&replayed), shape(&graph));
}

#[test]
fn replay_normalizes_hand_built_labels_and_drops_mismatched_labels() {
    let mut built = nodes();
    let mut normalized = Graph::new();
    let step = JournalStep {
        edits: vec![
            HostEdit::BeginGroup {
                label: Some("  Trimmed  ".to_owned()),
            },
            HostEdit::App(app_edit("a", "undo a")),
            HostEdit::EndGroup,
            HostEdit::BeginGroup {
                label: Some("   ".to_owned()),
            },
            HostEdit::App(app_edit("b", "undo b")),
            HostEdit::EndGroup,
        ],
        now: Timestamp(1),
        entries: Vec::new(),
    };
    normalized.replay(&step, &mut built).unwrap();
    assert_eq!(normalized.undo_label(), None, "blank normalized to None");
    assert_eq!(normalized.undo(&mut built).unwrap().label(), None);
    assert_eq!(normalized.undo_label(), Some("Trimmed"));

    let mut recorded = Graph::new();
    let first = recorded
        .add_described(describe("walk"), &mut built)
        .unwrap();
    recorded.begin_group_with_label("Add second");
    let _second = recorded
        .add_described(describe("walk"), &mut built)
        .unwrap();
    recorded.end_group();
    assert_eq!(
        recorded.undo(&mut built).unwrap().label(),
        Some("Add second")
    );
    recorded.step(Timestamp(1)).unwrap();
    let mut tampered = recorded.journal().steps[0].clone();
    let last = tampered.edits.last_mut().unwrap();
    *last = HostEdit::Undo {
        edits: vec![HostEdit::Remove { node: first }],
    };
    let mut mismatched = Graph::new();
    mismatched.replay(&tampered, &mut built).unwrap();
    assert_eq!(mismatched.undo_label(), None);
    assert_eq!(
        mismatched.redo_label(),
        None,
        "mismatched undo drops the label"
    );
}

#[test]
fn save_and_load_preserve_labels_including_open_groups_and_partial_cuts() {
    let (mut graph, [walk, _, _, spare]) = chain();
    let mut built = nodes();

    graph.begin_group_with_label("Wire spare");
    graph.connect(walk.output(0), spare.input(0)).unwrap();
    graph.end_group();

    graph.begin_group_with_label("Disconnect spare");
    graph.disconnect(spare.input(0)).unwrap();
    graph.end_group();
    assert_eq!(
        graph.undo(&mut built).unwrap().label(),
        Some("Disconnect spare")
    );

    // Save & load preserves both undo and redo labels.
    let saved = graph.save();
    let loaded = Graph::load(&saved, &mut built).unwrap();
    assert_eq!(loaded.history_dropped, None);
    let mut reloaded = loaded.graph;
    assert_eq!(reloaded.undo_label(), Some("Wire spare"));
    assert_eq!(reloaded.redo_label(), Some("Disconnect spare"));
    assert_eq!(
        reloaded.undo(&mut built).unwrap().label(),
        Some("Wire spare")
    );
    assert_eq!(reloaded.undo_label(), None, "older chain step is unlabeled");
    assert_eq!(
        reloaded.redo(&mut built).unwrap().label(),
        Some("Wire spare")
    );
    assert_eq!(
        reloaded.redo(&mut built).unwrap().label(),
        Some("Disconnect spare")
    );

    // An open labeled group with edits is saved and reloaded as the latest labeled undo step.
    graph.begin_group_with_label("Open drag");
    graph.replace(spare, describe("walk"), &mut built).unwrap();
    let loaded = Graph::load(&graph.save(), &mut built).unwrap();
    assert_eq!(loaded.history_dropped, None);
    let mut reloaded = loaded.graph;
    assert_eq!(reloaded.undo_label(), Some("Open drag"));
    assert_eq!(
        reloaded.undo(&mut built).unwrap().label(),
        Some("Open drag")
    );
    assert_eq!(
        reloaded.undo(&mut built).unwrap().label(),
        Some("Wire spare")
    );
}

#[test]
fn load_partial_cut_keeps_valid_labels_and_normalizes_whitespace() {
    let mut built = nodes();
    let (base, _) = chain();
    let saved = SavedGraph {
        history: SavedHistory {
            undo: vec![
                SavedStep {
                    edits: vec![SavedEdit::Remove { node: NodeId(99) }],
                    label: Some("Bad".to_owned()),
                },
                SavedStep {
                    edits: vec![SavedEdit::Remove { node: NodeId(1) }],
                    label: Some("  Kept trimmed  ".to_owned()),
                },
            ],
            redo: vec![SavedStep {
                edits: vec![SavedEdit::Remove { node: NodeId(2) }],
                label: Some("   ".to_owned()),
            }],
        },
        ..base.save()
    };
    let loaded = Graph::load(&saved, &mut built).unwrap();
    assert_eq!(
        loaded.history_dropped,
        Some(HistoryDropped::Mismatched { undo: 1, redo: 0 })
    );
    assert_eq!(loaded.graph.undo_label(), Some("Kept trimmed"));
    assert_eq!(
        loaded.graph.redo_label(),
        None,
        "blank saved label normalizes to None"
    );
}

/// A saved graph with labeled undo steps (ETH chart, RSI walk) and one labeled redo step (BTC).
fn saved_for_repair() -> (SavedGraph, ChartId) {
    let mut graph = Graph::with_seed(9);
    let mut built = nodes();
    assert!(graph.add_window(LEFT));
    assert!(graph.add_window(RIGHT));

    graph.begin_group_with_label("Add ETH chart");
    let eth = graph.add_chart(hourly("ETH", RIGHT)).unwrap();
    graph.end_group();

    graph.begin_group_with_label("RSI period 34");
    let _rsi = graph.add_described(describe("walk"), &mut built).unwrap();
    graph.end_group();

    graph.begin_group_with_label("Add BTC chart");
    let _btc = graph.add_chart(hourly("BTC", LEFT)).unwrap();
    graph.end_group();
    assert_eq!(
        graph.undo(&mut built).unwrap().label(),
        Some("Add BTC chart")
    );
    (graph.save(), eth)
}

#[test]
fn repair_hides_labels_while_open_and_preserves_kept_step_labels() {
    let mut built = nodes();
    let (saved, eth) = saved_for_repair();
    let mut loaded = Graph::load(&saved, &mut built).unwrap().graph;
    assert_eq!(loaded.undo_label(), Some("RSI period 34"));
    assert_eq!(loaded.redo_label(), Some("Add BTC chart"));

    loaded.begin_repair().unwrap();
    assert_eq!(loaded.undo_label(), None, "hidden while repair is open");
    assert_eq!(loaded.redo_label(), None, "hidden while repair is open");

    loaded.begin_group_with_label("Repair work");
    loaded.set_chart_symbol(eth, "SOL".to_owned()).unwrap();
    assert_eq!(loaded.undo_label(), None, "repair group stays hidden");
    assert_eq!(loaded.redo_label(), None);

    let in_repair = loaded.save().history;
    assert_eq!(
        in_repair.undo.last().and_then(|step| step.label.as_deref()),
        Some("RSI period 34")
    );
    assert_eq!(
        in_repair.redo.last().and_then(|step| step.label.as_deref()),
        Some("Add BTC chart")
    );

    let repaired = loaded.end_repair();
    assert!(repaired.undo_dropped >= 1, "clashing ETH step dropped");
    assert_eq!(repaired.redo_dropped, 0, "BTC redo step kept");
    assert_eq!(loaded.undo_label(), Some("RSI period 34"));
    assert_eq!(loaded.redo_label(), Some("Add BTC chart"));

    loaded.step(Timestamp(1)).unwrap();
    let (mut replayed, results) = replay_all(&loaded, RandomWalk::new(100.0));
    assert_eq!(results, vec![Ok(())]);
    assert_eq!(
        replayed.undo(&mut built).unwrap().label(),
        Some("RSI period 34")
    );
    assert_eq!(replayed.undo(&mut built), Ok(Walked::Nothing));
    assert_eq!(
        replayed.redo(&mut built).unwrap().label(),
        Some("RSI period 34")
    );
    assert_eq!(
        replayed.redo(&mut built).unwrap().label(),
        Some("Add BTC chart")
    );
    assert_eq!(
        loaded.chart(ChartId(0)).map(|chart| chart.symbol.as_str()),
        Some("SOL")
    );
}
