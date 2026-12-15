// The UTC offsets of the browser's time zone over the data's span, which the engine draws
// times in; it bundles no zone rules (ADR 0068, "Locale and time zone").

/** A zone as `Engine.setZone` takes it: the offset before the first change, then each change. */
export interface ZoneSetting {
  initialSeconds: number;
  /** When each change happens, milliseconds since the Unix epoch, in order. */
  times: Float64Array;
  /** The offset from each change on, in seconds east of UTC. */
  offsets: Float64Array;
}

/** The UTC offset at a time in milliseconds, in seconds east of UTC. */
export type OffsetAt = (time: number) => number;

const MINUTE = 60_000;
const DAY = 24 * 60 * MINUTE;

/**
 * How far past the data the zone is probed, so the view can pan beyond the rows without the
 * offsets running out: a year each side, about 730 calls to `getTimezoneOffset`.
 */
const MARGIN = 366 * DAY;

/** UTC: one offset of 0. */
export const UTC: ZoneSetting = {
  initialSeconds: 0,
  times: new Float64Array(),
  offsets: new Float64Array(),
};

/** The browser's offset at `time`, from `Date.prototype.getTimezoneOffset`. */
export function localOffset(time: number): number {
  // getTimezoneOffset counts minutes west of UTC; `|| 0` turns its -0 into 0.
  return -new Date(time).getTimezoneOffset() * 60 || 0;
}

/**
 * The offsets `offsetAt` gives from `from` to `to`: probed a day apart, with each change found
 * to the minute by bisecting the day it falls in. Two changes within one day that cancel out,
 * which no zone has had, would be missed.
 */
export function probeZone(from: number, to: number, offsetAt: OffsetAt): ZoneSetting {
  const start = Math.floor(from / MINUTE) * MINUTE;
  const end = Math.ceil(to / MINUTE) * MINUTE;
  const initialSeconds = offsetAt(start);
  const times: number[] = [];
  const offsets: number[] = [];
  let offset = initialSeconds;
  let time = start;
  while (time < end) {
    const next = Math.min(time + DAY, end);
    if (offsetAt(next) === offset) {
      time = next;
      continue;
    }
    time = firstChange(time, next, offset, offsetAt);
    offset = offsetAt(time);
    times.push(time);
    offsets.push(offset);
  }
  return {
    initialSeconds,
    times: Float64Array.from(times),
    offsets: Float64Array.from(offsets),
  };
}

/**
 * The browser's zone over the times the chart has seen, probed again with a margin each time
 * the data reaches past what was probed.
 */
export class LocalZone {
  #covered: { from: number; to: number } | null = null;
  readonly #offsetAt: OffsetAt;

  constructor(offsetAt: OffsetAt = localOffset) {
    this.#offsetAt = offsetAt;
  }

  /** The zone to send if the data from `from` to `to` reaches past what was probed. */
  cover(from: number, to: number): ZoneSetting | null {
    const covered = this.#covered;
    if (covered !== null && from >= covered.from && to <= covered.to) {
      return null;
    }
    const wanted = {
      from: Math.min(from, covered?.from ?? from) - MARGIN,
      to: Math.max(to, covered?.to ?? to) + MARGIN,
    };
    this.#covered = wanted;
    return probeZone(wanted.from, wanted.to, this.#offsetAt);
  }
}

/**
 * The first whole minute after `before` and at most `after` whose offset isn't `offset`, which
 * is `before`'s; `after`'s isn't.
 */
function firstChange(before: number, after: number, offset: number, offsetAt: OffsetAt): number {
  let low = before;
  let high = after;
  while (high - low > MINUTE) {
    const middle = low + Math.floor((high - low) / 2 / MINUTE) * MINUTE;
    if (offsetAt(middle) === offset) {
      low = middle;
    } else {
      high = middle;
    }
  }
  return high;
}
