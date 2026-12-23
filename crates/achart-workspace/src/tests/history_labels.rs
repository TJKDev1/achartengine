//! Tests of undo/redo step labels in `workspace.json` (#511).

use alloc::borrow::ToOwned;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_core::{Graph, SavedEdit, SavedHistory, SavedStep, WindowId};

use super::{clean, factory, read_clean};
use crate::{ReadError, Workspace};

/// Wraps `history` JSON in a minimal valid workspace of `version`.
fn with_history(version: u64, history: &str) -> String {
    format!(
        r#"{{"version": {version}, "seed": 0, "nodes": [], "connections": [],
            "drawings": [], "windows": [0], "charts": [], "series": [], "layers": [],
            "history": {history}, "layouts": []}}"#
    )
}

#[test]
fn labeled_and_unlabeled_history_steps_round_trip() {
    let mut graph = Graph::with_seed(5);
    assert!(graph.add_window(WindowId(0)));
    graph.begin_group_with_label("Open window 1");
    assert!(graph.add_window(WindowId(1)));
    graph.end_group();
    assert!(graph.add_window(WindowId(2)));
    graph.begin_group_with_label("Open window 3");
    assert!(graph.add_window(WindowId(3)));
    graph.end_group();
    assert!(graph.undo(&mut factory).unwrap().is_step());

    let workspace = Workspace {
        graph: graph.save(),
        windows: Vec::new(),
        shells: BTreeMap::new(),
        stores: crate::StoresFolder::Plugins,
    };
    let text = workspace.to_json();
    assert!(
        text.contains(r#""undo_labels""#),
        "labeled undo steps write undo_labels: {text}"
    );
    assert!(
        text.contains(r#""redo_labels""#),
        "labeled redo steps write redo_labels: {text}"
    );
    assert_eq!(Workspace::from_json(&text), Ok(clean(workspace.clone())));

    let loaded = Graph::load(&read_clean(&text).graph, &mut factory).unwrap();
    assert_eq!(loaded.history_dropped, None);
    let mut reloaded = loaded.graph;
    assert_eq!(reloaded.undo_label(), None, "window 2 was unlabeled");
    assert_eq!(reloaded.redo_label(), Some("Open window 3"));
    assert_eq!(reloaded.undo(&mut factory).unwrap().label(), None);
    assert_eq!(reloaded.undo_label(), Some("Open window 1"));
    assert_eq!(
        reloaded.undo(&mut factory).unwrap().label(),
        Some("Open window 1")
    );
    assert_eq!(reloaded.undo(&mut factory).unwrap().label(), None);
    assert_eq!(
        reloaded.redo(&mut factory).unwrap().label(),
        None,
        "window 0"
    );
    assert_eq!(
        reloaded.redo(&mut factory).unwrap().label(),
        Some("Open window 1")
    );
    assert_eq!(reloaded.redo(&mut factory).unwrap().label(), None);
    assert_eq!(
        reloaded.redo(&mut factory).unwrap().label(),
        Some("Open window 3")
    );
}

#[test]
fn unlabeled_history_omits_label_members() {
    let mut graph = Graph::new();
    assert!(graph.add_window(WindowId(0)));
    assert!(graph.add_window(WindowId(1)));
    assert!(graph.undo(&mut factory).unwrap().is_step());

    let text = Workspace {
        graph: graph.save(),
        windows: Vec::new(),
        shells: BTreeMap::new(),
        stores: crate::StoresFolder::Plugins,
    }
    .to_json();
    assert!(!text.contains("undo_labels"), "omitted when all None");
    assert!(!text.contains("redo_labels"), "omitted when all None");
}

#[test]
fn bad_history_labels_are_reported_with_their_path() {
    let one_step = r#"[{"edit": "remove-window", "window": 0}]"#;
    let cases = [
        (
            "undo_labels not an array",
            format!(r#"{{"undo": [{one_step}], "redo": [], "undo_labels": "bad"}}"#),
            "history.undo_labels",
            "an array of strings or null",
        ),
        (
            "redo_labels not an array",
            format!(r#"{{"undo": [], "redo": [{one_step}], "redo_labels": 42}}"#),
            "history.redo_labels",
            "an array of strings or null",
        ),
        (
            "undo_labels length mismatch",
            format!(r#"{{"undo": [{one_step}], "redo": [], "undo_labels": ["a", "b"]}}"#),
            "history.undo_labels",
            "one label per step",
        ),
        (
            "redo_labels length mismatch",
            format!(r#"{{"undo": [], "redo": [{one_step}], "redo_labels": []}}"#),
            "history.redo_labels",
            "one label per step",
        ),
        (
            "undo_labels entry wrong type",
            format!(r#"{{"undo": [{one_step}], "redo": [], "undo_labels": [123]}}"#),
            "history.undo_labels[0]",
            "a string or null",
        ),
        (
            "redo_labels entry wrong type",
            format!(
                r#"{{"undo": [], "redo": [{one_step}, {one_step}], "redo_labels": [null, true]}}"#
            ),
            "history.redo_labels[1]",
            "a string or null",
        ),
    ];
    for (case, history, path, expected) in cases {
        assert_eq!(
            Workspace::from_json(&with_history(7, &history)),
            Err(ReadError::Field {
                path: path.to_owned(),
                expected,
            }),
            "{case}"
        );
    }
}

#[test]
fn version_6_ignores_history_labels() {
    let one_step = r#"[{"edit": "remove-window", "window": 0}]"#;
    let history = format!(
        r#"{{"undo": [{one_step}], "redo": [{one_step}],
            "undo_labels": ["Ignored undo"], "redo_labels": ["Ignored redo"]}}"#
    );
    let read = read_clean(&with_history(6, &history));
    let expected = SavedHistory {
        undo: vec![SavedStep {
            edits: vec![SavedEdit::RemoveWindow { id: WindowId(0) }],
            label: None,
        }],
        redo: vec![SavedStep {
            edits: vec![SavedEdit::RemoveWindow { id: WindowId(0) }],
            label: None,
        }],
    };
    assert_eq!(
        read.graph.history, expected,
        "version 6 ignores undo_labels and redo_labels"
    );
}
