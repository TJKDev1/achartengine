"""Writes values.csv: made-up bars, and what each kernel must give for them.

Run it with `python3 plugins/indicator-maths/reference/reference.py`. It works the values out from
the definitions in ChartScript's BUILTINS.md, over whole series and in exact fractions, and shares
no code with the kernels. `None` is a missing value, written as an empty cell.
"""

import csv
import random
from fractions import Fraction
from pathlib import Path

BAR_COUNT = 60
# Bars with every field missing: one before the first windows are full, and a gap of two later.
MISSING_BARS = {3, 30, 31}
# A bar that has prices but no volume.
MISSING_VOLUME = 45


def make_bars():
    """Bars with prices in hundredths, as rows of open, high, low, close and volume."""
    rng = random.Random(454)
    price = 10_000
    bars = []
    for index in range(BAR_COUNT):
        open_ = price + rng.randint(-40, 40)
        close = open_ + rng.randint(-150, 150)
        high = max(open_, close) + rng.randint(0, 80)
        low = min(open_, close) - rng.randint(0, 80)
        volume = None if index == MISSING_VOLUME else Fraction(rng.randint(1, 900))
        price = close
        bar = [Fraction(field, 100) for field in (open_, high, low, close)] + [volume]
        bars.append([None] * 5 if index in MISSING_BARS else bar)
    return bars


def window(series, index, length):
    """The last `length` values at `index`, or None if there are fewer or one is missing."""
    values = series[max(0, index + 1 - length) : index + 1]
    return None if len(values) < length or None in values else values


def over_windows(series, length, function):
    """`function` of each full window of `length` values."""
    windows = [window(series, index, length) for index in range(len(series))]
    return [None if values is None else function(values) for values in windows]


def mean(values):
    return sum(values) / Fraction(len(values))


def sma(series, length):
    return over_windows(series, length, mean)


def ema(series, length):
    alpha = Fraction(2, length + 1)
    known = [value for value in series if value is not None]
    averages = []
    for value in known:
        previous = averages[-1] if averages else value
        averages.append(alpha * value + (1 - alpha) * previous)
    return spread(averages, series)


def spread(values, series):
    """Puts `values` back at the bars where `series` has a value, with None at the others."""
    values = iter(values)
    return [None if value is None else next(values) for value in series]


def reference_columns(bars):
    """Each column of values.csv after the bars, by name."""
    _, _, _, close, _ = map(list, zip(*bars))
    return {
        "sma_5": sma(close, 5),
        "ema_5": ema(close, 5),
    }


def cell(value):
    return "" if value is None else repr(float(value))


def main():
    bars = make_bars()
    columns = reference_columns(bars)
    with open(Path(__file__).with_name("values.csv"), "w", newline="") as file:
        writer = csv.writer(file, lineterminator="\n")
        writer.writerow(["open", "high", "low", "close", "volume", *columns])
        for bar, values in zip(bars, zip(*columns.values())):
            writer.writerow([cell(value) for value in (*bar, *values)])


if __name__ == "__main__":
    main()
