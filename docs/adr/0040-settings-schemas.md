# 0040: A plugin's settings schema is a custom section of its module

- Status: accepted, amended by [ADR 0062](0062-layered-settings-presets-and-sharing.md) (settings versions and steps, presets, form information, colours that name tokens, and a new section layout) and by [ADR 0073](0073-settings-types-in-core.md) (the static schema types live in `achart-core`)
- Date: 2026-12-09
- Issue: #96

## Context

A node's settings are a MessagePack map of bools, integers, `f64`s and strs (DESIGN §6.2,
[ADR 0008](0008-settings-replace-the-node.md)). The host passes them to the plugin's Init
without knowing what they mean, so it can't check them before it starts the plugin, show them
in a form, or reset them to defaults. DESIGN §9 asks for settings forms generated from a
plugin's schema.

A schema has to describe numbers with ranges and steps, choices, colours, line styles, bools,
text and a column picked from the input, grouped into sections, each with a default. The
`achart-ui` widget library of DESIGN §4.3 doesn't exist yet, so whatever describes a form can't
be widgets. The workspace file of #196 writes settings as a JSON object of typed values, one
per entry of the map, so a schema that adds value types would need a change there too.

## Options

1. **A custom section of the module**, `achart.settings`, which the SDK writes at compile time
   the way it writes the manifest ([ADR 0012](0012-plugin-manifest.md)). The host reads it
   without running plugin code, and it can't drift from the build it came with. A plugin
   declares it in `const`, so its options can't depend on anything known only at run time.
2. **A request the SDK answers.** A plugin builds its schema with ordinary Rust, but the host
   has to start the plugin to ask, for every menu or form that shows it, before Init. ADR 0012
   turned this down for the manifest because it runs plugin code before the user has approved
   the plugin, and it needs a new request and a new `ABI_VERSION`.
3. **A field of the manifest.** One section to read, but the manifest's layout is part of the
   ABI, so every plugin, with settings or without, would need rebuilding, and the manifest
   would carry labels and defaults the install dialog never reads.
4. **A derive macro** over a settings struct. Convenient to write, but it needs a proc-macro
   crate and `syn`, a dependency the `const` builders below make unnecessary.

## Decision

Option 1. The section holds one MessagePack value, the array of groups:

| Value | Encoding |
|-------|----------|
| Schema | `[group, ...]` |
| Group | `[label: str, fields: [field, ...]]` |
| Field | `[name: str, label: str, kind]` |
| Integer | `[0, default: int, min: int, max: int, step: int]` |
| `f64` | `[1, default: f64, min: f64, max: f64, step: f64]` |
| Bool | `[2, default: bool]` |
| Text | `[3, default: str]` |
| Choice | `[4, default: str, options: [[value: str, label: str], ...]]` |
| Colour | `[5, default: str]` |
| Line style | `[6, default: str]` |
| Column | `[7, default: str, types: [type, ...]]` |

Every value is one of the four types settings already hold. A choice, a colour (`#rrggbb` or
`#rrggbbaa`), a line style (`solid`, `dashed` or `dotted`) and a column are strs, so the JSON of
#196 holds any setting a schema describes, and a saved workspace stays readable, as in
`"line": "dashed"`.

A schema follows rules that both the decoder and the SDK's `const` check apply, so a plugin
that breaks them doesn't compile: each group has a label and a field; each field has a label
and a name that follows the id rule of ADR 0012 and no other field uses; a number's default is
between its min and max, none of them NaN, and its step is above 0 (at least 1 for an integer);
a choice's options have labels and distinct values, one of which is the default; a colour's
default is a colour; a column's default isn't empty. An `f64`'s min or max may be infinite to
leave that side open.

A step is how far a form's arrows move the value. The host doesn't require a value on the
step's grid, since an `f64` typed in rarely lands on one exactly. Nor does it check that a
column exists: settings are checked before the node is wired, and the input port the node
declares asks for the column, so the graph refuses an output without it (DESIGN §6.2).

`achart-abi` holds the types: `SettingsSchema` as the host reads it, with `check`, `defaults`
and `fill_defaults`, and `StaticSettingsSchema` as a plugin declares it, with a `const`
builder for each kind (`StaticField::int`, `StaticField::column` and so on) and `to_schema`. The
SDK re-exports the static types as `achart_sdk::settings_schema` and takes the schema in
`compute_plugin!` and `sink_plugin!` as `settings = SETTINGS`. An app's native nodes can
declare theirs the same way and use `to_schema`.

`achart-host` reads the section with `read_settings_schema`, which reads the manifest too and
refuses a plugin built for another ABI version, since the schema's layout belongs to it. An
app's factory calls `check_settings` with the schema and a node's settings before it starts the
plugin. The check is strict: a missing setting and one the schema doesn't have are both errors,
and the error names every setting that doesn't fit. An app that opens settings saved by an
older version of a plugin calls `fill_defaults` first if it wants to accept them.

The host also describes the form: `SettingsForm` has a section for each group and an entry for
each field, with the field (whose kind says which widget to draw), the value to show (the
default where the setting is missing), what is wrong with it, and for a column field the
input's columns of the types it takes. A UI draws it with its own widgets, writes a changed
value into the settings and builds the form again, and "reset to defaults" builds it from
`defaults()`. When `achart-ui` exists it turns this description into widgets.

`ABI_VERSION` stays 9. The section is new and optional: a host that doesn't know it ignores it,
and a plugin without it has no schema, so the host builds the node as before. From now on the
section's layout is part of the ABI, and changing it, such as adding a kind, changes
`ABI_VERSION`.

## Consequences

- The first-party plugins declare schemas: the SMA and the EMA take a source column of `f64`s
  (default `close`) and a period from 1 to `u32::MAX` (default 20), and the alert sink its text
  and webhook URL. The test harness checks settings against a plugin's schema before Init, as an
  app's factory does.
- The alert sink took settings without a webhook. Its schema lists the webhook, with an empty
  default, so the host now refuses settings that leave it out.
- A schema can't depend on run time: options that come from data, such as a list of symbols,
  need a request (option 2) or a service, later. The column field is the one case covered now,
  since the form gets the input's columns from the app.
- Ranges are closed, so a plugin that takes values below a bound, such as a volatility below
  1, declares a slightly narrower range, and the host refuses the values between.
- The schema has eight kinds. A dropdown of numbers is a choice of strs, and a date or a
  multi-select would need a new kind and a new `ABI_VERSION`.
