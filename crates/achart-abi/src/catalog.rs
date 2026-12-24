//! The `source.catalog` service contract: how a source lists and searches what it can load
//! (ADR 0067).
//!
//! A source plugin that has a catalog provides [`SERVICE`] at [`VERSION`] in its
//! `achart.services` section (ADR 0046), and the host sets up an instance of it as the catalog
//! with [`Request::InitCatalog`](crate::Request::InitCatalog), outside the graph. The app sends
//! the catalog a [`CatalogRequest`] for each page it shows, and the catalog answers each with a
//! [`CatalogAnswer`]: a [`Page`] of [`Entry`]s, or a [`Problem`]. An entry names what opening it
//! gives, a symbol, a file or a metric, and carries the [`Settings`] that load it, so the app
//! needs to know nothing about the source's settings.
//!
//! The app sends a request only to the catalog of the source the user picked, and may send a
//! new one before the old is answered, as the user types. A catalog may drop every request but
//! the newest it holds, and answer only that one.
//!
//! # Layout
//!
//! A request and an answer are each one MessagePack value:
//!
//! | Value | Encoding |
//! |-------|----------|
//! | Request | `[query: str, after: bin or nil, limit: uint]` |
//! | Answer | `[0, entries: [entry, ...], next: bin or nil]` a page, or `[1, problem, message: str]` |
//! | Entry | `[id: str, title: str, detail: str, kind, settings, timeframes: [timeframe, ...]]` |
//! | Kind | `[0, symbol: str]`, `[1]` a file, or `[2]` a metric |
//! | Timeframe | `[count: uint, unit, settings]`; unit `0` ticks, `1` seconds, `2` minutes, `3` hours, `4` days, `5` weeks, `6` months |
//! | Settings | a map, as in Init's `bin` |
//! | Problem | `0` denied, `1` unavailable, `2` failed |
//!
//! [`CatalogRequest::decode`] and [`CatalogAnswer::decode`] apply the rules that
//! [`CatalogError`] lists, and the encoders refuse what breaks them, so a page always fits in
//! one respond call of [`MAX_HOST_CALL_BYTES`](crate::MAX_HOST_CALL_BYTES): [`MAX_PAGE_ENTRIES`]
//! entries of at most [`MAX_ENTRY_BYTES`] each, and a cursor of at most [`MAX_CURSOR_BYTES`].
//! Every limit counts bytes as encoded: a str's UTF-8 bytes, and an entry's whole MessagePack
//! value. The decoder can't know the request a page answers, so the app checks that a page
//! holds no more entries than it asked for with [`Page::check_limit`].
//!
//! # Serving it
//!
//! ```
//! use achart_abi::catalog::{CatalogAnswer, CatalogRequest, Entry, EntryKind, Page};
//! use achart_abi::Settings;
//!
//! /// What a catalog of two symbols answers, with no network and no paging.
//! fn answer(request: &CatalogRequest) -> CatalogAnswer {
//!     let entries = ["BTCUSDT", "ETHUSDT"]
//!         .into_iter()
//!         .filter(|symbol| symbol.contains(request.query.to_uppercase().as_str()))
//!         .map(|symbol| Entry {
//!             id: symbol.into(),
//!             title: symbol.into(),
//!             detail: String::new(),
//!             kind: EntryKind::Symbol(symbol.into()),
//!             settings: Settings::new().with("symbol", symbol),
//!             timeframes: Vec::new(),
//!         })
//!         .collect();
//!     CatalogAnswer::Page(Page { entries, next: None })
//! }
//!
//! let request = CatalogRequest { query: "eth".into(), after: None, limit: 20 };
//! let bytes = answer(&request).encode().unwrap();
//! let CatalogAnswer::Page(page) = CatalogAnswer::decode(&bytes).unwrap() else { panic!() };
//! assert_eq!(page.entries.len(), 1);
//! ```

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use crate::read::{self, Reader};
use crate::services::compatible;
use crate::settings::{Settings, read_settings, write_settings};
use crate::write::Writer;
use crate::{DecodeError, TooLarge};

/// The contract's name, which a source lists as provided in its `achart.services` section.
pub const SERVICE: &str = "source.catalog";

/// The version of the contract this crate encodes. Below 1.0 the minor version counts as the
/// major (ADR 0046), so a source that provides 0.1.x talks to an app that takes `^0.1`.
pub const VERSION: &str = "0.1.0";

/// What a plugin declares about its catalog, which [`check_declaration`] checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Declaration {
    /// The version of [`SERVICE`] the plugin lists as provided, or `None` if it doesn't.
    pub provided: Option<&'static str>,
    /// Whether the plugin gives a catalog.
    pub catalog: bool,
    /// Whether the plugin has a settings schema.
    pub settings: bool,
    /// Whether the plugin is a sink, which isn't a source and so has no catalog.
    pub sink: bool,
}

/// Checks, in `const`, that a plugin declares a catalog together with what it needs (ADR 0067).
/// The SDK runs it when it writes a plugin's sections.
///
/// - A sink provides no [`SERVICE`], since it isn't a source.
/// - A plugin provides [`SERVICE`] exactly when it gives a catalog.
/// - It provides a version this crate's [`VERSION`] can talk to: the same major version, and
///   below 1.0 the same minor version too, as a range with Cargo's caret rule takes it.
/// - A plugin with a catalog has a settings schema, which the entries' values are checked
///   against.
///
/// # Errors
///
/// A message naming the rule the declaration breaks.
pub const fn check_declaration(declaration: Declaration) -> Result<(), &'static str> {
    let Declaration {
        provided,
        catalog,
        settings,
        sink,
    } = declaration;
    match (provided, catalog) {
        (Some(_), _) | (None, true) if sink => {
            Err("a sink isn't a source, so it can't have a catalog")
        }
        (Some(_), false) => Err("a plugin that provides source.catalog needs a catalog"),
        (None, true) => Err("a plugin with a catalog must provide source.catalog"),
        (Some(_), true) if !settings => Err("a plugin with a catalog needs a settings schema"),
        (Some(version), true) => {
            if compatible(version, VERSION) {
                Ok(())
            } else {
                Err(
                    "a plugin must provide source.catalog in a version the SDK's catalog module speaks",
                )
            }
        }
        (None, false) => Ok(()),
    }
}

/// Defines a limit and the rules that name it, from one literal, so a rule's text can't drift
/// from the number it checks. A rule is a `&'static str`, as a decode error needs, which only
/// `concat!` of literals can build.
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
    /// The most bytes a query holds.
    MAX_QUERY_BYTES: usize = 256;
    QUERY_RULE = "a query of at most ", " bytes";
}

limit! {
    /// The most entries a request asks for and a page holds.
    MAX_PAGE_ENTRIES: u32 = 50;
    LIMIT_RULE = "a limit of 1 to ", " entries";
    PAGE_RULE = "a page of at most ", " entries";
}

limit! {
    /// The most bytes of a cursor, the `after` of a request and the `next` of a page.
    MAX_CURSOR_BYTES: usize = 1024;
    CURSOR_RULE = "a cursor of at most ", " bytes";
}

limit! {
    /// The most bytes one entry encodes to. With [`MAX_PAGE_ENTRIES`] and [`MAX_CURSOR_BYTES`],
    /// a page holds at most 52,224 bytes of entries and cursor, 51 KiB, and 8 bytes of framing
    /// around them, which leaves room in a host call of
    /// [`MAX_HOST_CALL_BYTES`](crate::MAX_HOST_CALL_BYTES) for the respond call around it.
    MAX_ENTRY_BYTES: usize = 1024;
    ENTRY_RULE = "an entry of at most ", " bytes";
}

limit! {
    /// The most bytes of an entry's id.
    MAX_ID_BYTES: usize = 128;
    ID_RULE = "an entry's id of 1 to ", " bytes";
}

limit! {
    /// The most timeframes an entry offers.
    MAX_TIMEFRAMES: usize = 16;
    TIMEFRAMES_RULE = "at most ", " timeframes an entry";
}

limit! {
    /// The most bytes of a problem's message.
    MAX_MESSAGE_BYTES: usize = 1024;
    MESSAGE_RULE = "a problem's message of at most ", " bytes";
}

/// A request for one page of a catalog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogRequest {
    /// What the user typed. Empty asks for the entries the source shows first, such as all of
    /// them or the most traded. The source decides what matches and in what order, and keeps
    /// that order across the pages of one query.
    pub query: String,
    /// The [`Page::next`] of the page before, or `None` for the first page.
    pub after: Option<Vec<u8>>,
    /// The most entries the page may hold, 1 to [`MAX_PAGE_ENTRIES`].
    pub limit: u32,
}

/// A catalog's answer to a [`CatalogRequest`].
#[derive(Clone, Debug, PartialEq)]
pub enum CatalogAnswer {
    /// The entries that match, in the order the app shows them.
    Page(Page),
    /// Why the catalog couldn't list them.
    Problem {
        /// What the app can do about it.
        problem: Problem,
        /// What went wrong, for the user, at most [`MAX_MESSAGE_BYTES`].
        message: String,
    },
}

/// One page of a catalog's entries.
#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    /// At most the request's limit of entries, each id once.
    pub entries: Vec<Entry>,
    /// The cursor the app sends as [`CatalogRequest::after`] for the next page, or `None` if
    /// this page is the last. The bytes are the source's, such as an offset or a token from
    /// the server it lists.
    pub next: Option<Vec<u8>>,
}

impl Page {
    /// Checks that the page holds no more entries than `request` asked for, which the decoder
    /// can't, since it doesn't know the request.
    ///
    /// # Errors
    ///
    /// [`CatalogError::PastTheLimit`] if it holds more.
    pub fn check_limit(&self, request: &CatalogRequest) -> Result<(), CatalogError> {
        let limit = usize::try_from(request.limit).unwrap_or(usize::MAX);
        if self.entries.len() > limit {
            Err(CatalogError::PastTheLimit)
        } else {
            Ok(())
        }
    }
}

/// Something a source can load.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// What the source calls it, unique in the source and the same in every session, so the
    /// app can keep it in a list of recent entries. 1 to [`MAX_ID_BYTES`].
    pub id: String,
    /// What the app shows, such as `BTC/USDT`. Not empty.
    pub title: String,
    /// A second line the app may show, such as `Binance spot`, or empty.
    pub detail: String,
    /// What opening it gives. A symbol entry's symbol becomes the chart's symbol, and its
    /// settings load the node: the source keeps the two in step, since only it knows which of
    /// its settings names the symbol.
    pub kind: EntryKind,
    /// The values of the source's input settings that load it (ADR 0062), which go into the
    /// node's own settings layer.
    pub settings: Settings,
    /// The timeframes the source can load it in, the first the default, each once; empty if
    /// it comes in one form, such as a file. A timeframe's settings go over the entry's.
    pub timeframes: Vec<Timeframe>,
}

/// What opening an entry gives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EntryKind {
    /// A market symbol, as the chart's symbol and the `symbol.1` topic name it (ADR 0052).
    /// Not empty.
    Symbol(String),
    /// The rows of a file.
    File,
    /// A measurement over time, such as a server's load.
    Metric,
}

/// A timeframe an entry can be loaded in, such as 5 minutes.
#[derive(Clone, Debug, PartialEq)]
pub struct Timeframe {
    /// How many units each row covers, at least 1.
    pub count: u32,
    /// The unit.
    pub unit: TimeUnit,
    /// The settings that load it, over the entry's.
    pub settings: Settings,
}

impl Timeframe {
    /// The timeframe as a chart names it (ADR 0062): the count, then `t` for ticks, `s`, `m`,
    /// `h`, `d` or `w`, or `M` for months, such as `5m`, `4h`, `1M` or `100t`. The engine
    /// doesn't read the string; the app shows it and keys settings variants by it.
    #[must_use]
    pub fn chart_timeframe(&self) -> String {
        let unit = match self.unit {
            TimeUnit::Ticks => 't',
            TimeUnit::Seconds => 's',
            TimeUnit::Minutes => 'm',
            TimeUnit::Hours => 'h',
            TimeUnit::Days => 'd',
            TimeUnit::Weeks => 'w',
            TimeUnit::Months => 'M',
        };
        alloc::format!("{}{unit}", self.count)
    }

    /// The count and unit of `name`, a timeframe as a chart names it
    /// ([`chart_timeframe`](Self::chart_timeframe)), or `None` if it isn't one.
    #[must_use]
    pub fn read_chart_timeframe(name: &str) -> Option<(u32, TimeUnit)> {
        let (at, unit) = name.char_indices().next_back()?;
        let unit = match unit {
            't' => TimeUnit::Ticks,
            's' => TimeUnit::Seconds,
            'm' => TimeUnit::Minutes,
            'h' => TimeUnit::Hours,
            'd' => TimeUnit::Days,
            'w' => TimeUnit::Weeks,
            'M' => TimeUnit::Months,
            _ => return None,
        };
        let count = name.get(..at)?;
        // `parse` takes a `+` and leading zeros, which would give one timeframe two names.
        if !count.starts_with(|first| matches!(first, '1'..='9')) {
            return None;
        }
        Some((count.parse().ok()?, unit))
    }
}

/// The unit of a [`Timeframe`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeUnit {
    /// Rows of a number of ticks or trades each; a count of 1 is the feed's rows as they come.
    Ticks,
    /// Seconds.
    Seconds,
    /// Minutes.
    Minutes,
    /// Hours.
    Hours,
    /// Days.
    Days,
    /// Weeks.
    Weeks,
    /// Calendar months.
    Months,
}

/// Why a catalog or palette provider couldn't answer, which says what the app can offer the user
/// (ADR 0067, ADR 0075).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// The host refused a call the answer needs, such as a `net` host or a secret the user
    /// didn't grant or enter. The app offers to review the plugin's grants.
    Denied,
    /// The server the provider talks to can't be reached or turned the request away for now.
    /// The app offers to try again.
    Unavailable,
    /// Anything else.
    Failed,
}

/// A rule of the contract that a request or an answer breaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CatalogError {
    /// The query is longer than [`MAX_QUERY_BYTES`].
    QueryTooLong,
    /// The limit is 0 or past [`MAX_PAGE_ENTRIES`].
    LimitOutOfRange,
    /// A cursor is longer than [`MAX_CURSOR_BYTES`].
    CursorTooLong,
    /// The page holds more than [`MAX_PAGE_ENTRIES`] entries.
    TooManyEntries,
    /// Two entries of the page have the same id.
    RepeatedId,
    /// An entry's id is empty or longer than [`MAX_ID_BYTES`].
    IdOutOfRange,
    /// An entry's title is empty.
    EmptyTitle,
    /// A symbol entry's symbol is empty.
    EmptySymbol,
    /// An entry offers more than [`MAX_TIMEFRAMES`] timeframes.
    TooManyTimeframes,
    /// An entry offers one timeframe twice.
    RepeatedTimeframe,
    /// A timeframe's count is 0.
    ZeroCount,
    /// An entry encodes to more than [`MAX_ENTRY_BYTES`].
    EntryTooLarge,
    /// A problem's message is longer than [`MAX_MESSAGE_BYTES`].
    MessageTooLong,
    /// A page holds more entries than its request's limit, which [`Page::check_limit`] checks.
    PastTheLimit,
    /// A length doesn't fit in a `u32`, which the other rules keep from happening.
    TooLarge,
}

impl CatalogError {
    /// The rule, as a decode error names it.
    const fn rule(self) -> &'static str {
        match self {
            Self::QueryTooLong => QUERY_RULE,
            Self::LimitOutOfRange => LIMIT_RULE,
            Self::CursorTooLong => CURSOR_RULE,
            Self::TooManyEntries => PAGE_RULE,
            Self::RepeatedId => "an entry whose id no other entry of the page has",
            Self::IdOutOfRange => ID_RULE,
            Self::EmptyTitle => "an entry's title that isn't empty",
            Self::EmptySymbol => "a symbol that isn't empty",
            Self::TooManyTimeframes => TIMEFRAMES_RULE,
            Self::RepeatedTimeframe => "each timeframe of an entry once",
            Self::ZeroCount => "a timeframe's count of at least 1",
            Self::EntryTooLarge => ENTRY_RULE,
            Self::MessageTooLong => MESSAGE_RULE,
            Self::PastTheLimit => "a page of at most the request's limit of entries",
            Self::TooLarge => "lengths that fit in u32",
        }
    }
}

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the catalog contract expects {}", self.rule())
    }
}

impl core::error::Error for CatalogError {}

impl CatalogRequest {
    /// Encodes the request.
    ///
    /// # Errors
    ///
    /// The first rule the request breaks.
    pub fn encode(&self) -> Result<Vec<u8>, CatalogError> {
        self.check()?;
        let mut writer = Writer::new();
        writer.array(3);
        writer.str(&self.query);
        write_cursor(&mut writer, self.after.as_deref());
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
        reader.fields(3, "a catalog request: an array of 3")?;
        let at = reader.at();
        let query = reader.str("a query: a str")?;
        if query.len() > MAX_QUERY_BYTES {
            return Err(malformed(CatalogError::QueryTooLong, at));
        }
        let after = read_cursor(&mut reader)?;
        let at = reader.at();
        let limit = reader.uint("a limit: an integer")?;
        let limit = u32::try_from(limit)
            .ok()
            .filter(|limit| (1..=MAX_PAGE_ENTRIES).contains(limit))
            .ok_or_else(|| malformed(CatalogError::LimitOutOfRange, at))?;
        reader.end()?;
        Ok(Self {
            query: query.into(),
            after,
            limit,
        })
    }

    fn check(&self) -> Result<(), CatalogError> {
        if self.query.len() > MAX_QUERY_BYTES {
            return Err(CatalogError::QueryTooLong);
        }
        check_cursor(self.after.as_deref())?;
        if !(1..=MAX_PAGE_ENTRIES).contains(&self.limit) {
            return Err(CatalogError::LimitOutOfRange);
        }
        Ok(())
    }
}

/// The tags of [`CatalogAnswer`]'s variants.
const PAGE: u64 = 0;
const PROBLEM: u64 = 1;

impl CatalogAnswer {
    /// Encodes the answer.
    ///
    /// # Errors
    ///
    /// The first rule the answer breaks.
    pub fn encode(&self) -> Result<Vec<u8>, CatalogError> {
        let mut writer = Writer::new();
        match self {
            Self::Page(page) => {
                let entries = encode_entries(&page.entries)?;
                check_cursor(page.next.as_deref())?;
                writer.array(3);
                writer.uint(PAGE);
                writer.array(entries.len());
                for entry in &entries {
                    writer.raw(entry);
                }
                write_cursor(&mut writer, page.next.as_deref());
            }
            Self::Problem { problem, message } => {
                if message.len() > MAX_MESSAGE_BYTES {
                    return Err(CatalogError::MessageTooLong);
                }
                writer.array(3);
                writer.uint(PROBLEM);
                writer.uint(problem.code());
                writer.str(message);
            }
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
        reader.fields(3, "a catalog answer: an array of 3")?;
        let answer = match reader.uint("an answer's tag: 0 or 1")? {
            PAGE => Self::Page(read_page(&mut reader)?),
            PROBLEM => {
                let problem = Problem::read(&mut reader)?;
                let at = reader.at();
                let message = reader.str("a problem's message: a str")?;
                if message.len() > MAX_MESSAGE_BYTES {
                    return Err(malformed(CatalogError::MessageTooLong, at));
                }
                Self::Problem {
                    problem,
                    message: message.into(),
                }
            }
            _ => return Err(reader.malformed("an answer's tag: 0 or 1")),
        };
        reader.end()?;
        Ok(answer)
    }
}

/// Encodes each entry on its own, so its size can be checked, after checking the page's rules.
fn encode_entries(entries: &[Entry]) -> Result<Vec<Vec<u8>>, CatalogError> {
    if entries.len() > MAX_PAGE_ENTRIES as usize {
        return Err(CatalogError::TooManyEntries);
    }
    let mut encoded = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        entry.check()?;
        check_unique_id(entries.get(..index).unwrap_or_default(), &entry.id)?;
        let mut writer = Writer::new();
        entry.write(&mut writer);
        let bytes = writer
            .finish()
            .map_err(|TooLarge| CatalogError::EntryTooLarge)?;
        check_entry_size(bytes.len())?;
        encoded.push(bytes);
    }
    Ok(encoded)
}

fn read_page(reader: &mut Reader<'_>) -> Result<Page, DecodeError> {
    let at = reader.at();
    let len = reader.array("entries: an array")?;
    if len > MAX_PAGE_ENTRIES as usize {
        return Err(malformed(CatalogError::TooManyEntries, at));
    }
    let mut entries: Vec<Entry> = reader.vec_for(len);
    for _ in 0..len {
        let at = reader.at();
        let entry = Entry::read(reader)?;
        let checked = entry
            .check()
            .and(check_unique_id(&entries, &entry.id))
            .and(check_entry_size(reader.at() - at));
        checked.map_err(|error| malformed(error, at))?;
        entries.push(entry);
    }
    let next = read_cursor(reader)?;
    Ok(Page { entries, next })
}

fn check_entry_size(len: usize) -> Result<(), CatalogError> {
    if len > MAX_ENTRY_BYTES {
        Err(CatalogError::EntryTooLarge)
    } else {
        Ok(())
    }
}

fn check_unique_id(before: &[Entry], id: &str) -> Result<(), CatalogError> {
    if before.iter().any(|entry| entry.id == id) {
        Err(CatalogError::RepeatedId)
    } else {
        Ok(())
    }
}

impl Entry {
    /// The values that go into the node's own settings layer to load the entry in its
    /// timeframe at `index` in [`timeframes`](Self::timeframes) (ADR 0062): the entry's
    /// settings, with the timeframe's over them. The host's resolver lays the layer over the
    /// others and makes the node's description from the result, so these are never the whole
    /// settings.
    ///
    /// `None` takes the first timeframe, the default, or none for an entry without any. An
    /// index past the timeframes gives `None`.
    #[must_use]
    pub fn node_settings(&self, index: Option<usize>) -> Option<Settings> {
        let timeframe = match index {
            Some(index) => Some(self.timeframes.get(index)?),
            None => self.timeframes.first(),
        };
        let over = timeframe
            .into_iter()
            .flat_map(|timeframe| timeframe.settings.iter());
        Some(over.fold(self.settings.clone(), |settings, (name, value)| {
            settings.with(name, value.clone())
        }))
    }

    fn check(&self) -> Result<(), CatalogError> {
        if self.id.is_empty() || self.id.len() > MAX_ID_BYTES {
            return Err(CatalogError::IdOutOfRange);
        }
        if self.title.is_empty() {
            return Err(CatalogError::EmptyTitle);
        }
        if matches!(&self.kind, EntryKind::Symbol(symbol) if symbol.is_empty()) {
            return Err(CatalogError::EmptySymbol);
        }
        if self.timeframes.len() > MAX_TIMEFRAMES {
            return Err(CatalogError::TooManyTimeframes);
        }
        for (index, timeframe) in self.timeframes.iter().enumerate() {
            if timeframe.count == 0 {
                return Err(CatalogError::ZeroCount);
            }
            let earlier = self.timeframes.get(..index).unwrap_or_default();
            if earlier
                .iter()
                .any(|other| (other.count, other.unit) == (timeframe.count, timeframe.unit))
            {
                return Err(CatalogError::RepeatedTimeframe);
            }
        }
        Ok(())
    }

    fn write(&self, writer: &mut Writer) {
        writer.array(6);
        writer.str(&self.id);
        writer.str(&self.title);
        writer.str(&self.detail);
        match &self.kind {
            EntryKind::Symbol(symbol) => {
                writer.array(2);
                writer.uint(SYMBOL);
                writer.str(symbol);
            }
            EntryKind::File => {
                writer.array(1);
                writer.uint(FILE);
            }
            EntryKind::Metric => {
                writer.array(1);
                writer.uint(METRIC);
            }
        }
        write_settings(writer, &self.settings);
        writer.array(self.timeframes.len());
        for timeframe in &self.timeframes {
            writer.array(3);
            writer.uint(timeframe.count.into());
            writer.uint(timeframe.unit.code());
            write_settings(writer, &timeframe.settings);
        }
    }

    fn read(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        reader.fields(6, "an entry: an array of 6")?;
        let id = reader.str("an entry's id: a str")?.into();
        let title = reader.str("an entry's title: a str")?.into();
        let detail = reader.str("an entry's detail: a str")?.into();
        let kind = read_kind(reader)?;
        let settings = read_settings(reader)?;
        let at = reader.at();
        let len = reader.array("timeframes: an array")?;
        if len > MAX_TIMEFRAMES {
            return Err(malformed(CatalogError::TooManyTimeframes, at));
        }
        let mut timeframes = reader.vec_for(len);
        for _ in 0..len {
            timeframes.push(read_timeframe(reader)?);
        }
        Ok(Self {
            id,
            title,
            detail,
            kind,
            settings,
            timeframes,
        })
    }
}

/// The tags of [`EntryKind`]'s variants.
const SYMBOL: u64 = 0;
const FILE: u64 = 1;
const METRIC: u64 = 2;

fn read_kind(reader: &mut Reader<'_>) -> Result<EntryKind, DecodeError> {
    const EXPECTED: &str = "an entry's kind: [0, symbol], [1] or [2]";
    let at = reader.at();
    let fields = reader.array(EXPECTED)?;
    let kind = match (reader.uint(EXPECTED)?, fields) {
        (SYMBOL, 2) => EntryKind::Symbol(reader.str("a symbol: a str")?.into()),
        (FILE, 1) => EntryKind::File,
        (METRIC, 1) => EntryKind::Metric,
        _ => {
            return Err(read::malformed(EXPECTED, at));
        }
    };
    Ok(kind)
}

fn read_timeframe(reader: &mut Reader<'_>) -> Result<Timeframe, DecodeError> {
    const EXPECTED_COUNT: &str = "a timeframe's count: an integer that fits in u32";
    reader.fields(3, "a timeframe: an array of 3")?;
    let at = reader.at();
    let count = u32::try_from(reader.uint(EXPECTED_COUNT)?)
        .map_err(|_overflow| read::malformed(EXPECTED_COUNT, at))?;
    let unit = TimeUnit::read(reader)?;
    let settings = read_settings(reader)?;
    Ok(Timeframe {
        count,
        unit,
        settings,
    })
}

impl TimeUnit {
    const ALL: [Self; 7] = [
        Self::Ticks,
        Self::Seconds,
        Self::Minutes,
        Self::Hours,
        Self::Days,
        Self::Weeks,
        Self::Months,
    ];

    const fn code(self) -> u64 {
        match self {
            Self::Ticks => 0,
            Self::Seconds => 1,
            Self::Minutes => 2,
            Self::Hours => 3,
            Self::Days => 4,
            Self::Weeks => 5,
            Self::Months => 6,
        }
    }

    fn read(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        const EXPECTED: &str = "a timeframe's unit: 0 to 6";
        let at = reader.at();
        let code = reader.uint(EXPECTED)?;
        Self::ALL
            .into_iter()
            .find(|unit| unit.code() == code)
            .ok_or(read::malformed(EXPECTED, at))
    }
}

impl Problem {
    pub(crate) const fn code(self) -> u64 {
        match self {
            Self::Denied => 0,
            Self::Unavailable => 1,
            Self::Failed => 2,
        }
    }

    pub(crate) fn read(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        const EXPECTED: &str = "a problem: 0 to 2";
        let at = reader.at();
        let code = reader.uint(EXPECTED)?;
        [Self::Denied, Self::Unavailable, Self::Failed]
            .into_iter()
            .find(|problem| problem.code() == code)
            .ok_or(read::malformed(EXPECTED, at))
    }
}

fn check_cursor(cursor: Option<&[u8]>) -> Result<(), CatalogError> {
    if cursor.is_some_and(|cursor| cursor.len() > MAX_CURSOR_BYTES) {
        Err(CatalogError::CursorTooLong)
    } else {
        Ok(())
    }
}

fn write_cursor(writer: &mut Writer, cursor: Option<&[u8]>) {
    match cursor {
        Some(cursor) => {
            writer.bin_len(cursor.len());
            writer.raw(cursor);
        }
        None => writer.nil(),
    }
}

fn read_cursor(reader: &mut Reader<'_>) -> Result<Option<Vec<u8>>, DecodeError> {
    if reader.nil() {
        return Ok(None);
    }
    let at = reader.at();
    let cursor = reader.bin("a cursor: a bin or nil")?;
    check_cursor(Some(cursor)).map_err(|error| malformed(error, at))?;
    Ok(Some(cursor.to_vec()))
}

/// The bytes of a request or answer whose rules were checked. The checks bound every length
/// far below `u32::MAX`, so the writer refuses none in practice.
fn finish(writer: Writer) -> Result<Vec<u8>, CatalogError> {
    writer.finish().map_err(|TooLarge| CatalogError::TooLarge)
}

fn malformed(error: CatalogError, at: usize) -> DecodeError {
    read::malformed(error.rule(), at)
}

#[cfg(test)]
mod tests;
