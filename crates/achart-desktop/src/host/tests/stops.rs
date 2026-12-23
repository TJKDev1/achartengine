//! Why a plugin counts as stopped, for each way the host runs one (#983).

use achart_abi::manifest::{self, Role, StaticManifest};
use achart_chart::testing::{AXIS, PANE, rows};
use achart_core::{ChartState, Placement, Series, Timestamp, WindowId};
use achart_draw::theme::{Mode, Theme};
use achart_host::tools::{Look, Tool as _};
use achart_host::{LogAuthor, StopReason, with_section};
use achart_view::{Frame, LinearScale, Span, TimeScale, XScale, YScale};

use super::{Host, YourDefaults, empty_folder, host, no_settings};
use crate::Approval;
use crate::host::loading::tests::{finish_after_wakes, rings};
use crate::install::fixtures::encoded;

const PLUGIN: &str = "test.traps";

const COMPUTE: StaticManifest = StaticManifest {
    id: PLUGIN,
    version: "0.1.0",
    roles: &[Role::Compute],
    permissions: &[],
    name: None,
    icon: None,
};

/// A module with the ABI's exports, of which `call` traps:
///
/// ```wat
/// (memory (export "memory") 1)
/// (func (export "alloc") (param i32) (result i32) (i32.const 8))
/// (func (export "free") (param i32 i32))
/// (func (export "call") (param i32 i32) (result i64) unreachable)
/// (func $start)
/// (start $start)
/// ```
const TRAPS_IN_CALL: &[u8] = b"\0asm\x01\0\0\0\
    \x01\x14\x04\x60\x01\x7f\x01\x7f\x60\x02\x7f\x7f\0\x60\x02\x7f\x7f\x01\x7e\x60\0\0\
    \x03\x05\x04\0\x01\x02\x03\
    \x05\x03\x01\0\x01\
    \x07\x20\x04\x06memory\x02\0\x05alloc\0\0\x04free\0\x01\x04call\0\x02\
    \x08\x01\x03\
    \x0a\x11\x04\x04\0\x41\x08\x0b\x02\0\x0b\x03\0\0\x0b\x03\0\x01\x0b";

/// The plugin of `manifest` whose `call` traps, or whose start function does, which runs before
/// any call.
fn trapping(manifest: &[u8], in_start: bool) -> Vec<u8> {
    let mut module = TRAPS_IN_CALL.to_vec();
    if in_start {
        // `unreachable` in place of the start function's `nop`.
        let nop = module.len() - 2;
        module[nop] = 0;
    }
    with_section(&module, manifest::SECTION, manifest).unwrap()
}

fn reason(host: &Host) -> Option<StopReason> {
    let stopped = host.logs().stopped(PLUGIN);
    stopped.map(|stopped| stopped.reason)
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
fn a_node_that_traps_as_it_starts_leaves_why() {
    for in_start in [false, true] {
        let folder = empty_folder("stops-node");
        let mut host = host(&folder);
        host.load_plugin(&trapping(&encoded!(COMPUTE), in_start), &[])
            .unwrap();
        assert_eq!(reason(&host), None, "it wasn't started");
        let refused = host.add_node(PLUGIN, no_settings(), YourDefaults::none());
        assert!(refused.is_err(), "{refused:?}");
        assert_eq!(reason(&host), Some(StopReason::Crashed), "{in_start}");
        assert_eq!(host_lines(&host), ["Stopped: crashed"], "{in_start}");

        host.unload_plugin(PLUGIN).unwrap();
        assert_eq!(reason(&host), None, "unloaded");
        assert!(host_lines(&host).is_empty());
    }
}

#[test]
fn a_series_is_checked_first_and_then_stops_on_its_own() {
    const SERIES: StaticManifest = StaticManifest {
        roles: &[Role::Series],
        ..COMPUTE
    };
    let folder = empty_folder("stops-series");
    let mut host = host(&folder);
    host.load_series_plugin(&trapping(&encoded!(SERIES), false))
        .unwrap();
    assert_eq!(host_lines(&host), ["Stopped in a check: crashed"]);
    assert_eq!(reason(&host), None, "nothing the user sees stopped");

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
            settings: no_settings(),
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
    host.before_frame(&[chart]);
    assert_eq!(reason(&host), Some(StopReason::Crashed));
    host.graph_mut().remove_series(series).unwrap();
    host.before_frame(&[chart]);
    assert_eq!(reason(&host), None, "it is gone");
}

#[test]
fn a_tool_that_traps_counts_as_stopped() {
    const TOOL: StaticManifest = StaticManifest {
        roles: &[Role::Tool],
        ..COMPUTE
    };
    let folder = empty_folder("stops-tool");
    let mut host = host(&folder);
    let failed = host.load_tool_plugin(&trapping(&encoded!(TOOL), true));
    assert!(failed.is_err(), "its start function traps");
    assert_eq!(reason(&host), Some(StopReason::Crashed));
    host.load_tool_plugin(&trapping(&encoded!(TOOL), false))
        .unwrap();
    assert_eq!(reason(&host), None, "this one started");

    let (_, tool) = &host.drawings.plugins[PLUGIN];
    let frame = Frame {
        x: XScale::Time(
            TimeScale::new(Timestamp(0), Timestamp(10), Span::new(0.0, 100.0)).unwrap(),
        ),
        y: YScale::Linear(LinearScale::new(Span::new(0.0, 1.0), Span::new(10.0, 0.0)).unwrap()),
    };
    assert!(tool.draw(&[], &frame, Look::Plain).is_err());
    assert_eq!(reason(&host), Some(StopReason::Crashed));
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
    host.load_plugin(&trapping(&encoded!(SHELL), true), &[])
        .unwrap();
    assert!(host.start_shell(PLUGIN, None, &theme, None).is_err());
    assert_eq!(reason(&host), Some(StopReason::Crashed), "no instance");

    let rings = rings(&host);
    let next = trapping(&encoded!(SHELL), false);
    host.begin_reload(PLUGIN, next, &Approval::default())
        .unwrap();
    let finished = finish_after_wakes(&mut host, &rings, 1);
    assert!(finished[0].result.is_ok(), "{finished:?}");
    assert_eq!(reason(&host), None, "a new module");
    host.start_shell(PLUGIN, None, &theme, None).unwrap();
    assert!(host.shell_failure().is_some(), "Start traps");
    assert_eq!(reason(&host), Some(StopReason::Crashed));
    host.stop_shell();
    assert_eq!(reason(&host), None, "the app runs no shell now");
}
