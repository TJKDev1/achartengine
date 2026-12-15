// The lite web build's entry point (ADR 0068): `createChart` and the public types.

import init, { Engine } from "./achart_lite.js";
import { LiteChart } from "./chart.ts";
import { createCanvas, keyboardLayout } from "./dom.ts";
import { ChartError, messageOf } from "./error.ts";
import { localeFor, type LocaleSetting } from "./locale.ts";
import type { Chart, ChartOptions } from "./types.ts";

export { ChartError } from "./error.ts";
export type * from "./types.ts";

/** The module, loaded and instantiated once for every chart on the page. */
let module: Promise<unknown> | null = null;

/**
 * A chart in a canvas that fills `container`, which the page sizes with CSS.
 *
 * @throws ChartError (as a rejection) for `engine: "full"`, which needs the plugin host (#227),
 *   or a `locale` that isn't a BCP 47 tag.
 */
export async function createChart(container: HTMLElement, options: ChartOptions = {}): Promise<Chart> {
  if (options.engine === "full") {
    throw new ChartError("the full engine with the plugin host isn't built yet (#227)");
  }
  const locale = localeOf(options.locale ?? navigator.language);
  const [layout] = await Promise.all([keyboardLayout(), loadModule()]);
  const engine = new Engine();
  const canvas = createCanvas(container, options.label);
  const context = canvas.getContext("2d");
  if (context === null) {
    canvas.remove();
    engine.free();
    throw new ChartError("the browser gave the canvas no 2D context");
  }
  const chart = new LiteChart({
    engine,
    canvas,
    context,
    locale,
    timeZone: options.timeZone ?? "local",
    mode: options.mode ?? "system",
    wheel: options.wheel ?? "focused",
    layout,
  });
  if (options.theme !== undefined) {
    try {
      chart.setTheme(options.theme);
    } catch (thrown) {
      chart.destroy();
      throw thrown;
    }
  }
  return chart;
}

/** Loads the module once. Bundlers copy the `.wasm` this URL names as an asset. */
function loadModule(): Promise<unknown> {
  module ??= init({ module_or_path: new URL("./achart_lite_bg.wasm", import.meta.url) }).catch(
    (thrown: unknown) => {
      module = null;
      throw new ChartError(`the chart's module didn't load: ${messageOf(thrown)}`);
    },
  );
  return module;
}

function localeOf(tag: string): LocaleSetting {
  try {
    return localeFor(tag);
  } catch (thrown) {
    throw new ChartError(`the locale ${tag} isn't one Intl knows: ${messageOf(thrown)}`);
  }
}
