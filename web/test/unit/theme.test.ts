import assert from "node:assert/strict";
import { test } from "node:test";

import { ChartError } from "../../src/error.ts";
import { themeFile, themeStack } from "../../src/theme.ts";

test("a theme object is written as a theme file, its sections last", () => {
  const text = themeFile({
    light: { "knob.canvas": "#f5f2ec", "color.up": undefined },
    base: "default",
    "knob.roundness": 1.25,
    dark: { "knob.canvas": "#1d1b18", "knob.ink": "#ede7dc" },
    "color.up": "{color.accent}",
  });
  assert.equal(
    text,
    [
      'base = "default"',
      "knob.roundness = 1.25",
      'color.up = "{color.accent}"',
      "",
      "[light]",
      'knob.canvas = "#f5f2ec"',
      "",
      "[dark]",
      'knob.canvas = "#1d1b18"',
      'knob.ink = "#ede7dc"',
      "",
    ].join("\n"),
  );
});

test("a theme object a theme file can't hold is refused", () => {
  const cases = [
    { name: "a name with a space", theme: { "color up": "#fff" } },
    { name: "a name with an equals sign", theme: { "a=b": "#fff" } },
    { name: "a value with a quote", theme: { "color.up": 'say "hi"' } },
    { name: "a value with a line break", theme: { "color.up": "#fff\n[dark]" } },
    { name: "a number that isn't finite", theme: { "knob.roundness": Infinity } },
    { name: "a section other than light and dark", theme: { dim: { "color.up": "#fff" } } },
    { name: "a null token value", theme: { "color.up": null as unknown as string } },
    { name: "a boolean token value", theme: { "color.up": true as unknown as string } },
    { name: "an array token value", theme: { "color.up": ["#fff"] as unknown as string } },
    { name: "a nested object in light", theme: { light: { "color.up": {} as unknown as string } } },
  ];
  for (const { name, theme } of cases) {
    assert.throws(() => themeFile(theme), ChartError, name);
  }
});

test("invalid layers and named-theme shapes are refused with ChartError", () => {
  assert.throws(() => themeStack(null as unknown as string), ChartError, "null layer");
  assert.throws(() => themeStack([null as unknown as string]), ChartError, "null in array");
  assert.throws(
    () => themeStack({ name: "bad", theme: null } as unknown as string),
    ChartError,
    "named layer with null theme",
  );
  assert.throws(
    () => themeStack({ name: "bad", theme: [] } as unknown as string),
    ChartError,
    "named layer with array theme",
  );
});

test("layers are named by their place unless the page names them", () => {
  const stack = themeStack([
    'base = "default"\n',
    { name: "brand", theme: { "color.up": "#0a0" } },
    { base: "brand" },
  ]);
  assert.deepEqual(stack.names, ["0", "brand", "2"], "names");
  assert.deepEqual(
    stack.texts,
    ['base = "default"\n', 'color.up = "#0a0"\n', 'base = "brand"\n'],
    "texts",
  );
});

test("one layer is a stack of one", () => {
  assert.deepEqual(themeStack({ modes: "dark" }), { names: ["0"], texts: ['modes = "dark"\n'] });
});
