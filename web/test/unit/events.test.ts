import assert from "node:assert/strict";
import { test } from "node:test";

import type { RawEvent } from "../../src/achart_lite.js";
import { asChartError, ChartError } from "../../src/error.ts";
import { decodeEvent, decodeWarnings, type Handles } from "../../src/events.ts";
import type { Bar, Feed, Pane, Series } from "../../src/types.ts";

const pane: Pane = { id: 1 };
const candles: Series = { pane, remove() {} };
const feed: Feed<Bar> = {
  setData() {},
  append() {},
  updateLast() {},
  prepend() {},
  remove() {},
};
const handles: Handles = {
  series: (id) => (id === 4 ? candles : undefined),
  pane: (id) => (id === 1 ? pane : { id }),
  feed: (id) => (id === 2 ? feed : undefined),
};

test("raw events decode into the page's objects", () => {
  const cases: { name: string; raw: RawEvent; decoded: unknown }[] = [
    { name: "crosshair gone", raw: ["crosshair", null], decoded: { name: "crosshair", event: null } },
    {
      name: "crosshair, a removed series left out",
      raw: ["crosshair", 1000, [[4, 10.5], [9, 3]]],
      decoded: { name: "crosshair", event: { time: 1000, values: new Map([[candles, 10.5]]) } },
    },
    {
      name: "click",
      raw: ["click", 2000, 12.5, 1],
      decoded: { name: "click", event: { time: 2000, value: 12.5, pane } },
    },
    {
      name: "click in a pane without rows",
      raw: ["click", 2000, null, 1],
      decoded: { name: "click", event: { time: 2000, value: null, pane } },
    },
    { name: "every row shown", raw: ["range", null], decoded: { name: "range", event: null } },
    {
      name: "range",
      raw: ["range", 100, 200],
      decoded: { name: "range", event: { from: 100, to: 200 } },
    },
    {
      name: "a range that follows the newest rows",
      raw: ["range", 100, 200, 7.5, 4],
      decoded: { name: "range", event: { from: 100, to: 200, barWidth: 7.5, room: 4 } },
    },
    {
      name: "older",
      raw: ["older", 2, 5000],
      decoded: { name: "older", event: { feed, before: 5000 } },
    },
    { name: "older of a removed feed", raw: ["older", 3, 5000], decoded: null },
  ];
  for (const { name, raw, decoded } of cases) {
    assert.deepEqual(decodeEvent(raw, handles), decoded, name);
  }
});

test("a crosshair keeps the last value the engine gives for a series", () => {
  const decoded = decodeEvent(["crosshair", 1, [[4, 1], [4, 2]]], handles);
  assert.equal(decoded?.name === "crosshair" && decoded.event?.values.get(candles), 2);
});

test("an error event carries a ChartError", () => {
  const decoded = decodeEvent(["error", "sma: no column close"], handles);
  assert.ok(decoded?.name === "error", "the name");
  assert.ok(decoded.event instanceof ChartError, "a ChartError");
  assert.equal(decoded.event.message, "sma: no column close", "the message");
});

test("theme warnings decode into objects", () => {
  assert.deepEqual(
    decodeWarnings([
      [1, "color.up", "too little contrast"],
      [null, null, "no layer"],
    ]),
    [
      { layer: 1, token: "color.up", message: "too little contrast" },
      { layer: null, token: null, message: "no layer" },
    ],
  );
});

test("the glue's ChartError becomes the wrapper's, and nothing else does", () => {
  const glue = new Error("no such feed");
  glue.name = "ChartError";
  const wrapped = asChartError(glue);
  assert.ok(wrapped instanceof ChartError, "the glue's error");
  assert.equal(wrapped.message, "no such feed", "its message");
  assert.equal(asChartError(new TypeError("x")), null, "a TypeError");
  assert.equal(asChartError("unreachable"), null, "a string");
});
