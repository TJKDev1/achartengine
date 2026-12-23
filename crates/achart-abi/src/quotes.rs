//! The `source.quotes` contract: how a source gives the last price and the daily change of many
//! symbols at once, outside the graph (ADR 0102).
//!
//! A source that can quote provides [`SERVICE`] at [`VERSION`] in its `achart.services` section,
//! and the host builds an instance of it with
//! [`Request::InitQuotes`](crate::Request::InitQuotes). While it is built, the instance takes the
//! set of entries to quote with [`HostRequest::QuotedEntries`](crate::HostRequest::QuotedEntries),
//! whose results are each a whole set, and it answers with [`Report`]s in
//! [`HostRequest::ReportQuotes`](crate::HostRequest::ReportQuotes). An entry is named by its
//! catalog id, [`Entry::id`](crate::catalog::Entry::id).
//!
//! # Layout
//!
//! | Value | Encoding |
//! |-------|----------|
//! | Set | `[id: str, ...]`, each once |
//! | Report | `[licence: [export, redistribute], [[id: str, answer], ...]]` |
//! | Answer | `[0, price: f64, decimals, change or nil, traded at: int or nil]` a quote, `[1]` unknown, or `[2, message: str]` refused |
//! | Change | `[amount: f64, since]`; since `0` the previous close or `1` a day before |
//!
//! A licence rule is `0` allowed or `1` forbidden, as in a column's metadata (ADR 0016).
//! [`Report::decode`] and [`decode_entries`] apply the rules that [`QuotesError`] lists, and the
//! encoders refuse what breaks them, so a report always fits in one host call.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use achart_core::{Licence, Timestamp};

use crate::catalog::MAX_ID_BYTES;
use crate::data::{read_licence, write_licence};
use crate::read::{Reader, malformed};
use crate::services::compatible;
use crate::write::Writer;
use crate::{DecodeError, TooLarge};

/// The contract's name, which a source lists as provided in its `achart.services` section.
pub const SERVICE: &str = "source.quotes";

/// The version of the contract this crate encodes. Below 1.0 the minor version counts as the
/// major (ADR 0046).
pub const VERSION: &str = "0.1.0";

/// The most entries in a set. With ids of [`MAX_ID_BYTES`] a set takes 65,003 bytes.
pub const MAX_ENTRIES: usize = 500;

/// The most answers in a report. With the longest ids and messages a report takes 39,207 bytes,
/// which leaves room in a host call of [`MAX_HOST_CALL_BYTES`](crate::MAX_HOST_CALL_BYTES).
pub const MAX_REPORT_ANSWERS: usize = 100;

/// The most bytes of a refusal's message.
pub const MAX_MESSAGE_BYTES: usize = 256;

/// The most decimals a price shows, as many as the smallest unit of ether has.
pub const MAX_DECIMALS: u8 = 18;

/// What a plugin declares about its quotes, which [`check_declaration`] checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Declaration {
    /// The version of [`SERVICE`] the plugin lists as provided, or `None` if it doesn't.
    pub provided: Option<&'static str>,
    /// Whether the plugin gives a function that builds its quotes instance.
    pub quotes: bool,
    /// Whether the plugin has a catalog.
    pub catalog: bool,
}

/// Checks, in `const`, that a plugin declares its quotes together with what they need. The SDK
/// runs it when it writes a plugin's sections.
///
/// A plugin provides [`SERVICE`] exactly when it gives quotes, in a version [`VERSION`] can talk
/// to, and it has a catalog, since the entries to quote are named by their catalog ids.
///
/// # Errors
///
/// A message naming the rule the declaration breaks.
pub const fn check_declaration(declaration: Declaration) -> Result<(), &'static str> {
    let Declaration {
        provided,
        quotes,
        catalog,
    } = declaration;
    match (provided, quotes) {
        (None, false) => Ok(()),
        (Some(_), false) => Err("a plugin that provides source.quotes needs quotes"),
        (None, true) => Err("a plugin with quotes must provide source.quotes"),
        (Some(_), true) if !catalog => Err("a plugin with quotes needs a catalog"),
        (Some(version), true) => {
            if compatible(version, VERSION) {
                Ok(())
            } else {
                Err(
                    "a plugin must provide source.quotes in a version the SDK's quotes module speaks",
                )
            }
        }
    }
}

/// What a source reports in one call: the latest answers for some entries of the set.
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    /// What the licence of the quotes in this report allows, for the source's feed.
    pub licence: Licence,
    /// At most [`MAX_REPORT_ANSWERS`]. A later answer for an entry replaces an earlier one.
    pub answers: Vec<EntryAnswer>,
}

/// A source's answer for one entry.
#[derive(Clone, Debug, PartialEq)]
pub struct EntryAnswer {
    /// The entry's catalog id, as the set names it.
    pub id: String,
    /// What the source says about it.
    pub answer: QuoteAnswer,
}

impl EntryAnswer {
    /// `answer` for the entry `id`.
    #[must_use]
    pub fn new(id: impl Into<String>, answer: QuoteAnswer) -> Self {
        Self {
            id: id.into(),
            answer,
        }
    }
}

/// What a source says about an entry it was asked to quote.
#[derive(Clone, Debug, PartialEq)]
pub enum QuoteAnswer {
    /// Its price.
    Quote(Quote),
    /// The source has no entry with this id, such as a symbol the exchange delisted.
    Unknown,
    /// The server refuses to quote it, such as a symbol the user's key doesn't cover.
    Refused {
        /// Why, for the user. At most [`MAX_MESSAGE_BYTES`].
        message: String,
    },
}

/// An entry's last price and how far it moved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quote {
    /// The price of the last trade. Finite.
    pub price: f64,
    /// How many decimals the price and the change show, at most [`MAX_DECIMALS`].
    pub decimals: u8,
    /// How far the price moved, or `None` if the source doesn't know.
    pub change: Option<QuoteChange>,
    /// When the last trade was, or `None` if the source doesn't know.
    pub traded_at: Option<Timestamp>,
}

/// How far a price moved from an earlier one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QuoteChange {
    /// The price less the earlier price, in the price's unit. Finite.
    pub amount: f64,
    /// Which earlier price it is measured from.
    pub since: QuoteSince,
}

/// The earlier price a [`QuoteChange`] is measured from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuoteSince {
    /// The close of the previous session, as for a stock.
    PreviousClose,
    /// The price 24 hours before, as for a market that never closes.
    DayBefore,
}

impl Quote {
    /// The change as a percentage of the earlier price's size, so it has the amount's sign:
    /// 1.92 for 1.92%. `None` without a change, when the earlier price is 0, or when it or the
    /// percentage is too large for an `f64`.
    ///
    /// ```
    /// use achart_abi::quotes::{Quote, QuoteChange, QuoteSince};
    ///
    /// let change = QuoteChange { amount: 5.0, since: QuoteSince::DayBefore };
    /// let quote = Quote { price: 105.0, decimals: 1, change: Some(change), traded_at: None };
    /// assert_eq!(quote.change_percent(), Some(5.0));
    /// ```
    #[must_use]
    pub fn change_percent(&self) -> Option<f64> {
        let amount = self.change?.amount;
        let earlier = self.price - amount;
        if earlier == 0.0 || earlier.is_infinite() {
            return None;
        }
        Some(amount / earlier.abs() * 100.0).filter(|percent| percent.is_finite())
    }
}

/// A rule of the contract that a set or a report breaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuotesError {
    /// A set holds more than [`MAX_ENTRIES`].
    TooManyEntries,
    /// A set names an entry twice.
    RepeatedId,
    /// An id is empty or longer than [`MAX_ID_BYTES`].
    IdOutOfRange,
    /// A report holds more than [`MAX_REPORT_ANSWERS`].
    TooManyAnswers,
    /// A price or a change is infinite or not a number.
    NotFinite,
    /// A price has more than [`MAX_DECIMALS`].
    TooManyDecimals,
    /// A refusal's message is longer than [`MAX_MESSAGE_BYTES`].
    MessageTooLong,
    /// A length doesn't fit in a `u32`, which the other rules keep from happening.
    TooLarge,
}

impl QuotesError {
    /// The rule, as a decode error names it.
    const fn rule(self) -> &'static str {
        match self {
            Self::TooManyEntries => "a set of at most 500 entries to quote",
            Self::RepeatedId => "each entry to quote once",
            Self::IdOutOfRange => "an entry's id of 1 to 128 bytes",
            Self::TooManyAnswers => "a report of at most 100 answers",
            Self::NotFinite => "a finite price and change",
            Self::TooManyDecimals => "a price of at most 18 decimals",
            Self::MessageTooLong => "a refusal's message of at most 256 bytes",
            Self::TooLarge => "lengths that fit in u32",
        }
    }
}

impl fmt::Display for QuotesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the quotes contract expects {}", self.rule())
    }
}

impl core::error::Error for QuotesError {}

/// Whether `id` can name an entry: 1 to [`MAX_ID_BYTES`] bytes.
#[must_use]
pub const fn valid_entry_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID_BYTES
}

/// Encodes the set of entries to quote.
///
/// # Errors
///
/// The first rule the set breaks.
pub fn encode_entries<S: AsRef<str>>(ids: &[S]) -> Result<Vec<u8>, QuotesError> {
    if ids.len() > MAX_ENTRIES {
        return Err(QuotesError::TooManyEntries);
    }
    let mut seen = BTreeSet::new();
    let mut writer = Writer::new();
    writer.array(ids.len());
    for id in ids {
        let id = id.as_ref();
        check_id(id)?;
        if !seen.insert(id) {
            return Err(QuotesError::RepeatedId);
        }
        writer.str(id);
    }
    finish(writer)
}

/// Decodes the set of entries to quote.
///
/// # Errors
///
/// A [`DecodeError`] if `bytes` isn't exactly one set that keeps the rules.
pub fn decode_entries(bytes: &[u8]) -> Result<Vec<String>, DecodeError> {
    let mut reader = Reader::new(bytes);
    let len = read_len(
        &mut reader,
        "a set of entries to quote: an array",
        MAX_ENTRIES,
        QuotesError::TooManyEntries,
    )?;
    let mut ids = reader.vec_for(len);
    let mut seen = BTreeSet::new();
    for _ in 0..len {
        let at = reader.at();
        let id = read_id(&mut reader)?;
        if !seen.insert(id) {
            return Err(broken(QuotesError::RepeatedId, at));
        }
        ids.push(id.into());
    }
    reader.end()?;
    Ok(ids)
}

impl Report {
    /// Encodes the report.
    ///
    /// # Errors
    ///
    /// The first rule the report breaks.
    pub fn encode(&self) -> Result<Vec<u8>, QuotesError> {
        encode_report(self.licence, &self.answers)
    }

    /// Decodes a report.
    ///
    /// # Errors
    ///
    /// A [`DecodeError`] if `bytes` isn't exactly one report that keeps the rules.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        reader.fields(2, "a report of quotes: an array of 2")?;
        let licence = read_licence(&mut reader)?;
        let len = read_len(
            &mut reader,
            "a report's answers: an array",
            MAX_REPORT_ANSWERS,
            QuotesError::TooManyAnswers,
        )?;
        let mut answers = reader.vec_for(len);
        for _ in 0..len {
            reader.fields(2, "an entry's answer: [id, answer]")?;
            answers.push(EntryAnswer {
                id: read_id(&mut reader)?.into(),
                answer: read_answer(&mut reader)?,
            });
        }
        reader.end()?;
        Ok(Self { licence, answers })
    }
}

/// Encodes a [`Report`] of `answers`, without copying them into one first.
///
/// # Errors
///
/// As [`Report::encode`].
pub fn encode_report(licence: Licence, answers: &[EntryAnswer]) -> Result<Vec<u8>, QuotesError> {
    if answers.len() > MAX_REPORT_ANSWERS {
        return Err(QuotesError::TooManyAnswers);
    }
    let mut writer = Writer::new();
    writer.array(2);
    write_licence(&mut writer, licence);
    writer.array(answers.len());
    for EntryAnswer { id, answer } in answers {
        check_id(id)?;
        writer.array(2);
        writer.str(id);
        write_answer(&mut writer, answer)?;
    }
    finish(writer)
}

/// The tags of [`QuoteAnswer`]'s variants.
const QUOTE: u64 = 0;
const UNKNOWN: u64 = 1;
const REFUSED: u64 = 2;

/// The numbers of [`QuoteSince`]'s variants.
const PREVIOUS_CLOSE: u64 = 0;
const DAY_BEFORE: u64 = 1;

fn write_answer(writer: &mut Writer, answer: &QuoteAnswer) -> Result<(), QuotesError> {
    match answer {
        QuoteAnswer::Quote(quote) => {
            check_finite(quote.price)?;
            if quote.decimals > MAX_DECIMALS {
                return Err(QuotesError::TooManyDecimals);
            }
            writer.array(5);
            writer.uint(QUOTE);
            writer.f64(quote.price);
            writer.uint(quote.decimals.into());
            write_change(writer, quote.change)?;
            match quote.traded_at {
                Some(time) => writer.int(time.0),
                None => writer.nil(),
            }
        }
        QuoteAnswer::Unknown => {
            writer.array(1);
            writer.uint(UNKNOWN);
        }
        QuoteAnswer::Refused { message } => {
            if message.len() > MAX_MESSAGE_BYTES {
                return Err(QuotesError::MessageTooLong);
            }
            writer.array(2);
            writer.uint(REFUSED);
            writer.str(message);
        }
    }
    Ok(())
}

fn write_change(writer: &mut Writer, change: Option<QuoteChange>) -> Result<(), QuotesError> {
    let Some(change) = change else {
        writer.nil();
        return Ok(());
    };
    check_finite(change.amount)?;
    writer.array(2);
    writer.f64(change.amount);
    writer.uint(match change.since {
        QuoteSince::PreviousClose => PREVIOUS_CLOSE,
        QuoteSince::DayBefore => DAY_BEFORE,
    });
    Ok(())
}

fn read_answer(reader: &mut Reader<'_>) -> Result<QuoteAnswer, DecodeError> {
    const EXPECTED: &str = "an answer: a quote of 5 fields, [1] unknown or [2, message] refused";
    let at = reader.at();
    let fields = reader.array(EXPECTED)?;
    if fields == 0 {
        return Err(malformed(EXPECTED, at));
    }
    match (reader.uint(EXPECTED)?, fields) {
        (QUOTE, 5) => Ok(QuoteAnswer::Quote(read_quote(reader)?)),
        (UNKNOWN, 1) => Ok(QuoteAnswer::Unknown),
        (REFUSED, 2) => {
            let at = reader.at();
            let message = reader.str("a refusal's message: a str")?;
            if message.len() > MAX_MESSAGE_BYTES {
                return Err(broken(QuotesError::MessageTooLong, at));
            }
            Ok(QuoteAnswer::Refused {
                message: message.into(),
            })
        }
        _ => Err(malformed(EXPECTED, at)),
    }
}

fn read_quote(reader: &mut Reader<'_>) -> Result<Quote, DecodeError> {
    let price = read_finite(reader)?;
    let at = reader.at();
    let decimals = u8::try_from(reader.uint("a price's decimals: an integer")?)
        .ok()
        .filter(|&decimals| decimals <= MAX_DECIMALS)
        .ok_or_else(|| broken(QuotesError::TooManyDecimals, at))?;
    let change = if reader.nil() {
        None
    } else {
        Some(read_change(reader)?)
    };
    let traded_at = if reader.nil() {
        None
    } else {
        Some(Timestamp(reader.int("a trade's time: nil or an integer")?))
    };
    Ok(Quote {
        price,
        decimals,
        change,
        traded_at,
    })
}

fn read_change(reader: &mut Reader<'_>) -> Result<QuoteChange, DecodeError> {
    const EXPECTED: &str = "what a change is since: 0 the previous close or 1 a day before";
    reader.fields(2, "a price's change: [amount, since] or nil")?;
    let amount = read_finite(reader)?;
    let at = reader.at();
    let since = match reader.uint(EXPECTED)? {
        PREVIOUS_CLOSE => QuoteSince::PreviousClose,
        DAY_BEFORE => QuoteSince::DayBefore,
        _ => return Err(malformed(EXPECTED, at)),
    };
    Ok(QuoteChange { amount, since })
}

fn read_finite(reader: &mut Reader<'_>) -> Result<f64, DecodeError> {
    let at = reader.at();
    let value = reader.f64("a price or change: an f64")?;
    check_finite(value).map_err(|error| broken(error, at))?;
    Ok(value)
}

fn read_id<'a>(reader: &mut Reader<'a>) -> Result<&'a str, DecodeError> {
    let at = reader.at();
    let id = reader.str("an entry's id: a str")?;
    check_id(id).map_err(|error| broken(error, at))?;
    Ok(id)
}

/// Reads the length of an array that holds at most `most`.
fn read_len(
    reader: &mut Reader<'_>,
    expected: &'static str,
    most: usize,
    too_many: QuotesError,
) -> Result<usize, DecodeError> {
    let at = reader.at();
    let len = reader.array(expected)?;
    if len > most {
        return Err(broken(too_many, at));
    }
    Ok(len)
}

const fn check_id(id: &str) -> Result<(), QuotesError> {
    if valid_entry_id(id) {
        Ok(())
    } else {
        Err(QuotesError::IdOutOfRange)
    }
}

const fn check_finite(value: f64) -> Result<(), QuotesError> {
    if value.is_finite() {
        Ok(())
    } else {
        Err(QuotesError::NotFinite)
    }
}

const fn broken(error: QuotesError, at: usize) -> DecodeError {
    DecodeError::Malformed {
        expected: error.rule(),
        at,
    }
}

fn finish(writer: Writer) -> Result<Vec<u8>, QuotesError> {
    writer.finish().map_err(|TooLarge| QuotesError::TooLarge)
}

#[cfg(test)]
mod tests;
