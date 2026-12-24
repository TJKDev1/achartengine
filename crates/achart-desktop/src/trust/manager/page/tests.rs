//! Tests of a plugin's page: the way there and back, what is the plugin's own claim, its log and
//! the buttons (#921).

use std::rc::Rc;

use achart_abi::manifest::{StaticManifest, StaticPermission};
use achart_core::Timestamp;
use achart_draw::input::{
    Button, Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, PointerAction, PointerEvent,
    WheelDelta, WheelEvent,
};
use achart_draw::text::{Measure, Metrics, Run};
use achart_draw::theme::{ColorToken, Layer, LengthToken, Theme, Token, Value};
use achart_draw::{Command, Length, Paint, Point, Rect};
use achart_host::manifest::Permission;
use achart_host::{LogLevel, Logs, MAX_PLUGIN_LOG_LINES, PluginError, StopRecord};

use achart_view::{ControlId, Shape, Target, ZoneOffsets};

use super::super::super::layout::Screen;
use super::super::super::layout::tests::{center_of, measure, on_panel, outside_the_column, texts};
use super::super::bundled::{CANCEL, CONFIRM, details_control};
use super::super::tests::{bundled, dependent, later, listed};
use super::super::{
    BundledRow, BundledState, CLOSE, ConfirmLevel, KEEP, ManagerRequest, ManagerResponse,
    ManagerStage, PluginManager, row_ids,
};
use super::{ACT, BACK, COPY, REVIEW};
use crate::install::fixtures::{FEED_1, FEED_2, PLAIN, encoded};
use crate::install::{InstallError, Listed};
use crate::{LogicalSize, PrimaryModifier};

/// A plugin that says who made it and what it does.
const CLAIMS: StaticManifest = StaticManifest {
    id: "kite.funding",
    permissions: &[
        StaticPermission::Net(&["fapi.example.com", "api.example.com"]),
        StaticPermission::Storage,
    ],
    ..PLAIN
}
.with_name("Funding rates")
.with_author("Kite Labs")
.with_summary("Funding rates from three exchanges");

const TALL: LogicalSize<u32> = LogicalSize {
    width: 800,
    height: 900,
};
/// A window too low for a whole page.
const LOW: LogicalSize<u32> = LogicalSize {
    width: 800,
    height: 260,
};

fn draw_in(manager: &PluginManager, size: LogicalSize<u32>) -> Screen {
    manager.draw(&Theme::default(), size, measure())
}

fn shown(manager: &PluginManager) -> Vec<String> {
    let screen = draw_in(manager, TALL);
    texts(&screen).into_iter().map(str::to_owned).collect()
}

fn shows(manager: &PluginManager, text: &str) -> bool {
    shown(manager).iter().any(|shown| shown == text)
}

fn send(manager: &mut PluginManager, input: &Input, size: LogicalSize<u32>) -> ManagerResponse {
    manager.input(input, later(), &Theme::default(), size, measure())
}

fn pointer(action: PointerAction, point: Point) -> Input {
    Input::Pointer(PointerEvent {
        action,
        point,
        modifiers: Modifiers::NONE,
    })
}

fn click(manager: &mut PluginManager, id: ControlId) -> ManagerResponse {
    let point = center_of(&draw_in(manager, TALL), id);
    send(
        manager,
        &pointer(PointerAction::Pressed(Button::Primary), point),
        TALL,
    )
}

fn key(manager: &mut PluginManager, key: Key, modifiers: Modifiers) -> ManagerResponse {
    let event = Input::Key(KeyEvent {
        unmodified: key.clone(),
        key,
        state: KeyState::Pressed,
        modifiers,
    });
    send(manager, &event, TALL)
}

fn wheel(
    manager: &mut PluginManager,
    point: Point,
    lines: f32,
    size: LogicalSize<u32>,
) -> ManagerResponse {
    let event = Input::Wheel(WheelEvent {
        point,
        delta: WheelDelta::Lines { x: 0.0, y: lines },
        modifiers: Modifiers::NONE,
    });
    send(manager, &event, size)
}

/// Scrolls the page to its end in a low window, and returns how many notches of the wheel that took.
fn scroll_to_the_end(manager: &mut PluginManager) -> usize {
    let outside_the_log = Point::new(400.0, 1.0);
    let notches = (0..100)
        .take_while(|_| wheel(manager, outside_the_log, -1.0, LOW).redraw)
        .count();
    assert!(notches < 100, "it ends");
    notches
}

fn approved(manifest: &[u8]) -> Listed {
    let permissions = crate::install::fixtures::plugin(manifest)
        .manifest()
        .permissions
        .clone();
    listed(manifest, Some(permissions), None)
}

/// A manager that lists `CLAIMS` and `PLAIN`, with the page of the first open.
fn funding() -> PluginManager {
    let mut manager =
        PluginManager::new(&[approved(&encoded!(CLAIMS)), approved(&encoded!(PLAIN))]);
    assert!(manager.show_plugin("kite.funding"));
    manager
}

/// A log whose clock counts a second for each line from 14:00:00 UTC, with `lines` lines of
/// `plugin`'s.
fn log_of(plugin: &str, lines: usize) -> Logs {
    let logs = Logs::new();
    let second = Rc::new(std::cell::Cell::new(14 * 3600));
    logs.set_clock(Rc::new(move || {
        second.set(second.get() + 1);
        Timestamp((second.get() - 1) * 1_000_000_000)
    }));
    let written = logs.written_by(plugin);
    for line in 0..lines {
        written.write_plugin_text(LogLevel::Info, &format!("line {line}"));
    }
    logs
}

fn asked(request: ManagerRequest) -> ManagerResponse {
    ManagerResponse {
        redraw: true,
        request: Some(request),
    }
}

const REDRAWN: ManagerResponse = ManagerResponse {
    redraw: true,
    request: None,
};

#[test]
fn a_click_on_a_name_opens_its_page_and_back_returns_to_the_list_where_it_was() {
    let many: Vec<Listed> = (0..30).map(|_| approved(&encoded!(PLAIN))).collect();
    let mut manager = PluginManager::new(&many).with_bundled(vec![bundled(
        "app.kraken",
        &[Permission::Storage],
        false,
    )]);
    assert_eq!(manager.shown_plugin(), None);
    let middle = Point::new(400.0, 400.0);
    assert!(wheel(&mut manager, middle, -3.0, TALL).redraw);
    let list = draw_in(&manager, TALL);
    let (open, _) = row_ids(12);

    assert_eq!(click(&mut manager, open), REDRAWN);
    assert_eq!(manager.shown_plugin(), Some("test.plain"));
    assert_eq!(manager.stage(), &ManagerStage::List);
    let page = shown(&manager);
    assert_eq!(page[..3], ["Plugins", "test.plain", "Remove"]);
    assert!(!page.contains(&"Install…".to_owned()), "{page:?}");

    assert_eq!(click(&mut manager, BACK), REDRAWN);
    assert_eq!(manager.shown_plugin(), None);
    let back = draw_in(&manager, TALL);
    assert_eq!(back.controls, list.controls, "scrolled as before");

    assert!(wheel(&mut manager, middle, 9.0, TALL).redraw);
    assert_eq!(click(&mut manager, details_control(0)), REDRAWN);
    assert_eq!(manager.shown_plugin(), Some("app.kraken"));
    assert_eq!(
        click(&mut manager, CLOSE).request,
        Some(ManagerRequest::Close)
    );
}

#[test]
fn escape_and_the_left_arrow_go_back_and_a_question_closes_first() {
    for named in [NamedKey::Escape, NamedKey::ArrowLeft] {
        let mut manager = funding();
        assert_eq!(
            key(&mut manager, Key::Named(named), Modifiers::NONE),
            REDRAWN
        );
        assert_eq!(manager.shown_plugin(), None, "{named:?}");
    }
    let mut manager = funding();
    let other = key(
        &mut manager,
        Key::Named(NamedKey::ArrowRight),
        Modifiers::NONE,
    );
    assert_eq!(other, ManagerResponse::default());
    let lifted = Input::Key(KeyEvent {
        key: Key::Named(NamedKey::Escape),
        unmodified: Key::Named(NamedKey::Escape),
        state: KeyState::Released,
        modifiers: Modifiers::NONE,
    });
    assert_eq!(
        send(&mut manager, &lifted, TALL),
        ManagerResponse::default()
    );
    assert_eq!(manager.shown_plugin(), Some("kite.funding"));

    let mut manager = PluginManager::new(&[]).with_bundled(vec![asks("app.kraken")]);
    assert!(manager.show_plugin("app.kraken"));
    assert_eq!(click(&mut manager, ACT), REDRAWN);
    assert!(shows(&manager, "Remove kraken?"));
    let escape = Key::Named(NamedKey::Escape);
    assert_eq!(key(&mut manager, escape.clone(), Modifiers::NONE), REDRAWN);
    assert!(!shows(&manager, "Remove kraken?"));
    assert_eq!(manager.shown_plugin(), Some("app.kraken"));
    assert_eq!(key(&mut manager, escape, Modifiers::NONE), REDRAWN);
    assert_eq!(manager.shown_plugin(), None);
}

#[test]
fn what_an_installed_plugin_says_of_itself_is_marked_as_its_own() {
    let manager = funding();
    let page = shown(&manager);
    let says = page.iter().position(|text| text == "Plugin says").unwrap();
    assert_eq!(
        page[says..says + 3],
        [
            "Plugin says",
            "Funding rates from three exchanges",
            "By Kite Labs"
        ]
    );
    assert_eq!(page[1], "Funding rates");
    assert!(page.contains(&"Installed · 1.0.0".to_owned()), "{page:?}");
    assert!(page.contains(&"kite.funding".to_owned()), "{page:?}");

    let mut only_author = PluginManager::new(&[approved(&encoded!(PLAIN.with_author("Kite")))]);
    assert!(only_author.show_plugin("test.plain"));
    assert!(shows(&only_author, "Plugin says"));
    assert!(shows(&only_author, "By Kite"));
    let mut only_summary = PluginManager::new(&[approved(&encoded!(PLAIN.with_summary("Adds")))]);
    assert!(only_summary.show_plugin("test.plain"));
    assert!(shows(&only_summary, "Plugin says"));
    assert!(shows(&only_summary, "No author given"));
    let mut neither = PluginManager::new(&[approved(&encoded!(PLAIN))]);
    assert!(neither.show_plugin("test.plain"));
    assert!(!shows(&neither, "Plugin says"));
    for text in ["No author given", "No permissions", "test.plain"] {
        assert!(shows(&neither, text), "{text}");
    }
    assert!(!shows(&neither, "Log"), "nobody has given it one");
}

#[test]
fn a_plugins_words_never_show_without_their_label() {
    let mut manager = funding();
    let middle = Point::new(400.0, 130.0);
    let claims = ["Funding rates from three exchanges", "By Kite Labs"];
    let (mut whole, mut gone) = (false, false);
    for _ in 0..60 {
        let screen = draw_in(&manager, LOW);
        let drawn = texts(&screen);
        let label = drawn.contains(&"Plugin says");
        for claim in claims {
            assert_eq!(drawn.contains(&claim), label, "{drawn:?}");
        }
        whole |= label;
        gone |= !label;
        let event = Input::Wheel(WheelEvent {
            point: middle,
            delta: WheelDelta::Pixels { x: 0.0, y: -5.0 },
            modifiers: Modifiers::NONE,
        });
        let _response = send(&mut manager, &event, LOW);
    }
    assert!(whole && gone, "it scrolled past them");
}

#[test]
fn a_plugins_words_have_their_bar_in_a_theme_without_marks_on_selected_rows() {
    let mut layer = Layer::new("no marks");
    let mark = Token::Length(LengthToken::SelectedRowMarkWidth);
    layer.set(mark, Value::parse_for(mark.kind(), "0").unwrap());
    for theme in [Theme::default(), Theme::default().with(layer)] {
        let page = funding().draw(&theme, TALL, measure());
        for text in ["Plugin says", "Funding rates from three exchanges"] {
            assert!(is_beside_on(&page, ColorToken::Border, text), "{text}");
        }
    }
}

#[test]
fn the_bar_beside_a_plugins_words_is_wider_than_a_themes_thick_lines() {
    let mut layer = Layer::new("thick lines");
    for (length, value) in [
        (LengthToken::ThinLineWidth, "3"),
        (LengthToken::SelectedRowMarkWidth, "0"),
    ] {
        let token = Token::Length(length);
        layer.set(token, Value::parse_for(token.kind(), value).unwrap());
    }
    let page = funding().draw(&Theme::default().with(layer), TALL, measure());
    let bar = bar_beside(&page, ColorToken::Border, "Plugin says").unwrap();
    assert!(bar.width > 3.0, "{bar:?}");
}

#[test]
fn a_bundled_plugin_is_built_in_and_says_nothing_of_itself() {
    let row = BundledRow {
        version: "1.0.0".into(),
        ..bundled("app.kraken", &[Permission::Storage], false)
    };
    let mut manager = PluginManager::new(&[]).with_bundled(vec![row]);
    assert!(manager.show_plugin("app.kraken"));
    let page = shown(&manager);
    assert!(page.contains(&"Built in · 1.0.0".to_owned()), "{page:?}");
    for text in ["Plugin says", "No author given", "Review…"] {
        assert!(!page.contains(&text.to_owned()), "{text}: {page:?}");
    }
    assert!(page.contains(&"Keep its own data on this computer".to_owned()));
}

/// Whether `text` of the page is beside a bar in `color`.
fn is_beside(manager: &PluginManager, color: ColorToken, text: &str) -> bool {
    is_beside_on(&draw_in(manager, TALL), color, text)
}

fn is_beside_on(screen: &Screen, color: ColorToken, text: &str) -> bool {
    bar_beside(screen, color, text).is_some()
}

/// The bar in `color` beside `text` on `screen`.
fn bar_beside(screen: &Screen, color: ColorToken, text: &str) -> Option<Rect> {
    let commands = achart_chart::testing::leaves(&screen.commands);
    let mut baseline = None;
    texts_at(&screen.commands, 0.0, &mut |content, y| {
        if content == text {
            baseline = baseline.or(Some(y));
        }
    });
    let baseline = baseline.expect("the page shows the text");
    commands.iter().find_map(|command| {
        let Command::FillRects { color: fill, rects } = command else {
            return None;
        };
        let beside =
            |bar: &&Rect| bar.width > 1.0 && bar.y < baseline && baseline < bar.y + bar.height;
        let bar = rects.iter().find(beside)?;
        (*fill == on_panel(color)).then_some(*bar)
    })
}

#[test]
fn the_page_lists_what_a_plugin_may_do_and_what_it_asks_for() {
    let mut manager = funding();
    for text in [
        "Connect to these servers, and no others",
        "fapi.example.com",
        "api.example.com",
        "Keep its own data on this computer",
    ] {
        assert!(shows(&manager, text), "{text}: {:?}", shown(&manager));
    }
    assert_eq!(
        click(&mut manager, REVIEW),
        asked(ManagerRequest::Review("kite.funding".into()))
    );

    let upgraded = listed(
        &encoded!(FEED_2),
        Some(vec![Permission::Storage]),
        Some(&encoded!(FEED_1)),
    );
    let mut manager = PluginManager::new(&[upgraded]);
    assert!(manager.show_plugin("test.feed"));
    let page = shown(&manager);
    let at = |text: &str| page.iter().position(|shown| shown == text);
    let asks = at("Asks for more").unwrap();
    let orders = at("Send live orders that trade with real money").unwrap();
    let may = at("Keep its own data on this computer").unwrap();
    assert!(asks < orders && orders < may, "{page:?}");
    let beside = |text: &str| is_beside(&manager, ColorToken::Warning, text);
    assert!(beside("Asks for more"));
    assert!(beside("Send live orders that trade with real money"));
    assert!(
        !beside("Keep its own data on this computer"),
        "what it may do is not beside the bar"
    );

    let mut manager = PluginManager::new(&[listed(&encoded!(FEED_1), None, None)]);
    assert!(manager.show_plugin("test.feed"));
    assert!(shows(&manager, "Not reviewed. It asks to:"));
    assert!(!shows(&manager, "No permissions"));

    let mut manager = PluginManager::new(&[approved(&encoded!(PLAIN))]);
    assert!(manager.show_plugin("test.plain"));
    assert!(!shows(&manager, "Review…"), "nothing to review");
}

#[test]
fn a_plugin_that_doesnt_read_has_a_page_that_says_why() {
    let broken = Listed {
        id: "test.broken".into(),
        plugin: Err(InstallError::NotInstalled("test.broken".into())),
    };
    let mut manager = PluginManager::new(&[broken]);
    assert!(manager.show_plugin("test.broken"));
    let page = shown(&manager);
    assert!(
        page.iter().any(|text| text.starts_with("Doesn't load: ")),
        "{page:?}"
    );
    assert!(!shows(&manager, "No permissions"));
    assert_eq!(
        click(&mut manager, ACT),
        asked(ManagerRequest::Remove("test.broken".into()))
    );
}

#[test]
fn the_page_shows_the_log_with_the_apps_lines_apart() {
    let mut manager = funding();
    let logs = log_of("kite.funding", 1);
    let written = logs.written_by("kite.funding");
    written.write_plugin_text(LogLevel::Warn, "Stopped: ran too long");
    written.write_plugin_text(LogLevel::Error, "no answer");
    written.write(LogLevel::Error, "Stopped: ran too long");
    logs.written_by("test.plain")
        .write_plugin_text(LogLevel::Info, "another plugin's");
    let one_hour_east = ZoneOffsets::fixed(3600).unwrap();
    assert!(manager.read_log(&logs, &one_hour_east));
    assert!(
        !manager.read_log(&logs, &one_hour_east),
        "nothing new since"
    );

    let page = shown(&manager);
    let first = page.iter().position(|text| text == "15:00:00").unwrap();
    let rows: Vec<&[String]> = page[first..].chunks(3).take(4).collect();
    assert_eq!(
        rows,
        [
            ["15:00:00", "Info", "line 0"],
            ["15:00:01", "Warn", "Stopped: ran too long"],
            ["15:00:02", "Error", "no answer"],
            ["15:00:03", "App", "Stopped: ran too long"],
        ]
    );
    assert!(!page.contains(&"another plugin's".to_owned()));
    let fills = |screen: &Screen| {
        let commands = achart_chart::testing::leaves(&screen.commands);
        let track = commands.iter().filter(|command| {
            matches!(command, Command::FillRects { color, .. } if *color == on_panel(ColorToken::Track))
        });
        track.count()
    };
    assert_eq!(fills(&draw_in(&manager, TALL)), 1, "only the app's line");

    assert!(
        manager.read_log(&logs, &ZoneOffsets::UTC),
        "in another zone"
    );
    assert!(shows(&manager, "14:00:00"));
    assert!(manager.read_log(&Logs::new(), &ZoneOffsets::UTC));
    assert!(shows(&manager, "Nothing logged"));
    assert_eq!(click(&mut manager, BACK), REDRAWN);
    assert!(!manager.read_log(&logs, &ZoneOffsets::UTC), "no page");
}

/// The colour of `text` where the log of `manager`'s page has it.
fn ink_of(manager: &PluginManager, text: &str) -> Paint {
    let screen = draw_in(manager, TALL);
    achart_chart::testing::leaves(&screen.commands)
        .into_iter()
        .find_map(|command| {
            let Command::Text { content, color, .. } = command else {
                return None;
            };
            (content == text).then_some(*color)
        })
        .unwrap_or_else(|| panic!("{text} is on the page"))
}

#[test]
fn a_log_lines_word_has_the_colour_of_its_level() {
    let mut manager = funding();
    let logs = log_of("kite.funding", 0);
    let written = logs.written_by("kite.funding");
    for level in [LogLevel::Error, LogLevel::Warn, LogLevel::Info] {
        written.write_plugin_text(level, "words");
    }
    written.write(LogLevel::Error, "Stopped");
    assert!(manager.read_log(&logs, &ZoneOffsets::UTC));
    for (word, ink) in [
        ("Error", ColorToken::DownText),
        ("Warn", ColorToken::Warning),
        ("Info", ColorToken::TextMuted),
        ("App", ColorToken::Text),
        ("words", ColorToken::Text),
    ] {
        assert_eq!(ink_of(&manager, word), on_panel(ink), "{word}");
    }
}

/// How a call into a plugin fails, and why the manager says that the plugin stopped.
const STOPS: [(PluginError, &str); 3] = [
    (PluginError::DeadlineExceeded, "Ran too long"),
    (PluginError::OutOfMemory, "Ran out of memory"),
    (PluginError::Trap(String::new()), "Crashed"),
];

/// A log in which the host stopped an instance of `plugin` with `error`, which stays stopped
/// while its record lives.
fn stopped_log(plugin: &str, error: &PluginError) -> (Logs, StopRecord) {
    let logs = Logs::new();
    let record = logs.written_by(plugin).stop_record();
    record.note_error(error);
    (logs, record)
}

#[test]
fn a_stop_says_why_above_the_rest() {
    for (error, words) in STOPS {
        let mut manager = funding();
        let (logs, _record) = stopped_log("kite.funding", &error);
        assert!(manager.read_log(&logs, &ZoneOffsets::UTC));
        let page = shown(&manager);
        let at = |text: &str| page.iter().position(|shown| shown == text).unwrap();
        assert_eq!(page[at("Stopped") + 1], format!("· {words}"));
        assert!(at("Stopped") < at("Plugin says"), "{page:?}");
        assert!(is_beside(&manager, ColorToken::Danger, "Stopped"));
        assert!(!is_beside(&manager, ColorToken::Danger, "Plugin says"));
    }
}

/// The first and last of the log's lines that `screen` shows any of, by number.
fn log_lines(screen: &Screen) -> Option<(usize, usize)> {
    let (rect, inside) = screen.commands.iter().find_map(|command| {
        let Command::Clip { rect, commands, .. } = command else {
            return None;
        };
        let drawn = achart_chart::testing::leaves(commands);
        let lines: Vec<(f32, usize)> = drawn.into_iter().filter_map(numbered).collect();
        (!lines.is_empty()).then_some((*rect, lines))
    })?;
    let shown = || {
        let in_view = |&&(y, _): &&(f32, usize)| y > rect.y && y < rect.y + rect.height;
        inside.iter().filter(in_view).map(|&(_, line)| line)
    };
    Some((shown().min()?, shown().max()?))
}

/// The numbers of the log's lines in view, each with where it is.
fn lines_in_view(screen: &Screen) -> Option<Vec<(f32, usize)>> {
    let place = screen.log?.rect;
    let mut lines = Vec::new();
    texts_at(&screen.commands, 0.0, &mut |content, y| {
        let number = content.strip_prefix("line ");
        if let Some(number) = number.and_then(|number| number.parse().ok())
            && (place.y..place.y + place.height).contains(&y)
        {
            lines.push((y, number));
        }
    });
    Some(lines)
}

/// Calls `each` with every text in `commands` and its baseline, `dy` pixels down.
fn texts_at(commands: &[Command], dy: f32, each: &mut impl FnMut(&str, f32)) {
    for command in commands {
        if let Command::Text {
            content, origin, ..
        } = command
        {
            each(content, origin.y + dy);
        } else if let Command::Clip {
            offset, commands, ..
        } = command
        {
            texts_at(commands, dy + offset.y, each);
        }
    }
}

/// The number in a log's line and its baseline, in the pixels of the list it is in.
fn numbered(command: &Command) -> Option<(f32, usize)> {
    let Command::Text {
        content, origin, ..
    } = command
    else {
        return None;
    };
    Some((origin.y, content.strip_prefix("line ")?.parse().ok()?))
}

#[test]
fn the_log_starts_at_its_newest_line_and_scrolls_on_its_own() {
    let mut manager = funding();
    assert!(manager.read_log(&log_of("kite.funding", 40), &ZoneOffsets::UTC));
    let screen = draw_in(&manager, TALL);
    let (first, last) = log_lines(&screen).unwrap();
    assert_eq!(last, 39);
    assert!((31..36).contains(&first), "{first}");
    let place = screen.log.unwrap();
    let inside = Point::new(place.rect.x + 9.0, place.rect.y + 9.0);
    let in_view = lines_in_view(&screen).unwrap();
    assert!(
        in_view.len() > 5,
        "the box is around its lines: {in_view:?}"
    );

    assert!(
        !wheel(&mut manager, inside, -1.0, TALL).redraw,
        "at its end"
    );
    assert!(wheel(&mut manager, inside, 1.0, TALL).redraw);
    let (_, last) = log_lines(&draw_in(&manager, TALL)).unwrap();
    assert!((35..39).contains(&last), "{last}");
    assert!(wheel(&mut manager, inside, 1000.0, TALL).redraw);
    let (first, _) = log_lines(&draw_in(&manager, TALL)).unwrap();
    assert_eq!(first, 0);
    assert!(
        !wheel(&mut manager, inside, 1.0, TALL).redraw,
        "at its start, and the page fits"
    );
    assert!(
        wheel(&mut manager, inside, -1.0, TALL).redraw,
        "it kept no scroll past its start"
    );
    let above = Point::new(inside.x, place.rect.y - 30.0);
    assert!(
        !wheel(&mut manager, above, 1.0, TALL).redraw,
        "outside the box"
    );
}

#[test]
fn a_log_that_was_scrolled_up_keeps_its_place_while_more_is_logged() {
    let mut manager = funding();
    let logs = log_of("kite.funding", 40);
    let written = logs.written_by("kite.funding");
    assert!(manager.read_log(&logs, &ZoneOffsets::UTC));
    let place = draw_in(&manager, TALL).log.unwrap();
    let inside = Point::new(place.rect.x + 9.0, place.rect.y + 9.0);
    let view = |manager: &PluginManager| lines_in_view(&draw_in(manager, TALL)).unwrap();
    let log_more = |manager: &mut PluginManager, lines: std::ops::Range<usize>| {
        for line in lines {
            written.write_plugin_text(LogLevel::Info, &format!("line {line}"));
        }
        assert!(manager.read_log(&logs, &ZoneOffsets::UTC));
    };

    log_more(&mut manager, 40..45);
    assert_eq!(
        log_lines(&draw_in(&manager, TALL)).unwrap().1,
        44,
        "it follows"
    );
    assert!(wheel(&mut manager, inside, 3.0, TALL).redraw);
    let before = view(&manager);
    log_more(&mut manager, 45..60);
    assert_eq!(view(&manager), before, "each line where it was");
    // The log drops its oldest lines, those in view among them.
    log_more(&mut manager, 60..1_500);
    let (first, _) = log_lines(&draw_in(&manager, TALL)).unwrap();
    assert_eq!(first, 1_500 - MAX_PLUGIN_LOG_LINES, "the oldest there is");

    assert!(wheel(&mut manager, inside, -1e6, TALL).redraw);
    log_more(&mut manager, 1_500..1_501);
    assert_eq!(
        log_lines(&draw_in(&manager, TALL)).unwrap().1,
        1_500,
        "at the end it follows again"
    );
}

#[test]
fn a_log_scrolled_by_less_than_a_line_moves_that_far_and_stays() {
    let mut manager = funding();
    let logs = log_of("kite.funding", 40);
    assert!(manager.read_log(&logs, &ZoneOffsets::UTC));
    let place = draw_in(&manager, TALL).log.unwrap();
    let inside = Point::new(place.rect.x + 9.0, place.rect.y + 9.0);
    let view = |manager: &PluginManager| lines_in_view(&draw_in(manager, TALL)).unwrap();
    let before = view(&manager);
    let line = before[1].0 - before[0].0;

    assert!(wheel(&mut manager, inside, 0.1, TALL).redraw);
    let after = view(&manager);
    let (first, _) = before[0];
    let (moved, _) = after.iter().find(|(_, line)| *line == before[0].1).unwrap();
    let by = moved - first;
    assert!(by > 0.5 && by < line, "{by} of a line's {line}");
    for (y, number) in &after {
        if let Some((old, _)) = before.iter().find(|(_, line)| line == number) {
            assert!((y - old - by).abs() < 0.01, "line {number} moved as far");
        }
    }

    logs.written_by("kite.funding")
        .write_plugin_text(LogLevel::Info, "line 40");
    assert!(manager.read_log(&logs, &ZoneOffsets::UTC));
    assert_eq!(view(&manager), after, "it doesn't follow");
}

#[test]
fn a_log_whose_line_was_dropped_goes_on_at_the_next_one_it_has() {
    let mut manager = funding();
    let logs = log_of("kite.funding", 0);
    let written = logs.written_by("kite.funding");
    // The app's own lines from long ago, which the log keeps while it drops the plugin's.
    for _ in 0..12 {
        written.write(LogLevel::Info, "Started");
    }
    for line in 0..40 {
        written.write_plugin_text(LogLevel::Info, &format!("line {line}"));
    }
    assert!(manager.read_log(&logs, &ZoneOffsets::UTC));
    let place = draw_in(&manager, TALL).log.unwrap();
    let inside = Point::new(place.rect.x + 9.0, place.rect.y + 9.0);
    assert!(wheel(&mut manager, inside, 3.0, TALL).redraw);
    for line in 40..1_500 {
        written.write_plugin_text(LogLevel::Info, &format!("line {line}"));
    }
    assert!(manager.read_log(&logs, &ZoneOffsets::UTC));
    assert!(shows(&manager, "Started"), "the log still has them");
    let (_, last) = log_lines(&draw_in(&manager, TALL)).expect("one of the plugin's is in view");
    assert_eq!(last, 1_500 - MAX_PLUGIN_LOG_LINES, "the oldest there is");
}

/// Counts the characters it measures.
struct Counting(std::cell::Cell<usize>);

impl Measure for Counting {
    fn measure(&self, run: &Run<'_>) -> Metrics {
        self.0.set(self.0.get() + run.content.len());
        measure().measure(run)
    }
}

#[test]
fn a_long_log_and_its_long_lines_cost_a_draw_no_more_than_a_short_one() {
    let measured = |lines: usize, long: &str| {
        let mut manager = funding();
        let logs = log_of("kite.funding", 12);
        let written = logs.written_by("kite.funding");
        for _ in 0..lines {
            written.write_plugin_text(LogLevel::Info, long);
        }
        assert!(manager.read_log(&logs, &ZoneOffsets::UTC));
        let measure = Counting(std::cell::Cell::new(0));
        let screen = manager.draw(&Theme::default(), TALL, &measure);
        assert!(screen.log.is_some());
        measure.0.get()
    };
    let short = measured(0, "");
    assert!(measured(400, "line") <= short + 200, "{short}");
    let long = "word ".repeat(5_000);
    assert!(measured(2, &long) <= short + 2_000, "{short}");

    let mut manager = funding();
    let logs = log_of("kite.funding", 0);
    let written = logs.written_by("kite.funding");
    written.write_plugin_text(LogLevel::Info, &long);
    assert!(manager.read_log(&logs, &ZoneOffsets::UTC));
    assert!(shown(&manager).iter().any(|text| text.ends_with('…')));
    let Some(ManagerRequest::Copy(text)) = click(&mut manager, COPY).request else {
        panic!("a copy");
    };
    assert!(text.contains(long.trim()), "Copy has all of it");
}

#[test]
fn a_wheel_the_log_has_no_use_for_scrolls_the_page() {
    let mut manager = funding();
    assert!(manager.read_log(&log_of("kite.funding", 40), &ZoneOffsets::UTC));
    let scrolled = scroll_to_the_end(&mut manager);
    assert!(scrolled > 2, "{scrolled}");
    let place = draw_in(&manager, LOW).log.unwrap();
    let inside = Point::new(place.rect.x + 9.0, place.rect.y + 9.0);
    assert!(wheel(&mut manager, inside, 1000.0, LOW).redraw, "the log");
    assert_eq!(draw_in(&manager, LOW).log.unwrap().rect, place.rect);
    assert!(wheel(&mut manager, inside, 1.0, LOW).redraw, "the page");
    let moved = draw_in(&manager, LOW).log;
    assert!(moved.is_none_or(|log| log.rect.y > place.rect.y));
}

#[test]
fn the_button_and_the_copy_chord_copy_the_whole_log() {
    let primary = match PrimaryModifier::of_this_platform() {
        PrimaryModifier::Control => Modifiers::CONTROL,
        PrimaryModifier::Meta => Modifiers::META,
    };
    let chord = |manager: &mut PluginManager, modifiers| {
        key(manager, Key::Character("c".into()), modifiers)
    };
    let mut manager = funding();
    assert!(!shows(&manager, "Copy"));
    assert_eq!(chord(&mut manager, primary), ManagerResponse::default());

    let logs = log_of("kite.funding", 2);
    logs.written_by("kite.funding")
        .write(LogLevel::Error, "Stopped: crashed");
    assert!(manager.read_log(&logs, &ZoneOffsets::UTC));
    let text = "Funding rates 1.0.0 (kite.funding)\n\
                14:00:00 Info line 0\n\
                14:00:01 Info line 1\n\
                14:00:02 App Stopped: crashed\n";
    let copied = asked(ManagerRequest::Copy(text.into()));
    assert_eq!(chord(&mut manager, primary), copied);
    // On a Cyrillic layout, with Caps Lock.
    let layout = Input::Key(KeyEvent {
        key: Key::Character("С".into()),
        unmodified: Key::Character("C".into()),
        state: KeyState::Pressed,
        modifiers: primary,
    });
    assert_eq!(send(&mut manager, &layout, TALL), copied);
    assert!(shows(&manager, "Copy"), "asked, but not copied yet");
    manager.log_copied();
    assert!(shows(&manager, "Copied"));
    assert_eq!(
        chord(&mut manager, Modifiers::NONE),
        ManagerResponse::default()
    );
    logs.written_by("kite.funding")
        .write_plugin_text(LogLevel::Info, "more");
    assert!(manager.read_log(&logs, &ZoneOffsets::UTC));
    assert!(shows(&manager, "Copy"), "what is new isn't copied");
    let response = click(&mut manager, COPY);
    let Some(ManagerRequest::Copy(text)) = response.request else {
        panic!("{response:?}");
    };
    assert!(text.ends_with("Info more\n"), "{text}");
}

#[test]
fn the_button_says_copied_only_after_the_app_confirms() {
    let mut manager = funding();
    assert!(manager.read_log(&log_of("kite.funding", 2), &ZoneOffsets::UTC));
    manager.log_copied();
    assert!(shows(&manager, "Copy"), "nobody asked");
    let _failed = click(&mut manager, COPY);
    assert!(shows(&manager, "Copy"), "the copy failed");
    let _asked = click(&mut manager, COPY);
    manager.log_copied();
    assert!(shows(&manager, "Copied"));
    let _again = click(&mut manager, COPY);
    assert!(shows(&manager, "Copy"), "asked again");
}

#[test]
fn a_late_confirmation_changes_nothing() {
    let mut manager = funding();
    let logs = log_of("kite.funding", 2);
    assert!(manager.read_log(&logs, &ZoneOffsets::UTC));
    let _asked = click(&mut manager, COPY);
    logs.written_by("kite.funding")
        .write_plugin_text(LogLevel::Info, "more");
    assert!(manager.read_log(&logs, &ZoneOffsets::UTC));
    manager.log_copied();
    assert!(shows(&manager, "Copy"), "the log has grown");

    let _asked = click(&mut manager, COPY);
    logs.written_by("test.plain")
        .write_plugin_text(LogLevel::Info, "line");
    assert!(manager.show_plugin("test.plain"));
    assert!(manager.read_log(&logs, &ZoneOffsets::UTC));
    manager.log_copied();
    assert!(shows(&manager, "Copy"), "another plugin's page");

    let _asked = click(&mut manager, COPY);
    manager.page = None;
    manager.log_copied();
    assert_eq!(manager.page, None, "the page has closed");
}

/// A bundled row whose removal asks first.
fn asks(id: &str) -> BundledRow {
    BundledRow {
        confirm: ConfirmLevel::Ask,
        effects: vec!["2 charts stop updating".into()],
        ..bundled(id, &[], false)
    }
}

#[test]
fn removing_a_bundled_plugin_asks_on_its_page_and_restore_brings_it_back() {
    let mut manager = PluginManager::new(&[]).with_bundled(vec![asks("app.kraken")]);
    assert!(manager.show_plugin("app.kraken"));
    assert_eq!(click(&mut manager, ACT), REDRAWN);
    let page = shown(&manager);
    let asked_for = page.iter().position(|text| text == "Remove kraken?");
    let asked_for = asked_for.unwrap();
    assert_eq!(
        page[asked_for + 1..asked_for + 4],
        ["2 charts stop updating", "Cancel", "Remove"]
    );
    assert_eq!(
        page.iter().filter(|text| *text == "Remove").count(),
        1,
        "the question stands in for the button"
    );
    assert_eq!(click(&mut manager, CANCEL), REDRAWN);
    assert!(!shows(&manager, "Remove kraken?"));

    let _asked = click(&mut manager, ACT);
    assert_eq!(
        click(&mut manager, CONFIRM),
        asked(ManagerRequest::RemoveBundled("app.kraken".into()))
    );
    manager.set_bundled(vec![BundledRow {
        state: BundledState::Removed,
        ..asks("app.kraken")
    }]);
    assert_eq!(manager.shown_plugin(), Some("app.kraken"), "it stays open");
    assert!(shows(&manager, "Removed · 0.1.0"));
    assert_eq!(
        click(&mut manager, ACT),
        asked(ManagerRequest::RestoreBundled("app.kraken".into()))
    );
}

#[test]
fn a_plugin_with_a_long_name_leaves_the_list_and_its_page_in_view() {
    const NAME: &str = "WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW";
    const LONG: StaticManifest = CLAIMS.with_name(NAME);
    for width in [800, 330] {
        let size = LogicalSize::new(width, 900);
        let mut manager =
            PluginManager::new(&[approved(&encoded!(LONG)), approved(&encoded!(PLAIN))]);
        let list = draw_in(&manager, size);
        let texts = texts(&list);
        let cut = texts
            .iter()
            .find(|text| text.ends_with('…') && text.starts_with('W'));
        let cut = cut.unwrap_or_else(|| panic!("{width}: {texts:?}"));
        assert!(cut.len() > 10, "{width}: as much as fits, not {cut}");
        for text in ["kite.funding", "test.plain"] {
            assert!(texts.contains(&text), "{width}: {text}");
        }
        for index in [0, 1] {
            let (open, remove) = row_ids(index);
            for id in [open, remove] {
                let point = center_of(&list, id);
                assert_eq!(list.control_at(point), Some(id), "{width}: {index}");
            }
        }
        assert!(manager.show_plugin("kite.funding"));
        let page = draw_in(&manager, size);
        let point = center_of(&page, ACT);
        assert_eq!(page.control_at(point), Some(ACT), "{width}");
    }
}

#[test]
fn a_stopped_plugin_says_so_in_the_list() {
    let mut manager = PluginManager::new(&[approved(&encoded!(CLAIMS))])
        .with_bundled(vec![bundled("app.kraken", &[], false)]);
    assert!(!shows(&manager, "Stopped"));
    let error = PluginError::DeadlineExceeded;

    let (logs, record) = stopped_log("kite.funding", &error);
    assert!(manager.read_log(&logs, &ZoneOffsets::UTC));
    assert!(!manager.read_log(&logs, &ZoneOffsets::UTC), "nothing new");
    let list = shown(&manager);
    let name = list
        .iter()
        .position(|text| text == "Funding rates")
        .unwrap();
    assert_eq!(
        list[name..name + 4],
        [
            "Funding rates",
            "Ran too long · kite.funding",
            "Stopped",
            "Network"
        ],
        "the reason is before the id"
    );
    assert_eq!(ink_of(&manager, "Stopped"), on_panel(ColorToken::DownText));
    drop(record);
    assert!(manager.read_log(&logs, &ZoneOffsets::UTC));
    assert!(!shows(&manager, "Stopped"), "it runs again");
    assert!(shows(&manager, "kite.funding"));

    let mut nameless = PluginManager::new(&[approved(&encoded!(PLAIN))]);
    let (logs, _record) = stopped_log("test.plain", &error);
    assert!(nameless.read_log(&logs, &ZoneOffsets::UTC));
    assert!(shows(&nameless, "test.plain") && shows(&nameless, "Ran too long"));

    let (logs, _record) = stopped_log("app.kraken", &error);
    assert!(manager.read_log(&logs, &ZoneOffsets::UTC));
    let list = shown(&manager);
    let name = list.iter().position(|text| text == "kraken").unwrap();
    let tag = list.iter().position(|text| text == "Stopped").unwrap();
    assert!(name < tag && tag < list.iter().position(|text| text == "Installed").unwrap());
}

#[test]
fn an_installed_plugin_with_a_bundled_ones_id_has_a_page_of_its_own() {
    const COPY_OF: StaticManifest = StaticManifest {
        id: "app.kraken",
        ..CLAIMS
    };
    let mut manager = PluginManager::new(&[approved(&encoded!(COPY_OF))])
        .with_bundled(vec![bundled("app.kraken", &[], false)]);
    let error = PluginError::DeadlineExceeded;
    let (logs, _record) = stopped_log("app.kraken", &error);
    assert!(manager.read_log(&logs, &ZoneOffsets::UTC));
    let tags = |manager: &PluginManager| {
        let list = shown(manager);
        list.iter().filter(|text| *text == "Stopped").count()
    };
    assert_eq!(tags(&manager), 1, "only the bundled one");

    let (open, _) = row_ids(0);
    assert_eq!(click(&mut manager, open), REDRAWN);
    assert!(shows(&manager, "By Kite Labs"), "{:?}", shown(&manager));
    assert!(shows(&manager, "Permissions"));
    assert!(
        !shows(&manager, "Review…"),
        "it would review the bundled one"
    );
    assert!(!manager.read_log(&logs, &ZoneOffsets::UTC));
    assert!(!shows(&manager, "Stopped") && !shows(&manager, "Log"));
    let remove = click(&mut manager, ACT);
    assert_eq!(remove, asked(ManagerRequest::Remove("app.kraken".into())));
    let listed = approved(&encoded!(COPY_OF));
    manager.set_installed(&[listed]);
    assert!(shows(&manager, "By Kite Labs"), "still its page");
    manager.set_installed(&[]);
    assert_eq!(manager.shown_plugin(), None, "not the bundled one's");

    assert_eq!(click(&mut manager, details_control(0)), REDRAWN);
    assert!(manager.read_log(&logs, &ZoneOffsets::UTC));
    assert!(shows(&manager, "Stopped") && shows(&manager, "Log"));
    let remove = click(&mut manager, ACT).request;
    let bundled = ManagerRequest::RemoveBundled("app.kraken".into());
    assert_eq!(remove, Some(bundled));
}

/// Adds to `clips` the clip around each text in `commands` that holds `mark`, and to `others` the
/// place of each line of the others. `by` is how far clips moved them and `clip` the one they are in.
fn texts_by_mark(
    commands: &[Command],
    mark: char,
    (by, clip): (Point, Option<Rect>),
    (clips, others): (&mut Vec<Rect>, &mut Vec<(String, Rect)>),
) {
    for command in commands {
        match command {
            Command::Text {
                content,
                origin,
                size: Length::Pixels(size),
                font,
                weight,
                ..
            } => {
                if content.contains(mark) {
                    clips.push(clip.expect("a text with marks is in a clip"));
                    continue;
                }
                let metrics = measure().measure(&Run {
                    content,
                    size: *size,
                    font: font.clone(),
                    weight: *weight,
                });
                let line = Rect {
                    x: origin.x + by.x,
                    y: origin.y + by.y - metrics.ascent,
                    width: metrics.advance,
                    height: metrics.height(),
                };
                others.push((content.clone(), line));
            }
            Command::Clip {
                offset,
                rect,
                commands,
            } => {
                let by = Point::new(by.x + offset.x, by.y + offset.y);
                let clip = Rect {
                    x: rect.x + by.x,
                    y: rect.y + by.y,
                    ..*rect
                };
                texts_by_mark(commands, mark, (by, Some(clip)), (clips, others));
            }
            Command::Text { .. }
            | Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Shadow { .. } => {}
        }
    }
}

/// The texts without a mark on `screen` that a text with one could be drawn over, and how many
/// texts have one.
fn covered_by_marks(screen: &Screen, mark: char) -> (Vec<String>, usize) {
    let (mut clips, mut others) = (Vec::new(), Vec::new());
    let start = (Point::new(0.0, 0.0), None);
    texts_by_mark(&screen.commands, mark, start, (&mut clips, &mut others));
    let covers = |a: &Rect, b: &Rect| {
        let across = a.x + 0.01 < b.x + b.width && b.x + 0.01 < a.x + a.width;
        across && a.y + 0.01 < b.y + b.height && b.y + 0.01 < a.y + a.height
    };
    let covered = others
        .into_iter()
        .filter(|(_, line)| clips.iter().any(|clip| covers(clip, line)))
        .map(|(text, _)| text)
        .collect();
    (covered, clips.len())
}

#[test]
fn marks_stacked_on_a_letter_never_reach_the_apps_words() {
    const MARK: char = '\u{301}';
    /// A letter with 20 acute accents on it.
    const STACK: &str = "o\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}";
    const MARKED: StaticManifest = CLAIMS
        .with_name(STACK)
        .with_author(STACK)
        .with_summary(STACK);
    let mut manager = PluginManager::new(&[approved(&encoded!(MARKED))]);
    let list = draw_in(&manager, TALL);
    assert!(texts(&list).concat().contains(MARK));
    assert_eq!(covered_by_marks(&list, MARK), (Vec::new(), 1));

    assert!(manager.show_plugin("kite.funding"));
    let logs = log_of("kite.funding", 1);
    let written = logs.written_by("kite.funding");
    written.write_plugin_text(LogLevel::Info, STACK);
    assert!(manager.read_log(&logs, &ZoneOffsets::UTC));
    let page = draw_in(&manager, TALL);
    assert_eq!(texts(&page).concat().matches(MARK).count(), 4 * 20);
    assert!(texts(&page).contains(&"Plugin says"));
    assert_eq!(covered_by_marks(&page, MARK), (Vec::new(), 4));
}

#[test]
fn a_plugins_words_in_either_direction_stay_in_the_column() {
    /// As long as a summary can be, in letters so narrow that a line ends close to its limit.
    const LATIN: &str = "iiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiii";
    /// The same behind a Hebrew letter, so the whole of it runs from right to left.
    const HEBREW: &str = "\u{5d0}iiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiii";
    const SAYS_LATIN: StaticManifest = CLAIMS.with_summary(LATIN);
    const SAYS_HEBREW: StaticManifest = CLAIMS.with_summary(HEBREW);
    for (manifest, words) in [
        (encoded!(SAYS_LATIN).as_slice(), LATIN),
        (encoded!(SAYS_HEBREW).as_slice(), HEBREW),
    ] {
        let mut manager = PluginManager::new(&[approved(manifest)]);
        assert!(manager.show_plugin("kite.funding"));
        let logs = log_of("kite.funding", 0);
        let written = logs.written_by("kite.funding");
        written.write_plugin_text(LogLevel::Info, &words.repeat(3));
        assert!(manager.read_log(&logs, &ZoneOffsets::UTC));
        for width in [330, 400, 520, 800] {
            let page = draw_in(&manager, LogicalSize::new(width, 900));
            assert_eq!(
                texts(&page).concat().matches(words).count(),
                4,
                "{width}: the summary and the line are there whole"
            );
            let outside = outside_the_column(&page, &Theme::default(), measure());
            assert_eq!(outside, [], "{width}");
        }
    }
}

#[test]
fn an_id_never_breaks_in_the_middle_of_a_part() {
    const LONG: StaticManifest = StaticManifest {
        id: "quantworks.research.cross-exchange-orderbook.kraken.funding",
        ..CLAIMS
    };
    let size = LogicalSize::new(330, 900);
    let mut manager = PluginManager::new(&[approved(&encoded!(LONG))]);
    let list = draw_in(&manager, size);
    let cut = texts(&list)
        .into_iter()
        .find(|text| text.starts_with("quantworks"))
        .unwrap();
    let start = cut.strip_suffix('…').expect("it says that it was cut");
    assert!(LONG.id.starts_with(start) && start.len() > 10, "{cut}");
    assert!(!texts(&list).iter().any(|text| LONG.id.ends_with(text)));

    assert!(manager.show_plugin(LONG.id));
    let page = draw_in(&manager, size);
    let lines: Vec<&str> = texts(&page)
        .into_iter()
        .skip_while(|text| !text.starts_with("quantworks"))
        .take(2)
        .collect();
    assert_eq!(lines.concat().replace('…', ""), LONG.id);
    assert!(lines[1].starts_with('.'), "{lines:?}");
}

#[test]
fn the_back_arrow_is_as_far_from_its_edge_as_the_cross_is_from_the_other() {
    let page = draw_in(&funding(), TALL);
    let rect = |id: ControlId| {
        let found = page
            .controls
            .iter()
            .find(|shape| shape.target == Target::Control(id));
        let Some(Shape::Rect(rect)) = found.map(|shape| shape.shape) else {
            panic!("{id:?} is a rectangle");
        };
        rect
    };
    let Some(Command::Shadow { rect: card, .. }) = page.commands.first() else {
        panic!("the card's shadow is first");
    };
    let (arrow, cross) = (rect(BACK), rect(CLOSE));
    let left = arrow.x - card.x;
    let right = card.x + card.width - cross.x - cross.width;
    assert!((left - right).abs() < 1e-4, "{left} {right}");
}

#[test]
fn a_page_closes_with_its_plugin_and_outlives_a_question_about_others() {
    let mut manager = funding();
    assert_eq!(
        click(&mut manager, ACT),
        asked(ManagerRequest::Remove("kite.funding".into()))
    );
    manager.confirm_removal("kite.funding", &[dependent("test.plain")]);
    assert_eq!(click(&mut manager, KEEP), REDRAWN);
    assert_eq!(manager.shown_plugin(), Some("kite.funding"));

    manager.set_installed(&[approved(&encoded!(PLAIN))]);
    assert_eq!(manager.shown_plugin(), None);
    assert!(shows(&manager, "1 installed"));
    assert!(!manager.show_plugin("kite.funding"));

    let mut manager = PluginManager::new(&[]).with_bundled(vec![asks("app.kraken")]);
    assert!(manager.show_plugin("app.kraken"));
    manager.set_bundled(Vec::new());
    assert_eq!(manager.shown_plugin(), None);
}

#[test]
fn a_page_that_fits_has_no_footer_and_a_longer_one_says_there_is_more() {
    let mut manager = funding();
    assert!(manager.read_log(&Logs::new(), &ZoneOffsets::UTC));
    assert!(!shows(&manager, "More below"));
    let low = draw_in(&manager, LOW);
    assert!(texts(&low).contains(&"More below"), "{:?}", texts(&low));
    assert!(low.max_scroll > 0.0);
    assert!(scroll_to_the_end(&mut manager) > 0);
    assert!(texts(&draw_in(&manager, LOW)).contains(&"Nothing logged"));
}
