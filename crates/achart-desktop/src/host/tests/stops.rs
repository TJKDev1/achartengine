//! Why a plugin counts as stopped, for each way the host runs one (#983).

use achart_abi::manifest::{self, Role, StaticManifest};
use achart_abi::{Response, Settings, SettingsCodec as _};
use achart_chart::testing::{AXIS, PANE, rows};
use achart_core::{
    ChartId, ChartState, NodeDescription, Placement, Series, SeriesId, Timestamp, WindowId,
};
use achart_draw::Command;
use achart_draw::theme::{Mode, Theme};
use achart_host::tools::{Look, Tool as _};
use achart_host::{LogAuthor, StopReason, StopSlot, Trial, with_section};
use achart_view::{Frame, LinearScale, Span, TimeScale, XScale, YScale, ZoneOffsets};

use super::{Host, YourDefaults, empty_folder, host, no_settings};
use crate::host::loading::tests::{finish_after_wakes, rings};
use crate::install::fixtures::encoded;
use crate::{Approval, BundledRow, BundledState, ConfirmLevel, LogicalSize, PluginManager};

const PLUGIN: &str = "test.traps";

const COMPUTE: StaticManifest = StaticManifest {
    id: PLUGIN,
    version: "0.1.0",
    roles: &[Role::Compute],
    permissions: &[],
    ..StaticManifest::BLANK
};

/// When a hand-made plugin traps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Traps {
    /// In its start function, before any call.
    InStart,
    /// In a call whose request is longer than this many bytes, which the settings make up. Any
    /// other call answers that the plugin has no ports.
    Past(u8),
}

/// The plugin of `manifest` as a module of this form, with `ANSWER` at 1024:
///
/// ```wat
/// (memory (export "memory") 1)
/// (func (export "alloc") (param i32) (result i32) (i32.const 8))
/// (func (export "free") (param i32 i32))
/// (func (export "call") (param i32 i32) (result i64)
///   (if (i32.gt_u (local.get 1) (i32.const PAST)) (then unreachable))
///   (i64.const (1024 << 32 | len(ANSWER))))
/// (func $start)
/// (start $start)
/// ```
fn trapping(manifest: &[u8], traps: Traps) -> Vec<u8> {
    let (past, in_start) = match traps {
        Traps::InStart => (0, b"\0"),
        Traps::Past(past) => (past, b"\x01"),
    };
    let answer = Response::Ports {
        inputs: Vec::new(),
        outputs: Vec::new(),
        optional_inputs: Vec::new(),
    };
    let answer = answer.encode().unwrap();
    let call = [
        &b"\0\x20\x01\x41"[..],
        &leb128(i64::from(past)),
        b"\x4b\x04\x40\0\x0b\x42",
        &leb128((1024 << 32) | i64::try_from(answer.len()).unwrap()),
        b"\x0b",
    ]
    .concat();
    let start = [b"\0", &in_start[..], b"\x0b"].concat();
    let functions = [&b"\0\x41\x08\x0b"[..], b"\0\x0b", &call, &start];
    let code: Vec<u8> = functions.into_iter().flat_map(sized).collect();
    let data = [b"\x01\0\x41\x80\x08\x0b", &sized(&answer)[..]].concat();
    let sections: [(u8, Vec<u8>); 7] = [
        (
            1,
            b"\x04\x60\x01\x7f\x01\x7f\x60\x02\x7f\x7f\0\x60\x02\x7f\x7f\x01\x7e\x60\0\0".to_vec(),
        ),
        (3, b"\x04\0\x01\x02\x03".to_vec()),
        (5, b"\x01\0\x01".to_vec()),
        (
            7,
            b"\x04\x06memory\x02\0\x05alloc\0\0\x04free\0\x01\x04call\0\x02".to_vec(),
        ),
        (8, b"\x03".to_vec()),
        (10, [b"\x04", &code[..]].concat()),
        (11, data),
    ];
    let mut module = b"\0asm\x01\0\0\0".to_vec();
    for (id, content) in sections {
        module.push(id);
        module.extend(sized(&content));
    }
    with_section(&module, manifest::SECTION, manifest).unwrap()
}

/// `bytes` after their length, which is under 128.
fn sized(bytes: &[u8]) -> Vec<u8> {
    let len = u8::try_from(bytes.len()).unwrap();
    assert!(len < 128, "the length takes one byte");
    [&[len], bytes].concat()
}

/// `value` as WebAssembly writes a signed constant.
fn leb128(mut value: i64) -> Vec<u8> {
    let mut bytes = Vec::new();
    loop {
        let low = u8::try_from(value & 0x7f).unwrap();
        value >>= 7;
        // The last byte's sixth bit is the sign.
        if value == 0 && low & 0x40 == 0 {
            bytes.push(low);
            return bytes;
        }
        bytes.push(low | 0x80);
    }
}

/// Settings that make a request longer than [`LIMIT`], or don't.
fn settings(long: bool) -> Vec<u8> {
    let text = if long { "x".repeat(60) } else { String::new() };
    Settings::new()
        .with("text", text.as_str())
        .encode()
        .unwrap()
}

/// Between the lengths of an Init with short [`settings`] and with long ones.
const LIMIT: Traps = Traps::Past(50);
/// Longer than any request here.
const NEVER: Traps = Traps::Past(127);

fn description(long: bool) -> NodeDescription {
    NodeDescription {
        kind: PLUGIN.into(),
        settings: settings(long),
        settings_version: 1,
    }
}

fn reason(host: &Host) -> Option<StopReason> {
    let stopped = host.logs().stopped(PLUGIN);
    stopped.map(|stopped| stopped.reason)
}

/// The places of the plugin's stopped instances.
fn places(host: &Host) -> Vec<StopSlot> {
    let stops = host.logs().stops().into_iter();
    stops
        .inspect(|stop| assert_eq!(stop.plugin, PLUGIN))
        .map(|stop| stop.slot)
        .collect()
}

/// The host's lines about the plugin.
fn host_lines(host: &Host) -> Vec<String> {
    let lines = host.logs().plugin_lines(PLUGIN).into_iter();
    lines
        .filter(|line| line.author == LogAuthor::Host)
        .map(|line| line.message)
        .collect()
}

#[test]
fn a_new_node_that_traps_leaves_why_until_one_starts() {
    for traps in [LIMIT, Traps::InStart] {
        let folder = empty_folder("stops-new-node");
        let mut host = host(&folder);
        host.load_plugin(&trapping(&encoded!(COMPUTE), traps), &[])
            .unwrap();
        let add = |host: &mut Host, long| {
            let added = host.add_node(PLUGIN, settings(long), YourDefaults::none());
            added.is_ok()
        };
        assert_eq!(reason(&host), None, "it wasn't started");
        assert!(!add(&mut host, true));
        assert_eq!(reason(&host), Some(StopReason::Crashed), "{traps:?}");
        assert_eq!(places(&host), [StopSlot::NewNode]);
        assert!(host.take_stops_changed(), "{traps:?}");
        assert!(!host.take_stops_changed(), "once");
        assert_eq!(host_lines(&host), ["Stopped as it started: crashed"]);

        if traps == LIMIT {
            assert!(add(&mut host, false));
            assert_eq!(reason(&host), None, "the plugin runs");
            assert!(!add(&mut host, true));
            assert_eq!(reason(&host), None, "its other node still does");
        }
        host.unload_plugin(PLUGIN).unwrap();
        assert_eq!(reason(&host), None, "unloaded");
        assert_eq!(places(&host), []);
        assert!(host_lines(&host).is_empty());
    }
}

#[test]
fn the_plugins_page_says_why_it_stopped() {
    let mut host = host(&empty_folder("stops-page"));
    host.load_plugin(&trapping(&encoded!(COMPUTE), LIMIT), &[])
        .unwrap();
    let row = BundledRow {
        id: PLUGIN.into(),
        name: "Traps".into(),
        kind: "Indicator".into(),
        version: "0.1.0".into(),
        granted: Vec::new(),
        required: false,
        state: BundledState::Loaded,
        icon: None,
        summary: String::new(),
        usage: String::new(),
        effects: Vec::new(),
        confirm: ConfirmLevel::None,
    };
    let mut manager = PluginManager::new(&[]).with_bundled(vec![row]);
    assert!(manager.show_plugin(PLUGIN));
    let utc = ZoneOffsets::UTC;
    assert!(manager.read_log(host.logs(), &utc), "its log is empty");
    assert!(!manager.read_log(host.logs(), &utc), "it still is");
    let added = host.add_node(PLUGIN, settings(true), YourDefaults::none());
    assert!(added.is_err());
    assert!(manager.read_log(host.logs(), &utc));
    let size = LogicalSize::new(800, 900);
    let screen = manager.draw(&Theme::default(), size, host.measurer());
    let says = |words: &str| {
        screen
            .commands
            .iter()
            .any(|command| matches!(command, Command::Text { content, .. } if content == words))
    };
    assert!(says("· Crashed"), "{:?}", screen.commands);
}

/// A host whose nodes with the settings `long` of the plugin didn't start on its new build, and
/// the others did.
fn half_built(test: &str, long: [bool; 2]) -> Host {
    let mut host = host(&empty_folder(test));
    host.load_plugin(&trapping(&encoded!(COMPUTE), NEVER), &[])
        .unwrap();
    for long in long {
        host.add_node(PLUGIN, settings(long), YourDefaults::none())
            .unwrap();
    }
    host.unload_plugin(PLUGIN).unwrap();
    assert!(host.undo().unwrap().is_step());
    assert_eq!(host.unbuilt_nodes().len(), 2);
    host.load_plugin(&trapping(&encoded!(COMPUTE), LIMIT), &[])
        .unwrap();
    assert_eq!(host.unbuilt_nodes().len(), 1, "one of them starts");
    host
}

#[test]
fn a_node_that_starts_doesnt_hide_that_another_didnt() {
    for (test, long) in [
        ("stops-first", [true, false]),
        ("stops-second", [false, true]),
    ] {
        let mut host = half_built(test, long);
        assert_eq!(reason(&host), Some(StopReason::Crashed), "{test}");

        let unbuilt = host.unbuilt_nodes()[0].node.id;
        assert_eq!(places(&host), [StopSlot::Node(unbuilt)]);

        // An edit that starts a node of the plugin and is then refused leaves everything.
        let ids: Vec<_> = host.graph().descriptions().map(|(id, _)| id).collect();
        host.with_factory(|_, factory| {
            assert!(factory.build(ids[0], &description(false)).is_ok());
            assert!(factory.build(ids[0], &description(true)).is_err());
        });
        assert_eq!(reason(&host), Some(StopReason::Crashed), "{test}: refused");

        assert!(
            host.redo().unwrap().is_step(),
            "the unload, which removes them"
        );
        assert!(host.unbuilt_nodes().is_empty());
        assert_eq!(reason(&host), None, "{test}: the node is gone");
    }
}

#[test]
fn a_node_that_didnt_start_stops_the_plugin_until_it_does() {
    let mut host = half_built("stops-fixed", [true, false]);
    assert_eq!(reason(&host), Some(StopReason::Crashed));
    // The other node stays, so only the failed one's own start can end it.
    let fixed = trapping(&encoded!(COMPUTE), NEVER);
    let rings = rings(&host);
    host.begin_reload(PLUGIN, fixed, &Approval::default())
        .unwrap();
    let finished = finish_after_wakes(&mut host, &rings, 1);
    assert!(finished[0].result.is_ok(), "{finished:?}");
    assert!(host.unbuilt_nodes().is_empty());
    assert_eq!(reason(&host), None);
}

#[test]
fn another_workspace_has_none_of_the_stopped_nodes() {
    let mut host = half_built("stops-open", [true, false]);
    let empty = achart_core::Graph::with_seed(1).save();
    host.run_loaded(&empty).unwrap();
    assert_eq!(reason(&host), None);
}

#[test]
fn a_kept_stop_goes_with_the_plugin_that_the_node_ran() {
    let host = half_built("stops-kind", [true, false]);
    let unbuilt = host.unbuilt_nodes()[0].node.id;
    let built = host.graph().descriptions().next().unwrap().0;
    let keep = |host: &Host, plugin: &str, node| {
        let record = host.logs().written_by(plugin).stop_record();
        record.note_error(&achart_host::PluginError::OutOfFuel);
        record.keep(StopSlot::Node(node));
    };
    for node in [unbuilt, built] {
        keep(&host, PLUGIN, node);
        host.forget_gone_stops();
        let stops = host.logs().stops();
        let kept = stops.iter().any(|stop| stop.slot == StopSlot::Node(node));
        assert!(kept, "{node:?} is of the plugin");
        keep(&host, "test.other", node);
        host.forget_gone_stops();
        assert!(
            host.logs().stopped("test.other").is_none(),
            "{node:?} isn't"
        );
    }
}

#[test]
fn a_refused_replace_leaves_the_plugin_running() {
    let mut host = host(&empty_folder("stops-replace"));
    host.load_plugin(&trapping(&encoded!(COMPUTE), LIMIT), &[])
        .unwrap();
    let node = host
        .add_node(PLUGIN, settings(false), YourDefaults::none())
        .unwrap();
    assert!(host.replace(node, description(true)).is_err());
    assert_eq!(reason(&host), None, "the old instance runs on");
    assert_eq!(host_lines(&host), ["Stopped as it started: crashed"]);
    let lines = host.logs().plugin_lines(PLUGIN);
    assert_eq!(lines[0].trial, Some(Trial::Start));
    assert!(host.graph().description(node).is_some());
}

#[test]
fn a_series_is_checked_first_and_then_stops_on_its_own() {
    const SERIES: StaticManifest = StaticManifest {
        roles: &[Role::Series],
        ..COMPUTE
    };
    for traps in [Traps::Past(0), Traps::InStart] {
        series_stops(&encoded!(SERIES), traps);
    }
}

#[test]
fn a_series_of_another_workspace_doesnt_get_the_stopped_instance_of_the_last() {
    const SERIES: StaticManifest = StaticManifest {
        roles: &[Role::Series],
        ..COMPUTE
    };
    let mut host = host(&empty_folder("stops-series-open"));
    host.load_series_plugin(&trapping(&encoded!(SERIES), LIMIT))
        .unwrap();
    let (chart, series) = add_series(&mut host, settings(true));
    host.before_frame(&[chart]);
    assert_eq!(places(&host), [StopSlot::Series]);

    // The next workspace has a series of the same id and kind, whose settings don't trap.
    let mut next = host.graph().save();
    let saved = next.series.iter_mut().find(|saved| saved.id == series);
    saved.unwrap().series.settings = settings(false);
    host.run_loaded(&next).unwrap();
    assert_eq!(places(&host), [], "it went with its workspace");
    host.before_frame(&[chart]);
    assert_eq!(places(&host), [], "the new one has an instance that runs");
    let traps = |line: &String| line == "Stopped: crashed";
    assert_eq!(
        host_lines(&host).iter().filter(|line| traps(line)).count(),
        1
    );
}

fn series_stops(manifest: &[u8], traps: Traps) {
    let mut host = host(&empty_folder("stops-series"));
    host.load_series_plugin(&trapping(manifest, traps)).unwrap();
    assert_eq!(host_lines(&host), ["Stopped in a check: crashed"]);
    assert_eq!(reason(&host), None, "nothing the user sees stopped");

    let (chart, series) = add_series(&mut host, no_settings());
    host.before_frame(&[chart]);
    assert_eq!(reason(&host), Some(StopReason::Crashed));
    assert_eq!(places(&host), [StopSlot::Series]);
    host.graph_mut().remove_series(series).unwrap();
    host.before_frame(&[chart]);
    assert_eq!(reason(&host), None, "it is gone");
}

/// Adds a series of the plugin with `settings` to a chart of its own.
fn add_series(host: &mut Host, settings: Vec<u8>) -> (ChartId, SeriesId) {
    let graph = host.graph_mut();
    let window = WindowId(1);
    let source = rows(graph, vec![0, 10]).unwrap();
    graph.step(Timestamp(0)).unwrap();
    assert!(graph.add_window(window));
    let chart = graph
        .add_chart(ChartState {
            symbol: String::new(),
            timeframe: String::new(),
            window,
        })
        .unwrap();
    let series = graph
        .add_series(Series {
            kind: PLUGIN.into(),
            settings,
            settings_version: None,
            inputs: vec![source.output(0)],
            owner: None,
            placements: vec![Placement {
                chart,
                pane: PANE,
                axis: AXIS,
            }],
        })
        .unwrap();
    (chart, series)
}

#[test]
fn a_tool_that_traps_counts_as_stopped() {
    const TOOL: StaticManifest = StaticManifest {
        roles: &[Role::Tool],
        ..COMPUTE
    };
    let folder = empty_folder("stops-tool");
    let mut host = host(&folder);
    let failed = host.load_tool_plugin(&trapping(&encoded!(TOOL), Traps::InStart));
    assert!(failed.is_err(), "its start function traps");
    assert_eq!(reason(&host), None, "it isn't loaded");
    host.load_tool_plugin(&trapping(&encoded!(TOOL), Traps::Past(0)))
        .unwrap();
    assert_eq!(reason(&host), None);

    let (_, tool) = &host.drawings.plugins[PLUGIN];
    let frame = Frame {
        x: XScale::Time(
            TimeScale::new(Timestamp(0), Timestamp(10), Span::new(0.0, 100.0)).unwrap(),
        ),
        y: YScale::Linear(LinearScale::new(Span::new(0.0, 1.0), Span::new(10.0, 0.0)).unwrap()),
    };
    assert!(tool.draw(&[], &frame, Look::Plain).is_err());
    assert_eq!(reason(&host), Some(StopReason::Crashed));
    assert_eq!(places(&host), [StopSlot::Tool]);
}

#[test]
fn a_shell_that_traps_counts_as_stopped_until_another_takes_its_place() {
    const SHELL: StaticManifest = StaticManifest {
        roles: &[Role::Shell],
        ..COMPUTE
    };
    let theme = Theme::new(Mode::Dark);
    let folder = empty_folder("stops-shell");
    let mut host = host(&folder);
    host.load_plugin(&trapping(&encoded!(SHELL), Traps::InStart), &[])
        .unwrap();
    assert!(host.start_shell(PLUGIN, None, &theme, None).is_err());
    assert_eq!(reason(&host), Some(StopReason::Crashed), "no instance");

    let rings = rings(&host);
    let next = trapping(&encoded!(SHELL), Traps::Past(0));
    host.begin_reload(PLUGIN, next, &Approval::default())
        .unwrap();
    let finished = finish_after_wakes(&mut host, &rings, 1);
    assert!(finished[0].result.is_ok(), "{finished:?}");
    assert_eq!(reason(&host), None, "a new module");
    host.start_shell(PLUGIN, None, &theme, None).unwrap();
    assert!(host.shell_failure().is_some(), "Start traps");
    assert_eq!(reason(&host), Some(StopReason::Crashed));
    assert_eq!(places(&host), [StopSlot::Shell]);
    host.stop_shell();
    assert_eq!(reason(&host), None, "the app runs no shell now");
}

#[test]
fn a_shell_that_didnt_start_isnt_listed_once_another_runs_or_none_is_picked() {
    const SHELL: StaticManifest = StaticManifest {
        roles: &[Role::Shell],
        ..COMPUTE
    };
    const OTHER: StaticManifest = StaticManifest {
        id: "test.other",
        ..SHELL
    };
    let theme = Theme::new(Mode::Dark);
    let mut host = host(&empty_folder("stops-shells"));
    host.load_plugin(&trapping(&encoded!(SHELL), Traps::InStart), &[])
        .unwrap();
    host.load_plugin(&trapping(&encoded!(OTHER), NEVER), &[])
        .unwrap();
    assert!(host.start_shell(PLUGIN, None, &theme, None).is_err());
    assert_eq!(places(&host), [StopSlot::Shell]);
    host.start_shell("test.other", None, &theme, None).unwrap();
    assert_eq!(reason(&host), None, "the other took the place");

    assert!(host.start_shell(PLUGIN, None, &theme, None).is_err());
    assert_eq!(reason(&host), Some(StopReason::Crashed), "it was picked");
    host.stop_shell();
    assert_eq!(host.logs().stops(), [], "none was picked");
}
