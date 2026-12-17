import assert from "node:assert/strict";
import { test } from "node:test";

import {
  backingLength,
  keyState,
  modifierBits,
  pointerCall,
  resolveMode,
  takesWheel,
  type PointerEventName,
} from "../../src/input.ts";

test("modifier keys become the engine's bits", () => {
  const none = { shiftKey: false, ctrlKey: false, altKey: false, metaKey: false };
  const cases = [
    { name: "none", keys: none, bits: 0 },
    { name: "shift", keys: { ...none, shiftKey: true }, bits: 1 },
    { name: "control", keys: { ...none, ctrlKey: true }, bits: 2 },
    { name: "alt", keys: { ...none, altKey: true }, bits: 4 },
    { name: "meta", keys: { ...none, metaKey: true }, bits: 8 },
    { name: "all", keys: { shiftKey: true, ctrlKey: true, altKey: true, metaKey: true }, bits: 15 },
  ];
  for (const { name, keys, bits } of cases) {
    assert.equal(modifierBits(keys), bits, name);
  }
});

test("pointer events become pointer or touch calls by the pointer's type", () => {
  const cases: [PointerEventName, string, ReturnType<typeof pointerCall>][] = [
    ["pointerdown", "mouse", { device: "pointer", action: "down" }],
    ["pointermove", "mouse", { device: "pointer", action: "move" }],
    ["pointerup", "pen", { device: "pointer", action: "up" }],
    ["pointerleave", "mouse", { device: "pointer", action: "leave" }],
    ["pointercancel", "pen", { device: "pointer", action: "leave" }],
    ["pointerdown", "touch", { device: "touch", phase: "start" }],
    ["pointermove", "touch", { device: "touch", phase: "move" }],
    ["pointerup", "touch", { device: "touch", phase: "end" }],
    ["pointercancel", "touch", { device: "touch", phase: "cancel" }],
    ["pointerleave", "touch", null],
  ];
  for (const [name, type, call] of cases) {
    assert.deepEqual(pointerCall(name, type), call, `${name} from a ${type}`);
  }
});

test("the wheel policy decides whether the chart takes the wheel", () => {
  const cases = [
    { policy: "focused", focused: true, takes: true },
    { policy: "focused", focused: false, takes: false },
    { policy: "always", focused: false, takes: true },
    { policy: "never", focused: true, takes: false },
  ] as const;
  for (const { policy, focused, takes } of cases) {
    assert.equal(takesWheel(policy, focused), takes, `${policy}, focused ${focused}`);
  }
});

test("key events become a press, a repeat or a release", () => {
  assert.equal(keyState("keydown", false), "down", "a press");
  assert.equal(keyState("keydown", true), "repeat", "an auto-repeat");
  assert.equal(keyState("keyup", false), "up", "a release");
});

test("the system mode follows the colour scheme", () => {
  assert.equal(resolveMode("system", true), "dark", "system, dark");
  assert.equal(resolveMode("system", false), "light", "system, light");
  assert.equal(resolveMode("light", true), "light", "light whatever the system");
  assert.equal(resolveMode("dark", false), "dark", "dark whatever the system");
});

test("the backing store takes the browser's exact pixel count unless it is off the ratio", () => {
  const cases = [
    { name: "exact count, rounded down", css: 100.3, device: 150, ratio: 1.5, length: 150 },
    { name: "exact count, a pixel over", css: 100.3, device: 151, ratio: 1.5, length: 151 },
    { name: "exact count, 2px LayoutUnit/nscoord drift", css: 100, device: 152, ratio: 1.5, length: 152 },
    { name: "exact count, 1% browser-zoom DPR drift", css: 800, device: 888, ratio: 1.1, length: 888 },
    { name: "no count", css: 100.3, device: undefined, ratio: 1.5, length: 150 },
    { name: "emulated 2x reporting 1x", css: 500, device: 500, ratio: 2, length: 1000 },
    { name: "emulated 1.25x reporting 1x", css: 500, device: 500, ratio: 1.25, length: 625 },
    { name: "a ratio of 1", css: 500, device: 500, ratio: 1, length: 500 },
  ];
  for (const { name, css, device, ratio, length } of cases) {
    assert.equal(backingLength(css, device, ratio), length, name);
  }
});
