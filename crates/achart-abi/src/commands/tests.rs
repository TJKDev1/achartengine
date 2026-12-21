use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_core::Timestamp;
use achart_draw::input::{Modifiers, NamedKey};

use super::{
    ChartPoint, Chord, ChordKey, Command, CommandFlags, Commands, Invocation, Keybinding,
    MAX_ALIAS_BYTES, MAX_ALIASES, MAX_KEYWORD_BYTES, MAX_KEYWORDS, MAX_PARAMETER_FIELDS,
    MAX_PARAMETERS_BYTES, MenuContext, MenuEntry, StaticChord, StaticCommand, StaticCommands,
    StaticKey, StaticKeybinding, StaticMenuEntry,
};
use crate::settings_schema::{
    StaticField, StaticGroup, StaticSettingsSchema, ToSchema, static_len,
};
use crate::{CallValue, DecodeError, Settings, SettingsCodec};

const CONTROL: Modifiers = Modifiers::CONTROL;
const NONE: Modifiers = Modifiers::NONE;

const fn command(id: &'static str, title: &'static str) -> StaticCommand {
    StaticCommand::new(id, title)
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

const MARK_PARAMS: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::inputs(
    "Mark",
    &[
        StaticField::int("period", "Period", 20, 1..=500, 1),
        StaticField::text("label", "Label", ""),
    ],
)]);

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
    // The longest test value is well below 8 KiB.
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
                Command::new("mark", "Mark the crosshair"),
                Command::new("clear", "Clear the marks"),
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
        },
        "decoded commands match the declared ones"
    );
    assert_eq!(MARKER.to_commands(), Some(commands), "to_commands agrees");
}

#[test]
fn commands_with_metadata_round_trip() {
    const RICH: StaticCommands = StaticCommands {
        commands: &[
            command("mark", "Mark the crosshair")
                .with_aliases(&["m", "pin"])
                .with_keywords(&["crosshair", "annotate"])
                .with_flags(CommandFlags::SENSITIVE)
                .with_parameters(MARK_PARAMS),
            command("clear", "Clear the marks"),
        ],
        keybindings: &[bind(CONTROL, StaticKey::Character("m"), "mark")],
        menu: &[entry(MenuContext::Chart, "mark")],
    };
    let bytes = RICH.encode::<{ RICH.encoded_len() }>().unwrap();
    let decoded = Commands::decode(&bytes).unwrap();
    assert_eq!(
        decoded.commands,
        [
            Command::new("mark", "Mark the crosshair")
                .with_aliases(["m", "pin"])
                .with_keywords(["crosshair", "annotate"])
                .with_flags(CommandFlags::SENSITIVE)
                .with_parameters(MARK_PARAMS.to_schema()),
            Command::new("clear", "Clear the marks"),
        ],
        "rich and plain commands decode side by side"
    );
    assert_eq!(RICH.to_commands(), Some(decoded), "to_commands agrees");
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
        ],
        "a command without metadata keeps the 2-field layout"
    );
}

#[test]
fn metadata_layout_is_fixed_and_empty_meta_matches_two_fields() {
    const WITH_META: StaticCommands = StaticCommands {
        commands: &[command("a", "A")
            .with_aliases(&["x"])
            .with_keywords(&["y"])
            .with_flags(CommandFlags::SENSITIVE)],
        keybindings: &[],
        menu: &[],
    };
    const EMPTY_PARAMS: StaticCommands = StaticCommands {
        commands: &[command("a", "A").with_parameters(StaticSettingsSchema::EMPTY)],
        keybindings: &[],
        menu: &[],
    };
    let bytes = WITH_META.encode::<{ WITH_META.encoded_len() }>().unwrap();
    assert_eq!(
        bytes.as_slice(),
        [
            0x93, // [commands, keybindings, menu]
            0x91, // one command
            0x93, 0xa1, b'a', 0xa1, b'A', // ["a", "A", meta]
            0x94, // meta = [aliases, keywords, flags, parameters]
            0x91, 0xa1, b'x', // ["x"]
            0x91, 0xa1, b'y', // ["y"]
            4,    // sensitive
            0xc0, // nil parameters
            0x90, 0x90, // empty keybindings and menu
        ],
        "3-field command encodes [id, title, [aliases, keywords, flags, parameters or nil]]"
    );
    let explicit_empty = [
        0x93, 0x91, 0x93, 0xa1, b'a', 0xa1, b'A', 0x94, 0x90, 0x90, 0, 0xc0, 0x90, 0x90,
    ];
    let two_fields = [0x93, 0x91, 0x92, 0xa1, b'a', 0xa1, b'A', 0x90, 0x90];
    assert_eq!(
        Commands::decode(&explicit_empty),
        Commands::decode(&two_fields),
        "explicit empty metadata matches 2-field form"
    );
    let bytes = EMPTY_PARAMS
        .encode::<{ EMPTY_PARAMS.encoded_len() }>()
        .unwrap();
    assert_eq!(
        bytes.as_slice(),
        [
            0x93, 0x91, 0x93, 0xa1, b'a', 0xa1, b'A', // ["a", "A", meta]
            0x94, 0x90, 0x90, 0, // [[], [], 0,
            0x94, 1, 0x90, 0x90, 0x90, //  [1, [], [], []]]
            0x90, 0x90,
        ],
        "empty parameters schema encodes inline rather than nil"
    );
    assert_eq!(
        Commands::decode(&bytes),
        Ok(EMPTY_PARAMS.to_commands().unwrap()),
        "empty parameters schema round-trips as Some"
    );
}

#[test]
fn command_flags_follow_their_bit_and_combination_rules() {
    assert_eq!(
        CommandFlags::NONE,
        CommandFlags::default(),
        "default is none"
    );
    assert!(CommandFlags::NONE.is_empty(), "none is empty");
    assert!(!CommandFlags::UNDOABLE.is_empty(), "undoable isn't empty");
    assert!(!CommandFlags::PLANNABLE.is_empty(), "plannable isn't empty");
    assert!(!CommandFlags::SENSITIVE.is_empty(), "sensitive isn't empty");
    assert_eq!(CommandFlags::NONE.bits(), 0, "none bit");
    assert_eq!(CommandFlags::UNDOABLE.bits(), 1, "undoable bit");
    assert_eq!(
        CommandFlags::PLANNABLE.bits(),
        3,
        "plannable sets undoable too"
    );
    assert_eq!(CommandFlags::SENSITIVE.bits(), 4, "sensitive bit");

    assert!(!CommandFlags::TOGGLE.is_empty(), "toggle isn't empty");
    assert_eq!(CommandFlags::TOGGLE.bits(), 8, "toggle bit");

    // Exhaustively check all 16 4-bit combinations. Toggle (8) combines with every other flag.
    for bits in 0_u64..16 {
        let flags = CommandFlags {
            undoable: bits & 1 != 0,
            plannable: bits & 2 != 0,
            sensitive: bits & 4 != 0,
            toggle: bits & 8 != 0,
        };
        assert_eq!(flags.bits(), bits, "bits for {bits}");
        assert_eq!(flags.is_empty(), bits == 0, "is_empty for {bits}");
        let valid_general = matches!(bits & 7, 0 | 1 | 3 | 4 | 5);
        assert_eq!(flags.fits(), valid_general, "fits for {bits}");
        // A plugin's command carries undoable and plannable only together, on a toggle (#512).
        let valid_plugin = matches!(bits & 0b1011, 0b0000 | 0b1000 | 0b1011);
        assert_eq!(flags.fits_plugin(), valid_plugin, "fits_plugin for {bits}");
        assert_eq!(
            CommandFlags::from_bits(bits),
            valid_general.then_some(flags),
            "from_bits for {bits}"
        );
    }
    for unknown in [16, 17, 24, 32, 255, u64::MAX] {
        assert_eq!(
            CommandFlags::from_bits(unknown),
            None,
            "unknown flag bits {unknown}"
        );
    }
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
        }],
        "decoded primary keybinding"
    );
    assert_eq!(PRIMARY.to_commands(), Some(decoded), "to_commands agrees");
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
        Err("N isn't the commands' encoded length"),
        "wrong buffer size fails"
    );
    let bytes = MARKER.encode::<{ MARKER.encoded_len() }>().unwrap();
    assert_eq!(Ok(bytes.to_vec()), encoded(MARKER), "exact size succeeds");
}

#[test]
fn no_commands_is_the_default() {
    const NONE: StaticCommands = StaticCommands {
        commands: &[],
        keybindings: &[],
        menu: &[],
    };
    let bytes = NONE.encode::<{ NONE.encoded_len() }>().unwrap();
    assert_eq!(bytes, [0x93, 0x90, 0x90, 0x90], "empty commands bytes");
    let commands = Commands::decode(&bytes).unwrap();
    assert_eq!(commands, Commands::default(), "decodes to default");
    assert!(commands.is_empty(), "default is empty");
    assert!(
        !MARKER.to_commands().unwrap().is_empty(),
        "marker isn't empty"
    );
}

#[test]
fn a_command_is_found_by_id() {
    let commands = MARKER.to_commands().unwrap();
    assert_eq!(
        commands
            .command("clear")
            .map(|command| command.title.as_str()),
        Some("Clear the marks"),
        "found by id"
    );
    assert_eq!(commands.command("Mark the crosshair"), None, "a title");
}

const BYTES_33: &str = "012345678901234567890123456789012";
const NINE_FIELDS: StaticSettingsSchema = StaticSettingsSchema::new(&[
    StaticGroup::inputs(
        "First",
        &[
            StaticField::bool("f1", "F1", false),
            StaticField::bool("f2", "F2", false),
            StaticField::bool("f3", "F3", false),
            StaticField::bool("f4", "F4", false),
        ],
    ),
    StaticGroup::inputs(
        "Second",
        &[
            StaticField::bool("f5", "F5", false),
            StaticField::bool("f6", "F6", false),
            StaticField::bool("f7", "F7", false),
            StaticField::bool("f8", "F8", false),
            StaticField::bool("f9", "F9", false),
        ],
    ),
]);
const BAD_PARAM_SCHEMA: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::inputs(
    "Bad",
    &[StaticField::int("period", "Period", 0, 1..=10, 1)],
)]);
const STYLE_PARAM_SCHEMA: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::style(
    "Style",
    &[StaticField::bool("b", "B", false)],
)]);

/// Commands that break a rule, each with the message the check gives.
const BROKEN: [(StaticCommands, &str); 27] = [
    (
        StaticCommands {
            commands: &[command("mark", "Mark").with_parameters(STYLE_PARAM_SCHEMA)],
            keybindings: &[],
            menu: &[],
        },
        "a command's parameters may have no style groups",
    ),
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
            commands: &[command("mark", "Mark").with_aliases(&["a", "b", "c", "d", "e"])],
            keybindings: &[],
            menu: &[],
        },
        "a command may have at most 4 aliases",
    ),
    (
        StaticCommands {
            commands: &[command("mark", "Mark").with_aliases(&[""])],
            keybindings: &[],
            menu: &[],
        },
        "a command's alias must be 1 to 32 bytes",
    ),
    (
        StaticCommands {
            commands: &[command("mark", "Mark").with_aliases(&[BYTES_33])],
            keybindings: &[],
            menu: &[],
        },
        "a command's alias must be 1 to 32 bytes",
    ),
    (
        StaticCommands {
            commands: &[command("mark", "Mark")
                .with_keywords(&["k1", "k2", "k3", "k4", "k5", "k6", "k7", "k8", "k9"])],
            keybindings: &[],
            menu: &[],
        },
        "a command may have at most 8 keywords",
    ),
    (
        StaticCommands {
            commands: &[command("mark", "Mark").with_keywords(&[""])],
            keybindings: &[],
            menu: &[],
        },
        "a command's keyword must be 1 to 32 bytes",
    ),
    (
        StaticCommands {
            commands: &[command("mark", "Mark").with_keywords(&[BYTES_33])],
            keybindings: &[],
            menu: &[],
        },
        "a command's keyword must be 1 to 32 bytes",
    ),
    (
        StaticCommands {
            commands: &[command("mark", "Mark").with_flags(CommandFlags::UNDOABLE)],
            keybindings: &[],
            menu: &[],
        },
        "a plugin's command may be undoable and plannable only together, on a toggle",
    ),
    (
        StaticCommands {
            commands: &[command("mark", "Mark").with_flags(CommandFlags {
                undoable: false,
                plannable: true,
                sensitive: false,
                toggle: false,
            })],
            keybindings: &[],
            menu: &[],
        },
        "a plannable command must be undoable and not sensitive",
    ),
    (
        StaticCommands {
            commands: &[command("mark", "Mark").with_flags(CommandFlags::PLANNABLE)],
            keybindings: &[],
            menu: &[],
        },
        "a plugin's command may be undoable and plannable only together, on a toggle",
    ),
    (
        StaticCommands {
            commands: &[command("mark", "Mark").with_flags(CommandFlags {
                undoable: true,
                plannable: false,
                sensitive: true,
                toggle: false,
            })],
            keybindings: &[],
            menu: &[],
        },
        "a plugin's command may be undoable and plannable only together, on a toggle",
    ),
    (
        StaticCommands {
            commands: &[command("mark", "Mark").with_flags(CommandFlags {
                undoable: false,
                plannable: true,
                sensitive: true,
                toggle: false,
            })],
            keybindings: &[],
            menu: &[],
        },
        "a plannable command must be undoable and not sensitive",
    ),
    (
        StaticCommands {
            commands: &[command("mark", "Mark").with_flags(CommandFlags {
                undoable: true,
                plannable: true,
                sensitive: true,
                toggle: false,
            })],
            keybindings: &[],
            menu: &[],
        },
        "a plannable command must be undoable and not sensitive",
    ),
    (
        StaticCommands {
            commands: &[command("mark", "Mark").with_parameters(NINE_FIELDS)],
            keybindings: &[],
            menu: &[],
        },
        "a command's parameters may have at most 8 fields",
    ),
    (
        StaticCommands {
            commands: &[command("mark", "Mark").with_parameters(BAD_PARAM_SCHEMA)],
            keybindings: &[],
            menu: &[],
        },
        "an integer field needs min <= default <= max and a step of at least 1",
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
fn aliases_keywords_and_parameters_fit_exact_limits() {
    // 32-byte ASCII and 32-byte multi-byte UTF-8 (16 × "é" = 32 bytes).
    const ASCII_32: &str = "01234567890123456789012345678901";
    const UTF8_32: &str = "éééééééééééééééé";
    const EIGHT_FIELDS: StaticSettingsSchema = StaticSettingsSchema::new(&[
        StaticGroup::inputs(
            "First",
            &[
                StaticField::bool("f1", "F1", false),
                StaticField::bool("f2", "F2", false),
                StaticField::bool("f3", "F3", false),
                StaticField::bool("f4", "F4", false),
            ],
        ),
        StaticGroup::inputs(
            "Second",
            &[
                StaticField::bool("f5", "F5", false),
                StaticField::bool("f6", "F6", false),
                StaticField::bool("f7", "F7", false),
                StaticField::bool("f8", "F8", false),
            ],
        ),
    ]);
    const AT_LIMIT: StaticCommands = StaticCommands {
        commands: &[command("mark", "Mark")
            .with_aliases(&["a", ASCII_32, UTF8_32, "four"])
            .with_keywords(&["1", "2", "3", "4", "5", "6", ASCII_32, UTF8_32])
            .with_flags(CommandFlags::SENSITIVE)
            .with_parameters(EIGHT_FIELDS)],
        keybindings: &[],
        menu: &[],
    };
    assert_eq!(ASCII_32.len(), MAX_ALIAS_BYTES, "ascii boundary");
    assert_eq!(UTF8_32.len(), MAX_KEYWORD_BYTES, "utf8 boundary");
    assert_eq!(
        AT_LIMIT.commands[0].aliases.len(),
        MAX_ALIASES,
        "exact alias count"
    );
    assert_eq!(
        AT_LIMIT.commands[0].keywords.len(),
        MAX_KEYWORDS,
        "exact keyword count"
    );
    let bytes = AT_LIMIT.encode::<{ AT_LIMIT.encoded_len() }>().unwrap();
    let decoded = Commands::decode(&bytes).unwrap();
    assert_eq!(
        decoded.commands[0]
            .parameters
            .as_ref()
            .unwrap()
            .fields()
            .count(),
        MAX_PARAMETER_FIELDS,
        "8 fields decode"
    );
    assert_eq!(AT_LIMIT.to_commands(), Some(decoded), "to_commands agrees");
}

#[test]
fn utf8_terms_count_bytes_not_characters() {
    const UTF8_33: &str = "ééééééééééééééééa";
    const OVER_ALIAS: StaticCommands = StaticCommands {
        commands: &[command("mark", "Mark").with_aliases(&[UTF8_33])],
        keybindings: &[],
        menu: &[],
    };
    const OVER_KEYWORD: StaticCommands = StaticCommands {
        commands: &[command("mark", "Mark").with_keywords(&[UTF8_33])],
        keybindings: &[],
        menu: &[],
    };
    assert_eq!(UTF8_33.len(), MAX_KEYWORD_BYTES + 1, "utf8 over boundary");
    for (label, over) in [("utf8 alias", OVER_ALIAS), ("utf8 keyword", OVER_KEYWORD)] {
        assert!(over.check().is_err(), "{label}: check refuses");
        let writer = over.write::<8192>();
        assert!(
            matches!(
                Commands::decode(writer.bytes.get(..writer.len).unwrap()),
                Err(DecodeError::Malformed { .. })
            ),
            "{label}: decode refuses"
        );
    }
}

/// A 1-field parameters schema whose text default has `text_len` bytes, leaked so a
/// `StaticSettingsSchema` can hold it.
fn text_parameters(text_len: usize) -> StaticSettingsSchema {
    let text: &'static str = String::leak("a".repeat(text_len));
    let fields: &'static [StaticField] = vec![StaticField::text("t", "T", text)].leak();
    let groups: &'static [StaticGroup] = vec![StaticGroup::inputs("G", fields)].leak();
    StaticSettingsSchema::new(groups)
}

#[test]
fn parameters_schema_encodes_to_at_most_4_kib() {
    assert_eq!(MAX_PARAMETERS_BYTES, 4096, "4 KiB");
    // Measure the framing overhead once so the boundary is exact: 4096 passes, 4097 fails.
    let probe = text_parameters(1000);
    let overhead = static_len(&probe) - 1000;
    let exact = text_parameters(MAX_PARAMETERS_BYTES - overhead);
    let over = text_parameters(MAX_PARAMETERS_BYTES - overhead + 1);
    assert_eq!(static_len(&exact), MAX_PARAMETERS_BYTES, "exact 4 KiB");
    assert_eq!(
        static_len(&over),
        MAX_PARAMETERS_BYTES + 1,
        "exact 4 KiB + 1"
    );

    let at_limit = StaticCommands {
        commands: vec![command("a", "A").with_parameters(exact)].leak(),
        keybindings: &[],
        menu: &[],
    };
    assert_eq!(at_limit.check(), Ok(()), "4 KiB passes check");
    let writer = at_limit.write::<8192>();
    let bytes = writer.bytes.get(..writer.len).unwrap();
    assert_eq!(
        Commands::decode(bytes),
        Ok(at_limit.to_commands().unwrap()),
        "4 KiB decodes"
    );

    let too_large = StaticCommands {
        commands: vec![command("a", "A").with_parameters(over)].leak(),
        keybindings: &[],
        menu: &[],
    };
    assert_eq!(
        too_large.check(),
        Err("a command's parameters may encode to at most 4096 bytes"),
        "4 KiB + 1 fails check"
    );
    let writer = too_large.write::<8192>();
    let bytes = writer.bytes.get(..writer.len).unwrap();
    assert_eq!(
        Commands::decode(bytes),
        Err(DecodeError::Malformed {
            expected: "a command's parameters: at most 4096 bytes encoded",
            at: 11,
        }),
        "4 KiB + 1 fails decode at the schema's start"
    );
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
    assert_eq!(DIFFERENT.check(), Ok(()), "distinct chords and menus pass");
    let decoded = Commands::decode(&encoded(DIFFERENT).unwrap()).unwrap();
    let primary: Vec<bool> = decoded
        .keybindings
        .iter()
        .map(|binding| binding.chord.primary)
        .collect();
    assert_eq!(
        primary,
        [false, false, false, false, true, true],
        "primary flags preserved"
    );
    assert_eq!(decoded.menu.len(), 2, "both contexts preserved");
}

#[test]
fn decode_says_where_the_commands_break_the_rules() {
    let cases: [(&[u8], &str, usize); 7] = [
        (&[0x92, 0x90, 0x90], "commands: an array of 3", 0),
        (
            &[0x93, 0x91, 0x91, 0xa1, b'a', 0x90, 0x90],
            "commands: an array of at most 64 [id, title] or [id, title, meta], each id once",
            2,
        ),
        (
            &[
                0x93, 0x91, 0x94, 0xa1, b'a', 0xa1, b'A', 0x90, 0x90, 0x90, 0x90,
            ],
            "commands: an array of at most 64 [id, title] or [id, title, meta], each id once",
            2,
        ),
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
    assert_eq!(
        Commands::decode(&[0x93, 0x90, 0x90, 0x90, 0xc0]),
        Err(DecodeError::TrailingBytes { at: 4 }),
        "trailing byte refused"
    );
}

#[test]
fn decode_refuses_malformed_keys() {
    let key = "a key: [0, named key] or [1, a character, not A to Z or blank]";
    for bytes in [
        &[0x93, 0x90, 0x91, 0x92, 0x92, 0, 0x92, 0, 31][..],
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
}

#[test]
fn decode_refuses_malformed_metadata_flags_and_style_groups() {
    let cases: [(&[u8], &str, usize); 6] = [
        (
            &[0x93, 0x91, 0x93, 0xa1, b'a', 0xa1, b'A', 0xc0, 0x90, 0x90],
            "command metadata: [aliases, keywords, flags, parameters or nil]",
            7,
        ),
        (
            &[
                0x93, 0x91, 0x93, 0xa1, b'a', 0xa1, b'A', 0x93, 0x90, 0x90, 0, 0x90, 0x90,
            ],
            "command metadata: [aliases, keywords, flags, parameters or nil]",
            7,
        ),
        (
            &[
                0x93, 0x91, 0x93, 0xa1, b'a', 0xa1, b'A', 0x94, 0x91, 0xa1, 0xff, 0x90, 0, 0xc0,
                0x90, 0x90,
            ],
            "a command's alias: a str of 1 to 32 bytes",
            9,
        ),
        (
            &[
                0x93, 0x91, 0x93, 0xa1, b'a', 0xa1, b'A', 0x94, 0x90, 0x91, 0xa1, 0xff, 0, 0xc0,
                0x90, 0x90,
            ],
            "a command's keyword: a str of 1 to 32 bytes",
            10,
        ),
        (
            // A style group (role 1) in command parameters is refused.
            &[
                0x93, 0x91, 0x93, 0xa1, b'a', 0xa1, b'A', // ["a", "A",
                0x94, 0x90, 0x90, 0, // [[], [], 0,
                0x94, 1, 0x91, // schema: [1, [group],
                0x93, 0xa1, b'S', 1, 0x90, // ["S", style(1), []]
                0x90, 0x90, 0x90, 0x90,
            ],
            "a command parameter group: inputs, with no style groups",
            17,
        ),
        (
            // Negative flag value (-1 = 0xff in MessagePack fixint).
            &[
                0x93, 0x91, 0x93, 0xa1, b'a', 0xa1, b'A', 0x94, 0x90, 0x90, 0xff, 0xc0, 0x90, 0x90,
            ],
            FLAGS_RULE,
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
}

#[test]
fn decode_refuses_disallowed_and_unknown_flag_bits() {
    for bits in [1_u8, 2, 3, 5, 6, 7, 9, 10, 13, 14, 15, 16, 127] {
        let bytes = [
            0x93, 0x91, 0x93, 0xa1, b'a', 0xa1, b'A', 0x94, 0x90, 0x90, bits, 0xc0, 0x90, 0x90,
        ];
        assert_eq!(
            Commands::decode(&bytes),
            Err(DecodeError::Malformed {
                expected: FLAGS_RULE,
                at: 10,
            }),
            "flag bits {bits}"
        );
    }
}

const FLAGS_RULE: &str = "a command's flags: a sum of 4 (sensitive) and 8 (toggle), or 11 \
                          (undoable, plannable and toggle)";

#[test]
fn a_plugins_toggle_may_be_plannable() {
    const PLANNABLE: StaticCommands = StaticCommands {
        commands: &[command("labels", "Labels").with_flags(CommandFlags::PLANNABLE_TOGGLE)],
        keybindings: &[],
        menu: &[],
    };
    const NOT_A_TOGGLE: StaticCommands = StaticCommands {
        commands: &[command("labels", "Labels").with_flags(CommandFlags::PLANNABLE)],
        keybindings: &[],
        menu: &[],
    };
    assert_eq!(CommandFlags::PLANNABLE_TOGGLE.bits(), 11, "1 + 2 + 8");
    let bytes = PLANNABLE.encode::<{ PLANNABLE.encoded_len() }>().unwrap();
    let decoded = Commands::decode(&bytes).unwrap();
    assert_eq!(
        decoded.command("labels").map(|command| command.flags),
        Some(CommandFlags::PLANNABLE_TOGGLE),
        "a plugin's plannable toggle decodes"
    );
    assert!(
        NOT_A_TOGGLE.check().is_err(),
        "a plugin's plannable command that isn't a toggle is refused"
    );
}

#[test]
fn a_toggle_round_trips_alone_and_with_sensitive() {
    const TOGGLES: StaticCommands = StaticCommands {
        commands: &[
            command("crosshair", "Crosshair").with_flags(CommandFlags::TOGGLE),
            command("live", "Live trading").with_flags(CommandFlags {
                sensitive: true,
                toggle: true,
                ..CommandFlags::NONE
            }),
            command("mark", "Mark"),
        ],
        keybindings: &[],
        menu: &[],
    };
    let bytes = TOGGLES.encode::<{ TOGGLES.encoded_len() }>().unwrap();
    assert_eq!(
        bytes.get(26),
        Some(&8),
        "a toggle's flags encode as 8, after [\"crosshair\", \"Crosshair\", [[], [],"
    );
    let decoded = Commands::decode(&bytes).unwrap();
    assert_eq!(
        Some(&decoded),
        TOGGLES.to_commands().as_ref(),
        "toggles round-trip"
    );
    assert!(decoded.is_toggle("crosshair"), "a toggle alone");
    assert!(decoded.is_toggle("live"), "a sensitive toggle");
    assert!(!decoded.is_toggle("mark"), "a command with no flags");
    assert!(
        !decoded.is_toggle("missing"),
        "a command it doesn't declare"
    );
    assert_eq!(
        decoded.command("live").map(|command| command.flags.bits()),
        Some(12),
        "sensitive and toggle sum to 12"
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
    let arguments = Settings::new()
        .with("enabled", true)
        .with("period", 21_i64)
        .with("scale", 1.5_f64)
        .with("label", "fast");
    for invocation in [
        Invocation {
            command: "mark".into(),
            point: None,
            arguments: None,
        },
        Invocation {
            command: "mark".into(),
            point: Some(ChartPoint {
                time: Timestamp(-5),
                price: 101.25,
            }),
            arguments: None,
        },
        Invocation {
            command: "mark".into(),
            point: None,
            arguments: Some(Settings::new()),
        },
        Invocation {
            command: "mark".into(),
            point: Some(ChartPoint {
                time: Timestamp(10),
                price: 50.0,
            }),
            arguments: Some(arguments),
        },
    ] {
        let bytes = invocation.encode().unwrap();
        assert_eq!(
            Invocation::decode(&bytes),
            Ok(invocation.clone()),
            "{invocation:?}"
        );
    }
}

#[test]
fn invocation_layout_uses_two_fields_without_arguments_and_three_with_them() {
    let without_arguments = Invocation {
        command: "m".into(),
        point: Some(ChartPoint {
            time: Timestamp(3),
            price: 0.5,
        }),
        arguments: None,
    };
    assert_eq!(
        without_arguments.encode().unwrap(),
        [
            0x92, 0xa1, b'm', 0x92, 3, 0xcb, 0x3f, 0xe0, 0, 0, 0, 0, 0, 0
        ],
        "[command, [time, price]]"
    );

    let with_arguments = Invocation {
        command: "m".into(),
        point: None,
        arguments: Some(Settings::new().with("n", 7_i64)),
    };
    let encoded_args = Settings::new().with("n", 7_i64).encode().unwrap();
    let len = u8::try_from(encoded_args.len()).unwrap();
    let mut expected = vec![0x93, 0xa1, b'm', 0xc0, 0xc4, len];
    expected.extend_from_slice(&encoded_args);
    assert_eq!(
        with_arguments.encode().unwrap(),
        expected,
        "[command, nil, arguments: bin]"
    );
}

#[test]
fn a_malformed_invocation_is_refused() {
    let malformed = |expected, at| Err(DecodeError::Malformed { expected, at });
    for (bytes, expected) in [
        (
            &[0x91, 0xa0][..],
            malformed("an invocation: an array of 2 or 3", 0),
        ),
        (
            &[0x94, 0xa0, 0xc0, 0xc4, 1, 0x80, 0xc0],
            malformed("an invocation: an array of 2 or 3", 0),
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
            &[0x93, 0xa0, 0xc0, 0xc0],
            malformed("command arguments: a bin", 3),
        ),
        (
            &[0x93, 0xa0, 0xc0, 0x80],
            malformed("command arguments: a bin", 3),
        ),
        (
            // arguments bin holds an empty array instead of a settings map.
            &[0x93, 0xa0, 0xc0, 0xc4, 1, 0x90],
            malformed("settings: a map", 5),
        ),
        (
            // arguments bin holds a duplicate setting name.
            &[
                0x93, 0xa0, 0xc0, 0xc4, 7, 0x82, 0xa1, b'a', 1, 0xa1, b'a', 2,
            ],
            malformed("a setting's name: a str not used before", 9),
        ),
        (
            // arguments bin holds trailing bytes after the settings map.
            &[0x93, 0xa0, 0xc0, 0xc4, 2, 0x80, 0x00],
            malformed("command arguments: one settings map", 6),
        ),
        (
            &[0x92, 0xa0, 0xc0, 0],
            Err(DecodeError::TrailingBytes { at: 3 }),
        ),
        (
            &[0x93, 0xa0, 0xc0, 0xc4, 1, 0x80, 0],
            Err(DecodeError::TrailingBytes { at: 6 }),
        ),
    ] {
        assert_eq!(Invocation::decode(bytes), expected, "{bytes:x?}");
    }
}

#[test]
fn only_an_enabled_command_runs_and_each_availability_names_itself() {
    use alloc::string::ToString as _;

    use super::Availability;

    let cases = [
        (Availability::Enabled, true, "enabled"),
        (Availability::Disabled, false, "disabled"),
        (Availability::Hidden, false, "hidden"),
    ];
    for (availability, runs, name) in cases {
        assert_eq!(availability.can_run(), runs, "{name}");
        assert_eq!(availability.to_string(), name, "{availability:?}");
        assert_eq!(
            Availability::from_tag(availability.tag()),
            Some(availability),
            "{name}'s tag"
        );
    }
    assert_eq!(Availability::default(), Availability::Enabled);
    assert_eq!(Availability::from_tag(3), None, "past hidden");
}
