//! Why a session refused a call.

use std::fmt;

use achart_abi::settings_schema::InvalidSettings;
use achart_core::{ConnectError, NodeError, NodeId, PaneId, SeriesId};
use achart_view::{LatestError, LayoutError};

use crate::feed::FeedError;
use crate::theme::ThemeError;

/// Why a [`Session`](crate::Session) refused a call. The session is as it was before the call.
#[derive(Clone, Debug, PartialEq)]
pub enum WebError {
    /// A feed refused the rows.
    Feed(FeedError),
    /// No feed has this id.
    NoSuchFeed(NodeId),
    /// The graph has no node with this id, to read from or to remove.
    NoSuchNode(NodeId),
    /// The graph has no series with this id.
    NoSuchSeries(SeriesId),
    /// The package compiles in no node or series of this kind. A plugin's kind needs the full
    /// engine (ADR 0068).
    UnknownKind(String),
    /// The package's factory refused to build the node, such as for settings that don't fit.
    Node(NodeError),
    /// The node can't read the input, such as an indicator whose input lacks its column.
    Connect(ConnectError),
    /// The chart has no pane with this id.
    NoSuchPane(PaneId),
    /// The chart can't take another pane of this height.
    Layout(LayoutError),
    /// The settings are too large to encode.
    SettingsTooLarge,
    /// The settings don't fit the kind's schema (ADR 0040).
    Settings {
        /// The node or series kind.
        kind: String,
        /// Every setting that doesn't fit, and why.
        invalid: InvalidSettings,
    },
    /// A series can't read its input, such as a line of a column the input lacks.
    Unfit {
        /// The series kind.
        kind: String,
        /// Why, in the series' or the check's words.
        reason: String,
    },
    /// A range's times aren't ones the chart can show, or its end isn't after its start.
    BadRange {
        /// The start given, in milliseconds since the Unix epoch.
        from: f64,
        /// The end given.
        to: f64,
    },
    /// The bar width isn't finite and above 0, or the room isn't finite and at least 0.
    BadLatest(LatestError),
    /// A size isn't a finite number of pixels, at least 0.
    BadSize {
        /// The width given.
        width: f64,
        /// The height given.
        height: f64,
    },
    /// The theme layers were refused.
    Theme(ThemeError),
    /// The graph refused an edit the session made, in its words.
    Graph(String),
}

impl fmt::Display for WebError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Feed(error) => write!(f, "{error}"),
            Self::NoSuchFeed(node) => write!(f, "{node} isn't a feed of this chart"),
            Self::NoSuchNode(node) => write!(f, "the chart has no {node}"),
            Self::NoSuchSeries(series) => write!(f, "the chart has no {series}"),
            Self::UnknownKind(kind) => write!(
                f,
                "the chart has no kind `{kind}` built in; a plugin's kind needs the full engine"
            ),
            Self::Node(error) => write!(f, "couldn't build the node: {error}"),
            Self::Connect(error) => write!(f, "{error}"),
            Self::NoSuchPane(pane) => write!(f, "the chart has no pane {}", pane.0),
            Self::Layout(error) => write!(f, "{error}"),
            Self::SettingsTooLarge => f.write_str("the settings are too large"),
            Self::Settings { kind, invalid } => {
                write!(f, "the settings don't fit `{kind}`: {invalid}")
            }
            Self::Unfit { kind, reason } => {
                write!(f, "a `{kind}` series can't read its input: {reason}")
            }
            Self::BadRange { from, to } => write!(
                f,
                "a chart can't show {} to {}: the times are milliseconds since the Unix epoch in \
                 the years 1677 to 2262, and the end comes after the start",
                plain_f64(*from),
                plain_f64(*to)
            ),
            Self::BadLatest(error) => write!(f, "{error}"),
            Self::BadSize { width, height } => write!(
                f,
                "a chart can't be {} by {} pixels: a size is a finite number, at least 0",
                plain_f64(*width),
                plain_f64(*height)
            ),
            Self::Theme(error) => write!(f, "{error}"),
            Self::Graph(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for WebError {}

impl From<FeedError> for WebError {
    fn from(error: FeedError) -> Self {
        Self::Feed(error)
    }
}

impl From<ThemeError> for WebError {
    fn from(error: ThemeError) -> Self {
        Self::Theme(error)
    }
}

/// Formats an `f64` for error and warning messages without pulling `core::num::flt2dec` into the
/// lite `.wasm` (#527).
pub(crate) fn plain_f64(value: f64) -> String {
    if value.is_nan() {
        return String::from("NaN");
    }
    if value.is_infinite() {
        return String::from(if value.is_sign_negative() {
            "-inf"
        } else {
            "inf"
        });
    }
    let abs = value.abs();
    if abs.fract() == 0.0 && abs < 1e19 {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "checked finite non-negative integer below 1e19 (< u64::MAX)"
        )]
        let whole = abs as u64;
        return if value.is_sign_negative() && whole > 0 {
            format!("-{whole}")
        } else {
            whole.to_string()
        };
    }
    let locale = achart_view::Locale {
        grouping: achart_view::Grouping::None,
        ..achart_view::Locale::default()
    };
    locale.plain_number(Some(value))
}

/// Formats a finite `f64` to a fixed number of decimal places without `core::num::flt2dec`.
pub(crate) fn fixed_f64(value: f64, decimals: u8) -> String {
    let locale = achart_view::Locale {
        grouping: achart_view::Grouping::None,
        ..achart_view::Locale::default()
    };
    let format = achart_view::NumberFormat {
        precision: achart_core::Precision::Decimals(decimals),
        ..achart_view::NumberFormat::default()
    };
    locale.number(Some(value), &format)
}

#[cfg(test)]
mod tests {
    use super::{fixed_f64, plain_f64};

    #[test]
    fn plain_and_fixed_f64_cover_specials_large_values_and_no_grouping() {
        assert_eq!(plain_f64(f64::NAN), "NaN", "nan");
        assert_eq!(plain_f64(f64::INFINITY), "inf", "+inf");
        assert_eq!(plain_f64(f64::NEG_INFINITY), "-inf", "-inf");
        assert_eq!(plain_f64(-0.0), "0", "negative zero");
        assert_eq!(plain_f64(-42.0), "-42", "negative int");
        assert_eq!(plain_f64(1e16), "10000000000000000", "int below 1e19");
        assert_eq!(plain_f64(1e19), "1e19", "at 1e19 uses scientific");
        assert_eq!(plain_f64(1000.5), "1000.5", "plain no grouping");
        assert_eq!(fixed_f64(1234.5, 2), "1234.50", "fixed no grouping");
    }
}
