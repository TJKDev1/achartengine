//! Tests of the plugin manager's bundled rows: each confirm level, Undo, Restore, Restore
//! defaults and refreshing the rows (#693).

use std::time::Duration;

use achart_chart::testing::{leaves, pointer};
use achart_draw::input::{
    Button, Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, PointerAction, TextEvent,
    TouchEvent, TouchPhase, WheelDelta, WheelEvent,
};
use achart_draw::text::{Measure, Metrics, Run};
use achart_draw::theme::{ColorToken, LengthToken, Theme, WeightToken};
use achart_draw::{Command, Point, Rect, Weight};
use achart_view::{ControlId, Target};

use super::super::super::describe::describe;
use super::super::super::layout::tests::{center_of, measure, on_panel, outside_the_column, texts};
use super::super::tests::{bundled, later};
use super::super::{
    BundledRow, BundledState, ConfirmLevel, ManagerRequest, ManagerResponse, PluginManager,
};
use super::{CANCEL, CONFIRM, INSTALL, RESTORE_DEFAULTS, UNDO, details_control, row_control};
use crate::LogicalSize;
use achart_host::manifest::Permission;

fn window() -> LogicalSize<u32> {
    LogicalSize::new(800, 900)
}

fn candles(confirm: ConfirmLevel) -> BundledRow {
    BundledRow {
        name: "Candles".into(),
        usage: "4 charts".into(),
        effects: vec![
            "Bars leave all 4 charts".into(),
            "New charts draw no bars".into(),
        ],
        confirm,
        ..bundled("app.candles", &[], true)
    }
}

fn manager(row: BundledRow) -> PluginManager {
    PluginManager::new(&[]).with_bundled(vec![row])
}

fn has(manager: &PluginManager, id: ControlId) -> bool {
    let screen = manager.draw(&Theme::default(), window(), measure());
    screen
        .controls
        .iter()
        .any(|shape| shape.target == Target::Control(id))
}

fn shown(manager: &PluginManager) -> Vec<String> {
    let screen = manager.draw(&Theme::default(), window(), measure());
    texts(&screen).into_iter().map(str::to_owned).collect()
}

fn click(manager: &mut PluginManager, id: ControlId) -> ManagerResponse {
    let theme = Theme::default();
    let screen = manager.draw(&theme, window(), measure());
    let press = pointer(
        PointerAction::Pressed(Button::Primary),
        center_of(&screen, id).x,
        center_of(&screen, id).y,
    );
    manager.input(&press, later(), &theme, window(), measure())
}

fn type_text(manager: &mut PluginManager, text: &str) -> ManagerResponse {
    let event = TextEvent::Commit(text.into());
    manager.text(&event, &Theme::default(), window(), measure())
}

fn key(manager: &mut PluginManager, named: NamedKey) -> ManagerResponse {
    let event = Input::Key(KeyEvent {
        key: Key::Named(named),
        unmodified: Key::Named(named),
        state: KeyState::Pressed,
        modifiers: Modifiers::default(),
    });
    manager.input(&event, later(), &Theme::default(), window(), measure())
}

fn removed(row: BundledRow) -> BundledRow {
    BundledRow {
        state: BundledState::Removed,
        ..row
    }
}

#[test]
fn a_row_shows_its_name_kind_use_and_whether_it_is_required() {
    let manager = manager(candles(ConfirmLevel::None));
    let shown = shown(&manager);
    for text in [
        "Candles",
        "Series · 4 charts",
        "Required",
        "Remove",
        "Restore defaults",
    ] {
        assert!(shown.iter().any(|s| s == text), "{text:?} in {shown:?}");
    }
}

#[test]
fn removing_without_confirm_asks_at_once_and_offers_undo() {
    let mut manager = manager(candles(ConfirmLevel::None));
    let response = click(&mut manager, row_control(0));
    assert_eq!(
        response.request,
        Some(ManagerRequest::RemoveBundled("app.candles".into())),
        "Remove asks the app at once"
    );
    manager.set_bundled(vec![removed(candles(ConfirmLevel::None))]);
    let after = shown(&manager);
    assert!(
        after.iter().any(|s| s == "Removed Candles"),
        "toast: {after:?}"
    );
    assert_eq!(
        after.iter().filter(|s| *s == "Undo").count(),
        2,
        "the row and the toast offer Undo: {after:?}"
    );
    assert_eq!(
        click(&mut manager, UNDO).request,
        Some(ManagerRequest::RestoreBundled("app.candles".into())),
        "the toast's Undo restores it"
    );
    assert!(!has(&manager, UNDO), "the toast goes with its Undo");
    assert!(
        shown(&manager).iter().any(|s| s == "Restore"),
        "the row offers Restore once Undo is gone"
    );
}

#[test]
fn the_rows_undo_restores_and_ends_the_toast() {
    let mut manager = manager(candles(ConfirmLevel::None));
    let _asked = click(&mut manager, row_control(0));
    manager.set_bundled(vec![removed(candles(ConfirmLevel::None))]);
    assert_eq!(
        click(&mut manager, row_control(0)).request,
        Some(ManagerRequest::RestoreBundled("app.candles".into()))
    );
    assert!(!has(&manager, UNDO), "the toast goes too");
}

#[test]
fn asking_turns_the_row_into_a_one_line_confirmation() {
    let mut manager = manager(candles(ConfirmLevel::Ask));
    let response = click(&mut manager, row_control(0));
    assert_eq!(response.request, None, "Remove only asks");
    let shown = shown(&manager);
    assert!(
        shown.iter().any(|s| s == "Bars leave all 4 charts"),
        "the first effect line: {shown:?}"
    );
    assert!(
        !shown.iter().any(|s| s == "New charts draw no bars"),
        "only the first"
    );
    assert_eq!(click(&mut manager, CANCEL).request, None, "Cancel");
    assert!(!has(&manager, CONFIRM), "Cancel closes the confirmation");

    let _again = click(&mut manager, row_control(0));
    assert_eq!(
        click(&mut manager, CONFIRM).request,
        Some(ManagerRequest::RemoveBundled("app.candles".into())),
        "Remove in the confirmation asks the app"
    );
}

#[test]
fn a_rows_name_and_subtitle_stay_in_place_when_it_asks() {
    // The real font, because it is wider at a heavier weight.
    let places = |manager: &PluginManager| {
        let screen = manager.draw(&Theme::default(), window(), measure());
        ["Candles", "Series · 4 charts"].map(|text| text_at(&screen.commands, text))
    };
    let mut manager = manager(candles(ConfirmLevel::Ask));
    let listed = places(&manager);
    let _asked = click(&mut manager, row_control(0));
    assert!(has(&manager, CONFIRM), "the row asks");
    assert_eq!(places(&manager), listed);
}

/// Where `commands` draw `text`, which they do once, and at which weight.
fn text_at(commands: &[Command], text: &str) -> (Point, Weight) {
    let mut found = Vec::new();
    for command in leaves(commands) {
        if let Command::Text {
            content,
            origin,
            weight,
            ..
        } = command
            && content == text
        {
            found.push((*origin, *weight));
        }
    }
    assert_eq!(found.len(), 1, "{text:?} once");
    found[0]
}

#[test]
fn typing_the_name_exactly_is_the_only_way_to_remove() {
    let mut manager = manager(candles(ConfirmLevel::TypeName));
    let _opened = click(&mut manager, row_control(0));
    let warning = shown(&manager);
    for text in [
        "Remove Candles?",
        "Bars leave all 4 charts",
        "New charts draw no bars",
        "Type",
    ] {
        assert!(warning.iter().any(|s| s == text), "{text:?} in {warning:?}");
    }
    assert!(!has(&manager, CONFIRM), "Remove waits for the name");

    assert!(
        type_text(&mut manager, "Cand").redraw,
        "the field takes text"
    );
    assert!(
        shown(&manager).iter().any(|s| s == "Cand"),
        "the field shows what was typed"
    );
    assert!(!has(&manager, CONFIRM), "a prefix isn't the name");
    assert_eq!(
        key(&mut manager, NamedKey::Enter).request,
        None,
        "nor is Enter"
    );

    assert!(type_text(&mut manager, "les").redraw);
    assert!(
        has(&manager, CONFIRM),
        "the exact name enables Remove: {:?}",
        shown(&manager)
    );
    assert_eq!(
        key(&mut manager, NamedKey::Enter).request,
        Some(ManagerRequest::RemoveBundled("app.candles".into())),
        "Enter removes once the name matches"
    );
}

#[test]
fn the_typed_name_must_match_case_and_all() {
    let mut manager = manager(candles(ConfirmLevel::TypeName));
    let _opened = click(&mut manager, row_control(0));
    let _typed = type_text(&mut manager, "candles");
    assert!(!has(&manager, CONFIRM), "lower case isn't the name");
    let _typed = type_text(&mut manager, " ");
    assert!(!has(&manager, CONFIRM), "nor is the name with more");

    assert!(key(&mut manager, NamedKey::Escape).redraw, "Escape cancels");
    let _opened = click(&mut manager, row_control(0));
    assert!(
        !shown(&manager).iter().any(|s| s == "candles "),
        "a new confirmation starts empty"
    );
    let _typed = type_text(&mut manager, "Candles");
    assert_eq!(
        click(&mut manager, CONFIRM).request,
        Some(ManagerRequest::RemoveBundled("app.candles".into())),
        "a click on Remove removes too"
    );
}

#[test]
fn a_removed_row_restores_and_the_footer_restores_every_row() {
    let mut manager = manager(removed(candles(ConfirmLevel::TypeName)));
    assert_eq!(
        click(&mut manager, row_control(0)).request,
        Some(ManagerRequest::RestoreBundled("app.candles".into())),
        "Restore needs no confirmation"
    );
    assert_eq!(
        click(&mut manager, RESTORE_DEFAULTS).request,
        Some(ManagerRequest::RestoreDefaults)
    );
}

#[test]
fn refreshing_keeps_an_open_confirmation_and_drops_a_stale_one() {
    let mut manager = manager(candles(ConfirmLevel::Ask));
    let _opened = click(&mut manager, row_control(0));
    manager.set_bundled(vec![candles(ConfirmLevel::Ask)]);
    assert!(has(&manager, CONFIRM), "still confirming a loaded plugin");
    manager.set_bundled(vec![removed(candles(ConfirmLevel::Ask))]);
    assert!(
        !has(&manager, CONFIRM),
        "a removed plugin has nothing to confirm"
    );

    let mut manager = manager_none_removed();
    manager.set_bundled(vec![candles(ConfirmLevel::None)]);
    assert!(!has(&manager, UNDO), "a restored plugin drops its toast");
}

fn manager_none_removed() -> PluginManager {
    let mut manager = manager(candles(ConfirmLevel::None));
    let _removed = click(&mut manager, row_control(0));
    manager.set_bundled(vec![removed(candles(ConfirmLevel::None))]);
    assert!(has(&manager, UNDO), "toast after removing");
    manager
}

#[test]
fn enter_confirms_a_one_line_confirmation() {
    let mut manager = manager(candles(ConfirmLevel::Ask));
    let _opened = click(&mut manager, row_control(0));
    assert_eq!(
        key(&mut manager, NamedKey::Enter).request,
        Some(ManagerRequest::RemoveBundled("app.candles".into()))
    );
}

#[test]
fn a_refused_removal_shows_no_toast() {
    let mut manager = manager(candles(ConfirmLevel::None));
    let _asked = click(&mut manager, row_control(0));
    assert!(
        !has(&manager, UNDO),
        "no toast until the app says the plugin is removed"
    );
    manager.set_bundled(vec![candles(ConfirmLevel::None)]);
    assert!(!has(&manager, UNDO), "nor after it refused");
}

#[test]
fn asking_about_an_installed_plugin_closes_a_bundled_confirmation() {
    let mut manager = manager(candles(ConfirmLevel::TypeName));
    let _opened = click(&mut manager, row_control(0));
    manager.confirm_removal("test.feed", &[]);
    assert!(
        !type_text(&mut manager, "x").redraw,
        "the hidden field takes no text"
    );
    assert!(key(&mut manager, NamedKey::Escape).redraw);
    assert_eq!(
        *manager.stage(),
        super::super::ManagerStage::List,
        "one Escape leaves the visible question"
    );
    assert!(
        !shown(&manager).iter().any(|s| s == "Type Candles"),
        "the bundled confirmation doesn't come back"
    );
}

#[test]
fn the_manager_controls_have_distinct_ids() {
    let mut ids = vec![
        super::super::REMOVE_ANYWAY,
        super::super::KEEP,
        super::super::CLOSE,
        RESTORE_DEFAULTS,
        UNDO,
        CANCEL,
        CONFIRM,
        super::FIELD,
        super::super::row_ids(0).0,
        row_control(0),
    ];
    let count = ids.len();
    ids.sort_by_key(|ControlId(id)| *id);
    ids.dedup();
    assert_eq!(ids.len(), count, "no two controls share an id");
    let last_installed = super::super::row_ids(1_000_000).1;
    assert!(
        last_installed.0 < row_control(0).0,
        "a million installed rows stay below the bundled ids"
    );
}

#[test]
fn a_row_tags_network_access_and_its_name_lists_every_grant() {
    let kraken = BundledRow {
        name: "Kraken".into(),
        granted: vec![
            Permission::Net(vec!["api.kraken.com".into()]),
            Permission::Storage,
        ],
        ..bundled("app.kraken", &[], false)
    };
    let mut manager = manager(kraken);
    let shown_before = shown(&manager);
    assert!(
        shown_before.iter().any(|s| s == "Network"),
        "{shown_before:?}"
    );
    assert!(
        !shown_before.iter().any(|s| s == "Required"),
        "only a required row says so"
    );
    let grant = describe(&Permission::Storage).summary;
    assert!(!shown_before.contains(&grant), "grants start hidden");
    let _shown = click(&mut manager, details_control(0));
    assert!(
        shown(&manager).contains(&grant),
        "a click on the name lists them"
    );
    let _hidden = click(&mut manager, details_control(0));
    assert!(
        !shown(&manager).contains(&grant),
        "a second click hides them"
    );
}

#[test]
fn the_heading_asks_to_install_and_the_cross_closes() {
    let mut manager = manager(candles(ConfirmLevel::None));
    assert_eq!(
        click(&mut manager, INSTALL).request,
        Some(ManagerRequest::Install)
    );
    assert_eq!(
        click(&mut manager, super::super::CLOSE).request,
        Some(ManagerRequest::Close)
    );
}

#[test]
fn only_enter_confirms_a_one_line_confirmation() {
    let mut manager = manager(candles(ConfirmLevel::Ask));
    let _opened = click(&mut manager, row_control(0));
    assert_eq!(
        key(&mut manager, NamedKey::Tab).request,
        None,
        "Tab doesn't remove"
    );
    assert!(has(&manager, CONFIRM), "the confirmation stays open");
}

#[test]
fn a_removed_row_says_removed_and_how_it_was_used() {
    let mut line = removed(candles(ConfirmLevel::None));
    line.usage = "was not used".into();
    let shown = shown(&manager(line));
    assert!(
        shown.iter().any(|s| s == "Removed · was not used"),
        "{shown:?}"
    );
    let mut unused = removed(candles(ConfirmLevel::None));
    unused.usage = String::new();
    assert!(
        shown_of_one(unused).iter().any(|s| s == "Removed"),
        "with no usage, Removed alone"
    );
}

fn shown_of_one(row: BundledRow) -> Vec<String> {
    shown(&manager(row))
}

#[test]
fn the_row_being_confirmed_has_a_bar_and_a_faint_fill() {
    let bar = Theme::default().length(LengthToken::SelectedRowMarkWidth);
    let bars = |manager: &PluginManager| -> Vec<Rect> {
        let screen = manager.draw(&Theme::default(), window(), measure());
        let mut bars = Vec::new();
        for command in leaves(&screen.commands) {
            if let Command::FillRects { rects, .. } = command {
                bars.extend(rects.iter().filter(|rect| (rect.width - bar).abs() < 0.01));
            }
        }
        bars
    };
    let mut manager = manager(candles(ConfirmLevel::Ask));
    assert_eq!(bars(&manager), [], "no row is highlighted at first");
    let _opened = click(&mut manager, row_control(0));
    let [bar] = bars(&manager)[..] else {
        panic!("one bar, beside the asking row");
    };
    let fill = hover_fill(&manager, window()).expect("a fill behind the asking row");
    let edges = [fill.x - bar.x, fill.y - bar.y, fill.height - bar.height];
    assert!(
        edges.iter().all(|gap| gap.abs() < 0.01),
        "{fill:?}, {bar:?}"
    );
}

#[test]
fn a_click_on_the_typed_field_gives_it_the_keyboard_again() {
    let mut manager = manager(candles(ConfirmLevel::TypeName));
    let _opened = click(&mut manager, row_control(0));
    let _typed = type_text(&mut manager, "C");
    let _tab = key(&mut manager, NamedKey::Tab);
    let _ignored = type_text(&mut manager, "x");
    assert!(
        shown(&manager).iter().any(|s| s == "C"),
        "after Tab the field takes no text: {:?}",
        shown(&manager)
    );
    let theme = Theme::default();
    let screen = manager.draw(&theme, window(), measure());
    let field = screen.field.expect("the field is in view").rect;
    let point = Point::new(field.x + field.width - 2.0, field.y + field.height / 2.0);
    for action in [
        PointerAction::Pressed(Button::Primary),
        PointerAction::Released(Button::Primary),
    ] {
        let event = pointer(action, point.x, point.y);
        let response = manager.input(&event, later(), &theme, window(), measure());
        assert_eq!(
            response.request, None,
            "a click on the field asks for nothing"
        );
    }
    let _typed = type_text(&mut manager, "a");
    assert!(
        shown(&manager).iter().any(|s| s == "Ca"),
        "the click put the caret at the end and the field takes text again: {:?}",
        shown(&manager)
    );
}

fn moved_to(manager: &mut PluginManager, point: Point) -> ManagerResponse {
    let event = pointer(PointerAction::Moved, point.x, point.y);
    manager.input(&event, later(), &Theme::default(), window(), measure())
}

#[test]
fn the_control_under_the_pointer_is_drawn_hovered() {
    let mut manager = manager(candles(ConfirmLevel::Ask));
    let theme = Theme::default();
    let plain = manager.draw(&theme, window(), measure());
    let point = center_of(&plain, row_control(0));
    assert!(moved_to(&mut manager, point).redraw, "onto the button");
    let hovered = manager.draw(&theme, window(), measure());
    assert_ne!(hovered.commands, plain.commands, "it looks different");
    assert_eq!(hovered.controls, plain.controls, "nothing moves");
    let beside = Point::new(point.x + 1.0, point.y);
    assert!(
        !moved_to(&mut manager, beside).redraw,
        "within the button nothing changes"
    );
    let away = Point::new(1.0, 1.0);
    assert!(moved_to(&mut manager, away).redraw, "off the button");
    assert_eq!(manager.draw(&theme, window(), measure()), plain);
}

/// Whether control `id` is drawn with an outline.
fn is_outlined(manager: &PluginManager, id: ControlId) -> bool {
    let screen = manager.draw(&Theme::default(), window(), measure());
    let centre = center_of(&screen, id);
    leaves(&screen.commands).iter().any(|command| {
        let Command::Polyline { stroke, points } = command else {
            return false;
        };
        // A button's outline is around its centre and the card's far from it.
        let near = |point: &Point| (point.x - centre.x).abs() < 60.0;
        stroke.color == on_panel(ColorToken::Border)
            && points.iter().all(near)
            && points.iter().any(|point| point.y < centre.y)
            && points.iter().any(|point| point.y > centre.y)
    })
}

#[test]
fn remove_has_an_outline_only_while_the_pointer_is_over_its_row() {
    let mut second = candles(ConfirmLevel::Ask);
    second.id = "app.line".into();
    second.summary = "Draws prices as a line".into();
    let rows = vec![
        candles(ConfirmLevel::Ask),
        second,
        removed(candles(ConfirmLevel::Ask)),
    ];
    let mut manager = PluginManager::new(&[]).with_bundled(rows);
    let (first, second, third) = (row_control(0), row_control(1), row_control(2));
    let outlined =
        |manager: &PluginManager| [first, second, third].map(|id| is_outlined(manager, id));
    assert_eq!(
        outlined(&manager),
        [false, false, true],
        "Restore keeps its own"
    );

    let theme = Theme::default();
    let plain = manager.draw(&theme, window(), measure());
    let name = center_of(&plain, details_control(1));
    assert!(moved_to(&mut manager, name).redraw);
    assert_eq!(outlined(&manager), [false, true, true]);
    let hovered = manager.draw(&theme, window(), measure());
    assert_eq!(hovered.controls, plain.controls, "nothing moves");
    let above = Point::new(name.x + 200.0, center_of(&plain, first).y);
    assert!(moved_to(&mut manager, above).redraw);
    assert_eq!(outlined(&manager), [true, false, true], "between controls");
    let summary = Point::new(name.x, name.y + 20.0);
    assert!(moved_to(&mut manager, summary).redraw);
    assert_eq!(
        outlined(&manager),
        [false, true, true],
        "the line under a name is part of its row"
    );
    assert!(moved_to(&mut manager, Point::new(1.0, summary.y)).redraw);
    assert_eq!(outlined(&manager), [false, false, true], "beside the card");
}

/// The fill behind the row under the pointer, if one is drawn.
fn hover_fill(manager: &PluginManager, size: LogicalSize<u32>) -> Option<Rect> {
    let screen = manager.draw(&Theme::default(), size, measure());
    let mut fills = Vec::new();
    for command in leaves(&screen.commands) {
        if let Command::FillRects { color, rects } = command
            && *color == on_panel(ColorToken::Hover)
        {
            fills.extend(rects);
        }
    }
    assert!(fills.len() < 2, "{fills:?}");
    fills.first().copied()
}

#[test]
fn the_row_under_the_pointer_has_a_fill_in_a_scrolled_list_too() {
    let low = LogicalSize::new(800, 260);
    let theme = Theme::default();
    let send = |manager: &mut PluginManager, event: &Input| {
        manager.input(event, later(), &theme, low, measure())
    };
    let rows = (0..12).map(|n| BundledRow {
        id: format!("app.row-{n}"),
        ..candles(ConfirmLevel::Ask)
    });
    let mut manager = PluginManager::new(&[]).with_bundled(rows.collect());
    assert_eq!(hover_fill(&manager, low), None);
    let wheel = Input::Wheel(WheelEvent {
        point: Point::new(400.0, 130.0),
        delta: WheelDelta::Pixels { x: 0.0, y: -95.0 },
        modifiers: Modifiers::default(),
    });
    assert!(send(&mut manager, &wheel).redraw);
    let scrolled = manager.draw(&theme, low, measure());
    let row = row_control(5);
    let button = center_of(&scrolled, row);
    let over = pointer(PointerAction::Moved, button.x, button.y);
    assert!(send(&mut manager, &over).redraw);
    let fill = hover_fill(&manager, low).unwrap();
    let middle = fill.y + fill.height / 2.0;
    assert!((middle - button.y).abs() < 1.0, "{fill:?}, {button:?}");
    let on_press = pointer(PointerAction::Pressed(Button::Primary), button.x, button.y);
    assert!(send(&mut manager, &on_press).redraw);
    assert!(
        hover_fill(&manager, low).is_some(),
        "a row that asks has one fill, not a second for the pointer"
    );
}

#[test]
fn a_touch_takes_the_fill_away() {
    let mut manager = manager(candles(ConfirmLevel::Ask));
    let plain = manager.draw(&Theme::default(), window(), measure());
    let name = center_of(&plain, details_control(0));
    assert!(moved_to(&mut manager, name).redraw);
    let fill = hover_fill(&manager, window()).unwrap();
    let border = Theme::default().length(LengthToken::ThinLineWidth);
    let card = manager.draw(&Theme::default(), window(), measure());
    let (_, row) = card.items[0];
    assert_eq!(
        (fill.x, fill.width),
        (row.x + border, row.width - 2.0 * border)
    );
    let finger = Input::Touch(TouchEvent {
        phase: TouchPhase::Started,
        finger: 1,
        point: Point::new(1.0, 1.0),
    });
    let response = manager.input(&finger, later(), &Theme::default(), window(), measure());
    assert!(response.redraw);
    assert_eq!(hover_fill(&manager, window()), None);
}

#[test]
fn every_remove_has_an_outline_after_a_touch() {
    let mut manager = manager(candles(ConfirmLevel::Ask));
    let finger = Input::Touch(TouchEvent {
        phase: TouchPhase::Started,
        finger: 1,
        point: Point::new(1.0, 1.0),
    });
    let touch = |manager: &mut PluginManager| {
        manager.input(&finger, later(), &Theme::default(), window(), measure())
    };
    assert!(touch(&mut manager).redraw);
    assert!(is_outlined(&manager, row_control(0)));
    assert!(!touch(&mut manager).redraw, "a second one changes nothing");
    let _response = key(&mut manager, NamedKey::Enter);
    assert!(
        is_outlined(&manager, row_control(0)),
        "a key hovers neither"
    );
    assert!(moved_to(&mut manager, Point::new(1.0, 1.0)).redraw);
    assert!(
        !is_outlined(&manager, row_control(0)),
        "the pointer is back"
    );
}

#[test]
fn the_card_is_as_tall_as_its_rows_until_the_window_limits_it() {
    let height = |rows: usize| {
        let rows = vec![candles(ConfirmLevel::Ask); rows];
        let manager = PluginManager::new(&[]).with_bundled(rows);
        manager
            .draw(&Theme::default(), window(), measure())
            .frame
            .height
    };
    let row = height(2) - height(1);
    assert!((29.0..32.0).contains(&row), "a row takes {row}");
    assert!((height(4) - height(1) - 3.0 * row).abs() < 0.01);
    let margin = Theme::default().length(LengthToken::LargeSpace);
    #[expect(clippy::cast_precision_loss, reason = "a small window")]
    let limit = window().height as f32 - 2.0 * margin;
    assert!((height(60) - limit).abs() < 0.01, "{}", height(60));
}

#[test]
fn asking_about_dependents_keeps_the_footer_where_the_list_had_it() {
    // Otherwise the second click of a double click on a row's Remove could land on "Remove
    // anyway".
    let mut manager = PluginManager::new(&[]).with_bundled(vec![candles(ConfirmLevel::Ask); 5]);
    let theme = Theme::default();
    let list = manager.draw(&theme, window(), measure());
    let last_row = center_of(&list, row_control(4)).y;
    manager.confirm_removal("app.candles", &[]);
    let asking = manager.draw(&theme, window(), measure());
    assert!(
        (asking.frame.height - list.frame.height).abs() < 0.01,
        "as tall"
    );
    let anyway = center_of(&asking, super::super::REMOVE_ANYWAY).y;
    assert!(anyway > last_row + 20.0, "{anyway} is below {last_row}");
}

/// Measures bold text 8 % wider, as a semibold face is.
struct WideBold;

impl Measure for WideBold {
    fn measure(&self, run: &Run<'_>) -> Metrics {
        let strong = WeightToken::Strong.into();
        let size = if run.weight == strong {
            run.size * 1.08
        } else {
            run.size
        };
        let wide = measure().measure(&Run {
            size,
            ..run.clone()
        });
        let own = measure().measure(run);
        Metrics {
            ascent: own.ascent,
            descent: own.descent,
            ..wide
        }
    }
}

#[test]
fn every_state_fits_a_narrow_window_and_a_wider_bold() {
    let theme = Theme::default();
    for width in [282, 360, 534, 1100] {
        for confirm in [
            ConfirmLevel::None,
            ConfirmLevel::Ask,
            ConfirmLevel::TypeName,
        ] {
            let case = format!("{width} px, {confirm:?}");
            let size = LogicalSize::new(width, 700);
            let mut manager = manager(candles(confirm));
            let list = manager.draw(&theme, size, &WideBold);
            let point = center_of(&list, row_control(0));
            let press = pointer(PointerAction::Pressed(Button::Primary), point.x, point.y);
            let _response = manager.input(&press, later(), &theme, size, &WideBold);
            if confirm == ConfirmLevel::None {
                manager.set_bundled(vec![removed(candles(confirm))]);
            }
            let asked = manager.draw(&theme, size, &WideBold);
            let shows = |id| {
                let mut controls = asked.controls.iter();
                controls.any(|shape| shape.target == Target::Control(id))
            };
            assert_eq!(
                shows(CANCEL),
                confirm != ConfirmLevel::None,
                "{case}: Cancel"
            );
            assert_eq!(
                shows(CONFIRM),
                confirm == ConfirmLevel::Ask,
                "{case}: Remove"
            );
            for screen in [list, asked] {
                assert!(screen.controls.len() > 3, "{case}: controls show");
                let outside = outside_the_column(&screen, &theme, &WideBold);
                assert_eq!(outside, [], "{case}");
            }
        }
    }
}

/// The centre of control `id` in a window of `size`.
fn control_center(manager: &PluginManager, size: LogicalSize<u32>, id: ControlId) -> Point {
    center_of(&manager.draw(&Theme::default(), size, measure()), id)
}

fn pointer_in(
    manager: &mut PluginManager,
    size: LogicalSize<u32>,
    action: PointerAction,
    at: Point,
) -> ManagerResponse {
    let event = pointer(action, at.x, at.y);
    manager.input(&event, later(), &Theme::default(), size, measure())
}

#[test]
fn the_toast_moves_no_row_under_a_double_click() {
    let press = PointerAction::Pressed(Button::Primary);
    let named = |id: &str| BundledRow {
        id: id.into(),
        ..candles(ConfirmLevel::None)
    };
    // Tall enough for the rows a little down the window, but not for the toast as well.
    let size = LogicalSize::new(534, 330);
    let rows: Vec<BundledRow> = ["a", "b", "c", "d"].map(named).into();
    let mut manager = PluginManager::new(&[]).with_bundled(rows.clone());
    let first = control_center(&manager, size, row_control(0));
    let next = control_center(&manager, size, row_control(1));
    let asked = pointer_in(&mut manager, size, press, first);
    assert_eq!(
        asked.request,
        Some(ManagerRequest::RemoveBundled("a".into()))
    );
    let mut after = rows;
    after[0] = removed(after[0].clone());
    manager.set_bundled(after);
    assert_eq!(control_center(&manager, size, row_control(1)), next, "held");
    let held = manager.draw(&Theme::default(), size, measure()).frame;
    let margin = Theme::default().length(LengthToken::LargeSpace);
    assert!(
        held.top + held.height <= 330.0 - margin + 0.01,
        "inside the window: {held:?}"
    );

    let away = Point::new(first.x - 100.0, first.y);
    let moved = pointer_in(&mut manager, size, PointerAction::Moved, away);
    assert!(moved.redraw, "the card finds its place");
    assert!(control_center(&manager, size, row_control(1)).y < next.y - 1.0);
}

#[test]
fn undo_keeps_the_footer_down_until_the_pointer_moves_away() {
    let mut manager = manager(candles(ConfirmLevel::None));
    let theme = Theme::default();
    let _removed = click(&mut manager, row_control(0));
    manager.set_bundled(vec![removed(candles(ConfirmLevel::None))]);
    let undo = control_center(&manager, window(), UNDO);
    let _far = moved_to(&mut manager, Point::new(1.0, 1.0));
    let toasted = manager.draw(&theme, window(), measure());
    let _undone = click(&mut manager, UNDO);
    manager.set_bundled(vec![candles(ConfirmLevel::None)]);
    let after = manager.draw(&theme, window(), measure());
    assert_eq!(after.frame, toasted.frame, "the card stays");
    let near = Point::new(undo.x + 3.0, undo.y);
    assert!(!moved_to(&mut manager, near).redraw, "a small move");
    let away = Point::new(undo.x, undo.y - 60.0);
    assert!(moved_to(&mut manager, away).redraw);
    let settled = manager.draw(&theme, window(), measure());
    assert!(
        settled.frame.height < toasted.frame.height - 20.0,
        "shrinks"
    );
}

/// Where `word` starts on the list of `rows` in a window `width` wide.
fn word_at(rows: &[BundledRow], width: u32, word: &str) -> Point {
    let manager = PluginManager::new(&[]).with_bundled(rows.to_vec());
    let screen = manager.draw(&Theme::default(), LogicalSize::new(width, 600), measure());
    leaves(&screen.commands)
        .into_iter()
        .find_map(|command| match command {
            Command::Text {
                origin, content, ..
            } if content == word => Some(*origin),
            Command::Text { .. }
            | Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .unwrap_or_else(|| panic!("no {word:?}"))
}

#[test]
fn names_line_up_whether_or_not_their_row_has_an_icon() {
    let theme = Theme::default();
    let plain = BundledRow {
        name: "Line".into(),
        ..candles(ConfirmLevel::None)
    };
    let with_icon = BundledRow {
        icon: Some(achart_ui::Icon::CANDLES),
        ..candles(ConfirmLevel::None)
    };
    let start = word_at(std::slice::from_ref(&plain), 534, "Line").x;
    let rows = [with_icon, plain];
    let room = theme.length(LengthToken::IconSize) + theme.length(LengthToken::MediumSpace);
    for width in [282, 534] {
        let (candles, line) = (
            word_at(&rows, width, "Candles").x,
            word_at(&rows, width, "Line").x,
        );
        assert!((candles - line).abs() < 0.01, "{width}: {candles}, {line}");
    }
    let moved = word_at(&rows, 534, "Line").x - start;
    assert!((moved - room).abs() < 0.01, "an icon's room, not {moved}");
}

#[test]
fn a_summary_sits_under_the_name_in_every_state_of_its_row() {
    let summed = |confirm| BundledRow {
        summary: "Draws prices as candlesticks".into(),
        ..candles(confirm)
    };
    let below = |rows: &[BundledRow]| {
        let name = word_at(rows, 534, "Candles");
        let summary = word_at(rows, 534, "Draws prices as candlesticks");
        assert!((name.x - summary.x).abs() < 0.01, "under the name");
        summary.y - name.y
    };
    let loaded = below(&[summed(ConfirmLevel::None)]);
    assert!((14.0..26.0).contains(&loaded), "{loaded} below");
    // A row that changed height would move the next one under a double click.
    let gone = below(&[removed(summed(ConfirmLevel::None))]);
    assert!((gone - loaded).abs() < 0.01);
    for confirm in [ConfirmLevel::Ask, ConfirmLevel::TypeName] {
        let mut manager = manager(summed(confirm));
        let _opened = click(&mut manager, row_control(0));
        assert!(shown(&manager).contains(&"Draws prices as candlesticks".into()));
    }
}

#[test]
fn a_resize_or_the_pointer_leaving_ends_the_hold() {
    let theme = Theme::default();
    let tall = LogicalSize::new(534, 900);
    let short = LogicalSize::new(534, 220);
    let mut manager = manager(candles(ConfirmLevel::Ask));
    let fresh = manager.draw(&theme, short, measure());
    let press = PointerAction::Pressed(Button::Secondary);
    let at = control_center(&manager, tall, row_control(0));
    let _held = pointer_in(&mut manager, tall, press, at);
    assert_eq!(
        manager.draw(&theme, short, measure()),
        fresh,
        "a window made shorter shows what it would have without the press"
    );

    manager.set_bundled(Vec::new());
    let held = manager.draw(&theme, tall, measure()).frame;
    let left = pointer_in(&mut manager, tall, PointerAction::Left, at);
    assert!(left.redraw, "the card shrinks to the rows left");
    assert!(manager.draw(&theme, tall, measure()).frame.height < held.height);
}

#[test]
fn a_question_that_lacks_room_where_the_card_was_moves_up() {
    let theme = Theme::default();
    let size = LogicalSize::new(534, 300);
    let mut manager = manager(candles(ConfirmLevel::Ask));
    let at = control_center(&manager, size, row_control(0));
    let _held = pointer_in(
        &mut manager,
        size,
        PointerAction::Pressed(Button::Secondary),
        at,
    );
    let list = manager.draw(&theme, size, measure()).frame;
    let needed: Vec<achart_host::Dependent> = (0..11)
        .map(|n| super::super::tests::dependent(&format!("test.needs-{n}")))
        .collect();
    manager.confirm_removal("app.candles", &needed);
    let asking = manager.draw(&theme, size, measure());
    assert!(asking.frame.top < list.top, "{:?}", asking.frame);
    assert!(texts(&asking).contains(&"test.needs-10"), "all of it shows");
    assert_eq!(asking.controls.len(), 2, "with both answers");
}

/// Presses `at` in `manager`, `millis` milliseconds into the test.
fn press_after(manager: &mut PluginManager, millis: u64, at: Point) -> ManagerResponse {
    let event = pointer(PointerAction::Pressed(Button::Primary), at.x, at.y);
    let now = Duration::from_millis(millis);
    manager.input(&event, now, &Theme::default(), window(), measure())
}

#[test]
fn quick_presses_after_one_that_asked_answer_nothing() {
    let removes = Some(ManagerRequest::RemoveBundled("app.candles".into()));
    // When each press comes, and whether the last is a click of its own.
    for (presses, answers) in [
        (&[1000, 1499][..], false),
        (&[1000, 1500], true),
        (&[1000, 1200, 1400, 1600, 1800], false),
        (&[1000, 1499, 1998], false),
        (&[1000, 1499, 1999], true),
    ] {
        let mut manager = manager(candles(ConfirmLevel::Ask));
        // Remove turns into the question's Remove, in the same place.
        let at = control_center(&manager, window(), row_control(0));
        let beside = Point::new(at.x + 8.0, at.y - 8.0);
        let mut last = None;
        for (index, &millis) in presses.iter().enumerate() {
            assert_eq!(last, None, "{presses:?} before {millis}");
            let place = if index == 0 { at } else { beside };
            last = press_after(&mut manager, millis, place).request;
        }
        let expected = removes.clone().filter(|_| answers);
        assert_eq!(last, expected, "{presses:?}");
    }
}

#[test]
fn a_quick_press_elsewhere_or_after_one_that_did_nothing_counts() {
    let mut manager = manager(candles(ConfirmLevel::Ask));
    let remove = control_center(&manager, window(), row_control(0));
    // Just off the button, so the press does nothing.
    let off = Point::new(remove.x, remove.y - 14.0);
    assert_eq!(
        press_after(&mut manager, 1000, off),
        ManagerResponse::default()
    );
    let near = Point::new(remove.x, remove.y - 8.0);
    let _asks = press_after(&mut manager, 1000, near);
    let cancel = control_center(&manager, window(), CANCEL);
    let _cancelled = press_after(&mut manager, 1000, cancel);
    assert!(!has(&manager, CONFIRM), "Cancel works at once");
}
