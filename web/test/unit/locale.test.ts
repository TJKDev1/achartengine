import assert from "node:assert/strict";
import { test } from "node:test";

import { localeFor } from "../../src/locale.ts";

const FORMAT_CONTROL = /\p{Cf}/u;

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
    { tag: "de-DE", field: 6, value: "\u00a0Mio.", what: "German millions" },
    { tag: "fr-FR", field: 1, value: "\u202f", what: "French narrow no-break group space" },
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

test("RTL, non-Gregorian, non-Latin and prefix-compact locales extract cleanly", () => {
  const arabic = localeFor("ar-EG");
  assert.equal(arabic.fields[11], "/", "ar-EG strips bidi mark before date slash");
  assert.equal(arabic.fields[5], "\u00a0ألف", "ar-EG extracts Arabic thousands with Latin digits");
  assert.equal(arabic.fields[6], "\u00a0مليون", "ar-EG extracts Arabic millions");
  assert.equal(arabic.fields[15], "يناير", "ar-EG January");

  const persian = localeFor("fa-IR");
  assert.equal(persian.fields[10], "ymd", "fa-IR Gregorian date order");
  assert.equal(persian.fields[11], "/", "fa-IR date separator");
  assert.equal(persian.padDayAndMonth, false, "fa-IR uses Gregorian 5 Jan, not Persian day 15");
  assert.equal(persian.fields[15], "ژانویه", "fa-IR uses Gregorian months");
  assert.equal(persian.fields[5], "\u00a0هزار", "fa-IR extracts Persian thousands");

  const swahili = localeFor("sw");
  assert.equal(swahili.fields[5], "K", "sw rejects prefix 'elfu 1' and falls back to K");
  assert.equal(swahili.fields[6], "M", "sw keeps suffix M");

  const sinhala = localeFor("si");
  assert.deepEqual(
    sinhala.fields.slice(5, 9),
    ["K", "M", "B", "T"],
    "si rejects prefix compact forms like 'ද1' and falls back cleanly",
  );

  const bengali = localeFor("bn-BD");
  assert.equal(bengali.fields[2], "indian", "bn-BD uses Indian grouping");
  assert.equal(bengali.padDayAndMonth, false, "bn-BD 5 Jan isn't padded");
  assert.equal(bengali.fields[5], "\u00a0হা", "bn-BD extracts Bengali thousands with Latin digits");
  assert.equal(bengali.fields[6], "M", "bn-BD falls back when millions are counted in lakh");
  assert.equal(bengali.fields[8], "\u00a0লা.কো.", "bn-BD extracts Bengali trillions");
});

test("each locale has 27 fields, single visible separators and no embedded 1 or bidi controls", () => {
  const tags = [
    "en-US",
    "de-DE",
    "fr-FR",
    "ar-EG",
    "fa-IR",
    "sw",
    "si",
    "bn-BD",
    "hi-IN",
    "ko-KR",
    "zh-CN",
    "he-IL",
  ];
  for (const tag of tags) {
    const { fields } = localeFor(tag);
    assert.equal(fields.length, 27, `${tag}: fields`);
    for (const index of [0, 1, 3, 11, 12]) {
      const value = fields[index] ?? "";
      assert.equal([...value].length, 1, `${tag}: field ${index} "${value}"`);
      assert.ok(!FORMAT_CONTROL.test(value), `${tag}: field ${index} has no format control`);
    }
    for (const index of [5, 6, 7, 8]) {
      const suffix = fields[index] ?? "";
      assert.ok(!suffix.includes("1"), `${tag}: compact suffix ${index} "${suffix}" has no '1'`);
      assert.ok(!FORMAT_CONTROL.test(suffix), `${tag}: compact suffix ${index} has no format control`);
    }
  }
});
