// Packing the page's rows into the columns the engine takes (ADR 0068, "Data").

import { ChartError } from "./error.ts";

/** A feed's schema, `bars` or `points`, which names its columns after `time`. */
export type Schema = "bars" | "points";

/** The value columns of each schema, in the order the engine reads them. */
export const SCHEMA_COLUMNS: Record<Schema, readonly string[]> = {
  bars: ["open", "high", "low", "close", "volume"],
  points: ["value"],
};

/**
 * Rows as the engine takes them: each row's time in milliseconds, and the schema's value
 * columns one after another, `time.length` values each. NaN is a missing value.
 */
export interface Packed {
  time: Float64Array;
  values: Float64Array;
}

/** What a feed call takes: rows, one row, or one array per column. */
export type RowsInput = object | readonly object[];

/**
 * `rows` packed for a feed of `schema`, reading each row's fields once. `rows` is an array of
 * rows, one row, or an object of columns, each a `Float64Array` or an array of numbers as long
 * as `time`. `null`, `undefined` and `NaN` values are missing; a time must be a finite number.
 *
 * @throws ChartError for a value that isn't a number or missing, a time that isn't a finite
 *   number, or columns of different lengths.
 */
export function packRows(schema: Schema, rows: RowsInput): Packed {
  const names = SCHEMA_COLUMNS[schema];
  if (Array.isArray(rows)) {
    return packArray(names, rows);
  }
  if (isColumns(rows)) {
    return packColumns(names, rows);
  }
  return packArray(names, [rows]);
}

/** The earliest and latest time in `time`, or `null` if it is empty. */
export function timeSpan(time: Float64Array): { from: number; to: number } | null {
  if (time.length === 0) {
    return null;
  }
  let from = Infinity;
  let to = -Infinity;
  for (const t of time) {
    from = Math.min(from, t);
    to = Math.max(to, t);
  }
  return { from, to };
}

/** Whether `rows` holds columns: its `time` is an array rather than one time. */
function isColumns(rows: object): rows is Record<string, unknown> {
  const time: unknown = (rows as { time?: unknown }).time;
  return Array.isArray(time) || time instanceof Float64Array;
}

function packArray(names: readonly string[], rows: readonly object[]): Packed {
  const count = rows.length;
  const time = new Float64Array(count);
  const values = new Float64Array(count * names.length);
  rows.forEach((row, index) => {
    const fields = row as Record<string, unknown>;
    time[index] = timeOf(fields["time"], `row ${index}`);
    names.forEach((name, column) => {
      values[column * count + index] = valueOf(fields[name], `row ${index}'s ${name}`);
    });
  });
  return { time, values };
}

function packColumns(names: readonly string[], columns: Record<string, unknown>): Packed {
  const times = columnOf(columns, "time");
  const count = times.length;
  const time = new Float64Array(count);
  for (let index = 0; index < count; index++) {
    time[index] = timeOf(times[index], `row ${index}`);
  }
  const values = new Float64Array(count * names.length);
  names.forEach((name, column) => {
    const given = columnOf(columns, name);
    if (given.length !== count) {
      throw new ChartError(`the column ${name} has ${given.length} values for ${count} times`);
    }
    for (let index = 0; index < count; index++) {
      values[column * count + index] = valueOf(given[index], `row ${index}'s ${name}`);
    }
  });
  return { time, values };
}

/** The column `name` of `columns`. */
function columnOf(columns: Record<string, unknown>, name: string): ArrayLike<unknown> {
  const column = columns[name];
  if (Array.isArray(column) || column instanceof Float64Array) {
    return column;
  }
  throw new ChartError(`the column ${name} is missing or isn't an array`);
}

/** `given` as a time, for the message's `what`. */
function timeOf(given: unknown, what: string): number {
  if (typeof given === "number" && Number.isFinite(given)) {
    return given;
  }
  throw new ChartError(`${what}'s time is ${String(given)}, not milliseconds since the epoch`);
}

/** `given` as a value, NaN for a missing one, for the message's `what`. */
function valueOf(given: unknown, what: string): number {
  if (typeof given === "number") {
    return given;
  }
  if (given === null || given === undefined) {
    return NaN;
  }
  throw new ChartError(`${what} is ${JSON.stringify(given)}, not a number or null`);
}
