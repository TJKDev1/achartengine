# 0076: Computed values show seven significant digits, and readouts match their axis

- Status: accepted
- Date: 2026-12-19
- Issue: #597
- Amends: [ADR 0016](0016-column-metadata.md) (`ColumnMeta::derived` keeps a step's decimals)

## Context

`Precision::Auto` showed as many decimals as a value needs, up to nine. A computed `f64`, such
as an average, almost never ends early, so a column without a declared precision showed nine
decimals: the app's legend and corner readout showed `119.591203469` (achart-app#70). Indicator
outputs did the same, since `ColumnMeta::derived` turned a price's tick size into `Auto`.

The legend, the readout and the value axis also chose their decimals apart. The axis takes the
decimals its tick step needs, so an axis around one value in hundredths read `1.00` while the
legend beside it read `1`.

## Options

1. **Cap `Auto` at a number of significant digits.** Short readouts for any computed value,
   with no hint from anywhere else. A value with more digits loses the last ones.
2. **Pass each value the axis's decimals.** The readout matches the axis, but needs a chart to
   know the axis, and a value with no axis still prints nine decimals.
3. **Keep a step's decimals in `derived`.** An average of prices shows like the prices, but
   only for columns whose source declared a step.

## Decision

Three rules, each for a case the others miss.

- **`derived` keeps a step's decimals.** A `Step` becomes `Decimals(n)`, with n the step's
  decimals from `Precision::fixed_decimals` (0.25 has two). An average falls between ticks, but
  a reader wants it in the prices' terms, and one more decimal would make the legend line of a
  price and its average differ in width.
- **`Auto` shows at most 7 significant digits**, and still at most 9 decimals, with trailing
  zeros trimmed. The whole part always shows in full. Seven digits write a quoted price in
  full (43,251.37, 1.08625, 5,123.25) and cut a computed value where its noise starts to
  show: 119.591203469 is `119.5912`, and 0.000123456789 is `0.000123457`, cut by the nine
  decimals. Six would cut the cents of a five-digit price such as 43,251.37. At eight, 119.591203469
  would read `119.59120`.
- **A readout shows at least its axis's decimals.** `NumberFormat::min_decimals` raises the
  decimals of every precision, and `YScale::tick_decimals` gives the decimals of an axis's
  tick labels. The chart passes the axis's count to each legend value and to the corner
  readout, from the axis the series sits on. The axis keeps choosing from its tick step, since
  fewer decimals would give two ticks one label. A hidden axis, a log axis across powers of ten
  and compact labels give 0, and the value keeps its own decimals.

## Consequences

A value in the legend can show more decimals than its precision asks for when the user zooms
in. `Crosshair::labels`, which has no axis,
formats with the column's precision alone. Error messages that quote a value as given, such as a
setting out of range, use `Locale::plain_number`, which keeps nine decimals: the cap would turn
`1770000000000.5` into `1770000000001`. A changed `derived` changes indicator outputs'
metadata, so a recording of an SMA over a stepped column, made before this change, hashes that
output differently on replay.
