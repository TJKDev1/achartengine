// The `Chart` a page drives, over the engine's `Engine` class (ADR 0068, "The JS/TS API").

import type { Engine, RawEvent, Reaction } from "./achart_lite.js";
import { bindDom, type DomBinding, type DomTarget, type KeyLayout } from "./dom.ts";
import { asChartError, ChartError, messageOf } from "./error.ts";
import { decodeEvent, decodeWarnings, type ChartEvent, type Handles } from "./events.ts";
import { resolveMode, type WheelPolicy } from "./input.ts";
import type { LocaleSetting } from "./locale.ts";
import { packRows, timeSpan, type RowsInput, type Schema } from "./rows.ts";
import { indicatorKind, seriesKind, seriesSettings, settingList } from "./settings.ts";
import { themeStack } from "./theme.ts";
import type {
  Bar,
  CandleSeries,
  Chart,
  ChartEvents,
  ChartOptions,
  Columns,
  Feed,
  Grants,
  Indicator,
  IndicatorKind,
  Input,
  LatestRange,
  LineSeries,
  Mode,
  Pane,
  Plugin,
  PluginId,
  Point,
  Series,
  SeriesKind,
  SeriesOptions,
  Settings,
  Source,
  ThemeInput,
  ThemeWarning,
  TimeRange,
} from "./types.ts";
import { LocalZone } from "./zone.ts";

/** `LatestRange.room` if the page gives none. */
const DEFAULT_ROOM = 4;

/**
 * Whether `range` follows the newest rows. A `range` event of a view that follows has times too,
 * and its bar width wins.
 */
function isLatest(range: TimeRange | LatestRange): range is LatestRange {
  return "barWidth" in range && range.barWidth !== undefined;
}

/** Attaches listeners and observers to a canvas; defaults to `bindDom`. */
export type DomBinder = (
  canvas: HTMLCanvasElement,
  target: DomTarget,
  wheel: WheelPolicy,
  layout: KeyLayout | null,
) => DomBinding;

/** What a `LiteChart` is built with, worked out by `createChart`. */
export interface ChartSetup {
  engine: Engine;
  canvas: HTMLCanvasElement;
  context: CanvasRenderingContext2D;
  locale: LocaleSetting;
  timeZone: "local" | "utc";
  mode: Mode;
  wheel: WheelPolicy;
  legend: boolean;
  layout: KeyLayout | null;
  bind?: DomBinder;
}

/** Checked, defaulted options extracted from `ChartOptions`. */
export interface CheckedOptions {
  mode: Mode;
  timeZone: "local" | "utc";
  wheel: WheelPolicy;
  legend: boolean;
}

type Handler = (event: never) => void;

/** How a `ChartError` ends for what only the full engine does. */
const FULL_ENGINE = "needs the full engine with the plugin host, which isn't built yet (#227)";

/**
 * Checks `options` before loading the module or mounting a canvas, and fills in defaults.
 *
 * @throws ChartError for `engine: "full"` or an unrecognized option value.
 */
export function checkOptions(options: ChartOptions): CheckedOptions {
  const engine = options.engine ?? "lite";
  if (engine === "full") {
    throw new ChartError("the full engine with the plugin host isn't built yet (#227)");
  }
  if (engine !== "lite") {
    throw new ChartError(`an engine is lite or full, not ${String(engine)}`);
  }
  const mode = options.mode ?? "system";
  if (mode !== "light" && mode !== "dark" && mode !== "system") {
    throw new ChartError(`a mode is light, dark or system, not ${String(mode)}`);
  }
  const timeZone = options.timeZone ?? "local";
  if (timeZone !== "local" && timeZone !== "utc") {
    throw new ChartError(`a timeZone is local or utc, not ${String(timeZone)}`);
  }
  const wheel = options.wheel ?? "focused";
  if (wheel !== "focused" && wheel !== "always" && wheel !== "never") {
    throw new ChartError(`a wheel policy is focused, always or never, not ${String(wheel)}`);
  }
  const legend = options.legend === undefined ? true : options.legend;
  if (typeof legend !== "boolean") {
    throw new ChartError(`legend is true or false, not ${String(legend)}`);
  }
  return { mode, timeZone, wheel, legend };
}

/**
 * Builds a `LiteChart` and applies `theme` if given, cleaning up the engine, canvas and any
 * listeners if construction or `setTheme` throws.
 */
export function mountChart(
  setup: ChartSetup,
  theme: ThemeInput | ThemeInput[] | undefined,
): LiteChart {
  let chart: LiteChart | null = null;
  try {
    chart = new LiteChart(setup);
    if (theme !== undefined) {
      chart.setTheme(theme);
    }
    return chart;
  } catch (thrown) {
    if (chart !== null) {
      chart.destroy();
    } else {
      try {
        setup.engine.free();
      } catch {
        // An engine that trapped while starting can't be freed.
      }
      setup.canvas.remove();
    }
    throw thrown;
  }
}

/**
 * A chart on the lite engine. It owns the engine, the canvas and the listeners, and hands the
 * page objects for its feeds, indicators, series and panes, which the engine knows by id.
 */
export class LiteChart implements Chart {
  /** `null` once destroyed. */
  #engine: Engine | null;
  readonly #canvas: HTMLCanvasElement;
  readonly #context: CanvasRenderingContext2D;
  readonly #dom: DomBinding;
  #detached = false;
  /** The device pixels per CSS pixel the canvas was last sized at; 0 until sized. */
  #ratio = 0;
  #cssWidth = 0;
  #cssHeight = 0;
  #deviceWidth = 0;
  #deviceHeight = 0;
  #mode: Mode;
  #systemDark: boolean;
  /** `null` for UTC. */
  readonly #zone: LocalZone | null;
  /** Why the chart stopped, after a fault in the engine; it draws no more. */
  #fault: ChartError | null = null;

  readonly #handlers = new Map<keyof ChartEvents, Set<Handler>>();
  /** The node id of each feed, indicator and series the page may pass as an input. */
  readonly #nodes = new WeakMap<object, number>();
  readonly #feeds = new Map<number, Feed<Bar | Point>>();
  readonly #series = new Map<number, Series>();
  readonly #panes = new Map<number, Pane>([[0, Object.freeze({ id: 0 })]]);
  readonly #handles: Handles = {
    series: (id) => this.#series.get(id),
    pane: (id) => this.#pane(id),
    feed: (id) => this.#feeds.get(id),
  };

  constructor(setup: ChartSetup) {
    this.#engine = setup.engine;
    this.#canvas = setup.canvas;
    this.#context = setup.context;
    this.#mode = setup.mode;
    this.#zone = setup.timeZone === "local" ? new LocalZone() : null;
    try {
      setup.engine.setLocale(setup.locale.fields, setup.locale.padDayAndMonth);
    } catch (thrown) {
      throw asChartError(thrown) ?? thrown;
    }
    const bind = setup.bind ?? bindDom;
    const dom = bind(setup.canvas, this.#domTarget(), setup.wheel, setup.layout);
    this.#dom = dom;
    this.#systemDark = dom.dark;
    try {
      setup.engine.setMode(resolveMode(this.#mode, this.#systemDark));
      setup.engine.setReducedMotion(dom.reduced);
      setup.engine.setLegend(setup.legend);
    } catch (thrown) {
      this.#detachDom();
      throw asChartError(thrown) ?? thrown;
    }
  }

  addBars(rows?: Bar[] | Columns<Bar>): Feed<Bar> {
    return this.#openFeed<Bar>("bars", rows ?? []);
  }

  addPoints(rows?: Point[] | Columns<Point>): Feed<Point> {
    return this.#openFeed<Point>("points", rows ?? []);
  }

  addSource(kind: PluginId, _settings?: Settings): Source {
    throw new ChartError(`the source ${kind} ${FULL_ENGINE}`);
  }

  addIndicator(kind: IndicatorKind | PluginId, input: Input, settings?: Settings): Indicator {
    const node = this.#nodeOf(input);
    const [id, events] = this.#call((engine) =>
      engine.addIndicator(indicatorKind(kind), node, settingList(settings), Date.now()),
    );
    const columns = Object.freeze(this.#call((engine) => engine.columns(id)));
    const indicator: Indicator = Object.freeze({
      columns,
      remove: () => this.#removeNode(id),
    });
    this.#nodes.set(indicator, id);
    this.#dispatchAndDraw(events);
    return indicator;
  }

  addSeries(kind: SeriesKind | PluginId, input: Input, options?: SeriesOptions): Series {
    const { id, series } = this.#addSeries(seriesKind(kind), this.#nodeOf(input), options);
    this.#series.set(id, series);
    this.#dom.requestFrame();
    return series;
  }

  addPane(options?: { height?: number }): Pane {
    const id = this.#call((engine) => engine.addPane(options?.height ?? 1));
    this.#dom.requestFrame();
    return this.#pane(id);
  }

  addCandles(rows?: Bar[] | Columns<Bar>, options?: SeriesOptions): CandleSeries {
    return this.#addFeedSeries<Bar>("bars", "chart.candles", rows, options);
  }

  addLine(rows?: Point[] | Columns<Point>, options?: SeriesOptions): LineSeries {
    return this.#addFeedSeries<Point>("points", "chart.line", rows, options);
  }

  setTheme(theme: ThemeInput | ThemeInput[]): ThemeWarning[] {
    const stack = themeStack(theme);
    const warnings = this.#call((engine) => engine.setTheme(stack.names, stack.texts));
    this.#dom.requestFrame();
    return decodeWarnings(warnings);
  }

  setMode(mode: Mode): void {
    if (mode !== "light" && mode !== "dark" && mode !== "system") {
      throw new ChartError(`a mode is light, dark or system, not ${String(mode)}`);
    }
    this.#mode = mode;
    this.#applyMode();
  }

  setRange(range: TimeRange | LatestRange | null): void {
    // Checked here, since an exception inside `#call` stops the chart.
    if (typeof range !== "object") {
      throw new ChartError(`a range is an object or null, not ${String(range)}`);
    }
    const events = this.#call((engine) => {
      if (range === null) {
        return engine.showAll();
      }
      return isLatest(range)
        ? engine.follow(range.barWidth, range.room ?? DEFAULT_ROOM)
        : engine.setRange(range.from, range.to);
    });
    if (range !== null && !isLatest(range)) {
      this.#coverZoneSpan(range.from, range.to);
    }
    this.#dispatchAndDraw(events);
  }

  on<E extends keyof ChartEvents>(event: E, handler: (event: ChartEvents[E]) => void): () => void {
    if (this.#engine === null) {
      throw new ChartError("the chart was destroyed");
    }
    let handlers = this.#handlers.get(event);
    if (handlers === undefined) {
      handlers = new Set();
      this.#handlers.set(event, handlers);
    }
    // Each handler is wrapped, so the same function added twice runs twice and `off` removes
    // only the one it was returned with.
    const wrapped: Handler = (payload) => handler(payload);
    handlers.add(wrapped);
    return () => {
      handlers.delete(wrapped);
    };
  }

  addPlugin(_source: string | URL | ArrayBuffer, _options?: { grants?: Grants }): Promise<Plugin> {
    return Promise.reject(new ChartError(`addPlugin ${FULL_ENGINE}`));
  }

  destroy(): void {
    const engine = this.#engine;
    if (engine === null) {
      return;
    }
    this.#engine = null;
    this.#detachDom();
    try {
      engine.free();
    } catch {
      // An engine that faulted is still borrowed by the call that faulted, and can't be freed.
      // Its memory goes with the module's.
    }
    this.#canvas.remove();
    for (const handlers of this.#handlers.values()) {
      handlers.clear();
    }
    this.#handlers.clear();
    this.#feeds.clear();
    this.#series.clear();
  }

  /** The listeners' calls into the chart. */
  #domTarget(): DomTarget {
    return {
      pointer: (action, button, x, y, modifiers) =>
        this.#react((engine) => engine.pointer(action, button, x, y, modifiers)),
      touch: (phase, finger, x, y) => this.#react((engine) => engine.touch(phase, finger, x, y)),
      wheel: (mode, dx, dy, x, y, modifiers) =>
        this.#react((engine) => engine.wheel(mode, dx, dy, x, y, modifiers)),
      key: (state, key, unmodified, modifiers) =>
        this.#react((engine) => engine.key(state, key, unmodified, modifiers)),
      resize: (cssWidth, cssHeight, deviceWidth, deviceHeight, ratio) =>
        this.#resize(cssWidth, cssHeight, deviceWidth, deviceHeight, ratio),
      frame: () => this.#draw(),
      colorScheme: (dark) => {
        this.#systemDark = dark;
        if (this.#mode === "system" && this.#live() !== null) {
          try {
            this.#applyMode();
          } catch (thrown) {
            this.#reportListenerError(thrown);
          }
        }
      },
      reducedMotion: (reduced) => {
        if (this.#live() !== null) {
          try {
            this.#call((engine) => engine.setReducedMotion(reduced));
            this.#dom.requestFrame();
          } catch (thrown) {
            this.#reportListenerError(thrown);
          }
        }
      },
      fontsLoaded: () => this.#fontsLoaded(),
    };
  }

  /**
   * A web font finished loading, so text measures and draws differently: drops the cached
   * measurements and schedules a redraw.
   */
  #fontsLoaded(): void {
    if (this.#live() === null) {
      return;
    }
    try {
      this.#call((engine) => engine.clearMeasureCache());
      this.#dom.requestFrame();
    } catch (thrown) {
      this.#reportListenerError(thrown);
    }
  }

  #applyMode(): void {
    const mode = resolveMode(this.#mode, this.#systemDark);
    this.#call((engine) => engine.setMode(mode));
    this.#dom.requestFrame();
  }

  /**
   * Sizes the backing store and draws at once, inside the resize observer's callback, so the
   * browser never shows a stretched frame.
   */
  #resize(
    cssWidth: number,
    cssHeight: number,
    deviceWidth: number,
    deviceHeight: number,
    ratio: number,
  ): void {
    if (this.#live() === null) {
      return;
    }
    if (
      deviceWidth === this.#deviceWidth &&
      deviceHeight === this.#deviceHeight &&
      ratio === this.#ratio
    ) {
      return;
    }
    const logicalWidth = ratio > 0 ? deviceWidth / ratio : cssWidth;
    const logicalHeight = ratio > 0 ? deviceHeight / ratio : cssHeight;
    try {
      this.#call((engine) => engine.setSize(logicalWidth, logicalHeight));
    } catch (thrown) {
      this.#reportListenerError(thrown);
      return;
    }
    this.#cssWidth = cssWidth;
    this.#cssHeight = cssHeight;
    this.#deviceWidth = deviceWidth;
    this.#deviceHeight = deviceHeight;
    this.#ratio = ratio;
    this.#canvas.width = deviceWidth;
    this.#canvas.height = deviceHeight;
    this.#dom.cancelFrame();
    this.#draw();
  }

  #draw(): void {
    const engine = this.#live();
    if (
      engine === null ||
      this.#canvas.width === 0 ||
      this.#canvas.height === 0 ||
      this.#cssWidth === 0 ||
      this.#cssHeight === 0 ||
      this.#ratio <= 0
    ) {
      return;
    }
    let events: RawEvent[];
    try {
      events = engine.draw(this.#context, this.#ratio);
    } catch (thrown) {
      // `draw` throws no ChartError of its own; anything thrown leaves the engine borrowed.
      this.#stop(thrown);
      return;
    }
    this.#dispatch(events);
  }

  /**
   * Hands input to the engine, scheduling a frame and dispatching any events. Returns whether
   * the engine asked for a redraw, which the key listener uses to prevent page scrolling.
   */
  #react(input: (engine: Engine) => Reaction): boolean {
    if (this.#live() === null) {
      return false;
    }
    try {
      const [redraw, events] = this.#call(input);
      if (redraw) {
        this.#dom.requestFrame();
      }
      this.#dispatch(events);
      return redraw;
    } catch (thrown) {
      this.#reportListenerError(thrown);
      return false;
    }
  }

  #openFeed<Row extends object>(schema: Schema, rows: RowsInput): Feed<Row> {
    const { id, feed, time, events } = this.#addFeed<Row>(schema, rows);
    this.#nodes.set(feed, id);
    this.#feeds.set(id, feed as Feed<Bar | Point>);
    this.#coverZone(time);
    this.#dispatchAndDraw(events);
    return feed;
  }

  #addFeed<Row extends object>(
    schema: Schema,
    rows: RowsInput,
  ): { id: number; feed: Feed<Row>; time: Float64Array; events: RawEvent[] } {
    const packed = packRows(schema, rows);
    const [id, events] = this.#call((engine) =>
      engine.addFeed(schema, packed.time, packed.values, Date.now()),
    );
    const edit =
      (call: "setData" | "append" | "updateLast" | "prepend") =>
      (given: RowsInput): void =>
        this.#editFeed(id, schema, call, given);
    const feed: Feed<Row> = Object.freeze({
      setData: edit("setData"),
      append: edit("append"),
      updateLast: edit("updateLast"),
      prepend: edit("prepend"),
      remove: () => this.#removeNode(id),
    });
    return { id, feed, time: packed.time, events };
  }

  /** A feed and a series of it in one: `addCandles` and `addLine`. */
  #addFeedSeries<Row extends object>(
    schema: Schema,
    kind: string,
    rows: RowsInput | undefined,
    options: SeriesOptions | undefined,
  ): Series & Feed<Row> {
    const { id: feedId, feed, time, events } = this.#addFeed<Row>(schema, rows ?? []);
    let added: { id: number; series: Series };
    try {
      added = this.#addSeries(kind, feedId, options);
    } catch (thrown) {
      // Remove the orphan feed without emitting events or scheduling a draw.
      if (this.#live() !== null) {
        try {
          this.#call((engine) => engine.removeNode(feedId, Date.now()));
        } catch {
          // Keep the error that failed `addSeries`.
        }
      }
      throw thrown;
    }
    const { id: seriesId, series } = added;
    const both: Series & Feed<Row> = Object.freeze({
      ...feed,
      pane: series.pane,
      remove: () => {
        series.remove();
        feed.remove();
      },
    });
    // Events and indicator inputs name the combined handle the page holds, not the inner objects.
    this.#nodes.set(both, feedId);
    this.#feeds.set(feedId, both as Feed<Bar | Point>);
    this.#series.set(seriesId, both);
    this.#coverZone(time);
    this.#dispatchAndDraw(events);
    return both;
  }

  #addSeries(
    kind: string,
    node: number,
    options: SeriesOptions | undefined,
  ): { id: number; series: Series } {
    const pane = options?.pane ?? this.#pane(0);
    if (this.#panes.get(pane.id) !== pane) {
      throw new ChartError("the series' pane isn't one of this chart's");
    }
    const columns = this.#call((engine) => engine.columns(node));
    const settings = settingList(seriesSettings(kind, options, columns));
    const id = this.#call((engine) => engine.addSeries(kind, node, pane.id, settings));
    const series: Series = Object.freeze({
      pane,
      remove: () => {
        this.#call((engine) => engine.removeSeries(id));
        this.#series.delete(id);
        this.#dom.requestFrame();
      },
    });
    return { id, series };
  }

  #editFeed(
    id: number,
    schema: Schema,
    call: "setData" | "append" | "updateLast" | "prepend",
    rows: RowsInput,
  ): void {
    const packed = packRows(schema, rows);
    if (call === "updateLast" && packed.time.length !== 1) {
      throw new ChartError(`updateLast takes one row, not ${packed.time.length}`);
    }
    const events = this.#call((engine) => engine[call](id, packed.time, packed.values, Date.now()));
    this.#coverZone(packed.time);
    this.#dispatchAndDraw(events);
  }

  #removeNode(id: number): void {
    const events = this.#call((engine) => engine.removeNode(id, Date.now()));
    this.#feeds.delete(id);
    this.#dispatchAndDraw(events);
  }

  /** Sends the zone's offsets again if `time` reaches past those the engine has. */
  #coverZone(time: Float64Array): void {
    const span = timeSpan(time);
    if (span !== null) {
      this.#coverZoneSpan(span.from, span.to);
    }
  }

  #coverZoneSpan(from: number, to: number): void {
    const zone = this.#zone?.cover(from, to);
    if (zone === null || zone === undefined) {
      return;
    }
    this.#call((engine) => engine.setZone(zone.initialSeconds, zone.times, zone.offsets));
  }

  /** The node id of `input`, which must be one of this chart's. */
  #nodeOf(input: Input): number {
    const node = this.#nodes.get(input);
    if (node === undefined) {
      throw new ChartError("the input isn't a feed or an indicator of this chart");
    }
    return node;
  }

  /** The page's object for pane `id`. */
  #pane(id: number): Pane {
    let pane = this.#panes.get(id);
    if (pane === undefined) {
      pane = Object.freeze({ id });
      this.#panes.set(id, pane);
    }
    return pane;
  }

  /** Something changed: asks for a frame and dispatches `events`. */
  #dispatchAndDraw(events: readonly RawEvent[]): void {
    this.#dom.requestFrame();
    this.#dispatch(events);
  }

  #dispatch(events: readonly RawEvent[]): void {
    for (const raw of events) {
      if (this.#engine === null) {
        return;
      }
      const event = decodeEvent(raw, this.#handles);
      if (event !== null) {
        this.#emit(event);
      }
    }
  }

  #emit(event: ChartEvent): void {
    if (this.#engine === null) {
      return;
    }
    const handlers = this.#handlers.get(event.name);
    if (event.name === "error" && (handlers === undefined || handlers.size === 0)) {
      console.error(event.event);
      return;
    }
    for (const handler of handlers ?? []) {
      if (this.#engine === null) {
        return;
      }
      try {
        (handler as (payload: unknown) => void)(event.event);
      } catch (thrown) {
        // One page handler that throws doesn't stop the others or the chart.
        if (typeof reportError === "function") {
          reportError(thrown);
        } else {
          console.error(thrown);
        }
      }
    }
  }

  /** Emits a `ChartError` from a DOM listener, which has no caller to throw to. */
  #reportListenerError(thrown: unknown): void {
    // A fault already emitted `error` inside `#stop`.
    const refused = asChartError(thrown);
    if (refused !== null && this.#fault === null) {
      this.#emit({ name: "error", event: refused });
    }
  }

  /**
   * Calls the engine. A `ChartError` it throws is rethrown as the wrapper's; anything else is a
   * fault, which stops the chart.
   *
   * @throws ChartError if the chart was destroyed or stopped, or the engine refused the call.
   */
  #call<T>(call: (engine: Engine) => T): T {
    const engine = this.#live();
    if (engine === null) {
      throw this.#fault ?? new ChartError("the chart was destroyed");
    }
    try {
      return call(engine);
    } catch (thrown) {
      throw asChartError(thrown) ?? this.#stop(thrown);
    }
  }

  /** The engine, or `null` once the chart is destroyed or stopped. */
  #live(): Engine | null {
    return this.#fault === null ? this.#engine : null;
  }

  #detachDom(): void {
    if (!this.#detached) {
      this.#detached = true;
      this.#dom.detach();
    }
  }

  /**
   * Stops the chart after a fault in the engine, such as a trap, which leaves it unusable:
   * detaches DOM listeners, emits `error` once, and returns the error later calls throw.
   */
  #stop(thrown: unknown): ChartError {
    if (this.#fault === null) {
      this.#fault = new ChartError(`the chart stopped after a fault: ${messageOf(thrown)}`);
      this.#detachDom();
      this.#emit({ name: "error", event: this.#fault });
    }
    return this.#fault;
  }
}
