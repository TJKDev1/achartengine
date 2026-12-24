# 0077: Settings fields carry aliases and keywords, as commands do

- Status: accepted, amended by [ADR 0064](0064-shell-role.md)'s amendment for #1050 (the alias `timeframe`
  marks the setting that picks a source's timeframe)
- Date: 2026-12-19
- Issue: #510
- Amends: [ADR 0062](0062-layered-settings-presets-and-sharing.md) (a field may carry search
  terms), [ADR 0075](0075-command-palette.md) (setting rows match them)

## Context

The palette finds a setting by its label or its name ([ADR 0075](0075-command-palette.md)). A user who types `period` looks
for what a moving average calls "Length", and finds nothing. ADR 0075 gave commands aliases and
keywords with caps and a ranking rule that stops a plugin from pushing other rows down, and
deferred the same for settings to this record. #337 asks for it from the app's side.

A schema can hold 256 fields (`MAX_FIELDS`), against a command list's 64, and several fields
across plugins share a label such as "Length" or "Colour". Whatever a field adds must not let a
plugin crowd out rows that match by their label.

## Options

1. **Field-level terms with the commands' caps and tiers.** Each field may list up to 4 aliases
   and 8 keywords of 1 to 32 bytes, read and ranked as a command's are. One rule for every row
   the palette ranks, and the ranking code already exists.
2. **Keywords only.** Settings get keywords and no aliases. `len` for "Length" would then rank
   below every fuzzy title match, and the app's own settings, which are trusted, couldn't name a
   setting by a second title.
3. **Group-level terms as well.** A group's keywords would apply to each of its fields. A group
   of 40 style fields with the keyword `colour` would put 40 rows at the keyword tier for one
   word, and a section is already found by opening the plugin's settings.
4. **A schema-wide budget of terms** on top of the per-field caps. Bounds the decode cost, but
   256 fields of 12 terms of 32 bytes is 96 KiB, the same order as the 64 KiB of labels a full
   schema may already hold, and a budget would be one more limit to explain.

## Decision

Option 1.

**Encoding.** A field is `[name, label, kind, importance, help, when, local]` as before, or
`[name, label, kind, importance, help, when, local, aliases: [str, ...], keywords: [str, ...]]`.
A field of 7 decodes with no aliases or keywords, and the SDK writes 7 when a field has neither,
so the section of a plugin that declares no terms doesn't change by a byte. A field of 9 with
both lists empty is refused, so each schema has one encoding. The ABI version stays
11: a field of 9 is new layout that an older host refuses with the plugin, as #539 did for
command metadata, and no plugin built for 11 stops loading.

**Caps.** At most 4 aliases and 8 keywords a field, each 1 to 32 bytes, the constants commands
use (`MAX_ALIASES`, `MAX_KEYWORDS`, `MAX_ALIAS_BYTES`, `MAX_KEYWORD_BYTES`). A schema over a cap is
refused when the host decodes it, with the plugin, as a command's metadata is; nothing is
truncated, so what the author declared is what the user searches. Duplicate terms are allowed,
as for commands. The SDK's `const` check
refuses the same schema at compile time. A command's parameters schema may carry terms too, and
its 4 KiB cap still counts them.

**Ranking.** A setting row is a candidate as a command is: its label is the title, its name the
id, and its aliases and keywords rank by ADR 0075's tiers. Keywords rank below every title and
alias tier. An alias that equals another entry's title or id ranks as a keyword, and a plugin's
alias that equals a symbol does too, while an app setting's alias that equals a symbol keeps its
tier, as an app command's does. Ties break as ADR 0075 says: frecency, the app before plugins,
then install order and row id. So a plugin's keyword hit never ranks above another row's label
hit.

In `<setting> <value>` (`period 21`), the words before the value may match the label, name or an
alias at the word-start tier or better, as before, or a keyword or demoted alias in full or as a
prefix, at the keyword tier. So `back 5` doesn't set a field whose keyword is `lookback`. The value
is checked against the field as before.

**Language.** Terms are in the language of the field's label. Labels aren't localised yet; when
a record localises them, it localises the terms with them. The palette lowercases terms as it
lowercases titles. A bare query matches a keyword in full, by prefix or as a substring, never
fuzzily. The alias `timeframe` on a source's setting also tells the host what the setting is
(ADR 0064), so a localised schema keeps that alias as declared.

## Consequences

- `period` finds "Length" once the plugin, or the app for its own settings, lists `period` as a
  keyword, and `period 21` sets it.
- `Field` gains `aliases` and `keywords`, and `StaticField` gains `with_aliases` and
  `with_keywords`. Code that builds a `Field` with a struct literal adds both.
- A settings page, such as achart-app's, gets the same tiers by passing a field's terms to
  `achart-palette`'s `match_candidate`.
- A group heading still finds nothing.
