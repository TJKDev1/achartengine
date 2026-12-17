// Packing the page's rows into the columns the engine takes (ADR 0068, "Data").

import { ChartError } from "./error.ts";

/** A feed's schema, `bars` or `points`, which names its columns after `time`. */
export type Schema = "bars" | "points";

/** The value columns of each schema, in the order the engine reads them. */
const SCHEMA_COLUMNS: Record<Schema, readonly string[]> = {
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
  if (rows === null || typeof rows !== "object") {
    throw new ChartError(`rows must be an array, a row or columns, not ${describeValue(rows)}`);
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

function packArray(names: readonly string[], rows: readonly unknown[]): Packed {
  const count = rows.length;
  const columnCount = names.length;
  const time = new Float64Array(count);
  const values = new Float64Array(count * columnCount);
  for (let index = 0; index < count; index++) {
    const row = rows[index];
    if (row === null || typeof row !== "object") {
      throw new ChartError(`row ${index} is ${describeValue(row)}, not an object`);
    }
    const fields = row as Record<string, unknown>;
    const rawTime = fields["time"];
    if (typeof rawTime !== "number" || !Number.isFinite(rawTime)) {
      throw new ChartError(
        `row ${index}'s time is ${String(rawTime)}, not milliseconds since the epoch`,
      );
    }
    time[index] = rawTime;
    for (let column = 0; column < columnCount; column++) {
      const name = names[column];
      if (name === undefined) {
        continue;
      }
      const raw = fields[name];
      if (typeof raw === "number") {
        values[column * count + index] = raw;
      } else if (raw === null || raw === undefined) {
        values[column * count + index] = NaN;
      } else {
        throw new ChartError(
          `row ${index}'s ${name} is ${describeValue(raw)}, not a number or null`,
        );
      }
    }
  }
  return { time, values };
}

function packColumns(names: readonly string[], columns: Record<string, unknown>): Packed {
  const times = columnOf(columns, "time");
  const count = times.length;
  const time = new Float64Array(count);
  for (let index = 0; index < count; index++) {
    const rawTime = times[index];
    if (typeof rawTime !== "number" || !Number.isFinite(rawTime)) {
      throw new ChartError(
        `row ${index}'s time is ${String(rawTime)}, not milliseconds since the epoch`,
      );
    }
    time[index] = rawTime;
  }
  const values = new Float64Array(count * names.length);
  for (let column = 0; column < names.length; column++) {
    const name = names[column];
    if (name === undefined) {
      continue;
    }
    const given = columnOf(columns, name);
    if (given.length !== count) {
      throw new ChartError(`the column ${name} has ${given.length} values for ${count} times`);
    }
    const offset = column * count;
    if (given instanceof Float64Array) {
      // Float64Array holds only numbers (with NaN for missing values), so copy in one call.
      values.set(given, offset);
      continue;
    }
    for (let index = 0; index < count; index++) {
      const raw = given[index];
      if (typeof raw === "number") {
        values[offset + index] = raw;
      } else if (raw === null || raw === undefined) {
        values[offset + index] = NaN;
      } else {
        throw new ChartError(
          `row ${index}'s ${name} is ${describeValue(raw)}, not a number or null`,
        );
      }
    }
  }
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

/** Formats `given` for an error message without throwing on BigInt or circular objects. */
function describeValue(given: unknown): string {
  if (typeof given === "bigint") {
    return `${given}n`;
  }
  try {
    return JSON.stringify(given) ?? String(given);
  } catch {
    return String(given);
  }
}
