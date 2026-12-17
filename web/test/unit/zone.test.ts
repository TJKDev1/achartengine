import assert from "node:assert/strict";
import { test } from "node:test";

import { localOffset, LocalZone, probeZone, type ZoneSetting } from "../../src/zone.ts";

const MINUTE = 60_000;
const DAY = 24 * 60 * MINUTE;
const HOUR = 60 * MINUTE;

/** A zone at `initial` seconds that changes to each offset at each time. */
function fakeZone(initial: number, changes: [time: number, offset: number][]): (time: number) => number {
  return (time) => {
    let offset = initial;
    for (const [at, next] of changes) {
      if (time >= at) {
        offset = next;
      }
    }
    return offset;
  };
}

function plain(zone: ZoneSetting): { initialSeconds: number; times: number[]; offsets: number[] } {
  return { initialSeconds: zone.initialSeconds, times: [...zone.times], offsets: [...zone.offsets] };
}

// 2024-03-31 01:00 UTC, when central Europe moved to summer time, and 2024-10-27 01:00 UTC,
// when it moved back.
const SUMMER = Date.UTC(2024, 2, 31, 1);
const WINTER = Date.UTC(2024, 9, 27, 1);
const BERLIN = fakeZone(3600, [
  [SUMMER, 7200],
  [WINTER, 3600],
]);

test("probing finds each change to the minute", () => {
  const cases = [
    {
      name: "a year in Berlin",
      zone: probeZone(Date.UTC(2024, 0, 1), Date.UTC(2025, 0, 1), BERLIN),
      expected: { initialSeconds: 3600, times: [SUMMER, WINTER], offsets: [7200, 3600] },
    },
    {
      name: "a change at an odd minute",
      zone: probeZone(0, 10 * DAY, fakeZone(0, [[3 * DAY + 7 * HOUR + 13 * MINUTE, -18000]])),
      expected: { initialSeconds: 0, times: [3 * DAY + 7 * HOUR + 13 * MINUTE], offsets: [-18000] },
    },
    {
      name: "two changes within a day of each other",
      zone: probeZone(0, 5 * DAY, fakeZone(0, [[DAY + HOUR, 3600], [DAY + 5 * HOUR, 7200]])),
      expected: { initialSeconds: 0, times: [DAY + HOUR, DAY + 5 * HOUR], offsets: [3600, 7200] },
    },
    {
      name: "a change on the last minute probed",
      zone: probeZone(0, 2 * DAY, fakeZone(0, [[2 * DAY, 3600]])),
      expected: { initialSeconds: 0, times: [2 * DAY], offsets: [3600] },
    },
    {
      name: "no change",
      zone: probeZone(0, 30 * DAY, () => 19800),
      expected: { initialSeconds: 19800, times: [], offsets: [] },
    },
  ];
  for (const { name, zone, expected } of cases) {
    assert.deepEqual(plain(zone), expected, name);
  }
});

test("the local zone is probed again only when the data reaches past it", () => {
  let calls = 0;
  const zone = new LocalZone((time) => {
    calls += 1;
    return BERLIN(time);
  });
  const first = zone.cover(Date.UTC(2024, 5, 1), Date.UTC(2024, 6, 1));
  assert.ok(first !== null, "the first rows send a zone");
  assert.deepEqual([...first.times], [SUMMER, WINTER], "a year's margin each side reaches both changes");
  const probed = calls;
  assert.equal(zone.cover(Date.UTC(2024, 4, 1), Date.UTC(2024, 8, 1)), null, "within what was probed");
  assert.equal(calls, probed, "no probing within what was probed");
  const grown = zone.cover(Date.UTC(2020, 0, 1), Date.UTC(2024, 6, 1));
  assert.ok(grown !== null, "older rows send the zone again");
  assert.equal(grown.initialSeconds, 3600, "the zone from the new start");
});

test("the browser's offset is a whole number of seconds east of UTC", () => {
  const offset = localOffset(Date.UTC(2024, 0, 1));
  assert.ok(Number.isInteger(offset), "whole");
  assert.ok(!Object.is(offset, -0), "never -0");
  assert.equal(offset, -new Date(Date.UTC(2024, 0, 1)).getTimezoneOffset() * 60 || 0, "east");
});
