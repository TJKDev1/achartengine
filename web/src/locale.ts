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
    decimal: singleChar(partOf(parts, "decimal"), "."),
    // A locale that doesn't group still needs a separator; the grouping says it isn't used.
    // Keep spaces such as French `\u202f` while removing format controls.
    group: singleChar(partOf(parts, "group"), ","),
    grouping: groupingOf(integers),
    minus: singleChar(partOf(parts, "minusSign"), "-"),
    percent: stripFormat(partOf(percent, "percentSign") ?? "%") || "%",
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
  const short = new Intl.NumberFormat(tag, { notation: "compact", numberingSystem: "latn" });
  const long = new Intl.NumberFormat(tag, {
    notation: "compact",
    compactDisplay: "long",
    numberingSystem: "latn",
  });
  const suffix = (tier: number): string =>
    suffixOf(short, 1000 ** (tier + 1)) ??
    suffixOf(long, 1000 ** (tier + 1)) ??
    ENGLISH_SUFFIXES[tier] ??
    "";
  return [suffix(0), suffix(1), suffix(2), suffix(3)];
}

/**
 * What `format` writes after the `1` of `value`, or `null` if it writes no compact word, puts
 * the compact word before the number (as Swahili writes `elfu 1` and Sinhala `ද1`), or counts
 * `value` in other units (as Chinese writes a million as `100万`).
 */
function suffixOf(format: Intl.NumberFormat, value: number): string | null {
  const parts = format.formatToParts(value);
  const intIndex = parts.findIndex((part) => part.type === "integer");
  if (
    intIndex === -1 ||
    parts[intIndex]?.value !== "1" ||
    parts.some(
      (part, index) => index !== intIndex && (part.type === "integer" || part.type === "fraction"),
    )
  ) {
    return null;
  }
  const compactIndex = parts.findIndex((part) => part.type === "compact");
  if (compactIndex <= intIndex) {
    return null;
  }
  const suffix = stripFormat(
    parts
      .slice(intIndex + 1)
      .map((part) => part.value)
      .join(""),
  );
  return suffix.length > 0 ? suffix : null;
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
    calendar: "gregory",
    numberingSystem: "latn",
  });
  // 5 January, so a padded day or month shows as 05 or 01.
  const parts = numeric.formatToParts(Date.UTC(2024, 0, 5));
  const dateIndices: number[] = [];
  const orderLetters: string[] = [];
  for (let index = 0; index < parts.length; index++) {
    const type = parts[index]?.type;
    if (type === "year" || type === "month" || type === "day") {
      dateIndices.push(index);
      orderLetters.push(type[0] ?? "");
    }
  }
  const order = orderLetters.join("");
  const [first, second] = dateIndices;
  // Read only literals between the first two date parts so leading bidi marks are skipped.
  const between =
    first !== undefined && second !== undefined
      ? parts
          .slice(first + 1, second)
          .filter((part) => part.type === "literal")
          .map((part) => part.value)
          .join("")
      : "";
  return {
    order: order === "ymd" || order === "dmy" ? order : "mdy",
    separator: firstVisible(between) ?? "/",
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
  const format = new Intl.DateTimeFormat(tag, {
    month: "short",
    timeZone: "UTC",
    calendar: "gregory",
  });
  return Array.from({ length: 12 }, (_, month) => format.format(Date.UTC(2024, month, 15)));
}

/** The value of the first part of `type`. */
function partOf(
  parts: readonly { type: string; value: string }[],
  type: string,
): string | undefined {
  return parts.find((part) => part.type === type)?.value;
}

/** Strips Unicode format controls, such as bidi marks, while keeping spaces. */
function stripFormat(text: string): string {
  return text.replace(/\p{Cf}+/gu, "");
}

/** The first character of `text` after stripping format controls, or `fallback` if empty. */
function singleChar(text: string | undefined, fallback: string): string {
  return (text === undefined ? undefined : [...stripFormat(text)][0]) ?? fallback;
}

/**
 * The first visible character of `text`, skipping spaces (as Korean writes `2024. 1. 5.`) and
 * Unicode format controls (such as the RLM in Arabic dates).
 */
function firstVisible(text: string): string | null {
  return [...text.replace(/[\s\p{Cf}]+/gu, "")][0] ?? null;
}
