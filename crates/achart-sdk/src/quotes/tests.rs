use std::cell::RefCell;
use std::rc::Rc;

use achart_abi::quotes::{Report, encode_entries};
use achart_abi::{CallResult, HostRequest, HostResponse};
use achart_core::{Licence, LicenceRule};

use super::{EntryAnswer, MAX_REPORT_ANSWERS, Quote, QuoteAnswer, QuotedEntries, entries, report};
use crate::host::{ErrorKind, HostError, results, with_native_host};

/// Takes the entries from a host that answers Pending with id 9.
fn taken() -> QuotedEntries {
    let entries = with_native_host(
        |raw| {
            assert_eq!(HostRequest::decode(raw), Ok(HostRequest::QuotedEntries));
            Ok(HostResponse::Pending { id: 9 }.encode().unwrap())
        },
        entries,
    );
    entries.unwrap()
}

fn arrive(outcome: Result<Vec<u8>, HostError>) {
    results::arrive(vec![CallResult { id: 9, outcome }]).unwrap();
}

#[test]
fn the_newest_set_stands_in_for_those_before_it() {
    let mut entries = taken();
    assert_eq!(entries.newest(), None, "nothing arrived");
    arrive(Ok(encode_entries(&["A"]).unwrap()));
    arrive(Ok(encode_entries(&["A", "B"]).unwrap()));
    assert_eq!(entries.newest(), Some(Ok(vec!["A".into(), "B".into()])));
    assert_eq!(entries.newest(), None, "the set hasn't changed since");
}

#[test]
fn a_failed_or_damaged_set_is_an_error() {
    let mut entries = taken();
    arrive(Ok(vec![0]));
    let damaged = entries.newest().unwrap().unwrap_err();
    assert_eq!(damaged.kind, ErrorKind::Malformed);
    assert!(
        damaged.message.starts_with("couldn't decode the entries: "),
        "{damaged}"
    );
    let failure = HostError {
        kind: ErrorKind::Failed,
        message: "stopped".into(),
    };
    arrive(Err(failure.clone()));
    assert_eq!(entries.newest(), Some(Err(failure)));
}

#[test]
fn dropping_the_entries_forgets_the_call() {
    let entries = taken();
    let sent = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&sent);
    with_native_host(
        move |raw| {
            seen.borrow_mut().extend_from_slice(raw);
            Ok(HostResponse::Done.encode().unwrap())
        },
        || drop(entries),
    );
    assert_eq!(
        HostRequest::decode(&sent.borrow()),
        Ok(HostRequest::Forget { id: 9 })
    );
}

#[test]
fn a_report_goes_in_calls_of_at_most_100_answers() {
    let licence = Licence {
        export: LicenceRule::Forbidden,
        redistribute: LicenceRule::Allowed,
    };
    let answers: Vec<EntryAnswer> = (0..=MAX_REPORT_ANSWERS)
        .map(|index| EntryAnswer::new(index.to_string(), QuoteAnswer::Unknown))
        .collect();
    let sent = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&sent);
    let outcome = with_native_host(
        move |raw| {
            let Ok(HostRequest::ReportQuotes { report }) = HostRequest::decode(raw) else {
                panic!("only reports");
            };
            seen.borrow_mut().push(Report::decode(report).unwrap());
            Ok(HostResponse::Done.encode().unwrap())
        },
        {
            let answers = answers.clone();
            move || report(licence, &answers)
        },
    );
    assert_eq!(outcome, Ok(()));
    let (first, last) = answers.split_at(MAX_REPORT_ANSWERS);
    let expected = [first, last].map(|part| Report {
        licence,
        answers: part.to_vec(),
    });
    assert_eq!(*sent.borrow(), expected);
}

#[test]
fn a_report_that_breaks_a_rule_or_is_refused_is_an_error() {
    let endless = Quote {
        price: f64::INFINITY,
        decimals: 2,
        change: None,
        traded_at: None,
    };
    let broken = report(
        Licence::default(),
        &[EntryAnswer::new("A", QuoteAnswer::Quote(endless))],
    )
    .unwrap_err();
    assert_eq!(broken.kind, ErrorKind::Malformed);
    assert_eq!(
        broken.message,
        "the quotes contract expects a finite price and change"
    );
    let unheard = report(
        Licence::default(),
        &[EntryAnswer::new("A", QuoteAnswer::Unknown)],
    );
    assert_eq!(unheard.unwrap_err().kind, ErrorKind::Failed, "no host");
    assert_eq!(report(Licence::default(), &[]), Ok(()), "nothing to report");
}
