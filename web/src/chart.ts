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
  Columns,
  Feed,
  Grants,
  Indicator,
  IndicatorKind,
  Input,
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
  Time,
} from "./types.ts";
import { LocalZone } from "./zone.ts";

/** What a `LiteChart` is built with, worked out by `createChart`. */
export interface ChartSetup {
  engine: Engine;
  canvas: HTMLCanvasElement;
  context: CanvasRenderingContext2D;
  locale: LocaleSetting;
  timeZone: "local" | "utc";
  mode: Mode;
  wheel: WheelPolicy;
  layout: KeyLayout | null;
}

type Handler = (event: never) => void;

/**
 * The binding a chart has while `bindDom` reports the colour scheme and reduced motion, before
 * it returns. Those reports need no frame of their own: the resize observer's first callback
 * draws.
 */
const UNBOUND: DomBinding = {
  requestFrame() {},
  cancelFrame() {},
  detach() {},
};

/** How a `ChartError` ends for what only the full engine does. */
const FULL_ENGINE = "needs the full engine with the plugin host, which isn't built yet (#227)";

/**
 * A chart on the lite engine. It owns the engine, the canvas and the listeners, and hands the
 * page objects for its feeds, indicators, series and panes, which the engine knows by id.
 */
export class LiteChart implements Chart {
  /** `null` once destroyed. */
  #engine: Engine | null;
  readonly #canvas: HTMLCanvasElement;
  readonly #context: CanvasRenderingContext2D;
  #dom = UNBOUND;
  /** The device pixels per CSS pixel the canvas was last sized at. */
  #ratio = 1;
  #cssWidth = 0;
  #mode: Mode;
  #systemDark = false;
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
    setup.engine.setLocale(setup.locale.fields, setup.locale.padDayAndMonth);
    this.#dom = bindDom(setup.canvas, this.#domTarget(), setup.wheel, setup.layout);
  }

  addBars(rows?: Bar[] | Columns<Bar>): Feed<Bar> {
    return this.#addFeed<Bar>("bars", rows ?? []).feed;
  }

  addPoints(rows?: Point[] | Columns<Point>): Feed<Point> {
    return this.#addFeed<Point>("points", rows ?? []).feed;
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
    this.#changed(events);
    return indicator;
  }

  addSeries(kind: SeriesKind | PluginId, input: Input, options?: SeriesOptions): Series {
    return this.#addSeries(seriesKind(kind), this.#nodeOf(input), options);
  }

  addPane(options?: { height?: number }): Pane {
    const id = this.#call((engine) => engine.addPane(options?.height ?? 1));
    this.#changed([]);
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
    this.#changed([]);
    return decodeWarnings(warnings);
  }

  setMode(mode: Mode): void {
    if (mode !== "light" && mode !== "dark" && mode !== "system") {
      throw new ChartError(`a mode is light, dark or system, not ${String(mode)}`);
    }
    this.#mode = mode;
    this.#applyMode();
  }

  setRange(range: { from: Time; to: Time } | null): void {
    const events = this.#call((engine) =>
      range === null ? engine.showAll() : engine.setRange(range.from, range.to),
    );
    this.#changed(events);
  }

  on<E extends keyof ChartEvents>(event: E, handler: (event: ChartEvents[E]) => void): () => void {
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
    this.#dom.detach();
    try {
      engine.free();
    } catch {
      // An engine that faulted is still borrowed by the call that faulted, and can't be freed.
      // Its memory goes with the module's.
    }
    this.#canvas.remove();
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
      resize: (cssWidth, cssHeight, deviceWidth, deviceHeight) =>
        this.#resize(cssWidth, cssHeight, deviceWidth, deviceHeight),
      frame: () => this.#draw(),
      colorScheme: (dark) => {
        this.#systemDark = dark;
        if (this.#live() !== null) {
          this.#applyMode();
        }
      },
      reducedMotion: (reduced) => {
        if (this.#live() !== null) {
          this.#call((engine) => engine.setReducedMotion(reduced));
          this.#changed([]);
        }
      },
      fontsLoaded: () => this.#fontsLoaded(),
    };
  }

  /**
   * A web font finished loading, so text measures and draws differently. #528 adds the engine
   * call that clears its cache of text measurements, which goes here before the redraw.
   */
  #fontsLoaded(): void {
    this.#changed([]);
  }

  #applyMode(): void {
    const mode = resolveMode(this.#mode, this.#systemDark);
    this.#call((engine) => engine.setMode(mode));
    this.#changed([]);
  }

  /**
   * Sizes the backing store and draws at once, inside the resize observer's callback, so the
   * browser never shows a stretched frame.
   */
  #resize(cssWidth: number, cssHeight: number, deviceWidth: number, deviceHeight: number): void {
    if (this.#live() === null) {
      return;
    }
    this.#canvas.width = deviceWidth;
    this.#canvas.height = deviceHeight;
    this.#cssWidth = cssWidth;
    this.#ratio = cssWidth > 0 ? deviceWidth / cssWidth : 1;
    this.#call((engine) => engine.setSize(cssWidth, cssHeight));
    this.#dom.cancelFrame();
    this.#draw();
  }

  #draw(): void {
    const engine = this.#live();
    if (engine === null || this.#cssWidth === 0) {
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

  /** Hands input to the engine; returns whether it acted on it, so the page doesn't too. */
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
      // A listener has no caller to throw to. A fault already emitted `error`.
      const refused = asChartError(thrown);
      if (refused !== null && this.#fault === null) {
        this.#emit({ name: "error", event: refused });
      }
      return false;
    }
  }

  #addFeed<Row extends object>(schema: Schema, rows: RowsInput): { id: number; feed: Feed<Row> } {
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
    this.#nodes.set(feed, id);
    this.#feeds.set(id, feed as Feed<Bar | Point>);
    this.#coverZone(packed.time);
    this.#changed(events);
    return { id, feed };
  }

  /** A feed and a series of it in one: `addCandles` and `addLine`. */
  #addFeedSeries<Row extends object>(
    schema: Schema,
    kind: string,
    rows: RowsInput | undefined,
    options: SeriesOptions | undefined,
  ): Series & Feed<Row> {
    const { id, feed } = this.#addFeed<Row>(schema, rows ?? []);
    let series: Series;
    try {
      series = this.#addSeries(kind, id, options);
    } catch (thrown) {
      feed.remove();
      throw thrown;
    }
    const both: Series & Feed<Row> = Object.freeze({
      ...feed,
      pane: series.pane,
      remove: () => {
        series.remove();
        feed.remove();
      },
    });
    // The page's `older` events and inputs name the series it holds, not the inner feed.
    this.#nodes.set(both, id);
    this.#feeds.set(id, both as Feed<Bar | Point>);
    return both;
  }

  #addSeries(kind: string, node: number, options: SeriesOptions | undefined): Series {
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
        this.#changed([]);
      },
    });
    this.#series.set(id, series);
    this.#changed([]);
    return series;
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
    this.#changed(events);
  }

  #removeNode(id: number): void {
    const events = this.#call((engine) => engine.removeNode(id, Date.now()));
    this.#feeds.delete(id);
    this.#changed(events);
  }

  /** Sends the zone's offsets again if `time` reaches past those the engine has. */
  #coverZone(time: Float64Array): void {
    const span = timeSpan(time);
    const zone = span === null ? null : this.#zone?.cover(span.from, span.to);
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

  /** Something changed: dispatches `events` and asks for a frame. */
  #changed(events: readonly RawEvent[]): void {
    this.#dom.requestFrame();
    this.#dispatch(events);
  }

  #dispatch(events: readonly RawEvent[]): void {
    for (const raw of events) {
      const event = decodeEvent(raw, this.#handles);
      if (event !== null) {
        this.#emit(event);
      }
    }
  }

  #emit(event: ChartEvent): void {
    const handlers = this.#handlers.get(event.name);
    if (event.name === "error" && (handlers === undefined || handlers.size === 0)) {
      console.error(event.event);
      return;
    }
    for (const handler of handlers ?? []) {
      try {
        (handler as (payload: unknown) => void)(event.event);
      } catch (thrown) {
        // One page handler that throws doesn't stop the others or the chart.
        reportError(thrown);
      }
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

  /**
   * Stops the chart after a fault in the engine, such as a trap, which leaves it unusable:
   * emits `error` once, and returns the error the chart's calls throw from now on.
   */
  #stop(thrown: unknown): ChartError {
    if (this.#fault === null) {
      this.#fault = new ChartError(`the chart stopped after a fault: ${messageOf(thrown)}`);
      this.#dom.cancelFrame();
      this.#emit({ name: "error", event: this.#fault });
    }
    return this.#fault;
  }
}
