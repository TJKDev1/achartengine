use achart_abi::{
    Response, encode_create, encode_drag, encode_draw, encode_init_catalog, encode_init_palette,
    encode_outputs_for,
};
use achart_core::Timestamp;
use achart_draw::Point;
use achart_tools::{Drag, Look, Part, Tool, ToolError, Trendline};
use achart_view::{Frame, LinearScale, Span, TimeScale, XScale, YScale};

use super::answer_tool;

fn frame() -> Frame {
    Frame {
        x: XScale::Time(
            TimeScale::new(Timestamp(0), Timestamp(1_000), Span::new(0.0, 100.0)).unwrap(),
        ),
        y: YScale::Linear(LinearScale::new(Span::new(0.0, 10.0), Span::new(50.0, 0.0)).unwrap()),
    }
}

fn answer(request: &[u8]) -> Response {
    Response::decode(&answer_tool(&Trendline, request)).unwrap()
}

#[test]
fn each_call_answers_with_what_the_tool_returns() {
    let frame = frame();
    let at = Point::new(10.0, 20.0);
    let created = Trendline.create(at, &frame).unwrap();
    assert_eq!(
        answer(&encode_create(at, &frame).unwrap()),
        Response::Created(created.clone()),
        "create"
    );

    let drag = Drag {
        part: Part::Handle(1),
        from: at,
        to: Point::new(60.0, 5.0),
    };
    let dragged = Trendline.drag(&created.state, drag, &frame).unwrap();
    assert_eq!(
        answer(&encode_drag(&created.state, &drag, &frame).unwrap()),
        Response::Dragged(dragged.clone()),
        "drag"
    );

    for look in [Look::Plain, Look::Selected] {
        let drawn = Trendline.draw(&dragged, &frame, look).unwrap();
        assert_eq!(
            answer(&encode_draw(&dragged, &frame, look).unwrap()),
            Response::Drawn(drawn),
            "draw {look:?}"
        );
    }
}

#[test]
fn a_tool_error_is_an_error_response_with_its_message() {
    let frame = frame();
    let state = Trendline
        .create(Point::new(0.0, 0.0), &frame)
        .unwrap()
        .state;
    let drag = Drag {
        part: Part::Handle(2),
        from: Point::new(0.0, 0.0),
        to: Point::new(1.0, 1.0),
    };
    assert_eq!(
        answer(&encode_drag(&state, &drag, &frame).unwrap()),
        Response::Error(ToolError::NoSuchPart(Part::Handle(2)).to_string()),
        "a third handle"
    );
    assert_eq!(
        answer(&encode_draw(&[0xc0], &frame, Look::Plain).unwrap()),
        Response::Error(
            Trendline
                .draw(&[0xc0], &frame, Look::Plain)
                .unwrap_err()
                .to_string()
        ),
        "a state that isn't a trendline's"
    );
}

#[test]
fn a_tool_refuses_the_compute_messages_and_bytes_that_dont_decode() {
    assert_eq!(
        answer(&encode_outputs_for(&[]).unwrap()),
        Response::Error("a tool plugin answers only Create, Drag and Draw".into()),
        "outputs for"
    );
    assert_eq!(
        answer(&encode_init_catalog(&[0x80]).unwrap()),
        Response::Error("a tool plugin answers only Create, Drag and Draw".into()),
        "a catalog's init"
    );
    assert_eq!(
        answer(&encode_init_palette(&[0x80]).unwrap()),
        Response::Error("a tool plugin answers only Create, Drag and Draw".into()),
        "a palette's init"
    );
    let Response::Error(message) = answer(&[0xc1]) else {
        panic!("an error for bytes that aren't a request");
    };
    assert!(
        message.starts_with("couldn't decode the request"),
        "{message}"
    );
}

#[test]
fn a_tool_refuses_the_series_messages() {
    for request in [
        achart_abi::encode_bind(&[0x80]).unwrap(),
        achart_abi::encode_feed::<Vec<achart_core::Change>>(&[]).unwrap(),
        achart_abi::encode_draw_series(&[0x80], &frame()).unwrap(),
    ] {
        assert_eq!(
            answer(&request),
            Response::Error("a tool plugin answers only Create, Drag and Draw".into())
        );
    }
}
