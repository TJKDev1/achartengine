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
  for (let index = 0; index < layers.length; index++) {
    const layer = layers[index] as unknown;
    if (
      layer === null ||
      (typeof layer !== "string" && typeof layer !== "object") ||
      Array.isArray(layer)
    ) {
      throw new ChartError(`theme layer ${index} must be a theme string or object`);
    }
    const named = isNamed(layer as ThemeInput)
      ? (layer as NamedTheme)
      : { name: String(index), theme: layer as string | ThemeObject };
    names.push(named.name);
    texts.push(typeof named.theme === "string" ? named.theme : themeFile(named.theme));
  }
  return { names, texts };
}

/**
 * `theme` written as a theme file: its top-level `name = value` lines first, which is where
 * `base` and `modes` must go, then its `light` and `dark` sections. A number is written as it
 * is and a string in quotes.
 *
 * @throws ChartError for a name a theme file can't hold, a string with a quote or a line break,
 *   a number that isn't finite, a value that isn't a string or number, or a section other than
 *   `light` and `dark`.
 */
export function themeFile(theme: ThemeObject): string {
  if (theme === null || typeof theme !== "object" || Array.isArray(theme)) {
    throw new ChartError("a theme must be a string or an object");
  }
  const lines: string[] = [];
  const sections: [string, ThemeSection][] = [];
  for (const [name, value] of Object.entries(theme)) {
    if (value === undefined) {
      continue;
    }
    if (value !== null && typeof value === "object") {
      if (Array.isArray(value)) {
        throw new ChartError(`the theme's ${name} must be a string or number, not an array`);
      }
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
      if (value === undefined) {
        continue;
      }
      lines.push(line(name, value));
    }
  }
  return lines.join("\n") + "\n";
}

/**
 * Distinguishes a `{ name, theme }` wrapper from a plain `ThemeObject`: a plain theme's top-level
 * entries are scalar tokens or `light`/`dark` sections, never an object or string under `theme`
 * paired with a string `name`.
 */
function isNamed(layer: ThemeInput): layer is NamedTheme {
  if (layer === null || typeof layer !== "object" || Array.isArray(layer)) {
    return false;
  }
  const { name, theme } = layer as Partial<Record<string, unknown>>;
  return (
    typeof name === "string" &&
    (typeof theme === "string" ||
      (theme !== null && typeof theme === "object" && !Array.isArray(theme)))
  );
}

/** Formats one `name = value` entry, rejecting syntax characters that could break the file grammar. */
function line(name: string, value: unknown): string {
  if (!/^[A-Za-z0-9_.-]+$/.test(name)) {
    throw new ChartError(`a theme file can't hold the name ${JSON.stringify(name)}`);
  }
  if (typeof value === "number") {
    if (!Number.isFinite(value)) {
      throw new ChartError(`the theme's ${name} is ${value}, not a finite number`);
    }
    return `${name} = ${value}`;
  }
  if (typeof value !== "string") {
    const kind = value === null ? "null" : typeof value;
    throw new ChartError(`the theme's ${name} must be a string or number, not ${kind}`);
  }
  if (/["\r\n]/.test(value)) {
    throw new ChartError(`the theme's ${name} holds a quote or a line break`);
  }
  return `${name} = "${value}"`;
}
