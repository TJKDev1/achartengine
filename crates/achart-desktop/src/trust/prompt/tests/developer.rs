//! A prompt a developer tool opened through the control channel (ADR 0074).

use core::time::Duration;

use achart_draw::Color;
use achart_draw::theme::Theme;
use achart_host::manifest::{Orders, Permission};

use super::super::{
    APPROVE, Choice, DEVELOPER_TOOL_CLICK_DELAY, Decision, PermissionPrompt, PromptStage, REFUSE,
    Requester, ToolName, toggle_id,
};
use super::{choices, click, window};
use crate::grants_file::Approval;
use crate::install::Replaces;
use crate::install::fixtures::{FEED_2, PLAIN, TRADER, encoded, plugin};
use crate::trust::layout::tests::{assert_draws_trust_mark, measure, texts};
use crate::trust::mark::TrustMark;

fn from_tool(manifest: &[u8], tool: &str) -> PermissionPrompt {
    PermissionPrompt::for_developer_tool(&plugin(manifest), Replaces::Nothing, None, tool)
}

/// A prompt from a tool that has been on screen long enough to take clicks.
fn ready(manifest: &[u8]) -> PermissionPrompt {
    let mut prompt = from_tool(manifest, "achart-dev 0.3.0");
    prompt.set_open_for(DEVELOPER_TOOL_CLICK_DELAY);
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
    let shown = shown(&prompt);
    assert_eq!(
        shown.get(..3),
        Some(
            &[
                "Install test.plain 1.0.0?".to_owned(),
                "Asked for by a developer tool".to_owned(),
                "Calls itself \u{201C}achart-dev 0.3.0\u{201D}".to_owned(),
            ][..]
        ),
        "{shown:?}"
    );
    assert_eq!(
        shown.last().map(String::as_str),
        Some("Install"),
        "{shown:?}"
    );

    let user = PermissionPrompt::install(&plugin(&encoded!(PLAIN)), Replaces::Nothing, None);
    assert_eq!(user.requester(), &Requester::User, "the user's install");
    assert!(
        !shown_has(&user, "developer tool"),
        "the user's install names no tool"
    );
}

fn shown_has(prompt: &PermissionPrompt, needle: &str) -> bool {
    shown(prompt).iter().any(|text| text.contains(needle))
}

#[test]
fn a_tool_name_cannot_break_lines_reorder_text_or_run_long() {
    let cases = [
        ("line\nbreak\r\tand\u{2028}more", "line break and more"),
        ("evil\u{202E}lmth.exe", "evillmth.exe"),
        ("\u{2066}isolate\u{2069}\u{200F}mark\u{061C}", "isolatemark"),
        ("zero\u{200B}width\u{FEFF}\u{00AD}\u{2060}", "zerowidth"),
        ("nul\u{0}bell\u{7}esc\u{1B}[31mred", "nulbellesc[31mred"),
        ("  spaced   out  ", "spaced out"),
        ("", "unnamed"),
        ("\u{202E}\n\u{200B}", "unnamed"),
        (&"x".repeat(40), &"x".repeat(40)),
    ];
    for (raw, want) in cases {
        assert_eq!(ToolName::new(raw).as_str(), want, "{raw:?}");
    }
    let long = format!("{}{}", "é".repeat(40), "tail");
    assert_eq!(
        ToolName::new(&long).as_str(),
        format!("{}…", "é".repeat(40)),
        "cut to 40 characters"
    );

    let prompt = from_tool(&encoded!(PLAIN), "Approve\u{202E}\nInstall now");
    let shown = shown(&prompt);
    assert!(
        shown.contains(&"Calls itself \u{201C}Approve Install now\u{201D}".to_owned()),
        "drawn on one quoted line: {shown:?}"
    );
}

#[test]
fn clicks_count_only_after_the_first_second() {
    let mut prompt = from_tool(&encoded!(PLAIN), "tool");
    assert!(!prompt.takes_clicks(), "just opened");
    assert!(!click(&mut prompt, APPROVE), "an early click on Install");
    prompt.set_open_for(DEVELOPER_TOOL_CLICK_DELAY.saturating_sub(Duration::from_millis(1)));
    assert!(
        !click(&mut prompt, APPROVE),
        "a click just before the second"
    );
    assert!(!click(&mut prompt, REFUSE), "Don't install waits too");
    assert_eq!(prompt.stage(), &PromptStage::Review, "still waiting");
    assert_eq!(prompt.decision(), None, "waiting for the user");

    prompt.set_open_for(DEVELOPER_TOOL_CLICK_DELAY);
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

    let user = PermissionPrompt::install(&plugin(&encoded!(PLAIN)), Replaces::Nothing, None);
    assert!(
        user.takes_clicks(),
        "the user's own install takes clicks at once"
    );
}

#[test]
fn approve_and_refuse_reach_the_requester() {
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

    // A grants file that somehow holds live orders still comes back as paper only.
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
    assert_eq!(
        choices(&prompt),
        [Choice::PaperOnly],
        "from a live approval"
    );

    // The user's own install still offers them.
    let mut user = PermissionPrompt::install(&plugin(&encoded!(TRADER)), Replaces::Nothing, None);
    assert!(
        user.choose(0, Choice::Allow),
        "the user may allow live orders"
    );
    let mut user = PermissionPrompt::install(&plugin(&encoded!(TRADER)), Replaces::Nothing, None);
    user.choose(0, Choice::Refuse);
    assert!(user.toggle(0), "toggle from refused");
    assert_eq!(choices(&user), [Choice::Allow], "the user's goes to allow");
}

#[test]
fn the_trust_mark_stays_on_a_developer_tools_prompt() {
    let theme = Theme::default();
    let mark = TrustMark::new("★", Color::rgb(0xe8, 0x9b, 0x2d)).unwrap();
    let prompt =
        from_tool(&encoded!(PLAIN), "\u{2605} achart-dev").with_trust_mark(Some(mark.clone()));
    let screen = prompt.draw(&theme, window(), measure());
    assert_draws_trust_mark(&screen, &mark, &theme, "developer tool's prompt");
}
