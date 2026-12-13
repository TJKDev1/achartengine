# 0012: A plugin's manifest is a custom section of its module

- Status: accepted
- Date: 2026-12-01
- Issue: #107

## Context

The host has to know a plugin's id, version, roles and permissions before it runs the plugin:
the install dialog shows the permissions for the user to approve (DESIGN §8), and a node's kind
names the plugin by id and role (ADR 0008). Until now nothing in a module said any of this.

## Options

1. **A custom section of the module.** The SDK writes the manifest into a section named
   `achart.manifest` at compile time. The host reads it from the module's bytes without
   instantiating anything, and the manifest can't drift from the code it describes. The SDK needs
   a MessagePack encoder that runs in `const`.
2. **A Manifest request.** The host instantiates the plugin and asks for its manifest before
   Init. The SDK code is the simplest of the three, but the host runs plugin code before the user
   has approved anything.
3. **A file beside the module**, such as `plugin.toml`. Easy to read and edit by hand, but it can
   say something the module doesn't do unless a signed package ties the two together (#130).

## Decision

Option 1. The section holds one MessagePack value:

```
[abi_version, id: str, version: str, roles: [role, ...], permissions: [permission, ...]]
```

- `abi_version` is the [`ABI_VERSION`] the plugin was built for. The host refuses a plugin built
  for another version from its manifest alone, before reading the rest, whose layout may differ.
- `id` is 1 to 64 bytes of lowercase ASCII letters, digits, `.`, `-` and `_`, such as
  `achart.sma`. Two plugins with the same id are the same plugin.
- `version` is the plugin's version, which the SDK takes from the crate's `Cargo.toml`. The host
  only checks that it isn't empty until it compares versions (#130).
- `roles` lists at least one role, each once. A role is an integer: `0` is compute, `1` is
  sink ([ADR 0029](0029-bus-and-sinks.md)) and `2` is tool ([ADR 0048](0048-tool-plugins.md)).
  ABI version 11 gives `3` to series, `4` to panel and `5` to shell
  ([ADR 0065](0065-series-plugins.md), [ADR 0063](0063-panel-role-and-achart-ui.md),
  [ADR 0064](0064-shell-role.md)), which decode once their messages exist.
- `permissions` lists each kind at most once:

  | Permission | Encoding |
  |------------|----------|
  | `net: [hosts]` | `[0, [host: str, ...]]` |
  | `storage` | `[1]` |
  | `secrets: [names]` | `[2, [name: str, ...]]` |
  | `orders: paper \| live` | `[3, live: bool]` |
  | `read-graph` | `[4]` |
  | `notify` | `[5]` |
  | `clipboard` | `[6]` |
  | `files: pick` | `[7]` |
  | `bus: {publish: [topics], subscribe: [topics]}` | `[8, [topic: str, ...], [topic: str, ...]]` |
  | `user-hosts` | `[9]` |

A module with no `achart.manifest` section, or with two, isn't a plugin, and `read_manifest`
refuses it. `compute_plugin!` and `sink_plugin!` take the id and the permissions, and fill in
the rest.

## Consequences

The host can list a plugin's roles and permissions from the file, so an app can show an install
dialog or an "add indicator" menu without running plugin code. Enforcing the permissions is
#127, which will also say what a `net` hostname may be; for now it is any string. A secret's
name follows the id's rule ([ADR 0026](0026-secrets.md)). Loading a module doesn't read its manifest yet, so an app calls `read_manifest` before
it loads a plugin, as the test harness does.

Writing the manifest at compile time means a `const` MessagePack encoder in `achart-abi`, beside
the `rmp` one, and a test that the decoder reads back what it writes. The same `const` code
checks the manifest against the rules above, so a plugin that breaks them doesn't compile.

The manifest's layout is part of the ABI: changing it changes `ABI_VERSION`.

[`ABI_VERSION`]: https://github.com/TJKDev1/achartengine/blob/main/crates/achart-abi/src/message.rs
