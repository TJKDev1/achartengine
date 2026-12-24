use super::{
    ABI_VERSION, Request, Response, encode_init, encode_init_catalog, encode_init_palette,
    encode_init_quotes, encode_outputs_for, encode_update,
};
use crate::manifest::Orders;
use crate::{CallResult, DecodeError, ErrorKind, HostError};
use achart_core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Rng, Schema, Timestamp,
};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

fn closes(values: &[f64]) -> Dataset {
    let times = (0..values.len())
        .map(|row| Timestamp(i64::try_from(row).unwrap()))
        .collect();
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("close", ColumnValues::F64(values.to_vec())),
        ],
        Some("time"),
    )
    .unwrap()
}

fn requests() -> impl Iterator<Item = Request> {
    node_and_tool_requests()
        .into_iter()
        .chain(init_service_requests())
        .chain(series_requests())
}

fn node_and_tool_requests() -> [Request; 7] {
    [
        Request::Init {
            abi_version: ABI_VERSION,
            settings: vec![0x92, 0xa5, b'c', b'l', b'o', b's', b'e', 20],
            orders: None,
        },
        Request::Init {
            abi_version: ABI_VERSION,
            settings: Vec::new(),
            orders: Some(Orders::Paper),
        },
        Request::Init {
            abi_version: ABI_VERSION,
            settings: Vec::new(),
            orders: Some(Orders::Live),
        },
        Request::Update {
            now: Timestamp(-60_000),
            starting_over: true,
            load_older: Some(Timestamp(-120_000)),
            rng: Rng::new(3),
            inputs: vec![vec![Change::Reset(closes(&[1.0, 2.0]))], Vec::new()],
            results: vec![
                CallResult {
                    id: 7,
                    outcome: Ok(vec![0xc3]),
                },
                CallResult {
                    id: u64::MAX,
                    outcome: Err(HostError {
                        kind: ErrorKind::Failed,
                        message: "the host is offline".into(),
                    }),
                },
            ],
        },
        Request::Update {
            now: Timestamp(i64::MAX),
            starting_over: false,
            load_older: None,
            rng: Rng::from_state([u64::MAX, 0, 1, 0]).unwrap(),
            inputs: Vec::new(),
            results: Vec::new(),
        },
        Request::OutputsFor {
            inputs: vec![closes(&[]).schema(), tagged_schema()],
        },
        Request::OutputsFor { inputs: Vec::new() },
    ]
}

fn init_service_requests() -> [Request; 5] {
    [
        Request::InitCatalog {
            abi_version: ABI_VERSION,
            settings: vec![0x81, 0xa1, b'x', 1],
        },
        Request::InitCatalog {
            abi_version: 0,
            settings: Vec::new(),
        },
        Request::InitQuotes {
            abi_version: ABI_VERSION,
            settings: vec![1, 2, 3],
        },
        Request::InitPalette {
            abi_version: ABI_VERSION,
            settings: vec![0x81, 0xa1, b'y', 2],
        },
        Request::InitPalette {
            abi_version: 0,
            settings: Vec::new(),
        },
    ]
}

fn series_requests() -> [Request; 3] {
    [
        Request::Bind {
            settings: vec![0x81, 0xa1, b'x', 1],
        },
        Request::Feed {
            inputs: vec![vec![Change::Reset(closes(&[1.0]))], Vec::new()],
        },
        Request::DrawSeries {
            settings: Vec::new(),
            frame: crate::series::tests::frame(),
        },
    ]
}

/// A schema with a tag and no key.
fn tagged_schema() -> Schema {
    Schema {
        columns: vec![ColumnSpec::new("quantity", ColumnType::F64)],
        key: None,
        tags: vec!["orders".into()],
    }
}

fn responses() -> [Response; 10] {
    [
        Response::Ports {
            inputs: vec![Schema {
                columns: vec![ColumnSpec::new("close", ColumnType::F64)],
                key: Some(ColumnType::Timestamp),
                tags: Vec::new(),
            }],
            outputs: vec![closes(&[]).schema(), closes(&[]).schema()],
            optional_inputs: Vec::new(),
        },
        Response::Changes {
            outputs: vec![
                vec![
                    Change::Append(closes(&[3.0])),
                    Change::UpdateLast(closes(&[4.0])),
                ],
                Vec::new(),
            ],
            rng: Rng::new(4),
            update_again: false,
        },
        Response::Changes {
            outputs: Vec::new(),
            rng: Rng::new(5),
            update_again: false,
        },
        Response::Changes {
            outputs: vec![vec![Change::Reset(closes(&[1.0]))]],
            rng: Rng::new(6),
            update_again: true,
        },
        Response::Error("the period must be positive".into()),
        Response::Outputs(vec![closes(&[]).schema(), tagged_schema()]),
        Response::Outputs(Vec::new()),
        Response::Bound(crate::series::tests::bound()),
        Response::Fed,
        Response::SeriesDrawn(crate::series::tests::drawn()),
    ]
}

#[test]
fn requests_and_responses_round_trip() {
    for request in requests() {
        assert_eq!(
            Request::decode(&request.encode().unwrap()).unwrap(),
            request
        );
    }
    for response in responses() {
        assert_eq!(
            Response::decode(&response.encode().unwrap()).unwrap(),
            response
        );
    }
}

#[test]
fn the_borrowing_encoders_match_the_requests() {
    let settings = [1, 2, 3];
    for orders in [None, Some(Orders::Paper), Some(Orders::Live)] {
        let init = Request::Init {
            abi_version: ABI_VERSION,
            settings: settings.to_vec(),
            orders,
        };
        assert_eq!(encode_init(&settings, orders), init.encode(), "{orders:?}");
    }

    let changes = [Change::Append(closes(&[5.0]))];
    let update = Request::Update {
        now: Timestamp(9),
        starting_over: false,
        load_older: Some(Timestamp(4)),
        rng: Rng::new(6),
        inputs: vec![changes.to_vec(), Vec::new()],
        results: vec![CallResult {
            id: 2,
            outcome: Ok(Vec::new()),
        }],
    };
    let results = [CallResult {
        id: 2,
        outcome: Ok(Vec::new()),
    }];
    let mut rng = Rng::new(6);
    let mut context = Context::new(Timestamp(9), &mut rng, false).with_load_older(Timestamp(4));
    assert_eq!(
        encode_update(&mut context, &[&changes, &[]], &results),
        update.encode()
    );

    let inputs = [closes(&[]).schema(), tagged_schema()];
    let outputs_for = Request::OutputsFor {
        inputs: inputs.to_vec(),
    };
    assert_eq!(encode_outputs_for(&inputs), outputs_for.encode());

    let init_catalog = Request::InitCatalog {
        abi_version: ABI_VERSION,
        settings: settings.to_vec(),
    };
    assert_eq!(encode_init_catalog(&settings), init_catalog.encode());

    let init_palette = Request::InitPalette {
        abi_version: ABI_VERSION,
        settings: settings.to_vec(),
    };
    assert_eq!(encode_init_palette(&settings), init_palette.encode());

    let init_quotes = Request::InitQuotes {
        abi_version: ABI_VERSION,
        settings: settings.to_vec(),
    };
    assert_eq!(encode_init_quotes(&settings), init_quotes.encode());
}

#[test]
fn the_init_layout_is_fixed() {
    for (orders, encoded) in [
        (None, 0xc0),
        (Some(Orders::Paper), 0xc2),
        (Some(Orders::Live), 0xc3),
    ] {
        let init = Request::Init {
            abi_version: 7,
            settings: vec![0xab],
            orders,
        };
        assert_eq!(
            init.encode().unwrap(),
            [0x94, 0, 7, 0xc4, 1, 0xab, encoded],
            "{orders:?}"
        );
    }
}

#[test]
fn the_init_catalog_layout_is_fixed() {
    let init_catalog = Request::InitCatalog {
        abi_version: 7,
        settings: vec![0xab],
    };
    assert_eq!(init_catalog.encode().unwrap(), [0x93, 17, 7, 0xc4, 1, 0xab]);
}

#[test]
fn the_init_quotes_layout_is_fixed() {
    let init_quotes = Request::InitQuotes {
        abi_version: 7,
        settings: vec![0xab],
    };
    assert_eq!(init_quotes.encode().unwrap(), [0x93, 19, 7, 0xc4, 1, 0xab]);
}

#[test]
fn the_init_palette_layout_is_fixed() {
    let init_palette = Request::InitPalette {
        abi_version: 7,
        settings: vec![0xab],
    };
    assert_eq!(
        init_palette.encode().unwrap(),
        [0x93, 18, 7, 0xc4, 1, 0xab],
        "InitPalette layout"
    );
}

#[test]
fn a_request_for_older_rows_is_an_integer_after_starting_over() {
    let update = |load_older| Request::Update {
        now: Timestamp(1),
        starting_over: false,
        load_older,
        rng: Rng::from_state([1, 2, 3, 4]).unwrap(),
        inputs: Vec::new(),
        results: Vec::new(),
    };
    let rng_and_rest = [0x94, 1, 2, 3, 4, 0x90, 0x90];
    for (load_older, encoded, case) in [
        (None, vec![0xc0], "no request is nil"),
        (Some(Timestamp(-2)), vec![0xfe], "a time is an integer"),
        (
            Some(Timestamp(200)),
            vec![0xcc, 200],
            "a time past a fixint",
        ),
    ] {
        let mut expected = vec![0x97, 1, 1, 0xc2];
        expected.extend(encoded);
        expected.extend(rng_and_rest);
        assert_eq!(update(load_older).encode().unwrap(), expected, "{case}");
    }
}

#[test]
fn a_request_for_older_rows_that_isnt_a_time_is_refused() {
    let mut bytes = Request::Update {
        now: Timestamp(1),
        starting_over: false,
        load_older: None,
        rng: Rng::new(1),
        inputs: Vec::new(),
        results: Vec::new(),
    }
    .encode()
    .unwrap();
    assert_eq!(bytes.get(4), Some(&0xc0), "the nil request");
    bytes[4] = 0xc3;
    assert_eq!(
        Request::decode(&bytes),
        Err(DecodeError::Malformed {
            expected: "the time to load older rows from: nil or an integer",
            at: 4,
        })
    );
}

#[test]
fn a_schemas_tags_follow_its_key() {
    let tagged = Response::Ports {
        inputs: Vec::new(),
        outputs: vec![Schema {
            columns: Vec::new(),
            key: None,
            tags: vec!["ab".into()],
        }],
        optional_inputs: Vec::new(),
    };
    assert_eq!(
        tagged.encode().unwrap(),
        [
            0x93, 0, 0x90, 0x91, 0x93, 0x90, 0xc0, 0x91, 0xa2, b'a', b'b'
        ]
    );
}

#[test]
fn the_layout_is_fixed() {
    let rng = Rng::from_state([1, 2, 3, 0x80]).unwrap();
    let update = Request::Update {
        now: Timestamp(-1),
        starting_over: true,
        load_older: None,
        rng: rng.clone(),
        inputs: vec![Vec::new()],
        results: vec![
            CallResult {
                id: 5,
                outcome: Ok(vec![0xab]),
            },
            CallResult {
                id: 6,
                outcome: Err(HostError {
                    kind: ErrorKind::TooLarge,
                    message: "no".into(),
                }),
            },
        ],
    };
    assert_eq!(
        update.encode().unwrap(),
        [
            0x97, 1, 0xff, 0xc3, 0xc0, // Update, the time, starting over, no older rows
            0x94, 1, 2, 3, 0xcc, 0x80, // the generator
            0x91, 0x90, // one input with no changes
            0x92, 0x93, 5, 0, 0xc4, 1, 0xab, // results: a value
            0x94, 6, 1, 2, 0xa2, b'n', b'o', // a failure, too large
        ]
    );
    let keyless = Schema::default();
    let outputs_for = Request::OutputsFor {
        inputs: vec![keyless],
    };
    assert_eq!(
        outputs_for.encode().unwrap(),
        [0x92, 2, 0x91, 0x93, 0x90, 0xc0, 0x90]
    );
}

/// A Ports response of a node with three inputs that says `optional` of them are optional.
fn ports_with_optional(optional: &[u8]) -> Vec<u8> {
    let schema = [0x93, 0x90, 0xc0, 0x90];
    let mut bytes = vec![0x94, 0, 0x93];
    for _ in 0..3 {
        bytes.extend(schema);
    }
    bytes.push(0x90);
    bytes.push(0x90 + u8::try_from(optional.len()).unwrap());
    bytes.extend(optional);
    bytes
}

#[test]
fn optional_inputs_are_the_nodes_own_in_ascending_order() {
    for optional in [&[][..], &[0], &[2], &[0, 1, 2]] {
        let decoded = Response::decode(&ports_with_optional(optional));
        let expected: Vec<usize> = optional.iter().map(|&port| port.into()).collect();
        assert!(
            matches!(
                &decoded,
                Ok(Response::Ports { optional_inputs, .. }) if *optional_inputs == expected
            ),
            "{optional:?}: {decoded:?}"
        );
    }
    // The list's first number is at byte 17.
    let cases = [(&[3][..], 17), (&[1, 1], 18), (&[2, 0], 18)];
    for (optional, at) in cases {
        assert_eq!(
            Response::decode(&ports_with_optional(optional)),
            Err(DecodeError::Malformed {
                expected: "the numbers of inputs the node has, in ascending order",
                at,
            }),
            "{optional:?}"
        );
    }
}

#[test]
fn the_response_layout_is_fixed() {
    let rng = Rng::from_state([1, 2, 3, 0x80]).unwrap();
    let error = Response::Error("no".into()).encode();
    assert_eq!(error.unwrap(), [0x92, 2, 0xa2, b'n', b'o']);
    let ports = Response::Ports {
        inputs: Vec::new(),
        outputs: Vec::new(),
        optional_inputs: Vec::new(),
    };
    assert_eq!(ports.encode().unwrap(), [0x93, 0, 0x90, 0x90]);
    let with_optional = Response::Ports {
        inputs: vec![Schema::default(), Schema::default()],
        outputs: Vec::new(),
        optional_inputs: vec![1],
    };
    assert_eq!(
        with_optional.encode().unwrap(),
        [
            0x94, 0, // Ports with optional inputs
            0x92, 0x93, 0x90, 0xc0, 0x90, 0x93, 0x90, 0xc0, 0x90, // two inputs
            0x90, // no outputs
            0x91, 1, // input 1 is optional
        ]
    );
    let changes = Response::Changes {
        outputs: vec![Vec::new()],
        rng,
        update_again: false,
    };
    assert_eq!(
        changes.encode().unwrap(),
        [0x93, 1, 0x91, 0x90, 0x94, 1, 2, 3, 0xcc, 0x80]
    );
    let outputs = Response::Outputs(vec![Schema::default()]).encode();
    assert_eq!(outputs.unwrap(), [0x92, 3, 0x91, 0x93, 0x90, 0xc0, 0x90]);
}

#[test]
fn unknown_messages_are_refused() {
    let expected_request = "a request: tag 0 to 8 or 17 to 19, with its fields";
    let expected_response = "a response: tag 0 to 9, with its fields";
    for bytes in [
        &[0x92, 9, 0x90][..],          // tag 9
        &[0x92, 16, 0x90],             // tag 16
        &[0x92, 19, 0x90],             // tag 19
        &[0x92, 17, 0],                // a catalog init of 2 fields
        &[0x94, 17, 0, 0xc4, 0, 0xc0], // a catalog init of 4 fields, as Init has
        &[0x92, 18, 0],                // a palette init of 2 fields
        &[0x94, 18, 0, 0xc4, 0, 0xc0], // a palette init of 4 fields, as Init has
        &[0x92, 3, 0x90],              // a create of 2 fields
        &[0x93, 6, 0xc4, 0, 0],        // a bind of 3 fields
        &[0x91, 7],                    // a feed of 1 field
        &[0x92, 8, 0xc4, 0],           // a draw series of 2 fields
        &[0x93, 2, 0x90, 0x90],        // outputs for of 3 fields
        &[0x95, 1, 0, 0, 0, 0],        // an update of 5 fields, as before ABI version 4
        &[0x92, 0, 0],                 // an init of 2 fields
        &[0x93, 0, 9, 0xc4, 0],        // an init of 3 fields, as before ABI version 9
        // An update of 6 fields, as before ABI version 10
        &[0x96, 1, 0, 0xc2, 0x94, 1, 2, 3, 4, 0x90, 0x90],
    ] {
        assert!(
            matches!(
                Request::decode(bytes),
                Err(DecodeError::Malformed { expected, .. }) if expected == expected_request
            ),
            "{bytes:x?}"
        );
    }
    for bytes in [
        &[0x92, 10, 0x90][..],                       // tag 10
        &[0x92, 7, 0x90],                            // bound of 2 fields
        &[0x92, 8, 0x90],                            // fed of 2 fields
        &[0x92, 9, 0x90],                            // series drawn of 2 fields
        &[0x92, 6, 0x90],                            // drawn of 2 fields
        &[0x93, 3, 0x90, 0x90],                      // outputs of 3 fields
        &[0x93, 2, 0, 0],                            // an error of 3 fields
        &[0x92, 0, 0x90],                            // ports of 2 fields
        &[0x92, 1, 0x90],                            // changes of 2 fields
        &[0x95, 1, 0x90, 0x94, 1, 2, 3, 4, 0xc3, 0], // changes of 5 fields
    ] {
        assert!(
            matches!(
                Response::decode(bytes),
                Err(DecodeError::Malformed { expected, .. }) if expected == expected_response
            ),
            "{bytes:x?}"
        );
    }
}

#[test]
fn bytes_after_a_message_are_refused() {
    let mut bytes = Response::Error("no".into()).encode().unwrap();
    bytes.push(0);
    assert_eq!(
        Response::decode(&bytes),
        Err(DecodeError::TrailingBytes { at: 5 })
    );
    let mut bytes = node_and_tool_requests()[0].encode().unwrap();
    let at = bytes.len();
    bytes.push(0);
    assert_eq!(
        Request::decode(&bytes),
        Err(DecodeError::TrailingBytes { at })
    );
}

#[test]
fn every_truncated_message_is_an_error() {
    for request in requests() {
        let bytes = request.encode().unwrap();
        for len in 0..bytes.len() {
            assert!(
                Request::decode(bytes.get(..len).unwrap()).is_err(),
                "{request:?}, {len} bytes"
            );
        }
    }
    for response in responses() {
        let bytes = response.encode().unwrap();
        for len in 0..bytes.len() {
            assert!(
                Response::decode(bytes.get(..len).unwrap()).is_err(),
                "{response:?}, {len} bytes"
            );
        }
    }
}

#[test]
fn versions_past_u32_are_refused() {
    let bytes = [0x94, 0, 0xcf, 0, 0, 0, 1, 0, 0, 0, 0, 0xc4, 0, 0xc0];
    assert_eq!(
        Request::decode(&bytes),
        Err(DecodeError::Malformed {
            expected: "an ABI version that fits in u32",
            at: 2,
        })
    );
}

#[test]
fn a_generator_state_of_all_zeros_or_the_wrong_length_is_refused() {
    let zeros = [0x93, 1, 0x90, 0x94, 0, 0, 0, 0];
    assert_eq!(
        Response::decode(&zeros),
        Err(DecodeError::Malformed {
            expected: "a generator's state: not all zeros",
            at: 3,
        })
    );
    let three_words = [0x93, 1, 0x90, 0x93, 1, 2, 3];
    assert_eq!(
        Response::decode(&three_words),
        Err(DecodeError::Malformed {
            expected: "a generator's state: an array of 4 integers",
            at: 3,
        })
    );
}

#[test]
fn a_call_result_with_an_unknown_outcome_is_refused() {
    let mut bytes = Request::Update {
        now: Timestamp(0),
        starting_over: false,
        load_older: None,
        rng: Rng::new(1),
        inputs: Vec::new(),
        results: vec![CallResult {
            id: 3,
            outcome: Ok(Vec::new()),
        }],
    }
    .encode()
    .unwrap();
    // The bytes end with the result's outcome, 0, and its empty `bin`.
    let outcome = bytes.len() - 3;
    assert_eq!(bytes[outcome..], [0, 0xc4, 0], "the result's tail");
    bytes[outcome] = 2;
    assert_eq!(
        Request::decode(&bytes),
        Err(DecodeError::Malformed {
            expected: "a call result's outcome: 0 or 1",
            at: outcome,
        })
    );
}

#[test]
fn a_call_result_with_the_other_outcomes_fields_is_refused() {
    let update = |outcome| Request::Update {
        now: Timestamp(0),
        starting_over: false,
        load_older: None,
        rng: Rng::new(1),
        inputs: Vec::new(),
        results: vec![CallResult { id: 3, outcome }],
    };
    let value = update(Ok(Vec::new())).encode().unwrap();
    let failure = update(Err(HostError {
        kind: ErrorKind::Denied,
        message: String::new(),
    }))
    .encode()
    .unwrap();
    // A value is `[3, 0, bin]` and a failure `[3, 1, kind, str]`, each the end of the bytes.
    let value_at = value.len() - 5;
    let failure_at = failure.len() - 5;
    assert_eq!(value[value_at..], [0x93, 3, 0, 0xc4, 0], "a value");
    assert_eq!(failure[failure_at..], [0x94, 3, 1, 0, 0xa0], "a failure");
    let mut cases = [(value, value_at), (failure, failure_at)];
    for (bytes, at) in &mut cases {
        // Swap the outcomes, keeping each one's field count.
        bytes[*at + 2] ^= 1;
        assert_eq!(
            Request::decode(bytes),
            Err(DecodeError::Malformed {
                expected: "a call result: [id, 0, value] or [id, 1, kind, message]",
                at: *at,
            }),
            "{bytes:x?}"
        );
    }
}

#[test]
fn a_call_result_of_too_few_fields_is_refused_before_its_outcome() {
    let mut bytes = Request::Update {
        now: Timestamp(0),
        starting_over: false,
        load_older: None,
        rng: Rng::new(1),
        inputs: Vec::new(),
        results: Vec::new(),
    }
    .encode()
    .unwrap();
    // Swap the empty results for `[[3], 7]`. Read as a whole result, `[3]` would take 7 as its
    // outcome, and the error would point at the 7 instead of at `[3]`.
    assert_eq!(bytes.pop(), Some(0x90), "the empty results");
    let at = bytes.len() + 1;
    bytes.extend([0x92, 0x91, 3, 7]);
    assert_eq!(
        Request::decode(&bytes),
        Err(DecodeError::Malformed {
            expected: "a call result: [id, 0, value] or [id, 1, kind, message]",
            at,
        })
    );
}

#[test]
fn abi_11_numbers_every_request_and_response_once() {
    use crate::{panel, shell};
    let mut requests = vec![
        super::INIT,
        super::UPDATE,
        super::OUTPUTS_FOR,
        super::CREATE,
        super::DRAG,
        super::DRAW,
        super::BIND,
        super::FEED,
        super::DRAW_SERIES,
        panel::THEME,
        panel::VIEW,
        panel::INPUT,
        shell::START,
        shell::INSTALLED,
        shell::VIEW,
        shell::COMMAND,
        shell::SAVE,
        super::INIT_CATALOG,
        super::INIT_PALETTE,
        super::INIT_QUOTES,
        panel::APP_DATA,
    ];
    requests.sort_unstable();
    assert_eq!(requests, (0..=20).collect::<Vec<u64>>(), "requests");
    let mut responses = vec![
        super::PORTS,
        super::CHANGES,
        super::ERROR,
        super::OUTPUTS,
        super::CREATED,
        super::DRAGGED,
        super::DRAWN,
        super::BOUND,
        super::FED,
        super::SERIES_DRAWN,
        panel::DONE,
        panel::VIEWED,
        panel::HANDLED,
        shell::VIEWED,
        shell::SAVED,
    ];
    responses.sort_unstable();
    assert_eq!(responses, (0..=14).collect::<Vec<u64>>(), "responses");
}

#[test]
fn a_panel_or_shell_tag_isnt_a_compute_message() {
    for tag in 9..=16 {
        assert_eq!(
            Request::decode(&[0x91, tag]),
            Err(DecodeError::Malformed {
                expected: "a request: tag 0 to 8 or 17 to 19, with its fields",
                at: 0
            }),
            "request {tag}, which PanelRequest or ShellRequest decodes"
        );
    }
    for tag in 10..=14 {
        assert_eq!(
            Response::decode(&[0x91, tag]),
            Err(DecodeError::Malformed {
                expected: "a response: tag 0 to 9, with its fields",
                at: 0
            }),
            "response {tag}, which PanelResponse or ShellResponse decodes"
        );
    }
}

#[test]
fn changes_update_again_is_an_optional_trailing_bool() {
    let rng = Rng::from_state([1, 2, 3, 4]).unwrap();
    let old_three_fields = [0x93, 1, 0x90, 0x94, 1, 2, 3, 4];
    let four_fields_false = [0x94, 1, 0x90, 0x94, 1, 2, 3, 4, 0xc2];
    let four_fields_true = [0x94, 1, 0x90, 0x94, 1, 2, 3, 4, 0xc3];
    let quiet = Response::Changes {
        outputs: Vec::new(),
        rng: rng.clone(),
        update_again: false,
    };
    let again = Response::Changes {
        outputs: Vec::new(),
        rng,
        update_again: true,
    };
    assert_eq!(
        quiet.encode().unwrap(),
        old_three_fields,
        "update_again = false keeps the 3-field layout"
    );
    assert_eq!(
        again.encode().unwrap(),
        four_fields_true,
        "update_again = true writes the 4th bool field"
    );
    assert_eq!(
        Response::decode(&old_three_fields),
        Ok(quiet.clone()),
        "3-field Changes decodes with update_again = false"
    );
    assert_eq!(
        Response::decode(&four_fields_false),
        Ok(quiet),
        "4-field Changes with false decodes with update_again = false"
    );
    assert_eq!(
        Response::decode(&four_fields_true),
        Ok(again),
        "4-field Changes with true decodes with update_again = true"
    );

    let non_bool = [0x94, 1, 0x90, 0x94, 1, 2, 3, 4, 0];
    assert_eq!(
        Response::decode(&non_bool),
        Err(DecodeError::Malformed {
            expected: "whether the node updates again: a bool",
            at: 8,
        }),
        "non-bool 4th field is refused"
    );
}
