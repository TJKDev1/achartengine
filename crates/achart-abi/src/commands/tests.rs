use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_core::Timestamp;
use achart_draw::input::{Modifiers, NamedKey};

use super::{
    ChartPoint, Chord, ChordKey, Command, Commands, Invocation, Keybinding, MenuContext, MenuEntry,
    StaticChord, StaticCommand, StaticCommands, StaticKey, StaticKeybinding, StaticMenuEntry,
};
use crate::{CallValue, DecodeError};

const CONTROL: Modifiers = Modifiers::CONTROL;
const NONE: Modifiers = Modifiers::NONE;

const fn command(id: &'static str, title: &'static str) -> StaticCommand {
    StaticCommand { id, title }
}

const fn bind(modifiers: Modifiers, key: StaticKey, command: &'static str) -> StaticKeybinding {
    StaticKeybinding {
        chord: StaticChord {
            modifiers,
            primary: false,
            key,
        },
        command,
    }
}

/// [`bind`] with the primary modifier held too.
const fn bind_primary(
    modifiers: Modifiers,
    key: StaticKey,
    command: &'static str,
) -> StaticKeybinding {
    StaticKeybinding {
        chord: StaticChord {
            modifiers,
            primary: true,
            key,
        },
        command,
    }
}

const fn entry(context: MenuContext, command: &'static str) -> StaticMenuEntry {
    StaticMenuEntry { context, command }
}

const MARKER: StaticCommands = StaticCommands {
    commands: &[
        command("mark", "Mark the crosshair"),
        command("clear", "Clear the marks"),
    ],
    keybindings: &[
        bind(CONTROL, StaticKey::Character("m"), "mark"),
        bind(NONE, StaticKey::Named(NamedKey::Escape), "clear"),
    ],
    menu: &[
        entry(MenuContext::Chart, "mark"),
        entry(MenuContext::Node, "clear"),
    ],
};

/// The bytes of `commands`, written by the `const` writer without the length check, or why
/// they fail the check.
fn encoded(commands: StaticCommands) -> Result<Vec<u8>, &'static str> {
    commands.check()?;
    // The longest test value is far below 8 KiB.
    let writer = commands.write::<8192>();
    Ok(writer.bytes.get(..writer.len).unwrap().to_vec())
}

#[test]
fn commands_round_trip() {
    let bytes = encoded(MARKER).unwrap();
    let commands = Commands::decode(&bytes).unwrap();
    assert_eq!(
        commands,
        Commands {
            commands: vec![
                Command {
                    id: "mark".into(),
                    title: "Mark the crosshair".into(),
                },
                Command {
                    id: "clear".into(),
                    title: "Clear the marks".into(),
                },
            ],
            keybindings: vec![
                Keybinding {
                    chord: Chord {
                        modifiers: CONTROL,
                        primary: false,
                        key: ChordKey::Character("m".into()),
                    },
                    command: "mark".into(),
                },
                Keybinding {
                    chord: Chord {
                        modifiers: NONE,
                        primary: false,
                        key: ChordKey::Named(NamedKey::Escape),
                    },
                    command: "clear".into(),
                },
            ],
            menu: vec![
                MenuEntry {
                    context: MenuContext::Chart,
                    command: "mark".into(),
                },
                MenuEntry {
                    context: MenuContext::Node,
                    command: "clear".into(),
                },
            ],
        }
    );
    assert_eq!(MARKER.to_commands(), Some(commands));
}

#[test]
fn the_layout_is_fixed() {
    const ONE_EACH: StaticCommands = StaticCommands {
        commands: &[command("a", "A")],
        keybindings: &[
            bind(CONTROL, StaticKey::Character("k"), "a"),
            bind(NONE, StaticKey::Named(NamedKey::Meta), "a"),
        ],
        menu: &[entry(MenuContext::Node, "a")],
    };
    let bytes = ONE_EACH.encode::<{ ONE_EACH.encoded_len() }>().unwrap();
    assert_eq!(
        bytes.as_slice(),
        [
            0x93, // [commands, keybindings, menu]
            0x91, 0x92, 0xa1, b'a', 0xa1, b'A', // [["a", "A"]]
            0x92, // two keybindings
            0x92, 0x92, 2, 0x92, 1, 0xa1, b'k', 0xa1, b'a', // [[2, [1, "k"]], "a"]
            0x92, 0x92, 0, 0x92, 0, 17, 0xa1, b'a', // [[0, [0, Meta]], "a"]
            0x91, 0x92, 1, 0xa1, b'a', // [[node, "a"]]
        ]
    );
}

#[test]
fn the_primary_modifier_is_sixteen() {
    const PRIMARY: StaticCommands = StaticCommands {
        commands: &[command("a", "A")],
        keybindings: &[bind_primary(
            Modifiers::SHIFT,
            StaticKey::Character("z"),
            "a",
        )],
        menu: &[],
    };
    let bytes = PRIMARY.encode::<{ PRIMARY.encoded_len() }>().unwrap();
    assert_eq!(
        bytes.get(7..),
        Some(&[0x91, 0x92, 0x92, 17, 0x92, 1, 0xa1, b'z', 0xa1, b'a', 0x90][..]),
        "[[[17, [1, \"z\"]], \"a\"]], then no menu"
    );
    let decoded = Commands::decode(&bytes).unwrap();
    assert_eq!(
        decoded.keybindings,
        [Keybinding {
            chord: Chord {
                modifiers: Modifiers::SHIFT,
                primary: true,
                key: ChordKey::Character("z".into()),
            },
            command: "a".into(),
        }]
    );
    assert_eq!(PRIMARY.to_commands(), Some(decoded));
    // Primary with Control, 18, or with Meta, 24, is refused.
    for modifiers in [18, 24] {
        let bytes = [0x93, 0x90, 0x91, 0x92, 0x92, modifiers, 0x92, 1, 0xa1, b'k'];
        assert_eq!(
            Commands::decode(&bytes),
            Err(DecodeError::Malformed {
                expected: MODIFIERS,
                at: 5
            }),
            "{modifiers}"
        );
    }
}

/// What the decoder expects of a chord's modifiers.
const MODIFIERS: &str = "a chord's modifiers: an integer from 0 to 31, with 16 (primary) only \
                         without 2 (Control) and 8 (Meta)";

#[test]
fn encode_needs_the_encoded_length() {
    assert_eq!(
        MARKER.encode::<512>().map(|_| ()),
        Err("N isn't the commands' encoded length")
    );
    let bytes = MARKER.encode::<{ MARKER.encoded_len() }>().unwrap();
    assert_eq!(Ok(bytes.to_vec()), encoded(MARKER));
}

#[test]
fn no_commands_is_the_default() {
    const NONE: StaticCommands = StaticCommands {
        commands: &[],
        keybindings: &[],
        menu: &[],
    };
    let bytes = NONE.encode::<{ NONE.encoded_len() }>().unwrap();
    assert_eq!(bytes, [0x93, 0x90, 0x90, 0x90]);
    let commands = Commands::decode(&bytes).unwrap();
    assert_eq!(commands, Commands::default());
    assert!(commands.is_empty());
    assert!(!MARKER.to_commands().unwrap().is_empty());
}

#[test]
fn a_command_is_found_by_id() {
    let commands = MARKER.to_commands().unwrap();
    assert_eq!(
        commands
            .command("clear")
            .map(|command| command.title.as_str()),
        Some("Clear the marks")
    );
    assert_eq!(commands.command("Mark the crosshair"), None, "a title");
}

/// Commands that break a rule, each with the message the check gives.
const BROKEN: [(StaticCommands, &str); 12] = [
    (
        StaticCommands {
            commands: &[command("Mark", "Mark")],
            keybindings: &[],
            menu: &[],
        },
        "a command's id must be 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'",
    ),
    (
        StaticCommands {
            commands: &[command("mark", "")],
            keybindings: &[],
            menu: &[],
        },
        "a command's title must be 1 to 64 bytes",
    ),
    (
        StaticCommands {
            commands: &[command("mark", "Mark"), command("mark", "Again")],
            keybindings: &[],
            menu: &[],
        },
        "each command may be declared once",
    ),
    (
        StaticCommands {
            commands: &[command("mark", "Mark")],
            keybindings: &[bind(CONTROL, StaticKey::Character("m"), "clear")],
            menu: &[],
        },
        "a keybinding must run a command the plugin declares",
    ),
    (
        StaticCommands {
            commands: &[command("mark", "Mark")],
            keybindings: &[bind(CONTROL, StaticKey::Character("M"), "mark")],
            menu: &[],
        },
        "a keybinding's character must be one character, a letter lower-case and no space or \
         control character: Shift is a modifier, and Space a named key",
    ),
    (
        StaticCommands {
            commands: &[command("mark", "Mark")],
            keybindings: &[bind(CONTROL, StaticKey::Character("mm"), "mark")],
            menu: &[],
        },
        "a keybinding's character must be one character, a letter lower-case and no space or \
         control character: Shift is a modifier, and Space a named key",
    ),
    (
        StaticCommands {
            commands: &[command("mark", "Mark")],
            keybindings: &[bind(CONTROL, StaticKey::Character(" "), "mark")],
            menu: &[],
        },
        "a keybinding's character must be one character, a letter lower-case and no space or \
         control character: Shift is a modifier, and Space a named key",
    ),
    (
        StaticCommands {
            commands: &[command("mark", "Mark"), command("clear", "Clear")],
            keybindings: &[
                bind(CONTROL, StaticKey::Named(NamedKey::Delete), "mark"),
                bind(CONTROL, StaticKey::Named(NamedKey::Delete), "clear"),
            ],
            menu: &[],
        },
        "each chord may be bound once",
    ),
    (
        StaticCommands {
            commands: &[command("mark", "Mark")],
            keybindings: &[bind_primary(CONTROL, StaticKey::Character("m"), "mark")],
            menu: &[],
        },
        "a keybinding with the primary modifier holds neither Control nor Meta, one of which \
         it stands for",
    ),
    (
        StaticCommands {
            commands: &[command("mark", "Mark")],
            keybindings: &[bind_primary(
                Modifiers::META,
                StaticKey::Character("m"),
                "mark",
            )],
            menu: &[],
        },
        "a keybinding with the primary modifier holds neither Control nor Meta, one of which \
         it stands for",
    ),
    (
        StaticCommands {
            commands: &[command("mark", "Mark")],
            keybindings: &[],
            menu: &[entry(MenuContext::Chart, "clear")],
        },
        "a menu entry must run a command the plugin declares",
    ),
    (
        StaticCommands {
            commands: &[command("mark", "Mark")],
            keybindings: &[],
            menu: &[
                entry(MenuContext::Chart, "mark"),
                entry(MenuContext::Chart, "mark"),
            ],
        },
        "each command may be in each context menu once",
    ),
];

#[test]
fn the_check_refuses_what_decode_refuses() {
    for (commands, message) in BROKEN {
        assert_eq!(commands.check(), Err(message), "{message}");
        assert_eq!(encoded(commands), Err(message), "{message}: encode refuses");
        assert_eq!(commands.to_commands(), None, "{message}: no commands");
        // Written without the check, the decoder refuses the same value.
        let writer = commands.write::<8192>();
        let bytes = writer.bytes.get(..writer.len).unwrap();
        assert!(
            matches!(Commands::decode(bytes), Err(DecodeError::Malformed { .. })),
            "{message}: decode refuses it"
        );
    }
}

#[test]
fn chords_and_entries_that_differ_are_allowed() {
    const DIFFERENT: StaticCommands = StaticCommands {
        commands: &[command("mark", "Mark")],
        keybindings: &[
            bind(CONTROL, StaticKey::Character("m"), "mark"),
            bind(NONE, StaticKey::Character("m"), "mark"),
            bind(CONTROL, StaticKey::Named(NamedKey::Enter), "mark"),
            bind(CONTROL, StaticKey::Named(NamedKey::Tab), "mark"),
            bind_primary(NONE, StaticKey::Character("m"), "mark"),
            bind_primary(Modifiers::SHIFT, StaticKey::Character("m"), "mark"),
        ],
        menu: &[
            entry(MenuContext::Chart, "mark"),
            entry(MenuContext::Node, "mark"),
        ],
    };
    assert_eq!(DIFFERENT.check(), Ok(()));
    let decoded = Commands::decode(&encoded(DIFFERENT).unwrap()).unwrap();
    let primary: Vec<bool> = decoded
        .keybindings
        .iter()
        .map(|binding| binding.chord.primary)
        .collect();
    assert_eq!(primary, [false, false, false, false, true, true]);
    assert_eq!(decoded.menu.len(), 2);
}

#[test]
fn decode_says_where_the_commands_break_the_rules() {
    let cases: [(&[u8], &str, usize); 5] = [
        (&[0x92, 0x90, 0x90], "commands: an array of 3", 0),
        (
            &[0x93, 0x91, 0x92, 0xa1, b'a', 0xa0, 0x90, 0x90],
            "a command's title: a str of 1 to 64 bytes",
            5,
        ),
        (
            &[0x93, 0x91, 0x92, 0xa1, b'A', 0xa1, b'A', 0x90, 0x90],
            "a command's id: 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'",
            3,
        ),
        (
            &[0x93, 0x90, 0x91, 0x92, 0x92, 32, 0x92, 1, 0xa1, b'k'],
            MODIFIERS,
            5,
        ),
        (
            &[
                0x93, 0x91, 0x92, 0xa1, b'a', 0xa1, b'A', 0x90, 0x91, 0x92, 2, 0xa1, b'a',
            ],
            "a menu's context: 0 a chart or 1 a node",
            10,
        ),
    ];
    for (bytes, expected, at) in cases {
        assert_eq!(
            Commands::decode(bytes),
            Err(DecodeError::Malformed { expected, at }),
            "{expected}"
        );
    }
    let key = "a key: [0, named key] or [1, a character, not A to Z or blank]";
    for bytes in [
        &[0x93, 0x90, 0x91, 0x92, 0x92, 0, 0x92, 0, 18][..],
        &[0x93, 0x90, 0x91, 0x92, 0x92, 0, 0x92, 2, 0],
        &[0x93, 0x90, 0x91, 0x92, 0x92, 0, 0x92, 1, 0xa1, b'K'],
        &[0x93, 0x90, 0x91, 0x92, 0x92, 0, 0x92, 1, 0xa1, b' '],
    ] {
        assert_eq!(
            Commands::decode(bytes),
            Err(DecodeError::Malformed {
                expected: key,
                at: 6
            }),
            "{bytes:x?}"
        );
    }
    assert_eq!(
        Commands::decode(&[0x93, 0x90, 0x90, 0x90, 0xc0]),
        Err(DecodeError::TrailingBytes { at: 4 })
    );
}

/// `count` distinct command ids, `c0`, `c1` and so on, leaked so a `StaticCommands` can hold
/// them.
fn ids(count: usize) -> impl Iterator<Item = &'static str> {
    (0..count).map(|index| -> &'static str { String::leak(alloc::format!("c{index}")) })
}

/// `count` distinct characters, from U+4E00 on, leaked as strs.
fn characters(count: u32) -> impl Iterator<Item = &'static str> {
    (0..count).map(|index| -> &'static str {
        let character = char::from_u32(0x4e00 + index).unwrap();
        String::leak(String::from(character))
    })
}

#[test]
fn each_list_holds_at_most_64_entries() {
    let too_many = "a plugin may declare at most 64 commands, 64 keybindings and 64 menu entries";
    for count in [64_u32, 65] {
        let expected = if count == 64 { Ok(()) } else { Err(too_many) };
        let commands: &'static [StaticCommand] = ids(count as usize)
            .map(|id| command(id, "A command"))
            .collect::<Vec<_>>()
            .leak();
        let first: &'static [StaticCommand] = commands.get(..1).unwrap();
        let keybindings: &'static [StaticKeybinding] = characters(count)
            .map(|character| bind(CONTROL, StaticKey::Character(character), "c0"))
            .collect::<Vec<_>>()
            .leak();
        let menu: &'static [StaticMenuEntry] = commands
            .iter()
            .map(|declared| entry(MenuContext::Chart, declared.id))
            .collect::<Vec<_>>()
            .leak();
        for (list, declared) in [
            (
                "commands",
                StaticCommands {
                    commands,
                    keybindings: &[],
                    menu: &[],
                },
            ),
            (
                "keybindings",
                StaticCommands {
                    commands: first,
                    keybindings,
                    menu: &[],
                },
            ),
            (
                "menu",
                StaticCommands {
                    commands: commands.get(..64).unwrap(),
                    keybindings: &[],
                    menu,
                },
            ),
        ] {
            assert_eq!(declared.check().err(), expected.err(), "{list}, {count}");
            let writer = declared.write::<8192>();
            let decoded = Commands::decode(writer.bytes.get(..writer.len).unwrap());
            assert_eq!(
                decoded.is_ok(),
                count == 64,
                "{list}, {count}: decode agrees"
            );
        }
    }
}

#[test]
fn invocations_round_trip() {
    for invocation in [
        Invocation {
            command: "mark".into(),
            point: None,
        },
        Invocation {
            command: "mark".into(),
            point: Some(ChartPoint {
                time: Timestamp(-5),
                price: 101.25,
            }),
        },
    ] {
        let bytes = invocation.encode().unwrap();
        assert_eq!(Invocation::decode(&bytes), Ok(invocation.clone()));
    }
    let invocation = Invocation {
        command: "m".into(),
        point: Some(ChartPoint {
            time: Timestamp(3),
            price: 0.5,
        }),
    };
    assert_eq!(
        invocation.encode().unwrap(),
        [
            0x92, 0xa1, b'm', 0x92, 3, 0xcb, 0x3f, 0xe0, 0, 0, 0, 0, 0, 0
        ],
        "[command, [time, price]]"
    );
}

#[test]
fn a_malformed_invocation_is_refused() {
    let malformed = |expected, at| Err(DecodeError::Malformed { expected, at });
    for (bytes, expected) in [
        (
            &[0x91, 0xa0][..],
            malformed("an invocation: an array of 2", 0),
        ),
        (&[0x92, 0, 0xc0], malformed("a command's id: a str", 1)),
        (
            &[0x92, 0xa0, 0x91, 0],
            malformed("a point: nil or an array of 2", 2),
        ),
        (
            &[0x92, 0xa0, 0x92, 0, 0],
            malformed("a point's price: an f64", 4),
        ),
        (
            &[0x92, 0xa0, 0xc0, 0],
            Err(DecodeError::TrailingBytes { at: 3 }),
        ),
    ] {
        assert_eq!(Invocation::decode(bytes), expected, "{bytes:x?}");
    }
}
