//! The harness's own tests, with the SMA plugin. The test plugins' tests show it passing
//! when the builds agree; these show that it fails when they don't.

use achart_abi::SettingsCodec;
use std::ops::Range;

use achart_core::{Change, Column, ColumnValues, Context, Dataset, Node, Rng, Timestamp};
use achart_indicators::Sma;

use achart_host::manifest::{self, Manifest, Role, StaticManifest};
use achart_host::{
    Grants, HostServices, Limits, LogAuthor, LogLevel, LogLine, OrderRefusal, Runtime as _,
    read_manifest,
};
use achart_sdk::draw::Point;
use achart_sdk::draw::input::{Button, Input, Modifiers, PointerAction, PointerEvent};
use achart_sdk::host::order::{NewOrder, OrderName, OrderNews, OrderRequest};

use crate::testing::panel::{Event, View};
use crate::testing::{
    Logs, START_FUEL, TEST_STORAGE_QUOTA, TestHost, TestPanel, cached_runtime, compare,
    node_without_manifest, plugin_node, plugin_node_in, plugin_panel_in, plugin_series,
    plugin_shell_in, plugin_tool, start_limits, with_section, workspace_dir,
};

#[test]
fn cached_runtime_reuses_compiled_modules_across_calls() {
    let empty_module = b"\0asm\x01\0\0\0";
    let first = cached_runtime().unwrap();
    first.load(empty_module).unwrap();

    let second = cached_runtime().unwrap();
    second.load(empty_module).unwrap();
    assert_eq!(
        second.compile_count(),
        0,
        "a second cached_runtime loads the module from the shared test cache"
    );
}

#[test]
fn a_test_store_holds_1_mib() {
    // The counter test plugin, in another package, is what stores into it, so cargo-mutants
    // wouldn't run a test that notices a wrong quota.
    assert_eq!(TEST_STORAGE_QUOTA, 1_048_576, "as its docs say");
}

#[test]
fn a_plugin_starts_with_its_start_fuel_and_64_mib() {
    // Every plugin in the tests starts this way, but none grows its memory far or runs a long
    // start function, so cargo-mutants wouldn't run a test that notices other limits.
    let limits = Limits {
        fuel: START_FUEL,
        memory_bytes: 64 * 1024 * 1024,
        deadline_ticks: None,
    };
    assert_eq!(start_limits(), limits, "as its docs say");
}

#[test]
fn plugin_tool_refuses_a_plugin_without_the_tool_role() {
    let Err(error) = plugin_tool(&sma_wasm(), FUEL) else {
        panic!("the SMA is a compute plugin");
    };
    assert_eq!(error, "`achart.sma` isn't a tool plugin");
}

#[test]
fn plugin_series_refuses_a_plugin_without_the_series_role() {
    let Err(error) = plugin_series(&sma_wasm(), FUEL) else {
        panic!("the SMA is a compute plugin");
    };
    assert_eq!(error, "`achart.sma` isn't a series plugin");
}

#[test]
fn a_node_in_a_test_host_is_the_plugin() {
    // The test plugins in other packages call `plugin_node_in`, so cargo-mutants wouldn't run a
    // test that notices it returning some other node.
    let (node, link) = plugin_node_in(
        &TestHost::default(),
        &sma_wasm(),
        &settings(3, "close"),
        FUEL,
    )
    .unwrap();
    assert_eq!(node.inputs(), native_sma(3, "close").inputs());
    assert_eq!(node.outputs(), native_sma(3, "close").outputs());
    assert!(!link.has_results());
}

#[test]
fn plugin_panel_in_refuses_a_plugin_without_the_panel_role() {
    let Err(error) = plugin_panel_in(
        &TestHost::default(),
        &sma_wasm(),
        &settings(3, "close"),
        FUEL,
        std::rc::Rc::new(NoMeasure),
    ) else {
        panic!("the SMA is a compute plugin");
    };
    assert_eq!(error.message, "`achart.sma` isn't a panel plugin");
}

#[test]
fn a_panel_in_a_test_host_is_the_plugin() {
    // The panel test plugin, in another package, is what calls `plugin_panel_in`, so
    // cargo-mutants wouldn't run a test that notices it returning some other panel.
    let wasm = crate::build_plugin!("achart-test-plugin-panel").unwrap();
    let settings = achart_abi::Settings::new().encode().unwrap();
    let mut panel = plugin_panel_in(
        &TestHost::default(),
        &wasm,
        &settings,
        FUEL,
        std::rc::Rc::new(NoMeasure),
    )
    .unwrap();
    assert_eq!(panel.node.outputs().len(), 1, "the clicks");
    let view = View {
        width: 100.0,
        height: 40.0,
        step: 1,
        focused: true,
    };
    assert_eq!(panel.panel.view(view).unwrap().title, "Clicks");
}

/// The ticket test plugin in `host`, connected to a broker. It requests one order in each Input.
fn ticket_in(host: &TestHost) -> TestPanel {
    let wasm = crate::build_plugin!("achart-test-plugin-ticket").unwrap();
    let settings = achart_abi::Settings::new().with("tries", 1_i64);
    let settings = settings.encode().unwrap();
    // Building its Views and Inputs takes more than an SMA over a few bars.
    let fuel = 100 * FUEL;
    let ticket =
        plugin_panel_in(host, &wasm, &settings, fuel, std::rc::Rc::new(NoMeasure)).unwrap();
    assert!(ticket.panel.connect_orders(1), "it had no broker");
    ticket
}

/// Presses the panel once, and says that the user meant it.
fn press(ticket: &mut TestPanel) {
    let press = PointerEvent {
        action: PointerAction::Pressed(Button::Primary),
        point: Point::new(20.0, 10.0),
        modifiers: Modifiers::NONE,
    };
    ticket.panel.let_next_input_order();
    let handled = ticket.panel.input(Event::Input(Input::Pointer(press)));
    assert!(handled.unwrap().used);
}

/// What the plugin has heard of its orders, which is its title.
fn heard(ticket: &mut TestPanel) -> String {
    let view = View {
        width: 100.0,
        height: 40.0,
        step: 1,
        focused: true,
    };
    ticket.panel.view(view).unwrap().title
}

#[test]
fn a_panel_in_a_test_host_requests_an_order_and_hears_of_it() {
    let mut ticket = ticket_in(&TestHost::default());
    press(&mut ticket);
    assert_eq!(ticket.panel.take_refused_orders(), None);
    let [order] = <[_; 1]>::try_from(ticket.panel.take_orders()).unwrap();
    assert_eq!(order.request, OrderRequest::Place(NewOrder::market(1.0)));
    assert_eq!(order.connection, 1);
    assert_eq!(heard(&mut ticket), "taken");

    let name = OrderName {
        strategy: false,
        time: Timestamp(5),
        id: 0,
    };
    let mut rng = Rng::new(1);
    let mut hears = |news| {
        order.reply.tell(news);
        assert!(ticket.link.has_results(), "the news waits for the node");
        let mut context = Context::new(Timestamp(5), &mut rng, false);
        ticket.node.update(&mut context, &[]).unwrap();
        heard(&mut ticket)
    };
    assert_eq!(hears(OrderNews::Sent(name)), "taken; sent");
    assert_eq!(hears(OrderNews::Answered(name)), "taken; sent; answered");
}

#[test]
fn a_panel_the_user_refused_orders_requests_none_in_a_test_host() {
    let mut ticket = ticket_in(&TestHost {
        approved: Some(Vec::new()),
        ..TestHost::default()
    });
    press(&mut ticket);
    assert!(ticket.panel.take_orders().is_empty());
    let refused = ticket.panel.take_refused_orders().unwrap();
    assert_eq!(
        (refused.times, refused.latest),
        (1, OrderRefusal::NoPermission)
    );
    assert_eq!(
        heard(&mut ticket),
        "the plugin wasn't granted the orders permission"
    );
}

#[test]
fn plugin_node_in_sends_a_panel_to_plugin_panel_in() {
    const PANEL: StaticManifest = StaticManifest {
        id: "test.panel",
        version: "1.0.0",
        roles: &[Role::Panel],
        permissions: &[],
        ..StaticManifest::BLANK
    };
    let bytes = PANEL.encode::<{ PANEL.encoded_len() }>().unwrap();
    let wasm = with_section(&sma_wasm(), manifest::SECTION, &bytes).unwrap();
    let Err(error) = plugin_node(&wasm, &settings(3, "close"), FUEL) else {
        panic!("a panel isn't run as a plain node");
    };
    assert_eq!(
        error.message,
        "`test.panel` is a panel plugin; run it with `plugin_panel_in`"
    );
}

/// Carries out no call, for a shell whose calls a test doesn't look at.
#[derive(Debug, Default)]
struct NoActions {
    calls: usize,
}

impl crate::testing::ShellActions for NoActions {
    fn act(
        &mut self,
        _call: achart_host::shell::ShellCall<'_>,
    ) -> Result<achart_host::shell::ShellCallAnswer, achart_abi::HostError> {
        self.calls += 1;
        Err(achart_abi::HostError {
            kind: achart_abi::ErrorKind::Failed,
            message: "no calls here".into(),
        })
    }
}

/// [`plugin_shell_in`] with [`NoMeasure`] and [`NoActions`].
fn shell_in(host: &TestHost, wasm: &[u8]) -> Result<crate::testing::TestShell, String> {
    let actions: std::rc::Rc<std::cell::RefCell<dyn crate::testing::ShellActions>> =
        std::rc::Rc::new(std::cell::RefCell::new(NoActions::default()));
    plugin_shell_in(host, wasm, FUEL, std::rc::Rc::new(NoMeasure), actions)
}

#[test]
fn plugin_shell_in_refuses_a_plugin_without_the_shell_role() {
    let Err(error) = shell_in(&TestHost::default(), &sma_wasm()) else {
        panic!("the SMA is a compute plugin");
    };
    assert_eq!(error, "`achart.sma` isn't a shell plugin");
}

#[test]
fn plugin_shell_in_refuses_a_shell_with_services() {
    const SERVICES: achart_abi::services::StaticServices = achart_abi::services::StaticServices {
        provides: &[],
        needs: &[achart_abi::services::StaticNeeded {
            name: "greeting",
            range: "^1",
        }],
    };
    let bytes = SERVICES.encode::<{ SERVICES.encoded_len() }>().unwrap();
    let shell = crate::build_plugin!("achart-test-plugin-shell").unwrap();
    let wasm = with_section(&shell, achart_abi::services::SECTION, &bytes).unwrap();
    let Err(error) = shell_in(&TestHost::default(), &wasm) else {
        panic!("a shell may need no services");
    };
    assert_eq!(
        error,
        "invalid plugin module: a shell may provide and need no services (ADR 0064)"
    );
}

#[test]
fn a_shell_in_a_test_host_is_the_plugin() {
    // The shell test plugin, in another package, is what calls `plugin_shell_in`, so
    // cargo-mutants wouldn't run a test that notices it starting the shell some other way.
    let wasm = crate::build_plugin!("achart-test-plugin-shell").unwrap();
    let host = TestHost::default();
    let calls = std::rc::Rc::new(std::cell::RefCell::new(NoActions::default()));
    let actions: std::rc::Rc<std::cell::RefCell<dyn crate::testing::ShellActions>> =
        std::rc::Rc::<std::cell::RefCell<NoActions>>::clone(&calls);
    let mut shell =
        plugin_shell_in(&host, &wasm, FUEL, std::rc::Rc::new(NoMeasure), actions).unwrap();
    shell.start(None).unwrap();
    let window = achart_core::WindowId(1);
    shell
        .command(
            crate::testing::shell::ShellCommand {
                command: "new-window".into(),
                window,
            },
            crate::testing::InvokedBy::User,
        )
        .unwrap();
    assert_eq!(calls.borrow().calls, 1, "the call reached the actions");
    let lines = host.logs.take();
    assert_eq!(
        lines.first().map(|line| (line.message.as_str(), line.step)),
        Some((
            r#"OpenWindow: Err(HostError { kind: Failed, message: "no calls here" })"#,
            None,
        )),
        "the shell logs into the host's log without a step"
    );
}

fn blank_shell_view(window: achart_core::WindowId) -> crate::testing::shell::WindowView {
    let content = achart_sdk::draw::Rect {
        x: 0.0,
        y: 0.0,
        width: 800.0,
        height: 600.0,
    };
    crate::testing::shell::WindowView {
        window,
        width: 800.0,
        height: 600.0,
        content,
        title_bar: None,
        charts: Vec::new(),
        panels: Vec::new(),
        active: None,
        hovered: None,
        keyboard: crate::testing::shell::KeyboardTarget::Shell,
        zone: crate::testing::shell::ZoneLabel::utc(),
    }
}

#[test]
fn open_palette_through_wasmtime_is_allowed_in_command_and_denied_in_hover_and_view() {
    use crate::testing::panel::Event;
    use crate::testing::shell::{ShellCommand, ShellInput};
    use achart_sdk::draw::Point;
    use achart_sdk::draw::input::{Input, Modifiers, PointerAction, PointerEvent};

    let wasm = crate::build_plugin!("achart-test-plugin-shell").unwrap();
    let host = TestHost::default();
    let calls = std::rc::Rc::new(std::cell::RefCell::new(NoActions::default()));
    let actions: std::rc::Rc<std::cell::RefCell<dyn crate::testing::ShellActions>> =
        std::rc::Rc::<std::cell::RefCell<NoActions>>::clone(&calls);
    let mut shell =
        plugin_shell_in(&host, &wasm, FUEL, std::rc::Rc::new(NoMeasure), actions).unwrap();
    shell.start(None).unwrap();
    let window = achart_core::WindowId(1);
    let run = |s: &mut crate::testing::PluginShell<crate::WasmtimePlugin<_>>, cmd: &str| {
        s.command(
            ShellCommand {
                command: cmd.into(),
                window,
            },
            crate::testing::InvokedBy::User,
        )
        .unwrap();
    };
    run(&mut shell, "open-palette-scoped");
    assert_eq!(calls.borrow().calls, 1, "tag 33 reached ShellActions");
    let _cleared = host.logs.take();
    run(&mut shell, "open-palette-on-move");
    let moved = PointerEvent {
        action: PointerAction::Moved,
        point: Point::new(10.0, 10.0),
        modifiers: Modifiers::NONE,
    };
    shell
        .input(ShellInput {
            window,
            event: Event::Input(Input::Pointer(moved)),
            chart: None,
        })
        .unwrap();
    run(&mut shell, "open-palette-in-view");
    shell.view(blank_shell_view(window)).unwrap();
    assert_eq!(calls.borrow().calls, 1, "hover and View calls were denied");
    let lines: Vec<String> = host.logs.take().into_iter().map(|l| l.message).collect();
    assert_eq!(lines.len(), 2, "both denied calls logged: {lines:?}");
    assert!(
        lines.iter().all(|l| l.contains("Denied")),
        "both Denied: {lines:?}"
    );
}

#[test]
fn plugin_node_in_sends_a_shell_to_plugin_shell_in() {
    const SHELL: StaticManifest = StaticManifest {
        id: "test.shell",
        version: "1.0.0",
        roles: &[Role::Shell],
        permissions: &[],
        ..StaticManifest::BLANK
    };
    let bytes = SHELL.encode::<{ SHELL.encoded_len() }>().unwrap();
    let wasm = with_section(&sma_wasm(), manifest::SECTION, &bytes).unwrap();
    let Err(error) = plugin_node(&wasm, &settings(3, "close"), FUEL) else {
        panic!("a shell isn't run as a node");
    };
    assert_eq!(
        error.message,
        "`test.shell` is a shell plugin; run it with `plugin_shell_in`"
    );
}

/// Measures nothing, for a panel a test never asks to draw.
struct NoMeasure;

impl crate::testing::Measure for NoMeasure {
    fn measure(&self, _run: &crate::testing::Run<'_>) -> crate::testing::Metrics {
        crate::testing::Metrics::default()
    }
}

#[test]
fn a_plugin_runs_under_the_manifest_with_section_gives_it() {
    const NEXT: StaticManifest = StaticManifest {
        id: "test.next",
        version: "2.0.0",
        roles: &[Role::Compute],
        permissions: &[],
        ..StaticManifest::BLANK
    };
    let bytes = NEXT.encode::<{ NEXT.encoded_len() }>().unwrap();
    let wasm = with_section(&sma_wasm(), manifest::SECTION, &bytes).unwrap();
    assert_eq!(read_manifest(&wasm).unwrap().id, "test.next", "the new id");
    let node = plugin_node(&wasm, &settings(3, "close"), FUEL).unwrap();
    assert_eq!(node.outputs(), native_sma(3, "close").outputs(), "the code");
}

/// Fuel for each request, far more than an SMA over a few bars needs.
const FUEL: u64 = 10_000_000;

fn sma_wasm() -> Vec<u8> {
    crate::build_plugin!("achart-plugin-sma").unwrap()
}

/// The SMA plugin's settings.
fn settings(period: u32, column: &str) -> Vec<u8> {
    achart_abi::Settings::new()
        .with("period", i64::from(period))
        .with("column", column)
        .encode()
        .unwrap()
}

fn native_sma(period: u32, column: &str) -> Box<dyn Node> {
    Box::new(Sma::new(column, period).unwrap())
}

fn wasm_sma(period: u32, column: &str) -> Box<dyn Node> {
    plugin_node(&sma_wasm(), &settings(period, column), FUEL).unwrap()
}

/// Bars with `time` and `close`, and an `open` column for the ports test to point an SMA at.
fn bars(times: Range<i64>) -> Dataset {
    let closes = times
        .clone()
        .map(|t| 100.0 + f64::from(i32::try_from(t).unwrap()))
        .collect();
    let opens = times.clone().map(|_| 1.0).collect();
    let columns = vec![
        Column::new(
            "time",
            ColumnValues::Timestamp(times.map(Timestamp).collect()),
        ),
        Column::new("open", ColumnValues::F64(opens)),
        Column::new("close", ColumnValues::F64(closes)),
    ];
    Dataset::new(columns, Some("time")).unwrap()
}

fn steps() -> Vec<Vec<Vec<Change>>> {
    vec![
        vec![vec![Change::Reset(bars(0..9))]],
        vec![vec![Change::Append(bars(9..10))]],
    ]
}

#[test]
fn matching_builds_return_the_native_outputs() {
    let outputs = compare(native_sma(3, "close"), wasm_sma(3, "close"), &steps()).unwrap();
    let [Some(averages)] = &outputs[..] else {
        panic!("the SMA has one output, which it reset: {outputs:?}");
    };
    assert_eq!(
        averages.row_count(),
        8,
        "an average per bar, after the first two"
    );
}

#[test]
fn different_outputs_fail_at_the_first_step_that_differs() {
    let steps = vec![
        // Two bars are too few for either period, so both outputs are empty here.
        vec![vec![Change::Reset(bars(0..2))]],
        vec![vec![Change::Append(bars(2..10))]],
    ];
    let error = compare(native_sma(3, "close"), wasm_sma(4, "close"), &steps).unwrap_err();
    assert!(
        error.starts_with("step 1: the outputs differ"),
        "the periods differ: {error}"
    );
}

#[test]
fn different_ports_fail_before_running() {
    let error = compare(native_sma(3, "close"), wasm_sma(3, "open"), &steps()).unwrap_err();
    assert!(
        error.starts_with("the plugin's ports differ"),
        "the SMAs read different columns: {error}"
    );
}

#[test]
fn a_step_without_changes_for_every_input_fails() {
    let mut steps = steps();
    steps.push(Vec::new());
    let error = compare(native_sma(3, "close"), wasm_sma(3, "close"), &steps).unwrap_err();
    assert_eq!(error, "step 2 has changes for 0 inputs, but the node has 1");
}

#[test]
fn a_failed_step_reports_the_native_node_first() {
    // A revision past the end of the input fails in the source, before either SMA runs, so
    // both graphs fail; the native one is reported first.
    let steps = vec![vec![vec![Change::Revise {
        rows: 5..6,
        with: bars(5..6),
    }]]];
    let error = compare(native_sma(3, "close"), wasm_sma(3, "close"), &steps).unwrap_err();
    assert!(
        error.starts_with("step 0: the native node failed"),
        "the native node fails first: {error}"
    );
}

#[test]
fn a_plugin_out_of_fuel_fails_with_the_runtimes_error() {
    let error = plugin_node(&sma_wasm(), &settings(3, "close"), 100).unwrap_err();
    assert_eq!(
        error.message, "plugin ran out of fuel",
        "100 fuel doesn't decode the Init request"
    );
}

#[test]
fn building_an_unknown_package_fails() {
    let error = crate::build_plugin!("achart-no-such-plugin").unwrap_err();
    assert_eq!(
        error,
        "building `achart-no-such-plugin` for wasm32-unknown-unknown failed; see cargo's output above"
    );
}

#[test]
fn the_plugin_carries_the_manifest_its_macro_wrote() {
    assert_eq!(
        read_manifest(&sma_wasm()),
        Ok(Manifest {
            id: "achart.sma".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            roles: vec![Role::Compute],
            permissions: Vec::new(),
            name: Some("SMA".into()),
            ..Manifest::BLANK
        }),
        "every crate in the workspace shares its version"
    );
}

#[test]
fn a_module_without_a_manifest_isnt_run() {
    let error = plugin_node(b"\x00asm\x01\x00\x00\x00", b"", FUEL).unwrap_err();
    assert!(
        error.message.contains("no achart.manifest section"),
        "{}",
        error.message
    );
}

#[test]
fn a_host_call_that_doesnt_decode_gets_an_error_answer() {
    // A plugin whose `call` export passes the request on to `host_call` and returns the
    // host's answer as its response. The request is an Init, `[0, abi_version, settings]`,
    // which reads as a log call with level 7, so the host answers with a malformed error.
    //
    // `alloc` always returns 8, so the answer `[2, kind, message]` is at byte 8: 0x93, 2, the
    // kind, then the message. The module traps unless the kind is 3, malformed, then writes
    // 0x92, 2 over bytes 9 and 10 to make the error response `[2, message]` and returns it:
    // one byte later and one shorter, which in the packed region is `+ 2^32 - 1`. The node
    // then fails with the host's message.
    let wat = r#"
        (module
          (import "achart" "host_call" (func $host_call (param i32 i32) (result i64)))
          (memory (export "memory") 1)
          (func (export "alloc") (param i32) (result i32) (i32.const 8))
          (func (export "free") (param i32 i32))
          (func (export "call") (param i32 i32) (result i64)
            (local $answer i64)
            (local.set $answer (call $host_call (local.get 0) (local.get 1)))
            (if (i32.ne (i32.load8_u (i32.const 10)) (i32.const 3)) (then unreachable))
            (i32.store8 (i32.const 9) (i32.const 0x92))
            (i32.store8 (i32.const 10) (i32.const 2))
            (i64.add (local.get $answer) (i64.const 0xffffffff))))
    "#;
    let services = HostServices::new(Logs::new(), Grants::default());
    let error =
        node_without_manifest(wat.as_bytes(), Role::Compute, b"", FUEL, services).unwrap_err();
    assert!(
        error.message.starts_with("couldn't decode the host call"),
        "the host's answer reaches the node's error: {}",
        error.message
    );
}

#[test]
fn the_workspace_is_the_one_with_the_lock_file() {
    let workspace = workspace_dir(env!("CARGO"), env!("CARGO_MANIFEST_DIR")).unwrap();
    assert!(
        workspace.join("Cargo.lock").is_file(),
        "{} has the lock file",
        workspace.display()
    );
}

#[test]
fn a_wasm_error_or_trap_in_update_keeps_its_step_time_and_clears_it_after() {
    // Logs Warn("hi") on every call. Call 0 (Init) returns empty ports, calls 1 and 2
    // (Update then OutputsFor) return Error("err"), and call 3 (Update) traps with `unreachable`.
    let wat = r#"
        (module
          (import "achart" "host_call" (func $host_call (param i32 i32) (result i64)))
          (memory (export "memory") 1)
          (data (i32.const 16) "\93\00\01\a2hi")
          (data (i32.const 32) "\93\00\90\90")
          (data (i32.const 48) "\92\02\a3err")
          (global $calls (mut i32) (i32.const 0))
          (func (export "alloc") (param i32) (result i32) (i32.const 128))
          (func (export "free") (param i32 i32))
          (func (export "call") (param i32 i32) (result i64)
            (local $n i32)
            (drop (call $host_call (i32.const 16) (i32.const 6)))
            (local.set $n (global.get $calls))
            (global.set $calls (i32.add (local.get $n) (i32.const 1)))
            (if (i32.eqz (local.get $n))
              (then (return (i64.const 0x2000000004))))
            (if (i32.lt_u (local.get $n) (i32.const 3))
              (then (return (i64.const 0x3000000006))))
            (unreachable)))
    "#;
    let logs = Logs::new();
    let services = HostServices::new(logs.clone(), Grants::default());
    let (mut node, _link) =
        node_without_manifest(wat.as_bytes(), Role::Compute, b"", FUEL, services).unwrap();
    let mut rng = Rng::new(1);
    assert_eq!(
        node.update(&mut Context::new(Timestamp(42), &mut rng, true), &[])
            .unwrap_err()
            .message,
        "err"
    );
    assert!(node.outputs_for(&[]).is_empty());
    assert!(
        node.update(&mut Context::new(Timestamp(99), &mut rng, false), &[])
            .is_err(),
        "call 3 traps"
    );
    let entry = |step| LogLine {
        level: LogLevel::Warn,
        message: "hi".into(),
        step,
        written_at: None,
        author: LogAuthor::Plugin,
        trial: None,
        source: None,
    };
    let mut lines = logs.take();
    assert_eq!(lines.pop().unwrap().message, "Stopped: crashed");
    assert_eq!(
        lines,
        [
            entry(None),
            entry(Some(Timestamp(42))),
            entry(None),
            entry(Some(Timestamp(99))),
        ],
        "Init and OutputsFor after a failed update have no step; both Updates carry theirs"
    );
}

#[test]
fn the_sdks_macro_writes_what_the_plugin_says_of_itself() {
    let wasm = build_plugin!("achart-test-plugin-exchange").unwrap();
    let manifest = read_manifest(&wasm).unwrap();
    assert_eq!(manifest.name.as_deref(), Some("Test exchange"));
    assert_eq!(manifest.icon, None);
    assert_eq!(manifest.author.as_deref(), Some("AChart tests"));
    assert_eq!(
        manifest.summary.as_deref(),
        Some("Reports its connection and makes a bar in each update")
    );
}
