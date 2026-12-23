use achart_chart::testing::leaves;
use achart_draw::input::{
    Button, Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, PointerAction, PointerEvent,
    TouchEvent, TouchPhase, WheelDelta, WheelEvent,
};
use achart_draw::theme::{ColorToken, Knob, Layer, LengthToken, Mode, Theme, Value};
use achart_draw::{Command, Paint, Point, Rect};
use achart_view::{ControlId, Shape, Target};

use super::{
    Answer, Answered, CANCEL_BUTTON, CONFIRM_BUTTON, Confirm, ConfirmId, ConfirmStyle, DialogError,
    DialogPart, DialogResponse, Dialogs, MAX_WIDTH, OK_BUTTON, SLACK,
};
use crate::LogicalSize;
use crate::trust::Screen;
use crate::trust::tests::{Halves, all_tokens, center_of, measure, texts};

fn window() -> LogicalSize<u32> {
    LogicalSize::new(800, 600)
}

fn confirm(style: ConfirmStyle) -> Confirm {
    Confirm {
        title: "Overwrite workspace?".into(),
        detail: "/home/me/charts".into(),
        action: "Overwrite".into(),
        cancel: "Cancel".into(),
        style,
    }
}

fn draw(dialogs: &Dialogs) -> Screen {
    dialogs.draw(&Theme::default(), window(), measure())
}

fn send(dialogs: &mut Dialogs, input: &Input) -> DialogResponse {
    dialogs.input(input, &Theme::default(), window(), measure())
}

fn pointer(action: PointerAction, point: Point) -> Input {
    Input::Pointer(PointerEvent {
        action,
        point,
        modifiers: Modifiers::default(),
    })
}

fn press(point: Point) -> Input {
    pointer(PointerAction::Pressed(Button::Primary), point)
}

fn release(point: Point) -> Input {
    pointer(PointerAction::Released(Button::Primary), point)
}

fn touch(phase: TouchPhase, finger: u64, point: Point) -> Input {
    Input::Touch(TouchEvent {
        phase,
        finger,
        point,
    })
}

fn key_with(key: NamedKey, state: KeyState, modifiers: Modifiers) -> Input {
    Input::Key(KeyEvent {
        key: Key::Named(key),
        unmodified: Key::Named(key),
        state,
        modifiers,
    })
}

fn key(key: NamedKey) -> Input {
    key_with(key, KeyState::Pressed, Modifiers::default())
}

/// Clicks the centre of control `id` as the dialogs draw it: press does not fire, release does.
fn click(dialogs: &mut Dialogs, id: ControlId) -> DialogResponse {
    click_with(dialogs, &Theme::default(), window(), measure(), id)
}

fn click_with(
    dialogs: &mut Dialogs,
    theme: &Theme,
    size: LogicalSize<u32>,
    measurer: &dyn achart_draw::text::Measure,
    id: ControlId,
) -> DialogResponse {
    let point = center_of(&dialogs.draw(theme, size, measurer), id);
    assert_eq!(
        dialogs.input(&press(point), theme, size, measurer),
        DialogResponse::default(),
        "button press alone does not activate {id:?}"
    );
    dialogs.input(&release(point), theme, size, measurer)
}

fn theme_with_text_scale(scale: &str) -> Theme {
    let mut layer = Layer::new("text-scale");
    layer.set(Knob::TextScale, Value::parse(scale).expect("a scale"));
    Theme::default().with(layer)
}

fn answered(id: ConfirmId, answer: Answer) -> DialogResponse {
    DialogResponse {
        redraw: true,
        answered: Some(Answered { id, answer }),
    }
}

const REDRAW: DialogResponse = DialogResponse {
    redraw: true,
    answered: None,
};

fn controls(screen: &Screen) -> Vec<ControlId> {
    screen
        .controls
        .iter()
        .filter_map(|shape| match shape.target {
            Target::Control(id) => Some(id),
            Target::Series { .. } | Target::Drawing(_) | Target::Handle { .. } => None,
        })
        .collect()
}

fn rect_of(screen: &Screen, id: ControlId) -> Rect {
    let shape = screen
        .controls
        .iter()
        .find(|shape| shape.target == Target::Control(id))
        .unwrap_or_else(|| panic!("no control {id:?}"));
    let Shape::Rect(rect) = shape.shape else {
        panic!("control {id:?} isn't a rectangle");
    };
    rect
}

/// The rectangles of each `FillRects` in `color` on `screen`.
fn filled(screen: &Screen, color: ColorToken) -> Vec<Rect> {
    leaves(&screen.commands)
        .into_iter()
        .filter_map(|command| match command {
            Command::FillRects {
                color: Paint::Raised(token, Theme::RAISED_STEP),
                rects,
            } if *token == color => Some(rects.clone()),
            Command::FillTriangles {
                color: Paint::Raised(token, Theme::RAISED_STEP),
                triangles,
            } if *token == color => Some(vec![bounds(triangles.as_flattened())]),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Text { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .flatten()
        .collect()
}

/// The cards of `screen`: the fills in the dialog's own surface, with rounded corners.
fn cards(screen: &Screen) -> Vec<Rect> {
    leaves(&screen.commands)
        .into_iter()
        .filter_map(|command| match command {
            Command::FillTriangles { color, triangles }
                if *color == Paint::Surface(Theme::RAISED_STEP) =>
            {
                Some(bounds(triangles.as_flattened()))
            }
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Text { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .collect()
}

/// The rectangle `points` reach.
fn bounds(points: &[Point]) -> Rect {
    let left = points.iter().map(|p| p.x).fold(f32::MAX, f32::min);
    let right = points.iter().map(|p| p.x).fold(f32::MIN, f32::max);
    let top = points.iter().map(|p| p.y).fold(f32::MAX, f32::min);
    let bottom = points.iter().map(|p| p.y).fold(f32::MIN, f32::max);
    Rect {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    }
}

/// The bounding rectangle of each outline (`StrokeRects` or `Polyline`) in `color` on `screen`.
fn outlined(screen: &Screen, color: ColorToken) -> Vec<Rect> {
    let mut rects = Vec::new();
    for command in leaves(&screen.commands) {
        match command {
            Command::StrokeRects { stroke, rects: rs }
                if stroke.color == Paint::Raised(color, Theme::RAISED_STEP) =>
            {
                rects.extend(rs.iter().copied());
            }
            Command::Polyline { stroke, points }
                if stroke.color == Paint::Raised(color, Theme::RAISED_STEP)
                    && !points.is_empty() =>
            {
                rects.push(bounds(points));
            }
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Text { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => {}
        }
    }
    rects
}

/// Whether one of `outlines` goes round `rect`, reaching at most `by` pixels outside it.
fn round(outlines: &[Rect], rect: Rect, by: f32) -> bool {
    let slack = 0.01;
    outlines.iter().any(|outline| {
        outline.x <= rect.x + slack
            && outline.x >= rect.x - by - slack
            && outline.x + outline.width >= rect.x + rect.width - slack
            && outline.x + outline.width <= rect.x + rect.width + by + slack
            && outline.y <= rect.y + slack
            && outline.y >= rect.y - by - slack
            && outline.y + outline.height >= rect.y + rect.height - slack
            && outline.y + outline.height <= rect.y + rect.height + by + slack
    })
}

/// The colour token of every `Text` command with `label` on `screen`.
fn text_colors(screen: &Screen, label: &str) -> Vec<ColorToken> {
    leaves(&screen.commands)
        .into_iter()
        .filter_map(|command| match command {
            Command::Text {
                content,
                color: Paint::Raised(token, Theme::RAISED_STEP),
                ..
            } if content == label => Some(*token),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Text { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .collect()
}

/// The origin of every `Text` command with `label` on `screen`.
fn text_origins(screen: &Screen, label: &str) -> Vec<Point> {
    leaves(&screen.commands)
        .into_iter()
        .filter_map(|command| match command {
            Command::Text {
                origin, content, ..
            } if content == label => Some(*origin),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Text { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .collect()
}

fn chars(n: usize) -> String {
    "x".repeat(n)
}

#[test]
fn texts_must_be_short_one_line_and_not_blank() {
    let mut dialogs = Dialogs::new();
    let too_long = chars(Dialogs::MAX_TEXT + 1);
    let exact = chars(Dialogs::MAX_TEXT);
    // Characters count, not bytes: each euro sign is three bytes.
    let multibyte = "€".repeat(Dialogs::MAX_TEXT);
    let cases = [
        ("", Some(DialogError::Empty(DialogPart::Message))),
        ("   ", Some(DialogError::Empty(DialogPart::Message))),
        ("\t", Some(DialogError::Control(DialogPart::Message))),
        (
            "two\nlines",
            Some(DialogError::Control(DialogPart::Message)),
        ),
        (
            too_long.as_str(),
            Some(DialogError::TooLong {
                part: DialogPart::Message,
                max: Dialogs::MAX_TEXT,
            }),
        ),
        (exact.as_str(), None),
        (multibyte.as_str(), None),
    ];
    for (text, error) in cases {
        let result = dialogs.message(text).err();
        assert_eq!(result, error, "{text:?}");
    }
    assert!(dialogs.is_open(), "the good messages are queued");
}

#[test]
fn each_text_of_a_confirm_has_its_limit() {
    type Edit = fn(&mut Confirm, String);
    let fine = confirm(ConfirmStyle::Normal);
    let parts: [(DialogPart, usize, Edit); 4] = [
        (DialogPart::Title, Confirm::MAX_TITLE, |c, t| c.title = t),
        (DialogPart::Detail, Dialogs::MAX_TEXT, |c, t| c.detail = t),
        (DialogPart::Action, Confirm::MAX_LABEL, |c, t| c.action = t),
        (DialogPart::Cancel, Confirm::MAX_LABEL, |c, t| c.cancel = t),
    ];
    for (part, max, edit) in parts {
        let mut dialogs = Dialogs::new();
        let with = |text: String| {
            let mut confirm = fine.clone();
            edit(&mut confirm, text);
            confirm
        };
        assert!(
            dialogs.confirm(with(chars(max))).is_ok(),
            "{part:?} at {max}"
        );
        assert_eq!(
            dialogs.confirm(with(chars(max + 1))),
            Err(DialogError::TooLong { part, max }),
            "{part:?} past {max}"
        );
        assert_eq!(
            dialogs.confirm(with("a\tb".into())),
            Err(DialogError::Control(part)),
            "{part:?} with a tab"
        );
        assert_eq!(
            dialogs.confirm(with("   ".into())),
            Err(DialogError::Empty(part)),
            "{part:?} blank"
        );
        let empty = dialogs.confirm(with(String::new()));
        if part == DialogPart::Detail {
            assert!(empty.is_ok(), "no detail is fine");
        } else {
            assert_eq!(empty, Err(DialogError::Empty(part)), "{part:?} empty");
        }
    }
}

#[test]
fn the_queue_holds_a_bounded_number_of_dialogs_and_confirms_get_unique_ids() {
    let mut dialogs = Dialogs::new();
    for n in 0..Dialogs::MAX_QUEUED {
        let id = dialogs
            .confirm(confirm(ConfirmStyle::Normal))
            .expect("room in the queue");
        assert_eq!(
            id,
            ConfirmId(u64::try_from(n).expect("small")),
            "confirm ids count up"
        );
    }
    assert_eq!(dialogs.message("One more"), Err(DialogError::Full));
    assert_eq!(
        dialogs.confirm(confirm(ConfirmStyle::Normal)),
        Err(DialogError::Full)
    );
    // Answering one frees room and gives the next confirm the next id (rejected Full didn't skip).
    assert_eq!(
        send(&mut dialogs, &key(NamedKey::Escape)),
        answered(ConfirmId(0), Answer::Cancelled)
    );
    assert_eq!(
        dialogs.confirm(confirm(ConfirmStyle::Normal)),
        Ok(ConfirmId(
            u64::try_from(Dialogs::MAX_QUEUED).expect("small")
        ))
    );
}

#[test]
fn errors_say_which_text_is_wrong() {
    let cases = [
        (DialogError::Empty(DialogPart::Title), "the title is empty"),
        (
            DialogError::TooLong {
                part: DialogPart::Action,
                max: 24,
            },
            "the confirm button's label is longer than 24 characters",
        ),
        (
            DialogError::Control(DialogPart::Cancel),
            "the cancel button's label holds a control character",
        ),
        (
            DialogError::Empty(DialogPart::Message),
            "the message is empty",
        ),
        (
            DialogError::Empty(DialogPart::Detail),
            "the detail is empty",
        ),
        (DialogError::Full, "32 dialogs are already waiting"),
    ];
    for (error, text) in cases {
        assert_eq!(error.to_string(), text);
    }
}

#[test]
fn no_dialog_draws_nothing_and_takes_nothing() {
    let mut dialogs = Dialogs::new();
    assert!(!dialogs.is_open(), "no dialog queued");
    assert_eq!(draw(&dialogs), Screen::default());
    let events = [
        key(NamedKey::Escape),
        key(NamedKey::Enter),
        key(NamedKey::Tab),
        press(Point::new(400.0, 300.0)),
        release(Point::new(400.0, 300.0)),
        touch(TouchPhase::Started, 1, Point::new(400.0, 300.0)),
        touch(TouchPhase::Ended, 1, Point::new(400.0, 300.0)),
    ];
    for input in &events {
        assert_eq!(
            send(&mut dialogs, input),
            DialogResponse::default(),
            "{input:?}"
        );
    }
}

#[test]
fn a_dialog_sits_centred_on_a_surface_over_the_scrim() {
    let mut dialogs = Dialogs::new();
    dialogs
        .confirm(confirm(ConfirmStyle::Normal))
        .expect("queued");
    let screen = draw(&dialogs);
    assert!(all_tokens(&screen), "every colour is a theme token");
    assert_eq!(
        filled(&screen, ColorToken::Scrim),
        vec![Rect {
            x: 0.0,
            y: 0.0,
            width: 800.0,
            height: 600.0,
        }],
        "the scrim covers the window"
    );
    let card = *cards(&screen).first().expect("a surface-3 card");
    assert!((card.width - MAX_WIDTH).abs() < 0.01, "{card:?}");
    // Its corner is on a whole pixel, up to half of one from the exact middle.
    assert!((card.x + card.width / 2.0 - 400.0).abs() <= 0.5, "{card:?}");
    assert!(
        (card.y + card.height / 2.0 - 300.0).abs() <= 0.5,
        "{card:?}"
    );
    assert!(card.x % 1.0 == 0.0 && card.y % 1.0 == 0.0, "{card:?}");
    assert!(card.height < 300.0, "as tall as its text: {card:?}");
    assert_eq!(
        outlined(&screen, ColorToken::Border).len(),
        1,
        "the Cancel button"
    );
    assert_eq!(outlined(&screen, ColorToken::Divider), [card], "its edge");
    let light = dialogs.draw(&Theme::new(Mode::Light), window(), measure());
    let on_white = |command: &&Command| matches!(command, Command::FillTriangles { color, .. } if *color == Paint::Surface(2));
    assert_eq!(
        leaves(&light.commands).into_iter().filter(on_white).count(),
        1,
        "the raised surface in light mode"
    );
    assert_eq!(
        texts(&screen),
        [
            "Overwrite workspace?",
            "/home/me/charts",
            "Cancel",
            "Overwrite"
        ]
    );
    // Cancel left of the confirm button, both inside the card at its bottom right.
    let cancel = rect_of(&screen, CANCEL_BUTTON);
    let action = rect_of(&screen, CONFIRM_BUTTON);
    let padding = Theme::default().length(LengthToken::LargeSpace);
    assert!((cancel.y - action.y).abs() < 0.01, "{cancel:?} {action:?}");
    assert!(cancel.x + cancel.width < action.x, "{cancel:?} {action:?}");
    assert!(
        (action.x + action.width - (card.x + card.width - padding)).abs() < 0.01,
        "{action:?} {card:?}"
    );
    assert!(
        (action.y + action.height - (card.y + card.height - padding)).abs() < 0.01,
        "{action:?} {card:?}"
    );
}

#[test]
fn a_confirm_without_detail_draws_only_its_title_and_buttons() {
    let mut dialogs = Dialogs::new();
    let mut without_detail = confirm(ConfirmStyle::Normal);
    without_detail.detail.clear();
    dialogs.confirm(without_detail).expect("queued");
    assert_eq!(
        texts(&draw(&dialogs)),
        ["Overwrite workspace?", "Cancel", "Overwrite"]
    );
}

#[test]
fn a_dialog_is_visually_distinct_from_a_trust_screen() {
    let mut dialogs = Dialogs::new();
    dialogs
        .confirm(confirm(ConfirmStyle::Normal))
        .expect("queued");
    let dialog_screen = draw(&dialogs);
    let card = *cards(&dialog_screen)
        .first()
        .expect("a card on the dialog's own surface");
    assert!(
        !filled(&dialog_screen, ColorToken::Scrim).is_empty(),
        "dialog sits over the scrim"
    );
    assert!(
        card.width < 640.0 && card.height < 300.0,
        "dialog is narrower and shorter than a trust panel: {card:?}"
    );
}

#[test]
fn a_wider_focus_ring_leaves_card_and_buttons_in_place() {
    let mut dialogs = Dialogs::new();
    dialogs
        .confirm(confirm(ConfirmStyle::Normal))
        .expect("queued");
    let draw_with = |ring: &str| {
        let mut layer = Layer::new("ring");
        layer.set(
            LengthToken::FocusWidth,
            Value::parse(ring).expect("a length"),
        );
        dialogs.draw(&Theme::default().with(layer), window(), &Halves)
    };
    let narrow = draw_with("2");
    let wide = draw_with("5");
    assert_eq!(cards(&narrow), cards(&wide), "card rect doesn't move");
    assert_eq!(
        rect_of(&narrow, CANCEL_BUTTON),
        rect_of(&wide, CANCEL_BUTTON),
        "Cancel button rect doesn't move"
    );
    assert_eq!(
        rect_of(&narrow, CONFIRM_BUTTON),
        rect_of(&wide, CONFIRM_BUTTON),
        "confirm button rect doesn't move"
    );
    assert_eq!(
        filled(&wide, ColorToken::Accent),
        vec![rect_of(&wide, CONFIRM_BUTTON)],
        "drawn commands stay aligned with button hit rects at wider ring"
    );
    let card = *cards(&wide).first().expect("a card");
    let action = rect_of(&wide, CONFIRM_BUTTON);
    let padding = Theme::default().length(LengthToken::LargeSpace);
    assert!(
        (action.x + action.width - (card.x + card.width - padding)).abs() < 0.01,
        "wider ring keeps button flush with inner right edge: {action:?} {card:?}"
    );
}

#[test]
fn a_narrow_window_narrows_the_dialog_and_wraps_its_text() {
    let mut dialogs = Dialogs::new();
    dialogs
        .message(format!("{} {}", chars(30), chars(30)))
        .expect("queued");
    let size = LogicalSize::new(300, 600);
    let screen = dialogs.draw(&Theme::default(), size, measure());
    let margin = Theme::default().length(LengthToken::LargeSpace);
    let card = *cards(&screen).first().expect("a card");
    assert!((card.x - margin).abs() < 0.01, "{card:?}");
    assert!(
        (card.width - (300.0 - 2.0 * margin)).abs() < 0.01,
        "{card:?}"
    );
    assert_eq!(texts(&screen), [chars(30).as_str(), &chars(30), "OK"]);
}

#[test]
fn a_destructive_confirm_is_outlined_in_down_and_has_no_accent() {
    let mut dialogs = Dialogs::new();
    dialogs
        .confirm(confirm(ConfirmStyle::Destructive))
        .expect("queued");
    let screen = draw(&dialogs);
    assert!(
        filled(&screen, ColorToken::Accent).is_empty(),
        "destructive confirm has no accent fill"
    );
    let action = rect_of(&screen, CONFIRM_BUTTON);
    let outlines = outlined(&screen, ColorToken::Down);
    let [outline] = outlines.as_slice() else {
        panic!("destructive button is outlined in Down: {outlines:?}");
    };
    // The outline is the middle of a line 1 pixel wide just inside the edge, half a pixel in. The
    // left and right edges each move to a whole pixel, by at most half of one.
    assert!((outline.x - action.x - 0.5).abs() <= 0.5, "{outline:?}");
    assert!((outline.y - action.y - 0.5).abs() < 0.01, "{outline:?}");
    assert!(
        (outline.width - action.width + 1.0).abs() < 1.0,
        "{outline:?} round {action:?}"
    );
    assert!(
        (outline.height - action.height + 1.0).abs() < 0.01,
        "{outline:?} round {action:?}"
    );
    assert_eq!(
        text_colors(&screen, "Overwrite"),
        vec![ColorToken::DownText],
        "destructive button label uses DownText"
    );

    let mut normal = Dialogs::new();
    normal
        .confirm(confirm(ConfirmStyle::Normal))
        .expect("queued");
    let screen = draw(&normal);
    let fills = filled(&screen, ColorToken::Accent);
    let action = rect_of(&screen, CONFIRM_BUTTON);
    let [fill] = fills.as_slice() else {
        panic!("one accent fill: {fills:?}");
    };
    assert!(
        (fill.x - action.x).abs() <= 0.5 && (fill.width - action.width).abs() < 1.0,
        "{fill:?} fills {action:?}, on whole pixels"
    );
    assert!(
        (fill.y - action.y).abs() < 0.01 && (fill.height - action.height).abs() < 0.01,
        "{fill:?} fills {action:?}"
    );
    assert!(
        outlined(&screen, ColorToken::Down).is_empty(),
        "normal confirm has no Down outline"
    );
}

#[test]
fn focus_starts_on_cancel_only_when_confirming_destroys_something() {
    let focus_width = Theme::default().length(LengthToken::FocusWidth);
    for (style, first) in [
        (ConfirmStyle::Normal, CONFIRM_BUTTON),
        (ConfirmStyle::Destructive, CANCEL_BUTTON),
    ] {
        let mut dialogs = Dialogs::new();
        dialogs.confirm(confirm(style)).expect("queued");
        let screen = draw(&dialogs);
        let rings = outlined(&screen, ColorToken::Focus);
        assert_eq!(rings.len(), 1, "{style:?}");
        assert!(
            round(&rings, rect_of(&screen, first), focus_width),
            "{style:?}: the ring is round {first:?}"
        );
    }
    let mut message = Dialogs::new();
    message.message("Skipped plugin").expect("queued");
    let screen = draw(&message);
    let rings = outlined(&screen, ColorToken::Focus);
    assert_eq!(rings.len(), 1, "message focuses OK");
    assert!(
        round(&rings, rect_of(&screen, OK_BUTTON), focus_width),
        "the ring is round OK"
    );
}

#[test]
fn clicking_a_button_answers_the_confirm_on_release() {
    for (button, answer) in [
        (CONFIRM_BUTTON, Answer::Confirmed),
        (CANCEL_BUTTON, Answer::Cancelled),
    ] {
        let mut dialogs = Dialogs::new();
        let id = dialogs
            .confirm(confirm(ConfirmStyle::Destructive))
            .expect("queued");
        assert_eq!(click(&mut dialogs, button), answered(id, answer));
        assert!(!dialogs.is_open(), "{button:?} closes it");
    }
}

#[test]
fn a_pointer_release_fires_only_on_the_button_that_was_pressed() {
    let mut dialogs = Dialogs::new();
    let id = dialogs
        .confirm(confirm(ConfirmStyle::Destructive))
        .expect("queued");
    let screen = draw(&dialogs);
    let on_confirm = center_of(&screen, CONFIRM_BUTTON);
    let on_cancel = center_of(&screen, CANCEL_BUTTON);
    let outside = Point::new(5.0, 5.0);

    // Press on button, release outside: does not fire.
    assert_eq!(
        send(&mut dialogs, &press(on_confirm)),
        DialogResponse::default()
    );
    assert_eq!(
        send(&mut dialogs, &release(outside)),
        DialogResponse::default()
    );
    assert!(dialogs.is_open(), "release outside does not confirm");

    // Press on Cancel, release on Confirm: does not fire either.
    assert_eq!(
        send(&mut dialogs, &press(on_cancel)),
        DialogResponse::default()
    );
    assert_eq!(
        send(&mut dialogs, &release(on_confirm)),
        DialogResponse::default()
    );
    assert!(
        dialogs.is_open(),
        "release on the other button does nothing"
    );

    // Press outside, release on Confirm: does not fire.
    assert_eq!(
        send(&mut dialogs, &press(outside)),
        DialogResponse::default()
    );
    assert_eq!(
        send(&mut dialogs, &release(on_confirm)),
        DialogResponse::default()
    );
    assert!(
        dialogs.is_open(),
        "press outside then release on button does nothing"
    );

    // Press on Confirm, release on Confirm: fires cleanly.
    assert_eq!(
        send(&mut dialogs, &press(on_confirm)),
        DialogResponse::default()
    );
    assert_eq!(
        send(&mut dialogs, &release(on_confirm)),
        answered(id, Answer::Confirmed)
    );
    assert!(!dialogs.is_open());
}

#[test]
fn dismissing_by_keyboard_while_a_button_is_held_clears_the_press() {
    let mut dialogs = Dialogs::new();
    let first = dialogs
        .confirm(confirm(ConfirmStyle::Normal))
        .expect("queued");
    let second = dialogs
        .confirm(confirm(ConfirmStyle::Destructive))
        .expect("queued");
    let on_confirm = center_of(&draw(&dialogs), CONFIRM_BUTTON);

    // Hold primary pointer over Confirm, dismiss first with Escape, then release over second.
    assert_eq!(
        send(&mut dialogs, &press(on_confirm)),
        DialogResponse::default()
    );
    assert_eq!(
        send(&mut dialogs, &key(NamedKey::Escape)),
        answered(first, Answer::Cancelled)
    );
    assert_eq!(
        send(&mut dialogs, &release(on_confirm)),
        DialogResponse::default()
    );
    assert!(
        dialogs.is_open(),
        "stale mouse-up must not confirm the next queued dialog"
    );

    // Same for Enter dismissing while a touch is held on the confirm button.
    let third = dialogs
        .confirm(confirm(ConfirmStyle::Destructive))
        .expect("queued");
    let on_confirm = center_of(&draw(&dialogs), CONFIRM_BUTTON);
    assert_eq!(
        send(&mut dialogs, &touch(TouchPhase::Started, 7, on_confirm)),
        DialogResponse::default()
    );
    assert_eq!(
        send(&mut dialogs, &key(NamedKey::Enter)),
        answered(second, Answer::Cancelled)
    );
    assert_eq!(
        send(&mut dialogs, &touch(TouchPhase::Ended, 7, on_confirm)),
        DialogResponse::default()
    );
    assert!(
        dialogs.is_open(),
        "stale touch-up must not confirm the third dialog"
    );
    assert_eq!(
        send(&mut dialogs, &key(NamedKey::Escape)),
        answered(third, Answer::Cancelled)
    );
    assert!(!dialogs.is_open());
}

#[test]
fn touch_activates_a_button_only_when_it_starts_and_ends_on_it() {
    let mut dialogs = Dialogs::new();
    let id = dialogs
        .confirm(confirm(ConfirmStyle::Destructive))
        .expect("queued");
    let screen = draw(&dialogs);
    let on_confirm = center_of(&screen, CONFIRM_BUTTON);
    let outside = Point::new(5.0, 5.0);

    // Start on Confirm, slide off, lift outside: does not fire.
    assert_eq!(
        send(&mut dialogs, &touch(TouchPhase::Started, 1, on_confirm)),
        DialogResponse::default()
    );
    assert_eq!(
        send(&mut dialogs, &touch(TouchPhase::Moved, 1, outside)),
        DialogResponse::default()
    );
    assert_eq!(
        send(&mut dialogs, &touch(TouchPhase::Ended, 1, outside)),
        DialogResponse::default()
    );
    assert!(dialogs.is_open(), "touch lift outside does nothing");

    // Start outside, lift on Confirm: does not fire.
    assert_eq!(
        send(&mut dialogs, &touch(TouchPhase::Started, 2, outside)),
        DialogResponse::default()
    );
    assert_eq!(
        send(&mut dialogs, &touch(TouchPhase::Ended, 2, on_confirm)),
        DialogResponse::default()
    );
    assert!(dialogs.is_open(), "touch started outside does nothing");

    // Start on Confirm, cancel finger, then lift on Confirm: does not fire.
    assert_eq!(
        send(&mut dialogs, &touch(TouchPhase::Started, 3, on_confirm)),
        DialogResponse::default()
    );
    assert_eq!(
        send(&mut dialogs, &touch(TouchPhase::Cancelled, 3, on_confirm)),
        DialogResponse::default()
    );
    assert_eq!(
        send(&mut dialogs, &touch(TouchPhase::Ended, 3, on_confirm)),
        DialogResponse::default()
    );
    assert!(dialogs.is_open(), "cancelled touch does not fire on lift");

    // Normal tap on Confirm activates on lift.
    assert_eq!(
        send(&mut dialogs, &touch(TouchPhase::Started, 6, on_confirm)),
        DialogResponse::default()
    );
    assert_eq!(
        send(&mut dialogs, &touch(TouchPhase::Ended, 6, on_confirm)),
        answered(id, Answer::Confirmed)
    );
    assert!(!dialogs.is_open());
}

#[test]
fn a_second_finger_cannot_hijack_cancel_or_end_an_active_touch() {
    let mut dialogs = Dialogs::new();
    let id = dialogs
        .confirm(confirm(ConfirmStyle::Destructive))
        .expect("queued");
    let screen = draw(&dialogs);
    let on_cancel = center_of(&screen, CANCEL_BUTTON);
    let on_confirm = center_of(&screen, CONFIRM_BUTTON);

    for event in [
        touch(TouchPhase::Started, 4, on_cancel),
        touch(TouchPhase::Started, 5, on_confirm),
        touch(TouchPhase::Cancelled, 5, on_confirm),
        touch(TouchPhase::Ended, 5, on_confirm),
    ] {
        assert_eq!(
            send(&mut dialogs, &event),
            DialogResponse::default(),
            "{event:?}"
        );
    }
    assert!(dialogs.is_open(), "other finger leaves finger 4 intact");
    assert_eq!(
        send(&mut dialogs, &touch(TouchPhase::Ended, 4, on_cancel)),
        answered(id, Answer::Cancelled)
    );
    assert!(!dialogs.is_open());
}

#[test]
fn non_primary_pointer_wheel_and_stray_releases_do_nothing() {
    let mut dialogs = Dialogs::new();
    dialogs
        .confirm(confirm(ConfirmStyle::Normal))
        .expect("queued");
    let on_button = center_of(&draw(&dialogs), CONFIRM_BUTTON);
    let card = *cards(&draw(&dialogs)).first().expect("a card");
    let nothing = [
        press(Point::new(card.x + 2.0, card.y + 2.0)),
        release(Point::new(card.x + 2.0, card.y + 2.0)),
        press(Point::new(5.0, 5.0)),
        release(Point::new(5.0, 5.0)),
        pointer(PointerAction::Pressed(Button::Secondary), on_button),
        pointer(PointerAction::Released(Button::Secondary), on_button),
        pointer(PointerAction::Pressed(Button::Middle), on_button),
        pointer(PointerAction::Released(Button::Middle), on_button),
        release(on_button),
        pointer(PointerAction::Moved, on_button),
        pointer(PointerAction::Left, on_button),
        Input::Wheel(WheelEvent {
            point: on_button,
            delta: WheelDelta::Lines { x: 0.0, y: 1.0 },
            modifiers: Modifiers::default(),
        }),
        touch(TouchPhase::Ended, 9, on_button),
        touch(TouchPhase::Cancelled, 9, on_button),
    ];
    for input in &nothing {
        assert_eq!(
            send(&mut dialogs, input),
            DialogResponse::default(),
            "{input:?}"
        );
    }
    assert!(dialogs.is_open(), "none of those closed the dialog");
}

#[test]
fn escape_cancels_even_after_moving_focus() {
    for style in [ConfirmStyle::Normal, ConfirmStyle::Destructive] {
        for moves in [vec![], vec![key(NamedKey::Tab)]] {
            let mut dialogs = Dialogs::new();
            let id = dialogs.confirm(confirm(style)).expect("queued");
            for move_key in &moves {
                assert_eq!(
                    send(&mut dialogs, move_key),
                    REDRAW,
                    "{style:?} {move_key:?}"
                );
            }
            assert_eq!(
                send(&mut dialogs, &key(NamedKey::Escape)),
                answered(id, Answer::Cancelled),
                "{style:?} after {moves:?}"
            );
        }
    }
}

#[test]
fn arrow_keys_are_directional_while_tab_wraps() {
    // On a destructive confirm, focus starts safely on Cancel.
    let mut destructive = Dialogs::new();
    let id = destructive
        .confirm(confirm(ConfirmStyle::Destructive))
        .expect("queued");
    assert_eq!(
        send(&mut destructive, &key(NamedKey::ArrowLeft)),
        DialogResponse::default(),
        "ArrowLeft on Cancel is a no-op and stays safely on Cancel"
    );
    assert_eq!(
        send(&mut destructive, &key(NamedKey::ArrowRight)),
        REDRAW,
        "ArrowRight moves focus to confirm"
    );
    assert_eq!(
        send(&mut destructive, &key(NamedKey::ArrowRight)),
        DialogResponse::default(),
        "ArrowRight again stays on confirm without redraw"
    );
    assert_eq!(
        send(&mut destructive, &key(NamedKey::ArrowLeft)),
        REDRAW,
        "ArrowLeft moves focus back to Cancel"
    );
    // Tab wraps in both directions.
    assert_eq!(send(&mut destructive, &key(NamedKey::Tab)), REDRAW);
    assert_eq!(send(&mut destructive, &key(NamedKey::Tab)), REDRAW);
    assert_eq!(
        send(&mut destructive, &key(NamedKey::Enter)),
        answered(id, Answer::Cancelled)
    );

    // On a normal confirm, focus starts on confirm.
    let mut normal = Dialogs::new();
    let id = normal
        .confirm(confirm(ConfirmStyle::Normal))
        .expect("queued");
    assert_eq!(
        send(&mut normal, &key(NamedKey::ArrowRight)),
        DialogResponse::default(),
        "ArrowRight on confirm is a no-op"
    );
    assert_eq!(send(&mut normal, &key(NamedKey::ArrowLeft)), REDRAW);
    assert_eq!(
        send(&mut normal, &key(NamedKey::ArrowLeft)),
        DialogResponse::default(),
        "ArrowLeft again stays on Cancel"
    );
    assert_eq!(
        send(&mut normal, &key(NamedKey::Enter)),
        answered(id, Answer::Cancelled)
    );
}

#[test]
fn enter_and_space_press_the_button_with_focus() {
    use ConfirmStyle::{Destructive, Normal};
    use NamedKey::{ArrowLeft, ArrowRight, Enter, Space, Tab};
    let cases: &[(ConfirmStyle, &[NamedKey], Answer)] = &[
        (Normal, &[Enter], Answer::Confirmed),
        (Normal, &[Space], Answer::Confirmed),
        (Normal, &[Tab, Enter], Answer::Cancelled),
        (Normal, &[ArrowLeft, Enter], Answer::Cancelled),
        (Destructive, &[Enter], Answer::Cancelled),
        (Destructive, &[Space], Answer::Cancelled),
        (Destructive, &[Tab, Enter], Answer::Confirmed),
        (Destructive, &[ArrowRight, Enter], Answer::Confirmed),
        (
            Destructive,
            &[ArrowRight, ArrowLeft, Enter],
            Answer::Cancelled,
        ),
    ];
    for &(style, keys, answer) in cases {
        let mut dialogs = Dialogs::new();
        let id = dialogs.confirm(confirm(style)).expect("queued");
        let (&last, moves) = keys.split_last().expect("a key");
        for &move_key in moves {
            assert_eq!(
                send(&mut dialogs, &key(move_key)),
                REDRAW,
                "{style:?} {move_key:?} moves focus"
            );
        }
        assert_eq!(
            send(&mut dialogs, &key(last)),
            answered(id, answer),
            "{style:?} {keys:?}"
        );
    }
}

#[test]
fn a_held_released_or_chorded_key_does_nothing() {
    let cmd_opt = Modifiers {
        alt: true,
        meta: true,
        ..Modifiers::NONE
    };
    let nothing = [
        key_with(NamedKey::Enter, KeyState::Repeated, Modifiers::NONE),
        key_with(NamedKey::Enter, KeyState::Released, Modifiers::NONE),
        key_with(NamedKey::Escape, KeyState::Repeated, Modifiers::NONE),
        key_with(NamedKey::Escape, KeyState::Released, Modifiers::NONE),
        key_with(NamedKey::Escape, KeyState::Pressed, Modifiers::CONTROL),
        key_with(NamedKey::Escape, KeyState::Pressed, Modifiers::ALT),
        key_with(NamedKey::Escape, KeyState::Pressed, Modifiers::META),
        key_with(NamedKey::Escape, KeyState::Pressed, cmd_opt),
        key_with(NamedKey::Enter, KeyState::Pressed, Modifiers::CONTROL),
        key_with(NamedKey::Enter, KeyState::Pressed, Modifiers::ALT),
        key_with(NamedKey::Space, KeyState::Pressed, Modifiers::META),
        key_with(NamedKey::Tab, KeyState::Pressed, Modifiers::CONTROL),
        key_with(NamedKey::ArrowLeft, KeyState::Pressed, Modifiers::ALT),
        key_with(NamedKey::ArrowRight, KeyState::Pressed, Modifiers::META),
        key_with(NamedKey::ArrowDown, KeyState::Pressed, Modifiers::NONE),
        Input::Key(KeyEvent {
            key: Key::Character("y".into()),
            unmodified: Key::Character("y".into()),
            state: KeyState::Pressed,
            modifiers: Modifiers::NONE,
        }),
        Input::Key(KeyEvent {
            key: Key::Other,
            unmodified: Key::Other,
            state: KeyState::Pressed,
            modifiers: Modifiers::NONE,
        }),
    ];
    let mut dialogs = Dialogs::new();
    dialogs
        .confirm(confirm(ConfirmStyle::Normal))
        .expect("queued");
    for input in &nothing {
        assert_eq!(
            send(&mut dialogs, input),
            DialogResponse::default(),
            "{input:?}"
        );
    }
    // Shift+Tab moves focus back, as Tab does forward.
    assert_eq!(
        send(
            &mut dialogs,
            &key_with(NamedKey::Tab, KeyState::Pressed, Modifiers::SHIFT)
        ),
        REDRAW
    );
}

#[test]
fn chorded_escape_never_dismisses_an_unread_message() {
    let mut message = Dialogs::new();
    message.message("Unread warning").expect("queued");
    let cmd_opt = Modifiers {
        alt: true,
        meta: true,
        ..Modifiers::NONE
    };
    for modifiers in [Modifiers::CONTROL, Modifiers::ALT, Modifiers::META, cmd_opt] {
        assert_eq!(
            send(
                &mut message,
                &key_with(NamedKey::Escape, KeyState::Pressed, modifiers)
            ),
            DialogResponse::default(),
            "chorded Escape {modifiers:?}"
        );
    }
    assert!(
        message.is_open(),
        "message stayed open after chorded Escape"
    );
}

#[test]
fn messages_in_a_row_show_together_and_ok_dismisses_those_shown() {
    let mut dialogs = Dialogs::new();
    for n in 0..=Dialogs::MAX_SHOWN {
        dialogs
            .message(format!("Skipped plugin {n}"))
            .expect("queued");
    }
    let id = dialogs
        .confirm(confirm(ConfirmStyle::Normal))
        .expect("queued");
    dialogs.message("After the confirm").expect("queued");

    let mut shown: Vec<String> = (0..Dialogs::MAX_SHOWN)
        .map(|n| format!("Skipped plugin {n}"))
        .collect();
    shown.push("OK".into());
    assert_eq!(texts(&draw(&dialogs)), shown);
    assert_eq!(controls(&draw(&dialogs)), [OK_BUTTON]);
    assert_eq!(click(&mut dialogs, OK_BUTTON), REDRAW);

    let last = format!("Skipped plugin {}", Dialogs::MAX_SHOWN);
    assert_eq!(texts(&draw(&dialogs)), [last.as_str(), "OK"]);
    // A message has one button, so Tab and arrows have nowhere to go.
    for nav in [NamedKey::Tab, NamedKey::ArrowLeft, NamedKey::ArrowRight] {
        assert_eq!(
            send(&mut dialogs, &key(nav)),
            DialogResponse::default(),
            "{nav:?} on message"
        );
    }
    assert_eq!(send(&mut dialogs, &key(NamedKey::Enter)), REDRAW);

    // The confirm sits between the messages and shows alone.
    assert_eq!(
        texts(&draw(&dialogs)).first(),
        Some(&"Overwrite workspace?")
    );
    assert_eq!(
        send(&mut dialogs, &key(NamedKey::Enter)),
        answered(id, Answer::Confirmed)
    );

    // The message after the confirm shows next.
    assert_eq!(texts(&draw(&dialogs)), ["After the confirm", "OK"]);
    assert_eq!(send(&mut dialogs, &key(NamedKey::Space)), REDRAW);
    assert!(!dialogs.is_open(), "every dialog answered or dismissed");
}

#[test]
fn escape_dismisses_messages_and_focus_starts_afresh_on_the_next_dialog() {
    let mut dialogs = Dialogs::new();
    let first = dialogs
        .confirm(confirm(ConfirmStyle::Normal))
        .expect("queued");
    dialogs.message("Saved").expect("queued");
    let second = dialogs
        .confirm(confirm(ConfirmStyle::Normal))
        .expect("queued");
    assert_eq!(send(&mut dialogs, &key(NamedKey::Tab)), REDRAW);
    assert_eq!(
        send(&mut dialogs, &key(NamedKey::Enter)),
        answered(first, Answer::Cancelled)
    );
    assert_eq!(texts(&draw(&dialogs)), ["Saved", "OK"]);
    assert_eq!(send(&mut dialogs, &key(NamedKey::Escape)), REDRAW);
    // The Tab in the first confirm doesn't carry over to the second.
    assert_eq!(
        send(&mut dialogs, &key(NamedKey::Enter)),
        answered(second, Answer::Confirmed)
    );
}

#[test]
fn wide_button_labels_stack_vertically_inside_the_dialog_card() {
    let gap = Theme::default().length(LengthToken::MediumSpace);
    let padding = Theme::default().length(LengthToken::LargeSpace);

    // Two 24-character 'W' labels overflow a 400 px row, so they stack vertically and fit.
    let wide_label = "W".repeat(Confirm::MAX_LABEL);
    let mut wide = Dialogs::new();
    let wide_id = wide
        .confirm(Confirm {
            title: "Confirm wide labels?".into(),
            detail: String::new(),
            action: wide_label.clone(),
            cancel: wide_label,
            style: ConfirmStyle::Destructive,
        })
        .expect("queued");
    let screen = draw(&wide);
    assert_eq!(controls(&screen), [CANCEL_BUTTON, CONFIRM_BUTTON]);
    let card = *cards(&screen).first().expect("a card");
    assert!((card.width - MAX_WIDTH).abs() < 0.01, "{card:?}");
    let cancel = rect_of(&screen, CANCEL_BUTTON);
    let action = rect_of(&screen, CONFIRM_BUTTON);
    assert!(
        (action.y - (cancel.y + cancel.height + gap)).abs() < 0.01,
        "stacked buttons sit MediumSpace apart: {cancel:?} {action:?}"
    );
    for (name, rect) in [("Cancel", cancel), ("Action", action)] {
        assert!(rect.x >= card.x + padding - 0.01, "{name}: {rect:?}");
        assert!(
            (rect.x + rect.width - (card.x + card.width - padding)).abs() < 0.01,
            "{name} flush right: {rect:?} {card:?}"
        );
    }
    assert!(
        (action.y + action.height - (card.y + card.height - padding)).abs() < 0.01,
        "bottom button flush bottom: {action:?} {card:?}"
    );
    let focus_width = Theme::default().length(LengthToken::FocusWidth);
    assert!(round(
        &outlined(&screen, ColorToken::Focus),
        cancel,
        focus_width
    ));
    assert_eq!(
        click(&mut wide, CONFIRM_BUTTON),
        answered(wide_id, Answer::Confirmed)
    );
}

#[test]
fn stacked_buttons_start_at_zero_with_no_leading_gap() {
    let label = chars(Confirm::MAX_LABEL);
    let specs = [
        (
            CANCEL_BUTTON,
            label.as_str(),
            achart_ui::ButtonKind::Secondary,
        ),
        (
            CONFIRM_BUTTON,
            label.as_str(),
            achart_ui::ButtonKind::Primary,
        ),
    ];
    let stacked = super::lay_buttons(&Theme::default(), &Halves, &specs, 200.0, CANCEL_BUTTON);
    assert!(!stacked.overflows);
    let (_, first) = stacked.controls.first().copied().expect("first button");
    assert!(
        first.y.abs() < 0.01,
        "no leading gap above first button: {first:?}"
    );
}

#[test]
fn large_text_scale_stacks_overflowing_buttons_and_stays_clickable() {
    let gap = Theme::default().length(LengthToken::MediumSpace);
    for scale in ["1.5", "2.0"] {
        let theme = theme_with_text_scale(scale);
        let mut dialogs = Dialogs::new();
        let id = dialogs
            .confirm(Confirm {
                title: "Discard unsaved edits?".into(),
                detail: "Your latest layout changes haven't been saved.".into(),
                action: "Discard unsaved edits".into(),
                cancel: "Keep editing workspace".into(),
                style: ConfirmStyle::Destructive,
            })
            .expect("queued");
        let screen = dialogs.draw(&theme, window(), measure());
        assert_eq!(
            controls(&screen),
            [CANCEL_BUTTON, CONFIRM_BUTTON],
            "TextScale {scale} fits and renders both buttons"
        );
        let card = *cards(&screen).first().expect("a card");
        assert!(
            card.width <= MAX_WIDTH + 0.01,
            "TextScale {scale}: {card:?}"
        );
        let cancel = rect_of(&screen, CANCEL_BUTTON);
        let action = rect_of(&screen, CONFIRM_BUTTON);
        assert!(
            action.y >= cancel.y + cancel.height + gap - 0.01,
            "TextScale {scale} stacks overflowing buttons: {cancel:?} {action:?}"
        );
        assert_eq!(
            click_with(&mut dialogs, &theme, window(), measure(), CONFIRM_BUTTON),
            answered(id, Answer::Confirmed),
            "TextScale {scale} confirm button is clickable"
        );
    }

    // If even one stacked button overflows a narrow window while the other fits, it's too small.
    let mut asymmetric = Dialogs::new();
    asymmetric
        .confirm(Confirm {
            title: "Go?".into(),
            detail: String::new(),
            action: "OK".into(),
            cancel: "W".repeat(Confirm::MAX_LABEL),
            style: ConfirmStyle::Normal,
        })
        .expect("queued");
    assert!(
        asymmetric
            .draw(&Theme::default(), LogicalSize::new(260, 600), measure())
            .controls
            .is_empty(),
        "a single button wider than the card still overflows"
    );
}

#[test]
fn a_window_too_small_shows_a_readable_note_on_surface3() {
    let mut dialogs = Dialogs::new();
    dialogs
        .confirm(confirm(ConfirmStyle::Destructive))
        .expect("queued");
    let theme = Theme::default();
    let margin = theme.length(LengthToken::LargeSpace);
    let note_text = "Make the window larger to see this";
    let screen = dialogs.draw(&theme, LogicalSize::new(800, 60), &Halves);
    assert!(screen.controls.is_empty(), "no buttons in a tiny window");
    assert_eq!(texts(&screen), [note_text]);
    assert_eq!(filled(&screen, ColorToken::Scrim).len(), 1);
    let card = Rect {
        x: 0.0,
        y: 0.0,
        width: 800.0,
        height: 12.0 + 2.0 * margin,
    };
    assert_eq!(cards(&screen), vec![card]);
    assert_eq!(outlined(&screen, ColorToken::Divider), [card]);
    // With Halves, 12 px text has ascent 9 px, so baseline sits at top + 9 inside card.
    let origin = *text_origins(&screen, note_text).first().expect("note");
    assert!((origin.x - margin).abs() < 0.01, "{origin:?}");
    assert!((origin.y - (margin + 9.0)).abs() < 0.01, "{origin:?}");
    assert!(origin.y >= card.y && origin.y <= card.y + card.height);

    // Shorter than note + margins: card clamps to window height and note centres inside card.
    let shorter = dialogs.draw(&theme, LogicalSize::new(800, 20), &Halves);
    let short_card = Rect {
        x: 0.0,
        y: 0.0,
        width: 800.0,
        height: 20.0,
    };
    assert_eq!(cards(&shorter), vec![short_card]);
    let short_origin = *text_origins(&shorter, note_text).first().expect("note");
    assert!((short_origin.y - 13.0).abs() < 0.01, "{short_origin:?}");
    assert!(short_origin.y >= short_card.y && short_origin.y <= short_card.y + short_card.height);

    // Shorter than a single line: top clamps at 0 instead of going negative.
    let tiny = dialogs.draw(&theme, LogicalSize::new(800, 8), &Halves);
    let tiny_origin = *text_origins(&tiny, note_text).first().expect("note");
    assert!((tiny_origin.y - 9.0).abs() < 0.01, "{tiny_origin:?}");
    assert!(
        dialogs
            .draw(&theme, LogicalSize::new(0, 0), &Halves)
            .controls
            .is_empty(),
        "zero-size window"
    );
}

#[test]
fn only_escape_answers_in_a_window_too_small_and_tab_leaves_focus_alone() {
    let mut dialogs = Dialogs::new();
    let id = dialogs
        .confirm(confirm(ConfirmStyle::Destructive))
        .expect("queued");
    let theme = Theme::default();
    let small = LogicalSize::new(800, 60);
    for input in [
        key(NamedKey::Enter),
        key(NamedKey::Space),
        key(NamedKey::Tab),
        key(NamedKey::ArrowLeft),
        key(NamedKey::ArrowRight),
        press(Point::new(400.0, 30.0)),
        release(Point::new(400.0, 30.0)),
    ] {
        assert_eq!(
            dialogs.input(&input, &theme, small, &Halves),
            DialogResponse::default(),
            "{input:?}"
        );
    }
    let full = dialogs.draw(&theme, window(), &Halves);
    let focus_width = theme.length(LengthToken::FocusWidth);
    assert!(
        round(
            &outlined(&full, ColorToken::Focus),
            rect_of(&full, CANCEL_BUTTON),
            focus_width
        ),
        "focus stayed on Cancel while the dialog was too small"
    );
    assert_eq!(
        dialogs.input(&key(NamedKey::Escape), &theme, small, &Halves),
        answered(id, Answer::Cancelled)
    );
}

#[test]
fn exact_height_and_button_width_fit_and_one_pixel_less_is_too_small() {
    let theme = Theme::default();
    let margin = theme.length(LengthToken::LargeSpace);
    let mut dialogs = Dialogs::new();
    dialogs.message("Hi").expect("queued");
    // With Halves: card height is 12 (text) + 8 (gap) + 28 (OK) + 32 (padding) = 80 px.
    // Needed window height is 80 + 2 * 16 = 112 px.
    let fit_height = dialogs.draw(&theme, LogicalSize::new(400, 112), &Halves);
    assert_eq!(controls(&fit_height), [OK_BUTTON], "exact height fits");
    let too_short = dialogs.draw(&theme, LogicalSize::new(400, 111), &Halves);
    assert!(too_short.controls.is_empty(), "a pixel shorter overflows");

    // Wide buttons stack to fit a medium-narrow window, and overflow when even one won't fit.
    let mut wide = Dialogs::new();
    wide.confirm(Confirm {
        title: "Go?".into(),
        detail: String::new(),
        action: chars(Confirm::MAX_LABEL),
        cancel: chars(Confirm::MAX_LABEL),
        style: ConfirmStyle::Normal,
    })
    .expect("queued");
    assert_eq!(
        controls(&wide.draw(&theme, LogicalSize::new(260, 600), measure())).len(),
        2,
        "260 px window stacks both 24-x buttons"
    );
    assert!(
        wide.draw(&theme, LogicalSize::new(180, 600), measure())
            .controls
            .is_empty(),
        "single button wider than 180 px window overflows"
    );
    assert_eq!(controls(&draw(&wide)).len(), 2, "wide window fits both");

    // Exact slack boundary on button width: without a gap-bearing Fill, "OK" with Halves is
    // 12 (label) + 16 (padding) = 28 px.
    let ok = [(OK_BUTTON, "OK", achart_ui::ButtonKind::Primary)];
    let min_right = 28.0_f32;
    let mut width = min_right - SLACK;
    while width + SLACK > min_right {
        width = width.next_down();
    }
    while width + SLACK < min_right {
        width = width.next_up();
    }
    let exact = super::lay_buttons(&theme, &Halves, &ok, width, OK_BUTTON);
    assert!(!exact.overflows, "right edge exactly at width + SLACK fits");
    let (_, ok_rect) = exact.controls.first().copied().expect("OK button");
    assert!(
        ok_rect.x >= 0.0,
        "align_right clamps negative slack shift to 0: {ok_rect:?}"
    );
    let over = super::lay_buttons(&theme, &Halves, &ok, width.next_down(), OK_BUTTON);
    assert!(over.overflows, "past width + SLACK overflows");

    // Window width smaller than 4 * margin clamps inner width to 0 and overflows cleanly.
    let tiny = dialogs.draw(&theme, LogicalSize::new(40, 200), &Halves);
    assert!(
        tiny.controls.is_empty(),
        "narrower than margins + padding ({margin})"
    );
}

#[test]
fn lay_reserves_both_focus_ring_insets_without_widening_content() {
    let theme = Theme::default();
    let tree = achart_ui::Widget::text("abcdefghij klmnopqrst");
    let one_line = super::lay(&theme, &Halves, &tree, 126.0, None);
    let wrapped = super::lay(&theme, &Halves, &tree, 125.0, None);
    assert!(
        wrapped.height > one_line.height,
        "126 px fits two 10-char words on one line ({}), while 125 px wraps ({})",
        one_line.height,
        wrapped.height
    );
}
