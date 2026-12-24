use achart_abi::manifest::{StaticManifest, StaticPermission};
use achart_draw::input::{
    Button, Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, PointerAction, PointerEvent,
    WheelDelta, WheelEvent,
};
use achart_draw::theme::{ColorToken, Mode, Theme};
use achart_draw::{Color, Command, Oklch, Point};
use achart_host::Grants;
use achart_host::manifest::{Orders, Permission};
use achart_view::ControlId;

use super::super::layout::tests::{
    all_tokens, assert_draws_trust_mark, center_of, measure, on_panel, outside_the_column, texts,
};
use super::super::mark::TrustMark;
use super::{
    APPROVE, BACK, CONFIRM_LIVE, Choice, Decision, PAPER_ONLY, PermissionPrompt, PromptStage,
    Purpose, REFUSE, toggle_id,
};
use crate::LogicalSize;
use crate::grants_file::Approval;
use crate::install::fixtures::{FEED_1, FEED_2, HOOK, PLAIN, TRADER, encoded, plugin};
use crate::install::{InstalledPlugin, Replaces};

mod developer;

fn strs(items: &[&str]) -> Vec<String> {
    items.iter().map(|&item| item.into()).collect()
}

fn window() -> LogicalSize<u32> {
    LogicalSize::new(800, 900)
}

fn fresh(manifest: &[u8]) -> PermissionPrompt {
    PermissionPrompt::install(&plugin(manifest), Replaces::Nothing, None)
}

fn choices(prompt: &PermissionPrompt) -> Vec<Choice> {
    prompt.items().iter().map(|item| item.choice).collect()
}

fn press(point: Point) -> Input {
    Input::Pointer(PointerEvent {
        action: PointerAction::Pressed(Button::Primary),
        point,
        modifiers: Modifiers::default(),
    })
}

fn key(key: NamedKey, state: KeyState) -> Input {
    Input::Key(KeyEvent {
        key: Key::Named(key),
        unmodified: Key::Named(key),
        state,
        modifiers: Modifiers::default(),
    })
}

/// Clicks the centre of control `id` as the prompt draws it, and says whether it changed.
fn click(prompt: &mut PermissionPrompt, id: ControlId) -> bool {
    let theme = Theme::default();
    let point = center_of(&prompt.draw(&theme, window(), measure()), id);
    prompt.input(&press(point), &theme, window(), measure())
}

#[test]
fn a_first_prompt_allows_everything_but_live_orders() {
    let prompt = fresh(&encoded!(FEED_2));
    assert_eq!(prompt.plugin(), "test.feed", "the id");
    assert_eq!(prompt.version(), "1.1.0", "the version");
    assert_eq!(
        prompt.purpose(),
        &Purpose::Install(Replaces::Nothing),
        "why"
    );
    assert_eq!(
        choices(&prompt),
        [Choice::Allow, Choice::Allow, Choice::PaperOnly],
        "the choices"
    );
    assert!(
        prompt.items().iter().all(|item| !item.new),
        "nothing is new on a first install"
    );
    assert_eq!(prompt.stage(), &PromptStage::Review, "the stage");
    assert_eq!(prompt.decision(), None, "no decision yet");
}

#[test]
fn an_upgrade_starts_from_the_old_choices_and_marks_what_is_new() {
    let previous = Approval {
        asked: plugin(&encoded!(FEED_1)).manifest().permissions.clone(),
        approved: vec![Permission::Orders(Orders::Paper)],
    };
    let replaces = Replaces::OtherVersion {
        previous: "1.0.0".into(),
        older: false,
    };
    let prompt = PermissionPrompt::install(&plugin(&encoded!(FEED_2)), replaces, Some(&previous));
    let new: Vec<bool> = prompt.items().iter().map(|item| item.new).collect();
    assert_eq!(
        new,
        [true, false, true],
        "the new host and live orders are new"
    );
    assert_eq!(
        choices(&prompt),
        [Choice::Allow, Choice::Refuse, Choice::PaperOnly],
        "new ones start allowed, storage stays refused, live starts as paper"
    );
    let shown = texts(&prompt.draw(&Theme::default(), window(), measure())).join("\n");
    assert!(shown.contains("This replaces version 1.0.0."), "{shown}");
    assert!(shown.contains("New: Connect to these servers"), "{shown}");
    assert!(!shown.contains("older"), "{shown}");

    let paper_before = Approval {
        asked: vec![Permission::Orders(Orders::Live)],
        approved: vec![Permission::Orders(Orders::Paper)],
    };
    let prompt = PermissionPrompt::install(
        &plugin(&encoded!(TRADER)),
        Replaces::SameVersion,
        Some(&paper_before),
    );
    assert_eq!(
        choices(&prompt),
        [Choice::PaperOnly],
        "paper only stays paper only"
    );
    let live_before = Approval {
        asked: vec![Permission::Orders(Orders::Live)],
        approved: vec![Permission::Orders(Orders::Live)],
    };
    let prompt = PermissionPrompt::install(
        &plugin(&encoded!(TRADER)),
        Replaces::SameVersion,
        Some(&live_before),
    );
    assert_eq!(choices(&prompt), [Choice::Allow], "live stays live");
}

#[test]
fn each_install_says_what_it_replaces() {
    let cases = [
        (Replaces::Nothing, None, "a new plugin"),
        (
            Replaces::SameVersion,
            Some("This installs the same version again."),
            "the same",
        ),
        (
            Replaces::OtherVersion {
                previous: "3.0.0".into(),
                older: true,
            },
            Some("The new version is older than the installed one."),
            "older",
        ),
        (
            Replaces::Unreadable,
            Some("This replaces an installed copy that no longer loads."),
            "unreadable",
        ),
    ];
    for (replaces, line, case) in cases {
        let prompt = PermissionPrompt::install(&plugin(&encoded!(PLAIN)), replaces, None);
        let screen = prompt.draw(&Theme::default(), window(), measure());
        let shown = texts(&screen);
        assert_eq!(
            shown.first(),
            Some(&"Install test.plain 1.0.0?"),
            "{case}: the heading"
        );
        if let Some(line) = line {
            assert!(shown.contains(&line), "{case}: {shown:?}");
        }
        assert!(shown.contains(&"It asks for no permissions."), "{case}");
        assert!(
            shown.contains(&"Install") && shown.contains(&"Don't install"),
            "{case}"
        );
        assert!(all_tokens(&screen), "{case}: every colour is a token");
    }
}

#[test]
fn a_review_starts_from_the_approval_and_saves() {
    let file = plugin(&encoded!(FEED_1));
    let installed = InstalledPlugin {
        approval: Some(Approval {
            asked: file.manifest().permissions.clone(),
            approved: vec![Permission::Storage],
        }),
        file,
    };
    let mut prompt = PermissionPrompt::review(&installed);
    assert_eq!(prompt.purpose(), &Purpose::Review, "why");
    assert_eq!(
        choices(&prompt),
        [Choice::Refuse, Choice::Allow, Choice::Refuse],
        "the user's choices"
    );
    let drawn = prompt.draw(&Theme::default(), window(), measure());
    let shown = texts(&drawn);
    assert_eq!(
        shown.first(),
        Some(&"Permissions of test.feed 1.0.0"),
        "the heading"
    );
    assert!(
        shown.contains(&"Save") && shown.contains(&"Cancel"),
        "{shown:?}"
    );
    assert!(click(&mut prompt, REFUSE), "cancel");
    assert_eq!(
        prompt.decision(),
        Some(&Decision::Refused),
        "a cancelled review"
    );
}

#[test]
fn toggling_cycles_through_the_choices() {
    let mut prompt = fresh(&encoded!(TRADER));
    let mut seen = Vec::new();
    for _ in 0..3 {
        assert!(prompt.toggle(0), "a toggle changes the choice");
        seen.push(prompt.items().first().unwrap().choice);
    }
    assert_eq!(
        seen,
        [Choice::Refuse, Choice::Allow, Choice::PaperOnly],
        "live orders"
    );

    let mut prompt = fresh(&encoded!(FEED_1));
    assert!(prompt.toggle(1), "storage");
    assert_eq!(
        choices(&prompt),
        [Choice::Allow, Choice::Refuse, Choice::Allow],
        "refused"
    );
    assert!(prompt.toggle(1), "storage again");
    assert_eq!(
        choices(&prompt),
        [Choice::Allow, Choice::Allow, Choice::Allow],
        "allowed"
    );
    assert!(!prompt.toggle(3), "no such item");
    assert!(
        !prompt.choose(1, Choice::PaperOnly),
        "paper only isn't a choice for storage"
    );
    assert!(!prompt.choose(1, Choice::Allow), "the same choice");
    assert!(!prompt.choose(9, Choice::Refuse), "no such item");
    assert!(prompt.choose(2, Choice::Refuse), "paper orders");
}

#[test]
fn an_approval_holds_what_the_user_allowed() {
    let mut prompt = fresh(&encoded!(FEED_2));
    assert_eq!(
        prompt.approval(),
        Approval {
            asked: prompt
                .items()
                .iter()
                .map(|item| item.permission.clone())
                .collect(),
            approved: vec![
                Permission::Net(strs(&["api.example.com", "stream.example.com:8443"])),
                Permission::Storage,
                Permission::Orders(Orders::Paper),
            ],
        },
        "the first choices"
    );
    prompt.choose(0, Choice::Refuse);
    prompt.choose(2, Choice::Allow);
    assert_eq!(
        prompt.approval().approved,
        [Permission::Storage, Permission::Orders(Orders::Live)],
        "no hosts, live orders"
    );
    prompt.choose(2, Choice::Refuse);
    assert_eq!(
        prompt.approval().approved,
        [Permission::Storage],
        "no orders"
    );
}

#[test]
fn the_hosts_a_user_names_become_net_grants() {
    let mut prompt = fresh(&encoded!(HOOK));
    assert_eq!(
        prompt.set_user_hosts(strs(&["hooks.example.com", "bad host"])),
        Err("bad host".into()),
        "a host with a space"
    );
    assert!(prompt.user_hosts().is_empty(), "nothing changed");
    let drawn = prompt.draw(&Theme::default(), window(), measure());
    let shown = texts(&drawn);
    assert!(
        shown.contains(&"You haven't named any servers yet."),
        "{shown:?}"
    );

    prompt
        .set_user_hosts(strs(&[
            "hooks.example.com",
            "localhost:9000",
            "hooks.example.com",
        ]))
        .unwrap();
    let approval = prompt.approval();
    assert_eq!(
        approval.approved,
        [
            Permission::Net(strs(&["hooks.example.com", "localhost:9000"])),
            Permission::UserHosts,
            Permission::Bus {
                publish: Vec::new(),
                subscribe: strs(&["alerts"]),
            },
        ],
        "each host once"
    );
    let manifest = plugin(&encoded!(HOOK)).manifest().clone();
    assert_eq!(
        Grants::new(&manifest, &approval.approved)
            .permissions()
            .first(),
        Some(&Permission::Net(strs(&[
            "hooks.example.com",
            "localhost:9000"
        ]))),
        "the host grants them"
    );
    let drawn = prompt.draw(&Theme::default(), window(), measure());
    let shown = texts(&drawn);
    assert!(
        shown.contains(&"localhost, port 9000: a program on this computer"),
        "{shown:?}"
    );
}

#[test]
fn the_hosts_named_before_come_back_and_a_refusal_drops_them() {
    let mut prompt = fresh(&encoded!(HOOK));
    prompt
        .set_user_hosts(strs(&["hooks.example.com", "localhost:9000"]))
        .unwrap();
    let approval = prompt.approval();
    let review = PermissionPrompt::install(
        &plugin(&encoded!(HOOK)),
        Replaces::SameVersion,
        Some(&approval),
    );
    assert_eq!(
        review.user_hosts(),
        strs(&["hooks.example.com", "localhost:9000"]),
        "the hosts named before"
    );
    prompt.choose(0, Choice::Refuse);
    assert!(
        !prompt
            .approval()
            .approved
            .iter()
            .any(|permission| matches!(permission, Permission::Net(_))),
        "refused user hosts grant none"
    );
}

#[test]
fn a_refused_net_stays_refused_when_the_user_named_hosts() {
    const BOTH: StaticManifest = StaticManifest {
        permissions: &[
            StaticPermission::Net(&["a.com"]),
            StaticPermission::UserHosts,
        ],
        ..HOOK
    };
    let previous = |approved| Approval {
        asked: vec![Permission::Net(strs(&["a.com"])), Permission::UserHosts],
        approved,
    };
    let cases = [
        (
            vec![Permission::Net(strs(&["mine.com"])), Permission::UserHosts],
            [Choice::Refuse, Choice::Allow],
            "only the user's hosts",
        ),
        (
            vec![
                Permission::Net(strs(&["a.com", "mine.com"])),
                Permission::UserHosts,
            ],
            [Choice::Allow, Choice::Allow],
            "both",
        ),
        (
            vec![Permission::Net(strs(&["a.com"]))],
            [Choice::Allow, Choice::Refuse],
            "only the manifest's",
        ),
    ];
    for (approved, expected, case) in cases {
        let prompt = PermissionPrompt::install(
            &plugin(&encoded!(BOTH)),
            Replaces::SameVersion,
            Some(&previous(approved)),
        );
        assert_eq!(choices(&prompt), expected, "{case}");
    }
}

#[test]
fn a_refused_net_and_a_named_manifest_host_read_back_as_they_were() {
    const TWO_HOSTS: StaticManifest = StaticManifest {
        permissions: &[
            StaticPermission::Net(&["a.com", "c.com"]),
            StaticPermission::UserHosts,
        ],
        ..HOOK
    };
    let file = plugin(&encoded!(TWO_HOSTS));
    let mut prompt = PermissionPrompt::install(&file, Replaces::Nothing, None);
    prompt.choose(0, Choice::Refuse);
    prompt.set_user_hosts(strs(&["a.com"])).unwrap();
    let approval = prompt.approval();
    assert_eq!(
        approval.grants(file.manifest()).permissions(),
        [Permission::Net(strs(&["a.com"]))],
        "only the host the user named"
    );

    let review = PermissionPrompt::install(&file, Replaces::SameVersion, Some(&approval));
    assert_eq!(
        choices(&review),
        [Choice::Refuse, Choice::Allow],
        "net stays refused"
    );
    assert_eq!(
        review.user_hosts(),
        strs(&["a.com"]),
        "the named host stays"
    );
    assert_eq!(review.approval(), approval, "saving changes nothing");
}

#[test]
fn hosts_named_before_leave_out_the_manifests_own() {
    let previous = Approval {
        asked: vec![Permission::Net(strs(&["a.com"])), Permission::UserHosts],
        approved: vec![
            Permission::Net(strs(&["a.com", "mine.com"])),
            Permission::UserHosts,
        ],
    };
    let prompt = PermissionPrompt::install(
        &plugin(&encoded!(HOOK)),
        Replaces::SameVersion,
        Some(&previous),
    );
    assert_eq!(prompt.user_hosts(), strs(&["mine.com"]), "the user's own");
    let without = Approval {
        asked: vec![Permission::Net(strs(&["a.com"]))],
        approved: vec![Permission::Net(strs(&["a.com", "mine.com"]))],
    };
    let prompt = PermissionPrompt::install(
        &plugin(&encoded!(HOOK)),
        Replaces::SameVersion,
        Some(&without),
    );
    assert!(prompt.user_hosts().is_empty(), "no user hosts asked before");
}

#[test]
fn approving_without_live_orders_decides_at_once() {
    let mut prompt = fresh(&encoded!(FEED_2));
    assert!(click(&mut prompt, APPROVE), "approve");
    let Some(Decision::Approved(approval)) = prompt.decision() else {
        panic!("expected an approval, got {:?}", prompt.stage());
    };
    assert!(
        approval
            .approved
            .contains(&Permission::Orders(Orders::Paper)),
        "paper orders"
    );
    assert!(
        prompt
            .draw(&Theme::default(), window(), measure())
            .commands
            .is_empty(),
        "nothing to draw"
    );
    assert!(!prompt.toggle(0), "choices are fixed once decided");
    prompt.refuse();
    assert!(
        matches!(prompt.decision(), Some(Decision::Approved(_))),
        "refuse after deciding"
    );
}

#[test]
fn live_orders_need_a_second_confirmation() {
    let mut prompt = fresh(&encoded!(TRADER));
    prompt.choose(0, Choice::Allow);
    assert!(click(&mut prompt, APPROVE), "approve");
    assert_eq!(prompt.stage(), &PromptStage::ConfirmLive, "asks again");
    let screen = prompt.draw(&Theme::default(), window(), measure());
    let shown = texts(&screen);
    assert_eq!(
        shown.first(),
        Some(&"Allow test.trader to trade with real money?"),
        "{shown:?}"
    );
    assert!(all_tokens(&screen), "every colour is a token");
    assert!(
        !prompt.choose(0, Choice::Refuse),
        "no changes while confirming"
    );
    prompt.approve();
    assert_eq!(
        prompt.stage(),
        &PromptStage::ConfirmLive,
        "approve again does nothing"
    );

    assert!(click(&mut prompt, BACK), "back");
    assert_eq!(prompt.stage(), &PromptStage::Review, "back to the list");
    prompt.approve();
    assert!(click(&mut prompt, CONFIRM_LIVE), "confirm");
    assert_eq!(
        prompt.decision(),
        Some(&Decision::Approved(Approval {
            asked: vec![Permission::Orders(Orders::Live)],
            approved: vec![Permission::Orders(Orders::Live)],
        })),
        "live orders"
    );

    let mut prompt = fresh(&encoded!(TRADER));
    prompt.choose(0, Choice::Allow);
    prompt.approve();
    assert!(click(&mut prompt, PAPER_ONLY), "paper only");
    assert_eq!(
        prompt.decision(),
        Some(&Decision::Approved(Approval {
            asked: vec![Permission::Orders(Orders::Live)],
            approved: vec![Permission::Orders(Orders::Paper)],
        })),
        "paper orders"
    );
    assert_eq!(choices(&prompt), [Choice::PaperOnly], "the choice says so");
}

#[test]
fn a_double_click_on_install_never_allows_live_orders() {
    let theme = Theme::default();
    let mut prompt = fresh(&encoded!(TRADER));
    prompt.choose(0, Choice::Allow);
    let rect_of = |screen: &super::Screen, id| {
        screen
            .controls
            .iter()
            .find(|shape| shape.target == achart_view::Target::Control(id))
            .map(|shape| shape.shape)
    };
    let review = prompt.draw(&theme, window(), measure());
    let Some(achart_view::Shape::Rect(install)) = rect_of(&review, APPROVE) else {
        panic!("no install button");
    };
    prompt.approve();
    let confirm = prompt.draw(&theme, window(), measure());
    let Some(achart_view::Shape::Rect(live)) = rect_of(&confirm, CONFIRM_LIVE) else {
        panic!("no live orders button");
    };
    let apart = live.x + live.width < install.x
        || install.x + install.width < live.x
        || live.y + live.height < install.y
        || install.y + install.height < live.y;
    assert!(apart, "{install:?} and {live:?} overlap");
    // Both corners of the install button, and its centre.
    for point in [
        Point::new(install.x, install.y),
        Point::new(install.x + install.width, install.y + install.height),
        Point::new(
            install.x + install.width / 2.0,
            install.y + install.height / 2.0,
        ),
    ] {
        assert_ne!(
            confirm.control_at(point),
            Some(CONFIRM_LIVE),
            "a second click at {point:?}"
        );
    }
}

#[test]
fn nothing_changes_while_live_orders_are_confirmed() {
    let theme = Theme::default();
    let small = LogicalSize::new(500, 260);
    let mut prompt = fresh(&encoded!(FEED_2));
    prompt.choose(2, Choice::Allow);
    let wheel = Input::Wheel(WheelEvent {
        point: Point::new(10.0, 10.0),
        delta: WheelDelta::Lines { x: 0.0, y: -100.0 },
        modifiers: Modifiers::default(),
    });
    assert!(
        prompt.input(&wheel, &theme, small, measure()),
        "the list scrolls"
    );
    let scrolled = prompt.draw(&theme, small, measure());
    prompt.approve();
    assert!(
        !prompt.input(&wheel, &theme, small, measure()),
        "the second screen doesn't scroll"
    );
    assert_eq!(
        prompt.set_user_hosts(strs(&["late.example.com"])),
        Ok(()),
        "a valid host"
    );
    assert!(prompt.user_hosts().is_empty(), "isn't taken once approved");
    prompt.back();
    assert_eq!(
        prompt.draw(&theme, small, measure()),
        scrolled,
        "the list kept its place"
    );
}

#[test]
fn confirming_does_nothing_outside_its_stage() {
    let mut prompt = fresh(&encoded!(TRADER));
    prompt.confirm_live();
    prompt.paper_only();
    prompt.back();
    assert_eq!(prompt.stage(), &PromptStage::Review, "still reviewing");
    prompt.approve();
    assert!(
        matches!(prompt.decision(), Some(Decision::Approved(approval)) if approval.approved == [Permission::Orders(Orders::Paper)]),
        "paper only needs no confirmation"
    );
}

#[test]
fn a_click_on_a_row_toggles_it_and_a_miss_does_nothing() {
    let mut prompt = fresh(&encoded!(FEED_1));
    assert!(click(&mut prompt, toggle_id(1)), "storage's row");
    assert_eq!(
        choices(&prompt),
        [Choice::Allow, Choice::Refuse, Choice::Allow],
        "refused"
    );
    let theme = Theme::default();
    assert!(
        !prompt.input(&press(Point::new(1.0, 1.0)), &theme, window(), measure()),
        "outside the panel"
    );
    let secondary = Input::Pointer(PointerEvent {
        action: PointerAction::Pressed(Button::Secondary),
        point: center_of(&prompt.draw(&theme, window(), measure()), APPROVE),
        modifiers: Modifiers::default(),
    });
    assert!(
        !prompt.input(&secondary, &theme, window(), measure()),
        "the secondary button"
    );
    assert_eq!(prompt.decision(), None, "nothing decided");
}

#[test]
fn escape_refuses_or_goes_back_and_enter_does_nothing() {
    let theme = Theme::default();
    let mut prompt = fresh(&encoded!(TRADER));
    assert!(
        !prompt.input(
            &key(NamedKey::Enter, KeyState::Pressed),
            &theme,
            window(),
            measure()
        ),
        "enter"
    );
    assert!(
        !prompt.input(
            &key(NamedKey::Escape, KeyState::Released),
            &theme,
            window(),
            measure()
        ),
        "release"
    );
    prompt.choose(0, Choice::Allow);
    prompt.approve();
    assert!(
        prompt.input(
            &key(NamedKey::Escape, KeyState::Pressed),
            &theme,
            window(),
            measure()
        ),
        "escape"
    );
    assert_eq!(prompt.stage(), &PromptStage::Review, "back from confirming");
    assert!(
        prompt.input(
            &key(NamedKey::Escape, KeyState::Pressed),
            &theme,
            window(),
            measure()
        ),
        "again"
    );
    assert_eq!(prompt.decision(), Some(&Decision::Refused), "refused");
    assert!(
        !prompt.input(
            &key(NamedKey::Escape, KeyState::Pressed),
            &theme,
            window(),
            measure()
        ),
        "done"
    );
}

#[test]
fn a_long_list_scrolls_with_the_wheel() {
    let theme = Theme::default();
    let small = LogicalSize::new(500, 260);
    let mut prompt = fresh(&encoded!(FEED_2));
    let wheel = |y| {
        Input::Wheel(WheelEvent {
            point: Point::new(10.0, 10.0),
            delta: WheelDelta::Lines { x: 0.0, y },
            modifiers: Modifiers::default(),
        })
    };
    assert!(
        !prompt.input(&wheel(1.0), &theme, small, measure()),
        "up at the top"
    );
    assert!(
        prompt.input(&wheel(-100.0), &theme, small, measure()),
        "down to the end"
    );
    let drawn = prompt.draw(&theme, small, measure());
    let shown = texts(&drawn);
    assert!(
        shown.contains(&"Send paper orders") || shown.iter().any(|line| line.contains("orders")),
        "{shown:?}"
    );
    assert!(!shown.contains(&"More below: scroll down"), "at the end");
    assert!(
        !prompt.input(&wheel(-1.0), &theme, small, measure()),
        "past the end"
    );
}

#[test]
fn each_row_shows_its_choice_in_words_and_a_filled_box_when_on() {
    let theme = Theme::default();
    let mut prompt = fresh(&encoded!(FEED_2));
    prompt.choose(1, Choice::Refuse);
    let screen = prompt.draw(&theme, window(), measure());
    let shown = texts(&screen);
    let states: Vec<&str> = shown
        .iter()
        .copied()
        .filter(|line| ["allowed", "paper only", "refused"].contains(line))
        .collect();
    assert_eq!(
        states,
        ["allowed", "refused", "paper only"],
        "each row's choice"
    );
    let filled = screen
        .commands
        .iter()
        .filter(|command| {
            matches!(command, Command::FillTriangles { color, .. }
                if *color == on_panel(ColorToken::Accent))
        })
        .count();
    assert_eq!(filled, 3, "two boxes that are on, and the Install button");
    assert!(
        !shown.contains(&"You haven't named any servers yet."),
        "no user hosts for a plugin that doesn't ask for them"
    );
}

#[test]
fn paper_only_changes_only_live_orders() {
    let mut prompt = fresh(&encoded!(FEED_2));
    prompt.choose(2, Choice::Allow);
    prompt.approve();
    prompt.paper_only();
    assert_eq!(
        choices(&prompt),
        [Choice::Allow, Choice::Allow, Choice::PaperOnly],
        "the other choices stay"
    );
}

/// A plugin with an id as long as an id may be, long host names, and every kind of permission.
const SPRAWLING: StaticManifest = StaticManifest {
    id: "com.example.a-plugin-with-a-name-as-long-as-any-id-may-be-xyz",
    version: "10.20.30-rc.1+build.5",
    roles: &[achart_abi::manifest::Role::Compute],
    permissions: &[
        StaticPermission::Net(&[
            "a-very-long-subdomain-name-without-any-spaces-in-it.market-data.feeds.example.com:8443",
            "stream.example.com",
        ]),
        StaticPermission::Storage,
        StaticPermission::Secrets(&["exchange-api-key-for-the-primary-trading-account"]),
        StaticPermission::ReadGraph,
        StaticPermission::Notify,
        StaticPermission::Clipboard,
        StaticPermission::FilesPick,
        StaticPermission::Bus {
            publish: &["signals.momentum-breakouts-across-every-watched-symbol"],
            subscribe: &["alerts"],
        },
        StaticPermission::UserHosts,
        StaticPermission::Orders(Orders::Live),
    ],
    ..StaticManifest::BLANK
};

#[test]
fn a_long_name_and_many_permissions_stay_inside_the_panel_at_every_scroll() {
    let theme = Theme::default();
    let small = LogicalSize::new(520, 420);
    let mut prompt = fresh(&encoded!(SPRAWLING));
    assert_eq!(
        prompt.set_user_hosts(strs(&[
            "my-own-server-with-a-long-name.internal.example.org:9443"
        ])),
        Ok(())
    );
    let mut seen = Vec::new();
    let mut last = None;
    loop {
        let screen = prompt.draw(&theme, small, measure());
        assert_eq!(
            outside_the_column(&screen, &theme, measure()),
            [],
            "no line reaches past the column"
        );
        assert!(
            screen.max_scroll > 0.0,
            "the list is longer than the window"
        );
        for shape in &screen.controls {
            if !seen.contains(&shape.target) {
                seen.push(shape.target);
            }
        }
        let shown: Vec<String> = texts(&screen).into_iter().map(String::from).collect();
        if last.as_ref() == Some(&shown) {
            break;
        }
        last = Some(shown);
        let wheel = Input::Wheel(WheelEvent {
            point: Point::new(10.0, 10.0),
            delta: WheelDelta::Lines { x: 0.0, y: -1.0 },
            modifiers: Modifiers::default(),
        });
        prompt.input(&wheel, &theme, small, measure());
    }
    for index in 0..prompt.items().len() {
        assert!(
            seen.contains(&achart_view::Target::Control(toggle_id(index))),
            "permission {index} can be clicked at some scroll"
        );
    }
    let shown = last.unwrap_or_default().join(" ");
    assert!(
        shown.contains("paper only"),
        "the end shows live orders: {shown}"
    );
}

#[test]
fn a_right_to_left_name_stays_inside_the_prompt() {
    const NAMED: StaticManifest = StaticManifest {
        name: Some("\u{5d0}WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW"),
        ..SPRAWLING
    };
    let theme = Theme::default();
    let prompt = fresh(&encoded!(NAMED));
    for width in [360, 520, 800] {
        let size = LogicalSize::new(width, 700);
        let screen = prompt.draw(&theme, size, measure());
        assert!(!screen.controls.is_empty(), "{width}: it has room");
        assert_eq!(
            outside_the_column(&screen, &theme, measure()),
            [],
            "{width}"
        );
    }
}

#[test]
fn trust_mark_draws_on_review_and_live_confirmation_in_light_and_dark_themes() {
    let mark = TrustMark::from_oklch(
        "◆",
        Oklch {
            lightness: 0.62,
            chroma: 0.15,
            hue: 160.0,
            alpha: 1.0,
        },
    )
    .unwrap();
    let check_modes = |prompt: &PermissionPrompt, heading: &str, stage: &str| {
        for (theme, mode) in [
            (Theme::new(Mode::Light), "light"),
            (Theme::new(Mode::Dark), "dark"),
        ] {
            let screen = prompt.draw(&theme, window(), measure());
            assert_draws_trust_mark(&screen, &mark, &theme, &format!("{stage} {mode}"));
            assert_eq!(
                outside_the_column(&screen, &theme, measure()),
                [],
                "{stage} {mode} stays inside column"
            );
            let shown = texts(&screen);
            assert_eq!(shown.first(), Some(&"◆"), "{stage} {mode}: mark first");
            assert_eq!(shown.get(1), Some(&heading), "{stage} {mode}: heading");
        }
    };
    let mut prompt = fresh(&encoded!(TRADER)).with_trust_mark(Some(mark.clone()));
    assert_eq!(prompt.trust_mark(), Some(&mark), "getter returns the mark");
    prompt.choose(0, Choice::Allow);
    check_modes(&prompt, "Install test.trader 2.0.0?", "review");

    prompt.approve();
    assert_eq!(
        prompt.stage(),
        &PromptStage::ConfirmLive,
        "reached live confirmation"
    );
    check_modes(
        &prompt,
        "Allow test.trader to trade with real money?",
        "confirm live",
    );

    // Clearing the mark removes the badge and restores all-token drawing.
    prompt.set_trust_mark(None);
    assert_eq!(prompt.trust_mark(), None, "cleared");
    let plain = prompt.draw(&Theme::new(Mode::Light), window(), measure());
    assert!(all_tokens(&plain), "without mark every colour is a token");
    assert_eq!(
        texts(&plain).first(),
        Some(&"Allow test.trader to trade with real money?"),
        "without mark heading is first"
    );
}

#[test]
fn trust_mark_on_prompt_keeps_controls_clickable_stays_pinned_and_handles_small_windows() {
    let theme = Theme::new(Mode::Light);
    let mark = TrustMark::new("★", Color::rgb(0xe8, 0x9b, 0x2d)).unwrap();
    let small = LogicalSize::new(520, 420);
    let mut prompt = fresh(&encoded!(SPRAWLING)).with_trust_mark(Some(mark.clone()));

    // Scroll all the way to the bottom and verify the mark stays visible and inside bounds.
    let wheel = Input::Wheel(WheelEvent {
        point: Point::new(10.0, 10.0),
        delta: WheelDelta::Lines { x: 0.0, y: -100.0 },
        modifiers: Modifiers::default(),
    });
    assert!(
        prompt.input(&wheel, &theme, small, measure()),
        "long list scrolls with trust mark"
    );
    let bottom = prompt.draw(&theme, small, measure());
    assert_draws_trust_mark(&bottom, &mark, &theme, "scrolled sprawling prompt");
    assert_eq!(
        outside_the_column(&bottom, &theme, measure()),
        [],
        "stays inside column when scrolled"
    );
    let last_index = prompt.items().len() - 1;
    let last_toggle = center_of(&bottom, toggle_id(last_index));
    assert!(
        prompt.input(&press(last_toggle), &theme, small, measure()),
        "scrolled toggle hits accurately with pinned trust mark"
    );
    assert_eq!(
        prompt.items().last().map(|item| item.choice),
        Some(Choice::Refuse),
        "clicking scrolled bottom permission toggled it from PaperOnly to Refuse"
    );

    // Click a visible toggle at the top and approve live orders cleanly.
    let mut trader = fresh(&encoded!(TRADER)).with_trust_mark(Some(mark.clone()));
    assert!(click(&mut trader, toggle_id(0)), "toggle clicked");
    assert!(click(&mut trader, toggle_id(0)), "toggled to Allow");
    assert_eq!(choices(&trader), [Choice::Allow], "live allowed");
    let review = trader.draw(&theme, window(), measure());
    let install_center = center_of(&review, APPROVE);
    assert!(click(&mut trader, APPROVE), "approve opens live confirm");
    let confirm = trader.draw(&theme, window(), measure());
    assert_ne!(
        confirm.control_at(install_center),
        Some(CONFIRM_LIVE),
        "double-click on Install never hits live confirm"
    );
    assert!(click(&mut trader, CONFIRM_LIVE), "confirm live clicked");
    assert!(
        matches!(trader.decision(), Some(Decision::Approved(_))),
        "live orders approved"
    );

    // Tiny window degrades cleanly to the resize note with no controls.
    let tiny = fresh(&encoded!(TRADER)).with_trust_mark(Some(mark)).draw(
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
fn a_partial_grant_doesnt_check_the_whole_list() {
    let asked = Permission::Secrets(strs(&["a", "b"]));
    let partial = Permission::Secrets(strs(&["a"]));
    assert_eq!(super::previous_choice(&asked, &[partial]), Choice::Refuse);
    assert_eq!(
        super::previous_choice(&asked, std::slice::from_ref(&asked)),
        Choice::Allow
    );
}

#[test]
fn a_long_server_name_hangs_and_its_explanation_wraps() {
    /// The left edge of each text of `commands`.
    fn placed(commands: &[Command], dx: f32, found: &mut Vec<(String, f32)>) {
        for command in commands {
            if let Command::Text {
                content, origin, ..
            } = command
            {
                found.push((content.clone(), origin.x + dx));
            } else if let Command::Clip {
                offset, commands, ..
            } = command
            {
                placed(commands, dx + offset.x, found);
            }
        }
    }
    const LONG: StaticManifest = StaticManifest {
        permissions: &[StaticPermission::Net(&[
            "market-data-gateway.eu-central-region.exchange.example.com",
        ])],
        ..PLAIN
    };
    let prompt = fresh(&encoded!(LONG));
    let screen = prompt.draw(&Theme::default(), LogicalSize::new(360, 900), measure());
    let mut lines = Vec::new();
    placed(&screen.commands, 0.0, &mut lines);
    let after = |start: &str| {
        let first = lines.iter().position(|(line, _)| line.starts_with(start));
        let [(_, first), (next, second), ..] = &lines[first.expect(start)..] else {
            panic!("two lines: {lines:?}");
        };
        (next.as_str(), second - first)
    };
    let (next, further_in) = after("It can send");
    assert!(!next.starts_with("market"), "it takes two lines");
    assert!(further_in.abs() < 0.01, "{further_in}");
    let (next, further_in) = after("market-data-gateway");
    assert!(next.starts_with('.'), "{next} goes on before a dot");
    assert!(further_in > 1.0, "{further_in}");
}
