# 0019: The host passes a locale as plain values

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
twelve short month names. These are the fields that axis labels and the crosshair need;
weekday names, era and non-Gregorian calendars wait until something shows them.

Numbers go through `Locale::number(value, &NumberFormat)`. A `NumberFormat` is a column's
precision and unit, taken with `NumberFormat::of(&meta)`, and a `Notation` of standard or compact
(`1.2M`). The app chooses compact notation per axis or tooltip, since `ColumnMeta` doesn't say
it. Times go through `Locale::time(time, &zone, TimeParts)`, so a label always shows local time
in the display zone.

Decimals round half away from zero, as spreadsheets and most trading terminals do: 0.125 at two
decimals is `0.13`, and -2.5 at none is `-3`. Rounding halves to even would show that price as
`0.12` where the broker shows `0.13`. The rounding works on the exact binary value of the `f64`, so only a
value exactly halfway is a tie: 0.115 is stored a hair above and rounds to `0.12`, and 1.005 a
hair below and rounds to `1.00`. Rust writes every digit of that value, the same on every
platform, and the view rounds those digits, so `libm` isn't needed.

The scales' `ticks` take the locale, and the numeric ones a `NumberFormat`, instead of
formatting afterwards: a tick's label depends on its step, which only the scale knows.
`Crosshair::labels` writes the crosshair's values with each column's metadata.

In compact notation, a linear axis's ticks share one suffix and one number of decimals, chosen
from the largest tick and the step. The suffix is the largest that leaves the step at most one
decimal, so an axis from 999,000 to 1,001,000 in steps of 500 reads `999.0K` to `1,001.0K`
instead of changing to `1.0005M` partway. An axis whose step needs more decimals, such as 1,000
to 1,001 in steps of 0.2, is written in full. A log axis spans powers of ten, which no single
suffix fits, so each of its ticks picks its own, as tooltips and the crosshair do for each value.

## Consequences

- `LinearScale::ticks` and `LogScale::ticks` gain a `&Locale` and a `&NumberFormat`, and
  `TimeScale::ticks` and `SessionScale::ticks` a `&Locale`. Month ticks read `Mar 2026` in a
  locale that writes the day or the month first, and the year and month number, `2026-03`, in
  one that writes the year first.
- The app must fill a `Locale` from the OS. It builds the struct with `..Locale::default()`, so
  a field the OS gives no value for keeps its US English value.
- Some locales can't be written yet: a 12-hour clock with its AM or PM text before the time, as
  in Korean `오후 2:30` and Chinese `下午2:30`, so a host there falls back to a 24-hour clock; a
  month with a year or month suffix, as in Japanese `2026年3月`; plural forms; right-to-left
  digits; and digits other than ASCII 0 to 9. If a locale needs them, the struct grows fields,
  or this decision is revisited.
- Adding a field to `Locale` breaks code that builds one without `..Locale::default()`.
