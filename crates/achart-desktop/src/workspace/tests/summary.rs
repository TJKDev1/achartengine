//! Summarising a saved workspace without opening it (#734).

use std::fs;

use achart_workspace::{FORMAT_VERSION, Workspace};

use super::super::{WORKSPACE_FILE, WorkspaceError};
use super::{add_window_charts, windows};
use crate::Host;
use crate::host::tests::host;
use crate::tests::empty_folder;

#[test]
fn a_saved_workspace_summarises_its_charts_and_windows() {
    let folder = empty_folder("summary-saved");
    let mut host = host(&empty_folder("summary-saved-stores"));
    add_window_charts(&mut host);
    host.save_workspace(&folder, &windows()).unwrap();

    let summary = Host::workspace_summary(&folder).unwrap();
    let name = folder.file_name().unwrap().to_str().unwrap();
    assert_eq!(summary.name, name, "the folder's name");
    assert_eq!(
        (summary.charts, summary.windows),
        (2, 2),
        "two charts in two windows"
    );
    let written = fs::metadata(folder.join(WORKSPACE_FILE))
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(summary.saved, Some(written), "the file's last write");
}

#[test]
fn an_older_workspace_is_summarised_as_converted_and_not_rewritten() {
    let folder = empty_folder("summary-version-6");
    fs::create_dir_all(&folder).unwrap();
    let text = include_str!("../../../../achart-workspace/fixtures/version-6.json");
    let path = folder.join(WORKSPACE_FILE);
    fs::write(&path, text).unwrap();
    let converted = Workspace::from_json(text).unwrap().workspace;
    assert!(
        converted.graph.charts.len() > 1,
        "the fixture has several charts"
    );

    let summary = Host::workspace_summary(&folder).unwrap();
    assert_eq!(
        (summary.charts, summary.windows),
        (converted.graph.charts.len(), converted.windows.len()),
        "as the version 7 reader converts it"
    );
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        text,
        "nothing written back"
    );
    assert_eq!(
        fs::read_dir(&folder).unwrap().count(),
        1,
        "and nothing beside it"
    );
}

#[test]
fn a_damaged_newer_or_missing_workspace_gives_a_typed_error() {
    let folder = empty_folder("summary-errors");
    fs::create_dir_all(&folder).unwrap();
    let error = Host::workspace_summary(&folder).unwrap_err();
    assert!(
        matches!(&error, WorkspaceError::Io { path, .. } if path.ends_with(WORKSPACE_FILE)),
        "missing: {error:?}"
    );

    let path = folder.join(WORKSPACE_FILE);
    fs::write(&path, "{ not json").unwrap();
    let error = Host::workspace_summary(&folder).unwrap_err();
    assert!(
        matches!(error, WorkspaceError::Read(_)),
        "damaged: {error:?}"
    );

    let newer = FORMAT_VERSION + 1;
    let text = format!(r#"{{"version": {newer}, "future": true}}"#);
    fs::write(&path, &text).unwrap();
    let error = Host::workspace_summary(&folder).unwrap_err();
    assert!(
        matches!(error, WorkspaceError::Newer { version } if version == newer),
        "newer: {error:?}"
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), text, "left as it was");
}

#[test]
fn a_folder_path_that_ends_in_no_name_names_the_workspace_by_its_path() {
    let folder = empty_folder("summary-dotdot");
    let mut host = host(&empty_folder("summary-dotdot-stores"));
    add_window_charts(&mut host);
    host.save_workspace(&folder, &windows()).unwrap();
    fs::create_dir_all(folder.join("inner")).unwrap();
    let up = folder.join("inner").join("..");
    let summary = Host::workspace_summary(&up).unwrap();
    assert_eq!(
        summary.name,
        up.display().to_string(),
        "`inner/..` has no name"
    );
    assert_eq!(summary.charts, 2, "the workspace the path leads to");
}
