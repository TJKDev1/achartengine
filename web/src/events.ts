// The events and theme warnings the engine returns as arrays, decoded into the page's objects
// (ADR 0068, "The JS/TS API").

import type { RawEvent, RawWarning } from "./achart_lite.js";
import { ChartError } from "./error.ts";
import type { Bar, ChartEvents, Feed, Pane, Point, Series, ThemeWarning } from "./types.ts";

/** One event for the page: its name and what the handlers get. */
export type ChartEvent = {
  [E in keyof ChartEvents]: { name: E; event: ChartEvents[E] };
}[keyof ChartEvents];

/** The page's objects for the ids in events. */
export interface Handles {
  series(id: number): Series | undefined;
  pane(id: number): Pane;
  feed(id: number): Feed<Bar | Point> | undefined;
}

/**
 * `raw` as the page's event, with ids turned into the objects `handles` gives, or `null` for an
 * event about something the page no longer holds, such as the first row of a removed feed.
 * A crosshair's value for a series the page removed is left out.
 */
export function decodeEvent(raw: RawEvent, handles: Handles): ChartEvent | null {
  switch (raw[0]) {
    case "crosshair": {
      if (raw.length === 2) {
        return { name: "crosshair", event: null };
      }
      const values = new Map<Series, number | null>();
      for (const [id, value] of raw[2]) {
        const series = handles.series(id);
        if (series !== undefined) {
          values.set(series, value);
        }
      }
      return { name: "crosshair", event: { time: raw[1], values } };
    }
    case "click":
      return { name: "click", event: { time: raw[1], value: raw[2], pane: handles.pane(raw[3]) } };
    case "range":
      if (raw.length === 2) {
        return { name: "range", event: null };
      }
      if (raw.length === 3) {
        return { name: "range", event: { from: raw[1], to: raw[2] } };
      }
      return {
        name: "range",
        event: { from: raw[1], to: raw[2], barWidth: raw[3], room: raw[4] },
      };
    case "older": {
      const feed = handles.feed(raw[1]);
      return feed === undefined ? null : { name: "older", event: { feed, before: raw[2] } };
    }
    case "error":
      return { name: "error", event: new ChartError(raw[1]) };
  }
}

/** `raw` as the page's theme warnings. */
export function decodeWarnings(raw: readonly RawWarning[]): ThemeWarning[] {
  return raw.map(([layer, token, message]) => ({ layer, token, message }));
}
