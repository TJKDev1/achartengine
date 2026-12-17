//! The `palette.search` contract: requests, answers, rows and row actions (ADR 0075).

use alloc::string::String;
use alloc::vec::Vec;

use crate::DecodeError;
use crate::manifest::valid_id;
use crate::read::{self, Reader};
use crate::settings::Settings;
use crate::write::Writer;

use super::{
    MAX_HINT_BYTES, MAX_QUERY_BYTES, MAX_ROW_ID_BYTES, MAX_SEARCH_ROWS, MAX_SYMBOL_BYTES,
    MAX_TITLE_BYTES, PROBLEM_TAG, PaletteError, Problem, Scope, StringCap, encode_settings_bin,
    finish, malformed, read_optional_arguments, read_problem, read_valid_id, write_optional_bin,
    write_problem,
};

/// The tag of [`SearchAnswer::Rows`].
const ROWS_TAG: u64 = 0;

/// The tags of [`RowAction`]'s variants.
const ACTION_COMMAND: u64 = 0;
const ACTION_SYMBOL: u64 = 1;

/// A request to a `palette.search` provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchRequest {
    /// What the user typed, at most [`MAX_QUERY_BYTES`].
    pub query: String,
    /// The active palette scope, or `None` outside a scope.
    pub scope: Option<Scope>,
    /// The most rows the answer may hold, `1` to [`MAX_SEARCH_ROWS`].
    pub limit: u32,
}

/// A `palette.search` provider's answer to a [`SearchRequest`].
#[derive(Clone, Debug, PartialEq)]
pub enum SearchAnswer {
    /// The provider's best rows, at most the request's limit, each id once.
    Rows(Vec<Row>),
    /// Why the provider couldn't answer.
    Problem {
        /// What the app can do about it.
        problem: Problem,
        /// What went wrong, for the user, at most [`MAX_MESSAGE_BYTES`](super::MAX_MESSAGE_BYTES).
        message: String,
    },
}

/// One row a `palette.search` provider offers.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// Unique in the answer and stable across queries, `1` to [`MAX_ROW_ID_BYTES`].
    pub id: String,
    /// The row's main label, `1` to [`MAX_TITLE_BYTES`].
    pub title: String,
    /// Secondary text beside the title, at most [`MAX_HINT_BYTES`], or empty.
    pub hint: String,
    /// What happens when the user picks the row.
    pub action: RowAction,
}

/// What picking a [`Row`] does.
#[derive(Clone, Debug, PartialEq)]
pub enum RowAction {
    /// Runs one of the provider's own commands, with optional arguments checked against its
    /// parameters schema.
    Command {
        /// The command's id, following [`valid_id`]'s rule.
        command: String,
        /// Optional arguments: a [`Settings`] map encoding to at most
        /// [`MAX_ARGUMENTS_BYTES`](super::MAX_ARGUMENTS_BYTES), with each string in it at most
        /// [`MAX_ARGUMENT_STR_BYTES`](super::MAX_ARGUMENT_STR_BYTES).
        arguments: Option<Settings>,
    },
    /// Opens a symbol of `1` to [`MAX_SYMBOL_BYTES`] in the current chart through the sources'
    /// catalogs.
    Symbol(String),
}

impl SearchRequest {
    /// Encodes the request as `[query: str, scope: uint or nil, limit: uint]`.
    ///
    /// # Errors
    ///
    /// The first rule the request breaks.
    pub fn encode(&self) -> Result<Vec<u8>, PaletteError> {
        self.check()?;
        let mut writer = Writer::new();
        writer.array(3);
        writer.str(&self.query);
        match self.scope {
            Some(scope) => writer.uint(scope.code().into()),
            None => writer.nil(),
        }
        writer.uint(self.limit.into());
        finish(writer)
    }

    /// Decodes a request.
    ///
    /// # Errors
    ///
    /// A [`DecodeError`] if `bytes` isn't exactly one request that keeps the rules.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        reader.fields(3, "a palette search request: an array of 3")?;
        let at = reader.at();
        let query = reader.str("a query: a str")?;
        if query.len() > MAX_QUERY_BYTES {
            return Err(malformed(PaletteError::QueryTooLong, at));
        }
        let scope = if reader.nil() {
            None
        } else {
            Some(Scope::read(&mut reader)?)
        };
        let at = reader.at();
        let limit = reader.uint("a limit: an integer")?;
        let limit = u32::try_from(limit)
            .ok()
            .filter(|limit| (1..=MAX_SEARCH_ROWS).contains(limit))
            .ok_or_else(|| malformed(PaletteError::LimitOutOfRange, at))?;
        reader.end()?;
        Ok(Self {
            query: query.into(),
            scope,
            limit,
        })
    }

    fn check(&self) -> Result<(), PaletteError> {
        if self.query.len() > MAX_QUERY_BYTES {
            return Err(PaletteError::QueryTooLong);
        }
        if !(1..=MAX_SEARCH_ROWS).contains(&self.limit) {
            return Err(PaletteError::LimitOutOfRange);
        }
        Ok(())
    }
}

impl SearchAnswer {
    /// Checks that the answer holds no more rows than `request` asked for, which the decoder
    /// can't because it doesn't know the request.
    ///
    /// # Errors
    ///
    /// [`PaletteError::PastTheLimit`] if `self` is [`SearchAnswer::Rows`] with more than
    /// `request.limit` rows.
    pub fn check_limit(&self, request: &SearchRequest) -> Result<(), PaletteError> {
        let Self::Rows(rows) = self else {
            return Ok(());
        };
        let limit = usize::try_from(request.limit).unwrap_or(usize::MAX);
        if rows.len() > limit {
            Err(PaletteError::PastTheLimit)
        } else {
            Ok(())
        }
    }

    /// Encodes the answer as `[0, rows]` or `[1, problem, message]`.
    ///
    /// # Errors
    ///
    /// The first rule the answer breaks.
    pub fn encode(&self) -> Result<Vec<u8>, PaletteError> {
        let mut writer = Writer::new();
        match self {
            Self::Rows(rows) => write_rows(&mut writer, rows)?,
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
        const EXPECTED: &str = "a palette search answer: [0, rows] or [1, problem, message]";
        let mut reader = Reader::new(bytes);
        let fields = reader.array(EXPECTED)?;
        if fields == 0 {
            return Err(read::malformed(EXPECTED, 0));
        }
        let tag = reader.uint("a search answer's tag: 0 or 1")?;
        let answer = match (tag, fields) {
            (ROWS_TAG, 2) => Self::Rows(read_rows(&mut reader)?),
            (PROBLEM_TAG, 3) => {
                let (problem, message) = read_problem(&mut reader)?;
                Self::Problem { problem, message }
            }
            _ => return Err(read::malformed(EXPECTED, 0)),
        };
        reader.end()?;
        Ok(answer)
    }
}

fn write_rows(writer: &mut Writer, rows: &[Row]) -> Result<(), PaletteError> {
    if rows.len() > MAX_SEARCH_ROWS as usize {
        return Err(PaletteError::TooManyRows);
    }
    writer.array(2);
    writer.uint(ROWS_TAG);
    writer.array(rows.len());
    for (index, row) in rows.iter().enumerate() {
        row.write(writer)?;
        check_unique_row_id(rows.get(..index).unwrap_or_default(), &row.id)?;
    }
    Ok(())
}

fn read_rows(reader: &mut Reader<'_>) -> Result<Vec<Row>, DecodeError> {
    let at = reader.at();
    let len = reader.array("rows: an array")?;
    if len > MAX_SEARCH_ROWS as usize {
        return Err(malformed(PaletteError::TooManyRows, at));
    }
    let mut rows: Vec<Row> = reader.vec_for(len);
    for _ in 0..len {
        let at = reader.at();
        let row = Row::read(reader)?;
        check_unique_row_id(&rows, &row.id).map_err(|error| malformed(error, at))?;
        rows.push(row);
    }
    Ok(rows)
}

fn check_unique_row_id(before: &[Row], id: &str) -> Result<(), PaletteError> {
    if before.iter().any(|row| row.id == id) {
        Err(PaletteError::RepeatedRowId)
    } else {
        Ok(())
    }
}

impl Row {
    fn write(&self, writer: &mut Writer) -> Result<(), PaletteError> {
        if self.id.is_empty() || self.id.len() > MAX_ROW_ID_BYTES {
            return Err(PaletteError::RowIdOutOfRange);
        }
        if self.title.is_empty() || self.title.len() > MAX_TITLE_BYTES {
            return Err(PaletteError::TitleOutOfRange);
        }
        if self.hint.len() > MAX_HINT_BYTES {
            return Err(PaletteError::HintTooLong);
        }
        writer.array(4);
        writer.str(&self.id);
        writer.str(&self.title);
        writer.str(&self.hint);
        self.action.write(writer)
    }

    fn read(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        reader.fields(4, "a row: an array of 4")?;
        let at = reader.at();
        let id = reader.str("a row's id: a str")?;
        if id.is_empty() || id.len() > MAX_ROW_ID_BYTES {
            return Err(malformed(PaletteError::RowIdOutOfRange, at));
        }
        let at = reader.at();
        let title = reader.str("a row's title: a str")?;
        if title.is_empty() || title.len() > MAX_TITLE_BYTES {
            return Err(malformed(PaletteError::TitleOutOfRange, at));
        }
        let at = reader.at();
        let hint = reader.str("a row's hint: a str")?;
        if hint.len() > MAX_HINT_BYTES {
            return Err(malformed(PaletteError::HintTooLong, at));
        }
        let action = RowAction::read(reader)?;
        Ok(Self {
            id: id.into(),
            title: title.into(),
            hint: hint.into(),
            action,
        })
    }
}

impl RowAction {
    fn write(&self, writer: &mut Writer) -> Result<(), PaletteError> {
        match self {
            Self::Command { command, arguments } => {
                if !valid_id(command) {
                    return Err(PaletteError::InvalidCommandId);
                }
                let encoded = arguments
                    .as_ref()
                    .map(|settings| {
                        encode_settings_bin(
                            settings,
                            PaletteError::ArgumentsTooLarge,
                            StringCap::Max64,
                        )
                    })
                    .transpose()?;
                writer.array(3);
                writer.uint(ACTION_COMMAND);
                writer.str(command);
                write_optional_bin(writer, encoded.as_deref());
                Ok(())
            }
            Self::Symbol(symbol) => {
                if symbol.is_empty() || symbol.len() > MAX_SYMBOL_BYTES {
                    return Err(PaletteError::SymbolOutOfRange);
                }
                writer.array(2);
                writer.uint(ACTION_SYMBOL);
                writer.str(symbol);
                Ok(())
            }
        }
    }

    fn read(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        const EXPECTED: &str = "a row's action: [0, command, arguments] or [1, symbol]";
        let at = reader.at();
        let fields = reader.array(EXPECTED)?;
        if fields == 0 {
            return Err(read::malformed(EXPECTED, at));
        }
        let tag = reader.uint(EXPECTED)?;
        match (tag, fields) {
            (ACTION_COMMAND, 3) => {
                let command = read_valid_id(reader, PaletteError::InvalidCommandId)?;
                let arguments = read_optional_arguments(reader, StringCap::Max64)?;
                Ok(Self::Command { command, arguments })
            }
            (ACTION_SYMBOL, 2) => {
                let at = reader.at();
                let symbol = reader.str("a symbol: a str")?;
                if symbol.is_empty() || symbol.len() > MAX_SYMBOL_BYTES {
                    return Err(malformed(PaletteError::SymbolOutOfRange, at));
                }
                Ok(Self::Symbol(symbol.into()))
            }
            _ => Err(read::malformed(EXPECTED, at)),
        }
    }
}
