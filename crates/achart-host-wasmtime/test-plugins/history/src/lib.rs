//! A source plugin for `achart-host-wasmtime`'s tests, which loads older bars over HTTP and
//! keeps them in its private store (ADR 0036, ADR 0054).
//!
//! Each time it starts over it sends one live bar, at the update's time with a close of 100.
//! When the host asks for older rows ([`Context::load_older`]), it loads the bars from that time
//! up to its first bar: from its store if the ranges it stored cover that span with no hole, and
//! otherwise with a `GET` to `https://history.example.com/bars?from=<ns>&to=<ns>`, whose body
//! has one bar per line, its time in nanoseconds and its close, separated by a space. A fetched range
//! goes into the store, so the same request after a restart reads the store and fetches
//! nothing. The bars reach the output as a revise of rows `0..0`, without any at or after the
//! first bar it sent ([`Dataset::rows_before`]).
//!
//! It has no settings and no inputs, so it updates only when it's woken.

mod cache;

use achart_sdk::Settings;
use achart_sdk::core::{
    Change, ColumnSpec, ColumnType, Context, Dataset, Input, Node, NodeError, Schema, Timestamp,
};
use achart_sdk::host::{HostError, HttpResponse, Token, net, storage};

use cache::Loaded;

/// The close of each live bar.
const LIVE_CLOSE: f64 = 100.0;

/// A source with one live bar per start, and older bars from its store or the feed.
#[derive(Debug)]
struct History {
    /// The read of the list of stored ranges, until it arrives.
    reading_ranges: Option<Token<Option<Vec<u8>>>>,
    /// The ranges whose bars are in the store, once the list has arrived.
    ranges: Option<Vec<Loaded>>,
    /// The time of the first bar sent since the node last started over.
    first: Option<Timestamp>,
    /// The earliest time the host asked for that no load has started on yet.
    wanted: Option<Timestamp>,
    /// The load under way, if any.
    loading: Option<Loading>,
    /// The writes of fetched ranges' bars, until they finish. A range joins the list only
    /// then, so the list never names bars the store lacks.
    saving: Vec<(Loaded, Token<()>)>,
}

/// Where the older bars of a range are coming from.
#[derive(Debug)]
enum Loading {
    /// The feed, for the whole range.
    Fetch(Loaded, Token<HttpResponse>),
    /// The store, which holds the range across these stored ranges.
    Cache(Loaded, Vec<CachedRead>),
}

/// The read of one stored range's bars.
#[derive(Debug)]
struct CachedRead {
    range: Loaded,
    token: Token<Option<Vec<u8>>>,
    /// The bars, once they have arrived.
    bars: Option<Dataset>,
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
        self.check_ranges()?;
        self.check_saved();
        if let Some(from) = context.load_older() {
            self.wanted = Some(self.wanted.map_or(from, |wanted| wanted.min(from)));
        }
        let mut changes = Vec::new();
        if context.starting_over() {
            let live = cache::bars(vec![context.now()], vec![LIVE_CLOSE]).map_err(node_error)?;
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
    /// Takes the list of stored ranges, if it has arrived.
    fn check_ranges(&mut self) -> Result<(), NodeError> {
        let Some(result) = self.reading_ranges.as_mut().and_then(Token::take) else {
            return Ok(());
        };
        self.reading_ranges = None;
        let stored = result.map_err(host_error)?;
        let ranges = match stored {
            Some(bytes) => cache::decode_ranges(&bytes).map_err(node_error)?,
            None => Vec::new(),
        };
        self.ranges = Some(ranges);
        Ok(())
    }

    /// Adds each range being saved to the list once its bars are stored, and stores the list.
    /// A failed write leaves the range out, so it is fetched again next time.
    fn check_saved(&mut self) {
        let Some(ranges) = &mut self.ranges else {
            return;
        };
        let before = ranges.len();
        self.saving.retain_mut(|(range, token)| match token.take() {
            None => true,
            Some(Ok(())) => {
                ranges.push(*range);
                false
            }
            Some(Err(_failed)) => false,
        });
        if ranges.len() > before {
            // If the list isn't stored, the next start reads the one before and fetches these
            // ranges again, so nothing waits for the result.
            let _unchecked = storage::set(cache::RANGES_KEY, &cache::encode_ranges(ranges));
        }
    }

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
                // A write the host refuses at once, such as one past its limit on a call, leaves
                // the range out of the store, as a write that fails later does.
                let bytes = cache::encode_bars(&bars).map_err(node_error)?;
                if let Ok(token) = storage::set(&cache::rows_key(range), &bytes) {
                    self.saving.push((range, token));
                }
                Ok(Some(bars))
            }
            Some(Loading::Cache(range, reads)) => self.check_cached(range, reads),
        }
    }

    /// The bars of `range` joined from the store, once every read has arrived.
    fn check_cached(
        &mut self,
        range: Loaded,
        mut reads: Vec<CachedRead>,
    ) -> Result<Option<Dataset>, NodeError> {
        for read in reads.iter_mut().filter(|read| read.bars.is_none()) {
            let Some(result) = read.token.take() else {
                continue;
            };
            // The list names only ranges whose bars were stored, so only a store changed
            // behind the plugin's back lacks them.
            let bytes = result.map_err(host_error)?.ok_or_else(|| {
                node_error(format!("the store lost {}", cache::rows_key(read.range)))
            })?;
            read.bars = Some(cache::decode_bars(&bytes).map_err(node_error)?);
        }
        if reads.iter().any(|read| read.bars.is_none()) {
            self.loading = Some(Loading::Cache(range, reads));
            return Ok(None);
        }
        let parts = reads
            .into_iter()
            .filter_map(|read| Some((read.range, read.bars?)))
            .collect();
        cache::join(parts).map(Some).map_err(node_error)
    }

    /// The revise that adds `older`'s bars before the first bar sent, if any are before it.
    fn revise_before_first(&mut self, older: &Dataset) -> Result<Option<Change>, NodeError> {
        let Some(first) = self.first else {
            return Ok(None);
        };
        let before = older
            .rows_before(first)
            .ok_or_else(|| node_error("the older bars aren't keyed by time".into()))?;
        let (times, _closes) = cache::columns(&before).map_err(node_error)?;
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
    /// and from the feed otherwise, once the list of ranges is known and nothing else loads.
    fn start_loading(&mut self) -> Result<(), NodeError> {
        let (Some(from), Some(to), Some(ranges), None) =
            (self.wanted, self.first, &self.ranges, &self.loading)
        else {
            return Ok(());
        };
        self.wanted = None;
        if from >= to {
            return Ok(());
        }
        let range = Loaded { from, to };
        if !cache::covers(ranges, from, to) {
            return self.fetch(range);
        }
        let reads = cache::overlapping(ranges, from, to)
            .into_iter()
            .map(|stored| {
                let token = storage::get(&cache::rows_key(stored)).map_err(host_error)?;
                Ok(CachedRead {
                    range: stored,
                    token,
                    bars: None,
                })
            })
            .collect::<Result<_, NodeError>>()?;
        self.loading = Some(Loading::Cache(range, reads));
        Ok(())
    }

    /// Asks the feed for the bars of `range`.
    fn fetch(&mut self, range: Loaded) -> Result<(), NodeError> {
        let url = format!(
            "https://history.example.com/bars?from={}&to={}",
            range.from.0, range.to.0
        );
        let token = net::get(&url).map_err(host_error)?;
        self.loading = Some(Loading::Fetch(range, token));
        Ok(())
    }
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
    cache::bars(times, closes).map_err(node_error)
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

fn node_error(message: String) -> NodeError {
    NodeError { message }
}

/// Starts reading the list of stored ranges.
fn history(_settings: &Settings) -> Result<History, String> {
    let reading_ranges = storage::get(cache::RANGES_KEY).map_err(|error| error.message)?;
    Ok(History {
        reading_ranges: Some(reading_ranges),
        ranges: None,
        first: None,
        wanted: None,
        loading: None,
        saving: Vec::new(),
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
