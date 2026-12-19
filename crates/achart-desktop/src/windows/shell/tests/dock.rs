//! Tests of the T10 shell `achart-test-plugin-dock` in the desktop host (DESIGN §10, #21): it
//! docks the watchlist beside each window's charts, saves its layout in `workspace.json`, and
//! brings the layout back after it traps and restarts or is swapped out and back.

use std::fs;
use std::path::Path;

use achart_chart::ChartView;
use achart_draw::input::{Input, Key, KeyEvent, KeyState, Modifiers};
use achart_draw::theme::{Mode, Theme};
use achart_draw::{Command, Point, Rect};
use achart_host::{Commands, ShellFailure, read_manifest};

use super::{App, clip, moved, press, release, texts};
use crate::host::tests::{host, wasm};
use crate::keymap::PrimaryModifier;
use crate::tests::empty_folder;
use crate::{
    CommandRun, Host, KeyOverrides, Keymap, Owner, ShellChoice, ShellContext, WindowKey, Windows,
};

/// The id of the T10 shell.
const DOCK: &str = "test.dock";

/// The dock's width before the user drags the divider.
const DOCK_WIDTH: f32 = 240.0;

/// The height of the tests' windows, `SIZE`'s.
const HEIGHT: f32 = 400.0;

/// The width of the divider's region.
const GRIP: f32 = 8.0;

/// A host with the watchlist and the T10 shell loaded, and the windows of an app on it.
fn loaded(test: &str) -> App {
    let mut host = host(&empty_folder(test));
    for package in ["achart-test-plugin-watchlist", "achart-test-plugin-dock"] {
        let wasm = wasm(package);
        let manifest = read_manifest(&wasm).unwrap();
        host.load_plugin(&wasm, &manifest.permissions).unwrap();
    }
    let windows = Windows::new(host.bus());
    App {
        host,
        windows,
        theme: Theme::new(Mode::Dark),
    }
}

/// [`loaded`], with the T10 shell started and told what's installed.
fn with_dock_shell(test: &str) -> App {
    let mut app = loaded(test);
    app.host.start_shell(DOCK, None, &app.theme, None).unwrap();
    app.host
        .shell_installed(&Commands::default(), &Keymap::default(), &[]);
    app
}

/// The watchlist's area in the window, if the shell docks it. A panel draws in a clip moved to
/// its area, and the toolbar, the charts and the host's marks and bar draw unmoved.
fn dock_area(app: &mut App, key: WindowKey) -> Option<Rect> {
    let commands = app.draw(key);
    let mut moved = commands
        .iter()
        .filter(|command| matches!(command, Command::Clip { .. }))
        .map(clip)
        .filter(|(offset, _, _)| *offset != Point::new(0.0, 0.0));
    let docked = moved.next().map(|(offset, area, _)| Rect {
        x: offset.x,
        y: offset.y,
        ..area
    });
    assert!(moved.next().is_none(), "{commands:#?}");
    docked
}

/// The middle of the divider of a dock `width` wide in an 800-pixel window.
fn divider_x(width: f32) -> f32 {
    800.0 - width - GRIP / 2.0
}

/// Draws the window, as a frame does, then drags the divider of a dock `from` wide by `by`
/// pixels.
fn drag(app: &mut App, key: WindowKey, from: f32, by: f32) {
    app.draw(key);
    let x = divider_x(from);
    app.input(key, &press(x, 200.0));
    app.input(key, &moved(x + by, 200.0));
    app.input(key, &release(x + by, 200.0));
}

/// Opens the watchlist in a new window of one chart with the toolbar's button.
fn window_with_watchlist(app: &mut App) -> WindowKey {
    let (key, _) = app.chart_window();
    app.draw(key);
    app.click(key, "Watchlist");
    key
}

/// Swaps the shell for `choice`, as the app does when the user changes its setting.
fn swap(app: &mut App, choice: &ShellChoice) {
    let theme = app.theme.clone();
    let commands = Commands::default();
    let keymap = Keymap::default();
    let context = ShellContext::new(&theme, &commands, &keymap, &[]);
    app.host.swap_shell(choice, &context).unwrap();
    app.windows.follow_shell(&app.host);
}

/// Opens the workspace in `folder` on `host` and restores its windows.
fn reopen(host: &mut Host, windows: &mut Windows, folder: &Path) {
    let opened = host.open_workspace(folder).unwrap();
    windows
        .restore(host.graph(), &opened.windows, |_, _, _| ChartView::new())
        .unwrap();
}

#[test]
fn the_toolbar_opens_and_closes_the_watchlist_and_the_divider_resizes_the_dock() {
    let mut app = with_dock_shell("dock-toolbar");
    let (key, _) = app.chart_window();
    assert_eq!(dock_area(&mut app, key), None, "no watchlist yet");
    app.click(key, "Watchlist");
    assert_eq!(
        app.windows.window(key).unwrap().panels().len(),
        1,
        "the button opens the watchlist, which the shell docks"
    );
    let bar = app.label(key, "Watchlist").y;
    let area = dock_area(&mut app, key).unwrap();
    assert_eq!(
        (area.x, area.width, area.y + area.height),
        (800.0 - DOCK_WIDTH, DOCK_WIDTH, HEIGHT)
    );
    assert!(area.y > bar, "the dock is below the toolbar");
    drag(&mut app, key, DOCK_WIDTH, -60.0);
    let wider = dock_area(&mut app, key).unwrap();
    assert_eq!((wider.x, wider.width), (500.0, 300.0));
    app.click(key, "Watchlist");
    assert!(app.windows.window(key).unwrap().panels().is_empty());
    assert_eq!(dock_area(&mut app, key), None);
}

#[test]
fn the_shells_chord_hides_the_dock_and_shows_it_again() {
    let mut app = with_dock_shell("dock-key");
    let key = window_with_watchlist(&mut app);
    let keymap = Keymap::new(
        &Commands::default(),
        &app.host.bus().commands(),
        &KeyOverrides::default(),
    );
    let primary = match keymap.primary() {
        PrimaryModifier::Control => Modifiers {
            control: true,
            shift: true,
            ..Modifiers::NONE
        },
        PrimaryModifier::Meta => Modifiers {
            meta: true,
            shift: true,
            ..Modifiers::NONE
        },
    };
    let chord = KeyEvent {
        key: Key::Character("D".into()),
        unmodified: Key::Character("d".into()),
        state: KeyState::Pressed,
        modifiers: primary,
    };
    let command = keymap.command_for(&chord).unwrap().clone();
    assert_eq!(command.owner, Owner::Plugin(DOCK.into()));
    assert_eq!(command.command, "toggle-dock");
    // As the app does, the key goes to the window first, and on to the keymap when nothing
    // there uses it.
    let press_chord = |app: &mut App| {
        let routed = app.input(key, &Input::Key(chord.clone()));
        assert!(
            !routed.used,
            "the chart and the shell leave the chord to the keymap"
        );
        let run = app.windows.run_command(&mut app.host, key, &command);
        assert_eq!(run.unwrap(), CommandRun::Shell { redraw: true });
    };
    press_chord(&mut app);
    assert_eq!(dock_area(&mut app, key), None, "hidden");
    assert_eq!(
        app.windows.window(key).unwrap().panels().len(),
        1,
        "the watchlist stays open"
    );
    press_chord(&mut app);
    let shown = dock_area(&mut app, key).unwrap();
    assert_eq!((shown.x, shown.width), (800.0 - DOCK_WIDTH, DOCK_WIDTH));
}

#[test]
fn the_layout_saves_in_the_workspace_and_comes_back_on_open() {
    let mut app = with_dock_shell("dock-save");
    let key = window_with_watchlist(&mut app);
    drag(&mut app, key, DOCK_WIDTH, -60.0);
    let folder = empty_folder("dock-save-workspace");
    app.host
        .save_workspace(&folder, &app.windows.saved())
        .unwrap();
    let json = fs::read_to_string(folder.join("workspace.json")).unwrap();
    assert!(
        json.contains(r#""test.dock": "0000964301""#),
        "300 pixels wide and shown: {json}"
    );
    let mut reopened = loaded("dock-save-reopened");
    reopen(&mut reopened.host, &mut reopened.windows, &folder);
    let state = reopened.host.shell_state(DOCK).map(<[u8]>::to_vec);
    reopened
        .host
        .start_shell(DOCK, state, &reopened.theme, None)
        .unwrap();
    reopened
        .host
        .shell_installed(&Commands::default(), &Keymap::default(), &[]);
    let area = dock_area(&mut reopened, key).unwrap();
    assert_eq!((area.x, area.width), (500.0, 300.0));
}

#[test]
fn a_shell_that_traps_leaves_every_window_its_charts_and_restart_brings_the_layout_back() {
    let mut app = with_dock_shell("dock-trap");
    let (first, _, _) = app.two_charts();
    app.draw(first);
    app.click(first, "Watchlist");
    let (second, _, _) = app.two_charts();
    drag(&mut app, first, DOCK_WIDTH, -60.0);
    assert!(app.host.save_shell_state());
    assert!(app.windows.shell_command(&mut app.host, first, "trap"));
    assert!(matches!(
        app.host.shell_failure(),
        Some(ShellFailure::Trapped(_))
    ));
    for key in [first, second] {
        let shown = texts(&app.draw(key));
        assert!(shown.contains(&format!("{DOCK} stopped")), "{shown:?}");
        assert!(shown.contains(&"Restart".to_owned()), "{shown:?}");
        assert!(shown.contains(&"Charts".to_owned()), "{shown:?}");
    }
    assert_eq!(
        dock_area(&mut app, first),
        None,
        "the plain window shows the charts' tab"
    );
    for key in [first, second] {
        assert!(app.has_divider(key), "the layout of two charts shows");
    }
    app.click(first, "Restart");
    assert_eq!(app.host.shell_failure(), None);
    let area = dock_area(&mut app, first).unwrap();
    assert_eq!((area.x, area.width), (500.0, 300.0));
    assert!(app.shows(second, "Watchlist"), "the toolbar is back");
    assert!(app.has_divider(second));
}

#[test]
fn swapping_to_no_shell_and_back_restores_the_dock() {
    let mut app = with_dock_shell("dock-swap");
    let key = window_with_watchlist(&mut app);
    drag(&mut app, key, DOCK_WIDTH, -60.0);
    swap(&mut app, &ShellChoice::None);
    assert_eq!(app.host.shell(), None);
    let plain = texts(&app.draw(key));
    assert!(
        plain.contains(&"Charts".to_owned()),
        "the plain bar: {plain:?}"
    );
    assert!(
        plain.iter().all(|text| !text.ends_with("stopped")),
        "no notice for None: {plain:?}"
    );
    assert_eq!(dock_area(&mut app, key), None);
    assert_eq!(
        app.host.shell_state(DOCK),
        Some([0, 0, 0x96, 0x43, 1].as_slice()),
        "300 pixels wide and shown"
    );
    swap(&mut app, &ShellChoice::Plugin(DOCK.into()));
    let area = dock_area(&mut app, key).unwrap();
    assert_eq!((area.x, area.width), (500.0, 300.0));
}
