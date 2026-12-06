use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use rmp::encode;

use super::{
    ConstWriter, Manifest, ManifestError, Orders, Permission, Role, StaticManifest,
    StaticPermission, valid_id,
};
use crate::{ABI_VERSION, DecodeError};

const SMA: StaticManifest = StaticManifest {
    id: "achart.sma",
    version: "0.1.0",
    roles: &[Role::Compute],
    permissions: &[],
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
        ABI_VERSION, 9,
        "the expected bytes start with ABI version 9"
    );
    // An array of 5, then ABI version 9
    let mut expected = vec![0x95, 9];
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
    // [6, then fields that ABI version 9 wouldn't accept]
    let bytes = [0x95, 6, 0xc0, 0xc0, 0xc0, 0xc0];
    assert_eq!(Manifest::decode(&bytes), Err(ManifestError::AbiVersion(6)));
    // [10, then six fields where version 9 has four: an array of 7, not 5]
    let bytes = [0x97, 10, 0xc0, 0xc0, 0xc0, 0xc0, 0xc0, 0xc0];
    assert_eq!(Manifest::decode(&bytes), Err(ManifestError::AbiVersion(10)));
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
        malformed_at(&sma_with(&[0x91, 2], &[0x90])),
        roles_at + 1,
        "an unknown role"
    );
    assert_eq!(
        malformed_at(&sma_with(&[0x92, 0, 0], &[0x90])),
        roles_at + 2,
        "a role twice"
    );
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
    assert_eq!(malformed_at(&[0x94, 9]), 0, "an array of 4");
    let mut six_fields = encode(&SMA);
    six_fields[0] = 0x96;
    six_fields.push(0xc0);
    assert_eq!(malformed_at(&six_fields), 0, "an array of 6");
    let mut bytes = encode(&SMA);
    let len = bytes.len();
    bytes.push(0);
    assert_eq!(
        Manifest::decode(&bytes),
        Err(ManifestError::Decode(DecodeError::TrailingBytes {
            at: len
        }))
    );
}

#[test]
fn the_const_writer_writes_uints_as_rmp_does() {
    for value in [
        0,
        0x7f,
        0x80,
        0xff,
        0x100,
        0xffff,
        0x1_0000,
        0xffff_ffff,
        0x1_0000_0000,
        u64::MAX,
    ] {
        let mut writer = ConstWriter::<16>::new();
        writer.uint(value);
        let mut expected = Vec::new();
        encode::write_uint(&mut expected, value).unwrap();
        assert_eq!(&writer.bytes[..writer.len], expected, "uint {value:#x}");
    }
}

#[test]
fn the_const_writer_writes_strs_as_rmp_does() {
    for len in [0, 31, 32, 0xff, 0x100, 0xffff, 0x1_0000] {
        let value = "x".repeat(len);
        let mut writer = ConstWriter::<0x1_0010>::new();
        writer.str(&value);
        let mut expected = Vec::new();
        encode::write_str(&mut expected, &value).unwrap();
        assert_eq!(writer.len, expected.len(), "str of {len}");
        assert_eq!(&writer.bytes[..writer.len], expected, "str of {len}");
    }
}

#[test]
fn the_const_writer_writes_array_lengths_as_rmp_does() {
    for len in [0, 15, 16, 0xffff, 0x1_0000] {
        let mut writer = ConstWriter::<8>::new();
        writer.array(len);
        let mut expected = Vec::new();
        encode::write_array_len(&mut expected, u32::try_from(len).unwrap()).unwrap();
        assert_eq!(&writer.bytes[..writer.len], expected, "array of {len}");
    }
}

#[test]
fn the_const_writer_writes_bools_as_rmp_does() {
    for value in [false, true] {
        let mut writer = ConstWriter::<1>::new();
        writer.bool(value);
        let mut expected = Vec::new();
        encode::write_bool(&mut expected, value).unwrap();
        assert_eq!(&writer.bytes[..writer.len], expected, "{value}");
    }
}

#[test]
fn a_writer_too_short_for_its_message_still_counts_every_byte() {
    let mut writer = ConstWriter::<2>::new();
    writer.str("abc");
    assert_eq!(writer.len, 4);
    assert_eq!(writer.bytes, [0xa3, b'a']);
}

#[test]
fn errors_say_what_went_wrong() {
    assert_eq!(
        ManifestError::AbiVersion(2).to_string(),
        "the plugin was built for ABI version 2, but the host speaks 9"
    );
    assert_eq!(
        ManifestError::Decode(DecodeError::TrailingBytes { at: 5 }).to_string(),
        "invalid manifest: the message is complete at byte 5, but more bytes follow"
    );
}
