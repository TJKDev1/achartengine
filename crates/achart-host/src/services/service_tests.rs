use achart_abi::manifest::{Manifest, Role};
use achart_abi::services::{StaticNeeded, StaticProvided, StaticServices};
use achart_abi::{
    CallResult, CallValue, ErrorKind, HostError, HostRequest, HostResponse, ServiceRequest,
    Services,
};
use achart_core::{Licence, LicenceRule};
use alloc::vec;
use alloc::vec::Vec;

use super::{HostServices, Logs};
use crate::bus::deliver_all;
use crate::link::Caller;
use crate::test_runtime::{TestPlugin, TestRuntime};
use crate::{
    Bus, Grants, Limits, MAX_UNANSWERED_REQUESTS, MAX_UNREAD_SOCKET_BYTES, NodeLink, Plugin,
    Region, Runtime, copy_in, copy_out,
};

const GREETER: &str = "test.greeter";
const CALLER: &str = "test.caller";

fn services(provides: &'static [StaticProvided], needs: &'static [StaticNeeded]) -> Services {
    StaticServices { provides, needs }.to_services().unwrap()
}

/// What a greeter provides: `greeting` 1.2.0.
fn greeter_services() -> Services {
    services(
        &[StaticProvided {
            name: "greeting",
            version: "1.2.0",
        }],
        &[],
    )
}

/// What a caller needs: `greeting` `^1.1`.
fn caller_services() -> Services {
    services(
        &[],
        &[StaticNeeded {
            name: "greeting",
            range: "^1.1",
        }],
    )
}

/// A node of `plugin` with `services`, on `bus` if there is one, and its link.
fn plugin_on(
    bus: Option<&Bus>,
    plugin: &str,
    services: Services,
) -> (TestPlugin<HostServices>, NodeLink) {
    let manifest = Manifest {
        id: plugin.into(),
        version: "1.0.0".into(),
        roles: vec![Role::Compute],
        permissions: Vec::new(),
        name: None,
        icon: None,
    };
    let mut host =
        HostServices::new(Logs::new(), Grants::new(&manifest, &[])).with_services(plugin, services);
    if let Some(bus) = bus {
        host = host.with_bus(bus.clone());
    }
    let link = host.link();
    // As a node does while its plugin handles Init.
    link.read_licence().set(Some(Licence::default()));
    let limits = Limits {
        fuel: 1_000_000,
        memory_bytes: 2 * 64 * 1024,
        deadline_ticks: None,
    };
    let plugin = TestRuntime.instantiate(&(), limits, host).unwrap();
    (plugin, link)
}

/// A bus with the greeter and the caller installed.
fn bus_with_both() -> Bus {
    let bus = Bus::new();
    assert!(bus.install_services(GREETER, greeter_services()).is_empty());
    assert!(bus.install_services(CALLER, caller_services()).is_empty());
    bus
}

fn call(plugin: &mut TestPlugin<HostServices>, request: &HostRequest<'_>) -> HostResponse {
    let region = copy_in(plugin, &request.encode().unwrap()).unwrap();
    let results = plugin
        .call("ask_host", &[region.ptr.into(), region.len.into()])
        .unwrap();
    let answer = copy_out(plugin, Region::unpack(results[0])).unwrap();
    HostResponse::decode(&answer).unwrap()
}

fn call_service<'a>(service: &'a str, request: &'a [u8]) -> HostRequest<'a> {
    HostRequest::CallService { service, request }
}

fn serve(service: &str) -> HostRequest<'_> {
    HostRequest::Serve { service }
}

fn respond(request: u64, response: &[u8]) -> HostRequest<'_> {
    HostRequest::Respond { request, response }
}

fn refused(kind: ErrorKind, message: &str) -> HostResponse {
    HostResponse::Error(HostError {
        kind,
        message: message.into(),
    })
}

/// The result of serve call `serve` that carries request `id`.
fn request(serve: u64, id: u64, bytes: &[u8]) -> CallResult {
    let value = ServiceRequest {
        id,
        request: bytes.to_vec(),
    };
    CallResult {
        id: serve,
        outcome: Ok(value.encode().unwrap()),
    }
}

/// The result of service call `id` that carries `bytes`.
fn answer(id: u64, bytes: &[u8]) -> CallResult {
    CallResult {
        id,
        outcome: Ok(bytes.to_vec().encode().unwrap()),
    }
}

fn failure(id: u64, kind: ErrorKind, message: &str) -> CallResult {
    CallResult {
        id,
        outcome: Err(HostError {
            kind,
            message: message.into(),
        }),
    }
}

#[test]
fn a_request_reaches_the_provider_and_its_answer_the_caller() {
    let bus = bus_with_both();
    let (mut provider, provider_link) = plugin_on(Some(&bus), GREETER, greeter_services());
    let (mut caller, caller_link) = plugin_on(Some(&bus), CALLER, caller_services());
    assert_eq!(
        call(&mut provider, &serve("greeting")),
        HostResponse::Pending { id: 0 }
    );
    assert_eq!(
        call(&mut caller, &call_service("greeting", b"world")),
        HostResponse::Pending { id: 0 }
    );
    assert_eq!(
        call(&mut caller, &call_service("greeting", b"moon")),
        HostResponse::Pending { id: 1 }
    );
    assert!(
        !provider_link.has_results(),
        "nothing arrives before the delivery"
    );

    deliver_all(&bus);
    assert_eq!(
        provider_link.take_results(),
        [request(0, 0, b"world"), request(0, 1, b"moon")],
        "in the order they were sent, numbered from 0"
    );
    assert_eq!(
        call(&mut provider, &respond(1, b"hi moon")),
        HostResponse::Done
    );
    assert_eq!(
        call(&mut provider, &respond(0, b"hi world")),
        HostResponse::Done
    );
    assert_eq!(
        call(&mut provider, &respond(0, b"again")),
        refused(ErrorKind::Malformed, "no request 0 waits for an answer"),
        "a request is answered once"
    );
    assert!(
        !caller_link.has_results(),
        "the answers wait for the delivery"
    );

    deliver_all(&bus);
    assert_eq!(
        caller_link.take_results(),
        [answer(1, b"hi moon"), answer(0, b"hi world")],
        "in the order they were answered"
    );
}

#[test]
fn a_request_goes_to_the_highest_version_its_range_takes() {
    let bus = Bus::new();
    let newer = services(
        &[StaticProvided {
            name: "greeting",
            version: "2.0.0",
        }],
        &[],
    );
    let older = services(
        &[StaticProvided {
            name: "greeting",
            version: "1.3.0",
        }],
        &[],
    );
    assert!(bus.install_services("test.newer", newer.clone()).is_empty());
    assert!(bus.install_services("test.older", older.clone()).is_empty());
    let (mut new_provider, new_link) = plugin_on(Some(&bus), "test.newer", newer);
    let (mut old_provider, old_link) = plugin_on(Some(&bus), "test.older", older);
    let (mut caller, _) = plugin_on(Some(&bus), CALLER, caller_services());
    for provider in [&mut new_provider, &mut old_provider] {
        assert_eq!(
            call(provider, &serve("greeting")),
            HostResponse::Pending { id: 0 }
        );
    }
    assert_eq!(
        call(&mut caller, &call_service("greeting", b"hi")),
        HostResponse::Pending { id: 0 }
    );
    deliver_all(&bus);
    assert_eq!(
        old_link.take_results(),
        [request(0, 0, b"hi")],
        "1.3.0 is in ^1.1"
    );
    assert!(!new_link.has_results(), "2.0.0 isn't");
}

#[test]
fn the_first_node_that_serves_gets_the_requests() {
    let bus = bus_with_both();
    let (mut first, first_link) = plugin_on(Some(&bus), GREETER, greeter_services());
    let (mut second, second_link) = plugin_on(Some(&bus), GREETER, greeter_services());
    let (mut caller, _) = plugin_on(Some(&bus), CALLER, caller_services());
    for provider in [&mut first, &mut second] {
        assert_eq!(
            call(provider, &serve("greeting")),
            HostResponse::Pending { id: 0 }
        );
    }
    assert_eq!(
        call(&mut caller, &call_service("greeting", b"a")),
        HostResponse::Pending { id: 0 }
    );
    deliver_all(&bus);
    assert_eq!(first_link.take_results(), [request(0, 0, b"a")]);
    assert!(!second_link.has_results());

    drop(first);
    drop(first_link);
    assert_eq!(
        call(&mut caller, &call_service("greeting", b"b")),
        HostResponse::Pending { id: 1 }
    );
    deliver_all(&bus);
    assert_eq!(
        second_link.take_results(),
        [request(0, 0, b"b")],
        "once the first is gone, the next node gets them"
    );
}

#[test]
fn a_call_the_host_refuses_says_why() {
    let bus = Bus::new();
    let (mut caller, link) = plugin_on(Some(&bus), CALLER, caller_services());
    assert_eq!(
        call(&mut caller, &call_service("Greeting", b"")),
        refused(
            ErrorKind::Malformed,
            "a service's name must be 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'"
        )
    );
    assert_eq!(
        call(&mut caller, &call_service("weather", b"")),
        refused(
            ErrorKind::Denied,
            "the plugin's services don't say it needs `weather`"
        )
    );
    assert_eq!(
        call(&mut caller, &call_service("greeting", b"")),
        refused(
            ErrorKind::Failed,
            "`test.caller` needs `greeting` ^1.1, which no installed plugin provides"
        ),
        "nothing is installed"
    );
    let unmet = bus.install_services(
        "test.old",
        services(
            &[StaticProvided {
                name: "greeting",
                version: "1.0.5",
            }],
            &[],
        ),
    );
    assert!(unmet.is_empty(), "it needs nothing");
    assert_eq!(
        call(&mut caller, &call_service("greeting", b"")),
        refused(
            ErrorKind::Failed,
            "`test.caller` needs `greeting` ^1.1, but the installed plugins provide only 1.0.5 \
             in `test.old`"
        )
    );
    let (mut no_bus, _) = plugin_on(None, CALLER, caller_services());
    assert_eq!(
        call(&mut no_bus, &call_service("greeting", b"")),
        refused(ErrorKind::Failed, "the app gives plugins no bus")
    );
    assert!(!link.has_results(), "a refused call gets no result");
}

#[test]
fn a_serve_the_host_refuses_says_why() {
    let bus = bus_with_both();
    let (mut provider, _) = plugin_on(Some(&bus), GREETER, greeter_services());
    assert_eq!(
        call(&mut provider, &serve("")),
        refused(
            ErrorKind::Malformed,
            "a service's name must be 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'"
        )
    );
    assert_eq!(
        call(&mut provider, &serve("weather")),
        refused(
            ErrorKind::Denied,
            "the plugin's services don't say it provides `weather`"
        )
    );
    assert_eq!(
        call(&mut provider, &serve("greeting")),
        HostResponse::Pending { id: 0 }
    );
    assert_eq!(
        call(&mut provider, &serve("greeting")),
        refused(ErrorKind::Malformed, "the node already serves `greeting`")
    );
    assert_eq!(
        call(&mut provider, &respond(0, b"")),
        refused(ErrorKind::Malformed, "no request 0 waits for an answer")
    );
    let (mut no_bus, _) = plugin_on(None, GREETER, greeter_services());
    assert_eq!(
        call(&mut no_bus, &serve("greeting")),
        refused(ErrorKind::Failed, "the app gives plugins no bus")
    );
}

#[test]
fn a_request_no_node_serves_fails() {
    let bus = bus_with_both();
    let (mut caller, link) = plugin_on(Some(&bus), CALLER, caller_services());
    assert_eq!(
        call(&mut caller, &call_service("greeting", b"")),
        HostResponse::Pending { id: 0 }
    );
    deliver_all(&bus);
    assert_eq!(
        link.take_results(),
        [failure(
            0,
            ErrorKind::Failed,
            "no node of `test.greeter` serves `greeting`"
        )]
    );
}

#[test]
fn forgetting_a_serve_call_fails_the_requests_it_got() {
    let bus = bus_with_both();
    let (mut provider, provider_link) = plugin_on(Some(&bus), GREETER, greeter_services());
    let (mut caller, caller_link) = plugin_on(Some(&bus), CALLER, caller_services());
    assert_eq!(
        call(&mut provider, &serve("greeting")),
        HostResponse::Pending { id: 0 }
    );
    for id in 0..2 {
        assert_eq!(
            call(&mut caller, &call_service("greeting", b"")),
            HostResponse::Pending { id }
        );
    }
    deliver_all(&bus);
    assert_eq!(provider_link.take_results().len(), 2);
    assert_eq!(
        call(&mut provider, &respond(1, b"done")),
        HostResponse::Done
    );
    assert_eq!(
        call(&mut provider, &HostRequest::Forget { id: 0 }),
        HostResponse::Done
    );
    let stopped = "the provider stopped serving the service before it answered";
    assert_eq!(
        caller_link.take_results(),
        [failure(0, ErrorKind::Failed, stopped)],
        "the request it hadn't answered fails at once"
    );
    deliver_all(&bus);
    assert_eq!(
        caller_link.take_results(),
        [answer(1, b"done")],
        "the answer it sent still arrives"
    );
    assert_eq!(
        call(&mut caller, &call_service("greeting", b"")),
        HostResponse::Pending { id: 2 }
    );
    deliver_all(&bus);
    assert_eq!(
        caller_link.take_results(),
        [failure(
            2,
            ErrorKind::Failed,
            "no node of `test.greeter` serves `greeting`"
        )],
        "the node no longer serves"
    );
    assert_eq!(
        call(&mut provider, &serve("greeting")),
        HostResponse::Pending { id: 1 },
        "it may serve again"
    );
}

#[test]
fn removing_the_provider_fails_the_requests_it_hadnt_answered() {
    let bus = bus_with_both();
    let (mut provider, provider_link) = plugin_on(Some(&bus), GREETER, greeter_services());
    let (mut caller, caller_link) = plugin_on(Some(&bus), CALLER, caller_services());
    assert_eq!(
        call(&mut provider, &serve("greeting")),
        HostResponse::Pending { id: 0 }
    );
    assert_eq!(
        call(&mut caller, &call_service("greeting", b"")),
        HostResponse::Pending { id: 0 }
    );
    deliver_all(&bus);
    drop(provider);
    assert!(!caller_link.has_results(), "the node still holds the inbox");
    drop(provider_link);
    assert_eq!(
        caller_link.take_results(),
        [failure(
            0,
            ErrorKind::Failed,
            "the plugin providing the service was removed before it answered"
        )]
    );
}

#[test]
fn a_forgotten_call_gets_no_answer() {
    let bus = bus_with_both();
    let (mut provider, provider_link) = plugin_on(Some(&bus), GREETER, greeter_services());
    let (mut caller, caller_link) = plugin_on(Some(&bus), CALLER, caller_services());
    assert_eq!(
        call(&mut provider, &serve("greeting")),
        HostResponse::Pending { id: 0 }
    );
    assert_eq!(
        call(&mut caller, &call_service("greeting", b"")),
        HostResponse::Pending { id: 0 }
    );
    assert_eq!(
        call(&mut caller, &HostRequest::Forget { id: 0 }),
        HostResponse::Done
    );
    deliver_all(&bus);
    assert_eq!(
        provider_link.take_results().len(),
        1,
        "the request still went"
    );
    assert_eq!(
        call(&mut provider, &respond(0, b"late")),
        HostResponse::Done
    );
    deliver_all(&bus);
    assert!(!caller_link.has_results(), "the answer is thrown away");
}

#[test]
fn requests_and_answers_carry_their_senders_licence() {
    let forbidden = Licence {
        export: LicenceRule::Allowed,
        redistribute: LicenceRule::Forbidden,
    };
    let bus = bus_with_both();
    let (mut provider, provider_link) = plugin_on(Some(&bus), GREETER, greeter_services());
    let (mut caller, caller_link) = plugin_on(Some(&bus), CALLER, caller_services());
    assert_eq!(
        call(&mut provider, &serve("greeting")),
        HostResponse::Pending { id: 0 }
    );
    caller_link.read_licence().set(Some(forbidden));
    assert_eq!(
        call(&mut caller, &call_service("greeting", b"")),
        HostResponse::Pending { id: 0 }
    );
    caller_link.read_licence().set(Some(Licence::default()));
    assert_eq!(
        call(&mut caller, &call_service("greeting", b"")),
        HostResponse::Pending { id: 1 }
    );
    assert_eq!(provider_link.inbox().received_licence(), Licence::default());
    deliver_all(&bus);
    assert_eq!(
        provider_link.inbox().received_licence(),
        forbidden,
        "the request joined the provider's record"
    );
    assert_eq!(call(&mut provider, &respond(1, b"")), HostResponse::Done);
    deliver_all(&bus);
    assert_eq!(
        caller_link.inbox().received_licence(),
        forbidden,
        "the provider's answer carries what it held"
    );
}

#[test]
fn a_plugin_with_services_is_journaled() {
    let (_, link) = plugin_on(None, CALLER, caller_services());
    assert!(link.journaled(), "it needs a service");
    let (_, link) = plugin_on(None, GREETER, greeter_services());
    assert!(link.journaled(), "it provides one");
    let (_, link) = plugin_on(None, "test.plain", Services::default());
    assert!(!link.journaled(), "it has none and no permission");
}

#[test]
fn a_provider_holds_a_limited_number_of_unanswered_requests() {
    let provider = NodeLink::default();
    let caller = NodeLink::default();
    let inbox = provider.inbox();
    inbox.open_stream(0);
    let from = |id| Caller::Node {
        inbox: caller.inbox().downgrade(),
        id,
    };
    for id in 0..MAX_UNANSWERED_REQUESTS {
        let id = u64::try_from(id).unwrap();
        inbox
            .push_request(0, b"", Licence::default(), from(id))
            .unwrap();
        if id % 1000 == 999 {
            // As the node reads them, so the unread limit doesn't end the stream first.
            assert_eq!(provider.take_results().len(), 1000);
        }
    }
    let too_many = HostError {
        kind: ErrorKind::TooLarge,
        message: alloc::format!(
            "the provider holds {MAX_UNANSWERED_REQUESTS} requests it hasn't answered"
        ),
    };
    assert_eq!(
        inbox.push_request(0, b"", Licence::default(), from(0)),
        Err(too_many)
    );
    inbox.answered(0);
    assert_eq!(
        inbox.push_request(0, b"", Licence::default(), from(0)),
        Ok(()),
        "answering one makes room"
    );
}

#[test]
fn a_provider_that_falls_behind_stops_serving() {
    let bus = bus_with_both();
    let (mut provider, provider_link) = plugin_on(Some(&bus), GREETER, greeter_services());
    let (mut caller, caller_link) = plugin_on(Some(&bus), CALLER, caller_services());
    assert_eq!(
        call(&mut provider, &serve("greeting")),
        HostResponse::Pending { id: 0 }
    );
    // One request the node hasn't read, as large as its unread messages may be.
    let unread = Caller::Node {
        inbox: caller_link.inbox().downgrade(),
        id: 100,
    };
    provider_link
        .inbox()
        .push_request(
            0,
            &vec![0; MAX_UNREAD_SOCKET_BYTES],
            Licence::default(),
            unread,
        )
        .unwrap();
    assert_eq!(
        call(&mut caller, &call_service("greeting", b"x")),
        HostResponse::Pending { id: 0 }
    );
    deliver_all(&bus);
    let fell_behind = "the plugin fell behind: its unread messages passed the host's limit";
    assert_eq!(
        caller_link.take_results(),
        [failure(0, ErrorKind::TooLarge, fell_behind)]
    );
    let results = provider_link.take_results();
    assert_eq!(
        results.last(),
        Some(&failure(0, ErrorKind::TooLarge, fell_behind)),
        "the serve call's last result"
    );
    assert_eq!(
        call(&mut provider, &serve("greeting")),
        HostResponse::Pending { id: 1 },
        "once the node has its serve call's failure, it may serve again"
    );
}

#[test]
fn a_serve_call_that_failed_gets_no_more_requests() {
    let bus = bus_with_both();
    let (mut first, first_link) = plugin_on(Some(&bus), GREETER, greeter_services());
    let (mut second, second_link) = plugin_on(Some(&bus), GREETER, greeter_services());
    let (mut caller, caller_link) = plugin_on(Some(&bus), CALLER, caller_services());
    for provider in [&mut first, &mut second] {
        assert_eq!(
            call(provider, &serve("greeting")),
            HostResponse::Pending { id: 0 }
        );
    }
    // The first node falls behind: a request as large as its unread messages may be, and
    // then one more, which fails its serve call before the node reads the failure.
    let unread = |id| Caller::Node {
        inbox: caller_link.inbox().downgrade(),
        id,
    };
    let first_inbox = first_link.inbox();
    let full = vec![0; MAX_UNREAD_SOCKET_BYTES];
    first_inbox
        .push_request(0, &full, Licence::default(), unread(100))
        .unwrap();
    assert!(
        first_inbox
            .push_request(0, b"x", Licence::default(), unread(101))
            .is_err()
    );
    assert_eq!(
        call(&mut caller, &call_service("greeting", b"hi")),
        HostResponse::Pending { id: 0 }
    );
    deliver_all(&bus);
    assert_eq!(
        second_link.take_results(),
        [request(0, 0, b"hi")],
        "the second node serves while the first's failure waits for it"
    );
}

#[test]
fn removing_a_providers_services_leaves_its_dependents_unmet() {
    let bus = bus_with_both();
    let dependents = bus.dependents(GREETER);
    assert_eq!(dependents.len(), 1, "the caller needs the greeter");
    bus.remove_services(GREETER);
    let unmet = bus.unmet_needs();
    assert_eq!(unmet.len(), 1);
    assert_eq!(
        unmet.first().map(|unmet| unmet.plugin.as_str()),
        Some(CALLER)
    );
    assert_eq!(bus.dependents(GREETER), [], "it meets nothing now");
}
