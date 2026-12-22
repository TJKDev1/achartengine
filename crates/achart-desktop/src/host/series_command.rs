//! App commands that switch a series' settings, such as hollow or filled candles, which the
//! host derives from each loaded kind's settings schema (ADR 0095).
//!
//! A bool field gives a toggle, and a choice or line style field a command that steps to the
//! next option. A command acts on one series of its kind on the chart the user works in, and
//! edits that series' own settings layer, as a palette row for the same setting does.

use std::fmt;

use achart_abi::commands::{Availability, Command, CommandFlags, MAX_TITLE_BYTES};
use achart_abi::manifest::valid_id;
use achart_abi::settings_schema::{Field, FieldKind, LineStyle};
use achart_abi::{Setting, Settings, SettingsCodec as _};
use achart_core::{ChartId, Series, SeriesId};
use achart_host::{SettingsForm, Source};

use super::series::SeriesKind;
use super::{Host, LayerTarget, StackError, Subject, TargetScope, Variant};

/// The prefix of every series command's id, which the kind and the setting's name follow, as in
/// `series.chart.candles.hollow`. The host answers for every id with this prefix, so an app must
/// not use it for its own commands.
pub const SERIES_COMMAND: &str = "series.";

/// Why [`Host::run_series_command`] made no edit.
#[derive(Clone, Debug, PartialEq)]
pub enum SeriesCommandError {
    /// The chart shows no series of the command's kind.
    NoSeries {
        /// The chart.
        chart: ChartId,
        /// The kind.
        kind: String,
    },
    /// The setting depends on another one that is off or holds another option, so changing it
    /// would show nothing.
    DoesNotApply {
        /// The series.
        series: SeriesId,
        /// The setting's name.
        field: String,
    },
    /// The settings didn't resolve, or the graph refused the edit.
    Stack(StackError),
}

impl fmt::Display for SeriesCommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSeries { chart, kind } => write!(f, "{chart} shows no `{kind}`"),
            Self::DoesNotApply { series, field } => {
                write!(f, "`{field}` doesn't apply to {series} as it is set")
            }
            Self::Stack(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for SeriesCommandError {}

/// The setting a series command switches.
#[derive(Clone, Copy)]
struct CommandTarget<'a> {
    kind: &'a str,
    field: &'a Field,
}

impl Host {
    /// One undoable app command for each setting of a loaded series kind that has a next value,
    /// for the app to add to its own commands. The app asks again when it loads, reloads or
    /// unloads a series plugin.
    ///
    /// The id is [`SERIES_COMMAND`], the kind, a `.` and the setting's name. The title is the
    /// kind's display name and the setting's label, and the search terms are the setting's. A
    /// bool's command is a toggle, whose state the host keeps. A command whose id or title would
    /// be longer than a command's may be is left out.
    #[must_use]
    pub fn series_commands(&self) -> Vec<Command> {
        let mut commands = Vec::new();
        for (kind, loaded) in &self.series_kinds {
            let name = loaded.display_name().unwrap_or(kind);
            for field in steppable_fields(loaded) {
                let id = format!("{SERIES_COMMAND}{kind}.{}", field.name);
                let toggle = matches!(field.kind, FieldKind::Bool { .. });
                let step = if toggle { "" } else { " (next)" };
                let title = format!("{name}: {}{step}", field.label);
                // Kinds and names may both hold dots, so two settings can spell one id. List only
                // the one the command runs.
                let runs_this_field = self
                    .parse_series_command(&id)
                    .is_some_and(|found| found.kind == kind);
                if !runs_this_field || !valid_id(&id) || title.len() > MAX_TITLE_BYTES {
                    continue;
                }
                let flags = CommandFlags {
                    undoable: true,
                    toggle,
                    ..CommandFlags::NONE
                };
                commands.push(
                    Command::new(id, title)
                        .with_aliases(field.aliases.iter().cloned())
                        .with_keywords(field.keywords.iter().cloned())
                        .with_flags(flags),
                );
            }
        }
        commands
    }

    /// Runs the app command `command` on `chart` if it is a series command, from
    /// [`series_commands`](Self::series_commands): makes `chart` the
    /// [command chart](Self::set_command_chart) and gives the setting its next value with
    /// [`set_series_value`](Self::set_series_value), as one undo step. `None` for any other
    /// command, which the app runs itself.
    ///
    /// It acts on the [command series](Self::set_command_series) if `chart` shows that series
    /// and it is of the command's kind, and otherwise on the first series of the kind on
    /// `chart`, in the graph's order.
    pub fn run_series_command(
        &mut self,
        chart: ChartId,
        command: &str,
    ) -> Option<Result<(), SeriesCommandError>> {
        let CommandTarget { kind, field } = self.parse_series_command(command)?;
        let (kind, field) = (kind.to_owned(), field.clone());
        self.set_command_chart(Some(chart));
        let stepped = self.step_setting(chart, kind, &field);
        self.refresh_installed_states();
        Some(stepped)
    }

    /// Names the series the user selected or last clicked, which series commands of its kind
    /// then act on, or none with `None`. It sends the shell Installed again if that changed a
    /// mark.
    pub fn set_command_series(&mut self, series: Option<SeriesId>) {
        self.command_series = series;
        self.refresh_installed_states();
    }

    /// Sets `field` of `series` to `value` in the series' own settings, as one undo step.
    ///
    /// The value goes in the series' own layer for every symbol and timeframe, unless its own
    /// layer for the chart's symbol or timeframe sets the field: that one wins, so the value
    /// goes there.
    ///
    /// # Errors
    ///
    /// [`StackError::NoSuchSubject`] if the graph has no such series, and as
    /// [`set_layer_value`](Self::set_layer_value).
    pub fn set_series_value(
        &mut self,
        series: SeriesId,
        field: &str,
        value: Setting,
    ) -> Result<(), StackError> {
        let subject = Subject::Series(series);
        let own = TargetScope::Series(series);
        let winning = match self.resolve_settings(subject)?.source(field) {
            Source::Layer(index) => self.settings_stack(subject)?.into_iter().nth(index),
            Source::Base => None,
        };
        if let Some(layer) = winning.filter(|layer| layer.scope == own) {
            return self.set_layer_value(&layer, field, Some(value));
        }
        let kind = self
            .graph
            .series(series)
            .ok_or(StackError::NoSuchSubject(subject))?
            .kind
            .clone();
        let every_variant = LayerTarget {
            plugin: kind,
            scope: own,
            variant: Variant::All,
        };
        self.set_layer_value(&every_variant, field, Some(value))
    }

    /// Whether the bool that series command `command` switches is on for the series it would
    /// act on, or `None` if it isn't a toggle or has no series to act on.
    pub(super) fn series_command_state(&self, command: &str) -> Option<bool> {
        let setting = self.parse_series_command(command)?;
        let (_, series) = self.commanded_series(self.command_chart?, setting.kind)?;
        match self.shown_value(series, setting.field)?.current {
            Setting::Bool(on) => Some(on),
            Setting::Int(_) | Setting::F64(_) | Setting::Str(_) => None,
        }
    }

    /// Whether the user can run series command `command` now: hidden if no loaded kind has the
    /// setting, and disabled if there is no series to act on or the setting doesn't apply to it.
    pub(super) fn series_command_availability(&self, command: &str) -> Availability {
        let Some(setting) = self.parse_series_command(command) else {
            return Availability::Hidden;
        };
        let applies = self
            .command_chart
            .and_then(|chart| self.commanded_series(chart, setting.kind))
            .and_then(|(_, series)| self.shown_value(series, setting.field))
            .is_some_and(|value| value.applies);
        if applies {
            Availability::Enabled
        } else {
            Availability::Disabled
        }
    }

    fn step_setting(
        &mut self,
        chart: ChartId,
        kind: String,
        field: &Field,
    ) -> Result<(), SeriesCommandError> {
        let Some((id, series)) = self.commanded_series(chart, &kind) else {
            return Err(SeriesCommandError::NoSeries { chart, kind });
        };
        let next = self
            .shown_value(series, field)
            .filter(|value| value.applies)
            .and_then(|value| next_value(field, &value.current))
            .ok_or_else(|| SeriesCommandError::DoesNotApply {
                series: id,
                field: field.name.clone(),
            })?;
        self.set_series_value(id, &field.name, next)
            .map_err(SeriesCommandError::Stack)
    }

    /// The setting the series command `command` switches, or `None` if it is another command or
    /// no loaded kind has the setting.
    fn parse_series_command(&self, command: &str) -> Option<CommandTarget<'_>> {
        let name = command.strip_prefix(SERIES_COMMAND)?;
        self.series_kinds.iter().find_map(|(kind, loaded)| {
            let field_name = name.strip_prefix(kind.as_str())?.strip_prefix('.')?;
            let field = steppable_fields(loaded).find(|field| field.name == field_name)?;
            Some(CommandTarget { kind, field })
        })
    }

    /// The series on `chart` that a command of `kind` acts on, as
    /// [`run_series_command`](Self::run_series_command) says.
    fn commanded_series(&self, chart: ChartId, kind: &str) -> Option<(SeriesId, &Series)> {
        let is_shown = |series: &Series| {
            series.kind == kind && series.placements.iter().any(|at| at.chart == chart)
        };
        self.command_series
            .and_then(|id| Some((id, self.graph.series(id)?)))
            .filter(|(_, series)| is_shown(series))
            .or_else(|| {
                self.graph
                    .series_in_order()
                    .find(|(_, series)| is_shown(series))
            })
    }

    /// What `series` holds for `field`, from the settings its stack last resolved to. The host
    /// reads it for each command after every step, so it doesn't resolve the stack again.
    fn shown_value(&self, series: &Series, field: &Field) -> Option<ShownValue> {
        let schema = self.series_kinds.get(&series.kind)?.schema()?;
        let settings = Settings::decode(&series.settings).ok()?;
        SettingsForm::new(schema, &settings, None)
            .sections
            .into_iter()
            .flat_map(|section| section.entries)
            .find(|entry| entry.field.name == field.name)
            .map(|entry| ShownValue {
                current: entry.value,
                applies: entry.applies,
            })
    }
}

/// What a series holds for a setting that a command switches.
struct ShownValue {
    current: Setting,
    /// Whether the field's `when` holds.
    applies: bool,
}

/// The settings of `kind` that a command can switch: those with a next value.
fn steppable_fields(kind: &SeriesKind) -> impl Iterator<Item = &Field> {
    kind.schema()
        .into_iter()
        .flat_map(|schema| &schema.groups)
        .flat_map(|group| &group.fields)
        .filter(|field| next_value(field, &field.default_value()).is_some())
}

/// The value after `current` in `field`'s order, going back to the first after the last, or
/// `None` for a field whose schema lists fewer than two values, such as a colour or a number.
///
/// A `current` the field doesn't list, such as a line style that is a theme token, counts as
/// the first, so the first press gives the second.
fn next_value(field: &Field, current: &Setting) -> Option<Setting> {
    let listed: Vec<&str> = match &field.kind {
        FieldKind::Bool { .. } => return Some(Setting::Bool(*current != Setting::Bool(true))),
        FieldKind::Choice { options, .. } => {
            options.iter().map(|option| option.value.as_str()).collect()
        }
        FieldKind::LineStyle { .. } => LineStyle::ALL.map(LineStyle::name).to_vec(),
        FieldKind::Int { .. }
        | FieldKind::F64 { .. }
        | FieldKind::Text { .. }
        | FieldKind::Colour { .. }
        | FieldKind::Column { .. } => return None,
    };
    if listed.len() < 2 {
        return None;
    }
    let position = listed
        .iter()
        .position(|value| *current == Setting::from(*value))
        .unwrap_or(0);
    listed
        .iter()
        .cycle()
        .nth(position + 1)
        .map(|value| Setting::from(*value))
}

#[cfg(test)]
mod tests;
