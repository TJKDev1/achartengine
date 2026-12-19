//! The `palette.ask` contract: requests, chart context, answers and plans (ADR 0075).

use achart_core::{Dataset, LicenceRule, Timestamp};
use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use crate::data::{read_dataset, write_dataset};
use crate::manifest::valid_id;
use crate::read::{self, Reader};
use crate::settings::{
    Setting, Settings, read_setting, read_settings, write_setting, write_settings,
};
use crate::tool::write_bin;
use crate::write::Writer;
use crate::{DecodeError, TooLarge};

use super::{
    MAX_ANSWER_BYTES, MAX_ASK_REQUEST_BYTES, MAX_CONTEXT_ROWS, MAX_PLAN_STEPS, MAX_QUESTION_BYTES,
    MAX_SET_VALUE_BYTES, MAX_SYMBOL_BYTES, MAX_TIMEFRAME_BYTES, PROBLEM_TAG, PaletteError, Problem,
    StringCap, encode_settings_bin, finish, malformed, read_optional_arguments, read_problem,
    read_settings_bin, read_valid_id, shift_bin_error, write_optional_bin, write_problem,
};

/// The tag of [`AskAnswer::Answer`].
const ANSWER_TAG: u64 = 0;

/// The tags of [`PlanStep`]'s variants.
const STEP_COMMAND: u64 = 0;
const STEP_ADD: u64 = 1;
const STEP_SET: u64 = 2;
const STEP_PLUGIN_COMMAND: u64 = 3;

/// A request to a `palette.ask` provider.
#[derive(Clone, Debug, PartialEq)]
pub struct AskRequest {
    /// What the user typed, `1` to [`MAX_QUESTION_BYTES`] (2 KiB).
    pub question: String,
    /// What the user chose to share about the chart the palette opened over, or `None` when
    /// sharing the question only.
    pub context: Option<ChartContext>,
    /// The conversation's number, kept the same across follow-ups under one answer while the
    /// palette stays open.
    pub thread: u64,
}

/// The chart the palette opened over, shared with an Ask provider when the user allows it.
#[derive(Clone, Debug, PartialEq)]
pub struct ChartContext {
    /// The chart's symbol, at most [`MAX_SYMBOL_BYTES`], or empty if it has none.
    pub symbol: String,
    /// The chart's timeframe, at most [`MAX_TIMEFRAME_BYTES`], or empty if it has none.
    pub timeframe: String,
    /// The visible time range, or `None` when the chart has none yet.
    pub visible: Option<TimeRange>,
    /// The nodes on the chart, each node id once. Non-contained plugins have `inputs: None`.
    pub nodes: Vec<ContextNode>,
    /// The rows of the chart's series in the visible range when sharing prices too: at most
    /// [`MAX_CONTEXT_ROWS`] rows, with every column's licence allowing export and
    /// redistribution.
    pub rows: Option<Dataset>,
}

/// A visible time range on a chart, with `start <= end`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeRange {
    /// The start of the visible range.
    pub start: Timestamp,
    /// The end of the visible range, at or after `start`.
    pub end: Timestamp,
}

/// One node on the chart in a [`ChartContext`].
#[derive(Clone, Debug, PartialEq)]
pub struct ContextNode {
    /// The node's id, which a [`PlanStep::Set`] names.
    pub node: u64,
    /// The node's plugin id, following [`valid_id`]'s rule.
    pub plugin: String,
    /// The node's display name.
    pub name: String,
    /// The node's input values if its plugin is contained, or `None` otherwise so secrets,
    /// webhook URLs and broker accounts never leave the host.
    pub inputs: Option<Settings>,
}

/// A `palette.ask` provider's answer to an [`AskRequest`].
#[derive(Clone, Debug, PartialEq)]
pub enum AskAnswer {
    /// Plain text for the user, with an optional plan of up to [`MAX_PLAN_STEPS`] steps.
    Answer {
        /// Plain text, at most [`MAX_ANSWER_BYTES`] (8 KiB).
        text: String,
        /// The provider's proposed plan, or `None`.
        plan: Option<Vec<PlanStep>>,
    },
    /// Why the provider couldn't answer.
    Problem {
        /// What the app can do about it.
        problem: Problem,
        /// What went wrong, for the user, at most [`MAX_MESSAGE_BYTES`](super::MAX_MESSAGE_BYTES).
        message: String,
    },
}

/// One step of a plan an Ask provider proposes (ADR 0075).
#[derive(Clone, Debug, PartialEq)]
pub enum PlanStep {
    /// Runs an app command marked plannable, with optional arguments encoding to at most
    /// [`MAX_ARGUMENTS_BYTES`](super::MAX_ARGUMENTS_BYTES).
    Command {
        /// The command's id, following [`valid_id`]'s rule.
        command: String,
        /// Optional arguments checked against the command's parameters.
        arguments: Option<Settings>,
    },
    /// Adds an installed contained plugin to the chart, with input values encoding to at most
    /// [`MAX_ARGUMENTS_BYTES`](super::MAX_ARGUMENTS_BYTES).
    Add {
        /// The plugin's id, following [`valid_id`]'s rule.
        plugin: String,
        /// Input values checked against the plugin's settings schema.
        inputs: Settings,
        /// Which pane the new node goes into.
        place: PanePlace,
    },
    /// Sets one input field of a contained plugin's node on the chart the palette opened over.
    Set {
        /// The node's id.
        node: u64,
        /// The input field's name, following [`valid_id`]'s rule.
        field: String,
        /// The new value, encoding to at most [`MAX_SET_VALUE_BYTES`].
        value: Setting,
    },
    /// Runs a command of an installed plugin on its nodes on the chart the palette opened over
    /// (#512): a toggle marked plannable, of a contained plugin, with optional arguments
    /// encoding to at most [`MAX_ARGUMENTS_BYTES`](super::MAX_ARGUMENTS_BYTES).
    PluginCommand {
        /// The plugin's id, following [`valid_id`]'s rule.
        plugin: String,
        /// The command's id, following [`valid_id`]'s rule.
        command: String,
        /// Optional arguments checked against the command's parameters.
        arguments: Option<Settings>,
    },
}

/// Where a [`PlanStep::Add`] places the new node on the chart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PanePlace {
    /// On the chart's price pane (`0`).
    Price,
    /// In a new pane of its own (`1`).
    New,
}

impl PanePlace {
    /// The wire number, `0` or `1`.
    pub(crate) const fn code(self) -> u64 {
        match self {
            Self::Price => 0,
            Self::New => 1,
        }
    }

    fn read(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        const EXPECTED: &str = "a pane place: 0 price pane or 1 new pane";
        let at = reader.at();
        match reader.uint(EXPECTED)? {
            0 => Ok(Self::Price),
            1 => Ok(Self::New),
            _ => Err(read::malformed(EXPECTED, at)),
        }
    }
}

impl AskRequest {
    /// Encodes the request as `[question: str, context: chart or nil, thread: uint]`.
    ///
    /// # Errors
    ///
    /// The first rule the request breaks, including [`PaletteError::RequestTooLarge`] if the
    /// encoded request exceeds [`MAX_ASK_REQUEST_BYTES`].
    pub fn encode(&self) -> Result<Vec<u8>, PaletteError> {
        if self.question.is_empty() || self.question.len() > MAX_QUESTION_BYTES {
            return Err(PaletteError::QuestionOutOfRange);
        }
        let mut writer = Writer::new();
        writer.array(3);
        writer.str(&self.question);
        match &self.context {
            Some(context) => context.write(&mut writer)?,
            None => writer.nil(),
        }
        writer.uint(self.thread);
        let bytes = finish(writer)?;
        if bytes.len() > MAX_ASK_REQUEST_BYTES {
            return Err(PaletteError::RequestTooLarge);
        }
        Ok(bytes)
    }

    /// Decodes a request.
    ///
    /// # Errors
    ///
    /// A [`DecodeError`] if `bytes` isn't exactly one request that keeps the rules.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        if bytes.len() > MAX_ASK_REQUEST_BYTES {
            return Err(malformed(PaletteError::RequestTooLarge, 0));
        }
        let mut reader = Reader::new(bytes);
        reader.fields(3, "a palette ask request: an array of 3")?;
        let at = reader.at();
        let question = reader.str("a question: a str")?;
        if question.is_empty() || question.len() > MAX_QUESTION_BYTES {
            return Err(malformed(PaletteError::QuestionOutOfRange, at));
        }
        let context = if reader.nil() {
            None
        } else {
            Some(ChartContext::read(&mut reader)?)
        };
        let thread = reader.uint("a thread: an integer")?;
        reader.end()?;
        Ok(Self {
            question: question.into(),
            context,
            thread,
        })
    }
}

impl ChartContext {
    fn write(&self, writer: &mut Writer) -> Result<(), PaletteError> {
        if self.symbol.len() > MAX_SYMBOL_BYTES {
            return Err(PaletteError::ContextSymbolTooLong);
        }
        if self.timeframe.len() > MAX_TIMEFRAME_BYTES {
            return Err(PaletteError::ContextTimeframeTooLong);
        }
        if let Some(visible) = self.visible
            && visible.start > visible.end
        {
            return Err(PaletteError::InvertedTimeRange);
        }
        writer.array(5);
        writer.str(&self.symbol);
        writer.str(&self.timeframe);
        write_visible(writer, self.visible);
        write_context_nodes(writer, &self.nodes)?;
        match &self.rows {
            Some(rows) => {
                check_rows(rows)?;
                write_dataset(writer, rows);
            }
            None => writer.nil(),
        }
        Ok(())
    }

    fn read(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        reader.fields(5, "a chart context: an array of 5")?;
        let at = reader.at();
        let symbol = reader.str("a chart context's symbol: a str")?;
        if symbol.len() > MAX_SYMBOL_BYTES {
            return Err(malformed(PaletteError::ContextSymbolTooLong, at));
        }
        let at = reader.at();
        let timeframe = reader.str("a chart context's timeframe: a str")?;
        if timeframe.len() > MAX_TIMEFRAME_BYTES {
            return Err(malformed(PaletteError::ContextTimeframeTooLong, at));
        }
        let visible = read_visible(reader)?;
        let nodes = read_context_nodes(reader)?;
        let rows = read_context_rows(reader)?;
        Ok(Self {
            symbol: symbol.into(),
            timeframe: timeframe.into(),
            visible,
            nodes,
            rows,
        })
    }
}

fn write_visible(writer: &mut Writer, visible: Option<TimeRange>) {
    match visible {
        Some(visible) => {
            writer.array(2);
            writer.int(visible.start.0);
            writer.int(visible.end.0);
        }
        None => writer.nil(),
    }
}

fn read_visible(reader: &mut Reader<'_>) -> Result<Option<TimeRange>, DecodeError> {
    if reader.nil() {
        return Ok(None);
    }
    let at = reader.at();
    reader.fields(2, "a visible time range: [start, end] or nil")?;
    let start = Timestamp(reader.int("a time range's start: an integer")?);
    let end = Timestamp(reader.int("a time range's end: an integer")?);
    if start > end {
        return Err(malformed(PaletteError::InvertedTimeRange, at));
    }
    Ok(Some(TimeRange { start, end }))
}

fn write_context_nodes(writer: &mut Writer, nodes: &[ContextNode]) -> Result<(), PaletteError> {
    let mut seen = BTreeSet::new();
    writer.array(nodes.len());
    for node in nodes {
        if !seen.insert(node.node) {
            return Err(PaletteError::RepeatedNode);
        }
        if !valid_id(&node.plugin) {
            return Err(PaletteError::InvalidPluginId);
        }
        writer.array(4);
        writer.uint(node.node);
        writer.str(&node.plugin);
        writer.str(&node.name);
        match &node.inputs {
            Some(inputs) => write_settings(writer, inputs),
            None => writer.nil(),
        }
    }
    Ok(())
}

fn read_context_nodes(reader: &mut Reader<'_>) -> Result<Vec<ContextNode>, DecodeError> {
    let len = reader.array("context nodes: an array")?;
    let mut nodes: Vec<ContextNode> = reader.vec_for(len);
    let mut seen = BTreeSet::new();
    for _ in 0..len {
        let at = reader.at();
        reader.fields(4, "a context node: an array of 4")?;
        let node = reader.uint("a node: an integer")?;
        if !seen.insert(node) {
            return Err(malformed(PaletteError::RepeatedNode, at));
        }
        let plugin = read_valid_id(reader, PaletteError::InvalidPluginId)?;
        let name = reader.str("a node's name: a str")?.into();
        let inputs = if reader.nil() {
            None
        } else {
            Some(read_settings(reader)?)
        };
        nodes.push(ContextNode {
            node,
            plugin,
            name,
            inputs,
        });
    }
    Ok(nodes)
}

fn read_context_rows(reader: &mut Reader<'_>) -> Result<Option<Dataset>, DecodeError> {
    if reader.nil() {
        return Ok(None);
    }
    let at = reader.at();
    let rows = read_dataset(reader)?;
    check_rows(&rows).map_err(|error| malformed(error, at))?;
    Ok(Some(rows))
}

fn check_rows(rows: &Dataset) -> Result<(), PaletteError> {
    if rows.row_count() > MAX_CONTEXT_ROWS {
        return Err(PaletteError::TooManyContextRows);
    }
    let licence = rows.licence();
    if licence.export != LicenceRule::Allowed || licence.redistribute != LicenceRule::Allowed {
        return Err(PaletteError::ForbiddenLicence);
    }
    Ok(())
}

impl AskAnswer {
    /// Encodes the answer as `[0, text, plan or nil]` or `[1, problem, message]`.
    ///
    /// # Errors
    ///
    /// The first rule the answer breaks.
    pub fn encode(&self) -> Result<Vec<u8>, PaletteError> {
        let mut writer = Writer::new();
        match self {
            Self::Answer { text, plan } => {
                if text.len() > MAX_ANSWER_BYTES {
                    return Err(PaletteError::AnswerTooLong);
                }
                writer.array(3);
                writer.uint(ANSWER_TAG);
                writer.str(text);
                write_plan(&mut writer, plan.as_deref())?;
            }
            Self::Problem { problem, message } => write_problem(&mut writer, *problem, message)?,
        }
        finish(writer)
    }

    /// Decodes an answer.
    ///
    /// # Errors
    ///
    /// A [`DecodeError`] if `bytes` isn't exactly one answer that keeps the rules.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        reader.fields(3, "a palette ask answer: an array of 3")?;
        let tag_at = reader.at();
        let answer = match reader.uint("an ask answer's tag: 0 or 1")? {
            ANSWER_TAG => {
                let at = reader.at();
                let text = reader.str("an answer's text: a str")?;
                if text.len() > MAX_ANSWER_BYTES {
                    return Err(malformed(PaletteError::AnswerTooLong, at));
                }
                let plan = read_plan(&mut reader)?;
                Self::Answer {
                    text: text.into(),
                    plan,
                }
            }
            PROBLEM_TAG => {
                let (problem, message) = read_problem(&mut reader)?;
                Self::Problem { problem, message }
            }
            _ => return Err(read::malformed("an ask answer's tag: 0 or 1", tag_at)),
        };
        reader.end()?;
        Ok(answer)
    }
}

fn write_plan(writer: &mut Writer, plan: Option<&[PlanStep]>) -> Result<(), PaletteError> {
    let Some(steps) = plan else {
        writer.nil();
        return Ok(());
    };
    if steps.len() > MAX_PLAN_STEPS {
        return Err(PaletteError::TooManyPlanSteps);
    }
    writer.array(steps.len());
    for step in steps {
        step.write(writer)?;
    }
    Ok(())
}

fn read_plan(reader: &mut Reader<'_>) -> Result<Option<Vec<PlanStep>>, DecodeError> {
    if reader.nil() {
        return Ok(None);
    }
    let at = reader.at();
    let len = reader.array("a plan: an array or nil")?;
    if len > MAX_PLAN_STEPS {
        return Err(malformed(PaletteError::TooManyPlanSteps, at));
    }
    let mut steps = reader.vec_for(len);
    for _ in 0..len {
        steps.push(PlanStep::read(reader)?);
    }
    Ok(Some(steps))
}

impl PlanStep {
    fn write(&self, writer: &mut Writer) -> Result<(), PaletteError> {
        match self {
            Self::Command { command, arguments } => {
                if !valid_id(command) {
                    return Err(PaletteError::InvalidCommandId);
                }
                let encoded = encode_arguments(arguments.as_ref())?;
                writer.array(3);
                writer.uint(STEP_COMMAND);
                writer.str(command);
                write_optional_bin(writer, encoded.as_deref());
                Ok(())
            }
            Self::Add {
                plugin,
                inputs,
                place,
            } => {
                if !valid_id(plugin) {
                    return Err(PaletteError::InvalidPluginId);
                }
                let encoded =
                    encode_settings_bin(inputs, PaletteError::InputsTooLarge, StringCap::Any)?;
                writer.array(4);
                writer.uint(STEP_ADD);
                writer.str(plugin);
                write_bin(writer, &encoded);
                writer.uint(place.code());
                Ok(())
            }
            Self::Set { node, field, value } => {
                if !valid_id(field) {
                    return Err(PaletteError::InvalidFieldName);
                }
                let encoded = encode_setting_bin(value)?;
                writer.array(4);
                writer.uint(STEP_SET);
                writer.uint(*node);
                writer.str(field);
                write_bin(writer, &encoded);
                Ok(())
            }
            Self::PluginCommand {
                plugin,
                command,
                arguments,
            } => write_plugin_command(writer, plugin, command, arguments.as_ref()),
        }
    }

    fn read(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        const EXPECTED: &str = "a plan step: [0, command, arguments], \
                                [1, plugin, inputs, place], [2, node, field, value] or \
                                [3, plugin, command, arguments]";
        let at = reader.at();
        let fields = reader.array(EXPECTED)?;
        if fields == 0 {
            return Err(read::malformed(EXPECTED, at));
        }
        let tag = reader.uint(EXPECTED)?;
        match (tag, fields) {
            (STEP_COMMAND, 3) => {
                let command = read_valid_id(reader, PaletteError::InvalidCommandId)?;
                let arguments = read_optional_arguments(reader, StringCap::Any)?;
                Ok(Self::Command { command, arguments })
            }
            (STEP_ADD, 4) => {
                let plugin = read_valid_id(reader, PaletteError::InvalidPluginId)?;
                let inputs = read_settings_bin(
                    reader,
                    "a plan step's inputs: a bin",
                    PaletteError::InputsTooLarge,
                    StringCap::Any,
                )?;
                let place = PanePlace::read(reader)?;
                Ok(Self::Add {
                    plugin,
                    inputs,
                    place,
                })
            }
            (STEP_SET, 4) => {
                let node = reader.uint("a node: an integer")?;
                let field = read_valid_id(reader, PaletteError::InvalidFieldName)?;
                let value = read_setting_bin(reader)?;
                Ok(Self::Set { node, field, value })
            }
            (STEP_PLUGIN_COMMAND, 4) => {
                let plugin = read_valid_id(reader, PaletteError::InvalidPluginId)?;
                let command = read_valid_id(reader, PaletteError::InvalidCommandId)?;
                let arguments = read_optional_arguments(reader, StringCap::Any)?;
                Ok(Self::PluginCommand {
                    plugin,
                    command,
                    arguments,
                })
            }
            _ => Err(read::malformed(EXPECTED, at)),
        }
    }
}

fn write_plugin_command(
    writer: &mut Writer,
    plugin: &str,
    command: &str,
    arguments: Option<&Settings>,
) -> Result<(), PaletteError> {
    if !valid_id(plugin) {
        return Err(PaletteError::InvalidPluginId);
    }
    if !valid_id(command) {
        return Err(PaletteError::InvalidCommandId);
    }
    let encoded = encode_arguments(arguments)?;
    writer.array(4);
    writer.uint(STEP_PLUGIN_COMMAND);
    writer.str(plugin);
    writer.str(command);
    write_optional_bin(writer, encoded.as_deref());
    Ok(())
}

/// A command step's arguments inside a `bin`, or `None` for none.
fn encode_arguments(arguments: Option<&Settings>) -> Result<Option<Vec<u8>>, PaletteError> {
    arguments
        .map(|settings| {
            encode_settings_bin(settings, PaletteError::ArgumentsTooLarge, StringCap::Any)
        })
        .transpose()
}

fn encode_setting_bin(value: &Setting) -> Result<Vec<u8>, PaletteError> {
    let mut writer = Writer::new();
    write_setting(&mut writer, value);
    let bytes = writer.finish().map_err(|TooLarge| PaletteError::TooLarge)?;
    if bytes.len() > MAX_SET_VALUE_BYTES {
        return Err(PaletteError::ValueTooLarge);
    }
    Ok(bytes)
}

fn read_setting_bin(reader: &mut Reader<'_>) -> Result<Setting, DecodeError> {
    let at = reader.at();
    let raw = reader.bin("a set step's value: a bin")?;
    if raw.len() > MAX_SET_VALUE_BYTES {
        return Err(malformed(PaletteError::ValueTooLarge, at));
    }
    let payload_start = reader.at() - raw.len();
    let mut inner = Reader::new(raw);
    let value = read_setting(&mut inner)
        .and_then(|value| inner.end().map(|()| value))
        .map_err(|error| {
            shift_bin_error(error, payload_start, "a set step's value: one setting")
        })?;
    Ok(value)
}
