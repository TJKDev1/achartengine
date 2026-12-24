//! Exact layouts of the plugin manager's bundled rows in fixed states: every rectangle, line and
//! word the screen draws, and every control and row the pointer can be over, listed in
//! `layouts/<state>.txt`.
//!
//! The theme's lengths and the window are picked so that sums, differences, products and
//! quotients of them differ (no 2 px ring beside a 2 px pad), and the panel sits away from the
//! window's corner, so a wrong operator in the layout moves something in the table.
//!
//! After a deliberate change to the layout, write the tables again with
//! `cargo test -p achart-desktop write_layouts -- --ignored` and read the diff.

use std::fmt::Write as _;

use achart_abi::manifest::StaticManifest;
use achart_draw::theme::{Layer, LengthToken, Theme, Token, Value};
use achart_draw::{Color, Command, Paint, Point, Rect};
use achart_host::manifest::Permission;
use achart_host::{LogLevel, Logs};
use achart_view::{ControlId, Shape, Target, ZoneOffsets};

use super::super::super::layout::Screen;
use super::super::super::mark::TrustMark;
use super::super::super::tests::{Halves, bounds};
use super::super::page::ACT;
use super::super::tests::{bundled, dependent, four_rows, later, listed};
use super::super::{BundledRow, BundledState, ConfirmLevel, PluginManager};
use super::{CONFIRM, details_control, row_control};
use crate::LogicalSize;
use crate::install::fixtures::{HOOK, encoded};
use achart_draw::input::{
    Button, Input, Modifiers, PointerAction, PointerEvent, TextEvent, TouchEvent, TouchPhase,
};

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
        (LengthToken::TextXs, "9"),
        (LengthToken::ThinLineWidth, "2"),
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

/// The centre of control `id`.
fn centre_of(manager: &PluginManager, id: ControlId) -> Point {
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
    Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
}

fn pointer(action: PointerAction, point: Point) -> Input {
    Input::Pointer(PointerEvent {
        action,
        point,
        modifiers: Modifiers::default(),
    })
}

fn press(manager: &mut PluginManager, id: ControlId) {
    let event = pointer(
        PointerAction::Pressed(Button::Primary),
        centre_of(manager, id),
    );
    let _response = manager.input(&event, later(), &theme(), window(), &Halves);
}

fn type_text(manager: &mut PluginManager, text: &str) {
    let _response = manager.text(&TextEvent::Commit(text.into()), &theme(), window(), &Halves);
}

fn draw(manager: &PluginManager) -> Screen {
    manager.draw(&theme(), window(), &Halves)
}

/// A manager with the plugin of `rows`' first row just removed.
fn first_removed(mut rows: Vec<BundledRow>) -> PluginManager {
    rows[0].confirm = ConfirmLevel::None;
    let mut manager = PluginManager::new(&[]).with_bundled(rows.clone());
    press(&mut manager, row_control(0));
    rows[0].state = BundledState::Removed;
    manager.set_bundled(rows);
    manager
}

/// `rows` with an icon and a summary for the first.
fn with_icon(mut rows: Vec<BundledRow>) -> Vec<BundledRow> {
    rows[0].icon = Some(achart_ui::Icon::LINE);
    rows[0].summary = "Draws prices as candlesticks".into();
    rows
}

/// The states whose card differs from the usual in more than its rows, each with its window.
fn other_cards() -> Vec<(&'static str, PluginManager, LogicalSize<u32>)> {
    let mark = TrustMark::new("▲", Color::rgb(0x38, 0x82, 0xf6)).unwrap();
    let wide = TrustMark::new("TJK", Color::rgb(0x38, 0x82, 0xf6)).unwrap();
    let installed = four_rows();

    let mut hovered = manager();
    let remove = centre_of(&hovered, row_control(1));
    let _response = hovered.input(
        &pointer(PointerAction::Moved, remove),
        later(),
        &theme(),
        window(),
        &Halves,
    );

    let mut touched = manager();
    let finger = Input::Touch(TouchEvent {
        phase: TouchPhase::Started,
        finger: 1,
        point: Point::new(0.0, 0.0),
    });
    let _response = touched.input(&finger, later(), &theme(), window(), &Halves);

    // A name long enough for two lines, so the badge sits beside the first.
    let long = "example.a-plugin-with-an-id-that-takes-more-than-one-line-of-the-title-of-the-card";
    let mut needed = manager().with_trust_mark(Some(wide));
    needed.confirm_removal(long, &[dependent("example.needs-it")]);

    let many: Vec<BundledRow> = rows().into_iter().cycle().take(18).collect();
    let scrolls = PluginManager::new(&[]).with_bundled(many.clone());

    let mut named = with_icon(rows());
    named[0].name = "Candles drawn by trades".into();
    let narrow = first_removed(named).with_trust_mark(Some(mark));
    let mut narrow_ask = PluginManager::new(&[]).with_bundled(with_icon(rows()));
    press(&mut narrow_ask, row_control(1));
    let mut narrow_typed = PluginManager::new(&[]).with_bundled(with_icon(rows()));
    press(&mut narrow_typed, row_control(0));
    type_text(&mut narrow_typed, "Cand");
    let narrowest = PluginManager::new(&[]).with_bundled(many);

    let slim = LogicalSize::new(290, 620);
    let paged = pages();
    let mut states = vec![
        ("installed", installed, window()),
        ("hovered", hovered, window()),
        ("touched", touched, window()),
        ("needed", needed, window()),
        ("scrolls", scrolls, window()),
        ("narrow", narrow, slim),
        ("narrow-ask", narrow_ask, slim),
        ("narrow-typed", narrow_typed, slim),
        ("narrowest", narrowest, LogicalSize::new(200, 520)),
    ];
    states.extend(paged);
    states
}

/// Pages of a plugin: with a log and its claims, scrolled in a low window, with a question, and in
/// a narrow one.
fn pages() -> Vec<(&'static str, PluginManager, LogicalSize<u32>)> {
    const SAID: StaticManifest = HOOK
        .with_name("Webhook")
        .with_author("Kite Labs")
        .with_summary("Sends alerts to a server of yours, one for each that fires");
    let mark = TrustMark::new("▲", Color::rgb(0x38, 0x82, 0xf6)).unwrap();
    let listed = listed(&encoded!(SAID), None, None);
    let logs = Logs::new();
    logs.set_clock(std::rc::Rc::new(|| achart_core::Timestamp(0)));
    let log = logs.written_by("test.hook");
    for line in 0..12 {
        log.write_plugin_text(LogLevel::Info, &format!("line {line}"));
    }
    log.write(LogLevel::Error, "Stopped: crashed");
    let mut installed = PluginManager::new(&[listed]).with_trust_mark(Some(mark));
    assert!(installed.show_plugin("test.hook"));
    assert!(installed.read_log(&logs, &ZoneOffsets::UTC));
    let mut asking = manager();
    assert!(asking.show_plugin("app.kraken"));
    press(&mut asking, ACT);
    let mut typing = manager();
    assert!(typing.show_plugin("app.candles"));
    press(&mut typing, ACT);
    vec![
        ("page-log", installed.clone(), LogicalSize::new(720, 900)),
        ("page-low", installed.clone(), LogicalSize::new(720, 300)),
        ("page-narrow", installed, LogicalSize::new(290, 900)),
        ("page-ask", asking, window()),
        ("page-typed", typing, window()),
    ]
}

/// The states the tests lay out, each with the file its table is in and its window.
fn states() -> Vec<(&'static str, PluginManager, LogicalSize<u32>)> {
    let list = manager();

    let mark = TrustMark::new("▲", Color::rgb(0x38, 0x82, 0xf6)).unwrap();
    let marked = manager().with_trust_mark(Some(mark));

    let mut page = manager();
    press(&mut page, details_control(1));

    let mut ask = manager();
    press(&mut ask, row_control(1));

    let mut typed = manager();
    press(&mut typed, row_control(0));
    type_text(&mut typed, "Cand");

    let mut named = manager();
    press(&mut named, row_control(0));
    type_text(&mut named, "Candles");

    let toast = first_removed(rows().into_iter().take(1).collect());

    let mut icons = PluginManager::new(&[]).with_bundled(with_icon(rows()));
    press(&mut icons, row_control(0));

    let usual = [
        ("list", list),
        ("marked", marked),
        ("page", page),
        ("ask", ask),
        ("typed", typed),
        ("named", named),
        ("toast", toast),
        ("icons", icons),
    ];
    let mut states: Vec<_> = usual
        .into_iter()
        .map(|(state, manager)| (state, manager, window()))
        .collect();
    states.extend(other_cards());
    states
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
    for &(ControlId(id), rect) in &screen.items {
        let _written = writeln!(out, "item {id} {}", rect_text(rect));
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
        Command::FillTriangles { color, triangles } => fan_text(*color, triangles),
        Command::Text {
            origin,
            content,
            size,
            color,
            font,
            weight,
        } => format!(
            "text {content:?} {} {} {size:?} {:?} {weight:?}",
            point_text(*origin),
            paint(*color),
            font.token()
        ),
        Command::Clip { .. } => String::from("clip"),
    }
}

/// A fan of triangles as its size, the rectangle around it and the centre each triangle starts at.
fn fan_text(color: Paint, triangles: &[[Point; 3]]) -> String {
    let around = bounds(triangles.iter().flatten().copied());
    let centre = triangles
        .first()
        .map_or_else(String::new, |[first, ..]| point_text(*first));
    format!(
        "triangles {} {} {} from {centre}",
        paint(color),
        triangles.len(),
        rect_text(around)
    )
}

fn paint(paint: Paint) -> String {
    match paint {
        // Everything is on the panel's step, so only another step is worth a line in the tables.
        Paint::Raised(token, Theme::RAISED_STEP) => format!("{token:?}"),
        Paint::Token(_) | Paint::Color(_) | Paint::Surface(_) | Paint::Raised(_, _) => {
            format!("{paint:?}")
        }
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
        "ask" => include_str!("layouts/ask.txt"),
        "typed" => include_str!("layouts/typed.txt"),
        "named" => include_str!("layouts/named.txt"),
        "toast" => include_str!("layouts/toast.txt"),
        "icons" => include_str!("layouts/icons.txt"),
        "installed" => include_str!("layouts/installed.txt"),
        "hovered" => include_str!("layouts/hovered.txt"),
        "needed" => include_str!("layouts/needed.txt"),
        "touched" => include_str!("layouts/touched.txt"),
        "scrolls" => include_str!("layouts/scrolls.txt"),
        "narrow" => include_str!("layouts/narrow.txt"),
        "narrow-ask" => include_str!("layouts/narrow-ask.txt"),
        "narrow-typed" => include_str!("layouts/narrow-typed.txt"),
        "narrowest" => include_str!("layouts/narrowest.txt"),
        "page" => include_str!("layouts/page.txt"),
        "page-log" => include_str!("layouts/page-log.txt"),
        "page-low" => include_str!("layouts/page-low.txt"),
        "page-narrow" => include_str!("layouts/page-narrow.txt"),
        "page-ask" => include_str!("layouts/page-ask.txt"),
        "page-typed" => include_str!("layouts/page-typed.txt"),
        _other => "",
    }
}

/// How to write the tables again after a deliberate change to the layout.
const REGENERATE: &str = "cargo test -p achart-desktop write_layouts -- --ignored";

#[test]
fn each_state_draws_exactly_its_checked_in_layout() {
    let failures: Vec<String> = states()
        .into_iter()
        .filter_map(|(state, manager, size)| {
            first_difference(state, &table(&manager.draw(&theme(), size, &Halves)))
        })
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
            .find(|(state, ..)| *state == name)
            .is_some_and(|(_, manager, _)| {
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
    for (state, manager, size) in states() {
        std::fs::write(
            dir.join(format!("{state}.txt")),
            table(&manager.draw(&theme(), size, &Halves)),
        )
        .unwrap();
    }
}
