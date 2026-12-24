# 0012: A plugin's manifest is a custom section of its module

- Status: accepted, amended by [ADR 0104](0104-where-a-plugins-keys-go.md) (the `secrets` permission gives each key's kind and servers)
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
[abi_version, id: str, version: str, roles: [role, ...], permissions: [permission, ...],
 name: str, icon: str, author: str, summary: str]
```

The last four fields are optional. A manifest ends with the last one it has, and holds nil for
each before it that it lacks, so it has 5 to 9 fields and never ends in nil. A field the manifest
gains later goes at the end under the same rule, and every manifest written before stays as it is.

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
- `name` (6th field, #444) is a short display name for people, such as `"Kraken"`. It is
  1 to 64 UTF-8 bytes in one line, with no leading or trailing whitespace. When a plugin leaves
  `name` out, `Manifest::display_name` falls back to `id`.

  A name can't hold a character that can't be seen, or it could look empty or like another
  plugin's (#921). Refused are:

  - controls, and the line and paragraph separators;
  - Unicode's `Default_Ignorable_Code_Point`, the property for what a font draws as nothing: soft
    hyphen, zero-width space, bidirectional controls, the Hangul fillers, tags, and code points
    kept free for more of them;
  - the interlinear annotation marks (`U+FFF9..=U+FFFB`), the empty Braille pattern (`U+2800`) and
    the musical null notehead (`U+1D159`), which are blank and lack that property.

  Joiners (`U+200C..=U+200D`) and variation selectors (`U+180B..=U+180D`, `U+180F`,
  `U+FE00..=U+FE0F`, `U+E0100..=U+E01EF`) have the property too. Emoji and several scripts need
  them, so they may follow a visible character, and may not stand alone, lead the name or follow
  whitespace. `core` can't answer for the property, and a crate that can would be a new dependency
  of every plugin, so `valid_name` holds its ranges by hand. A new version of Unicode seldom
  changes them, because the free code points are in it already.
- `icon` (7th field, #738) names the `achart-ui` `Icon` that stands for the plugin, such
  as `trend-line`, which a toolbar shows for a drawing tool. It follows the rule of `id`, so it
  can't be a path: a plugin picks from the set, whose drawings follow the theme, and ships no
  image for the host to decode.

  A name the host's set doesn't have isn't an error. `achart-ui` gains icons between versions of
  the ABI, so a plugin built with a newer set must still load in an older host. The manifest
  decodes, the host passes the name on as it is, and whoever draws it looks it up with
  `Icon::from_name` and shows the plugin's display name when that finds nothing. The SDK can't
  catch a misspelt name, because it doesn't depend on `achart-ui`.

- `author` (8th field, #921) says who made the plugin, such as `"Kite Labs"`, in 1 to 64 bytes.
- `summary` (9th field, #921) says what the plugin does in one line, such as `"Footprint and delta
  per bar"`, in 1 to 120 bytes. A sentence of that length in Latin letters is about 680 pixels wide
  at the plugin manager's text size, and its card has some 425 for a line, so it takes two lines.
  One in capitals may take three.

  Both allow the characters that `name` does. Both are the plugin's own claims, which nothing
  checks, so whatever shows them says that the plugin says so, apart from anything in the app's
  own voice. A claim may hold a quotation mark, so quotes around it don't set it apart:
  a plugin could close them and go on as the app. For a plugin that comes with the app, the plugin
  manager says "Built in" and shows neither claim, because there the app itself vouches for the
  plugin.

A module with no `achart.manifest` section, or with two, isn't a plugin, and `read_manifest`
refuses it. The SDK's plugin macros (`compute_plugin!`, `sink_plugin!`, `tool_plugin!`,
`series_plugin!`, `panel_plugin!` and `shell_plugin!`) take the id, an optional `name`, `author`
and `summary` and any permissions, and fill in the rest. Only `tool_plugin!` takes an `icon`,
since nothing shows another role's yet.

## Consequences

The host can list a plugin's roles and permissions from the file, so an app can show an install
dialog or an "add indicator" menu without running plugin code. Enforcing the permissions is
#127, which will also say what a `net` hostname may be; for now it is any string. A secret's
name follows the id's rule ([ADR 0026](0026-secrets.md)). Loading a module doesn't read its manifest yet, so an app calls `read_manifest` before
it loads a plugin, as the test harness does.

Writing the manifest at compile time means a `const` MessagePack encoder in `achart-abi`, beside
the `rmp` one, and a test that the decoder reads back what it writes. The same `const` code
checks the manifest against the rules above, so a plugin that breaks them doesn't compile.

The manifest's layout is part of the ABI: changing it changes `ABI_VERSION` once the ABI is
published. While pre-1.0 layout changes gather under ABI version 11 (DESIGN §6.5), the optional
fields are additive and a manifest without them keeps its 5-field encoding. A
host built before a field existed refuses a manifest that has it, as it does any other layout
change under version 11.

[`ABI_VERSION`]: https://github.com/TJKDev1/achartengine/blob/main/crates/achart-abi/src/message.rs
