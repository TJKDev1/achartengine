use std::fs;

use achart_abi::{Settings, SettingsCodec};
use achart_core::{LayerScope, NodeId, SettingsLayer};
use achart_workspace::Workspace;

use super::{PLUGINS, WORKSPACE_FILE, empty_folder, reopening_host};
use crate::Subject;

#[test]
fn legacy_layers_load_with_the_graph_and_follow_saved_steps() {
    let folder = empty_folder("legacy-layers");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(WORKSPACE_FILE);
    let text = r#"{"version":5,"seed":0,"windows":[],"connections":[],"drawings":[],
        "nodes":[{"id":0,"kind":"achart.sma","settings":{"column":"close","period":3}},
                 {"id":1,"kind":"achart.sma","settings":{"column":"close","period":20}}],
        "history":{"undo":[[{"edit":"remove","node":0}]],
                   "redo":[[{"edit":"replace","id":0,"kind":"achart.sma",
                             "settings":{"column":"close","period":7}}]]}}"#;
    fs::write(&path, text).unwrap();
    let mut host = reopening_host(&folder, &[PLUGINS[1]]);
    let opened = host.open_workspace(&folder).unwrap();
    let node = NodeId::from_index(0);
    assert_eq!(opened.seeded_layers, [node]);
    assert!(opened.settings_changed());
    assert_eq!(opened.history_dropped, None);
    assert_eq!(fs::read_to_string(&path).unwrap(), text);
    let layer = SettingsLayer {
        scope: LayerScope::Node(node),
        version: 1,
        values: Settings::new().with("period", 3_i64).encode().unwrap(),
    };
    let saved = host.graph().save();
    assert_eq!(saved.layers.values().collect::<Vec<_>>(), [&layer]);
    assert_eq!(saved.history.undo.len(), 1);
    assert_eq!(saved.history.redo.len(), 1);
    assert!(host.graph_mut().begin_repair().is_ok());
    host.graph_mut().end_repair();
    assert!(host.undo().unwrap().is_step());
    assert!(!host.graph().can_undo());
    assert!(host.redo().unwrap().is_step());
    assert_eq!(host.graph().save().layers, saved.layers);
    assert!(host.redo().unwrap().is_step());
    assert_eq!(host.graph().layers().count(), 0);
    let resolved = host.resolve_settings(Subject::Node(node)).unwrap();
    assert_eq!(resolved.settings.int("period").unwrap(), 7);
    assert!(host.undo().unwrap().is_step());
    host.save_workspace(&folder, &[]).unwrap();
    assert!(
        host.open_workspace(&folder)
            .unwrap()
            .seeded_layers
            .is_empty()
    );
    assert_eq!(host.graph().save().layers, saved.layers);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn legacy_descriptions_keep_unknown_fields_and_opaque_bytes() {
    let folder = empty_folder("legacy-opaque");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(WORKSPACE_FILE);
    let text = r#"{"version":1,"seed":0,"connections":[],"drawings":[],
        "nodes":[{"id":0,"kind":"achart.sma","settings":{"column":"close","period":20,"extra":42}},
                 {"id":1,"kind":"missing","settings":{"unknown":true}},
                 {"id":2,"kind":"achart.sma","settings_msgpack":"ff"}]}"#;
    fs::write(&path, text).unwrap();
    let mut host = reopening_host(&folder, &[PLUGINS[1]]);
    let opened = host.open_workspace(&folder).unwrap();
    assert_eq!(opened.seeded_layers, [NodeId::from_index(0)]);
    host.save_workspace(&folder, &[]).unwrap();
    let saved = Workspace::from_json(&fs::read_to_string(path).unwrap())
        .unwrap()
        .workspace
        .graph;
    assert_eq!(
        saved.nodes,
        Workspace::from_json(text).unwrap().workspace.graph.nodes
    );
    let extra = Settings::new().with("extra", 42_i64).encode().unwrap();
    assert_eq!(saved.layers.values().next().unwrap().values, extra);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn modern_files_can_have_no_layers() {
    let folder = empty_folder("modern-no-layers");
    fs::create_dir_all(&folder).unwrap();
    let mut host = reopening_host(&folder, &[PLUGINS[1]]);
    for version in [6, 7] {
        let text = format!(
            r#"{{"version":{version},"seed":0,"connections":[],"drawings":[],
            "windows":[],"charts":[],"series":[],"layers":[],"layouts":[],
            "nodes":[{{"id":0,"kind":"achart.sma","settings_version":1,
                      "settings":{{"column":"close","period":3}}}}],
            "history":{{"undo":[],"redo":[]}}}}"#
        );
        fs::write(folder.join(WORKSPACE_FILE), text).unwrap();
        let opened = host.open_workspace(&folder).unwrap();
        assert!(opened.seeded_layers.is_empty(), "version {version}");
        assert_eq!(host.graph().layers().count(), 0, "version {version}");
    }
    fs::remove_dir_all(folder).unwrap();
}
