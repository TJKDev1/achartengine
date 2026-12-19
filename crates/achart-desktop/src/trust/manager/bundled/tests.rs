//! Tests of the plugin manager's bundled rows: each confirm level, Undo, Restore, Restore
//! defaults and refreshing the rows (#693).

use achart_draw::input::{Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, TextEvent};
use achart_draw::theme::Theme;
use achart_view::{ControlId, Target};

use super::super::super::describe::describe;
use super::super::super::layout::tests::{center_of, measure, texts};
use super::super::tests::bundled;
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
    let press = achart_chart::testing::pointer(
        achart_draw::input::PointerAction::Pressed(achart_draw::input::Button::Primary),
        center_of(&screen, id).x,
        center_of(&screen, id).y,
    );
    manager.input(&press, &theme, window(), measure())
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
    manager.input(&event, &Theme::default(), window(), measure())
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
fn the_row_being_confirmed_is_highlighted() {
    let fills = |manager: &PluginManager| -> usize {
        let screen = manager.draw(&Theme::default(), window(), measure());
        achart_chart::testing::leaves(&screen.commands)
            .into_iter()
            .filter(|command| {
                matches!(
                    command,
                    achart_draw::Command::FillRects {
                        color: achart_draw::Paint::Token(achart_draw::theme::ColorToken::Hover),
                        ..
                    }
                )
            })
            .count()
    };
    let mut manager = manager(candles(ConfirmLevel::Ask));
    assert_eq!(fills(&manager), 0, "no row is highlighted at first");
    let _opened = click(&mut manager, row_control(0));
    assert_eq!(fills(&manager), 1, "the asking row is");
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
    let point = achart_draw::Point::new(field.x + field.width - 2.0, field.y + field.height / 2.0);
    for action in [
        achart_draw::input::PointerAction::Pressed(achart_draw::input::Button::Primary),
        achart_draw::input::PointerAction::Released(achart_draw::input::Button::Primary),
    ] {
        let event = achart_chart::testing::pointer(action, point.x, point.y);
        let response = manager.input(&event, &theme, window(), measure());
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
