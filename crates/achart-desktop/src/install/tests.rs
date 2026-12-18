use std::error::Error as _;
use std::fs;
use std::path::Path;

use achart_abi::manifest::{self, Orders, StaticManifest, StaticPermission};
use achart_abi::settings_schema::{
    self, StaticField, StaticGroup, StaticSettingsSchema, encode_static, static_len,
};
use achart_abi::{commands, services};
use achart_host::manifest::Permission;
use achart_host::{Bus, PluginError, with_section};

use super::fixtures::{
    EMPTY_MODULE, FEED_1, FEED_1_1, FEED_2, NEEDS, NEEDS_PLUGIN, PLAIN, PROVIDER, PROVIDES,
    encoded, plugin, wasm,
};
use super::{
    InstallError, MAX_PLUGIN_BYTES, MAX_VERSION_LEN, MODULE_FILE, PluginFile, PluginFolder,
    Replaces, valid_version,
};
use crate::grants_file::Approval;
use crate::tests::empty_folder;

const PERIOD: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::inputs(
    "Inputs",
    &[StaticField::int("period", "Period", 20, 1..=500, 1)],
)]);

fn approve_all(file: &PluginFile) -> Approval {
    Approval {
        asked: file.manifest().permissions.clone(),
        approved: file.manifest().permissions.clone(),
    }
}

fn installed(folder: &PluginFolder) -> Vec<String> {
    folder
        .list()
        .unwrap()
        .into_iter()
        .map(|listed| listed.id)
        .collect()
}

#[test]
fn a_plugin_file_reads_its_sections() {
    let bytes = with_section(EMPTY_MODULE, "name", b"ignored").unwrap();
    let bytes = with_section(&bytes, manifest::SECTION, &encoded!(NEEDS_PLUGIN)).unwrap();
    let bytes = with_section(&bytes, services::SECTION, &encoded!(NEEDS)).unwrap();
    let file = PluginFile::from_wasm(bytes).unwrap();
    assert_eq!(file.manifest().id, "test.needs", "the id");
    assert_eq!(file.services().needs.len(), 1, "the services");
    assert!(file.commands().commands.is_empty(), "no commands");
    assert_eq!(file.settings_schema(), None, "no settings");
    let with_settings = PluginFile::from_wasm(
        with_section(
            &wasm(&encoded!(PLAIN)),
            settings_schema::SECTION,
            &encode_static::<{ static_len(&PERIOD) }>(&PERIOD).unwrap(),
        )
        .unwrap(),
    )
    .unwrap();
    let fields = with_settings
        .settings_schema()
        .map(|schema| schema.groups.len());
    assert_eq!(fields, Some(1), "the settings schema");
    assert!(file.wasm().starts_with(b"\0asm"), "the module's bytes");
}

#[test]
fn a_file_that_isnt_an_installable_plugin_is_refused() {
    const DEVICE: StaticManifest = StaticManifest { id: "con", ..PLAIN };
    const BAD_VERSION: StaticManifest = StaticManifest {
        version: "1.0\nAllow",
        ..PLAIN
    };
    const BAD_HOST: StaticManifest = StaticManifest {
        permissions: &[StaticPermission::Net(&["a.com", "evil.com\nbank.com"])],
        ..PLAIN
    };
    let invalid = |wasm: Vec<u8>| match PluginFile::from_wasm(wasm) {
        Err(InstallError::Invalid(PluginError::InvalidModule(_))) => true,
        other => panic!("expected an invalid module, got {other:?}"),
    };
    let plain = wasm(&encoded!(PLAIN));
    assert!(invalid(b"not wasm".to_vec()), "not WebAssembly");
    assert!(invalid(EMPTY_MODULE.to_vec()), "no manifest");
    assert!(
        invalid(with_section(&plain, services::SECTION, b"\xc1").unwrap()),
        "services that don't decode"
    );
    assert!(
        invalid(with_section(&plain, commands::SECTION, b"\xc1").unwrap()),
        "commands that don't decode"
    );
    assert!(
        invalid(with_section(&plain, settings_schema::SECTION, b"\xc1").unwrap()),
        "settings that don't decode"
    );
    assert!(
        matches!(PluginFile::from_wasm(wasm(&encoded!(DEVICE))), Err(InstallError::Id(id)) if id == "con"),
        "an id Windows keeps for a device"
    );
    assert!(
        matches!(
            PluginFile::from_wasm(wasm(&encoded!(BAD_HOST))),
            Err(InstallError::Host(host)) if host == "evil.com\nbank.com"
        ),
        "a host with a line break"
    );
    assert!(
        matches!(
            PluginFile::from_wasm(wasm(&encoded!(BAD_VERSION))),
            Err(InstallError::Version(version)) if version == "1.0\nAllow"
        ),
        "a version with a line break"
    );
}

#[test]
fn versions_are_short_words_of_semver_characters() {
    for (version, valid) in [
        ("1.2.3", true),
        ("1.2.3-beta.1+build.7", true),
        ("nightly", true),
        ("", false),
        ("1.0 beta", false),
        ("1.0\nAllow", false),
        ("1.0\u{202e}", false),
        ("1_0", false),
    ] {
        assert_eq!(valid_version(version), valid, "{version:?}");
    }
    assert!(valid_version(&"1".repeat(MAX_VERSION_LEN)), "the longest");
    assert!(
        !valid_version(&"1".repeat(MAX_VERSION_LEN + 1)),
        "one byte past it"
    );
}

#[test]
fn a_plugin_past_the_size_limit_is_refused_before_it_is_read() {
    let limit = usize::try_from(MAX_PLUGIN_BYTES).unwrap();
    let mut at_limit = wasm(&encoded!(PLAIN));
    // A custom section named `pad` fills the module up to the limit. Its size takes 5 bytes,
    // so the padding's length doesn't change the section's header.
    let padding = limit - at_limit.len() - 1 - 5 - 4;
    let mut size = u32::try_from(4 + padding).unwrap();
    at_limit.push(0);
    for _ in 0..4 {
        at_limit.push(u8::try_from(size & 0x7f).unwrap() | 0x80);
        size >>= 7;
    }
    at_limit.push(u8::try_from(size).unwrap());
    at_limit.extend([3, b'p', b'a', b'd']);
    at_limit.resize(limit, 0);
    assert_eq!(at_limit.len(), limit, "the module is at the limit");
    let file = PluginFile::from_wasm(at_limit.clone()).unwrap();
    assert_eq!(file.manifest().id, "test.plain", "a module at the limit");

    at_limit.push(0);
    assert!(
        matches!(
            PluginFile::from_wasm(at_limit.clone()),
            Err(InstallError::TooLarge)
        ),
        "one byte past the limit"
    );
    let folder = empty_folder("too-large");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join("big.wasm");
    fs::write(&path, &at_limit).unwrap();
    assert!(
        matches!(PluginFile::read(&path), Err(InstallError::TooLarge)),
        "a file one byte past the limit"
    );
    let installs = PluginFolder::new(folder.join("plugins"));
    fs::create_dir_all(installs.folder().join("test.plain")).unwrap();
    fs::rename(
        &path,
        installs.folder().join("test.plain").join(MODULE_FILE),
    )
    .unwrap();
    assert_eq!(
        installs.replaces(&plugin(&encoded!(PLAIN))).unwrap(),
        Replaces::Unreadable,
        "an installed module past the limit"
    );
    assert!(
        matches!(
            PluginFile::read(&folder.join("missing.wasm")),
            Err(InstallError::Io { .. })
        ),
        "a missing file"
    );
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn an_installed_plugin_reads_back_with_its_grants() {
    let folder = PluginFolder::new(empty_folder("install"));
    let file = plugin(&encoded!(FEED_1));
    let approval = Approval {
        asked: file.manifest().permissions.clone(),
        approved: vec![Permission::Storage],
    };
    assert_eq!(
        folder.replaces(&file).unwrap(),
        Replaces::Nothing,
        "nothing yet"
    );
    assert!(
        folder.plugin("test.feed").unwrap().is_none(),
        "not installed yet"
    );
    folder.install(&file, &approval).unwrap();

    let installed = folder.plugin("test.feed").unwrap().unwrap();
    assert_eq!(installed.file.wasm(), file.wasm(), "the module");
    assert_eq!(installed.approval.as_ref(), Some(&approval), "the approval");
    assert_eq!(
        installed.grants().permissions(),
        [Permission::Storage],
        "the grants"
    );
    assert!(installed.newly_asked().is_empty(), "nothing new");
    assert_eq!(
        folder.approval("test.feed").unwrap(),
        Some(approval),
        "the approval alone"
    );
    assert_eq!(
        fs::read(folder.folder().join("test.feed").join(MODULE_FILE)).unwrap(),
        file.wasm(),
        "the module's file"
    );
    assert!(
        !folder
            .folder()
            .join("test.feed/plugin.wasm.partial")
            .exists(),
        "the partial module was renamed"
    );
    fs::remove_dir_all(folder.folder()).unwrap();
}

#[test]
fn an_install_says_what_it_replaces() {
    const OLDER: StaticManifest = StaticManifest {
        version: "0.9.0",
        ..FEED_1
    };
    const NAMED: StaticManifest = StaticManifest {
        version: "nightly",
        ..FEED_1
    };
    let folder = PluginFolder::new(empty_folder("replaces"));
    let v1 = plugin(&encoded!(FEED_1));
    folder.install(&v1, &approve_all(&v1)).unwrap();
    let other = |previous: &str, older| Replaces::OtherVersion {
        previous: previous.into(),
        older,
    };
    let cases = [
        (
            plugin(&encoded!(FEED_1)),
            Replaces::SameVersion,
            "the same version",
        ),
        (
            plugin(&encoded!(FEED_2)),
            other("1.0.0", false),
            "a newer version",
        ),
        (
            plugin(&encoded!(OLDER)),
            other("1.0.0", true),
            "an older version",
        ),
        (
            plugin(&encoded!(NAMED)),
            other("1.0.0", false),
            "a version that isn't semver",
        ),
        (
            plugin(&encoded!(PLAIN)),
            Replaces::Nothing,
            "another plugin",
        ),
    ];
    for (file, replaces, case) in cases {
        assert_eq!(folder.replaces(&file).unwrap(), replaces, "{case}");
    }
    fs::remove_dir_all(folder.folder()).unwrap();
}

#[test]
fn an_install_over_a_named_or_damaged_version_says_so() {
    const NAMED: StaticManifest = StaticManifest {
        version: "nightly",
        ..FEED_1
    };
    let folder = PluginFolder::new(empty_folder("replaces-named"));
    let v1 = plugin(&encoded!(FEED_1));
    folder
        .install(&plugin(&encoded!(NAMED)), &Approval::default())
        .unwrap();
    assert_eq!(
        folder.replaces(&v1).unwrap(),
        Replaces::OtherVersion {
            previous: "nightly".into(),
            older: false,
        },
        "from a named version"
    );

    fs::write(
        folder.folder().join("test.feed").join(MODULE_FILE),
        b"damaged",
    )
    .unwrap();
    assert_eq!(
        folder.replaces(&v1).unwrap(),
        Replaces::Unreadable,
        "a damaged module"
    );
    fs::remove_dir_all(folder.folder()).unwrap();
}

#[test]
fn an_upgrade_that_asks_for_more_keeps_the_old_grants_until_the_user_decides() {
    let folder = PluginFolder::new(empty_folder("upgrade"));
    let v1 = plugin(&encoded!(FEED_1));
    let approval = approve_all(&v1);
    folder.install(&v1, &approval).unwrap();
    // An install that stopped after writing the module, or an app that installs the upgrade
    // with the old approval until the user answers the prompt.
    let v2 = plugin(&encoded!(FEED_2));
    folder.install(&v2, &approval).unwrap();
    let installed = folder.plugin("test.feed").unwrap().unwrap();
    assert_eq!(
        installed.newly_asked(),
        [
            Permission::Net(vec!["stream.example.com:8443".into()]),
            Permission::Orders(Orders::Live),
        ],
        "the new host and live orders"
    );
    assert_eq!(
        installed.grants().permissions(),
        [
            Permission::Net(vec!["api.example.com".into()]),
            Permission::Storage,
            Permission::Orders(Orders::Paper),
        ],
        "only what the user approved"
    );

    let v1_1 = plugin(&encoded!(FEED_1_1));
    folder.install(&v1_1, &approval).unwrap();
    let installed = folder.plugin("test.feed").unwrap().unwrap();
    assert!(
        installed.newly_asked().is_empty(),
        "an upgrade that asks for less"
    );
    fs::remove_dir_all(folder.folder()).unwrap();
}

#[test]
fn grants_written_for_another_module_grant_nothing() {
    let folder = PluginFolder::new(empty_folder("other-module"));
    let v1 = plugin(&encoded!(FEED_1));
    let v2 = plugin(&encoded!(FEED_2));
    let approval = approve_all(&v1);
    folder.install(&v1, &approval).unwrap();
    // An upgrade that stopped after the module was written: v2 next to v1's grants.
    fs::write(
        folder.folder().join("test.feed").join(MODULE_FILE),
        v2.wasm(),
    )
    .unwrap();
    let installed = folder.plugin("test.feed").unwrap().unwrap();
    assert_eq!(installed.approval, None, "not v2's approval");
    assert!(installed.grants().permissions().is_empty(), "no grants");
    assert_eq!(
        folder.approval("test.feed").unwrap(),
        Some(approval.clone()),
        "a prompt still starts from v1's approval"
    );

    // A review of v1 saved after v2 replaced it.
    folder.set_approval(&v1, &approval).unwrap();
    let installed = folder.plugin("test.feed").unwrap().unwrap();
    assert_eq!(installed.approval, None, "a review of the old module");
    folder.set_approval(&v2, &approval).unwrap();
    let installed = folder.plugin("test.feed").unwrap().unwrap();
    assert_eq!(installed.approval, Some(approval), "a review of this one");
    fs::remove_dir_all(folder.folder()).unwrap();
}

#[test]
fn a_plugin_without_grants_gets_nothing_and_asks_for_everything() {
    let folder = PluginFolder::new(empty_folder("no-grants"));
    let file = plugin(&encoded!(FEED_1));
    folder.install(&file, &approve_all(&file)).unwrap();
    fs::remove_file(folder.folder().join("test.feed/grants")).unwrap();
    let installed = folder.plugin("test.feed").unwrap().unwrap();
    assert_eq!(installed.approval, None, "no approval");
    assert!(installed.grants().permissions().is_empty(), "no grants");
    assert_eq!(
        installed.newly_asked(),
        file.manifest().permissions,
        "everything"
    );
    fs::remove_dir_all(folder.folder()).unwrap();
}

#[test]
fn the_list_holds_each_plugin_by_id_and_skips_what_isnt_one() {
    let folder = PluginFolder::new(empty_folder("list"));
    assert!(
        installed(&folder).is_empty(),
        "a folder that doesn't exist yet"
    );
    for manifest in [encoded!(PLAIN), encoded!(FEED_1), encoded!(PROVIDER)] {
        let file = plugin(&manifest);
        folder.install(&file, &approve_all(&file)).unwrap();
    }
    let root = folder.folder();
    fs::write(root.join("stray-file"), b"x").unwrap();
    fs::create_dir_all(root.join("Not-An-Id")).unwrap();
    fs::create_dir_all(root.join("test.empty")).unwrap();
    fs::create_dir_all(root.join("test.moved")).unwrap();
    fs::copy(
        root.join("test.plain").join(MODULE_FILE),
        root.join("test.moved").join(MODULE_FILE),
    )
    .unwrap();
    fs::create_dir_all(root.join("test.damaged")).unwrap();
    fs::write(root.join("test.damaged").join(MODULE_FILE), b"damaged").unwrap();
    fs::write(root.join("test.feed/grants"), b"achart-grants 1\nasked\n").unwrap();

    let listed = folder.list().unwrap();
    let ids: Vec<&str> = listed.iter().map(|listed| listed.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "test.damaged",
            "test.feed",
            "test.moved",
            "test.plain",
            "test.provider"
        ],
        "in id order"
    );
    let errors: Vec<String> = listed
        .iter()
        .map(|listed| match &listed.plugin {
            Ok(_) => "ok".into(),
            Err(InstallError::Invalid(_)) => "invalid".into(),
            Err(InstallError::Grants(error)) => format!("grants line {}", error.line),
            Err(InstallError::Id(id)) => format!("id {id}"),
            Err(error) => panic!("unexpected {error}"),
        })
        .collect();
    assert_eq!(
        errors,
        ["invalid", "grants line 2", "id test.plain", "ok", "ok"],
        "what doesn't read"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn an_id_that_cant_be_a_folder_is_never_installed() {
    let folder = PluginFolder::new(empty_folder("bad-ids"));
    // Folders whose names aren't ids, each holding a module, which none of the calls may read.
    for name in ["a b", "Upper"] {
        let plugin_folder = folder.folder().join(name);
        fs::create_dir_all(&plugin_folder).unwrap();
        fs::write(plugin_folder.join(MODULE_FILE), wasm(&encoded!(PLAIN))).unwrap();
        fs::write(plugin_folder.join("grants"), "achart-grants 1\n").unwrap();
    }
    assert!(installed(&folder).is_empty(), "the list leaves them out");
    for id in ["..", "a/b", "con", "", "a.", "a b", "Upper"] {
        assert!(folder.plugin(id).unwrap().is_none(), "{id:?}");
        assert_eq!(folder.approval(id).unwrap(), None, "{id:?}'s approval");
        assert!(
            matches!(folder.remove_anyway(id), Err(InstallError::NotInstalled(_))),
            "removing {id:?}"
        );
    }
    assert!(
        folder.folder().join("a b").join(MODULE_FILE).exists(),
        "nothing was removed"
    );
    fs::remove_dir_all(folder.folder()).unwrap();
}

#[test]
fn an_io_error_is_reported_and_not_taken_for_a_missing_plugin() {
    let root = empty_folder("io-errors");
    fs::create_dir_all(&root).unwrap();
    let not_a_folder = root.join("file");
    fs::write(&not_a_folder, b"x").unwrap();
    assert!(
        matches!(
            PluginFolder::new(&not_a_folder).list(),
            Err(InstallError::Io { .. })
        ),
        "listing a file"
    );

    // A folder where the module should be can't be read or removed as a file.
    let folder = PluginFolder::new(root.join("plugins"));
    fs::create_dir_all(folder.folder().join("test.plain").join(MODULE_FILE)).unwrap();
    let file = plugin(&encoded!(PLAIN));
    assert!(
        matches!(folder.replaces(&file), Err(InstallError::Io { .. })),
        "reading the module"
    );
    assert!(
        matches!(
            folder.remove_anyway("test.plain"),
            Err(InstallError::Io { .. })
        ),
        "removing the module"
    );
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn approvals_change_only_for_installed_plugins() {
    let folder = PluginFolder::new(empty_folder("set-approval"));
    let file = plugin(&encoded!(FEED_1));
    assert!(
        matches!(
            folder.set_approval(&file, &Approval::default()),
            Err(InstallError::NotInstalled(id)) if id == "test.feed"
        ),
        "before the install"
    );
    folder.install(&file, &approve_all(&file)).unwrap();
    folder.set_approval(&file, &Approval::default()).unwrap();
    assert_eq!(
        folder.approval("test.feed").unwrap(),
        Some(Approval::default()),
        "the new approval"
    );
    fs::remove_dir_all(folder.folder()).unwrap();
}

/// A module of `manifest` with the services `services`.
fn with_services(manifest: &[u8], services: &[u8]) -> PluginFile {
    let bytes = with_section(&wasm(manifest), services::SECTION, services).unwrap();
    PluginFile::from_wasm(bytes).unwrap()
}

/// A folder named for `test` with a provider and a plugin that needs it installed, and a bus
/// that knows their services.
fn provider_and_dependent(test: &str) -> (PluginFolder, Bus) {
    let folder = PluginFolder::new(empty_folder(test));
    let bus = Bus::new();
    for file in [
        with_services(&encoded!(PROVIDER), &encoded!(PROVIDES)),
        with_services(&encoded!(NEEDS_PLUGIN), &encoded!(NEEDS)),
    ] {
        folder.install(&file, &approve_all(&file)).unwrap();
        let _unmet = bus.install_services(&file.manifest().id, file.services().clone());
    }
    (folder, bus)
}

#[test]
fn removing_a_plugin_others_need_asks_first() {
    let (folder, bus) = provider_and_dependent("remove-needed");
    let refused = folder.remove("test.provider", &bus).unwrap_err();
    let InstallError::Needed(dependents) = &refused else {
        panic!("expected the plugins that need it, got {refused}");
    };
    let ids: Vec<&str> = dependents
        .iter()
        .map(|dependent| dependent.plugin.as_str())
        .collect();
    assert_eq!(ids, ["test.needs"], "the dependent");
    assert_eq!(refused.to_string(), "test.needs need it", "the message");
    assert!(
        folder.plugin("test.provider").unwrap().is_some(),
        "still installed"
    );

    folder.remove_anyway("test.provider").unwrap();
    assert_eq!(installed(&folder), ["test.needs"], "what is left");
    assert!(
        matches!(
            folder.remove_anyway("test.provider"),
            Err(InstallError::NotInstalled(id)) if id == "test.provider"
        ),
        "removing it twice"
    );
    fs::remove_dir_all(folder.folder()).unwrap();
}

#[test]
fn removing_a_plugin_with_another_provider_says_who_takes_over() {
    const SECOND: StaticManifest = StaticManifest {
        id: "test.second",
        ..PROVIDER
    };
    let (folder, bus) = provider_and_dependent("remove-rerouted");
    let second = with_services(&encoded!(SECOND), &encoded!(PROVIDES));
    folder.install(&second, &approve_all(&second)).unwrap();
    let _unmet = bus.install_services("test.second", second.services().clone());

    let rerouted = folder.remove("test.provider", &bus).unwrap();
    let fallbacks: Vec<(&str, &str)> = rerouted
        .iter()
        .map(|dependent| {
            let fallback = dependent.fallback.as_ref().unwrap();
            (dependent.plugin.as_str(), fallback.plugin.as_str())
        })
        .collect();
    assert_eq!(fallbacks, [("test.needs", "test.second")], "who takes over");
    assert!(
        !folder.folder().join("test.provider").exists(),
        "its folder is gone"
    );
    assert!(
        matches!(
            folder.remove("test.provider", &bus),
            Err(InstallError::NotInstalled(id)) if id == "test.provider"
        ),
        "removing it twice"
    );
    fs::remove_dir_all(folder.folder()).unwrap();
}

#[test]
fn errors_explain_themselves() {
    let io = || std::io::Error::other("disk on fire");
    let cases = [
        (
            InstallError::TooLarge,
            "the plugin is larger than 67108864 bytes",
            false,
        ),
        (
            InstallError::Invalid(PluginError::InvalidModule("no manifest".into())),
            "not a plugin: invalid plugin module: no manifest",
            true,
        ),
        (
            InstallError::Id("con".into()),
            "`con` can't be installed under that name",
            false,
        ),
        (
            InstallError::Version("1 0".into()),
            "the plugin's version \"1 0\" isn't valid",
            false,
        ),
        (
            InstallError::Host("a b".into()),
            "the plugin asks for the invalid host \"a b\"",
            false,
        ),
        (
            InstallError::NotInstalled("a.b".into()),
            "no plugin `a.b` is installed",
            false,
        ),
        (InstallError::Needed(Vec::new()), " need it", false),
        (
            InstallError::Grants(crate::grants_file::DamagedGrants {
                line: 2,
                reason: "bad",
            }),
            "the grants file is damaged: line 2: bad",
            true,
        ),
        (
            InstallError::Io {
                path: Path::new("a").to_owned(),
                error: io(),
            },
            "a: disk on fire",
            true,
        ),
    ];
    for (error, message, has_source) in cases {
        assert_eq!(error.to_string(), message);
        assert_eq!(error.source().is_some(), has_source, "{message}'s source");
    }
}
