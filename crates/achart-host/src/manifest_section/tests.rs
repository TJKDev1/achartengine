use achart_abi::commands::{CommandFlags, StaticCommand, StaticCommands};
use achart_abi::manifest::{Role, StaticManifest};
use achart_abi::services::{StaticNeeded, StaticProvided, StaticServices};
use achart_abi::settings_schema::ToSchema;
use achart_abi::settings_schema::static_len;
use achart_abi::settings_schema::{StaticField, StaticGroup, StaticSettingsSchema};
use achart_abi::settings_schema::{encode_static, encode_static_for};
use achart_abi::{Commands, Manifest, Services, SettingsSchema};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::{
    HEADER, read_commands, read_manifest, read_services, read_settings_schema, read_u32,
    with_section, write_leb128,
};
use crate::PluginError;

const SMA: StaticManifest = StaticManifest {
    id: "achart.sma",
    version: "0.1.0",
    roles: &[Role::Compute],
    permissions: &[],
    name: None,
    icon: None,
};

fn sma_bytes() -> Vec<u8> {
    SMA.encode::<{ SMA.encoded_len() }>().unwrap().to_vec()
}

/// A section with id `id` around `contents`. Every test section is shorter than 128 bytes, so
/// its size takes one byte.
fn section(id: u8, contents: &[u8]) -> Vec<u8> {
    let mut bytes = vec![id, u8::try_from(contents.len()).unwrap()];
    bytes.extend_from_slice(contents);
    bytes
}

fn custom(name: &str, payload: &[u8]) -> Vec<u8> {
    let mut contents = vec![u8::try_from(name.len()).unwrap()];
    contents.extend_from_slice(name.as_bytes());
    contents.extend_from_slice(payload);
    section(0, &contents)
}

fn module(sections: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = HEADER.to_vec();
    for section in sections {
        bytes.extend_from_slice(section);
    }
    bytes
}

const PERIOD: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::inputs(
    "Inputs",
    &[StaticField::int("period", "Period", 20, 1..=500, 1)],
)]);

fn period_bytes() -> Vec<u8> {
    encode_static::<{ static_len(&PERIOD) }>(&PERIOD)
        .unwrap()
        .to_vec()
}

fn invalid(wasm: &[u8]) -> String {
    match read_manifest(wasm) {
        Err(PluginError::InvalidModule(message)) => message,
        other => panic!("expected an invalid module, got {other:?}"),
    }
}

#[test]
fn the_manifest_is_found_among_other_sections() {
    const NAMED: StaticManifest = SMA.with_name("Simple Moving Average");
    let wasm = module(&[
        section(1, &[0x60, 0, 0]),
        custom("name", b"anything"),
        custom("achart.manifest", &sma_bytes()),
        section(10, &[0]),
    ]);
    assert_eq!(
        read_manifest(&wasm),
        Ok(Manifest {
            id: "achart.sma".into(),
            version: "0.1.0".into(),
            roles: vec![Role::Compute],
            permissions: Vec::new(),
            name: None,
            icon: None,
        })
    );
    let named_bytes = NAMED.encode::<{ NAMED.encoded_len() }>().unwrap();
    let named_wasm = module(&[custom("achart.manifest", &named_bytes)]);
    let named = read_manifest(&named_wasm).unwrap();
    assert_eq!(
        named.name.as_deref(),
        Some("Simple Moving Average"),
        "declared display name"
    );
    assert_eq!(
        named.display_name(),
        "Simple Moving Average",
        "display_name reads back"
    );
}

#[test]
fn a_module_needs_exactly_one_manifest() {
    assert!(invalid(&module(&[custom("name", b"")])).contains("no achart.manifest"));
    let manifest = custom("achart.manifest", &sma_bytes());
    assert!(invalid(&module(&[manifest.clone(), manifest])).contains("two"));
}

#[test]
fn only_a_section_with_the_exact_name_counts() {
    let wasm = module(&[custom("achart.manifest2", &sma_bytes())]);
    assert!(invalid(&wasm).contains("no achart.manifest"));
}

#[test]
fn other_bytes_are_not_a_module() {
    assert!(invalid(b"").contains("not a WebAssembly"));
    // A component has the same magic and another version.
    assert!(invalid(b"\0asm\x0d\0\x01\0").contains("not a WebAssembly"));
}

#[test]
fn sections_must_fit_in_the_module() {
    let mut wasm = module(&[custom("achart.manifest", &sma_bytes())]);
    wasm.pop();
    assert!(invalid(&wasm).contains("past the end"));
    assert!(invalid(&module(&[vec![0]])).contains("size"), "no size");
    // A custom section whose name claims 9 bytes but holds 1.
    assert!(invalid(&module(&[section(0, &[9, b'a'])])).contains("name runs past"));
}

#[test]
fn with_section_replaces_the_manifest_and_keeps_the_rest() {
    const NEXT: StaticManifest = StaticManifest {
        id: "achart.sma",
        version: "0.2.0",
        roles: &[Role::Compute],
        permissions: &[],
        name: None,
        icon: None,
    };
    let next = NEXT.encode::<{ NEXT.encoded_len() }>().unwrap();
    let wasm = module(&[
        custom("achart.manifest", &sma_bytes()),
        custom("achart.settings", &period_bytes()),
    ]);
    let swapped = with_section(&wasm, "achart.manifest", &next).unwrap();
    // Two manifest sections would fail to read.
    assert_eq!(
        read_manifest(&swapped).unwrap().version,
        "0.2.0",
        "the new manifest"
    );
    assert_eq!(
        read_settings_schema(&swapped),
        Ok(Some(PERIOD.to_schema())),
        "the schema stays"
    );
}

#[test]
fn with_section_drops_every_section_of_the_name_and_adds_one_last() {
    // A type section whose size takes all 5 bytes, which must be copied as it is.
    let types = vec![1, 0x81, 0x80, 0x80, 0x80, 0, 9];
    let wasm = module(&[
        custom("x", &[1]),
        types.clone(),
        custom("xy", &[2]),
        custom("x", &[]),
    ]);
    assert_eq!(
        with_section(&wasm, "x", b"new"),
        Ok(module(&[
            types.clone(),
            custom("xy", &[2]),
            custom("x", b"new")
        ])),
        "replaced"
    );
    assert_eq!(
        with_section(&module(core::slice::from_ref(&types)), "x", b"new"),
        Ok(module(&[types, custom("x", b"new")])),
        "added"
    );
}

#[test]
fn with_section_writes_a_size_over_127_in_two_bytes() {
    let payload = [7; 200];
    // The contents are the name's length, the name and the payload: 202 bytes.
    let mut expected = module(&[vec![0, 0xca, 0x01, 1, b'x']]);
    expected.extend_from_slice(&payload);
    assert_eq!(with_section(&HEADER, "x", &payload), Ok(expected));
}

#[test]
fn with_section_refuses_what_isnt_a_module() {
    for (wasm, message) in [
        (Vec::new(), "not a WebAssembly module"),
        (b"\0asm\x0d\0\x01\0".to_vec(), "not a WebAssembly module"),
        (
            module(&[vec![0, 3, 1, b'x']]),
            "a section runs past the end of the module",
        ),
        (
            module(&[vec![0]]),
            "a section's size is cut off or doesn't fit in 32 bits",
        ),
        (
            module(&[vec![0, 0x80]]),
            "a section's size is cut off or doesn't fit in 32 bits",
        ),
        (
            module(&[vec![1, 0x80, 0x80, 0x80, 0x80, 0x10]]),
            "a section's size is cut off or doesn't fit in 32 bits",
        ),
        (
            module(&[vec![0, 2, 9, b'a']]),
            "a custom section's name runs past the section",
        ),
    ] {
        assert_eq!(
            with_section(&wasm, "x", &[]),
            Err(PluginError::InvalidModule(message.into())),
            "{wasm:?}"
        );
    }
}

#[test]
fn leb128_writes_7_bits_a_byte() {
    for (value, expected) in [
        (0, &[0x00][..]),
        (127, &[0x7f]),
        (128, &[0x80, 0x01]),
        (624_485, &[0xe5, 0x8e, 0x26]),
    ] {
        let mut bytes = Vec::new();
        write_leb128(&mut bytes, value);
        assert_eq!(bytes, expected, "{value}");
    }
}

#[test]
fn a_manifest_that_doesnt_decode_says_why() {
    let message = invalid(&module(&[custom("achart.manifest", &[0x95, 2])]));
    assert!(message.contains("ABI version 2"), "{message}");
    // A plugin built for ABI version 10: its manifest, and a schema in ADR 0040's layout,
    // [["Inputs", [["period", "Period", [0, 20, 1, 500, 1]]]]].
    let mut manifest = sma_bytes();
    assert_eq!(
        manifest.get(1),
        Some(&11),
        "the version follows the array's marker"
    );
    manifest[1] = 10;
    let mut abi_10_schema = vec![0x91, 0x92, 0xa6];
    abi_10_schema.extend_from_slice(b"Inputs");
    abi_10_schema.extend_from_slice(&[0x91, 0x93, 0xa6]);
    abi_10_schema.extend_from_slice(b"period");
    abi_10_schema.push(0xa6);
    abi_10_schema.extend_from_slice(b"Period");
    abi_10_schema.extend_from_slice(&[0x95, 0, 20, 1, 0xcd, 0x01, 0xf4, 1]);
    let abi_10 = module(&[
        custom("achart.manifest", &manifest),
        custom("achart.settings", &abi_10_schema),
    ]);
    let message = invalid_schema(&abi_10);
    assert!(
        message.contains("the plugin was built for ABI version 10, but the host speaks 11"),
        "{message}"
    );
}

#[test]
fn leb128_reads_up_to_five_bytes() {
    assert_eq!(read_u32(&[0x05, 0xaa]), Some((5, &[0xaa][..])));
    assert_eq!(read_u32(&[0x80, 0x01]), Some((128, &[][..])));
    assert_eq!(read_u32(&[0xe5, 0x8e, 0x26]), Some((624_485, &[][..])));
    assert_eq!(
        read_u32(&[0xff, 0xff, 0xff, 0xff, 0x0f]),
        Some((u32::MAX, &[][..]))
    );
    assert_eq!(read_u32(&[0xff, 0xff, 0xff, 0xff, 0x1f]), None, "past u32");
    assert_eq!(
        read_u32(&[0x80, 0x80, 0x80, 0x80, 0x80, 0x00]),
        None,
        "six bytes"
    );
    assert_eq!(read_u32(&[0x80]), None, "cut off");
    assert_eq!(read_u32(&[]), None, "empty");
}

fn invalid_schema(wasm: &[u8]) -> String {
    match read_settings_schema(wasm) {
        Err(PluginError::InvalidModule(message)) => message,
        other => panic!("expected an invalid module, got {other:?}"),
    }
}

#[test]
fn the_settings_schema_is_read_beside_the_manifest() {
    let wasm = module(&[
        custom("achart.settings", &period_bytes()),
        custom("name", b"anything"),
        custom("achart.manifest", &sma_bytes()),
    ]);
    assert_eq!(read_settings_schema(&wasm), Ok(Some(PERIOD.to_schema())));
    assert_eq!(
        read_manifest(&wasm).map(|manifest| manifest.id),
        Ok("achart.sma".into()),
        "the manifest reads as before"
    );
}

#[test]
fn a_settings_field_over_its_keyword_cap_is_refused() {
    const EIGHT: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::inputs(
        "Inputs",
        &[StaticField::int("length", "Length", 20, 1..=500, 1)
            .with_keywords(&["k", "k", "k", "k", "k", "k", "k", "k"])],
    )]);
    let mut bytes = encode_static::<{ static_len(&EIGHT) }>(&EIGHT)
        .unwrap()
        .to_vec();
    let wasm = |bytes: &[u8]| {
        module(&[
            custom("achart.manifest", &sma_bytes()),
            custom("achart.settings", bytes),
        ])
    };
    assert_eq!(
        read_settings_schema(&wasm(&bytes)),
        Ok(Some(EIGHT.to_schema())),
        "8 keywords are read"
    );
    // The keywords array, 8 one-byte strs, says 9.
    let keywords = bytes
        .windows(3)
        .position(|window| window == [0x98, 0xa1, b'k'])
        .unwrap();
    bytes[keywords] = 0x99;
    let message = invalid_schema(&wasm(&bytes));
    assert!(
        message.contains("a field's keywords: an array of at most 8"),
        "9 keywords are refused: {message}"
    );
}

#[test]
fn a_settings_schema_may_name_only_its_own_plugin_tokens() {
    const OWN: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::style(
        "Style",
        &[
            StaticField::colour("col", "Colour", "{plugin/achart.sma/accent}"),
            StaticField::line_style_token("dash", "Dash", "{plugin/achart.sma/dash}"),
        ],
    )]);
    const OTHER: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::style(
        "Style",
        &[StaticField::colour(
            "col",
            "Colour",
            "{plugin/other.sma/accent}",
        )],
    )]);
    let own_bytes = encode_static_for::<{ static_len(&OWN) }>(&OWN, Some("achart.sma")).unwrap();
    let other_bytes =
        encode_static_for::<{ static_len(&OTHER) }>(&OTHER, Some("other.sma")).unwrap();

    let own_wasm = module(&[
        custom("achart.manifest", &sma_bytes()),
        custom("achart.settings", &own_bytes),
    ]);
    assert_eq!(
        read_settings_schema(&own_wasm),
        Ok(Some(OWN.to_schema())),
        "manifest id matches plugin token"
    );
    let stolen_wasm = module(&[
        custom("achart.manifest", &sma_bytes()),
        custom("achart.settings", &other_bytes),
    ]);
    let message = invalid_schema(&stolen_wasm);
    assert!(
        message.contains("invalid settings schema"),
        "other plugin's token is refused: {message}"
    );
}

#[test]
fn a_plugin_without_a_schema_has_none() {
    let wasm = module(&[custom("achart.manifest", &sma_bytes())]);
    assert_eq!(read_settings_schema(&wasm), Ok(None));
}

#[test]
fn a_schema_needs_a_manifest_the_host_reads() {
    let schema = custom("achart.settings", &period_bytes());
    let message = invalid_schema(&module(core::slice::from_ref(&schema)));
    assert!(message.contains("no achart.manifest"), "{message}");
    let old = custom("achart.manifest", &[0x95, 2]);
    let message = invalid_schema(&module(&[old, schema]));
    assert!(message.contains("ABI version 2"), "{message}");
}

#[test]
fn a_module_has_at_most_one_schema() {
    let schema = custom("achart.settings", &period_bytes());
    let wasm = module(&[
        custom("achart.manifest", &sma_bytes()),
        schema.clone(),
        schema,
    ]);
    assert_eq!(
        invalid_schema(&wasm),
        "the module has two achart.settings sections"
    );
    assert!(read_manifest(&wasm).is_ok(), "the manifest reads as before");
    assert_eq!(
        read_services(&wasm),
        Ok(Services::default()),
        "and so do the services"
    );
}

#[test]
fn a_schema_that_doesnt_decode_says_why() {
    let wasm = module(&[
        custom("achart.manifest", &sma_bytes()),
        // [1, [["", ...]]]
        custom("achart.settings", &[0x94, 1, 0x91, 0x93, 0xa0]),
    ]);
    assert_eq!(
        invalid_schema(&wasm),
        "invalid settings schema: expected a group's label: a str of 1 to 256 bytes at byte 4"
    );
    let empty = module(&[
        custom("achart.manifest", &sma_bytes()),
        custom("achart.settings", &[0x94, 1, 0x90, 0x90, 0x90]),
    ]);
    assert_eq!(
        read_settings_schema(&empty),
        Ok(Some(SettingsSchema::default())),
        "while an empty one is fine"
    );
    let abi_10 = module(&[
        custom("achart.manifest", &sma_bytes()),
        custom("achart.settings", &[0x90]),
    ]);
    assert_eq!(
        invalid_schema(&abi_10),
        "invalid settings schema: expected a settings schema: an array of 4 at byte 0",
        "nor does ADR 0040's layout"
    );
}

const GREETER: StaticServices = StaticServices {
    provides: &[StaticProvided {
        name: "greeting",
        version: "1.2.0",
    }],
    needs: &[StaticNeeded {
        name: "names",
        range: "^0.3",
    }],
};

fn greeter_bytes() -> Vec<u8> {
    GREETER
        .encode::<{ GREETER.encoded_len() }>()
        .unwrap()
        .to_vec()
}

fn invalid_services(wasm: &[u8]) -> String {
    match read_services(wasm) {
        Err(PluginError::InvalidModule(message)) => message,
        other => panic!("expected an invalid module, got {other:?}"),
    }
}

#[test]
fn the_services_are_read_beside_the_manifest_and_schema() {
    let wasm = module(&[
        custom("achart.services", &greeter_bytes()),
        custom("achart.settings", &period_bytes()),
        custom("achart.manifest", &sma_bytes()),
    ]);
    assert_eq!(read_services(&wasm), Ok(GREETER.to_services().unwrap()));
    assert_eq!(read_settings_schema(&wasm), Ok(Some(PERIOD.to_schema())));
    assert!(read_manifest(&wasm).is_ok());
}

#[test]
fn a_plugin_without_services_provides_and_needs_nothing() {
    let wasm = module(&[custom("achart.manifest", &sma_bytes())]);
    assert_eq!(read_services(&wasm), Ok(Services::default()));
}

#[test]
fn services_need_a_manifest_the_host_reads() {
    let services = custom("achart.services", &greeter_bytes());
    let message = invalid_services(&module(core::slice::from_ref(&services)));
    assert!(message.contains("no achart.manifest"), "{message}");
    let old = custom("achart.manifest", &[0x95, 2]);
    let message = invalid_services(&module(&[old, services]));
    assert!(message.contains("ABI version 2"), "{message}");
}

#[test]
fn a_shell_provides_and_needs_no_services() {
    const EMPTY: StaticServices = StaticServices {
        provides: &[],
        needs: &[],
    };
    const SHELL: StaticManifest = StaticManifest {
        id: "shell.default",
        roles: &[Role::Shell],
        ..SMA
    };
    let manifest = custom(
        "achart.manifest",
        &SHELL.encode::<{ SHELL.encoded_len() }>().unwrap(),
    );
    let wasm = module(&[
        manifest.clone(),
        custom("achart.services", &greeter_bytes()),
    ]);
    assert_eq!(
        invalid_services(&wasm),
        "a shell may provide and need no services (ADR 0064)"
    );
    assert!(read_manifest(&wasm).is_ok(), "the manifest itself is fine");
    let wasm = module(&[
        manifest,
        custom(
            "achart.services",
            &EMPTY.encode::<{ EMPTY.encoded_len() }>().unwrap(),
        ),
    ]);
    assert_eq!(read_services(&wasm), Ok(Services::default()));
}

#[test]
fn a_shell_that_asks_for_a_permission_is_refused() {
    let mut bytes = sma_bytes();
    bytes.truncate(bytes.len() - 3);
    // Roles: [5]. Permissions: [storage].
    bytes.extend([0x91, 5, 0x91, 0x91, 1]);
    let message = invalid(&module(&[custom("achart.manifest", &bytes)]));
    assert!(message.contains("a shell's permissions: none"), "{message}");
}

#[test]
fn a_module_has_at_most_one_services_section() {
    let services = custom("achart.services", &greeter_bytes());
    let wasm = module(&[
        custom("achart.manifest", &sma_bytes()),
        services.clone(),
        services,
    ]);
    assert_eq!(
        invalid_services(&wasm),
        "the module has two achart.services sections"
    );
    assert!(read_manifest(&wasm).is_ok(), "the manifest reads as before");
    assert_eq!(
        read_settings_schema(&wasm),
        Ok(None),
        "and so does the schema"
    );
}

#[test]
fn services_that_dont_decode_say_why() {
    let wasm = module(&[
        custom("achart.manifest", &sma_bytes()),
        custom("achart.services", &[0x91, 0x90]),
    ]);
    assert_eq!(
        invalid_services(&wasm),
        "invalid services: expected services: an array of 2 at byte 0"
    );
}

const MARKER: StaticCommands = StaticCommands {
    commands: &[StaticCommand::new("mark", "Mark")],
    keybindings: &[],
    menu: &[],
};

const RICH_PARAMS: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::inputs(
    "Mark",
    &[StaticField::int("period", "Period", 20, 1..=500, 1)],
)]);

const RICH_MARKER: StaticCommands = StaticCommands {
    commands: &[StaticCommand::new("mark", "Mark")
        .with_aliases(&["m"])
        .with_keywords(&["pin"])
        .with_flags(CommandFlags::SENSITIVE)
        .with_parameters(RICH_PARAMS)],
    keybindings: &[],
    menu: &[],
};

fn marker_bytes() -> Vec<u8> {
    MARKER
        .encode::<{ MARKER.encoded_len() }>()
        .unwrap()
        .to_vec()
}

fn invalid_commands(wasm: &[u8]) -> String {
    match read_commands(wasm) {
        Err(PluginError::InvalidModule(message)) => message,
        other => panic!("expected an invalid module, got {other:?}"),
    }
}

#[test]
fn the_commands_are_read_beside_the_other_sections() {
    let wasm = module(&[
        custom("achart.commands", &marker_bytes()),
        custom("achart.services", &greeter_bytes()),
        custom("achart.manifest", &sma_bytes()),
    ]);
    assert_eq!(read_commands(&wasm), Ok(MARKER.to_commands().unwrap()));
    assert_eq!(read_services(&wasm), Ok(GREETER.to_services().unwrap()));
    let without = module(&[custom("achart.manifest", &sma_bytes())]);
    assert_eq!(read_commands(&without), Ok(Commands::default()));
}

#[test]
fn commands_need_a_manifest_and_one_section_that_decodes() {
    let commands = custom("achart.commands", &marker_bytes());
    let message = invalid_commands(&module(core::slice::from_ref(&commands)));
    assert!(message.contains("no achart.manifest"), "{message}");
    let manifest = custom("achart.manifest", &sma_bytes());
    let twice = module(&[manifest.clone(), commands.clone(), commands]);
    assert_eq!(
        invalid_commands(&twice),
        "the module has two achart.commands sections"
    );
    assert_eq!(read_services(&twice), Ok(Services::default()), "unaffected");
    let broken = module(&[manifest, custom("achart.commands", &[0x90])]);
    assert_eq!(
        invalid_commands(&broken),
        "invalid commands: expected commands: an array of 3 at byte 0",
        "broken section refused"
    );
}

#[test]
fn read_commands_decodes_metadata_and_refuses_plugin_disallowed_flags() {
    let manifest = custom("achart.manifest", &sma_bytes());
    let rich_bytes = RICH_MARKER
        .encode::<{ RICH_MARKER.encoded_len() }>()
        .unwrap()
        .to_vec();
    let wasm = module(&[manifest.clone(), custom("achart.commands", &rich_bytes)]);
    assert_eq!(
        read_commands(&wasm),
        Ok(RICH_MARKER.to_commands().unwrap()),
        "metadata and parameters read back from the module"
    );
    // Plugin section carrying undoable flag (1) is refused.
    let undoable = [
        0x93, 0x91, 0x93, 0xa1, b'a', 0xa1, b'A', 0x94, 0x90, 0x90, 1, 0xc0, 0x90, 0x90,
    ];
    let bad = module(&[manifest, custom("achart.commands", &undoable)]);
    assert!(
        invalid_commands(&bad).contains("a command's flags"),
        "undoable flag in a plugin section is refused"
    );
}
