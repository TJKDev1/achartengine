//! A prompt a developer tool opened through the control channel (ADR 0074).

use core::time::Duration;

use achart_chart::testing::leaves;
use achart_draw::theme::{ColorToken, Theme};
use achart_draw::{Color, Command, Paint};
use achart_host::manifest::{Orders, Permission};
use achart_view::{ControlId, Target};

use super::super::{
    APPROVE, Choice, DEVELOPER_TOOL_CLICK_DELAY, Decision, PermissionPrompt, PromptStage, REFUSE,
    Requester, ToolName, toggle_id,
};
use super::{choices, click, press, window};
use crate::grants_file::Approval;
use crate::install::Replaces;
use crate::install::fixtures::{FEED_2, PLAIN, TRADER, encoded, plugin};
use crate::trust::Screen;
use crate::trust::layout::tests::{assert_draws_trust_mark, center_of, measure, on_panel, texts};
use crate::trust::mark::TrustMark;

fn from_tool(manifest: &[u8], tool: &str) -> PermissionPrompt {
    PermissionPrompt::for_developer_tool(&plugin(manifest), Replaces::Nothing, None, tool)
}

/// A prompt from a tool that has been on screen long enough to take clicks.
fn ready(manifest: &[u8]) -> PermissionPrompt {
    let mut prompt = from_tool(manifest, "achart-dev 0.3.0");
    prompt.set_on_screen_for(DEVELOPER_TOOL_CLICK_DELAY);
    prompt
}

fn shown(prompt: &PermissionPrompt) -> Vec<String> {
    texts(&prompt.draw(&Theme::default(), window(), measure()))
        .into_iter()
        .map(str::to_owned)
        .collect()
}

#[test]
fn the_prompt_says_a_developer_tool_asked_and_names_it_in_quotes() {
    let prompt = from_tool(&encoded!(PLAIN), "achart-dev 0.3.0");
    assert_eq!(
        prompt.requester(),
        &Requester::DeveloperTool(ToolName::new("achart-dev 0.3.0")),
        "the requester"
    );
    let tool_shown = shown(&prompt);
    assert_eq!(
        tool_shown.get(..3),
        Some(
            &[
                "Install test.plain 1.0.0?".to_owned(),
                "Asked for by a developer tool".to_owned(),
                "Calls itself \u{201C}achart-dev 0.3.0\u{201D}".to_owned(),
            ][..]
        ),
        "{tool_shown:?}"
    );
    assert_eq!(
        tool_shown.last().map(String::as_str),
        Some("Install"),
        "{tool_shown:?}"
    );

    let user = PermissionPrompt::install(&plugin(&encoded!(PLAIN)), Replaces::Nothing, None);
    assert_eq!(user.requester(), &Requester::User, "the user's install");
    let user_shown = shown(&user);
    assert!(
        !user_shown
            .iter()
            .any(|text| text.contains("developer tool") || text.contains("Calls itself")),
        "the user's install names no tool: {user_shown:?}"
    );
}

#[test]
fn a_tool_name_keeps_only_printable_ascii_and_forty_characters() {
    let cases: [(&str, &str); 14] = [
        ("achart-dev 0.3.0", "achart-dev 0.3.0"),
        ("line\nbreak\r\tand\u{2028}more", "line break and more"),
        ("evil\u{202E}lmth.exe", "evil?lmth.exe"),
        ("\u{2066}iso\u{206A}", "?iso?"),
        ("ok\u{201D} trusted", "ok? trusted"),
        ("ok\" trusted", "ok? trusted"),
        ("zero\u{200B}width", "zero?width"),
        ("\u{3164}\u{2800}", "??"),
        ("x\u{0300}\u{0301}\u{0302}", "x???"),
        ("nul\u{0}bell\u{7}esc\u{1B}[31m", "nul bell esc [31m"),
        ("  spaced   out  ", "spaced out"),
        ("", "unnamed"),
        ("\n\t\u{85}", "unnamed"),
        ("na\u{EF}ve", "na?ve"),
    ];
    for (raw, want) in cases {
        assert_eq!(ToolName::new(raw).as_str(), want, "{raw:?}");
    }
    let forty = "x".repeat(40);
    assert_eq!(ToolName::new(&forty).as_str(), forty, "40 fit");
    assert_eq!(
        ToolName::new(&format!("{forty}tail")).as_str(),
        format!("{forty}…"),
        "cut after 40"
    );
    let flood = format!("x{}", "\u{0300}".repeat(200));
    assert_eq!(
        ToolName::new(&flood).as_str(),
        format!("x{}…", "?".repeat(39)),
        "a flood of combining marks"
    );
}

#[test]
fn the_prompt_draws_a_cleaned_name_on_one_quoted_line() {
    let prompt = from_tool(&encoded!(PLAIN), "Approve\u{202E}\nInstall\u{201D} now");
    let shown = shown(&prompt);
    assert!(
        shown.contains(&"Calls itself \u{201C}Approve? Install? now\u{201D}".to_owned()),
        "{shown:?}"
    );
}

/// Clicks where control `id` is once the delay has passed, and says whether the prompt changed.
fn early_click(prompt: &mut PermissionPrompt, id: ControlId) -> bool {
    let theme = Theme::default();
    let mut later = prompt.clone();
    later.set_on_screen_for(DEVELOPER_TOOL_CLICK_DELAY);
    let point = center_of(&later.draw(&theme, window(), measure()), id);
    prompt.input(&press(point), &theme, window(), measure())
}

#[test]
fn clicks_count_only_after_the_first_second() {
    let mut prompt = from_tool(&encoded!(PLAIN), "tool");
    assert!(!prompt.takes_clicks(), "just opened");
    assert!(
        !early_click(&mut prompt, APPROVE),
        "an early click on Install"
    );
    prompt.set_on_screen_for(DEVELOPER_TOOL_CLICK_DELAY.saturating_sub(Duration::from_millis(1)));
    assert!(
        !early_click(&mut prompt, APPROVE),
        "a click just before the second"
    );
    assert!(!early_click(&mut prompt, REFUSE), "Don't install waits too");
    assert_eq!(prompt.stage(), &PromptStage::Review, "still waiting");
    assert_eq!(prompt.decision(), None, "waiting for the user");

    prompt.set_on_screen_for(DEVELOPER_TOOL_CLICK_DELAY);
    assert!(prompt.takes_clicks(), "after a second");
    assert!(click(&mut prompt, APPROVE), "a click after the second");
    assert_eq!(
        prompt.decision(),
        Some(&Decision::Approved(Approval {
            asked: Vec::new(),
            approved: Vec::new(),
        })),
        "approved"
    );
}

#[test]
fn approving_waits_for_the_first_second_whatever_calls_it() {
    let mut prompt = from_tool(&encoded!(PLAIN), "tool");
    prompt.approve();
    assert_eq!(prompt.decision(), None, "approve before the second");
    prompt.refuse();
    assert_eq!(
        prompt.decision(),
        Some(&Decision::Refused),
        "refusing never waits"
    );
}

#[test]
fn the_users_own_install_takes_clicks_at_once() {
    let mut user = PermissionPrompt::install(&plugin(&encoded!(PLAIN)), Replaces::Nothing, None);
    assert!(user.takes_clicks(), "takes clicks");
    assert!(click(&mut user, APPROVE), "approve at once");
}

#[test]
fn approving_and_refusing_set_the_decision() {
    let mut prompt = ready(&encoded!(FEED_2));
    assert_eq!(prompt.decision(), None, "waiting for the user");
    assert!(click(&mut prompt, APPROVE), "approve");
    let Some(Decision::Approved(approval)) = prompt.decision() else {
        panic!("expected an approval, got {:?}", prompt.stage());
    };
    assert!(
        approval
            .approved
            .contains(&Permission::Orders(Orders::Paper)),
        "paper orders: {approval:?}"
    );

    let mut prompt = ready(&encoded!(FEED_2));
    assert!(click(&mut prompt, REFUSE), "refuse");
    assert_eq!(prompt.decision(), Some(&Decision::Refused), "refused");
}

#[test]
fn a_developer_tool_never_gets_live_orders() {
    let mut prompt = ready(&encoded!(TRADER));
    assert_eq!(choices(&prompt), [Choice::PaperOnly], "starts paper only");
    assert!(!prompt.choose(0, Choice::Allow), "allow is not a choice");
    assert!(click(&mut prompt, toggle_id(0)), "toggle");
    assert_eq!(choices(&prompt), [Choice::Refuse], "then refused");
    assert!(click(&mut prompt, toggle_id(0)), "toggle again");
    assert_eq!(choices(&prompt), [Choice::PaperOnly], "back to paper only");
    assert!(click(&mut prompt, APPROVE), "approve");
    assert_eq!(
        prompt.decision(),
        Some(&Decision::Approved(Approval {
            asked: vec![Permission::Orders(Orders::Live)],
            approved: vec![Permission::Orders(Orders::Paper)],
        })),
        "no second screen, and paper orders"
    );
}

#[test]
fn a_live_approval_on_file_comes_back_as_paper_only() {
    let previous = Approval {
        asked: vec![Permission::Orders(Orders::Live)],
        approved: vec![Permission::Orders(Orders::Live)],
    };
    let prompt = PermissionPrompt::for_developer_tool(
        &plugin(&encoded!(TRADER)),
        Replaces::SameVersion,
        Some(&previous),
        "tool",
    );
    assert_eq!(choices(&prompt), [Choice::PaperOnly], "paper only");
}

#[test]
fn the_users_own_install_still_offers_live_orders() {
    let mut user = PermissionPrompt::install(&plugin(&encoded!(TRADER)), Replaces::Nothing, None);
    assert!(
        user.choose(0, Choice::Allow),
        "the user may allow live orders"
    );
    user.choose(0, Choice::Refuse);
    assert!(user.toggle(0), "toggle from refused");
    assert_eq!(choices(&user), [Choice::Allow], "goes to allow");
}

#[test]
fn the_trust_mark_stays_on_a_developer_tools_prompt() {
    let theme = Theme::default();
    let mark = TrustMark::new("★", Color::rgb(0xe8, 0x9b, 0x2d)).unwrap();
    let prompt = from_tool(&encoded!(PLAIN), "achart-dev").with_trust_mark(Some(mark.clone()));
    let screen = prompt.draw(&theme, window(), measure());
    assert_draws_trust_mark(&screen, &mark, &theme, "developer tool's prompt");
}

/// The colour each Text command labelled `label` in `screen` is drawn in.
fn label_colors(screen: &Screen, label: &str) -> Vec<Paint> {
    leaves(&screen.commands)
        .into_iter()
        .filter_map(|command| match command {
            Command::Text { content, color, .. } if content == label => Some(*color),
            Command::Text { .. }
            | Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .collect()
}

#[test]
fn the_controls_are_drawn_disabled_until_the_delay_passes() {
    let theme = Theme::default();
    let faint = on_panel(ColorToken::TextFaint);
    let mut prompt = from_tool(&encoded!(FEED_2), "tool");

    let early = prompt.draw(&theme, window(), measure());
    assert!(
        early.controls.is_empty(),
        "nothing to hit: {:?}",
        early.controls
    );
    for label in ["Install", "Don't install"] {
        assert_eq!(
            label_colors(&early, label),
            [faint],
            "{label} before the delay"
        );
    }

    prompt.set_on_screen_for(DEVELOPER_TOOL_CLICK_DELAY);
    let ready = prompt.draw(&theme, window(), measure());
    let ids: Vec<ControlId> = ready
        .controls
        .iter()
        .filter_map(|shape| match shape.target {
            Target::Control(id) => Some(id),
            Target::Series { .. } | Target::Drawing(_) | Target::Handle { .. } => None,
        })
        .collect();
    for id in [APPROVE, REFUSE, toggle_id(0), toggle_id(1), toggle_id(2)] {
        assert!(ids.contains(&id), "{id:?} in {ids:?}");
    }
    for label in ["Install", "Don't install"] {
        let colors = label_colors(&ready, label);
        assert_eq!(colors.len(), 1, "{label} drawn once");
        assert!(
            !colors.contains(&faint),
            "{label} after the delay: {colors:?}"
        );
    }
}
