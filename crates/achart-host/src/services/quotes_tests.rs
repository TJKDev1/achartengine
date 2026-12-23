//! The host calls of a source's quotes instance, and what it may not call (ADR 0102).

use achart_abi::commands::Availability;
use achart_abi::manifest::{Manifest, Permission, Role};
use achart_abi::quotes::{EntryAnswer, Quote, QuoteAnswer, encode_report};
use achart_abi::services::{Provided, Services, Version};
use achart_abi::{ConnectionState, ErrorKind, HostError, HostRequest, HostResponse};
use achart_core::{Licence, LicenceRule};
use alloc::collections::BTreeSet;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use super::{HostServices, Logs};
use crate::link::{PanelMessage, ShellMessage};
use crate::test_runtime::{TestPlugin, TestRuntime};
use crate::{
    Bus, Grants, Limits, MAX_REPORTS_PER_UPDATE, MemoryStorage, NodeLink, Plugin, Quoted, Region,
    Runtime, copy_in, copy_out,
};

const REDISTRIBUTION_FORBIDDEN: Licence = Licence {
    export: LicenceRule::Allowed,
    redistribute: LicenceRule::Forbidden,
};

/// Services with a store, every bus permission and a service to serve, so only the kind of instance
/// makes the host refuse a call.
fn services() -> HostServices {
    let bus = Permission::Bus {
        publish: vec!["t".into()],
        subscribe: vec!["t".into()],
    };
    let manifest = Manifest {
        id: "test.exchange".into(),
        version: "1.0.0".into(),
        roles: vec![Role::Compute],
        permissions: vec![bus.clone(), Permission::Storage],
        name: None,
        icon: None,
    };
    let provided = Services {
        provides: vec![Provided {
            name: "s".into(),
            version: Version::parse("1.0.0").unwrap(),
        }],
        needs: Vec::new(),
    };
    HostServices::new(
        Logs::new(),
        Grants::new(&manifest, &[bus, Permission::Storage]),
    )
    .with_storage(
        "test.exchange",
        Rc::new(RefCell::new(MemoryStorage::new(100))),
    )
    .with_bus(Bus::new())
    .with_services("test.exchange", provided)
}

fn instance(services: HostServices) -> (TestPlugin<HostServices>, NodeLink) {
    let link = services.link();
    let limits = Limits {
        fuel: 1_000_000,
        memory_bytes: 8 << 20,
        deadline_ticks: None,
    };
    let plugin = TestRuntime.instantiate(&(), limits, services).unwrap();
    (plugin, link)
}

fn ask(plugin: &mut TestPlugin<HostServices>, request: &HostRequest<'_>) -> HostResponse {
    let region = copy_in(plugin, &request.encode().unwrap()).unwrap();
    let results = plugin
        .call("ask_host", &[region.ptr.into(), region.len.into()])
        .unwrap();
    let answer = copy_out(plugin, Region::unpack(results[0])).unwrap();
    HostResponse::decode(&answer).unwrap()
}

fn refusal(kind: ErrorKind, message: &str) -> HostResponse {
    HostResponse::Error(HostError {
        kind,
        message: message.into(),
    })
}

fn priced(price: f64) -> QuoteAnswer {
    QuoteAnswer::Quote(Quote {
        price,
        decimals: 2,
        change: None,
        traded_at: None,
    })
}

fn report(answers: &[(&str, QuoteAnswer)], licence: Licence) -> Vec<u8> {
    let answers: Vec<EntryAnswer> = answers
        .iter()
        .map(|(id, answer)| EntryAnswer::new(*id, answer.clone()))
        .collect();
    encode_report(licence, &answers).unwrap()
}

fn set(ids: &[&str]) -> BTreeSet<String> {
    ids.iter().map(|&id| id.into()).collect()
}

#[test]
fn an_instance_takes_its_entries_once_and_may_give_them_up() {
    let (mut quotes, link) = instance(services().for_quotes());
    let taken = ask(&mut quotes, &HostRequest::QuotedEntries);
    assert_eq!(taken, HostResponse::Pending { id: 0 });
    assert_eq!(link.quote_board().borrow().call, Some(0));
    assert!(link.inbox().is_serving(0));
    assert_eq!(
        ask(&mut quotes, &HostRequest::StorageKeys),
        HostResponse::Pending { id: 1 },
        "the next call has an id of its own"
    );
    let twice = refusal(
        ErrorKind::Malformed,
        "the instance took the entries to quote already",
    );
    assert_eq!(ask(&mut quotes, &HostRequest::QuotedEntries), twice);
    let forget = HostRequest::Forget { id: 0 };
    assert_eq!(ask(&mut quotes, &forget), HostResponse::Done);
    assert!(!link.inbox().is_serving(0), "it gets no more sets");
    assert_eq!(
        ask(&mut quotes, &forget),
        refusal(
            ErrorKind::Malformed,
            "no host call 0 is waiting for its result"
        ),
        "the call is over"
    );
    assert_eq!(ask(&mut quotes, &HostRequest::QuotedEntries), twice);
}

#[test]
fn only_answers_for_the_set_are_kept_and_the_latest_wins() {
    let (mut quotes, link) = instance(services().for_quotes());
    let mut send = |answers: &[(&str, QuoteAnswer)], licence| {
        let report = report(answers, licence);
        ask(&mut quotes, &HostRequest::ReportQuotes { report: &report })
    };
    let free = Licence::default();
    assert_eq!(send(&[("A", priced(1.0))], free), HostResponse::Done);
    let board = link.quote_board();
    assert_eq!(board.borrow().answer("A"), None, "nothing was asked yet");
    assert!(!board.borrow_mut().take_changed());

    board.borrow_mut().ask(&set(&["A", "B"]));
    let mixed = [
        ("A", priced(1.0)),
        ("stranger", priced(9.0)),
        ("A", priced(2.0)),
    ];
    assert_eq!(send(&mixed, REDISTRIBUTION_FORBIDDEN), HostResponse::Done);
    let latest = Quoted {
        answer: priced(2.0),
        licence: REDISTRIBUTION_FORBIDDEN,
    };
    assert_eq!(board.borrow().answer("A"), Some(latest.clone()));
    assert_eq!(board.borrow().answer("B"), None, "no answer yet");
    assert_eq!(board.borrow().answer("stranger"), None, "nobody asked");
    assert!(board.borrow_mut().take_changed());
    assert!(!board.borrow_mut().take_changed(), "once");

    send(&[("A", priced(2.0))], REDISTRIBUTION_FORBIDDEN);
    send(&[("stranger", priced(1.0))], free);
    assert!(!board.borrow_mut().take_changed(), "the same answer again");
    send(&[("A", priced(2.0))], free);
    assert!(board.borrow_mut().take_changed(), "another licence");

    board.borrow_mut().ask(&set(&["A", "C"]));
    assert!(board.borrow().answer("A").is_some(), "it stayed in the set");
    board.borrow_mut().ask(&set(&["C"]));
    board.borrow_mut().ask(&set(&["A", "C"]));
    assert_eq!(board.borrow().answer("A"), None, "it left the set");
}

#[test]
fn reports_are_limited_and_must_decode() {
    let (mut quotes, link) = instance(services().for_quotes());
    link.quote_board().borrow_mut().ask(&set(&["A"]));
    let mut send = |report: &[u8]| ask(&mut quotes, &HostRequest::ReportQuotes { report });
    let HostResponse::Error(damaged) = send(b"no report") else {
        panic!("a refusal");
    };
    assert_eq!(damaged.kind, ErrorKind::Malformed);
    assert!(
        damaged.message.starts_with("couldn't decode the report: "),
        "{damaged}"
    );
    // The damaged report counts, since the host decoded it.
    for _ in 1..MAX_REPORTS_PER_UPDATE {
        let full = report(&[("A", priced(1.0))], Licence::default());
        assert_eq!(send(&full), HostResponse::Done);
    }
    let late = report(&[("A", priced(2.0))], Licence::default());
    let refused = refusal(
        ErrorKind::TooLarge,
        "a quotes instance makes at most 16 reports in an update",
    );
    assert_eq!(send(&late), refused);
    assert_eq!(send(b"no report"), refused, "refused before it's decoded");
    let kept = |link: &NodeLink| link.quote_board().borrow().answer("A").unwrap().answer;
    assert_eq!(kept(&link), priced(1.0));
    link.quote_board().borrow_mut().start_update();
    assert_eq!(send(&late), HostResponse::Done);
    assert_eq!(kept(&link), priced(2.0), "the next update reports again");
}

#[test]
fn an_instance_reports_its_connection() {
    let (mut quotes, link) = instance(services().for_quotes());
    let report = HostRequest::ConnectionState(ConnectionState::Reconnecting);
    assert_eq!(ask(&mut quotes, &report), HostResponse::Done);
    assert_eq!(link.connection(), Some(ConnectionState::Reconnecting));
}

#[test]
fn an_instance_takes_no_part_in_the_bus_whatever_its_grants() {
    let calls = [
        HostRequest::Publish {
            topic: "t",
            message: b"m",
        },
        HostRequest::Subscribe { topic: "t" },
        HostRequest::CallService {
            service: "s",
            request: b"r",
        },
        HostRequest::Serve { service: "s" },
        HostRequest::Respond {
            request: 0,
            response: b"r",
        },
        HostRequest::HandleCommands,
        HostRequest::CommandState {
            command: "c",
            on: true,
        },
        HostRequest::CommandAvailability {
            command: "c",
            availability: Availability::Hidden,
        },
    ];
    let (mut quotes, _link) = instance(services().for_quotes());
    for call in calls {
        assert_eq!(
            ask(&mut quotes, &call),
            refusal(
                ErrorKind::Denied,
                "a quotes instance quotes entries for the app and takes no part in the bus"
            ),
            "{call:?}"
        );
    }
    let (mut node, _link) = instance(services());
    let serve = HostRequest::Serve { service: "s" };
    assert_eq!(
        ask(&mut node, &serve),
        HostResponse::Pending { id: 0 },
        "a node of the plugin may"
    );
}

#[test]
fn no_other_instance_makes_the_quotes_calls() {
    let report = report(&[], Licence::default());
    let calls = [
        HostRequest::QuotedEntries,
        HostRequest::ReportQuotes { report: &report },
    ];
    let only_quotes = "only a source's quotes instance makes this call";
    let palette = "a palette instance serves the app and takes no other part in the bus";
    for (case, services, message) in [
        ("a node", services(), only_quotes),
        ("a catalog", services().for_catalog(), only_quotes),
        ("a palette instance", services().for_palette(), palette),
    ] {
        let (mut plugin, link) = instance(services);
        for call in &calls {
            assert_eq!(
                ask(&mut plugin, call),
                refusal(ErrorKind::Denied, message),
                "{case}"
            );
        }
        assert_eq!(link.quote_board().borrow().call, None, "{case}");
    }
    let (mut panel, link) = instance(services());
    link.set_panel_message(Some(PanelMessage::Input));
    let (mut shell, link) = instance(services());
    link.set_shell_message(Some(ShellMessage::Input { acts: true }));
    for call in &calls {
        let refused = refusal(ErrorKind::Denied, only_quotes);
        assert_eq!(ask(&mut panel, call), refused, "a panel");
        assert_eq!(ask(&mut shell, call), refused, "the shell");
    }
}
