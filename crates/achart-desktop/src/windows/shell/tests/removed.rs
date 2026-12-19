//! Tests of what a window offers once the user removed a plugin: the empty state of a chart
//! that lacks it, and the host bar's Plugins entry with the shell stopped (#693).

use achart_chart::testing::{AXIS, PANE, rows};
use achart_core::{ChartId, Placement, Series, Timestamp};
use achart_draw::input::{Key, KeyEvent, KeyState, Modifiers};
use achart_series::Histogram;

use super::{App, moved, press, release, texts};
use crate::ShellEffect;

const GONE: &str = "test.gone";

/// Adds a series of kind `kind` on `chart`, reading a source of five rows.
fn add_series(app: &mut App, kind: &str, chart: ChartId) {
    let graph = app.host.graph_mut();
    let source = rows(graph, (0..5).map(|row| row * 10).collect()).unwrap();
    graph.step(Timestamp(0)).unwrap();
    let settings =
        achart_abi::SettingsCodec::encode(&Histogram::SETTINGS.defaults().with("column", "close"))
            .unwrap();
    graph
        .add_series(Series {
            kind: kind.into(),
            settings,
            inputs: vec![source.output(0)],
            owner: None,
            placements: vec![Placement {
                chart,
                pane: PANE,
                axis: AXIS,
            }],
        })
        .unwrap();
}

#[test]
fn a_chart_whose_series_kind_is_missing_offers_restore() {
    let mut app = App::new("removed-empty-state", false);
    let (key, chart) = app.chart_window();
    add_series(&mut app, GONE, chart);

    let drawn = app.draw(key);
    let shown = texts(&drawn);
    assert!(
        shown.contains(&format!("{GONE} missing")),
        "the chart names what it lacks, which the user never removed: {shown:?}"
    );
    let buttons = app.windows.empty_state_buttons(key);
    assert_eq!(buttons.len(), 1, "one Restore button");
    let (button, plugin) = &buttons[0];
    assert_eq!(plugin, GONE);
    let centre = (
        button.x + button.width / 2.0,
        button.y + button.height / 2.0,
    );
    let routed = app.input(key, &press(centre.0, centre.1));
    assert!(routed.used, "the button takes the press");
    let _ = app.input(key, &release(centre.0, centre.1));
    assert_eq!(
        app.windows.take_shell_effects(),
        vec![ShellEffect::RestorePlugin {
            window: key,
            plugin: GONE.into(),
        }]
    );

    app.host
        .add_native_series(GONE, || Box::new(Histogram))
        .unwrap();
    let drawn = app.draw(key);
    assert!(
        !texts(&drawn).contains(&"Restore".to_owned()),
        "a chart that draws has no empty state"
    );
    assert!(app.windows.empty_state_buttons(key).is_empty());
    let _ = app.input(key, &press(centre.0, centre.1));
    assert!(
        app.windows.take_shell_effects().is_empty(),
        "no stale button"
    );
}

#[test]
fn the_plain_bar_offers_plugins_and_passes_the_plugins_chord_with_the_shell_stopped() {
    let mut app = App::new("removed-plain-plugins", true);
    let (key, _) = app.chart_window();
    app.host.stop_shell();
    let drawn = app.draw(key);
    let plugins = super::labels(&drawn)
        .into_iter()
        .find_map(|(text, at)| (text == "Plugins").then_some(at))
        .unwrap_or_else(|| panic!("no Plugins in {:?}", texts(&drawn)));
    let _ = app.input(key, &press(plugins.x, plugins.y));
    let _ = app.input(key, &release(plugins.x, plugins.y));
    assert_eq!(
        app.windows.take_shell_effects(),
        vec![ShellEffect::PluginManager]
    );

    // The app binds ⇧⌘X (Ctrl+Shift+X elsewhere) to its plugins command; nothing in the window
    // may use the key, so it reaches the app's keymap.
    for modifiers in [
        Modifiers {
            shift: true,
            meta: true,
            ..Modifiers::NONE
        },
        Modifiers {
            shift: true,
            control: true,
            ..Modifiers::NONE
        },
    ] {
        let chord = achart_draw::input::Input::Key(KeyEvent {
            key: Key::Character("X".into()),
            unmodified: Key::Character("x".into()),
            state: KeyState::Pressed,
            modifiers,
        });
        assert!(
            !app.input(key, &chord).used,
            "{modifiers:?} goes to the keymap"
        );
    }
}

#[test]
fn a_divider_drag_over_the_restore_button_stays_a_drag() {
    let mut app = App::new("removed-divider-drag", false);
    let (key, left, _) = app.two_charts();
    add_series(&mut app, GONE, left);
    let _drawn = app.draw(key);
    let (button, _) = app.windows.empty_state_buttons(key)[0].clone();
    let centre_y = button.y + button.height / 2.0;

    let _grab = app.input(key, &press(400.0, centre_y));
    assert!(
        app.windows.window(key).unwrap().divider_drag.is_some(),
        "the press on the divider starts a drag"
    );
    let over = button.x + button.width / 2.0;
    let _drag = app.input(key, &moved(over, centre_y));
    let _drop = app.input(key, &release(over, centre_y));
    assert!(
        app.windows.window(key).unwrap().divider_drag.is_none(),
        "releasing over the button ends the drag"
    );
    assert!(
        app.windows.take_shell_effects().is_empty(),
        "the drag never presses Restore"
    );
}

#[test]
fn the_pointer_leaving_over_the_button_is_no_press() {
    let mut app = App::new("removed-left", false);
    let (key, chart) = app.chart_window();
    add_series(&mut app, GONE, chart);
    let _drawn = app.draw(key);
    let (button, _) = app.windows.empty_state_buttons(key)[0].clone();
    let left = achart_chart::testing::pointer(
        achart_draw::input::PointerAction::Left,
        button.x + 1.0,
        button.y + 1.0,
    );
    assert!(
        app.windows.empty_state_input(key, &left).is_none(),
        "leaving the window over the button goes on to the chart"
    );
}
