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
use crate::input::{modifiers, point};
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

/** The locale's fields, in the order `setLocale` reads them. Months run January to December. */
export type LocaleFields = [
  decimalSeparator: string, groupSeparator: string, grouping: "none" | "thousands" | "indian",
  minusSign: string, percentSign: string,
  thousands: string, millions: string, billions: string, trillions: string,
  missing: string, dateOrder: "ymd" | "mdy" | "dmy", dateSeparator: string, timeSeparator: string,
  am: string, pm: string,
  ...months: string[],
];
"#;

/// A chart's engine, which the wrapper's `Chart` drives: rows, nodes, series, panes, input,
/// the theme, the locale and frames.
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
    /// A `ChartError` with the session's message if it fails to start. A new session always
    /// starts.
    #[wasm_bindgen(constructor)]
    pub fn new() -> Result<Self, JsValue> {
        Ok(Self {
            chart: Chart::new().map_err(|message| chart_error(&message))?,
        })
    }

    /// Sets the canvas's size in CSS pixels.
    ///
    /// # Errors
    ///
    /// A `ChartError` if a side isn't a finite number of at least 0.
    #[wasm_bindgen(js_name = setSize)]
    pub fn set_size(&mut self, width: f64, height: f64) -> Result<(), JsValue> {
        self.chart
            .set_size(width, height)
            .map_err(|message| chart_error(&message))
    }

    /// Adds a feed of `schema` with rows packed as `time` and `values`, each column's values in
    /// turn, and steps at `now`, `Date.now()`.
    ///
    /// # Errors
    ///
    /// A `ChartError` for an unknown schema or rows the feed refuses.
    #[wasm_bindgen(js_name = addFeed, unchecked_return_type = "Added")]
    pub fn add_feed(
        &mut self,
        #[wasm_bindgen(unchecked_param_type = r#""bars" | "points""#)] schema: &str,
        time: &[f64],
        values: &[f64],
        now: f64,
    ) -> Result<JsValue, JsValue> {
        let rows = Packed { time, values };
        result(self.chart.add_feed(schema, rows, now))
    }

    /// Replaces the rows of `feed`, as `setData` does.
    ///
    /// # Errors
    ///
    /// A `ChartError` for a feed the chart lacks or rows it refuses.
    #[wasm_bindgen(js_name = setData, unchecked_return_type = "RawEvent[]")]
    pub fn set_data(
        &mut self,
        feed: f64,
        time: &[f64],
        values: &[f64],
        now: f64,
    ) -> Result<JsValue, JsValue> {
        self.edit(FeedEdit::SetData, feed, Packed { time, values }, now)
    }

    /// Adds rows after the rows of `feed`.
    ///
    /// # Errors
    ///
    /// A `ChartError` for a feed the chart lacks or rows it refuses.
    #[wasm_bindgen(unchecked_return_type = "RawEvent[]")]
    pub fn append(
        &mut self,
        feed: f64,
        time: &[f64],
        values: &[f64],
        now: f64,
    ) -> Result<JsValue, JsValue> {
        self.edit(FeedEdit::Append, feed, Packed { time, values }, now)
    }

    /// Replaces the last row of `feed` with one row.
    ///
    /// # Errors
    ///
    /// A `ChartError` for a feed the chart lacks or a row it refuses.
    #[wasm_bindgen(js_name = updateLast, unchecked_return_type = "RawEvent[]")]
    pub fn update_last(
        &mut self,
        feed: f64,
        time: &[f64],
        values: &[f64],
        now: f64,
    ) -> Result<JsValue, JsValue> {
        self.edit(FeedEdit::UpdateLast, feed, Packed { time, values }, now)
    }

    /// Adds the rows dated before the first row of `feed`.
    ///
    /// # Errors
    ///
    /// A `ChartError` for a feed the chart lacks or rows it refuses.
    #[wasm_bindgen(unchecked_return_type = "RawEvent[]")]
    pub fn prepend(
        &mut self,
        feed: f64,
        time: &[f64],
        values: &[f64],
        now: f64,
    ) -> Result<JsValue, JsValue> {
        self.edit(FeedEdit::Prepend, feed, Packed { time, values }, now)
    }

    /// Adds an indicator of `kind`, such as `achart.sma`, reading the feed or indicator
    /// `input`, with `settings` over its defaults.
    ///
    /// # Errors
    ///
    /// A `ChartError` for a kind the package lacks, settings that don't fit it, or an input it
    /// can't read.
    #[wasm_bindgen(js_name = addIndicator, unchecked_return_type = "Added")]
    pub fn add_indicator(
        &mut self,
        kind: &str,
        input: f64,
        #[wasm_bindgen(unchecked_param_type = "SettingList")] settings: Vec<JsValue>,
        now: f64,
    ) -> Result<JsValue, JsValue> {
        result(
            self.chart
                .add_indicator(kind, input, values_of(settings), now),
        )
    }

    /// Adds a series of `kind`, such as `chart.candles`, of `input` in `pane`, with `settings`
    /// over its defaults, and returns its id.
    ///
    /// # Errors
    ///
    /// A `ChartError` for a kind the package lacks, settings that don't fit it, or a node or
    /// pane the chart lacks.
    #[wasm_bindgen(js_name = addSeries)]
    pub fn add_series(
        &mut self,
        kind: &str,
        input: f64,
        pane: f64,
        #[wasm_bindgen(unchecked_param_type = "SettingList")] settings: Vec<JsValue>,
    ) -> Result<f64, JsValue> {
        self.chart
            .add_series(kind, (input, pane), values_of(settings))
            .map_err(|message| chart_error(&message))
    }

    /// Takes the feed or indicator `node` out of the chart.
    ///
    /// # Errors
    ///
    /// A `ChartError` for a node the chart lacks.
    #[wasm_bindgen(js_name = removeNode, unchecked_return_type = "RawEvent[]")]
    pub fn remove_node(&mut self, node: f64, now: f64) -> Result<JsValue, JsValue> {
        result(self.chart.remove_node(node, now))
    }

    /// Takes series `series` off the chart.
    ///
    /// # Errors
    ///
    /// A `ChartError` for a series the chart lacks.
    #[wasm_bindgen(js_name = removeSeries)]
    pub fn remove_series(&mut self, series: f64) -> Result<(), JsValue> {
        self.chart
            .remove_series(series)
            .map_err(|message| chart_error(&message))
    }

    /// Adds a pane of `height`, its share of the chart's height, under the others, and returns
    /// its id. The pane at the top is 0.
    ///
    /// # Errors
    ///
    /// A `ChartError` if `height` isn't a finite number above 0.
    #[wasm_bindgen(js_name = addPane)]
    pub fn add_pane(&mut self, height: f64) -> Result<f64, JsValue> {
        self.chart
            .add_pane(height)
            .map_err(|message| chart_error(&message))
    }

    /// Shows the times from `from` to `to`.
    ///
    /// # Errors
    ///
    /// A `ChartError` if a time isn't one the chart can show or `to` isn't after `from`.
    #[wasm_bindgen(js_name = setRange, unchecked_return_type = "RawEvent[]")]
    pub fn set_range(&mut self, from: f64, to: f64) -> Result<JsValue, JsValue> {
        result(self.chart.set_range(Some((from, to))))
    }

    /// Shows every row again.
    ///
    /// # Errors
    ///
    /// None: showing every row can't be refused. The type is `setRange`'s.
    #[wasm_bindgen(js_name = showAll, unchecked_return_type = "RawEvent[]")]
    pub fn show_all(&mut self) -> Result<JsValue, JsValue> {
        result(self.chart.set_range(None))
    }

    /// Writes labels in the locale `fields` describe, and says whether it changed.
    ///
    /// # Errors
    ///
    /// A `ChartError` if the fields don't describe a locale.
    #[wasm_bindgen(js_name = setLocale)]
    pub fn set_locale(
        &mut self,
        #[wasm_bindgen(unchecked_param_type = "LocaleFields")] fields: Vec<String>,
        pad_day_and_month: bool,
    ) -> Result<bool, JsValue> {
        self.chart
            .set_locale(fields, pad_day_and_month)
            .map_err(|message| chart_error(&message))
    }

    /// Shows times in the zone whose UTC offset is `initial` seconds, changing to `offsets[i]`
    /// seconds at `times[i]`, and says whether it changed.
    ///
    /// # Errors
    ///
    /// A `ChartError` if the offsets don't describe a zone.
    #[wasm_bindgen(js_name = setZone)]
    pub fn set_zone(
        &mut self,
        initial: f64,
        times: &[f64],
        offsets: &[f64],
    ) -> Result<bool, JsValue> {
        self.chart
            .set_zone(initial, times, offsets)
            .map_err(|message| chart_error(&message))
    }

    /// Draws with the theme files `texts`, bottom first, each called by the name at its place
    /// in `names`, and returns the theme's warnings.
    ///
    /// # Errors
    ///
    /// A `ChartError` if a layer isn't a theme file or names a `base` the stack lacks.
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
        result(self.chart.set_theme(&names, &texts))
    }

    /// Draws in `mode` unless the theme fixes one, and returns the theme's warnings.
    ///
    /// # Errors
    ///
    /// A `ChartError` for a mode that is neither.
    #[wasm_bindgen(js_name = setMode, unchecked_return_type = "RawWarning[]")]
    pub fn set_mode(
        &mut self,
        #[wasm_bindgen(unchecked_param_type = r#""light" | "dark""#)] mode: &str,
    ) -> Result<JsValue, JsValue> {
        result(self.chart.set_mode(mode))
    }

    /// Sets every duration to 0 while `reduced`, and returns the theme's warnings.
    #[wasm_bindgen(js_name = setReducedMotion, unchecked_return_type = "RawWarning[]")]
    pub fn set_reduced_motion(&mut self, reduced: bool) -> JsValue {
        to_js(self.chart.set_reduced_motion(reduced))
    }

    /// Acts on a mouse's or a pen's pointer event at `x`, `y`: `button` is the DOM's `button`,
    /// and `modifiers` holds 1 for Shift, 2 for Control, 4 for Alt and 8 for Meta.
    ///
    /// # Errors
    ///
    /// A `ChartError` for an action that is none of these.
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
        let modifiers = self::modifiers(modifiers);
        result(self.chart.pointer(action, button, point(x, y), modifiers))
    }

    /// Acts on finger `finger`, the DOM's `pointerId`, at `x`, `y`.
    ///
    /// # Errors
    ///
    /// A `ChartError` for a phase that is none of these.
    #[wasm_bindgen(unchecked_return_type = "Reaction")]
    pub fn touch(
        &mut self,
        #[wasm_bindgen(unchecked_param_type = r#""start" | "move" | "end" | "cancel""#)]
        phase: &str,
        finger: u32,
        x: f64,
        y: f64,
    ) -> Result<JsValue, JsValue> {
        result(self.chart.touch(phase, finger, point(x, y)))
    }

    /// Acts on a scroll at `x`, `y` of the DOM's `deltaX` and `deltaY` in its `deltaMode`.
    ///
    /// # Errors
    ///
    /// A `ChartError` for a `deltaMode` the DOM doesn't have.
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
        let modifiers = self::modifiers(modifiers);
        result(self.chart.wheel(mode, (dx, dy), point(x, y), modifiers))
    }

    /// Acts on a key event: `key` is the DOM's `key`, and `unmodified` the key with no
    /// modifier held, or `key`.
    ///
    /// # Errors
    ///
    /// A `ChartError` for a state that is none of these.
    #[wasm_bindgen(unchecked_return_type = "Reaction")]
    pub fn key(
        &mut self,
        #[wasm_bindgen(unchecked_param_type = r#""down" | "repeat" | "up""#)] state: &str,
        key: &str,
        unmodified: &str,
        modifiers: u32,
    ) -> Result<JsValue, JsValue> {
        let modifiers = self::modifiers(modifiers);
        result(self.chart.key(state, key, unmodified, modifiers))
    }

    /// Draws a frame on `context`, the canvas's 2D context, at `ratio` device pixels per CSS
    /// pixel, and returns the events drawing it caused.
    #[wasm_bindgen(unchecked_return_type = "RawEvent[]")]
    pub fn draw(&mut self, context: &CanvasRenderingContext2d, ratio: f64) -> JsValue {
        to_js(self.chart.paint(&mut WebCanvas::new(context), ratio))
    }

    /// Does `edit` with `rows` to `feed`.
    fn edit(
        &mut self,
        edit: FeedEdit,
        feed: f64,
        rows: Packed<'_>,
        now: f64,
    ) -> Result<JsValue, JsValue> {
        result(self.chart.edit_feed(edit, feed, rows, now))
    }
}

/// The JS value of `result`, or a `ChartError` with its message.
fn result(result: Result<Value, String>) -> Result<JsValue, JsValue> {
    result.map(to_js).map_err(|message| chart_error(&message))
}

/// `value` as a JS value.
fn to_js(value: Value) -> JsValue {
    match value {
        Value::Null => JsValue::NULL,
        Value::Bool(value) => JsValue::from_bool(value),
        Value::Number(number) => JsValue::from_f64(number),
        Value::Text(text) => JsValue::from(text),
        Value::List(items) => JsValue::from(items.into_iter().map(to_js).collect::<Vec<_>>()),
    }
}

/// `values`, each a number, a string or a boolean, as [`Value`]s; anything else is
/// [`Value::Null`].
fn values_of(values: Vec<JsValue>) -> Vec<Value> {
    let value_of = |value: JsValue| {
        if let Some(number) = value.as_f64() {
            Value::Number(number)
        } else if let Some(text) = value.as_string() {
            Value::Text(text)
        } else if let Some(boolean) = value.as_bool() {
            Value::Bool(boolean)
        } else {
            Value::Null
        }
    };
    values.into_iter().map(value_of).collect()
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
