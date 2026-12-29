//! The bar half of [`crate::feed::OandaBus`]: OANDA serves candles only by REST, so a bars stream is a POLLED route of
//! the one market-data engine. One poll connection a series (the row's bars class holds one stream), each poll the
//! candles GET sized from the series' last close ([`tail_count`]), its answer one frame naming its stream
//! ([`bars_frame`]), the next poll after [`bar_poll_cadence`]. A failed GET ends the session in the venue's word (a 4xx
//! OANDA answered is `Stale`, `crate::feed::answered_says`) and the engine polls again after the session's backoff, the
//! market row's fixed 3 s.
//!
//! **The cursor.** A series' last close lives in the stream's decoder state ([`BarCursor`]: born with the stream,
//! kept across its reconnects, gone with it), and the poll reads it through a weak handle the venue keeps by the
//! stream's name ([`BarsKeys`]), so a stream held again later starts with no cursor. A close is emitted only past the
//! cursor, so no close is emitted twice by the stream.
//!
//! **The closes a failed poll missed are ONE fill** (decision 0344). The cursor is the lane's record of what it handed,
//! so the first poll that answers after a failed one ([`BarsKeys::poll_failed`], [`BarsKeys::poll_answered`]) holds,
//! past the cursor, every close the outage hid. [`bars_frame`] splits them at the newest. The newest is the close of
//! the period that ended last, the one a healthy poll hands a moment after its end: it stays the LIVE close. Every
//! older one was missed, and they go first, oldest first, as one `DataClientEvent::BarFill` (the sink's `fill_bars`:
//! the core folds each as a late bar, with no strategy decision at it, and no price moves). One close past the cursor,
//! or none, is no fill: a poll that failed inside one period missed nothing. Any number of failed polls in a row is one
//! fill, at the first answer, and the poll after it hands its close as a close again. ⚠ The lane reads no clock here:
//! the newest close is handed live however long ago its period ended (an outage that ends in a closed market).
//!
//! **The seed and the first poll overlap, so no close falls between them.** The 300-bar REST seed is each lane's warm-up
//! (`DataClientBusClientVenue::bars_seed`), read beside the stream's first poll:
//!
//! - A FIRST holder's seed (begun before the stream has a start) records its newest close under the stream's name
//!   ([`BarsKeys::seeded`]). The stream's first poll waits until every seed begun so far has answered, at most the seed's
//!   own request bound, starts from the OLDEST of their newest closes ([`BarsKeys::poll_from`]), asks a tail that reaches
//!   back to it, and its first frame emits every close past it: a bar that closed between a seed's read and the poll's
//!   is emitted once, and one the seed holds is not emitted again (a holder whose seed reaches further than the start
//!   hears that span twice, never a gap).
//! - A LATER holder's seed (begun once the stream has a start: its cursor, or the start its first poll chose) ends at
//!   that start as it was when the seed's read began ([`BarsKeys::seed_begins`]): every close past it reaches the holder
//!   from the stream, which delivers to it from its join, so its seed and the stream meet with no close twice. ⚠ The one
//!   span the venue cannot see: a poll answered between the join and the seed's first line (the warm-up thread's start)
//!   lands twice for that holder, a duplicate the core folds as a correction, never a gap.
//! - ⚠ A first poll whose seeds all failed, or none answered within the bound, starts from no close: its first frame
//!   emits none and only sets the cursor, so a bar that closed between such a seed's read and the poll's is missing from
//!   the lane (the only case left; the failed seed says so in the status line). A stream released before its first
//!   frame leaves its start behind, which a later life of the stream starts from: an older start, a span heard twice,
//!   never a gap.

pub(crate) mod seed;

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use serde_json::Value;
use vike_bridge_core::data_client::event::{BarKline, DataClientEvent};
use vike_bridge_core::transport::http_error::VenueApiHttpError;
use vike_marketdata::Bar;
use vike_utility::mutex::lock;

use crate::feed::decode::parse_forming_candle;
use crate::transport::OandaTransport;

/// REST warm-up seed depth for a bars lane (the binance family seeds 1000; OANDA candle fetches are per-request
/// priced, so a lighter seed keeps the poll lane cheap).
pub(crate) const SEED_BARS: u32 = 300;
/// Ceiling on one incremental candle re-fetch. `count=N` returns the NEWEST N candles, so an
/// outage longer than this many bars leaves a hole the poll lane cannot repair — the
/// `GapStart`/`Live` disclosure brackets it, and repairing further back is a backfill job, not a
/// live-feed job (the same honesty as any REST-seeded feed).
pub(super) const MAX_TAIL_COUNT: u32 = 500;
/// Poll-cadence clamp floor: bounds one bar subscription to ≤0.2 req/s against the venue's
/// documented 120 req/s per-token REST budget (shared with the exec side — negligible).
pub(super) const MIN_POLL: Duration = Duration::from_secs(5);
/// Poll-cadence clamp ceiling: even a daily/weekly series re-polls once a minute, so a close is
/// never disclosed more than a minute late.
pub(super) const MAX_POLL: Duration = Duration::from_secs(60);
/// Pacing fallback for the intervals `vike_marketdata::interval::interval_ms` cannot express (`1w`/`1M`):
/// pace them as a day. Over-fetch-safe by construction — assuming a SHORTER interval only ever
/// raises [`tail_count`], never lowers it.
pub(super) const FALLBACK_PACE_MS: i64 = vike_model::MS_PER_DAY;

/// Poll cadence for one bar subscription: `interval / 12`, clamped to
/// [[`MIN_POLL`], [`MAX_POLL`]] — a 1m series re-polls every 5 s (forming updates + a close
/// disclosed within seconds), a 1h+ series never faster than once a minute.
pub(super) fn bar_poll_cadence(interval_ms: i64) -> Duration {
    let ms = (interval_ms / 12).clamp(MIN_POLL.as_millis() as i64, MAX_POLL.as_millis() as i64);
    Duration::from_millis(ms as u64)
}

/// How many newest candles one incremental poll requests: enough to cover everything since the
/// last seen close (plus slack for the boundary candle and the forming tail), capped at
/// [`MAX_TAIL_COUNT`].
pub(super) fn tail_count(elapsed_ms: i64, interval_ms: i64) -> u32 {
    let needed = elapsed_ms.max(0) / interval_ms.max(1) + 2;
    needed.clamp(2, i64::from(MAX_TAIL_COUNT)) as u32
}

/// The pace of the interval `word`, in ms ([`FALLBACK_PACE_MS`] for one `interval_ms` cannot express).
pub(super) fn pace_ms(word: &str) -> i64 {
    vike_marketdata::interval::interval_ms(word).unwrap_or(FALLBACK_PACE_MS)
}

/// PURE fold of one candles response against the newest close already emitted: `(fresh closed
/// bars ts-ascending, the forming candle if any, the advanced watermark)`.
pub(super) fn fold_candles_response(
    v: &Value,
    last_closed_timestamp: i64,
) -> (Vec<Bar>, Option<Bar>, i64) {
    let fresh: Vec<Bar> = crate::history::candles::parse_candles(v)
        .into_iter()
        .filter(|b| b.timestamp > last_closed_timestamp)
        .collect();
    let new_last = fresh.last().map_or(last_closed_timestamp, |b| b.timestamp);
    (fresh, parse_forming_candle(v), new_last)
}

/// `GET /v3/instruments/{instrument}/candles?granularity={gran}&count={count}&price=M` on the account's REST host:
/// the newest `count` mid candles (`price=M`, the history lane's price component), the answer as OANDA gave it.
///
/// # Errors
/// The read failed, in the transport's words (its status kept: a 4xx is an answer).
pub(super) fn fetch_candles_body(
    rest: &OandaTransport,
    base: &str,
    instrument: &str,
    gran: &str,
    count: u32,
) -> Result<Value, VenueApiHttpError> {
    let query = format!("granularity={gran}&count={count}&price=M");
    rest.get(base, &format!("/v3/instruments/{instrument}/candles"), &query)
}

/// A bars stream's decoder state: its last close (`i64::MIN` while none), shared with the poll through a weak handle
/// (the module doc), and whether the venue has that handle yet.
pub(crate) struct BarCursor {
    pub(crate) last: Arc<AtomicI64>,
    pub(crate) shared: bool,
}

impl Default for BarCursor {
    fn default() -> Self {
        Self { last: Arc::new(AtomicI64::new(i64::MIN)), shared: false }
    }
}

impl BarCursor {
    /// The newest close emitted, `None` while none.
    pub(crate) fn last(&self) -> Option<i64> {
        last_close(&self.last)
    }
}

/// A cursor's newest close, `None` while none.
pub(crate) fn last_close(cursor: &AtomicI64) -> Option<i64> {
    Some(cursor.load(Ordering::Relaxed)).filter(|&ts| ts != i64::MIN)
}

/// One poll's answer, `body`, of the stream `cursor` follows: each NEW closed bar (past the cursor, or on the stream's
/// first frame past `from`, the start its poll chose) closed, then the forming one, into `out`. `missed`: a poll of
/// the stream failed since its last answered one, and every new close but the newest is then ONE fill ahead of it
/// (the module doc's missed closes). A first frame with no start emits no close (the module doc) and only sets the
/// cursor.
pub(super) fn bars_frame(
    cursor: &BarCursor,
    from: Option<i64>,
    missed: bool,
    body: &Value,
    out: &mut dyn FnMut(DataClientEvent, u64),
) {
    let last = cursor.last().or(from);
    let (mut closed, forming, newest) = fold_candles_response(body, last.unwrap_or(i64::MIN));
    if last.is_some() {
        if missed && closed.len() > 1 {
            let live = closed.split_off(closed.len() - 1);
            out(DataClientEvent::BarFill(std::mem::replace(&mut closed, live)), 0);
        }
        for bar in closed {
            out(DataClientEvent::Bar(BarKline { bar, closed: true }), 0);
        }
    }
    if newest != i64::MIN {
        cursor.last.store(newest, Ordering::Relaxed);
    }
    if let Some(bar) = forming {
        out(DataClientEvent::Bar(BarKline { bar, closed: false }), 0);
    }
}

/// One bars stream's seeds and start, by its wire name (the module doc).
#[derive(Default)]
struct BarsKey {
    /// The live stream's last close (its decoder state's): dead before its first frame and after the stream went.
    cursor: Weak<AtomicI64>,
    /// First holders' seeds read now.
    reading: usize,
    /// First holders' seeds answered: each one's newest close (`None`: it held none, or its read failed).
    seeded: Vec<Option<i64>>,
    /// The close the stream's first poll chose to start from, kept until its first frame.
    from: Option<i64>,
    /// A poll failed since the stream's last answered one: its next answer holds the closes that poll missed.
    failed: bool,
}

impl BarsKey {
    /// Where the stream stands now: its cursor's last close (`Some(None)`: it started from no close), else its first
    /// poll's start; `None` before either.
    fn start(&self) -> Option<Option<i64>> {
        match self.cursor.upgrade() {
            Some(cursor) => Some(last_close(&cursor)),
            None => self.from.map(Some),
        }
    }
}

/// How a seed of a bars stream reads (`BarsKeys::seed_begins`).
pub(crate) enum BarsSeed {
    /// A first holder's: its newest close is recorded for the stream's first poll.
    First,
    /// A later holder's: it ends at this close, past which the stream brings the holder every close.
    EndsAt(i64),
    /// The stream's first frame held no close: the seed is the holder's as read.
    AsRead,
}

/// The venue's bars streams' seeds and starts, by wire name, and the wait of a stream's first poll for its seeds.
#[derive(Default)]
pub(crate) struct BarsKeys {
    keys: Mutex<HashMap<String, BarsKey>>,
    answered: Condvar,
}

impl BarsKeys {
    /// A seed of `name` begins its read: how it reads (the module doc).
    pub(crate) fn seed_begins(&self, name: &str) -> BarsSeed {
        let mut keys = lock(&self.keys);
        let key = keys.entry(name.to_string()).or_default();
        match key.start() {
            Some(Some(start)) => BarsSeed::EndsAt(start),
            Some(None) => BarsSeed::AsRead,
            None => {
                key.reading += 1;
                BarsSeed::First
            }
        }
    }

    /// A first holder's seed of `name` answered, its newest close `newest` (`None`: none, or the read failed).
    pub(crate) fn seeded(&self, name: &str, newest: Option<i64>) {
        let mut keys = lock(&self.keys);
        let key = keys.entry(name.to_string()).or_default();
        key.reading = key.reading.saturating_sub(1);
        key.seeded.push(newest);
        drop(keys);
        self.answered.notify_all();
    }

    /// Where the poll of `name` starts: its cursor's last close; on its first poll the start it chose before (a poll
    /// again after a failed one), else, once a seed answered and every seed begun so far did, or `wait` ran out, the
    /// oldest newest close they answered, kept as the stream's start. `None`: no close to start from.
    pub(crate) fn poll_from(&self, name: &str, wait: Duration) -> Option<i64> {
        let deadline = Instant::now() + wait;
        let mut keys = lock(&self.keys);
        loop {
            let key = keys.entry(name.to_string()).or_default();
            if let Some(start) = key.start() {
                return start;
            }
            let now = Instant::now();
            if (key.reading == 0 && !key.seeded.is_empty()) || now >= deadline {
                key.from = key.seeded.iter().flatten().min().copied();
                return key.from;
            }
            keys = self
                .answered
                .wait_timeout(keys, deadline - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// A poll of `name` failed: the first poll of it that answers holds the closes it missed (the module doc).
    pub(crate) fn poll_failed(&self, name: &str) {
        lock(&self.keys).entry(name.to_string()).or_default().failed = true;
    }

    /// A poll of `name` answered: whether a poll of it failed since its last answered one, said once.
    pub(crate) fn poll_answered(&self, name: &str) -> bool {
        lock(&self.keys).get_mut(name).is_some_and(|key| std::mem::take(&mut key.failed))
    }

    /// The stream `name`'s first frame: its cursor is the stream's start from now on, and its seeds are spent.
    pub(crate) fn started(&self, name: &str, cursor: &Arc<AtomicI64>) {
        let mut keys = lock(&self.keys);
        let key = keys.entry(name.to_string()).or_default();
        key.cursor = Arc::downgrade(cursor);
        key.seeded.clear();
        key.from = None;
    }
}
