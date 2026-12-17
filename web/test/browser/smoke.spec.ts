// Headless browser smoke tests for the lite web build (ADR 0068, #348).
// Runs across Chromium, Firefox and WebKit at device scale factor 2 against the built ESM
// package and `.wasm` served from a local `node:http` static server.

import { expect, test, type Page } from "@playwright/test";

import type { Bar, CandleSeries, Chart, ChartOptions } from "../../dist/index.js";
import { startServer, type StaticServer } from "./server.mjs";

const FIXTURE_PATH = "/test/browser/fixture.html";

// Built-in light theme tokens from `crates/achart-draw/src/theme/base.rs`.
const LIGHT_BACKGROUND: readonly [number, number, number, number] = [255, 255, 255, 255];
const LIGHT_COLOR_UP: readonly [number, number, number, number] = [8, 128, 111, 255];
const DARK_BACKGROUND: readonly [number, number, number, number] = [19, 23, 34, 255];

interface SmokeHandle {
  readonly chart: Chart;
  readonly candles: CandleSeries;
  readonly container: HTMLDivElement;
  readonly canvas: HTMLCanvasElement;
  readonly bars: readonly Bar[];
  readonly nextFrames: (count: number) => Promise<void>;
}

interface WheelCheck {
  readonly ranges: ({ from: number; to: number } | null)[];
  readonly wheelPrevented: boolean[];
}

declare global {
  interface Window {
    __smoke?: SmokeHandle;
    __wheelCheck?: WheelCheck;
  }
}

let server: StaticServer | undefined;

test.beforeAll(async () => {
  server = await startServer();
});

test.afterAll(async () => {
  await server?.close();
});

function fixtureUrl(): string {
  if (server === undefined) {
    throw new Error("static server was not started");
  }
  return `${server.url}${FIXTURE_PATH}`;
}

interface PageErrors {
  readonly consoleErrors: string[];
  readonly pageErrors: string[];
}

function trackErrors(page: Page): PageErrors {
  const consoleErrors: string[] = [];
  const pageErrors: string[] = [];
  page.on("console", (message) => {
    if (message.type() === "error") {
      consoleErrors.push(message.text());
    }
  });
  page.on("pageerror", (error) => {
    pageErrors.push(String(error));
  });
  return { consoleErrors, pageErrors };
}

function expectPixelNear(
  actual: readonly number[],
  expected: readonly [number, number, number, number],
  tolerance = 2,
): void {
  expect(actual).toHaveLength(4);
  for (let channel = 0; channel < 4; channel++) {
    const got = actual[channel];
    const want = expected[channel];
    expect(got).toBeDefined();
    expect(want).toBeDefined();
    expect(Math.abs((got ?? 0) - (want ?? 0))).toBeLessThanOrEqual(tolerance);
  }
}

async function nextFrames(page: Page, count: number): Promise<void> {
  await page.evaluate(async (frames) => {
    const smoke = window.__smoke;
    if (smoke === undefined) {
      throw new Error("chart is not mounted");
    }
    await smoke.nextFrames(frames);
  }, count);
}

async function readPixel(page: Page, x: number, y: number): Promise<number[]> {
  return page.evaluate(
    ([px, py]) => {
      const smoke = window.__smoke;
      if (smoke === undefined) {
        throw new Error("chart is not mounted");
      }
      const ctx = smoke.canvas.getContext("2d");
      if (ctx === null) {
        throw new Error("canvas has no 2d context");
      }
      return Array.from(ctx.getImageData(px, py, 1, 1).data);
    },
    [x, y] as const,
  );
}

async function countNonBackgroundPixels(
  page: Page,
  background: readonly [number, number, number, number] = LIGHT_BACKGROUND,
): Promise<number> {
  return page.evaluate(([r, g, b, a]) => {
    const smoke = window.__smoke;
    if (smoke === undefined) {
      throw new Error("chart is not mounted");
    }
    const ctx = smoke.canvas.getContext("2d");
    if (ctx === null) {
      throw new Error("canvas has no 2d context");
    }
    const pixels = ctx.getImageData(0, 0, smoke.canvas.width, smoke.canvas.height).data;
    let nonBackground = 0;
    for (let i = 0; i < pixels.length; i += 4) {
      if (
        pixels[i] !== r ||
        pixels[i + 1] !== g ||
        pixels[i + 2] !== b ||
        pixels[i + 3] !== a
      ) {
        nonBackground += 1;
      }
    }
    return nonBackground;
  }, background);
}

interface TimingSummary {
  readonly count: number;
  readonly slowestMs: number;
  readonly p95Ms: number;
  readonly medianMs: number;
  readonly meanMs: number;
  readonly allFinite: boolean;
}

function summarizeTimings(samples: readonly number[]): TimingSummary {
  const sorted = [...samples].sort((a, b) => a - b);
  const slowestMs = sorted.at(-1) ?? 0;
  const medianMs = sorted[Math.floor(sorted.length / 2)] ?? 0;
  const p95Ms = sorted[Math.min(sorted.length - 1, Math.floor(sorted.length * 0.95))] ?? 0;
  const meanMs =
    samples.length > 0 ? samples.reduce((sum, ms) => sum + ms, 0) / samples.length : 0;
  return {
    count: samples.length,
    slowestMs,
    p95Ms,
    medianMs,
    meanMs,
    allFinite: samples.every((ms) => Number.isFinite(ms) && ms >= 0),
  };
}

/**
 * Mounts a 500-bar candle chart with a 20-bar SMA inside `#chart` on the fixture page and
 * exposes `window.__smoke` for the test to drive.
 */
async function mountStandardChart(page: Page, options: ChartOptions = {}): Promise<void> {
  await page.goto(fixtureUrl());
  await page.evaluate(
    async ({ moduleUrl, chartOptions }) => {
      type WebModule = typeof import("../../dist/index.js");
      const mod = (await import(moduleUrl)) as WebModule;
      const container = document.getElementById("chart");
      if (!(container instanceof HTMLDivElement)) {
        throw new Error("fixture has no #chart");
      }

      const dayMs = 24 * 60 * 60 * 1000;
      const firstTime = Date.UTC(2023, 0, 1);
      const bars: Bar[] = [];

      // Bars 0..496 hover around 100 so the 20-bar SMA stays well below bar 498's upper body.
      for (let i = 0; i < 497; i++) {
        const wave = (i % 7) - 3;
        const open = 100 + wave * 0.5;
        const close = open + (i % 2 === 0 ? 1.5 : -1.0);
        bars.push({
          time: firstTime + i * dayMs,
          open,
          high: Math.max(open, close) + 1.5,
          low: Math.min(open, close) - 1.5,
          close,
          volume: 1000 + (i % 5) * 200,
        });
      }
      // Bar 498 is a wide, tall bullish candle flanked by bars 497 and 499 so zooming to
      // [497, 499] places its interior cleanly at the center of the plot.
      bars.push(
        { time: firstTime + 497 * dayMs, open: 100, high: 103, low: 99, close: 102, volume: 1200 },
        { time: firstTime + 498 * dayMs, open: 110, high: 205, low: 108, close: 200, volume: 5000 },
        { time: firstTime + 499 * dayMs, open: 195, high: 204, low: 192, close: 198, volume: 1800 },
      );

      const chart = await mod.createChart(container, {
        mode: "light",
        timeZone: "utc",
        locale: "en-US",
        label: "Smoke chart",
        ...chartOptions,
      });
      const candles = chart.addCandles(bars);
      const sma = chart.addIndicator("sma", candles, { column: "close", period: 20 });
      chart.addSeries("line", sma);

      const canvas = container.querySelector("canvas");
      if (!(canvas instanceof HTMLCanvasElement)) {
        throw new Error("createChart did not append a canvas");
      }

      const waitFrames = (count: number): Promise<void> =>
        new Promise((resolve) => {
          let remaining = count;
          const step = (): void => {
            remaining -= 1;
            if (remaining <= 0) {
              resolve();
            } else {
              requestAnimationFrame(step);
            }
          };
          requestAnimationFrame(step);
        });

      await waitFrames(3);

      window.__smoke = { chart, candles, container, canvas, bars, nextFrames: waitFrames };
    },
    { moduleUrl: "/dist/index.js", chartOptions: options },
  );
}

test("500 bars + SMA loads with zero errors and 2x backing store", async ({ page }) => {
  const errors = trackErrors(page);
  await mountStandardChart(page);

  const metrics = await page.evaluate(() => {
    const smoke = window.__smoke;
    if (smoke === undefined) {
      throw new Error("chart is not mounted");
    }
    return {
      dpr: window.devicePixelRatio,
      cssWidth: smoke.container.clientWidth,
      cssHeight: smoke.container.clientHeight,
      backingWidth: smoke.canvas.width,
      backingHeight: smoke.canvas.height,
    };
  });
  const nonBackground = await countNonBackgroundPixels(page);

  expect(metrics.dpr).toBe(2);
  expect(metrics.cssWidth).toBe(800);
  expect(metrics.cssHeight).toBe(480);
  expect(metrics.backingWidth).toBe(metrics.cssWidth * 2);
  expect(metrics.backingHeight).toBe(metrics.cssHeight * 2);
  expect(nonBackground).toBeGreaterThan(1000);
  expect(errors.consoleErrors).toEqual([]);
  expect(errors.pageErrors).toEqual([]);
});

test("known bullish candle body renders in color.up", async ({ page }) => {
  const errors = trackErrors(page);
  await mountStandardChart(page);

  await page.evaluate(() => {
    const smoke = window.__smoke;
    if (smoke === undefined) {
      throw new Error("chart is not mounted");
    }
    const from = smoke.bars[497]?.time;
    const to = smoke.bars[499]?.time;
    if (from === undefined || to === undefined) {
      throw new Error("missing target candle timestamps");
    }
    smoke.chart.setRange({ from, to });
  });
  await nextFrames(page, 3);

  // Container is 800x480 CSS px (1600x960 device px). With [497, 499] in view, bar 498 sits at
  // the plot's horizontal midpoint (~365 CSS px, accounting for the right price axis) and its
  // body spans [110, 200] across the pane height; the 20-bar SMA stays near ~106 below it.
  const pixel = await readPixel(page, 730, 420);

  expectPixelNear(pixel, LIGHT_COLOR_UP);
  expect(errors.consoleErrors).toEqual([]);
  expect(errors.pageErrors).toEqual([]);
});

test("wheel emits range when focused and leaves unfocused scroll alone", async ({ page }) => {
  const errors = trackErrors(page);
  await mountStandardChart(page);

  await page.evaluate(() => {
    const smoke = window.__smoke;
    if (smoke === undefined) {
      throw new Error("chart is not mounted");
    }
    const ranges: ({ from: number; to: number } | null)[] = [];
    const wheelPrevented: boolean[] = [];
    smoke.chart.on("range", (range) => {
      ranges.push(range);
    });
    window.addEventListener("wheel", (event) => {
      wheelPrevented.push(event.defaultPrevented);
    });
    window.__wheelCheck = { ranges, wheelPrevented };
  });

  // Unfocused wheel: the default `wheel: "focused"` policy must not hijack scroll or emit range.
  await page.mouse.move(350, 220);
  await page.mouse.wheel(0, -120);

  await expect
    .poll(() => page.evaluate(() => window.__wheelCheck?.wheelPrevented.length ?? 0))
    .toBeGreaterThan(0);
  await nextFrames(page, 2);

  const beforeFocus = await page.evaluate(() => {
    const check = window.__wheelCheck;
    if (check === undefined) {
      throw new Error("wheel check was not installed");
    }
    return {
      activeTag: document.activeElement?.tagName ?? null,
      rangeCount: check.ranges.length,
      prevented: [...check.wheelPrevented],
    };
  });
  expect(beforeFocus.activeTag).not.toBe("CANVAS");
  expect(beforeFocus.rangeCount).toBe(0);
  expect(beforeFocus.prevented.length).toBeGreaterThan(0);
  expect(beforeFocus.prevented.every((prevented) => !prevented)).toBe(true);

  // Focus the canvas and send a wheel event: the chart takes the wheel and emits `range`.
  await page.locator("#chart canvas").focus();
  await page.mouse.move(350, 220);
  await page.mouse.wheel(0, -120);

  await expect
    .poll(() => page.evaluate(() => window.__wheelCheck?.ranges.length ?? 0))
    .toBeGreaterThan(0);

  const afterFocus = await page.evaluate(() => {
    const check = window.__wheelCheck;
    if (check === undefined) {
      throw new Error("wheel check was not installed");
    }
    return {
      lastRange: check.ranges.at(-1) ?? null,
      lastPrevented: check.wheelPrevented.at(-1) ?? false,
    };
  });
  expect(afterFocus.lastRange).not.toBeNull();
  expect(afterFocus.lastRange?.from).toBeLessThan(afterFocus.lastRange?.to ?? -Infinity);
  expect(afterFocus.lastPrevented).toBe(true);
  expect(errors.consoleErrors).toEqual([]);
  expect(errors.pageErrors).toEqual([]);
});

test("resizing the container redraws at the new backing size", async ({ page }) => {
  const errors = trackErrors(page);
  await mountStandardChart(page);

  await page.evaluate(() => {
    const smoke = window.__smoke;
    if (smoke === undefined) {
      throw new Error("chart is not mounted");
    }
    smoke.container.style.width = "500px";
    smoke.container.style.height = "300px";
  });

  await expect
    .poll(() =>
      page.evaluate(() => {
        const smoke = window.__smoke;
        if (smoke === undefined) {
          throw new Error("chart is not mounted");
        }
        return [smoke.canvas.width, smoke.canvas.height];
      }),
    )
    .toEqual([1000, 600]);

  await nextFrames(page, 2);
  const corner = await readPixel(page, 2, 2);
  const nonBackground = await countNonBackgroundPixels(page);

  // Setting canvas.width/height clears to transparent black; an opaque background and drawn
  // content confirm the chart redrew at the new backing size.
  expectPixelNear(corner, LIGHT_BACKGROUND);
  expect(nonBackground).toBeGreaterThan(500);
  expect(errors.consoleErrors).toEqual([]);
  expect(errors.pageErrors).toEqual([]);
});

test("setTheme changes the canvas background pixel", async ({ page }) => {
  const errors = trackErrors(page);
  await mountStandardChart(page);

  const before = await readPixel(page, 2, 2);
  const warnings = await page.evaluate(() => {
    const smoke = window.__smoke;
    if (smoke === undefined) {
      throw new Error("chart is not mounted");
    }
    return smoke.chart.setTheme('base = "default"\nmodes = "dark"\n');
  });
  await nextFrames(page, 3);
  const after = await readPixel(page, 2, 2);

  expect(warnings).toEqual([]);
  expectPixelNear(before, LIGHT_BACKGROUND);
  expectPixelNear(after, DARK_BACKGROUND);
  expect(errors.consoleErrors).toEqual([]);
  expect(errors.pageErrors).toEqual([]);
});

test("destroy removes the canvas and leaves no firing listener", async ({ page }) => {
  const errors = trackErrors(page);
  await mountStandardChart(page, { wheel: "always" });

  const result = await page.evaluate(async () => {
    const smoke = window.__smoke;
    if (smoke === undefined) {
      throw new Error("chart is not mounted");
    }
    const { chart, container, canvas } = smoke;

    // Prove the wheel listener is live and calling preventDefault() before destroy().
    const wheelBefore = new WheelEvent("wheel", { deltaY: -120, cancelable: true });
    canvas.dispatchEvent(wheelBefore);

    let fired = 0;
    chart.on("range", () => {
      fired += 1;
    });
    chart.on("crosshair", () => {
      fired += 1;
    });
    chart.on("click", () => {
      fired += 1;
    });
    chart.on("older", () => {
      fired += 1;
    });
    chart.on("error", () => {
      fired += 1;
    });

    chart.destroy();
    // Second destroy must be a no-op.
    chart.destroy();

    const canvasInDom = container.querySelector("canvas") !== null;
    const canvasConnected = canvas.isConnected;

    // With `wheel: "always"`, dom.ts calls preventDefault() before target.wheel() checks
    // whether the chart is live, so an un-aborted wheel listener would preventDefault() here.
    const wheelAfter = new WheelEvent("wheel", { deltaY: -120, cancelable: true });
    canvas.dispatchEvent(wheelAfter);
    const key = new KeyboardEvent("keydown", { key: "ArrowLeft", cancelable: true });
    canvas.dispatchEvent(key);
    canvas.dispatchEvent(
      new PointerEvent("pointermove", { clientX: 200, clientY: 200, pointerType: "mouse" }),
    );
    canvas.dispatchEvent(
      new PointerEvent("pointerdown", {
        clientX: 200,
        clientY: 200,
        button: 0,
        pointerType: "mouse",
      }),
    );
    canvas.dispatchEvent(
      new PointerEvent("pointerup", {
        clientX: 200,
        clientY: 200,
        button: 0,
        pointerType: "mouse",
      }),
    );
    container.style.width = "640px";
    container.style.height = "360px";
    await smoke.nextFrames(3);

    return {
      wheelBeforePrevented: wheelBefore.defaultPrevented,
      canvasInDom,
      canvasConnected,
      wheelAfterPrevented: wheelAfter.defaultPrevented,
      keyPrevented: key.defaultPrevented,
      fired,
    };
  });

  expect(result.wheelBeforePrevented).toBe(true);
  expect(result.canvasInDom).toBe(false);
  expect(result.canvasConnected).toBe(false);
  expect(result.wheelAfterPrevented).toBe(false);
  expect(result.keyPrevented).toBe(false);
  expect(result.fired).toBe(0);
  expect(errors.consoleErrors).toEqual([]);
  expect(errors.pageErrors).toEqual([]);
});

test("times 100 crosshair moves over 100,000 bars and reports slowest frame", async ({ page }, testInfo) => {
  const errors = trackErrors(page);
  await page.goto(fixtureUrl());

  const run = await page.evaluate(async (moduleUrl) => {
    type WebModule = typeof import("../../dist/index.js");
    const container = document.getElementById("chart");
    if (!(container instanceof HTMLDivElement)) {
      throw new Error("fixture has no #chart");
    }
    // 1000x500 CSS px at 2x DPR = 2000x1000 device px (ADR 0070 standard chart size).
    container.style.width = "1000px";
    container.style.height = "500px";

    // Measure each frame callback's CPU time without counting the vsync wait before rAF fires.
    const nativeRAF = window.requestAnimationFrame.bind(window);
    let lastDrawMs = 0;
    let drawCount = 0;
    let notifyDraw: (() => void) | null = null;
    window.requestAnimationFrame = (callback: FrameRequestCallback): number =>
      nativeRAF((timestamp) => {
        const start = performance.now();
        callback(timestamp);
        lastDrawMs = performance.now() - start;
        drawCount += 1;
        const notify = notifyDraw;
        notifyDraw = null;
        notify?.();
      });

    const mod = (await import(moduleUrl)) as WebModule;

    const count = 100_000;
    const time = new Float64Array(count);
    const open = new Float64Array(count);
    const high = new Float64Array(count);
    const low = new Float64Array(count);
    const close = new Float64Array(count);
    const volume = new Float64Array(count);
    const minuteMs = 60 * 1000;
    const startTime = Date.UTC(2024, 0, 1);
    let price = 100;
    let seed = 42;
    for (let i = 0; i < count; i++) {
      seed = (seed * 1_103_515_245 + 12_345) & 0x7fffffff;
      const delta = (seed / 0x7fffffff - 0.5) * 0.8;
      const o = price;
      const c = Math.max(1, o + delta);
      price = c;
      time[i] = startTime + i * minuteMs;
      open[i] = o;
      close[i] = c;
      high[i] = Math.max(o, c) + 0.3;
      low[i] = Math.min(o, c) - 0.3;
      volume[i] = 1000 + (seed % 5000);
    }

    const chart = await mod.createChart(container, {
      mode: "light",
      timeZone: "utc",
      locale: "en-US",
      label: "Benchmark chart",
    });
    chart.addCandles({ time, open, high, low, close, volume });

    let crosshairEvents = 0;
    chart.on("crosshair", (event) => {
      if (event !== null) {
        crosshairEvents += 1;
      }
    });

    const canvas = container.querySelector("canvas");
    if (!(canvas instanceof HTMLCanvasElement)) {
      throw new Error("createChart did not append a canvas");
    }

    // Wait for ResizeObserver and initial render to settle.
    await new Promise<void>((resolve) => nativeRAF(() => nativeRAF(() => resolve())));
    await new Promise<void>((resolve) => nativeRAF(() => resolve()));

    const rect = canvas.getBoundingClientRect();
    const moves = 100;
    const frameTimesMs: number[] = [];
    let draws = 0;

    for (let i = 0; i < moves; i++) {
      const x = rect.left + 60 + (i / (moves - 1)) * 800;
      const y = rect.top + 250;
      const drawsBefore = drawCount;
      const frameDone = new Promise<void>((resolve) => {
        notifyDraw = resolve;
      });

      const inputStart = performance.now();
      canvas.dispatchEvent(
        new PointerEvent("pointermove", {
          clientX: x,
          clientY: y,
          pointerType: "mouse",
          bubbles: true,
        }),
      );
      const inputMs = performance.now() - inputStart;

      // Wait for the scheduled rAF draw, or two native ticks if the move caused no redraw.
      await Promise.race([
        frameDone,
        new Promise<void>((resolve) => nativeRAF(() => nativeRAF(() => resolve()))),
      ]);
      notifyDraw = null;
      const redrew = drawCount > drawsBefore;
      if (redrew) {
        draws += 1;
      }
      const drawMs = redrew ? lastDrawMs : 0;
      frameTimesMs.push(inputMs + drawMs);
    }

    chart.destroy();

    return {
      frameTimesMs,
      draws,
      crosshairEvents,
    };
  }, "/dist/index.js");

  const stats = summarizeTimings(run.frameTimesMs);
  const summary =
    `[${testInfo.project.name}] 100 crosshair moves over 100,000 bars: ` +
    `slowest=${stats.slowestMs.toFixed(2)}ms p95=${stats.p95Ms.toFixed(2)}ms ` +
    `median=${stats.medianMs.toFixed(2)}ms mean=${stats.meanMs.toFixed(2)}ms ` +
    `(draws: ${run.draws}, crosshair events: ${run.crosshairEvents})`;
  console.log(summary);
  testInfo.annotations.push({ type: "crosshair-100k", description: summary });

  expect(stats.count).toBe(100);
  expect(run.draws).toBeGreaterThan(0);
  expect(run.crosshairEvents).toBeGreaterThan(0);
  expect(stats.allFinite).toBe(true);
  expect(errors.consoleErrors).toEqual([]);
  expect(errors.pageErrors).toEqual([]);
});
