import assert from "node:assert/strict";
import { test } from "node:test";

import { ChartError } from "../../src/error.ts";
import { indicatorKind, seriesKind, seriesSettings, settingList } from "../../src/settings.ts";

test("short kinds name the package's kinds, and plugin ids pass through", () => {
  assert.equal(indicatorKind("sma"), "achart.sma", "sma");
  assert.equal(indicatorKind("ema"), "achart.ema", "ema");
  assert.equal(indicatorKind("acme.rsi"), "acme.rsi", "a plugin's id");
  assert.equal(seriesKind("candles"), "chart.candles", "candles");
  assert.equal(seriesKind("histogram"), "chart.histogram", "histogram");
  assert.equal(seriesKind("acme.renko"), "acme.renko", "a plugin's id");
});

test("settings become a flat list of names and values", () => {
  assert.deepEqual(
    settingList({ column: "close", period: 20, filled: true }),
    ["column", "close", "period", 20, "filled", true],
  );
  assert.deepEqual(settingList(undefined), [], "no settings");
  assert.throws(() => settingList({ period: [20] as unknown as number }), ChartError, "an array");
});

test("a series draws its input's one value column unless the page picks one", () => {
  const cases = [
    { name: "a line of an SMA", kind: "chart.line", options: {}, columns: ["time", "sma"], column: "sma" },
    { name: "a line of points", kind: "chart.area", options: {}, columns: ["time", "value"], column: "value" },
    {
      name: "a line of bars keeps its default",
      kind: "chart.line",
      options: {},
      columns: ["time", "open", "high", "low", "close", "volume"],
      column: undefined,
    },
    {
      name: "a column the page picked",
      kind: "chart.line",
      options: { column: "other" },
      columns: ["time", "sma"],
      column: "other",
    },
    {
      name: "candles take no column",
      kind: "chart.candles",
      options: {},
      columns: ["time", "sma"],
      column: undefined,
    },
  ];
  for (const { name, kind, options, columns, column } of cases) {
    assert.equal(seriesSettings(kind, options, columns)["column"], column, name);
  }
});

test("a series' pane isn't one of its settings", () => {
  assert.deepEqual(
    seriesSettings("chart.candles", { pane: { id: 1 }, base: 0 }, ["time"]),
    { base: 0 },
  );
});
