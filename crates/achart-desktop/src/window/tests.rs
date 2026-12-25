use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use achart_abi::SettingsCodec as _;
use achart_core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Input as NodeInput,
    Node, NodeDescription, NodeError, Schema, Timestamp,
};
use achart_draw::Command;
use achart_draw::input::{Input, Key, KeyEvent, KeyState, Modifiers, NamedKey};
use achart_draw::theme::{ColorToken, FontToken, LengthToken, Mode, Theme, WeightToken};
use achart_draw::{Font, Length, Paint, Point, Weight};
use achart_host::manifest::Permission;
use winit::dpi::{LogicalPosition, LogicalSize, PhysicalSize};
use winit::event::{ElementState, WindowEvent};
use winit::window::Theme as SystemTheme;

use std::collections::BTreeMap;

use achart_frontend_wgpu::{InputTranslator, RendererError};

use super::{
    DrawFailure, IconSize, ImeArea, ImeUpdate, LastCall, MultiWindowApp, ONLY, OneWindow,
    PendingDrops, SentCaret, SinceRebuild, WakeSources, apply_scale_change, attributes,
    cursor_icon, deliver_file_answers, deliver_plugin_loads, draw_failure, due_step,
    ending_failure, feeds_due, ime_update, last_call, logical_size, loses_focus, monotonic_now,
    next_step_at, next_wake, system_mode_change, text_event, typed, windows_to_change,
};
use crate::folder_dialog::{DialogRequest, FilePicker, Picked};
use crate::tests::empty_folder;
use crate::{
    App, DesktopError, DialogId, FileDrop, FileStorage, FolderAnswer, FolderPurpose, FolderRequest,
    Host, PluginLoaded, ShareAnswer, SharePurpose, ShareRequest, WindowIcon, WindowKey,
    WindowOptions,
};

/// An app that records what it was given, and answers with what the test set.
#[derive(Default)]
struct Recorder {
    steps: Vec<Timestamp>,
    inputs: Vec<LogicalSize<u32>>,
    changed: bool,
    failed: usize,
    theme: Option<Theme>,
    /// Whether a close keeps the window open, as an app does when its save fails.
    keep_open: bool,
    /// How many times the user asked to close the window.
    close_requests: usize,
    /// The modes the system showed.
    system_modes: Vec<Mode>,
    /// The files dragged over the window or dropped on it.
    drops: Vec<FileDrop>,
    /// The folder dialog ids and whether they were cancelled.
    folder_answers: Vec<(DialogId, bool)>,
    /// The share answers it was given, each with whether it was `Cancelled`.
    share_answers: Vec<(DialogId, bool)>,
    /// The plugins whose loads ended, each with whether it loaded.
    loads: Vec<(String, bool)>,
    /// The plugins whose developer-tool prompts it was given.
    prompts: Vec<String>,
    /// For each last call, whether a failure stopped the app.
    exits: Vec<bool>,
    /// Whether the last call fails, as an app's does when its save fails.
    exit_fails: bool,
}

const DRAWN: Command = Command::Text {
    origin: Point::new(1.0, 2.0),
    content: String::new(),
    size: Length::Token(LengthToken::TextXs),
    color: Paint::Token(ColorToken::Text),
    font: Font::Token(FontToken::Ui),
    weight: Weight::Token(WeightToken::Text),
};

impl App for Recorder {
    fn before_step(&mut self, _: &mut Host, now: Timestamp) -> Result<(), DesktopError> {
        self.steps.push(now);
        Ok(())
    }

    fn input(
        &mut self,
        _: &mut Host,
        _: &Input,
        size: LogicalSize<u32>,
    ) -> Result<bool, DesktopError> {
        self.inputs.push(size);
        Ok(self.changed)
    }

    fn draw(&mut self, _: &mut Host, size: LogicalSize<u32>) -> Result<Vec<Command>, DesktopError> {
        Ok(vec![DRAWN; size.width as usize])
    }

    fn step_failed(&mut self, _: DesktopError) -> Result<(), DesktopError> {
        self.failed += 1;
        Ok(())
    }

    fn theme(&self) -> Option<&Theme> {
        self.theme.as_ref()
    }

    fn close_requested(&mut self, _: &mut Host) -> Result<bool, DesktopError> {
        self.close_requests += 1;
        Ok(!self.keep_open)
    }

    fn system_mode_changed(&mut self, mode: Mode) -> bool {
        self.system_modes.push(mode);
        self.changed
    }

    fn file_drop(&mut self, _: &mut Host, drop: &FileDrop) -> Result<bool, DesktopError> {
        self.drops.push(drop.clone());
        Ok(self.changed)
    }

    fn folder_chosen(
        &mut self,
        _: &mut Host,
        id: DialogId,
        answer: FolderAnswer,
    ) -> Result<bool, DesktopError> {
        self.folder_answers
            .push((id, matches!(answer, FolderAnswer::Cancelled)));
        Ok(self.changed)
    }

    fn share_chosen(
        &mut self,
        _: &mut Host,
        id: DialogId,
        answer: ShareAnswer,
    ) -> Result<bool, DesktopError> {
        self.share_answers
            .push((id, matches!(answer, ShareAnswer::Cancelled)));
        Ok(self.changed)
    }

    fn plugin_loaded(&mut self, _: &mut Host, loaded: PluginLoaded) -> Result<bool, DesktopError> {
        self.loads.push((loaded.plugin, loaded.result.is_ok()));
        Ok(self.changed)
    }

    fn developer_tool_prompt(
        &mut self,
        _: &mut Host,
        prompt: crate::PermissionPrompt,
    ) -> Result<bool, DesktopError> {
        self.prompts.push(prompt.plugin().to_owned());
        Ok(self.changed)
    }

    fn exiting(
        &mut self,
        _: &mut Host,
        failure: Option<&DesktopError>,
    ) -> Result<(), DesktopError> {
        self.exits.push(failure.is_some());
        if self.exit_fails {
            Err(DesktopError::NotANode("the save".into()))
        } else {
            Ok(())
        }
    }
}

#[test]
fn the_windows_to_open_and_close_are_the_difference() {
    let [a, b, c] = [WindowKey(1), WindowKey(2), WindowKey(3)];
    let cases = [
        ("nothing open", vec![], vec![a, b], vec![a, b], vec![]),
        ("as wanted", vec![a, b], vec![a, b], vec![], vec![]),
        ("one more", vec![a], vec![a, c], vec![c], vec![]),
        ("one fewer", vec![a, b], vec![b], vec![], vec![a]),
        ("all closed", vec![a, b], vec![], vec![], vec![a, b]),
    ];
    for (case, shown, wanted, open, close) in cases {
        assert_eq!(
            windows_to_change(&shown, &wanted, &[]),
            (open, close),
            "{case}"
        );
    }
}

#[test]
fn a_window_that_failed_stays_closed() {
    let [a, b, c] = [WindowKey(1), WindowKey(2), WindowKey(3)];
    assert_eq!(
        windows_to_change(&[a], &[a, b, c], &[b]),
        (vec![c], vec![]),
        "the others open"
    );
    assert_eq!(
        windows_to_change(&[], &[a, b], &[a, b]),
        (vec![], vec![]),
        "none opens again"
    );
}

#[test]
fn a_lost_device_rebuilds_and_any_other_error_closes_its_window() {
    use DrawFailure::{CloseWindow, Rebuild, Stop};
    use RendererError as E;
    use SinceRebuild::{Drawn, NothingDrawn};
    let cases = [
        (E::DeviceLost, Drawn, Rebuild),
        (E::DeviceLost, NothingDrawn, Stop),
        (E::SurfaceLost, Drawn, CloseWindow),
        (E::SurfaceLost, NothingDrawn, CloseWindow),
        (E::SurfaceInvalid, Drawn, CloseWindow),
        (E::UnsupportedSurface, Drawn, CloseWindow),
        (E::DrawListTooLarge, Drawn, CloseWindow),
        (E::FontUnreadable, Drawn, CloseWindow),
    ];
    for (error, since_rebuild, expected) in cases {
        assert_eq!(
            draw_failure(&error, since_rebuild),
            expected,
            "{error:?}, {since_rebuild:?} since the last rebuild"
        );
    }
}

#[test]
fn the_loop_ends_with_the_error_of_a_window_that_failed() {
    let mut failed = BTreeMap::new();
    assert!(
        ending_failure(&mut failed).is_none(),
        "the app closed every window"
    );
    failed.insert(
        WindowKey(2),
        DesktopError::Renderer(RendererError::SurfaceLost),
    );
    failed.insert(
        WindowKey(1),
        DesktopError::Renderer(RendererError::UnsupportedSurface),
    );
    let failure = ending_failure(&mut failed);
    assert!(
        matches!(
            failure,
            Some(DesktopError::Renderer(RendererError::UnsupportedSurface))
        ),
        "the first window's error: {failure:?}"
    );
}

#[test]
fn one_window_passes_everything_to_its_app_until_closed() {
    let folder = empty_folder("one-window");
    let mut host = Host::new(
        1,
        FileStorage::new(&folder, 1000),
        FileStorage::new(folder.with_extension("catalogs"), 1000),
    )
    .unwrap();
    let mut one = OneWindow {
        title: "chart".into(),
        app: Recorder::default(),
        open: true,
    };
    assert_eq!(one.windows(), vec![(ONLY, "chart".to_owned())]);

    one.before_step(&mut host, Timestamp(5)).unwrap();
    assert_eq!(one.app.steps, vec![Timestamp(5)], "the step");
    let home = Input::Key(KeyEvent {
        key: Key::Named(NamedKey::Home),
        unmodified: Key::Named(NamedKey::Home),
        state: KeyState::Pressed,
        modifiers: Modifiers::default(),
    });
    let size = LogicalSize::new(3, 4);
    for changed in [false, true] {
        one.app.changed = changed;
        assert_eq!(one.input(&mut host, ONLY, &home, size).unwrap(), changed);
    }
    assert_eq!(one.app.inputs, vec![size, size], "the input and its size");
    assert_eq!(
        one.draw(&mut host, ONLY, size).unwrap().len(),
        3,
        "the app's draw list"
    );
    assert!(
        !one.delivered(&mut host).unwrap(),
        "nothing to read on the bus"
    );
    one.step_failed(DesktopError::Step(Vec::new())).unwrap();
    assert_eq!(one.app.failed, 1, "the app decides about a failed step");
    assert!(!one.focused(&mut host, ONLY, true), "nothing to draw");
    assert_eq!(one.theme(), None, "the window's theme");
    let light = Theme::new(Mode::Light);
    one.app.theme = Some(light.clone());
    assert_eq!(one.theme(), Some(&light), "the app's theme");
    for (mode, changed) in [(Mode::Light, false), (Mode::Dark, true)] {
        one.app.changed = changed;
        assert_eq!(one.system_mode_changed(mode), changed, "{mode:?}");
    }
    assert_eq!(one.app.system_modes, vec![Mode::Light, Mode::Dark]);

    one.app.keep_open = true;
    one.close_requested(&mut host, ONLY).unwrap();
    assert_eq!(one.windows().len(), 1, "the app kept it open");
    one.app.keep_open = false;
    one.close_requested(&mut host, ONLY).unwrap();
    assert_eq!(one.app.close_requests, 2, "the app was asked each time");
    assert!(one.windows().is_empty(), "closed");
    let _cleanup = fs::remove_dir_all(&folder);
}

/// Orders keyed by time, one row an order.
fn orders_schema() -> Schema {
    Schema {
        columns: vec![
            ColumnSpec::new("t", ColumnType::Timestamp),
            ColumnSpec::new("quantity", ColumnType::F64),
        ],
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

fn order(t: Timestamp) -> Dataset {
    Dataset::new(
        vec![
            Column::new("t", ColumnValues::Timestamp(vec![t])),
            Column::new("quantity", ColumnValues::F64(vec![1.0])),
        ],
        Some("t"),
    )
    .unwrap()
}

/// Places an order when it starts, and another each time fills come back, up to `orders`.
#[derive(Debug)]
struct Strategy {
    orders: usize,
    placed: usize,
}

impl Node for Strategy {
    fn inputs(&self) -> Vec<Schema> {
        vec![Schema::default()]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![orders_schema()]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[NodeInput<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let [fills] = inputs else {
            panic!("Strategy has one input, got {}", inputs.len());
        };
        let row = order(context.now());
        if context.starting_over() {
            self.placed = 1;
            return Ok(vec![vec![Change::Reset(row)]]);
        }
        if fills.changes.is_empty() || self.placed == self.orders {
            return Ok(vec![Vec::new()]);
        }
        self.placed += 1;
        Ok(vec![vec![Change::Append(row)]])
    }
}

/// Fills every order it gets, in the step it gets it.
#[derive(Debug)]
struct Broker;

impl Node for Broker {
    fn inputs(&self) -> Vec<Schema> {
        vec![orders_schema()]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![orders_schema()]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[NodeInput<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let [orders] = inputs else {
            panic!("Broker has one input, got {}", inputs.len());
        };
        if context.starting_over() {
            return Ok(vec![vec![Change::Reset(orders.dataset.clone())]]);
        }
        Ok(vec![orders.changes.to_vec()])
    }
}

#[test]
fn the_next_step_waits_unless_feedback_is_waiting() {
    let now = monotonic_now();
    let every = Duration::from_millis(250);
    assert_eq!(next_step_at(now, every, false), now + every, "the interval");
    assert_eq!(next_step_at(now, every, true), now, "at once");
}

#[test]
fn the_loop_wakes_for_the_feeds_and_leaves_the_apps_sources_their_pace() {
    let now = monotonic_now();
    let at = |seconds| now + Duration::from_secs(seconds);
    // The first step, and one whose time has come, are the timer's, whatever the feeds need.
    for feeds in [None, Some(now), Some(at(9))] {
        assert_eq!(due_step(now, None, feeds), Some(WakeSources::Yes));
        assert_eq!(due_step(now, Some(now), feeds), Some(WakeSources::Yes));
    }
    let tick = Some(at(5));
    assert_eq!(due_step(now, tick, None), None);
    assert_eq!(due_step(now, tick, Some(at(1))), None);
    assert_eq!(due_step(at(1), tick, Some(at(1))), Some(WakeSources::No));
    assert_eq!(next_wake(tick, None), tick);
    assert_eq!(next_wake(tick, Some(at(1))), Some(at(1)));
    assert_eq!(next_wake(tick, Some(at(9))), tick);
    assert_eq!(next_wake(None, None), None);
}

/// The price feed test plugin and its default settings.
fn feed_plugin() -> (Vec<u8>, Vec<u8>) {
    let feed = crate::host::tests::wasm("achart-test-plugin-feed");
    let schema = achart_host::read_settings_schema(&feed).unwrap().unwrap();
    let settings = schema.defaults().encode().unwrap();
    (feed, settings)
}

/// A host whose feeds are open.
fn host_with_feeds(test: &str) -> Host {
    let mut host = crate::host::tests::host(&empty_folder(test));
    let store = empty_folder(&format!("{test}-stores"));
    host.open_feeds(FileStorage::new(store, 1_000));
    host
}

#[test]
fn a_running_feed_wakes_the_loop_a_second_after_the_step_that_updated_it() {
    let mut host = host_with_feeds("feeds-a-second-later");
    let (feed, settings) = feed_plugin();
    let id = host.load_plugin(&feed, &[Permission::Storage]).unwrap();
    let _feed = host.start_feed(&id, settings, 1).unwrap();
    // The second step brings it the answer to what it stored in the first.
    host.step(Timestamp(1)).unwrap();
    host.step(Timestamp(2)).unwrap();
    let stepped = monotonic_now();
    let at = |millis| stepped + Duration::from_millis(millis);
    let feeds = feeds_due(&host, Some(stepped));
    assert_eq!(feeds, Some(at(1_000)));
    let tick = Some(at(5_000));
    assert_eq!(next_wake(tick, feeds), Some(at(1_000)));
    let step_at = |now| due_step(now, tick, feeds);
    assert_eq!(step_at(at(999)), None, "not yet");
    assert_eq!(step_at(at(1_000)), Some(WakeSources::No));
    assert_eq!(step_at(at(4_999)), Some(WakeSources::No), "it's late");
    let slept = at(60_000);
    assert_eq!(step_at(slept), Some(WakeSources::Yes), "both are late");
}

#[test]
fn a_feed_that_becomes_due_outside_a_step_wakes_the_loop() {
    let mut host = host_with_feeds("feeds-outside-a-step");
    let (feed, settings) = feed_plugin();
    let id = host.load_plugin(&feed, &[]).unwrap();
    let stepped = monotonic_now();
    let now = stepped + Duration::from_millis(20);
    let tick = Some(stepped + Duration::from_secs(9));
    // What the loop asks for after an event, and which step it then does.
    let asks = |host: &Host| {
        let feeds = feeds_due(host, Some(stepped));
        (next_wake(tick, feeds), due_step(now, tick, feeds))
    };
    let at_once = (Some(stepped), Some(WakeSources::No));
    assert_eq!(asks(&host), (tick, None), "no feed");
    assert_eq!(feeds_due(&host, None), None, "the first step comes anyway");
    let _feed = host.start_feed(&id, settings, 1).unwrap();
    assert_eq!(asks(&host), at_once, "an input started one");
    host.step(Timestamp(1)).unwrap();
    assert_ne!(asks(&host), at_once);
    host.unload_plugin(&id).unwrap();
    assert_eq!(asks(&host), (tick, None), "it can't run");
    host.load_plugin(&feed, &[Permission::Storage]).unwrap();
    assert_eq!(asks(&host), at_once, "its plugin is back");
    host.step(Timestamp(2)).unwrap();
    assert_ne!(asks(&host), at_once);
    host.set_approval(&id, &[]).unwrap();
    assert_eq!(asks(&host), at_once, "it has other grants");
}

#[test]
fn a_strategy_gets_its_fills_in_back_to_back_steps() {
    let folder = empty_folder("feedback-steps");
    let mut host = Host::new(
        1,
        FileStorage::new(&folder, 1000),
        FileStorage::new(folder.with_extension("catalogs"), 1000),
    )
    .unwrap();
    let describe = |kind: &str| NodeDescription {
        kind: kind.into(),
        settings: Vec::new(),
        settings_version: 1,
    };
    let graph = host.graph_mut();
    let strategy = graph.add_node(
        Box::new(Strategy {
            orders: 4,
            placed: 0,
        }),
        describe("strategy"),
    );
    let broker = graph.add_node(Box::new(Broker), describe("broker"));
    graph.connect(strategy.output(0), broker.input(0)).unwrap();
    graph
        .connect_feedback(broker.output(0), strategy.input(0))
        .unwrap();

    let start = monotonic_now();
    let every = Duration::from_millis(250);
    let mut now = start;
    let mut steps = 0;
    for t in 1..=20 {
        host.step(Timestamp(t)).unwrap();
        steps += 1;
        let next = next_step_at(now, every, host.graph().feedback_waiting());
        if next > now {
            break;
        }
        now = next;
    }
    assert_eq!(now, start, "every step ran at once");
    assert_eq!(
        steps, 5,
        "a step for each of 4 orders, and one that settles"
    );
    let placed = host.graph().output(strategy.output(0)).unwrap().row_count();
    let filled = host.graph().output(broker.output(0)).unwrap().row_count();
    assert_eq!((placed, filled), (4, 4), "every order filled");
    let _cleanup = fs::remove_dir_all(&folder);
}

/// Source emitting three rows across three steps using [`Context::update_again`].
#[derive(Debug)]
struct ChunkedSource {
    remaining: usize,
}

impl Node for ChunkedSource {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![Schema {
            columns: vec![ColumnSpec::new("value", ColumnType::I64)],
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        }]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _: &[NodeInput<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let row = Dataset::new(
            vec![
                Column::new("time", ColumnValues::Timestamp(vec![context.now()])),
                Column::new("value", ColumnValues::I64(vec![1])),
            ],
            Some("time"),
        )
        .unwrap();
        let sent = 3 - self.remaining;
        let change = if sent == 0 {
            Change::Reset(row)
        } else {
            Change::Revise {
                rows: sent..sent,
                with: row,
            }
        };
        self.remaining -= 1;
        if self.remaining > 0 {
            context.update_again();
        }
        Ok(vec![vec![change]])
    }
}

#[test]
fn next_step_runs_at_once_while_a_node_asks_to_update_again() {
    let folder = empty_folder("update-again");
    let mut host = Host::new(
        1,
        FileStorage::new(&folder, 1000),
        FileStorage::new(folder.with_extension("catalogs"), 1000),
    )
    .unwrap();
    let node = host.graph_mut().add_node(
        Box::new(ChunkedSource { remaining: 3 }),
        NodeDescription {
            kind: "chunked".into(),
            settings: Vec::new(),
            settings_version: 1,
        },
    );
    let start = monotonic_now();
    let every = Duration::from_millis(250);
    let mut now = start;
    let mut steps = 0;
    for t in 1..=10 {
        host.step(Timestamp(t)).unwrap();
        steps += 1;
        let next = next_step_at(now, every, host.graph().feedback_waiting());
        if next > now {
            break;
        }
        now = next;
    }
    assert_eq!(now, start, "all three chunks ran without sleeping");
    assert_eq!(steps, 3, "three chunks, then settled");
    assert_eq!(
        host.graph().output(node.output(0)).unwrap().row_count(),
        3,
        "all three rows emitted"
    );
    let _cleanup = fs::remove_dir_all(&folder);
}

/// An app that leaves the defaults of `App` in place.
struct Defaults;

/// An app of several windows that leaves the defaults of `MultiWindowApp` in place.
struct MultiDefaults;

impl MultiWindowApp for MultiDefaults {
    fn before_step(&mut self, _: &mut Host, _: Timestamp) -> Result<(), DesktopError> {
        Ok(())
    }

    fn windows(&self) -> Vec<(WindowKey, String)> {
        Vec::new()
    }

    fn input(
        &mut self,
        _: &mut Host,
        _: WindowKey,
        _: &Input,
        _: LogicalSize<u32>,
    ) -> Result<bool, DesktopError> {
        Ok(false)
    }

    fn delivered(&mut self, _: &mut Host) -> Result<bool, DesktopError> {
        Ok(false)
    }

    fn draw(
        &mut self,
        _: &mut Host,
        _: WindowKey,
        _: LogicalSize<u32>,
    ) -> Result<Vec<Command>, DesktopError> {
        Ok(Vec::new())
    }

    fn close_requested(&mut self, _: &mut Host, _: WindowKey) -> Result<(), DesktopError> {
        Ok(())
    }

    fn focused(&mut self, _: &mut Host, _: WindowKey, _: bool) -> bool {
        false
    }
}

impl App for Defaults {
    fn before_step(&mut self, _: &mut Host, _: Timestamp) -> Result<(), DesktopError> {
        Ok(())
    }

    fn input(
        &mut self,
        _: &mut Host,
        _: &Input,
        _: LogicalSize<u32>,
    ) -> Result<bool, DesktopError> {
        Ok(false)
    }

    fn draw(&mut self, _: &mut Host, _: LogicalSize<u32>) -> Result<Vec<Command>, DesktopError> {
        Ok(Vec::new())
    }
}

#[test]
fn a_window_closes_by_default() {
    let folder = empty_folder("close-default");
    let mut host = Host::new(
        1,
        FileStorage::new(&folder, 1000),
        FileStorage::new(folder.with_extension("catalogs"), 1000),
    )
    .unwrap();
    assert!(Defaults.close_requested(&mut host).unwrap());
    assert!(Defaults.is_open(), "an app stays open by default");
    assert!(
        !Defaults.system_mode_changed(Mode::Dark),
        "the system's mode changes nothing by default"
    );
    let dropped = FileDrop::Dropped(vec![PathBuf::from("a.wasm")]);
    assert!(
        !Defaults.file_drop(&mut host, &dropped).unwrap(),
        "a drop changes nothing by default"
    );
    assert!(
        !MultiDefaults
            .file_drop(&mut host, WindowKey(1), &dropped)
            .unwrap(),
        "nor in an app of several windows"
    );
    let dialog_id = host
        .choose_folder(
            None,
            FolderRequest {
                purpose: FolderPurpose::Open,
                title: "Open".into(),
                start: None,
            },
        )
        .unwrap();
    assert!(
        !Defaults
            .folder_chosen(&mut host, dialog_id, FolderAnswer::Cancelled)
            .unwrap(),
        "a folder answer changes nothing by default"
    );
    assert!(
        !MultiDefaults
            .folder_chosen(&mut host, dialog_id, FolderAnswer::Cancelled)
            .unwrap(),
        "nor in an app of several windows"
    );
    let failure = DesktopError::Renderer(RendererError::SurfaceLost);
    assert!(
        MultiDefaults
            .window_failed(&mut host, WindowKey(1), &failure)
            .is_ok(),
        "a window that fails leaves the others running by default"
    );
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn a_share_answer_changes_nothing_by_default() {
    let folder = empty_folder("share-default");
    let mut host = Host::new(
        1,
        FileStorage::new(&folder, 1000),
        FileStorage::new(folder.with_extension("catalogs"), 1000),
    )
    .unwrap();
    let request = ShareRequest {
        purpose: SharePurpose::OpenSetup,
        title: "Import setup".into(),
        start: None,
    };
    let dialog_id = host.choose_share(None, request).unwrap();
    assert!(
        !Defaults
            .share_chosen(&mut host, dialog_id, ShareAnswer::Cancelled)
            .unwrap(),
        "a share answer changes nothing by default"
    );
    assert!(
        !MultiDefaults
            .share_chosen(&mut host, dialog_id, ShareAnswer::Cancelled)
            .unwrap(),
        "nor in an app of several windows"
    );
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn a_finished_load_changes_nothing_by_default() {
    let loaded = || PluginLoaded {
        plugin: "test.plugin".into(),
        result: Ok(None),
    };
    let folder = empty_folder("load-default");
    let mut host = Host::new(
        1,
        FileStorage::new(&folder, 1000),
        FileStorage::new(folder.with_extension("catalogs"), 1000),
    )
    .unwrap();
    assert!(
        !Defaults.plugin_loaded(&mut host, loaded()).unwrap(),
        "a finished load changes nothing by default"
    );
    assert!(
        !MultiDefaults.plugin_loaded(&mut host, loaded()).unwrap(),
        "nor in an app of several windows"
    );
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn the_app_hears_of_each_switch_of_the_system_mode_once() {
    let cases = [
        ("unknown", None, None, None),
        ("the first", None, Some(SystemTheme::Dark), Some(Mode::Dark)),
        ("light", None, Some(SystemTheme::Light), Some(Mode::Light)),
        (
            "a switch",
            Some(Mode::Dark),
            Some(SystemTheme::Light),
            Some(Mode::Light),
        ),
        ("no switch", Some(Mode::Dark), Some(SystemTheme::Dark), None),
        ("still unknown", Some(Mode::Light), None, None),
    ];
    for (case, last, theme, change) in cases {
        assert_eq!(system_mode_change(last, theme), change, "{case}");
    }
}

#[test]
fn an_icon_needs_four_bytes_for_each_pixel() {
    assert!(WindowIcon::from_rgba(vec![0; 2 * 3 * 4], 2, 3).is_ok());
    for (case, len) in [
        ("a pixel short", 2 * 3 * 4 - 4),
        ("a byte short", 2 * 3 * 4 - 1),
    ] {
        let Err(error) = WindowIcon::from_rgba(vec![0; len], 2, 3) else {
            panic!("{case} of 2 by 3 makes an icon");
        };
        assert!(
            error.to_string().starts_with("bad window icon: "),
            "{case}: {error}"
        );
        assert!(
            std::error::Error::source(&error).is_some(),
            "{case}: the cause"
        );
    }
}

/// An icon of square sizes with these sides, each image filled with its side so a test can
/// tell them apart.
fn icon_of(sides: &[u32]) -> WindowIcon {
    let image = |side: u32| {
        let len = usize::try_from(side * side * 4).unwrap();
        (vec![u8::try_from(side).unwrap(); len], side, side)
    };
    let (&first, rest) = sides.split_first().unwrap();
    let (rgba, width, height) = image(first);
    let mut icon = WindowIcon::from_rgba(rgba, width, height).unwrap();
    for &side in rest {
        let (rgba, width, height) = image(side);
        icon = icon.with_rgba(rgba, width, height).unwrap();
    }
    icon
}

fn sides(icon: &WindowIcon) -> Vec<u32> {
    icon.sizes.iter().map(|size| size.side).collect()
}

#[test]
fn an_icon_keeps_its_sizes_smallest_first() {
    assert_eq!(sides(&icon_of(&[64, 16, 32])), [16, 32, 64]);
    assert_eq!(
        sides(&icon_of(&[32, 16, 32])),
        [16, 32],
        "a size again replaces the first"
    );
    let wide = WindowIcon::from_rgba(vec![0; 4 * 2 * 4], 4, 2).unwrap();
    assert_eq!(sides(&wide), [4], "the longer side");
    let tall = wide.with_rgba(vec![0; 3 * 6 * 4], 3, 6).unwrap();
    assert_eq!(sides(&tall), [4, 6]);
}

#[test]
fn a_bad_size_is_an_error() {
    let Err(error) = icon_of(&[16]).with_rgba(vec![0; 3], 1, 1) else {
        panic!("3 bytes make a pixel");
    };
    assert!(
        error.to_string().starts_with("bad window icon: "),
        "{error}"
    );
}

/// The sides of Windows' small and large icon at `scale`.
fn windows_sides(icon: &WindowIcon, scale: f64) -> (Option<u32>, Option<u32>) {
    let side = |size: Option<&IconSize>| size.map(|size| size.side);
    let (small, large) = icon.windows_sizes(scale);
    (side(small), side(large))
}

#[test]
fn windows_gets_the_smallest_size_big_enough() {
    let icon = icon_of(&[16, 24, 32, 48, 64]);
    for (scale, small, large) in [
        (1.0, 16, 32),
        (1.25, 24, 48),
        (1.5, 24, 48),
        (2.0, 32, 64),
        (3.0, 48, 64),
    ] {
        assert_eq!(
            windows_sides(&icon, scale),
            (Some(small), Some(large)),
            "at {scale}"
        );
    }
    assert_eq!(
        windows_sides(&icon_of(&[8, 12]), 1.0),
        (Some(12), Some(12)),
        "none big enough"
    );
    assert_eq!(
        windows_sides(&icon_of(&[16]), 1.0),
        (Some(16), Some(16)),
        "one size"
    );
}

#[test]
fn x11_gets_the_largest_size() {
    let largest = icon_of(&[32, 16, 48]).largest().map(|size| size.side);
    assert_eq!(largest, Some(48));
}

/// Only Linux's icons can be told apart: Windows' show a handle in `Debug`, and macOS keeps
/// none. CI's mutation tests run on Linux.
#[cfg(target_os = "linux")]
#[test]
fn a_size_again_replaces_the_old_image() {
    let icon = icon_of(&[2]).with_rgba(vec![9; 2 * 2 * 4], 2, 2).unwrap();
    let kept = icon.largest().map(|size| format!("{:?}", size.icon));
    let new = WindowIcon::from_rgba(vec![9; 2 * 2 * 4], 2, 2).unwrap();
    let new = new.largest().map(|size| format!("{:?}", size.icon));
    assert_eq!(kept, new);
}

/// Linux only, as above.
#[cfg(target_os = "linux")]
#[test]
fn an_x11_window_gets_the_largest_size() {
    let options = WindowOptions {
        title: String::new(),
        step_every: Duration::from_millis(250),
        theme: Theme::new(Mode::Dark),
        icon: Some(icon_of(&[16, 32, 64])),
    };
    let icon = attributes("chart".into(), &options).window_icon;
    let largest = icon_of(&[64]).largest().map(|size| size.icon.clone());
    assert_eq!(format!("{icon:?}"), format!("{largest:?}"));
}

#[test]
fn every_window_gets_the_title_and_the_icon() {
    let mut options = WindowOptions {
        title: String::new(),
        step_every: Duration::from_millis(250),
        theme: Theme::new(Mode::Dark),
        icon: None,
    };
    let plain = attributes("chart".into(), &options);
    assert_eq!(plain.title, "chart");
    assert!(plain.window_icon.is_none(), "the system's icon");
    options.icon = Some(WindowIcon::from_rgba(vec![0; 4], 1, 1).unwrap());
    assert!(
        attributes("chart".into(), &options).window_icon.is_some(),
        "the app's icon"
    );
}

/// What [`last_call`] left as the loop's failure.
#[derive(Debug, PartialEq)]
enum Left {
    Nothing,
    /// The step failure that stopped the loop.
    Failure,
    /// The failed save.
    Save,
    /// Both, as [`DesktopError::Exit`].
    Both,
}

fn left(failure: Option<&DesktopError>) -> Left {
    match failure {
        None => Left::Nothing,
        Some(DesktopError::Step(_)) => Left::Failure,
        Some(DesktopError::NotANode(save)) if save == "the save" => Left::Save,
        Some(DesktopError::Exit { failure, save }) => {
            assert!(matches!(**failure, DesktopError::Step(_)), "{failure:?}");
            assert!(matches!(**save, DesktopError::NotANode(_)), "{save:?}");
            Left::Both
        }
        Some(other) => panic!("unexpected {other:?}"),
    }
}

#[test]
fn an_app_with_open_windows_gets_a_last_call_as_the_loop_ends() {
    let folder = empty_folder("last-call");
    let mut host = Host::new(
        1,
        FileStorage::new(&folder, 1000),
        FileStorage::new(folder.with_extension("catalogs"), 1000),
    )
    .unwrap();
    // Whether the window is open, whether a failure stopped the loop, whether the save fails;
    // then the calls the app got, and the failure the loop returns.
    let cases = [
        (
            "a quit from the app menu",
            true,
            false,
            false,
            vec![false],
            Left::Nothing,
        ),
        ("a failure", true, true, false, vec![true], Left::Failure),
        (
            "a failed save after a quit",
            true,
            false,
            true,
            vec![false],
            Left::Save,
        ),
        (
            "a failure and a failed save",
            true,
            true,
            true,
            vec![true],
            Left::Both,
        ),
        (
            "closed, so saved already",
            false,
            true,
            true,
            vec![],
            Left::Failure,
        ),
    ];
    for (case, open, failed, save_fails, exits, expected) in cases {
        let mut one = OneWindow {
            title: "chart".into(),
            app: Recorder {
                exit_fails: save_fails,
                ..Recorder::default()
            },
            open,
        };
        let mut failure = failed.then(|| DesktopError::Step(Vec::new()));
        last_call(&mut one, &mut host, &mut failure);
        assert_eq!(one.app.exits, exits, "{case}");
        assert_eq!(left(failure.as_ref()), expected, "{case}");
    }
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn an_app_gets_its_last_call_once_however_often_the_loop_ends() {
    let folder = empty_folder("last-call-once");
    let mut host = Host::new(
        1,
        FileStorage::new(&folder, 1000),
        FileStorage::new(folder.with_extension("catalogs"), 1000),
    )
    .unwrap();
    let mut one = OneWindow {
        title: "chart".into(),
        app: Recorder {
            exit_fails: true,
            ..Recorder::default()
        },
        open: true,
    };
    let mut failure = None;
    let mut last_call = LastCall::default();
    for ending in ["first", "second"] {
        last_call.give(&mut one, &mut host, &mut failure);
        assert_eq!(one.app.exits, [false], "the {ending} ending");
        assert_eq!(left(failure.as_ref()), Left::Save, "the {ending} ending");
    }
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn an_exit_error_names_the_failure_and_the_save() {
    let error = DesktopError::Exit {
        failure: Box::new(DesktopError::UnknownPlugin("a".into())),
        save: Box::new(DesktopError::NotANode("b".into())),
    };
    assert_eq!(
        error.to_string(),
        "no plugin `a` is loaded, and the save before exiting failed: \
         `b` is none of a compute, a sink and a panel plugin"
    );
}

#[test]
fn winit_file_events_become_one_drop_for_each_group() {
    let [a, b] = [WindowKey(1), WindowKey(2)];
    let [x, y] = [PathBuf::from("x.wasm"), PathBuf::from("y.wasm")];
    let hovered = |path: &PathBuf| WindowEvent::HoveredFile(path.clone());
    let dropped = |path: &PathBuf| WindowEvent::DroppedFile(path.clone());
    let cases = [
        (
            "a hover of two files",
            vec![(a, hovered(&x)), (a, hovered(&y))],
            vec![(a, FileDrop::Hovered(vec![x.clone(), y.clone()]))],
        ),
        (
            "a drop of two files",
            vec![(a, dropped(&x)), (a, dropped(&y))],
            vec![(a, FileDrop::Dropped(vec![x.clone(), y.clone()]))],
        ),
        (
            "a hover that left",
            vec![(a, hovered(&x)), (a, WindowEvent::HoveredFileCancelled)],
            vec![
                (a, FileDrop::Hovered(vec![x.clone()])),
                (a, FileDrop::Cancelled),
            ],
        ),
        (
            "a hover, then a drop",
            vec![(a, hovered(&x)), (a, dropped(&x))],
            vec![
                (a, FileDrop::Hovered(vec![x.clone()])),
                (a, FileDrop::Dropped(vec![x.clone()])),
            ],
        ),
        (
            "two windows",
            vec![(a, dropped(&x)), (b, dropped(&y))],
            vec![
                (a, FileDrop::Dropped(vec![x.clone()])),
                (b, FileDrop::Dropped(vec![y.clone()])),
            ],
        ),
        (
            "not about files",
            vec![(a, WindowEvent::Focused(true))],
            vec![],
        ),
    ];
    for (case, events, expected) in cases {
        let mut pending = PendingDrops::default();
        for (window, event) in &events {
            pending.add(*window, event);
        }
        assert_eq!(pending.take(), expected, "{case}");
        assert_eq!(pending.take(), vec![], "{case}: taken once");
    }
}

#[test]
fn one_window_passes_file_drops_to_its_app() {
    let folder = empty_folder("file-drop");
    let mut host = Host::new(
        1,
        FileStorage::new(&folder, 1000),
        FileStorage::new(folder.with_extension("catalogs"), 1000),
    )
    .unwrap();
    let mut one = OneWindow {
        title: "chart".into(),
        app: Recorder::default(),
        open: true,
    };
    let hovered = FileDrop::Hovered(vec![PathBuf::from("a.wasm")]);
    let dropped = FileDrop::Dropped(vec![PathBuf::from("a.wasm")]);
    assert!(
        !one.file_drop(&mut host, ONLY, &hovered).unwrap(),
        "nothing to draw"
    );
    one.app.changed = true;
    assert!(
        one.file_drop(&mut host, ONLY, &dropped).unwrap(),
        "the app asks to draw again"
    );
    assert_eq!(one.app.drops, vec![hovered, dropped]);
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn the_input_methods_text_reaches_a_panel_as_text_events() {
    use achart_draw::input::TextEvent;
    use winit::event::Ime;
    assert_eq!(
        text_event(&Ime::Preedit("ka".into(), Some((0, 2)))),
        Some(TextEvent::Preedit {
            text: "ka".into(),
            cursor: Some((0, 2)),
        })
    );
    assert_eq!(
        text_event(&Ime::Commit("か".into())),
        Some(TextEvent::Commit("か".into()))
    );
    assert_eq!(text_event(&Ime::Enabled), None, "focus says it");
    assert_eq!(text_event(&Ime::Disabled), None);
}

#[test]
fn each_panel_cursor_has_its_system_cursor() {
    use crate::Cursor;
    use winit::window::CursorIcon;
    let cursors = [
        (Cursor::Arrow, CursorIcon::Default),
        (Cursor::Hand, CursorIcon::Pointer),
        (Cursor::Text, CursorIcon::Text),
        (Cursor::ResizeLeftRight, CursorIcon::EwResize),
        (Cursor::ResizeUpDown, CursorIcon::NsResize),
    ];
    for (cursor, icon) in cursors {
        assert_eq!(cursor_icon(cursor), icon, "{cursor:?}");
    }
}

#[test]
fn the_candidate_window_keeps_clear_of_the_caret_in_whole_pixels() {
    let caret = |x, y, width, height| achart_draw::Rect {
        x,
        y,
        width,
        height,
    };
    let area = ImeArea::of(caret(10.4, 20.6, 1.0, 14.2)).unwrap();
    assert_eq!(
        area,
        ImeArea {
            x: 10,
            y: 20,
            width: 2,
            height: 15,
        },
        "rounded out"
    );
    assert_eq!(area.position(), LogicalPosition::new(10, 20));
    assert_eq!(area.size(), LogicalSize::new(2, 15));
    assert_eq!(
        ImeArea::of(caret(-3.0, 5.0, 0.0, 0.0)),
        Some(ImeArea {
            x: -3,
            y: 5,
            width: 1,
            height: 1,
        }),
        "at least a pixel"
    );
    assert_eq!(ImeArea::of(caret(f32::NAN, 0.0, 1.0, 1.0)), None);
    assert_eq!(ImeArea::of(caret(0.0, 0.0, f32::INFINITY, 1.0)), None);
    let far = ImeArea::of(caret(4e9, -4e9, 1.0, 1.0)).unwrap();
    assert_eq!((far.x, far.y), (1_000_000_000, -1_000_000_000), "clamped");
}

#[test]
fn the_measurer_moves_on_when_a_font_or_weight_changes() {
    let mut host = crate::host::tests::host(&empty_folder("window-follow-fonts"));
    let dark = Theme::new(Mode::Dark);
    let mut layer = achart_draw::theme::Layer::new("test");
    layer.set(
        WeightToken::Text,
        achart_draw::theme::Value::parse_for(
            achart_draw::theme::Token::from(WeightToken::Text).kind(),
            "700",
        )
        .unwrap(),
    );
    let heavy = dark.with(layer);
    let mut layer = achart_draw::theme::Layer::new("test");
    layer.set(
        FontToken::Mono,
        achart_draw::theme::Value::parse_for(
            achart_draw::theme::Token::from(FontToken::Mono).kind(),
            "serif",
        )
        .unwrap(),
    );
    let serif = dark.with(layer);
    for (app, window, generation, case) in [
        (&dark, &dark, 0, "first frame"),
        (&dark, &dark, 0, "same themes"),
        (&dark, &heavy, 1, "window weight"),
        (&serif, &heavy, 2, "app font"),
        (&serif, &heavy, 2, "unchanged"),
    ] {
        let _registry = host.follow_fonts([app, window].into_iter());
        assert_eq!(host.measure_generation(), generation, "{case}");
    }
}

#[test]
fn a_made_up_release_says_that_the_window_loses_the_focus() {
    use ElementState::{Pressed, Released};
    assert!(loses_focus(Released, true));
    assert!(
        !loses_focus(Pressed, true),
        "made up when it gets the focus"
    );
    assert!(!loses_focus(Released, false), "the user let go");
    assert!(!loses_focus(Pressed, false));
}

#[test]
fn a_pressed_key_types_its_printable_text() {
    use achart_draw::input::{Modifiers, TextEvent};
    let none = Modifiers::NONE;
    let alt = Modifiers { alt: true, ..none };
    let alt_gr = Modifiers {
        control: true,
        alt: true,
        ..none
    };
    let control = Modifiers {
        control: true,
        ..none
    };
    let meta = Modifiers { meta: true, ..none };
    assert_eq!(
        typed(true, none, Some("a")),
        Some(TextEvent::Commit("a".into()))
    );
    assert_eq!(
        typed(true, alt, Some("ø")),
        Some(TextEvent::Commit("ø".into())),
        "Option/Alt composes characters"
    );
    assert_eq!(
        typed(true, alt_gr, Some("€")),
        Some(TextEvent::Commit("€".into())),
        "AltGr on Windows sets Control and Alt"
    );
    assert_eq!(typed(true, control, Some("s")), None, "a Control chord");
    assert_eq!(typed(true, meta, Some("s")), None, "a Meta/Command chord");
    assert_eq!(typed(false, none, Some("a")), None, "a key coming up");
    assert_eq!(typed(true, none, None), None, "a key that types nothing");
    assert_eq!(typed(true, none, Some("\r")), None, "Enter");
    assert_eq!(typed(true, none, Some("\u{8}")), None, "Backspace");
    assert_eq!(
        typed(true, none, Some("a\t")),
        Some(TextEvent::Commit("a".into()))
    );
}

#[test]
fn one_window_passes_folder_answers_to_its_app() {
    let folder = empty_folder("one-window-folder");
    let mut host = Host::new(
        1,
        FileStorage::new(&folder, 1000),
        FileStorage::new(folder.with_extension("catalogs"), 1000),
    )
    .unwrap();
    let id = host
        .choose_folder(
            Some(ONLY),
            FolderRequest {
                purpose: FolderPurpose::Open,
                title: "Open".into(),
                start: None,
            },
        )
        .unwrap();
    let mut one = OneWindow {
        title: "chart".into(),
        app: Recorder::default(),
        open: true,
    };
    assert!(
        !one.folder_chosen(&mut host, id, FolderAnswer::Cancelled)
            .unwrap(),
        "nothing to draw"
    );
    one.app.changed = true;
    assert!(
        one.folder_chosen(&mut host, id, FolderAnswer::Chosen(folder.clone()))
            .unwrap(),
        "the app asks to draw again"
    );
    assert_eq!(
        one.app.folder_answers,
        vec![(id, true), (id, false)],
        "forwarded ids and answers"
    );
    one.app.changed = false;
    assert!(
        !one.share_chosen(&mut host, id, ShareAnswer::Cancelled)
            .unwrap(),
        "nothing to draw for a share answer"
    );
    one.app.changed = true;
    assert!(
        one.share_chosen(&mut host, id, ShareAnswer::Save(folder.join("a.achart")))
            .unwrap(),
        "the app asks to draw again for a share answer"
    );
    assert_eq!(
        one.app.share_answers,
        vec![(id, true), (id, false)],
        "forwarded share ids and answers"
    );
    let _cleanup = fs::remove_dir_all(&folder);
}

/// A fake picker that answers with `folder` right away.
struct ImmediatePicker(Option<PathBuf>);

impl FilePicker for ImmediatePicker {
    fn show(&self, _request: &DialogRequest, _parent: Option<&winit::window::Window>) -> Picked {
        Box::pin(std::future::ready(self.0.clone()))
    }
}

/// Which step of [`FolderApp`] returns an error.
#[derive(Default, PartialEq, Eq)]
enum FolderFail {
    #[default]
    Never,
    OnChosen,
    OnDelivered,
}

/// A multi-window app that tests folder answer delivery, bus delivery, redraw flags and
/// asking for another dialog inside `folder_chosen`.
#[derive(Default)]
struct FolderApp {
    chosen: Vec<DialogId>,
    shares_chosen: Vec<DialogId>,
    delivered_calls: usize,
    listener: Option<achart_host::Listener>,
    seen_bus_message: bool,
    redraw_on_chosen: bool,
    redraw_on_delivered: bool,
    reask: Option<FolderRequest>,
    reask_id: Option<DialogId>,
    fail: FolderFail,
    /// The plugins whose loads ended, each with whether it loaded.
    loads: Vec<(String, bool)>,
}

impl MultiWindowApp for FolderApp {
    fn before_step(&mut self, _: &mut Host, _: Timestamp) -> Result<(), DesktopError> {
        Ok(())
    }

    fn windows(&self) -> Vec<(WindowKey, String)> {
        Vec::new()
    }

    fn input(
        &mut self,
        _: &mut Host,
        _: WindowKey,
        _: &Input,
        _: LogicalSize<u32>,
    ) -> Result<bool, DesktopError> {
        Ok(false)
    }

    fn delivered(&mut self, _host: &mut Host) -> Result<bool, DesktopError> {
        self.delivered_calls += 1;
        if self
            .listener
            .as_ref()
            .is_some_and(|listener| listener.take().len() == 1)
        {
            self.seen_bus_message = true;
        }
        if self.fail == FolderFail::OnDelivered {
            return Err(DesktopError::NotANode("delivered".into()));
        }
        Ok(self.redraw_on_delivered)
    }

    fn draw(
        &mut self,
        _: &mut Host,
        _: WindowKey,
        _: LogicalSize<u32>,
    ) -> Result<Vec<Command>, DesktopError> {
        Ok(Vec::new())
    }

    fn close_requested(&mut self, _: &mut Host, _: WindowKey) -> Result<(), DesktopError> {
        Ok(())
    }

    fn focused(&mut self, _: &mut Host, _: WindowKey, _: bool) -> bool {
        false
    }

    fn folder_chosen(
        &mut self,
        host: &mut Host,
        id: DialogId,
        _answer: FolderAnswer,
    ) -> Result<bool, DesktopError> {
        self.chosen.push(id);
        if self.fail == FolderFail::OnChosen {
            return Err(DesktopError::NotANode("chosen".into()));
        }
        // Publish a bus message so `host.deliver()` delivers it to `self.listener` before
        // `app.delivered` runs.
        host.bus().publish("folder.test", vec![1]).unwrap();
        if let Some(request) = self.reask.take() {
            self.reask_id = Some(host.choose_folder(None, request).unwrap());
        }
        Ok(self.redraw_on_chosen)
    }

    fn share_chosen(
        &mut self,
        _host: &mut Host,
        id: DialogId,
        _answer: ShareAnswer,
    ) -> Result<bool, DesktopError> {
        self.shares_chosen.push(id);
        Ok(self.redraw_on_chosen)
    }

    fn plugin_loaded(
        &mut self,
        host: &mut Host,
        loaded: PluginLoaded,
    ) -> Result<bool, DesktopError> {
        self.loads.push((loaded.plugin, loaded.result.is_ok()));
        host.bus().publish("folder.test", vec![1]).unwrap();
        Ok(self.redraw_on_chosen)
    }
}

/// Begins loading the counter test plugin on `host` and waits until its worker wakes the loop.
fn begin_load_and_wait(host: &mut Host) -> String {
    let (rang, rings) = std::sync::mpsc::channel();
    host.loads.wake().set(move || {
        let _test_over = rang.send(());
    });
    let id = host
        .begin_load(
            crate::host::tests::wasm("achart-test-plugin-counter"),
            Vec::new(),
        )
        .unwrap();
    rings
        .recv_timeout(crate::host::loading::tests::COMPILE_WAIT)
        .expect("the worker woke the loop");
    id
}

#[test]
fn a_finished_load_reaches_the_app_and_the_bus_delivers_after_it() {
    let folder = empty_folder("deliver-load");
    let mut host = crate::host::tests::host(&folder);
    let mut app = FolderApp::default();
    assert!(
        !deliver_plugin_loads(&mut app, &mut host).unwrap(),
        "no load, no redraw"
    );
    assert_eq!(app.delivered_calls, 0, "no load doesn't call delivered");

    for (loaded_redraw, delivered_redraw, expected) in [
        (false, false, false),
        (true, false, true),
        (false, true, true),
    ] {
        app = FolderApp {
            listener: Some(host.bus().listen("folder.test")),
            redraw_on_chosen: loaded_redraw,
            redraw_on_delivered: delivered_redraw,
            ..FolderApp::default()
        };
        let id = begin_load_and_wait(&mut host);
        let redraw = deliver_plugin_loads(&mut app, &mut host).unwrap();
        assert_eq!(
            redraw, expected,
            "redraw ({loaded_redraw}, {delivered_redraw})"
        );
        assert_eq!(app.loads, vec![(id.clone(), true)]);
        assert!(app.seen_bus_message, "bus delivered before app.delivered");
        host.unload_plugin(&id).unwrap();
    }
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn one_window_passes_finished_loads_to_its_app() {
    let folder = empty_folder("one-window-load");
    let mut host = crate::host::tests::host(&folder);
    let mut one = OneWindow {
        title: "chart".into(),
        app: Recorder {
            changed: true,
            ..Recorder::default()
        },
        open: true,
    };
    let id = begin_load_and_wait(&mut host);
    assert!(deliver_plugin_loads(&mut one, &mut host).unwrap());
    assert_eq!(one.app.loads, vec![(id, true)]);
    let _cleanup = fs::remove_dir_all(&folder);
}

fn queue_and_finish_dialog(host: &mut Host, folder: Option<PathBuf>) -> DialogId {
    let (rang, rings) = std::sync::mpsc::channel();
    host.file_dialogs.wake().set(move || {
        let _done = rang.send(());
    });
    let id = host
        .choose_folder(
            Some(WindowKey(1)),
            FolderRequest {
                purpose: FolderPurpose::Open,
                title: "Open".into(),
                start: None,
            },
        )
        .unwrap();
    let queued = host.file_dialogs.take_queued().expect("queued");
    host.file_dialogs
        .show(queued, &ImmediatePicker(folder), None);
    rings
        .recv_timeout(Duration::from_secs(2))
        .expect("dialog answer arrived");
    id
}

#[test]
fn file_answers_deliver_to_the_app_and_flush_the_bus() {
    let folder = empty_folder("deliver-folder");
    let mut host = Host::new(
        1,
        FileStorage::new(&folder, 1000),
        FileStorage::new(folder.with_extension("catalogs"), 1000),
    )
    .unwrap();
    let mut app = FolderApp::default();
    let mut parent: Option<(DialogId, Arc<()>)> = None;

    assert!(
        !deliver_file_answers(&mut app, &mut host, &mut parent).unwrap(),
        "empty answers don't redraw"
    );
    assert_eq!(app.delivered_calls, 0, "empty answers don't call delivered");

    for (chosen_redraw, delivered_redraw, expected) in [
        (false, false, false),
        (true, false, true),
        (false, true, true),
        (true, true, true),
    ] {
        app = FolderApp {
            listener: Some(host.bus().listen("folder.test")),
            redraw_on_chosen: chosen_redraw,
            redraw_on_delivered: delivered_redraw,
            ..FolderApp::default()
        };
        let id = queue_and_finish_dialog(&mut host, None);
        let redraw = deliver_file_answers(&mut app, &mut host, &mut parent).unwrap();
        assert_eq!(
            redraw, expected,
            "redraw ({chosen_redraw}, {delivered_redraw})"
        );
        assert_eq!(app.chosen, vec![id], "delivered the dialog id");
        assert!(app.seen_bus_message, "bus delivered before app.delivered");
    }
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn share_answers_deliver_to_share_chosen() {
    let folder = empty_folder("deliver-share");
    let mut host = Host::new(
        1,
        FileStorage::new(&folder, 1000),
        FileStorage::new(folder.with_extension("catalogs"), 1000),
    )
    .unwrap();
    let mut app = FolderApp {
        redraw_on_chosen: true,
        ..FolderApp::default()
    };
    let (rang, rings) = std::sync::mpsc::channel();
    host.file_dialogs.wake().set(move || {
        let _done = rang.send(());
    });
    let request = ShareRequest {
        purpose: SharePurpose::OpenFile,
        title: "Import".into(),
        start: None,
    };
    let id = host.choose_share(Some(WindowKey(1)), request).unwrap();
    let queued = host.file_dialogs.take_queued().expect("queued");
    host.file_dialogs.show(queued, &ImmediatePicker(None), None);
    rings
        .recv_timeout(Duration::from_secs(2))
        .expect("dialog answer arrived");
    let mut parent = Some((id, Arc::new(())));

    let redraw = deliver_file_answers(&mut app, &mut host, &mut parent).unwrap();
    assert!(redraw, "share_chosen's redraw");
    assert_eq!(app.shares_chosen, vec![id], "the share answer");
    assert!(app.chosen.is_empty(), "no folder answer");
    assert_eq!(app.delivered_calls, 1, "the bus delivered after it");
    assert!(parent.is_none(), "the parent window released");
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn folder_chosen_can_open_another_dialog_and_errors_propagate() {
    let folder = empty_folder("deliver-folder-reask");
    let mut host = Host::new(
        1,
        FileStorage::new(&folder, 1000),
        FileStorage::new(folder.with_extension("catalogs"), 1000),
    )
    .unwrap();
    let mut parent: Option<(DialogId, Arc<()>)> = None;

    let mut app = FolderApp {
        reask: Some(FolderRequest {
            purpose: FolderPurpose::SaveInto,
            title: "Save".into(),
            start: None,
        }),
        ..FolderApp::default()
    };
    let first = queue_and_finish_dialog(&mut host, None);
    deliver_file_answers(&mut app, &mut host, &mut parent).unwrap();
    let second = app.reask_id.expect("asked for a second dialog");
    assert!(second > first, "second dialog got the next id");
    assert_eq!(
        host.take_folder_dialog().map(|dialog| dialog.id),
        Some(second),
        "second dialog is queued"
    );
    host.answer_folder_dialog(second, None).unwrap();

    for (case, fail) in [
        ("folder_chosen error", FolderFail::OnChosen),
        ("delivered error", FolderFail::OnDelivered),
    ] {
        let mut failing = FolderApp {
            fail,
            ..FolderApp::default()
        };
        queue_and_finish_dialog(&mut host, None);
        assert!(
            deliver_file_answers(&mut failing, &mut host, &mut parent).is_err(),
            "{case} propagates"
        );
    }
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn deliver_file_answers_retains_the_parent_until_its_dialog_answers() {
    let folder = empty_folder("deliver-folder-parent");
    let mut host = Host::new(
        1,
        FileStorage::new(&folder, 1000),
        FileStorage::new(folder.with_extension("catalogs"), 1000),
    )
    .unwrap();
    let mut app = FolderApp::default();

    let first = host
        .choose_folder(
            Some(WindowKey(1)),
            FolderRequest {
                purpose: FolderPurpose::Open,
                title: "Open".into(),
                start: None,
            },
        )
        .unwrap();
    let token = Arc::new(());
    let mut parent = Some((first, Arc::clone(&token)));
    assert!(
        !deliver_file_answers(&mut app, &mut host, &mut parent).unwrap(),
        "no answer yet"
    );
    assert_eq!(
        Arc::strong_count(&token),
        2,
        "parent stays alive while dialog is open"
    );

    let (rang, rings) = std::sync::mpsc::channel();
    host.file_dialogs.wake().set(move || {
        let _done = rang.send(());
    });
    let queued = host.file_dialogs.take_queued().expect("first queued");
    host.file_dialogs.show(queued, &ImmediatePicker(None), None);
    rings
        .recv_timeout(Duration::from_secs(2))
        .expect("first dialog answered");
    deliver_file_answers(&mut app, &mut host, &mut parent).unwrap();
    assert!(parent.is_none(), "matching dialog released its parent");
    assert_eq!(Arc::strong_count(&token), 1, "retained parent dropped");
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn deliver_file_answers_keeps_another_dialogs_parent_and_releases_on_error() {
    let folder = empty_folder("deliver-folder-parent-mismatch");
    let mut host = Host::new(
        1,
        FileStorage::new(&folder, 1000),
        FileStorage::new(folder.with_extension("catalogs"), 1000),
    )
    .unwrap();
    let mut app = FolderApp::default();
    let token = Arc::new(());

    let first = queue_and_finish_dialog(&mut host, None);
    deliver_file_answers(&mut app, &mut host, &mut None::<(DialogId, ())>).unwrap();

    let second = queue_and_finish_dialog(&mut host, None);
    let mut other_parent = Some((first, Arc::clone(&token)));
    deliver_file_answers(&mut app, &mut host, &mut other_parent).unwrap();
    assert!(
        other_parent.is_some(),
        "answer for {second:?} doesn't release parent kept for {first:?}"
    );
    assert_eq!(
        Arc::strong_count(&token),
        2,
        "unrelated parent stays retained"
    );
    drop(other_parent);

    let third = queue_and_finish_dialog(&mut host, None);
    let mut failing = FolderApp {
        fail: FolderFail::OnChosen,
        ..FolderApp::default()
    };
    let mut failing_parent = Some((third, Arc::clone(&token)));
    assert!(
        deliver_file_answers(&mut failing, &mut host, &mut failing_parent).is_err(),
        "folder_chosen error propagates"
    );
    assert!(
        failing_parent.is_none(),
        "parent released even when folder_chosen fails"
    );
    assert_eq!(Arc::strong_count(&token), 1, "parent dropped on error");
    let _cleanup = fs::remove_dir_all(&folder);
}

/// An app that blocks closing with a destructive confirm dialog and closes once confirmed.
struct ConfirmCloseApp {
    dialogs: crate::Dialogs,
    closing: Option<crate::ConfirmId>,
    theme: Theme,
    open: bool,
    /// Events that leaked past the dialog to the window underneath.
    leaked_inputs: usize,
}

impl App for ConfirmCloseApp {
    fn before_step(&mut self, _: &mut Host, _: Timestamp) -> Result<(), DesktopError> {
        Ok(())
    }

    fn input(
        &mut self,
        host: &mut Host,
        input: &Input,
        size: LogicalSize<u32>,
    ) -> Result<bool, DesktopError> {
        if self.dialogs.is_open() {
            let response = self
                .dialogs
                .input(input, &self.theme, size, host.measurer());
            if let Some(answered) = response.answered
                && self.closing == Some(answered.id)
            {
                self.closing = None;
                if answered.answer == crate::Answer::Confirmed {
                    self.open = false;
                }
            }
            return Ok(response.redraw);
        }
        self.leaked_inputs += 1;
        Ok(false)
    }

    fn draw(
        &mut self,
        host: &mut Host,
        size: LogicalSize<u32>,
    ) -> Result<Vec<Command>, DesktopError> {
        let mut commands = vec![DRAWN];
        if self.dialogs.is_open() {
            commands.extend(
                self.dialogs
                    .draw(&self.theme, size, host.measurer())
                    .commands,
            );
        }
        Ok(commands)
    }

    fn close_requested(&mut self, _: &mut Host) -> Result<bool, DesktopError> {
        if self.closing.is_none() {
            let id = self
                .dialogs
                .confirm(crate::Confirm {
                    title: "Couldn't save the workspace".into(),
                    detail: "Disk is full".into(),
                    action: "Quit without saving".into(),
                    cancel: "Keep open".into(),
                    style: crate::ConfirmStyle::Destructive,
                })
                .expect("queue room");
            self.closing = Some(id);
        }
        Ok(false)
    }

    fn is_open(&self) -> bool {
        self.open
    }
}

#[test]
fn a_confirm_dialog_blocks_closing_an_app_until_confirmed() {
    let folder = empty_folder("confirm-close");
    let mut host = Host::new(
        1,
        FileStorage::new(&folder, 1000),
        FileStorage::new(folder.with_extension("catalogs"), 1000),
    )
    .unwrap();
    let mut one = OneWindow {
        title: "chart".into(),
        app: ConfirmCloseApp {
            dialogs: crate::Dialogs::new(),
            closing: None,
            theme: Theme::default(),
            open: true,
            leaked_inputs: 0,
        },
        open: true,
    };
    let size = LogicalSize::new(800, 600);
    let key = |named: NamedKey| {
        Input::Key(KeyEvent {
            key: Key::Named(named),
            unmodified: Key::Named(named),
            state: KeyState::Pressed,
            modifiers: Modifiers::default(),
        })
    };

    // Closing opens the destructive confirm and keeps the window listed.
    one.close_requested(&mut host, ONLY).unwrap();
    assert_eq!(one.windows().len(), 1, "confirm blocks close");
    assert!(one.app.dialogs.is_open(), "dialog is shown");
    assert!(
        one.draw(&mut host, ONLY, size).unwrap().len() > 1,
        "dialog draws over the window"
    );

    // Keys reach the dialog only, and Enter alone cancels a destructive confirm.
    assert!(
        !one.input(&mut host, ONLY, &key(NamedKey::Home), size)
            .unwrap()
    );
    assert_eq!(one.app.leaked_inputs, 0, "no input leaks while open");
    assert!(
        one.input(&mut host, ONLY, &key(NamedKey::Enter), size)
            .unwrap()
    );
    assert!(!one.app.dialogs.is_open(), "Enter cancelled the confirm");
    assert_eq!(one.windows().len(), 1, "window stays open after cancel");

    // Asking to close again, moving focus to the destructive button and pressing Enter closes it.
    one.close_requested(&mut host, ONLY).unwrap();
    assert!(
        one.input(&mut host, ONLY, &key(NamedKey::Tab), size)
            .unwrap()
    );
    assert!(
        one.input(&mut host, ONLY, &key(NamedKey::Enter), size)
            .unwrap()
    );
    assert!(one.windows().is_empty(), "confirmed close drops the window");
    assert_eq!(one.app.leaked_inputs, 0, "still no leaked inputs");

    // Once closed, exiting doesn't run a last call.
    let mut failure = None;
    last_call(&mut one, &mut host, &mut failure);
    assert!(failure.is_none(), "clean close");

    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn a_second_press_on_the_title_bar_within_a_double_click_maximizes() {
    use super::{DOUBLE_CLICK, TitleBarAction, TitleBarClicks};

    let interval = DOUBLE_CLICK;
    let mut clicks = TitleBarClicks::default();
    let first = monotonic_now();
    let soon = first + interval;
    let late = soon + Duration::from_millis(1);
    assert_eq!(
        clicks.press(true, first, interval),
        Some(TitleBarAction::Drag)
    );
    assert_eq!(
        clicks.press(true, soon, interval),
        Some(TitleBarAction::Maximize)
    );
    assert_eq!(
        clicks.press(true, soon, interval),
        Some(TitleBarAction::Drag),
        "a third press starts again"
    );
    assert_eq!(
        clicks.press(true, late + interval, interval),
        Some(TitleBarAction::Drag),
        "too late"
    );
    assert_eq!(clicks.press(false, late + interval, interval), None);
    assert_eq!(
        clicks.press(true, late + interval, interval),
        Some(TitleBarAction::Drag),
        "a press elsewhere ends the double-click"
    );
    let mut slow = TitleBarClicks::default();
    let longer = interval * 2;
    slow.press(true, first, longer);
    assert_eq!(
        slow.press(true, late, longer),
        Some(TitleBarAction::Maximize),
        "the app's interval"
    );
    let mut back = TitleBarClicks::default();
    back.press(true, late, interval);
    assert_eq!(
        back.press(true, first, interval),
        Some(TitleBarAction::Maximize),
        "a clock that went back counts no time"
    );
}

#[test]
fn physical_sizes_convert_to_logical_sizes_safely() {
    let cases = [
        ("1x", (800, 600), 1.0, (800, 600)),
        ("2x", (1600, 1200), 2.0, (800, 600)),
        ("1.5x exact", (1200, 900), 1.5, (800, 600)),
        ("1.5x rounded", (1201, 800), 1.5, (801, 533)),
        ("0.5x", (400, 300), 0.5, (800, 600)),
        ("zero width stays zero", (0, 600), 2.0, (0, 300)),
        ("zero height stays zero", (800, 0), 2.0, (400, 0)),
        ("tiny positive clamps to 1", (1, 1), 3.0, (1, 1)),
        (
            "overflow clamps to u32::MAX",
            (u32::MAX, 100),
            0.5,
            (u32::MAX, 200),
        ),
        ("zero scale falls back to 1", (800, 600), 0.0, (800, 600)),
        (
            "negative scale falls back to 1",
            (800, 600),
            -2.0,
            (800, 600),
        ),
        (
            "NaN scale falls back to 1",
            (800, 600),
            f64::NAN,
            (800, 600),
        ),
        (
            "infinite scale falls back to 1",
            (800, 600),
            f64::INFINITY,
            (800, 600),
        ),
        (
            "subnormal scale falls back to 1",
            (800, 600),
            f64::from_bits(1),
            (800, 600),
        ),
    ];
    for (case, (pw, ph), scale, (lw, lh)) in cases {
        assert_eq!(
            logical_size(PhysicalSize::new(pw, ph), scale),
            LogicalSize::new(lw, lh),
            "{case}"
        );
    }
}

#[test]
fn scale_factor_changes_update_translator_and_host_measurer() {
    use achart_draw::text::Run;

    let folder = empty_folder("scale-change");
    let host = Host::new(
        1,
        FileStorage::new(&folder, 1000),
        FileStorage::new(folder.with_extension("catalogs"), 1000),
    )
    .unwrap();
    let run_600 = Run {
        content: "text",
        size: 600.0,
        font: Font::Token(FontToken::Ui),
        weight: Weight::Token(WeightToken::Text),
    };
    assert_eq!(host.measurer().generation(), 0, "starts at generation 0");
    assert!(
        host.measurer().measure(&run_600).advance > 0.0,
        "at scale 1, 600px fits under MAX_SIZE"
    );

    let mut window_scale = 1.0;
    let mut input = InputTranslator::with_scale_factor(window_scale);
    let updated = apply_scale_change(&mut window_scale, &mut input, &host, 2.0);
    assert_eq!(
        (
            updated.to_bits(),
            window_scale.to_bits(),
            input.scale_factor().to_bits()
        ),
        (2.0_f64.to_bits(), 2.0_f64.to_bits(), 2.0_f64.to_bits()),
        "window, return value and translator updated to 2x"
    );
    assert_eq!(host.measurer().generation(), 1, "bumped once");
    assert!(
        host.measurer().measure(&run_600).advance.abs() < f32::EPSILON,
        "host measurer shapes at 2x (1200 device px > MAX_SIZE)"
    );

    // A second window moving 1x -> 2x still bumps generation once even when host is at 2x.
    let mut second_scale = 1.0;
    let mut second_input = InputTranslator::with_scale_factor(second_scale);
    apply_scale_change(&mut second_scale, &mut second_input, &host, 2.0);
    assert_eq!(host.measurer().generation(), 2, "second window bumped");
    assert_eq!(second_input.scale_factor().to_bits(), 2.0_f64.to_bits());

    // Redundant scale event leaves generation untouched.
    apply_scale_change(&mut window_scale, &mut input, &host, 2.0);
    assert_eq!(host.measurer().generation(), 2, "unchanged scale");

    // Invalid scale falls back to 1.0 and advances generation.
    let fallback = apply_scale_change(&mut window_scale, &mut input, &host, 0.0);
    assert_eq!(fallback.to_bits(), 1.0_f64.to_bits(), "invalid falls back");
    assert_eq!(input.scale_factor().to_bits(), 1.0_f64.to_bits());
    assert_eq!(host.measurer().generation(), 3, "fallback bumped");
    assert!(
        host.measurer().measure(&run_600).advance > 0.0,
        "back at 1x"
    );

    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn mixed_dpi_scale_switching_keeps_generation_constant() {
    use achart_draw::text::Run;

    let folder = empty_folder("mixed-dpi");
    let host = Host::new(
        1,
        FileStorage::new(&folder, 1000),
        FileStorage::new(folder.with_extension("catalogs"), 1000),
    )
    .unwrap();
    let run_600 = Run {
        content: "text",
        size: 600.0,
        font: Font::Token(FontToken::Ui),
        weight: Weight::Token(WeightToken::Text),
    };
    host.set_scale_factor(2.0);
    assert_eq!(host.measure_generation(), 1, "set_scale_factor bumped");
    host.set_scale_factor(2.0);
    assert_eq!(host.measure_generation(), 1, "repeated scale did not bump");

    // Alternating active window scales between 1x and 2x must never bump generation.
    for _ in 0..4 {
        host.use_scale_factor(1.0);
        assert!(host.measurer().measure(&run_600).advance > 0.0, "1x shapes");
        host.use_scale_factor(2.0);
        assert!(
            host.measurer().measure(&run_600).advance.abs() < f32::EPSILON,
            "2x shapes"
        );
    }
    assert_eq!(
        host.measure_generation(),
        1,
        "switching between mixed-DPI windows kept generation constant"
    );

    // An actual ScaleFactorChanged on a 1x window still bumps generation once.
    let mut win_a = 1.0;
    let mut input_a = InputTranslator::with_scale_factor(win_a);
    apply_scale_change(&mut win_a, &mut input_a, &host, 2.0);
    assert_eq!(host.measure_generation(), 2, "scale change bumped once");

    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn ime_update_resends_cursor_area_when_scale_factor_changes() {
    let caret = |x| {
        ImeArea::of(achart_draw::Rect {
            x,
            y: 20.0,
            width: 2.0,
            height: 16.0,
        })
        .unwrap()
    };
    let (a, b) = (caret(10.0), caret(40.0));
    let off = ImeUpdate {
        allowed: None,
        cursor_area: None,
        next: None,
    };
    assert_eq!(ime_update(None, None, 1.0), off, "staying off");
    let opened = ime_update(None, Some(a), 1.0);
    assert_eq!(opened.allowed, Some(true), "turns IME on");
    assert_eq!(opened.cursor_area, Some(a), "sends initial area");
    assert_eq!(
        opened.next,
        Some(SentCaret {
            area: a,
            scale_bits: 1.0_f64.to_bits(),
        })
    );
    let unchanged = ImeUpdate {
        allowed: None,
        cursor_area: None,
        next: opened.next,
    };
    assert_eq!(
        ime_update(opened.next, Some(a), 1.0),
        unchanged,
        "unchanged"
    );
    assert_eq!(
        ime_update(opened.next, Some(a), 0.0),
        unchanged,
        "invalid=1x"
    );

    let rescaled = ime_update(opened.next, Some(a), 2.0);
    assert_eq!(rescaled.allowed, None, "scale change keeps IME allowed");
    assert_eq!(rescaled.cursor_area, Some(a), "scale change re-sends area");

    let moved = ime_update(rescaled.next, Some(b), 2.0);
    assert_eq!((moved.allowed, moved.cursor_area), (None, Some(b)));
    assert_eq!(
        ime_update(moved.next, None, 2.0),
        ImeUpdate {
            allowed: Some(false),
            cursor_area: None,
            next: None,
        },
        "clearing caret turns IME off"
    );
}

#[test]
fn the_title_carries_the_dev_mark_while_the_channel_is_open() {
    assert_eq!(super::window_title("AChart", true), "AChart · Dev", "open");
    assert_eq!(super::window_title("AChart", false), "AChart", "closed");
}

#[test]
fn one_window_hands_a_developer_tools_prompt_to_its_app() {
    let folder = empty_folder("one-window-prompt");
    let mut host = Host::new(
        1,
        FileStorage::new(&folder, 1000),
        FileStorage::new(folder.with_extension("catalogs"), 1000),
    )
    .unwrap();
    let mut one = OneWindow {
        title: "chart".into(),
        app: Recorder::default(),
        open: true,
    };
    let file = crate::PluginFile::from_wasm(crate::host::tests::wasm("achart-test-plugin-marker"))
        .unwrap();
    for changed in [false, true] {
        one.app.changed = changed;
        let prompt = crate::PermissionPrompt::for_developer_tool(
            &file,
            crate::Replaces::Nothing,
            None,
            "tool",
        );
        assert_eq!(
            one.developer_tool_prompt(&mut host, prompt).unwrap(),
            changed,
            "the app's answer"
        );
    }
    assert_eq!(
        one.app.prompts,
        ["test.marker", "test.marker"],
        "both reached the app"
    );
}
