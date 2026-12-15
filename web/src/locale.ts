// The engine's locale (ADR 0019), worked out from `Intl` (ADR 0068, "Locale and time zone").

import type { LocaleFields } from "./achart_lite.js";

/** A locale as `Engine.setLocale` takes it. */
export interface LocaleSetting {
  fields: LocaleFields;
  padDayAndMonth: boolean;
}

/** The engine's own compact suffixes, for a locale whose `Intl` has none for a tier. */
const ENGLISH_SUFFIXES = ["K", "M", "B", "T"] as const;

/**
 * The locale `tag` writes numbers and dates in, from `Intl.NumberFormat` and
 * `Intl.DateTimeFormat`.
 *
 * @throws RangeError from `Intl` for a tag that isn't BCP 47.
 */
export function localeFor(tag: string): LocaleSetting {
  const numbers = numberFields(tag);
  const dates = dateFields(tag);
  const fields: LocaleFields = [
    numbers.decimal,
    numbers.group,
    numbers.grouping,
    numbers.minus,
    numbers.percent,
    ...compactSuffixes(tag),
    "—",
    dates.order,
    dates.separator,
    timeSeparator(tag),
    ...dayPeriods(tag),
    ...monthNames(tag),
  ];
  return { fields, padDayAndMonth: dates.padded };
}

interface NumberFields {
  decimal: string;
  group: string;
  grouping: "none" | "thousands" | "indian";
  minus: string;
  percent: string;
}

function numberFields(tag: string): NumberFields {
  const parts = new Intl.NumberFormat(tag).formatToParts(-1234567.5);
  const integers = parts.filter((part) => part.type === "integer").map((part) => part.value);
  const percent = new Intl.NumberFormat(tag, { style: "percent" }).formatToParts(0.5);
  return {
    decimal: partOf(parts, "decimal") ?? ".",
    // A locale that doesn't group still needs a separator; the grouping says it isn't used.
    group: partOf(parts, "group") ?? ",",
    grouping: groupingOf(integers),
    minus: partOf(parts, "minusSign") ?? "-",
    percent: partOf(percent, "percentSign") ?? "%",
  };
}

/** How the integer groups of 1234567 are sized: 1,234,567, 12,34,567, or not at all. */
function groupingOf(integers: readonly string[]): NumberFields["grouping"] {
  if (integers.length < 2) {
    return "none";
  }
  return integers.length === 3 && integers[1]?.length === 2 ? "indian" : "thousands";
}

/**
 * The suffixes of compact thousands, millions, billions and trillions, such as `K` or ` Mio.`,
 * with the space before them where the locale writes one. A tier the short form writes in full,
 * as German does 1000, takes the long form's word, and the engine's own suffix if that is
 * written in full too.
 */
function compactSuffixes(tag: string): [string, string, string, string] {
  const short = new Intl.NumberFormat(tag, { notation: "compact" });
  const long = new Intl.NumberFormat(tag, { notation: "compact", compactDisplay: "long" });
  const suffix = (tier: number): string =>
    suffixOf(short, 1000 ** (tier + 1)) ??
    suffixOf(long, 1000 ** (tier + 1)) ??
    ENGLISH_SUFFIXES[tier] ??
    "";
  return [suffix(0), suffix(1), suffix(2), suffix(3)];
}

/**
 * What `format` writes after the 1 of `value`, or `null` if it writes no compact word or counts
 * `value` in other units, as Chinese writes a million as 100万.
 */
function suffixOf(format: Intl.NumberFormat, value: number): string | null {
  const parts = format.formatToParts(value);
  if (!parts.some((part) => part.type === "compact") || partOf(parts, "integer") !== "1") {
    return null;
  }
  const after = parts.findIndex((part) => part.type === "compact" || part.type === "literal");
  return parts
    .slice(after)
    .map((part) => part.value)
    .join("");
}

interface DateFields {
  order: "ymd" | "mdy" | "dmy";
  separator: string;
  padded: boolean;
}

/** The order of a numeric date's parts, its separator, and whether days below 10 get a zero. */
function dateFields(tag: string): DateFields {
  const numeric = new Intl.DateTimeFormat(tag, {
    year: "numeric",
    month: "numeric",
    day: "numeric",
    timeZone: "UTC",
  });
  // 5 January, so a padded day or month shows as 05 or 01.
  const parts = numeric.formatToParts(Date.UTC(2024, 0, 5));
  const order = parts
    .map((part) => part.type)
    .filter((type) => type === "year" || type === "month" || type === "day")
    .map((type) => type[0])
    .join("");
  const literal = parts.find((part) => part.type === "literal")?.value ?? "/";
  return {
    order: order === "ymd" || order === "dmy" ? order : "mdy",
    separator: firstVisible(literal) ?? "/",
    padded: partOf(parts, "day")?.length === 2,
  };
}

/** The character between hours and minutes. */
function timeSeparator(tag: string): string {
  const format = new Intl.DateTimeFormat(tag, {
    hour: "2-digit",
    minute: "2-digit",
    timeZone: "UTC",
  });
  const parts = format.formatToParts(Date.UTC(2024, 0, 5, 13, 30));
  const hour = parts.findIndex((part) => part.type === "hour");
  const between = parts[hour + 1];
  return (between?.type === "literal" ? firstVisible(between.value) : null) ?? ":";
}

/** The am and pm markers if the locale's clock has 12 hours, and two empty strings if 24. */
function dayPeriods(tag: string): [string, string] {
  const format = new Intl.DateTimeFormat(tag, { hour: "numeric", timeZone: "UTC" });
  const cycle = format.resolvedOptions().hourCycle;
  if (cycle !== "h11" && cycle !== "h12") {
    return ["", ""];
  }
  const period = (hour: number): string =>
    partOf(format.formatToParts(Date.UTC(2024, 0, 5, hour)), "dayPeriod") ?? "";
  return [period(1), period(13)];
}

/** The short names of the twelve months, January first. */
function monthNames(tag: string): string[] {
  const format = new Intl.DateTimeFormat(tag, { month: "short", timeZone: "UTC" });
  return Array.from({ length: 12 }, (_, month) => format.format(Date.UTC(2024, month, 15)));
}

/** The value of the first part of `type`. */
function partOf(
  parts: readonly { type: string; value: string }[],
  type: string,
): string | undefined {
  return parts.find((part) => part.type === type)?.value;
}

/** The first character of `text` that isn't a space, as Korean writes `2024. 1. 5.`. */
function firstVisible(text: string): string | null {
  return [...text.trim()][0] ?? null;
}
