// The canvas and the browser's listeners (ADR 0068, "Input" and "Size and redraws"). Each
// listener reads its event's fields and hands plain values to a `DomTarget`; what the values
// mean is decided in `input.ts` and the chart.

import {
  backingLength,
  keyState,
  modifierBits,
  pointerCall,
  takesWheel,
  type PointerAction,
  type PointerEventName,
  type TouchPhase,
  type WheelPolicy,
} from "./input.ts";

/** What the listeners call. */
export interface DomTarget {
  pointer(action: PointerAction, button: number, x: number, y: number, modifiers: number): void;
  touch(phase: TouchPhase, finger: number, x: number, y: number): void;
  wheel(mode: number, dx: number, dy: number, x: number, y: number, modifiers: number): void;
  /** Returns whether the chart acted on the key, so the page doesn't scroll as well. */
  key(state: "down" | "repeat" | "up", key: string, unmodified: string, modifiers: number): boolean;
  /** The canvas's size changed: in CSS pixels, and of its backing store in device pixels. */
  resize(cssWidth: number, cssHeight: number, deviceWidth: number, deviceHeight: number): void;
  /** The animation frame the chart asked for. */
  frame(): void;
  colorScheme(dark: boolean): void;
  reducedMotion(reduced: boolean): void;
  fontsLoaded(): void;
}

/** The listeners on a canvas, and the frame they share. */
export interface DomBinding {
  /** Asks for one animation frame, unless one is pending. */
  requestFrame(): void;
  cancelFrame(): void;
  /** Removes every listener and observer, and cancels the pending frame. */
  detach(): void;
}

/** The key each `KeyboardEvent.code` types with no modifier held, where the browser says. */
export type KeyLayout = ReadonlyMap<string, string>;

/** A canvas that fills `container`, focusable, with `label` as its accessible name. */
export function createCanvas(container: HTMLElement, label: string | undefined): HTMLCanvasElement {
  const canvas = document.createElement("canvas");
  // pan-y: a vertical swipe still scrolls the page, while a horizontal drag pans the chart and a
  // pinch zooms it.
  canvas.style.cssText = "display:block;width:100%;height:100%;touch-action:pan-y";
  canvas.tabIndex = 0;
  canvas.setAttribute("role", "img");
  if (label !== undefined) {
    canvas.setAttribute("aria-label", label);
  }
  container.append(canvas);
  return canvas;
}

/** The keyboard layout, from `navigator.keyboard`, which only Chromium has. */
export async function keyboardLayout(): Promise<KeyLayout | null> {
  type Keyboard = { getLayoutMap?: () => Promise<KeyLayout> };
  const keyboard = (navigator as Navigator & { keyboard?: Keyboard }).keyboard;
  try {
    return (await keyboard?.getLayoutMap?.()) ?? null;
  } catch {
    // A page in a cross-origin frame may not read the layout.
    return null;
  }
}

/**
 * Listens on `canvas` and the page for what the chart needs, and calls `target`. The colour
 * scheme and reduced motion are reported once at the start.
 */
export function bindDom(
  canvas: HTMLCanvasElement,
  target: DomTarget,
  wheel: WheelPolicy,
  layout: KeyLayout | null,
): DomBinding {
  const controller = new AbortController();
  const { signal } = controller;
  listenForPointers(canvas, target, signal);
  canvas.addEventListener(
    "wheel",
    (event) => {
      if (!takesWheel(wheel, document.activeElement === canvas)) {
        return;
      }
      event.preventDefault();
      const [x, y] = offset(canvas, event);
      target.wheel(event.deltaMode, event.deltaX, event.deltaY, x, y, modifierBits(event));
    },
    { signal, passive: false },
  );
  const onKey = (event: KeyboardEvent): void => {
    const state = keyState(event.type === "keyup" ? "keyup" : "keydown", event.repeat);
    const unmodified = layout?.get(event.code) ?? event.key;
    if (target.key(state, event.key, unmodified, modifierBits(event))) {
      event.preventDefault();
    }
  };
  canvas.addEventListener("keydown", onKey, { signal });
  canvas.addEventListener("keyup", onKey, { signal });
  const observer = observeSize(canvas, target, signal);
  listenForMedia(target, signal);
  document.fonts.addEventListener("loadingdone", () => target.fontsLoaded(), { signal });

  let frame = 0;
  const cancelFrame = (): void => {
    if (frame !== 0) {
      cancelAnimationFrame(frame);
      frame = 0;
    }
  };
  return {
    requestFrame() {
      if (frame === 0) {
        frame = requestAnimationFrame(() => {
          frame = 0;
          target.frame();
        });
      }
    },
    cancelFrame,
    detach() {
      cancelFrame();
      observer.disconnect();
      controller.abort();
    },
  };
}

function listenForPointers(canvas: HTMLCanvasElement, target: DomTarget, signal: AbortSignal): void {
  const names: PointerEventName[] = [
    "pointerdown",
    "pointermove",
    "pointerup",
    "pointercancel",
    "pointerleave",
  ];
  for (const name of names) {
    const listener = (event: PointerEvent): void => {
      const call = pointerCall(name, event.pointerType);
      if (call === null) {
        return;
      }
      if (name === "pointerdown") {
        // A drag that leaves the canvas still pans it.
        canvas.setPointerCapture(event.pointerId);
      }
      const [x, y] = offset(canvas, event);
      if (call.device === "touch") {
        target.touch(call.phase, event.pointerId, x, y);
      } else {
        target.pointer(call.action, event.button, x, y, modifierBits(event));
      }
    };
    canvas.addEventListener(name, listener, { signal });
  }
}

/**
 * Observes the canvas's size, reading the backing store's exact size from
 * `devicePixelContentBoxSize` where the browser has it, and a ratio that changes without a
 * resize, as when the window moves to another screen or the page is zoomed.
 */
function observeSize(canvas: HTMLCanvasElement, target: DomTarget, signal: AbortSignal): ResizeObserver {
  let css = { width: 0, height: 0 };
  const observer = new ResizeObserver((entries) => {
    const entry = entries.at(-1);
    if (entry === undefined) {
      return;
    }
    const box = entry.contentBoxSize[0];
    css = {
      width: box?.inlineSize ?? entry.contentRect.width,
      height: box?.blockSize ?? entry.contentRect.height,
    };
    const device = entry.devicePixelContentBoxSize?.[0];
    target.resize(
      css.width,
      css.height,
      backingLength(css.width, device?.inlineSize, devicePixelRatio),
      backingLength(css.height, device?.blockSize, devicePixelRatio),
    );
  });
  try {
    observer.observe(canvas, { box: "device-pixel-content-box" });
  } catch {
    // A browser without device-pixel-content-box, such as Safari, throws on the option.
    observer.observe(canvas);
  }
  const watchRatio = (): void => {
    const query = matchMedia(`(resolution: ${devicePixelRatio}dppx)`);
    query.addEventListener(
      "change",
      () => {
        const ratio = devicePixelRatio;
        target.resize(
          css.width,
          css.height,
          Math.round(css.width * ratio),
          Math.round(css.height * ratio),
        );
        watchRatio();
      },
      { signal, once: true },
    );
  };
  watchRatio();
  return observer;
}

function listenForMedia(target: DomTarget, signal: AbortSignal): void {
  const dark = matchMedia("(prefers-color-scheme: dark)");
  const reduced = matchMedia("(prefers-reduced-motion: reduce)");
  dark.addEventListener("change", () => target.colorScheme(dark.matches), { signal });
  reduced.addEventListener("change", () => target.reducedMotion(reduced.matches), { signal });
  target.colorScheme(dark.matches);
  target.reducedMotion(reduced.matches);
}

/** Where `event` happened, in CSS pixels from the canvas's top-left corner. */
function offset(canvas: HTMLCanvasElement, event: MouseEvent): [number, number] {
  const rect = canvas.getBoundingClientRect();
  return [event.clientX - rect.left, event.clientY - rect.top];
}
