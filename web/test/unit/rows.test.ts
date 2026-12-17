import assert from "node:assert/strict";
import { test } from "node:test";

import { ChartError } from "../../src/error.ts";
import { packRows, timeSpan, type Packed } from "../../src/rows.ts";
import type { Columns, Point } from "../../src/types.ts";

/** `packed` as plain arrays, so `deepEqual` compares NaN as equal to NaN. */
function plain(packed: Packed): { time: number[]; values: number[] } {
  return { time: [...packed.time], values: [...packed.values] };
}

test("rows pack into one column after another", () => {
  const cases = [
    {
      name: "bars, volume missing in the second",
      packed: packRows("bars", [
        { time: 1000, open: 1, high: 4, low: 0.5, close: 3, volume: 10 },
        { time: 2000, open: 3, high: 5, low: 2, close: 4 },
      ]),
      time: [1000, 2000],
      values: [1, 3, 4, 5, 0.5, 2, 3, 4, 10, NaN],
    },
    {
      name: "points with null and NaN",
      packed: packRows("points", [
        { time: 1, value: 2 },
        { time: 2, value: null },
        { time: 3, value: NaN },
      ]),
      time: [1, 2, 3],
      values: [2, NaN, NaN],
    },
    {
      name: "one row, as append and updateLast take",
      packed: packRows("points", { time: 5, value: 7 }),
      time: [5],
      values: [7],
    },
    {
      name: "columns, typed and plain with null",
      packed: packRows(
        "points",
        { time: new Float64Array([1, 2]), value: [3, null] } satisfies Columns<Point>,
      ),
      time: [1, 2],
      values: [3, NaN],
    },
    {
      name: "columns, Float64Array value fast path",
      packed: packRows(
        "points",
        { time: new Float64Array([1, 2]), value: new Float64Array([3.5, NaN]) } satisfies Columns<Point>,
      ),
      time: [1, 2],
      values: [3.5, NaN],
    },
    {
      name: "no rows",
      packed: packRows("bars", []),
      time: [],
      values: [],
    },
  ];
  for (const { name, packed, time, values } of cases) {
    assert.deepEqual(plain(packed), { time, values }, name);
  }
});

test("rows the engine can't take are refused with a ChartError", () => {
  const cases: { name: string; pack: () => unknown; message: RegExp }[] = [
    {
      name: "a string value",
      pack: () => packRows("points", [{ time: 1, value: "2" }]),
      message: /row 0's value is "2"/,
    },
    {
      name: "a time that isn't finite",
      pack: () => packRows("points", [{ time: 1, value: 1 }, { time: NaN, value: 1 }]),
      message: /row 1's time is NaN/,
    },
    {
      name: "a missing time",
      pack: () => packRows("points", [{ value: 1 }]),
      message: /row 0's time is undefined/,
    },
    {
      name: "columns of different lengths",
      pack: () => packRows("points", { time: [1, 2], value: [1] }),
      message: /the column value has 1 values for 2 times/,
    },
    {
      name: "a missing column",
      pack: () => packRows("points", { time: [1] }),
      message: /the column value is missing/,
    },
    {
      name: "null input",
      pack: () => packRows("points", null as unknown as object),
      message: /rows must be an array, a row or columns, not null/,
    },
    {
      name: "a null row",
      pack: () => packRows("points", [null as unknown as object]),
      message: /row 0 is null, not an object/,
    },
    {
      name: "a BigInt value",
      pack: () => packRows("points", [{ time: 1, value: 2n }]),
      message: /row 0's value is 2n/,
    },
    {
      name: "a circular object value",
      pack: () => {
        const circular: Record<string, unknown> = {};
        circular["self"] = circular;
        return packRows("points", [{ time: 1, value: circular }]);
      },
      message: /row 0's value is \[object Object\]/,
    },
  ];
  for (const { name, pack, message } of cases) {
    assert.throws(pack, (thrown: unknown) => {
      assert.ok(thrown instanceof ChartError, `${name}: a ChartError`);
      assert.ok(message.test(thrown.message), `${name}: "${thrown.message}" matches ${message}`);
      return true;
    });
  }
});

test("a time span is the earliest and the latest time", () => {
  assert.deepEqual(timeSpan(new Float64Array([5, 1, 9, 3])), { from: 1, to: 9 }, "unordered");
  assert.equal(timeSpan(new Float64Array()), null, "empty");
});
