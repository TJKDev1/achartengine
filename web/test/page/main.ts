// A candle chart of 500 daily bars with a 20-day SMA and a volume pane, and controls for the
// theme, mode, size, direction and lifetime. `window.chart` is the chart, for a headless
// browser to drive.

import { createChart, type Bar, type CandleSeries, type Chart, type ThemeInput } from "../../dist/index.js";

const DAY = 24 * 60 * 60 * 1000;

const THEMES: Record<string, ThemeInput> = {
  default: 'base = "default"\n',
  "color-blind": 'base = "color-blind"\n',
  stone: {
    base: "default",
    "about.name": "Stone",
    "knob.roundness": 1.25,
    light: { "knob.canvas": "#f5f2ec", "knob.ink": "#2a2620" },
    dark: { "knob.canvas": "#1d1b18", "knob.ink": "#ede7dc" },
  },
  night: 'base = "default"\nmodes = "dark"\nknob.canvas = "#05070d"\n',
};

/** `count` daily bars of a random walk ending on `last`, the same every load. */
function bars(count: number, last: number, seed: number): Bar[] {
  let state = seed;
  const random = (): number => {
    state = (state * 1_103_515_245 + 12_345) % 2_147_483_648;
    return state / 2_147_483_648;
  };
  let close = 100;
  const rows: Bar[] = [];
  for (let index = 0; index < count; index++) {
    const open = close;
    close = Math.max(1, open + (random() - 0.5) * 4);
    const high = Math.max(open, close) + random() * 2;
    const low = Math.min(open, close) - random() * 2;
    rows.push({
      time: last - (count - 1 - index) * DAY,
      open,
      high,
      low,
      close,
      volume: Math.round(1000 + random() * 9000),
    });
  }
  return rows;
}

const container = element("chart", HTMLDivElement);
const log = element("log", HTMLPreElement);
const themeSelect = element("theme", HTMLSelectElement);
const modeSelect = element("mode", HTMLSelectElement);

let rows = bars(500, Date.UTC(2024, 5, 3), 7);
let chart: Chart;
let candles: CandleSeries;

async function build(): Promise<void> {
  chart = await createChart(container, { label: "Price chart", theme: THEMES[themeSelect.value] ?? [] });
  chart.setMode(modeSelect.value as "light" | "dark" | "system");
  candles = chart.addCandles(rows);
  chart.addSeries("line", chart.addIndicator("sma", candles, { column: "close", period: 20 }));
  chart.addSeries("histogram", candles, { pane: chart.addPane({ height: 0.25 }) });
  chart.on("range", (range) => write("range", range));
  chart.on("click", ({ time, value, pane }) => write("click", { time: day(time), value, pane: pane.id }));
  chart.on("older", ({ feed, before }) => {
    write("older", { before: day(before) });
    const older = bars(100, before - DAY, Math.round(before / DAY));
    rows = [...older, ...rows];
    feed.prepend(older);
  });
  chart.on("error", (error) => write("error", error.message));
  Object.assign(window, { chart });
}

themeSelect.addEventListener("change", () => {
  const warnings = chart.setTheme(THEMES[themeSelect.value] ?? []);
  write("theme", { theme: themeSelect.value, warnings: warnings.length });
});
modeSelect.addEventListener("change", () => chart.setMode(modeSelect.value as "light" | "dark" | "system"));
element("append", HTMLButtonElement).addEventListener("click", () => {
  const last = rows.at(-1);
  const next = bars(1, (last?.time ?? 0) + DAY, rows.length)[0];
  if (last !== undefined && next !== undefined) {
    const bar = { ...next, open: last.close, high: Math.max(next.high, last.close), low: Math.min(next.low, last.close) };
    rows.push(bar);
    candles.append(bar);
  }
});
element("resize", HTMLButtonElement).addEventListener("click", () => container.classList.toggle("narrow"));
element("all", HTMLButtonElement).addEventListener("click", () => chart.setRange(null));
element("rtl", HTMLButtonElement).addEventListener("click", () => {
  document.documentElement.dir = document.documentElement.dir === "rtl" ? "ltr" : "rtl";
});
element("recreate", HTMLButtonElement).addEventListener("click", () => {
  chart.destroy();
  void build();
});

function write(name: string, value: unknown): void {
  log.textContent = `${name} ${JSON.stringify(value)}\n${log.textContent ?? ""}`.slice(0, 4000);
}

function day(time: number): string {
  return new Date(time).toISOString().slice(0, 10);
}

function element<T extends HTMLElement>(id: string, type: new () => T): T {
  const found = document.getElementById(id);
  if (!(found instanceof type)) {
    throw new Error(`the page has no #${id}`);
  }
  return found;
}

await build();
