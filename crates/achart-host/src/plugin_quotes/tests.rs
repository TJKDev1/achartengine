use achart_abi::manifest::{Manifest, Role};
use achart_abi::quotes::{EntryAnswer, QuoteAnswer, decode_entries, encode_report};
use achart_abi::{ABI_VERSION, ConnectionState, HostRequest, Request, Response};
use achart_core::{Licence, NodeError, Rng, Timestamp};
use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::PluginQuotes;
use crate::test_runtime::{TestPlugin, TestRuntime};
use crate::{Grants, HostServices, Limits, Logs, PluginNode, Runtime};

const FUEL: u64 = 50;

type Quotes = PluginQuotes<TestPlugin<HostServices>>;

fn services() -> HostServices {
    let manifest = Manifest {
        id: "test.exchange".into(),
        version: "1.0.0".into(),
        roles: vec![Role::Compute],
        permissions: Vec::new(),
        ..Manifest::BLANK
    };
    HostServices::new(Logs::new(), Grants::new(&manifest, &[]))
}

fn no_ports() -> Response {
    Response::Ports {
        inputs: Vec::new(),
        outputs: Vec::new(),
        optional_inputs: Vec::new(),
    }
}

fn changes() -> Response {
    Response::Changes {
        outputs: Vec::new(),
        rng: Rng::new(1),
        update_again: false,
    }
}

/// Opens an instance that answers with `responses`, making `calls` before each.
fn open(responses: &[Response], calls: &[&[HostRequest<'_>]]) -> Result<Quotes, NodeError> {
    let services = services().for_quotes();
    let link = services.link();
    let limits = Limits {
        fuel: 100,
        memory_bytes: 4 << 20,
        deadline_ticks: None,
    };
    let mut plugin = TestRuntime.instantiate(&(), limits, services).unwrap();
    plugin.responses = responses.iter().map(|r| r.encode().unwrap()).collect();
    plugin.host_calls = calls
        .iter()
        .map(|calls| calls.iter().map(|call| call.encode().unwrap()).collect())
        .collect();
    PluginQuotes::open(plugin, b"settings", FUEL, 3, link)
}

fn requests(quotes: &Quotes) -> Vec<Request> {
    quotes
        .instance
        .plugin
        .requests
        .iter()
        .map(|request| Request::decode(request).unwrap())
        .collect()
}

fn set(ids: &[&str]) -> BTreeSet<String> {
    ids.iter().map(|&id| id.into()).collect()
}

fn error(message: &str) -> NodeError {
    NodeError {
        message: message.into(),
    }
}

const NO_CALL: &str = "the quotes instance doesn't take the entries to quote";

#[test]
fn an_instance_gets_each_set_and_answers_it() {
    let report = encode_report(
        Licence::default(),
        &[EntryAnswer::new("B", QuoteAnswer::Unknown)],
    )
    .unwrap();
    let mut quotes = open(
        &[no_ports(), changes()],
        &[
            &[HostRequest::QuotedEntries],
            &[
                HostRequest::ReportQuotes { report: &report },
                HostRequest::ConnectionState(ConnectionState::Connecting),
            ],
        ],
    )
    .unwrap();
    assert!(!quotes.has_work(), "nothing was asked");
    assert_eq!(quotes.connection(), None, "it reported none");
    quotes.ask(&set(&["B", "A"])).unwrap();
    assert!(quotes.has_work(), "the set waits");
    quotes.update(Timestamp(40)).unwrap();
    assert!(!quotes.has_work(), "the instance took it");
    assert_eq!(quotes.quoted("B").unwrap().answer, QuoteAnswer::Unknown);
    assert_eq!(quotes.quoted("A"), None, "no answer yet");
    assert!(quotes.take_changed());
    assert!(!quotes.take_changed());
    assert_eq!(quotes.connection(), Some(ConnectionState::Connecting));

    let requests = requests(&quotes);
    let [
        init,
        Request::Update {
            now,
            starting_over,
            rng,
            inputs,
            results,
            ..
        },
    ] = requests.as_slice()
    else {
        panic!("InitQuotes and one Update, got {requests:?}");
    };
    let expected = Request::InitQuotes {
        abi_version: ABI_VERSION,
        settings: b"settings".to_vec(),
    };
    assert_eq!(*init, expected);
    assert_eq!((*now, *starting_over), (Timestamp(40), true));
    assert_eq!(*rng, Rng::new(3), "the host's seed");
    assert_eq!(*inputs, Vec::<Vec<_>>::new());
    let [entries] = results.as_slice() else {
        panic!("one set, got {results:?}");
    };
    let entries = decode_entries(entries.outcome.as_ref().unwrap()).unwrap();
    assert_eq!(entries, ["A", "B"]);
}

#[test]
fn open_refuses_other_services_and_instances_that_dont_take_the_entries() {
    let node = services();
    let link = node.link();
    let limits = Limits {
        fuel: 100,
        memory_bytes: 1 << 16,
        deadline_ticks: None,
    };
    let plugin = TestRuntime.instantiate(&(), limits, node).unwrap();
    let refused = PluginQuotes::open(plugin, b"", FUEL, 3, link).unwrap_err();
    assert_eq!(
        refused,
        error("a quotes instance's services come from HostServices::for_quotes")
    );
    assert_eq!(open(&[no_ports()], &[]).unwrap_err(), error(NO_CALL));
    let gave_up: &[HostRequest<'_>] = &[HostRequest::QuotedEntries, HostRequest::Forget { id: 0 }];
    assert_eq!(open(&[no_ports()], &[gave_up]).unwrap_err(), error(NO_CALL));
    let ports = Response::Outputs(Vec::new());
    for (response, message) in [
        (
            Response::Error("the plugin has no quotes".into()),
            "the plugin has no quotes",
        ),
        (
            ports,
            "the plugin answered InitQuotes with something other than no ports",
        ),
    ] {
        let opened = open(&[response], &[&[HostRequest::QuotedEntries]]);
        assert_eq!(opened.unwrap_err(), error(message));
    }
}

#[test]
fn quotes_services_cant_run_a_node() {
    let services = services().for_quotes();
    let link = services.link();
    let limits = Limits {
        fuel: 100,
        memory_bytes: 1 << 16,
        deadline_ticks: None,
    };
    let plugin = TestRuntime.instantiate(&(), limits, services).unwrap();
    let refused = PluginNode::new(plugin, Role::Compute, b"", FUEL, link).unwrap_err();
    assert_eq!(
        refused,
        error("a quotes instance's services can't run a node; run it as a quotes instance")
    );
}

#[test]
fn a_set_past_the_limit_is_refused_and_the_one_before_stays() {
    let mut quotes = open(&[no_ports()], &[&[HostRequest::QuotedEntries]]).unwrap();
    let past: BTreeSet<String> = (0..=500).map(|index| format!("{index}")).collect();
    assert_eq!(
        quotes.ask(&past),
        Err(error(
            "the quotes contract expects a set of at most 500 entries to quote"
        ))
    );
    assert!(!quotes.has_work(), "the instance gets nothing");
}

#[test]
fn an_instance_that_gives_up_its_entries_or_traps_has_failed() {
    let mut quotes = open(
        &[no_ports(), changes()],
        &[
            &[HostRequest::QuotedEntries],
            &[HostRequest::Forget { id: 0 }],
        ],
    )
    .unwrap();
    assert_eq!(quotes.update(Timestamp(1)), Err(error(NO_CALL)));
    assert_eq!(quotes.ask(&set(&["A"])), Err(error(NO_CALL)));

    let mut quotes = open(&[no_ports()], &[&[HostRequest::QuotedEntries]]).unwrap();
    quotes.ask(&set(&["A"])).unwrap();
    let trapped = error("plugin trapped: no response left");
    assert_eq!(quotes.update(Timestamp(1)), Err(trapped.clone()));
    assert!(!quotes.has_work(), "it waits for nothing");
    assert_eq!(quotes.update(Timestamp(2)), Err(trapped));
    assert_eq!(quotes.ask(&set(&["B"])), Err(error(NO_CALL)));
}

#[test]
fn each_update_may_report_again() {
    let report = encode_report(Licence::default(), &[]).unwrap();
    let sixteen = vec![HostRequest::ReportQuotes { report: &report }; 16];
    let mut quotes = open(
        &[no_ports(), changes(), changes()],
        &[&[HostRequest::QuotedEntries], &sixteen, &sixteen],
    )
    .unwrap();
    quotes.update(Timestamp(1)).unwrap();
    quotes.update(Timestamp(2)).unwrap();
    let done = achart_abi::HostResponse::Done.encode().unwrap();
    let answers = &quotes.instance.plugin.host_answers;
    assert_eq!(answers.len(), 33);
    assert!(answers.iter().skip(1).all(|answer| *answer == done));
}
