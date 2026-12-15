// Theme layers as the engine takes them: the text of theme files, each with a name
// (ADR 0060, ADR 0061, ADR 0068, "Themes").

import { ChartError } from "./error.ts";
import type { NamedTheme, ThemeInput, ThemeObject, ThemeSection } from "./types.ts";

/** A stack of theme layers, bottom first, as `Engine.setTheme` takes them. */
export interface ThemeStack {
  names: string[];
  texts: string[];
}

/**
 * The layers of `theme`, one layer or an array of them bottom first, each as theme-file text
 * with a name: the one the page gave, or its place in the stack, `"0"` at the bottom.
 *
 * @throws ChartError for an object that can't be written as a theme file.
 */
export function themeStack(theme: ThemeInput | readonly ThemeInput[]): ThemeStack {
  const layers = Array.isArray(theme) ? theme : [theme];
  const names: string[] = [];
  const texts: string[] = [];
  layers.forEach((layer: ThemeInput, index) => {
    const named = isNamed(layer) ? layer : { name: String(index), theme: layer };
    names.push(named.name);
    texts.push(typeof named.theme === "string" ? named.theme : themeFile(named.theme));
  });
  return { names, texts };
}

/**
 * `theme` written as a theme file: its top-level `name = value` lines first, which is where
 * `base` and `modes` must go, then its `light` and `dark` sections. A number is written as it
 * is and a string in quotes.
 *
 * @throws ChartError for a name a theme file can't hold, a string with a quote or a line break,
 *   a number that isn't finite, or an object other than `light` and `dark`.
 */
export function themeFile(theme: ThemeObject): string {
  const lines: string[] = [];
  const sections: [string, ThemeSection][] = [];
  for (const [name, value] of Object.entries(theme)) {
    if (value === undefined) {
      continue;
    }
    if (typeof value === "object") {
      if (name !== "light" && name !== "dark") {
        throw new ChartError(`a theme's sections are light and dark, not ${name}`);
      }
      sections.push([name, value]);
      continue;
    }
    lines.push(line(name, value));
  }
  for (const [mode, values] of sections) {
    lines.push("", `[${mode}]`);
    for (const [name, value] of Object.entries(values)) {
      lines.push(line(name, value));
    }
  }
  return lines.join("\n") + "\n";
}

/** Whether `layer` carries the name the page gave it. */
function isNamed(layer: ThemeInput): layer is NamedTheme {
  if (typeof layer !== "object") {
    return false;
  }
  const { name, theme } = layer as Partial<Record<string, unknown>>;
  return typeof name === "string" && (typeof theme === "string" || typeof theme === "object");
}

/** The line `name = value`. */
function line(name: string, value: string | number): string {
  if (!/^[A-Za-z0-9_.-]+$/.test(name)) {
    throw new ChartError(`a theme file can't hold the name ${JSON.stringify(name)}`);
  }
  if (typeof value === "number") {
    if (!Number.isFinite(value)) {
      throw new ChartError(`the theme's ${name} is ${value}, not a finite number`);
    }
    return `${name} = ${value}`;
  }
  if (/["\r\n]/.test(value)) {
    throw new ChartError(`the theme's ${name} holds a quote or a line break`);
  }
  return `${name} = "${value}"`;
}
