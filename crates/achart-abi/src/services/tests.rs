use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use super::{
    Needed, Provided, Services, StaticNeeded, StaticProvided, StaticServices, Version, VersionRange,
};
use crate::DecodeError;

const SEARCH: StaticServices = StaticServices {
    provides: &[
        StaticProvided {
            name: "symbols.search",
            version: "1.2.0",
        },
        StaticProvided {
            name: "symbols.icons",
            version: "0.3.1",
        },
    ],
    needs: &[StaticNeeded {
        name: "calendar",
        range: ">=0.3, <0.5",
    }],
};

/// The bytes of `services`, written by the `const` writer without the length check, or why
/// they fail the check.
fn encoded(services: StaticServices) -> Result<Vec<u8>, &'static str> {
    services.check()?;
    // The longest test value is far below 512 bytes.
    let writer = services.write::<512>();
    Ok(writer.bytes.get(..writer.len).unwrap().to_vec())
}

#[test]
fn services_round_trip() {
    let bytes = encoded(SEARCH).unwrap();
    let services = Services::decode(&bytes).unwrap();
    assert_eq!(
        services,
        Services {
            provides: vec![
                Provided {
                    name: "symbols.search".into(),
                    version: Version::new(1, 2, 0),
                },
                Provided {
                    name: "symbols.icons".into(),
                    version: Version::new(0, 3, 1),
                },
            ],
            needs: vec![Needed {
                name: "calendar".into(),
                range: VersionRange::parse(">=0.3, <0.5").unwrap(),
            }],
        }
    );
    assert_eq!(SEARCH.to_services(), Some(services));
}

#[test]
fn the_layout_is_fixed() {
    const ONE_EACH: StaticServices = StaticServices {
        provides: &[StaticProvided {
            name: "a",
            version: "1.0.0",
        }],
        needs: &[StaticNeeded {
            name: "b",
            range: "^2",
        }],
    };
    let bytes = ONE_EACH.encode::<{ ONE_EACH.encoded_len() }>().unwrap();
    assert_eq!(
        bytes.as_slice(),
        [
            0x92, // [provides, needs]
            0x91, 0x92, 0xa1, b'a', 0xa5, b'1', b'.', b'0', b'.', b'0', // [["a", "1.0.0"]]
            0x91, 0x92, 0xa1, b'b', 0xa2, b'^', b'2', // [["b", "^2"]]
        ]
    );
}

#[test]
fn encode_needs_the_encoded_length() {
    let len = SEARCH.encoded_len();
    assert_eq!(
        SEARCH.encode::<512>().map(|_| ()),
        Err("N isn't the services' encoded length")
    );
    let bytes = SEARCH.encode::<{ SEARCH.encoded_len() }>().unwrap();
    assert_eq!(bytes.len(), len);
    assert_eq!(Ok(bytes.to_vec()), encoded(SEARCH));
}

#[test]
fn no_services_is_the_default() {
    const NONE: StaticServices = StaticServices {
        provides: &[],
        needs: &[],
    };
    let bytes = NONE.encode::<{ NONE.encoded_len() }>().unwrap();
    assert_eq!(bytes, [0x92, 0x90, 0x90]);
    let services = Services::decode(&bytes).unwrap();
    assert_eq!(services, Services::default());
    assert!(services.is_empty(), "nothing provided or needed");
    let search = Services::decode(&encoded(SEARCH).unwrap()).unwrap();
    assert!(!search.is_empty(), "it provides and needs");
    let needs_only = Services {
        provides: Vec::new(),
        ..search.clone()
    };
    assert!(!needs_only.is_empty(), "a plugin that only needs");
    let provides_only = Services {
        needs: Vec::new(),
        ..search
    };
    assert!(!provides_only.is_empty(), "a plugin that only provides");
}

#[test]
fn a_service_is_found_by_name() {
    let services = SEARCH.to_services().unwrap();
    assert_eq!(
        services.provided("symbols.icons"),
        Some(Version::new(0, 3, 1))
    );
    assert_eq!(services.provided("calendar"), None, "needed, not provided");
    assert_eq!(
        services.needed("calendar").map(ToString::to_string),
        Some(String::from(">=0.3, <0.5"))
    );
    assert_eq!(
        services.needed("symbols.search"),
        None,
        "provided, not needed"
    );
}

const fn provided(name: &'static str, version: &'static str) -> StaticProvided {
    StaticProvided { name, version }
}

const fn needed(name: &'static str, range: &'static str) -> StaticNeeded {
    StaticNeeded { name, range }
}

/// Services that break a rule, each with the message the check gives.
const BROKEN: [(StaticServices, &str); 7] = [
    (
        StaticServices {
            provides: &[provided("Search", "1.0.0")],
            needs: &[],
        },
        "a service's name must be 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'",
    ),
    (
        StaticServices {
            provides: &[provided("search", "1.0")],
            needs: &[],
        },
        "a provided service's version must be three numbers, such as 1.2.0",
    ),
    (
        StaticServices {
            provides: &[provided("search", "1.0.0"), provided("search", "2.0.0")],
            needs: &[],
        },
        "each provided service may be listed once",
    ),
    (
        StaticServices {
            provides: &[],
            needs: &[needed("", "1")],
        },
        "a service's name must be 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'",
    ),
    (
        StaticServices {
            provides: &[],
            needs: &[needed("search", "^1.*")],
        },
        "a version with a `*` takes no operator",
    ),
    (
        StaticServices {
            provides: &[],
            needs: &[needed("search", "1"), needed("search", "2")],
        },
        "each needed service may be listed once",
    ),
    (
        StaticServices {
            provides: &[provided("search", "1.0.0")],
            needs: &[needed("search", "1")],
        },
        "a plugin can't need a service it provides",
    ),
];

#[test]
fn the_check_refuses_what_decode_refuses() {
    for (services, message) in BROKEN {
        assert_eq!(services.check(), Err(message), "{message}");
        assert_eq!(
            encoded(services),
            Err(message),
            "{message}: encode refuses it"
        );
        assert_eq!(services.to_services(), None, "{message}: no services");
        // Written without the check, the decoder refuses the same value.
        let writer = services.write::<512>();
        let bytes = writer.bytes.get(..writer.len).unwrap();
        assert!(
            matches!(Services::decode(bytes), Err(DecodeError::Malformed { .. })),
            "{message}: decode refuses it"
        );
    }
}

#[test]
fn decode_says_where_the_services_break_the_rules() {
    let cases: [(&[u8], &str, usize); 7] = [
        (&[0x91, 0x90], "services: an array of 2", 0),
        (
            &[0x92, 0xc0, 0x90],
            "provides: an array of at most 64 [name, version], each name once",
            1,
        ),
        (
            &[0x92, 0x91, 0x93, 0xa1, b'a', 0xa1, b'1', 0xc0, 0x90],
            "provides: an array of at most 64 [name, version], each name once",
            2,
        ),
        (
            &[0x92, 0x91, 0x92, 0xa1, b'a', 0xa1, b'1', 0x90],
            "a version: a str such as 1.2.3",
            5,
        ),
        (
            &[0x92, 0x90, 0x91, 0x92, 0xa1, b'a', 0xa2, b'^', b'x'],
            "a range: a str such as ^1.2",
            6,
        ),
        (
            &[0x92, 0x90, 0x91, 0x92, 0xa1, b'A', 0xa1, b'1'],
            "a service's name: 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'",
            4,
        ),
        (
            &[0x92, 0x90, 0x91, 0x92, 0x01, 0xa1, b'1'],
            "a service's name: 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'",
            4,
        ),
    ];
    for (bytes, expected, at) in cases {
        assert_eq!(
            Services::decode(bytes),
            Err(DecodeError::Malformed { expected, at }),
            "{expected}"
        );
    }
    assert_eq!(
        Services::decode(&[0x92, 0x90, 0x90, 0xc0]),
        Err(DecodeError::TrailingBytes { at: 3 }),
        "a value after the services"
    );
}

/// `count` distinct service names, `s0`, `s1` and so on, leaked so a `StaticServices` can
/// hold them.
fn names(count: usize) -> impl Iterator<Item = &'static str> {
    (0..count).map(|index| -> &'static str { String::leak(alloc::format!("s{index}")) })
}

#[test]
fn each_list_holds_at_most_64_services() {
    let too_many = "a plugin may list at most 64 services it provides, and 64 it needs";
    for count in [64, 65] {
        let expected = if count == 64 { Ok(()) } else { Err(too_many) };
        let provides: Vec<_> = names(count).map(|name| provided(name, "1.0.0")).collect();
        let needs: Vec<_> = names(count).map(|name| needed(name, "1")).collect();
        for services in [
            StaticServices {
                provides: provides.clone().leak(),
                needs: &[],
            },
            StaticServices {
                provides: &[],
                needs: needs.clone().leak(),
            },
        ] {
            assert_eq!(services.check(), expected, "{count}");
            let writer = services.write::<2048>();
            let decoded = Services::decode(writer.bytes.get(..writer.len).unwrap());
            assert_eq!(decoded.is_ok(), expected.is_ok(), "{count}: decode agrees");
        }
    }
}

#[test]
fn provided_version_gives_the_version_a_service_is_provided_at() {
    for (name, version) in [
        ("symbols.search", Some("1.2.0")),
        ("symbols.icons", Some("0.3.1")),
        ("calendar", None),
        ("symbols", None),
    ] {
        assert_eq!(SEARCH.provided_version(name), version, "{name}");
    }
}
