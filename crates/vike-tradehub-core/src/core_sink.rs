//! `CoreLaneSink` — the venue-agnostic [`vike_data::DataClientSink`] → core-ingest-lane bridge,
//! single-sited here (next to `spawn_core`) so every mount adapter forwards live market data onto
//! the core the SAME way instead of re-implementing the verb→lane mapping.
//!
//! It maps each sink verb onto the concrete producer lane the core drains: bar seed/close/fill onto the
//! lossless `BarSender`, forming-bar/bar-close-tick/mark onto the conflating `MarketSender`
//! (`bar_close_tick` → `publish_bar_close`, `mark_tick` → `publish` — separate slot maps, so the
//! two never conflate each other away; the runtime files them into the `PriceBoard` bar-close vs
//! mark slots respectively), quote/trade/book/stream-status/funding onto the lossless `TickSender`.
//! `l2_snapshot`/`book_update` keep the trait's default no-op — the DOM book store and the
//! raw-recordable book are GUI/recorder concerns the core doesn't carry.
//!
//! Consumers (the duplication this removes): `vike-tradehub-core`'s strategy-mount adapters (vike-run's
//! until docs/decisions/0098) wrap it. ⚠ This named `vike_app_core::CoreSinkAdapter` as the first
//! consumer until 2026-10-09: nothing constructed that adapter after the desktop lost its local
//! core, it was deleted, and the GUI links no vike-core at all now (docs/decisions/0115). Because it forwards
//! `stream_status`, any mount built on it gives a mounted strategy's `on_feed_status` hook the
//! transition (the gap the hand-rolled run adapters had).
//!
//! Send-error policy (mirrors the pre-extraction `CoreSinkAdapter`): the lossless
//! `seed`/`close`/`quote`/`trade`/`book`/`stream_status` sends only fail with `CoreGone` (the
//! th-core thread has exited); the conflating `MarketSender` sends are wait-free and infallible. A
//! feed thread has no channel back to its owner to request a stop, so on `CoreGone` this sink can't
//! stop the feed — it logs ONE `tracing::warn!` for its whole lifetime (guarded by `Once`) rather
//! than one per dropped message. In practice near-unreachable: mounts stop every feed BEFORE
//! `core.shutdown_and_join()`, so a live feed should never observe `CoreGone`. NOT in the hot fold.
//!
//! # The delay label (decision 0140): forwarded, and announced once
//!
//! `data_delay` goes onto the lossless tick lane as `Ingest::DataDelay`, where the core files it per
//! mount (the strategy reads it through `OrderBroker::data_delay`) and in the table the submit path
//! stamps `OrderRequest::data_delay` from. Beside the forward, this sink writes the mount's ONE
//! informational line per stream that is not real-time, naming the venue, the symbol and the label
//! (`DelayAnnouncer`), so nobody mistakes a 15-minute-old stock quote for a live one in the log; the
//! fold logs nothing per message (its one line is per ORDER, at the submit stamp). The label is
//! information, never a gate: nothing here or in the core refuses, holds or delays anything.
//! `data_delay` arrives only when a stream's label CHANGES, so the lock the announcer takes is off
//! every per-message path.
//!
//! # A closed bar carries its quote sides (decision 0285)
//!
//! A venue's candle is a path of TRADES (a CEX kline, the hyperliquid, deribit and alpaca candles) or of
//! MIDS (OANDA's, IG's), so the paper book, which fills on closed bars, would fill a market buy at a
//! print or the mid where the venue charges the ask (the owner, 2026-11-16: "paper fills like the
//! real venue, never at the mid"). So this sink folds every two-sided quote of a series it has seen
//! (a seed, a forming or a closed bar names it) into the bid's and the ask's path over that series'
//! windows ([`QuoteSidePaths`]), and a closed bar goes onto the bar lane with the sides of ITS window
//! (`BarUpdate::sides`), which the core hands to the paper book and to its armed conditionals' bar check on
//! ANY account, live included (`fire_conditionals_on_bar`: a sell arm on the bid's path, a buy arm on the
//! ask's), so the fold is not a paper-only cost a non-paper sink may skip. A series whose quotes never
//! came, or whose interval has no fixed width (`1w`), closes with none: nothing is guessed. The fold
//! runs on the feed's thread, one uncontended lock per quote; the bar's own path is untouched.
//!
//! # A trade-count bar carries its close
//!
//! A `<n>t` series (decision 0315) is folded by the datahub from the trades its recorder takes and reaches this sink
//! through the count verbs (`DataClientSink::seed_count_bars`, `DataClientSink::close_count_bar`), each bar's close
//! beside it. They go onto the bar lane as `Ingest::CountBarSeed` and `Ingest::CountBarClose`, the core's own count
//! arms, never as a time seed or bar (whose law reads the series' width). A count
//! series folds no quote sides: it has no fixed window, and the backtest's count bars carry none.
//!
//! # A tick and a bar come typed (the live market lane's producer)
//!
//! A bar comes TYPED, its series' `vike_model::SeriesKey` built once per subscription by its producer (the seam's
//! bar verbs take the key), so this sink builds no key per bar and the core's bar lane hashes and compares no text.
//! Every series this sink sees (a seed, a forming, a closed or a count bar names it) gets a row of `SeriesTable` that
//! keeps the series' NUMBER on the core's bar lane (`vike_execution::BarSender::series_no`, asked once, when the row is
//! made), and each closed bar of the series carries it (`BarUpdate::lane`), so the core finds the series by index and
//! hashes no key per bar either (`vike_core`'s `CoreThread::bar_series_id`); per bar this sink makes only the row
//! lookup it made before.
//! A quote, a trade, a book, a mark, a candle close and a top of book come typed too, under the
//! `vike_model::InstrumentKey` their producer holds (the stream receiver types a key's names once, when the key is
//! bound), so a tick reaches the core with no name to read or free and the core's mark drain reads no word. The quote
//! sides' series are found BY NUMBER: a series is indexed when it is first seen (`SeriesTable`), and a quote reaches
//! its instrument's series through the typed key, never by comparing names. The same row keeps the pair's NUMBER on
//! the core's tick lane (`vike_execution::TickSender::pair_no`, asked at the pair's first tick), and each quote, trade
//! and book carries it (`QuoteUpdate::lane`), so the core reads the pair's tick row by index and hashes no names per
//! tick (`vike_core`'s `CoreThread::tick_row`); a quote takes it from the lookup it made before, a trade and a book
//! make that one lookup for it. A funding rate comes under its key too; a
//! stream's status and delay label still name theirs as text, typed here once per call (`instrument_key_of`, a venue
//! word no build knows dropped), so all of them reach the core's lane typed and its ingest parses none.

use std::collections::{HashMap, HashSet};
use std::hash::BuildHasherDefault;
use std::sync::{Mutex, Once, PoisonError};

use vike_data::DataClientSink;
use vike_data::live::instrument_key_of;
use vike_execution::{
    BarSeed, BarSender, BarUpdate, BookUpdate, DataDelayUpdate, FundingRateUpdate, MarketSender,
    MarketTick, QuoteUpdate, SeriesLaneNo, StreamStatusUpdate, TickLaneNo, TickSender, TradeUpdate,
};
use vike_marketdata::interval::BarInterval;
use vike_marketdata::{Bar, BarSides, FundingRate, L2Book, TickQuote, TickTrade, WordHash};
use vike_model::{InstrumentKey, SeriesKey, StreamDelay, StreamStatus, StreamWord};

/// **The bid's and the ask's path over each window of one bar series**, folded from quotes as they
/// come (decision 0285). Windows are `offset + k·step` in event time (`offset` a bar start of the
/// series, so a venue whose day starts at 17:00 New York is cut where its candles are). A window's
/// path OPENS at the quote standing when it began (the last quote of an earlier window), then takes
/// every quote stamped inside it; a quote stamped before the window being folded joins it (the
/// consolidator's out-of-order rule). A quote with a side that is not a finite price above zero is
/// skipped. O(1) per quote, no allocation.
pub(crate) struct QuoteSidePaths {
    step: i64,
    offset: i64,
    /// the window being folded: its start, the bid's and the ask's `[open, high, low, close]`
    current: Option<(i64, [f64; 4], [f64; 4])>,
    /// the last window a later quote closed
    closed: Option<(i64, [f64; 4], [f64; 4])>,
}

impl QuoteSidePaths {
    /// Windows `step_ms` wide (floored at 1), one of them starting at `bar_start`.
    pub(crate) fn new(step_ms: i64, bar_start: i64) -> Self {
        let step = step_ms.max(1);
        QuoteSidePaths { step, offset: bar_start.rem_euclid(step), current: None, closed: None }
    }

    /// Re-cut the windows on `bar_start` when the series moved its boundary (a daylight-saving day
    /// of a venue that cuts its days in New York time): what was folded on the old cut is dropped.
    pub(crate) fn realign(&mut self, bar_start: i64) {
        let offset = bar_start.rem_euclid(self.step);
        if offset != self.offset {
            *self = QuoteSidePaths::new(self.step, bar_start);
        }
    }

    /// Fold one quote.
    pub(crate) fn on_quote(&mut self, ts: i64, bid: f64, ask: f64) {
        if !(bid.is_finite() && ask.is_finite() && bid > 0.0 && ask > 0.0) {
            return;
        }
        let start = ts - (ts - self.offset).rem_euclid(self.step);
        let extend = |path: &mut [f64; 4], px: f64| {
            path[1] = path[1].max(px);
            path[2] = path[2].min(px);
            path[3] = px;
        };
        // a later window opens at the quote that stood when it began (the first one at this quote)
        let (standing_bid, standing_ask) = match &mut self.current {
            Some((current, b, a)) if start <= *current => {
                extend(b, bid);
                extend(a, ask);
                return;
            }
            Some((_, b, a)) => (b[3], a[3]),
            None => (bid, ask),
        };
        let (mut b, mut a) = ([standing_bid; 4], [standing_ask; 4]);
        extend(&mut b, bid);
        extend(&mut a, ask);
        self.closed = self.current.replace((start, b, a));
    }

    /// The sides of the window starting at `start`, each stamped `stamp`: the window's own paths, or
    /// the quote that stood through a window no quote moved; `None` before the first quote, or for a
    /// window older than the last one closed. ⚠ Both producers stamp them with the window's START,
    /// whatever the bar beside them carries (a venue candle its start, the tick synthesizer its end): the
    /// paper book reads a `fill = "close"` fill's END off it (`vike_paper`'s `fill_at_close`).
    pub(crate) fn sides(&self, start: i64, stamp: i64) -> Option<BarSides> {
        let still = |b: &[f64; 4], a: &[f64; 4]| ([b[3]; 4], [a[3]; 4]);
        let (current, cb, ca) = self.current.as_ref()?;
        let (bid, ask) = if *current == start {
            (*cb, *ca)
        } else if *current < start {
            still(cb, ca)
        } else {
            match &self.closed {
                Some((closed, b, a)) if *closed == start => (*b, *a),
                Some((closed, b, a)) if *closed < start => still(b, a),
                _ => return None,
            }
        };
        let bar =
            |[open, high, low, close]: [f64; 4]| Bar::ohlcv(stamp, open, high, low, close, 0.0);
        Some(BarSides { bid: bar(bid), ask: bar(ask) })
    }
}

/// One bar series a [`CoreLaneSink`] has seen: its number on the core's bar lane and its quote sides.
struct SeriesSides {
    interval: BarInterval,
    /// the series' number on the core's bar lane, stamped on each of its closed bars (the module doc)
    lane: SeriesLaneNo,
    /// `None` for an interval with no fixed width (`1w`, a trade count), which folds no quotes
    paths: Option<QuoteSidePaths>,
}

/// The bar series a [`CoreLaneSink`] has seen, BY NUMBER: each series' row at its index, and one row per instrument
/// under its typed key ([`PairRow`]: the indices of its series, one per interval, and its number on the core's tick
/// lane), hashed by the key's numbers (the venue's byte and the symbol's stored hash), so a quote reaches its series
/// without reading a name, and a tick leaves with its pair's number from the same lookup.
#[derive(Default)]
struct SeriesTable {
    sides: Vec<SeriesSides>,
    of: HashMap<InstrumentKey, PairRow, BuildHasherDefault<WordHash>>,
}

/// One instrument's row of a [`SeriesTable`].
#[derive(Default)]
struct PairRow {
    /// the instrument's series, by their index in [`SeriesTable::sides`]
    series: Vec<usize>,
    /// the pair's number on the core's tick lane, stamped on each of its quotes, trades and books (the module doc);
    /// asked at its first tick (`TickSender::pair_no`), `TickLaneNo::NONE` before
    tick: TickLaneNo,
}

impl SeriesTable {
    /// `key`'s row of `of` (a [`SeriesTable::of`], borrowed apart from its `sides`), made on first sight, with its
    /// number on the core's tick lane asked of `ticks` once.
    fn pair_in<'a>(
        of: &'a mut HashMap<InstrumentKey, PairRow, BuildHasherDefault<WordHash>>,
        ticks: &TickSender,
        key: InstrumentKey,
    ) -> &'a mut PairRow {
        let row = of.entry(key).or_default();
        if row.tick == TickLaneNo::NONE {
            row.tick = ticks.pair_no(key);
        }
        row
    }
}

/// Forwards a venue feed's [`DataClientSink`] verbs onto the core's ingest lanes. Construct once per
/// mount from the core's senders and hand it (or an adapter wrapping it) to the feed.
pub struct CoreLaneSink {
    bars: BarSender,
    market: MarketSender,
    ticks: TickSender,
    /// the one informational line per stream that is not real-time (module doc)
    delays: DelayAnnouncer,
    /// fires at most once per sink lifetime — see the module doc's send-error policy
    core_gone_warned: Once,
    /// every bar series this sink has seen and its quote sides (the module doc's last section)
    series: Mutex<SeriesTable>,
}

impl CoreLaneSink {
    /// Build over a spawned core's lanes (typically `handle.bar_sender()` /
    /// `handle.market_sender()` / `handle.tick_sender()`).
    pub fn new(bars: BarSender, market: MarketSender, ticks: TickSender) -> Self {
        CoreLaneSink {
            bars,
            market,
            ticks,
            delays: DelayAnnouncer::default(),
            core_gone_warned: Once::new(),
            series: Mutex::new(SeriesTable::default()),
        }
    }

    /// Note a bar of the series `key` starting at `bar_start`: the series' quotes are folded from now on, its
    /// windows cut on that start; then its number on the core's bar lane and `f` on its paths (`None` for an interval
    /// with no width, which folds nothing). The series is found by its typed key (the module doc's last section); its
    /// number (`BarSender::series_no`) and its interval's width (`BarInterval::step_ms`) are asked only when the
    /// series is first seen.
    fn with_series<T>(
        &self,
        key: SeriesKey,
        bar_start: i64,
        f: impl FnOnce(&QuoteSidePaths) -> Option<T>,
    ) -> (SeriesLaneNo, Option<T>) {
        let mut guard = self.series.lock().unwrap_or_else(PoisonError::into_inner);
        let table = &mut *guard;
        let SeriesKey { instrument, interval } = key;
        let seen = table.of.get(&instrument).and_then(|of| {
            of.series.iter().copied().find(|&i| table.sides[i].interval == interval)
        });
        let i = match seen {
            Some(i) => {
                if let Some(paths) = &mut table.sides[i].paths {
                    paths.realign(bar_start);
                }
                i
            }
            None => {
                let paths = interval.step_ms().map(|step| QuoteSidePaths::new(step, bar_start));
                let lane = self.bars.series_no(key);
                table.sides.push(SeriesSides { interval, lane, paths });
                let i = table.sides.len() - 1;
                table.of.entry(instrument).or_default().series.push(i);
                i
            }
        };
        let row = &table.sides[i];
        (row.lane, row.paths.as_ref().and_then(f))
    }

    /// `key`'s number on the core's tick lane, to stamp on its trade or book: its row's, asked once per pair
    /// ([`SeriesTable::pair_in`]).
    fn tick_no(&self, key: InstrumentKey) -> TickLaneNo {
        let mut guard = self.series.lock().unwrap_or_else(PoisonError::into_inner);
        SeriesTable::pair_in(&mut guard.of, &self.ticks, key).tick
    }

    /// Log the core-gone condition exactly once per sink lifetime (see module doc).
    fn warn_core_gone_once(&self) {
        self.core_gone_warned.call_once(|| {
            tracing::warn!(
                "CoreLaneSink: th-core ingest channel closed; further bar seed/close and \
                 quote/trade/book/stream-status sends from live feeds will be silently dropped \
                 until the feed is stopped"
            );
        });
    }
}

impl DataClientSink for CoreLaneSink {
    fn seed_bars(&self, key: SeriesKey, bars: Vec<Bar>) {
        if let Some(last) = bars.last() {
            self.with_series(key, last.timestamp, |_| None::<()>);
        }
        let SeriesKey { instrument, interval } = key;
        let seed = BarSeed { venue: instrument.venue, symbol: instrument.symbol, interval, bars };
        if self.bars.seed(seed).is_err() {
            self.warn_core_gone_once();
        }
    }

    // A TRADE-COUNT series (decision 0315, the module doc's "A trade-count bar"): its close rides beside the bar to the
    // core's count arm, and it folds no quote sides (a count bar has no fixed window; the backtest's have none either).
    fn seed_count_bars(&self, key: SeriesKey, bars: Vec<Bar>, closes: Vec<i64>) {
        let SeriesKey { instrument, interval } = key;
        let seed = BarSeed { venue: instrument.venue, symbol: instrument.symbol, interval, bars };
        if self.bars.seed_count(seed, closes).is_err() {
            self.warn_core_gone_once();
        }
    }

    fn close_count_bar(&self, key: SeriesKey, bar: Bar, close_ms: i64) {
        let (lane, _) = self.with_series(key, bar.timestamp, |_| None::<()>);
        let SeriesKey { instrument, interval } = key;
        let (venue, symbol) = (instrument.venue, instrument.symbol);
        let update = BarUpdate { venue, symbol, interval, bar, sides: None, lane };
        if self.bars.close_count(update, close_ms).is_err() {
            self.warn_core_gone_once();
        }
    }

    fn close_bar(&self, key: SeriesKey, bar: Bar) {
        // a venue's bar is stamped with its window's START: the sides are that window's
        let start = bar.timestamp;
        let (lane, sides) = self.with_series(key, start, |paths| paths.sides(start, start));
        let update = BarUpdate {
            venue: key.instrument.venue,
            symbol: key.instrument.symbol,
            interval: key.interval,
            bar,
            sides: sides.map(Box::new),
            lane,
        };
        if self.bars.close(update).is_err() {
            self.warn_core_gone_once();
        }
    }

    // A fill's windows passed while its feed was down: no quote of them was folded, so it carries no sides.
    fn fill_bars(&self, key: SeriesKey, bars: Vec<Bar>) {
        let SeriesKey { instrument, interval } = key;
        let fill = BarSeed { venue: instrument.venue, symbol: instrument.symbol, interval, bars };
        if self.bars.fill(fill).is_err() {
            self.warn_core_gone_once();
        }
    }

    fn forming_bar(&self, key: SeriesKey, bar: Bar) {
        self.with_series(key, bar.timestamp, |_| None::<()>);
        self.market.publish_forming(key, bar);
    }

    fn mark_tick(&self, key: InstrumentKey, px: f64, ts: i64) {
        self.market.publish(MarketTick { key, price: px, timestamp: ts });
    }

    fn top_of_book_tick(&self, key: InstrumentKey, bid: f64, ask: f64, ts: i64) {
        self.market.publish_top(key, bid, ask, ts);
    }

    fn bar_close_tick(&self, key: InstrumentKey, px: f64, ts: i64) {
        // The candle-close twin of `mark_tick` — its own conflation slot, so a real-mark stream
        // and a kline feed on the same symbol never overwrite each other. Downstream the runtime
        // files it as `Account.set_mark` + `PriceBoard::set_bar_close` (mark-slot semantics).
        self.market.publish_bar_close(MarketTick { key, price: px, timestamp: ts });
    }

    fn quote(&self, key: InstrumentKey, quote: TickQuote) {
        // the instrument's row, ONE lookup: its series' quote sides, and the pair's number the quote carries
        let lane = {
            let mut guard = self.series.lock().unwrap_or_else(PoisonError::into_inner);
            let SeriesTable { sides, of } = &mut *guard;
            let row = SeriesTable::pair_in(of, &self.ticks, key);
            for &i in &row.series {
                if let Some(paths) = &mut sides[i].paths {
                    paths.on_quote(quote.timestamp, quote.bid, quote.ask);
                }
            }
            row.tick
        };
        let update = QuoteUpdate { venue: key.venue, symbol: key.symbol, quote, lane };
        if self.ticks.quote(update).is_err() {
            self.warn_core_gone_once();
        }
    }

    fn trade(&self, key: InstrumentKey, trade: TickTrade) {
        let lane = self.tick_no(key);
        let update = TradeUpdate { venue: key.venue, symbol: key.symbol, trade, lane };
        if self.ticks.trade(update).is_err() {
            self.warn_core_gone_once();
        }
    }

    fn book(&self, key: InstrumentKey, book: std::sync::Arc<L2Book>) {
        let lane = self.tick_no(key);
        let update = BookUpdate { venue: key.venue, symbol: key.symbol, book, lane };
        if self.ticks.book(update).is_err() {
            self.warn_core_gone_once();
        }
    }

    fn stream_status(&self, venue: &str, symbol: &str, stream: StreamWord, status: StreamStatus) {
        // Project the transition onto the strategy-facing state through the ONE map
        // (`StreamStatus::feed_status`) and forward it onto the tick lane, where the runtime
        // dispatches it to any strategy mounted on this (venue, symbol) — the `on_feed_status` wiring.
        let Some(InstrumentKey { venue, symbol }) = instrument_key_of(venue, symbol) else {
            return;
        };
        let update = StreamStatusUpdate { venue, symbol, stream, status: status.feed_status() };
        if self.ticks.stream_status(update).is_err() {
            self.warn_core_gone_once();
        }
    }

    fn data_delay(&self, venue: &str, symbol: &str, stream: StreamWord, delay: StreamDelay) {
        // Announced once per not-real-time stream (module doc), then forwarded to the core.
        self.delays.note(venue, symbol, stream, delay);
        let Some(InstrumentKey { venue, symbol }) = instrument_key_of(venue, symbol) else {
            return;
        };
        let update = DataDelayUpdate { venue, symbol, stream, delay };
        if self.ticks.data_delay(update).is_err() {
            self.warn_core_gone_once();
        }
    }

    fn funding(&self, key: InstrumentKey, funding: FundingRate) {
        // The venue's public funding rate onto the tick lane: the core books a PAPER engine's funding
        // from it (`Ingest::FundingRate`); a live engine ignores it.
        let update = FundingRateUpdate { venue: key.venue, symbol: key.symbol, funding };
        if self.ticks.funding_rate(update).is_err() {
            self.warn_core_gone_once();
        }
    }
}

/// The mount's ONE informational line per stream whose data is not real-time (decision 0140): the
/// first `Delayed`/`Frozen` label a `(venue, symbol, stream)` reports logs one `info!` naming the
/// symbol; every later label of that stream, and every `RealTime` one, logs nothing. It remembers a
/// stream for the sink's lifetime, so a stream that flips between delayed and real-time still logs
/// once. Called only on a label CHANGE (`DataClientSink::data_delay`'s contract), never per message.
#[derive(Default)]
pub(crate) struct DelayAnnouncer {
    announced: Mutex<HashSet<String>>,
}

impl DelayAnnouncer {
    /// Note one label; `true` iff this call logged the stream's one line.
    pub(crate) fn note(
        &self,
        venue: &str,
        symbol: &str,
        stream: StreamWord,
        delay: StreamDelay,
    ) -> bool {
        if delay.is_real_time() {
            return false;
        }
        let key = format!("{venue}\u{1f}{symbol}\u{1f}{stream}");
        let first = self.announced.lock().unwrap_or_else(PoisonError::into_inner).insert(key);
        if first {
            let lag_ms = match delay {
                StreamDelay::Delayed { lag_ms } => lag_ms,
                StreamDelay::RealTime | StreamDelay::Frozen => None,
            };
            tracing::info!(
                venue,
                symbol,
                %stream,
                delay = delay.word(),
                ?lag_ms,
                "{venue} {symbol} {stream}: market data is {} (the account's entitlement); \
                 orders may still be priced off it",
                delay.word()
            );
        }
        first
    }
}

#[path = "core_sink_tests.rs"]
#[cfg(test)]
mod core_sink_tests;
