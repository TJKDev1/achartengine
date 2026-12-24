//! Tests of the log box's height. The page's tests scroll it.

use achart_draw::theme::{ColorToken, Theme};
use achart_ui::TextStyle;

use super::super::Panel;
use super::super::tests::Halves;
use super::{LogRow, MOST_OF_CARD, SHOWN_LINES};
use crate::LogicalSize;

#[test]
fn a_long_log_takes_a_few_lines_and_less_in_a_low_window() {
    let theme = Theme::default();
    let lines: Vec<LogRow> = (0..40)
        .map(|number| LogRow {
            number,
            time: String::new(),
            word: "Info",
            ink: ColorToken::TextMuted,
            message: "message".to_owned(),
            from_app: false,
        })
        .collect();
    let mut limits = Vec::new();
    for height in [900, 250] {
        let mut panel = Panel::card(&theme, &Halves, LogicalSize::new(600, height), 0.0, None);
        let line = panel.lay_small("0", TextStyle::Small, panel.width).height;
        let (few, part) = (SHOWN_LINES * line, MOST_OF_CARD * panel.frame.height);
        panel.log(&lines, None, 0.0);
        let shown = panel.rows.last().unwrap().laid.height;
        assert!((shown - few.min(part)).abs() < 0.01, "{height}: {shown}");
        limits.push(few < part);
    }
    assert_eq!(limits, [true, false], "each limit once");
}
