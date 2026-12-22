//! The `wasm-bindgen` exports: the `Engine` class the TypeScript wrapper drives (ADR 0068).
//!
//! Each method turns its JS arguments into Rust values, calls [`Chart`], and turns the result
//! back, so it holds nothing to test without a browser. A refused call throws an `Error` named
//! `ChartError` with the session's message; the generated `.d.ts` types each result with the
//! types below.

use wasm_bindgen::prelude::wasm_bindgen;
use wasm_bindgen::{JsCast as _, JsValue};
use web_sys::CanvasRenderingContext2d;

use crate::canvas::WebCanvas;
use crate::chart::{Chart, FeedEdit, Packed};
use crate::input;
use crate::value::Value;

#[wasm_bindgen(typescript_custom_section)]
const TYPES: &str = r#"
/** An event a call caused, its kind first. Times are milliseconds since the Unix epoch. */
export type RawEvent =
  | ["crosshair", null]
  | ["crosshair", time: number, values: [series: number, value: number | null][]]
  | ["click", time: number, value: number | null, pane: number]
  | ["range", null]
  | ["range", from: number, to: number]
  | ["range", from: number, to: number, barWidth: number, room: number]
  | ["older", feed: number, before: number]
  | ["error", message: string];

/** A theme warning: the page's layer it is about, its token's name, and the message. */
export type RawWarning = [layer: number | null, token: string | null, message: string];

/** What an input did: whether to draw again, and the events it caused. */
export type Reaction = [redraw: boolean, events: RawEvent[]];

/** What adding a feed or an indicator returns: its id, and the events the step caused. */
export type Added = [id: number, events: RawEvent[]];

/** Settings as a flat list: a setting's name, then its value, for each setting. */
export type SettingList = (string | number | boolean)[];

/**
 * The locale's fields, in the order `setLocale` reads them. The separators and the minus sign
 * are one character each. Empty am and pm markers mean a 24-hour clock. The months are the 12
 * short month names, January first.
 */
export type LocaleFields = [
  decimalSeparator: string, groupSeparator: string, grouping: "none" | "thousands" | "indian",
  minusSign: string, percentSign: string,
  thousandsSuffix: string, millionsSuffix: string, billionsSuffix: string, trillionsSuffix: string,
  missingValue: string, dateOrder: "ymd" | "mdy" | "dmy", dateSeparator: string,
  timeSeparator: string, am: string, pm: string,
  ...months: string[],
];
"#;

/// A chart's engine, which the TypeScript wrapper's `Chart` class drives: rows, nodes, series,
/// panes, input, the theme, the locale and frames.
///
/// Rows arrive packed: `time` holds each row's time in milliseconds since the Unix epoch, and
/// `values` holds the schema's columns one after another, `time.length` values each: open,
/// high, low, close and volume for `bars`, and value for `points`. NaN is a missing value.
/// Both are `Float64Array`s, so a missing value can't become 0 on the way. Ids are whole
/// numbers from 0, and feeds and indicators share one numbering. A call that takes `now` steps
/// the graph at that time, the page's `Date.now()`.
#[wasm_bindgen]
#[derive(Debug)]
pub struct Engine {
    chart: Chart,
}

#[wasm_bindgen]
impl Engine {
    /// A chart with no rows, a size of 0, the engine's base theme in dark mode and UTC.
    ///
    /// # Errors
    ///
    /// Never throws with the package's kinds; the `Result` is `Session::new`'s.
    #[wasm_bindgen(constructor)]
    pub fn new() -> Result<Self, JsValue> {
        let chart = thrown(Chart::new())?;
        Ok(Self { chart })
    }

    /// Sets the canvas's size in CSS pixels.
    ///
    /// # Errors
    ///
    /// A `ChartError` if a side isn't a finite number of at least 0.
    #[wasm_bindgen(js_name = setSize)]
    pub fn set_size(&mut self, width: f64, height: f64) -> Result<(), JsValue> {
        thrown(self.chart.set_size(width, height))
    }

    /// Adds a feed of `schema` with the rows `time` and `values`, packed as the
    /// [`Engine`] says, at `now`.
    ///
    /// # Errors
    ///
    /// A `ChartError` if `schema` isn't `"bars"` or `"points"`, or for rows the feed refuses.
    #[wasm_bindgen(js_name = addFeed, unchecked_return_type = "Added")]
    pub fn add_feed(
        &mut self,
        #[wasm_bindgen(unchecked_param_type = r#""bars" | "points""#)] schema: &str,
        #[wasm_bindgen(unchecked_param_type = "Float64Array")] time: &[f64],
        #[wasm_bindgen(unchecked_param_type = "Float64Array")] values: &[f64],
        now: f64,
    ) -> Result<JsValue, JsValue> {
        let rows = Packed { time, values };
        thrown(self.chart.add_feed(schema, rows, now)).map(to_js)
    }

    /// Replaces the rows of `feed`, as `setData` does, with rows packed as the [`Engine`] says.
    ///
    /// # Errors
    ///
    /// A `ChartError` for a feed the chart lacks or rows it refuses.
    #[wasm_bindgen(js_name = setData, unchecked_return_type = "RawEvent[]")]
    pub fn set_data(
        &mut self,
        feed: f64,
        #[wasm_bindgen(unchecked_param_type = "Float64Array")] time: &[f64],
        #[wasm_bindgen(unchecked_param_type = "Float64Array")] values: &[f64],
        now: f64,
    ) -> Result<JsValue, JsValue> {
        self.edit(FeedEdit::SetData, feed, Packed { time, values }, now)
    }

    /// Adds rows after the rows of `feed`, packed as the [`Engine`] says.
    ///
    /// # Errors
    ///
    /// A `ChartError` for a feed the chart lacks or rows it refuses.
    #[wasm_bindgen(unchecked_return_type = "RawEvent[]")]
    pub fn append(
        &mut self,
        feed: f64,
        #[wasm_bindgen(unchecked_param_type = "Float64Array")] time: &[f64],
        #[wasm_bindgen(unchecked_param_type = "Float64Array")] values: &[f64],
        now: f64,
    ) -> Result<JsValue, JsValue> {
        self.edit(FeedEdit::Append, feed, Packed { time, values }, now)
    }

    /// Replaces the last row of `feed` with one row, packed as the [`Engine`] says.
    ///
    /// # Errors
    ///
    /// A `ChartError` for a feed the chart lacks or a row it refuses.
    #[wasm_bindgen(js_name = updateLast, unchecked_return_type = "RawEvent[]")]
    pub fn update_last(
        &mut self,
        feed: f64,
        #[wasm_bindgen(unchecked_param_type = "Float64Array")] time: &[f64],
        #[wasm_bindgen(unchecked_param_type = "Float64Array")] values: &[f64],
        now: f64,
    ) -> Result<JsValue, JsValue> {
        self.edit(FeedEdit::UpdateLast, feed, Packed { time, values }, now)
    }

    /// Adds the rows dated before the first row of `feed`, packed as the [`Engine`] says.
    ///
    /// # Errors
    ///
    /// A `ChartError` for a feed the chart lacks or rows it refuses.
    #[wasm_bindgen(unchecked_return_type = "RawEvent[]")]
    pub fn prepend(
        &mut self,
        feed: f64,
        #[wasm_bindgen(unchecked_param_type = "Float64Array")] time: &[f64],
        #[wasm_bindgen(unchecked_param_type = "Float64Array")] values: &[f64],
        now: f64,
    ) -> Result<JsValue, JsValue> {
        self.edit(FeedEdit::Prepend, feed, Packed { time, values }, now)
    }

    /// Adds an indicator of `kind`, such as `achart.sma`, reading the feed or indicator
    /// `input`, with `settings` and the kind's defaults for the rest, at `now`.
    ///
    /// # Errors
    ///
    /// A `ChartError` for a kind the package lacks, settings that don't fit its schema, or an
    /// input it can't read.
    #[wasm_bindgen(js_name = addIndicator, unchecked_return_type = "Added")]
    pub fn add_indicator(
        &mut self,
        kind: &str,
        input: f64,
        #[wasm_bindgen(unchecked_param_type = "SettingList")] settings: Vec<JsValue>,
        now: f64,
    ) -> Result<JsValue, JsValue> {
        let settings = values_of(settings);
        thrown(self.chart.add_indicator(kind, input, settings, now)).map(to_js)
    }

    /// Adds a series of `kind`, such as `chart.candles`, of `input` in `pane`, with `settings`
    /// and the kind's defaults for the rest, and returns its id.
    ///
    /// # Errors
    ///
    /// A `ChartError` for a kind the package lacks, settings that don't fit its schema, a
    /// series that can't read `input`'s columns, or a node or pane the chart lacks.
    #[wasm_bindgen(js_name = addSeries)]
    pub fn add_series(
        &mut self,
        kind: &str,
        input: f64,
        pane: f64,
        #[wasm_bindgen(unchecked_param_type = "SettingList")] settings: Vec<JsValue>,
    ) -> Result<f64, JsValue> {
        let settings = values_of(settings);
        thrown(self.chart.add_series(kind, input, pane, settings))
    }

    /// The names of the columns of `node`'s output, the key first, such as `["time", "sma"]`,
    /// so the wrapper can pick the column a series draws.
    ///
    /// # Errors
    ///
    /// A `ChartError` for a node the chart lacks.
    pub fn columns(&self, node: f64) -> Result<Vec<String>, JsValue> {
        thrown(self.chart.output_columns(node))
    }

    /// Takes the feed or indicator `node` out of the chart at `now`.
    ///
    /// # Errors
    ///
    /// A `ChartError` for a node the chart lacks.
    #[wasm_bindgen(js_name = removeNode, unchecked_return_type = "RawEvent[]")]
    pub fn remove_node(&mut self, node: f64, now: f64) -> Result<JsValue, JsValue> {
        thrown(self.chart.remove_node(node, now)).map(to_js)
    }

    /// Takes series `series` off the chart.
    ///
    /// # Errors
    ///
    /// A `ChartError` for a series the chart lacks.
    #[wasm_bindgen(js_name = removeSeries)]
    pub fn remove_series(&mut self, series: f64) -> Result<(), JsValue> {
        thrown(self.chart.remove_series(series))
    }

    /// Adds a pane of `height`, its share of the chart's height, under the others, and returns
    /// its id. The pane at the top is 0.
    ///
    /// # Errors
    ///
    /// A `ChartError` if `height` isn't a finite number above 0.
    #[wasm_bindgen(js_name = addPane)]
    pub fn add_pane(&mut self, height: f64) -> Result<f64, JsValue> {
        thrown(self.chart.add_pane(height))
    }

    /// Shows the times from `from` to `to`.
    ///
    /// # Errors
    ///
    /// A `ChartError` if a time isn't one the chart can show or `to` isn't after `from`.
    #[wasm_bindgen(js_name = setRange, unchecked_return_type = "RawEvent[]")]
    pub fn set_range(&mut self, from: f64, to: f64) -> Result<JsValue, JsValue> {
        thrown(self.chart.set_range(Some((from, to)))).map(to_js)
    }

    /// Follows the newest rows, `bar_width` pixels apart with `room` bars of empty space to the
    /// right of the last.
    ///
    /// # Errors
    ///
    /// A `ChartError` if `bar_width` isn't a finite number above 0, or `room` one of at least 0.
    #[wasm_bindgen(unchecked_return_type = "RawEvent[]")]
    pub fn follow(&mut self, bar_width: f64, room: f64) -> Result<JsValue, JsValue> {
        thrown(self.chart.follow(bar_width, room)).map(to_js)
    }

    /// Shows every row again.
    ///
    /// # Errors
    ///
    /// Never throws; it shares `setRange`'s result type.
    #[wasm_bindgen(js_name = showAll, unchecked_return_type = "RawEvent[]")]
    pub fn show_all(&mut self) -> Result<JsValue, JsValue> {
        thrown(self.chart.set_range(None)).map(to_js)
    }

    /// Writes labels in the locale `fields` describe, and says whether it changed. Days and
    /// months below 10 get a leading zero if `padDayAndMonth`.
    ///
    /// # Errors
    ///
    /// A `ChartError` if there aren't 27 fields, a separator or the minus sign isn't one
    /// character, or the grouping or date order is none of its values.
    #[wasm_bindgen(js_name = setLocale)]
    pub fn set_locale(
        &mut self,
        #[wasm_bindgen(unchecked_param_type = "LocaleFields")] fields: Vec<String>,
        #[wasm_bindgen(js_name = padDayAndMonth)] pad_day_and_month: bool,
    ) -> Result<bool, JsValue> {
        thrown(self.chart.set_locale(fields, pad_day_and_month))
    }

    /// Shows times in the zone whose UTC offset is `initialSeconds`, changing to `offsets[i]`
    /// seconds at `times[i]`, milliseconds since the Unix epoch, and says whether it changed.
    ///
    /// # Errors
    ///
    /// A `ChartError` if an offset isn't a whole number of seconds within a day of UTC, a time
    /// isn't one the chart can show, the times aren't in order, or there isn't an offset for
    /// each time.
    #[wasm_bindgen(js_name = setZone)]
    pub fn set_zone(
        &mut self,
        #[wasm_bindgen(js_name = initialSeconds)] initial_seconds: f64,
        #[wasm_bindgen(unchecked_param_type = "Float64Array")] times: &[f64],
        #[wasm_bindgen(unchecked_param_type = "Float64Array")] offsets: &[f64],
    ) -> Result<bool, JsValue> {
        thrown(self.chart.set_zone(initial_seconds, times, offsets))
    }

    /// Draws with the theme files `texts`, bottom first, each called by the name at its place
    /// in `names`, and returns the theme's warnings.
    ///
    /// # Errors
    ///
    /// A `ChartError` if a layer isn't a theme file, names a `base` the stack lacks, or the
    /// arrays differ in length.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "wasm-bindgen passes a JS array of strings only as a `Vec`"
    )]
    #[wasm_bindgen(js_name = setTheme, unchecked_return_type = "RawWarning[]")]
    pub fn set_theme(
        &mut self,
        names: Vec<String>,
        texts: Vec<String>,
    ) -> Result<JsValue, JsValue> {
        thrown(self.chart.set_theme(&names, &texts)).map(to_js)
    }

    /// Draws in `mode` unless the theme fixes one, and returns the theme's warnings.
    ///
    /// # Errors
    ///
    /// A `ChartError` if `mode` isn't `"light"` or `"dark"`.
    #[wasm_bindgen(js_name = setMode, unchecked_return_type = "RawWarning[]")]
    pub fn set_mode(
        &mut self,
        #[wasm_bindgen(unchecked_param_type = r#""light" | "dark""#)] mode: &str,
    ) -> Result<JsValue, JsValue> {
        thrown(self.chart.set_mode(mode)).map(to_js)
    }

    /// Sets every duration to 0 while `reduced`, and returns the theme's warnings.
    #[wasm_bindgen(js_name = setReducedMotion, unchecked_return_type = "RawWarning[]")]
    pub fn set_reduced_motion(&mut self, reduced: bool) -> JsValue {
        to_js(self.chart.set_reduced_motion(reduced))
    }

    /// Shows or hides each pane's top-left value legend.
    #[wasm_bindgen(js_name = setLegend)]
    pub fn set_legend(&mut self, show: bool) {
        self.chart.set_legend(show);
    }

    /// Acts on a mouse's or a pen's pointer event at `x`, `y`: `button` is the DOM's `button`,
    /// and `modifiers` holds 1 for Shift, 2 for Control, 4 for Alt and 8 for Meta.
    ///
    /// # Errors
    ///
    /// A `ChartError` if `action` isn't `"move"`, `"down"`, `"up"` or `"leave"`.
    #[expect(
        clippy::too_many_arguments,
        reason = "the wrapper passes the DOM event's fields as plain numbers (ADR 0068)"
    )]
    #[wasm_bindgen(unchecked_return_type = "Reaction")]
    pub fn pointer(
        &mut self,
        #[wasm_bindgen(unchecked_param_type = r#""move" | "down" | "up" | "leave""#)] action: &str,
        button: i32,
        x: f64,
        y: f64,
        modifiers: u32,
    ) -> Result<JsValue, JsValue> {
        let (point, modifiers) = (input::point(x, y), input::modifiers(modifiers));
        thrown(self.chart.pointer(action, button, point, modifiers)).map(to_js)
    }

    /// Acts on finger `finger`, the DOM's `pointerId`, at `x`, `y`.
    ///
    /// # Errors
    ///
    /// A `ChartError` if `phase` isn't `"start"`, `"move"`, `"end"` or `"cancel"`.
    #[wasm_bindgen(unchecked_return_type = "Reaction")]
    pub fn touch(
        &mut self,
        #[wasm_bindgen(unchecked_param_type = r#""start" | "move" | "end" | "cancel""#)]
        phase: &str,
        finger: u32,
        x: f64,
        y: f64,
    ) -> Result<JsValue, JsValue> {
        thrown(self.chart.touch(phase, finger, input::point(x, y))).map(to_js)
    }

    /// Acts on a scroll at `x`, `y` of the DOM's `deltaX` and `deltaY` in its `deltaMode`.
    ///
    /// # Errors
    ///
    /// A `ChartError` if `mode` isn't 0, 1 or 2.
    #[expect(
        clippy::too_many_arguments,
        reason = "the wrapper passes the DOM event's fields as plain numbers (ADR 0068)"
    )]
    #[wasm_bindgen(unchecked_return_type = "Reaction")]
    pub fn wheel(
        &mut self,
        mode: u32,
        dx: f64,
        dy: f64,
        x: f64,
        y: f64,
        modifiers: u32,
    ) -> Result<JsValue, JsValue> {
        let (point, modifiers) = (input::point(x, y), input::modifiers(modifiers));
        thrown(self.chart.wheel(mode, (dx, dy), point, modifiers)).map(to_js)
    }

    /// Acts on a key event: `key` is the DOM's `key`, and `unmodified` the key with no
    /// modifier held, or `key`.
    ///
    /// # Errors
    ///
    /// A `ChartError` if `state` isn't `"down"`, `"repeat"` or `"up"`.
    #[wasm_bindgen(unchecked_return_type = "Reaction")]
    pub fn key(
        &mut self,
        #[wasm_bindgen(unchecked_param_type = r#""down" | "repeat" | "up""#)] state: &str,
        key: &str,
        unmodified: &str,
        modifiers: u32,
    ) -> Result<JsValue, JsValue> {
        let modifiers = input::modifiers(modifiers);
        thrown(self.chart.key(state, key, unmodified, modifiers)).map(to_js)
    }

    /// Forgets the text measurements kept from earlier frames, so the next `draw` measures labels
    /// on the canvas again, as when a web font finishes loading.
    #[wasm_bindgen(js_name = clearMeasureCache)]
    pub fn clear_measure_cache(&mut self) {
        self.chart.clear_measure_cache();
    }

    /// Draws a frame on `context`, the canvas's 2D context, at `ratio` device pixels per CSS
    /// pixel, and returns the events drawing it caused.
    ///
    /// The context's methods don't throw for the numbers and strings the frame passes. If one
    /// throws anyway, the exception leaves this call with the `Engine` still borrowed, so every
    /// later call on it throws too: the wrapper treats a throw from `draw` that isn't a
    /// `ChartError` as fatal and stops using the chart.
    #[wasm_bindgen(unchecked_return_type = "RawEvent[]")]
    pub fn draw(&mut self, context: &CanvasRenderingContext2d, ratio: f64) -> JsValue {
        to_js(self.chart.draw(&mut WebCanvas::new(context), ratio))
    }

    /// Applies `edit` to `feed` with `rows`.
    fn edit(
        &mut self,
        edit: FeedEdit,
        feed: f64,
        rows: Packed<'_>,
        now: f64,
    ) -> Result<JsValue, JsValue> {
        thrown(self.chart.edit_feed(edit, feed, rows, now)).map(to_js)
    }
}

/// `result`, with its message thrown as a `ChartError`.
fn thrown<T>(result: Result<T, String>) -> Result<T, JsValue> {
    result.map_err(|message| chart_error(&message))
}

/// `value` as a JS value.
fn to_js(value: Value) -> JsValue {
    match value {
        Value::Null => JsValue::NULL,
        Value::Bool(value) => JsValue::from_bool(value),
        Value::Number(number) => JsValue::from_f64(number),
        Value::Text(text) => JsValue::from(text),
        Value::List(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(to_js(item));
            }
            JsValue::from(out)
        }
    }
}

/// `values`, each a number, a string or a boolean, as [`Value`]s; anything else is
/// [`Value::Null`].
fn values_of(values: Vec<JsValue>) -> Vec<Value> {
    let mut out = Vec::with_capacity(values.len());
    for value in values {
        let converted = if let Some(number) = value.as_f64() {
            Value::Number(number)
        } else if let Some(text) = value.as_string() {
            Value::Text(text)
        } else if let Some(boolean) = value.as_bool() {
            Value::Bool(boolean)
        } else {
            Value::Null
        };
        out.push(converted);
    }
    out
}

#[wasm_bindgen]
extern "C" {
    /// A JS `Error`.
    #[wasm_bindgen(js_name = Error)]
    type ErrorObject;

    /// `new Error(message)`.
    #[wasm_bindgen(constructor, js_class = "Error")]
    fn new(message: &str) -> ErrorObject;

    /// Sets the error's `name`.
    #[wasm_bindgen(method, setter = name)]
    fn set_name(this: &ErrorObject, name: &str);
}

/// An `Error` named `ChartError` with `message`, which the wrapper tells from the module's
/// traps and the glue's `TypeError`s by its name.
fn chart_error(message: &str) -> JsValue {
    let error = ErrorObject::new(message);
    error.set_name("ChartError");
    error.unchecked_into()
}
