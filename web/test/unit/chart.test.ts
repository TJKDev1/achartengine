import assert from "node:assert/strict";
import { test } from "node:test";

import type { Added, Engine, LocaleFields, RawEvent, RawWarning, Reaction, SettingList } from "../../src/achart_lite.js";
import {
  checkOptions,
  LiteChart,
  mountChart,
  type ChartSetup,
  type DomBinder,
} from "../../src/chart.ts";
import type { DomTarget } from "../../src/dom.ts";
import { ChartError } from "../../src/error.ts";
import { localeFor } from "../../src/locale.ts";
import type { Mode, ThemeInput } from "../../src/types.ts";

/** An `Error` shaped like the wasm-bindgen glue's `ChartError`. */
function glueChartError(message: string): Error {
  const error = new Error(message);
  error.name = "ChartError";
  return error;
}

class FakeEngine {
  nextNodeId = 1;
  nextSeriesId = 10;
  nextPaneId = 1;
  readonly nodeSchemas = new Map<number, "bars" | "points">();
  readonly sizes: [number, number][] = [];
  readonly followed: [barWidth: number, room: number][] = [];
  readonly draws: number[] = [];
  readonly modes: string[] = [];
  readonly reducedMotions: boolean[] = [];
  readonly legends: boolean[] = [];
  readonly zones: { initialSeconds: number; times: number[]; offsets: number[] }[] = [];
  readonly removedNodes: number[] = [];
  readonly removedSeries: number[] = [];
  readonly indicators: { kind: string; input: number; settings: SettingList }[] = [];
  measureCacheClears = 0;
  freed = 0;

  onAddFeed?: ((id: number) => RawEvent[]) | undefined;
  onAddSeries?: ((kind: string, input: number, pane: number, settings: SettingList) => void) | undefined;
  onSetLocale?: ((fields: LocaleFields, pad: boolean) => void) | undefined;
  onSetMode?: ((mode: string) => void) | undefined;
  onSetReducedMotion?: ((reduced: boolean) => void) | undefined;
  onSetSize?: ((width: number, height: number) => void) | undefined;
  onSetTheme?: ((names: string[], texts: string[]) => RawWarning[]) | undefined;
  onSetRange?: ((from: number, to: number) => RawEvent[]) | undefined;
  onClearMeasureCache?: (() => void) | undefined;
  onDraw?: ((ratio: number) => RawEvent[]) | undefined;
  onPointer?: (() => Reaction) | undefined;
  onFree?: (() => void) | undefined;

  setLocale(fields: LocaleFields, padDayAndMonth: boolean): boolean {
    this.onSetLocale?.(fields, padDayAndMonth);
    return true;
  }

  setMode(mode: "light" | "dark"): RawWarning[] {
    this.onSetMode?.(mode);
    this.modes.push(mode);
    return [];
  }

  setReducedMotion(reduced: boolean): RawWarning[] {
    this.onSetReducedMotion?.(reduced);
    this.reducedMotions.push(reduced);
    return [];
  }

  setLegend(show: boolean): void {
    this.legends.push(show);
  }

  setSize(width: number, height: number): void {
    this.onSetSize?.(width, height);
    this.sizes.push([width, height]);
  }

  setZone(initialSeconds: number, times: Float64Array, offsets: Float64Array): boolean {
    this.zones.push({ initialSeconds, times: [...times], offsets: [...offsets] });
    return true;
  }

  setTheme(names: string[], texts: string[]): RawWarning[] {
    return this.onSetTheme ? this.onSetTheme(names, texts) : [];
  }

  addFeed(schema: "bars" | "points", _time: Float64Array, _values: Float64Array, _now: number): Added {
    const id = this.nextNodeId++;
    this.nodeSchemas.set(id, schema);
    const events = this.onAddFeed ? this.onAddFeed(id) : [];
    return [id, events];
  }

  columns(node: number): string[] {
    return this.nodeSchemas.get(node) === "bars"
      ? ["time", "open", "high", "low", "close", "volume"]
      : ["time", "value"];
  }

  addIndicator(kind: string, input: number, settings: SettingList, _now: number): Added {
    const id = this.nextNodeId++;
    this.indicators.push({ kind, input, settings });
    return [id, []];
  }

  addSeries(kind: string, input: number, pane: number, settings: SettingList): number {
    this.onAddSeries?.(kind, input, pane, settings);
    return this.nextSeriesId++;
  }

  addPane(_height: number): number {
    return this.nextPaneId++;
  }

  removeNode(node: number, _now: number): RawEvent[] {
    this.removedNodes.push(node);
    return [];
  }

  removeSeries(series: number): void {
    this.removedSeries.push(series);
  }

  setRange(from: number, to: number): RawEvent[] {
    return this.onSetRange ? this.onSetRange(from, to) : [];
  }

  follow(barWidth: number, room: number): RawEvent[] {
    this.followed.push([barWidth, room]);
    return [];
  }

  showAll(): RawEvent[] {
    return [];
  }

  pointer(): Reaction {
    return this.onPointer ? this.onPointer() : [false, []];
  }

  touch(): Reaction {
    return [false, []];
  }

  wheel(): Reaction {
    return [false, []];
  }

  key(): Reaction {
    return [false, []];
  }

  clearMeasureCache(): void {
    this.measureCacheClears += 1;
    this.onClearMeasureCache?.();
  }

  draw(_context: CanvasRenderingContext2D, ratio: number): RawEvent[] {
    this.draws.push(ratio);
    return this.onDraw ? this.onDraw(ratio) : [];
  }

  free(): void {
    this.freed += 1;
    this.onFree?.();
  }
}

interface FakeCanvas {
  width: number;
  height: number;
  widthWrites: number;
  heightWrites: number;
  removed: number;
  remove(): void;
}

function createFakeCanvas(): FakeCanvas {
  let width = 300;
  let height = 150;
  const canvas: FakeCanvas = {
    widthWrites: 0,
    heightWrites: 0,
    removed: 0,
    get width() {
      return width;
    },
    set width(value: number) {
      width = value;
      canvas.widthWrites += 1;
    },
    get height() {
      return height;
    },
    set height(value: number) {
      height = value;
      canvas.heightWrites += 1;
    },
    remove() {
      canvas.removed += 1;
    },
  };
  return canvas;
}

interface FakeDom {
  target: DomTarget | null;
  framesRequested: number;
  framesCancelled: number;
  detached: number;
  binder: DomBinder;
}

function createFakeDom(initial: { dark?: boolean; reduced?: boolean } = {}): FakeDom {
  const dom: FakeDom = {
    target: null,
    framesRequested: 0,
    framesCancelled: 0,
    detached: 0,
    binder(_canvas, target) {
      dom.target = target;
      return {
        dark: initial.dark ?? false,
        reduced: initial.reduced ?? false,
        requestFrame() {
          dom.framesRequested += 1;
        },
        cancelFrame() {
          dom.framesCancelled += 1;
        },
        detach() {
          dom.detached += 1;
        },
      };
    },
  };
  return dom;
}

interface HarnessOptions {
  mode?: Mode;
  timeZone?: "local" | "utc";
  legend?: boolean;
  dark?: boolean;
  reduced?: boolean;
  engine?: FakeEngine;
  dom?: FakeDom;
  bind?: DomBinder;
}

function createHarness(options: HarnessOptions = {}) {
  const engine = options.engine ?? new FakeEngine();
  const canvas = createFakeCanvas();
  const dom = options.dom ?? createFakeDom({ dark: options.dark ?? false, reduced: options.reduced ?? false });
  const setup: ChartSetup = {
    engine: engine as unknown as Engine,
    canvas: canvas as unknown as HTMLCanvasElement,
    context: {} as CanvasRenderingContext2D,
    locale: localeFor("en-US"),
    timeZone: options.timeZone ?? "utc",
    mode: options.mode ?? "system",
    wheel: "focused",
    legend: options.legend ?? true,
    layout: null,
    bind: options.bind ?? dom.binder,
  };
  const chart = new LiteChart(setup);
  return { chart, engine, canvas, dom, setup };
}

test("addCandles and addLine map crosshair, older and indicator inputs to the returned handle", () => {
  const engine = new FakeEngine();
  engine.onAddFeed = (id) => [["older", id, 1000]];
  const { chart, dom } = createHarness({ engine });

  const olderEvents: { feed: unknown; before: number }[] = [];
  chart.on("older", (event) => olderEvents.push(event));

  const candles = chart.addCandles([{ time: 1000, open: 1, high: 3, low: 0.5, close: 2 }]);
  const line = chart.addLine([{ time: 1000, value: 42 }]);

  assert.equal(olderEvents.length, 2, "both addCandles and addLine emit older");
  assert.equal(olderEvents[0]?.feed, candles, "older event names the candles handle");
  assert.equal(olderEvents[1]?.feed, line, "older event names the line handle");

  const crosshairs: ({ time: number; values: Map<unknown, number | null> } | null)[] = [];
  chart.on("crosshair", (event) => crosshairs.push(event));
  engine.onPointer = () => [
    true,
    [
      [
        "crosshair",
        1000,
        [
          [10, 2],
          [11, 42],
        ],
      ],
    ],
  ];
  dom.target?.pointer("move", 0, 50, 50, 0);

  assert.equal(crosshairs.length, 1, "one crosshair event");
  assert.equal(crosshairs[0]?.values.get(candles), 2, "crosshair.values.get(candles) returns its value");
  assert.equal(crosshairs[0]?.values.get(line), 42, "crosshair.values.get(line) returns its value");

  chart.addIndicator("sma", candles, { column: "close", period: 5 });
  assert.equal(engine.indicators[0]?.input, 1, "candles handle resolves to its feed node id");
});

test("addCandles rolls back its feed without emitting events or requesting a frame if addSeries fails", () => {
  const engine = new FakeEngine();
  engine.onAddFeed = (id) => [["older", id, 1000]];
  engine.onAddSeries = () => {
    throw glueChartError("bad series option");
  };
  const { chart, dom } = createHarness({ engine });

  let olderCount = 0;
  chart.on("older", () => {
    olderCount += 1;
  });

  assert.throws(
    () => chart.addCandles([{ time: 1000, open: 1, high: 2, low: 1, close: 2 }]),
    ChartError,
    "addSeries refusal surfaces as ChartError",
  );
  assert.deepEqual(engine.removedNodes, [1], "orphan feed is removed");
  assert.equal(olderCount, 0, "older event isn't emitted on rollback");
  assert.equal(dom.framesRequested, 0, "no frame is requested on rollback");

  // Also check rollback on an invalid foreign pane before hitting the engine's addSeries.
  engine.onAddSeries = undefined;
  assert.throws(
    () => chart.addLine([{ time: 1000, value: 5 }], { pane: { id: 99 } }),
    ChartError,
    "foreign pane is refused",
  );
  assert.deepEqual(engine.removedNodes, [1, 2], "foreign-pane failure also removes orphan feed");
  assert.equal(olderCount, 0, "still no older event");
  assert.equal(dom.framesRequested, 0, "still no frame requested");
});

test("resize uses backing-aligned logical sizes, skips unchanged sizes, and skips zero-sized draws", () => {
  const { engine, canvas, dom } = createHarness();
  assert.ok(dom.target !== null);

  // Fractional DPR: device 150x76 at ratio 1.5 -> logical 150/1.5 x 76/1.5, drawn at ratio 1.5.
  dom.target.resize(100.3, 50.3, 150, 76, 1.5);
  assert.equal(canvas.width, 150, "backing width");
  assert.equal(canvas.height, 76, "backing height");
  assert.deepEqual(engine.sizes, [[150 / 1.5, 76 / 1.5]], "backing-aligned logical size");
  assert.deepEqual(engine.draws, [1.5], "draw receives devicePixelRatio, not device/css");
  assert.equal(canvas.widthWrites, 1, "canvas.width set once");
  assert.equal(canvas.heightWrites, 1, "canvas.height set once");

  // Unchanged (deviceWidth, deviceHeight, ratio) skips clearing canvas and redrawing.
  dom.target.resize(100.4, 50.2, 150, 76, 1.5);
  assert.equal(canvas.widthWrites, 1, "unchanged resize skips canvas.width write");
  assert.equal(canvas.heightWrites, 1, "unchanged resize skips canvas.height write");
  assert.equal(engine.sizes.length, 1, "unchanged resize skips setSize");
  assert.equal(engine.draws.length, 1, "unchanged resize skips draw");

  // Zero-height and zero-width resize skip drawing, and frame() skips too.
  dom.target.resize(100, 0, 100, 0, 1);
  assert.equal(engine.sizes.length, 2, "zero-height updates engine size");
  assert.equal(engine.draws.length, 1, "zero-height doesn't draw");
  dom.target.frame();
  assert.equal(engine.draws.length, 1, "frame() skips zero-height canvas");

  dom.target.resize(0, 100, 0, 100, 1);
  assert.equal(engine.draws.length, 1, "zero-width doesn't draw");
  dom.target.frame();
  assert.equal(engine.draws.length, 1, "frame() skips zero-width canvas");
});

test("destroy is idempotent, detaches DOM, guards post-destroy calls and stops in-flight dispatch", () => {
  const { chart, engine, canvas, dom } = createHarness();

  const seen: string[] = [];
  chart.on("range", () => {
    seen.push("range-1");
    chart.destroy();
  });
  chart.on("range", () => {
    seen.push("range-2");
  });
  chart.on("crosshair", () => {
    seen.push("crosshair");
  });

  engine.onSetRange = () => [
    ["range", 100, 200],
    ["crosshair", null],
  ];
  chart.setRange({ from: 100, to: 200 });

  assert.deepEqual(seen, ["range-1"], "destroy during dispatch stops remaining handlers and events");
  assert.equal(dom.detached, 1, "DOM detached once");
  assert.equal(engine.freed, 1, "engine freed once");
  assert.equal(canvas.removed, 1, "canvas removed once");

  // Calling destroy() again does nothing.
  chart.destroy();
  assert.equal(dom.detached, 1, "second destroy doesn't detach again");
  assert.equal(engine.freed, 1, "second destroy doesn't free again");
  assert.equal(canvas.removed, 1, "second destroy doesn't remove canvas again");

  // Post-destroy methods, including on(), throw ChartError("the chart was destroyed").
  const calls: { name: string; run: () => unknown }[] = [
    { name: "on", run: () => chart.on("range", () => {}) },
    { name: "setMode", run: () => chart.setMode("dark") },
    { name: "setRange", run: () => chart.setRange(null) },
    { name: "setTheme", run: () => chart.setTheme('base = "default"\n') },
    { name: "addPane", run: () => chart.addPane() },
    { name: "addBars", run: () => chart.addBars() },
  ];
  for (const { name, run } of calls) {
    assert.throws(
      run,
      (thrown: unknown) =>
        thrown instanceof ChartError && thrown.message === "the chart was destroyed",
      `${name} after destroy`,
    );
  }
});

test("a fault in draw, resize or media listeners detaches DOM, emits error once and doesn't throw uncaught", () => {
  const triggerCases: { name: string; trigger: (engine: FakeEngine, dom: FakeDom) => void }[] = [
    {
      name: "draw trap",
      trigger: (engine, dom) => {
        engine.onDraw = () => {
          throw new WebAssembly.RuntimeError("unreachable");
        };
        dom.target?.resize(200, 100, 200, 100, 1);
      },
    },
    {
      name: "resize setSize trap",
      trigger: (engine, dom) => {
        engine.onSetSize = () => {
          throw new WebAssembly.RuntimeError("unreachable");
        };
        dom.target?.resize(200, 100, 200, 100, 1);
      },
    },
    {
      name: "colorScheme setMode trap",
      trigger: (engine, dom) => {
        engine.onSetMode = () => {
          throw new WebAssembly.RuntimeError("unreachable");
        };
        dom.target?.colorScheme(true);
      },
    },
    {
      name: "reducedMotion trap",
      trigger: (engine, dom) => {
        engine.onSetReducedMotion = () => {
          throw new WebAssembly.RuntimeError("unreachable");
        };
        dom.target?.reducedMotion(true);
      },
    },
    {
      name: "pointer trap",
      trigger: (engine, dom) => {
        engine.onPointer = () => {
          throw new WebAssembly.RuntimeError("unreachable");
        };
        dom.target?.pointer("move", 0, 10, 10, 0);
      },
    },
    {
      name: "fontsLoaded trap",
      trigger: (engine, dom) => {
        engine.onClearMeasureCache = () => {
          throw new WebAssembly.RuntimeError("unreachable");
        };
        dom.target?.fontsLoaded();
      },
    },
  ];

  for (const { name, trigger } of triggerCases) {
    const { chart, engine, canvas, dom } = createHarness({ mode: "system" });
    const errors: ChartError[] = [];
    chart.on("error", (error) => errors.push(error));

    assert.doesNotThrow(() => trigger(engine, dom), `${name}: no uncaught throw in listener`);
    assert.equal(dom.detached, 1, `${name}: DOM detached on fault`);
    assert.equal(errors.length, 1, `${name}: error emitted once`);
    assert.ok(errors[0] instanceof ChartError, `${name}: error is a ChartError`);
    assert.throws(() => chart.addPane(), ChartError, `${name}: subsequent calls throw fault error`);
    assert.equal(errors.length, 1, `${name}: fault error isn't emitted a second time`);

    // destroy() after a fault stays idempotent, doesn't double-detach, removes canvas and handles a failing free().
    engine.onFree = () => {
      throw new Error("recursive use of an object");
    };
    assert.doesNotThrow(() => chart.destroy(), `${name}: destroy after fault doesn't throw`);
    assert.equal(dom.detached, 1, `${name}: destroy doesn't detach a second time`);
    assert.equal(canvas.removed, 1, `${name}: destroy still removes canvas`);
    assert.equal(engine.freed, 1, `${name}: destroy attempts engine.free()`);
    chart.destroy();
    assert.equal(canvas.removed, 1, `${name}: second destroy is a no-op`);
  }
});

test("a refused ChartError in a DOM listener emits error without stopping the chart", () => {
  const { chart, engine, dom } = createHarness({ mode: "system" });
  const errors: ChartError[] = [];
  chart.on("error", (error) => errors.push(error));

  engine.onSetMode = () => {
    throw glueChartError("theme forbids mode change");
  };
  assert.doesNotThrow(() => dom.target?.colorScheme(true), "listener doesn't throw uncaught");
  assert.equal(errors.length, 1, "emits error");
  assert.equal(dom.detached, 0, "chart stays attached");

  engine.onSetMode = undefined;
  assert.doesNotThrow(() => chart.addPane(), "chart remains usable after non-fatal ChartError");
});

test("initial media preferences apply in constructor, and colorScheme only rebuilds theme in system mode", () => {
  const { chart, engine, dom } = createHarness({ mode: "light", dark: true, reduced: true });
  assert.deepEqual(engine.modes, ["light"], "initial light mode applied in constructor");
  assert.deepEqual(engine.reducedMotions, [true], "initial reducedMotion applied in constructor");
  assert.deepEqual(engine.legends, [true], "default legend=true applied in constructor");
  assert.equal(dom.framesRequested, 0, "constructor doesn't schedule a redundant frame");

  const hidden = createHarness({ legend: false });
  assert.deepEqual(hidden.engine.legends, [false], "legend=false applied in constructor");

  // colorScheme changes while mode is explicit "light" -> no setMode call, no frame requested.
  dom.target?.colorScheme(false);
  assert.deepEqual(engine.modes, ["light"], "explicit light mode ignores colorScheme updates");
  assert.equal(dom.framesRequested, 0, "no frame requested");

  // Switching to "system" uses the updated systemDark value (false -> light), then dark updates live.
  chart.setMode("system");
  assert.deepEqual(engine.modes, ["light", "light"], "system mode picks up updated light scheme");
  dom.target?.colorScheme(true);
  assert.deepEqual(engine.modes, ["light", "light", "dark"], "system mode reacts live to colorScheme");
});

test("fontsLoaded clears the measure cache before scheduling a redraw and skips destroyed charts", () => {
  const order: string[] = [];
  const engine = new FakeEngine();
  engine.onClearMeasureCache = () => {
    order.push("clearMeasureCache");
  };
  let target: DomTarget | null = null;
  const bind: DomBinder = (_canvas, givenTarget) => {
    target = givenTarget;
    return {
      dark: false,
      reduced: false,
      requestFrame() {
        order.push("requestFrame");
      },
      cancelFrame() {},
      detach() {},
    };
  };
  const { chart } = createHarness({ engine, bind });
  assert.ok(target !== null, "DOM target bound");

  (target as DomTarget).fontsLoaded();
  assert.deepEqual(
    order,
    ["clearMeasureCache", "requestFrame"],
    "clears cached measurements before requesting a redraw",
  );
  assert.equal(engine.measureCacheClears, 1, "cleared once");

  chart.destroy();
  (target as DomTarget).fontsLoaded();
  assert.deepEqual(
    order,
    ["clearMeasureCache", "requestFrame"],
    "destroyed chart ignores fontsLoaded",
  );
  assert.equal(engine.measureCacheClears, 1, "still cleared once after destroy");
});

test("setRange covers local time zone offsets for the requested span", () => {
  const { chart, engine } = createHarness({ timeZone: "local" });
  const from = Date.UTC(2024, 0, 1);
  const to = Date.UTC(2024, 6, 1);
  chart.setRange({ from, to });
  assert.equal(engine.zones.length, 1, "setRange probes local zone for [from, to]");
  // Calling within the already-covered margin doesn't probe again.
  chart.setRange({ from: Date.UTC(2024, 1, 1), to: Date.UTC(2024, 5, 1) });
  assert.equal(engine.zones.length, 1, "within covered range skips re-probing");
  // Farther range triggers a fresh setZone.
  chart.setRange({ from: Date.UTC(2019, 0, 1), to: Date.UTC(2019, 6, 1) });
  assert.equal(engine.zones.length, 2, "outside covered range probes again");
});

test("setRange follows the newest rows for a bar width, and takes a range event back", () => {
  const { chart, engine } = createHarness();
  chart.setRange({ barWidth: 7.5 });
  chart.setRange({ barWidth: 7.5, room: 0 });
  chart.setRange({ from: 100, to: 200, barWidth: 9, room: 2 });
  assert.deepEqual(engine.followed, [
    [7.5, 4],
    [7.5, 0],
    [9, 2],
  ]);
});

test("setRange reads only the fields of the kind of range it was given", () => {
  const { chart, engine } = createHarness({ timeZone: "local" });
  const times: [number, number][] = [];
  engine.onSetRange = (from, to) => {
    times.push([from, to]);
    return [];
  };
  // Times that a view which follows ignores mustn't reach the time zone either.
  const both = { from: Number.NaN, to: Number.NaN, barWidth: 7.5 };
  chart.setRange(both);
  assert.equal(engine.zones.length, 0, "no time zone to cover");
  const noWidth = { from: 100, to: 200, barWidth: undefined };
  chart.setRange(noWidth as unknown as { from: number; to: number });
  assert.deepEqual(times, [[100, 200]], "a bar width of undefined is none");
});

test("setRange refuses what isn't a range and the chart goes on", () => {
  const { chart, engine } = createHarness();
  for (const given of ["all", 5, undefined]) {
    assert.throws(
      () => chart.setRange(given as unknown as null),
      (thrown: unknown) =>
        thrown instanceof ChartError && thrown.message === `a range is an object or null, not ${given}`,
    );
  }
  chart.setRange({ barWidth: 7.5 });
  assert.equal(engine.followed.length, 1, "it still takes calls");
});

test("checkOptions validates engine, mode, timeZone, wheel and legend upfront", () => {
  assert.deepEqual(
    checkOptions({}),
    { mode: "system", timeZone: "local", wheel: "focused", legend: true },
    "defaults",
  );
  assert.deepEqual(
    checkOptions({ legend: false }),
    { mode: "system", timeZone: "local", wheel: "focused", legend: false },
    "legend: false",
  );
  assert.deepEqual(
    checkOptions({ legend: true }),
    { mode: "system", timeZone: "local", wheel: "focused", legend: true },
    "legend: true",
  );
  assert.throws(() => checkOptions({ engine: "full" }), ChartError, "full engine");
  assert.throws(() => checkOptions({ engine: "other" as "lite" }), ChartError, "bad engine");
  assert.throws(() => checkOptions({ mode: "auto" as Mode }), ChartError, "bad mode");
  assert.throws(() => checkOptions({ timeZone: "EST" as "utc" }), ChartError, "bad timeZone");
  assert.throws(() => checkOptions({ wheel: "sometimes" as "focused" }), ChartError, "bad wheel");
  assert.throws(() => checkOptions({ legend: "false" as unknown as boolean }), ChartError, "string legend");
  assert.throws(() => checkOptions({ legend: 0 as unknown as boolean }), ChartError, "number legend");
  assert.throws(() => checkOptions({ legend: null as unknown as boolean }), ChartError, "null legend");
});

test("mountChart cleans up engine, canvas and listeners if construction or setTheme fails", () => {
  const makeSetup = (engine: FakeEngine, dom: FakeDom, bind?: DomBinder) => {
    const canvas = createFakeCanvas();
    const setup: ChartSetup = {
      engine: engine as unknown as Engine,
      canvas: canvas as unknown as HTMLCanvasElement,
      context: {} as CanvasRenderingContext2D,
      locale: localeFor("en-US"),
      timeZone: "utc",
      mode: "system",
      wheel: "focused",
      legend: true,
      layout: null,
      bind: bind ?? dom.binder,
    };
    return { setup, canvas };
  };

  // Failure in constructor before bind (setLocale).
  {
    const engine = new FakeEngine();
    engine.onSetLocale = () => {
      throw glueChartError("bad locale");
    };
    const dom = createFakeDom();
    const { setup, canvas } = makeSetup(engine, dom);
    assert.throws(() => mountChart(setup, undefined), ChartError, "setLocale failure");
    assert.equal(dom.detached, 0, "bind never ran");
    assert.equal(engine.freed, 1, "engine freed on setLocale failure");
    assert.equal(canvas.removed, 1, "canvas removed on setLocale failure");
  }

  // Failure in constructor after bind (setMode).
  {
    const engine = new FakeEngine();
    engine.onSetMode = () => {
      throw glueChartError("bad mode");
    };
    const dom = createFakeDom();
    const { setup, canvas } = makeSetup(engine, dom);
    assert.throws(() => mountChart(setup, undefined), ChartError, "setMode failure after bind");
    assert.equal(dom.detached, 1, "DOM detached on constructor failure after bind");
    assert.equal(engine.freed, 1, "engine freed");
    assert.equal(canvas.removed, 1, "canvas removed");
  }

  // Failure in bind itself.
  {
    const engine = new FakeEngine();
    const dom = createFakeDom();
    const { setup, canvas } = makeSetup(engine, dom, () => {
      throw new Error("ResizeObserver missing");
    });
    assert.throws(() => mountChart(setup, undefined), /ResizeObserver missing/, "bind failure");
    assert.equal(engine.freed, 1, "engine freed on bind failure");
    assert.equal(canvas.removed, 1, "canvas removed on bind failure");
  }

  // Failure in setTheme after LiteChart was constructed.
  {
    const engine = new FakeEngine();
    engine.onSetTheme = () => {
      throw glueChartError("unknown base theme");
    };
    const dom = createFakeDom();
    const { setup, canvas } = makeSetup(engine, dom);
    assert.throws(() => mountChart(setup, 'base = "nope"\n' as ThemeInput), ChartError, "setTheme failure");
    assert.equal(dom.detached, 1, "DOM detached on setTheme failure");
    assert.equal(engine.freed, 1, "engine freed on setTheme failure");
    assert.equal(canvas.removed, 1, "canvas removed on setTheme failure");
  }
});
