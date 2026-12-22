//! Plugin modules for tests: a WebAssembly header and custom sections, with no code. The install
//! and the trust screens read only the sections.

use achart_abi::commands::{self, StaticCommand, StaticCommands};
use achart_abi::manifest::{self, Orders, Role, StaticManifest, StaticPermission};
use achart_abi::services::{self, StaticNeeded, StaticProvided, StaticServices};
use achart_host::with_section;

use super::PluginFile;

/// The 8-byte header of an empty core WebAssembly module: `\0asm` and version 1.
pub(crate) const EMPTY_MODULE: &[u8] = b"\0asm\x01\0\0\0";

/// Encodes a `const` manifest, services or commands into its section's bytes.
macro_rules! encoded {
    ($value:expr) => {
        $value
            .encode::<{ $value.encoded_len() }>()
            .unwrap()
            .to_vec()
    };
}

/// A plugin that asks for nothing.
pub(crate) const PLAIN: StaticManifest = StaticManifest {
    id: "test.plain",
    version: "1.0.0",
    roles: &[Role::Compute],
    permissions: &[],
    name: None,
    icon: None,
};

/// A plugin that asks for a host, storage and paper orders.
pub(crate) const FEED_1: StaticManifest = StaticManifest {
    id: "test.feed",
    version: "1.0.0",
    roles: &[Role::Compute],
    permissions: &[
        StaticPermission::Net(&["api.example.com"]),
        StaticPermission::Storage,
        StaticPermission::Orders(Orders::Paper),
    ],
    name: None,
    icon: None,
};

/// `FEED_1`'s next version, which asks for one more host and for live orders.
pub(crate) const FEED_2: StaticManifest = StaticManifest {
    id: "test.feed",
    version: "1.1.0",
    roles: &[Role::Compute],
    permissions: &[
        StaticPermission::Net(&["api.example.com", "stream.example.com:8443"]),
        StaticPermission::Storage,
        StaticPermission::Orders(Orders::Live),
    ],
    name: None,
    icon: None,
};

/// `FEED_1`'s next version, which asks for nothing new.
pub(crate) const FEED_1_1: StaticManifest = StaticManifest {
    id: "test.feed",
    version: "1.0.1",
    roles: &[Role::Compute],
    permissions: &[
        StaticPermission::Net(&["api.example.com"]),
        StaticPermission::Orders(Orders::Paper),
    ],
    name: None,
    icon: None,
};

/// A strategy that asks for live orders.
pub(crate) const TRADER: StaticManifest = StaticManifest {
    id: "test.trader",
    version: "2.0.0",
    roles: &[Role::Compute],
    permissions: &[StaticPermission::Orders(Orders::Live)],
    name: None,
    icon: None,
};

/// A webhook sink: hosts the user names, and a bus topic.
pub(crate) const HOOK: StaticManifest = StaticManifest {
    id: "test.hook",
    version: "0.3.0",
    roles: &[Role::Sink],
    permissions: &[
        StaticPermission::UserHosts,
        StaticPermission::Bus {
            publish: &[],
            subscribe: &["alerts"],
        },
    ],
    name: None,
    icon: None,
};

/// A plugin that provides a service, for the plugins that need it.
pub(crate) const PROVIDER: StaticManifest = StaticManifest {
    id: "test.provider",
    version: "1.0.0",
    roles: &[Role::Compute],
    permissions: &[],
    name: None,
    icon: None,
};

/// A plugin that needs [`PROVIDES`]' service.
pub(crate) const NEEDS_PLUGIN: StaticManifest = StaticManifest {
    id: "test.needs",
    version: "1.0.0",
    roles: &[Role::Compute],
    permissions: &[],
    name: None,
    icon: None,
};

pub(crate) const PROVIDES: StaticServices = StaticServices {
    provides: &[StaticProvided {
        name: "symbols.search",
        version: "1.2.0",
    }],
    needs: &[],
};

pub(crate) const NEEDS: StaticServices = StaticServices {
    provides: &[],
    needs: &[StaticNeeded {
        name: "symbols.search",
        range: "^1",
    }],
};

pub(crate) const COMMANDS: StaticCommands = StaticCommands {
    commands: &[StaticCommand::new("refresh", "Refresh")],
    keybindings: &[],
    menu: &[],
};

/// The module of `manifest`, with no other sections.
pub(crate) fn wasm(manifest: &[u8]) -> Vec<u8> {
    with_section(EMPTY_MODULE, manifest::SECTION, manifest).unwrap()
}

/// The bytes of a `const` manifest, services or commands.
pub(crate) use encoded;

/// A plugin file of the module of `manifest`'s bytes.
pub(crate) fn plugin(manifest: &[u8]) -> PluginFile {
    PluginFile::from_wasm(wasm(manifest)).unwrap()
}

#[test]
fn the_fixtures_read_back() {
    let bytes = wasm(&encoded!(PROVIDER));
    let bytes = with_section(&bytes, services::SECTION, &encoded!(PROVIDES)).unwrap();
    let bytes = with_section(&bytes, commands::SECTION, &encoded!(COMMANDS)).unwrap();
    let file = PluginFile::from_wasm(bytes).unwrap();
    assert_eq!(file.manifest().id, "test.provider", "the id");
    assert_eq!(file.services().provides.len(), 1, "the services");
    assert_eq!(file.commands().commands.len(), 1, "the commands");
    assert_eq!(file.settings_schema(), None, "no settings");
    for manifest in [
        encoded!(PLAIN),
        encoded!(FEED_1),
        encoded!(FEED_2),
        encoded!(FEED_1_1),
        encoded!(TRADER),
        encoded!(HOOK),
        encoded!(NEEDS_PLUGIN),
    ] {
        PluginFile::from_wasm(wasm(&manifest)).unwrap();
    }
}
