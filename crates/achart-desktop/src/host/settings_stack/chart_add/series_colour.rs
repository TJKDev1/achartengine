//! The colour an added series takes when nobody chose one (#847).

use achart_abi::SettingsCodec as _;
use achart_core::{ChartId, Series, Settings};
use achart_draw::theme::{ColorToken, DashToken};
use achart_host::settings_schema::{Field, FieldKind, SettingsSchema};
use achart_host::{Resolved, Source};

use crate::host::Host;

/// The setting that holds a series' colour, as the line names it.
const COLOUR: &str = "color";
/// The setting that holds a series' line style, as the line names it.
const LINE_STYLE: &str = "line_style";

/// The theme's series colours, each with the dash the theme pairs with it.
const SERIES_LOOKS: [(ColorToken, DashToken); 8] = [
    (ColorToken::Series1, DashToken::Series1),
    (ColorToken::Series2, DashToken::Series2),
    (ColorToken::Series3, DashToken::Series3),
    (ColorToken::Series4, DashToken::Series4),
    (ColorToken::Series5, DashToken::Series5),
    (ColorToken::Series6, DashToken::Series6),
    (ColorToken::Series7, DashToken::Series7),
    (ColorToken::Series8, DashToken::Series8),
];

impl Host {
    /// The settings that give a new series on `chart` its least used series colour and the paired
    /// dash. Empty if the series keeps the colour it `resolved` to.
    ///
    /// Only a series colour that comes from the schema's default gives way, so a colour from the
    /// caller, your defaults, a preset or any other layer stays, and so does a line style.
    pub(super) fn least_used_look(
        &self,
        chart: ChartId,
        schema: &SettingsSchema,
        resolved: &Resolved,
    ) -> Settings {
        let is_default = |name| resolved.source(name) == Source::Base;
        let default_index = schema.field(COLOUR).and_then(default_colour);
        let least_used = self.least_used_colour(chart);
        // The default already draws in this colour, so its token stays, such as `{color.line}`.
        if default_index.is_none() || default_index == Some(least_used) || !is_default(COLOUR) {
            return Settings::new();
        }
        let Some((colour, dash)) = SERIES_LOOKS.get(least_used) else {
            return Settings::new();
        };
        let look = Settings::new().with(COLOUR, format!("{{{}}}", colour.name()));
        if is_default(LINE_STYLE) && schema.field(LINE_STYLE).is_some_and(has_paired_dash) {
            look.with(LINE_STYLE, format!("{{{}}}", dash.name()))
        } else {
            look
        }
    }

    /// Which of [`SERIES_LOOKS`] the fewest series on `chart` draw in, the first of those.
    fn least_used_colour(&self, chart: ChartId) -> usize {
        let used: Vec<usize> = self
            .graph
            .series_in_order()
            .filter(|(_, series)| series.placements.iter().any(|at| at.chart == chart))
            .filter_map(|(_, series)| self.colour_of(series))
            .collect();
        let count_of = |index: usize| used.iter().filter(|&&other| other == index).count();
        (0..SERIES_LOOKS.len())
            .min_by_key(|&index| count_of(index))
            .unwrap_or(0)
    }

    /// Which of [`SERIES_LOOKS`] `series` draws in, or `None` if it draws in another colour.
    fn colour_of(&self, series: &Series) -> Option<usize> {
        let settings = Settings::decode(&series.settings).ok()?;
        if let Ok(colour) = settings.str(COLOUR) {
            return series_colour(colour);
        }
        // Settings that name no colour draw in the kind's default.
        let kind = self.series_kinds.get(&series.kind)?;
        kind.schema()?.field(COLOUR).and_then(default_colour)
    }
}

/// Which of [`SERIES_LOOKS`] a colour field's default is.
fn default_colour(field: &Field) -> Option<usize> {
    if let FieldKind::Colour { default } = &field.kind {
        series_colour(default)
    } else {
        None
    }
}

/// Whether a field's default is a dash the theme pairs with a series colour.
fn has_paired_dash(field: &Field) -> bool {
    matches!(&field.kind, FieldKind::LineStyle { default }
        if token(default).is_some_and(|name| SERIES_LOOKS.iter().any(|(_, dash)| dash.name() == name)))
}

/// Which of [`SERIES_LOOKS`] the setting `colour` names. `color.line` counts as the first, which the
/// base theme defines it as.
fn series_colour(colour: &str) -> Option<usize> {
    let name = token(colour)?;
    if name == ColorToken::Line.name() {
        return Some(0);
    }
    SERIES_LOOKS
        .iter()
        .position(|(colour, _)| colour.name() == name)
}

/// The token's name in a setting such as `{color.series-2}`.
fn token(setting: &str) -> Option<&str> {
    setting.strip_prefix('{')?.strip_suffix('}')
}
