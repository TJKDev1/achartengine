use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use achart_abi::manifest::StaticManifest;
use achart_draw::input::{
    Button, Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, PointerAction, PointerEvent,
    WheelDelta, WheelEvent,
};
use achart_draw::theme::{ColorToken, Mode, Theme};
use achart_draw::{Color, Command, Oklch, Point};
use achart_host::manifest::{Orders, Permission};
use achart_host::{Dependent, Needed, VersionRange};
use achart_view::{ControlId, Shape, Target};

use super::super::describe::describe_briefly;
use super::super::layout::tests::{
    all_tokens, assert_draws_trust_mark, center_of, measure, on_panel, outside_the_column, texts,
};
use super::super::mark::TrustMark;
use super::{
    BundledRow, BundledState, CLOSE, ConfirmLevel, KEEP, ManagerRequest, ManagerResponse,
    ManagerStage, PluginManager, REMOVE_ANYWAY, RowState, row_ids,
};
use crate::LogicalSize;
use crate::grants_file::Approval;
use crate::install::fixtures::{FEED_1, FEED_2, PLAIN, TRADER, encoded, plugin};
use crate::install::{InstallError, InstalledPlugin, Listed};

/// A time a second after the last one it gave, so no two presses are a double click.
pub(super) fn later() -> Duration {
    static SECONDS: AtomicU64 = AtomicU64::new(0);
    Duration::from_secs(SECONDS.fetch_add(1, Ordering::Relaxed))
}

fn window() -> LogicalSize<u32> {
    LogicalSize::new(800, 900)
}

pub(super) fn listed(
    manifest: &[u8],
    approved: Option<Vec<Permission>>,
    asked: Option<&[u8]>,
) -> Listed {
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
    manager.input(&press(point), later(), &theme, window(), measure())
}

fn request(request: ManagerRequest) -> ManagerResponse {
    ManagerResponse {
        redraw: false,
        request: Some(request),
    }
}

pub(super) fn dependent(plugin: &str) -> Dependent {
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
pub(super) fn four_rows() -> PluginManager {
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
            name: "test.plain".into(),
            version: "1.0.0".into(),
            author: None,
            summary: None,
            network: false,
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
            name: "test.feed".into(),
            version: "1.1.0".into(),
            author: None,
            summary: None,
            network: false,
            granted: vec![
                describe_briefly(&Permission::Storage),
                describe_briefly(&Permission::Orders(Orders::Paper)),
            ],
            newly_asked: vec![
                describe_briefly(&Permission::Net(vec!["stream.example.com:8443".into()])),
                describe_briefly(&Permission::Orders(Orders::Live)),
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
    let (open, remove) = row_ids(usize::MAX);
    assert_ne!(open, remove);
    assert_eq!(remove, ControlId(u64::MAX));
}

#[test]
fn the_list_draws_each_row() {
    let manager = four_rows();
    let screen = manager.draw(&Theme::default(), window(), measure());
    assert_eq!(
        texts(&screen),
        [
            "Plugins",
            "Install…",
            "test.plain",
            "Remove",
            "test.feed",
            "Asks for more",
            "Paper only",
            "Remove",
            "test.trader",
            "Paper only",
            "Remove",
            "test.broken",
            "Doesn't load",
            "Remove",
            "4 installed",
        ],
        "a line for each, whose page says the rest"
    );
    assert!(all_tokens(&screen), "every colour is a token");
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
    assert!(shown.contains(&"Not reviewed"), "{shown:?}");
    assert!(!shown.contains(&"Asks for more"), "{shown:?}");
}

#[test]
fn a_manager_with_no_plugins_says_so() {
    let manager = PluginManager::new(&[]);
    let drawn = manager.draw(&Theme::default(), window(), measure());
    let shown = texts(&drawn);
    assert_eq!(
        shown,
        [
            "Plugins",
            "Install…",
            "No plugins installed",
            "Install…",
            "0 installed",
        ],
        "the screen"
    );
}

pub(super) fn bundled(id: &str, granted: &[Permission], required: bool) -> BundledRow {
    BundledRow {
        id: id.into(),
        name: id.trim_start_matches("app.").into(),
        kind: "Series".into(),
        icon: None,
        summary: String::new(),
        version: "0.1.0".into(),
        granted: granted.to_vec(),
        required,
        state: BundledState::Loaded,
        usage: String::new(),
        effects: Vec::new(),
        confirm: ConfirmLevel::None,
    }
}

#[test]
fn bundled_plugins_are_listed_apart_from_installed_ones() {
    let manager = PluginManager::new(&[listed(&encoded!(PLAIN), Some(Vec::new()), None)])
        .with_bundled(vec![
            bundled("app.candles", &[], true),
            bundled("app.feed", &[Permission::Storage], false),
        ]);
    let screen = manager.draw(&Theme::default(), window(), measure());
    assert_eq!(
        texts(&screen),
        [
            "Plugins",
            "Install…",
            "Built in",
            "candles",
            "Series",
            "Required",
            "Remove",
            "feed",
            "Series",
            "Remove",
            "Installed",
            "1",
            "test.plain",
            "Remove",
            "2 built in · 1 installed",
            "Restore defaults",
        ],
        "the screen"
    );
    assert!(all_tokens(&screen), "every colour is a token");
}

#[test]
fn installed_group_says_none_when_only_bundled() {
    let manager = PluginManager::new(&[]).with_bundled(vec![bundled("app.candles", &[], true)]);
    assert_eq!(
        manager.bundled(),
        [bundled("app.candles", &[], true)],
        "the bundled rows"
    );
    let drawn = manager.draw(&Theme::default(), window(), measure());
    assert_eq!(
        texts(&drawn),
        [
            "Plugins",
            "Install…",
            "Built in",
            "candles",
            "Series",
            "Required",
            "Remove",
            "Installed",
            "No plugins installed",
            "Install…",
            "1 built in",
            "Restore defaults",
        ],
        "the screen"
    );
}

#[test]
fn bundled_rows_leave_the_installed_buttons_in_place() {
    let mut manager = PluginManager::new(&[listed(&encoded!(PLAIN), Some(Vec::new()), None)])
        .with_bundled(vec![bundled("app.candles", &[], true)]);
    let (open, remove) = row_ids(0);
    assert_eq!(
        click(&mut manager, remove),
        request(ManagerRequest::Remove("test.plain".into())),
        "remove"
    );
    assert_eq!(click(&mut manager, open).request, None);
    assert_eq!(manager.shown_plugin(), Some("test.plain"), "its page");
}

#[test]
fn buttons_ask_the_app_to_remove_or_close() {
    let mut manager = PluginManager::new(&[
        listed(&encoded!(PLAIN), Some(Vec::new()), None),
        listed(&encoded!(TRADER), None, None),
    ]);
    let (_, remove) = row_ids(1);
    assert_eq!(
        click(&mut manager, remove),
        request(ManagerRequest::Remove("test.trader".into())),
        "remove"
    );
    let (_, first) = row_ids(0);
    assert_eq!(
        click(&mut manager, first),
        request(ManagerRequest::Remove("test.plain".into())),
        "the first row"
    );
    assert_eq!(
        click(&mut manager, CLOSE),
        request(ManagerRequest::Close),
        "close"
    );
    let theme = Theme::default();
    assert_eq!(
        manager.input(
            &press(Point::new(1.0, 1.0)),
            later(),
            &theme,
            window(),
            measure()
        ),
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
fn escape_closes_the_list_and_goes_back_from_asking() {
    let theme = Theme::default();
    let escape = Input::Key(KeyEvent {
        key: Key::Named(NamedKey::Escape),
        unmodified: Key::Named(NamedKey::Escape),
        state: KeyState::Pressed,
        modifiers: Modifiers::default(),
    });
    let mut manager = PluginManager::new(&[]);
    assert_eq!(
        manager.input(&escape, later(), &theme, window(), measure()),
        request(ManagerRequest::Close),
        "the list closes, as its × does"
    );
    manager.confirm_removal("test.plain", &[]);
    assert_eq!(
        manager.input(&escape, later(), &theme, window(), measure()),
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
    let small = LogicalSize::new(500, 200);
    let rows = vec![
        listed(&encoded!(PLAIN), Some(Vec::new()), None),
        listed(&encoded!(FEED_1), Some(Vec::new()), None),
        listed(&encoded!(FEED_2), Some(Vec::new()), None),
        listed(&encoded!(TRADER), Some(Vec::new()), None),
        listed(&encoded!(FEED_1), Some(Vec::new()), None),
        listed(&encoded!(PLAIN), Some(Vec::new()), None),
    ];
    let mut manager = PluginManager::new(&rows);
    let wheel = Input::Wheel(WheelEvent {
        point: Point::new(10.0, 10.0),
        delta: WheelDelta::Pixels { x: 0.0, y: -50.0 },
        modifiers: Modifiers::default(),
    });
    let before = texts(&manager.draw(&theme, small, measure())).join("|");
    assert!(
        manager
            .input(&wheel, later(), &theme, small, measure())
            .redraw,
        "it scrolls"
    );
    let after = texts(&manager.draw(&theme, small, measure())).join("|");
    assert_ne!(after, before, "the list moved");

    manager.confirm_removal("test.feed", &[]);
    assert!(
        !manager
            .input(&wheel, later(), &theme, small, measure())
            .redraw,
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
        manager.input(&enter, later(), &theme, window(), measure()),
        ManagerResponse::default(),
        "enter"
    );
    assert!(
        matches!(manager.stage(), ManagerStage::ConfirmRemove { .. }),
        "still asking"
    );
}

#[test]
fn trust_mark_draws_on_list_and_removal_confirmation_in_light_and_dark_themes() {
    let mark = TrustMark::from_oklch(
        "◆",
        Oklch {
            lightness: 0.72,
            chroma: 0.16,
            hue: 75.0,
            alpha: 1.0,
        },
    )
    .unwrap();
    let mut manager = four_rows().with_trust_mark(Some(mark.clone()));
    assert_eq!(manager.trust_mark(), Some(&mark), "getter returns the mark");

    for (theme, mode) in [
        (Theme::new(Mode::Light), "light"),
        (Theme::new(Mode::Dark), "dark"),
    ] {
        let list = manager.draw(&theme, window(), measure());
        assert_draws_trust_mark(&list, &mark, &theme, &format!("list {mode}"));
        assert_eq!(
            outside_the_column(&list, &theme, measure()),
            [],
            "list {mode} stays inside column"
        );
        let shown = texts(&list);
        assert_eq!(shown.first(), Some(&"◆"), "list {mode}: mark first");
        assert_eq!(
            shown.get(1),
            Some(&"Plugins"),
            "list {mode}: heading follows"
        );
    }

    manager.confirm_removal("test.plain", &[dependent("test.a")]);
    for (theme, mode) in [
        (Theme::new(Mode::Light), "light"),
        (Theme::new(Mode::Dark), "dark"),
    ] {
        let confirm = manager.draw(&theme, window(), measure());
        assert_draws_trust_mark(&confirm, &mark, &theme, &format!("confirm remove {mode}"));
        assert_eq!(
            outside_the_column(&confirm, &theme, measure()),
            [],
            "confirm remove {mode} stays inside column"
        );
        let shown = texts(&confirm);
        assert_eq!(shown.first(), Some(&"◆"), "confirm {mode}: mark first");
        assert_eq!(
            shown.get(1),
            Some(&"Remove test.plain?"),
            "confirm {mode}: heading follows"
        );
    }

    // Clearing the mark restores all-token drawing with no empty gap.
    manager.set_trust_mark(None);
    assert_eq!(manager.trust_mark(), None, "cleared");
    let plain = manager.draw(&Theme::new(Mode::Dark), window(), measure());
    assert!(all_tokens(&plain), "without mark every colour is a token");
    assert_eq!(
        texts(&plain).first(),
        Some(&"Remove test.plain?"),
        "without mark heading is first"
    );
}

#[test]
fn trust_mark_on_manager_stays_pinned_while_scrolling_and_keeps_buttons_clickable() {
    let theme = Theme::new(Mode::Dark);
    let mark = TrustMark::new("▲", Color::rgb(0x38, 0x82, 0xf6)).unwrap();
    let small = LogicalSize::new(500, 200);
    let mut rows: Vec<Listed> = (0..15)
        .map(|_| listed(&encoded!(FEED_1), Some(Vec::new()), None))
        .collect();
    rows.push(listed(&encoded!(PLAIN), Some(Vec::new()), None));
    let mut manager = PluginManager::new(&rows).with_trust_mark(Some(mark.clone()));
    let wheel = Input::Wheel(WheelEvent {
        point: Point::new(10.0, 10.0),
        delta: WheelDelta::Lines { x: 0.0, y: -100.0 },
        modifiers: Modifiers::default(),
    });
    assert!(
        manager
            .input(&wheel, later(), &theme, small, measure())
            .redraw,
        "list scrolls with trust mark"
    );
    let bottom = manager.draw(&theme, small, measure());
    assert_draws_trust_mark(&bottom, &mark, &theme, "scrolled manager");
    assert_eq!(
        outside_the_column(&bottom, &theme, measure()),
        [],
        "scrolled manager stays inside column"
    );
    let (last_open, last_remove) = row_ids(15);
    let remove_point = center_of(&bottom, last_remove);
    assert_eq!(
        manager.input(&press(remove_point), later(), &theme, small, measure()),
        request(ManagerRequest::Remove("test.plain".into())),
        "scrolled row remove button hits accurately with pinned trust mark"
    );
    assert_eq!(
        manager.input(
            &press(center_of(&bottom, CLOSE)),
            later(),
            &theme,
            small,
            measure()
        ),
        request(ManagerRequest::Close),
        "close clicked with mark on scrolled manager"
    );
    let name = press(center_of(&bottom, last_open));
    let _opened = manager.input(&name, later(), &theme, small, measure());
    assert_eq!(manager.shown_plugin(), Some("test.plain"), "its page");
}

#[test]
fn trust_mark_on_manager_keeps_unscrolled_buttons_clickable_and_handles_tiny_windows() {
    let theme = Theme::new(Mode::Dark);
    let mark = TrustMark::new("▲", Color::rgb(0x38, 0x82, 0xf6)).unwrap();
    let mut clickable = PluginManager::new(&[listed(&encoded!(PLAIN), Some(Vec::new()), None)])
        .with_trust_mark(Some(mark.clone()));
    let (open, remove) = row_ids(0);
    assert_eq!(
        click(&mut clickable, remove),
        request(ManagerRequest::Remove("test.plain".into())),
        "remove clicked with mark"
    );
    assert_eq!(
        click(&mut clickable, CLOSE),
        request(ManagerRequest::Close),
        "close clicked with mark"
    );
    let _opened = click(&mut clickable, open);
    assert_eq!(clickable.shown_plugin(), Some("test.plain"), "its page");

    let tiny = PluginManager::new(&[]).with_trust_mark(Some(mark)).draw(
        &theme,
        LogicalSize::new(100, 100),
        measure(),
    );
    assert_eq!(
        texts(&tiny),
        ["Make the window larger to see this"],
        "tiny window shows only resize note"
    );
    assert!(tiny.controls.is_empty(), "tiny window has no controls");
}

#[test]
fn set_installed_replaces_the_installed_rows() {
    let mut manager = PluginManager::new(&[listed(&encoded!(PLAIN), Some(Vec::new()), None)]);
    manager.confirm_removal("test.plain", &[]);
    manager.set_installed(&[listed(&encoded!(TRADER), None, None)]);
    let ids: Vec<&str> = manager.rows().iter().map(|row| row.id.as_str()).collect();
    assert_eq!(ids, ["test.trader"], "the new rows replace the old");
    assert_eq!(
        manager.stage(),
        &ManagerStage::List,
        "a question about a plugin no longer listed goes"
    );

    manager.confirm_removal("test.trader", &[]);
    manager.set_installed(&[listed(&encoded!(TRADER), None, None)]);
    assert!(
        matches!(manager.stage(), ManagerStage::ConfirmRemove { .. }),
        "a question about a plugin still listed stays"
    );
}

#[test]
fn asking_about_dependents_while_a_name_is_typed_keeps_the_footer_down() {
    let plain = || listed(&encoded!(PLAIN), Some(Vec::new()), None);
    let mut typed = bundled("app.candles", &[], true);
    typed.confirm = ConfirmLevel::TypeName;
    let mut manager = PluginManager::new(&[plain(), plain()]).with_bundled(vec![typed]);
    let _opened = click(&mut manager, super::bundled::row_control(0));
    let list = manager.draw(&Theme::default(), window(), measure());
    let (_, remove) = row_ids(1);
    let _asked = click(&mut manager, remove);
    manager.confirm_removal("test.plain", &[]);
    let asking = manager.draw(&Theme::default(), window(), measure());
    let anyway = center_of(&asking, REMOVE_ANYWAY).y;
    assert!(
        anyway > center_of(&list, remove).y + 20.0,
        "Remove anyway stays below the row the user clicked"
    );
}

#[test]
fn a_right_to_left_name_stays_in_its_row() {
    // The shaper lays a run that starts with a Hebrew letter out from right to left, the Latin
    // ones after it too.
    const NAMED: StaticManifest = StaticManifest {
        name: Some("\u{5d0}WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW"),
        ..PLAIN
    };
    let theme = Theme::default();
    let manager = PluginManager::new(&[listed(&encoded!(NAMED), Some(Vec::new()), None)]);
    for width in [360, 520, 800] {
        let size = LogicalSize::new(width, 600);
        let screen = manager.draw(&theme, size, measure());
        assert!(texts(&screen).concat().contains("\u{5d0}W"), "{width}");
        assert_eq!(
            outside_the_column(&screen, &theme, measure()),
            [],
            "{width}"
        );
    }
}

#[test]
fn an_installed_plugin_shows_its_display_name_and_always_its_id() {
    // Names itself after a bundled plugin, which its id gives away.
    const NAMED: StaticManifest = StaticManifest {
        name: Some("Candles"),
        ..PLAIN
    };
    let shown = |manifest: &[u8]| -> Vec<String> {
        let manager = PluginManager::new(&[listed(manifest, Some(Vec::new()), None)]);
        let screen = manager.draw(&Theme::default(), window(), measure());
        let words = texts(&screen).into_iter().map(String::from);
        words.skip(2).collect()
    };
    assert_eq!(
        shown(&encoded!(NAMED)),
        ["Candles", "test.plain", "Remove", "1 installed"]
    );
    assert_eq!(
        shown(&encoded!(PLAIN)),
        ["test.plain", "Remove", "1 installed"],
        "the id once when it is the name"
    );
}

#[test]
fn an_installed_rows_remove_is_quiet_until_the_pointer_is_over_the_row() {
    let theme = Theme::default();
    let mut manager = four_rows();
    let plain = manager.draw(&theme, window(), measure());
    let (open, remove) = row_ids(1);
    let muted = |screen: &super::Screen| {
        let muted = on_panel(ColorToken::TextMuted);
        let commands = achart_chart::testing::leaves(&screen.commands).into_iter();
        let labels = commands.filter_map(|command| {
            let Command::Text { content, color, .. } = command else {
                return None;
            };
            (content == "Remove").then_some(*color == muted)
        });
        labels.collect::<Vec<_>>()
    };
    assert_eq!(muted(&plain), [true; 4]);
    let over = Input::Pointer(PointerEvent {
        action: PointerAction::Moved,
        point: center_of(&plain, open),
        modifiers: Modifiers::default(),
    });
    assert!(
        manager
            .input(&over, later(), &theme, window(), measure())
            .redraw
    );
    let hovered = manager.draw(&theme, window(), measure());
    assert_eq!(muted(&hovered), [true, false, true, true]);
    assert_eq!(center_of(&hovered, remove), center_of(&plain, remove));
}

#[test]
fn the_marked_row_is_the_one_a_click_acts_on() {
    let rows = ["app.candles", "app.line"].map(|id| bundled(id, &[], false));
    let manager = four_rows().with_bundled(rows.into());
    for width in [800, 330] {
        let size = LogicalSize::new(width, 900);
        let screen = manager.draw(&Theme::default(), size, measure());
        assert_eq!(screen.items.len(), 6, "{width}");
        for pair in screen.items.windows(2) {
            let (above, below) = (pair[0].1, pair[1].1);
            assert!(
                above.y + above.height <= below.y + 0.01,
                "{width}: {above:?} {below:?}"
            );
        }
        for control in &screen.controls {
            let (Shape::Rect(rect), Target::Control(id)) = (control.shape, control.target) else {
                panic!("{control:?}");
            };
            if !screen.items.iter().any(|&(item, _)| item == id) {
                continue;
            }
            for y in [rect.y + 0.1, rect.y + rect.height - 0.1] {
                let point = Point::new(rect.x + 1.0, y);
                assert_eq!(screen.control_at(point), Some(id), "{width}");
                assert_eq!(screen.item_at(point), Some(id), "{width}: its own row");
            }
        }
        if width == 800 {
            let height = |index: usize| screen.items[index].1.height;
            // The first of the installed ones asks for nothing, so it is on one line.
            assert!(
                (height(0) - height(2)).abs() < 0.01,
                "as tall as a built-in"
            );
        }
    }
}

#[test]
fn a_double_click_removes_one_installed_plugin() {
    let plain = || listed(&encoded!(PLAIN), Some(Vec::new()), None);
    let trader = || listed(&encoded!(TRADER), Some(Vec::new()), None);
    let mut manager = PluginManager::new(&[plain(), trader()]);
    let (_, remove) = row_ids(0);
    let point = center_of(
        &manager.draw(&Theme::default(), window(), measure()),
        remove,
    );
    let mut double = |listed: &[Listed]| {
        manager.set_installed(listed);
        let now = Duration::from_secs(1);
        let response = manager.input(&press(point), now, &Theme::default(), window(), measure());
        response.request
    };
    assert_eq!(
        double(&[plain(), trader()]),
        Some(ManagerRequest::Remove("test.plain".into()))
    );
    assert_eq!(
        double(&[trader()]),
        None,
        "the next plugin's Remove took its place"
    );
}
