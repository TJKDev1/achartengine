use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use achart_core::{Licence, LicenceRule, Timestamp};

use super::{
    Declaration, EntryAnswer, MAX_DECIMALS, MAX_ENTRIES, MAX_MESSAGE_BYTES, MAX_REPORT_ANSWERS,
    Quote, QuoteAnswer, QuoteChange, QuoteSince, QuotesError, Report, VERSION, check_declaration,
    decode_entries, encode_entries, valid_entry_id,
};
use crate::catalog::MAX_ID_BYTES;
use crate::{DecodeError, HostRequest, MAX_HOST_CALL_BYTES};

const PRICE: Quote = Quote {
    price: 1.5,
    decimals: 2,
    change: Some(QuoteChange {
        amount: -0.5,
        since: QuoteSince::DayBefore,
    }),
    traded_at: Some(Timestamp(7)),
};

fn report(answer: QuoteAnswer) -> Report {
    Report {
        licence: Licence::default(),
        answers: vec![EntryAnswer::new("A", answer)],
    }
}

/// `MAX_ID_BYTES` bytes that differ by `index`.
fn longest_id(index: usize) -> String {
    alloc::format!("{index:0>MAX_ID_BYTES$}")
}

fn expected(error: &DecodeError) -> (&'static str, usize) {
    let DecodeError::Malformed { expected, at } = *error else {
        panic!("a malformed value, got {error:?}");
    };
    (expected, at)
}

#[test]
fn a_set_keeps_its_ids_in_order() {
    let bytes = encode_entries(&["b", "a"]).unwrap();
    assert_eq!(bytes, [0x92, 0xa1, b'b', 0xa1, b'a']);
    assert_eq!(decode_entries(&bytes).unwrap(), ["b", "a"]);
}

#[test]
fn a_set_holds_up_to_the_limit_of_entries_each_once() {
    let full: Vec<String> = (0..MAX_ENTRIES).map(longest_id).collect();
    let bytes = encode_entries(&full).unwrap();
    assert_eq!(bytes.len(), 65_003, "the size MAX_ENTRIES' docs give");
    assert_eq!(decode_entries(&bytes).unwrap(), full);

    let over: Vec<String> = (0..=MAX_ENTRIES).map(longest_id).collect();
    assert_eq!(encode_entries(&over), Err(QuotesError::TooManyEntries));
    assert_eq!(encode_entries(&["a", "a"]), Err(QuotesError::RepeatedId));
    assert_eq!(encode_entries(&[""]), Err(QuotesError::IdOutOfRange));
    for (case, bytes, error) in [
        (
            "501 entries",
            [0xdc, 1, 0xf5].as_slice(),
            ("a set of at most 500 entries to quote", 0),
        ),
        (
            "an entry twice",
            &[0x92, 0xa1, b'a', 0xa1, b'a'],
            ("each entry to quote once", 3),
        ),
        (
            "an empty id",
            &[0x91, 0xa0],
            ("an entry's id of 1 to 128 bytes", 1),
        ),
    ] {
        assert_eq!(
            expected(&decode_entries(bytes).unwrap_err()),
            error,
            "{case}"
        );
    }
    assert_eq!(
        decode_entries(&[0x90, 0]),
        Err(DecodeError::TrailingBytes { at: 1 })
    );
}

#[test]
fn an_id_has_1_to_128_bytes() {
    assert!(!valid_entry_id(""));
    assert!(valid_entry_id("a"));
    assert!(valid_entry_id(&"a".repeat(MAX_ID_BYTES)));
    assert!(!valid_entry_id(&"a".repeat(MAX_ID_BYTES + 1)));
}

#[test]
fn the_report_layout_is_fixed() {
    let mut quote = vec![0x92, 0x92, 0, 1, 0x91, 0x92, 0xa1, b'A', 0x95, 0, 0xcb];
    quote.extend(1.5_f64.to_be_bytes());
    quote.extend([2, 0x92, 0xcb]);
    quote.extend((-0.5_f64).to_be_bytes());
    quote.extend([1, 7]);
    let licensed = Report {
        licence: Licence {
            export: LicenceRule::Allowed,
            redistribute: LicenceRule::Forbidden,
        },
        ..report(QuoteAnswer::Quote(PRICE))
    };
    assert_eq!(licensed.encode().unwrap(), quote);
    assert_eq!(Report::decode(&quote).unwrap(), licensed);

    let unknown = report(QuoteAnswer::Unknown);
    let bytes = [0x92, 0x92, 0, 0, 0x91, 0x92, 0xa1, b'A', 0x91, 1];
    assert_eq!(unknown.encode().unwrap(), bytes);
    assert_eq!(Report::decode(&bytes).unwrap(), unknown);

    let refused = report(QuoteAnswer::Refused {
        message: "no".into(),
    });
    let bytes = [
        0x92, 0x92, 0, 0, 0x91, 0x92, 0xa1, b'A', 0x92, 2, 0xa2, b'n', b'o',
    ];
    assert_eq!(refused.encode().unwrap(), bytes);
    assert_eq!(Report::decode(&bytes).unwrap(), refused);
}

#[test]
fn a_quote_goes_both_ways_with_and_without_its_optional_parts() {
    let previous_close = QuoteChange {
        amount: 3.0,
        since: QuoteSince::PreviousClose,
    };
    for quote in [
        PRICE,
        Quote {
            change: Some(previous_close),
            traded_at: None,
            ..PRICE
        },
        Quote {
            decimals: MAX_DECIMALS,
            change: None,
            ..PRICE
        },
    ] {
        let sent = report(QuoteAnswer::Quote(quote));
        assert_eq!(Report::decode(&sent.encode().unwrap()).unwrap(), sent);
    }
}

#[test]
fn a_full_report_fits_in_a_host_call() {
    let answer = QuoteAnswer::Refused {
        message: "m".repeat(MAX_MESSAGE_BYTES),
    };
    let mut full = Report {
        licence: Licence::default(),
        answers: (0..MAX_REPORT_ANSWERS)
            .map(|index| EntryAnswer::new(longest_id(index), answer.clone()))
            .collect(),
    };
    let bytes = full.encode().unwrap();
    assert_eq!(
        bytes.len(),
        39_207,
        "the size MAX_REPORT_ANSWERS' docs give"
    );
    assert_eq!(Report::decode(&bytes).unwrap(), full);
    let call = HostRequest::ReportQuotes { report: &bytes };
    assert!(call.encode().unwrap().len() <= MAX_HOST_CALL_BYTES as usize);

    full.answers
        .push(EntryAnswer::new("A", QuoteAnswer::Unknown));
    assert_eq!(full.encode(), Err(QuotesError::TooManyAnswers));
}

#[test]
fn the_encoder_refuses_what_breaks_a_rule() {
    let change = |amount| {
        Some(QuoteChange {
            amount,
            since: QuoteSince::DayBefore,
        })
    };
    let cases = [
        (
            QuoteAnswer::Quote(Quote {
                price: f64::NAN,
                ..PRICE
            }),
            QuotesError::NotFinite,
        ),
        (
            QuoteAnswer::Quote(Quote {
                change: change(f64::INFINITY),
                ..PRICE
            }),
            QuotesError::NotFinite,
        ),
        (
            QuoteAnswer::Quote(Quote {
                decimals: MAX_DECIMALS + 1,
                ..PRICE
            }),
            QuotesError::TooManyDecimals,
        ),
        (
            QuoteAnswer::Refused {
                message: "m".repeat(MAX_MESSAGE_BYTES + 1),
            },
            QuotesError::MessageTooLong,
        ),
    ];
    for (answer, error) in cases {
        assert_eq!(report(answer).encode(), Err(error));
    }
    let mut unnamed = report(QuoteAnswer::Unknown);
    unnamed.answers[0].id.clear();
    assert_eq!(unnamed.encode(), Err(QuotesError::IdOutOfRange));
}

/// The start of a report about the entry `A`, whose answer is `answer`.
fn about(answer: &[u8]) -> Vec<u8> {
    [&[0x92, 0x92, 0, 0, 0x91, 0x92, 0xa1, b'A'], answer].concat()
}

#[test]
fn the_decoder_refuses_a_report_that_breaks_a_rule_and_says_where() {
    let long = [&[0x92, 2, 0xda, 1, 1], "m".repeat(257).as_bytes()].concat();
    let answers = "an answer: a quote of 5 fields, [1] unknown or [2, message] refused";
    let cases = [
        (
            "101 answers",
            vec![0x92, 0x92, 0, 0, 0xdc, 0, 101],
            ("a report of at most 100 answers", 4),
        ),
        (
            "an unknown licence rule",
            vec![0x92, 0x92, 2, 0, 0x90],
            ("a licence rule: 0 allowed or 1 forbidden", 2),
        ),
        (
            "an empty id",
            vec![0x92, 0x92, 0, 0, 0x91, 0x92, 0xa0, 0x91, 1],
            ("an entry's id of 1 to 128 bytes", 6),
        ),
        ("an empty answer", about(&[0x90]), (answers, 8)),
        ("a tag no answer has", about(&[0x91, 3]), (answers, 8)),
        ("unknown with a field", about(&[0x92, 1, 0]), (answers, 8)),
        (
            "a message of 257 bytes",
            about(&long),
            ("a refusal's message of at most 256 bytes", 10),
        ),
    ];
    for (case, bytes, error) in cases {
        let refused = Report::decode(&bytes).unwrap_err();
        assert_eq!(expected(&refused), error, "{case}");
    }
    let trailing = [about(&[0x91, 1]), vec![0]].concat();
    assert_eq!(
        Report::decode(&trailing),
        Err(DecodeError::TrailingBytes { at: 10 })
    );
}

#[test]
fn the_decoder_refuses_a_quote_that_breaks_a_rule_and_says_where() {
    let f64 = |value: f64| [&[0xcb], value.to_be_bytes().as_slice()].concat();
    let quote = |parts: &[&[u8]]| about(&[&[0x95, 0], parts.concat().as_slice()].concat());
    let finite = "a finite price and change";
    let decimals = "a price of at most 18 decimals";
    let since = "what a change is since: 0 the previous close or 1 a day before";
    let cases = [
        (
            "an infinite price",
            quote(&[&f64(f64::INFINITY), &[2, 0xc0, 0xc0]]),
            (finite, 10),
        ),
        (
            "19 decimals",
            quote(&[&f64(1.0), &[19, 0xc0, 0xc0]]),
            (decimals, 19),
        ),
        (
            "decimals past a byte",
            quote(&[&f64(1.0), &[0xcd, 1, 0, 0xc0, 0xc0]]),
            (decimals, 19),
        ),
        (
            "a change that isn't a number",
            quote(&[&f64(1.0), &[2, 0x92], &f64(f64::NAN), &[1, 0xc0]]),
            (finite, 21),
        ),
        (
            "a change since nothing known",
            quote(&[&f64(1.0), &[2, 0x92], &f64(1.0), &[2, 0xc0]]),
            (since, 30),
        ),
    ];
    for (case, bytes, error) in cases {
        let refused = Report::decode(&bytes).unwrap_err();
        assert_eq!(expected(&refused), error, "{case}");
    }
}

#[test]
fn the_percent_is_of_the_earlier_price() {
    let percent = |price, amount| {
        let change = Some(QuoteChange {
            amount,
            since: QuoteSince::DayBefore,
        });
        Quote {
            price,
            change,
            ..PRICE
        }
        .change_percent()
    };
    assert_eq!(percent(105.0, 5.0), Some(5.0), "up from 100");
    assert_eq!(percent(75.0, -25.0), Some(-25.0), "down from 100");
    assert_eq!(percent(-5.0, 5.0), Some(50.0), "up from -10");
    assert_eq!(percent(5.0, 5.0), None, "from 0");
    assert_eq!(percent(f64::MAX, f64::MAX / 2.0), Some(100.0));
    assert_eq!(percent(1e308, -1e308), None, "from past an f64");
    assert_eq!(percent(1e300 + 1.0, 1e300), None, "too close to 0 to tell");
    let unchanged = Quote {
        change: None,
        ..PRICE
    };
    assert_eq!(unchanged.change_percent(), None, "without a change");
}

#[test]
fn a_plugin_declares_its_quotes_with_the_service_and_a_catalog() {
    let declared = |provided, quotes, catalog| {
        check_declaration(Declaration {
            provided,
            quotes,
            catalog,
        })
    };
    assert_eq!(declared(None, false, false), Ok(()), "no quotes");
    assert_eq!(declared(None, false, true), Ok(()), "only a catalog");
    assert_eq!(declared(Some(VERSION), true, true), Ok(()));
    assert_eq!(declared(Some("0.1.9"), true, true), Ok(()));
    assert_eq!(
        declared(Some(VERSION), false, true),
        Err("a plugin that provides source.quotes needs quotes")
    );
    assert_eq!(
        declared(None, true, true),
        Err("a plugin with quotes must provide source.quotes")
    );
    assert_eq!(
        declared(Some(VERSION), true, false),
        Err("a plugin with quotes needs a catalog")
    );
    assert_eq!(
        declared(Some("0.2.0"), true, true),
        Err("a plugin must provide source.quotes in a version the SDK's quotes module speaks")
    );
}

#[test]
fn every_error_names_its_rule() {
    let limits = [
        (QuotesError::TooManyEntries, MAX_ENTRIES),
        (QuotesError::IdOutOfRange, MAX_ID_BYTES),
        (QuotesError::TooManyAnswers, MAX_REPORT_ANSWERS),
        (QuotesError::TooManyDecimals, usize::from(MAX_DECIMALS)),
        (QuotesError::MessageTooLong, MAX_MESSAGE_BYTES),
    ];
    for (error, limit) in limits {
        let message = error.to_string();
        assert!(message.starts_with("the quotes contract expects "));
        assert!(message.contains(&limit.to_string()), "{message}: {limit}");
    }
}
