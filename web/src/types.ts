// The public API's types (ADR 0068, "The JS/TS API").

import type { ChartError } from "./error.ts";

/** Milliseconds since the Unix epoch, UTC. */
export type Time = number;

/** A bar of a candle chart. A `volume` of `null`, `undefined` or `NaN` is missing. */
export interface Bar {
  time: Time;
  open: number;
  high: number;
  low: number;
  close: number;
  volume?: number | null;
}

/** A value at a time. `null`, `undefined` and `NaN` are missing values. */
export interface Point {
  time: Time;
  value: number | null;
}

/** Rows as one array per column, each as long as `time`. */
export type Columns<Row> = { [K in keyof Row]-?: Float64Array | Row[K][] };

/**
 * A theme as an object, which the wrapper writes out as a theme file: top-level `name: value`
 * pairs, such as `base: "default"` or `"color.up": "#26a69a"`, and `light` and `dark` objects
 * for the two sections.
 */
export interface ThemeObject {
  light?: ThemeSection;
  dark?: ThemeSection;
  [name: string]: string | number | ThemeSection | undefined;
}

/** The `name: value` pairs of one mode's section of a theme. */
export type ThemeSection = { [name: string]: string | number | undefined };

/**
 * A theme layer: the text of a theme file, an object written out as one, or either with the
 * name a higher layer's `base` calls it by. Without a name, a layer is called by its place in
 * the stack, `"0"` at the bottom.
 */
export type ThemeInput = string | ThemeObject | NamedTheme;

/** A theme layer with the name a higher layer's `base` calls it by. */
export interface NamedTheme {
  name: string;
  theme: string | ThemeObject;
}

/** Something wrong with a theme that the chart draws around. */
export interface ThemeWarning {
  /** The layer it is about, counted from 0 at the bottom of the page's stack, or `null`. */
  layer: number | null;
  /** The token it is about, such as `color.up`, or `null`. */
  token: string | null;
  message: string;
}

/** A node's or a series' settings, by the names its schema gives (ADR 0040). */
export type Settings = { [name: string]: string | number | boolean };

/** A series' settings (ADR 0065), and the pane it goes in, the top pane without one. */
export interface SeriesOptions {
  pane?: Pane;
  [setting: string]: string | number | boolean | Pane | undefined;
}

export type Mode = "light" | "dark" | "system";

export interface ChartOptions {
  theme?: ThemeInput | ThemeInput[];
  /** Default `"system"`, which follows `prefers-color-scheme`. */
  mode?: Mode;
  /** A BCP 47 tag for labels; default `navigator.language`. */
  locale?: string;
  /** Default `"local"`, the browser's zone. */
  timeZone?: "local" | "utc";
  /** When the chart takes the mouse wheel; default `"focused"`. */
  wheel?: "focused" | "always" | "never";
  /** Whether to draw each pane's top-left value legend; default `true`. */
  legend?: boolean;
  /** The canvas's `aria-label`. */
  label?: string;
  /** Default `"lite"`. `"full"` starts on the plugin host, which isn't built yet (#227). */
  engine?: "lite" | "full";
}

export type SeriesKind = "candles" | "line" | "area" | "baseline" | "histogram";
export type IndicatorKind = "sma" | "ema";
export type PluginId = `${string}.${string}`;

/** What an indicator or a series reads. */
export type Input = Feed<Bar> | Feed<Point> | Indicator | Source;

/** Rows the page hands the chart. */
export interface Feed<Row> {
  setData(rows: Row[] | Columns<Row>): void;
  append(rows: Row | Row[] | Columns<Row>): void;
  updateLast(row: Row): void;
  /** Adds the rows dated before the feed's first row; the others are dropped. */
  prepend(rows: Row[] | Columns<Row>): void;
  remove(): void;
}

/** A node of the graph that computes columns from its input, such as an SMA. */
export interface Indicator {
  /** The names of its output's columns, the key first, such as `["time", "sma"]`. */
  readonly columns: readonly string[];
  remove(): void;
}

/** A plugin's source of rows. Only the full engine has them (#227). */
export interface Source {
  remove(): void;
}

/** A horizontal band of the chart, with its own price axis. */
export interface Pane {
  /** 0 for the top pane, which every chart has. */
  readonly id: number;
}

/** Something the chart draws from an input, in a pane. */
export interface Series {
  readonly pane: Pane;
  remove(): void;
}

/** Candles and the feed of bars they draw; `remove` takes both away. */
export interface CandleSeries extends Series, Feed<Bar> {
  remove(): void;
}

/** A line and the feed of points it draws; `remove` takes both away. */
export interface LineSeries extends Series, Feed<Point> {
  remove(): void;
}

/** A plugin the full engine loaded (#227). */
export interface Plugin {
  readonly id: PluginId;
}

/** The permissions a page grants a plugin (#227). */
export type Grants = readonly string[];

/** The times from `from` to `to`. */
export interface TimeRange {
  from: Time;
  to: Time;
}

/** The newest rows at a fixed bar width, following new ones. */
export interface LatestRange {
  /** CSS pixels from one bar to the next. */
  barWidth: number;
  /** Bars of empty space to the right of the newest one. Default 4. */
  room?: number;
}

export interface ChartEvents {
  /** Where the crosshair is, or `null` when it left the plot. */
  crosshair: { time: Time; values: Map<Series, number | null> } | null;
  /** A click on a pane; `value` is `null` in a pane without rows. */
  click: { time: Time; value: number | null; pane: Pane };
  /**
   * Sent when the user or `setRange` moves the view, but not when new rows or a resize do. It has
   * the times shown, plus the bar width and room if the view follows the newest rows, or is `null`
   * for every row. You can pass it to `setRange` later to restore the view.
   */
  range: TimeRange | (TimeRange & Required<LatestRange>) | null;
  /** The view reached the feed's first row: the page may `prepend` older ones. */
  older: { feed: Feed<Bar | Point>; before: Time };
  /** A series or node failed, or the chart stopped after a fault in the engine. */
  error: ChartError;
}

export interface Chart {
  addBars(rows?: Bar[] | Columns<Bar>): Feed<Bar>;
  addPoints(rows?: Point[] | Columns<Point>): Feed<Point>;
  addSource(kind: PluginId, settings?: Settings): Source;
  addIndicator(kind: IndicatorKind | PluginId, input: Input, settings?: Settings): Indicator;
  addSeries(kind: SeriesKind | PluginId, input: Input, options?: SeriesOptions): Series;
  addPane(options?: { height?: number }): Pane;
  addCandles(rows?: Bar[] | Columns<Bar>, options?: SeriesOptions): CandleSeries;
  addLine(rows?: Point[] | Columns<Point>, options?: SeriesOptions): LineSeries;

  setTheme(theme: ThemeInput | ThemeInput[]): ThemeWarning[];
  setMode(mode: Mode): void;
  /** Shows a range of times, the newest rows at a bar width, or every row with `null`. */
  setRange(range: TimeRange | LatestRange | null): void;
  /** Calls `handler` for each `event`, and returns a function that stops it. */
  on<E extends keyof ChartEvents>(event: E, handler: (event: ChartEvents[E]) => void): () => void;

  addPlugin(source: string | URL | ArrayBuffer, options?: { grants?: Grants }): Promise<Plugin>;
  /** Frees the engine and removes the canvas and every listener. Calling it again does nothing. */
  destroy(): void;
}
