// The lite web build's entry point (ADR 0068): `createChart` and the public types.

import init, { Engine } from "./achart_lite.js";
import { checkOptions, mountChart } from "./chart.ts";
import { createCanvas, keyboardLayout } from "./dom.ts";
import { asChartError, ChartError, messageOf } from "./error.ts";
import { localeFor, type LocaleSetting } from "./locale.ts";
import type { Chart, ChartOptions } from "./types.ts";

export { ChartError } from "./error.ts";
export type * from "./types.ts";

/** The module, loaded and instantiated once for every chart on the page. */
let wasmModule: Promise<unknown> | null = null;

/**
 * A chart in a canvas that fills `container`, which the page sizes with CSS.
 *
 * @throws ChartError (as a rejection) for `engine: "full"` (#227), an invalid `mode`,
 *   `timeZone`, `wheel`, `legend`, `engine`, `locale` or `theme`, a module load failure, or a
 *   canvas without a 2D context.
 */
export async function createChart(container: HTMLElement, options: ChartOptions = {}): Promise<Chart> {
  const { mode, timeZone, wheel, legend } = checkOptions(options);
  const locale = localeOf(options.locale ?? (navigator.language || "en"));
  const [layout] = await Promise.all([keyboardLayout(), loadModule()]);
  const canvas = createCanvas(container, options.label);
  const context = canvas.getContext("2d");
  if (context === null) {
    canvas.remove();
    throw new ChartError("the browser gave the canvas no 2D context");
  }
  let engine: Engine;
  try {
    engine = new Engine();
  } catch (thrown) {
    canvas.remove();
    throw asChartError(thrown) ?? thrown;
  }
  return mountChart(
    { engine, canvas, context, locale, timeZone, mode, wheel, legend, layout },
    options.theme,
  );
}

/** Loads the module once. Bundlers copy the `.wasm` this URL names as an asset. */
function loadModule(): Promise<unknown> {
  wasmModule ??= init({ module_or_path: new URL("./achart_lite_bg.wasm", import.meta.url) }).catch(
    (thrown: unknown) => {
      wasmModule = null;
      throw new ChartError(`the chart's module didn't load: ${messageOf(thrown)}`);
    },
  );
  return wasmModule;
}

function localeOf(tag: string): LocaleSetting {
  try {
    return localeFor(tag);
  } catch (thrown) {
    throw new ChartError(`the locale ${tag} isn't one Intl knows: ${messageOf(thrown)}`);
  }
}
