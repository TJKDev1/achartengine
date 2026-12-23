//! Contract-driven query parsing and the app's [`Intents`] hook (ADR 0075).
//!
//! The engine parses everything its contracts define:
//! - a command or plugin to add followed by parameter/input values (`rsi 21`, `rsi 21 new pane`);
//! - a symbol and timeframe from a catalog entry (`btc 4h`);
//! - a setting followed by a value (`crosshair off`).
//!
//! Domain-specific phrases (`alert btc 100k`, `eth vs btc`) live in the app through [`Intents`],
//! which emits [`IntentRow`]s whose [`IntentAction`]s are checked against the same sources and
//! schemas as the rows the user picks.

use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::{String, ToString as _};
use alloc::vec::Vec;
use core::fmt;

use achart_abi::catalog::{Entry, Timeframe};
use achart_abi::palette::{MAX_ARGUMENTS_BYTES, PanePlace, Scope};
use achart_abi::settings_schema::{Field, FieldKind, GroupRole, LineStyle, SettingsSchema};
use achart_abi::{Setting, Settings, SettingsCodec};
use achart_core::NodeId;

use crate::rank::{MatchScore, MatchTier, match_text};

#[cfg(test)]
mod tests;

/// Which schema field groups [`parse_schema_inputs`] accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldScope {
    /// Only fields in [`GroupRole::Inputs`] groups (used for Add plugin inputs).
    InputsOnly,
    /// Fields from every group in the schema (used for command parameters).
    All,
}

/// Context passed to an app's [`Intents`] parser.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IntentContext<'a> {
    /// Active palette scope, or `None` outside a scope.
    pub scope: Option<Scope>,
    /// Query body after any stripped scope prefix.
    pub query: &'a str,
    /// Current chart's symbol, if the palette opened over a chart.
    pub chart_symbol: Option<&'a str>,
    /// Current chart's timeframe, if the palette opened over a chart.
    pub chart_timeframe: Option<&'a str>,
}

/// A candidate row produced by an app's [`Intents`] parser (ADR 0075).
///
/// The palette checks an intent's [`IntentAction`] against the same sources and schemas as a row
/// the user picked by hand, and drops one that fails, so an intent can do nothing a picked row
/// couldn't.
#[derive(Clone, Debug, PartialEq)]
pub struct IntentRow {
    /// Stable identifier unique among intents for this query.
    pub id: String,
    /// Label shown to the user, such as `"Alert BTC at 100,000"`.
    pub title: String,
    /// Secondary hint shown beside the title.
    pub hint: String,
    /// What picking the row does.
    pub action: IntentAction,
}

/// What an [`IntentRow`] does when picked (ADR 0075's amendment for #711).
///
/// Each kind becomes the [`PaletteAction`](crate::PaletteAction) a row of that kind carries, so
/// the host runs an intent the way it runs the row the user could have picked instead.
#[derive(Clone, Debug, PartialEq)]
pub enum IntentAction {
    /// Runs one of the app's own commands, with arguments checked against its parameters
    /// schema. Becomes [`PaletteAction::RunAppCommand`](crate::PaletteAction::RunAppCommand).
    RunAppCommand {
        /// The app command id.
        command: String,
        /// Arguments, or `None` for none.
        arguments: Option<Settings>,
    },
    /// Opens a catalog entry from [`Sources::catalog_entries`](crate::Sources), optionally on
    /// one of the timeframes the entry lists (`btc 4h`). Becomes
    /// [`PaletteAction::OpenCatalogEntry`](crate::PaletteAction::OpenCatalogEntry), which the
    /// app opens the way its symbol picker does.
    OpenSymbol {
        /// Source plugin id.
        plugin: String,
        /// Catalog entry id.
        entry_id: String,
        /// The timeframe as a chart names it ([`Timeframe::chart_timeframe`], such as `4h`),
        /// which must be one the entry lists, or `None` for the entry's default.
        timeframe: Option<String>,
    },
    /// Opens a workspace from [`Sources::workspaces`](crate::Sources) (`open workspace swing`).
    /// Becomes [`PaletteAction::OpenWorkspace`](crate::PaletteAction::OpenWorkspace).
    OpenWorkspace {
        /// The workspace's folder, as [`Workspace::folder`](crate::Workspace) names it.
        folder: String,
    },
    /// Adds a plugin from [`Sources::add_plugins`](crate::Sources) with inputs checked against
    /// its input fields; fields left out take their defaults. Becomes
    /// [`PaletteAction::AddPlugin`](crate::PaletteAction::AddPlugin).
    AddPlugin {
        /// Plugin id.
        plugin: String,
        /// Input values.
        inputs: Settings,
        /// Price pane or new pane.
        place: PanePlace,
    },
    /// Sets a setting from [`Sources::settings`](crate::Sources) to a value its field accepts
    /// (`make it dark`, `rsi period 21`). Becomes
    /// [`PaletteAction::SetAppSetting`](crate::PaletteAction::SetAppSetting) for an app setting
    /// or [`PaletteAction::SetNodeSetting`](crate::PaletteAction::SetNodeSetting) for a node's.
    SetSetting {
        /// The node on the current chart, or `None` for an app setting.
        node: Option<NodeId>,
        /// Setting name.
        field: String,
        /// New value.
        value: Setting,
    },
}

/// App-provided parser for domain-specific phrases that engine contracts do not define (ADR 0075).
///
/// An app passes its implementation to the palette so natural-language phrases can become the top
/// row Enter runs. Apps that need none pass [`NoIntents`].
pub trait Intents: fmt::Debug {
    /// Parses `context` into candidate [`IntentRow`]s, ordered best first.
    fn parse(&self, context: IntentContext<'_>) -> Vec<IntentRow>;
}

/// An [`Intents`] implementation that parses no phrases, for apps without custom grammar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NoIntents;

impl Intents for NoIntents {
    fn parse(&self, _context: IntentContext<'_>) -> Vec<IntentRow> {
        Vec::new()
    }
}

/// Parsed input values and pane placement for an Add query such as `rsi 21 new pane`.
#[derive(Clone, Debug, PartialEq)]
pub struct ParsedAdd {
    /// Input values filled with schema defaults and checked against the schema's input fields.
    pub inputs: Settings,
    /// Target pane (`Price` or `New`).
    pub place: PanePlace,
    /// Whether the query explicitly named `new pane` or `price pane`.
    pub place_explicit: bool,
}

/// Splits `input` into whitespace-separated tokens, preserving spaces inside double quotes.
#[must_use]
pub fn split_words(input: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut has_token = false;
    for ch in input.chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
            has_token = true;
            continue;
        }
        if !in_quotes && ch.is_ascii_whitespace() {
            if has_token {
                words.push(core::mem::take(&mut current));
                has_token = false;
            }
            continue;
        }
        current.push(ch);
        has_token = true;
    }
    if has_token {
        words.push(current);
    }
    words
}

/// Parses a single setting value `text` against `field`, verifying [`Field::check`].
///
/// Supports `on`/`off`, `true`/`false`, `yes`/`no`, `1`/`0`, and `toggle` (when `current` is
/// `Some(Setting::Bool(_))`) for booleans, option values or labels (case-insensitive) for choices,
/// and line-style names (case-insensitive) or dash tokens for line styles. Calls
/// [`parse_setting_value_for`] with `plugin = None`.
#[must_use]
pub fn parse_setting_value(
    field: &Field,
    text: &str,
    current: Option<&Setting>,
) -> Option<Setting> {
    parse_setting_value_for(field, text, current, None)
}

/// Parses a single setting value `text` against `field`, verifying [`Field::check_for`] for
/// `plugin`.
///
/// Passing `Some(plugin_id)` allows that plugin's `{plugin/<plugin>/<token>}` colour and
/// line-style tokens; passing `None` refuses every plugin token.
#[must_use]
pub fn parse_setting_value_for(
    field: &Field,
    text: &str,
    current: Option<&Setting>,
    plugin: Option<&str>,
) -> Option<Setting> {
    let value = match &field.kind {
        FieldKind::Int { .. } => Setting::Int(text.parse::<i64>().ok()?),
        FieldKind::F64 { .. } => {
            let parsed = text.parse::<f64>().ok()?;
            if !parsed.is_finite() {
                return None;
            }
            Setting::F64(parsed)
        }
        FieldKind::Bool { .. } => Setting::Bool(parse_bool(text, current)?),
        FieldKind::Text { .. } | FieldKind::Colour { .. } => Setting::Str(String::from(text)),
        FieldKind::Choice { options, .. } => {
            let matched = options.iter().find(|option| {
                option.value.eq_ignore_ascii_case(text) || option.label.eq_ignore_ascii_case(text)
            })?;
            Setting::Str(matched.value.clone())
        }
        FieldKind::LineStyle { .. } => {
            if text.starts_with('{') {
                Setting::Str(String::from(text))
            } else {
                let lower = text.to_ascii_lowercase();
                let style = LineStyle::from_name(&lower)?;
                Setting::Str(String::from(style.name()))
            }
        }
        FieldKind::Column { .. } => {
            if text.is_empty() {
                return None;
            }
            Setting::Str(String::from(text))
        }
    };
    field.check_for(Some(&value), plugin).ok()?;
    Some(value)
}

/// Parses `arg_tokens` (both `name=value` and bare values) against `schema`'s fields.
///
/// Each bare value goes to the first field not yet set whose kind takes it, trying fields that
/// check the value's form (numbers, switches, choices, colours and line styles) before those
/// that take any text (text and columns). So `sma 7` sets the period, though the column comes
/// first, and `sma close 7` names the column and sets the period.
///
/// When `scope` is [`FieldScope::InputsOnly`], only fields in [`GroupRole::Inputs`] groups are
/// accepted and filled with defaults. Returns `None` if any token fails validation, sets a field
/// twice, or is a bare value no field left takes. Calls [`parse_schema_inputs_for`] with
/// `plugin = None`.
#[must_use]
pub fn parse_schema_inputs(
    schema: &SettingsSchema,
    arg_tokens: &[String],
    scope: FieldScope,
) -> Option<Settings> {
    parse_schema_inputs_for(schema, arg_tokens, scope, None)
}

/// As [`parse_schema_inputs`], validating colour and line-style values and defaults against
/// `plugin` via [`Field::check_for`].
#[must_use]
pub fn parse_schema_inputs_for(
    schema: &SettingsSchema,
    arg_tokens: &[String],
    scope: FieldScope,
    plugin: Option<&str>,
) -> Option<Settings> {
    parse_schema_inputs_over(schema, arg_tokens, scope, plugin, &Settings::new())
}

/// As [`parse_schema_inputs_for`], with `preset` in place of the defaults of the fields it names.
/// A bare value goes to a field `preset` leaves open, and `name=value` may still change a preset
/// one. Returns `None` if `preset` names a field the schema doesn't have.
fn parse_schema_inputs_over(
    schema: &SettingsSchema,
    arg_tokens: &[String],
    scope: FieldScope,
    plugin: Option<&str>,
    preset: &Settings,
) -> Option<Settings> {
    let fields = eligible_fields(schema, scope);
    if preset
        .iter()
        .any(|(name, _)| !fields.iter().any(|field| field.name == name))
    {
        return None;
    }
    let mut values = Settings::new();
    let mut assigned = BTreeSet::new();
    let mut positional = Vec::new();
    for token in arg_tokens {
        if let Some((key, raw)) = token.split_once('=') {
            let field = find_named_field(&fields, key)?;
            if !assigned.insert(field.name.as_str()) {
                return None;
            }
            let parsed = parse_setting_value_for(field, raw, None, plugin)?;
            values = values.with(field.name.as_str(), parsed);
        } else {
            positional.push(token.as_str());
        }
    }
    let mut remaining: Vec<&Field> = fields
        .iter()
        .copied()
        .filter(|field| {
            !assigned.contains(field.name.as_str()) && preset.get(&field.name).is_none()
        })
        .collect();
    for raw in positional {
        let (field, parsed) = fit_bare_value(&remaining, raw, plugin)?;
        remaining.retain(|other| other.name != field.name);
        values = values.with(field.name.as_str(), parsed);
    }
    for field in &fields {
        if values.get(&field.name).is_none() {
            let value = preset.get(&field.name).cloned();
            let value = value.unwrap_or_else(|| field.default_value());
            values = values.with(field.name.as_str(), value);
        }
        field.check_for(values.get(&field.name), plugin).ok()?;
    }
    Some(values)
}

/// Parses Add query arguments such as `21 new pane` or `50 200` against a plugin's schema.
///
/// Recognises trailing `new pane` or `price pane` (case-insensitive) to choose the [`PanePlace`],
/// falling back to `default_place`. Calls [`parse_add_inputs_for`] with `plugin = None`.
#[must_use]
pub fn parse_add_inputs(
    schema: &SettingsSchema,
    arg_tokens: &[String],
    default_place: PanePlace,
) -> Option<ParsedAdd> {
    parse_add_inputs_for(schema, arg_tokens, default_place, None)
}

/// As [`parse_add_inputs`], validating colour and line-style inputs against `plugin` so a
/// plugin's own `{plugin/<plugin>/<token>}` defaults and edits are accepted.
#[must_use]
pub fn parse_add_inputs_for(
    schema: &SettingsSchema,
    arg_tokens: &[String],
    default_place: PanePlace,
    plugin: Option<&str>,
) -> Option<ParsedAdd> {
    parse_add_inputs_over(schema, arg_tokens, default_place, plugin, &Settings::new())
}

/// As [`parse_add_inputs_for`], with the inputs an [`InputAlias`](crate::InputAlias) presets.
pub(crate) fn parse_add_inputs_over(
    schema: &SettingsSchema,
    arg_tokens: &[String],
    default_place: PanePlace,
    plugin: Option<&str>,
    preset: &Settings,
) -> Option<ParsedAdd> {
    let (rest, place, place_explicit) = strip_pane_suffix(arg_tokens, default_place);
    let inputs = parse_schema_inputs_over(schema, rest, FieldScope::InputsOnly, plugin, preset)?;
    let encoded = inputs.encode().ok()?;
    if encoded.len() > MAX_ARGUMENTS_BYTES {
        return None;
    }
    Some(ParsedAdd {
        inputs,
        place,
        place_explicit,
    })
}

/// Checks Add `inputs` an app's intent gave against `schema`'s input fields: every key must name
/// one, fields left out take their defaults, each value must pass [`Field::check_for`] for
/// `plugin`, and the encoded inputs must fit [`MAX_ARGUMENTS_BYTES`]. Returns the filled inputs.
pub(crate) fn check_add_inputs(
    schema: &SettingsSchema,
    inputs: Settings,
    plugin: &str,
) -> Option<Settings> {
    let fields = eligible_fields(schema, FieldScope::InputsOnly);
    if inputs
        .iter()
        .any(|(key, _)| !fields.iter().any(|field| field.name == key))
    {
        return None;
    }
    let mut values = inputs;
    for field in &fields {
        if values.get(&field.name).is_none() {
            values = values.with(field.name.as_str(), field.default_value());
        }
        field
            .check_for(values.get(&field.name), Some(plugin))
            .ok()?;
    }
    let encoded = values.encode().ok()?;
    (encoded.len() <= MAX_ARGUMENTS_BYTES).then_some(values)
}

/// Parses command arguments against a command's `parameters` schema and checks the 1 KiB cap.
#[must_use]
pub fn parse_command_arguments(schema: &SettingsSchema, arg_tokens: &[String]) -> Option<Settings> {
    let settings = parse_schema_inputs(schema, arg_tokens, FieldScope::All)?;
    schema.check(&settings).ok()?;
    let encoded = settings.encode().ok()?;
    if encoded.len() > MAX_ARGUMENTS_BYTES {
        return None;
    }
    Some(settings)
}

/// Parses a symbol query with an optional trailing timeframe from `entry`'s timeframe list.
///
/// Returns `(symbol_query, Some(tf_index))` when the query has two tokens and the second matches
/// one of `entry.timeframes`, `(symbol_query, None)` for a single token, or `None` otherwise.
#[must_use]
pub fn parse_symbol_timeframe(entry: &Entry, query: &str) -> Option<(String, Option<usize>)> {
    let words = split_words(query);
    match words.as_slice() {
        [symbol] => Some((symbol.clone(), None)),
        [symbol, timeframe] => {
            let index = find_timeframe_index(&entry.timeframes, timeframe)?;
            Some((symbol.clone(), Some(index)))
        }
        _ => None,
    }
}

/// Finds the index of `token` in `timeframes`, matching `chart_timeframe()` exactly first and
/// falling back to ASCII case-insensitive matching when `m` (minutes) vs `M` (months) is not
/// ambiguous.
#[must_use]
pub fn find_timeframe_index(timeframes: &[Timeframe], token: &str) -> Option<usize> {
    if let Some(exact) = timeframes
        .iter()
        .position(|tf| tf.chart_timeframe() == token)
    {
        return Some(exact);
    }
    // Preserve case sensitivity for `m` vs `M` when either minute or month appears.
    if token.ends_with('m') || token.ends_with('M') {
        return None;
    }
    timeframes
        .iter()
        .position(|tf| tf.chart_timeframe().eq_ignore_ascii_case(token))
}

/// Parses a setting query of the form `<setting name> <value>` (e.g. `crosshair off`).
///
/// Returns the parsed [`Setting`] if the leading words match at least one name in `candidates`
/// (exact, prefix, or word start, case-insensitive) and the trailing token parses for `field`.
/// Calls [`parse_setting_query_for`] with `plugin = None`.
#[must_use]
pub fn parse_setting_query(
    field: &Field,
    query: &str,
    candidates: &[&str],
    current: Option<&Setting>,
) -> Option<Setting> {
    parse_setting_query_for(field, query, candidates, current, None)
}

/// As [`parse_setting_query`], validating the parsed value against `plugin` via
/// [`Field::check_for`].
///
/// It matches the names in `candidates` alone, not the field's aliases and keywords; the
/// palette matches those through its ranking (ADR 0077).
#[must_use]
pub fn parse_setting_query_for(
    field: &Field,
    query: &str,
    candidates: &[&str],
    current: Option<&Setting>,
    plugin: Option<&str>,
) -> Option<Setting> {
    let name_score = |name_query: &str| best_name_score(name_query, candidates);
    parse_setting_query_scored(field, query, name_score, current, plugin).map(|(_, value)| value)
}

/// The best score of `name_query` against `candidates` at the word-start tier or better, so a
/// value never attaches to a substring or fuzzy hit.
pub(crate) fn best_name_score(name_query: &str, candidates: &[&str]) -> Option<MatchScore> {
    candidates
        .iter()
        .filter_map(|candidate| match_text(name_query, candidate))
        .filter(|score| score.tier <= MatchTier::WordStart)
        .min()
}

/// Parses `<setting name> <value>`, scoring the name part with `name_score`, and returns that
/// score with the parsed [`Setting`].
pub(crate) fn parse_setting_query_scored(
    field: &Field,
    query: &str,
    name_score: impl Fn(&str) -> Option<MatchScore>,
    current: Option<&Setting>,
    plugin: Option<&str>,
) -> Option<(MatchScore, Setting)> {
    let words = split_words(query);
    if words.len() < 2 {
        return None;
    }
    let (value_word, name_words) = words.split_last()?;
    let name_query = name_words.join(" ");
    if name_query.trim().is_empty() {
        return None;
    }
    let score = name_score(&name_query)?;
    let value = parse_setting_value_for(field, value_word, current, plugin)?;
    Some((score, value))
}

/// Formats a [`Setting`] value concisely for row hints and plan step titles.
#[must_use]
pub fn format_setting_value(value: &Setting) -> String {
    match value {
        Setting::Bool(true) => String::from("on"),
        Setting::Bool(false) => String::from("off"),
        Setting::Int(n) => n.to_string(),
        Setting::F64(x) => format!("{x}"),
        Setting::Str(text) => text.clone(),
    }
}

/// The first of `fields` that takes the bare value `raw`, with the value, as
/// [`parse_schema_inputs`] says: fields that check the value's form come before those that take
/// any text.
fn fit_bare_value<'f>(
    fields: &[&'f Field],
    raw: &str,
    plugin: Option<&str>,
) -> Option<(&'f Field, Setting)> {
    let fit = |free: bool| {
        fields
            .iter()
            .filter(|field| takes_free_text(&field.kind) == free)
            .find_map(|field| {
                parse_setting_value_for(field, raw, None, plugin).map(|value| (*field, value))
            })
    };
    fit(false).or_else(|| fit(true))
}

/// Whether `kind` takes any text, so a bare value should try it last.
fn takes_free_text(kind: &FieldKind) -> bool {
    match kind {
        FieldKind::Text { .. } | FieldKind::Column { .. } => true,
        FieldKind::Int { .. }
        | FieldKind::F64 { .. }
        | FieldKind::Bool { .. }
        | FieldKind::Choice { .. }
        | FieldKind::Colour { .. }
        | FieldKind::LineStyle { .. } => false,
    }
}

fn eligible_fields(schema: &SettingsSchema, scope: FieldScope) -> Vec<&Field> {
    schema
        .groups
        .iter()
        .filter(|group| match scope {
            FieldScope::InputsOnly => group.role == GroupRole::Inputs,
            FieldScope::All => true,
        })
        .flat_map(|group| &group.fields)
        .collect()
}

fn find_named_field<'a>(fields: &[&'a Field], key: &str) -> Option<&'a Field> {
    fields
        .iter()
        .copied()
        .find(|field| field.name.eq_ignore_ascii_case(key) || field.label.eq_ignore_ascii_case(key))
}

fn strip_pane_suffix(tokens: &[String], default_place: PanePlace) -> (&[String], PanePlace, bool) {
    let Some(split_at) = tokens.len().checked_sub(2) else {
        return (tokens, default_place, false);
    };
    let Some((head, tail)) = tokens.split_at_checked(split_at) else {
        return (tokens, default_place, false);
    };
    match tail {
        [first, second] if second.eq_ignore_ascii_case("pane") => {
            if first.eq_ignore_ascii_case("new") {
                (head, PanePlace::New, true)
            } else if first.eq_ignore_ascii_case("price") {
                (head, PanePlace::Price, true)
            } else {
                (tokens, default_place, false)
            }
        }
        _ => (tokens, default_place, false),
    }
}

fn parse_bool(text: &str, current: Option<&Setting>) -> Option<bool> {
    if text.eq_ignore_ascii_case("on")
        || text.eq_ignore_ascii_case("true")
        || text.eq_ignore_ascii_case("yes")
        || text == "1"
    {
        return Some(true);
    }
    if text.eq_ignore_ascii_case("off")
        || text.eq_ignore_ascii_case("false")
        || text.eq_ignore_ascii_case("no")
        || text == "0"
    {
        return Some(false);
    }
    if text.eq_ignore_ascii_case("toggle")
        && let Some(&Setting::Bool(value)) = current
    {
        return Some(!value);
    }
    None
}
