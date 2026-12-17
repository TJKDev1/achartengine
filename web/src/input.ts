// The fields of DOM input events as the engine takes them (ADR 0068, "Input"). No DOM here, so
// the unit tests run in Node.

import type { ChartOptions, Mode } from "./types.ts";

/** What the engine's `pointer` call takes: a mouse's or a pen's action. */
export type PointerAction = "move" | "down" | "up" | "leave";

/** What the engine's `touch` call takes: a finger's phase. */
export type TouchPhase = "start" | "move" | "end" | "cancel";

/** The DOM pointer events the wrapper listens for. */
export type PointerEventName =
  | "pointerdown"
  | "pointermove"
  | "pointerup"
  | "pointercancel"
  | "pointerleave";

/** The engine call a pointer event becomes, or `null` for one the engine doesn't take. */
export type PointerCall =
  | { device: "pointer"; action: PointerAction }
  | { device: "touch"; phase: TouchPhase }
  | null;

/** When the chart takes the mouse wheel. */
export type WheelPolicy = NonNullable<ChartOptions["wheel"]>;

/** The modifier keys an event holds. */
export interface ModifierKeys {
  shiftKey: boolean;
  ctrlKey: boolean;
  altKey: boolean;
  metaKey: boolean;
}

const TOUCH_PHASES: Record<PointerEventName, TouchPhase | null> = {
  pointerdown: "start",
  pointermove: "move",
  pointerup: "end",
  pointercancel: "cancel",
  pointerleave: null,
};

const POINTER_ACTIONS: Record<PointerEventName, PointerAction> = {
  pointerdown: "down",
  pointermove: "move",
  pointerup: "up",
  pointercancel: "leave",
  pointerleave: "leave",
};

/** The engine's modifier bits: 1 for Shift, 2 for Control, 4 for Alt and 8 for Meta. */
export function modifierBits(event: ModifierKeys): number {
  return (
    (event.shiftKey ? 1 : 0) |
    (event.ctrlKey ? 2 : 0) |
    (event.altKey ? 4 : 0) |
    (event.metaKey ? 8 : 0)
  );
}

/**
 * The engine call for the DOM event `name` from a pointer of `pointerType`. A touch pointer is
 * a finger, and a mouse or a pen is a pointer. A finger's `pointerleave` follows its
 * `pointerup` or `pointercancel`, so the engine doesn't get it.
 */
export function pointerCall(name: PointerEventName, pointerType: string): PointerCall {
  if (pointerType === "touch") {
    const phase = TOUCH_PHASES[name];
    return phase === null ? null : { device: "touch", phase };
  }
  return { device: "pointer", action: POINTER_ACTIONS[name] };
}

/** Whether the chart takes a wheel event under `policy`, while it has focus or not. */
export function takesWheel(policy: WheelPolicy, focused: boolean): boolean {
  switch (policy) {
    case "always":
      return true;
    case "never":
      return false;
    case "focused":
      return focused;
  }
}

/** The state of a key event: a press, a press the key's auto-repeat sent, or a release. */
export function keyState(type: "keydown" | "keyup", repeat: boolean): "down" | "repeat" | "up" {
  if (type === "keyup") {
    return "up";
  }
  return repeat ? "repeat" : "down";
}

/** The mode the engine draws in for `mode`, with the system's choice `systemDark`. */
export function resolveMode(mode: Mode, systemDark: boolean): "light" | "dark" {
  if (mode === "system") {
    return systemDark ? "dark" : "light";
  }
  return mode;
}

/**
 * How many device pixels the backing store has along a side `css` CSS pixels long at `ratio`
 * device pixels per CSS pixel: `device`, the exact count `devicePixelContentBoxSize` gives, or
 * `round(css × ratio)` where the browser gives none.
 *
 * Chromium's device emulation, which its DevTools' device toolbar and Playwright use, scales
 * `devicePixelRatio` but not `devicePixelContentBoxSize`, so a count off `css × ratio` by more
 * than 2 pixels and more than 2 % is discarded; the looser band keeps exact counts under
 * sub-pixel layout rounding (LayoutUnit, nscoord) and browser-zoom ratio quantization.
 */
export function backingLength(css: number, device: number | undefined, ratio: number): number {
  const scaled = css * ratio;
  const estimate = Math.round(scaled);
  const tolerance = Math.max(2, scaled * 0.02);
  return device !== undefined && Math.abs(device - scaled) <= tolerance ? device : estimate;
}
