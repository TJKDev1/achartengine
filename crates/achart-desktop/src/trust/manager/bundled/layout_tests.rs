//! Exact layouts of the plugin manager's bundled rows in fixed states: every rectangle, line and
//! word the screen draws, and every control it can hit, listed in `layouts/<state>.txt`.
//!
//! The theme's lengths and the window are picked so that sums, differences, products and
//! quotients of them differ (no 2 px ring beside a 2 px pad), and the panel sits away from the
//! window's corner, so a wrong operator in the layout moves something in the table.
//!
//! After a deliberate change to the layout, write the tables again with
//! `cargo test -p achart-desktop write_layouts -- --ignored` and read the diff.

use std::fmt::Write as _;

use achart_draw::theme::{Layer, LengthToken, Theme, Token, Value};
use achart_draw::{Color, Command, Paint, Point, Rect};
use achart_host::manifest::Permission;
use achart_view::{ControlId, Shape, Target};

use super::super::super::layout::Screen;
use super::super::super::mark::TrustMark;
use super::super::super::tests::{Halves, bounds};
use super::super::tests::{bundled, later};
use super::super::{BundledRow, BundledState, ConfirmLevel, PluginManager};
use super::{CONFIRM, details_control, row_control};
use crate::LogicalSize;
use achart_draw::input::{Button, Input, Modifiers, PointerAction, PointerEvent, TextEvent};

/// The window: the panel is 640 wide, so it sits 40 px in from each side.
fn window() -> LogicalSize<u32> {
    LogicalSize::new(720, 520)
}

/// A theme whose lengths make `+`, `-`, `*` and `/` of any two give different results.
fn theme() -> Theme {
    let mut layer = Layer::new("layout");
    for (token, value) in [
        (LengthToken::SmallSpace, "6"),
        (LengthToken::MediumSpace, "10"),
        (LengthToken::LargeSpace, "14"),
        (LengthToken::FocusWidth, "3"),
        (LengthToken::SelectedRowMarkWidth, "5"),
        (LengthToken::TextMd, "12"),
    ] {
        let token = Token::Length(token);
        layer.set(token, Value::parse_for(token.kind(), value).unwrap());
    }
    Theme::default().with(layer)
}

fn row(
    id: &str,
    name: &str,
    usage: &str,
    confirm: ConfirmLevel,
    granted: Vec<Permission>,
) -> BundledRow {
    BundledRow {
        name: name.into(),
        usage: usage.into(),
        effects: vec![
            "Bars leave all 4 charts".into(),
            "New charts draw no bars".into(),
        ],
        confirm,
        granted,
        ..bundled(id, &[], id == "app.candles")
    }
}

fn rows() -> Vec<BundledRow> {
    let net = vec![
        Permission::Net(vec!["api.kraken.com".into()]),
        Permission::Storage,
    ];
    let mut line = row(
        "app.line",
        "Line",
        "was not used",
        ConfirmLevel::None,
        Vec::new(),
    );
    line.state = BundledState::Removed;
    vec![
        row(
            "app.candles",
            "Candles",
            "4 charts",
            ConfirmLevel::TypeName,
            Vec::new(),
        ),
        row("app.kraken", "Kraken", "2 charts", ConfirmLevel::Ask, net),
        line,
    ]
}

fn manager() -> PluginManager {
    PluginManager::new(&[]).with_bundled(rows())
}

fn press(manager: &mut PluginManager, id: ControlId) {
    let screen = draw(manager);
    let Some(shape) = screen
        .controls
        .iter()
        .find(|shape| shape.target == Target::Control(id))
    else {
        panic!("no control {id:?}");
    };
    let Shape::Rect(rect) = shape.shape else {
        panic!("control {id:?} isn't a rectangle");
    };
    let event = Input::Pointer(PointerEvent {
        action: PointerAction::Pressed(Button::Primary),
        point: Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0),
        modifiers: Modifiers::default(),
    });
    let _response = manager.input(&event, later(), &theme(), window(), &Halves);
}

fn type_text(manager: &mut PluginManager, text: &str) {
    let _response = manager.text(&TextEvent::Commit(text.into()), &theme(), window(), &Halves);
}

fn draw(manager: &PluginManager) -> Screen {
    manager.draw(&theme(), window(), &Halves)
}

/// The states the tests lay out, each with the file its table is in.
fn states() -> Vec<(&'static str, PluginManager)> {
    let list = manager();

    let mark = TrustMark::new("▲", Color::rgb(0x38, 0x82, 0xf6)).unwrap();
    let marked = manager().with_trust_mark(Some(mark));

    let mut expanded = manager();
    press(&mut expanded, details_control(1));

    let mut ask = manager();
    press(&mut ask, row_control(1));

    let mut typed = manager();
    press(&mut typed, row_control(0));
    type_text(&mut typed, "Cand");

    let mut named = manager();
    press(&mut named, row_control(0));
    type_text(&mut named, "Candles");

    let mut toast = PluginManager::new(&[]).with_bundled(vec![row(
        "app.candles",
        "Candles",
        "4 charts",
        ConfirmLevel::None,
        Vec::new(),
    )]);
    press(&mut toast, row_control(0));
    let mut removed = rows();
    removed.truncate(1);
    removed[0].confirm = ConfirmLevel::None;
    removed[0].state = BundledState::Removed;
    toast.set_bundled(removed);

    let mut rows = rows();
    rows[0].icon = Some(achart_ui::Icon::LINE);
    rows[0].summary = "Draws prices as candlesticks".into();
    let mut icons = PluginManager::new(&[]).with_bundled(rows);
    press(&mut icons, row_control(0));

    vec![
        ("list", list),
        ("marked", marked),
        ("expanded", expanded),
        ("ask", ask),
        ("typed", typed),
        ("named", named),
        ("toast", toast),
        ("icons", icons),
    ]
}

/// `screen` as a table: one line per rectangle, line, word and control, in drawing order, and
/// where its text field is, with positions in pixels to two decimals.
fn table(screen: &Screen) -> String {
    let mut out = String::new();
    write_commands(&mut out, &screen.commands, 0);
    if let Some(field) = screen.field {
        let _written = writeln!(
            out,
            "field {} less {}",
            rect_text(field.rect),
            point_text(field.offset)
        );
    }
    for shape in &screen.controls {
        if let (Target::Control(ControlId(id)), Shape::Rect(rect)) = (shape.target, shape.shape) {
            let _written = writeln!(out, "control {id} {}", rect_text(rect));
        }
    }
    out
}

fn write_commands(out: &mut String, commands: &[Command], depth: usize) {
    let indent = "  ".repeat(depth);
    for command in commands {
        if let Command::Clip {
            offset,
            rect,
            commands,
        } = command
        {
            let _written = writeln!(
                out,
                "{indent}clip {} by {}",
                rect_text(*rect),
                point_text(*offset)
            );
            write_commands(out, commands, depth + 1);
        } else {
            let _written = writeln!(out, "{indent}{}", line_of(command));
        }
    }
}

/// One line of the table for `command`, which isn't a clip.
fn line_of(command: &Command) -> String {
    let rects = |rects: &[Rect]| -> String {
        rects
            .iter()
            .map(|rect| rect_text(*rect))
            .collect::<Vec<_>>()
            .join(" ")
    };
    match command {
        Command::FillRects { color, rects: all } => {
            format!("fill {} {}", paint(*color), rects(all))
        }
        Command::Shadow {
            rect,
            radius,
            color,
            offset,
            blur,
        } => format!(
            "shadow {} {} radius {radius:?} offset {offset:?} blur {blur:?}",
            paint(*color),
            rect_text(*rect)
        ),
        Command::StrokeRects { stroke, rects: all } => {
            format!("outline {} {}", paint(stroke.color), rects(all))
        }
        Command::Segments { stroke, segments } => {
            let segments: Vec<String> = segments
                .iter()
                .map(|[a, b]| format!("{}-{}", point_text(*a), point_text(*b)))
                .collect();
            format!("line {} {}", paint(stroke.color), segments.join(" "))
        }
        Command::Polyline { stroke, points } => {
            let points: Vec<String> = points.iter().map(|point| point_text(*point)).collect();
            format!("polyline {} {}", paint(stroke.color), points.join(" "))
        }
        Command::FillTriangles { color, triangles } => {
            let around = bounds(triangles.iter().flatten().copied());
            format!(
                "triangles {} {} {}",
                paint(*color),
                triangles.len(),
                rect_text(around)
            )
        }
        Command::Text {
            origin,
            content,
            color,
            weight,
            ..
        } => format!(
            "text {content:?} {} {} {weight:?}",
            point_text(*origin),
            paint(*color)
        ),
        Command::Clip { .. } => String::from("clip"),
    }
}

fn paint(paint: Paint) -> String {
    match paint {
        Paint::Token(token) => format!("{token:?}"),
        Paint::Color(_) | Paint::Surface(_) | Paint::Raised(_, _) => format!("{paint:?}"),
    }
}

fn rect_text(rect: Rect) -> String {
    format!(
        "[{:.2} {:.2} {:.2} {:.2}]",
        rect.x, rect.y, rect.width, rect.height
    )
}

fn point_text(point: Point) -> String {
    format!("({:.2} {:.2})", point.x, point.y)
}

/// The expected table of each state, as checked in.
fn expected(state: &str) -> &'static str {
    match state {
        "list" => include_str!("layouts/list.txt"),
        "marked" => include_str!("layouts/marked.txt"),
        "expanded" => include_str!("layouts/expanded.txt"),
        "ask" => include_str!("layouts/ask.txt"),
        "typed" => include_str!("layouts/typed.txt"),
        "named" => include_str!("layouts/named.txt"),
        "toast" => include_str!("layouts/toast.txt"),
        "icons" => include_str!("layouts/icons.txt"),
        _other => "",
    }
}

/// How to write the tables again after a deliberate change to the layout.
const REGENERATE: &str = "cargo test -p achart-desktop write_layouts -- --ignored";

#[test]
fn each_state_draws_exactly_its_checked_in_layout() {
    let failures: Vec<String> = states()
        .into_iter()
        .filter_map(|(state, manager)| first_difference(state, &table(&draw(&manager))))
        .collect();
    assert!(
        failures.is_empty(),
        "{}\nIf the change is deliberate, write the tables again with `{REGENERATE}` and read \
         the diff.",
        failures.join("\n")
    );
}

/// Where `actual` first differs from `state`'s checked-in table, as
/// `layouts/{state}.txt:{line}: expected … / got …`, or `None` if they match.
fn first_difference(state: &str, actual: &str) -> Option<String> {
    let expected = expected(state);
    if actual == expected {
        return None;
    }
    let mut expected_lines = expected.lines();
    let mut actual_lines = actual.lines();
    for line in 1.. {
        match (expected_lines.next(), actual_lines.next()) {
            (Some(want), Some(got)) if want == got => {}
            (want, got) => {
                return Some(format!(
                    "layouts/{state}.txt:{line}: expected {} / got {}",
                    want.unwrap_or("(end of file)"),
                    got.unwrap_or("(end of layout)")
                ));
            }
        }
    }
    None
}

#[test]
fn the_name_matching_enables_remove_only_in_the_named_state() {
    let states = states();
    let has_confirm = |name: &str| {
        states
            .iter()
            .find(|(state, _)| *state == name)
            .is_some_and(|(_, manager)| {
                draw(manager)
                    .controls
                    .iter()
                    .any(|shape| shape.target == Target::Control(CONFIRM))
            })
    };
    assert!(!has_confirm("typed"), "a prefix leaves Remove disabled");
    assert!(has_confirm("named"), "the exact name enables it");
}

/// Writes each state's table to its file, run by hand after a deliberate layout change with
/// [`REGENERATE`]; then read the diff.
#[test]
#[ignore = "writes the expected layouts"]
fn write_layouts() {
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/trust/manager/bundled/layouts");
    for (state, manager) in states() {
        std::fs::write(dir.join(format!("{state}.txt")), table(&draw(&manager))).unwrap();
    }
}
