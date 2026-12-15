// Kinds and settings as the engine takes them (ADR 0040, ADR 0065, ADR 0068).

import type { SettingList } from "./achart_lite.js";
import { ChartError } from "./error.ts";
import type { IndicatorKind, PluginId, SeriesKind, SeriesOptions, Settings } from "./types.ts";

/** The node kind of an indicator: `"sma"` is the SMA plugin's id, `achart.sma`. */
export function indicatorKind(kind: IndicatorKind | PluginId): string {
  return kind.includes(".") ? kind : `achart.${kind}`;
}

/** The series kind the engine knows `kind` by: `"candles"` is `chart.candles`. */
export function seriesKind(kind: SeriesKind | PluginId): string {
  return kind.includes(".") ? kind : `chart.${kind}`;
}

/** `settings` as the engine's flat list: each setting's name, then its value. */
export function settingList(settings: Settings | undefined): SettingList {
  const list: SettingList = [];
  for (const [name, value] of Object.entries(settings ?? {})) {
    if (value === undefined) {
      continue;
    }
    if (typeof value !== "string" && typeof value !== "number" && typeof value !== "boolean") {
      throw new ChartError(`the setting ${name} is ${typeof value}, not a string, number or boolean`);
    }
    list.push(name, value);
  }
  return list;
}

/** The series kinds with a `column` setting, which picks the column they draw. */
const COLUMN_KINDS: ReadonlySet<string> = new Set([
  "chart.line",
  "chart.area",
  "chart.baseline",
  "chart.histogram",
]);

/**
 * The settings of a series of `kind` in `options`, without its pane. For a kind with a `column`
 * setting that the page left out, `column` is the one value column of `columns`, the input's
 * output columns key first, if it has one.
 *
 * A line of an SMA or of points then draws its one column, `sma` or `value`, where the
 * series' default, `close` for a line, would be refused. An input with more columns, such as
 * bars, keeps the series' default.
 */
export function seriesSettings(
  kind: string,
  options: SeriesOptions | undefined,
  columns: readonly string[],
): Settings {
  const settings: Settings = {};
  for (const [name, value] of Object.entries(options ?? {})) {
    if (name === "pane" || value === undefined) {
      continue;
    }
    if (typeof value === "object") {
      throw new ChartError(`the series option ${name} is an object, not a setting`);
    }
    settings[name] = value;
  }
  const [, only, ...rest] = columns;
  const pick = COLUMN_KINDS.has(kind) && settings["column"] === undefined;
  if (pick && only !== undefined && rest.length === 0) {
    settings["column"] = only;
  }
  return settings;
}
