use achart_abi::commands::Invocation;
use achart_abi::{Setting, Settings};
use achart_core::{HostEdit, NodeId, UndoError};
use achart_host::InvokedBy;

use super::{TAG, ToggleEdit};
use crate::windows::edit::netstring;

fn edit(arguments: Option<Settings>) -> ToggleEdit {
    ToggleEdit {
        plugin: "test.switch".into(),
        invocation: Invocation {
            command: "labels".into(),
            point: None,
            arguments,
        },
        nodes: vec![NodeId::from_index(3), NodeId::from_index(12)],
    }
}

#[test]
fn a_toggle_edit_round_trips_with_and_without_arguments() {
    for arguments in [
        None,
        Some(Settings::new()),
        Some(Settings::new().with("size", Setting::Int(2))),
    ] {
        let edit = edit(arguments);
        assert_eq!(
            ToggleEdit::decode(&edit.encode().unwrap()),
            Some(edit.clone()),
            "{edit:?}"
        );
    }
}

#[test]
fn a_toggle_edit_is_netstrings_after_its_tag() {
    assert_eq!(
        edit(None).encode().unwrap(),
        b"23:achart-desktop.toggle.1,11:test.switch,6:labels,0:,1:3,2:12,",
        "tag, plugin, command, no arguments, nodes"
    );
}

#[test]
fn other_bytes_arent_a_toggle_edit() {
    let mut other_tag = Vec::new();
    netstring(&mut other_tag, b"achart-desktop.layouts.1");
    let mut truncated = Vec::new();
    netstring(&mut truncated, TAG);
    netstring(&mut truncated, b"test.switch");
    let mut bad_node = edit(None).encode().unwrap();
    netstring(&mut bad_node, b"x");
    let mut bad_arguments = Vec::new();
    for part in [TAG, b"test.switch", b"labels", &[0xc1]] {
        netstring(&mut bad_arguments, part);
    }
    for (bytes, case) in [
        (b"mark".to_vec(), "an app's own edit"),
        (other_tag, "the windows' edit"),
        (truncated, "no command"),
        (bad_node, "a node that isn't a number"),
        (bad_arguments, "arguments that don't decode"),
    ] {
        assert_eq!(ToggleEdit::decode(&bytes), None, "{case}");
    }
}

#[test]
fn a_walk_that_diverged_keeps_its_other_app_edits_and_drops_the_toggles() {
    let folder = crate::tests::empty_folder("toggle-diverged");
    let host = crate::host::tests::host(&folder);
    let removed = HostEdit::Remove {
        node: NodeId::from_index(0),
    };
    let toggle = edit(None).encode().unwrap();
    let diverged = UndoError::Diverged {
        edit: removed.clone(),
        app_edits: vec![b"mark".to_vec(), toggle, b"unmark".to_vec()],
    };
    assert_eq!(
        host.rerun_failed_walk_toggles(diverged, InvokedBy::App),
        UndoError::Diverged {
            edit: removed.clone(),
            app_edits: vec![b"mark".to_vec(), b"unmark".to_vec()],
        },
        "the app's own edits stay, in order"
    );
    let unchanged = UndoError::OtherPorts { edit: removed };
    assert_eq!(
        host.rerun_failed_walk_toggles(unchanged.clone(), InvokedBy::App),
        unchanged,
        "a walk that changed nothing made no app edits"
    );
    let _cleanup = std::fs::remove_dir_all(&folder);
}
