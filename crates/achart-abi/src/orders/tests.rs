use achart_core::Timestamp;
use achart_draw::Rect;
use alloc::vec;
use alloc::vec::Vec;

use super::{
    EncodedOrder, NewOrder, OrderName, OrderNews, OrderRequest, asks_for_order, ends_order,
};
use crate::{CallValue, ErrorKind, HostRequest};

const NAME: OrderName = OrderName {
    strategy: true,
    time: Timestamp(-2),
    id: 3,
};

const FULL: NewOrder = NewOrder {
    quantity: -1.5,
    limit: Some(90.0),
    stop: Some(95.0),
    until: Some(Timestamp(7)),
    closes: true,
    stop_loss: Some(80.0),
    take_profit: Some(120.0),
};

fn f64_bytes(value: f64) -> Vec<u8> {
    let mut bytes = vec![0xcb];
    bytes.extend(value.to_be_bytes());
    bytes
}

fn encoded(request: OrderRequest) -> Vec<u8> {
    HostRequest::RequestOrder(EncodedOrder::new(request, None))
        .encode()
        .unwrap()
}

#[test]
fn a_row_asks_for_an_order_if_an_answer_could_name_it() {
    let (id, size, time) = (Some(0), Some(-1.5), Some(Timestamp(7)));
    let cases = [
        ("an order", id, size, None, None, true),
        ("one without an id", None, size, None, None, false),
        ("a replacement without an id", None, size, None, time, false),
        ("no size", id, None, None, None, false),
        ("a size of 0", id, Some(0.0), None, None, false),
        (
            "a size that is no number",
            id,
            Some(f64::NAN),
            None,
            None,
            false,
        ),
        (
            "a size without an end",
            id,
            Some(f64::INFINITY),
            None,
            None,
            false,
        ),
        ("a cancel", id, None, time, None, false),
        ("a cancel with a size", id, size, time, None, false),
        ("a cancel that replaces", id, size, time, time, false),
        ("a replacement", id, size, None, time, true),
        ("a replacement without a size", id, None, None, time, true),
    ];
    for (what, id, quantity, cancels, replaces, asks) in cases {
        let found = asks_for_order(id, quantity, cancels, replaces);
        assert_eq!(found, asks, "{what}");
    }
}

#[test]
fn only_a_row_that_leaves_nothing_ends_its_order() {
    let rows = [
        (Some(0.0), true),
        (Some(-0.0), true),
        (Some(1.0), false),
        (Some(-0.5), false),
        (Some(f64::NAN), false),
        (None, false),
    ];
    for (remaining, ends) in rows {
        assert_eq!(ends_order(remaining), ends, "{remaining:?}");
    }
}

#[test]
fn the_layout_of_each_request_is_fixed() {
    let name = [0x93, 0xc3, 0xfe, 3];
    let mut order = vec![0x97];
    order.extend(f64_bytes(-1.5));
    order.extend(f64_bytes(90.0));
    order.extend(f64_bytes(95.0));
    order.extend([7, 0xc3]);
    order.extend(f64_bytes(80.0));
    order.extend(f64_bytes(120.0));
    let mut market = vec![0x97];
    market.extend(f64_bytes(2.0));
    market.extend([0xc0, 0xc0, 0xc0, 0xc2, 0xc0, 0xc0]);
    let cases = [
        (
            OrderRequest::Place(NewOrder::market(2.0)),
            [&[0x92, 0][..], &market].concat(),
        ),
        (
            OrderRequest::Replace {
                order: NAME,
                with: FULL,
            },
            [&[0x93, 1][..], &name, &order].concat(),
        ),
        (OrderRequest::Cancel(NAME), [&[0x92, 2][..], &name].concat()),
        (OrderRequest::Close, vec![0x91, 3]),
    ];
    for (request, body) in cases {
        let call = HostRequest::RequestOrder(EncodedOrder::new(request, None));
        let bytes = call.encode().unwrap();
        assert_eq!(
            bytes,
            [&[0x93, 43][..], &body, &[0xc0]].concat(),
            "{call:?}"
        );
        assert_eq!(HostRequest::decode(&bytes), Ok(call.clone()));
        assert_eq!(call.secrets(), None, "it carries no secrets");
    }
}

#[test]
fn an_order_comes_back_with_its_request_and_its_anchor() {
    let place = Rect {
        x: 1.0,
        y: 2.0,
        width: 30.0,
        height: 4.0,
    };
    for anchor in [None, Some(place)] {
        let call = HostRequest::RequestOrder(EncodedOrder::new(OrderRequest::Cancel(NAME), anchor));
        let bytes = call.encode().unwrap();
        let Ok(HostRequest::RequestOrder(order)) = HostRequest::decode(&bytes) else {
            panic!("a request for an order");
        };
        assert_eq!(order.request(), OrderRequest::Cancel(NAME));
        assert_eq!(order.anchor(), anchor);
    }
}

#[test]
fn an_anchor_is_a_rectangle_with_finite_fields_and_no_negative_size() {
    let anchored = |width, height, x| {
        let anchor = Rect {
            x,
            y: 2.0,
            width,
            height,
        };
        HostRequest::RequestOrder(EncodedOrder::new(OrderRequest::Close, Some(anchor)))
    };
    let request = anchored(30.0, 0.0, -1.0);
    let bytes = request.encode().unwrap();
    assert_eq!(bytes[..4], [0x93, 43, 0x91, 3]);
    assert_eq!(HostRequest::decode(&bytes), Ok(request));
    for (width, height, x) in [
        (-1.0, 1.0, 0.0),
        (1.0, -1.0, 0.0),
        (f32::NAN, 1.0, 0.0),
        (1.0, f32::INFINITY, 0.0),
        (1.0, 1.0, f32::NEG_INFINITY),
    ] {
        let bytes = anchored(width, height, x).encode().unwrap();
        let error = HostRequest::decode(&bytes).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Malformed, "{width} {height} {x}");
    }
}

#[test]
fn an_order_without_a_real_size_or_price_does_not_decode() {
    let sized = |quantity| NewOrder { quantity, ..FULL };
    let mut bad: Vec<NewOrder> = [0.0, -0.0, f64::NAN, f64::INFINITY].map(sized).into();
    for price in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        bad.push(NewOrder {
            limit: Some(price),
            ..FULL
        });
        bad.push(NewOrder {
            stop: Some(price),
            ..FULL
        });
        bad.push(NewOrder {
            stop_loss: Some(price),
            ..FULL
        });
        bad.push(NewOrder {
            take_profit: Some(price),
            ..FULL
        });
    }
    for order in bad {
        for request in [
            OrderRequest::Place(order),
            OrderRequest::Replace {
                order: NAME,
                with: order,
            },
        ] {
            let error = HostRequest::decode(&encoded(request)).unwrap_err();
            assert_eq!(error.kind, ErrorKind::Malformed, "{request:?}");
        }
    }
}

#[test]
fn a_request_with_the_wrong_fields_is_malformed() {
    let close = encoded(OrderRequest::Close);
    let cases: [&[u8]; 8] = [
        // A field too many, as for a broker the panel would like to name.
        &[0x94, 43, 0x91, 3, 0xc0, 1],
        &[0x92, 43, 0x91, 3],
        &[0x93, 43, 0x92, 3, 0, 0xc0],
        &[0x93, 43, 0x91, 4, 0xc0],
        &[0x93, 43, 0x91, 0, 0xc0],
        &[0x93, 43, 0x91, 2, 0xc0],
        &[0x93, 43, 3, 0xc0],
        &[0x92, 44, 0xc0],
    ];
    for bytes in cases {
        let error = HostRequest::decode(bytes).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Malformed, "{bytes:?}");
    }
    for end in 0..close.len() {
        assert!(HostRequest::decode(&close[..end]).is_err(), "{end}");
    }
}

#[test]
fn the_question_whether_a_panel_can_order_is_fixed() {
    let bytes = HostRequest::CanOrder.encode().unwrap();
    assert_eq!(bytes, [0x91, 44]);
    assert_eq!(HostRequest::decode(&bytes), Ok(HostRequest::CanOrder));
    for (answer, byte) in [(false, 0xc2), (true, 0xc3)] {
        assert_eq!(answer.encode().unwrap(), [byte]);
        assert_eq!(bool::decode(&[byte]), Ok(answer));
    }
    assert!(bool::decode(&[0xc0]).is_err());
    assert!(bool::decode(&[0xc3, 0]).is_err());
}

#[test]
fn the_layout_of_each_news_is_fixed_and_the_last_ones_say_so() {
    let name = [0x93, 0xc3, 0xfe, 3];
    let cases = [
        (OrderNews::Asking, vec![0x91, 0], false),
        (
            OrderNews::Sent(NAME),
            [&[0x92, 1][..], &name].concat(),
            false,
        ),
        (
            OrderNews::Answered(NAME),
            [&[0x92, 2][..], &name].concat(),
            true,
        ),
        (
            OrderNews::Unknown(NAME),
            [&[0x92, 3][..], &name].concat(),
            false,
        ),
        (
            OrderNews::NotSent("late".into()),
            [&[0x92, 4, 0xa4][..], b"late"].concat(),
            true,
        ),
        (OrderNews::AlreadyEnded, vec![0x91, 5], true),
    ];
    for (news, bytes, is_last) in cases {
        assert_eq!(news.encode().unwrap(), bytes, "{news:?}");
        assert_eq!(OrderNews::decode(&bytes), Ok(news.clone()));
        assert_eq!(news.is_last(), is_last, "{news:?}");
        assert!(OrderNews::decode(&[&bytes[..], &[0]].concat()).is_err());
    }
    for bytes in [&[0x91, 6][..], &[0x92, 0, 0], &[0x91, 1], &[0x90]] {
        assert!(OrderNews::decode(bytes).is_err(), "{bytes:?}");
    }
}
