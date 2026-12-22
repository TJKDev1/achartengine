//! Values that cross to and from the page, built natively so the tests can read them, and the
//! arrays that carry events and theme warnings to the wrapper (ADR 0068). `exports` turns a
//! [`Value`] into a JS value and back.

use achart_web::{Event, ThemeWarning};

/// A JS value made of numbers, strings, booleans, `null` and arrays.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Value {
    /// `null`, and on the way in anything that isn't one of the others.
    Null,
    /// A boolean.
    Bool(bool),
    /// A number.
    Number(f64),
    /// A string.
    Text(String),
    /// An array.
    List(Vec<Value>),
}

impl Value {
    /// The number, if this is one.
    pub(crate) fn as_number(&self) -> Option<f64> {
        match *self {
            Self::Number(number) => Some(number),
            Self::Null | Self::Bool(_) | Self::Text(_) | Self::List(_) => None,
        }
    }

    /// The boolean, if this is one.
    pub(crate) fn as_bool(&self) -> Option<bool> {
        match *self {
            Self::Bool(value) => Some(value),
            Self::Null | Self::Number(_) | Self::Text(_) | Self::List(_) => None,
        }
    }

    /// The string, if this is one.
    pub(crate) fn into_text(self) -> Option<String> {
        match self {
            Self::Text(text) => Some(text),
            Self::Null | Self::Bool(_) | Self::Number(_) | Self::List(_) => None,
        }
    }
}

impl From<f64> for Value {
    fn from(number: f64) -> Self {
        Self::Number(number)
    }
}

impl From<&str> for Value {
    fn from(text: &str) -> Self {
        Self::Text(text.to_owned())
    }
}

impl From<Option<f64>> for Value {
    fn from(number: Option<f64>) -> Self {
        number.map_or(Self::Null, Self::Number)
    }
}

/// The largest whole number a JS number holds exactly, `Number.MAX_SAFE_INTEGER`, 2^53 - 1.
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// `number` as an `i64` if it is a whole number a JS number holds exactly.
pub(crate) fn whole_number(number: f64) -> Option<i64> {
    // `contains` is false for NaN and the infinities.
    let whole = (-MAX_SAFE_INTEGER..=MAX_SAFE_INTEGER).contains(&number) && number.fract() == 0.0;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "`number` is a whole number within 2^53 of 0"
    )]
    whole.then_some(number as i64)
}

/// The id the page gave as `number`: a whole number from 0, or `None` if it isn't one.
pub(crate) fn id_from_js(number: f64) -> Option<u64> {
    whole_number(number).and_then(|id| u64::try_from(id).ok())
}

/// `id` as the number the page holds.
#[expect(
    clippy::cast_precision_loss,
    reason = "ids count up from 0 by one for each node, series or pane a page adds, so they stay \
              far below 2^53"
)]
pub(crate) fn js_id(id: u64) -> f64 {
    id as f64
}

/// `event` as the array the wrapper decodes, its kind first:
///
/// - `["crosshair", null]` when the crosshair left the plot, and otherwise
///   `["crosshair", time, [[series, value or null], …]]`;
/// - `["click", time, value or null, pane]`;
/// - `["range", null]` when the view shows every row, `["range", from, to]` when it stays on
///   those times, and `["range", from, to, bar width, room]` when it follows the newest rows;
/// - `["older", feed, before]`;
/// - `["error", message]`.
///
/// Times are milliseconds since the Unix epoch, and series, panes and feeds are their ids.
pub(crate) fn event(event: &Event) -> Value {
    let fields = match event {
        Event::Crosshair(None) => vec!["crosshair".into(), Value::Null],
        Event::Crosshair(Some(at)) => {
            let mut values = Vec::with_capacity(at.values.len());
            for &(series, value) in &at.values {
                values.push(Value::List(vec![js_id(series.0).into(), value.into()]));
            }
            vec!["crosshair".into(), at.time.into(), Value::List(values)]
        }
        Event::Click(click) => vec![
            "click".into(),
            click.time.into(),
            click.value.into(),
            js_id(click.pane.0).into(),
        ],
        Event::Range(None) => vec!["range".into(), Value::Null],
        Event::Range(Some(range)) => {
            let times = range.times;
            let mut fields = vec!["range".into(), times.from.into(), times.to.into()];
            if let Some(latest) = range.latest {
                fields.extend([latest.bar_width().into(), latest.room().into()]);
            }
            fields
        }
        Event::Older { feed, before } => {
            vec!["older".into(), js_node_id(*feed).into(), (*before).into()]
        }
        Event::Error(message) => vec!["error".into(), message.as_str().into()],
    };
    Value::List(fields)
}

/// `events` as an array of [`event`]s.
pub(crate) fn events(events: &[Event]) -> Value {
    let mut out = Vec::with_capacity(events.len());
    for item in events {
        out.push(event(item));
    }
    Value::List(out)
}

/// `warnings` as an array of `[layer or null, token or null, message]`, with the layer counted
/// in the page's stack and the token by its name in a theme file, such as `color.up`.
pub(crate) fn warnings(warnings: &[ThemeWarning]) -> Value {
    let mut out = Vec::with_capacity(warnings.len());
    for warning in warnings {
        let layer = warning.layer.map_or(Value::Null, |layer| {
            js_id(u64::try_from(layer).unwrap_or(u64::MAX)).into()
        });
        let token = warning
            .token
            .map_or(Value::Null, |token| token.name().into());
        out.push(Value::List(vec![
            layer,
            token,
            warning.message.as_str().into(),
        ]));
    }
    Value::List(out)
}

/// `count` and `noun`, plural unless `count` is 1, as `1 column` and `5 columns`, for a message.
pub(crate) fn counted(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("1 {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

/// The number the page holds for `node`.
pub(crate) fn js_node_id(node: achart_core::NodeId) -> f64 {
    js_id(u64::try_from(node.index()).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests;
