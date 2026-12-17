use alloc::vec;
use alloc::vec::Vec;

use super::deliver_all;
use super::{Bus, BusFull, Listener, MAX_QUEUED_BUS_BYTES, MAX_QUEUED_BUS_MESSAGES, Route};
use crate::link::InstanceKind;

/// A node's serve call of `s` for the plugin `p`.
const SERVED: Route<'static> = Route {
    provider: "p",
    service: "s",
    target: InstanceKind::Node,
};

/// The messages a listener holds, without their licences.
fn messages(listener: &Listener) -> Vec<Vec<u8>> {
    listener
        .take()
        .into_iter()
        .map(|delivered| delivered.message)
        .collect()
}

#[test]
fn the_app_gets_the_messages_of_its_topic_in_order() {
    let bus = Bus::new();
    let alerts = bus.listen("alert");
    let news = bus.listen("news");
    bus.publish("alert", vec![1]).unwrap();
    bus.publish("news", vec![2]).unwrap();
    bus.publish("alert", vec![3]).unwrap();
    assert!(messages(&alerts).is_empty(), "nothing before the delivery");
    deliver_all(&bus);
    assert_eq!(messages(&alerts), [vec![1], vec![3]]);
    assert_eq!(messages(&news), [vec![2]]);
    assert!(messages(&alerts).is_empty(), "take empties the listener");
}

#[test]
fn every_listener_of_a_topic_gets_each_message() {
    let bus = Bus::new();
    let first = bus.listen("alert");
    let second = bus.listen("alert");
    bus.publish("alert", vec![7]).unwrap();
    deliver_all(&bus);
    assert_eq!(messages(&first), [vec![7]]);
    assert_eq!(messages(&second), [vec![7]]);
}

#[test]
fn a_message_published_before_a_listener_reaches_it_at_the_delivery() {
    let bus = Bus::new();
    bus.publish("alert", vec![1]).unwrap();
    let late = bus.listen("alert");
    deliver_all(&bus);
    assert_eq!(
        messages(&late),
        [vec![1]],
        "delivery, not publishing, decides who gets it"
    );
}

#[test]
fn dropping_a_listener_unsubscribes_it() {
    let bus = Bus::new();
    let kept = bus.listen("alert");
    drop(bus.listen("alert"));
    bus.publish("alert", vec![1]).unwrap();
    deliver_all(&bus);
    assert_eq!(messages(&kept), [vec![1]]);
    assert_eq!(
        bus.0.borrow().subscribers.len(),
        1,
        "the dropped listener's subscriber is gone"
    );
}

#[test]
fn the_queue_is_bounded_by_messages_and_bytes_until_a_delivery() {
    let bus = Bus::new();
    for _ in 0..MAX_QUEUED_BUS_MESSAGES {
        bus.publish("alert", Vec::new()).unwrap();
    }
    assert_eq!(
        bus.publish("alert", Vec::new()),
        Err(BusFull),
        "by messages"
    );
    deliver_all(&bus);
    assert_eq!(
        bus.publish("alert", Vec::new()),
        Ok(()),
        "a delivery empties it"
    );
    deliver_all(&bus);

    bus.publish("alert", vec![0; MAX_QUEUED_BUS_BYTES - 1])
        .unwrap();
    assert_eq!(bus.publish("alert", vec![0; 2]), Err(BusFull), "by bytes");
    assert_eq!(bus.publish("alert", vec![0; 1]), Ok(()), "up to the limit");
    deliver_all(&bus);
    assert_eq!(bus.publish("alert", vec![0; MAX_QUEUED_BUS_BYTES]), Ok(()));
}

#[test]
fn a_listener_keeps_its_newest_messages_and_counts_the_rest() {
    let bus = Bus::new();
    let alerts = bus.listen("alert");
    for round in 0..2_u8 {
        for _ in 0..MAX_QUEUED_BUS_MESSAGES / 2 {
            bus.publish("alert", vec![round]).unwrap();
        }
        deliver_all(&bus);
    }
    bus.publish("alert", vec![2]).unwrap();
    deliver_all(&bus);
    let kept = messages(&alerts);
    assert_eq!(kept.len(), MAX_QUEUED_BUS_MESSAGES);
    assert_eq!(
        kept.first(),
        Some(&vec![0]),
        "the oldest left is from the first round"
    );
    assert_eq!(kept.last(), Some(&vec![2]), "the newest is kept");
    assert_eq!(alerts.dropped(), 1);

    bus.publish("alert", vec![0; MAX_QUEUED_BUS_BYTES - 1])
        .unwrap();
    deliver_all(&bus);
    bus.publish("alert", vec![0; 2]).unwrap();
    deliver_all(&bus);
    assert_eq!(
        messages(&alerts).iter().map(Vec::len).collect::<Vec<_>>(),
        [2],
        "the big message made way by bytes"
    );
    assert_eq!(alerts.dropped(), 2);
}

fn delivered(len: usize) -> super::Delivered {
    super::Delivered {
        message: vec![0; len],
        licence: achart_core::Licence::default(),
    }
}

/// The lengths of a mailbox's messages, oldest first.
fn lengths(mailbox: &super::Mailbox) -> Vec<usize> {
    mailbox
        .messages
        .iter()
        .map(|delivered| delivered.message.len())
        .collect()
}

#[test]
fn a_mailbox_takes_a_message_of_exactly_its_byte_limit_and_drops_a_longer_one() {
    let mut mailbox = super::Mailbox::default();
    mailbox.push(delivered(1));
    mailbox.push(delivered(MAX_QUEUED_BUS_BYTES + 1));
    assert_eq!(
        lengths(&mailbox),
        [1],
        "the long one is dropped, the rest kept"
    );
    assert_eq!(mailbox.dropped, 1);
    mailbox.push(delivered(MAX_QUEUED_BUS_BYTES));
    assert_eq!(
        lengths(&mailbox),
        [MAX_QUEUED_BUS_BYTES],
        "one at the limit is kept, making way"
    );
    assert_eq!(mailbox.dropped, 2);
}

#[test]
fn a_mailbox_drops_only_as_many_old_messages_as_it_must() {
    let mut mailbox = super::Mailbox::default();
    mailbox.push(delivered(1));
    mailbox.push(delivered(MAX_QUEUED_BUS_BYTES - 1));
    assert_eq!(
        lengths(&mailbox),
        [1, MAX_QUEUED_BUS_BYTES - 1],
        "exactly at the limit, nothing goes"
    );
    assert_eq!(mailbox.bytes, MAX_QUEUED_BUS_BYTES);
    mailbox.push(delivered(1));
    assert_eq!(
        lengths(&mailbox),
        [MAX_QUEUED_BUS_BYTES - 1, 1],
        "the oldest makes room, and the next fits"
    );
    assert_eq!(mailbox.bytes, MAX_QUEUED_BUS_BYTES);
    assert_eq!(mailbox.dropped, 1);
}

#[test]
fn a_new_server_clears_out_those_that_stopped_serving() {
    let bus = Bus::new();
    let link = crate::NodeLink::default();
    let inbox = link.inbox();
    let servers = || bus.0.borrow().servers.len();
    // A plugin that serves and forgets in a loop, within one step.
    for id in 0..3 {
        inbox.open_stream(id);
        bus.add_server(&SERVED, inbox, id);
        inbox.end_serve(id);
    }
    assert_eq!(servers(), 1, "only the last, which also stopped");
    inbox.open_stream(3);
    bus.add_server(&SERVED, inbox, 3);
    assert_eq!(servers(), 1, "the one serving now");
    deliver_all(&bus);
    assert_eq!(servers(), 1, "a delivery keeps it");
}
