//! HOT: runs on every message and quote a caller folds one at a time (`CoreStepper::send`, `CoreStepper::quote`); no split without an F0.
//! The history stepper's setup and doors: its assembly, the one-message and one-quote folds, and the series it files.

use std::sync::Mutex;
use std::sync::atomic::AtomicU64;

use super::*;
use arc_swap::ArcSwap;
use vike_execution::lanes::{MarketConflation, MarketConflationState};
use vike_execution::{CoreSnapshot, Engine, Ingest};
use vike_marketdata::BarSeriesShared;

use crate::CoreConfig;
use crate::runtime::{assemble_core, prepare_engines};

impl<C: ExecutionClient> CoreStepper<C> {
    /// Assemble the core over `engine` and `extras` (each with its seed cash, as `spawn_core_multi` takes them)
    /// under `config`, its history clock at `start_ms`. `config.clock` becomes the history clock and
    /// `config.recent_events_cap` 0, whatever the caller set.
    ///
    /// # Panics
    /// When `config` turns on something only a live node runs (the module doc's list).
    pub fn new(
        mut engine: Engine<C>,
        mut extras: Vec<(f64, Engine<C>)>,
        mut config: CoreConfig,
        start_ms: i64,
    ) -> Self {
        assert!(config.journal.is_none(), "a history core writes no journal");
        assert!(
            config.submit_ack_timeout.is_none()
                && config.deadman.is_none()
                && config.link_deadman.is_none()
                && config.inflight_confirm.is_none(),
            "a history core runs no live watchdog (stuck order, dead-man, link dead-man, in-flight confirm)"
        );
        assert!(
            config.gtd_sweep.is_none(),
            "a history core runs no GTD sweep: the paper book expires a GTD order on its bar clock"
        );
        assert!(
            config.state_dir.is_none()
                && config.state_save.is_none()
                && config.order_owners.is_none(),
            "a history core writes no state file"
        );
        assert!(
            !config.readiness_gate
                && config.equity_sample.is_none()
                && config.portfolio_snapshot_interval.is_none(),
            "a history core runs no readiness gate, equity sampler or portfolio snapshot"
        );
        let now = Arc::new(AtomicI64::new(start_ms));
        let clock = Arc::clone(&now);
        config.clock = Box::new(move || clock.load(Ordering::Relaxed));
        config.recent_events_cap = 0;
        prepare_engines(&mut engine, &mut extras, &config);
        // Each finished order is freed, its id with it, at the tail of the dispatch that saw it end (set BEFORE
        // `assemble_core`, which reads it for the core's linger of 0; `OrderRegistry::free_finished`): a run of history
        // keeps its live orders, not all.
        engine.registry.free_finished();
        // The fills a book that mints each trade id once emits skip the trade-id ledgers, which exist to drop a
        // venue's redelivery (`Engine::trust_own_book_trade_ids`); every other source's fill still meets them.
        engine.trust_own_book_trade_ids();
        for (_, extra) in &mut extras {
            extra.registry.free_finished();
            extra.trust_own_book_trade_ids();
        }
        let market = Arc::new(MarketConflation {
            state: Mutex::new(MarketConflationState::default()),
            drops: AtomicU64::new(0),
        });
        let snapshot = Arc::new(ArcSwap::from_pointee(CoreSnapshot::empty(
            engine.venue.word(),
            &engine.symbol,
        )));
        let mut core =
            assemble_core(engine, extras, config, market, snapshot, Arc::new(AtomicU64::new(0)));
        // the ring is off, so nothing reads the delivery log but the cancel record (`EventBus::drop_folded_events`)
        core.hot.bus.drop_folded_events();
        // the run's record lists its newest rejected orders and counts them all (`Self::rejections`); a live core keeps none
        core.cold.history_rejections = Some(HistoryRejections::default());
        // a step plan reads it (`CoreThread::closes_on_paper`: a history engine's `fill = "close"` mounts fill at the
        // close), so a plan made before it is made again
        core.move_plans();
        core.arm_start_timers();
        CoreStepper { core, now, members: Vec::new() }
    }

    /// Fold one message as the live core folds one it dequeued. A `Command::Shutdown` folds nothing:
    /// [`Self::finish`] ends the run.
    pub fn send(&mut self, msg: Ingest) {
        let _ = self.core.handle(msg);
    }

    /// `key`'s number on this core's bar lane, to stamp on the closed bars [`Self::send`] folds (`BarUpdate::lane`),
    /// as a live feed's sink stamps the number its `BarSender::series_no` handed out: the same registry a spawned
    /// core's handle shares. Asked once per series; it files nothing.
    pub fn series_no(&mut self, key: SeriesKey) -> vike_execution::SeriesLaneNo {
        self.core.cold.bar_lanes.get_or_insert_with(Box::default).registry.number(key)
    }

    /// `key`'s number on this core's tick lane, to stamp on the quotes, trades and books [`Self::send`] folds
    /// (`QuoteUpdate::lane`), as a live feed's sink stamps the number its `TickSender::pair_no` handed out: the same
    /// registry a spawned core's handle shares. Asked once per pair; it files nothing.
    pub fn pair_no(&mut self, key: vike_model::InstrumentKey) -> vike_execution::TickLaneNo {
        self.core.tick_lanes().number(key)
    }

    /// Fold one QUOTE of `(venue, symbol)` as the live core folds an `Ingest::Quote` (`CoreThread::fold_quote`, under
    /// [`Self::send`]'s panic guard, the clock [`Self::at`] set), with no message built: the caller's quote is read
    /// where it lies and no name is copied or freed, the names typed once by the caller as a series' key is. What
    /// [`Self::send`] would add for it is a history core's no-op: no journal, no dead-man (both refused at
    /// [`Self::new`]); an `on_dequeued` hook hears messages, and this door builds none.
    pub fn quote(&mut self, venue: Venue, symbol: Symbol, quote: &TickQuote) {
        // the history clock, read here as `config.clock` (`new`) would read it, as `moment` reads it
        let now = self.now.load(Ordering::Relaxed);
        self.core.fold_guarded(|core| {
            core.stamp_clock_at(now);
            // no number: the last row hit is asked first, as a one-pair run's every quote finds it
            core.fold_quote(core.hot.tick_row_last, venue, symbol, quote);
        });
    }

    /// File the bar series `key` over `bars`, its whole history, read in place: the series' handle for
    /// [`Self::moment`]. The caller types the key where its names entered (`vike_model::SeriesKey::from_words` for text).
    /// No bar is copied, and the core holds no copy of its own (the snapshot [`Self::finish`] publishes shares
    /// `bars` too, once every bar is folded). A bar naming no symbol is stamped with the key's symbol first, as the
    /// live fold stamps a message's bar: in place when `bars` is the caller's alone, on a copy when it is shared.
    ///
    /// # Panics
    /// When the core already holds a series under that key, or the bars' open times do not strictly increase
    /// (a bar of the source folds as an append, never as a re-close or a stale replay).
    pub fn series(&mut self, key: SeriesKey, mut bars: Arc<Vec<Bar>>) -> SeriesId {
        const ORDER: &str = "a stepped series' bars open at strictly increasing times";
        // the series' symbol, which `series_id` files the series under (`CoreSeries::key`)
        let stamp = key.instrument.symbol;
        if let Some(own) = Arc::get_mut(&mut bars) {
            // the caller's alone: the order checked and the symbol stamped in ONE pass over the bars (a pass each cost
            // 7 and 5 instr a bar)
            if let Some((first, rest)) = own.split_first_mut() {
                first.symbol.get_or_insert(stamp);
                let mut open = first.timestamp;
                for b in rest {
                    assert!(open < b.timestamp, "{ORDER}");
                    open = b.timestamp;
                    b.symbol.get_or_insert(stamp);
                }
            }
        } else {
            assert!(bars.windows(2).all(|w| w[0].timestamp < w[1].timestamp), "{ORDER}");
            if bars.iter().any(|b| b.symbol.is_none()) {
                Arc::make_mut(&mut bars).iter_mut().for_each(|b| {
                    b.symbol.get_or_insert(stamp);
                });
            }
        }
        assert!(!self.core.hot.bars.contains_key(&key), "the series {key:?} is already filed");
        let id = self.core.series_id(key);
        debug_assert_eq!(
            self.core.hot.bars[id].key.symbol, stamp,
            "a series is filed under its key's symbol"
        );
        self.core.hot.bars[id].closed = BarHistory::over(bars);
        SeriesId(id)
    }

    /// [`Self::series`] over a VIEW of a loaded series (`vike_marketdata::BarSeriesShared`, the simulator's
    /// `StrategyEngine::new_shared` takes the same), so walk-forward windows and search points run on the core from
    /// ONE loaded series with no reload: a view of the whole series is filed in place (no bar copied), a narrower one
    /// as a copy of its bars made once, here (a core history is a prefix of its buffer, `BarHistory`). The checks, the
    /// stamp and the handle are [`Self::series`]'.
    ///
    /// # Panics
    /// As [`Self::series`], and for a trade-count view ([`Self::count_series_view`] files one).
    pub fn series_view(&mut self, key: SeriesKey, view: BarSeriesShared) -> SeriesId {
        let (bars, closes) = view.into_buffers();
        assert!(closes.is_none(), "a trade-count view files through count_series_view");
        self.series(key, bars)
    }

    /// File the TRADE-COUNT series `key` (`"60t"`, decision 0315) over `bars` and, index for index, their `closes`
    /// (each bar's last trade's time, as `vike_marketdata::TradeCountFold` makes them), read in place as
    /// [`Self::series`] reads its bars: the series' handle for [`Self::count_run`] and [`Self::count_moment`]. Its
    /// interval names no width, so the core files it with none (each bar a moment alone), and each bar's own width (its
    /// close less its open) is what its fold reads. The filing is [`Self::series`]'s, spelled again rather than shared: a helper both call is one more
    /// function in the time door's binary, which moved its codegen (F0, 2026-12-01).
    ///
    /// # Panics
    /// When the core already holds a series under that key, the two lengths differ, a bar closes before it opens, or a
    /// bar opens before the bar before it closed (a count bar's trades all come after the last one's). Several bars may
    /// open in one millisecond (a burst): each folds as a bar of its own.
    pub fn count_series(
        &mut self,
        key: SeriesKey,
        mut bars: Arc<Vec<Bar>>,
        closes: Arc<Vec<i64>>,
    ) -> CountSeriesId {
        assert_eq!(bars.len(), closes.len(), "one close per trade-count bar");
        // ONE pass over the times in their order, open₀ ≤ close₀ ≤ open₁ ≤ close₁ …, a bar that names no symbol stamped
        // with the series' (`key`'s, the one the filing keeps) on the way; out of order, the two rules' own panics
        // (`count_times_out_of_order`). Three passes cost 19 instructions a filed bar (callgrind, `core-count`).
        let stamp = key.instrument.symbol;
        let mut prev = i64::MIN;
        let mut in_order = true;
        if bars.iter().any(|b| b.symbol.is_none()) {
            for (b, &close) in Arc::make_mut(&mut bars).iter_mut().zip(closes.iter()) {
                in_order &= prev <= b.timestamp && b.timestamp <= close;
                prev = close;
                if b.symbol.is_none() {
                    b.symbol = Some(stamp);
                }
            }
        } else {
            for (b, &close) in bars.iter().zip(closes.iter()) {
                in_order &= prev <= b.timestamp && b.timestamp <= close;
                prev = close;
            }
        }
        if !in_order {
            count_times_out_of_order(&bars, &closes);
        }
        assert!(!self.core.hot.bars.contains_key(&key), "the series {key:?} is already filed");
        let id = self.core.series_id(key);
        debug_assert_eq!(self.core.hot.bars[id].key.symbol, stamp, "the filed series' symbol");
        self.core.hot.bars[id].closed = BarHistory::over(bars);
        CountSeriesId { id, closes }
    }

    /// [`Self::count_series`] over a VIEW of a loaded trade-count series (`vike_marketdata::BarSeriesShared::counted`),
    /// its closes the view's: in place or copied once, as [`Self::series_view`] files a time view.
    ///
    /// # Panics
    /// As [`Self::count_series`], and for a time view ([`Self::series_view`] files one).
    pub fn count_series_view(&mut self, key: SeriesKey, view: BarSeriesShared) -> CountSeriesId {
        let (bars, closes) = view.into_buffers();
        assert!(closes.is_some(), "a time view files through series_view");
        self.count_series(key, bars, closes.unwrap_or_default())
    }
}
