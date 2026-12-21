use std::fs;

use achart_abi::SettingsCodec;
use achart_abi::settings_schema::Preset;
use achart_host::check_saved_descriptions;

use super::{
    ALERT, Owner, SMA, Setting, Settings, Subject, TargetScope, Variant, YourDefaults, charted,
    empty_folder, period, period_of, resolves, target, walk, wasm,
};
use crate::{PresetChoice, PresetError, PresetId, UserShareFolders, read_share_file};

fn folders(name: &str) -> UserShareFolders {
    UserShareFolders::beside(&empty_folder(name).join("preferences.toml"))
}

fn two_fast_presets() -> (
    crate::Host,
    achart_core::ChartId,
    achart_core::NodeId,
    UserShareFolders,
) {
    let (mut host, chart) = charted("preset-stack");
    let folders = folders("preset-files");
    let mut schema = host.schema_of(SMA).unwrap().clone();
    schema.presets.push(Preset {
        name: "fast".into(),
        label: "Fast".into(),
        values: period(7),
    });
    host.set_schema_for_test(SMA, schema);
    let node = host
        .add_resolved(SMA, Some(Owner::Chart(chart)), YourDefaults::none())
        .unwrap();
    let own = target(TargetScope::Node(node), Variant::All);
    let btc = target(TargetScope::Node(node), Variant::Symbol("BTCUSDT".into()));
    host.set_settings_layer(&own, &period(31).with("column", "open"))
        .unwrap();
    host.set_settings_layer(&btc, &period(9)).unwrap();
    let path = host
        .save_preset(node, "fast", &folders, |field| field == "period")
        .unwrap();
    assert_eq!(path, folders.presets.join(SMA).join("fast.toml"));
    let saved = read_share_file(&path).unwrap().file;
    assert_eq!(saved.header.about.name.as_deref(), Some("fast"));
    assert!(matches!(saved.body,
        achart_workspace::share::ShareBody::Preset(p) if p.values == period(9) && p.plugin == SMA));
    let builtin = PresetId::BuiltIn("fast".into());
    let user = PresetId::User("fast".into());
    assert_eq!(
        host.presets(SMA, &folders).unwrap(),
        [
            PresetChoice {
                id: builtin,
                label: "Fast".into()
            },
            PresetChoice {
                id: user,
                label: "fast".into()
            },
        ]
    );
    (host, chart, node, folders)
}

fn check_study_export(host: &crate::Host, chart: achart_core::ChartId, node: achart_core::NodeId) {
    let study = host
        .export_study_set(
            chart,
            &[("average".into(), node)],
            None,
            achart_draw::theme::About::default(),
        )
        .unwrap();
    let achart_workspace::share::ShareBody::StudySet(set) = study.body else {
        panic!("expected a study set");
    };
    assert_eq!(set.nodes["average"].preset.as_deref(), Some("fast"));
    assert_eq!(
        set.nodes["average"].values,
        period(7).with("column", "open")
    );
}

#[test]
fn picking_a_preset_keeps_other_fields_and_variants_and_undo_restores_the_choice() {
    let (mut host, chart, node, folders) = two_fast_presets();
    let own = target(TargetScope::Node(node), Variant::All);
    let builtin = PresetId::BuiltIn("fast".into());
    let user = PresetId::User("fast".into());
    host.pick_preset(node, &builtin, &folders).unwrap();
    assert_eq!(host.followed_preset(node), Some(builtin.clone()));
    let copy = target(
        TargetScope::Preset(node, Box::new(builtin.clone())),
        Variant::All,
    );
    assert!(matches!(
        host.settings_form(Subject::Node(node), &copy, super::View::Full, None),
        Err(super::StackError::Unwritable(found)) if found == copy
    ));
    assert_eq!(period_of(&host, node), Setting::Int(9));
    assert_eq!(
        host.settings_layer(&own).unwrap(),
        Some(achart_host::LayerValues::Applied(
            Settings::new().with("column", "open")
        ))
    );
    walk(&host.undo());
    assert_eq!(host.followed_preset(node), None);
    assert_eq!(
        host.settings_layer(&own).unwrap(),
        Some(achart_host::LayerValues::Applied(
            period(31).with("column", "open")
        ))
    );
    walk(&host.redo());
    host.set_chart_symbol(chart, "ETH".into()).unwrap();
    assert_eq!(period_of(&host, node), Setting::Int(7));
    check_study_export(&host, chart, node);
    assert!(host.save_preset(node, "fast", &folders, |_| true).is_err());
    host.pick_preset(node, &user, &folders).unwrap();
    fs::remove_file(folders.presets.join(SMA).join("fast.toml")).unwrap();
    assert_eq!(host.followed_preset(node), Some(user.clone()));
    assert_eq!(period_of(&host, node), Setting::Int(9));
    assert!(resolves(&host, Subject::Node(node)));
    let saved = host.graph().save();
    assert!(check_saved_descriptions(&saved, |kind| host.schema_of(kind).ok()).is_empty());
    assert_eq!(
        saved
            .layers
            .keys()
            .filter(|key| PresetId::from_key(key, SMA, node).is_some())
            .count(),
        1
    );
    assert!(host.pick_preset(node, &user, &folders).is_err());
    walk(&host.undo());
    assert_eq!(host.followed_preset(node), Some(builtin));
    assert_eq!(period_of(&host, node), Setting::Int(7));
}

#[test]
fn picking_a_preset_keeps_a_copy_the_installed_plugin_cannot_read() {
    let (mut host, _) = charted("preset-newer");
    let folders = folders("preset-newer-files");
    let node = host.add_resolved(SMA, None, YourDefaults::none()).unwrap();
    host.save_preset(node, "fast", &folders, |field| field == "period")
        .unwrap();
    let old = PresetId::User("old".into());
    let copy = achart_core::SettingsLayer {
        scope: achart_core::LayerScope::Node(node),
        version: u32::MAX,
        values: period(3).encode().unwrap(),
    };
    host.graph_mut()
        .set_layer(old.key(SMA, node), copy.clone())
        .unwrap();
    let before = host.graph().description(node).unwrap().clone();
    assert!(matches!(
        host.pick_preset(node, &PresetId::User("fast".into()), &folders),
        Err(PresetError::Stack(super::StackError::Unwritable(_)))
    ));
    assert_eq!(host.graph().layer(&old.key(SMA, node)), Some(&copy));
    assert_eq!(host.followed_preset(node), Some(old));
    assert_eq!(host.graph().description(node), Some(&before));
}

#[test]
fn preset_errors_name_the_choice_and_explain_read_only_copies() {
    let id = PresetId::BuiltIn("fast".into());
    let scope = TargetScope::Preset(achart_core::NodeId::from_index(4), Box::new(id.clone()));
    let error = super::StackError::Unwritable(target(scope, Variant::All));
    assert_eq!(
        PresetError::Stack(error).to_string(),
        "the saved copy of built-in preset fast is read-only"
    );
    assert_eq!(
        PresetError::Unavailable(id).to_string(),
        "built-in preset fast isn't available for this plugin"
    );
    assert_eq!(
        PresetError::Empty.to_string(),
        "the preset has no shareable fields"
    );
}

#[cfg(unix)]
#[test]
fn listing_and_saving_presets_refuse_links_at_either_folder() {
    let (mut host, _) = charted("preset-folder-links");
    let node = host.add_resolved(SMA, None, YourDefaults::none()).unwrap();
    let root = empty_folder("preset-folder-links-files");
    let folders = UserShareFolders::beside(&root.join("preferences.toml"));
    let outside = root.join("elsewhere");
    fs::create_dir_all(&outside).unwrap();
    for link in [folders.presets.clone(), folders.presets.join(SMA)] {
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        assert!(matches!(
            host.presets(SMA, &folders),
            Err(PresetError::File(crate::ShareFileError::Symlink(path))) if path == link
        ));
        assert!(matches!(
            host.save_preset(node, "fast", &folders, |_| true),
            Err(PresetError::File(crate::ShareFileError::Symlink(path))) if path == link
        ));
        assert!(fs::read_dir(&outside).unwrap().next().is_none());
        fs::remove_file(link).unwrap();
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn listing_presets_reports_an_invalid_root_before_looking_up_the_plugin() {
    let (host, _) = charted("preset-invalid-root");
    let mut folders = folders("preset-invalid-root-files");
    folders.presets.push("invalid\0name");
    assert!(matches!(
        host.presets(SMA, &folders),
        Err(PresetError::File(crate::ShareFileError::Io { path, error }))
            if path == folders.presets && error.kind() == std::io::ErrorKind::InvalidInput
    ));
}

#[test]
fn listing_presets_reports_a_file_in_place_of_the_plugin_folder() {
    let (host, _) = charted("preset-directory");
    let folders = folders("preset-directory-files");
    fs::create_dir_all(&folders.presets).unwrap();
    let dir = folders.presets.join(SMA);
    fs::write(&dir, "not a folder").unwrap();
    assert!(matches!(
        host.presets(SMA, &folders),
        Err(PresetError::File(crate::ShareFileError::Io { path, .. })) if path == dir
    ));
}

#[test]
fn preset_files_exclude_local_fields_and_skip_unusable_files() {
    let (mut host, _) = charted("preset-local");
    host.load_plugin(&wasm("achart-plugin-alert"), &[]).unwrap();
    let node = host
        .add_resolved(ALERT, None, YourDefaults::none())
        .unwrap();
    let folders = folders("preset-local-files");
    assert!(host.presets(ALERT, &folders).unwrap().is_empty());
    assert!(matches!(
        host.save_preset(node, "private", &folders, |field| field == "webhook"),
        Err(PresetError::Empty)
    ));
    assert!(
        host.save_preset(node, "../escape", &folders, |_| true)
            .is_err()
    );
    let path = host
        .save_preset(node, "public", &folders, |_| true)
        .unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert!(!text.contains("webhook"));
    assert!(text.contains("[needs.\"achart.alert\"]"));
    let dir = folders.presets.join(ALERT);
    fs::write(dir.join("broken.toml"), "garbage").unwrap();
    fs::write(dir.join("wrong.toml"), text.replace(ALERT, SMA)).unwrap();
    fs::write(
        dir.join("big.toml"),
        vec![0; achart_workspace::share::MAX_SHARE_BYTES + 1],
    )
    .unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&path, dir.join("link.toml")).unwrap();
    assert_eq!(
        host.presets(ALERT, &folders).unwrap(),
        [PresetChoice {
            id: PresetId::User("public".into()),
            label: "public".into()
        }]
    );
}

#[test]
fn refreshing_a_preset_keeps_overrides_and_undo_restores_every_copy() {
    let (mut host, _) = charted("preset-refresh");
    let folders = folders("preset-refresh-files");
    let first = host.add_resolved(SMA, None, YourDefaults::none()).unwrap();
    let second = host.add_resolved(SMA, None, YourDefaults::none()).unwrap();
    let independent = host.add_resolved(SMA, None, YourDefaults::none()).unwrap();
    let path = host
        .save_preset(first, "fast", &folders, |field| field == "period")
        .unwrap();
    let id = PresetId::User("fast".into());
    for node in [first, second] {
        host.pick_preset(node, &id, &folders).unwrap();
    }
    let own = target(TargetScope::Node(first), Variant::All);
    host.set_settings_layer(&own, &period(34)).unwrap();
    assert!(host.outdated_preset_copies(&folders).is_empty());
    let file = host.export_preset(SMA, &period(4), achart_draw::theme::About::default());
    fs::write(&path, file.to_toml()).unwrap();
    assert_eq!(host.outdated_preset_copies(&folders), [first, second]);
    assert_eq!(period_of(&host, second), Setting::Int(20));
    host.update_preset_copies(SMA, &id, &folders).unwrap();
    assert!(host.outdated_preset_copies(&folders).is_empty());
    assert_eq!(period_of(&host, first), Setting::Int(34));
    assert_eq!(period_of(&host, second), Setting::Int(4));
    assert_eq!(host.followed_preset(independent), None);
    assert_eq!(period_of(&host, independent), Setting::Int(20));
    walk(&host.undo());
    assert_eq!(host.outdated_preset_copies(&folders), [first, second]);
    assert_eq!(period_of(&host, second), Setting::Int(20));
}

#[test]
fn picking_reads_user_values_again_and_a_failed_build_leaves_the_old_copy() {
    let (mut host, _) = charted("preset-refused");
    host.load_plugin(&wasm("achart-plugin-alert"), &[]).unwrap();
    let node = host
        .add_resolved(ALERT, None, YourDefaults::none())
        .unwrap();
    let folders = folders("preset-refused-files");
    let path = host
        .save_preset(node, "notice", &folders, |_| true)
        .unwrap();
    let id = PresetId::User("notice".into());
    let write = |text: &str, version: u32| {
        fs::write(
            &path,
            format!(
                r#"about.kind = "preset"
[needs."achart.alert"]
version = "*"
settings = {version}
[settings."achart.alert"]
text = "{text}"
webhook = "https://example.invalid"
"#
            ),
        )
        .unwrap();
    };
    write("Hello", 1);
    host.pick_preset(node, &id, &folders).unwrap();
    let resolved = host.resolve_settings(Subject::Node(node)).unwrap();
    assert_eq!(resolved.settings.str("text"), Ok("Hello"));
    assert_ne!(
        resolved.settings.str("webhook"),
        Ok("https://example.invalid")
    );
    let before = host.graph().save();
    write("Newer", u32::MAX);
    assert!(matches!(
        host.pick_preset(node, &id, &folders),
        Err(PresetError::Unavailable(_))
    ));
    write("{", 1);
    assert!(matches!(
        host.pick_preset(node, &id, &folders),
        Err(PresetError::Stack(crate::StackError::Build { .. }))
    ));
    assert_eq!(host.graph().save().layers, before.layers);
    assert_eq!(host.graph().save().nodes, before.nodes);
    walk(&host.undo());
    assert_eq!(host.followed_preset(node), None);
}
