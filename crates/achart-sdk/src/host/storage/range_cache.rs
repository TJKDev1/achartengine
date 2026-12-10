//! The list of ranges a source cached in its store (ADR 0054, ADR 0057).
//!
//! The cache keeps two kinds of key under its prefix. `<prefix>/rows/<generation>` holds one
//! range's `from` and `to`, then the plugin's bytes for it, and `<prefix>/ranges` lists the
//! stored ranges, each with the generation its key is named after. The list is the format the
//! SDK keeps reading across its releases: a version byte, [`LIST_VERSION`], then 24 bytes per
//! range: `from` and `to` in nanoseconds as little-endian `i64`s, then the generation as a
//! little-endian `u64`.
//!
//! A range joins the list only once the write of its bytes has finished, and its key is deleted
//! only once a list without it is stored, so the stored list never names a key the cache
//! deleted. A key under `rows/` that the list doesn't name is left from a run that stopped
//! between two writes, and the cache deletes it when it opens.

use core::fmt;
use core::ops::Range;

use achart_core::{Dataset, EditError, Timestamp};

use super::super::{HostError, Token};
use super::{delete, get, keys, set};

/// The version byte the list starts with. A list with another version is ignored, and its
/// ranges are fetched again.
const LIST_VERSION: u8 = 1;

/// The bytes each range takes in the list: `from`, `to` and its generation.
const ENTRY_BYTES: usize = 24;

/// The most ranges the list holds. When a range joins a full list, the range stored longest
/// ago leaves it. 2048 ranges take 49 153 bytes, which leaves room in the 64 KiB a host call
/// may take for the key and the call's framing. A stored list holding more is damaged.
pub(crate) const MAX_RANGES: usize = 2048;

/// The older rows a source loaded, as the plugin's bytes for each range of times it fetched.
///
/// The plugin encodes its rows however it likes; the cache keeps the list of ranges, finds the
/// ones that cover a span, and adds a range to the list only once its bytes are stored.
///
/// Every node running the plugin shares its store. Caches of the same rows, such as two nodes
/// of a source with the same settings, may share a prefix: each one's list replaces the
/// other's, and a range one finds deleted or holding another range's bytes reads as
/// [`CacheError::Lost`], so the source forgets it and fetches it again. Caches of different
/// rows need different prefixes.
///
/// A source opens the cache when it's built, calls [`poll`](Self::poll) at the start of each
/// update, and once the cache [`is_ready`](Self::is_ready), reads a span it covers with
/// [`read`](Self::read) and stores each range it fetches with [`store`](Self::store).
///
/// ```
/// use core::ops::Range;
///
/// use achart_sdk::core::Timestamp;
/// use achart_sdk::host::storage::{CachedRead, RangeCache};
///
/// struct Source {
///     cache: Option<RangeCache>,
///     reading: Option<CachedRead>,
/// }
///
/// impl Source {
///     fn new() -> Self {
///         // Without the permission, or natively, the source runs without its cache.
///         let cache = RangeCache::open("bars").ok();
///         Self { cache, reading: None }
///     }
///
///     /// Called at the start of each update.
///     fn check_cache(&mut self) {
///         if let Some(cache) = &mut self.cache {
///             // A cache that couldn't read its list holds nothing, so the source fetches.
///             let _failed = cache.poll();
///         }
///     }
///
///     /// Starts reading `span` from the cache, and returns whether its ranges cover it.
///     fn read_cached(&mut self, span: Range<Timestamp>) -> bool {
///         let Some(cache) = &self.cache else { return false };
///         self.reading = cache.read(span).ok().flatten();
///         self.reading.is_some()
///     }
///
///     /// Keeps the bytes the source encoded a fetched `span` as.
///     fn keep(&mut self, span: Range<Timestamp>, encoded: &[u8]) {
///         if let Some(cache) = &mut self.cache {
///             cache.store(span, encoded);
///         }
///     }
/// }
/// # let mut source = Source::new();
/// # source.check_cache();
/// # assert!(!source.read_cached(Timestamp(0)..Timestamp(10)));
/// # source.keep(Timestamp(0)..Timestamp(10), b"rows");
/// ```
#[derive(Debug)]
pub struct RangeCache {
    prefix: String,
    /// The reads made when the cache opened, until both have arrived.
    opening: Option<Opening>,
    /// The ranges whose bytes are stored, in the order they joined, once the cache has opened.
    /// `None` while it opens, and for good if it couldn't.
    ranges: Option<Vec<Entry>>,
    /// The generation the next range stored gets, one past every generation listed.
    next_generation: u64,
    /// The writes of ranges' bytes, until they finish.
    storing: Vec<(Entry, Token<()>)>,
    /// The generations of the ranges dropped from the list whose keys are still stored. A key
    /// is deleted once a list that doesn't name it is stored, so a list the host keeps after a
    /// failed write never names a deleted key.
    dropped: Vec<u64>,
    /// The writes of the list under way, each with the generations in `dropped` when it began.
    listing: Vec<(Token<()>, Vec<u64>)>,
}

/// The reads of a cached span's bytes, from [`RangeCache::read`].
#[derive(Debug)]
pub struct CachedRead {
    reads: Vec<StoredRead>,
}

/// One stored range and the plugin's bytes for its rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CachedRange {
    /// The times the fetch covered, from the start up to but not including the end.
    pub range: Range<Timestamp>,
    /// What the plugin stored for the range.
    pub bytes: Vec<u8>,
}

/// Why the cache couldn't give back what it holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CacheError {
    /// The host failed a read the cache needs.
    Host(HostError),
    /// The store lacks the bytes of a range the list names, or holds another range's under its
    /// key, so something changed it behind the cache's back, such as a cache sharing its
    /// prefix. [`RangeCache::forget`] drops the range, so it's fetched again.
    Lost(Range<Timestamp>),
    /// [`join_ranges`] was given no ranges.
    NothingToJoin,
    /// The rows of a range aren't keyed by time.
    NotKeyedByTime,
    /// Rows of two ranges didn't join, because their columns differ.
    Join(EditError),
}

/// One range in the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Entry {
    from: Timestamp,
    to: Timestamp,
    generation: u64,
}

#[derive(Debug)]
struct Opening {
    list: ListRead,
    keys: KeysRead,
}

#[derive(Debug)]
enum ListRead {
    Reading(Token<Option<Vec<u8>>>),
    /// The ranges listed, none if the key held nothing, or `None` if the list has another
    /// version or is damaged.
    Read(Option<Vec<Entry>>),
}

#[derive(Debug)]
enum KeysRead {
    Reading(Token<Vec<String>>),
    /// The store's keys, or `None` if the host couldn't list them.
    Read(Option<Vec<String>>),
}

#[derive(Debug)]
struct StoredRead {
    range: Range<Timestamp>,
    token: Token<Option<Vec<u8>>>,
    bytes: Option<Vec<u8>>,
}

impl RangeCache {
    /// Starts reading the list under `<prefix>/ranges` and the store's keys.
    ///
    /// # Errors
    ///
    /// Why the host refused to read the list, such as [`ErrorKind::Denied`] when the plugin
    /// lacks the `storage` permission.
    ///
    /// [`ErrorKind::Denied`]: super::super::ErrorKind::Denied
    pub fn open(prefix: &str) -> Result<Self, HostError> {
        let list = ListRead::Reading(get(&list_key(prefix))?);
        // Without the keys the cache can't find the rows a crash left unlisted, but it works.
        let keys = keys().map_or(KeysRead::Read(None), KeysRead::Reading);
        Ok(Self {
            prefix: prefix.into(),
            opening: Some(Opening { list, keys }),
            ranges: None,
            next_generation: 0,
            storing: Vec::new(),
            dropped: Vec::new(),
            listing: Vec::new(),
        })
    }

    /// Takes the host's answers: it finishes opening once the list arrives, joins the ranges
    /// whose bytes were stored and stores the list, and deletes a dropped range's key once a
    /// stored list no longer names it. Call it at the start of each update.
    ///
    /// A list the cache can't read, such as one from another version of the SDK, is ignored:
    /// the cache starts empty, deletes the rows that list named, and its ranges are fetched
    /// again. If the store's keys can't be read either, the cache closes, since it couldn't
    /// tell which keys are free. If the list isn't stored, the next start reads the
    /// one before and fetches the new ranges again, so nothing waits for that write.
    ///
    /// # Errors
    ///
    /// The host failed to read the list. The cache then closes: it reads and stores nothing, so
    /// the source fetches every span and nothing is written over the list it couldn't read.
    pub fn poll(&mut self) -> Result<(), CacheError> {
        let opened = self.finish_opening();
        self.delete_unlisted_keys();
        self.join_stored();
        opened
    }

    /// Whether the cache has opened, or closed because it couldn't. Until then a source waits
    /// to load, since [`read`](Self::read) finds nothing and [`store`](Self::store) stores
    /// nothing; a closed cache stays that way.
    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.opening.is_none()
    }

    /// Starts reading the stored ranges that cover `span` with no hole, or gives `None` if they
    /// don't, the span is empty, or the cache hasn't opened.
    ///
    /// # Errors
    ///
    /// Why the host refused a read.
    pub fn read(&self, span: Range<Timestamp>) -> Result<Option<CachedRead>, HostError> {
        let Some(ranges) = &self.ranges else {
            return Ok(None);
        };
        if span.is_empty() || !covers(ranges, &span) {
            return Ok(None);
        }
        let reads = overlapping(ranges, &span)
            .map(|entry| {
                Ok(StoredRead {
                    range: entry.from..entry.to,
                    token: get(&rows_key(&self.prefix, entry.generation))?,
                    bytes: None,
                })
            })
            .collect::<Result<_, HostError>>()?;
        Ok(Some(CachedRead { reads }))
    }

    /// Stores the plugin's `bytes` for `range`. The range joins the list in the first
    /// [`poll`](Self::poll) after the write finishes, and replaces the listed ranges inside it.
    ///
    /// A write the host refuses or fails leaves the range out, so it's fetched again next time;
    /// so does an empty range, or a cache that hasn't opened. The cache stores 16 bytes of its
    /// own before `bytes`, and the host refuses a call past 64 KiB.
    pub fn store(&mut self, range: Range<Timestamp>, bytes: &[u8]) {
        let Some(entry) = self.next_entry(range) else {
            return;
        };
        let key = rows_key(&self.prefix, entry.generation);
        if let Ok(token) = set(&key, &encode_rows(&entry, bytes)) {
            self.next_generation = self.next_generation.saturating_add(1);
            self.storing.push((entry, token));
        }
    }

    /// Drops every range that holds some time in `span`, listed or still being stored, and
    /// deletes its bytes, so a source can stay under the quota the app sets.
    pub fn forget(&mut self, span: Range<Timestamp>) {
        if let Some(ranges) = &mut self.ranges {
            let listed: Vec<u64> = ranges
                .extract_if(.., |entry| entry.overlaps(&span))
                .map(|entry| entry.generation)
                .collect();
            if !listed.is_empty() {
                self.dropped.extend(listed);
                self.write_list();
            }
        }
        let storing: Vec<u64> = self
            .storing
            .extract_if(.., |(entry, _token)| entry.overlaps(&span))
            .map(|(entry, _token)| entry.generation)
            .collect();
        // No list names a range still being written, and the host runs the calls in order, so
        // its key is deleted after the write.
        self.delete_rows(storing);
    }

    /// The entry a range stored now gets, or `None` if the range is empty, the cache hasn't
    /// opened, or it has used every generation.
    fn next_entry(&self, range: Range<Timestamp>) -> Option<Entry> {
        if self.ranges.is_none() || range.is_empty() || self.next_generation == u64::MAX {
            return None;
        }
        Some(Entry {
            from: range.start,
            to: range.end,
            generation: self.next_generation,
        })
    }

    fn finish_opening(&mut self) -> Result<(), CacheError> {
        let Some(opening) = &mut self.opening else {
            return Ok(());
        };
        if let ListRead::Reading(token) = &mut opening.list
            && let Some(result) = token.take()
        {
            match result {
                Ok(bytes) => {
                    let listed =
                        bytes.map_or_else(|| Some(Vec::new()), |bytes| decode_list(&bytes));
                    opening.list = ListRead::Read(listed);
                }
                Err(error) => {
                    self.opening = None;
                    return Err(CacheError::Host(error));
                }
            }
        }
        if let KeysRead::Reading(token) = &mut opening.keys
            && let Some(result) = token.take()
        {
            opening.keys = KeysRead::Read(result.ok());
        }
        let (ListRead::Read(listed), KeysRead::Read(stored)) = (&opening.list, &opening.keys)
        else {
            return Ok(());
        };
        let ready = opened(&self.prefix, listed.clone(), stored.as_deref());
        self.opening = None;
        if let Some((ranges, unlisted)) = ready {
            self.next_generation = next_generation(&ranges);
            self.ranges = Some(ranges);
            // The host runs the calls in order, so these are deleted before any range the
            // cache stores from now on is written, even one that reuses a name.
            self.delete_rows(unlisted);
        }
        Ok(())
    }

    /// Deletes the keys of the dropped ranges that a list the host stored doesn't name.
    fn delete_unlisted_keys(&mut self) {
        let mut unnamed = Vec::new();
        self.listing
            .retain_mut(|(token, unlisted)| match token.take() {
                None => true,
                Some(Ok(())) => {
                    unnamed.append(unlisted);
                    false
                }
                Some(Err(_failed)) => false,
            });
        let deletable = self
            .dropped
            .extract_if(.., |generation| unnamed.contains(generation))
            .collect();
        self.delete_rows(deletable);
    }

    /// Adds each range whose bytes were stored to the list, in place of the listed ranges
    /// inside it, and stores the list. A failed write leaves the range out.
    fn join_stored(&mut self) {
        let Some(ranges) = &mut self.ranges else {
            return;
        };
        let mut joined = false;
        let dropped = &mut self.dropped;
        self.storing
            .retain_mut(|(entry, token)| match token.take() {
                None => true,
                Some(Ok(())) => {
                    let inside = ranges.extract_if(.., |listed| entry.contains(listed));
                    dropped.extend(inside.map(|listed| listed.generation));
                    ranges.push(*entry);
                    joined = true;
                    false
                }
                Some(Err(_failed)) => false,
            });
        if !joined {
            return;
        }
        self.dropped.extend(drop_oldest(ranges, MAX_RANGES));
        self.write_list();
    }

    /// Stores the list. A write the host refuses or fails is made again with the next change,
    /// and the keys of the ranges dropped before it wait for that one.
    fn write_list(&mut self) {
        let Some(ranges) = &self.ranges else {
            return;
        };
        if let Ok(token) = set(&list_key(&self.prefix), &encode_list(ranges)) {
            self.listing.push((token, self.dropped.clone()));
        }
    }

    /// Deletes the bytes stored under these generations. A delete that fails leaves bytes the
    /// list doesn't name, which the next open deletes.
    fn delete_rows(&self, generations: Vec<u64>) {
        for generation in generations {
            let _unchecked = delete(&rows_key(&self.prefix, generation));
        }
    }
}

impl CachedRead {
    /// Each range's bytes, in the order the ranges joined the list, once every read has
    /// arrived, or `None` until then. After it has given them once, it gives an empty list.
    ///
    /// # Errors
    ///
    /// A read failed, or the store lacks a range the list names or holds another range's
    /// bytes under its key ([`CacheError::Lost`]).
    pub fn take(&mut self) -> Result<Option<Vec<CachedRange>>, CacheError> {
        for read in self.reads.iter_mut().filter(|read| read.bytes.is_none()) {
            let Some(result) = read.token.take() else {
                continue;
            };
            let bytes = result.map_err(CacheError::Host)?;
            let bytes = bytes.and_then(|stored| decode_rows(&read.range, &stored));
            read.bytes = Some(bytes.ok_or_else(|| CacheError::Lost(read.range.clone()))?);
        }
        if self.reads.iter().any(|read| read.bytes.is_none()) {
            return Ok(None);
        }
        Ok(Some(
            self.reads
                .drain(..)
                .filter_map(|read| {
                    Some(CachedRange {
                        range: read.range,
                        bytes: read.bytes?,
                    })
                })
                .collect(),
        ))
    }
}

/// Joins the rows of ranges that leave no hole into one dataset, each row once.
///
/// The ranges can overlap, since a source fetches whatever its cache lacks up to its first row.
/// Taken by their ends, latest first, each range meets the ones before it, so only its rows
/// before the earliest start so far are new ([`Dataset::rows_before`]).
///
/// # Errors
///
/// No ranges were given, a range's rows aren't keyed by time, or two ranges' columns differ.
pub fn join_ranges(mut parts: Vec<(Range<Timestamp>, Dataset)>) -> Result<Dataset, CacheError> {
    parts.sort_by_key(|(range, _rows)| core::cmp::Reverse(range.end));
    let mut parts = parts.into_iter();
    let (latest, mut joined) = parts.next().ok_or(CacheError::NothingToJoin)?;
    let mut start = latest.start;
    for (range, rows) in parts {
        let mut older = rows.rows_before(start).ok_or(CacheError::NotKeyedByTime)?;
        older.append(&joined).map_err(CacheError::Join)?;
        joined = older;
        start = start.min(range.start);
    }
    Ok(joined)
}

impl fmt::Display for CacheError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Host(error) => write!(f, "the cache couldn't read the store: {}", error.message),
            Self::Lost(range) => write!(
                f,
                "the store lost the cached rows from {} up to {}",
                range.start.0, range.end.0
            ),
            Self::NothingToJoin => f.write_str("no cached ranges to join"),
            Self::NotKeyedByTime => f.write_str("the cached rows aren't keyed by time"),
            Self::Join(error) => write!(f, "the cached ranges didn't join: {error}"),
        }
    }
}

impl core::error::Error for CacheError {}

impl Entry {
    fn overlaps(&self, span: &Range<Timestamp>) -> bool {
        self.from < span.end && self.to > span.start
    }

    /// Whether every time `other` holds is in this range.
    fn contains(&self, other: &Self) -> bool {
        self.from <= other.from && other.to <= self.to
    }
}

fn list_key(prefix: &str) -> String {
    format!("{prefix}/ranges")
}

fn rows_key(prefix: &str, generation: u64) -> String {
    format!("{prefix}/rows/{generation}")
}

/// Whether `ranges` together hold every time in `span`, with no hole.
fn covers(ranges: &[Entry], span: &Range<Timestamp>) -> bool {
    let mut sorted = ranges.to_vec();
    sorted.sort_by_key(|entry| entry.from);
    let mut reached = span.start;
    for entry in sorted {
        if entry.from <= reached {
            reached = reached.max(entry.to);
        }
    }
    reached >= span.end
}

/// The ranges that hold some time in `span`.
fn overlapping<'a>(
    ranges: &'a [Entry],
    span: &'a Range<Timestamp>,
) -> impl Iterator<Item = &'a Entry> {
    ranges.iter().filter(|entry| entry.overlaps(span))
}

/// The ranges a cache opens with and the generations of the unlisted rows it deletes first,
/// from the ranges `listed` (`None` if the list couldn't be read) and the `stored` keys
/// (`None` if the host couldn't list them). `None` if the cache can't open.
fn opened(
    prefix: &str,
    listed: Option<Vec<Entry>>,
    stored: Option<&[String]>,
) -> Option<(Vec<Entry>, Vec<u64>)> {
    match (listed, stored) {
        (Some(ranges), Some(stored)) => {
            let unlisted = unlisted_rows(prefix, stored, &ranges);
            Some((ranges, unlisted))
        }
        (Some(ranges), None) => Some((ranges, Vec::new())),
        (None, Some(stored)) => Some((Vec::new(), unlisted_rows(prefix, stored, &[]))),
        // A list the cache can't read names keys it can't see, and without the store's keys it
        // can't delete them first, so a range it stored could take one of their names and be
        // read back by an SDK that reads that list.
        (None, None) => None,
    }
}

/// One past the highest generation in `ranges`, or 0 for none.
fn next_generation(ranges: &[Entry]) -> u64 {
    ranges
        .iter()
        .map(|entry| entry.generation.saturating_add(1))
        .max()
        .unwrap_or(0)
}

/// The generations of the keys in `stored` under `<prefix>/rows/` that `ranges` doesn't name.
/// A key whose name doesn't end in a generation, as the cache writes it, isn't the cache's.
fn unlisted_rows(prefix: &str, stored: &[String], ranges: &[Entry]) -> Vec<u64> {
    let rows = format!("{prefix}/rows/");
    stored
        .iter()
        .filter_map(|key| key.strip_prefix(&rows))
        .filter_map(|generation| {
            let parsed: u64 = generation.parse().ok()?;
            (parsed.to_string() == generation).then_some(parsed)
        })
        .filter(|generation| ranges.iter().all(|entry| entry.generation != *generation))
        .collect()
}

/// Drops the ranges stored longest ago, those with the lowest generations, until at most `max`
/// are left, and returns their generations.
fn drop_oldest(ranges: &mut Vec<Entry>, max: usize) -> Vec<u64> {
    let excess = ranges.len().saturating_sub(max);
    if excess == 0 {
        return Vec::new();
    }
    let mut generations: Vec<u64> = ranges.iter().map(|entry| entry.generation).collect();
    generations.sort_unstable();
    generations.truncate(excess);
    ranges.retain(|entry| !generations.contains(&entry.generation));
    generations
}

/// What a range's key holds: its `from` and `to` as in the list, so a read can tell another
/// range's bytes from its own, then the plugin's `bytes`.
fn encode_rows(entry: &Entry, bytes: &[u8]) -> Vec<u8> {
    let mut stored = rows_header(&(entry.from..entry.to));
    stored.extend_from_slice(bytes);
    stored
}

/// The plugin's bytes in what `range`'s key holds, or `None` if they're another range's.
fn decode_rows(range: &Range<Timestamp>, stored: &[u8]) -> Option<Vec<u8>> {
    stored
        .strip_prefix(rows_header(range).as_slice())
        .map(<[u8]>::to_vec)
}

fn rows_header(range: &Range<Timestamp>) -> Vec<u8> {
    [range.start.0.to_le_bytes(), range.end.0.to_le_bytes()].concat()
}

/// The bytes the list is stored as.
fn encode_list(ranges: &[Entry]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(1 + ENTRY_BYTES * ranges.len());
    bytes.push(LIST_VERSION);
    for entry in ranges {
        bytes.extend(entry.from.0.to_le_bytes());
        bytes.extend(entry.to.0.to_le_bytes());
        bytes.extend(entry.generation.to_le_bytes());
    }
    bytes
}

/// The list stored as `bytes`, or `None` if it has another version or is damaged: cut short,
/// longer than [`MAX_RANGES`], a range that ends before it starts, a generation listed twice,
/// or the last generation, which the cache never gives.
fn decode_list(bytes: &[u8]) -> Option<Vec<Entry>> {
    let (&LIST_VERSION, entries) = bytes.split_first()? else {
        return None;
    };
    let (words, odd_bytes) = entries.as_chunks::<8>();
    let (triples, odd_words) = words.as_chunks::<3>();
    if !odd_bytes.is_empty() || !odd_words.is_empty() || triples.len() > MAX_RANGES {
        return None;
    }
    let mut ranges = Vec::with_capacity(triples.len());
    for [from, to, generation] in triples {
        let entry = Entry {
            from: Timestamp(i64::from_le_bytes(*from)),
            to: Timestamp(i64::from_le_bytes(*to)),
            generation: u64::from_le_bytes(*generation),
        };
        let repeated = ranges
            .iter()
            .any(|listed: &Entry| listed.generation == entry.generation);
        if entry.from >= entry.to || entry.generation == u64::MAX || repeated {
            return None;
        }
        ranges.push(entry);
    }
    Some(ranges)
}

#[cfg(test)]
mod tests;
