# 0018: The host passes a locale as plain values

- Status: accepted
- Date: 2026-12-01
- Issue: #126

## Context

Axis labels and tooltips show numbers and times. A German user expects `1.234,5` and
`15.03.2026 14:30` where a US user expects `1,234.5` and `3/15/2026 2:30 PM`. Each column's
metadata already says how precisely to show its values and in what unit (ADR 0016), and the
display zone already reaches the view as `ZoneOffsets` (DESIGN §5).

`achart-view` is `no_std` + `alloc` (ADR 0013) and must give the same output on every machine
(DESIGN §7), so it can't ask the OS for the user's locale. Full locale data (CLDR) is several
megabytes, and the ICU4X crates that read it would be the view's largest dependency by far.

## Options

1. **ICU4X in the view.** Every locale is right, plural rules and all, but the crate and its
   data would dwarf the rest of the view, and the data version would change labels.
2. **A table of locales in the engine**, looked up by a tag such as `de-DE`. No new dependency,
   but the engine would own locale data and its mistakes, and a user who changed one setting in
   the OS wouldn't see it.
3. **A `Locale` struct of plain values the host fills in.** The app reads the separators, date
   order, clock and month names from the OS, which knows the user's own settings. The engine
   only applies them, and `Locale::default()` is US English, so a chart works without a host.

## Decision

Option 3. `achart-view`'s `format` module defines `Locale`, with public fields: the decimal and
group separators, a `Grouping` (none, thousands, or Indian), the minus and percent signs, four
compact suffixes, the text for a missing value, a `DateOrder`, the date and time separators,
whether days and months are padded, a 12- or 24-hour `Clock` with its AM and PM text, and
twelve short month names. These are the fields the labels below need; weekday names, era and
non-Gregorian calendars wait until something shows them.

Numbers go through `Locale::number(value, &NumberFormat)`. A `NumberFormat` is a column's
precision and unit, taken with `NumberFormat::of(&meta)`, and a `Notation` of standard or compact
(`1.2M`). The app chooses compact notation per axis or tooltip, since `ColumnMeta` doesn't say
it. Rounding uses Rust's own float formatting, which is exact and the same on every platform,
and `libm` isn't needed. Times go through `Locale::time(time, &zone, TimeParts)`, so a label
always shows local time in the display zone.

The scales' `ticks` take the locale, and the numeric ones a `NumberFormat`, instead of
formatting afterwards: a tick's label depends on its step, which only the scale knows.
`Crosshair::labels` writes the crosshair's values with each column's metadata.

## Consequences

- `LinearScale::ticks` and `LogScale::ticks` gain a `&Locale` and a `&NumberFormat`, and
  `TimeScale::ticks` and `SessionScale::ticks` a `&Locale`. Month ticks read `Mar 2026` instead
  of `2026-03`.
- The app must fill a `Locale` from the OS. Where the OS gives no value for a field, the
  default's value is a reasonable guess.
- Plural forms, right-to-left digits and digits other than ASCII 0 to 9 aren't covered. If a
  locale needs them, the struct grows fields, or this decision is revisited.
- Adding a field to `Locale` breaks code that builds one without `..Locale::default()`.
