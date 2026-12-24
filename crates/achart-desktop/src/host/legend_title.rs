//! What the legend calls a series that draws an indicator: the plugin's name and the settings
//! that tell two of its nodes apart, such as `EMA` and `20` (#848).

use achart_abi::settings_schema::{Field, GroupRole, Importance, SettingsSchema};
use achart_abi::{Setting, Settings, SettingsCodec as _};
use achart_chart::LegendTitle;
use achart_core::{Edge, Series, SeriesId};
use achart_view::{Locale, NumberFormat};

use super::Host;

impl Host {
    /// The titles of the graph's series, from their nodes' settings as they are now.
    pub(super) fn legend_titles(&self) -> Vec<(SeriesId, LegendTitle)> {
        self.graph
            .series_in_order()
            .filter_map(|(id, series)| Some((id, self.legend_title(series)?)))
            .collect()
    }

    /// The title of `series` if its main input is an indicator's output: a loaded plugin's node
    /// that reads another node. A source has none: its rows, such as an exchange's bars, are the
    /// chart's symbol, which the shell names.
    fn legend_title(&self, series: &Series) -> Option<LegendTitle> {
        let node = series.inputs.first()?.node;
        let description = self.graph.description(node)?;
        let loaded = self.plugins.get(&description.kind)?;
        let reads_a_node = self
            .graph
            .connections(node)
            .iter()
            .any(|wire| wire.to.node == node && wire.edge == Edge::Forward);
        if !reads_a_node {
            return None;
        }
        let detail = match (&loaded.schema, Settings::decode(&description.settings)) {
            (Some(schema), Ok(settings)) => primary_numbers(schema, &settings),
            (Some(_) | None, _) => String::new(),
        };
        Some(LegendTitle {
            name: loaded.manifest.display_name().to_owned(),
            detail,
        })
    }
}

/// The numbers among the primary inputs of `schema`, as `settings` sets them, with a space
/// between them: `20`, or `12 26 9`. Inputs whose `when` doesn't hold are left out, since they
/// change nothing. A fraction has at most 7 significant digits, as a value without a precision
/// does.
fn primary_numbers(schema: &SettingsSchema, settings: &Settings) -> String {
    let inputs = schema
        .groups
        .iter()
        .filter(|group| group.role == GroupRole::Inputs)
        .flat_map(|group| &group.fields);
    let mut numbers = Vec::new();
    for field in inputs {
        if field.importance == Importance::Primary && applies(field, settings) {
            match settings.get(&field.name) {
                Some(Setting::Int(value)) => numbers.push(value.to_string()),
                Some(&Setting::F64(value)) => {
                    numbers.push(Locale::default().number(Some(value), &NumberFormat::default()));
                }
                Some(Setting::Bool(_) | Setting::Str(_)) | None => {}
            }
        }
    }
    numbers.join(" ")
}

/// Whether `field`'s `when` holds for `settings`. A field without one always applies.
pub(in crate::host) fn applies(field: &Field, settings: &Settings) -> bool {
    field.when.as_ref().is_none_or(|when| {
        settings
            .get(&when.field)
            .is_some_and(|value| when.values.contains(value))
    })
}

#[cfg(test)]
mod tests;
