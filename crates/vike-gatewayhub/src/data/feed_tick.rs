//! The CEX TICK PUMP, hosted at the gatewayhub (wave 2, W10): every pump venue's pump on its one market-data engine
//! (`vike_bridge_core::data_client::bus::client::hold_ticks`, decision 0333), which the tradehub used to run in its own
//! process.
//!
//! A pump does not speak `DataClientSink`. It pushes `Ingest::Quote/Trade/Book/StreamStatus` onto a
//! [`vike_execution::TickSender`], blocking when the channel is full (`TickSender`'s own contract: a
//! lossless lane that back-pressures its feed). The gatewayhub hosts one against a channel it DRAINS,
//! and the drain ([`FeedTickTranslator`]) turns each message into the sink verb of the same name, so the
//! session's wire sink (`vike_market_stream::sink::DataClientSinkStream`) does the rest: a `seq` per verb, the
//! bounded queue, a `Gap` before a survivor, a lapse budget. Nothing here blocks on a consumer: a sink
//! call is lock-and-enqueue, so a stalled tradehub stalls its own session and never the pump.
//!
//! # What crosses, message by message
//!
//! | pump message | sink verb | notes |
//! |---|---|---|
//! | `Quote` | `quote` | the tick as the pump built it |
//! | `Trade` | `trade` | the print as the pump built it |
//! | `Book` | `book_update` | an ANCHOR (`Snapshot`) or a DELTA, see below |
//! | `StreamStatus` | `stream_status` on the `"ticks"` link word | `FeedStatus` mapped back to a `StreamStatus` |
//! | `StreamDelay` | `data_delay` | |
//! | anything else | dropped, debug-logged | a pump sends nothing else today |
//!
//! Every frame is stamped with the symbol the SUBSCRIPTION named, not the one the pump labelled the
//! tick with: the wire sink binds a key per symbol, and a pump that spelled it differently (a case, a
//! `.P`) would otherwise bind a second, unsolicited key the subscriber never asked for. That name and the
//! venue are typed ONCE, when the hub is joined (`FeedTickKey`), so a tick reads no text on its way to the sink.
//!
//! # The book: an anchor, then deltas
//!
//! The pump keeps ONE standing [`L2Book`] and sends the whole folded state behind an `Arc` on every
//! change. Across a hop that is up to a thousand levels a side, ten times a second. [`FeedTickBookEncoder`] sends
//! the top [`PUMP_BOOK_LEVELS`] levels a side once as a `Snapshot` anchor and then only the levels that
//! CHANGED as `Delta` updates (a removed level is `qty == 0`), so the subscriber rebuilds the book with
//! `L2Book::apply_snapshot` / `apply_delta`. A fresh anchor is sent at the start, after a link loss,
//! every [`ANCHOR_EVERY_UPDATES`] deltas or [`ANCHOR_EVERY`], whichever comes first, when the tick grid
//! changes and when a book's `seq` goes backwards; so a subscriber that lost a delta (a disclosed
//! `Gap`) waits at most one period for state it can trust again. The diff is by CONTENT, so it needs
//! nothing from the pump but the book.
//!
//! A delta is sent only when it is SMALLER than the anchor (fewer levels), so a delta is never bigger than
//! the biggest frame an anchor can be and always fits the datahub's frame ceiling when an anchor does: a
//! full reshuffle of a deep book is sent as the anchor it amounts to.
//!
//! **A lost frame is repaired at once, not after a period.** The session's sink counts the book frames it
//! lost (`DataClientSinkStream::book_losses`, handed in as a [`FeedTickBookLosses`]); the hub compares the figure after every
//! pump message, and when it moved the subscriber's book is no longer the one this feed last encoded, so
//! the feed is reset and the standing book goes out as an anchor immediately (a quiet book included). A
//! loss at the NEXT hop (the datahub's queue towards the tradehub) is not seen from here: the tradehub's
//! `DataClientStrategyLane` withholds deltas until the next anchor and says so (`crates/vike-datahub-client/CLAUDE.md`).
//!
//! # One pump, many sessions ([`FeedTickHub`])
//!
//! A pump bypasses the datahub's feed broker (it is not a `DataClient` verb), so two sessions naming the
//! same `(venue, symbol)` would each start a venue connection. The hub shares: the first
//! subscriber starts the pump and its drain thread, later ones join the fan-out (and are told the
//! current book and a standing disconnect at once), and the last one's departure stops it. At most [`MAX_PUMPS`]
//! pumps run at once.
//!
//! # The book's grid is the symbol's one grid (G4-b)
//!
//! No subscriber names a grid. A hub lending grids ([`FeedTickHub::lending`], the composition root's: the trade lane's
//! table of `vike_bridge_core::grid_cell::GridCell`s) starts a pump's book on its symbol's cell, the same cell a `live`
//! account's exec clients sign on, and its anchor timer follows the cell: when the venue moves the symbol's grid, the
//! pump's book moves onto it ([`FeedTickHandle::regrid`]) and every member's next book is an anchor on the new grid
//! (the encoder anchors on a grid change). A cell that cannot be lent refuses the subscribe in the facts' words, its
//! class kept: a book is never folded on a guessed grid. A hub that lends none (a build with no trade lane, a test)
//! holds the book on the grid its seed infers.
//!
//! ⚠ **A lease drop never blocks.** The session reader drops a [`FeedTickSubscription`] on an `Unsubscribe`, and a pump
//! thread can take seconds to join (a dial in flight), so the last holder hands the join to a short-lived
//! reaper thread.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use vike_bridge_core::grid_cell::{GridCell, GridHold};
use vike_data::{DataClientError, DataClientSink};
use vike_execution::{Ingest, TickSender, event_channel};
use vike_marketdata::{L2Book, L2BookLevel, L2BookUpdate, L2BookUpdateKind, Symbol};
use vike_model::{FeedStatus, InstrumentKey, StreamStatus, StreamWord, Venue, now_ms};
use vike_utility::mutex::lock;

use super::venues::MarketDataEngines;
use super::{FeedTickBookLosses, FeedTickSink, FeedTickSubscription};
use crate::registry::{RosterLane, roster};

/// How many pump messages may wait for the drain. The drain only enqueues, so this is slack for a
/// scheduling pause, not a buffer a consumer can fill.
pub const PUMP_CHANNEL_CAPACITY: usize = 4096;

/// The most pumps (distinct `(venue, symbol)`) the daemon runs at once: each is a venue
/// websocket and its threads (binance and aster: three engine streams, the book's, `bookTicker`'s and the trades',
/// each shared with every other holder and a connection each on today's numbers). A START value. A pump being STOPPED still counts until its reaper has
/// joined it ([`FeedTickHub::reaping`]).
///
/// **16 pumps against the datahub lane's 128 keys (`STRATEGY_LANE_MAX_KEYS_TOTAL`) is deliberate, not a mismatch to
/// reconcile:** only the four CEX venues have a pump, and a tradehub mounts ONE symbol per venue (the
/// engine accepts exactly its mounted symbol, the one its account's row states), so a strategy set needs about
/// four of them, and the sessions of one symbol share one. The lane's 128 counts every key of every lane
/// (bars, quotes, trades, book, ticks) of every venue. The 17th distinct `(venue, symbol)` is a
/// transient refusal the engine retries; there is no per-key quota here (a Read-scope key can still open
/// sessions and fill the slots: the loopback-only exposure is the review's finding 6, listed under the
/// doubts, not guarded).
pub const MAX_PUMPS: usize = 16;

/// The levels a side of an anchor or delta carries: the same figure as the datahub's
/// `STRATEGY_LANE_BOOK_LEVELS_CEILING`, so a frame is bounded the way the strategy lane's frames are
/// (`vike_datahub_client::proto`; this crate does not name that one).
pub const PUMP_BOOK_LEVELS: usize = 1000;

/// A fresh anchor after this many deltas. A START value.
pub const ANCHOR_EVERY_UPDATES: u32 = 64;

/// A fresh anchor after this long since the last one, when the book changed. A START value.
pub const ANCHOR_EVERY: Duration = Duration::from_secs(2);

/// How often a pump's anchor timer looks at its members ([`Shared::anchor_quiet`]): a due anchor goes out at most
/// this much after it is due, with no pump message needed. An eighth of the period, so a quiet book is within
/// 2.25 s of its last anchor at the latest.
pub const ANCHOR_TICK: Duration = Duration::from_millis(250);

/// How old the pump's standing book may be and still be re-sent by the anchor timer as a fresh anchor: ten
/// anchor periods. The timer exists to repair a quiet book whose subscriber lost a frame; it must not make a pump
/// that went SILENT (a half-open socket that never said `Disconnected`, or a pump that said `Stale`) look like a
/// healthy quiet book, because every anchor reaches the tradehub's strategy as a fresh `on_l2_book` and counts
/// as liveness for the opt-in silence dead-man. Past this age the timer sends nothing on the clock alone; a
/// subscriber whose session LOST a book frame is still anchored (that repair is the point of the timer, and a quiet
/// healthy book is exactly where it is needed), and a pump that says `Stale` is never anchored from.
pub const STANDING_BOOK_MAX_AGE: Duration = Duration::from_secs(20);

/// A running venue pump, as the hub sees it: a stop flag, the move of its book onto a new grid, and an owner whose drop
/// joins the thread.
pub struct FeedTickHandle {
    stop: Box<dyn Fn() + Send + Sync>,
    regrid: Box<dyn Fn(f64) + Send + Sync>,
    _guard: Box<dyn Send + Sync>,
}

impl FeedTickHandle {
    /// Wrap a bridge's pump hold (`vike_bridge_core::data_client::bus::client::DataClientBusTickLease`, a test's
    /// scripted one): `stop` lets its streams go without waiting, `regrid` moves its book onto a new tick, dropping
    /// `handle` joins what it runs.
    pub fn new<H: Send + Sync + 'static>(handle: H, stop: fn(&H), regrid: fn(&H, f64)) -> Self {
        let handle = Arc::new(handle);
        let (for_stop, for_regrid) = (Arc::clone(&handle), Arc::clone(&handle));
        Self {
            stop: Box::new(move || stop(&for_stop)),
            regrid: Box::new(move |tick| regrid(&for_regrid, tick)),
            _guard: Box::new(handle),
        }
    }

    fn signal(&self) {
        (self.stop)();
    }

    /// Move the pump's book onto the `tick` grid (its symbol's cell moved).
    pub fn regrid(&self, tick: f64) {
        (self.regrid)(tick);
    }
}

/// How the hub starts the venue pump of `(venue, symbol)` on `ticks`, its book on the tick handed (the symbol's grid
/// cell's; `None`: the grid its seed infers). A loopback test passes a scripted one.
pub type FeedTickSpawner = Box<
    dyn Fn(&str, &str, Option<f64>, TickSender) -> Result<FeedTickHandle, String> + Send + Sync,
>;

/// **Where a pump's book grid comes from** (the module doc's "The book's grid"): the grid cell of `(venue, symbol)` on
/// the venue's MAINNET, the network the public feed streams, or the refusal with its class (a list the venue could not
/// answer now is `NotNow`, which the tradehub's late arm asks again; any other is the subscribe's refusal). Asked before
/// the hub's table is locked: a symbol's first ask may read the venue's list.
pub type FeedTickGrids =
    Arc<dyn Fn(Venue, &str) -> Result<GridCell, DataClientError> + Send + Sync>;

/// A venue with no tick pump: the refusal's words, naming the pump roster. Kept above [`feed_tick_table`]: the
/// arms pin (`the_real_table_has_one_arm_per_registry_pump_venue`) reads every quoted line below it as an arm.
fn no_pump(venue: &str) -> String {
    format!(
        "gatewayhub: venue `{venue}` has no tick pump. The pump is the CEX feed of [{}]",
        roster(RosterLane::Pump).join(", ")
    )
}

/// The production table: one arm per venue of `crate::registry`'s pump roster, each holding its pump's shallow book,
/// top of book and trades on the daemon's ONE engine of the venue (decision 0333), with every session's lanes
/// (`vike_bridge_core::data_client::bus::client::hold_ticks`). The pumps the tradehub once ran
/// (`crates/vike-tradehub/src/feeds/cex.rs`'s `spawn_cex_tick_pump`) MOVED here.
///
/// The engines are built from the boot's one read of every venue's rows (`crate::data::venues::venue_urls`, decision
/// 0265), and a pump whose rows name no address is refused with the row named.
pub fn feed_tick_table(engines: Arc<MarketDataEngines>) -> FeedTickSpawner {
    use vike_bridge_core::data_client::bus::client::{DataClientBusTickLease, hold_ticks};
    let pump = |lease: DataClientBusTickLease| {
        FeedTickHandle::new(lease, DataClientBusTickLease::stop, DataClientBusTickLease::regrid)
    };
    Box::new(move |venue, symbol, grid, ticks| match venue {
        "binance" => Ok(pump(
            hold_ticks(
                &*engines.binance().map_err(|why| pump_refused(venue, &why))?,
                symbol,
                grid,
                ticks,
            )
            .map_err(|why| pump_refused(venue, &why))?,
        )),
        // `symbol` is a USER name (decision 0290): the engine reads its kept row's book and name, and a name with no
        // kept row is refused in words, never streamed off the linear socket (BYB-6).
        "bybit" => Ok(pump(
            hold_ticks(
                &*engines.bybit().map_err(|why| pump_refused(venue, &why))?,
                symbol,
                grid,
                ticks,
            )
            .map_err(|why| pump_refused(venue, &why))?,
        )),
        "okx" => Ok(pump(
            hold_ticks(
                &*engines.okx().map_err(|why| pump_refused(venue, &why))?,
                symbol,
                grid,
                ticks,
            )
            .map_err(|why| pump_refused(venue, &why))?,
        )),
        // The `.P` symbol goes in whole: the engine splits it to the exchange's spelling for the wire and the pump
        // labels every emitted tick with the caller's own; a spot symbol is refused (`hold_aster_feed_tick`).
        "aster" => Ok(pump(
            vike_aster::feed::tick::hold_aster_feed_tick(
                &*engines.aster().map_err(|why| pump_refused(venue, &why))?,
                ticks,
                symbol,
                grid,
            )
            .map_err(|why| pump_refused(venue, &why))?,
        )),
        other => Err(no_pump(other)),
    })
}

/// A venue refused its pump: the refusal's words, naming the row (its address rows, an aster spot symbol, or the kept
/// row of the name).
fn pump_refused(venue: &str, why: &dyn std::fmt::Display) -> String {
    format!("gatewayhub: the `{venue}` tick pump is NOT RUNNING: {why}")
}

// ---- The book: anchor plus deltas ------------------------------------------------------------------

/// What [`FeedTickBookEncoder`] last sent a subscriber: the state its book holds now.
#[derive(Debug, Clone)]
struct Sent {
    tick_size: f64,
    sequence: u64,
    bids: Vec<L2BookLevel>,
    asks: Vec<L2BookLevel>,
}

/// The per-subscriber book encoder. See the module doc.
#[derive(Debug, Default)]
pub struct FeedTickBookEncoder {
    sent: Option<Sent>,
    since_anchor: u32,
    anchored: Option<Instant>,
}

impl FeedTickBookEncoder {
    /// A feed that has sent nothing: its first update is an anchor.
    pub fn new() -> Self {
        Self::default()
    }

    /// Forget what was sent, so the next book goes out as an anchor (a link loss: the subscriber's book
    /// is no longer the pump's).
    pub fn reset(&mut self) {
        self.sent = None;
    }

    /// Whether the periodic anchor is due although the book did not change: something has been sent, and the
    /// last ANCHOR is [`ANCHOR_EVERY`] old at `now`. [`FeedTickBookEncoder::next`] anchors on that timer only when the
    /// top levels changed; a QUIET book needs this, because a subscriber that lost a delta at the next hop
    /// (invisible from here) holds a book that nothing but an anchor corrects.
    pub fn anchor_due(&self, now: Instant) -> bool {
        self.sent.is_some() && self.anchored.is_some_and(|t| now.duration_since(t) >= ANCHOR_EVERY)
    }

    /// The update that takes a subscriber from what it holds to `book`, or `None` when nothing it can
    /// see changed. `ts` stamps the update (the pump's book carries no stamp).
    pub fn next(
        &mut self,
        book: &L2Book,
        now: Instant,
        ts: i64,
        symbol: Symbol,
    ) -> Option<L2BookUpdate> {
        let (bids, asks) = book.top_n(PUMP_BOOK_LEVELS);
        let seq = book.last_sequence;
        let mut kind = L2BookUpdateKind::Snapshot;
        let (mut out_bids, mut out_asks) = (None, None);
        if let Some(sent) = &self.sent
            && sent.tick_size == book.tick_size
        {
            let db = diff_side(&sent.bids, &bids, true);
            let da = diff_side(&sent.asks, &asks, false);
            if db.is_empty() && da.is_empty() {
                return None;
            }
            // `seq == 0` is "the venue supplied no sequence": `apply_delta` takes it always.
            let in_order = seq == 0 || seq > sent.sequence;
            let timer_due = self.anchored.is_none_or(|t| now.duration_since(t) >= ANCHOR_EVERY);
            // A delta is only worth sending when it is SMALLER than the anchor it replaces: a full
            // reshuffle of a deep book would otherwise be a frame bigger than any anchor, over the
            // datahub's frame ceiling, dropped as a hole nobody repairs.
            let smaller = db.len() + da.len() < bids.len() + asks.len();
            if in_order && smaller && self.since_anchor < ANCHOR_EVERY_UPDATES && !timer_due {
                kind = L2BookUpdateKind::Delta;
                (out_bids, out_asks) = (Some(db), Some(da));
            }
        }
        let (bids_out, asks_out) = match (out_bids, out_asks) {
            (Some(b), Some(a)) => (b, a),
            _ => (bids.clone(), asks.clone()),
        };
        if kind == L2BookUpdateKind::Snapshot {
            self.since_anchor = 0;
            self.anchored = Some(now);
        } else {
            self.since_anchor += 1;
        }
        self.sent = Some(Sent { tick_size: book.tick_size, sequence: seq, bids, asks });
        Some(L2BookUpdate {
            timestamp: ts,
            local_timestamp: ts,
            sequence: seq,
            kind,
            tick_size: book.tick_size,
            bids: bids_out,
            asks: asks_out,
            symbol,
        })
    }
}

/// The levels of `new` that differ from `old`, both sorted best first (`descending`: bids), with a
/// removed level as `qty == 0`. Prices are compared exactly: both sides come off one tick grid.
pub fn diff_side(old: &[L2BookLevel], new: &[L2BookLevel], descending: bool) -> Vec<L2BookLevel> {
    use std::cmp::Ordering::{Equal, Greater, Less};
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < old.len() && j < new.len() {
        let (o, n) = (old[i], new[j]);
        let mut order = o.price.partial_cmp(&n.price).unwrap_or(Equal);
        if descending {
            order = order.reverse();
        }
        match order {
            Equal => {
                if o.qty != n.qty {
                    out.push(n);
                }
                i += 1;
                j += 1;
            }
            // `old` is behind `new` in the book's order: that level is gone.
            Less => {
                out.push(L2BookLevel::new(o.price, 0.0));
                i += 1;
            }
            Greater => {
                out.push(n);
                j += 1;
            }
        }
    }
    out.extend(old[i..].iter().map(|o| L2BookLevel::new(o.price, 0.0)));
    out.extend_from_slice(&new[j..]);
    out
}

// ---- The drain: pump messages to sink verbs --------------------------------------------------------

/// The `StreamStatus` a pump's `FeedStatus` disclosure is on the wire. `FeedStatus` is the lossy half
/// of the pair (`StreamStatus::feed_status`), so the stamps are the drain's: a `Disconnected` opens a gap
/// now, the `Live` after it echoes that stamp, and a `Stale` states the last stamp seen.
fn stream_status_of(feed: FeedStatus, gap: &mut Option<i64>, now: i64) -> StreamStatus {
    match feed {
        // The FIRST disconnect of an outage opens the gap and a repeat restates that stamp: moving it (a
        // crash disclosed after the bridge's own `Disconnected`) would move the stamp the `Live` echoes.
        FeedStatus::Disconnected => {
            let at = *gap.get_or_insert(now);
            StreamStatus::GapStart { at_timestamp_ms: at }
        }
        FeedStatus::Stale => {
            StreamStatus::Stale { newest_data_timestamp_ms: gap.unwrap_or(now), now_ms: now }
        }
        FeedStatus::Live => StreamStatus::Live { gap_started_timestamp_ms: gap.take() },
    }
}

/// One subscriber's translation of the pump's messages: its own book encoder and link stamp, under the
/// subscription's instrument.
pub struct FeedTickTranslator {
    key: InstrumentKey,
    book: FeedTickBookEncoder,
    gap: Option<i64>,
}

impl FeedTickTranslator {
    /// A translator for `key`: the session's venue and the subscription's spelling of the symbol.
    pub fn new(key: InstrumentKey) -> Self {
        Self { key, book: FeedTickBookEncoder::new(), gap: None }
    }

    /// Deliver one pump message into `sink`.
    pub fn deliver(&mut self, sink: &dyn DataClientSink, message: &Ingest, now: Instant) {
        let Self { key, book, gap } = self;
        let key = *key;
        match message {
            Ingest::Quote(q) => sink.quote(key, q.quote.clone()),
            Ingest::Trade(t) => sink.trade(key, t.trade.clone()),
            Ingest::Book(b) => send_book(book, sink, key, &b.book, now),
            Ingest::StreamStatus(s) => {
                let status = stream_status_of(s.status, gap, now_ms());
                if s.status == FeedStatus::Disconnected {
                    book.reset();
                }
                sink.stream_status(
                    key.venue.word(),
                    key.symbol.as_str(),
                    StreamWord::TickLink,
                    status,
                );
            }
            Ingest::DataDelay(d) => {
                sink.data_delay(key.venue.word(), key.symbol.as_str(), d.stream, d.delay);
            }
            other => tracing::debug!(
                message = ?std::mem::discriminant(other),
                "vike-gatewayhub pump: a message a pump does not send; dropped"
            ),
        }
    }

    /// Deliver the pump's standing `book` (also how a late joiner is told the current state).
    pub fn deliver_book(&mut self, sink: &dyn DataClientSink, book: &L2Book, now: Instant) {
        send_book(&mut self.book, sink, self.key, book, now);
    }

    /// Forget what the subscriber was sent, so the next book goes out as an anchor.
    pub fn reset_book(&mut self) {
        self.book.reset();
    }

    /// Whether the subscriber is owed its periodic anchor at `now` ([`FeedTickBookEncoder::anchor_due`]).
    pub fn anchor_due(&self, now: Instant) -> bool {
        self.book.anchor_due(now)
    }

    /// Tell `sink` the link is UP (a late joiner onto a pump that has spoken and is not disconnected):
    /// `Live` with no gap to close. The joiner may be a session that replaced one whose last word was this
    /// pump's `GapStart`, and nothing else would ever close the window that word opened.
    pub fn disclose_up(&mut self, sink: &dyn DataClientSink) {
        let status = stream_status_of(FeedStatus::Live, &mut self.gap, now_ms());
        sink.stream_status(self.key.venue.word(), &self.key.symbol, StreamWord::TickLink, status);
    }

    /// Tell `sink` the link is down (a late joiner onto a pump that is disconnected, or a pump that
    /// ended).
    pub fn disclose_down(&mut self, sink: &dyn DataClientSink) {
        let status = stream_status_of(FeedStatus::Disconnected, &mut self.gap, now_ms());
        self.book.reset();
        sink.stream_status(self.key.venue.word(), &self.key.symbol, StreamWord::TickLink, status);
    }
}

/// One book message through `feed` into `sink`.
fn send_book(
    feed: &mut FeedTickBookEncoder,
    sink: &dyn DataClientSink,
    key: InstrumentKey,
    book: &L2Book,
    now: Instant,
) {
    if let Some(update) = feed.next(book, now, now_ms(), key.symbol) {
        sink.book_update(key, update);
    }
}

// ---- The hub: one pump per key, shared ---------------------------------------------------------------

/// One pump: the instrument (the session's venue, the subscription's spelling), typed once at the join.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct FeedTickKey {
    instrument: InstrumentKey,
}

struct Member {
    id: u64,
    sink: Arc<dyn DataClientSink>,
    translator: FeedTickTranslator,
    /// How many book frames the member's session has lost (`None`: not tracked), and the figure last seen.
    losses: Option<FeedTickBookLosses>,
    seen_losses: u64,
}

impl Member {
    /// Whether the session lost a book frame since the figure was last read, reading it again.
    fn losses_moved(&mut self) -> bool {
        let Some(losses) = &self.losses else { return false };
        let total = losses();
        let moved = total != self.seen_losses;
        self.seen_losses = total;
        moved
    }

    /// The periodic anchor of a QUIET book, on the clock: when the member's last anchor is [`ANCHOR_EVERY`] old,
    /// the pump's standing book goes out again as an anchor (the same repair `deliver` makes on a pump message).
    ///
    /// `fresh` is whether the standing book is young enough to stand for the pump's present
    /// ([`STANDING_BOOK_MAX_AGE`]). A book past it is re-sent only to a member whose session LOST a frame since it
    /// was last looked at: the repair this timer exists for, and not a claim that the pump is alive.
    fn anchor_quiet(&mut self, standing: &L2Book, now: Instant, fresh: bool) {
        let lost = self.losses_moved();
        if lost || (fresh && self.translator.anchor_due(now)) {
            self.translator.reset_book();
            self.translator.deliver_book(self.sink.as_ref(), standing, now);
            self.losses_moved();
        }
    }

    /// Deliver one pump message, and repair the subscriber's book when its session lost a frame of it.
    ///
    /// `standing` is the pump's current book (`None` while the link is down: a stale book is not sent).
    /// A loss seen BEFORE the message makes the message's own book (when it is one) the anchor; a loss
    /// this very push caused (the queue evicts the oldest frame of the pushing key) is repaired right
    /// after, from the standing book, so a quiet book does not wait for its next change. The figure is
    /// read again after the anchor, so the older frames the anchor's own push evicts (superseded by it)
    /// do not ask for another.
    fn deliver(&mut self, message: &Ingest, standing: Option<&L2Book>, now: Instant) {
        let mut resync = self.losses_moved();
        if resync {
            self.translator.reset_book();
        }
        self.translator.deliver(self.sink.as_ref(), message, now);
        if matches!(message, Ingest::Book(_)) {
            resync = false;
        }
        resync |= self.losses_moved();
        // The periodic anchor of a QUIET book: its top levels did not change, so `FeedTickBookEncoder::next` sent
        // nothing, and a loss at the datahub's hop (not visible from here) would leave the subscriber with a
        // book that is wrong until the book next moves. Any pump message past the period brings it. Not while
        // there is no standing book to send (the link is down, or the pump says `Stale`): resetting the feed then
        // would stop the timer, which needs something sent, from ever anchoring this member again.
        resync |= standing.is_some() && self.translator.anchor_due(now);
        if resync {
            self.translator.reset_book();
            if let Some(book) = standing {
                self.translator.deliver_book(self.sink.as_ref(), book, now);
            }
            self.losses_moved();
        }
    }
}

#[derive(Default)]
struct Inner {
    members: Vec<Member>,
    /// The pump's standing book as last sent, for a late joiner.
    last_book: Option<Arc<L2Book>>,
    /// Whether the pump last disclosed a disconnect and has not recovered.
    link_down: bool,
    /// When `last_book` was last REFRESHED by the pump (a book message), for the anchor timer's staleness bound
    /// ([`STANDING_BOOK_MAX_AGE`]).
    book_at: Option<Instant>,
    /// Whether the pump last said `Stale` and has not spoken since: the standing book is then a book the pump
    /// itself calls old, and the anchor timer sends nothing.
    stale: bool,
    /// Whether the pump has spoken (a tick, a book or a `Live`) since it was last disconnected: a joiner
    /// onto it is told the link is up. A pump that has not spoken has nothing to restate.
    heard: bool,
}

struct Shared {
    key: FeedTickKey,
    inner: Mutex<Inner>,
    /// Set before the pump is stopped on purpose, so the drain's end is not read as a crash.
    stopping: AtomicBool,
    handle: Mutex<Option<FeedTickHandle>>,
    drain: Mutex<Option<JoinHandle<()>>>,
    /// The symbol's grid cell the book stands on, and the generation it was last moved to (`None`: a hub that lends
    /// no grid). Read by the anchor timer alone ([`Shared::follow_grid`]).
    grid: Mutex<Option<GridHold>>,
}

/// The shared tick pumps of one daemon. See the module doc.
pub struct FeedTickHub {
    spawner: FeedTickSpawner,
    /// Where a pump's book grid comes from (`None`: the grid its seed infers).
    grids: Option<FeedTickGrids>,
    max: usize,
    live: Mutex<HashMap<FeedTickKey, Arc<Shared>>>,
    next_member: AtomicU64,
    /// Pumps that left `live` and are still being stopped and joined (a dial in flight can take
    /// seconds): each is still a venue socket and a thread until the reaper is done, so they count
    /// against the cap beside the live ones.
    reaping: Arc<AtomicUsize>,
}

impl std::fmt::Debug for FeedTickHub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FeedTickHub")
            .field("pumps", &lock(&self.live).len())
            .finish_non_exhaustive()
    }
}

/// The reconcile health gate's evidence (`crate::health`, R31): a venue is degraded while any of its
/// running pumps last disclosed a disconnect and has not recovered (`Inner::link_down`, the flag the
/// pump already keeps for its joiners).
impl crate::health::VenueHealth for FeedTickHub {
    fn degraded(&self, venue: &str) -> Option<String> {
        let asked = Venue::from_word(venue)?;
        let pumps: Vec<Arc<Shared>> = lock(&self.live).values().cloned().collect();
        pumps
            .iter()
            .any(|p| p.key.instrument.venue == asked && lock(&p.inner).link_down)
            .then(|| crate::health::degraded_reason(venue))
    }
}

impl FeedTickHub {
    /// A hub that starts pumps with `spawner`, at most [`MAX_PUMPS`] at once, each book on the grid its seed infers.
    pub fn new(spawner: FeedTickSpawner) -> Arc<Self> {
        Self::with_max(spawner, MAX_PUMPS)
    }

    /// [`FeedTickHub::new`] with each pump's book on its symbol's grid cell from `grids`, followed when it moves (the
    /// module doc's "The book's grid").
    pub fn lending(spawner: FeedTickSpawner, grids: FeedTickGrids) -> Arc<Self> {
        Self::build(spawner, Some(grids), MAX_PUMPS)
    }

    /// [`FeedTickHub::new`] with a cap of `max` pumps (a test's).
    pub fn with_max(spawner: FeedTickSpawner, max: usize) -> Arc<Self> {
        Self::build(spawner, None, max)
    }

    fn build(spawner: FeedTickSpawner, grids: Option<FeedTickGrids>, max: usize) -> Arc<Self> {
        Arc::new(Self {
            spawner,
            grids,
            max,
            live: Mutex::new(HashMap::new()),
            next_member: AtomicU64::new(1),
            reaping: Arc::new(AtomicUsize::new(0)),
        })
    }

    /// How many pumps run now.
    pub fn running(&self) -> usize {
        lock(&self.live).len()
    }

    /// How many pumps have left the table and are still being stopped (counted by the cap).
    pub fn reaping(&self) -> usize {
        self.reaping.load(Ordering::SeqCst)
    }

    /// Subscribe `sink` to the pump of `(venue, symbol)`, starting it when nobody holds it.
    /// The subscriber's book losses are not tracked ([`FeedTickHub::join_with`]).
    pub fn join(
        self: &Arc<Self>,
        venue: &str,
        symbol: &str,
        sink: Arc<dyn DataClientSink>,
    ) -> Result<FeedTickSubscription, DataClientError> {
        self.join_with(venue, symbol, FeedTickSink::untracked(sink))
    }

    /// [`FeedTickHub::join`] for a subscriber that can say how many book frames its session has lost
    /// ([`FeedTickSink::tracked`]): the hub repairs the subscriber's book with an anchor when the figure moves.
    ///
    /// The refusal's CLASS is its variant: a hub full of RUNNING pumps is a [`DataClientError::Cap`] (a retry meets
    /// it again, only an operator mends it), one full only because of pumps being stopped is a
    /// [`DataClientError::NotNow`], a pump that cannot start is the [`DataClientError::Subscribe`] of its words, and a
    /// grid cell that cannot be lent to a pump not running yet is the lender's refusal ([`FeedTickGrids`]).
    pub fn join_with(
        self: &Arc<Self>,
        venue: &str,
        symbol: &str,
        sink: FeedTickSink,
    ) -> Result<FeedTickSubscription, DataClientError> {
        // No venue word is a pump the spawner could start (its arms are venues): refused in its words, before any table.
        let Some(typed) = Venue::from_word(venue) else {
            return Err(DataClientError::Subscribe(no_pump(venue).into()));
        };
        let key = FeedTickKey { instrument: InstrumentKey::new(typed, symbol) };
        // Lent before the table is locked (a first ask may read the venue's list), for a pump not running yet: a running
        // one keeps its own cell.
        let lend = || self.grids.as_ref().map(|grids| grids(typed, symbol));
        let cell = if lock(&self.live).contains_key(&key) { None } else { lend() };
        let id = self.next_member.fetch_add(1, Ordering::Relaxed);
        let mut live = lock(&self.live);
        let shared = match live.get(&key) {
            Some(shared) => Arc::clone(shared),
            None => {
                // A pump being stopped is still a socket and two threads: subscribe/unsubscribe churn
                // of distinct symbols must not run past the cap by the pumps its own `Unsubscribe`s are reaping.
                let stopping = self.reaping.load(Ordering::SeqCst);
                if live.len() + stopping >= self.max {
                    // Full of RUNNING pumps: a cap, which persists until an operator raises it or a
                    // subscriber leaves (a retry meets it again, and a caller that restarts itself on a
                    // transient refusal must not). Full only because of pumps being STOPPED: those leave
                    // within seconds, so that one is a transient.
                    let full = format!(
                        "gatewayhub: already hosting {} tick pumps (the daemon's cap; {stopping} of \
                         them being stopped)",
                        self.max
                    );
                    return Err(if live.len() >= self.max {
                        DataClientError::Cap(
                            format!("{full}: raise the cap or drop a subscription").into(),
                        )
                    } else {
                        DataClientError::NotNow(full.into())
                    });
                }
                // A pump that stopped since the look above was lent nothing: lent now, under the table (a rare race).
                let cell = cell.or_else(lend);
                let mut grid = cell.transpose()?.map(GridHold::new);
                let tick = grid.as_mut().and_then(GridHold::moved).map(|g| g.tick_size);
                let shared = self
                    .start(&key, tick, grid)
                    .map_err(|why| DataClientError::Subscribe(why.into()))?;
                live.insert(key, Arc::clone(&shared));
                shared
            }
        };
        shared.add(id, sink);
        drop(live);
        Ok(FeedTickSubscription::new(Membership { hub: Arc::clone(self), key, id }))
    }

    /// Start the pump and its drain thread, its book on `tick` (`grid`'s, followed by the anchor timer).
    fn start(
        self: &Arc<Self>,
        key: &FeedTickKey,
        tick: Option<f64>,
        grid: Option<GridHold>,
    ) -> Result<Arc<Shared>, String> {
        let (events, mut rx) = event_channel(PUMP_CHANNEL_CAPACITY);
        let ticks = TickSender { ingest: events.ingest.clone(), lanes: Default::default() };
        drop(events);
        let (venue, symbol) = (key.instrument.venue.word(), key.instrument.symbol.as_str());
        let handle = (self.spawner)(venue, symbol, tick, ticks)?;
        let shared = Arc::new(Shared {
            key: *key,
            inner: Mutex::new(Inner::default()),
            stopping: AtomicBool::new(false),
            handle: Mutex::new(Some(handle)),
            drain: Mutex::new(None),
            grid: Mutex::new(grid),
        });
        let drain_shared = Arc::clone(&shared);
        let hub = Arc::clone(self);
        let name = format!("gw-pump-{venue}");
        let drain = std::thread::Builder::new().name(name).spawn(move || {
            while let Some(message) = rx.blocking_recv() {
                drain_shared.deliver(&message);
            }
            hub.drain_ended(&drain_shared);
        });
        match drain {
            Ok(join) => {
                *lock(&shared.drain) = Some(join);
                // The anchor timer. A QUIET book is re-anchored on the clock, not only when a pump message
                // happens to arrive: a symbol with nothing to say (and a hole at the next hop that only an
                // anchor mends) would otherwise stay stale for as long as it stayed quiet. The thread is
                // detached and ends within one tick of the pump stopping.
                let ticker = Arc::downgrade(&shared);
                let spawned = std::thread::Builder::new().name(format!("gw-anchor-{venue}")).spawn(
                    move || {
                        // A `Weak`: the thread ends when the pump's state is gone (stopped, reaped, or died).
                        while let Some(shared) = ticker.upgrade() {
                            if shared.stopping.load(Ordering::SeqCst) {
                                return;
                            }
                            shared.anchor_quiet(Instant::now());
                            shared.follow_grid();
                            drop(shared);
                            std::thread::sleep(ANCHOR_TICK);
                        }
                    },
                );
                if let Err(e) = spawned {
                    tracing::warn!(
                        venue, error = %e,
                        "vike-gatewayhub pump: the anchor timer could not start; a quiet book is \
                         re-anchored by the next pump message only"
                    );
                }
                Ok(shared)
            }
            Err(e) => {
                shared.stopping.store(true, Ordering::SeqCst);
                Err(format!("gatewayhub: could not start the tick pump's drain thread: {e}"))
            }
        }
    }

    /// A member leaves; the last one out stops the pump.
    fn leave(&self, key: &FeedTickKey, id: u64) {
        let mut live = lock(&self.live);
        let Some(shared) = live.get(key).cloned() else { return };
        if !shared.remove(id) {
            return;
        }
        live.remove(key);
        // Counted as reaping BEFORE the table lock is given back, so a joiner never sees the slot free.
        self.reaping.fetch_add(1, Ordering::SeqCst);
        drop(live);
        shared.stop_and_reap(Arc::clone(&self.reaping));
    }

    /// The drain saw its channel close. A stop on purpose set `stopping`; anything else is a pump that
    /// died, which its subscribers are told as a disconnect, and the entry goes so the next subscriber
    /// starts a fresh pump.
    fn drain_ended(&self, shared: &Arc<Shared>) {
        if shared.stopping.load(Ordering::SeqCst) {
            return;
        }
        tracing::error!(
            venue = shared.key.instrument.venue.word(), symbol = %shared.key.instrument.symbol,
            "vike-gatewayhub pump: the venue pump ended on its own; its subscribers are told it is \
             disconnected"
        );
        shared.disclose_down();
        let mut live = lock(&self.live);
        if live.get(&shared.key).is_some_and(|current| Arc::ptr_eq(current, shared)) {
            live.remove(&shared.key);
        }
    }
}

impl Shared {
    fn add(&self, id: u64, subscriber: FeedTickSink) {
        let FeedTickSink { sink, book_losses } = subscriber;
        let mut inner = lock(&self.inner);
        let mut translator = FeedTickTranslator::new(self.key.instrument);
        if inner.link_down {
            translator.disclose_down(sink.as_ref());
        } else {
            // A joiner onto a pump that has spoken is told the link is up BEFORE the book: a session
            // that replaced one whose last word was this pump's `GapStart` (a datahub restart) would
            // otherwise never hear the `Live` that closes the window it opened.
            if inner.heard {
                translator.disclose_up(sink.as_ref());
            }
            if let Some(book) = inner.last_book.clone() {
                translator.deliver_book(sink.as_ref(), &book, Instant::now());
            }
        }
        let seen_losses = book_losses.as_ref().map_or(0, |losses| losses());
        inner.members.push(Member { id, sink, translator, losses: book_losses, seen_losses });
    }

    /// Remove member `id`; whether the pump has no member left.
    fn remove(&self, id: u64) -> bool {
        let mut inner = lock(&self.inner);
        inner.members.retain(|m| m.id != id);
        inner.members.is_empty()
    }

    fn deliver(&self, message: &Ingest) {
        let now = Instant::now();
        let mut inner = lock(&self.inner);
        // A pump that has not spoken since it started (or since its last disconnect) and now delivers data is
        // UP, and its members are told so before the data: a fresh pump has no `Disconnected`/`Live` of its
        // own to say it. Without this a subscriber that outlived a datahub restart (the old session's last
        // word on this pump may have been a `GapStart`, and its `Live` fell into the dead socket) keeps a
        // dead-man window open for a pump the new datahub has up and healthy.
        let announce_up = !inner.heard
            && !inner.link_down
            && matches!(message, Ingest::Book(_) | Ingest::Quote(_) | Ingest::Trade(_));
        match message {
            Ingest::Book(b) => {
                inner.last_book = Some(Arc::clone(&b.book));
                inner.book_at = Some(now);
                inner.stale = false;
                inner.heard = true;
            }
            Ingest::Quote(_) | Ingest::Trade(_) => {
                inner.stale = false;
                inner.heard = true;
            }
            Ingest::StreamStatus(s) => match s.status {
                FeedStatus::Disconnected => {
                    inner.link_down = true;
                    inner.heard = false;
                    inner.stale = false;
                    // The book the pump held is the one the outage ended: a joiner after the recovery
                    // waits for the pump's fresh book and is not handed this one as an anchor.
                    inner.last_book = None;
                    inner.book_at = None;
                }
                FeedStatus::Live => {
                    inner.link_down = false;
                    inner.stale = false;
                    inner.heard = true;
                }
                // The pump's own word that its data is old: the link is not down, but the standing book is
                // not evidence of anything, and the anchor timer must not restate it as a fresh one.
                FeedStatus::Stale => {
                    inner.link_down = false;
                    inner.stale = true;
                }
            },
            _ => {}
        }
        let standing = if inner.link_down || inner.stale { None } else { inner.last_book.clone() };
        if announce_up {
            for member in &mut inner.members {
                member.translator.disclose_up(member.sink.as_ref());
            }
        }
        for member in &mut inner.members {
            member.deliver(message, standing.as_deref(), now);
        }
    }

    /// The anchor timer's step ([`ANCHOR_TICK`]): every member whose periodic anchor is due gets the standing
    /// book, whether or not the pump said anything. Nothing while the link is down or the pump says its data is
    /// `Stale` (a stale book is never sent as a fresh one), and nothing on the clock alone once the standing book
    /// is older than [`STANDING_BOOK_MAX_AGE`] (a pump gone silent without a word): only a member whose session
    /// lost a book frame is still repaired from it.
    fn anchor_quiet(&self, now: Instant) {
        let mut inner = lock(&self.inner);
        if inner.link_down || inner.stale {
            return;
        }
        let Some(book) = inner.last_book.clone() else { return };
        let fresh = inner
            .book_at
            .is_some_and(|at| now.saturating_duration_since(at) <= STANDING_BOOK_MAX_AGE);
        for member in &mut inner.members {
            member.anchor_quiet(&book, now, fresh);
        }
    }

    /// The anchor timer's other step: when the symbol's grid cell moved (the venue changed the grid), the pump's book
    /// moves onto the new grid, and each member's next book is an anchor on it (the encoder's grid-change rule). One
    /// atomic load while the cell stands; the members' lock is not held across the move.
    fn follow_grid(&self) {
        let Some(grid) = lock(&self.grid).as_mut().and_then(GridHold::moved) else { return };
        if let Some(handle) = lock(&self.handle).as_ref() {
            tracing::info!(
                venue = self.key.instrument.venue.word(), symbol = %self.key.instrument.symbol,
                tick = grid.tick_size,
                "vike-gatewayhub pump: the venue moved the symbol's grid; the pump's book moves onto it"
            );
            handle.regrid(grid.tick_size);
        }
    }

    fn disclose_down(&self) {
        let mut inner = lock(&self.inner);
        inner.link_down = true;
        for member in &mut inner.members {
            member.translator.disclose_down(member.sink.as_ref());
        }
    }

    /// Stop the pump and join its threads on a thread of its own (the caller may be a session reader).
    fn stop_and_reap(self: Arc<Self>, reaping: Arc<AtomicUsize>) {
        self.stopping.store(true, Ordering::SeqCst);
        let handle = lock(&self.handle).take();
        if let Some(h) = &handle {
            h.signal();
        }
        let drain = lock(&self.drain).take();
        let reap = move || {
            let _done = ReapGuard(reaping);
            drop(handle);
            if let Some(d) = drain {
                let _ = d.join();
            }
        };
        let reap = Arc::new(Mutex::new(Some(reap)));
        let for_thread = Arc::clone(&reap);
        let spawned = std::thread::Builder::new().name("gw-pump-reap".into()).spawn(move || {
            if let Some(f) = lock(&for_thread).take() {
                f();
            }
        });
        if spawned.is_err()
            && let Some(f) = lock(&reap).take()
        {
            f();
        }
    }
}

/// Gives a reaped pump's slot back to the cap when the reaper has finished (or unwound).
struct ReapGuard(Arc<AtomicUsize>);

impl Drop for ReapGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A session's place in a shared pump; its drop leaves it.
struct Membership {
    hub: Arc<FeedTickHub>,
    key: FeedTickKey,
    id: u64,
}

impl Drop for Membership {
    fn drop(&mut self) {
        self.hub.leave(&self.key, self.id);
    }
}

#[cfg(test)]
#[path = "feed_tick_tests.rs"]
mod feed_tick_tests;
