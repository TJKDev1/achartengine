//! Inspect: from a point of a window to the chart part, the series' settings and the theme
//! tokens that drew it, each with the layer that set it (ADR 0093).

use achart_chart::{Part, naming_settings};
use achart_core::ChartId;
use achart_draw::Command;
use achart_draw::Point;
use achart_draw::theme::{Origin, Theme, Token, Value};
use achart_host::Source;

use super::{WindowKey, Windows};
use crate::{DesktopError, Host, LayerTarget, LogicalSize, Subject};

/// What drew a point of a window, from [`Windows::inspect`].
#[derive(Clone, Debug, PartialEq)]
pub struct Inspection {
    /// The graph's chart under the point.
    pub chart: ChartId,
    /// The part of the chart that drew it, which names the series for a series' list or its
    /// legend line.
    pub part: Part,
    /// The command on top at the point.
    pub command: Command,
    /// The command's theme tokens, its colour first, each with where the chart's theme took its
    /// value from.
    pub tokens: Vec<InspectedToken>,
    /// The settings of the part's series whose value reads as the command's colour or dashes,
    /// in name order, with the layers that set them. Empty for a part no series drew, and for a
    /// colour no setting gave.
    pub settings: Vec<InspectedSetting>,
}

/// A token a command draws with, and the theme layer that set it (ADR 0060).
#[derive(Clone, Debug, PartialEq)]
pub struct InspectedToken {
    /// The token.
    pub token: Token,
    /// The base or the layer of the chart's theme whose value won.
    pub origin: Origin,
    /// That layer's name, such as "This chart", or `None` for the base.
    pub layer: Option<String>,
    /// The value as written there, such as `{color.up}` or `#26a69a`.
    pub value: Value,
}

/// A setting that names a command's colour or dashes, and the layers of its stack that set it
/// (ADR 0062).
#[derive(Clone, Debug, PartialEq)]
pub struct InspectedSetting {
    /// Whose setting it is.
    pub subject: Subject,
    /// The field's name.
    pub field: String,
    /// The layer whose value won, or `None` for the kind's default.
    pub source: Option<LayerTarget>,
    /// Every layer holding a value for it, topmost first, as "Why this value?" lists them.
    pub setters: Vec<LayerTarget>,
}

impl Windows {
    /// What drew `point` of the window `key` of `size`, as [`draw_measured`](Self::draw_measured)
    /// draws it with `theme`: the chart under the point, the part, the command on top there,
    /// its tokens with their theme layers and the settings that named its colour or dashes with
    /// their settings layers. `None` if the window isn't open, or the point is on no chart's
    /// command, such as the line between two charts. Panels and the shell aren't inspected
    /// yet, so a point under one gives the chart behind it.
    ///
    /// The chart draws again to find it, with its series' last lists (ADR 0093).
    ///
    /// # Errors
    ///
    /// As [`ChartView::inspect`](achart_chart::ChartView::inspect).
    pub fn inspect(
        &mut self,
        host: &mut Host,
        (key, size): (WindowKey, LogicalSize<u32>),
        point: Point,
        theme: &Theme,
    ) -> Result<Option<Inspection>, DesktopError> {
        let Some(window) = self.open.get_mut(&key) else {
            return Ok(None);
        };
        let x = f64::from(point.x);
        let y = f64::from(point.y);
        let Some((id, area)) = window
            .chart_areas(size)
            .into_iter()
            .find(|(_, area)| area.contains(x, y))
        else {
            return Ok(None);
        };
        let (Some(layout), Some(view)) = (window.layout.as_ref(), window.views.get_mut(&id)) else {
            return Ok(None);
        };
        let Some(chart) = layout.chart(id) else {
            return Ok(None);
        };
        let theme = window
            .themed
            .charts
            .get(&id)
            .or(window.themed.window.as_ref())
            .unwrap_or(theme);
        let (graph, series, measure) = host.measured_draw_parts();
        let found = view.inspect(
            (graph, series),
            (id, chart),
            (area, point),
            (theme, measure),
        )?;
        let Some(found) = found else {
            return Ok(None);
        };
        let tokens = found
            .tokens
            .iter()
            .map(|token| inspected_token(theme, *token))
            .collect();
        let settings = found
            .part
            .series()
            .map(|series| inspected_settings(host, Subject::Series(series), &found.command))
            .unwrap_or_default();
        Ok(Some(Inspection {
            chart: id,
            part: found.part,
            command: found.command,
            tokens,
            settings,
        }))
    }
}

/// `token` with where `theme` took its value from.
fn inspected_token(theme: &Theme, token: Token) -> InspectedToken {
    let source = theme.source(token);
    let layer = match source.origin {
        Origin::Base => None,
        Origin::Layer { index, .. } => theme.layers().get(index).map(|layer| layer.name.clone()),
    };
    InspectedToken {
        token,
        origin: source.origin,
        layer,
        value: source.value,
    }
}

/// The settings of `subject` that name the colour or dashes of `command`, with their layers.
/// None if its stack doesn't resolve, as for a kind with no settings schema.
fn inspected_settings(host: &Host, subject: Subject, command: &Command) -> Vec<InspectedSetting> {
    let (Ok(resolved), Ok(stack)) = (host.resolve_settings(subject), host.settings_stack(subject))
    else {
        return Vec::new();
    };
    naming_settings(command, &resolved.settings)
        .into_iter()
        .map(|field| {
            let source = match resolved.source(&field) {
                Source::Base => None,
                Source::Layer(index) => stack.get(index).cloned(),
            };
            let setters = resolved
                .setters(&field)
                .iter()
                .filter_map(|index| stack.get(*index).cloned())
                .collect();
            InspectedSetting {
                subject,
                field,
                source,
                setters,
            }
        })
        .collect()
}
