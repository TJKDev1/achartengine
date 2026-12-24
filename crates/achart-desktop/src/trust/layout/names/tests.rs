//! Tests of how a name breaks over lines, at a pixel a character.

use achart_draw::Command;
use achart_draw::theme::Theme;

use super::super::tests::Halves;
use super::Panel;
use super::broken;
use crate::LogicalSize;

fn lines(text: &str, width: usize) -> Vec<String> {
    let pixels = |chars: usize| f32::from(u16::try_from(chars).unwrap());
    broken(text, (pixels(width), pixels(width - 2)), |part| {
        pixels(part.chars().count())
    })
}

#[test]
fn a_name_breaks_before_a_dot_so_no_line_reads_as_another() {
    for (text, width, expected) in [
        ("api.example.com", 15, vec!["api.example.com"]),
        ("api.example.com", 14, vec!["api.example…", ".com"]),
        ("api.example.com", 11, vec!["api…", ".example…", ".com"]),
        // The end of a name is narrower than the "…" in its place would be.
        ("see api.b", 8, vec!["see", "api.b"]),
        (
            "ws.example.com:8443, encrypted",
            20,
            vec!["ws.example.com:8443,", "encrypted"],
        ),
        (
            "It reads. It writes.",
            9,
            vec!["It reads.", "It", "writes."],
        ),
        ("see a.b.", 5, vec!["see", "a…", ".b."]),
        ("", 5, vec![""]),
    ] {
        assert_eq!(lines(text, width), expected, "{text} in {width}");
    }
}

#[test]
fn a_part_too_long_for_a_line_breaks_after_a_hyphen_or_says_that_it_was_cut() {
    for (text, width, expected) in [
        // The part before the dots fits a line, so its hyphen isn't used.
        (
            "us-east.example.com",
            10,
            vec!["us-east…", ".exampl…", "…e.com"],
        ),
        (
            "quant-research-lab.com",
            13,
            vec!["quant-…", "…research-…", "…lab.com"],
        ),
        (
            "abcdefghijkl.com",
            8,
            vec!["abcde…", "…fghi…", "…jkl…", ".com"],
        ),
        ("ééééééééé", 7, vec!["éééé…", "…ééé…", "…éé"]),
        ("abcdefghi", 7, vec!["abcd…", "…efg…", "…hi"]),
    ] {
        assert_eq!(lines(text, width), expected, "{text} in {width}");
    }
}

#[test]
fn no_line_of_a_crafted_name_is_another_name() {
    let filler = "w".repeat(44);
    let long = "w".repeat(60);
    for (text, first, last) in [
        (format!("{filler}-kraken.com"), None, "…kraken.com"),
        (
            format!("api.kraken.com.{long}.evil.io"),
            Some("api.kraken.com…"),
            ".evil.io",
        ),
        (format!("api.kraken.com-{long}.evil.io"), None, ".evil.io"),
    ] {
        let lines = lines(&text, 46);
        for (index, line) in lines.iter().enumerate() {
            let goes_on = index + 1 < lines.len();
            assert_eq!(line.ends_with('…'), goes_on, "{lines:?}");
            let marked = line.starts_with('…') || line.starts_with('.');
            assert_eq!(marked, index > 0, "{lines:?}");
            assert!(line.chars().count() <= 46, "{lines:?}");
        }
        assert!(lines.len() > 1);
        assert!(lines.last().unwrap().ends_with(last), "{lines:?}");
        if let Some(first) = first {
            assert_eq!(lines[0], first);
        }
        let whole = lines.concat().replace('…', "");
        assert_eq!(whole, text);
    }
}

/// The text of each line of the row `add` makes in a panel `width` pixels wide, with where it
/// starts.
fn drawn(width: u32, add: impl Fn(&mut Panel<'_>)) -> Vec<(String, f32)> {
    let theme = Theme::default();
    let size = LogicalSize::new(width, 400);
    let mut panel = Panel::new(&theme, &Halves, size, 0.0, None);
    add(&mut panel);
    let screen = panel.finish(&[]);
    achart_chart::testing::leaves(&screen.commands)
        .into_iter()
        .filter_map(|command| {
            let Command::Text {
                content, origin, ..
            } = command
            else {
                return None;
            };
            Some((content.clone(), origin.x))
        })
        .collect()
}

#[test]
fn the_lines_after_a_names_first_start_further_in() {
    let long = "eu-west-1.orderbook.marketdata.quant-research.example.com:8443";
    let adds: [fn(&mut Panel<'_>, &str); 3] = [
        |panel, text| panel.name_detail(text),
        |panel, text| panel.sub_name(text),
        |panel, text| panel.id(text),
    ];
    for (index, add) in adds.into_iter().enumerate() {
        let lines = drawn(260, |panel| add(panel, long));
        assert!(lines.len() > 1, "{index}: {lines:?}");
        let whole: String = lines.iter().map(|(line, _)| line.as_str()).collect();
        assert_eq!(whole.replace('…', ""), long, "{index}");
        let (_, first) = lines[0];
        for (line, x) in &lines[1..] {
            assert!(line.starts_with('.'), "{index}: {line}");
            assert!((x - first - 12.0).abs() < 1e-4, "{index}: {x} {first}");
        }
        assert_eq!(drawn(800, |panel| add(panel, long)).len(), 1, "{index}");
    }
}
