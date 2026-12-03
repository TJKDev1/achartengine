use core::marker::PhantomData;

use achart_abi::{CallResult, CallValue};

use super::{ErrorKind, HostError, HttpMethod, Token, net, results, storage};

/// A token for call `id`, as `start` makes when the host answers Pending. Each test runs on
/// its own thread, so each has its own results.
fn token<T>(id: u64) -> Token<T> {
    results::wait_for(id);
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
}

#[test]
fn natively_storage_calls_fail() {
    let no_host = failed("there's no host when a plugin runs natively");
    assert_eq!(storage::get("a").unwrap_err(), no_host);
    assert_eq!(storage::set("a", &[1]).unwrap_err(), no_host);
    assert_eq!(storage::delete("a").unwrap_err(), no_host);
    assert_eq!(storage::keys().unwrap_err(), no_host);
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

#[test]
fn a_token_shows_its_call() {
    let get = token::<()>(9);
    assert_eq!(format!("{get:?}"), "Token { id: 9, .. }");
}
