"""Writes values.csv: made-up bars, and what each kernel must give for them.

Run it with `python3 plugins/indicator-maths/reference/reference.py`. It works the values out from
the definitions in ChartScript's BUILTINS.md, over whole series and in exact fractions, and shares
no code with the kernels. `None` is a missing value, written as an empty cell.
"""

import csv
import math
import random
from decimal import Decimal, getcontext
from fractions import Fraction
from pathlib import Path

# Digits kept by the square roots, which have no exact fraction.
getcontext().prec = 50

BAR_COUNT = 60
# Bars with every field missing: one before the first windows are full, and a gap of two later.
MISSING_BARS = {3, 30, 31}
# A bar that has prices but no volume.
MISSING_VOLUME = 45
# The first bars of VWAP's anchor periods. One is inside the gap.
PERIOD_STARTS = {0, 17, 31, 50}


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


def rma(series, length):
    known = [value for value in series if value is not None]
    averages = [None] * (length - 1)
    for index in range(length - 1, len(known)):
        if index == length - 1:
            averages.append(mean(known[:length]))
        else:
            averages.append((known[index] + (length - 1) * averages[-1]) / length)
    return spread(averages, series)


def wma(series, length):
    def weighted_mean(values):
        weights = range(1, length + 1)
        return sum(w * v for w, v in zip(weights, values)) / Fraction(sum(weights))

    return over_windows(series, length, weighted_mean)


def combine(function, *series):
    """`function` of each bar's values, or None where one is missing or it divides by 0."""

    def at_bar(values):
        try:
            return None if None in values else function(*values)
        except ZeroDivisionError:
            return None

    return [at_bar(values) for values in zip(*series)]


def total(series, length):
    return over_windows(series, length, sum)


def vwma(src, volume, length):
    weighted = combine(lambda s, v: s * v, src, volume)
    return combine(lambda w, v: w / v, total(weighted, length), total(volume, length))


def hma(series, length):
    half, full = wma(series, length // 2), wma(series, length)
    difference = combine(lambda half, full: 2 * half - full, half, full)
    return wma(difference, math.isqrt(length))


def vwap(src, volume, starts):
    means = []
    for index, (price, weight) in enumerate(zip(src, volume)):
        first = max(start for start in starts if start <= index)
        period = list(zip(src, volume))[first : index + 1]
        period = [(s, v) for s, v in period if s is not None and v is not None]
        traded = sum(v for _, v in period)
        missing = price is None or weight is None or traded == 0
        means.append(None if missing else sum(s * v for s, v in period) / traded)
    return means


def change(series, length):
    return over_windows(series, length + 1, lambda values: values[-1] - values[0])


def linreg(series, length, offset):
    def height(ys):
        xs = range(length)
        slope = Fraction(
            length * sum(x * y for x, y in zip(xs, ys)) - sum(xs) * sum(ys),
            length * sum(x * x for x in xs) - sum(xs) ** 2,
        )
        intercept = (sum(ys) - slope * sum(xs)) / length
        return intercept + slope * (length - 1 - offset)

    return over_windows(series, length, height)


def bars_since(conditions):
    counts = []
    for index in range(len(conditions)):
        true_bars = [bar for bar in range(index + 1) if conditions[bar]]
        counts.append(Fraction(index - true_bars[-1]) if true_bars else None)
    return counts


def later(series, bars):
    """`series` moved `bars` bars later."""
    return [None] * bars + series[: len(series) - bars]


def rsi(series, length):
    known = [value for value in series if value is not None]
    changes = [b - a for a, b in zip(known, known[1:])]
    gains = rma([max(change, 0) for change in changes], length)
    losses = rma([max(-change, 0) for change in changes], length)
    # gain / (gain + loss) is the same number as 1 - 1 / (1 + gain / loss).
    shares = combine(lambda gain, loss: 100 * gain / (gain + loss), gains, losses)
    return spread([None, *shares], series)


def stoch(high, low, close, length, k, d):
    top, bottom = over_windows(high, length, max), over_windows(low, length, min)
    place = combine(lambda c, t, b: 100 * (c - b) / (t - b), close, top, bottom)
    return sma(place, k), sma(sma(place, k), d)


def macd(series, fast, slow, signal):
    difference = combine(lambda f, s: f - s, ema(series, fast), ema(series, slow))
    smoothed = ema(difference, signal)
    return difference, smoothed, combine(lambda m, s: m - s, difference, smoothed)


def cci(series, length):
    def index(values):
        distance = mean([abs(value - mean(values)) for value in values])
        return (values[-1] - mean(values)) / (Fraction(15, 1000) * distance)

    return over_windows(series, length, index)


def mfi(high, low, close, volume, length):
    price = combine(lambda h, l, c: (h + l + c) / 3, high, low, close)
    before = later(price, 1)
    rising = combine(lambda p, q, v: p * v if p > q else 0, price, before, volume)
    falling = combine(lambda p, q, v: p * v if p < q else 0, price, before, volume)
    return combine(lambda r, f: 100 * r / (r + f), total(rising, length), total(falling, length))


def roc(series, length):
    return over_windows(series, length + 1, lambda values: 100 * (values[-1] / values[0] - 1))


def true_range(high, low, close):
    ranges = []
    for h, l, before in zip(high, low, later(close, 1)):
        if h is None:
            ranges.append(None)
        elif before is None:
            ranges.append(h - l)
        else:
            ranges.append(max(h, before) - min(l, before))
    return ranges


def atr(high, low, close, length):
    return rma(true_range(high, low, close), length)


def stdev(series, length):
    def deviation(values):
        variance = mean([(value - mean(values)) ** 2 for value in values])
        return Fraction((Decimal(variance.numerator) / variance.denominator).sqrt())

    return over_windows(series, length, deviation)


def bands(mid, distance, mult):
    """The columns `upper`, `mid` and `lower`."""
    return (
        combine(lambda m, d: m + mult * d, mid, distance),
        mid,
        combine(lambda m, d: m - mult * d, mid, distance),
    )


def donchian(high, low, length):
    top, bottom = over_windows(high, length, max), over_windows(low, length, min)
    return top, combine(lambda t, b: (t + b) / 2, top, bottom), bottom


def adx(high, low, close, length, smoothing):
    """Over the bars that have prices, as if the others weren't there."""
    bars = [bar for bar in zip(high, low, close) if None not in bar]
    ups, downs = [], []
    for (high_before, low_before, _), (h, l, _) in zip(bars, bars[1:]):
        up, down = h - high_before, low_before - l
        ups.append(up if up > max(down, 0) else 0)
        downs.append(down if down > max(up, 0) else 0)
    average_ranges = atr(*map(list, zip(*bars)), length)
    share = lambda move, average_range: 100 * move / average_range
    plus = combine(share, [None, *rma(ups, length)], average_ranges)
    minus = combine(share, [None, *rma(downs, length)], average_ranges)
    apart = combine(lambda p, m: abs(p - m) / (p + m) if p + m else 0, plus, minus)
    strength = [None if value is None else 100 * value for value in rma(apart, smoothing)]
    return [spread(column, close) for column in (strength, plus, minus)]


FLAT, LONG, SHORT = 0, 1, 2


def supertrend(high, low, close, factor, length):
    average_ranges = atr(high, low, close, length)
    lines, sides = [], []
    trend = None
    for h, l, c, r in zip(high, low, close, average_ranges):
        if c is None or r is None:
            lines.append(None)
            sides.append(Fraction(FLAT))
            continue
        upper, lower = (h + l) / 2 + factor * r, (h + l) / 2 - factor * r
        side = SHORT
        if trend is not None:
            last_upper, last_lower, last_close, side = trend
            if last_close <= last_upper:
                upper = min(upper, last_upper)
            if last_close >= last_lower:
                lower = max(lower, last_lower)
            if side == SHORT and c > upper:
                side = LONG
            elif side == LONG and c < lower:
                side = SHORT
        trend = upper, lower, c, side
        lines.append(lower if side == LONG else upper)
        sides.append(Fraction(side))
    return lines, sides


def ichimoku(high, low, close, conversion, base, span_b):
    middles = [donchian(high, low, length)[1] for length in (conversion, base, span_b)]
    span_a = combine(lambda c, b: (c + b) / 2, *middles[:2])
    return middles[0], middles[1], span_a, middles[2], close


def heikin_ashi(open_, high, low, close):
    candles = []
    for bar in zip(open_, high, low, close):
        if None in bar:
            candles.append([None] * 4)
            continue
        drawn = [candle for candle in candles if None not in candle]
        ha_close = sum(bar) / 4
        ha_open = (drawn[-1][0] + drawn[-1][3]) / 2 if drawn else (bar[0] + bar[3]) / 2
        prices = (*bar, ha_open, ha_close)
        candles.append([ha_open, max(prices), min(prices), ha_close])
    return list(zip(*candles))


def flags(conditions):
    return [Fraction(condition) for condition in conditions]


def crossover(a, b):
    pairs = list(zip(a, b))
    crossed = [
        None not in (*before, *now) and now[0] > now[1] and before[0] <= before[1]
        for before, now in zip(pairs, pairs[1:])
    ]
    return flags([False, *crossed])


def rising(series, length):
    windows = [window(series, index, length + 1) for index in range(len(series))]
    return flags(w is not None and w[-1] > max(w[:-1]) for w in windows)


def pivot_high(series, left, right):
    windows = [window(series, index, left + right + 1) for index in range(len(series))]
    return flags(
        w is not None and w[left] > max(w[:left] + w[left + 1 :]) for w in windows
    )


def negated(series):
    return [None if value is None else -value for value in series]


def named(prefix, names, columns):
    return {f"{prefix}_{name}": column for name, column in zip(names, columns)}


BANDS = ["upper", "mid", "lower"]


def reference_columns(bars):
    """Each column of values.csv after the bars, by name."""
    open_, high, low, close, volume = map(list, zip(*bars))
    # Only rises of more than 1, so the count gets past a bar or two.
    rose = [None not in (o, c) and c > o + 1 for o, c in zip(open_, close)]
    return {
        "starts_period": [Fraction(index in PERIOD_STARTS) for index in range(len(bars))],
        "sma_5": sma(close, 5),
        "ema_5": ema(close, 5),
        "rma_5": rma(close, 5),
        "wma_5": wma(close, 5),
        "vwma_5": vwma(close, volume, 5),
        "hma_9": hma(close, 9),
        "vwap": vwap(close, volume, PERIOD_STARTS),
        "highest_5": over_windows(close, 5, max),
        "lowest_5": over_windows(close, 5, min),
        "sum_5": total(close, 5),
        "change_3": change(close, 3),
        "linreg_6_0": linreg(close, 6, 0),
        "linreg_6_2": linreg(close, 6, 2),
        "bars_since_rose": bars_since(rose),
        "rsi_5": rsi(close, 5),
        **named("stoch", ["k", "d"], stoch(high, low, close, 5, 2, 3)),
        **named("macd", ["macd", "signal", "hist"], macd(close, 3, 7, 4)),
        "cci_5": cci(close, 5),
        "mfi_5": mfi(high, low, close, volume, 5),
        "roc_3": roc(close, 3),
        "atr_5": atr(high, low, close, 5),
        "stdev_5": stdev(close, 5),
        **named("bbands", BANDS, bands(sma(close, 5), stdev(close, 5), 2)),
        **named("keltner", BANDS, bands(ema(close, 6), atr(high, low, close, 4), 2)),
        **named("donchian", BANDS, donchian(high, low, 5)),
        **named("adx", ["adx", "plus", "minus"], adx(high, low, close, 4, 3)),
        **named("supertrend", ["line", "side"], supertrend(high, low, close, 1, 4)),
        **named(
            "ichimoku",
            ["conversion", "base", "span_a", "span_b", "lagging"],
            ichimoku(high, low, close, 3, 5, 9),
        ),
        **named("ha", ["open", "high", "low", "close"], heikin_ashi(open_, high, low, close)),
        "crossover": crossover(close, ema(close, 5)),
        "crossunder": crossover(ema(close, 5), close),
        "rising_3": rising(close, 3),
        "falling_3": rising(negated(close), 3),
        "pivot_high_3_2": pivot_high(high, 3, 2),
        "pivot_low_3_2": pivot_high(negated(low), 3, 2),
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
