//! A source plugin for `achart-host-wasmtime`'s tests, which loads older bars over HTTP and
//! keeps them in its private store (ADR 0036, ADR 0054, ADR 0057).
//!
//! Each time it starts over it sends one live bar, at the update's time with a close of 100.
//! When the host asks for older rows ([`Context::load_older`]), it loads the bars from that time
//! up to its first bar: from its store if the ranges it stored cover that span with no hole, and
//! otherwise with a `GET` to `https://history.example.com/bars?from=<ns>&to=<ns>`, whose body
//! has one bar per line: its time in nanoseconds, a space, then its close. A fetched range goes
//! into the store, so the same request after a restart fetches nothing, and a range the store
//! has lost is forgotten and its span fetched again. The bars reach the output as a revise of
//! rows `0..0`, leaving out any at or after the first bar it sent ([`Dataset::rows_before`]).
//!
//! It has no settings and no inputs, so it updates only when it's woken.

mod encoding;

use core::ops::Range;

use achart_sdk::Settings;
use achart_sdk::core::{
    Change, ColumnSpec, ColumnType, Context, Dataset, Input, Node, NodeError, Schema, Timestamp,
};
use achart_sdk::host::storage::{CacheError, CachedRead, RangeCache, join_ranges};
use achart_sdk::host::{HostError, HttpResponse, Token, net};

/// The close of each live bar.
const LIVE_CLOSE: f64 = 100.0;

/// The prefix of the keys the cache stores its ranges under.
const CACHE_PREFIX: &str = "history";

/// A source with one live bar per start, and older bars from its store or the feed.
#[derive(Debug)]
struct History {
    /// The ranges of bars in the store.
    cache: RangeCache,
    /// The time of the first bar sent since the node last started over.
    first: Option<Timestamp>,
    /// The earliest time the host asked for that no load has started on yet.
    wanted: Option<Timestamp>,
    /// The load under way, if any.
    loading: Option<Loading>,
}

/// Where the older bars of a range are coming from.
#[derive(Debug)]
enum Loading {
    /// The feed, for the whole range.
    Fetch(Range<Timestamp>, Token<HttpResponse>),
    /// The store, whose ranges cover the range.
    Cache(Range<Timestamp>, CachedRead),
}

impl Node for History {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![Schema {
            columns: vec![ColumnSpec::new("close", ColumnType::F64)],
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        }]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        // A cache that couldn't read its list has closed, and the source fetches every span.
        let _closed = self.cache.poll();
        if let Some(from) = context.load_older() {
            self.wanted = Some(self.wanted.map_or(from, |wanted| wanted.min(from)));
        }
        let mut changes = Vec::new();
        if context.starting_over() {
            let live = encoding::bars(vec![context.now()], vec![LIVE_CLOSE]).map_err(node_error)?;
            changes.push(Change::Reset(live));
            self.first = Some(context.now());
        }
        if let Some(older) = self.check_loaded()? {
            changes.extend(self.revise_before_first(&older)?);
        }
        self.start_loading()?;
        Ok(vec![changes])
    }
}

impl History {
    /// The older bars of the load under way, once all of them have arrived.
    fn check_loaded(&mut self) -> Result<Option<Dataset>, NodeError> {
        match self.loading.take() {
            None => Ok(None),
            Some(Loading::Fetch(range, mut token)) => {
                let Some(result) = token.take() else {
                    self.loading = Some(Loading::Fetch(range, token));
                    return Ok(None);
                };
                let bars = read_response(result.map_err(host_error)?)?;
                let bytes = encoding::encode_bars(&bars).map_err(node_error)?;
                self.cache.store(range, &bytes);
                Ok(Some(bars))
            }
            Some(Loading::Cache(span, mut read)) => {
                let ranges = match read.take() {
                    Ok(Some(ranges)) => ranges,
                    Ok(None) => {
                        self.loading = Some(Loading::Cache(span, read));
                        return Ok(None);
                    }
                    Err(CacheError::Lost(lost)) => {
                        self.cache.forget(lost);
                        self.loading = Some(fetch(span)?);
                        return Ok(None);
                    }
                    Err(
                        error @ (CacheError::Host(_)
                        | CacheError::NothingToJoin
                        | CacheError::NotKeyedByTime
                        | CacheError::Join(_)),
                    ) => return Err(cache_error(&error)),
                };
                let parts = ranges
                    .into_iter()
                    .map(|cached| Ok((cached.range, encoding::decode_bars(&cached.bytes)?)))
                    .collect::<Result<_, String>>()
                    .map_err(node_error)?;
                join_ranges(parts)
                    .map(Some)
                    .map_err(|error| cache_error(&error))
            }
        }
    }

    /// The revise that adds `older`'s bars before the first bar sent, if any are before it.
    fn revise_before_first(&mut self, older: &Dataset) -> Result<Option<Change>, NodeError> {
        let Some(first) = self.first else {
            return Ok(None);
        };
        let before = older
            .rows_before(first)
            .ok_or_else(|| node_error("the older bars aren't keyed by time".into()))?;
        let (times, _closes) = encoding::columns(&before).map_err(node_error)?;
        let Some(&earliest) = times.first() else {
            return Ok(None);
        };
        self.first = Some(earliest);
        Ok(Some(Change::Revise {
            rows: 0..0,
            with: before,
        }))
    }

    /// Starts loading the bars the host asked for, from the store if its ranges cover them
    /// and from the feed otherwise, once the cache is ready and nothing else loads.
    fn start_loading(&mut self) -> Result<(), NodeError> {
        if !self.cache.is_ready() || self.loading.is_some() {
            return Ok(());
        }
        let (Some(from), Some(to)) = (self.wanted, self.first) else {
            return Ok(());
        };
        self.wanted = None;
        if from >= to {
            return Ok(());
        }
        self.loading = Some(match self.cache.read(from..to).map_err(host_error)? {
            Some(read) => Loading::Cache(from..to, read),
            None => fetch(from..to)?,
        });
        Ok(())
    }
}

/// Asks the feed for the bars of `range`.
fn fetch(range: Range<Timestamp>) -> Result<Loading, NodeError> {
    let url = format!(
        "https://history.example.com/bars?from={}&to={}",
        range.start.0, range.end.0
    );
    let token = net::get(&url).map_err(host_error)?;
    Ok(Loading::Fetch(range, token))
}

/// The bars in a response from the feed.
fn read_response(response: HttpResponse) -> Result<Dataset, NodeError> {
    if response.status != 200 {
        return Err(node_error(format!(
            "the feed answered with status {}",
            response.status
        )));
    }
    let text = String::from_utf8(response.body)
        .map_err(|_not_utf8| node_error("the feed's bars aren't UTF-8".into()))?;
    let (times, closes) = text
        .lines()
        .map(read_bar)
        .collect::<Result<(Vec<_>, Vec<_>), _>>()?;
    encoding::bars(times, closes).map_err(node_error)
}

/// The time and close on one line of the feed's body.
fn read_bar(line: &str) -> Result<(Timestamp, f64), NodeError> {
    let wrong = || node_error(format!("a bar is `<time> <close>`, not {line:?}"));
    let (time, close) = line.split_once(' ').ok_or_else(wrong)?;
    let time = time.parse().map_err(|_not_a_number| wrong())?;
    let close = close.parse().map_err(|_not_a_number| wrong())?;
    Ok((Timestamp(time), close))
}

fn host_error(error: HostError) -> NodeError {
    node_error(error.message)
}

fn cache_error(error: &CacheError) -> NodeError {
    node_error(error.to_string())
}

fn node_error(message: String) -> NodeError {
    NodeError { message }
}

/// Opens the cache of older bars.
fn history(_settings: &Settings) -> Result<History, String> {
    let cache = RangeCache::open(CACHE_PREFIX).map_err(|error| error.message)?;
    Ok(History {
        cache,
        first: None,
        wanted: None,
        loading: None,
    })
}

achart_sdk::compute_plugin!(
    history,
    id = "test.history",
    permissions = [
        achart_sdk::Permission::Storage,
        achart_sdk::Permission::Net(&["history.example.com"]),
    ]
);

#[cfg(test)]
mod tests;
