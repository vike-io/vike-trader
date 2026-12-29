//! COLD: the history stepper's rare code: its assembly (`CoreStepper::new`), a series' number, its conversion and its
//! view (the filing itself, a pass over every bar, is the hot file's), the run's doors (once a run), the count run beside
//! another filed interval, a step read off its series (a halted core, an open moment), the armed deadline, the two
//! refusals, the reads off the fold and the run's end; and a DETAIL run's rare code, the core's own: its rows asked
//! again (`CoreThread::run_books`, `CoreThread::run_books_clear`) and the rest of its step that stopped being plain
//! (`CoreThread::book_moment_plain_rest`). Those are here, not beside `book_of_siblings` in
//! `crates/vike-core/src/runtime/cold/dispatch.rs` nor in `crates/vike-core/src/runtime/cold/moment.rs`: compiled
//! into either file's unit of each crate that names the core, they moved another run's layout (F0 2026-12-28:
//! `core 1000000` +0.10 instr/bar there, `sampled-core 100000 arms` +0.35 in `cold/moment.rs`; here both are flat).
//! The role's contract and its types: `crates/vike-core/src/history.rs`; its backtest path:
//! `crates/vike-core/src/runtime/hot/history.rs`.

use std::borrow::Cow;
use std::hash::BuildHasherDefault;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use arc_swap::ArcSwap;
use vike_execution::lanes::{MarketConflation, MarketConflationState};
use vike_execution::{CoreSnapshot, Engine, ExecutionClient};
use vike_marketdata::interval::bar_close;
use vike_marketdata::{Bar, BarSeriesShared, Symbol, WordHash};
use vike_model::SeriesKey;

use crate::history::{
    CoreRead, CoreRejection, CoreStepper, CountSeriesId, HistoryRejections, SeriesId, StepSink,
};
use crate::runtime::{
    CoreSeries, CoreThread, MomentBar, RARE_INTAKE_WORK, RARE_MOMENT_TAIL, RunBook, RunMember,
    assemble_core, prepare_engines,
};
use crate::{BarHistory, CoreConfig};

/// `crates/vike-core/src/runtime/hot/history.rs`'s `run_step` with each member's next bar read off its series
/// (`BarHistory::through_next`, the series in `series`), not the run's own position: while the core is halted (a panic
/// may have cut the last step short before a bar joined its series, which then folds again, as the next
/// `CoreStepper::moment` would) or a moment a message opened is open (its timeout may file a bar of its own). The same
/// answer and the same panics.
///
/// How often: once per step of a run of several series while the core is halted or a moment a message opened is open;
/// never on a usual run.
pub(in crate::runtime) fn run_step_read(
    members: &mut [RunMember],
    series: &indexmap::IndexMap<SeriesKey, CoreSeries, BuildHasherDefault<WordHash>>,
) -> Option<i64> {
    let mut close = None;
    let mut spent = 0;
    for m in members.iter_mut() {
        let s = &series[m.id];
        match m.history.through_next(&s.closed) {
            Some(open) => {
                let at = Some(bar_close(open, s.bar_ms));
                assert!(close.is_none() || at == close, "a moment's members close at one instant");
                close = at;
                // the history's last bar, now the series' next, borrowed from the run's hold of its source
                if let Some(bar) = s.closed.upcoming_in(m.source) {
                    m.bar = bar;
                }
            }
            None => spent += 1,
        }
    }
    assert!(spent == 0 || spent == members.len(), "a run's members' sources are spent together");
    close
}

/// `crates/vike-core/src/runtime/hot/history.rs`'s `run_step`'s check of a member whose next bar's open or width
/// differs from the first member's: it closes at the step's `close` all the same, or the run panics (a 5m bar and the
/// last 1m bar of its window may close together).
///
/// How often: once per member of a step whose open or width is not the first member's; never in a usual run (every
/// member one width, its bars at one open).
///
/// # Panics
/// When the member's bar, opening at `open` and `bar_ms` wide, does not close at `close`.
#[cold]
#[inline(never)]
pub(in crate::runtime) fn run_step_close_check(close: i64, open: i64, bar_ms: i64) {
    assert!(bar_close(open, bar_ms) == close, "a moment's members close at one instant");
}

/// `crates/vike-core/src/runtime/hot/history.rs`'s `run_step` past a member whose source is spent (counted here): the
/// members after it, `rest`, stepped as its own loop steps them while `close` (the first member's, `None` when that one
/// is the spent one) is checked, then the step's two panics in their order; `None` once all `len` members' sources are
/// spent (a run whose sources end together, at its end).
///
/// How often: at most once per run of several series (its sources' end); never in a usual run, whose count of steps
/// ends it first.
///
/// # Panics
/// As `run_step`.
#[cold]
#[inline(never)]
pub(in crate::runtime) fn run_step_spent(
    mut close: Option<i64>,
    rest: &mut [RunMember],
    len: usize,
) -> Option<i64> {
    let mut spent = 1;
    for m in rest.iter_mut() {
        match m.history.upcoming_in(m.source) {
            Some(next) => {
                let at = Some(bar_close(next.timestamp, m.bar_ms));
                assert!(close.is_none() || at == close, "a moment's members close at one instant");
                close = at;
                m.bar = next;
                m.history.step_on();
            }
            None => spent += 1,
        }
    }
    assert!(spent == len, "a run's members' sources are spent together");
    close
}

/// [`CoreStepper::count_series`]' times found out of order by its one pass: the panic of the first of its two rules
/// some bar breaks, in the rules' order (each bar closes at or after its open, then each opens at or after the close
/// before it). One of them fails: the pass checks exactly the two together.
///
/// How often: once, at a filing that panics; never in a run that files well.
#[cold]
#[inline(never)]
pub(in crate::runtime) fn count_times_out_of_order(bars: &[Bar], closes: &[i64]) {
    assert!(
        bars.iter().zip(closes).all(|(b, &close)| b.timestamp <= close),
        "a trade-count bar closes at or after its open"
    );
    let later: &[Bar] = bars.get(1..).unwrap_or_default();
    assert!(
        later.iter().zip(closes).all(|(next, &close)| close <= next.timestamp),
        "a trade-count bar opens at or after the close before it"
    );
}

impl<C: ExecutionClient> CoreStepper<C> {
    /// **The HISTORY RUN**: fold every bar left in the series `members` name, to their end, in ONE call, in the
    /// driver's order with no message (`crates/vike-core/src/history.rs`'s module doc): at each step the next bar of
    /// every member, all closing at one instant on any venue (the simulator's step: a strategy's leg on another venue
    /// folds in its moment, decision 0307 as amended 2026-12-13), as ONE moment at that close ([`Self::at`], then
    /// [`Self::moment`]'s fold), then [`Self::boundary`], then every deadline before the next step's close (at it,
    /// `boundary` again). A deadline after the last step's close is the caller's ([`Self::next_deadline`]), as is
    /// anything between the steps (a run folds no message).
    ///
    /// The same phases as [`Self::moment`] in the same order, under its panic guard (below); what the run takes once is
    /// its own: each member's source is held for the whole run and lent to every step in place (no refcount per bar),
    /// the members' rank order is resolved once (again only when the plan generation moved or a series was filed), each
    /// series' plan rows (its account, its book's place in the account's client, the mounts that hear it) are read by
    /// number from the run (asked again when the plan generation moved), and a step asks no re-close or stale rule (a
    /// source's bars strictly increase, `Self::series`). One member folds as a one-series moment
    /// (`CoreThread::fold_moment_one`'s phases). A run with a member another interval of its symbol is filed beside
    /// (`CoreSeries::siblings`) steps moment by moment instead, at each instant some member's next bar closes at
    /// ([`Self::run_book_moments`]): which bar its symbol's paper book takes is asked at each step (the one law over
    /// inputs the run holds, `CoreThread::book_bar`'s), as a series can fall silent mid-run. A step a
    /// panic cut short before its bar joined the series folds that bar again at the next step, at its own close, as the
    /// next [`Self::moment`] would; a run takes at most as many steps as its first member had bars left. A run steps at
    /// its OWN position in each source, reading the series' only while the core is halted or a moment a message opened
    /// is open (`run_step_read`); a debug build checks the position against the series at every step. A step whose
    /// rare-work word is zero (`CoreThread::run_owes`) folds on the PLAIN path (`CoreThread::fold_run_plain`,
    /// `CoreThread::fold_run_moment_plain`), and one that stayed plain is followed by no boundary and no deadline: the
    /// word read every gate of both as nothing, and a plain step moves none (a debug build asserts the word zero after
    /// it, and the trading-status check the boundary would have made). Such a step and the plain steps after it are ONE
    /// stretch under one panic guard: the next step joins while its own clock's fact (`CoreThread::run_owes_at`) is
    /// nothing and the run steps at its own position, and the guard's tail (the deliveries, the delivered log, the
    /// step's equity) runs once at the stretch's end, a plain step leaving it nothing.
    ///
    /// How often: once per run.
    ///
    /// # Panics
    /// When the members' next bars do not close at one instant, a member's source is spent while another's is not, a
    /// series is named twice, or a mount that hears a member decides on a series (a declared leg, its own) the run does
    /// not step (`CoreThread::refuse_run_sets`: the core's refusal at load, as a backtest refuses ragged series). A run
    /// whose member has another interval filed beside it steps by moments, one venue each ([`Self::moment`]), at each
    /// instant some member's next bar closes at: its members need not close together, nor end together.
    pub fn run(&mut self, members: &[SeriesId]) {
        self.run_sampled(members, &mut ());
    }

    /// [`Self::run`], `sink` told after EVERY step, at the step's close, what the core then reads ([`CoreRead`]): a
    /// plain step inside its stretch, right after its fold (it has no boundary), any other step after its boundary and
    /// before the deadlines that follow it. The same loop as [`Self::run`] (which is this with the sink `()`), so the
    /// plain path and every fold are the run's; the sink reads, and a step folds as it would unsampled.
    ///
    /// How often: once per run (a backtest's door).
    ///
    /// # Panics
    /// As [`Self::run`].
    pub fn run_sampled<S: StepSink<C>>(&mut self, members: &[SeriesId], sink: &mut S) {
        // a run's members all have a bar at every step, so a strategy whose set is made of members is complete at every
        // step and the run holds no step; a set naming a series the run does not step is refused here, once
        if !self.core.cold.set_slots.is_empty() {
            let ids: Vec<usize> = members.iter().map(|&SeriesId(id)| id).collect();
            self.core.refuse_run_sets(&ids);
        }
        match *members {
            [] => {}
            _ if members.iter().any(|&SeriesId(id)| self.core.hot.bars[id].siblings) => {
                self.run_book_moments(members, sink);
            }
            // a plan plain but for a `fill = "close"` hearer's tail steps on `run_one`'s `CLOSE` copy, chosen once: a plan
            // that changes mid-run is asked again by either copy's word
            [SeriesId(id)] => {
                let plan = self.core.run_plan(id);
                if plan.plain_one && !plan.plain {
                    self.run_one::<false, true, S>(id, &[], sink);
                } else {
                    self.run_one::<false, false, S>(id, &[], sink);
                }
            }
            _ => {
                // each member's source, held apart for the run: a step borrows its bars from it in place
                // (`RunMember::bar`)
                let sources: Vec<BarHistory> = members
                    .iter()
                    .map(|&SeriesId(id)| self.core.hot.bars[id].closed.clone())
                    .collect();
                // a core of several engines folds its plain moments on each member's own account
                // (`fold_run_moment_plain`'s `MULTI` copy); the engines are the run's for its whole length (a run folds
                // no message, so none joins)
                if self.core.hot.extra_engines.is_empty() {
                    self.run_moments::<false, S>(members, &sources, sink);
                } else {
                    self.run_moments::<true, S>(members, &sources, sink);
                }
            }
        }
    }

    /// **The TRADE-COUNT HISTORY RUN**: fold every bar left in the count series `series` ([`Self::count_series`]), to
    /// its end, in ONE call, as [`Self::count_moment`] bar by bar with the driver's order around it would (at each bar's
    /// close, the bar, [`Self::boundary`], every deadline before the next close): [`Self::run`] of one series, each step
    /// at its bar's own close (the handle's closes) and each law of the form "open + width" reading the bar's own width,
    /// decision 0315's law written at the three points `CoreThread::fold_count_bar` writes it. The same body as a time
    /// series' run, its plain path and its word ([`Self::run_one`]'s `COUNT` copy, which only this door builds: a time
    /// run's code holds none of it). A deadline after the last step's close is the caller's ([`Self::next_deadline`]).
    /// A count series another interval of its symbol is filed beside (`CoreSeries::siblings`; beside a TIME series it is
    /// input-only, `CoreThread::book_bar`) folds bar by bar ([`Self::count_run_moments`]), whose fold asks the rule.
    ///
    /// How often: once per trade-count run.
    ///
    /// # Panics
    /// As [`Self::run`] of one series.
    pub fn count_run(&mut self, series: &CountSeriesId) {
        if !self.core.hot.bars[series.id].siblings {
            self.run_one::<true, false, ()>(series.id, &series.closes, &mut ());
        } else {
            self.count_run_moments(series);
        }
    }

    /// [`Self::count_run`] of a count series another interval of its symbol is filed beside: [`Self::count_moment`] bar
    /// by bar in the run's order, at most as many steps as it had bars left.
    ///
    /// How often: once per count run beside another filed interval of its symbol, its loop every bar of that run; never
    /// on a usual run.
    #[cold]
    #[inline(never)]
    fn count_run_moments(&mut self, series: &CountSeriesId) {
        for _ in 0..self.core.hot.bars[series.id].closed.left() {
            let Some(&close) = series.closes.get(self.core.hot.bars[series.id].closed.len()) else {
                break;
            };
            self.at(close);
            self.count_moment(series);
            self.boundary();
            let Some(&next) = series.closes.get(self.core.hot.bars[series.id].closed.len()) else {
                break;
            };
            while let Some(due) = self.next_deadline().filter(|&due| due < next) {
                self.at(due);
                self.boundary();
            }
        }
    }

    /// [`Self::next_deadline`] while a timer is armed or a moment open.
    ///
    /// How often: once per step that did not stay plain, and per boundary of a caller stepping by hand, while a timer
    /// is armed or a moment is open; never while neither is.
    #[inline(never)]
    pub(in crate::runtime) fn next_deadline_armed(&self) -> Option<i64> {
        [self.core.cold.timers.next_deadline(), self.core.next_moment_deadline()]
            .into_iter()
            .flatten()
            .min()
    }
}

/// [`CoreStepper::count_moment`]'s refusal, out of line: the two `let`s' one tuple match kept the bar's `None` in a flag
/// and read the source's fields again after its clone, and `run_core`'s bar counter left its register (F0 2026-12-07:
/// `core-count --idle` +0.10 a trade).
///
/// How often: once, as the panic of a count door asked past its source's end; never in a run that ends well.
#[cold]
#[inline(never)]
pub(in crate::runtime) fn no_count_bar_left() -> ! {
    panic!("the stepped series has no bar left");
}

/// [`CoreStepper::at`]'s refusal, out of line: inline, its message's format held `now_ms` and `was` in stack slots on
/// every step of a loop that moves the clock (F0 2026-12-07: one or two instructions a step, a bar or a quote). The
/// same `assert!` `at` held inline, so the site stays what it was.
///
/// How often: once per clock move that goes back (its panic); never in a run that ends well.
#[cold]
#[inline(never)]
pub(in crate::runtime) fn clock_moved_back(now_ms: i64, was: i64) {
    assert!(now_ms >= was, "the history clock moves forward only: {now_ms} after {was}");
}

impl<C: ExecutionClient> CoreStepper<C> {
    /// Assemble the core over `engine` and `extras` (each with its seed cash, as `spawn_core_multi` takes them)
    /// under `config`, its history clock at `start_ms`. `config.clock` becomes the history clock and
    /// `config.recent_events_cap` 0, whatever the caller set.
    ///
    /// How often: once per history core (once a run).
    ///
    /// # Panics
    /// When `config` turns on something only a live node runs (the list in `crates/vike-core/src/history.rs`'s module
    /// doc).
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
            engine.registry.sessions().clone(),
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

    /// `key`'s number on this core's bar lane, to stamp on the closed bars [`Self::send`] folds (`BarUpdate::lane`), as
    /// a live feed's sink stamps the number its `BarSender::series_no` handed out: the same registry a spawned core's
    /// handle shares. It files nothing.
    ///
    /// How often: once per series a message-driven caller numbers.
    pub fn series_no(&mut self, key: SeriesKey) -> vike_execution::SeriesLaneNo {
        self.core.cold.bar_lanes.get_or_insert_with(Box::default).registry.number(key)
    }

    /// `key`'s number on this core's tick lane, to stamp on the quotes, trades and books [`Self::send`] folds
    /// (`QuoteUpdate::lane`), as a live feed's sink stamps the number its `TickSender::pair_no` handed out: the same
    /// registry a spawned core's handle shares. It files nothing.
    ///
    /// How often: once per pair a message-driven caller numbers.
    pub fn pair_no(&mut self, key: vike_model::InstrumentKey) -> vike_execution::TickLaneNo {
        self.core.tick_lanes().number(key)
    }

    /// **File a CONVERSION series** (decision 0243): the history of the pair that converts `series.quote_currency`
    /// into the account's money, which the run's moments rate from (`hot/dispatch.rs`'s `moment_intake_work`: each new
    /// close admitted at the moment's open, judged by the engine at its clock). What it rates is resolved here, once, to
    /// numbers: each engine whose account books one of `series.symbols` quoted in that currency (declared at assembly,
    /// `vike_execution::Account::declare_quoted`, before this call), with the symbol's interned handle. A series no
    /// engine books is not kept. A refused rate is read at the run's end ([`Self::quote_rate_refusals`]).
    ///
    /// How often: once per series, before the run.
    pub fn conversion(&mut self, series: vike_execution::ConversionSeries) {
        let mut rated = Vec::new();
        for at in 0..=self.core.hot.extra_engines.len() {
            let account = &self.core.engine(at).account;
            for name in &series.symbols {
                let symbol = Symbol::new(name);
                if account.quote_currency_of(symbol) == Some(series.quote_currency) {
                    rated.push((at, symbol));
                }
            }
        }
        if rated.is_empty() {
            return;
        }
        self.core.cold.conversions.push((series, rated, 0, i64::MIN, 0..0));
        // its moments owe intake work for the whole run (`moment_intake_work`'s recompute keeps it), but for a run's
        // segments every answer stands through (`CoreThread::run_intake_steps`)
        self.core.rare |= RARE_INTAKE_WORK;
    }

    /// **File a FUNDING SCHEDULE** (a backtest's `run.attach_funding`): `points`, the settlements of `symbol` in time
    /// order, each its rate and the venue's stored mark, charged as a paper engine's funding-rate lane charges a venue's
    /// (`runtime/cold/funding.rs`). Each engine that holds the symbol is told one settlement at a time, as a venue's feed
    /// tells its next, and books it when the history clock reaches it: at its timer, or at the first boundary after it
    /// when the clock passed it (one before the first step, several inside one wide bar), on the position the engine
    /// holds then, at the stored mark else its own, each settlement once. Charged only under
    /// `CoreConfig::charge_paper_funding`; a settlement still ahead at the run's end is the caller's
    /// ([`Self::next_deadline`]). While one is armed, every step of a run folds off its plain path (an armed timer is
    /// owed work).
    ///
    /// How often: once per funded symbol, before the run.
    #[cold]
    pub fn funding(&mut self, symbol: Symbol, points: Arc<Vec<vike_marketdata::FundingRatePoint>>) {
        for at in 0..=self.core.hot.extra_engines.len() {
            if self.core.engine(at).accepts_symbol_key(symbol) {
                self.core.cold.history_funding.push((at, symbol, Arc::clone(&points), 0));
            }
        }
        // each schedule told its first settlement, one the clock already passed booked now
        self.core.settle_due_funding(self.now.load(Ordering::Relaxed));
    }

    /// **File the CROSS-SECTION's order** a backtest's `run.decide = "simultaneous"` decides in: `order`, the run's
    /// instruments as its driver ranked them once (`vike_model::run_request::decide::DecideMode::cross_section_order`,
    /// by name). A series of an instrument in `order` ranks in a moment by its place there, beside the slot of the mount
    /// that hears it, in place of its place in that mount's list (`CoreThread::series_rank`), so a moment's fills at the
    /// open, its bars and its strategies' steps walk the instruments in that order and no permutation of the run's
    /// symbols moves one. An instrument `order` does not name keeps the slot rule, and an empty `order` is the slot rule
    /// (decision 0300). The ranks already resolved are resolved again.
    ///
    /// How often: once per backtest run under `run.decide = "simultaneous"`, before its run.
    #[cold]
    pub fn cross_section(&mut self, order: &[vike_model::InstrumentKey]) {
        self.core.cold.cross_section = order.into();
        self.core.hot.bar_audience.clear();
        self.core.cold.bar_rank.clear();
        self.core.move_plans();
    }

    /// [`Self::series`] over a VIEW of a loaded series (`vike_marketdata::BarSeriesShared`, the simulator's
    /// `StrategyEngine::new_shared` takes the same), so walk-forward windows and search points run on the core from
    /// ONE loaded series with no reload: a view of the whole series is filed in place (no bar copied), a narrower one
    /// as a copy of its bars made once, here (a core history is a prefix of its buffer, `BarHistory`). The checks, the
    /// stamp and the handle are [`Self::series`]'.
    ///
    /// How often: once per series, before the run.
    ///
    /// # Panics
    /// As [`Self::series`], and for a trade-count view ([`Self::count_series_view`] files one).
    pub fn series_view(&mut self, key: SeriesKey, view: BarSeriesShared) -> SeriesId {
        let (bars, closes) = view.into_buffers();
        assert!(closes.is_none(), "a trade-count view files through count_series_view");
        self.series(key, bars)
    }

    /// [`Self::count_series`] over a VIEW of a loaded trade-count series (`vike_marketdata::BarSeriesShared::counted`),
    /// its closes the view's: in place or copied once, as [`Self::series_view`] files a time view.
    ///
    /// How often: once per trade-count series, before the run.
    ///
    /// # Panics
    /// As [`Self::count_series`], and for a time view ([`Self::series_view`] files one).
    pub fn count_series_view(&mut self, key: SeriesKey, view: BarSeriesShared) -> CountSeriesId {
        let (bars, closes) = view.into_buffers();
        assert!(closes.is_some(), "a time view files through series_view");
        self.count_series(key, bars, closes.unwrap_or_default())
    }
}

impl<C: ExecutionClient> CoreStepper<C> {
    /// Why the core is in its safe state (a panic in the fold or a strategy), in the words a person reads; `None` while
    /// it is not.
    ///
    /// How often: once at a run's end (a caller may ask after any step).
    pub fn fault(&self) -> Option<String> {
        self.core.cold.fault.as_ref().map(ToString::to_string)
    }

    /// The engine at routing index `index` (0 = `new`'s `engine`, then `extras` in order).
    ///
    /// How often: at a run's end; a caller may ask it after any step (a sampling sink reads through
    /// `CoreRead::engine`).
    pub fn engine(&self, index: usize) -> &Engine<C> {
        self.core.engine(index)
    }

    /// Mount slot `mount`'s closed-trade ledger (0 = `CoreConfig::strategy`, then `CoreConfig::extra_mounts` in
    /// order): every round trip of the fills delivered to it, booked before the mount heard each fill
    /// (`CoreHot::mount_closed`, decision 0271 item 8), and its open lots. `None` before the mount's first fill.
    ///
    /// How often: once per mount at a run's end.
    ///
    /// # Panics
    /// When no mount has slot `mount`.
    pub fn closed_ledger(&self, mount: usize) -> Option<&vike_trade_ledger::TradeClosedLedger> {
        CoreRead { core: &self.core }.closed_ledger(mount)
    }

    /// What mount slot `mount`'s strategy says its hooks failed with so far (`vike_model::Strategy::failures`, slots as
    /// [`Self::closed_ledger`]), for a backtest's record. `None` when no mount has the slot, or its strategy left it (a
    /// panic, decision 0302).
    ///
    /// How often: once per mount at a run's end.
    pub fn failures(&self, mount: usize) -> Option<vike_model::StrategyFailures> {
        self.core
            .hot
            .mounts
            .get(mount)?
            .as_ref()
            .map(|m| vike_model::Strategy::failures(&*m.strategy))
    }

    /// The newest orders a venue REJECTED so far, in delivery order ([`CoreRejection`]), as many as the denials the
    /// core keeps, for a backtest record's dropped orders. Only a history core keeps them (`new` arms the list; a live
    /// core's is off).
    ///
    /// How often: once at a run's end.
    pub fn rejections(&self) -> &[CoreRejection] {
        self.core.cold.history_rejections.as_ref().map_or(&[], |r| r.kept.as_slice())
    }

    /// How many orders a venue REJECTED so far, those [`Self::rejections`] no longer holds included.
    ///
    /// How often: once at a run's end.
    pub fn rejections_total(&self) -> u64 {
        self.core.cold.history_rejections.as_ref().map_or(0, |r| r.total)
    }

    /// Each rate of a conversion series ([`Self::conversion`]) an engine REFUSED so far, in the order offered: the open
    /// of the moment it was offered at, the symbol it would have rated and the engine's word
    /// (`vike_execution::Engine::admit_quote_rate`: `quote-rate-jump`, `quote-rate-stale`, ...). A run whose list is
    /// not empty booked some moment at a rate other than its series', and is refused. How often: once a run, at its
    /// end.
    pub fn quote_rate_refusals(&self) -> &[(i64, Symbol, &'static str)] {
        &self.core.cold.quote_rate_refusals
    }

    /// **End every mount as the simulator ends a run**: each mount that heard `on_start` and was not stopped hears
    /// `on_stop` at the history clock, over its own broker, its orders drained as any hook's, under [`Self::send`]'s
    /// panic guard, then [`Self::boundary`]; a failure it raises is in [`Self::failures`]. Called once, after the run's
    /// last step and before reading the run (a live core's teardown tells no strategy).
    ///
    /// Answers the orders no bar is left to fill that an engine still holds live, each beside the stop's time, as a
    /// backtest's record lists them: DROPPED, each one's size what is left of it, its weight unknown (NaN). First
    /// every market order placed before the stop (one placed on a bars-only book's last bar waits for a next open that
    /// never comes; a `fill = "close"` mount's met that bar's close),
    /// `vike_model::RefusalBacktestOrder::NoBarLeftToFill`; then every order live after the stop that was not before,
    /// `vike_model::RefusalBacktestOrder::PlacedAfterLastMoment` (a bracket an `on_stop` placed is its entry and each
    /// held child, a row each). A limit or stop resting from before the stop is an open order, not one of them. Cold:
    /// once a run, out of every run loop's line.
    /// shortcut: only an engine's registry is read, so an order the core holds itself (an emulated or held one, or a
    /// rebalance's request waiting for its boundary) that an `on_stop` placed is not listed; read those stores too
    /// when a strategy's `on_stop` places one.
    ///
    /// How often: once per run, at its end.
    #[cold]
    #[inline(never)]
    pub fn stop_mounts(&mut self) -> Vec<(i64, vike_model::OrderDrop)> {
        let now = self.now.load(Ordering::Relaxed);
        let engines = 1 + self.core.hot.extra_engines.len();
        // what rests before the stop, each by its engine and key, sorted for the search below
        let mut resting = Vec::new();
        for e in 0..engines {
            let registry = &self.core.engine(e).registry;
            let keys = registry.live_positions().filter_map(|at| registry.key_at(at));
            resting.extend(keys.map(|key| (e, key)));
        }
        resting.sort_unstable();
        self.core.fold_guarded(|core| {
            core.stamp_clock_at(now);
            core.stop_mounts_at_end(now);
        });
        self.core.boundary_with(false);
        let after = vike_model::RefusalBacktestOrder::PlacedAfterLastMoment.error_code();
        let no_bar = vike_model::RefusalBacktestOrder::NoBarLeftToFill.error_code();
        let (mut dropped, mut placed_after) = (Vec::new(), Vec::new());
        for e in 0..engines {
            let registry = &self.core.engine(e).registry;
            for at in registry.live_positions() {
                let (Some(key), Some(order)) = (registry.key_at(at), registry.figures_at(at))
                else {
                    continue;
                };
                let rested = resting.binary_search(&(e, key)).is_ok();
                let (into, reason) = match order.request.order_type {
                    _ if !rested => (&mut placed_after, after),
                    vike_model::OrderType::Market => (&mut dropped, no_bar),
                    // its remainder rests as a limit once a first fill priced it
                    vike_model::OrderType::MarketToLimit if order.filled_qty == 0.0 => {
                        (&mut dropped, no_bar)
                    }
                    _ => continue,
                };
                let listed = vike_model::OrderDrop {
                    symbol: order.request.symbol,
                    reason: vike_errors::KeptError::from(reason),
                    size: order.request.qty - order.filled_qty,
                    weight: f64::NAN,
                };
                into.push((now, listed));
            }
        }
        dropped.append(&mut placed_after);
        dropped
    }

    /// End the run as the live core ends (the last fold, the client detach) and publish once: the snapshot.
    ///
    /// How often: once per run, at its end.
    pub fn finish(mut self) -> Arc<CoreSnapshot> {
        self.core.teardown();
        self.core.cold.snapshot.load_full()
    }
}

impl<C: ExecutionClient> CoreThread<C> {
    /// **A DETAIL RUN's rows asked again** (`crate::history::CoreStepper::run` beside another interval of a member's
    /// symbol, `CoreStepper::run_book_moments`): its members put in rank order again ([`Self::rank_run`]), each plan the
    /// generation moved past asked again ([`Self::run_plan`]), and each member's book row made, index for index
    /// ([`RunBook`]: its rank as its symbol's book and every other series of its symbol with one,
    /// `vike_fills::main_series::book_rank`, each with its place among the members when it is one). `true` when every
    /// plan lets a step take the plain path and no strategy's set holds a step (`CoreCold::set_slots`,
    /// `CoreCold::held_steps`: such a step is the moment door's, `CoreThread::fold_moment_held`).
    ///
    /// How often: once per detail run at its first step, and again after the plan generation moved or a series was
    /// filed.
    #[cold]
    #[inline(never)]
    pub(crate) fn run_books(&mut self, run: &mut [RunMember], books: &mut Vec<RunBook>) -> bool {
        use vike_fills::main_series::{BookSeries, book_rank};
        self.rank_run(run);
        for m in run.iter_mut() {
            if m.plan.at != self.hot.plan_gen {
                m.plan = self.run_plan(m.id);
            }
        }
        let series = self.hot.bars.as_slice();
        let run = &*run;
        books.clear();
        books.extend(run.iter().map(|m| {
            let Some((own_key, own)) = series.get_index(m.id) else {
                return RunBook { rank: None, others: Box::default() };
            };
            // a series no other interval of its symbol is filed beside is its own book (`book_bar`)
            let rank = own.siblings.then(|| book_rank(own_key.interval, own.bar_ms)).flatten();
            if rank.is_none() {
                return RunBook { rank, others: Box::default() };
            }
            let others = series.iter().enumerate().filter_map(|(j, (key, s))| {
                if j == m.id || s.key != own.key {
                    return None;
                }
                let rank = book_rank(key.interval, s.bar_ms)?;
                let row = BookSeries {
                    place: j,
                    rank,
                    bar_ms: s.bar_ms,
                    last_open: None,
                    here: false,
                    took: 0,
                };
                Some((row, run.iter().position(|r| r.id == j)))
            });
            RunBook { rank, others: others.collect() }
        }));
        run.iter().all(|m| m.plan.plain)
            && self.cold.set_slots.is_empty()
            && self.cold.held_steps.is_empty()
    }

    /// Whether no symbol of a detail run's members has its paper book moved: no series ranked below a member's
    /// (`vike_fills::main_series::book_of` reads what such a series judged to, `BookSeries::took`) judged in a shorter
    /// one's place (its cell is clear; [`book_of_siblings`](super::dispatch::book_of_siblings) alone writes it). While one has, each step is the moment
    /// door's, whose fold asks the law with what it judged to and keeps what it says.
    ///
    /// How often: once per detail run at its first step, again after its rows were asked again ([`Self::run_books`]),
    /// and after each of its steps that was not plain.
    #[cold]
    #[inline(never)]
    pub(crate) fn run_books_clear(&self, run: &[RunMember], books: &[RunBook]) -> bool {
        let cells = &self.cold.moment_series;
        run.iter().zip(books).all(|(m, book)| {
            book.rank.is_none_or(|rank| {
                book.others.iter().all(|(s, _)| {
                    (s.rank, s.place) < (rank, m.id) || cells.get(s.place).is_none_or(|c| c.2 == 0)
                })
            })
        })
    }

    /// The rest of a [`Self::fold_book_moment_plain`] step that stopped being plain, the moment's fold
    /// ([`Self::fold_moment`]) from where it stopped: after the bar of its `q`-th member `here[q]` made a fill at the open
    /// (`hearer` `None`: the fills folded and delivered, each later bar that judges at the open, as P1 folds them, then P2
    /// to P7, [`Self::fold_moment_after_open`]), or after the strategy of that member's `hearer`-th hearer buffered
    /// something (that step's end, then P6 on from there on the moment's shared equity, as [`Self::fold_moment`] steps,
    /// and P7). ONE function both call, as [`Self::run_moment_plain_rest`] is the several-series run's.
    ///
    /// How often: once per plain step of a detail run that stopped being plain (about twice per order: the step that
    /// placed it, the open that filled it).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn book_moment_plain_rest(
        &mut self,
        run: &mut [RunMember],
        here: &[(usize, Result<(), usize>)],
        q: usize,
        hearer: Option<usize>,
    ) {
        let Some(k) = hearer else {
            self.pump_client_as(vike_model::FillMode::NextOpen);
            self.dispatch_applied_fills();
            for &(p, book) in &here[q + 1..] {
                if book.is_ok() {
                    let m = &mut run[p];
                    self.run_fill_at_open(m.id, m.bar, &mut m.plan);
                }
            }
            // a moment's members are one venue's (`gather`)
            let venue = run[here[q].0].key.venue;
            let mut bars = self.book_moment_bars(run, here);
            self.fold_moment_after_open(&mut bars, true, venue);
            return;
        };
        // P6's equity cache from here, as the moment's: each step values the account as the plain steps' one equity did
        self.moment_equity_open();
        let m = &run[here[q].0];
        let step = crate::runtime::strategy_drive::SeriesBar {
            id: m.id,
            symbol: m.key.symbol,
            bar: m.bar,
            history: &m.history,
        };
        self.end_plain_step_rare::<false>(m.plan.hearers[k].slot, &step);
        for (n, &(p, _)) in here[q..].iter().enumerate() {
            let m = &run[p];
            let from = if n == 0 { k + 1 } else { 0 };
            self.run_steps::<true>(m.id, m.key.symbol, m.bar, &m.history, &m.plan, from);
        }
        // P7
        if self.rare & RARE_MOMENT_TAIL != 0 {
            let bars = self.book_moment_bars(run, here);
            self.moment_tail(&bars);
        }
        self.hot.moment_equity_on = false;
    }

    /// A detail run's step members `here` as the moment door hands a moment's ([`MomentBar`]: each appending, its bar
    /// borrowed from the run's hold of its source), each with the width P7 stamps its close fills by: its own bar
    /// length where its bar judges, else [`Self::book_width`]'s, as [`Self::fold_moment`]'s P1 finds them.
    ///
    /// How often: once per step of a detail run that stopped being plain at its open, or with a close held.
    fn book_moment_bars<'s>(
        &self,
        run: &'s [RunMember],
        here: &[(usize, Result<(), usize>)],
    ) -> Vec<MomentBar<'s>> {
        let mut bars: Vec<MomentBar<'s>> = here
            .iter()
            .map(|&(p, _)| {
                let m = &run[p];
                MomentBar {
                    id: m.id,
                    bar: Some(Cow::Borrowed(m.bar)),
                    sides: None,
                    appends: true,
                    copied: true,
                    symbol: m.key.symbol,
                    history: None,
                    book_ms: m.bar_ms,
                }
            })
            .collect();
        for (k, &(_, book)) in here.iter().enumerate() {
            if let Err(book) = book {
                bars[k].book_ms = self.book_width(&bars, k, book);
            }
        }
        bars
    }
}
