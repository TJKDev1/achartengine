//! Tests of Inspect on what a window draws besides its charts: panels, the shell's drawings
//! and the lines between the charts (ADR 0093).

use achart_abi::shell::KeyboardTarget;
use achart_chart::Part;
use achart_core::{ChartId, NodeId};
use achart_draw::Color;
use achart_draw::Point;
use achart_draw::input::{Input, Key, KeyEvent, KeyState, Modifiers, NamedKey};
use achart_draw::theme::{ColorToken, Layer, LengthToken, Origin, Token};
use achart_host::read_manifest;

use super::super::{Arranged, Frame};
use super::{App, SIZE, rect};
use crate::host::tests::{form_swatch, wasm};
use crate::keymap::ReservedAction;
use crate::tests::empty_folder;
use crate::{
    Appearance, InspectedObject, InspectedSetting, Inspection, LayerTarget, ModeSetting,
    PlacedPanel, ShellEffect, Subject, TargetScope, ThemeFiles, ThemeOptions, ThemeStack, Variant,
    WindowKey,
};
use achart_abi::shell::{Item, ShellViewed};
use achart_draw::Command;

impl App {
    fn inspect(&mut self, key: WindowKey, point: Point) -> Option<Inspection> {
        self.windows
            .inspect(&mut self.host, (key, SIZE), point, &self.theme)
            .unwrap()
    }

    /// Opens the form panel in the window `key`, its swatch in `swatch`.
    fn form(&mut self, key: WindowKey, swatch: &str) -> NodeId {
        let wasm = wasm("achart-test-plugin-form");
        let manifest = read_manifest(&wasm).unwrap();
        self.host.load_plugin(&wasm, &manifest.permissions).unwrap();
        self.windows
            .open_panel(&mut self.host, key, "test.form", form_swatch(swatch))
            .unwrap()
    }

    /// Where the window `key` shows the panel `node`.
    fn placed(&self, key: WindowKey, node: NodeId) -> PlacedPanel {
        let window = self.windows.window(key).unwrap();
        let shown = window.shown_panels();
        shown
            .into_iter()
            .find(|placed| placed.node == node)
            .unwrap()
    }
}

/// The tokens of `found`, without their layers.
fn tokens(found: &Inspection) -> Vec<Token> {
    found.tokens.iter().map(|token| token.token).collect()
}

#[test]
fn a_panel_pixel_names_the_panel_its_token_and_the_setting_that_painted_it() {
    let mut app = App::new("inspect-panel", true);
    let (key, _) = app.chart_window();
    let node = app.form(key, "{color.series-2}");
    app.draw(key);
    let placed = app.placed(key, node);
    let area = placed.area;
    let form = InspectedObject::Panel {
        node,
        plugin: "test.form".into(),
    };

    let swatch = Point::new(area.x + area.width - 4.0, area.y + area.height - 4.0);
    let found = app.inspect(key, swatch).unwrap();
    assert_eq!(found.object, form, "the swatch");
    assert_eq!(tokens(&found), [Token::Color(ColorToken::Series2)]);
    let token = found.tokens.first().unwrap();
    assert_eq!((token.origin, token.layer.as_deref()), (Origin::Base, None));
    let own = LayerTarget {
        plugin: "test.form".into(),
        scope: TargetScope::Node(node),
        variant: Variant::All,
    };
    assert_eq!(
        found.settings,
        [InspectedSetting {
            subject: Subject::Node(node),
            field: "swatch".into(),
            source: Some(own.clone()),
            setters: vec![own],
        }],
        "the panel's own layer"
    );

    // Left of the swatch, under the form's rows, only the panel's surface is drawn.
    let surface = Point::new(area.x + area.width - 20.0, area.y + area.height - 4.0);
    let found = app.inspect(key, surface).unwrap();
    assert_eq!(found.object, form, "the surface");
    assert_eq!(
        tokens(&found),
        [Token::Color(ColorToken::surface(placed.step))],
        "the surface of the panel's step"
    );
    assert!(found.settings.is_empty(), "no setting paints the surface");
}

#[test]
fn a_panel_token_names_the_windows_theme_layer() {
    let mut app = App::new("inspect-panel-window-theme", true);
    let (key, _) = app.chart_window();
    let node = app.form(key, "{color.series-2}");
    let folder = empty_folder("inspect-panel-window-theme-stack");
    let files = ThemeFiles::beside(&folder.join("preferences.toml"), None);
    let appearance = Appearance {
        mode: ModeSetting::Dark,
        ..Appearance::default()
    };
    let stack = ThemeStack::build(&appearance, &files, ThemeOptions::default());
    app.windows.set_theme(stack);
    let mut window = Layer::new("w");
    window.set(ColorToken::Series2, Color::rgb(3, 4, 5));
    app.windows
        .set_window_theme(&mut app.host, key, window)
        .unwrap();
    app.draw(key);
    let area = app.placed(key, node).area;
    let swatch = Point::new(area.x + area.width - 4.0, area.y + area.height - 4.0);
    let found = app.inspect(key, swatch).unwrap();
    let token = found.tokens.first().unwrap();
    assert_eq!(token.token, Token::Color(ColorToken::Series2));
    assert_eq!(token.layer.as_deref(), Some("This window"));
}

#[test]
fn the_plain_windows_bar_names_nothing_and_its_charts_name_themselves() {
    let mut app = App::new("inspect-plain", true);
    let (key, left, _) = app.two_charts();
    app.host.stop_shell();
    app.draw(key);
    let bar = app
        .windows
        .window(key)
        .unwrap()
        .panel_state
        .plain
        .bar_rect();
    let on_bar = Point::new(bar.x + bar.width - 2.0, bar.y + 2.0);
    assert_eq!(app.inspect(key, on_bar), None, "the host's bar");
    let below = Point::new(100.0, bar.y + bar.height + 100.0);
    let found = app.inspect(key, below).unwrap();
    assert!(
        matches!(found.object, InspectedObject::Chart { chart, .. } if chart == left),
        "{:?}",
        found.object
    );
}

#[test]
fn a_shell_pixel_names_the_shell_and_its_token() {
    let mut app = App::new("inspect-shell", true);
    let (key, _) = app.chart_window();
    app.draw(key);
    // The bar along the top, right of its tabs and buttons.
    let found = app.inspect(key, Point::new(500.0, 2.0)).unwrap();
    assert_eq!(
        found.object,
        InspectedObject::Shell {
            plugin: "test.shell".into()
        }
    );
    assert_eq!(tokens(&found), [Token::Color(ColorToken::Surface1)]);
    assert!(found.settings.is_empty());
}

#[test]
fn a_point_between_two_charts_names_the_divider_and_its_tokens() {
    let mut app = App::new("inspect-divider", false);
    let (key, left, _) = app.two_charts();
    app.draw(key);
    let window = app.windows.window(key).unwrap();
    let edge = window.area(left, SIZE).unwrap().x.max();
    #[expect(clippy::cast_possible_truncation, reason = "a window's pixels")]
    let on_divider = Point::new(edge as f32, 200.0);
    let found = app.inspect(key, on_divider).unwrap();
    assert_eq!(found.object, InspectedObject::ChartDividers);
    assert_eq!(
        tokens(&found),
        [
            Token::Color(ColorToken::Border),
            Token::Length(LengthToken::ThinLineWidth)
        ]
    );
    assert!(found.settings.is_empty());
}

#[test]
fn the_hosts_title_bar_controls_name_nothing() {
    let mut app = App::new("inspect-title-bar", true);
    let (key, _) = app.chart_window();
    app.windows
        .set_title_bar(key, Some(rect(100.0, 0.0, 400.0, 30.0)))
        .unwrap();
    app.draw(key);
    let shells = app.windows.title_bar_shells_rect(key).unwrap();
    let on_shells = Point::new(shells.x + 1.0, shells.y + 1.0);
    assert_eq!(app.inspect(key, on_shells), None, "the Shells button");
}

#[test]
fn the_plain_windows_open_dropdown_names_nothing_over_the_charts() {
    let mut app = App::new("inspect-plain-dropdown", true);
    let (key, chart) = app.chart_window();
    assert!(app.windows.open_shells_menu(&mut app.host, key));
    app.draw(key);
    assert!(app.windows.shells_menu_open(key));
    let state = &app.windows.window(key).unwrap().panel_state.plain;
    let (dropdown, bar) = (state.popover_rect().unwrap(), state.bar_rect());
    let on_dropdown = Point::new(dropdown.x + 2.0, dropdown.y + dropdown.height - 2.0);
    assert!(
        on_dropdown.y > bar.y + bar.height,
        "the dropdown reaches over the charts"
    );
    assert_eq!(app.inspect(key, on_dropdown), None, "the host's dropdown");
    let below = Point::new(on_dropdown.x, dropdown.y + dropdown.height + 20.0);
    let found = app.inspect(key, below).unwrap();
    assert!(
        matches!(found.object, InspectedObject::Chart { chart: found_chart, .. } if found_chart == chart),
        "{:?}",
        found.object
    );
}

#[test]
fn the_charts_lie_where_the_first_item_that_shows_them_is() {
    let mut app = App::new("inspect-charts-twice", true);
    let (key, chart) = app.chart_window();
    app.draw(key);
    let content = rect(0.0, 0.0, 800.0, 400.0);
    let charts = Item::Charts {
        area: content,
        chart: None,
        legend: None,
        header_width: None,
        by_chart: Vec::new(),
    };
    let over_charts = rect(100.0, 100.0, 50.0, 50.0);
    let viewed = ShellViewed {
        items: vec![
            charts.clone(),
            Item::Drawing {
                step: 1,
                commands: vec![Command::FillRects {
                    color: ColorToken::Surface1.into(),
                    rects: vec![over_charts],
                }],
                regions: Vec::new(),
            },
            // The window draws the charts once, at the first item, so this one shows nothing.
            charts,
        ],
        text_area: None,
    };
    let frame = Frame {
        content,
        title_bar: None,
    };
    let window = app.windows.open.get_mut(&key).unwrap();
    window.panel_state.shell.arranged = Some(Arranged::new(viewed, 1, frame));
    let on_drawing = app.inspect(key, Point::new(120.0, 120.0)).unwrap();
    assert_eq!(
        on_drawing.object,
        InspectedObject::Shell {
            plugin: "test.shell".into()
        },
        "the drawing over the charts"
    );
    let beside = app.inspect(key, Point::new(300.0, 300.0)).unwrap();
    assert!(
        matches!(beside.object, InspectedObject::Chart { chart: found, .. } if found == chart),
        "{:?}",
        beside.object
    );
}

#[test]
fn inspecting_leaves_the_windows_next_list_as_it_was() {
    let mut app = App::new("inspect-draws-the-same", true);
    let (key, _, _) = app.two_charts();
    let node = app.form(key, "{color.series-2}");
    // The second draw has the panel's title from its first View.
    app.draw(key);
    let before = app.draw(key);
    let area = app.placed(key, node).area;
    let on_bar = Point::new(500.0, 2.0);
    let on_swatch = Point::new(area.x + area.width - 4.0, area.y + area.height - 4.0);
    let on_chart = Point::new(100.0, 200.0);
    for point in [on_bar, on_swatch, on_chart] {
        assert!(app.inspect(key, point).is_some(), "{point:?}");
    }
    assert_eq!(app.draw(key), before);
}

/// Shift+F10 going down.
fn shift_f10() -> Input {
    Input::Key(KeyEvent {
        key: Key::Named(NamedKey::F10),
        unmodified: Key::Named(NamedKey::F10),
        state: KeyState::Pressed,
        modifiers: Modifiers {
            shift: true,
            ..Modifiers::NONE
        },
    })
}

#[test]
fn menu_and_shift_f10_ask_the_app_to_inspect_and_reach_no_panel() {
    let mut app = App::new("inspect-chord", true);
    let (key, _) = app.chart_window();
    let node = app.form(key, "{color.accent}");
    app.draw(key);
    app.windows
        .focus_panel(&mut app.host, key, Some(node))
        .unwrap();
    let _focus_gained = app.host.meter(node).unwrap().take_panel();
    for input in [
        shift_f10(),
        super::key_press(Key::Named(NamedKey::ContextMenu)),
    ] {
        let routed = app.input(key, &input);
        assert!(routed.used);
        assert_eq!(
            app.windows.take_shell_effects(),
            [ShellEffect::Reserved {
                window: key,
                action: ReservedAction::Inspect,
            }]
        );
    }
    let usage = app.host.meter(node).unwrap().take_panel();
    assert_eq!(
        usage.map_or(0, |usage| usage.inputs.count),
        0,
        "the panel never saw it"
    );
}

impl App {
    /// What keyboard Inspect finds in the window `key`, and where.
    pub(super) fn inspect_focused(&mut self, key: WindowKey) -> Option<(Point, Inspection)> {
        let theme = self.theme.clone();
        self.windows
            .inspect_focused(&mut self.host, (key, SIZE), &theme)
            .unwrap()
    }

    /// One pixel inside the top left corner of the chart `chart` in the window `key`.
    fn chart_corner(&self, key: WindowKey, chart: ChartId) -> Point {
        let window = self.windows.window(key).unwrap();
        let area = window.area(chart, SIZE).unwrap();
        #[expect(clippy::cast_possible_truncation, reason = "a window's pixels")]
        Point::new(area.x.min() as f32 + 1.0, area.y.min() as f32 + 1.0)
    }
}

#[test]
fn keyboard_inspect_names_the_chart_with_the_keyboard_beside_a_divider() {
    let mut app = App::new("inspect-focused-chart", true);
    let (key, left, right) = app.two_charts();
    app.draw(key);
    for chart in [left, right] {
        app.windows
            .set_keyboard_target(&mut app.host, key, KeyboardTarget::Chart(chart))
            .unwrap();
        assert_eq!(app.focus(key), Some(chart));
        let (point, found) = app.inspect_focused(key).unwrap();
        assert_eq!(
            found.object,
            InspectedObject::Chart {
                chart,
                part: Part::Background,
            },
            "{chart:?}, not the divider on its left edge"
        );
        assert_eq!(point, app.chart_corner(key, chart));
    }
}

#[test]
fn keyboard_inspect_names_the_panel_with_the_keyboard() {
    let mut app = App::new("inspect-focused-panel", true);
    let (key, _) = app.chart_window();
    let node = app.form(key, "{color.accent}");
    app.draw(key);
    app.windows
        .focus_panel(&mut app.host, key, Some(node))
        .unwrap();
    app.draw(key);
    let (point, found) = app.inspect_focused(key).unwrap();
    assert_eq!(
        found.object,
        InspectedObject::Panel {
            node,
            plugin: "test.form".into(),
        }
    );
    let area = app.placed(key, node).area;
    assert_eq!(point, Point::new(area.x + 1.0, area.y + 1.0));
}

#[test]
fn keyboard_inspect_looks_at_the_middle_of_a_focused_text_field() {
    let mut app = App::new("inspect-focused-field", true);
    let (key, _) = app.chart_window();
    let node = app.form(key, "{color.accent}");
    app.draw(key);
    // A press in the form's Name field gives it the keyboard and a text field.
    let name = app.label(key, "Name");
    let in_field = Point::new(name.x + 120.0, name.y);
    app.input(key, &super::press(in_field.x, in_field.y));
    app.input(key, &super::release(in_field.x, in_field.y));
    app.draw(key);
    let field = app.windows.text_area(&app.host, key).unwrap().field;
    let (point, found) = app.inspect_focused(key).unwrap();
    assert_eq!(
        found.object,
        InspectedObject::Panel {
            node,
            plugin: "test.form".into(),
        }
    );
    let middle = Point::new(field.x + field.width / 2.0, field.y + field.height / 2.0);
    assert_eq!(point, middle);
}

#[test]
fn keyboard_inspect_names_nothing_while_the_shell_has_the_keyboard_without_a_field() {
    let mut app = App::new("inspect-focused-shell", true);
    let (key, _) = app.chart_window();
    app.draw(key);
    app.windows
        .set_keyboard_target(&mut app.host, key, KeyboardTarget::Shell)
        .unwrap();
    assert_eq!(app.inspect_focused(key), None);
}
