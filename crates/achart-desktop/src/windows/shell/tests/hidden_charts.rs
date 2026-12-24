//! A chart the shell hides never has the keyboard, and no key acts on it (#1119).

use achart_draw::input::NamedKey;

use super::super::{follow_items, lend_shell_keys};
use super::calls::{attach_price_series, show_close};
use super::view_data::{TRENDLINE, app_with_trendline};
use super::*;

impl App {
    fn keyboard(&self, key: WindowKey) -> Option<KeyboardTarget> {
        self.windows.window(key).unwrap().keyboard_target()
    }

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

    /// Does what the host does with a View that shows the charts, or only something else.
    fn answer_view(&mut self, key: WindowKey, charts: bool) {
        let items = arranged(
            Vec::new(),
            charts.then_some(rect(0.0, 0.0, 800.0, 400.0)),
            None,
        );
        let window = self.windows.open.get_mut(&key).unwrap();
        follow_items(&mut self.host, WindowId(key.0), window, items);
        lend_shell_keys(&mut self.host, WindowId(key.0), window);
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
fn a_chart_that_is_closed_while_another_is_shown_alone_never_has_the_keyboard() {
    let mut app = App::new("shell-hidden-closed", true);
    let (key, left, right) = app.two_charts();
    app.show_alone(key, "ETH");
    app.windows.close_chart(&mut app.host, key, left).unwrap();
    assert_eq!(app.focus(key), Some(right));
    app.draw(key);
    assert_eq!(app.keyboard(key), Some(KeyboardTarget::Chart(right)));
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
fn a_hidden_chart_gets_the_keyboard_the_shell_gives_it_once_it_is_shown() {
    let mut app = App::new("shell-hidden-target", true);
    let (key, left, right) = app.two_charts();
    app.show_alone(key, "ETH");
    app.windows
        .set_keyboard_target(&mut app.host, key, KeyboardTarget::Chart(left))
        .unwrap();
    assert_eq!(app.focus(key), Some(right), "not while it is hidden");
    app.click(key, "All");
    app.draw(key);
    assert_eq!(app.focus(key), Some(left));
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
