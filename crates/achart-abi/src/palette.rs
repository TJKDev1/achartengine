//! The `palette.search` and `palette.ask` service contracts: how plugins add rows to the command
//! palette and answer questions with plans (ADR 0075).
//!
//! A plugin that provides [`SEARCH_SERVICE`] at [`SEARCH_VERSION`] or [`ASK_SERVICE`] at
//! [`ASK_VERSION`] in its `achart.services` section (ADR 0046) is built for the palette with
//! [`Request::InitPalette`](crate::Request::InitPalette), outside the graph. The palette sends
//! [`SearchRequest`]s to search providers and [`AskRequest`]s to Ask providers, and decodes
//! their [`SearchAnswer`]s and [`AskAnswer`]s.
//!
//! # Layout
//!
//! Each request and answer is one MessagePack value:
//!
//! | Value | Encoding |
//! |-------|----------|
//! | Scope | `0` commands (`>`), `1` symbols (`@`), `2` add (`+`), `3` settings (`#`), `4` workspaces (`~`), `5` ask (`!`) |
//! | Problem | `0` denied, `1` unavailable, `2` failed (ADR 0067) |
//! | Search request | `[query: str, scope: uint or nil, limit: uint]` |
//! | Search answer | `[0, rows: [row, ...]]`, or `[1, problem, message: str]` |
//! | Row | `[id: str, title: str, hint: str, action]` |
//! | Row action | `[0, command: str, arguments: bin or nil]`, or `[1, symbol: str]` |
//! | Ask request | `[question: str, context: chart or nil, thread: uint]` |
//! | Chart context | `[symbol: str, timeframe: str, visible: [start, end] or nil, nodes: [node, ...], rows: dataset or nil]` |
//! | Context node | `[node: uint, plugin: str, name: str, inputs: settings or nil]` |
//! | Ask answer | `[0, text: str, plan: [step, ...] or nil]`, or `[1, problem, message: str]` |
//! | Plan step | `[0, command: str, arguments: bin or nil]`, `[1, plugin: str, inputs: bin, place: uint]`, `[2, node: uint, field: str, value: bin]`, or `[3, plugin: str, command: str, arguments: bin or nil]` |
//! | Pane place | `0` the chart's price pane, `1` a new pane |
//! | Arguments, inputs | a [`Settings`] map encoded as Init's settings are, inside a `bin` |
//! | Set value | one [`Setting`] encoded inside a `bin` |
//!
//! Every encoder and decoder checks the rules [`PaletteError`] lists. Byte caps count encoded
//! bytes: UTF-8 bytes for a `str`, and the MessagePack payload for `arguments`, `inputs`, a set
//! step's `value`, and the whole `AskRequest`. A decoder doesn't know which request a search
//! answer replies to, so the host checks the row count against the request's limit with
//! [`SearchAnswer::check_limit`].
//!
//! # Serving `palette.search`
//!
//! ```
//! use achart_abi::palette::{Row, RowAction, Scope, SearchAnswer, SearchRequest};
//!
//! let request = SearchRequest {
//!     query: "btc".into(),
//!     scope: Some(Scope::Symbols),
//!     limit: 5,
//! };
//! let bytes = request.encode().unwrap();
//! let decoded = SearchRequest::decode(&bytes).unwrap();
//! assert_eq!(decoded, request);
//!
//! let answer = SearchAnswer::Rows(vec![Row {
//!     id: "btc-usd".into(),
//!     title: "BTC/USD".into(),
//!     hint: "Spot".into(),
//!     action: RowAction::Symbol("BTCUSD".into()),
//! }]);
//! let bytes = answer.encode().unwrap();
//! let decoded = SearchAnswer::decode(&bytes).unwrap();
//! assert_eq!(decoded.check_limit(&request), Ok(()));
//! ```

mod ask;
mod search;

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use crate::manifest::valid_id;
use crate::read::{self, Reader};
use crate::services::compatible;
use crate::settings::{Setting, Settings, SettingsCodec};
use crate::tool::write_bin;
use crate::write::Writer;
use crate::{DecodeError, TooLarge};

pub use crate::catalog::Problem;
pub use ask::{AskAnswer, AskRequest, ChartContext, ContextNode, PanePlace, PlanStep, TimeRange};
pub use search::{Row, RowAction, SearchAnswer, SearchRequest};

/// The `palette.search` contract name, listed as provided in `achart.services`.
pub const SEARCH_SERVICE: &str = "palette.search";

/// The version of [`SEARCH_SERVICE`] this crate encodes. Below 1.0 the minor version counts as
/// the major (ADR 0046), so a provider at `0.1.x` talks to a host that takes `^0.1`.
pub const SEARCH_VERSION: &str = "0.1.0";

/// The `palette.ask` contract name, listed as provided in `achart.services`.
pub const ASK_SERVICE: &str = "palette.ask";

/// The version of [`ASK_SERVICE`] this crate encodes. Below 1.0 the minor version counts as the
/// major (ADR 0046), so a provider at `0.2.x` talks to a host that takes `^0.2`. Version 0.2 added
/// the plugin command step (#512), which a `^0.1` host can't read.
pub const ASK_VERSION: &str = "0.2.0";

/// What a plugin declares about its palette provider, which [`check_declaration`] checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Declaration {
    /// The version of [`SEARCH_SERVICE`] the plugin lists as provided, or `None` if it doesn't.
    pub search: Option<&'static str>,
    /// The version of [`ASK_SERVICE`] the plugin lists as provided, or `None` if it doesn't.
    pub ask: Option<&'static str>,
    /// Whether the plugin gives a palette provider.
    pub palette: bool,
}

/// Checks, in `const`, that a plugin declares a palette provider together with the contracts it
/// serves (ADR 0075). The SDK runs it when it writes a plugin's sections.
///
/// - A plugin gives a palette provider exactly when it provides [`SEARCH_SERVICE`],
///   [`ASK_SERVICE`], or both.
/// - Each provided contract uses a version this crate speaks: the same major version, and below
///   1.0 the same minor version too, as a caret range takes it.
///
/// # Errors
///
/// A message naming the rule the declaration breaks.
pub const fn check_declaration(declaration: Declaration) -> Result<(), &'static str> {
    let Declaration {
        search,
        ask,
        palette,
    } = declaration;
    match (search, ask, palette) {
        (None, None, false) => Ok(()),
        (None, None, true) => {
            Err("a plugin with a palette provider must provide palette.search or palette.ask")
        }
        (Some(_), _, false) | (_, Some(_), false) => {
            Err("a plugin that provides palette.search or palette.ask needs a palette provider")
        }
        (search, ask, true) => {
            if let Some(version) = search
                && !compatible(version, SEARCH_VERSION)
            {
                return Err(
                    "a plugin must provide palette.search in a version the SDK's palette module speaks",
                );
            }
            if let Some(version) = ask
                && !compatible(version, ASK_VERSION)
            {
                return Err(
                    "a plugin must provide palette.ask in a version the SDK's palette module speaks",
                );
            }
            Ok(())
        }
    }
}

/// Defines a limit and the error rules that name it from one literal so the text can't drift
/// from the checked number.
macro_rules! limit {
    (
        $(#[$doc:meta])*
        $name:ident: $type:ty = $value:literal;
        $($rule:ident = $before:literal, $after:literal;)+
    ) => {
        $(#[$doc])*
        pub const $name: $type = $value;
        $(const $rule: &str = concat!($before, $value, $after);)+
    };
}

limit! {
    /// The most UTF-8 bytes a `palette.search` query holds.
    MAX_QUERY_BYTES: usize = 256;
    QUERY_RULE = "a query of at most ", " bytes";
}

limit! {
    /// The most rows a `palette.search` request asks for and an answer holds.
    MAX_SEARCH_ROWS: u32 = 20;
    LIMIT_RULE = "a limit of 1 to ", " rows";
    ROWS_RULE = "at most ", " rows";
}

limit! {
    /// The most UTF-8 bytes of a search row's id.
    MAX_ROW_ID_BYTES: usize = 128;
    ROW_ID_RULE = "a row's id of 1 to ", " bytes";
}

limit! {
    /// The most UTF-8 bytes of a search row's title.
    MAX_TITLE_BYTES: usize = 96;
    TITLE_RULE = "a row's title of 1 to ", " bytes";
}

limit! {
    /// The most UTF-8 bytes of a search row's hint.
    MAX_HINT_BYTES: usize = 128;
    HINT_RULE = "a row's hint of at most ", " bytes";
}

limit! {
    /// The most UTF-8 bytes of a symbol in a row action or a chart context.
    MAX_SYMBOL_BYTES: usize = 64;
    SYMBOL_RULE = "a symbol of 1 to ", " bytes";
    CONTEXT_SYMBOL_RULE = "a chart context's symbol of at most ", " bytes";
}

limit! {
    /// The most UTF-8 bytes of a timeframe in a chart context.
    MAX_TIMEFRAME_BYTES: usize = 16;
    CONTEXT_TIMEFRAME_RULE = "a chart context's timeframe of at most ", " bytes";
}

limit! {
    /// The most encoded bytes of command arguments or Add plan step inputs (1 KiB).
    MAX_ARGUMENTS_BYTES: usize = 1024;
    ARGUMENTS_RULE = "encoded arguments of at most ", " bytes";
    INPUTS_RULE = "encoded inputs of at most ", " bytes";
}

limit! {
    /// The most UTF-8 bytes of each string inside a search row's command arguments.
    MAX_ARGUMENT_STR_BYTES: usize = 64;
    ARGUMENT_STR_RULE = "each string in arguments to be at most ", " bytes";
}

limit! {
    /// The most UTF-8 bytes of a problem's message (1 KiB).
    MAX_MESSAGE_BYTES: usize = 1024;
    MESSAGE_RULE = "a problem's message of at most ", " bytes";
}

limit! {
    /// The most UTF-8 bytes of a `palette.ask` question (2 KiB).
    MAX_QUESTION_BYTES: usize = 2048;
    QUESTION_RULE = "a question of 1 to ", " bytes";
}

limit! {
    /// The most series rows a `ChartContext` carries.
    MAX_CONTEXT_ROWS: usize = 1000;
    CONTEXT_ROWS_RULE = "a chart context of at most ", " rows";
}

limit! {
    /// The most encoded bytes of an `AskRequest` (56 KiB), leaving room inside a host call of
    /// [`MAX_HOST_CALL_BYTES`](crate::MAX_HOST_CALL_BYTES).
    MAX_ASK_REQUEST_BYTES: usize = 57344;
    REQUEST_RULE = "an ask request of at most ", " bytes";
}

limit! {
    /// The most UTF-8 bytes of plain text in an `AskAnswer` (8 KiB).
    MAX_ANSWER_BYTES: usize = 8192;
    ANSWER_RULE = "an answer of at most ", " bytes";
}

limit! {
    /// The most steps a plan in an `AskAnswer` holds.
    MAX_PLAN_STEPS: usize = 16;
    PLAN_STEPS_RULE = "a plan of at most ", " steps";
}

limit! {
    /// The most encoded bytes of a Set plan step's value.
    MAX_SET_VALUE_BYTES: usize = 64;
    SET_VALUE_RULE = "a set step's value of at most ", " bytes";
}

/// One of the command palette's scopes (ADR 0075).
///
/// The `palette.search` contract and the shell's Open palette host call share these numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scope {
    /// `>` — commands.
    Commands,
    /// `@` — symbols across sources.
    Symbols,
    /// `+` — plugins and indicators to add.
    Add,
    /// `#` — settings.
    Settings,
    /// `~` — workspaces.
    Workspaces,
    /// `!` — questions to an Ask provider.
    Ask,
}

impl Scope {
    /// Every scope, in the order of its wire number (`0` to `5`).
    pub const ALL: [Self; 6] = [
        Self::Commands,
        Self::Symbols,
        Self::Add,
        Self::Settings,
        Self::Workspaces,
        Self::Ask,
    ];

    /// The scope's wire number, `0` to `5`.
    #[must_use]
    pub const fn code(self) -> u8 {
        match self {
            Self::Commands => 0,
            Self::Symbols => 1,
            Self::Add => 2,
            Self::Settings => 3,
            Self::Workspaces => 4,
            Self::Ask => 5,
        }
    }

    /// The scope for wire number `code`, or `None` past `5`.
    #[must_use]
    pub const fn from_code(code: u64) -> Option<Self> {
        match code {
            0 => Some(Self::Commands),
            1 => Some(Self::Symbols),
            2 => Some(Self::Add),
            3 => Some(Self::Settings),
            4 => Some(Self::Workspaces),
            5 => Some(Self::Ask),
            _ => None,
        }
    }

    /// The single-character prefix that opens this scope in the palette's text field.
    #[must_use]
    pub const fn prefix(self) -> char {
        match self {
            Self::Commands => '>',
            Self::Symbols => '@',
            Self::Add => '+',
            Self::Settings => '#',
            Self::Workspaces => '~',
            Self::Ask => '!',
        }
    }

    /// The scope whose prefix is `prefix`, if any.
    #[must_use]
    pub const fn from_prefix(prefix: char) -> Option<Self> {
        match prefix {
            '>' => Some(Self::Commands),
            '@' => Some(Self::Symbols),
            '+' => Some(Self::Add),
            '#' => Some(Self::Settings),
            '~' => Some(Self::Workspaces),
            '!' => Some(Self::Ask),
            _ => None,
        }
    }

    pub(crate) fn read(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        const EXPECTED: &str = "a palette scope: 0 to 5";
        let at = reader.at();
        let code = reader.uint(EXPECTED)?;
        Self::from_code(code).ok_or_else(|| read::malformed(EXPECTED, at))
    }
}

/// A rule of the `palette.search` or `palette.ask` contract that a request or answer breaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaletteError {
    /// A search query is longer than [`MAX_QUERY_BYTES`].
    QueryTooLong,
    /// A search limit is 0 or past [`MAX_SEARCH_ROWS`].
    LimitOutOfRange,
    /// A search answer holds more than [`MAX_SEARCH_ROWS`] rows.
    TooManyRows,
    /// Two rows of a search answer have the same id.
    RepeatedRowId,
    /// A row's id is empty or longer than [`MAX_ROW_ID_BYTES`].
    RowIdOutOfRange,
    /// A row's title is empty or longer than [`MAX_TITLE_BYTES`].
    TitleOutOfRange,
    /// A row's hint is longer than [`MAX_HINT_BYTES`].
    HintTooLong,
    /// A command id breaks [`valid_id`]'s rule.
    InvalidCommandId,
    /// A row action's symbol is empty or longer than [`MAX_SYMBOL_BYTES`].
    SymbolOutOfRange,
    /// A command's encoded arguments exceed [`MAX_ARGUMENTS_BYTES`].
    ArgumentsTooLarge,
    /// A string inside a search row's command arguments exceeds [`MAX_ARGUMENT_STR_BYTES`].
    ArgumentStringTooLong,
    /// A problem's message is longer than [`MAX_MESSAGE_BYTES`].
    MessageTooLong,
    /// A search answer holds more rows than its request's limit, which
    /// [`SearchAnswer::check_limit`] checks.
    PastTheLimit,
    /// An Ask question is empty or longer than [`MAX_QUESTION_BYTES`].
    QuestionOutOfRange,
    /// A chart context's symbol is longer than [`MAX_SYMBOL_BYTES`].
    ContextSymbolTooLong,
    /// A chart context's timeframe is longer than [`MAX_TIMEFRAME_BYTES`].
    ContextTimeframeTooLong,
    /// A visible time range has `start > end`.
    InvertedTimeRange,
    /// Two nodes in a chart context have the same node id.
    RepeatedNode,
    /// A plugin id breaks [`valid_id`]'s rule.
    InvalidPluginId,
    /// A chart context's series dataset holds more than [`MAX_CONTEXT_ROWS`] rows.
    TooManyContextRows,
    /// A chart context's series dataset has a column whose licence forbids export or
    /// redistribution.
    ForbiddenLicence,
    /// An encoded Ask request exceeds [`MAX_ASK_REQUEST_BYTES`].
    RequestTooLarge,
    /// An Ask answer's text is longer than [`MAX_ANSWER_BYTES`].
    AnswerTooLong,
    /// A plan holds more than [`MAX_PLAN_STEPS`] steps.
    TooManyPlanSteps,
    /// An Add plan step's encoded inputs exceed [`MAX_ARGUMENTS_BYTES`].
    InputsTooLarge,
    /// A Set plan step's field name breaks [`valid_id`]'s rule.
    InvalidFieldName,
    /// A Set plan step's encoded value exceeds [`MAX_SET_VALUE_BYTES`].
    ValueTooLarge,
    /// A length doesn't fit in a `u32`, which the other rules keep from happening.
    TooLarge,
}

impl PaletteError {
    /// The rule, as a decode error names it.
    pub(crate) const fn rule(self) -> &'static str {
        match self {
            Self::QueryTooLong => QUERY_RULE,
            Self::LimitOutOfRange => LIMIT_RULE,
            Self::TooManyRows => ROWS_RULE,
            Self::RepeatedRowId => "a row whose id no other row of the answer has",
            Self::RowIdOutOfRange => ROW_ID_RULE,
            Self::TitleOutOfRange => TITLE_RULE,
            Self::HintTooLong => HINT_RULE,
            Self::InvalidCommandId => "a command's id: 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'",
            Self::SymbolOutOfRange => SYMBOL_RULE,
            Self::ArgumentsTooLarge => ARGUMENTS_RULE,
            Self::ArgumentStringTooLong => ARGUMENT_STR_RULE,
            Self::MessageTooLong => MESSAGE_RULE,
            Self::PastTheLimit => "at most the request's limit of rows",
            Self::QuestionOutOfRange => QUESTION_RULE,
            Self::ContextSymbolTooLong => CONTEXT_SYMBOL_RULE,
            Self::ContextTimeframeTooLong => CONTEXT_TIMEFRAME_RULE,
            Self::InvertedTimeRange => "a visible time range with start <= end",
            Self::RepeatedNode => "a node whose id no other node of the context has",
            Self::InvalidPluginId => "a plugin's id: 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'",
            Self::TooManyContextRows => CONTEXT_ROWS_RULE,
            Self::ForbiddenLicence => "rows whose licence allows export and redistribution",
            Self::RequestTooLarge => REQUEST_RULE,
            Self::AnswerTooLong => ANSWER_RULE,
            Self::TooManyPlanSteps => PLAN_STEPS_RULE,
            Self::InputsTooLarge => INPUTS_RULE,
            Self::InvalidFieldName => "a field's name: 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'",
            Self::ValueTooLarge => SET_VALUE_RULE,
            Self::TooLarge => "lengths that fit in u32",
        }
    }
}

impl fmt::Display for PaletteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the palette contract expects {}", self.rule())
    }
}

impl core::error::Error for PaletteError {}

/// The tag of a Problem variant in both `SearchAnswer` and `AskAnswer`.
const PROBLEM_TAG: u64 = 1;

/// Whether a nested `Settings` `bin` caps each setting name and string value at
/// [`MAX_ARGUMENT_STR_BYTES`].
#[derive(Clone, Copy)]
enum StringCap {
    /// Every setting name and string value is at most [`MAX_ARGUMENT_STR_BYTES`].
    Max64,
    /// Strings inside the map have no separate cap beyond [`MAX_ARGUMENTS_BYTES`].
    Any,
}

/// Encodes `settings` as a `bin` of at most [`MAX_ARGUMENTS_BYTES`], applying `strings`.
fn encode_settings_bin(
    settings: &Settings,
    size_error: PaletteError,
    strings: StringCap,
) -> Result<Vec<u8>, PaletteError> {
    let bytes = settings
        .encode()
        .map_err(|TooLarge| PaletteError::TooLarge)?;
    if bytes.len() > MAX_ARGUMENTS_BYTES {
        return Err(size_error);
    }
    match strings {
        StringCap::Max64 => check_argument_strings(settings)?,
        StringCap::Any => {}
    }
    Ok(bytes)
}

/// Checks that every setting name and string value in `settings` fits in
/// [`MAX_ARGUMENT_STR_BYTES`].
fn check_argument_strings(settings: &Settings) -> Result<(), PaletteError> {
    for (name, value) in settings.iter() {
        if name.len() > MAX_ARGUMENT_STR_BYTES {
            return Err(PaletteError::ArgumentStringTooLong);
        }
        match value {
            Setting::Str(text) => {
                if text.len() > MAX_ARGUMENT_STR_BYTES {
                    return Err(PaletteError::ArgumentStringTooLong);
                }
            }
            Setting::Bool(_) | Setting::Int(_) | Setting::F64(_) => {}
        }
    }
    Ok(())
}

/// Writes `arguments: bin or nil`.
fn write_optional_bin(writer: &mut Writer, bytes: Option<&[u8]>) {
    match bytes {
        Some(bytes) => write_bin(writer, bytes),
        None => writer.nil(),
    }
}

/// Reads an encoded `Settings` `bin` of at most [`MAX_ARGUMENTS_BYTES`], checking its encoded size
/// before decoding and applying `strings`.
fn read_settings_bin(
    reader: &mut Reader<'_>,
    expected_bin: &'static str,
    size_error: PaletteError,
    strings: StringCap,
) -> Result<Settings, DecodeError> {
    let at = reader.at();
    let raw = reader.bin(expected_bin)?;
    if raw.len() > MAX_ARGUMENTS_BYTES {
        return Err(malformed(size_error, at));
    }
    let payload_start = reader.at() - raw.len();
    let settings = Settings::decode(raw)
        .map_err(|error| shift_bin_error(error, payload_start, "a settings map: one map"))?;
    match strings {
        StringCap::Max64 => {
            check_argument_strings(&settings).map_err(|error| malformed(error, at))?;
        }
        StringCap::Any => {}
    }
    Ok(settings)
}

/// Reads `arguments: bin or nil`, applying `strings`.
fn read_optional_arguments(
    reader: &mut Reader<'_>,
    strings: StringCap,
) -> Result<Option<Settings>, DecodeError> {
    if reader.nil() {
        return Ok(None);
    }
    read_settings_bin(
        reader,
        "command arguments: a bin or nil",
        PaletteError::ArgumentsTooLarge,
        strings,
    )
    .map(Some)
}

/// Reads a str that must pass [`valid_id`].
fn read_valid_id(reader: &mut Reader<'_>, error: PaletteError) -> Result<String, DecodeError> {
    let at = reader.at();
    let id = reader.str(error.rule())?;
    if !valid_id(id) {
        return Err(malformed(error, at));
    }
    Ok(id.into())
}

/// Writes `[1, problem, message: str]`, checking `MAX_MESSAGE_BYTES`.
fn write_problem(writer: &mut Writer, problem: Problem, message: &str) -> Result<(), PaletteError> {
    if message.len() > MAX_MESSAGE_BYTES {
        return Err(PaletteError::MessageTooLong);
    }
    writer.array(3);
    writer.uint(PROBLEM_TAG);
    writer.uint(problem.code());
    writer.str(message);
    Ok(())
}

/// Reads `problem, message: str` after tag `1`, checking `MAX_MESSAGE_BYTES`.
fn read_problem(reader: &mut Reader<'_>) -> Result<(Problem, String), DecodeError> {
    let problem = Problem::read(reader)?;
    let at = reader.at();
    let message = reader.str("a problem's message: a str")?;
    if message.len() > MAX_MESSAGE_BYTES {
        return Err(malformed(PaletteError::MessageTooLong, at));
    }
    Ok((problem, message.into()))
}

/// Shifts a [`DecodeError`] from decoding a nested `bin` payload into the outer message's
/// offsets. Trailing bytes inside the nested `bin` are reported as malformed rather than
/// trailing bytes of the outer message.
fn shift_bin_error(
    error: DecodeError,
    payload_start: usize,
    trailing_expected: &'static str,
) -> DecodeError {
    match error {
        DecodeError::Malformed { expected, at } => DecodeError::Malformed {
            expected,
            at: payload_start + at,
        },
        DecodeError::TrailingBytes { at } => DecodeError::Malformed {
            expected: trailing_expected,
            at: payload_start + at,
        },
        DecodeError::InvalidDataset(error) => DecodeError::InvalidDataset(error),
    }
}

fn finish(writer: Writer) -> Result<Vec<u8>, PaletteError> {
    writer.finish().map_err(|TooLarge| PaletteError::TooLarge)
}

fn malformed(error: PaletteError, at: usize) -> DecodeError {
    read::malformed(error.rule(), at)
}

#[cfg(test)]
mod tests;
