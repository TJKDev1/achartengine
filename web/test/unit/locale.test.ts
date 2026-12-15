import assert from "node:assert/strict";
import { test } from "node:test";

import { localeFor } from "../../src/locale.ts";

test("US English fills every field", () => {
  const { fields, padDayAndMonth } = localeFor("en-US");
  assert.deepEqual(fields, [
    ".",
    ",",
    "thousands",
    "-",
    "%",
    "K",
    "M",
    "B",
    "T",
    "—",
    "mdy",
    "/",
    ":",
    "AM",
    "PM",
    "Jan",
    "Feb",
    "Mar",
    "Apr",
    "May",
    "Jun",
    "Jul",
    "Aug",
    "Sep",
    "Oct",
    "Nov",
    "Dec",
  ]);
  assert.equal(padDayAndMonth, false, "5/1 isn't padded");
});

test("locales differ where Intl says they do", () => {
  const cases = [
    { tag: "de-DE", field: 0, value: ",", what: "German decimal comma" },
    { tag: "de-DE", field: 1, value: ".", what: "German group dot" },
    { tag: "de-DE", field: 10, value: "dmy", what: "German day first" },
    { tag: "de-DE", field: 13, value: "", what: "German 24-hour clock" },
    { tag: "de-DE", field: 6, value: " Mio.", what: "German millions" },
    { tag: "en-IN", field: 2, value: "indian", what: "Indian grouping" },
    { tag: "en-GB", field: 10, value: "dmy", what: "British day first" },
    { tag: "ja-JP", field: 10, value: "ymd", what: "Japanese year first" },
    { tag: "ja-JP", field: 5, value: "K", what: "Japanese thousands, which Intl counts in 万" },
    { tag: "fi-FI", field: 12, value: ".", what: "Finnish time dot" },
    { tag: "sv-SE", field: 3, value: "−", what: "Swedish minus sign" },
  ];
  for (const { tag, field, value, what } of cases) {
    assert.equal(localeFor(tag).fields[field], value, what);
  }
  assert.equal(localeFor("en-GB").padDayAndMonth, true, "British 05/01/2024");
});

test("each locale has 27 fields and single-character separators", () => {
  for (const tag of ["en-US", "de-DE", "fr-FR", "ar-EG", "hi-IN", "ko-KR", "zh-CN"]) {
    const { fields } = localeFor(tag);
    assert.equal(fields.length, 27, `${tag}: fields`);
    for (const index of [0, 1, 3, 11, 12]) {
      assert.equal([...(fields[index] ?? "")].length, 1, `${tag}: field ${index} "${fields[index]}"`);
    }
  }
});
