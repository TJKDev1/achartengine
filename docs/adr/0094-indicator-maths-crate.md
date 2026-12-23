# 0094: Indicator maths in a crate of kernels that ChartScript shares

- Status: accepted
- Date: 2026-12-22
- Issue: #454

## Context

ChartScript's built-in indicators and the app's `ind.*` plugins compute the same things, and
traders compare them. `rsi` in a script and `ind.rsi` should agree bit for bit. Two
implementations drift apart: a fix lands in one of them, or each treats a gap in its own way.
ChartScript decided in its
[ADR 0012](https://github.com/TJKDev1/chartscript/blob/main/docs/adr/0012-indicator-maths-in-the-engine.md)
to call an engine crate for this, and lists what it needs.

Today `achart-indicators` has an SMA and an EMA, written inside `achart-core` nodes. A script can't
call a node: it runs once per bar and again on every tick of the open bar, and it feeds its
built-ins values it computed itself, as in `sma(rsi(close, 14), 5)`, which never exist as a
dataset.

ChartScript's
[BUILTINS.md](https://github.com/TJKDev1/chartscript/blob/main/docs/BUILTINS.md) §6 to §10
specifies the values. It leaves some edge cases open, such as what the bar after a gap compares
itself with, and those need one answer that both sides share.

## Options

Where the maths lives:

1. **In `achart-indicators`**, beside the nodes. ChartScript's VM would then depend on
   `achart-core` for a graph it doesn't use.
2. **In a crate of its own in `plugins/`**, which depends on no other `achart-*` crate.

What shape it has:

1. **Functions over a whole series.** They suit a node, but a script would call them over its
   whole history on every bar.
2. **A value fed one bar at a time.** A script calls it once per bar, and a node loops over its
   rows.

How a tick of the open bar is computed:

1. **`push` with an undo.** Each kernel would store what its last push overwrote, and a caller
   would have to undo before every new tick.
2. **`peek` beside `push`.** `peek` gives the output without changing the kernel.

## Decision

`achart-indicator-maths`, a crate of its own in `plugins/indicator-maths`, holds **kernels** fed one
bar at a time. `peek` computes a tick of the open bar without changing the kernel, so nothing needs
an undo. The crate starts with `Sma` and `Ema`. The nodes move onto them in the next change, and the
other kernels named below follow, all under #454.

### Layering

The crate is `no_std` + `alloc` (ADR 0002) and published like the other market crates
([ADR 0030](0030-market-crates-in-plugins.md)). It depends on no workspace crate and, outside the
workspace, only on `libm`. `achart-indicators` depends on it, and through that the `sma` and `ema`
plugins and the lite web build. The app's `ind.*` plugins and ChartScript's VM depend on it from
their own repos. Engine crates in `crates/` don't, as for every crate in `plugins/`.

### The interface

```rust
pub trait Indicator: Clone + fmt::Debug {
    type Input;
    type Output;
    fn peek(&self, input: Self::Input) -> Self::Output;
    fn push(&mut self, input: Self::Input) -> Self::Output;
}
```

`push(x)` returns what `peek(x)` would have. A caller that has to go back to an earlier bar keeps
a clone from there or starts a new kernel; how often to keep one is the caller's choice.

A kernel is named after its ChartScript built-in: `Sma`, `Bbands`, `PivotHigh`. A kernel with one
series takes an `Option<f64>`, and one that reads the bar takes `Bar { open, high, low, close,
volume }`, each an `Option<f64>`. Other inputs and record outputs are structs with public fields,
named after the kernel: `VwapInput`, `MacdOutput { macd, signal, hist }`. `Bbands`, `Keltner` and
`Donchian` share `BandsOutput { upper, mid, lower }`. A supertrend's side is
`Side { Flat, Long, Short }`. `VwapInput` has a flag for a bar that starts a new anchor period,
because the periods come from a market's calendar, which the crate doesn't know.

`new` takes lengths as `u32` and returns `Result<Self, LengthError>`. Lengths run from 1 to
`MAX_LENGTH`, 10,000. `Hma` starts at 2, since it averages over half its length, and `Linreg`'s
offset starts at 0. `LengthError { min, max, got }` carries the range. Multipliers are plain `f64`s:
one that makes a result infinite or NaN gives a missing value. `Ichimoku` takes no `shift`, since
that only moves where a chart draws the lines.

True range is a function, `true_range(high, low, previous_close)`, because it keeps nothing.

### Missing values

`None` is a missing value. A NaN or infinite input counts as missing. This differs from
[ADR 0015](0015-missing-values.md), which keeps a gap and a computed NaN apart in a dataset. A
kernel can't use the difference: one NaN in a running average would make every later value NaN. A
result that isn't finite is `None`, field by field in a record, and so is one that divides by a sum
or a range too large for an `f64`. A running average that would overflow keeps the value it had, and
the kernel's other state moves on as usual.

A bar counts as missing for a kernel only if a field that kernel reads is missing, so `Atr` works
on a market without volume.

BUILTINS.md §2 sorts the built-ins into kinds:

- A **window** kernel gives `None` until its window is full and while it holds a missing value.
  `Change`, `Roc` and `Mfi` compare bars, so their windows hold one value more than their length,
  and a gap anywhere inside gives `None`, although `Change` and `Roc` only use the two ends.
- A **running** kernel starts at its first value. On a bar with a missing input it gives `None` and
  keeps its state. `Rma` counts only the values it gets towards its first average.
- The **events** give `false` where a value they compare is missing, and a supertrend's side is
  `Flat`.

After a gap, a running kernel that compares a bar with the one before (`Rsi`, `Adx`, `Supertrend`,
`HeikinAshi`) compares it with the last bar that had values. That is how we read BUILTINS.md's
"carries on".

True range is the exception. BUILTINS.md defines `tr()` with `close[1]`, the close of the bar just
before, and gives `high - low` on the first bar. A function that keeps nothing can't tell the first
bar from the bar after a gap, so it gives `high - low` there too, and so does `Atr`, which is the
average of `tr()`. `Adx` divides movement since the last bar by its average true range, so it
measures both from the last bar that had values. Otherwise a jump over a gap would count as
movement but not as range.

`Adx`'s `plus` and `minus` can still pass 100 on the first bars. BUILTINS.md divides by
`atr(length)`, which starts on the first bar, one before the first movement. A quiet first bar
followed by a jump makes the average range smaller than the average movement for a while.

`Supertrend` contains an `Atr`, which gives what the same `atr()` in a script would. On a bar that
has a high and a low but no close, that average takes the bar's range, while the bands and the side
stay as they were.

`Vwap` drops its totals on every bar that starts a period, even one whose price or volume is
missing or 0.

### Flat prices

`Rsi` is 100 when the average loss is 0, checked before the average gain, so a market that hasn't
moved gives 100. `Cci` is missing while every value in its window is equal, and `Stdev` is 0 there.
Rounding alone would break that, since the rounded mean of equal values can differ from them, so
both measure from a mean kept between the window's smallest and largest value.

### Bits

A result is the same on every machine. Kernels use `+`, `-`, `*`, `/`, comparisons and
`libm::sqrt`, all of which IEEE 754 rounds one way, and no fused multiply-add. `f64::max` and
`f64::min` may return either zero when they compare 0 with -0, so the crate has its own.

A window checks each value once, as it comes in, and keeps plain numbers. A kernel then reads a window
with no missing value as slices, which costs a plugin a few instructions a value.

Window kernels work each window out afresh, from the oldest value to the newest. A running sum
costs one addition and one subtraction per bar, but its rounding errors depend on where the data
started, so a revise, a replay and a script would give different last bits.

Each kernel's docs state how many values its windows hold and how many reads one call makes, where
reading a value twice counts as two. A read costs a fixed handful of operations. ChartScript prices
a call at 1 plus its lengths. No kernel makes more reads than twice that price: `Donchian` reads a
high and a low for each bar, and `Cci` reads its window once for the mean and once for the distances
from it. So the test that ChartScript's
[ADR 0014](https://github.com/TJKDev1/chartscript/blob/main/docs/adr/0014-the-vm.md) plans, which
checks a kernel's stated work against its price, has to allow two reads for each unit. `new`
reserves the windows in full, so no `push` allocates.

### Versions

BUILTINS.md is the specification of the values, and this crate's docs say which section each
kernel follows. A test pins a hash of each kernel's output bits over fixed bars. Another compares
each kernel with reference values worked out in exact fractions by a script that shares no code
with it, and a third with a computation from the whole history on every bar.

A change to any output bit is a breaking change of the crate, even a fix: its commit has a `!`, a
`breaking` changelog entry, and the number of the ChartScript issue that agreed to it. An app that
wants the two sides to agree builds both against one version. Plugins' settings versions
([ADR 0062](0062-layered-settings-presets-and-sharing.md)) don't change with a formula, because the
saved settings still mean the same. A new kernel is an addition, and so is a faster one with the
same bits.

### The nodes

`achart-indicators`' `Sma` and `Ema` nodes run the kernels. For finite inputs and periods up to
10,000 their output keeps its bits. Three things change:

- A NaN or an infinity in the column counts as missing. Before, an SMA wrote NaN or an infinity for
  the windows that held it, and an EMA from that row on. The EMA now carries on after it.
- A sum or a result too large for an `f64` gives a missing row instead of an infinity.
- `period` runs from 1 to 10,000 instead of `u32::MAX`. The settings go to version 2, whose step
  clamps a longer saved period to 10,000 with a linear map. ADR 0062 reports the values a migration
  drops, and a clamped value isn't one, so the host reports the new version but not the shorter
  period. A web page passes settings without a version, so the lite build refuses a longer period.

The SMA node keeps its kernel as of the last closed bar, so a tick costs one sum. After a change to
an older row it starts a new kernel `period - 1` rows earlier. The EMA node starts a new kernel on
each update and pushes the last average before the changed row into it. Both give the same bits as a
run from the first row, so the nodes keep no kernels for old rows.

## Consequences

- The app's `ind.*` plugins and ChartScript's built-ins need no maths of their own.
- A change to a formula takes a ChartScript issue and a release here before either side has it.
- A tick over a window of 10,000 values costs 10,000 additions. A caller that has to bound this
  charges for it, as ChartScript does.
- The reference values follow BUILTINS.md's definitions. Values exported from TradingView
  (TJKDev1/chartscript#27) can join them in the same file.
- Datasets keep telling a gap from a NaN, but the indicators' outputs no longer do.
