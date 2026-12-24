//! What a panel may ask for in the user's name (ADR 0105): with the permission, with a press or a
//! key and once for each, and while the user has connected it. A panel here asks as often as it
//! can.

use achart_abi::manifest::{Manifest, Orders, Permission, Role};
use achart_abi::orders::{EncodedOrder, NewOrder, OrderName, OrderNews, OrderRequest, not_sent};
use achart_abi::panel::{AppData, Event, Handled, PanelResponse, ThemeValues};
use achart_abi::{CallResult, CallValue as _, ErrorKind, HostRequest, HostResponse, Response};
use achart_core::{Licence, Rng, Timestamp};
use achart_draw::input::{
    Button, Input, Key, KeyEvent, KeyState, Modifiers, PointerAction, PointerEvent, TouchEvent,
    TouchPhase,
};
use achart_draw::{Point, Rect};
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

use super::tests::{Fixture, click, handled, n, p, panel_refusal, refusal, view, viewed};
use crate::{Grants, HostServices, Logs, OrderRefusal, PanelCallError, RefusedOrders};

const BUY: OrderRequest = OrderRequest::Place(NewOrder::market(1.0));

const NAME: OrderName = OrderName {
    strategy: false,
    time: Timestamp(5),
    id: 0,
};

/// A panel's services, granted `granted` of what its manifest asks for: live orders.
fn services(granted: &[Permission]) -> HostServices {
    let manifest = Manifest {
        id: "test.ticket".into(),
        version: "1.0.0".into(),
        roles: vec![Role::Panel],
        permissions: vec![Permission::Orders(Orders::Live)],
        ..Manifest::BLANK
    };
    HostServices::new(Logs::new(), Grants::new(&manifest, granted))
}

/// A connected panel with the permission that answers `inputs` Inputs, asking twice in each.
fn ticket(inputs: usize) -> Fixture {
    let services = services(&[Permission::Orders(Orders::Paper)]).with_orders_from_panels();
    let fixture = asking(services, inputs);
    assert!(fixture.panel.connect_orders(1));
    fixture
}

fn asking(services: HostServices, inputs: usize) -> Fixture {
    let answers = vec![p(&PanelResponse::Handled(handled())); inputs];
    let fixture = Fixture::with_services(services, &answers, 40);
    fixture.calls(vec![vec![call(BUY), call(BUY)]; inputs]);
    fixture
}

fn call(request: OrderRequest) -> Vec<u8> {
    HostRequest::RequestOrder(EncodedOrder::new(request, None))
        .encode()
        .unwrap()
}

fn can_order() -> Vec<u8> {
    HostRequest::CanOrder.encode().unwrap()
}

fn answered(answer: bool) -> Vec<u8> {
    HostResponse::Value(answer.encode().unwrap())
        .encode()
        .unwrap()
}

fn pending(id: u64) -> Vec<u8> {
    HostResponse::Pending { id }.encode().unwrap()
}

fn denied(why: OrderRefusal) -> Vec<u8> {
    refusal(ErrorKind::Denied, &why.to_string())
}

impl Fixture {
    /// Gives the panel `event`, with a press that was meant for its window.
    fn meant(&mut self, event: Event) -> Result<Handled, PanelCallError> {
        self.panel.let_next_input_order();
        self.panel.input(event)
    }
}

fn pointer(action: PointerAction) -> Event {
    Event::Input(Input::Pointer(PointerEvent {
        action,
        point: Point { x: 1.0, y: 1.0 },
        modifiers: Modifiers::default(),
    }))
}

fn down() -> Event {
    pointer(PointerAction::Pressed(Button::Primary))
}

fn up() -> Event {
    pointer(PointerAction::Released(Button::Primary))
}

fn key(state: KeyState) -> Event {
    Event::Input(Input::Key(KeyEvent {
        key: Key::Character("b".into()),
        unmodified: Key::Character("b".into()),
        state,
        modifiers: Modifiers::default(),
    }))
}

fn changes() -> Vec<u8> {
    n(&Response::Changes {
        outputs: Vec::new(),
        rng: Rng::new(1),
        update_again: false,
    })
}

#[test]
fn a_press_gives_a_panel_one_order_and_its_release_no_second() {
    let mut fixture = ticket(4);
    for (event, answers, orders) in [
        (down(), [pending(0), denied(OrderRefusal::NoPress)], 1),
        (
            up(),
            [denied(OrderRefusal::NoPress), denied(OrderRefusal::NoPress)],
            0,
        ),
        (
            key(KeyState::Pressed),
            [pending(1), denied(OrderRefusal::NoPress)],
            1,
        ),
        (
            key(KeyState::Repeated),
            [denied(OrderRefusal::NoPress), denied(OrderRefusal::NoPress)],
            0,
        ),
    ] {
        assert_eq!(fixture.meant(event.clone()), Ok(handled()));
        assert_eq!(fixture.host_answers(), answers, "{event:?}");
        let taken = fixture.panel.take_orders();
        assert_eq!(taken.len(), orders, "{event:?}");
        assert!(taken.iter().all(|order| order.request == BUY));
        assert!(fixture.panel.take_orders().is_empty(), "taken once");
    }
    let refused = RefusedOrders {
        times: 6,
        latest: OrderRefusal::NoPress,
    };
    assert_eq!(fixture.panel.take_refused_orders(), Some(refused));
    assert_eq!(fixture.panel.take_refused_orders(), None);
}

#[test]
fn a_press_that_wasnt_meant_for_the_window_gives_no_order() {
    let mut fixture = ticket(3);
    // The panel gets the press like any other.
    assert_eq!(fixture.panel.input(down()), Ok(handled()));
    let no_press = denied(OrderRefusal::NoPress);
    let answers = [no_press.clone(), no_press.clone()];
    assert_eq!(fixture.host_answers(), answers, "nothing about the window");
    let refused = fixture.panel.take_refused_orders().unwrap();
    assert_eq!(refused.times, 2);
    assert_eq!(refused.latest, OrderRefusal::NoPress, "it was used up");
    // What the host said of the press before holds for no later event.
    assert_eq!(fixture.meant(up()), Ok(handled()));
    assert_eq!(fixture.host_answers(), answers);
    assert!(fixture.panel.take_refused_orders().is_some());
    assert_eq!(fixture.panel.input(key(KeyState::Pressed)), Ok(handled()));
    assert_eq!(fixture.host_answers(), answers);
    assert!(fixture.panel.take_orders().is_empty());

    let services = services(&[Permission::Orders(Orders::Paper)]).with_orders_from_panels();
    let mut fixture =
        Fixture::with_services(services, &[p(&PanelResponse::Handled(handled()))], 40);
    fixture.calls(vec![vec![call(BUY)]]);
    assert!(fixture.panel.connect_orders(1));
    assert_eq!(fixture.panel.input(down()), Ok(handled()));
    assert_eq!(fixture.host_answers(), [no_press]);
    let refused = RefusedOrders {
        times: 1,
        latest: OrderRefusal::WindowNotInFront,
    };
    assert_eq!(fixture.panel.take_refused_orders(), Some(refused));
}

#[test]
fn a_press_the_host_ended_gives_no_order_until_the_next() {
    let finger = |phase| {
        let point = Point { x: 1.0, y: 1.0 };
        let finger = 3;
        Event::Input(Input::Touch(TouchEvent {
            phase,
            finger,
            point,
        }))
    };
    let moved = pointer(PointerAction::Moved);
    let holds = [
        (down(), [moved, up()]),
        (
            key(KeyState::Pressed),
            [key(KeyState::Repeated), key(KeyState::Released)],
        ),
        (
            finger(TouchPhase::Started),
            [finger(TouchPhase::Moved), finger(TouchPhase::Ended)],
        ),
    ];
    for (press, rest) in holds {
        let mut fixture = ticket(4);
        // It asks for nothing in the press itself.
        fixture.calls(vec![
            vec![],
            vec![call(BUY)],
            vec![call(BUY)],
            vec![call(BUY)],
        ]);
        fixture.meant(press.clone()).unwrap();
        assert!(fixture.host_answers().is_empty());
        fixture.panel.end_presses();
        for event in rest {
            fixture.meant(event.clone()).unwrap();
            let refused = [denied(OrderRefusal::NoPress)];
            assert_eq!(fixture.host_answers(), refused, "{event:?}");
            assert!(fixture.panel.take_orders().is_empty(), "{event:?}");
        }
        fixture.meant(press.clone()).unwrap();
        assert_eq!(fixture.panel.take_orders().len(), 1, "{press:?} again");
    }
}

#[test]
fn a_panel_gets_no_order_outside_an_input_whatever_the_user_holds_down() {
    let services = services(&[Permission::Orders(Orders::Paper)]).with_orders_from_panels();
    let answers = [
        p(&PanelResponse::Handled(handled())),
        changes(),
        p(&PanelResponse::Viewed(viewed())),
        p(&PanelResponse::Done),
        p(&PanelResponse::Done),
        p(&PanelResponse::Handled(handled())),
        p(&PanelResponse::Handled(handled())),
    ];
    let mut fixture = Fixture::with_services(services, &answers, 40);
    assert!(fixture.panel.connect_orders(1));
    let asks = vec![call(BUY)];
    fixture.calls(vec![
        Vec::new(),
        asks.clone(),
        asks.clone(),
        asks.clone(),
        asks.clone(),
        asks.clone(),
        asks,
    ]);
    // The button goes down and stays down, with its request unused.
    assert_eq!(fixture.meant(down()), Ok(handled()));
    assert!(fixture.update().is_ok());
    assert_eq!(fixture.panel.view(view()), Ok(viewed()));
    assert_eq!(fixture.panel.theme(ThemeValues::default()), Ok(()));
    let data = AppData {
        name: "test.rows".into(),
        data: Vec::new(),
    };
    assert_eq!(fixture.panel.app_data(data, Licence::default()), Ok(()));
    // Typed text is no press.
    assert_eq!(fixture.meant(click()), Ok(handled()));
    assert_eq!(
        fixture.host_answers(),
        vec![denied(OrderRefusal::NoPress); 5]
    );
    assert!(fixture.panel.take_orders().is_empty());
    // The button has been down all along, so its request is still there on release.
    assert_eq!(fixture.meant(up()), Ok(handled()));
    assert_eq!(fixture.host_answers(), [pending(0)]);
    assert_eq!(fixture.panel.take_orders().len(), 1);
}

/// The primary button at `x`, which may lie outside the panel.
fn at(action: PointerAction, x: f32) -> Event {
    Event::Input(Input::Pointer(PointerEvent {
        action,
        point: Point { x, y: 1.0 },
        modifiers: Modifiers::default(),
    }))
}

#[test]
fn a_drag_that_ends_outside_the_panel_can_end_with_an_order() {
    // The host holds the pointer for the panel, so it tells it of the drag wherever it goes. In
    // the windows' tests, `a_press_on_a_panel_reaches_it_focuses_it_and_captures_the_pointer`
    // checks that nothing says that the pointer left.
    let mut fixture = ticket(4);
    fixture.calls(vec![vec![], vec![], vec![], vec![call(BUY)]]);
    assert_eq!(fixture.meant(down()), Ok(handled()));
    for x in [-50.0, 4000.0] {
        let moved = at(PointerAction::Moved, x);
        assert_eq!(fixture.meant(moved), Ok(handled()));
    }
    let up = at(PointerAction::Released(Button::Primary), 4000.0);
    assert_eq!(fixture.meant(up), Ok(handled()));
    assert_eq!(fixture.panel.take_orders().len(), 1);
}

#[test]
fn a_panel_needs_the_permission() {
    let refused = [
        denied(OrderRefusal::NoPermission),
        denied(OrderRefusal::NoPermission),
    ];
    let mut fixture = asking(services(&[]).with_orders_from_panels(), 1);
    assert!(fixture.panel.connect_orders(1));
    assert_eq!(fixture.meant(down()), Ok(handled()));
    assert_eq!(fixture.host_answers(), refused);
    assert!(fixture.panel.take_orders().is_empty());
    let live = services(&[Permission::Orders(Orders::Live)]).with_orders_from_panels();
    let mut fixture = asking(live, 1);
    assert!(fixture.panel.connect_orders(1));
    assert_eq!(fixture.meant(down()), Ok(handled()));
    assert_eq!(fixture.panel.take_orders().len(), 1, "live covers paper");
}

#[test]
fn a_panel_the_user_hasnt_connected_gets_no_order() {
    let mut fixture = ticket(3);
    assert!(fixture.panel.disconnect_orders(), "disconnected");
    assert!(!fixture.panel.disconnect_orders(), "already");
    let refused = denied(OrderRefusal::NotConnected);
    assert_eq!(fixture.meant(down()), Ok(handled()));
    assert_eq!(
        fixture.host_answers(),
        [refused, denied(OrderRefusal::NoPress)],
        "the press is used up"
    );
    assert!(fixture.panel.take_orders().is_empty());
    // Connecting gives the press that is held no request.
    assert!(fixture.panel.connect_orders(1));
    assert_eq!(fixture.meant(up()), Ok(handled()));
    let used = denied(OrderRefusal::NoPress);
    assert_eq!(fixture.host_answers(), [used.clone(), used]);
    assert!(fixture.panel.take_orders().is_empty());
    assert_eq!(fixture.meant(down()), Ok(handled()));
    assert_eq!(fixture.panel.take_orders().len(), 1);
}

#[test]
fn an_app_that_takes_no_orders_from_panels_gets_none() {
    let mut fixture = asking(services(&[Permission::Orders(Orders::Paper)]), 1);
    assert!(fixture.panel.connect_orders(1));
    assert_eq!(fixture.meant(down()), Ok(handled()));
    let failed = refusal(ErrorKind::Failed, "the app takes no orders from panels");
    assert_eq!(fixture.host_answers(), [failed.clone(), failed]);
    assert!(fixture.panel.take_orders().is_empty());
}

#[test]
fn a_panel_can_ask_whether_it_can_order_while_it_answers_a_message() {
    let answers = [
        p(&PanelResponse::Viewed(viewed())),
        p(&PanelResponse::Viewed(viewed())),
        p(&PanelResponse::Handled(handled())),
        changes(),
    ];
    let services = services(&[Permission::Orders(Orders::Paper)]).with_orders_from_panels();
    let mut fixture = Fixture::with_services(services, &answers, 40);
    let storage = HostRequest::StorageKeys.encode().unwrap();
    fixture.calls(vec![
        vec![can_order(), storage],
        vec![can_order()],
        vec![can_order()],
        vec![can_order()],
    ]);
    assert_eq!(fixture.panel.view(view()), Ok(viewed()));
    assert_eq!(
        fixture.host_answers(),
        [answered(false), panel_refusal()],
        "and still nothing else in a View"
    );
    assert!(fixture.panel.connect_orders(1));
    assert_eq!(fixture.panel.view(view()), Ok(viewed()));
    assert_eq!(fixture.meant(click()), Ok(handled()));
    assert_eq!(fixture.host_answers(), [answered(true), answered(true)]);
    assert!(fixture.update().is_ok());
    let outside = "a panel asks whether it can order only while it answers a panel message";
    assert_eq!(
        fixture.host_answers(),
        [refusal(ErrorKind::Denied, outside)]
    );
}

/// The results the panel's node gets next.
fn results(fixture: &Fixture) -> Vec<CallResult> {
    fixture.panel.link.take_results()
}

fn told(id: u64, news: &OrderNews) -> CallResult {
    CallResult {
        id,
        outcome: Ok(news.encode().unwrap()),
    }
}

#[test]
fn the_news_arrive_until_the_last() {
    let mut fixture = ticket(1);
    assert_eq!(fixture.meant(down()), Ok(handled()));
    let order = fixture.panel.take_orders().remove(0);
    assert_eq!(results(&fixture), []);
    order.reply.tell(OrderNews::Asking);
    order.reply.tell(OrderNews::Sent(NAME));
    assert!(
        fixture.panel.link.has_results(),
        "so the host wakes the node"
    );
    let first = [told(0, &OrderNews::Asking), told(0, &OrderNews::Sent(NAME))];
    assert_eq!(results(&fixture), first);
    order.reply.tell(OrderNews::Answered(NAME));
    order.reply.tell(OrderNews::Unknown(NAME));
    assert_eq!(results(&fixture), [told(0, &OrderNews::Answered(NAME))]);
    order.reply.tell(OrderNews::AlreadyEnded);
    assert_eq!(results(&fixture), [], "nothing after the last");
}

#[test]
fn the_host_holds_a_call_until_the_panel_has_the_last_news() {
    let mut fixture = ticket(1);
    assert_eq!(fixture.meant(down()), Ok(handled()));
    let order = fixture.panel.take_orders().remove(0);
    order.reply.tell(OrderNews::Sent(NAME));
    assert_eq!(results(&fixture), [told(0, &OrderNews::Sent(NAME))]);
    let inbox = fixture.panel.link.inbox().clone();
    assert!(inbox.is_serving(0), "more news can come");
    order.reply.tell(OrderNews::Unknown(NAME));
    assert!(inbox.is_serving(0));
    order.reply.tell(OrderNews::Answered(NAME));
    assert!(!inbox.is_serving(0));
    assert!(inbox.knows_stream(0), "the panel hasn't read it yet");
    let last = [
        told(0, &OrderNews::Unknown(NAME)),
        told(0, &OrderNews::Answered(NAME)),
    ];
    assert_eq!(results(&fixture), last);
    assert!(!inbox.knows_stream(0), "or every order would stay for good");
}

#[test]
fn a_refusal_says_why() {
    let permission = "the plugin wasn't granted the orders permission";
    assert_eq!(OrderRefusal::NoPermission.to_string(), permission);
    let press = "a panel requests an order only while it handles a press or a key, once for each";
    assert_eq!(OrderRefusal::NoPress.to_string(), press);
    let broker = "the user has connected the panel to no broker";
    assert_eq!(OrderRefusal::NotConnected.to_string(), broker);
}

#[test]
fn forgetting_the_call_stops_the_news_and_not_the_order() {
    let services = services(&[Permission::Orders(Orders::Paper)]).with_orders_from_panels();
    let answers = vec![p(&PanelResponse::Handled(handled())); 2];
    let mut fixture = Fixture::with_services(services, &answers, 40);
    assert!(fixture.panel.connect_orders(1));
    let forget = HostRequest::Forget { id: 0 }.encode().unwrap();
    fixture.calls(vec![vec![call(BUY), forget.clone()], vec![forget]]);
    assert_eq!(fixture.meant(down()), Ok(handled()));
    let done = HostResponse::Done.encode().unwrap();
    assert_eq!(fixture.host_answers(), [pending(0), done]);
    let orders = fixture.panel.take_orders();
    assert_eq!(orders.len(), 1);
    orders[0].reply.tell(OrderNews::Sent(NAME));
    assert_eq!(results(&fixture), []);
    assert_eq!(fixture.meant(up()), Ok(handled()));
    let unknown = refusal(
        ErrorKind::Malformed,
        "no host call 0 is waiting for its result",
    );
    assert_eq!(fixture.host_answers(), [unknown]);
}

#[test]
fn news_for_a_panel_that_is_gone_goes_nowhere() {
    let mut fixture = ticket(1);
    assert_eq!(fixture.meant(down()), Ok(handled()));
    let order = fixture.panel.take_orders().remove(0);
    drop(fixture);
    let late = OrderNews::NotSent(not_sent::LATE.into());
    order.reply.tell(late);
}

#[test]
fn the_anchor_comes_as_the_plugin_gave_it() {
    let services = services(&[Permission::Orders(Orders::Paper)]).with_orders_from_panels();
    let answers = [p(&PanelResponse::Handled(handled()))];
    let mut fixture = Fixture::with_services(services, &answers, 40);
    assert!(fixture.panel.connect_orders(1));
    let anchor = Some(Rect {
        x: -5.0,
        y: 2.0,
        width: 9000.0,
        height: 1.0,
    });
    let request = OrderRequest::Cancel(NAME);
    let call = HostRequest::RequestOrder(EncodedOrder::new(request, anchor));
    fixture.calls(vec![vec![call.encode().unwrap()]]);
    assert_eq!(fixture.meant(down()), Ok(handled()));
    let orders = fixture.panel.take_orders();
    assert_eq!((orders[0].request, orders[0].anchor), (request, anchor));
}

#[test]
fn an_order_that_doesnt_decode_uses_up_no_press() {
    let services = services(&[Permission::Orders(Orders::Paper)]).with_orders_from_panels();
    let answers = [p(&PanelResponse::Handled(handled()))];
    let mut fixture = Fixture::with_services(services, &answers, 40);
    assert!(fixture.panel.connect_orders(1));
    let nothing = OrderRequest::Place(NewOrder::market(0.0));
    fixture.calls(vec![vec![call(nothing), call(OrderRequest::Close)]]);
    assert_eq!(fixture.meant(down()), Ok(handled()));
    let answers = fixture.host_answers();
    assert_eq!(answers[1], pending(0));
    let malformed = HostResponse::decode(&answers[0]).unwrap();
    assert!(matches!(malformed, HostResponse::Error(error) if error.kind == ErrorKind::Malformed));
    assert_eq!(fixture.panel.take_orders().len(), 1);
}

/// A connected panel that requests BUY once in each of `inputs` Inputs.
fn once(inputs: usize) -> Fixture {
    let fixture = ticket(inputs);
    fixture.calls(vec![vec![call(BUY)]; inputs]);
    fixture
}

fn not_sent(why: &str) -> OrderNews {
    OrderNews::NotSent(why.into())
}

#[test]
fn another_connection_ends_what_the_user_holds_and_what_waits() {
    let mut fixture = once(5);
    assert!(!fixture.panel.connect_orders(1), "it has that one");
    assert_eq!(fixture.meant(down()), Ok(handled()));
    assert!(fixture.panel.connect_orders(2), "another broker");
    assert!(fixture.panel.take_orders().is_empty());
    let refused = [told(0, &not_sent(not_sent::NOT_CONNECTED))];
    assert_eq!(results(&fixture), refused);
    // A key goes down for the first broker and comes up for the second.
    fixture.calls(vec![vec![], vec![call(BUY)], vec![call(BUY)]]);
    assert_eq!(fixture.meant(key(KeyState::Pressed)), Ok(handled()));
    assert!(fixture.panel.connect_orders(3));
    assert_eq!(fixture.host_answers(), [pending(0)], "none for the key yet");
    assert_eq!(fixture.meant(key(KeyState::Released)), Ok(handled()));
    assert_eq!(fixture.host_answers(), [denied(OrderRefusal::NoPress)]);
    assert!(fixture.panel.take_orders().is_empty());
    assert_eq!(fixture.meant(down()), Ok(handled()));
    let orders = fixture.panel.take_orders();
    assert_eq!(orders.len(), 1);
    assert_eq!(orders[0].connection, 3);
}

#[test]
fn a_panel_built_anew_gets_no_order_from_what_was_held_down_before() {
    let finger = |phase| {
        Event::Input(Input::Touch(TouchEvent {
            phase,
            finger: 3,
            point: Point { x: 1.0, y: 1.0 },
        }))
    };
    let downs = [down(), finger(TouchPhase::Started), key(KeyState::Pressed)];
    let mut before = once(6);
    before.calls(vec![vec![]; 3]);
    for event in downs {
        assert_eq!(before.meant(event), Ok(handled()));
    }
    let after = [
        pointer(PointerAction::Moved),
        finger(TouchPhase::Moved),
        key(KeyState::Repeated),
        up(),
        finger(TouchPhase::Ended),
        key(KeyState::Released),
    ];
    let mut anew = once(after.len());
    for event in after {
        assert_eq!(anew.meant(event.clone()), Ok(handled()));
        assert_eq!(
            anew.host_answers(),
            [denied(OrderRefusal::NoPress)],
            "{event:?}"
        );
    }
    assert!(anew.panel.take_orders().is_empty());
    // The one from before has them all still.
    before.calls(vec![vec![call(BUY)]; 3]);
    for event in [
        pointer(PointerAction::Moved),
        finger(TouchPhase::Moved),
        key(KeyState::Released),
    ] {
        before.meant(event).unwrap();
    }
    assert_eq!(before.panel.take_orders().len(), 3);
}

#[test]
fn an_order_the_app_has_taken_keeps_the_number_of_its_connection() {
    let mut fixture = once(1);
    assert_eq!(fixture.meant(down()), Ok(handled()));
    let orders = fixture.panel.take_orders();
    assert!(fixture.panel.connect_orders(2));
    assert_eq!(orders[0].connection, 1, "so the app can tell");
    assert_eq!(results(&fixture), [], "its news are the app's to tell");
}

#[test]
fn without_the_permission_a_connected_panel_cant_order() {
    let answers = [p(&PanelResponse::Viewed(viewed()))];
    let services = services(&[]).with_orders_from_panels();
    let mut fixture = Fixture::with_services(services, &answers, 40);
    assert!(fixture.panel.connect_orders(1));
    fixture.calls(vec![vec![can_order()]]);
    assert_eq!(fixture.panel.view(view()), Ok(viewed()));
    assert_eq!(fixture.host_answers(), [answered(false)]);
}

#[test]
fn an_input_that_fails_drops_what_was_requested_in_it() {
    let services = services(&[Permission::Orders(Orders::Paper)]).with_orders_from_panels();
    // The first Input works. The others answer with an error, with something else, and not at all.
    let answers = [
        p(&PanelResponse::Handled(handled())),
        p(&PanelResponse::Error("no".into())),
        p(&PanelResponse::Done),
    ];
    let mut fixture = Fixture::with_services(services, &answers, 40);
    assert!(fixture.panel.connect_orders(1));
    fixture.calls(vec![vec![call(BUY)]; 4]);
    assert_eq!(fixture.meant(down()), Ok(handled()));
    for _ in 0..3 {
        assert!(fixture.meant(down()).is_err());
    }
    let answers = fixture.host_answers();
    let let_through = [pending(0), pending(1), pending(2)];
    assert_eq!(answers[..3], let_through);
    assert_eq!(
        fixture.panel.take_orders().len(),
        1,
        "only the first is left"
    );
}

#[test]
fn an_input_that_fails_drops_its_request_also_if_no_other_waits() {
    let services = services(&[Permission::Orders(Orders::Paper)]).with_orders_from_panels();
    let mut fixture = Fixture::with_services(services, &[p(&PanelResponse::Done)], 40);
    assert!(fixture.panel.connect_orders(1));
    fixture.calls(vec![vec![call(BUY)]]);
    assert!(fixture.meant(down()).is_err());
    assert_eq!(fixture.host_answers(), [pending(0)]);
    assert!(fixture.panel.take_orders().is_empty());
}

#[test]
fn a_reply_that_is_dropped_says_what_is_known() {
    let changed = not_sent(not_sent::BROKER_CHANGED);
    let cases = [
        (vec![], Some(changed.clone())),
        (vec![OrderNews::Asking], Some(changed)),
        (vec![OrderNews::Sent(NAME)], Some(OrderNews::Unknown(NAME))),
        (vec![OrderNews::Sent(NAME), OrderNews::Unknown(NAME)], None),
        (vec![OrderNews::Answered(NAME)], None),
        (vec![OrderNews::AlreadyEnded], None),
    ];
    for (news, last) in cases {
        let mut fixture = once(1);
        assert_eq!(fixture.meant(down()), Ok(handled()));
        let order = fixture.panel.take_orders().remove(0);
        for news in &news {
            order.reply.tell(news.clone());
        }
        drop(order);
        let expected: Vec<CallResult> =
            news.iter().chain(&last).map(|news| told(0, news)).collect();
        assert_eq!(results(&fixture), expected, "{news:?}");
    }
}
