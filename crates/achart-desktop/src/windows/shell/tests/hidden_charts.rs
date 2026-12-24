//! A chart the shell hides never has the keyboard, and no key acts on it (#1119).

use achart_abi::shell::ShellCall;
use achart_draw::input::NamedKey;

use super::super::follow_answer;
use super::calls::{act, attach_price_series, show_close};
use super::chart_places::pixel;
use super::plain::ctrl_shift_f12;
use super::view_data::{TRENDLINE, app_with_trendline};
use super::*;
use crate::InspectedObject;

impl App {
    fn press_key(&mut self, key: WindowKey, named: NamedKey) -> bool {
        self.input(key, &key_press(Key::Named(named))).used
    }

    /// Draws a line that ends inside the chart at `x`, and leaves it selected.
    fn draw_line(&mut self, key: WindowKey, x: f32) {
        self.host.set_active_tool(Some(TRENDLINE)).unwrap();
        assert!(self.input(key, &press(x, 130.0)).used);
        assert!(self.input(key, &release(x + 100.0, 200.0)).used);
    }

    /// The charts with a drawing, one entry a drawing.
    fn drawn_on(&self) -> Vec<ChartId> {
        let drawings = self.host.graph().drawings();
        drawings
            .map(|(_, drawing)| drawing.placement.chart)
            .collect()
    }

    /// The symbol of each chart.
    fn symbols(&self, charts: [ChartId; 2]) -> [String; 2] {
        charts.map(|chart| self.host.graph().chart(chart).unwrap().symbol.clone())
    }

    /// Clicks the shell's tab of the chart of `symbol`, which shows it alone, and draws.
    fn show_alone(&mut self, key: WindowKey, symbol: &str) {
        let commands = self.draw(key);
        let mut labels = labels(&commands).into_iter();
        // The tab also has the readout, if the chart has a series.
        let tab = labels.find(|(text, _)| text.starts_with(symbol));
        let (_, at) = tab.unwrap();
        self.input(key, &press(at.x, at.y));
        self.input(key, &release(at.x, at.y));
        self.draw(key);
        let shown = self.windows.window(key).unwrap().chart_areas(SIZE);
        assert_eq!(shown.len(), 1, "{symbol} alone");
    }

    /// Gives the keyboard to `chart` with the shell's own call.
    fn shell_names(&mut self, key: WindowKey, chart: ChartId) {
        let call = ShellCall::KeyboardTarget {
            window: WindowId(key.0),
            target: KeyboardTarget::Chart(chart),
        };
        act(self, call).unwrap();
    }

    /// Does what the host does with a View that shows the charts, or only something else.
    fn answer_view(&mut self, key: WindowKey, charts: bool) {
        let items = arranged(
            Vec::new(),
            charts.then_some(rect(0.0, 0.0, 800.0, 400.0)),
            None,
        );
        let window = self.windows.open.get_mut(&key).unwrap();
        follow_answer(&mut self.host, WindowId(key.0), window, Some(items));
    }
}

/// An app with a line drawn in each of a window's two charts, the left one with the keyboard,
/// and both lines selected.
fn two_drawn_charts(test: &str) -> (App, WindowKey, ChartId, ChartId) {
    let mut app = app_with_trendline(test);
    let (key, left, right) = app.two_charts();
    let walk = attach_price_series(&mut app, left);
    show_close(&mut app, right, walk);
    app.draw(key);
    app.draw_line(key, 500.0);
    app.draw_line(key, 100.0);
    assert_eq!(app.drawn_on(), [right, left]);
    assert_eq!(app.focus(key), Some(left));
    (app, key, left, right)
}

#[test]
fn keys_and_commands_go_to_the_chart_the_shell_shows_alone() {
    let (mut app, key, left, right) = two_drawn_charts("shell-hidden-keys");
    app.show_alone(key, "ETH");
    assert_eq!(app.focus(key), Some(right));
    assert_eq!(app.keyboard(key), Some(KeyboardTarget::Chart(right)));

    // What the symbol picker and the app's other commands do: they act on the focus.
    let chart = app.focus(key).unwrap();
    app.windows
        .set_symbol(&mut app.host, key, chart, "SOL")
        .unwrap();
    assert_eq!(app.symbols([left, right]), ["BTC", "SOL"]);

    assert!(app.press_key(key, NamedKey::Delete));
    assert_eq!(app.drawn_on(), [left], "the line of the shown chart went");
    app.press_key(key, NamedKey::Delete);
    assert_eq!(app.drawn_on(), [left], "nobody sees the other one");

    app.click(key, "All");
    app.draw(key);
    assert_eq!(app.focus(key), Some(right), "it stays there");
    assert_eq!(app.keyboard(key), Some(KeyboardTarget::Chart(right)));
}

#[test]
fn a_panel_with_the_keyboard_keeps_it_and_the_shown_chart_is_next() {
    let (mut app, key, left, right) = two_drawn_charts("shell-hidden-panel");
    let node = app.panel(key);
    let panel = KeyboardTarget::Panel(node_number(node));
    app.draw(key);
    app.windows
        .set_keyboard_target(&mut app.host, key, panel)
        .unwrap();
    app.show_alone(key, "ETH");
    assert_eq!(app.keyboard(key), Some(panel));
    assert_eq!(app.focus(key), Some(right), "what commands act on");
    app.press_key(key, NamedKey::Delete);
    assert_eq!(app.drawn_on(), [right, left], "the panel took the key");

    app.windows.close_panel(&mut app.host, key, node).unwrap();
    app.draw(key);
    assert_eq!(app.keyboard(key), Some(KeyboardTarget::Chart(right)));
    assert!(app.press_key(key, NamedKey::Delete));
    assert_eq!(app.drawn_on(), [left]);
}

#[test]
fn closing_a_hidden_chart_that_had_the_keyboard_gives_it_to_no_other_hidden_one() {
    let mut app = App::new("shell-hidden-closed", true);
    let (key, left, right) = app.two_charts();
    let beside = Beside {
        next_to: right,
        direction: Direction::LeftToRight,
        place: Place::After,
    };
    let third = app
        .windows
        .split(&mut app.host, key, beside, new_chart("SOL"))
        .unwrap();
    app.windows
        .set_keyboard_target(&mut app.host, key, KeyboardTarget::Chart(right))
        .unwrap();
    app.show_alone(key, "SOL");
    app.windows.close_chart(&mut app.host, key, right).unwrap();
    assert_eq!(app.focus(key), Some(third), "not the first of the layout");
    app.draw(key);
    app.click(key, "All");
    app.draw(key);
    assert_eq!(app.keyboard(key), Some(KeyboardTarget::Chart(third)));
    assert_ne!(third, left);
}

#[test]
fn closing_the_chart_shown_alone_gives_no_hidden_chart_the_keyboard() {
    let (mut app, key, left, right) = two_drawn_charts("shell-alone-closed");
    app.show_alone(key, "ETH");
    app.windows.close_chart(&mut app.host, key, right).unwrap();
    // The shell hasn't answered yet, so the window still shows the chart that is gone.
    assert_eq!(app.focus(key), None);
    app.press_key(key, NamedKey::Delete);
    assert_eq!(app.drawn_on(), [left]);
    app.host.take_shell_inputs();
    app.draw(key);
    assert_eq!(app.focus(key), Some(left));
    assert_eq!(app.keyboard(key), Some(KeyboardTarget::Chart(left)));
    assert_eq!(app.host.take_shell_inputs(), [], "the shell never had it");
}

#[test]
fn commands_act_on_the_chart_the_shell_is_about_to_show() {
    let (mut app, key, left, right) = two_drawn_charts("shell-hidden-target");
    app.show_alone(key, "ETH");
    app.shell_names(key, left);
    // In the same press, a command like the symbol picker reads the focus.
    assert_eq!(app.focus(key), Some(left));
    assert!(!app.press_key(key, NamedKey::Delete));
    assert_eq!(app.drawn_on(), [right, left], "nobody sees it yet");

    app.answer_view(key, true);
    assert_eq!(app.keyboard(key), Some(KeyboardTarget::Chart(left)));
    assert!(app.press_key(key, NamedKey::Delete));
    assert_eq!(app.drawn_on(), [right]);
}

#[test]
fn a_chart_the_shell_names_but_does_not_show_never_gets_the_keyboard() {
    let mut app = App::new("shell-hidden-unanswered", true);
    let (key, left, right) = app.two_charts();
    app.show_alone(key, "ETH");
    app.shell_names(key, left);
    app.draw(key);
    let kept = KeyboardTarget::Chart(right);
    assert_eq!(app.focus(key), Some(right));
    assert_eq!(app.keyboard(key), Some(kept));
    assert_eq!(app.asked(key).active, Some(right), "the shell knows");
    assert_eq!(app.asked(key).keyboard, kept);
    app.click(key, "All");
    app.draw(key);
    assert_eq!(app.keyboard(key), Some(kept), "the request is over");
}

#[test]
fn a_shell_that_hides_all_charts_hears_that_the_one_it_names_has_the_keyboard() {
    let mut app = App::new("shell-search", true);
    let (key, left, right) = app.two_charts();
    app.draw(key);
    app.answer_view(key, false);
    assert_eq!(app.view(key).keyboard, KeyboardTarget::Shell);
    assert_eq!(app.view(key).active, None);

    app.shell_names(key, right);
    let named = KeyboardTarget::Chart(right);
    let view = app.view(key);
    assert_eq!((view.active, view.keyboard), (Some(right), named));
    app.answer_view(key, true);
    assert_eq!(app.keyboard(key), Some(named));

    // It goes on hiding them, so it has the keyboard again.
    app.answer_view(key, false);
    app.shell_names(key, left);
    app.answer_view(key, false);
    assert_eq!(app.keyboard(key), Some(KeyboardTarget::Shell));
    app.answer_view(key, true);
    assert_eq!(app.keyboard(key), Some(named));
}

#[test]
fn something_else_that_takes_the_keyboard_ends_the_shells_request() {
    let mut app = App::new("shell-hidden-overtaken", true);
    let (key, left, right) = app.two_charts();
    let node = app.panel(key);
    app.show_alone(key, "ETH");
    let area = app.windows.window(key).unwrap().area(right, SIZE).unwrap();
    let at = (pixel(area.x.start) + 40.0, 200.0);

    app.shell_names(key, left);
    app.input(key, &press(at.0, at.1));
    app.input(key, &release(at.0, at.1));
    assert_eq!(app.focus(key), Some(right), "by a click");

    app.shell_names(key, left);
    app.input(key, &touch(TouchPhase::Started, 1, at.0, at.1));
    app.input(key, &touch(TouchPhase::Ended, 1, at.0, at.1));
    assert_eq!(app.focus(key), Some(right), "by a tap");

    app.shell_names(key, left);
    app.windows
        .focus_panel(&mut app.host, key, Some(node))
        .unwrap();
    assert_eq!(app.focus(key), Some(right), "by a panel");

    app.shell_names(key, left);
    app.windows.close_chart(&mut app.host, key, left).unwrap();
    assert_eq!(app.focus(key), Some(right), "the chart is gone");
}

#[test]
fn the_plain_window_ends_the_shells_request() {
    let mut app = App::new("shell-hidden-plain", true);
    let (key, left, right) = app.two_charts();
    app.show_alone(key, "ETH");
    app.shell_names(key, left);
    app.input(key, &ctrl_shift_f12(KeyState::Pressed));
    assert_eq!(app.focus(key), Some(right));
}

#[test]
fn the_chart_shown_alone_has_the_keyboard_again_after_the_plain_window() {
    let mut app = App::new("shell-hidden-plain-back", true);
    let (key, left, right) = app.two_charts();
    app.show_alone(key, "ETH");
    app.input(key, &ctrl_shift_f12(KeyState::Pressed));
    app.input(key, &key_press(Key::Named(NamedKey::Escape)));
    app.draw(key);
    app.input(key, &press(60.0, 200.0));
    app.input(key, &release(60.0, 200.0));
    assert_eq!(app.focus(key), Some(left), "the plain window shows both");
    app.click(key, "Return");
    app.draw(key);
    assert_eq!(app.focus(key), Some(right));
    app.click(key, "All");
    app.draw(key);
    assert_eq!(app.keyboard(key), Some(KeyboardTarget::Chart(right)));
}

#[test]
fn keyboard_inspect_looks_at_the_chart_shown_alone() {
    let mut app = App::new("shell-hidden-inspect", true);
    let (key, left, right) = app.two_charts();
    app.show_alone(key, "ETH");
    // Back from the plain window, before the next draw, the layout's focus is still the other one.
    app.input(key, &ctrl_shift_f12(KeyState::Pressed));
    app.input(key, &key_press(Key::Named(NamedKey::Escape)));
    app.draw(key);
    app.input(key, &press(60.0, 200.0));
    app.input(key, &release(60.0, 200.0));
    assert_eq!(app.focus(key), Some(left));
    app.click(key, "Return");
    let (_, found) = app.inspect_focused(key).unwrap();
    let InspectedObject::Chart { chart, .. } = found.object else {
        panic!("{:?}", found.object);
    };
    assert_eq!(chart, right);
}

#[test]
fn a_window_without_the_systems_keyboard_tells_who_has_it_once_it_is_back() {
    let gained = Event::Text(TextEvent::FocusGained);
    let lost = Event::Text(TextEvent::FocusLost);
    let mut app = App::new("shell-inactive-lent", true);
    let (key, left, _) = app.two_charts();
    let node = app.panel(key);
    app.draw(key);
    app.host.take_shell_inputs();
    app.windows.set_focused(&mut app.host, key, false);
    app.answer_view(key, false);
    assert_eq!(app.keyboard(key), Some(KeyboardTarget::Shell));
    assert_eq!(app.host.take_shell_inputs(), [], "not yet");
    app.windows.set_focused(&mut app.host, key, true);
    assert_eq!(app.host.take_shell_inputs(), [gained]);

    app.windows.set_focused(&mut app.host, key, false);
    assert_eq!(app.host.take_shell_inputs(), [lost]);
    app.answer_view(key, true);
    assert_eq!(app.keyboard(key), Some(KeyboardTarget::Chart(left)));
    app.inputs(node);
    app.windows
        .focus_panel(&mut app.host, key, Some(node))
        .unwrap();
    assert_eq!(app.inputs(node), 0, "a panel hears of it later too");
    app.windows.set_focused(&mut app.host, key, true);
    assert_eq!(app.inputs(node), 1);
    app.windows.set_focused(&mut app.host, key, false);
    assert_eq!(app.inputs(node), 1);
    app.windows.focus_panel(&mut app.host, key, None).unwrap();
    assert_eq!(app.inputs(node), 0, "it heard already");
    assert_eq!(app.host.take_shell_inputs(), [], "it lost it only once");
}

#[test]
fn the_shell_has_the_keyboard_while_the_window_shows_no_chart() {
    let gained = Event::Text(TextEvent::FocusGained);
    let lost = Event::Text(TextEvent::FocusLost);
    let (mut app, key, left, right) = two_drawn_charts("shell-no-chart-shown");
    app.host.take_shell_inputs();
    app.answer_view(key, false);
    assert_eq!(app.focus(key), None);
    assert_eq!(app.keyboard(key), Some(KeyboardTarget::Shell));
    app.press_key(key, NamedKey::Delete);
    assert_eq!(app.drawn_on(), [right, left], "nobody sees them");
    let delete = Event::Input(key_press(Key::Named(NamedKey::Delete)));
    assert_eq!(app.host.take_shell_inputs(), [gained.clone(), delete]);

    app.answer_view(key, true);
    let kept = Some(KeyboardTarget::Chart(left));
    assert_eq!(app.keyboard(key), kept, "the chart that had it");
    assert_eq!(app.host.take_shell_inputs(), [lost]);

    // A shell that asks for the keyboard meanwhile keeps it.
    app.answer_view(key, false);
    app.windows
        .set_keyboard_target(&mut app.host, key, KeyboardTarget::Shell)
        .unwrap();
    app.answer_view(key, true);
    assert_eq!(app.keyboard(key), Some(KeyboardTarget::Shell));
    assert_eq!(app.host.take_shell_inputs(), [gained]);
}
