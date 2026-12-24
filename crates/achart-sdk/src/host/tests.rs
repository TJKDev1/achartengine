use core::marker::PhantomData;

use std::cell::RefCell;
use std::rc::Rc;

use achart_abi::orders::EncodedOrder;
use achart_abi::palette::Scope;
use achart_abi::shell::ShellCall;
use achart_abi::{CallResult, CallValue, HostRequest, HostResponse, LogLevel};
use achart_core::{ChartId, WindowId};
use achart_draw::text::{Metrics, Run};
use achart_draw::theme::{FontToken, WeightToken};
use achart_draw::{Font, Rect, Weight};
use achart_view::{Direction, Place};

use super::{
    ErrorKind, HostError, HttpMethod, SecretPlace, SecretUse, SocketEvent, Token, bus, command,
    log, measure_text, net, order, results, service, shell, storage, with_native_host,
};

/// A token for call `id`, as `start` makes when the host answers Pending. Each test runs on
/// its own thread, so each has its own results.
fn token<T>(id: u64) -> Token<T> {
    results::wait_for(id, results::Kind::Once);
    Token {
        id,
        value: PhantomData,
    }
}

fn ok<T: CallValue>(id: u64, value: &T) -> CallResult {
    CallResult {
        id,
        outcome: Ok(value.encode().unwrap()),
    }
}

fn failed(message: &str) -> HostError {
    HostError {
        kind: ErrorKind::Failed,
        message: message.into(),
    }
}

#[test]
fn a_token_takes_its_result_once_it_arrives_and_only_once() {
    let mut get = token::<Option<Vec<u8>>>(3);
    let mut keys = token::<Vec<String>>(4);
    assert_eq!(get.take(), None, "nothing arrived yet");
    let arrived = [
        ok(4, &vec![String::from("a")]),
        CallResult {
            id: 3,
            outcome: Err(failed("the disk is full")),
        },
    ];
    assert_eq!(results::arrive(arrived.to_vec()), Ok(()));
    assert_eq!(
        get.take(),
        Some(Err(failed("the disk is full"))),
        "a failed call"
    );
    assert_eq!(get.take(), None, "taken already");
    assert_eq!(keys.take(), Some(Ok(vec![String::from("a")])), "the value");
}

#[test]
fn a_value_that_doesnt_decode_is_malformed() {
    let mut get = token::<Option<Vec<u8>>>(0);
    results::arrive(vec![ok(0, &vec![String::from("a")])]).unwrap();
    assert_eq!(
        get.take(),
        Some(Err(HostError {
            kind: ErrorKind::Malformed,
            message: "couldn't decode the call's value: \
                      expected a stored value: a bin or nil at byte 0"
                .into(),
        }))
    );
}

#[test]
fn a_result_for_no_waiting_call_is_refused() {
    assert_eq!(
        results::arrive(vec![ok(4, &())]),
        Err("no host call is waiting for result 4".into()),
        "never pending"
    );
    let _token = token::<()>(5);
    results::arrive(vec![ok(5, &())]).unwrap();
    assert_eq!(
        results::arrive(vec![ok(5, &())]),
        Err("result 5 came twice".into()),
        "arrived already"
    );
}

#[test]
fn a_dropped_token_throws_its_result_away() {
    // Natively the host can't be told to forget the call, so its result still comes.
    drop(token::<()>(1));
    assert_eq!(
        results::arrive(vec![ok(1, &())]),
        Ok(()),
        "the result of a dropped token is expected"
    );
    assert_eq!(results::take(1), None, "and thrown away");
    assert_eq!(
        results::arrive(vec![ok(1, &())]),
        Err("no host call is waiting for result 1".into()),
        "once"
    );
    let dropped_late = token::<()>(2);
    results::arrive(vec![ok(2, &())]).unwrap();
    drop(dropped_late);
    assert_eq!(
        results::take(2),
        None,
        "an arrived result goes with its token"
    );
    assert_eq!(
        results::arrive(vec![ok(2, &())]),
        Err("no host call is waiting for result 2".into()),
        "a dropped token whose result already arrived isn't abandoned"
    );
}

#[test]
fn natively_storage_calls_fail() {
    let no_host = failed("there's no host when a plugin runs natively");
    assert_eq!(storage::get("a").unwrap_err(), no_host);
    assert_eq!(storage::set("a", &[1]).unwrap_err(), no_host);
    assert_eq!(storage::delete("a").unwrap_err(), no_host);
    assert_eq!(storage::keys().unwrap_err(), no_host);
    assert_eq!(storage::claim("a").unwrap_err(), no_host);
}

#[test]
fn natively_net_calls_fail() {
    let no_host = failed("there's no host when a plugin runs natively");
    assert_eq!(net::get("https://example.com/").unwrap_err(), no_host);
    assert_eq!(
        net::request(
            HttpMethod::Post,
            "https://example.com/",
            &[("a", "b")],
            b"x"
        )
        .unwrap_err(),
        no_host
    );
}

/// A connection for connect call `id`, as `connect` makes when the host answers Pending.
fn connection(id: u64) -> net::Connection {
    results::wait_for(id, net::EVENTS);
    net::Connection::waiting_for(id)
}

fn text(id: u64, text: &str) -> CallResult {
    ok(id, &SocketEvent::Text(text.into()))
}

fn closed(id: u64) -> CallResult {
    ok(
        id,
        &SocketEvent::Closed {
            code: 1000,
            reason: String::new(),
        },
    )
}

#[test]
fn a_connection_reads_its_events_in_order_until_the_last() {
    let mut feed = connection(0);
    assert_eq!(feed.next_event(), None, "nothing arrived yet");
    let opened = SocketEvent::Opened {
        protocol: String::from("v1"),
    };
    results::arrive(vec![ok(0, &opened), text(0, "a")]).unwrap();
    results::arrive(vec![text(0, "b"), closed(0)]).unwrap();
    assert_eq!(feed.next_event(), Some(Ok(opened)));
    assert_eq!(feed.next_event(), Some(Ok(SocketEvent::Text("a".into()))));
    assert_eq!(feed.next_event(), Some(Ok(SocketEvent::Text("b".into()))));
    assert!(!feed.has_ended());
    assert!(matches!(
        feed.next_event(),
        Some(Ok(SocketEvent::Closed { .. }))
    ));
    assert!(feed.has_ended());
    assert_eq!(feed.next_event(), None, "nothing after the last");
}

#[test]
fn a_failure_ends_a_connection() {
    let mut feed = connection(1);
    results::arrive(vec![CallResult {
        id: 1,
        outcome: Err(failed("refused")),
    }])
    .unwrap();
    assert_eq!(feed.next_event(), Some(Err(failed("refused"))));
    assert!(feed.has_ended());
}

#[test]
fn an_event_that_doesnt_decode_is_malformed_and_ends_the_connection() {
    let mut feed = connection(2);
    results::arrive(vec![ok(2, &())]).unwrap();
    assert_eq!(
        feed.next_event()
            .map(|event| event.map_err(|error| error.kind)),
        Some(Err(ErrorKind::Malformed))
    );
    assert!(feed.has_ended());
}

#[test]
fn a_result_after_a_connections_last_is_refused() {
    let _feed = connection(3);
    results::arrive(vec![closed(3)]).unwrap();
    assert_eq!(
        results::arrive(vec![text(3, "late")]),
        Err("no host call is waiting for result 3".into())
    );
}

#[test]
fn a_dropped_connection_throws_its_events_away_until_the_last() {
    // Natively the host can't be told to forget the call, so its events still come.
    drop(connection(4));
    results::arrive(vec![text(4, "a"), text(4, "b")]).unwrap();
    assert_eq!(results::take_event(4), None, "thrown away as they arrive");
    results::arrive(vec![closed(4)]).unwrap();
    assert_eq!(
        results::arrive(vec![text(4, "c")]),
        Err("no host call is waiting for result 4".into()),
        "nothing is expected after the last"
    );
    let mut ended = connection(5);
    results::arrive(vec![closed(5)]).unwrap();
    assert!(ended.next_event().is_some());
    drop(ended);
    assert_eq!(
        results::arrive(vec![text(5, "late")]),
        Err("no host call is waiting for result 5".into()),
        "a connection that had ended isn't thrown away"
    );
}

#[test]
fn natively_connections_fail() {
    let no_host = failed("there's no host when a plugin runs natively");
    assert_eq!(
        net::connect("wss://example.com/", &["v1"]).unwrap_err(),
        no_host
    );
    let feed = connection(6);
    assert_eq!(feed.send_text("a"), Err(no_host.clone()));
    assert_eq!(feed.send_binary(&[1]), Err(no_host));
}

#[test]
fn a_connection_shows_its_call() {
    let feed = connection(7);
    assert_eq!(format!("{feed:?}"), "Connection { id: 7, ended: false }");
}

/// An event stream for event stream call `id`, as `event_stream` makes when the host answers
/// Pending.
fn event_stream(id: u64) -> net::EventStream {
    results::wait_for(id, net::EVENTS);
    net::EventStream::waiting_for(id)
}

#[test]
fn an_event_stream_reads_its_events_until_the_last() {
    let mut feed = event_stream(10);
    assert_eq!(feed.next_event(), None, "nothing arrived yet");
    let quote = SocketEvent::ServerEvent {
        event: "quote".into(),
        data: "1".into(),
        id: "7".into(),
    };
    results::arrive(vec![ok(10, &quote), closed(10)]).unwrap();
    assert_eq!(feed.next_event(), Some(Ok(quote)));
    assert!(!feed.has_ended());
    assert!(matches!(
        feed.next_event(),
        Some(Ok(SocketEvent::Closed { .. }))
    ));
    assert!(feed.has_ended());
    assert_eq!(feed.next_event(), None, "nothing after the last");
}

#[test]
fn a_dropped_event_stream_throws_its_events_away() {
    drop(event_stream(11));
    results::arrive(vec![text(11, "a")]).unwrap();
    assert_eq!(results::take_event(11), None, "thrown away as it arrives");
}

#[test]
fn natively_event_streams_fail() {
    assert_eq!(
        net::event_stream("https://example.com/", &[("a", "b")]).unwrap_err(),
        failed("there's no host when a plugin runs natively")
    );
}

#[test]
fn natively_calls_with_secrets_fail() {
    let no_host = failed("there's no host when a plugin runs natively");
    let secrets = [SecretUse::Insert {
        secret: "api-key",
        place: SecretPlace::Header("x-api-key"),
    }];
    let url = "https://example.com/";
    assert_eq!(
        net::request_with_secrets(HttpMethod::Get, url, &[], &[], &secrets).unwrap_err(),
        no_host
    );
    assert_eq!(
        net::event_stream_with_secrets(url, &[], &secrets).unwrap_err(),
        no_host
    );
    assert_eq!(
        net::connect_with_secrets("wss://example.com/", &[], &secrets).unwrap_err(),
        no_host
    );
    let feed = connection(7);
    assert_eq!(
        feed.send_text_with_secrets("$K", &secrets),
        Err(no_host.clone())
    );
    assert_eq!(feed.send_binary_with_secrets(b"$K", &secrets), Err(no_host));
}

#[test]
fn an_event_stream_shows_its_call() {
    let feed = event_stream(12);
    assert_eq!(format!("{feed:?}"), "EventStream { id: 12, ended: false }");
}

#[test]
fn a_token_shows_its_call() {
    let get = token::<()>(9);
    assert_eq!(format!("{get:?}"), "Token { id: 9, .. }");
}

/// A subscription for subscribe call `id`, as `subscribe` makes when the host answers Pending.
fn subscription(id: u64) -> bus::Subscription {
    results::wait_for(id, results::SUBSCRIPTION);
    bus::Subscription::waiting_for(id)
}

#[test]
fn a_subscription_reads_its_messages_until_a_failure() {
    let mut alerts = subscription(20);
    assert_eq!(alerts.next_message(), None, "nothing arrived yet");
    // A message that happens to read as a Closed event doesn't end a subscription.
    let looks_closed = closed(20).outcome.unwrap();
    results::arrive(vec![ok(20, &vec![1_u8]), ok(20, &looks_closed)]).unwrap();
    assert_eq!(alerts.next_message(), Some(Ok(vec![1])));
    assert_eq!(alerts.next_message(), Some(Ok(looks_closed)));
    assert!(!alerts.has_ended());
    results::arrive(vec![CallResult {
        id: 20,
        outcome: Err(failed("fell behind")),
    }])
    .unwrap();
    assert_eq!(alerts.next_message(), Some(Err(failed("fell behind"))));
    assert!(alerts.has_ended());
    assert_eq!(alerts.next_message(), None, "nothing after the failure");
    assert_eq!(
        results::arrive(vec![ok(20, &vec![2_u8])]),
        Err("no host call is waiting for result 20".into())
    );
}

#[test]
fn a_message_that_doesnt_decode_is_malformed_and_ends_the_subscription() {
    let mut alerts = subscription(21);
    results::arrive(vec![ok(21, &())]).unwrap();
    assert_eq!(
        alerts
            .next_message()
            .map(|message| message.map_err(|error| error.kind)),
        Some(Err(ErrorKind::Malformed))
    );
    assert!(alerts.has_ended());
    // Natively the host can't be told to forget the call, so its later messages are thrown
    // away as they arrive instead of piling up.
    results::arrive(vec![ok(21, &vec![1_u8])]).unwrap();
    assert_eq!(results::take_event(21), None);
}

#[test]
fn a_dropped_subscription_throws_its_messages_away() {
    // Natively the host can't be told to forget the call, so its messages still come.
    drop(subscription(22));
    results::arrive(vec![ok(22, &vec![1_u8])]).unwrap();
    assert_eq!(results::take_event(22), None, "thrown away as they arrive");
    results::arrive(vec![ok(22, &vec![2_u8])]).unwrap();
}

#[test]
fn natively_bus_calls_fail() {
    let no_host = failed("there's no host when a plugin runs natively");
    assert_eq!(bus::publish("alert", &[]), Err(no_host.clone()));
    let alert = bus::Alert {
        time: achart_core::Timestamp(0),
        text: String::new(),
    };
    assert_eq!(bus::publish_alert(&alert), Err(no_host.clone()));
    assert_eq!(bus::subscribe("alert").unwrap_err(), no_host);
    let crosshair = bus::Crosshair {
        source: "pane".into(),
        group: None,
        at: None,
    };
    assert_eq!(bus::publish_message(&crosshair), Err(no_host.clone()));
    assert_eq!(
        bus::subscribe_to::<bus::Crosshair>().unwrap_err(),
        no_host.clone()
    );
    assert_eq!(command::handle().unwrap_err(), no_host);
    assert_eq!(command::set_state("crosshair", true), Err(no_host));
}

/// The decoded messages of subscribe call `id`.
fn messages<M: bus::TopicMessage>(id: u64) -> bus::Messages<M> {
    results::wait_for(id, results::SUBSCRIPTION);
    bus::Messages::of(bus::Subscription::waiting_for(id))
}

#[test]
fn messages_decode_each_and_skip_one_that_doesnt() {
    let mut crosshairs = messages::<bus::Crosshair>(23);
    let moved = bus::Crosshair {
        source: "pane".into(),
        group: Some(1),
        at: Some(bus::CrosshairAt {
            time: achart_core::Timestamp(4),
            price: Some(1.5),
        }),
    };
    results::arrive(vec![
        ok(23, &vec![0xc0_u8]),
        ok(23, &bus::TopicMessage::encode(&moved).unwrap()),
    ])
    .unwrap();
    assert_eq!(
        crosshairs.next_message(),
        Some(Err(HostError {
            kind: ErrorKind::Malformed,
            message: "couldn't decode a message on crosshair.1: expected a crosshair: an array \
                      of 3 at byte 0"
                .into(),
        }))
    );
    assert!(!crosshairs.has_ended(), "another publisher's mistake");
    assert_eq!(crosshairs.next_message(), Some(Ok(moved)));
    assert_eq!(crosshairs.next_message(), None);
    results::arrive(vec![CallResult {
        id: 23,
        outcome: Err(failed("fell behind")),
    }])
    .unwrap();
    assert_eq!(crosshairs.next_message(), Some(Err(failed("fell behind"))));
    assert!(crosshairs.has_ended());
}

fn handling(id: u64) -> command::Handling {
    results::wait_for(id, results::SUBSCRIPTION);
    command::Handling::waiting_for(id)
}

#[test]
fn handling_reads_invocations_until_a_failure() {
    let mut commands = handling(40);
    assert!(commands.next_invocation().is_none(), "nothing arrived yet");
    let mark = command::Invocation {
        command: "mark".into(),
        point: Some(command::ChartPoint {
            time: achart_core::Timestamp(2),
            price: 10.0,
        }),
        arguments: None,
    };
    let parameterized = command::Invocation {
        command: "mark-at".into(),
        point: None,
        arguments: Some(achart_abi::Settings::new().with("period", 21_i64)),
    };
    results::arrive(vec![ok(40, &mark), ok(40, &parameterized)]).unwrap();
    assert_eq!(
        commands.next_invocation(),
        Some(Ok(mark)),
        "without arguments"
    );
    assert_eq!(
        commands.next_invocation(),
        Some(Ok(parameterized)),
        "with arguments"
    );
    assert!(!commands.has_ended(), "handling stays open");
    results::arrive(vec![ok(40, &())]).unwrap();
    assert_eq!(
        commands
            .next_invocation()
            .map(|invocation| invocation.map_err(|error| error.kind)),
        Some(Err(ErrorKind::Malformed)),
        "one that doesn't decode came from a broken host"
    );
    assert!(commands.has_ended(), "malformed invocation ends handling");
    assert_eq!(commands.next_invocation(), None, "none after end");
}

#[test]
fn a_dropped_handling_throws_its_invocations_away() {
    drop(handling(41));
    results::arrive(vec![ok(41, &vec![1_u8])]).unwrap();
    assert_eq!(results::take_event(41), None);
}

fn serving(id: u64) -> service::Serving {
    results::wait_for(id, results::SUBSCRIPTION);
    service::Serving::waiting_for(id)
}

#[test]
fn serving_reads_requests_until_a_failure() {
    let mut greeting = serving(30);
    assert!(greeting.next_request().is_none(), "nothing arrived yet");
    let request = service::ServiceRequest {
        id: 4,
        request: b"visitor".to_vec(),
    };
    results::arrive(vec![ok(30, &request)]).unwrap();
    assert_eq!(greeting.next_request(), Some(Ok(request)));
    assert!(!greeting.has_ended());
    results::arrive(vec![CallResult {
        id: 30,
        outcome: Err(failed("fell behind")),
    }])
    .unwrap();
    assert_eq!(greeting.next_request(), Some(Err(failed("fell behind"))));
    assert!(greeting.has_ended());
    assert_eq!(greeting.next_request(), None, "nothing after the failure");
}

#[test]
fn a_request_that_doesnt_decode_is_malformed_and_ends_the_serving() {
    let mut greeting = serving(31);
    results::arrive(vec![ok(31, &vec![1_u8])]).unwrap();
    assert_eq!(
        greeting
            .next_request()
            .map(|request| request.map_err(|error| error.kind)),
        Some(Err(ErrorKind::Malformed))
    );
    assert!(greeting.has_ended());
    assert_eq!(greeting.next_request(), None);
}

#[test]
fn a_dropped_serving_throws_its_requests_away() {
    // Natively the host can't be told to forget the call, so its requests still come.
    drop(serving(32));
    let request = service::ServiceRequest {
        id: 5,
        request: b"visitor".to_vec(),
    };
    results::arrive(vec![ok(32, &request)]).unwrap();
    assert_eq!(results::take_event(32), None, "thrown away as they arrive");
}

#[test]
fn natively_service_calls_fail() {
    let no_host = failed("there's no host when a plugin runs natively");
    assert_eq!(service::call("greeting", b"").unwrap_err(), no_host);
    assert_eq!(service::serve("greeting").unwrap_err(), no_host);
    assert_eq!(service::respond(0, b""), Err(no_host));
}

#[test]
fn natively_text_isnt_measured() {
    use achart_draw::text::{Measure, Metrics, Run};
    use achart_draw::theme::{FontToken, WeightToken};
    use achart_draw::{Font, Weight};

    let run = Run {
        content: "abc",
        size: 12.0,
        font: Font::Token(FontToken::Ui),
        weight: Weight::Token(WeightToken::Text),
    };
    assert_eq!(
        measure_text(&run),
        Err(failed("there's no host when a plugin runs natively"))
    );
    assert_eq!(super::Measurer.measure(&run), Metrics::default());
}

#[test]
fn a_clipboard_write_sends_its_text_and_takes_the_hosts_answer() {
    let sent = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&sent);
    let answer = with_native_host(
        move |raw| {
            seen.borrow_mut().extend_from_slice(raw);
            Ok(HostResponse::Done.encode().unwrap())
        },
        || super::write_clipboard("BTCUSD"),
    );
    assert_eq!(answer, Ok(()));
    assert_eq!(
        HostRequest::decode(&sent.borrow()),
        Ok(HostRequest::WriteClipboard { text: "BTCUSD" })
    );
    let denied = HostError {
        kind: ErrorKind::Denied,
        message: "no clipboard".into(),
    };
    assert_eq!(
        with_reply(
            HostResponse::Error(denied.clone()).encode().unwrap(),
            || { super::write_clipboard("x") }
        ),
        Err(denied)
    );
    assert_eq!(
        super::write_clipboard("x"),
        Err(failed("there's no host when a plugin runs natively"))
    );
}

fn order_name() -> order::OrderName {
    order::OrderName {
        strategy: false,
        time: achart_core::Timestamp(5),
        id: 0,
    }
}

/// The call the host answers Pending with `id`.
fn requested(id: u64) -> order::OrderCall {
    let answer = HostResponse::Pending { id }.encode().unwrap();
    with_reply(answer, || {
        order::request_order(order::OrderRequest::Close, None)
    })
    .unwrap()
}

#[test]
fn an_order_is_requested_with_its_anchor() {
    let sent = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&sent);
    let request = order::OrderRequest::Cancel(order_name());
    let anchor = Some(Rect {
        x: 1.0,
        y: 2.0,
        width: 3.0,
        height: 4.0,
    });
    let denied = HostError {
        kind: ErrorKind::Denied,
        message: "no press".into(),
    };
    let refusal = HostResponse::Error(denied.clone()).encode().unwrap();
    let answer = with_native_host(
        move |raw| {
            seen.borrow_mut().extend_from_slice(raw);
            Ok(refusal.clone())
        },
        || order::request_order(request, anchor),
    );
    assert_eq!(answer.unwrap_err(), denied);
    assert_eq!(
        HostRequest::decode(&sent.borrow()),
        Ok(HostRequest::RequestOrder(EncodedOrder::new(
            request, anchor
        )))
    );
}

#[test]
fn an_orders_news_come_until_the_last() {
    use order::OrderNews;
    let mut order = requested(40);
    assert_eq!(order.next_news(), None, "nothing arrived yet");
    let sent = OrderNews::Sent(order_name());
    let answered = OrderNews::Answered(order_name());
    results::arrive(vec![ok(40, &OrderNews::Asking), ok(40, &sent)]).unwrap();
    assert_eq!(order.next_news(), Some(Ok(OrderNews::Asking)));
    assert_eq!(order.next_news(), Some(Ok(sent)));
    assert_eq!(order.next_news(), None);
    assert!(!order.has_ended());
    results::arrive(vec![ok(40, &answered)]).unwrap();
    assert_eq!(
        results::arrive(vec![ok(40, &OrderNews::Asking)]),
        Err("no host call is waiting for result 40".into()),
        "nothing comes after the last"
    );
    assert_eq!(order.next_news(), Some(Ok(answered)));
    assert!(order.has_ended());
    assert_eq!(order.next_news(), None);
}

#[test]
fn news_that_doesnt_decode_ends_the_call_and_a_dropped_one_throws_its_news_away() {
    let mut order = requested(41);
    results::arrive(vec![ok(41, &())]).unwrap();
    let news = order.next_news().unwrap();
    assert_eq!(news.unwrap_err().kind, ErrorKind::Malformed);
    assert!(order.has_ended());
    drop(requested(42));
    let last = order::OrderNews::NotSent(order::not_sent::LATE.into());
    results::arrive(vec![ok(42, &order::OrderNews::Asking), ok(42, &last)]).unwrap();
    assert_eq!(results::take_event(42), None, "thrown away as they arrive");
}

#[test]
fn whether_the_panel_can_order_is_answered_at_once() {
    for can in [false, true] {
        let answer = HostResponse::Value(can.encode().unwrap()).encode();
        assert_eq!(with_reply(answer.unwrap(), order::can_order), Ok(can));
    }
}

#[test]
fn boundaries_past_the_run_are_dropped() {
    use achart_draw::text::{Boundary, Metrics};

    let at = |offset| Boundary { offset, x: 1.0 };
    let metrics = Metrics {
        advance: 3.0,
        boundaries: vec![at(0), at(2), at(3), at(4)],
        ..Metrics::default()
    };
    let kept = super::within(metrics.clone(), 3);
    assert_eq!(
        kept.boundaries,
        [at(0), at(2), at(3)],
        "the end of the run stays"
    );
    assert!(
        kept.advance.to_bits() == 3.0_f32.to_bits(),
        "the rest stays"
    );
}

#[test]
fn natively_shell_calls_fail_whatever_they_answer() {
    let no_host = failed("there's no host when a plugin runs natively");
    for call in [
        ShellCall::OpenWindow,
        ShellCall::OpenPanel {
            window: WindowId(1),
            plugin: "test.panel",
        },
        ShellCall::SplitChart {
            chart: ChartId(1),
            direction: Direction::LeftToRight,
            place: Place::After,
        },
        ShellCall::PluginManager,
        ShellCall::OpenPalette {
            window: WindowId(1),
            scope: Some(Scope::Commands),
            anchor: None,
        },
    ] {
        assert_eq!(shell::call(call), Err(no_host.clone()), "{call:?}");
    }
    assert_eq!(
        shell::open_palette(WindowId(1), None, None),
        Err(no_host),
        "open_palette fails natively without a host"
    );
}

#[test]
fn open_palette_sends_tag_33_to_host() {
    let anchor = Rect {
        x: 24.0,
        y: 12.0,
        width: 180.0,
        height: 28.0,
    };
    let seen = Rc::new(RefCell::new(
        Vec::<(WindowId, Option<Scope>, Option<Rect>)>::new(),
    ));
    let seen_in = Rc::clone(&seen);
    with_native_host(
        move |raw| {
            let HostRequest::Shell(ShellCall::OpenPalette {
                window,
                scope,
                anchor,
            }) = HostRequest::decode(raw)?
            else {
                panic!("expected OpenPalette host call");
            };
            seen_in.borrow_mut().push((window, scope, anchor));
            Ok(HostResponse::Value(().encode().unwrap()).encode().unwrap())
        },
        || {
            assert_eq!(
                shell::open_palette(WindowId(3), Some(Scope::Symbols), Some(anchor)),
                Ok(()),
                "anchored scoped open_palette"
            );
            assert_eq!(
                shell::open_palette(WindowId(4), None, None),
                Ok(()),
                "unanchored unscoped open_palette"
            );
        },
    );
    assert_eq!(
        *seen.borrow(),
        vec![
            (WindowId(3), Some(Scope::Symbols), Some(anchor)),
            (WindowId(4), None, None),
        ],
        "both OpenPalette calls reached the host intact"
    );
}

#[test]
fn shell_tool_selection_returns_the_hosts_refusal() {
    let denied = HostError {
        kind: ErrorKind::Denied,
        message: "tool unavailable".into(),
    };
    assert_eq!(
        with_reply(
            HostResponse::Error(denied.clone()).encode().unwrap(),
            || { shell::set_active_tool(Some("line")) }
        ),
        Err(denied)
    );
}

#[test]
fn open_palette_reports_host_refusal_and_bad_reply() {
    let denied = HostError {
        kind: ErrorKind::Denied,
        message: "not acting".into(),
    };
    assert_eq!(
        with_reply(
            HostResponse::Error(denied.clone()).encode().unwrap(),
            || { shell::open_palette(WindowId(1), None, None) }
        ),
        Err(denied),
        "host refusal propagates"
    );
    assert_eq!(
        with_reply(HostResponse::Done.encode().unwrap(), || {
            shell::open_palette(WindowId(1), None, None)
        })
        .unwrap_err()
        .kind,
        ErrorKind::Malformed,
        "Done without Value is rejected"
    );
}

#[test]
fn native_host_sends_log_and_forget() {
    let seen = Rc::new(RefCell::new(Vec::<String>::new()));
    let seen_in = Rc::clone(&seen);
    with_native_host(
        move |raw| {
            let request = HostRequest::decode(raw)?;
            if let HostRequest::Log { level, message } = request {
                seen_in.borrow_mut().push(format!("{level:?}:{message}"));
                return Ok(HostResponse::Done.encode().unwrap());
            }
            if let HostRequest::Forget { id } = request {
                return match id {
                    50 => Ok(HostResponse::Done.encode().unwrap()),
                    51 => Ok(HostResponse::Error(failed("refused")).encode().unwrap()),
                    52 => Ok(vec![0xc1]),
                    other => panic!("unexpected forget id: {other}"),
                };
            }
            panic!("unexpected host request: {request:?}");
        },
        || {
            log(LogLevel::Warn, "heads up");
            assert!(super::forget(50), "Done counts as forgotten");
            assert!(!super::forget(51), "Error doesn't count as forgotten");
            assert!(!super::forget(52), "undecodable answer isn't forgotten");

            drop(token::<()>(50));
            assert!(
                results::arrive(vec![ok(50, &())]).is_err(),
                "forgotten token isn't kept in abandoned table"
            );
            drop(token::<()>(51));
            assert_eq!(
                results::arrive(vec![ok(51, &())]),
                Ok(()),
                "unforgotten token falls back to throwing its result away"
            );
        },
    );
    assert_eq!(
        *seen.borrow(),
        vec![String::from("Warn:heads up")],
        "log reached native host"
    );
}

fn with_reply<R>(raw_reply: Vec<u8>, run: impl FnOnce() -> R) -> R {
    with_native_host(move |_raw| Ok(raw_reply.clone()), run)
}

#[test]
fn native_host_checks_pending_and_finish_responses() {
    let done = HostResponse::Done.encode().unwrap();
    let value = HostResponse::Value(Vec::new()).encode().unwrap();
    let pending = HostResponse::Pending { id: 9 }.encode().unwrap();

    assert_eq!(
        with_reply(done.clone(), || storage::get("k"))
            .unwrap_err()
            .kind,
        ErrorKind::Malformed,
        "start_pending rejects Done"
    );
    assert_eq!(
        with_reply(value.clone(), || storage::get("k"))
            .unwrap_err()
            .kind,
        ErrorKind::Malformed,
        "start_pending rejects Value"
    );
    assert_eq!(
        with_reply(vec![0xc1], || storage::get("k"))
            .unwrap_err()
            .kind,
        ErrorKind::Malformed,
        "ask rejects corrupt host response"
    );
    assert_eq!(
        with_reply(pending, || bus::publish("p", b""))
            .unwrap_err()
            .kind,
        ErrorKind::Malformed,
        "finish rejects Pending"
    );
    assert_eq!(
        with_reply(value, || bus::publish("p", b""))
            .unwrap_err()
            .kind,
        ErrorKind::Malformed,
        "finish rejects Value"
    );
    assert_eq!(
        with_reply(done, || bus::publish("p", b"")),
        Ok(()),
        "finish accepts Done"
    );
}

#[test]
fn native_host_checks_value_responses() {
    let run = Run {
        content: "ok",
        size: 12.0,
        font: Font::Token(FontToken::Ui),
        weight: Weight::Token(WeightToken::Text),
    };
    let metrics_reply = HostResponse::Value(
        Metrics {
            advance: 7.0,
            ..Metrics::default()
        }
        .encode()
        .unwrap(),
    )
    .encode()
    .unwrap();
    assert!(
        with_reply(metrics_reply, || measure_text(&run))
            .unwrap()
            .advance
            .to_bits()
            == 7.0_f32.to_bits(),
        "value decodes valid Metrics"
    );
    assert_eq!(
        with_reply(HostResponse::Value(vec![0xc1]).encode().unwrap(), || {
            measure_text(&run)
        })
        .unwrap_err()
        .kind,
        ErrorKind::Malformed,
        "value rejects corrupt value bytes"
    );
    assert_eq!(
        with_reply(
            HostResponse::Error(failed("no font")).encode().unwrap(),
            || { measure_text(&run) }
        )
        .unwrap_err()
        .message,
        "no font",
        "value forwards host error"
    );
    assert_eq!(
        with_reply(HostResponse::Done.encode().unwrap(), || measure_text(&run))
            .unwrap_err()
            .kind,
        ErrorKind::Malformed,
        "value rejects Done"
    );
}

#[test]
fn send_and_with_native_host_restore_handler_after_panic() {
    let mut calls = 0_u32;
    with_native_host(
        move |_raw| {
            calls += 1;
            assert!(calls != 1, "handler panics on first call");
            Ok(HostResponse::Done.encode().unwrap())
        },
        || {
            let panicked = std::panic::catch_unwind(|| bus::publish("first", b""));
            assert!(panicked.is_err(), "first call panics inside handler");
            assert_eq!(
                bus::publish("second", b""),
                Ok(()),
                "send's drop guard restored the native host handler after panic"
            );

            let nested = std::panic::catch_unwind(|| {
                with_native_host(
                    |_raw| Ok(HostResponse::Error(failed("inner")).encode().unwrap()),
                    || {
                        assert_eq!(
                            bus::publish("inner", b"").unwrap_err().message,
                            "inner",
                            "inner handler overrides outer"
                        );
                        panic!("inner panic");
                    },
                );
            });
            assert!(nested.is_err(), "nested closure panicked");
            assert_eq!(
                bus::publish("after-inner", b""),
                Ok(()),
                "with_native_host restored the outer handler after unwind"
            );
        },
    );
    assert_eq!(
        bus::publish("outside", b""),
        Err(failed("there's no host when a plugin runs natively")),
        "with_native_host cleared the handler on exit"
    );
}

#[test]
fn a_command_availability_sends_its_command_and_takes_the_hosts_answer() {
    use achart_abi::commands::Availability;

    let sent = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&sent);
    let answer = with_native_host(
        move |raw| {
            seen.borrow_mut().extend_from_slice(raw);
            Ok(HostResponse::Done.encode().unwrap())
        },
        || command::set_availability("toggle-tools", Availability::Hidden),
    );
    assert_eq!(answer, Ok(()));
    assert_eq!(
        HostRequest::decode(&sent.borrow()),
        Ok(HostRequest::CommandAvailability {
            command: "toggle-tools",
            availability: Availability::Hidden,
        }),
        "call 37 with the command and its availability"
    );
    let malformed = HostError {
        kind: ErrorKind::Malformed,
        message: "the plugin declares no command \"missing\"".into(),
    };
    assert_eq!(
        with_reply(
            HostResponse::Error(malformed.clone()).encode().unwrap(),
            || { command::set_availability("missing", Availability::Disabled) }
        ),
        Err(malformed),
        "the host's refusal comes back as it is"
    );
    assert_eq!(
        command::set_availability("toggle-tools", Availability::Enabled),
        Err(failed("there's no host when a plugin runs natively")),
        "natively there's no host"
    );
}

#[test]
fn a_connection_state_report_sends_its_state_and_takes_the_hosts_answer() {
    use crate::host::source::{ConnectionState, set_connection_state};

    let sent = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&sent);
    let answer = with_native_host(
        move |raw| {
            seen.borrow_mut().extend_from_slice(raw);
            Ok(HostResponse::Done.encode().unwrap())
        },
        || set_connection_state(ConnectionState::Reconnecting),
    );
    assert_eq!(answer, Ok(()));
    assert_eq!(
        HostRequest::decode(&sent.borrow()),
        Ok(HostRequest::ConnectionState(ConnectionState::Reconnecting))
    );
    let denied = HostError {
        kind: ErrorKind::Denied,
        message: "a catalog".into(),
    };
    assert_eq!(
        with_reply(
            HostResponse::Error(denied.clone()).encode().unwrap(),
            || { set_connection_state(ConnectionState::Offline) }
        ),
        Err(denied)
    );
}
