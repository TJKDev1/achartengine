use std::fs;
use std::path::Path;

use achart_abi::manifest::{self, Role, StaticManifest, StaticPermission};
use achart_abi::settings_schema;
use achart_chart::testing::{AXIS, PANE};
use achart_core::{
    ChartState, Connection, NodeId, Placement, Series, SeriesId, Timestamp, WindowId,
};
use achart_draw::theme::{Mode, Theme};
use achart_host::manifest::Permission;
use achart_host::with_section;

use super::{ReloadRefused, Reloaded};
use crate::host::loading::tests::{broken_code, finish_after_wakes, rings, wait_for_modules};
use crate::host::tests::test_broker::add_viewer;
use crate::host::tests::{add, host, i64s, wake_and_step, wasm};
use crate::install::fixtures::encoded;
use crate::tests::empty_folder;
use crate::{Approval, DesktopError, Host, PluginLoaded, Regranted};

const COUNTER: &str = "test.counter";

/// The counter's next build, which counts in tens.
fn next_build() -> Vec<u8> {
    wasm("achart-test-plugin-counter-next")
}

/// The user's approval of the counter's storage.
fn storage() -> Approval {
    Approval {
        asked: vec![Permission::Storage],
        approved: vec![Permission::Storage],
    }
}

/// A host running a counter node that has counted its first update.
fn counting(folder: &Path) -> (Host, NodeId) {
    let mut host = host(folder);
    let node = add(&mut host, "achart-test-plugin-counter");
    // The stored count arrives as a result, which wakes the node.
    host.step(Timestamp(1)).unwrap();
    assert_eq!(
        i64s(&host, node, "count"),
        [1],
        "the counter counts in ones"
    );
    (host, node)
}

/// Begins a reload of the counter from `wasm` and finishes it as the event loop does.
fn reload(host: &mut Host, wasm: Vec<u8>) -> PluginLoaded {
    let rings = rings(host);
    host.begin_reload(COUNTER, wasm, &storage()).unwrap();
    let mut finished = finish_after_wakes(host, &rings, 1);
    assert_eq!(finished.len(), 1, "{finished:?}");
    finished.remove(0)
}

/// The next build with `manifest` in place of its own.
fn with_manifest(manifest: &[u8]) -> Vec<u8> {
    with_section(&next_build(), manifest::SECTION, manifest).unwrap()
}

const WIDER: StaticManifest = StaticManifest {
    id: COUNTER,
    version: "0.0.0",
    roles: &[Role::Compute],
    permissions: &[
        StaticPermission::Storage,
        StaticPermission::Net(&["prices.example.com"]),
    ],
    ..StaticManifest::BLANK
};

/// A settings schema at settings version 2 with no fields, as MessagePack: `[2, [], [], []]`.
/// The counter has none, which is version 1.
const SCHEMA_VERSION_2: &[u8] = &[0x94, 2, 0x90, 0x90, 0x90];

/// The counter's manifest with the sink role.
const SINK: StaticManifest = StaticManifest {
    roles: &[Role::Sink],
    permissions: &[StaticPermission::Storage],
    ..WIDER
};

#[test]
fn a_reload_runs_the_nodes_on_the_new_module_in_one_undo_step() {
    let folder = empty_folder("reload-swap");
    let (mut host, node) = counting(&folder);

    let loaded = reload(&mut host, next_build());

    let reloaded = Reloaded {
        restarted: Regranted {
            restarted: vec![node],
            ..Regranted::default()
        },
        shell: false,
        ..Reloaded::default()
    };
    assert_eq!(loaded.plugin, COUNTER);
    assert_eq!(loaded.result.unwrap(), Some(reloaded));
    assert_eq!(host.graph().undo_label(), Some("Reload test.counter"));
    wake_and_step(&mut host, node, 2);
    assert_eq!(
        i64s(&host, node, "count"),
        [10],
        "the new module counts in tens"
    );

    let _walked = host.undo().unwrap();
    wake_and_step(&mut host, node, 3);
    assert_eq!(
        i64s(&host, node, "count"),
        [10],
        "the undo built the node again, on the module loaded now"
    );
    let _walked = host.redo().unwrap();
    wake_and_step(&mut host, node, 4);
    assert_eq!(i64s(&host, node, "count"), [10], "so did the redo");
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn a_module_that_does_not_compile_leaves_the_old_one_running() {
    let folder = empty_folder("reload-broken");
    let (mut host, node) = counting(&folder);
    let label = host.graph().undo_label().map(str::to_owned);

    let loaded = reload(&mut host, broken_code(&next_build()));

    assert!(
        matches!(loaded.result, Err(DesktopError::Plugin(_))),
        "{:?}",
        loaded.result
    );
    assert!(!host.is_compiling(COUNTER));
    assert_eq!(
        host.graph().undo_label().map(str::to_owned),
        label,
        "no undo step"
    );
    wake_and_step(&mut host, node, 2);
    assert_eq!(
        i64s(&host, node, "count"),
        [2],
        "the old module still counts"
    );
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn a_module_that_asks_for_more_needs_the_users_approval() {
    let folder = empty_folder("reload-wider");
    let (mut host, node) = counting(&folder);
    let wider = with_manifest(&encoded!(WIDER));
    let net = Permission::Net(vec!["prices.example.com".into()]);

    let refused = host.begin_reload(COUNTER, wider.clone(), &storage());

    assert!(
        matches!(
            &refused,
            Err(DesktopError::Reload(ReloadRefused::NewlyAsked(asked))) if *asked == [net.clone()]
        ),
        "{refused:?}"
    );
    assert!(!host.is_compiling(COUNTER), "nothing compiles");
    // The user decides on the host and declines it.
    let declined = Approval {
        asked: vec![Permission::Storage, net],
        approved: vec![Permission::Storage],
    };
    let rings = rings(&host);
    host.begin_reload(COUNTER, wider, &declined).unwrap();
    let finished = finish_after_wakes(&mut host, &rings, 1);
    assert!(finished[0].result.is_ok(), "{finished:?}");
    assert_eq!(
        host.grants(COUNTER).unwrap().permissions(),
        [Permission::Storage],
        "the grants are what the user approved"
    );
    wake_and_step(&mut host, node, 2);
    assert_eq!(i64s(&host, node, "count"), [10]);
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn a_version_change_requires_a_compatible_node_plugin() {
    let folder = empty_folder("reload-refused");
    let (mut host, node) = counting(&folder);
    let version_two = with_section(
        &with_manifest(&encoded!(COUNTER_AND_SERIES)),
        settings_schema::SECTION,
        SCHEMA_VERSION_2,
    )
    .unwrap();
    let cases = [
        (
            "another plugin",
            wasm("achart-test-plugin-logger"),
            ReloadRefused::OtherPlugin("test.logger".into()),
        ),
        (
            "another role",
            with_manifest(&encoded!(SINK)),
            ReloadRefused::OtherRole {
                loaded: Role::Compute,
                new: Role::Sink,
            },
        ),
        (
            "an upgrade that also changes a series",
            version_two,
            ReloadRefused::SettingsVersion { loaded: 1, new: 2 },
        ),
    ];
    for (case, wasm, expected) in cases {
        let refused = host.begin_reload(COUNTER, wasm, &storage());
        assert!(
            matches!(&refused, Err(DesktopError::Reload(why)) if *why == expected),
            "{case}: {refused:?}"
        );
        assert!(!host.is_compiling(COUNTER), "{case}: nothing compiles");
    }
    let unknown = host.begin_reload("test.nope", next_build(), &storage());
    assert!(
        matches!(&unknown, Err(DesktopError::UnknownPlugin(id)) if id == "test.nope"),
        "{unknown:?}"
    );
    wake_and_step(&mut host, node, 2);
    assert_eq!(i64s(&host, node, "count"), [2], "the old module runs on");
    let upgrade = with_section(&next_build(), settings_schema::SECTION, SCHEMA_VERSION_2).unwrap();
    let report = reload(&mut host, upgrade).result.unwrap().unwrap();
    assert_eq!(report.restarted.restarted, [node]);
    assert_eq!(report.migrated_layers.len(), 1);
    let change = &report.migrated_layers[0];
    assert_eq!(change.target.scope, crate::TargetScope::Node(node));
    assert_eq!((change.from, change.to), (1, 2));
    assert_eq!(host.graph().description(node).unwrap().settings_version, 2);
    assert_ne!(host.graph().undo_label(), Some("Reload test.counter"));
    wake_and_step(&mut host, node, 3);
    assert_eq!(i64s(&host, node, "count"), [10]);
    let _cleanup = fs::remove_dir_all(&folder);
}

/// The counter's manifest with the series role as well.
const COUNTER_AND_SERIES: StaticManifest = StaticManifest {
    roles: &[Role::Compute, Role::Series],
    permissions: &[StaticPermission::Storage],
    ..WIDER
};

/// The counter's own manifest, with no series role.
const COUNTER_ONLY: StaticManifest = StaticManifest {
    roles: &[Role::Compute],
    ..COUNTER_AND_SERIES
};

/// Adds a series of the counter's series kind, bound to `node`'s output, on a new chart, and
/// returns its id.
fn add_series_of(host: &mut Host, node: NodeId) -> SeriesId {
    let graph = host.graph_mut();
    assert!(graph.add_window(WindowId(1)));
    let chart = graph
        .add_chart(ChartState {
            symbol: String::new(),
            timeframe: String::new(),
            window: WindowId(1),
        })
        .unwrap();
    graph
        .add_series(Series {
            kind: COUNTER.into(),
            settings_version: None,
            settings: Vec::new(),
            inputs: vec![node.output(0)],
            owner: None,
            placements: vec![Placement {
                chart,
                pane: PANE,
                axis: AXIS,
            }],
        })
        .unwrap()
}

#[test]
fn a_plugin_with_node_and_series_roles_reloads_both() {
    let folder = empty_folder("reload-node-and-series");
    let mut host = host(&folder);
    let both = with_section(
        &wasm("achart-test-plugin-counter"),
        manifest::SECTION,
        &encoded!(COUNTER_AND_SERIES),
    )
    .unwrap();
    host.load_plugin(&both, &[Permission::Storage]).unwrap();
    host.load_series_plugin(&both).unwrap();
    let node = host
        .add_node(
            COUNTER,
            crate::host::tests::no_settings(),
            crate::YourDefaults::none(),
        )
        .unwrap();
    let series = add_series_of(&mut host, node);

    let next = with_manifest(&encoded!(COUNTER_AND_SERIES));
    let node_only = with_manifest(&encoded!(COUNTER_ONLY));
    let refused = host.begin_reload(COUNTER, node_only, &storage());
    let no_series = ReloadRefused::OtherRole {
        loaded: Role::Series,
        new: Role::Compute,
    };
    assert!(
        matches!(&refused, Err(DesktopError::Reload(why)) if *why == no_series),
        "a build without the series role: {refused:?}"
    );
    let loaded = reload(&mut host, next);

    let reloaded = Reloaded {
        restarted: Regranted {
            restarted: vec![node],
            ..Regranted::default()
        },
        shell: false,
        series: vec![series],
        ..Reloaded::default()
    };
    assert_eq!(loaded.result.unwrap(), Some(reloaded));
    assert_eq!(host.graph().undo_label(), Some("Reload test.counter"));
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn a_second_reload_while_one_compiles_is_busy() {
    let folder = empty_folder("reload-busy");
    let (mut host, _node) = counting(&folder);
    host.begin_reload(COUNTER, next_build(), &storage())
        .unwrap();

    let again = host.begin_reload(COUNTER, next_build(), &storage());
    let load = host.begin_load(next_build(), vec![Permission::Storage]);

    assert!(
        matches!(&again, Err(DesktopError::Compiling(id)) if id == COUNTER),
        "{again:?}"
    );
    assert!(
        matches!(&load, Err(DesktopError::AlreadyLoaded(id)) if id == COUNTER),
        "{load:?}"
    );
    wait_for_modules(&host, 1);
    assert_eq!(host.finish_loads().len(), 1, "only the first reload ran");
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn unloading_a_plugin_whose_reload_compiles_unloads_it() {
    let folder = empty_folder("reload-unload");
    let (mut host, node) = counting(&folder);
    host.begin_reload(COUNTER, next_build(), &storage())
        .unwrap();

    let unloaded = host.unload_plugin(COUNTER).unwrap();

    assert_eq!(unloaded.nodes, [node]);
    assert!(host.manifest(COUNTER).is_none(), "it is unloaded");
    assert!(!host.is_compiling(COUNTER), "the reload is cancelled");
    wait_for_modules(&host, 1);
    assert!(host.finish_loads().is_empty(), "the module was dropped");
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn a_reload_of_the_running_shell_starts_it_again_on_the_new_module() {
    let folder = empty_folder("reload-shell");
    let (mut host, id) = running_shell(&folder);
    let shell = wasm("achart-test-plugin-shell");
    let before = host.running_shell();

    let rings = rings(&host);
    host.begin_reload(&id, shell, &Approval::default()).unwrap();
    let finished = finish_after_wakes(&mut host, &rings, 1);

    let reloaded = Reloaded {
        shell: true,
        ..Reloaded::default()
    };
    assert_eq!(finished[0].result.as_ref().unwrap(), &Some(reloaded));
    let after = host.running_shell();
    assert!(after.is_some(), "the shell runs");
    assert_ne!(after, before, "a new instance");
    let _cleanup = fs::remove_dir_all(&folder);
}

/// A module that reads as the test shell but isn't one: the panel plugin under the shell's
/// manifest.
const NOT_A_SHELL: StaticManifest = StaticManifest {
    id: "test.shell",
    version: "0.0.0",
    roles: &[Role::Shell],
    permissions: &[],
    ..StaticManifest::BLANK
};

/// A host running the test shell, and the shell's id.
fn running_shell(folder: &Path) -> (Host, String) {
    let mut host = host(folder);
    let id = host
        .load_plugin(&wasm("achart-test-plugin-shell"), &[])
        .unwrap();
    host.start_shell(&id, None, &Theme::new(Mode::Dark), None)
        .unwrap();
    (host, id)
}

#[test]
fn a_shell_whose_new_module_does_not_start_keeps_running_the_old_one() {
    let folder = empty_folder("reload-shell-fails");
    let (mut host, id) = running_shell(&folder);
    let before = host.running_shell();
    let broken = with_section(
        &wasm("achart-test-plugin-panel"),
        manifest::SECTION,
        &encoded!(NOT_A_SHELL),
    )
    .unwrap();

    let rings = rings(&host);
    host.begin_reload(&id, broken, &Approval::default())
        .unwrap();
    let finished = finish_after_wakes(&mut host, &rings, 1);

    let reloaded = finished[0].result.as_ref().unwrap().as_ref().unwrap();
    assert!(!reloaded.shell, "the new instance didn't start");
    assert_eq!(host.running_shell(), before, "the old instance runs on");
    assert_eq!(host.logs().stopped(&id), None);
    let lines = host.logs().plugin_lines(&id);
    let line = &lines.last().unwrap().message;
    assert!(line.starts_with("The new build stopped: "), "{line}");
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn a_refused_unload_leaves_the_reload_compiling() {
    let folder = empty_folder("reload-unload-refused");
    let (mut host, id) = running_shell(&folder);
    host.begin_reload(&id, wasm("achart-test-plugin-shell"), &Approval::default())
        .unwrap();

    let refused = host.unload_plugin(&id);

    assert!(
        matches!(&refused, Err(crate::UnloadError::RunningShell(shell)) if *shell == id),
        "{refused:?}"
    );
    assert!(host.is_compiling(&id), "the reload still compiles");
    wait_for_modules(&host, 1);
    assert_eq!(host.finish_loads().len(), 1, "and finishes");
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn a_failed_shell_is_replaced_even_by_one_that_fails() {
    let folder = empty_folder("reload-shell-failed");
    let mut host = host(&folder);
    let id = host
        .load_plugin(&wasm("achart-test-plugin-shell"), &[])
        .unwrap();
    // Start refuses a state of 3 bytes, so the shell fails.
    host.start_shell(&id, Some(vec![0; 3]), &Theme::new(Mode::Dark), None)
        .unwrap();
    let failure = |host: &Host| format!("{:?}", host.shell_failure());
    let before = failure(&host);
    let broken = with_section(
        &wasm("achart-test-plugin-panel"),
        manifest::SECTION,
        &encoded!(NOT_A_SHELL),
    )
    .unwrap();

    let rings = rings(&host);
    host.begin_reload(&id, broken, &Approval::default())
        .unwrap();
    let finished = finish_after_wakes(&mut host, &rings, 1);

    assert!(finished[0].result.is_ok(), "{finished:?}");
    assert!(host.shell_failure().is_some(), "the new one failed too");
    assert_ne!(failure(&host), before, "it took the failed one's place");
    assert!(host.logs().stopped(&id).is_some(), "it is the shell now");
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn each_refusal_says_why() {
    let cases = [
        (
            ReloadRefused::OtherPlugin("test.logger".into()),
            "the new module is the plugin `test.logger`",
        ),
        (
            ReloadRefused::OtherRole {
                loaded: Role::Compute,
                new: Role::Sink,
            },
            "the new module's role is Sink and the loaded plugin's is Compute",
        ),
        (
            ReloadRefused::SettingsVersion { loaded: 1, new: 2 },
            "the new module's settings version is 2 and the loaded plugin's is 1; restart the \
             app to load it",
        ),
        (
            ReloadRefused::NewlyAsked(vec![Permission::Storage]),
            "the new module asks for 1 permissions the user hasn't decided on",
        ),
    ];
    for (refused, message) in cases {
        assert_eq!(refused.to_string(), message, "{refused:?}");
    }
}

fn counter_v2() -> Vec<u8> {
    with_section(&next_build(), settings_schema::SECTION, SCHEMA_VERSION_2).unwrap()
}

#[test]
fn an_upgrade_rechecks_series_added_during_compilation() {
    let folder = empty_folder("reload-series-during-compile");
    let (mut host, node) = counting(&folder);
    let rings = rings(&host);
    host.begin_reload(COUNTER, counter_v2(), &storage())
        .unwrap();
    let series = add_series_of(&mut host, node);
    let finished = finish_after_wakes(&mut host, &rings, 1);
    assert!(
        matches!(
            finished.as_slice(),
            [PluginLoaded {
                result: Err(DesktopError::Reload(ReloadRefused::SettingsVersion {
                    loaded: 1,
                    new: 2
                })),
                ..
            }]
        ),
        "{finished:?}"
    );
    assert!(host.graph().series(series).is_some());
    wake_and_step(&mut host, node, 2);
    assert_eq!(i64s(&host, node, "count"), [2]);

    let mut unrelated = host.graph().series(series).unwrap().clone();
    unrelated.kind = "another.series".into();
    host.graph_mut()
        .set_series(series, unrelated.clone())
        .unwrap();
    let report = reload(&mut host, counter_v2()).result.unwrap().unwrap();
    assert_eq!(report.restarted.restarted, [node]);
    assert_eq!(host.graph().series(series), Some(&unrelated));
    assert!(matches!(
        host.begin_reload(COUNTER, next_build(), &storage()),
        Err(DesktopError::Reload(ReloadRefused::SettingsVersion {
            loaded: 2,
            new: 1
        }))
    ));
    let _cleanup = fs::remove_dir_all(folder);
}

#[test]
fn a_failed_upgrade_keeps_the_live_node_and_can_still_build_the_old_plugin() {
    let folder = empty_folder("reload-upgrade-rollback");
    let (mut host, node) = counting(&folder);
    let before = host.graph().description(node).unwrap().clone();
    // This module compiles and declares the expected role, but has no node exports.
    let empty = with_section(
        b"\0asm\x01\0\0\0",
        manifest::SECTION,
        &encoded!(COUNTER_ONLY),
    )
    .unwrap();
    let candidate = with_section(&empty, settings_schema::SECTION, SCHEMA_VERSION_2).unwrap();
    let result = reload(&mut host, candidate).result;
    assert!(
        matches!(&result, Err(DesktopError::Migration(_))),
        "{result:?}"
    );
    assert_eq!(host.graph().description(node), Some(&before));
    assert_eq!(host.logs().stopped(COUNTER), None, "the old build runs on");
    wake_and_step(&mut host, node, 2);
    assert_eq!(i64s(&host, node, "count"), [2]);
    let extra = host
        .add_node(
            COUNTER,
            crate::host::tests::no_settings(),
            crate::YourDefaults::none(),
        )
        .unwrap();
    assert_eq!(host.graph().description(extra).unwrap().settings_version, 1);
    let _cleanup = fs::remove_dir_all(folder);
}

#[test]
fn a_version_upgrade_activates_only_the_reserved_nodes_it_can_build() {
    let folder = empty_folder("reload-upgrade-reserved");
    let ws = folder.join("workspace");
    let mut writer = host(&folder.join("writer"));
    writer
        .load_plugin(&counter_v2(), &[Permission::Storage])
        .unwrap();
    let reserved = writer
        .add_node(
            COUNTER,
            crate::host::tests::no_settings(),
            crate::YourDefaults::none(),
        )
        .unwrap();
    let other = add(&mut writer, "achart-test-plugin-random-walk");
    let sma = add(&mut writer, "achart-plugin-sma");
    writer
        .graph_mut()
        .connect(other.output(0), sma.input(0))
        .unwrap();
    writer.save_workspace(&ws, &[]).unwrap();
    let mut reader = host(&folder.join("reader"));
    reader
        .load_plugin(&wasm("achart-test-plugin-counter"), &[Permission::Storage])
        .unwrap();
    let _opened = reader.open_workspace(&ws).unwrap();
    assert_eq!(reader.unbuilt_nodes().len(), 3);
    let pending = reader.unconnected().to_vec();
    assert_eq!(pending.len(), 1);
    let report = reload(&mut reader, counter_v2()).result.unwrap().unwrap();
    assert_eq!(report.activated, [reserved]);
    assert!(report.restarted.restarted.is_empty());
    assert!(reader.node_link(reserved).is_some());
    assert_eq!(
        reader
            .graph()
            .description(reserved)
            .unwrap()
            .settings_version,
        2
    );
    assert_eq!(
        reader
            .unbuilt_nodes()
            .iter()
            .map(|n| n.node.id)
            .collect::<Vec<_>>(),
        [other, sma]
    );
    assert_eq!(reader.unconnected(), pending);
    let _cleanup = fs::remove_dir_all(folder);
}

#[test]
fn a_version_upgrade_keeps_what_a_panel_shows() {
    let folder = empty_folder("reload-upgrade-viewed");
    let mut host = host(&folder);
    let node = add(&mut host, "achart-test-plugin-counter");
    let graph = host.graph_mut();
    let panel = add_viewer(graph, &[node.output(0)]);
    let view = Connection::view(node.output(0), panel.input(0));
    graph.connect_view(view.from, view.to).unwrap();
    let report = reload(&mut host, counter_v2()).result.unwrap().unwrap();
    assert_eq!(report.restarted.restarted, [node]);
    assert_eq!(host.graph().connections(panel), [view]);
    let _cleanup = fs::remove_dir_all(folder);
}

#[test]
fn an_open_catalog_blocks_a_version_upgrade_until_closed() {
    let folder = empty_folder("reload-catalog-upgrade");
    let mut host = host(&folder);
    let bytes = wasm("achart-test-plugin-catalog");
    let asked = achart_host::read_manifest(&bytes).unwrap().permissions;
    let id = host.load_plugin(&bytes, &asked).unwrap();
    let approval = Approval {
        approved: asked.clone(),
        asked,
    };
    host.open_catalog(&id, crate::YourDefaults::none()).unwrap();
    let upgrade = with_section(&bytes, settings_schema::SECTION, SCHEMA_VERSION_2).unwrap();
    assert!(matches!(
        host.begin_reload(&id, upgrade.clone(), &approval),
        Err(DesktopError::Reload(ReloadRefused::OpenInstances))
    ));
    assert!(host.close_catalog(&id));
    let rings = rings(&host);
    host.begin_reload(&id, upgrade, &approval).unwrap();
    let finished = finish_after_wakes(&mut host, &rings, 1);
    assert!(finished[0].result.is_ok(), "{finished:?}");
    let _cleanup = fs::remove_dir_all(folder);
}
