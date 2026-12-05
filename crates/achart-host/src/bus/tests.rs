use alloc::vec;
use alloc::vec::Vec;

use super::{Bus, BusFull, MAX_QUEUED_BUS_BYTES, MAX_QUEUED_BUS_MESSAGES};

#[test]
fn the_app_gets_the_messages_of_its_topic_in_order() {
    let bus = Bus::new();
    let alerts = bus.listen("alert");
    let news = bus.listen("news");
    bus.publish("alert", vec![1]).unwrap();
    bus.publish("news", vec![2]).unwrap();
    bus.publish("alert", vec![3]).unwrap();
    assert!(alerts.take().is_empty(), "nothing before the delivery");
    bus.deliver();
    assert_eq!(alerts.take(), [vec![1], vec![3]]);
    assert_eq!(news.take(), [vec![2]]);
    assert!(alerts.take().is_empty(), "take empties the listener");
}

#[test]
fn every_listener_of_a_topic_gets_each_message() {
    let bus = Bus::new();
    let first = bus.listen("alert");
    let second = bus.listen("alert");
    bus.publish("alert", vec![7]).unwrap();
    bus.deliver();
    assert_eq!(first.take(), [vec![7]]);
    assert_eq!(second.take(), [vec![7]]);
}

#[test]
fn a_message_published_before_a_listener_reaches_it_at_the_delivery() {
    let bus = Bus::new();
    bus.publish("alert", vec![1]).unwrap();
    let late = bus.listen("alert");
    bus.deliver();
    assert_eq!(
        late.take(),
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
    bus.deliver();
    assert_eq!(kept.take(), [vec![1]]);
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
    bus.deliver();
    assert_eq!(
        bus.publish("alert", Vec::new()),
        Ok(()),
        "a delivery empties it"
    );
    bus.deliver();

    bus.publish("alert", vec![0; MAX_QUEUED_BUS_BYTES - 1])
        .unwrap();
    assert_eq!(bus.publish("alert", vec![0; 2]), Err(BusFull), "by bytes");
    assert_eq!(bus.publish("alert", vec![0; 1]), Ok(()), "up to the limit");
    bus.deliver();
    assert_eq!(bus.publish("alert", vec![0; MAX_QUEUED_BUS_BYTES]), Ok(()));
}
