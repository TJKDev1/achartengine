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
  /**
   * The canvas's size or pixel ratio changed: CSS size, backing-store size in device pixels,
   * and `devicePixelRatio`.
   */
  resize(
    cssWidth: number,
    cssHeight: number,
    deviceWidth: number,
    deviceHeight: number,
    ratio: number,
  ): void;
  /** The animation frame the chart asked for. */
  frame(): void;
  colorScheme(dark: boolean): void;
  reducedMotion(reduced: boolean): void;
  fontsLoaded(): void;
}

/** The listeners on a canvas, the frame they share, and the page's starting media preferences. */
export interface DomBinding {
  /** Whether `prefers-color-scheme: dark` matched when the listeners were attached. */
  readonly dark: boolean;
  /** Whether `prefers-reduced-motion: reduce` matched when the listeners were attached. */
  readonly reduced: boolean;
  /** Asks for one animation frame, unless one is pending. */
  requestFrame(): void;
  cancelFrame(): void;
  /** Removes every listener and observer, and cancels the pending frame. */
  detach(): void;
}

/** The key each `KeyboardEvent.code` types with no modifier held, where the browser says. */
export type KeyLayout = ReadonlyMap<string, string>;

interface CssSize {
  width: number;
  height: number;
}

/** A canvas that fills `container`, focusable, with `label` as its accessible name when given. */
export function createCanvas(container: HTMLElement, label: string | undefined): HTMLCanvasElement {
  const canvas = document.createElement("canvas");
  // pan-y: a vertical swipe still scrolls the page, while a horizontal drag pans the chart and a
  // pinch zooms it.
  canvas.style.cssText = "display:block;width:100%;height:100%;touch-action:pan-y";
  canvas.tabIndex = 0;
  if (label !== undefined) {
    canvas.setAttribute("role", "img");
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
 * Listens on `canvas` and the page for what the chart needs, and calls `target`. Returns the
 * starting colour scheme and reduced-motion preference without calling `target` synchronously.
 */
export function bindDom(
  canvas: HTMLCanvasElement,
  target: DomTarget,
  wheel: WheelPolicy,
  layout: KeyLayout | null,
): DomBinding {
  const controller = new AbortController();
  const { signal } = controller;
  const size: CssSize = { width: 0, height: 0 };
  let observer: ResizeObserver | null = null;
  let media: { dark: boolean; reduced: boolean };
  try {
    listenForPointers(canvas, target, size, signal);
    if (wheel !== "never") {
      canvas.addEventListener(
        "wheel",
        (event) => {
          if (!takesWheel(wheel, isFocused(canvas))) {
            return;
          }
          event.preventDefault();
          const [x, y] = offset(canvas, event, size);
          target.wheel(event.deltaMode, event.deltaX, event.deltaY, x, y, modifierBits(event));
        },
        { signal, passive: false },
      );
    }
    const onKey = (event: KeyboardEvent): void => {
      const state = keyState(event.type === "keyup" ? "keyup" : "keydown", event.repeat);
      const unmodified = layout?.get(event.code) ?? event.key;
      if (target.key(state, event.key, unmodified, modifierBits(event))) {
        event.preventDefault();
      }
    };
    canvas.addEventListener("keydown", onKey, { signal });
    canvas.addEventListener("keyup", onKey, { signal });
    observer = observeSize(canvas, target, size, signal);
    media = listenForMedia(target, signal);
    document.fonts.addEventListener("loadingdone", () => target.fontsLoaded(), { signal });
  } catch (thrown) {
    observer?.disconnect();
    controller.abort();
    throw thrown;
  }

  let frame = 0;
  const cancelFrame = (): void => {
    if (frame !== 0) {
      cancelAnimationFrame(frame);
      frame = 0;
    }
  };
  return {
    dark: media.dark,
    reduced: media.reduced,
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
      observer?.disconnect();
      controller.abort();
    },
  };
}

function listenForPointers(
  canvas: HTMLCanvasElement,
  target: DomTarget,
  size: CssSize,
  signal: AbortSignal,
): void {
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
      if (name === "pointerdown" && (event.pointerType === "touch" || event.button === 0)) {
        // A drag that leaves the canvas still pans it.
        try {
          canvas.setPointerCapture(event.pointerId);
        } catch {
          // Synthetic events or a pointer that already ended can't be captured.
        }
      }
      const [x, y] = offset(canvas, event, size);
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
 * `devicePixelContentBoxSize` where the browser has it, and watches for a ratio that changes
 * without a resize, as when the window moves to another screen or the page is zoomed.
 */
function observeSize(
  canvas: HTMLCanvasElement,
  target: DomTarget,
  size: CssSize,
  signal: AbortSignal,
): ResizeObserver {
  let lastRatio = 0;
  const observer = new ResizeObserver((entries) => {
    const entry = entries.at(-1);
    if (entry === undefined) {
      return;
    }
    const box = entry.contentBoxSize[0];
    const width = box?.inlineSize ?? entry.contentRect.width;
    const height = box?.blockSize ?? entry.contentRect.height;
    const ratio = devicePixelRatio;
    size.width = width;
    size.height = height;
    lastRatio = ratio;
    const device = entry.devicePixelContentBoxSize?.[0];
    target.resize(
      width,
      height,
      backingLength(width, device?.inlineSize, ratio),
      backingLength(height, device?.blockSize, ratio),
      ratio,
    );
  });
  try {
    observer.observe(canvas, { box: "device-pixel-content-box" });
  } catch {
    // A browser without device-pixel-content-box, such as Safari, throws on the option.
    observer.observe(canvas);
  }
  watchRatio(signal, () => {
    const ratio = devicePixelRatio;
    if (ratio === lastRatio) {
      return;
    }
    const clientWidth = canvas.clientWidth;
    const clientHeight = canvas.clientHeight;
    if (clientWidth === 0 || clientHeight === 0) {
      return;
    }
    // Keep sub-pixel layout dimensions when layout didn't change (monitor switch), and take the
    // current layout size when zoom changed it before ResizeObserver ran.
    const width = size.width > 0 && Math.abs(clientWidth - size.width) < 1 ? size.width : clientWidth;
    const height =
      size.height > 0 && Math.abs(clientHeight - size.height) < 1 ? size.height : clientHeight;
    size.width = width;
    size.height = height;
    lastRatio = ratio;
    target.resize(width, height, Math.round(width * ratio), Math.round(height * ratio), ratio);
  });
  return observer;
}

/**
 * Calls `onChange` whenever `devicePixelRatio` leaves its current value. Uses a tight resolution
 * range rather than exact equality so fractional ratios from browser zoom still match the media
 * query and never stall.
 */
function watchRatio(signal: AbortSignal, onChange: () => void): void {
  const arm = (): void => {
    if (signal.aborted) {
      return;
    }
    const ratio = devicePixelRatio;
    const margin = Math.max(0.001, ratio * 0.001);
    const low = Math.max(0.001, ratio - margin).toFixed(4);
    const high = (ratio + margin).toFixed(4);
    const query = matchMedia(`(min-resolution: ${low}dppx) and (max-resolution: ${high}dppx)`);
    if (!query.matches) {
      return;
    }
    query.addEventListener(
      "change",
      () => {
        onChange();
        arm();
      },
      { signal, once: true },
    );
  };
  arm();
}

function listenForMedia(
  target: DomTarget,
  signal: AbortSignal,
): { dark: boolean; reduced: boolean } {
  const dark = matchMedia("(prefers-color-scheme: dark)");
  const reduced = matchMedia("(prefers-reduced-motion: reduce)");
  dark.addEventListener("change", () => target.colorScheme(dark.matches), { signal });
  reduced.addEventListener("change", () => target.reducedMotion(reduced.matches), { signal });
  return { dark: dark.matches, reduced: reduced.matches };
}

/** Whether `canvas` has focus, including inside a Shadow DOM tree. */
function isFocused(canvas: HTMLCanvasElement): boolean {
  return (canvas.getRootNode() as Document | ShadowRoot).activeElement === canvas;
}

/** Where `event` happened, in CSS pixels from the canvas's top-left corner. */
function offset(canvas: HTMLCanvasElement, event: MouseEvent, css: CssSize): [number, number] {
  const rect = canvas.getBoundingClientRect();
  const x = event.clientX - rect.left;
  const y = event.clientY - rect.top;
  if (rect.width > 0 && rect.height > 0 && css.width > 0 && css.height > 0) {
    return [x * (css.width / rect.width), y * (css.height / rect.height)];
  }
  return [x, y];
}
