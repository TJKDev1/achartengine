use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use super::{
    MAX_AUTHOR_LEN, MAX_NAME_LEN, MAX_SUMMARY_LEN, Manifest, ManifestError, Orders, Permission,
    Role, StaticManifest, StaticPermission, valid_author, valid_id, valid_name, valid_summary,
};
use crate::{ABI_VERSION, DecodeError};

const SMA: StaticManifest = StaticManifest {
    id: "achart.sma",
    version: "0.1.0",
    roles: &[Role::Compute],
    permissions: &[],
    ..StaticManifest::BLANK
};

const EVERY_PERMISSION: StaticManifest = StaticManifest {
    id: "test.every-permission_2",
    version: "1.2.3-beta.1",
    roles: &[Role::Sink, Role::Compute],
    permissions: &[
        StaticPermission::Net(&["api.example.com", "ws.example.com"]),
        StaticPermission::Storage,
        StaticPermission::Secrets(&["api-key"]),
        StaticPermission::Orders(Orders::Live),
        StaticPermission::ReadGraph,
        StaticPermission::Notify,
        StaticPermission::Clipboard,
        StaticPermission::FilesPick,
        StaticPermission::Bus {
            publish: &["alert"],
            subscribe: &["selection", "crosshair.sync"],
        },
        StaticPermission::UserHosts,
    ],
    ..StaticManifest::BLANK
};

/// Encodes `manifest` at run time, without its check, so tests can encode bad manifests too.
fn encode(manifest: &StaticManifest) -> Vec<u8> {
    let writer = manifest.write::<4096>();
    assert_eq!(
        writer.len,
        manifest.encoded_len(),
        "measuring and writing agree"
    );
    assert!(writer.len <= 4096, "the test buffer holds the manifest");
    writer.bytes[..writer.len].to_vec()
}

fn strings(strs: &[&str]) -> Vec<String> {
    strs.iter().map(ToString::to_string).collect()
}

#[test]
fn a_manifest_survives_a_round_trip() {
    assert_eq!(
        Manifest::decode(&encode(&EVERY_PERMISSION)),
        Ok(Manifest {
            id: "test.every-permission_2".into(),
            version: "1.2.3-beta.1".into(),
            roles: vec![Role::Sink, Role::Compute],
            permissions: vec![
                Permission::Net(strings(&["api.example.com", "ws.example.com"])),
                Permission::Storage,
                Permission::Secrets(strings(&["api-key"])),
                Permission::Orders(Orders::Live),
                Permission::ReadGraph,
                Permission::Notify,
                Permission::Clipboard,
                Permission::FilesPick,
                Permission::Bus {
                    publish: strings(&["alert"]),
                    subscribe: strings(&["selection", "crosshair.sync"]),
                },
                Permission::UserHosts,
            ],
            ..Manifest::BLANK
        })
    );
}

#[test]
fn paper_orders_survive_a_round_trip() {
    const PAPER: StaticManifest = StaticManifest {
        permissions: &[StaticPermission::Orders(Orders::Paper)],
        ..SMA
    };
    let manifest = Manifest::decode(&encode(&PAPER)).unwrap();
    assert_eq!(manifest.permissions, [Permission::Orders(Orders::Paper)]);
}

#[test]
fn the_layout_matches_adr_0012() {
    assert_eq!(
        ABI_VERSION, 11,
        "the expected bytes start with ABI version 11"
    );
    // An array of 5, then ABI version 11
    let mut expected = vec![0x95, 11];
    // A str of 10 bytes, the id
    expected.push(0xaa);
    expected.extend_from_slice(b"achart.sma");
    // A str of 5 bytes, the version
    expected.push(0xa5);
    expected.extend_from_slice(b"0.1.0");
    // Roles: an array of 1, compute. Permissions: an empty array.
    expected.extend_from_slice(&[0x91, 0, 0x90]);
    assert_eq!(encode(&SMA), expected);
}

#[test]
fn the_sink_role_and_the_bus_and_user_hosts_permissions_match_adr_0029() {
    const ALERT: StaticManifest = StaticManifest {
        roles: &[Role::Sink],
        permissions: &[
            StaticPermission::Bus {
                publish: &["a"],
                subscribe: &[],
            },
            StaticPermission::UserHosts,
        ],
        ..SMA
    };
    let bytes = encode(&ALERT);
    // Roles: [1]. Permissions: [[8, ["a"], []], [9]].
    let tail = [0x91, 1, 0x92, 0x93, 8, 0x91, 0xa1, b'a', 0x90, 0x91, 9];
    assert!(bytes.ends_with(&tail), "{bytes:x?}");
}

#[test]
fn the_tool_role_is_tag_2_and_decodes() {
    const TRENDLINE: StaticManifest = StaticManifest {
        roles: &[Role::Tool],
        ..SMA
    };
    let bytes = encode(&TRENDLINE);
    // Roles: [2]. Permissions: [].
    assert!(bytes.ends_with(&[0x91, 2, 0x90]), "{bytes:x?}");
    let manifest = Manifest::decode(&bytes).unwrap();
    assert_eq!(manifest.roles, vec![Role::Tool], "the role reads back");
}

#[test]
fn the_series_role_is_tag_3_and_decodes() {
    const CANDLES: StaticManifest = StaticManifest {
        roles: &[Role::Series],
        ..SMA
    };
    let bytes = encode(&CANDLES);
    // Roles: [3]. Permissions: [].
    assert!(bytes.ends_with(&[0x91, 3, 0x90]), "{bytes:x?}");
    let manifest = Manifest::decode(&bytes).unwrap();
    assert_eq!(manifest.roles, vec![Role::Series], "the role reads back");
}

#[test]
fn the_panel_role_is_tag_4_and_decodes() {
    const WATCHLIST: StaticManifest = StaticManifest {
        roles: &[Role::Panel],
        ..SMA
    };
    let bytes = encode(&WATCHLIST);
    // Roles: [4]. Permissions: [].
    assert!(bytes.ends_with(&[0x91, 4, 0x90]), "{bytes:x?}");
    let manifest = Manifest::decode(&bytes).unwrap();
    assert_eq!(manifest.roles, vec![Role::Panel], "the role reads back");
}

#[test]
fn encode_works_in_const_with_the_measured_length() {
    const BYTES: Result<[u8; SMA.encoded_len()], &str> = SMA.encode();
    assert_eq!(BYTES.map(|bytes| bytes.to_vec()), Ok(encode(&SMA)));
}

#[test]
fn encode_refuses_a_length_that_isnt_the_measured_one() {
    let wrong_length = Some("N isn't the manifest's encoded length");
    assert_eq!(SMA.encode::<4>().err(), wrong_length, "too short");
    assert_eq!(SMA.encode::<100>().err(), wrong_length, "too long");
}

#[test]
fn encode_refuses_a_manifest_that_fails_its_check() {
    const BAD: StaticManifest = StaticManifest { id: "Bad", ..SMA };
    assert_eq!(
        BAD.encode::<{ BAD.encoded_len() }>().err(),
        BAD.check().err()
    );
}

#[test]
fn check_finds_what_decode_would_refuse() {
    assert_eq!(SMA.check(), Ok(()));
    assert_eq!(EVERY_PERMISSION.check(), Ok(()));
    let cases = [
        (StaticManifest { id: "", ..SMA }, "the id must"),
        (StaticManifest { id: "a b", ..SMA }, "the id must"),
        (StaticManifest { version: "", ..SMA }, "the version"),
        (StaticManifest { roles: &[], ..SMA }, "at least one role"),
        (
            StaticManifest {
                roles: &[Role::Compute, Role::Compute],
                ..SMA
            },
            "each role",
        ),
        (
            StaticManifest {
                permissions: &[
                    StaticPermission::Net(&["a.example"]),
                    StaticPermission::Storage,
                    StaticPermission::Net(&["b.example"]),
                ],
                ..SMA
            },
            "each kind of permission",
        ),
        (
            StaticManifest {
                permissions: &[StaticPermission::Secrets(&["api-key", "API key"])],
                ..SMA
            },
            "each secret's name",
        ),
        (
            StaticManifest {
                permissions: &[StaticPermission::Secrets(&[""])],
                ..SMA
            },
            "each secret's name",
        ),
    ];
    for (manifest, error) in cases {
        let Err(message) = manifest.check() else {
            panic!("{manifest:?} passes its check");
        };
        assert!(message.contains(error), "{message:?} for {manifest:?}");
        assert!(
            Manifest::decode(&encode(&manifest)).is_err(),
            "decode refuses {manifest:?} too"
        );
    }
}

#[test]
fn check_finds_bad_topics_and_roles_too() {
    let cases = [
        (
            StaticManifest {
                permissions: &[StaticPermission::Bus {
                    publish: &["alert"],
                    subscribe: &["Alert"],
                }],
                ..SMA
            },
            "each topic",
        ),
        (
            StaticManifest {
                permissions: &[StaticPermission::Bus {
                    publish: &[""],
                    subscribe: &[],
                }],
                ..SMA
            },
            "each topic",
        ),
        (
            StaticManifest {
                roles: &[Role::Sink, Role::Sink],
                ..SMA
            },
            "each role",
        ),
    ];
    for (manifest, error) in cases {
        let Err(message) = manifest.check() else {
            panic!("{manifest:?} passes its check");
        };
        assert!(message.contains(error), "{message:?} for {manifest:?}");
        assert!(
            Manifest::decode(&encode(&manifest)).is_err(),
            "decode refuses {manifest:?} too"
        );
    }
}

#[test]
fn ids_are_short_lowercase_ascii() {
    for id in ["a", "achart.sma", "my-plugin_2", "0", &"a".repeat(64)] {
        assert!(valid_id(id), "{id:?} is valid");
    }
    for id in ["", "Achart", "a b", "a/b", "é", &"a".repeat(65)] {
        assert!(!valid_id(id), "{id:?} isn't valid");
    }
}

#[test]
fn decode_refuses_another_abi_version_before_reading_the_rest() {
    // [6, then fields that ABI version 11 wouldn't accept]
    let bytes = [0x95, 6, 0xc0, 0xc0, 0xc0, 0xc0];
    assert_eq!(Manifest::decode(&bytes), Err(ManifestError::AbiVersion(6)));
    // [12, then six fields where version 11 has four: an array of 7, not 5]
    let bytes = [0x97, 12, 0xc0, 0xc0, 0xc0, 0xc0, 0xc0, 0xc0];
    assert_eq!(Manifest::decode(&bytes), Err(ManifestError::AbiVersion(12)));
}

#[test]
fn a_plugin_built_for_abi_version_10_is_refused() {
    let mut bytes = encode(&SMA);
    assert_eq!(
        bytes.get(1),
        Some(&11),
        "the version follows the array's marker"
    );
    bytes[1] = 10;
    assert_eq!(Manifest::decode(&bytes), Err(ManifestError::AbiVersion(10)));
    assert_eq!(
        ManifestError::AbiVersion(10).to_string(),
        "the plugin was built for ABI version 10, but the host speaks 11"
    );
}

/// The SMA's manifest with `roles` and `permissions` replaced by raw MessagePack.
fn sma_with(roles: &[u8], permissions: &[u8]) -> Vec<u8> {
    let mut bytes = encode(&SMA);
    bytes.truncate(bytes.len() - 3);
    bytes.extend_from_slice(roles);
    bytes.extend_from_slice(permissions);
    bytes
}

fn malformed_at(bytes: &[u8]) -> usize {
    match Manifest::decode(bytes) {
        Err(ManifestError::Decode(DecodeError::Malformed { at, .. })) => at,
        other => panic!("expected a malformed manifest, got {other:?}"),
    }
}

#[test]
fn decode_refuses_bad_roles() {
    let roles_at = encode(&SMA).len() - 3;
    assert_eq!(sma_with(&[0x91, 0], &[0x90]), encode(&SMA), "the helper");
    assert_eq!(
        malformed_at(&sma_with(&[0x90], &[0x90])),
        roles_at,
        "no roles"
    );
    assert_eq!(
        malformed_at(&sma_with(&[0x91, 0xc0], &[0x90])),
        roles_at + 1,
        "a role that isn't an integer"
    );
    assert_eq!(
        malformed_at(&sma_with(&[0x92, 0, 0], &[0x90])),
        roles_at + 2,
        "a role twice"
    );
}

#[test]
fn a_role_this_host_doesnt_know_needs_a_newer_host() {
    for tag in [6, 0x7f] {
        assert_eq!(
            Manifest::decode(&sma_with(&[0x92, 0, tag], &[0x90])),
            Err(ManifestError::UnknownRole(tag.into())),
            "{tag}"
        );
    }
}

#[test]
fn decode_refuses_bad_permissions() {
    let permissions_at = encode(&SMA).len() - 1;
    let cases: [(&[u8], usize); 11] = [
        (&[0x91, 0x91, 10], 1),                        // an unknown kind
        (&[0x91, 0x92, 8, 0x90], 1),                   // bus with one list
        (&[0x91, 0x92, 9, 0x90], 1),                   // user hosts with a field
        (&[0x91, 0x93, 8, 0x91, 0xa0, 0x90], 4),       // a topic that's empty
        (&[0x91, 0x93, 8, 0x90, 0x91, 0xa1, b'K'], 5), // a topic in upper case
        (&[0x91, 0x91, 0], 1),                         // net without its hosts
        (&[0x91, 0x92, 1, 0x90], 1),                   // storage with a field
        (&[0x92, 0x91, 1, 0x91, 1], 3),                // storage twice
        (&[0x91, 0x92, 3, 0xc0], 3),                   // orders with nil for live
        // secrets named "k" and "K", the second in upper case
        (&[0x91, 0x92, 2, 0x92, 0xa1, b'k', 0xa1, b'K'], 6),
        (&[0x91, 0x92, 2, 0x91, 0xa0], 4), // a secret with an empty name
    ];
    for (permissions, offset) in cases {
        assert_eq!(
            malformed_at(&sma_with(&[0x91, 0], permissions)),
            permissions_at + offset,
            "{permissions:x?}"
        );
    }
}

#[test]
fn decode_refuses_a_bad_id_or_version() {
    const UPPER: StaticManifest = StaticManifest {
        id: "achart.SMA",
        ..SMA
    };
    const EMPTY_VERSION: StaticManifest = StaticManifest { version: "", ..SMA };
    assert_eq!(malformed_at(&encode(&UPPER)), 2, "the id starts at byte 2");
    assert_eq!(
        malformed_at(&encode(&EMPTY_VERSION)),
        13,
        "the version starts after the 11 bytes of the id"
    );
}

#[test]
fn decode_refuses_other_shapes_and_trailing_bytes() {
    assert_eq!(malformed_at(&[0x94, 11]), 0, "an array of 4");
    let mut ten_fields = encode(&SMA);
    ten_fields[0] = 0x9a;
    ten_fields.extend_from_slice(b"\xa1a\xa1i\xa1b\xa1s\xa1x");
    assert_eq!(malformed_at(&ten_fields), 0, "an array of 10");
    let mut six_with_nil = encode(&SMA);
    let name_at = six_with_nil.len();
    six_with_nil[0] = 0x96;
    six_with_nil.push(0xc0);
    assert_eq!(
        malformed_at(&six_with_nil),
        name_at,
        "an array of 6 whose 6th field is nil"
    );
    let mut bytes = encode(&SMA);
    let len = bytes.len();
    bytes.push(0);
    assert_eq!(
        Manifest::decode(&bytes),
        Err(ManifestError::Decode(DecodeError::TrailingBytes {
            at: len
        }))
    );
    let mut named_trailing = encode(&SMA.with_name("Kraken"));
    let named_len = named_trailing.len();
    named_trailing.push(0);
    assert_eq!(
        Manifest::decode(&named_trailing),
        Err(ManifestError::Decode(DecodeError::TrailingBytes {
            at: named_len
        })),
        "trailing byte after a 6-field manifest"
    );
}

#[test]
fn errors_say_what_went_wrong() {
    assert_eq!(
        ManifestError::AbiVersion(2).to_string(),
        "the plugin was built for ABI version 2, but the host speaks 11"
    );
    assert_eq!(
        ManifestError::UnknownRole(6).to_string(),
        "the plugin exports role 6, which this host doesn't know; it needs a newer host"
    );
    assert_eq!(
        ManifestError::Decode(DecodeError::TrailingBytes { at: 5 }).to_string(),
        "invalid manifest: the message is complete at byte 5, but more bytes follow"
    );
}

#[test]
fn abi_11_numbers_every_role_once() {
    let mut tags = vec![
        Role::Compute.tag(),
        Role::Sink.tag(),
        Role::Tool.tag(),
        Role::Series.tag(),
        Role::Panel.tag(),
        Role::Shell.tag(),
    ];
    tags.sort_unstable();
    assert_eq!(tags, [0, 1, 2, 3, 4, 5]);
}

const SHELL: StaticManifest = StaticManifest {
    id: "shell.default",
    roles: &[Role::Shell],
    ..SMA
};

#[test]
fn the_shell_role_is_tag_5_and_decodes() {
    let bytes = encode(&SHELL);
    // Roles: [5]. Permissions: [].
    assert!(bytes.ends_with(&[0x91, 5, 0x90]), "{bytes:x?}");
    let manifest = Manifest::decode(&bytes).unwrap();
    assert_eq!(manifest.roles, vec![Role::Shell], "the role reads back");
}

#[test]
fn a_shell_asks_for_no_permissions() {
    let permissions_at = encode(&SMA).len() - 1;
    for roles in [&[0x91, 5][..], &[0x92, 4, 5]] {
        let bytes = sma_with(roles, &[0x91, 0x91, 1]);
        let at = permissions_at + roles.len() - 2;
        assert_eq!(
            Manifest::decode(&bytes),
            Err(ManifestError::Decode(DecodeError::Malformed {
                expected: "a shell's permissions: none",
                at
            })),
            "{roles:x?}"
        );
    }
    assert!(Manifest::decode(&sma_with(&[0x91, 4], &[0x91, 0x91, 1])).is_ok());
    for permissions in [
        &[StaticPermission::Storage][..],
        &[StaticPermission::Clipboard],
    ] {
        for roles in [&[Role::Shell][..], &[Role::Panel, Role::Shell]] {
            let manifest = StaticManifest {
                roles,
                permissions,
                ..SHELL
            };
            assert_eq!(
                manifest.check(),
                Err("a shell may ask for no permissions"),
                "{roles:?} {permissions:?}"
            );
        }
    }
    assert_eq!(SHELL.check(), Ok(()));
    let panel = StaticManifest {
        roles: &[Role::Panel, Role::Compute],
        permissions: &[StaticPermission::Storage],
        ..SHELL
    };
    assert_eq!(panel.check(), Ok(()));
}

#[test]
fn a_named_manifest_uses_six_fields_and_round_trips() {
    const NAMED: StaticManifest = SMA.with_name("Simple Moving Average");
    const BYTES: Result<[u8; NAMED.encoded_len()], &str> = NAMED.encode();
    let bytes = BYTES.expect("named manifest encodes in const");
    assert_eq!(bytes.to_vec(), encode(&NAMED), "const and test write agree");
    let mut expected = encode(&SMA);
    expected[0] = 0x96;
    expected.push(0xa0 + 21);
    expected.extend_from_slice(b"Simple Moving Average");
    assert_eq!(bytes.as_slice(), expected.as_slice(), "6-field layout");

    let decoded = Manifest::decode(&bytes).expect("6-field manifest decodes");
    assert_eq!(
        decoded.name.as_deref(),
        Some("Simple Moving Average"),
        "declared name"
    );
    assert_eq!(
        decoded.display_name(),
        "Simple Moving Average",
        "display_name prefers the declared name"
    );

    let unnamed = Manifest::decode(&encode(&SMA)).expect("5-field manifest decodes");
    assert_eq!(unnamed.name, None, "unnamed manifest has None");
    assert_eq!(
        unnamed.display_name(),
        "achart.sma",
        "display_name falls back to id"
    );
}

#[test]
fn an_icon_is_the_seventh_field_after_the_name_or_nil() {
    const NAMED: StaticManifest = SMA.with_name("SMA").with_icon("line");
    const UNNAMED: StaticManifest = SMA.with_icon("line");
    let cases: [(StaticManifest, Option<&str>, &[u8]); 2] = [
        (NAMED, Some("SMA"), b"\xa3SMA\xa4line"),
        (UNNAMED, None, b"\xc0\xa4line"),
    ];
    for (manifest, name, tail) in cases {
        let mut expected = encode(&SMA);
        expected[0] = 0x97;
        expected.extend_from_slice(tail);
        let bytes = encode(&manifest);
        assert_eq!(bytes, expected, "{name:?}");
        assert_eq!(manifest.check(), Ok(()), "{name:?}");
        let decoded = Manifest::decode(&bytes).unwrap();
        assert_eq!(decoded.name.as_deref(), name, "{name:?}");
        assert_eq!(decoded.icon.as_deref(), Some("line"), "{name:?}");
    }
    let named = Manifest::decode(&encode(&SMA.with_name("SMA"))).unwrap();
    assert_eq!(named.icon, None, "a 6-field manifest has no icon");
}

#[test]
fn the_author_and_the_summary_end_the_shortest_manifest_that_has_them() {
    let cases: [(StaticManifest, u8, &[u8]); 5] = [
        (SMA.with_author("Kite"), 8, b"\xc0\xc0\xa4Kite"),
        (SMA.with_summary("Fast"), 9, b"\xc0\xc0\xc0\xa4Fast"),
        (
            SMA.with_name("SMA").with_author("Kite"),
            8,
            b"\xa3SMA\xc0\xa4Kite",
        ),
        (
            SMA.with_icon("line").with_summary("Fast"),
            9,
            b"\xc0\xa4line\xc0\xa4Fast",
        ),
        (
            SMA.with_name("SMA")
                .with_icon("line")
                .with_author("Kite")
                .with_summary("Fast"),
            9,
            b"\xa3SMA\xa4line\xa4Kite\xa4Fast",
        ),
    ];
    for (manifest, fields, tail) in cases {
        let mut expected = encode(&SMA);
        expected[0] = 0x90 + fields;
        expected.extend_from_slice(tail);
        let bytes = encode(&manifest);
        assert_eq!(bytes, expected, "{manifest:?}");
        assert_eq!(manifest.check(), Ok(()), "{manifest:?}");
        let decoded = Manifest::decode(&bytes).unwrap();
        assert_eq!(
            [
                decoded.name.as_deref(),
                decoded.icon.as_deref(),
                decoded.author.as_deref(),
                decoded.summary.as_deref(),
            ],
            [
                manifest.name,
                manifest.icon,
                manifest.author,
                manifest.summary,
            ]
        );
    }
    for last in [8, 9] {
        let mut nil_last = encode(&SMA);
        nil_last[0] = 0x90 + last;
        nil_last.extend(core::iter::repeat_n(0xc0, usize::from(last) - 5));
        assert_eq!(
            malformed_at(&nil_last),
            nil_last.len() - 1,
            "a manifest of {last} fields that ends in nil has a shorter form"
        );
    }
}

#[test]
fn an_author_and_a_summary_follow_the_rules_of_a_name_with_their_own_lengths() {
    let author_at = encode(&SMA).len() + 2;
    for &(bad, label) in INVALID_DISPLAY_NAMES {
        let author = SMA.with_author(bad);
        let message = author.check().unwrap_err();
        assert!(message.contains("the author"), "{message:?} for {label}");
        assert_eq!(malformed_at(&encode(&author)), author_at, "{label}");
        let summary = SMA.with_summary(bad);
        let message = summary.check().unwrap_err();
        assert!(message.contains("the summary"), "{message:?} for {label}");
        assert_eq!(malformed_at(&encode(&summary)), author_at + 1, "{label}");
    }
    assert!(valid_author(&"a".repeat(MAX_AUTHOR_LEN)));
    assert!(!valid_author(&"a".repeat(MAX_AUTHOR_LEN + 1)));
    assert!(valid_summary(&"a".repeat(MAX_SUMMARY_LEN)));
    assert!(!valid_summary(&"a".repeat(MAX_SUMMARY_LEN + 1)));
    assert!(valid_author("Žofie & Søn, 東京"));
    assert!(valid_summary("Footprint and delta per bar."));
}

#[test]
fn any_well_formed_icon_name_decodes_but_a_path_doesnt() {
    let newer = SMA.with_icon("from-a-newer-set");
    let decoded = Manifest::decode(&encode(&newer)).unwrap();
    assert_eq!(decoded.icon.as_deref(), Some("from-a-newer-set"));

    // The nil name is the byte after the 5 fields, and the icon follows it.
    let icon_at = encode(&SMA).len() + 1;
    for bad in ["", "icons/line.svg", "..\\line", "Line", "a b"] {
        let manifest = SMA.with_icon(bad);
        let message = manifest.check().unwrap_err();
        assert!(
            message.contains("the icon's name"),
            "{message:?} for {bad:?}"
        );
        assert_eq!(malformed_at(&encode(&manifest)), icon_at, "{bad:?}");
    }
    let mut nil_icon = encode(&SMA.with_icon("a"));
    nil_icon.truncate(icon_at);
    nil_icon.push(0xc0);
    assert_eq!(malformed_at(&nil_icon), icon_at, "a nil icon");
}

#[test]
fn a_64_byte_display_name_uses_str8_and_round_trips() {
    const MAX_NAME: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const OVER_NAME: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const MAX_NAMED: StaticManifest = SMA.with_name(MAX_NAME);
    const OVER_NAMED: StaticManifest = SMA.with_name(OVER_NAME);
    const BYTES: Result<[u8; MAX_NAMED.encoded_len()], &str> = MAX_NAMED.encode();
    assert_eq!(MAX_NAME.len(), MAX_NAME_LEN, "64-byte boundary");
    assert_eq!(OVER_NAME.len(), MAX_NAME_LEN + 1, "65-byte boundary");

    let bytes = BYTES.expect("64-byte display name encodes in const");
    let mut expected = encode(&SMA);
    expected[0] = 0x96;
    expected.extend_from_slice(&[0xd9, 64]);
    expected.extend_from_slice(MAX_NAME.as_bytes());
    assert_eq!(bytes.as_slice(), expected.as_slice(), "str8 0xd9 layout");

    let decoded = Manifest::decode(&bytes).expect("64-byte named manifest decodes");
    assert_eq!(
        decoded.name.as_deref(),
        Some(MAX_NAME),
        "declared 64-byte name"
    );
    assert_eq!(
        decoded.display_name(),
        MAX_NAME,
        "display_name returns 64-byte name"
    );

    let Err(message) = OVER_NAMED.check() else {
        panic!("check accepted 65-byte display name");
    };
    assert!(message.contains("display name"), "{message:?}");
    assert_eq!(
        OVER_NAMED.encode::<{ OVER_NAMED.encoded_len() }>().err(),
        Some(message),
        "encode refuses 65-byte display name with check's error"
    );
    assert_eq!(
        malformed_at(&encode(&OVER_NAMED)),
        encode(&SMA).len(),
        "decode refuses 65-byte display name at the name field"
    );
}

const INVALID_DISPLAY_NAMES: &[(&str, &str)] = &[
    ("", "empty"),
    (" ", "single space"),
    ("   ", "spaces only"),
    (" Kraken", "leading ASCII space"),
    ("Kraken ", "trailing ASCII space"),
    ("\u{00a0}Kraken", "leading NBSP"),
    ("Kraken\u{00a0}", "trailing NBSP"),
    ("\u{3000}Kraken", "leading ideographic space"),
    ("Kraken\u{3000}", "trailing ideographic space"),
    ("Kraken\nPro", "newline"),
    ("Kraken\rPro", "carriage return"),
    ("Kraken\tPro", "tab"),
    ("Kraken\0Pro", "NUL"),
    ("\x1b[31mKraken", "ANSI escape"),
    ("Kraken\x7f", "DEL"),
    ("Kraken\u{0085}Pro", "C1 NEL"),
    ("Kraken\u{009f}", "C1 APC"),
    ("Kraken\u{00ad}Pro", "soft hyphen"),
    ("Kraken\u{061c}Pro", "Arabic letter mark"),
    ("Kraken\u{200b}Pro", "ZWSP"),
    ("Kraken\u{200e}Pro", "LRM"),
    ("Kraken\u{200f}Pro", "RLM"),
    ("Kraken\u{2028}Pro", "line separator"),
    ("Kraken\u{2029}Pro", "paragraph separator"),
    ("Kraken\u{202a}Pro", "LRE"),
    ("Kraken\u{202e}Pro", "RLO"),
    ("Kraken\u{2060}Pro", "word joiner"),
    ("Kraken\u{2061}Pro", "function application"),
    ("Kraken\u{2065}Pro", "invisible format U+2065"),
    ("Kraken\u{2066}Pro", "LRI"),
    ("Kraken\u{2069}Pro", "PDI"),
    ("\u{feff}Kraken", "leading BOM"),
    ("Kraken\u{feff}", "trailing BOM"),
    ("Kraken\u{e0000}", "Unicode tag U+E0000"),
    ("Kraken\u{e0001}\u{e0041}", "Unicode language tag"),
    ("Kraken\u{e007f}", "Unicode cancel tag"),
    ("\u{3164}", "Hangul filler"),
    ("\u{115f}", "Hangul choseong filler"),
    ("Kraken\u{1160}", "Hangul jungseong filler"),
    ("\u{ffa0}", "halfwidth Hangul filler"),
    ("Kraken\u{17b4}Pro", "Khmer inherent vowel"),
    ("Kraken\u{180e}Pro", "Mongolian vowel separator"),
    ("Kraken\u{34f}Pro", "combining grapheme joiner"),
    ("Kraken\u{206a}Pro", "inhibit symmetric swapping"),
    ("Kraken\u{206f}Pro", "nominal digit shapes"),
    ("Kraken\u{fff0}Pro", "unassigned default ignorable"),
    ("Kraken\u{fff9}Pro", "interlinear annotation anchor"),
    ("Kraken\u{fffb}Pro", "interlinear annotation terminator"),
    ("Kraken\u{1bca0}Pro", "shorthand format control"),
    ("Kraken\u{1d173}Pro", "musical beam control"),
    ("\u{1d159}", "musical null notehead"),
    ("\u{2800}", "empty Braille pattern"),
    ("A\u{e0080}B", "unassigned default ignorable U+E0080"),
    ("Kraken\u{e01f0}", "after the last variation selector"),
    ("\u{e0100}", "solo VS17"),
    ("Kraken \u{e01ef}", "VS256 after space"),
    ("\u{180b}", "solo Mongolian variation selector"),
    ("\u{200c}", "solo ZWNJ"),
    ("\u{200d}", "solo ZWJ"),
    ("\u{fe00}", "solo VS1"),
    ("\u{fe0f}", "solo VS16"),
    ("\u{200d}Kraken", "leading ZWJ"),
    ("\u{fe0f}Kraken", "leading VS16"),
    ("\u{200d}  \u{200d}", "joiners around spaces"),
    ("Kraken \u{200d}", "ZWJ after space"),
    ("Kraken \u{200c}Pro", "ZWNJ after space before visible"),
    ("Kraken \u{200d} Pro", "ZWJ between spaces"),
    ("Kraken \u{fe0f}", "VS16 after space"),
    ("Kraken \u{fe0f}Pro", "VS16 after space before visible"),
    ("Kraken\u{200d}   ", "trailing spaces after ZWJ"),
];

#[test]
fn check_and_decode_refuse_invalid_display_names() {
    let too_long = "a".repeat(MAX_NAME_LEN + 1);
    let name_at = encode(&SMA).len();
    for &(bad, label) in INVALID_DISPLAY_NAMES {
        let manifest = SMA.with_name(bad);
        let Err(message) = manifest.check() else {
            panic!("check accepted {label} ({bad:?})");
        };
        assert!(message.contains("display name"), "{message:?} for {label}");
        assert_eq!(
            malformed_at(&encode(&manifest)),
            name_at,
            "decode refuses {label} at the name field"
        );
    }

    // 65-byte name exceeds MAX_NAME_LEN.
    let mut long_bytes = encode(&SMA);
    long_bytes[0] = 0x96;
    long_bytes.extend_from_slice(&[0xd9, 65]);
    long_bytes.extend_from_slice(too_long.as_bytes());
    assert_eq!(
        malformed_at(&long_bytes),
        name_at,
        "decode refuses 65-byte name"
    );
    assert!(!valid_name(&too_long), "65 bytes is too long");
}

#[test]
fn valid_name_accepts_short_unicode_names() {
    let max_ascii = "a".repeat(MAX_NAME_LEN);
    // 21 three-byte CJK characters (63 bytes) + 1 ASCII byte = 64 bytes.
    let mut max_utf8 = "日".repeat(21);
    max_utf8.push('!');
    assert_eq!(max_utf8.len(), MAX_NAME_LEN, "64 UTF-8 bytes");
    let mut over_utf8 = "日".repeat(21);
    over_utf8.push_str("!!");
    assert_eq!(over_utf8.len(), MAX_NAME_LEN + 1, "65 UTF-8 bytes");

    for ok in [
        "K",
        "Kraken",
        "Simple Moving Average",
        "S&P 500 (CME)",
        "A\u{00a0}B",
        "日本語ソース",
        "Café ☕",
        "☕\u{fe0f}",
        "☕\u{fe0f} Pro",
        "A\u{200c}B",
        "A\u{200d}B",
        "👨‍💻",
        "❤\u{fe0f}\u{200d}🔥",
        "葛\u{e0100}城",
        "ᠠ\u{180b}ᠠ",
        &max_ascii,
        &max_utf8,
    ] {
        assert!(valid_name(ok), "{ok:?} should be valid");
    }
    assert!(!valid_name(&over_utf8), "65-byte UTF-8 name is too long");
}

/// Unicode's `Default_Ignorable_Code_Point` (DerivedCoreProperties.txt).
fn is_default_ignorable(ch: char) -> bool {
    matches!(
        ch,
        '\u{00ad}'
            | '\u{034f}'
            | '\u{061c}'
            | '\u{115f}'..='\u{1160}'
            | '\u{17b4}'..='\u{17b5}'
            | '\u{180b}'..='\u{180f}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{3164}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}'
            | '\u{ffa0}'
            | '\u{fff0}'..='\u{fff8}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}'
    )
}

fn is_forbidden_display_char(ch: char) -> bool {
    let separator = matches!(ch, '\u{2028}' | '\u{2029}');
    let blank = matches!(ch, '\u{fff9}'..='\u{fffb}' | '\u{2800}' | '\u{1d159}');
    ch.is_control()
        || separator
        || blank
        || (is_default_ignorable(ch) && !is_joiner_or_variation_selector(ch))
}

fn is_joiner_or_variation_selector(ch: char) -> bool {
    matches!(
        ch,
        '\u{200c}'..='\u{200d}'
            | '\u{180b}'..='\u{180d}'
            | '\u{180f}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{e0100}'..='\u{e01ef}'
    )
}

#[test]
fn valid_name_matches_unicode_control_and_whitespace_rules() {
    let mut solo = [0u8; 4];
    let mut leading = [0u8; 5];
    let mut trailing = [0u8; 5];
    let mut interior = [0u8; 6];
    let mut after_space = [0u8; 6];
    let mut after_space_mid = [0u8; 7];
    for ch in '\0'..=char::MAX {
        let forbidden = is_forbidden_display_char(ch);
        let joiner_or_vs = is_joiner_or_variation_selector(ch);
        let space = ch.is_whitespace();
        let encoded = ch.encode_utf8(&mut solo);
        let n = encoded.len();
        let code = ch as u32;
        assert_eq!(
            valid_name(encoded),
            !(forbidden || space || joiner_or_vs),
            "solo U+{code:04X}"
        );
        leading[..n].copy_from_slice(encoded.as_bytes());
        leading[n] = b'a';
        assert_eq!(
            valid_name(core::str::from_utf8(&leading[..=n]).unwrap()),
            !(forbidden || space || joiner_or_vs),
            "leading U+{code:04X}"
        );
        trailing[0] = b'a';
        trailing[1..=n].copy_from_slice(encoded.as_bytes());
        assert_eq!(
            valid_name(core::str::from_utf8(&trailing[..=n]).unwrap()),
            !(forbidden || space),
            "trailing U+{code:04X}"
        );
        interior[0] = b'a';
        interior[1..=n].copy_from_slice(encoded.as_bytes());
        interior[n + 1] = b'b';
        assert_eq!(
            valid_name(core::str::from_utf8(&interior[..n + 2]).unwrap()),
            !forbidden,
            "interior U+{code:04X}"
        );
        after_space[0] = b'a';
        after_space[1] = b' ';
        after_space[2..2 + n].copy_from_slice(encoded.as_bytes());
        assert_eq!(
            valid_name(core::str::from_utf8(&after_space[..2 + n]).unwrap()),
            !(forbidden || space || joiner_or_vs),
            "after space U+{code:04X}"
        );
        after_space_mid[0] = b'a';
        after_space_mid[1] = b' ';
        after_space_mid[2..2 + n].copy_from_slice(encoded.as_bytes());
        after_space_mid[2 + n] = b'b';
        assert_eq!(
            valid_name(core::str::from_utf8(&after_space_mid[..3 + n]).unwrap()),
            !(forbidden || joiner_or_vs),
            "after space before visible U+{code:04X}"
        );
    }
}
