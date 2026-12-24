# 0068: A lite web build of the engine, drawn with Canvas2D, that grows into the full engine

- Status: accepted
- Amended by:
  - [ADR 0070](0070-performance-budgets.md): the crosshair is drawn on a canvas of its own
  - #345 (session): the feeds' key column, older rows that overlap, the click's value, and theme
    layer names and kinds the package lacks
  - #346 (package): text placement set on every frame, the `wasm-opt` step, settings checked
    against each kind's schema, and a series' columns checked when it is added
  - #347 (wrapper): how a theme layer is named, the backing store's size under device emulation,
    and backing-aligned logical sizes with `devicePixelRatio`
  - #527 (size): `wasm-opt` caps one-caller inlining at 20, converges and strips metadata
    sections, and the lite `.wasm` budget moves from 120,000 to 157,000 bytes gzipped (149,502
    bytes measured plus 5 %)
  - [ADR 0101](0101-smooth-edges.md): the wgpu frontend smooths the edges it doesn't snap
- Date: 2026-12-12
- Issue: #228, and #227 for the way up
- Work: #341 to #349 build the lite build (milestone M6), #350 to #355 the way up and the npm
  release (M7)
- Amends: [ADR 0053](0053-desktop-host-layering.md) (the plain chart moves out of
  `achart-desktop` into `achart-chart`)

## Context

DESIGN D1 keeps the core and the plugin host compiling to `wasm32` so the engine can run in a
browser, and [ADR 0005](0005-split-host-from-runtime.md) left a `Runtime` trait for a browser
backend. #227 asks for the whole engine in a browser: plugins on the browser's `WebAssembly` API,
browser I/O behind the host calls, and a JS/TypeScript API. #228 asks for something smaller first:
a candle chart on a web page, about the size of TradingView's Lightweight Charts (about 45 KB
gzipped), with its series and indicators compiled in and no plugin host.

The first user is the AChart website, a private repo of static pages built with Vite 8 and
TypeScript 7. It will load the chart as an ESM package with a `.wasm` file beside it. Each page
has a budget of 60 KB of gzipped JavaScript; the `.wasm` counts separately and should land in
#228's guess of 60 to 120 KB gzipped. Today the SMA plugin, which carries the core, the ABI and
the SDK, is 74 KB gzipped with no size tuning (`scripts/check-wasm-size.sh`).

These were settled with the user before this record:

- The lite build is a build of the engine's crates. There is no fork and no second, lighter
  engine.
- It comes first, because it is the smaller piece, and the website is its first user.
- The **way up**, a lite page moving to the full engine when it adds a plugin, is designed now. A
  page that starts with the lite chart can add a plugin later and get the full engine, the plugin
  host on the browser's runtime (#227), without switching libraries or rewriting its code.
  Lightweight Charts has no such path. So the lite build loads data, themes and series the way the
  full engine will.
- The package isn't published on npm, and nothing presents it as "a chart for your website",
  until the way up works. Until then only the website uses it.
- `wasm-bindgen`, `js-sys` and `web-sys` are the expected browser glue, but each needs a reason,
  and none of them may reach the core crates, which stay `no_std` (D1, ADR 0002).

What a chart needs end to end, from the crates as they are:

- a `Graph` (`achart-core`) with a source of rows and the indicator nodes;
- the series placed in panes (ADR 0065, being built in #285, #286, #287 and #316);
- the viewport, panes, crosshair, scales, ticks and locale formatting (`achart-view`);
- the draw commands and the theme (`achart-draw`, with ADR 0060's layers in #255 and ADR 0061's
  fonts and dashes in #266);
- something that turns input into pans, zooms and a crosshair, which today is `ChartView` in
  `achart-desktop`;
- a frontend that draws the commands and turns platform events into `achart_draw::input` events.

The candle series lives in `achart-market-series` and SMA and EMA in `achart-indicators`, both
first-party crates outside the engine (ADR 0030).

## Options

### How the browser draws

1. **wgpu on WebGPU or WebGL**, the desktop frontend as it is. One frontend everywhere, but wgpu
   and naga add megabytes of `.wasm`, and text needs a font shipped with the page (Inter is about
   300 KB) plus harfrust and skrifa. It can't fit the budget.
2. **Canvas2D from Rust**, through `web-sys`. The browser draws shapes and text, with the page's
   fonts, and the code that maps commands to canvas calls is Rust, testable next to the engine.
   Each canvas call crosses from WASM to JS.
3. **Canvas2D from TypeScript.** Rust writes the draw list into a buffer, and a TS player draws
   it. One crossing per frame and no `web-sys`, but the mapping is written in TS, where the
   engine's tests and `cargo mutants` don't reach, and a second language holds frontend rules
   such as pixel snapping and dashes.

### How the way up loads the plugin host

1. **One module with everything.** The plugin host is always there. Simple, but every page pays
   for the host and the runtime glue it doesn't use.
2. **A second module linked into the first at run time.** Rust has no stable dynamic linking for
   `wasm32-unknown-unknown`; `wasm-split` and similar tools are experimental and would bind the
   build to them.
3. **Two builds of one crate, and a hand-off.** The lite module has no host. When a page adds a
   plugin, the wrapper loads the full module, which is the same crate built with the plugin host,
   moves the chart's state across in formats the engine already has, and drops the lite module.
   The full module repeats the lite code, so the upgrade downloads it a second time.

### How the JS/TS API is typed

1. **Expose the `wasm-bindgen` classes directly**, with their generated `.d.ts`. Nothing to write
   by hand, but the API reads as Rust, and every Rust refactor changes it.
2. **A hand-written TS wrapper** over the generated bindings. The public API is designed for JS,
   stays the same between the lite and full modules, and the wrapper compiles against the
   generated `.d.ts`, so the two can't drift without `tsc` failing.

## Decision

Canvas2D from Rust (drawing option 2), two builds with a hand-off (way up option 3), and a
hand-written TS wrapper (typing option 2).

### Crates

Four crates join `crates/`, among them `achart-host-browser` for #227. A fifth, the package
crate, lives in `web/package/`:

| Crate | What it is | May depend on |
|---|---|---|
| `achart-chart` | The chart a user pans, zooms and reads: `ChartView` from `achart-desktop`, without winit. `no_std` + `alloc`. | `achart-core`, `achart-draw`, `achart-view`, `achart-series` |
| `achart-frontend-canvas` | The Canvas2D frontend: the `Canvas2d` trait, the mapping from draw commands to it, and `Measure` on top of it. `no_std` + `alloc`. | `achart-draw` |
| `achart-web` | The browser host, the web counterpart of `achart-desktop`: the graph, feeds, the chart, the theme stack, the state hand-off, and the `wasm-bindgen` exports. Feature `plugins` adds the plugin host. | `achart-core`, `achart-abi`, `achart-draw`, `achart-view`, `achart-series`, `achart-chart`, `achart-frontend-canvas`, `achart-workspace`; with `plugins`, `achart-host` and `achart-host-browser` |
| `achart-host-browser` | The `Runtime` of ADR 0005 on the browser's `WebAssembly` API (#227). | `achart-host`, `achart-core` |
| `achart-web-package` (in `web/package/`) | The `cdylib` that becomes the `.wasm`: `achart-web` plus the series and indicators compiled in. Feature `full` turns on `achart-web/plugins`. | `achart-web`, `achart-core`, `achart-series`, `achart-market-series`, `achart-indicators` |

`achart-chart` exists because the desktop and the web would otherwise each write the chart's
input handling and drawing, which D3 puts in the engine. `ChartView` uses winit only for
`PhysicalSize` and returns `DesktopError`; in the new crate it takes a plain size and returns an
error of its own, and `achart-desktop` depends on `achart-chart`.
#292, which makes `ChartView` draw the graph's series in panes, lands in the new crate. One-finger
pan and two-finger pinch join the mouse and wheel handling there, since the desktop needs them for
touchscreens too.

`achart-web` doesn't depend on market crates or plugins, as ADR 0053 rules for the desktop host.
The package crate chooses what is compiled in and hands `achart-web` a factory for those kinds, so
the host stays generic and another package could compile in other series.

`scripts/check-layering.sh` gets an entry for each crate with the lists above. `wasm-bindgen*`,
`js-sys` and `web-sys` join the patterns forbidden in the engine crates' dependency trees: every
crate that forbids `wgpu*` now forbids these too, including `achart-chart` and
`achart-frontend-canvas`. They are allowed in `achart-web`, `achart-host-browser` and
`achart-web-package`, which forbid `wgpu*`, `winit*`, `wasmtime*`, `wasmi*`, `extism*`, `pyo3*`
and `tokio*`. `achart-host` also forbids `achart-host-browser`, as it forbids the wasmtime backend.
The script's tree check reads each crate's default features only, so it gains an
`--all-features` pass; without it the trees behind `plugins` and `full` would go unchecked. CI's
`wasm32v1-none` check adds `achart-chart` and `achart-frontend-canvas`.

### The dependencies

- **`wasm-bindgen`** writes the JS glue for the exports: passing strings, slices and typed arrays,
  freeing Rust objects from JS, and the `.d.ts` the wrapper compiles against. Without it we would
  hand-write that glue and its memory rules for every export. The CLI must match the crate's
  version to the patch, so CI installs `wasm-bindgen-cli` at the version `Cargo.lock` holds.
- **`web-sys`** gives typed calls on `CanvasRenderingContext2d` and `TextMetrics`, with only
  those features turned on (#346 found no use for `HtmlCanvasElement`, and binds the context's
  `direction`, which `web-sys` lacks, in a `wasm-bindgen` import of its own). DOM events don't go
  through it: the TS wrapper listens for them and passes plain numbers and strings, so `web-sys`
  stays small.
- **`js-sys`** comes in with `web-sys` either way. `achart-web` and `achart-host-browser` use it
  directly only in the full build, for `WebAssembly.Module` and `WebAssembly.Instance` and the
  `host_call` import. The lite build has no direct use.

`wasm-pack` isn't used. The build script calls `cargo`, `wasm-bindgen` and `wasm-opt` itself,
which is three steps and pins each tool.

### Draw commands on Canvas2D

`achart-frontend-canvas` defines a trait with the calls the mapping makes, and draws a list onto
any implementation of it:

```rust
pub trait Canvas2d {
    fn save(&mut self);
    fn restore(&mut self);
    fn set_transform(&mut self, scale: f64, x: f64, y: f64);
    fn translate(&mut self, x: f64, y: f64);
    fn set_fill_style(&mut self, color: &str);
    fn set_stroke_style(&mut self, color: &str);
    fn set_line_width(&mut self, width: f64);
    fn set_line_cap(&mut self, cap: LineCap);
    fn set_line_dash(&mut self, pattern: &[f64]);
    fn set_line_dash_offset(&mut self, offset: f64);
    fn set_font(&mut self, font: &str);
    fn begin_path(&mut self);
    fn move_to(&mut self, x: f64, y: f64);
    fn line_to(&mut self, x: f64, y: f64);
    fn close_path(&mut self);
    fn rect(&mut self, x: f64, y: f64, width: f64, height: f64);
    fn fill(&mut self);
    fn stroke(&mut self);
    fn clip(&mut self);
    fn fill_rect(&mut self, x: f64, y: f64, width: f64, height: f64);
    fn fill_text(&mut self, text: &str, x: f64, y: f64);
    fn measure_text(&mut self, text: &str) -> TextSize;
}

pub fn draw(commands: &[Command], theme: &Theme, surface: Surface, canvas: &mut impl Canvas2d);
```

`Surface` holds the size in CSS pixels and the device pixel ratio. `achart-web` implements
`Canvas2d` for `web_sys::CanvasRenderingContext2d` in about a hundred lines that only forward.

Draw commands are in CSS pixels, which are logical pixels on every host, so a theme's 1-pixel
line is as thick on the desktop as in a browser. The desktop draws in physical pixels today; #358
changes that. Each frame starts with `set_transform(ratio, 0, 0)` and a
`fill_rect` over the surface in `color.background`, as the wgpu frontend clears to it. The
mapping for each command:

- **`FillRects`**: one path with a `rect` per rectangle and one `fill`. Each edge is snapped to
  the device pixel grid, `round(x * ratio) / ratio`, and a rectangle with a width or height above
  0 keeps at least one device pixel, so a thin candle body doesn't vanish.
- **`FillTriangles`**: one path with `move_to`, two `line_to` and `close_path` per triangle, and
  one `fill`. Filling the triangles of an area as one path leaves no seams between them.
- **`Segments`** and **`Polyline`**: one path and one `stroke`, with a `move_to` for each segment
  and one `move_to` and `line_to`s for a polyline. A horizontal or vertical segment is snapped so
  the line covers whole device pixels: its device width is `max(1, round(width * ratio))`, and its
  centre lies on a pixel centre when that width is odd and on a pixel edge when it's even. Other
  lines keep their positions. A line width of 0 draws nothing.
- **`StrokeRects`** (#389): one path and one `stroke`. Each rectangle's edges snap as a
  `FillRects` rectangle's do, and its `rect` moves in by half the line's device width on each
  side, so the line covers whole device pixels inside the edges. A rectangle at most twice the
  line's width across or down has no inside left, and goes in one `fill` in the line's colour
  after the stroke. A dashed outline is a polyline around the moved-in rectangle from its
  top-left corner.
- **`Text`**: `fill_text` at the origin, the left end of the baseline. The package's `Canvas2d`
  sets `textBaseline = "alphabetic"`, `textAlign = "left"` and `direction = "ltr"` at the start
  of every frame, so the trait has no setters for them. Every frame rather than once, because
  setting a canvas's width or height on a resize resets its context; `ltr`, because a page whose
  `dir` is `rtl` would otherwise turn `left` into the end of each label. The font string is `"<weight> <size>px <families>"`. A family the
  theme names, such as Inter, goes in quotes; the generic families of ADR 0061 map to CSS ones: `ui`
  to `system-ui, sans-serif`, `mono` to `ui-monospace, monospace`, `serif` to `serif`. A size of 0
  draws nothing.
- **Clip** (#290): `save`, `translate` by the offset, a `rect` path, `clip`, the commands inside,
  `restore`. The mapping keeps the sum of the translations, so snapping still lands on device
  pixels inside a translated clip.
- **Dashes** (#266): `set_line_dash` with the pattern times the line width drawn, and
  `set_line_cap(LineCap::Butt)` for ADR 0061's square-cut ends. A pattern with a drawn length of 0
  needs round dots, which one stroke can't mix with square ends, so it strokes twice: the pattern
  with butt caps, which skips the zero lengths, then a pattern that draws only the dots with round
  caps, its dash offset putting the first dot where it lies in the pattern. Canvas starts the
  pattern again at each subpath, at the dash offset, which is where ADR 0061 restarts it for
  `Segments`. The mapping copies what the wgpu frontend does around the pattern. A pattern whose
  repeat is under 2 pixels draws solid. Only the part of a line within its width of the clip is
  drawn, starting at a whole repeat of the pattern so its dashes lie where they would on the
  whole line, and worked out in `f64`, as an `f32` is too coarse far along a long line. A polyline whose pattern has to start again partway in, after a point that isn't
  finite, strokes the path so far and starts a new one with the dash offset at that point.

Colours go to the canvas as `#rrggbbaa`. The mapping remembers the fill, stroke, width, dash and
font it last set and skips a call that sets the same value, since a list draws many commands in
the same few colours.

Text is shaped, drawn and measured by the browser, with the fonts the page loads. Measurements can
differ between browsers by a fraction of a pixel, which moves layout such as an axis's width and
never a graph output, so D8 is untouched. `CanvasMeasure` implements `achart_draw::text::Measure`
(#302) with `measure_text`, reading the advance from `width` and the ascent and descent from
`fontBoundingBoxAscent` and `fontBoundingBoxDescent`, and caches results by font and text. `Measure`
also reports where a caret may stop. The lite build has no text fields, so `CanvasMeasure` reports
every `char` boundary, which is wrong only inside combined characters; the full build will take
grapheme boundaries from `Intl.Segmenter` once panels come to the web. When a web font finishes
loading, `document.fonts` fires `loadingdone`, and the wrapper clears the cache and redraws.
Canvas2D has no switch for tabular figures, so prices line up only if the page's font draws its
figures tabular by default.

One canvas draws the whole chart, and a frame redraws all of it. Level of detail bounds the marks
to a few per pixel column (§5), so a 1,200-pixel chart is a few thousand canvas calls a frame
whatever the number of rows. If the benchmark below shows a crosshair move costing more than 4 ms,
the crosshair moves to a second canvas over the first.

### Input

The wrapper listens on the canvas and calls `achart-web` with plain values, which it turns into
`achart_draw::input` events in CSS pixels relative to the canvas:

- **Pointer events.** `pointerType` `mouse` or `pen` becomes `Input::Pointer`; `touch` becomes
  `Input::Touch`, with the `pointerId` as the finger. A press calls `setPointerCapture`, so a drag
  that leaves the canvas still pans it. `pointercancel` is `TouchPhase::Cancelled`. The canvas has
  `touch-action: pan-y`, so a vertical swipe still scrolls the page, while a horizontal drag pans
  the chart and a pinch zooms it.
- **Wheel.** `deltaMode` 0 is `WheelDelta::Pixels` and 1 is `Lines`, with both deltas negated as
  `WheelDelta`'s documentation says. Page-sized deltas (`deltaMode` 2) count as 3 lines. By
  default the chart takes the wheel only while it has focus, so a page scrolls past a chart
  instead of getting stuck on it; `wheel: "always"` and `"never"` change that, and the wrapper
  calls `preventDefault` only when the chart takes the event.
- **Keys.** The canvas gets `tabindex="0"`, and `keydown` and `keyup` while it has focus become
  `KeyEvent`s, with `key` from `event.key` and `unmodified` from `event.code` read through the
  layout map where the browser has one. `achart-chart` handles Home and the arrow, plus and minus
  keys, as the desktop's view does.

Modifier keys come from the event's `shiftKey`, `ctrlKey`, `altKey` and `metaKey`.

### Size and redraws

`createChart(container)` adds a canvas that fills the container, so the page sizes the chart with
CSS. A `ResizeObserver` on the canvas reads `devicePixelContentBoxSize` where the browser has it,
which gives the backing store's exact size in device pixels, and otherwise
`round(contentRect × devicePixelRatio)`. Chromium's device emulation, which DevTools' device
toolbar and Playwright use, scales `devicePixelRatio` but not `devicePixelContentBoxSize`, so the
wrapper takes the rounded size when the exact one differs from `contentRect × devicePixelRatio` by
more than 2 pixels and more than 2 %, keeping exact counts under sub-pixel layout rounding and
browser-zoom ratio quantization. A `matchMedia` resolution-range listener catches a ratio that
changes without a resize, as when a window moves to another screen or the user zooms the page,
without stalling on fractional ratios. Either one sets the canvas's backing size, gives the engine
the backing-aligned logical size (`device / ratio`) and `ratio`, and draws at once inside the
callback so the browser never shows a stretched frame.

Everything else marks the chart dirty and asks for one `requestAnimationFrame`. A frame draws only
if something changed, so an idle chart costs nothing, and a burst of `append` calls draws once.

### Data

Rows reach the graph through a **feed**: a native source node in `achart-web` with the kind
`achart.feed`, whose settings name its schema (`bars`: `time`, `open`, `high`, `low`, `close`,
`volume`; `points`: `time`, `value`). The key column is `time`, as in `achart-sources` and the
series of `achart-market-series`. The host queues the rows it's given and wakes the node with
`Graph::wake`, and the node emits them on its next step as the D7 changes:

| Wrapper call | Change |
|---|---|
| `setData(rows)` | `reset` |
| `append(rows)` | `append` |
| `updateLast(row)` | `update_last` |
| `prepend(rows)` | a revise that inserts the older rows, as a source sends rows it loads late ([ADR 0036](0036-load-older-rows.md), [ADR 0050](0050-rows-a-source-brings-in-late.md)) |

The wrapper packs rows into one `Float64Array` per column and passes each in one call, so the
page's objects are read once and never cross one at a time. A time is a JS number of milliseconds
since the Unix epoch, which the host rounds to nanoseconds; `null`, `undefined` and `NaN` values
are missing values (ADR 0015). The dataset's checks run as for any source: rows out of time order
throw a `ChartError` naming the first bad row, and the graph keeps what it had. `prepend` keeps
only the rows dated before the feed's first row, as `Dataset::rows_before` does for a source, so
a fetch that overlaps the rows the feed has adds none of them twice and the feed's own rows win.
After each call that changes rows, and after `setRange`, the host checks whether the view now
reaches a feed's first row, so an `older` event follows a `prepend` that didn't fill the view.

The host steps the graph after each call with the time the wrapper passes from `Date.now()`,
never letting it go back, as `achart-desktop` does (ADR 0053). The engine reads no clock. The
lite build sets `Graph::set_undo_limit(0)`, since a page has no undo, and keeps no journal.

The full build uses the same feeds. A plugin source, added with `addSource`, is another way in,
and the page can mix both.

### Themes

A theme reaches the chart as a theme file, the format of ADR 0060 and 0061 that the desktop host
reads, through `achart-draw`'s parser and resolver. The app's themes in JSON are its prototype's
and move to theme files (TJKDev1/achart-app#7). The website imports those same files, with Vite's
`?raw`, so the website and the app look the same. The engine gets no JSON theme reader, since that
would be a second format to keep in step.

`setTheme` takes the text of a theme file, or a plain object that the wrapper writes out as one:
top-level `name: value` pairs, and `light` and `dark` objects for the two sections. An array is a
stack of layers, bottom first, so a page can put its own overrides on the AChart theme. A page
has no folder of themes to look names up in, and a theme file holds no name of its own, so the
caller names each layer: the session takes `ThemeText { name, text }`, and the wrapper decides how
a `ThemeInput` gets its name (#346). The bottom layer's `base`, `default` without one, picks the
built-in theme the stack lies on. A higher layer's `base` must name that built-in theme or a
layer lower in the array; a different built-in theme partway up the stack is refused, as is a
name the stack doesn't hold. The wrapper calls a layer by its place in the array, `"0"` at the
bottom, unless the page passes it as `{ name, theme }`, so `{ base: "brand" }` can build on
`{ name: "brand", theme: … }`. The topmost layer that gives `modes` fixes the mode, as the desktop's
chain does. `setTheme` returns `Theme::warnings()` as an array of `{ layer, token, message }`, with
`layer` counted in the page's array.

`mode` is `"light"`, `"dark"` or `"system"`, which follows `prefers-color-scheme` through
`matchMedia` and switches live. `prefers-reduced-motion` sets every duration token to 0, as
ADR 0060 has the desktop host do.

### Locale and time zone

The wrapper fills the engine's `Locale` (ADR 0019) from `Intl.NumberFormat` and
`Intl.DateTimeFormat` for the `locale` option, which defaults to `navigator.language`. With
`timeZone: "local"`, the default, it builds the `ZoneOffsets` for the data's span from
`Date.prototype.getTimezoneOffset`, probing a day apart and bisecting each change to the minute,
and sends them again when the span grows past them. `timeZone: "utc"` sends one offset of 0. The
engine bundles no zone rules either way.

### The JS/TS API

The wrapper is hand-written TypeScript in `web/src/`, compiled with `tsc` in strict mode to ESM
with `.d.ts` files. It compiles against the `.d.ts` that `wasm-bindgen` generates, which is
internal. The public API:

```ts
export function createChart(container: HTMLElement, options?: ChartOptions): Promise<Chart>;

export interface ChartOptions {
  theme?: ThemeInput | ThemeInput[];
  mode?: "light" | "dark" | "system";        // default "system"
  locale?: string;                           // default navigator.language
  timeZone?: "local" | "utc";                // default "local"
  wheel?: "focused" | "always" | "never";    // default "focused"
  legend?: boolean;                          // default true
  label?: string;                            // the canvas's aria-label
  engine?: "lite" | "full";                  // default "lite"; "full" starts on the plugin host
}

export type Time = number;                   // milliseconds since the Unix epoch, UTC
export interface Bar { time: Time; open: number; high: number; low: number; close: number; volume?: number | null }
export interface Point { time: Time; value: number | null }
export type Columns<Row> = { [K in keyof Row]-?: Float64Array | Row[K][] };
export type ThemeInput = string | ThemeObject;
export type Input = Feed<Bar> | Feed<Point> | Indicator | Source;

export interface Chart {
  addBars(rows?: Bar[] | Columns<Bar>): Feed<Bar>;
  addPoints(rows?: Point[] | Columns<Point>): Feed<Point>;
  addSource(kind: PluginId, settings?: Settings): Source;
  addIndicator(kind: IndicatorKind | PluginId, input: Input, settings?: Settings): Indicator;
  addSeries(kind: SeriesKind | PluginId, input: Input, options?: SeriesOptions): Series;
  addPane(options?: { height?: number }): Pane;
  addCandles(rows?: Bar[] | Columns<Bar>, options?: SeriesOptions): CandleSeries;
  addLine(rows?: Point[] | Columns<Point>, options?: SeriesOptions): LineSeries;

  setTheme(theme: ThemeInput | ThemeInput[]): ThemeWarning[];
  setMode(mode: "light" | "dark" | "system"): void;
  setRange(range: { from: Time; to: Time } | null): void;   // null shows every row
  on<E extends keyof ChartEvents>(event: E, handler: (e: ChartEvents[E]) => void): () => void;

  addPlugin(source: string | URL | ArrayBuffer, options?: { grants?: Grants }): Promise<Plugin>;
  destroy(): void;
}

export interface Feed<Row> {
  setData(rows: Row[] | Columns<Row>): void;
  append(rows: Row | Row[] | Columns<Row>): void;
  updateLast(row: Row): void;
  prepend(rows: Row[] | Columns<Row>): void;
  remove(): void;
}

export type SeriesKind = "candles" | "line" | "area" | "baseline" | "histogram";
export type IndicatorKind = "sma" | "ema";
export type PluginId = `${string}.${string}`;

export interface ChartEvents {
  crosshair: { time: Time; values: Map<Series, number | null> } | null;
  click: { time: Time; value: number | null; pane: Pane };   // null in a pane without rows
  range: { from: Time; to: Time } | null;
  older: { feed: Feed<Bar | Point>; before: Time };   // the view reached the first row
  error: ChartError;
}
```

`addCandles` and `addLine` are a feed and a series in one call; the returned series has the feed's
`setData`, `append`, `updateLast` and `prepend`. An `Input` is a feed, a plugin source or an
indicator, and an indicator's settings are the settings of the node it adds, with the names its
schema gives (ADR 0040), so `{ column: "close", period: 20 }` reaches the native SMA in the lite
build exactly as it would reach the SMA plugin. `"sma"` is the node kind `achart.sma`, the SMA
plugin's id. A kind the package doesn't compile in, such as another plugin's id, is refused at the
call with a `ChartError` that says the full engine is needed. The session fills in the settings a page
leaves out with the kind's defaults and checks them against the kind's schema (ADR 0040), as the
desktop host checks a plugin's, so the lite and full builds refuse the same settings: a native
kind's schema is the one its plugin declares, which the kind's crate holds, such as
`Sma::SETTINGS`. `addSeries` binds the series with its settings and checks it against its
input's columns at the call, so a line of `close` on a feed of points is a `ChartError` there and
not a failure when drawn. The session asks the package's
factory: a node kind it builds has a settings version, and a series kind is one it can start an
instance of, which the session starts and drops to find out. Series options are the series' settings (ADR 0065), with colours as theme
tokens or colours (ADR 0039).

Events come out of Rust as return values: each input call returns the events it caused, as a
small array the wrapper decodes and dispatches. Rust holds no JS callbacks, so there is no closure
to leak and no re-entry from a handler into the engine while it is borrowed.

`destroy` removes the listeners, disconnects the observers, cancels the pending frame, frees the
engine's objects and removes the canvas. With `panic = "abort"` a panic shows up as a trap, and the
lints keep panics out of library code. A chart whose module trapped emits `error` once and stops
drawing.

Several charts on one page share one instance of the module, each with its own engine object.

### Packaging

`web/` holds the package:

```
web/
  package/        achart-web-package, the cdylib (a workspace member)
  src/            the TypeScript wrapper
  test/           TS unit tests and the browser smoke test
  package.json    "private": true until the public release
  tsconfig.json
```

`scripts/build-web.sh` builds both modules and the wrapper into `web/dist/`. The two builds write
the same file in `target/`, so each runs its three steps before the other starts, the lite one
without features and the full one with `full`:

1. `cargo build -p achart-web-package --profile web --target wasm32-unknown-unknown`;
2. `wasm-bindgen --target web --out-name achart_lite` (or `achart_full`);
3. `wasm-opt -Oz --one-caller-inline-max-function-size 20 --converge --flatten --rereloop -Oz -Oz
   --strip-debug --strip-producers --strip-target-features`, with the features `rustc`'s target enables named
   one by one (`--enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext
   --enable-mutable-globals --enable-reference-types --enable-multivalue`), never `--all-features`,
   which would let it use features some browsers lack. Unrestricted one-caller inlining shrinks
   the raw module but compresses worse: on the first lite build turning it off saved 19,500 bytes
   gzipped; after #527's size cuts, capping it at 20 instructions with `--converge` and stripping
   custom metadata sections saves another 798 bytes gzipped. `--flatten --rereloop` builds the
   control flow anew from flat code, and with the two passes of `-Oz` after it that saves 681 more
   (#1036).

Then `tsc` compiles the wrapper.

The entry point imports the lite glue, and locates its `.wasm` with
`new URL("./achart_lite_bg.wasm", import.meta.url)`, which Vite and other bundlers copy as an
asset. The full glue is behind a dynamic `import()`, so a bundler puts it in its own chunk that a
page loads only on the way up. A page with a Content Security Policy needs `'wasm-unsafe-eval'`
in `script-src`.

The workspace's `Cargo.toml` gets the profile:

```toml
[profile.web]
inherits = "release"
opt-level = "z"
lto = "fat"
codegen-units = 1
panic = "abort"
strip = true
```

Until the public release, the website gets the package as a tarball: a `web-v*` tag builds it,
runs `npm pack`, and attaches the tarball to a GitHub release that the site's `package.json`
names by URL. The repo is public, so the tarball is too; nothing points people to it.

### Size budget

`scripts/check-web-size.sh` builds the package and fails CI when either is over its budget:

- the lite `.wasm`, gzipped at level 9: 170,500 bytes (#527 amended #228's initial 120,000-byte
  guess to the measured 149,279 bytes plus 5 % on macOS with `wasm-opt` 134, 342,335 bytes raw).
  Each later raise says why in its commit, as `check-wasm-size.sh` asks. #597 raised it to
  158,000 bytes: readouts that match their axis's decimals and a significant-digit cap on
  `Precision::Auto` (ADR 0076) add about 650 bytes, and `main` measured 156,488 on CI. #677
  raised it to 159,000 bytes: the canvas frontend draws the new shadow command's bands, about
  650 bytes, which took the build from 157,460 bytes on CI to 158,100 locally. #826 raised it to
  160,000 bytes: the grid adds 523 bytes, which took the build from 158,318 bytes to 158,841
  locally and to 159,307 on CI. CI's Linux build comes out larger than one on macOS, here by 466
  bytes, so leave room for that when a budget follows a local number. #827 raised it to 164,000
  bytes for several changes that were ready at once, since each fits a budget of its own but not all
  of them together. The last-price line and the value tags add 2,510 bytes, which took the build
  from 158,920 bytes to 161,430 locally: drawing the tags is 475 of them, moving them apart 200,
  picking a text colour that reads on any fill 154 and the time left in the bar 100. Titled legend
  rows (#848) add 443 bytes and axis margins (#838) about 130, and the three together measured
  162,049 locally, about 162,500 on CI. The rest is for the indicator kernels (#854), whose build
  measured 160,031 on CI before #827, and the candles' `hollow` setting (#837). #851 raised it to
  165,000 bytes: a range that follows the newest bar at a fixed width adds 1,563 bytes, which took
  the build from 161,754 bytes to 163,317 locally, about 163,790 on CI. The legend rows and the
  kernels, which #827 counted and which aren't merged yet, need about 1,170 more. Once #886 and
  the first kernels (#854, #856) were both on `main`, CI measured 165,021 bytes, 21 over, so the
  budget went to 165,500 bytes. #874 raised it to 168,000
  bytes: the room for the legend and the changes to the line between panes (#875) add 2,909 bytes to
  the 165,021 that `main` measured on CI. #1036 raised it to 170,500 bytes: a tag with the value
  and one with the time at the crosshair belong in the lite chart. They add 2,065 bytes, which took
  the build from 167,908 bytes to 169,973 on CI.
- the lite JS, the wrapper and the glue bundled and minified with esbuild, leaving out the full
  chunk, then gzipped: 12,000 bytes, which leaves the website 48 KB of its 60 KB.

The full `.wasm` and its chunk are reported, without a budget until the way up works.

#527 brought the lite `.wasm` down from 237,866 bytes gzipped (600,629 raw) at `cef18bb` — and
~241.8 KB after #531, #534 and #542 landed on `main` — to 149,279 bytes gzipped (342,335 raw)
without adding dependencies or changing public APIs: replacing internal `BTreeMap` and `BTreeSet`
tables with fixed token slots and sorted lists, dropping `core::num::dec2flt` and `flt2dec`,
encoding `Settings` directly instead of pulling in `rmp`, replacing heavy `libm` trig, power, cube
root and `fmod` routines with small IEEE-754 helpers, keeping `Debug` impls off `Dataset` and
`Node`, indirection on unused open-repair history, flattening nested `core::iter` adapter chains,
and tuning `wasm-opt`.

120,000 bytes isn't reachable on stable Rust without breaking public APIs or adding dependencies.
In a `twiggy` audit of the tuned module, about 101 KB gzipped is the engine's own code across the
eleven crates compiled in (`achart-core` 22.3 KB, `achart-web` and package 19.6 KB, `achart-draw`
theme 17.7 KB, `achart-view` 17.6 KB, `achart-chart` 12.2 KB, series and indicators 5.8 KB,
`achart-frontend-canvas` 2.0 KB, other `achart-draw` 1.9 KB, `achart-abi` 1.6 KB). The rest is
`core` and `alloc` (`Vec`, `core::iter`, error `Display`, `u128` division), `dlmalloc` (2.9 KB),
`wasm-bindgen` glue (2.9 KB), the public `Layer` `BTreeMap<Token, Value>` (2.7 KB), remaining
`libm` (2.4 KB) and the data segment (10.1 KB). Three optional cuts remain outside this record's
stable-Rust, no-new-dependency rules: a small allocator crate (`lol_alloc` or `talc`, about 2 to
2.5 KB gzipped; needs asking first), nightly `-Z build-std` with `panic_immediate_abort` and
`-Zlocation-detail=none` (about 2 to 4 KB), and replacing `Layer`'s public `BTreeMap` fields (about
2.5 KB, a breaking API change). Even all three together stay above 140,000 bytes.

### Tests

- **The Canvas2D mapping, without a browser.** `achart-frontend-canvas` has a `Recorder` that
  implements `Canvas2d` by recording each call. Table-driven tests draw one command at a time and
  compare the calls: rectangles with one fill, snapped edges at ratios 1, 1.5 and 2, the odd and
  even width rule, triangles as one path, the font string for each family, tokens resolved
  against a theme, the two strokes of a dotted dash, clips nested in save and restore, and the
  skipped repeated styles. They run natively, so `cargo mutants` covers them.
- **The host, without a browser.** `achart-web` keeps everything but the exports and the
  `web-sys` forwarding in plain Rust, a `Session` that takes rows, input and a size and returns
  draw lists and events. Its tests run natively: feeds to series, pans and zooms, the events an
  input returns, themes and their warnings.
- **The hand-off, without a browser.** A test builds a session with candles, an SMA, a second
  pane, a theme and a panned view, exports its state, imports it into a session built with the
  `plugins` feature, and checks that both draw the same list to the bit.
- **The wrapper.** TS unit tests with `node --test` for what doesn't need a DOM: packing rows into
  columns, writing a theme object as a file, decoding events.
- **A headless browser.** A Playwright test on Chromium, Firefox and WebKit loads a page with a
  chart of 500 bars and an SMA at a device scale factor of 2, and checks:
  - no console errors;
  - the canvas's backing size is the container's times 2;
  - the pixel at a known candle's body has `color.up`;
  - a wheel over the focused chart emits `range`;
  - resizing the container redraws at the new size;
  - `setTheme` changes the background pixel;
  - `addPlugin` with the random-walk test plugin moves the chart to the full module without
    changing the plot's pixels, and a line on `addSource("test.random-walk")` then draws;
  - `destroy` leaves no canvas and no listener that fires.

  It also times 100 crosshair moves over a chart of 100,000 bars and reports the slowest frame
  for the 4 ms check above.

CI gets a `web` job: install `wasm-bindgen-cli` at the locked version and `wasm-opt` at a pinned
binaryen release, `npm ci` in `web/`, `scripts/build-web.sh`, `scripts/check-web-size.sh`,
`tsc --noEmit`, the TS unit tests and the Playwright test. The Rust tests run in the workspace's
usual jobs.

### The way up

The full module is the same package crate built with `full`. It compiles in the same native series
and indicators and the same feed, and adds the plugin host and `achart-host-browser`. Nothing a
page wrote for the lite build changes.

`chart.addPlugin(source, { grants })` on a lite chart does this:

1. In parallel: `import()` the full chunk, compile `achart_full_bg.wasm` with
   `WebAssembly.compileStreaming`, and fetch the plugin's bytes. The lite chart keeps drawing
   and taking input meanwhile.
2. Ask the lite engine for its state: the `workspace.json` that `achart-workspace` writes, with
   the graph's nodes, series and placements and the chart's panes and viewport, and beside it
   each feed's rows, as one `Float64Array` per column. `workspace.json`, the desktop's save
   format, holds neither the feeds' rows nor the theme (the desktop keeps themes in its
   settings), so the wrapper passes the rows and its copy of the options alongside it: the theme
   layers, mode, locale, time zone, legend and the pointer's last position.
3. Build a full engine on the same canvas from that state. Its factory builds the same native
   kinds, each feed starts with a `reset` of its rows, and the graph steps once. `Graph::load`
   gives each node and series its saved id and the layout keeps its pane ids, so the wrapper's
   handles name the same things in both engines. A node the factory didn't build or a connection
   it didn't make fails the hand-off.
4. Between two animation frames, the wrapper points the `Chart` at the full engine and frees the
   lite engine. The listeners and observers stay where they are, because they belong to the
   wrapper. The first frame the full engine draws matches the lite engine's last.
5. Load the plugin: the host reads its manifest and sections as on the desktop, refuses it if it
   asks for a permission outside `grants`, and adds its kinds. The promise resolves with the
   plugin, and the page uses its kinds by id, `chart.addIndicator("achart.rsi", bars, …)`. A
   plugin's node kind is its id, so a plugin whose id is a kind the package compiles in, such as
   the SMA plugin's `achart.sma`, is refused with a `ChartError`: the chart has that kind already,
   and a saved node of one kind must build the same node wherever it loads.

If any step before 4 fails, the chart stays on the lite engine and the promise rejects. A chart
already on the full engine skips to step 5. `createChart(el, { engine: "full" })` starts there.

On a web page the page's author chooses the plugins and grants their permissions in code, so the
web build has no trust screen; D9's "the user approves" is the page author here. A web app in which
end users install plugins would need ADR 0059's trust screens drawn in the browser, which is a
later decision.

How the browser runtime limits plugins (fuel, which browsers don't count, a memory cap, and
whether plugins run on the page's thread or in a worker) is #227's to decide in its own record,
inside ADR 0005's `Runtime` trait. The trait already fits the browser: it exposes no wasmtime
types, needs no `Send`, and hands out no memory slices. One rule holds for it now: the
`host_call` import is a JS closure that calls into Rust while the engine is calling the plugin,
so the runtime keeps the host's state apart from the exported `Chart` object that the call came
through, and never borrows that object a second time.

The web build has no panels, shells or trust screens; a page builds its own interface in HTML.

### Release

The order is: the lite build, used by the website; then the way up (#227); then the public npm
release. The package stays `"private": true`, and no docs or pages present it as a chart for other
websites, until a page can start lite and add a plugin. The package's npm name is chosen before
that release.

## Consequences

- The engine gets its first JavaScript: a `web/` folder with `package.json`, `npm ci` in CI, and a
  `web` job that needs Node, `wasm-bindgen-cli`, binaryen and Playwright's browsers. Dependabot
  watches `web/` for npm updates as it watches Cargo.
- `wasm-bindgen`, `web-sys` and `js-sys` enter `Cargo.lock`, and `cargo deny` checks them. The
  layering script keeps them out of every crate below `achart-web`.
- `achart-desktop` loses `ChartView`, which moves to `achart-chart` without winit's size type.
  #292 and the touch gestures land there and serve both hosts.
- The frontends draw the same draw list to different pixels: Canvas2D antialiases and snaps
  axis-aligned edges, and the browser shapes text with the page's fonts. Tests compare draw lists
  and canvas calls, never pixels across frontends.
- The way up downloads the shared code a second time, once, and the browser caches it. In return
  no page pays for the plugin host until it adds a plugin, and no tool beyond `wasm-bindgen` and
  `wasm-opt` is in the build.
- The lite and full builds must stay one crate with one feature between them. A kind compiled into
  one is compiled into the other, and the hand-off test checks that both draw the same list from
  the same state.
- The JS API is ours to keep stable once it's public. Until the public release it can change with
  the website as its only user.
- The lite build depends on series in the graph (#285, #286, #287, #316, #292), the clip command
  (#290), theme layers (#255) and their fonts and dashes (#266), and `Measure` (#302). The
  Canvas2D mapping of today's commands and the host's feeds can start before them.
