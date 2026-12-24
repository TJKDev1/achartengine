use std::sync::mpsc;
use std::time::Duration;

use achart_abi::panel::{Event, View, Viewed};
use achart_abi::{Settings, SettingsCodec};
use achart_core::{NodeDescription, NodeId, Owner, Timestamp, WindowId};
use achart_draw::input::{Button, Input, PointerAction, PointerEvent};
use achart_draw::theme::{FontToken, Layer, LengthToken, Mode, Theme, Token, Value, WeightToken};
use achart_draw::{Color, Point, input::Modifiers};
use achart_host::{LogLevel, Logs, StopReason, StopSlot, read_manifest};

use super::{HUNG_VIEW_TICKS, LateViews, PanelFrame, PanelTheme, ViewCache, ViewWatch, WatchState};
use crate::host::tests::{add, host, no_settings, wasm};
use crate::tests::empty_folder;
use crate::{DesktopError, Host, StackError, TrustMark};

fn view(width: f32, focused: bool) -> View {
    View {
        width,
        height: 100.0,
        step: 1,
        focused,
    }
}

fn titled(title: &str) -> Viewed {
    Viewed {
        title: title.into(),
        ..Viewed::default()
    }
}

#[test]
fn a_view_is_asked_for_only_when_the_last_list_may_be_stale() {
    let mut cache = ViewCache::default();
    assert!(cache.needs_view(&view(200.0, false), 0), "before the first");
    cache.answered(view(200.0, false), 3, Some(titled("a")));
    assert!(!cache.needs_view(&view(200.0, false), 3), "nothing changed");
    assert!(cache.needs_view(&view(201.0, false), 3), "a resize");
    assert!(cache.needs_view(&view(200.0, true), 3), "a focus change");
    let raised = View {
        step: 2,
        ..view(200.0, false)
    };
    assert!(cache.needs_view(&raised, 3), "another step of the ladder");
    assert!(
        cache.needs_view(&view(200.0, false), 4),
        "a step updated the node"
    );
    cache.invalidate();
    assert!(
        cache.needs_view(&view(200.0, false), 3),
        "an Input asked for a redraw, or a Theme"
    );
}

#[test]
fn an_error_answer_keeps_the_last_list_marked_and_asks_again() {
    let mut cache = ViewCache::default();
    cache.answered(view(200.0, false), 0, Some(titled("kept")));
    assert!(!cache.error);
    cache.answered(view(200.0, false), 0, None);
    assert_eq!(cache.last.title, "kept", "the last list stays");
    assert!(cache.error, "marked");
    assert!(
        cache.needs_view(&view(200.0, false), 0),
        "the next redraw asks again"
    );
    cache.answered(view(200.0, false), 0, Some(titled("new")));
    assert_eq!(cache.last.title, "new");
    assert!(!cache.error, "a list clears the mark");
    assert!(!cache.needs_view(&view(200.0, false), 0));
}

#[test]
fn a_theme_message_follows_lengths_durations_fonts_weights_and_the_measurer() {
    let theme = Theme::new(Mode::Dark);
    let base = PanelTheme::of(&theme, 0);
    assert_eq!(PanelTheme::of(&theme, 0), base, "the same theme");
    assert_ne!(PanelTheme::of(&theme, 1), base, "the measurer moved on");
    let changed = |token: Token, text: &str| {
        let mut layer = Layer::new("test");
        layer.set(token, Value::parse_for(token.kind(), text).unwrap());
        PanelTheme::of(&theme.with(layer), 0)
    };
    assert_ne!(
        changed(LengthToken::MediumSpace.into(), "31"),
        base,
        "a length"
    );
    let font = changed(FontToken::Ui.into(), "serif");
    assert_ne!(font, base, "a font");
    assert_eq!(font.values, base.values, "with every length the same");
    let weight = changed(WeightToken::Text.into(), "700");
    assert_ne!(weight, base, "a weight");
    assert_eq!(weight.values, base.values, "with every length the same");
}

#[test]
fn the_watch_ticks_while_a_view_is_armed() {
    let (ticks, ticked) = mpsc::channel();
    let watch = ViewWatch::start(
        move || {
            let _gone = ticks.send(());
        },
        Duration::from_millis(5),
    )
    .unwrap();
    let armed = watch.arm();
    for which in ["first", "second"] {
        let tick = ticked.recv_timeout(Duration::from_secs(10));
        assert!(tick.is_ok(), "the {which} tick");
    }
    assert!(armed.ticks() >= 2, "and counts them");
    drop(armed);
    // A tick in flight when the View was disarmed has landed by now, as it ticks under the
    // lock the disarm takes.
    while ticked.try_recv().is_ok() {}
    assert!(
        ticked.recv_timeout(Duration::from_millis(50)).is_err(),
        "no tick once disarmed"
    );
}

#[test]
fn each_view_counts_its_own_ticks() {
    // The thread doesn't tick within an hour, so only `tick_until` does.
    let watch = ViewWatch::start(|| {}, Duration::from_hours(1)).unwrap();
    let ticked = ViewWatch::run(Some(&watch), || {
        watch.shared.tick_until(3);
        "late"
    });
    assert_eq!(ticked, ("late", 3));
    assert_eq!(ViewWatch::run(Some(&watch), || "next"), ("next", 0));
    assert_eq!(ViewWatch::run(None, || "unwatched"), ("unwatched", 0));
}

#[test]
fn the_watch_watches_only_the_view_still_armed_while_it_runs() {
    let state = |armed, stopped| WatchState {
        armed,
        next: 2,
        ticks: 0,
        stopped,
    };
    assert!(state(Some(1), false).watches(1));
    assert!(!state(Some(1), false).watches(0), "another View");
    assert!(!state(None, false).watches(1), "disarmed");
    assert!(!state(Some(1), true).watches(1), "stopped");
}

#[test]
fn the_watch_doesnt_tick_a_view_that_ends_in_time() {
    let (ticks, ticked) = mpsc::channel();
    let watch = ViewWatch::start(
        move || {
            let _gone = ticks.send(());
        },
        Duration::from_millis(200),
    )
    .unwrap();
    drop(watch.arm());
    let armed = watch.arm();
    // The thread has seen the arm by now, so the disarm wakes it before its deadline.
    assert!(ticked.recv_timeout(Duration::from_millis(20)).is_err());
    drop(armed);
    assert!(
        ticked.recv_timeout(Duration::from_millis(400)).is_err(),
        "both Views ended before the deadline"
    );
    let shared = std::sync::Arc::clone(&watch.shared);
    drop(watch);
    assert_eq!(
        std::sync::Arc::strong_count(&shared),
        1,
        "the thread ended with the watch"
    );
}

/// A host with the click panel loaded, and a window in its graph.
fn panel_host(test: &str) -> (Host, WindowId) {
    let mut host = host(&empty_folder(test));
    let wasm = wasm("achart-test-plugin-panel");
    let manifest = read_manifest(&wasm).unwrap();
    host.load_plugin(&wasm, &manifest.permissions).unwrap();
    let window = WindowId(4);
    assert!(host.graph_mut().add_window(window));
    (host, window)
}

/// How many Themes, Views and Inputs `node` answered since the last call.
fn messages(host: &Host, node: NodeId) -> [u64; 3] {
    host.meter(node)
        .unwrap()
        .take_panel()
        .map_or([0; 3], |usage| {
            [usage.themes.count, usage.views.count, usage.inputs.count]
        })
}

/// What the panel `node` draws at `width`, focused, with `theme`.
fn frame(host: &mut Host, node: NodeId, theme: &Theme, width: f32) -> Option<String> {
    let sent = PanelTheme::of(theme, host.measure_generation());
    match host.panel_frame(node, &sent, view(width, true))? {
        PanelFrame::Drawn { viewed, error, .. } => {
            assert!(!error);
            Some(viewed.title.clone())
        }
        PanelFrame::Failed { plugin, why } => Some(format!("failed: {plugin} {why}")),
    }
}

fn press(at: Point) -> Event {
    Event::Input(Input::Pointer(PointerEvent {
        action: PointerAction::Pressed(Button::Primary),
        point: at,
        modifiers: Modifiers::NONE,
    }))
}

#[test]
fn a_panel_opens_owned_by_its_window_and_draws_its_cached_list() {
    let (mut host, window) = panel_host("panel-opens");
    let node = host.add_panel("test.panel", no_settings(), window).unwrap();
    assert_eq!(host.graph().owner(node), Some(Owner::Window(window)));
    assert_eq!(host.panel_title(node), Some(""), "before its first View");
    let theme = Theme::new(Mode::Dark);
    assert_eq!(frame(&mut host, node, &theme, 300.0).unwrap(), "Clicks");
    assert_eq!(
        messages(&host, node),
        [1, 1, 0],
        "a Theme before the first View"
    );
    assert_eq!(host.panel_title(node), Some("Clicks"));
    let hosted = host.links.get(&node).unwrap().panel.as_ref().unwrap();
    assert!(!hosted.watched, "no deadline without the watch");
    assert_eq!(frame(&mut host, node, &theme, 300.0).unwrap(), "Clicks");
    assert_eq!(messages(&host, node), [0, 0, 0], "the cached list");
    frame(&mut host, node, &theme, 320.0);
    assert_eq!(messages(&host, node), [0, 1, 0], "a resize asks again");
    host.step(Timestamp(1)).unwrap();
    frame(&mut host, node, &theme, 320.0);
    assert_eq!(
        messages(&host, node),
        [0, 1, 0],
        "the first step ran the new node"
    );
    host.step(Timestamp(2)).unwrap();
    frame(&mut host, node, &theme, 320.0);
    assert_eq!(
        messages(&host, node),
        [0, 0, 0],
        "a step that didn't update it"
    );
    assert!(host.graph_mut().wake(node));
    host.step(Timestamp(3)).unwrap();
    frame(&mut host, node, &theme, 320.0);
    assert_eq!(messages(&host, node), [0, 1, 0], "a step that updated it");
}

#[test]
fn a_theme_goes_again_when_a_length_or_the_fonts_change() {
    let (mut host, window) = panel_host("panel-theme");
    let node = host.add_panel("test.panel", no_settings(), window).unwrap();
    let theme = Theme::new(Mode::Dark);
    frame(&mut host, node, &theme, 300.0);
    let _first = messages(&host, node);
    let mut layer = Layer::new("test");
    layer.set(LengthToken::MediumSpace, Value::try_from(30.0).unwrap());
    let theme = theme.with(layer);
    frame(&mut host, node, &theme, 300.0);
    assert_eq!(messages(&host, node), [1, 1, 0], "a length changed");
    let measurer = host.measurer.clone().unwrap();
    let generation = achart_draw::text::Measure::generation(&*measurer);
    host.fonts_changed();
    assert_eq!(
        achart_draw::text::Measure::generation(&*measurer),
        generation + 1,
        "the native measurer moved on"
    );
    frame(&mut host, node, &theme, 300.0);
    assert_eq!(
        messages(&host, node),
        [1, 1, 0],
        "the same theme, with the fonts changed"
    );
    assert_eq!(host.measure_generation(), generation + 1);
    frame(&mut host, node, &theme, 300.0);
    assert_eq!(messages(&host, node), [0, 0, 0], "nothing changed since");
}

#[test]
fn an_input_answered_with_redraw_and_wake_asks_for_a_view_and_wakes_the_node() {
    let (mut host, window) = panel_host("panel-input");
    let node = host.add_panel("test.panel", no_settings(), window).unwrap();
    let theme = Theme::new(Mode::Dark);
    frame(&mut host, node, &theme, 300.0);
    host.step(Timestamp(1)).unwrap();
    let _seen = messages(&host, node);
    // The button sits a medium space in from the corner.
    let handled = host
        .panel_input(node, press(Point::new(20.0, 20.0)))
        .unwrap();
    assert!(
        handled.used && handled.redraw && handled.wake,
        "{handled:?}"
    );
    frame(&mut host, node, &theme, 300.0);
    assert_eq!(messages(&host, node), [0, 1, 1], "the redraw");
    host.step(Timestamp(2)).unwrap();
    assert_eq!(
        crate::host::tests::f64s(&host, node, "clicks"),
        [1.0],
        "the wake ran the node"
    );
    let missed = host
        .panel_input(node, press(Point::new(290.0, 90.0)))
        .unwrap();
    assert!(!missed.used && !missed.redraw && !missed.wake);
    assert_eq!(
        host.panel_input(NodeId::from_index(99), press(Point::new(1.0, 1.0))),
        None
    );
}

/// The click panel's settings with `fail` set to `how`.
fn failing(how: &str) -> Vec<u8> {
    Settings::new().with("fail", how).encode().unwrap()
}

/// The lines logged since the last call, with the node each names.
fn logged(host: &Host) -> Vec<(LogLevel, Option<NodeId>, String)> {
    host.logs()
        .take()
        .into_iter()
        .map(|line| {
            let node = line.source.and_then(|source| source.node);
            (line.level, node, line.message)
        })
        .collect()
}

#[test]
fn a_late_view_is_drawn_and_logged_and_the_panel_goes_on() {
    let (mut host, window) = panel_host("panel-late");
    let node = host.add_panel("test.panel", no_settings(), window).unwrap();
    host.tick_during_views(HUNG_VIEW_TICKS - 1);
    let theme = Theme::new(Mode::Dark);
    assert_eq!(frame(&mut host, node, &theme, 300.0).unwrap(), "Clicks");
    assert!(!host.panel_failed(node), "one tick short of its deadline");
    let line = "a View took over 1984 ms and held up the window; the plugin may be slow or the \
                machine busy (late Views so far: 1, not all logged)";
    assert_eq!(
        logged(&host),
        [(LogLevel::Warn, Some(node), line.to_owned())]
    );
    host.fonts_changed();
    assert_eq!(frame(&mut host, node, &theme, 320.0).unwrap(), "Clicks");
    let lines = logged(&host);
    assert!(
        lines.len() == 1
            && lines[0]
                .2
                .ends_with("(late Views so far: 2, not all logged)"),
        "the same instance answers again: {lines:?}"
    );
}

#[test]
fn a_panel_that_is_always_late_is_logged_less_and_less_often() {
    let logs = Logs::new();
    let mut late = LateViews::default();
    late.note(0, false, &logs);
    assert!(logs.take().is_empty(), "a View in time isn't logged");
    let logged: Vec<u32> = (1..=20)
        .filter(|_| {
            late.note(1, false, &logs);
            !logs.take().is_empty()
        })
        .collect();
    assert_eq!(logged, [1, 2, 4, 8, 16], "the late Views that are logged");
}

#[test]
fn a_restart_or_a_removal_forgets_why_a_panel_stopped() {
    let (mut host, window) = panel_host("panel-stopped");
    let stopped = |host: &Host| {
        let stopped = host.logs().stopped("test.panel");
        stopped.map(|stopped| stopped.reason)
    };
    let theme = Theme::new(Mode::Dark);
    let node = host
        .add_panel("test.panel", failing("trap"), window)
        .unwrap();
    assert_eq!(stopped(&host), None);
    let _failed = frame(&mut host, node, &theme, 300.0);
    assert_eq!(stopped(&host), Some(StopReason::Crashed));
    assert_eq!(host.logs().stops()[0].slot, StopSlot::Node(node));
    host.restart(node).unwrap();
    assert_eq!(stopped(&host), None, "a new instance");

    let _failed = frame(&mut host, node, &theme, 300.0);
    assert_eq!(stopped(&host), Some(StopReason::Crashed));
    assert!(host.graph_mut().remove(node));
    host.step(Timestamp(9)).unwrap();
    assert_eq!(stopped(&host), None, "no instance is left");
}

#[test]
fn a_failed_panels_notice_gives_the_reason_that_the_stops_list_gives() {
    let (mut host, window) = panel_host("panel-reason");
    let theme = Theme::new(Mode::Dark);
    let node = host
        .add_panel("test.panel", failing("trap"), window)
        .unwrap();
    // The instance ran out of fuel in an update, and then traps in a message.
    let record = host.links[&node].link.stop_record().clone();
    record.note_error(&achart_host::PluginError::OutOfFuel);
    let shown = frame(&mut host, node, &theme, 300.0);
    assert_eq!(shown.as_deref(), Some("failed: test.panel ran too long"));
    let why = StopReason::RanTooLong;
    assert_eq!(host.logs().stops()[0].stopped.reason, why, "in the list");
    assert_eq!(host.panel_failure(node), Some(("test.panel", why)));
}

#[test]
fn a_hung_view_fails_the_panel_and_a_restart_builds_it_again() {
    let (mut host, window) = panel_host("panel-deadline");
    // The View measures text until something stops it.
    let node = host
        .add_panel("test.panel", failing("spin"), window)
        .unwrap();
    host.watch_views();
    assert!(host.view_watch.is_some(), "watching");
    host.tick_during_views(HUNG_VIEW_TICKS);
    let theme = Theme::new(Mode::Dark);
    assert_eq!(
        frame(&mut host, node, &theme, 300.0).unwrap(),
        "failed: test.panel ran too long"
    );
    assert!(host.panel_failed(node));
    assert_eq!(host.panel_viewed(node), None);
    let ignored = host
        .panel_input(node, press(Point::new(20.0, 20.0)))
        .unwrap();
    assert!(
        !ignored.used && !ignored.redraw,
        "a failed panel takes no input"
    );
    let hosted = host.links.get(&node).unwrap().panel.as_ref().unwrap();
    assert!(hosted.watched, "its Views had the watch's deadline");
    assert_eq!(
        hosted.panel.failed(),
        Some(achart_host::PluginError::DeadlineExceeded),
        "the watch stopped it, not its fuel"
    );
    assert_eq!(
        logged(&host),
        [
            (
                LogLevel::Error,
                Some(node),
                "Stopped: ran too long".to_owned()
            ),
            (
                LogLevel::Warn,
                Some(node),
                "a View ran past its deadline of 2000 ms".to_owned()
            ),
        ],
        "the log says why"
    );
    host.view_watch = None;
    host.restart(node).unwrap();
    assert!(!host.panel_failed(node), "a new instance");
    let plain = NodeDescription {
        kind: "test.panel".into(),
        settings: no_settings(),
        settings_version: 1,
    };
    host.replace(node, plain).unwrap();
    assert_eq!(frame(&mut host, node, &theme, 300.0).unwrap(), "Clicks");
    assert_eq!(
        messages(&host, node),
        [1, 1, 0],
        "the new panel gets a Theme first, in its new meter"
    );
}

#[test]
fn an_input_that_fails_the_panel_asks_for_a_redraw_to_show_its_notice() {
    let (mut host, window) = panel_host("panel-input-trap");
    let node = host
        .add_panel("test.panel", failing("trap"), window)
        .unwrap();
    let handled = host.panel_input(node, press(Point::new(1.0, 1.0))).unwrap();
    assert!(handled.redraw && !handled.used, "{handled:?}");
    assert!(host.panel_failed(node));
}

#[test]
fn the_host_measures_its_own_text() {
    let (host, _) = panel_host("panel-measurer");
    let run = achart_draw::text::Run {
        content: "Restart",
        size: 14.0,
        font: achart_draw::Font::Token(FontToken::Ui),
        weight: achart_draw::Weight::Token(WeightToken::Text),
    };
    assert!(host.measurer().measure(&run).advance > 0.0);
}

#[test]
fn only_a_loaded_panel_plugin_opens_as_a_panel() {
    let (mut host, window) = panel_host("panel-refused");
    let counter = add(&mut host, "achart-test-plugin-counter");
    let kind = host.graph().description(counter).unwrap().kind.clone();
    assert!(matches!(
        host.add_panel(&kind, no_settings(), window),
        Err(DesktopError::NotAPanel(id)) if id == kind
    ));
    assert!(matches!(
        host.add_panel("test.nothing", no_settings(), window),
        Err(DesktopError::UnknownPlugin(_))
    ));
    assert!(matches!(
        host.add_panel("test.panel", no_settings(), WindowId(77)),
        Err(DesktopError::Settings(StackError::Owner(_)))
    ));
    assert_eq!(host.panel_title(counter), None, "not a panel");
    assert!(!host.panel_failed(counter));
    assert!(host.meter(counter).is_some(), "a plugin node's meter");
}

#[test]
fn setting_a_trust_mark_never_triggers_or_changes_panel_theme_or_view_messages() {
    let (mut host, window) = panel_host("panel-trust-boundary");
    let node = host.add_panel("test.panel", no_settings(), window).unwrap();
    let theme = Theme::new(Mode::Dark);
    let before = PanelTheme::of(&theme, host.measure_generation());
    assert_eq!(
        frame(&mut host, node, &theme, 300.0).unwrap(),
        "Clicks",
        "initial panel view succeeds"
    );
    assert_eq!(
        messages(&host, node),
        [1, 1, 0],
        "panel received one Theme and one View"
    );

    let mark = TrustMark::new("◆", Color::rgb(0x0d, 0x94, 0x88)).unwrap();
    host.set_trust_mark(Some(mark));
    let after = PanelTheme::of(&theme, host.measure_generation());
    assert_eq!(after, before, "PanelTheme carries no trust mark");
    assert_eq!(
        frame(&mut host, node, &theme, 300.0).unwrap(),
        "Clicks",
        "cached view stays valid"
    );
    assert_eq!(
        messages(&host, node),
        [0, 0, 0],
        "changing the trust mark sends no Theme or View to panels"
    );
}

#[test]
fn installed_names_a_panel_as_its_manifest_does() {
    use achart_abi::commands::Commands;
    use achart_abi::manifest::{Role, SECTION, StaticManifest};

    const NAMED: StaticManifest = StaticManifest {
        id: "panel.watchlist",
        version: "0.1.0",
        roles: &[Role::Panel],
        permissions: &[],
        name: Some("Watchlist"),
        ..StaticManifest::BLANK
    };
    const UNNAMED: StaticManifest = StaticManifest {
        id: "test.unnamed",
        name: None,
        ..NAMED
    };
    let mut host = host(&empty_folder("panel-installed-names"));
    let module = wasm("achart-test-plugin-panel");
    for manifest in [
        crate::install::fixtures::encoded!(NAMED),
        crate::install::fixtures::encoded!(UNNAMED),
    ] {
        let bytes = achart_host::with_section(&module, SECTION, &manifest).unwrap();
        host.load_plugin(&bytes, &[]).unwrap();
    }
    let installed = host.installed(&Commands::default(), &crate::Keymap::default(), &[]);
    let names: Vec<_> = installed
        .panels
        .iter()
        .map(|panel| (panel.plugin.as_str(), panel.name.as_str()))
        .collect();
    assert_eq!(
        names,
        [
            ("panel.watchlist", "Watchlist"),
            ("test.unnamed", "test.unnamed")
        ]
    );
}

#[test]
fn a_panel_built_anew_starts_without_a_connection_for_orders() {
    let (mut host, window) = panel_host("panel-orders-anew");
    let node = host.add_panel("test.panel", no_settings(), window).unwrap();
    // It says whether the panel had no such connection. What the user holds down is kept beside it.
    let connects = |host: &Host| {
        let hosted = host.links.get(&node).unwrap().panel.as_ref().unwrap();
        hosted.panel.connect_orders(7)
    };
    assert!(connects(&host));
    assert!(!connects(&host), "it has that one");
    host.restart(node).unwrap();
    assert!(connects(&host), "a restart");
    assert!(host.graph_mut().remove(node));
    host.step(Timestamp(1)).unwrap();
    assert!(host.undo().unwrap().is_step());
    assert!(connects(&host), "a panel that came back, under its old id");
}
