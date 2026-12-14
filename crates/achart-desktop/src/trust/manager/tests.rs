use achart_draw::Point;
use achart_draw::input::{
    Button, Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, PointerAction, PointerEvent,
    WheelDelta, WheelEvent,
};
use achart_draw::theme::Theme;
use achart_host::manifest::{Orders, Permission};
use achart_host::{Dependent, Needed, VersionRange};
use achart_view::ControlId;

use super::super::describe::describe;
use super::super::layout::tests::{all_tokens, center_of, measure, texts};
use super::{
    CLOSE, KEEP, ManagerRequest, ManagerResponse, ManagerStage, PluginManager, REMOVE_ANYWAY,
    RowState, row_ids,
};
use crate::PhysicalSize;
use crate::grants_file::Approval;
use crate::install::fixtures::{FEED_1, FEED_2, PLAIN, TRADER, encoded, plugin};
use crate::install::{InstallError, InstalledPlugin, Listed};

fn window() -> PhysicalSize<u32> {
    PhysicalSize::new(800, 900)
}

fn listed(manifest: &[u8], approved: Option<Vec<Permission>>, asked: Option<&[u8]>) -> Listed {
    let file = plugin(manifest);
    let asked = asked.map_or_else(
        || file.manifest().permissions.clone(),
        |asked| plugin(asked).manifest().permissions.clone(),
    );
    Listed {
        id: file.manifest().id.clone(),
        plugin: Ok(InstalledPlugin {
            approval: approved.map(|approved| Approval { asked, approved }),
            file,
        }),
    }
}

fn press(point: Point) -> Input {
    Input::Pointer(PointerEvent {
        action: PointerAction::Pressed(Button::Primary),
        point,
        modifiers: Modifiers::default(),
    })
}

fn click(manager: &mut PluginManager, id: ControlId) -> ManagerResponse {
    let theme = Theme::default();
    let point = center_of(&manager.draw(&theme, window(), measure()), id);
    manager.input(&press(point), &theme, window(), measure())
}

fn request(request: ManagerRequest) -> ManagerResponse {
    ManagerResponse {
        redraw: false,
        request: Some(request),
    }
}

fn dependent(plugin: &str) -> Dependent {
    Dependent {
        plugin: plugin.into(),
        need: Needed {
            name: "symbols.search".into(),
            range: VersionRange::parse("^1").unwrap(),
        },
        fallback: None,
    }
}

/// A manager of four plugins: one that asks for nothing, an upgrade that asks for more, one
/// allowed paper orders where it asked for live ones, and one that doesn't read.
fn four_rows() -> PluginManager {
    PluginManager::new(&[
        listed(&encoded!(PLAIN), Some(Vec::new()), None),
        listed(
            &encoded!(FEED_2),
            Some(vec![Permission::Storage, Permission::Orders(Orders::Paper)]),
            Some(&encoded!(FEED_1)),
        ),
        listed(
            &encoded!(TRADER),
            Some(vec![Permission::Orders(Orders::Paper)]),
            None,
        ),
        Listed {
            id: "test.broken".into(),
            plugin: Err(InstallError::NotInstalled("test.broken".into())),
        },
    ])
}

#[test]
fn each_row_shows_what_the_plugin_may_do() {
    let manager = four_rows();
    let states: Vec<&RowState> = manager.rows().iter().map(|row| &row.state).collect();
    let [plain, feed, trader, broken] = states.as_slice() else {
        panic!("expected four rows");
    };
    assert_eq!(
        **plain,
        RowState::Ready {
            version: "1.0.0".into(),
            granted: Vec::new(),
            newly_asked: Vec::new(),
            decided: true,
            paper_only: false,
        },
        "a plugin that asks for nothing"
    );
    assert_eq!(
        **feed,
        RowState::Ready {
            version: "1.1.0".into(),
            granted: vec![
                describe(&Permission::Storage),
                describe(&Permission::Orders(Orders::Paper)),
            ],
            newly_asked: vec![
                describe(&Permission::Net(vec!["stream.example.com:8443".into()])),
                describe(&Permission::Orders(Orders::Live)),
            ],
            decided: true,
            paper_only: true,
        },
        "an upgrade that asks for more"
    );
    assert!(
        matches!(
            trader,
            RowState::Ready {
                paper_only: true,
                ..
            }
        ),
        "live asked, paper granted"
    );
    assert_eq!(
        **broken,
        RowState::Unreadable("no plugin `test.broken` is installed".into()),
        "a plugin that doesn't read"
    );
}

#[test]
fn live_asked_and_live_granted_is_not_paper_only() {
    let manager = PluginManager::new(&[listed(
        &encoded!(TRADER),
        Some(vec![Permission::Orders(Orders::Live)]),
        None,
    )]);
    let [row] = manager.rows() else {
        panic!("expected one row");
    };
    assert!(
        matches!(
            row.state,
            RowState::Ready {
                paper_only: false,
                ..
            }
        ),
        "{:?}",
        row.state
    );
}

/// A row index too large to have ids of its own still gets two different ones.
#[cfg(target_pointer_width = "64")]
#[test]
fn an_overflowing_row_still_has_two_ids() {
    let (review, remove) = row_ids(usize::MAX);
    assert_ne!(review, remove);
    assert_eq!(remove, ControlId(u64::MAX));
}

#[test]
fn the_list_draws_each_row() {
    let manager = four_rows();
    let screen = manager.draw(&Theme::default(), window(), measure());
    let shown = texts(&screen);
    assert!(shown.contains(&"test.feed 1.1.0, paper only"), "{shown:?}");
    assert!(shown.contains(&"test.plain 1.0.0"), "{shown:?}");
    assert!(
        shown.contains(&"Asks for more since you approved it. Review it to decide:"),
        "{shown:?}"
    );
    assert!(
        shown.contains(&"Doesn't load: no plugin `test.broken` is installed"),
        "{shown:?}"
    );
    assert!(all_tokens(&screen), "every colour is a token");
    let (review, _) = row_ids(3);
    assert!(
        !screen
            .controls
            .iter()
            .any(|shape| shape.target == achart_view::Target::Control(review)),
        "an unreadable plugin can't be reviewed"
    );
}

#[test]
fn a_plugin_never_decided_on_says_so() {
    let manager = PluginManager::new(&[listed(&encoded!(FEED_1), None, None)]);
    assert!(
        matches!(
            manager.rows().first().map(|row| &row.state),
            Some(RowState::Ready { decided: false, granted, .. }) if granted.is_empty()
        ),
        "no decision, no grants"
    );
    let screen = manager.draw(&Theme::default(), window(), measure());
    let shown = texts(&screen);
    assert!(
        shown.contains(&"You haven't decided what it may do. Review it to decide:"),
        "{shown:?}"
    );
    assert!(
        !shown.contains(&"Asks for more since you approved it. Review it to decide:"),
        "{shown:?}"
    );
}

#[test]
fn a_manager_with_no_plugins_says_so() {
    let manager = PluginManager::new(&[]);
    let drawn = manager.draw(&Theme::default(), window(), measure());
    let shown = texts(&drawn);
    assert_eq!(
        shown,
        ["Plugins", "No plugins are installed.", "Close"],
        "the screen"
    );
}

#[test]
fn buttons_ask_the_app_to_review_remove_or_close() {
    let mut manager = PluginManager::new(&[
        listed(&encoded!(PLAIN), Some(Vec::new()), None),
        listed(&encoded!(TRADER), None, None),
    ]);
    let (review, remove) = row_ids(1);
    assert_eq!(
        click(&mut manager, review),
        request(ManagerRequest::Review("test.trader".into())),
        "review"
    );
    assert_eq!(
        click(&mut manager, remove),
        request(ManagerRequest::Remove("test.trader".into())),
        "remove"
    );
    let (review, _) = row_ids(0);
    assert_eq!(
        click(&mut manager, review),
        request(ManagerRequest::Review("test.plain".into())),
        "the first row"
    );
    assert_eq!(
        click(&mut manager, CLOSE),
        request(ManagerRequest::Close),
        "close"
    );
    let theme = Theme::default();
    assert_eq!(
        manager.input(&press(Point::new(1.0, 1.0)), &theme, window(), measure()),
        ManagerResponse::default(),
        "a miss"
    );
}

#[test]
fn removing_a_needed_plugin_asks_first() {
    let mut manager = PluginManager::new(&[listed(&encoded!(PLAIN), Some(Vec::new()), None)]);
    manager.confirm_removal("test.plain", &[dependent("test.a"), dependent("test.b")]);
    assert_eq!(
        manager.stage(),
        &ManagerStage::ConfirmRemove {
            id: "test.plain".into(),
            left_without: vec!["test.a".into(), "test.b".into()],
        },
        "asking"
    );
    let screen = manager.draw(&Theme::default(), window(), measure());
    let shown = texts(&screen);
    assert_eq!(shown.first(), Some(&"Remove test.plain?"), "{shown:?}");
    assert!(
        shown.contains(&"test.a") && shown.contains(&"test.b"),
        "{shown:?}"
    );
    assert!(all_tokens(&screen), "every colour is a token");

    assert_eq!(
        click(&mut manager, KEEP),
        ManagerResponse {
            redraw: true,
            request: None,
        },
        "keep it"
    );
    assert_eq!(manager.stage(), &ManagerStage::List, "back to the list");

    manager.confirm_removal("test.plain", &[dependent("test.a")]);
    assert_eq!(
        click(&mut manager, REMOVE_ANYWAY),
        ManagerResponse {
            redraw: true,
            request: Some(ManagerRequest::RemoveAnyway("test.plain".into())),
        },
        "remove anyway"
    );
    assert_eq!(manager.stage(), &ManagerStage::List, "back to the list");
}

#[test]
fn escape_goes_back_only_from_asking() {
    let theme = Theme::default();
    let escape = Input::Key(KeyEvent {
        key: Key::Named(NamedKey::Escape),
        unmodified: Key::Named(NamedKey::Escape),
        state: KeyState::Pressed,
        modifiers: Modifiers::default(),
    });
    let mut manager = PluginManager::new(&[]);
    assert_eq!(
        manager.input(&escape, &theme, window(), measure()),
        ManagerResponse::default(),
        "the list"
    );
    manager.confirm_removal("test.plain", &[]);
    assert_eq!(
        manager.input(&escape, &theme, window(), measure()),
        ManagerResponse {
            redraw: true,
            request: None,
        },
        "asking"
    );
    assert_eq!(manager.stage(), &ManagerStage::List, "back");
}

#[test]
fn a_long_list_scrolls() {
    let theme = Theme::default();
    let small = PhysicalSize::new(500, 300);
    let rows: Vec<Listed> = (0..6)
        .map(|_| listed(&encoded!(FEED_1), Some(Vec::new()), None))
        .collect();
    let mut manager = PluginManager::new(&rows);
    let wheel = Input::Wheel(WheelEvent {
        point: Point::new(10.0, 10.0),
        delta: WheelDelta::Pixels { x: 0.0, y: -50.0 },
        modifiers: Modifiers::default(),
    });
    let before = texts(&manager.draw(&theme, small, measure())).join("|");
    assert!(
        manager.input(&wheel, &theme, small, measure()).redraw,
        "it scrolls"
    );
    let after = texts(&manager.draw(&theme, small, measure())).join("|");
    assert_ne!(after, before, "the list moved");

    manager.confirm_removal("test.feed", &[]);
    assert!(
        !manager.input(&wheel, &theme, small, measure()).redraw,
        "asking about a removal doesn't scroll"
    );
    manager.cancel();
    assert_eq!(
        texts(&manager.draw(&theme, small, measure())).join("|"),
        after,
        "the list kept its place"
    );
}

#[test]
fn another_key_while_asking_does_nothing() {
    let theme = Theme::default();
    let enter = Input::Key(KeyEvent {
        key: Key::Named(NamedKey::Enter),
        unmodified: Key::Named(NamedKey::Enter),
        state: KeyState::Pressed,
        modifiers: Modifiers::default(),
    });
    let mut manager = PluginManager::new(&[]);
    manager.confirm_removal("test.plain", &[]);
    assert_eq!(
        manager.input(&enter, &theme, window(), measure()),
        ManagerResponse::default(),
        "enter"
    );
    assert!(
        matches!(manager.stage(), ManagerStage::ConfirmRemove { .. }),
        "still asking"
    );
}
