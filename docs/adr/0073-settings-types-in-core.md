# 0073: Settings and declared settings schemas live in achart-core, their encoding in achart-abi

- Status: accepted
- Date: 2026-12-13
- Issue: #286
- Amends: [ADR 0040](0040-settings-schemas.md) (where the static schema types live) and
  [ADR 0065](0065-series-plugins.md) (what a native series' `bind` and `draw` take)

## Context

[ADR 0065](0065-series-plugins.md) gives `achart-series` a `Series` trait whose `bind` and `draw`
take a series' settings, and #286 asks each native series to declare a settings schema, so the
app can make a settings form for every first-party series as it does for a plugin. The same ADR
lets `achart-abi`, `achart-host` and `achart-sdk` depend on `achart-series`, so the series
role's messages carry the series crate's own types, as the tool role's carry `achart-tools`'
(ADR 0048).

`Settings`, the value a node's settings decode to, and `StaticSettingsSchema`, the schema a
plugin declares in `const`, both live in `achart-abi` (ADR 0008, ADR 0040). `achart-series`
can't name them: it sits under `achart-abi`, and depending on it would make a cycle once #288
lands.

## Options

1. **Move the plain types down into `achart-core`, keep their encoding in `achart-abi`.**
   `Settings`, `Setting` and `SettingError` are a map of four kinds of value, and the declaration
   types are `const` data over `ColumnType`, which core already has. Neither needs `rmp`.
2. **Let `achart-series` depend on `achart-abi`**, and give the series role wire types of its own
   in `achart-abi`, converted on each side. This is the second copy of every type that ADR 0048
   rejected.
3. **Give native series typed settings**, such as a `LineSettings` struct, and declare schemas
   only in plugin crates, as the SMA does. The line, area, baseline and histogram and three of
   the market series have no plugin crate, so six series would have no schema and no form.
4. **A small `achart-settings` crate** under both `achart-series` and `achart-abi`, holding the
   same types. It is another crate to layer, version and publish, and the declarations need
   `ColumnType`, which `achart-core` already holds, so it would depend on core anyway.

## Decision

Option 1.

`achart_core::settings` holds `Settings`, `Setting` and `SettingError`, and the schema a plugin or
a native series declares: `StaticSettingsSchema`, `StaticGroup`, `StaticField`,
`StaticFieldKind`, `StaticChoice` and `LineStyle`, with the `const` builders. Core re-exports the
first three at its root.

`achart-abi` keeps every encoding and every rule a decoder applies:

- `SettingsCodec`, a trait `Settings` implements, encodes and decodes settings as before, so
  `settings.encode()` and `Settings::decode(bytes)` read the same with the trait in scope.
- `check_static`, `static_len` and `encode_static` check and encode a declared schema in
  `const`, and the `ToSchema` trait gives `to_schema`. They were methods of
  `StaticSettingsSchema`, but an inherent method can only live in the crate that owns the type,
  now `achart-core`, and core must not hold the ABI's limits (`MAX_FIELDS`, `valid_id`) or its
  layout. A `const fn` can't be a trait method either, so the three are functions.
- `SettingsSchema`, the schema as the host reads it, stays in `achart-abi`, with `check`,
  `defaults` and the rest.

`achart-abi` re-exports the moved types where they were (`achart_abi::Settings`,
`achart_abi::settings_schema::StaticField` and so on), and the SDK re-exports them as before
along with `SettingsCodec` and `ToSchema`, so plugin code compiles unchanged unless it encodes
settings or calls the moved methods. `achart-host` re-exports `SettingsCodec` beside its
`settings_schema`.

A native series' `bind` and `draw` take `&Settings` and never see bytes, so `achart-series` gets
no `rmp`. Each series declares its schema as a `StaticSettingsSchema`, and its tests check it with
`achart-abi`'s `check_static`, which a dev-dependency may reach up for.

## Consequences

- No crate gains a dependency: `achart-series` and `achart-market-series` already depend on
  `achart-core`.
- Breaking for code against `main`: `encode` and `decode` on `Settings` need `SettingsCodec` in
  scope, and `check`, `encoded_len`, `encode` and `to_schema` on `StaticSettingsSchema` become
  `check_static`, `static_len`, `encode_static` and `ToSchema::to_schema`.
- #288's `series_plugin!` decodes the settings with `SettingsCodec` and calls the series with
  them, as `compute_plugin!` does for a node.
- The rules a declared schema must follow stay in one place, `achart-abi`, next to the decoder
  that applies them to a plugin's section.
