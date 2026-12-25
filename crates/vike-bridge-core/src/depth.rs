//! The shared **L2 depth vocabulary** of the live book streams. The streams themselves run on the one
//! market-data engine (`crates/vike-bridge-core/src/data_client/bus/engine.rs`'s `DataClientBusEngine`, decision
//! 0333), which owns their lifecycle: dial, seed, fold, publish, the watchdogs, the timed re-seed and the
//! reconnect. This module keeps what the engine and the venues' folds share:
//!
//! - [`WebsocketSessionDepthOperation`], what folding one frame did to a book (every venue's fold answers it);
//! - [`WebsocketSessionDepthFaultLog`] with [`FAULT_LOG_EVERY`], the journal voice of a book stream that keeps
//!   faulting, and [`RESEED_HELD_DIFFS_MAX`], the most diffs a REST re-seed holds for its splice;
//! - the book decoders every venue reads the same way: [`infer_tick_size`] (with [`infer_tick_size_ordered`]) and
//!   [`parse_levels`];
//! - a tick pump's voice onto the core's tick lane: [`FeedTickSender`], [`send_quote`] and [`stamp_quote`], and
//!   [`disclose_link`].
//!
//! **The book rides behind an `Arc`.** [`FeedTickSender::book`] hands the core a refcount bump, not a deep copy of
//! both sides (`vike_execution::BookUpdate`'s perf note).

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use vike_execution::{BookUpdate, QuoteUpdate, StreamStatusUpdate, TickSender, TradeUpdate};
use vike_marketdata::{L2Book, L2BookLevel, Symbol, TickQuote, TickTrade};
use vike_model::{StreamStatus, Venue};

use crate::json::str_f64;

/// How often a depth feed that keeps faulting may SPEAK in the journal. The first fault of a streak
/// is spoken immediately; after that at most one line per window, carrying how many faults it
/// covers — so a feed reconnecting every few seconds speaks ~1,440 lines a day, not one per fault,
/// and a healthy feed that blips once speaks exactly one.
///
/// **Why a window rather than an edge.** [`crate::stream_health::StreamHealth::enter_gap`] already dedups a
/// transport outage to ONE `Gap`, the right disclosure for a HEALTH consumer, but the wrong trigger for a
/// journal line: a lane whose every cycle seeds, publishes a book (closing the gap through
/// [`crate::stream_health::StreamHealth::recover`]) and then faults is, to the health tracker, a series of separate
/// fully-recovered outages, and an edge-triggered log would write one line per cycle forever. The
/// signal an operator needs there is the RATE, which is what this window reports.
pub const FAULT_LOG_EVERY: Duration = Duration::from_secs(60);

/// The most depth diffs a REST re-seed HOLDS for its splice while its snapshot is fetched on the engine's
/// seed thread (`crate::data_client::bus::seed`). The fetch is bounded by the venue's seed
/// agent (`crates/bridges/binance/src/family/feed/tick/mod.rs`'s `DEPTH_SEED_TIMEOUT`, 10 s), and binance's
/// `@depth@100ms` stream sends at most ten diffs a second, so even a fetch that runs into its
/// timeout holds about 100; this is ten times that. Holding more means the stream outran any fetch
/// the venue bounds: a fault (the book's gap and re-seed), never a silent drop.
pub const RESEED_HELD_DIFFS_MAX: usize = 1024;

/// The journal voice of a book stream's faults, on the one market-data engine (a connection's and each book's).
///
/// **Why it exists.** A depth lane's only other disclosure is the `StreamStatus` the venue hands
/// its sink, and in a HEADLESS process (the recorder, the datahub daemon) that
/// reaches nothing a human or `journalctl` sees — so without this a lane can reconnect-loop
/// indefinitely with an empty journal (one did for forty days at 4 % of its expected rate, found
/// only by measuring the stored series).
///
/// Owned by the feed (one per lane, across reconnects) and clocked off the SAME injected `now_ms`
/// the reseed timer and the freshness watchdog use, so it is deterministic and testable with no
/// sleeps. It is off the hot path by construction: it is touched once per SESSION (a reconnect),
/// never per frame, so nothing here goes near `vike-core`'s fold or the p99 gate.
///
/// The lane is named by the caller's `url` argument: the engine hands a connection's route (its URL base,
/// the venue host) for a connection's fault and the book stream's wire name for a book's.
#[derive(Debug, Default)]
pub struct WebsocketSessionDepthFaultLog {
    /// Faults in the current streak — reset by [`Self::recovered`], reported by the recovery line.
    streak: u64,
    /// Faults recorded since the last line was spoken (the count the next line carries).
    since_report: u64,
    /// When the last line was spoken, on the injected clock. `None` = nothing spoken this streak,
    /// so the next fault speaks immediately.
    last_report_ms: Option<i64>,
}

impl WebsocketSessionDepthFaultLog {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record one session fault and speak it if this one is due. Returns whether it spoke (the
    /// return exists so a test can assert the THROTTLE without reading the journal; the journal
    /// itself is asserted separately, over this same function).
    pub fn fault(&mut self, url: &str, err: &str, now_ms: i64, every: Duration) -> bool {
        self.streak += 1;
        self.since_report += 1;
        let due = match self.last_report_ms {
            None => true,
            Some(spoken_at) => now_ms.saturating_sub(spoken_at) >= every.as_millis() as i64,
        };
        if !due {
            return false;
        }
        let faults = self.since_report;
        self.since_report = 0;
        self.last_report_ms = Some(now_ms);
        tracing::warn!(
            target: "vike_bridge_core::depth",
            url = %url,
            faults,
            streak = self.streak,
            error = %err,
            "depth feed fault — reconnecting and re-seeding; a lane that keeps faulting is \
             publishing a teleporting book, not a live one"
        );
        true
    }

    /// A book ran a full `reseed_interval` without faulting, which is the only
    /// evidence the engine has that a lane is healthy again. Speaks once if a streak was open, and
    /// returns whether it spoke.
    pub fn recovered(&mut self, url: &str) -> bool {
        if self.streak == 0 {
            return false;
        }
        let faults = self.streak;
        self.streak = 0;
        self.since_report = 0;
        self.last_report_ms = None;
        tracing::info!(
            target: "vike_bridge_core::depth",
            url = %url,
            faults,
            "depth feed healthy again after a fault streak"
        );
        true
    }
}

/// What decoding one WS frame did to the book.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebsocketSessionDepthOperation {
    /// the book was (re)seeded or a diff applied — publish it. Carries the venue EVENT-TIME of the
    /// update in epoch-ms (`0` = the venue supplied no usable timestamp → the engine falls back to
    /// receive-time). The data-freshness watchdog clocks staleness off this, so a frame that
    /// ARRIVES now but is STAMPED old still ages the book (catches a venue replaying stale data,
    /// which a receive-time clock would miss). `i64`, so `WebsocketSessionDepthOperation` stays `Copy`.
    Updated(i64),
    /// a sequence gap — the book must resync; the engine re-seeds it after the venue's depth backoff
    Gap,
    /// nothing to publish (ack / pong / stale / non-book frame / not yet seeded)
    Ignored,
}

/// Infer an instrument's price tick from a (dense) depth snapshot: the smallest positive gap
/// between adjacent price levels. Reliable for an actively-quoted symbol (some adjacent pair is
/// exactly one tick apart); for a genuinely thin/sparse book the min gap can be an integer MULTIPLE
/// of the true tick — seed from the venue `PRICE_FILTER` tickSize there instead. Falls back to 0.01
/// (fewer than two distinct levels). ONE shared copy so every venue quantizes the same way.
///
/// The gap is the f64 SUBTRACTION of two decimal prices, so it carries their rounding
/// (`3000.05 - 3000.0` is `0.0500000000001819`), and a book on that grid reads 3000.05 as
/// 3000.050000010914. So the gap is read as the shortest decimal (`n / 10^k`, `k` up to 15) within
/// that rounding, `4 × f64::EPSILON` of the larger price: `0.05`. On it the book's
/// `vike_marketdata::TickFraction` reads every level as its decimal price. A gap that is no such
/// decimal is returned as it is.
pub fn infer_tick_size(bids: &[L2BookLevel], asks: &[L2BookLevel]) -> f64 {
    // A non-finite price (`"NaN"` parses as f64) has no place in a gap; `partial_cmp` over NaN is
    // also not a total order, which a long-slice `sort_by` is allowed to panic on.
    let mut prices: Vec<f64> =
        bids.iter().chain(asks).map(|l| l.price).filter(|p| p.is_finite()).collect();
    prices.sort_by(f64::total_cmp);
    let (mut min, mut noise) = (f64::INFINITY, 0.0);
    for w in prices.windows(2) {
        let d = w[1] - w[0];
        if d > 1e-9 && d < min {
            min = d;
            noise = 4.0 * f64::EPSILON * w[0].abs().max(w[1].abs());
        }
    }
    tick_of_gap(min, noise)
}

/// [`infer_tick_size`] for a book in the order the venues send it, `bids` best first (descending) and
/// `asks` best first (ascending), in one pass with no allocation and no sort: for a feed that infers
/// the grid on every frame (hyperliquid's full `l2Book` push). In that order the sorted price list IS
/// the bids reversed, then the asks, so the gaps are the same pairs in the same order and the answer is
/// the same bit for bit. A price out of that order (a crossed or unsorted book) hands the whole
/// question to [`infer_tick_size`].
pub fn infer_tick_size_ordered(bids: &[L2BookLevel], asks: &[L2BookLevel]) -> f64 {
    let mut prices = bids.iter().rev().chain(asks).map(|l| l.price).filter(|p| p.is_finite());
    let Some(mut prev) = prices.next() else { return 0.01 };
    let (mut min, mut noise) = (f64::INFINITY, 0.0);
    for p in prices {
        if p.total_cmp(&prev).is_lt() {
            return infer_tick_size(bids, asks);
        }
        let d = p - prev;
        if d > 1e-9 && d < min {
            min = d;
            noise = 4.0 * f64::EPSILON * prev.abs().max(p.abs());
        }
        prev = p;
    }
    tick_of_gap(min, noise)
}

/// The tick the smallest gap `min` stands for, `noise` its rounding ([`infer_tick_size`]'s doc); 0.01
/// when there was no gap.
fn tick_of_gap(min: f64, noise: f64) -> f64 {
    if !min.is_finite() {
        return 0.01;
    }
    for denominator in (0..16).filter_map(vike_math::powers::power_of_ten) {
        let numerator = (min * denominator).round();
        if numerator >= 1.0 && (numerator / denominator - min).abs() <= noise {
            return numerator / denominator;
        }
    }
    min
}

/// Parse one side of a venue book (`[["px","qty"], …]`, each number a decimal STRING) into
/// [`L2BookLevel`]s (qty 0 = remove, per [`L2Book`]). A level whose price or size is not a string that
/// parses as `f64` — including a JSON NUMBER, which none of these venues sends — is skipped, and an
/// absent or non-array `side` is an empty side.
///
/// ONE shared copy, so every venue that spells its book this way decodes it the same way.
/// Each number is read through [`crate::json::str_f64`] (string-only), deliberately NOT
/// [`crate::json::json_number`]: that accepts a JSON number too, and swapping it in would change which
/// frames decode.
#[must_use]
pub fn parse_levels(side: Option<&Value>) -> Vec<L2BookLevel> {
    side.and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|level| {
                    let l = level.as_array()?;
                    Some(L2BookLevel { price: str_f64(l.first())?, qty: str_f64(l.get(1))? })
                })
                .collect()
        })
        .unwrap_or_default()
}

#[path = "depth_tests.rs"]
#[cfg(test)]
mod depth_tests;

/// Disclose a tick pump's link state onto the core's tick lane (the binance family's, bybit's and
/// okx's public market-data pumps, through [`FeedTickSender::link`]): the book stream's transport
/// `GapStart`/`Live` and its freshness `Stale`, under the pump's link word
/// (`vike_model::StreamWord::TickLink`). The word is informational for the dead-man's
/// windows, which key on `(venue, symbol)` and the word's SOURCE (`vike_venues::link_deadman::DeadManLinkSource`),
/// but it is what tells an operator reading an `on_feed_status` trace WHICH of a venue's sockets died:
/// this pump is not the DOM lane (label `"depth"`: `crates/vike-bridge-core/src/data_client/bus/client.rs`'s
/// `DataClientBusLane`, every pump venue on the one market-data engine).
///
/// ⚠ **This is the lane the connection-state dead-man actually hears** on a `vike-tradehub` CEX
/// start, and the reason it exists at all. That switch (`vike_execution::link_deadman::DeadManLinkConfig`, decision
/// `docs/decisions/0038-the-dead-man-observes-the-connection-not-silence.md`) is ON by default and
/// arms per venue, but a venue arms only where the START subscribed a lane that carries a
/// disconnect. A pump venue's only other emitter is the DOM depth feed
/// (`crates/vike-bridge-core/src/data_client/bus/client.rs`'s `DataClientBusLane` on the family's book stream, through a `DataClientSink`),
/// which that daemon does not subscribe — so before this call site existed, a default CEX daemon
/// built no switch at all, whatever the `policy` settings said.
///
/// No `DataClientSink` is involved and none is wanted: the pump writes onto a bare [`TickSender`], and
/// `vike_model::FeedStatus` is exactly what `vike_tradehub_core::CoreLaneSink` converts a sink-side
/// `StreamStatus` into anyway ([`StreamStatus::feed_status`] is the one map). A send failure is
/// `CoreGone` — the core thread has exited — and is dropped here: the pump's next tick push meets the
/// same and ends the pump's hold (`crates/vike-bridge-core/src/data_client/bus/client.rs`'s `DataClientBusTicks`).
pub fn disclose_link(ticks: &TickSender, venue: Venue, symbol: Symbol, event: StreamStatus) {
    let _ = ticks.stream_status(StreamStatusUpdate {
        venue,
        symbol,
        stream: vike_model::StreamWord::TickLink,
        status: event.feed_status(),
    });
}

/// One decoded top-of-book leaves a tick pump: stamped with the machine RECEIVE time, then sent.
///
/// The venues' quote decoders (binance-family `decode_book_ticker` and its typed scan, bybit's derived
/// L1, okx's `decode_bbo`) leave `local_timestamp` at the "not stamped" `0` because a decoder is pure; the
/// pump is the first place that knows when the frame arrived, so the stamp is here, as it is for the
/// trade lanes and for hyperliquid, deribit and oanda's quotes. Without it a quote carried no receive
/// time, so its feed latency (`local_timestamp - ts`) could not be measured. One `now_ms` read on the venue
/// thread per quote; nothing is added to `vike-core`'s fold. `Err` is `CoreGone`.
///
/// **The ONE rule for a quote with no venue time: it gets the receive time.** A decoder states the
/// venue's own time in `ts` when the frame carries one, else `0` (the raw binance spot `bookTicker`
/// states none at all). The core writes `quote.ts` onto its price board (the `Ingest::Quote` arm),
/// where a `0` reads as a price from 1970: an age-bounded read never trusts it, and a mark nothing
/// refreshed priced the symbol for ever (`crates/vike-execution/src/price_board.rs`'s
/// `PriceBoard::classify`). So a `ts <= 0` leaves as `local_timestamp`, on every venue, here once
/// ([`stamp_quote`], which a data client's lane applies too).
pub fn send_quote(
    ticks: &TickSender,
    venue: Venue,
    symbol: Symbol,
    mut quote: TickQuote,
) -> Result<(), vike_execution::CoreGone> {
    stamp_quote(&mut quote);
    ticks.quote(QuoteUpdate { venue, symbol, quote, lane: vike_execution::TickLaneNo::NONE })
}

/// The ONE receive stamp of a decoded quote: `local_timestamp` is now (the dual-timestamp capture), and a
/// quote with no venue time (`ts <= 0`) takes that same time ([`send_quote`]'s doc says why).
pub fn stamp_quote(quote: &mut TickQuote) {
    quote.local_timestamp = vike_model::now_ms();
    if quote.timestamp <= 0 {
        quote.timestamp = quote.local_timestamp;
    }
}

/// The bridge end of the feed-tick family: one tick feed's voice onto the core's tick lane (the
/// gatewayhub's feed-tick hub drains that lane): the tick pump's holder on the one market-data engine writes through
/// it (`crates/vike-bridge-core/src/data_client/bus/client.rs`'s `DataClientBusTicks`). Every push carries the
/// feed's venue and the symbol it was held for (the caller's spelling, whatever the wire calls it), typed once
/// when the pump is built, so no tick carries a name to free.
///
/// A tick push answers `CoreGone` when the lane's consumer has exited, and the holder ends its hold on it: its three
/// streams let go, nothing pushed after (`DataClientBusTicks`). A link disclosure that finds it gone is dropped
/// ([`disclose_link`]).
pub struct FeedTickSender {
    venue: Venue,
    symbol: Symbol,
    ticks: TickSender,
}

impl FeedTickSender {
    /// A pump over `ticks` for `(venue, symbol)`: the engine's tick-pump hold builds one; a test builds one over its own
    /// channel.
    pub fn new(venue: Venue, symbol: &str, ticks: TickSender) -> Self {
        Self { venue, symbol: Symbol::new(symbol), ticks }
    }

    /// A quote, through [`send_quote`] (the receive stamp and the one no-venue-time rule).
    ///
    /// # Errors
    /// `CoreGone`: the lane's consumer has exited.
    pub fn quote(&self, quote: TickQuote) -> Result<(), vike_execution::CoreGone> {
        send_quote(&self.ticks, self.venue, self.symbol, quote)
    }

    /// A trade print.
    ///
    /// # Errors
    /// `CoreGone`: the lane's consumer has exited.
    pub fn trade(&self, trade: TickTrade) -> Result<(), vike_execution::CoreGone> {
        let update = TradeUpdate {
            venue: self.venue,
            symbol: self.symbol,
            trade,
            lane: vike_execution::TickLaneNo::NONE,
        };
        self.ticks.trade(update)
    }

    /// The standing book: a refcount bump, never a deep copy (`vike_execution::BookUpdate`).
    ///
    /// # Errors
    /// `CoreGone`: the lane's consumer has exited.
    pub fn book(&self, book: &Arc<L2Book>) -> Result<(), vike_execution::CoreGone> {
        let update = BookUpdate {
            venue: self.venue,
            symbol: self.symbol,
            book: Arc::clone(book),
            lane: vike_execution::TickLaneNo::NONE,
        };
        self.ticks.book(update)
    }

    /// The driver's health word, as this pump's link state ([`disclose_link`]).
    pub fn link(&self, event: StreamStatus) {
        disclose_link(&self.ticks, self.venue, self.symbol, event);
    }
}
