use achart_abi::manifest::{Manifest, Permission, Role};
use achart_abi::{
    CallResult, CallValue, ErrorKind, HostError, HostRequest, HostResponse, HttpMethod,
};
use achart_core::{Licence, LicenceRule};
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use super::{HostServices, Logs, MAX_SUBSCRIPTIONS_PER_NODE};
use crate::bus::deliver_all;
use crate::test_runtime::{TestPlugin, TestRuntime};
use crate::{
    Bus, CannedNet, Delivered, Grants, Limits, Listener, MAX_QUEUED_BUS_MESSAGES,
    MAX_UNREAD_SOCKET_EVENTS, NetBackend, NodeLink, Plugin, Region, Runtime, copy_in, copy_out,
};

fn topics(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| String::from(*name)).collect()
}

fn bus_permission(publish: &[&str], subscribe: &[&str]) -> Permission {
    Permission::Bus {
        publish: topics(publish),
        subscribe: topics(subscribe),
    }
}

fn grants(permissions: &[Permission]) -> Grants {
    let manifest = Manifest {
        id: "test.bus".into(),
        version: "1.0.0".into(),
        roles: vec![Role::Compute],
        permissions: permissions.to_vec(),
        name: None,
        icon: None,
    };
    Grants::new(&manifest, permissions)
}

/// A plugin granted `permissions`, on `bus` if there is one, and the link its node would get.
fn plugin_on(
    bus: Option<&Bus>,
    permissions: &[Permission],
) -> (TestPlugin<HostServices>, NodeLink) {
    let mut services = HostServices::new(Logs::new(), grants(permissions));
    if let Some(bus) = bus {
        services = services.with_bus(bus.clone());
    }
    let link = services.link();
    // As a node does while its plugin handles Init.
    link.read_licence().set(Some(Licence::default()));
    let limits = Limits {
        fuel: 1_000_000,
        memory_bytes: 2 * 64 * 1024,
        deadline_ticks: None,
    };
    let plugin = TestRuntime.instantiate(&(), limits, services).unwrap();
    (plugin, link)
}

/// Makes the host call `request` and returns the host's answer.
fn call(plugin: &mut TestPlugin<HostServices>, request: &HostRequest<'_>) -> HostResponse {
    let region = copy_in(plugin, &request.encode().unwrap()).unwrap();
    let results = plugin
        .call("ask_host", &[region.ptr.into(), region.len.into()])
        .unwrap();
    let answer = copy_out(plugin, Region::unpack(results[0])).unwrap();
    HostResponse::decode(&answer).unwrap()
}

fn publish<'a>(topic: &'a str, message: &'a [u8]) -> HostRequest<'a> {
    HostRequest::Publish { topic, message }
}

fn subscribe(topic: &str) -> HostRequest<'_> {
    HostRequest::Subscribe { topic }
}

fn refused(kind: ErrorKind, message: &str) -> HostResponse {
    HostResponse::Error(HostError {
        kind,
        message: message.into(),
    })
}

/// The messages a listener holds, without their licences.
fn messages(listener: &Listener) -> Vec<Vec<u8>> {
    listener
        .take()
        .into_iter()
        .map(|delivered| delivered.message)
        .collect()
}

fn message(id: u64, bytes: &[u8]) -> CallResult {
    CallResult {
        id,
        outcome: Ok(bytes.to_vec().encode().unwrap()),
    }
}

#[test]
fn a_published_message_reaches_subscribers_after_delivery() {
    let bus = Bus::new();
    let (mut publisher, _) = plugin_on(Some(&bus), &[bus_permission(&["alert"], &[])]);
    let (mut subscriber, link) = plugin_on(Some(&bus), &[bus_permission(&[], &["alert"])]);
    let app = bus.listen("alert");

    assert_eq!(
        call(&mut subscriber, &subscribe("alert")),
        HostResponse::Pending { id: 0 }
    );
    assert_eq!(
        call(&mut publisher, &publish("alert", b"one")),
        HostResponse::Done
    );
    assert_eq!(
        call(&mut publisher, &publish("alert", b"two")),
        HostResponse::Done
    );
    assert!(!link.has_results(), "nothing arrives before the delivery");
    assert!(messages(&app).is_empty());

    deliver_all(&bus);
    assert_eq!(
        link.take_results(),
        [message(0, b"one"), message(0, b"two")],
        "in the order they were published"
    );
    assert_eq!(messages(&app), [b"one".to_vec(), b"two".to_vec()]);

    deliver_all(&bus);
    assert!(
        !link.has_results(),
        "a delivery hands each message over once"
    );
}

#[test]
fn subscribers_get_only_their_topics() {
    let bus = Bus::new();
    let (mut plugin, link) = plugin_on(
        Some(&bus),
        &[bus_permission(&["alert", "news"], &["alert"])],
    );
    assert_eq!(
        call(&mut plugin, &subscribe("alert")),
        HostResponse::Pending { id: 0 }
    );
    call(&mut plugin, &publish("news", b"n"));
    call(&mut plugin, &publish("alert", b"a"));
    bus.publish("alerts", b"s".to_vec()).unwrap();
    deliver_all(&bus);
    assert_eq!(
        link.take_results(),
        [message(0, b"a")],
        "a plugin gets what it publishes on a topic it subscribes to, and nothing else"
    );
}

#[test]
fn a_topic_outside_the_grant_is_denied() {
    let bus = Bus::new();
    let (mut plugin, link) = plugin_on(Some(&bus), &[bus_permission(&["alert"], &["news"])]);
    let cases = [
        (
            publish("news", b""),
            "the plugin wasn't granted the bus permission to publish on `news`",
        ),
        (
            subscribe("alert"),
            "the plugin wasn't granted the bus permission to subscribe to `alert`",
        ),
        (
            subscribe("orders"),
            "the plugin wasn't granted the bus permission to subscribe to `orders`",
        ),
    ];
    for (request, message) in cases {
        assert_eq!(
            call(&mut plugin, &request),
            refused(ErrorKind::Denied, message),
            "{request:?}"
        );
    }
    let app = bus.listen("news");
    deliver_all(&bus);
    assert!(
        app.take().is_empty(),
        "the refused publish didn't reach the bus"
    );
    assert!(!link.has_results());
}

#[test]
fn a_bad_topic_is_malformed_even_without_the_permission() {
    let (mut plugin, _) = plugin_on(Some(&Bus::new()), &[]);
    let malformed = refused(
        ErrorKind::Malformed,
        "a topic must be 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'",
    );
    for topic in ["", "Alert", "a b"] {
        assert_eq!(
            call(&mut plugin, &publish(topic, b"")),
            malformed,
            "{topic:?}"
        );
        assert_eq!(call(&mut plugin, &subscribe(topic)), malformed, "{topic:?}");
    }
}

#[test]
fn without_a_bus_the_calls_fail() {
    let (mut plugin, _) = plugin_on(None, &[bus_permission(&["alert"], &["alert"])]);
    let failed = refused(ErrorKind::Failed, "the app gives plugins no bus");
    assert_eq!(call(&mut plugin, &publish("alert", b"")), failed);
    assert_eq!(call(&mut plugin, &subscribe("alert")), failed);
}

#[test]
fn a_full_bus_refuses_a_publish_until_its_delivery() {
    let bus = Bus::new();
    let (mut plugin, _) = plugin_on(Some(&bus), &[bus_permission(&["alert"], &[])]);
    for _ in 0..MAX_QUEUED_BUS_MESSAGES {
        bus.publish("other", Vec::new()).unwrap();
    }
    assert_eq!(
        call(&mut plugin, &publish("alert", b"")),
        refused(
            ErrorKind::TooLarge,
            "the bus holds as many messages as it may until the next delivery"
        )
    );
    deliver_all(&bus);
    assert_eq!(
        call(&mut plugin, &publish("alert", b"")),
        HostResponse::Done
    );
}

#[test]
fn forgetting_a_subscribe_call_ends_its_subscription() {
    let bus = Bus::new();
    let (mut plugin, link) = plugin_on(Some(&bus), &[bus_permission(&[], &["alert"])]);
    assert_eq!(
        call(&mut plugin, &subscribe("alert")),
        HostResponse::Pending { id: 0 }
    );
    bus.publish("alert", b"waiting".to_vec()).unwrap();
    deliver_all(&bus);
    assert!(link.has_results());
    assert_eq!(
        call(&mut plugin, &HostRequest::Forget { id: 0 }),
        HostResponse::Done
    );
    assert!(!link.has_results(), "the messages waiting are thrown away");
    bus.publish("alert", b"later".to_vec()).unwrap();
    deliver_all(&bus);
    assert!(!link.has_results(), "no message comes after");
    assert_eq!(
        call(&mut plugin, &HostRequest::Forget { id: 0 }),
        refused(
            ErrorKind::Malformed,
            "no host call 0 is waiting for its result"
        ),
        "the subscription is gone"
    );
}

#[test]
fn a_node_holds_at_most_its_limit_of_subscriptions() {
    let bus = Bus::new();
    let (mut plugin, _) = plugin_on(Some(&bus), &[bus_permission(&[], &["alert"])]);
    for id in (0..).take(MAX_SUBSCRIPTIONS_PER_NODE) {
        assert_eq!(
            call(&mut plugin, &subscribe("alert")),
            HostResponse::Pending { id }
        );
    }
    assert_eq!(
        call(&mut plugin, &subscribe("alert")),
        refused(
            ErrorKind::TooLarge,
            "the node already holds 16 subscriptions, the most it may"
        )
    );
    assert_eq!(
        call(&mut plugin, &HostRequest::Forget { id: 3 }),
        HostResponse::Done
    );
    assert_eq!(
        call(&mut plugin, &subscribe("alert")),
        HostResponse::Pending { id: 16 },
        "forgetting one makes room"
    );
}

#[test]
fn a_subscriber_that_falls_behind_loses_its_subscription() {
    let bus = Bus::new();
    let (mut plugin, link) = plugin_on(Some(&bus), &[bus_permission(&[], &["alert"])]);
    assert_eq!(
        call(&mut plugin, &subscribe("alert")),
        HostResponse::Pending { id: 0 }
    );
    for _ in 0..MAX_UNREAD_SOCKET_EVENTS {
        bus.publish("alert", Vec::new()).unwrap();
    }
    deliver_all(&bus);
    bus.publish("alert", b"one too many".to_vec()).unwrap();
    bus.publish("alert", b"after the end".to_vec()).unwrap();
    deliver_all(&bus);
    let results = link.take_results();
    assert_eq!(results.len(), MAX_UNREAD_SOCKET_EVENTS + 1);
    assert_eq!(
        results.last(),
        Some(&CallResult {
            id: 0,
            outcome: Err(HostError {
                kind: ErrorKind::TooLarge,
                message: "the plugin fell behind: its unread messages passed the host's limit"
                    .into(),
            }),
        })
    );
    bus.publish("alert", b"later".to_vec()).unwrap();
    deliver_all(&bus);
    assert!(!link.has_results(), "the subscription has ended");
    assert_eq!(
        call(&mut plugin, &subscribe("alert")),
        HostResponse::Pending { id: 1 },
        "the node may subscribe again"
    );
}

#[test]
fn a_removed_node_stops_getting_messages() {
    let bus = Bus::new();
    let (mut plugin, link) = plugin_on(Some(&bus), &[bus_permission(&[], &["alert"])]);
    call(&mut plugin, &subscribe("alert"));
    drop(plugin);
    drop(link);
    bus.publish("alert", b"to no one".to_vec()).unwrap();
    // The bus holds the inbox weakly, so this finds it gone instead of keeping it alive.
    deliver_all(&bus);
    let app = bus.listen("alert");
    bus.publish("alert", b"to the app".to_vec()).unwrap();
    deliver_all(&bus);
    assert_eq!(messages(&app), [b"to the app".to_vec()]);
}

const NO_REDISTRIBUTION: Licence = Licence {
    export: LicenceRule::Allowed,
    redistribute: LicenceRule::Forbidden,
};

fn get(url: &str) -> HostRequest<'_> {
    HostRequest::Http {
        method: HttpMethod::Get,
        url,
        headers: Vec::new(),
        body: &[],
        secrets: Vec::new(),
    }
}

#[test]
fn a_message_carries_what_its_publisher_had_read() {
    let bus = Bus::new();
    let (mut publisher, publisher_link) = plugin_on(Some(&bus), &[bus_permission(&["alert"], &[])]);
    let app = bus.listen("alert");

    publisher_link.read_licence().set(Some(NO_REDISTRIBUTION));
    call(&mut publisher, &publish("alert", b"licensed"));
    publisher_link.read_licence().set(None);
    call(&mut publisher, &publish("alert", b"unknown"));
    bus.publish("alert", b"from the app".to_vec()).unwrap();
    deliver_all(&bus);

    let forbids_all = Licence {
        export: LicenceRule::Forbidden,
        redistribute: LicenceRule::Forbidden,
    };
    assert_eq!(
        app.take(),
        [
            Delivered {
                message: b"licensed".to_vec(),
                licence: NO_REDISTRIBUTION,
            },
            Delivered {
                message: b"unknown".to_vec(),
                licence: forbids_all,
            },
            Delivered {
                message: b"from the app".to_vec(),
                licence: Licence::default(),
            },
        ],
        "a publish the host can't see the reads of forbids everything; the app's allow all"
    );
}

#[test]
fn a_licensed_message_stops_its_subscriber_sending_out_of_the_app() {
    let bus = Bus::new();
    let (mut publisher, publisher_link) = plugin_on(Some(&bus), &[bus_permission(&["alert"], &[])]);
    let net = Rc::new(RefCell::new(CannedNet::new()));
    let backend: Rc<RefCell<dyn NetBackend>> = Rc::<RefCell<CannedNet>>::clone(&net);
    let permissions = [
        bus_permission(&["relay"], &["alert"]),
        Permission::Net(vec!["example.com".into()]),
    ];
    let services = HostServices::new(Logs::new(), grants(&permissions))
        .with_bus(bus.clone())
        .with_net("test.bus", backend);
    let subscriber_link = services.link();
    subscriber_link.read_licence().set(Some(Licence::default()));
    let limits = Limits {
        fuel: 1_000_000,
        memory_bytes: 2 * 64 * 1024,
        deadline_ticks: None,
    };
    let mut subscriber = TestRuntime.instantiate(&(), limits, services).unwrap();

    assert_eq!(
        call(&mut subscriber, &subscribe("alert")),
        HostResponse::Pending { id: 0 }
    );
    assert_eq!(
        call(&mut subscriber, &get("https://example.com/")),
        HostResponse::Pending { id: 1 },
        "a request before the message"
    );
    publisher_link.read_licence().set(Some(NO_REDISTRIBUTION));
    call(&mut publisher, &publish("alert", b"licensed"));
    deliver_all(&bus);

    assert_eq!(
        call(&mut subscriber, &get("https://example.com/")),
        refused(
            ErrorKind::Denied,
            "the node has read rows whose licence forbids sending them outside the app"
        ),
        "the message's licence joined the subscriber's record"
    );
    let relayed = bus.listen("relay");
    call(&mut subscriber, &publish("relay", b"again"));
    deliver_all(&bus);
    assert_eq!(
        relayed.take().first().map(|delivered| delivered.licence),
        Some(NO_REDISTRIBUTION),
        "a message passed on keeps the licence"
    );
    assert_eq!(net.borrow().sent().len(), 1, "only the request before");
}

#[test]
fn a_failed_subscription_no_longer_counts_once_the_node_has_read_it() {
    let bus = Bus::new();
    let (mut plugin, link) = plugin_on(Some(&bus), &[bus_permission(&[], &["alert", "other"])]);
    for _ in 1..MAX_SUBSCRIPTIONS_PER_NODE {
        call(&mut plugin, &subscribe("other"));
    }
    let last = MAX_SUBSCRIPTIONS_PER_NODE as u64 - 1;
    assert_eq!(
        call(&mut plugin, &subscribe("alert")),
        HostResponse::Pending { id: last }
    );
    for _ in 0..MAX_UNREAD_SOCKET_EVENTS {
        bus.publish("alert", Vec::new()).unwrap();
    }
    deliver_all(&bus);
    bus.publish("alert", Vec::new()).unwrap();
    deliver_all(&bus);
    let results = link.take_results();
    assert!(
        results.last().is_some_and(|result| result.outcome.is_err()),
        "the alert subscription fell behind"
    );
    assert_eq!(
        call(&mut plugin, &subscribe("alert")),
        HostResponse::Pending { id: last + 1 },
        "its place is free again"
    );
}
