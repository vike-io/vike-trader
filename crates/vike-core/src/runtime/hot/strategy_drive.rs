//! HOT: the strategy drive's backtest path: a moment's phases the folds call (`moment_mark`, `run_mark`,
//! `moment_account_checks`, `moment_steps`), the bar step (`step_mount_heard`, a history run's plain step,
//! `step_heard_plain`, and a declared hearer's, `step_heard_plain_declared`) with its strategy call
//! (`bar_step_call!`), the end of a step that buffered (`end_plain_step_rare`, `end_bar_step_rare`,
//! `end_step_drain`, its drain `drain_step_buffered`, `park_mount_broker`), the slot broker's readiness test
//! (`ready_mount_broker`), a trade-count bar's width, the core clock, the kept step equity and the open of a moment's
//! shared equity (`moment_equity_open`). The role's contract
//! and its types: `crates/vike-core/src/runtime/strategy_drive.rs`; its rare code:
//! `crates/vike-core/src/runtime/cold/strategy_drive.rs`.

use super::*;
use crate::runtime::plans::StepHearer;
use crate::runtime::strategy_drive::broker_drain::DrainVenue;
use crate::runtime::strategy_drive::{
    MountBroker, PLAIN_ASKED, PLAIN_MOMENT, PLAIN_WRITTEN, SeriesBar, StepEquity, StepEquityShared,
    StepLegQuotes,
};

/// Drop what a hook buffered and its drain left (a not-yet-priced mount's discarded output, the rows a drain does not
/// take, `park_mount_broker`) and clear the broker's field (`LiveBrokerState::clear_buffers`): out of line, as a quiet
/// step never comes here. How often: once a hook that buffered something its drain left; no `#[cold]`, which cost
/// every trading row about one instruction an order (F0 2026-12-24).
#[inline(never)]
fn drop_buffered(b: &mut LiveBrokerState) {
    b.clear_buffers();
}

/// Whether a slot broker's closed-trade ledger `held` is the slot's ledger `now` (one `Arc`, or none on both).
///
/// How often: once per step broker parked back after a drain (`park_mount_broker`: a step or a delivery whose hook
/// buffered something) and once per slot broker refreshed (`refresh_slot_broker`); a debug build also asks it in each
/// step's readiness assert.
pub(in crate::runtime) fn same_ledger(
    held: &Option<Arc<vike_trade_ledger::TradeClosedLedger>>,
    now: &Option<Arc<vike_trade_ledger::TradeClosedLedger>>,
) -> bool {
    match (held, now) {
        (Some(held), Some(now)) => Arc::ptr_eq(held, now),
        (None, None) => true,
        _ => false,
    }
}

/// **A bar step's strategy call**, ONE text for the two step bodies, [`CoreThread::step_mount_heard`] and a history
/// run's plain step ([`CoreThread::step_heard_plain`]), expanded in each, so what a step writes, lends and asks of its
/// strategy is the same in both and neither pays a frame for it: mount slot `$slot`'s mount and step broker borrowed
/// in their cells (`$mount`, `$broker`, the slot's entries of `CoreHot::mounts` and `CoreHot::mount_brokers`, which the
/// plain step looked up once for its readiness; apart from `$engine`, the `&` engine the strategy reads, the mount's
/// own) under the slot's hold (`broker/slot.rs`'s `SlotHold`: an unwind out of the strategy's call empties the slot,
/// decision 0302), the per-step figures written (the close, the index, the open; the equity the lane's quotes value
/// when asked), `on_bar` past warmup over the series' closed `$bar`, its `$symbol` and its `$history`, each read where
/// its caller holds it (a [`SeriesBar`]'s fields; a history run's plain step reads its member's or its run's own, so it
/// builds no [`SeriesBar`]) (the warmup the slot's broker keeps, asked before the step, [`CoreThread::ask_warmup`]:
/// `$warmup`, `Some` when the caller read it with its readiness, so the step tests it once, else `None` and read here),
/// the hold let go. `None` when the slot holds no mount or no broker; else whether the step was quiet (it buffered
/// nothing and read no input: `drain_broker`'s quiet answer, read in place). `$lane` is the step's (`broker/slot.rs`'s
/// `StepLane`):
/// `Bar` with `$equity` written (`Some`: a plain moment's one valuation, on an account that holds no position),
/// `BarAsked` with its equity valued when asked (the step's own, [`StepEquity`], or a plain moment's one, kept by the
/// engine for the moment: `Engine::moment_equity`), or `DeclaredBar`, a declared mount's with its legs' quotes too
/// ([`StepLegQuotes`]: on a plain moment, [`CoreThread::step_heard_plain_declared`], and on the rare step); or
/// `BarWarm`, a live mount's warm bar, as `BarAsked` (`cold/warm_start.rs`'s `step_mount_warm`, an expansion out of
/// every fold).
/// `$ledgers` is every slot's ledger (`CoreHot::mount_attribution`), whose `$slot` entry the step's position reads: a
/// strategy sees only its own share (`StepReads::ledgers`).
macro_rules! bar_step_call {
    ($mount:expr, $broker:expr, $engine:ident, $cold:ident, $slot:expr, $equity:expr, $bar:expr, $symbol:expr, $history:expr, $lane:expr, $warmup:expr, $ledgers:expr) => {{
        let mount_slot: usize = $slot;
        let (bar, symbol, history): (&Bar, vike_marketdata::Symbol, &BarHistory) =
            ($bar, $symbol, $history);
        let hold = crate::runtime::broker::slot::SlotHold { mount: $mount, broker: $broker };
        let stepped = match (hold.mount.as_deref_mut(), hold.broker.as_deref_mut()) {
            (Some(mount), Some(mb)) => {
                let index = history.last_index();
                let b = &mut *mb.broker;
                let lane: crate::runtime::broker::slot::StepLane<'_> = $lane;
                let ledgers: &Vec<vike_execution::MountAttribution> = $ledgers;
                if let Some(equity) = $equity {
                    b.equity = equity;
                }
                b.price = bar.close;
                b.index = index;
                // the OPEN; its strategy's `now()` reads the close (`LiveBroker::now`), and its drain runs at the
                // core's clock, which is that close (`CoreThread::drain_step_buffered`'s doc)
                b.now = bar.timestamp;
                // the delay label is the slot's copy, taken when a new label moved the copies (`ready_mount_broker`)
                debug_assert_eq!(
                    b.data_delay, $cold.mount_delays[mount_slot],
                    "slot {mount_slot}'s delay label"
                );
                // The position, its average (the mount's share), the contract value and the quote rate are read when
                // the strategy asks (`StepReads`); a debug build also writes them here, and
                // every answer on demand is asserted equal to its field. The grid is the slot's copy
                // (`refresh_mount_trading`): a debug build asserts it is still the engine's, so a grid writer
                // that moved no copy (`grid_moved`) fails here.
                // NOT the equity: a debug build valuing it here left `b.equity` right where a release build leaves the
                // last lane's, so a read of the field passed in debug and failed in release
                // (`two_accounts_on_one_series_each_hear_bars_and_ticks_against_their_own_book`)
                if cfg!(debug_assertions) {
                    let share = &ledgers[mount_slot];
                    let (position, average) =
                        crate::runtime::broker::slot::StepReads::share_on(lane, symbol, share);
                    debug_assert_eq!(b.slot, mount_slot, "slot {mount_slot}'s step broker names its slot");
                    b.set_position(position, average);
                    let value_key = ($engine.account.values_epoch(), symbol);
                    if mb.value_seen != Some(value_key) {
                        b.set_contract_value($engine.account.base_value_of_key(symbol));
                        mb.value_seen = Some(value_key);
                    }
                    b.set_quote_rate($engine.account.quote_rate_of(symbol));
                    let own = vike_marketdata::Symbol::new(&mount.symbol);
                    debug_assert_eq!(
                        b.grid().map(f64::to_bits),
                        crate::runtime::broker::slot::grid_limits(&$engine.gate.limits, || own)
                            .map(f64::to_bits),
                        "slot {mount_slot}'s kept grid moved with no `grid_moved`"
                    );
                }
                // the strategy's warmup, kept by the broker: both bodies asked it before the step, out of its line
                // (`CoreThread::ask_warmup`), so that line calls nothing but the strategy's `on_bar`; the plain step
                // hands in the figure its readiness read
                let warmup: Option<usize> = $warmup.or(mb.warmup);
                debug_assert!(mb.warmup.is_some(), "a bar step asks its strategy's warmup first");
                debug_assert_eq!(warmup, mb.warmup, "slot {mount_slot}'s warmup, as its step read it");
                #[cfg(debug_assertions)]
                let lent = b.ids;
                if warmup.is_some_and(|warmup| index >= warmup) {
                    let reads = crate::runtime::broker::slot::StepReads {
                        account: &$engine.account,
                        limits: &$engine.gate.limits,
                        symbol,
                        ledgers,
                        lane,
                        history: Some(history),
                    };
                    // the state the step wrote above (`b`), its box not read again
                    let mut broker = LiveBroker::stepping(&mut *b, reads);
                    #[cfg(debug_assertions)]
                    broker.debug_check_step_reads();
                    mount.strategy.on_bar(&mut broker, bar);
                }
                // `drain_broker`'s quiet answer, read in place: a step that buffered nothing and read no input
                let b = &mut *mb.broker;
                #[cfg(debug_assertions)]
                b.debug_check_buffered(lent);
                let quiet = b.inputs.is_none() && !b.buffers_anything();
                // a step its drain takes keeps the equity it was lent (`drain_opening`): one valued on demand is
                // written now, the answer the strategy had if it asked (no valuation), else NaN, which the drain values
                // (`broker_equity`, under a moment's cache)
                if !quiet
                    && let crate::runtime::broker::slot::StepLane::BarAsked(q)
                    | crate::runtime::broker::slot::StepLane::DeclaredBar(q, _) = lane
                {
                    b.equity = q.asked_equity().unwrap_or(f64::NAN);
                }
                Some(quiet)
            }
            // checked by the caller (the slot's mount) and made by it (its broker, `ready_mount_broker`)
            _ => None,
        };
        // The strategy returned: the slot keeps its mount and its broker (the rare end takes a broker to drain out of
        // the slot: a hook the drain reaches may take the slot's).
        std::mem::forget(hold);
        stepped
    }};
}
// a live mount's warm step expands the same text (`crates/vike-core/src/runtime/cold/warm_start.rs`'s `step_mount_warm`)
pub(in crate::runtime) use bar_step_call;

impl<C: ExecutionClient> CoreThread<C> {
    /// Mount `slot`'s own step broker brought up to date IN ITS SLOT ([`CoreHot::mount_brokers`]; made at the
    /// slot's first step after a mount change), for a step or a delivery to borrow there: the slot's copies taken again
    /// when a writer moved them since (`mount_trading_gen`). The closed-trade ledger is no read here (step A1): every
    /// writer of the slot's ledger lends the parked broker the new one (`MountBroker::lend_ledger`: a booking, a broker
    /// back from a drain) or moves `mount_trading_gen` (a restore), and a debug build asserts the parked broker's is the
    /// slot's. The slot's id counter (decision 0313) is the step broker's own between steps: its drain writes it back,
    /// and a write by anything else moves `mount_trading_gen`, so a quiet step copies nothing.
    ///
    /// `inline(always)`: every step asks it, its rare half out of line (`refresh_slot_broker`: a new broker, copies a
    /// writer moved); in line it only compares one number, so the step that asks it carries no `Arc` clone or drop. F0
    /// 2026-12-08, unmarked with the 12 other bar-fold phase marks: core-msg +91/bar, folio 100 full +4279/step.
    ///
    /// How often: once per bar step off the plain path ([`Self::step_mount_heard_as`]), once per tick step
    /// (`step_mount_on_tick_as`, `tick_step_plain`) and once per delivery to a slot (`deliver_to_slot_as`): one
    /// generation compare each. A history run's plain step reads the same test in its own line.
    #[inline(always)]
    pub(in crate::runtime) fn ready_mount_broker(&mut self, slot: usize) {
        let current = Some(self.hot.mount_trading_gen);
        let ready = match self.hot.mount_brokers.get(slot) {
            Some(Some(mb)) => mb.trading_seen == current,
            _ => false,
        };
        debug_assert!(
            !ready
                || self.hot.mount_brokers[slot].as_ref().is_some_and(|mb| {
                    same_ledger(&mb.broker.closed_trades, &self.hot.mount_closed[slot])
                }),
            "slot {slot}'s closed-trade ledger was replaced with no writer lending it to the slot's broker again"
        );
        if !ready {
            self.refresh_slot_broker(slot);
        }
    }

    /// Write `width` as the bar length of every mount slot whose own series is `id`, a TRADE-COUNT series (decision
    /// 0315): the slot's [`CoreHot::mount_bar_ms`] and its parked bar-step broker's (`LiveBrokerState::bar_ms`), so
    /// every "open + width" law a time bar reads off its interval reads the count bar's own width
    /// ([`CoreThread::fold_count_bar`], and the live count arm between bars). Not a planned fact: a mount change writes
    /// the table anew from the interval (`rebuild_mount_numbers`), and the next count bar writes it again. The slot
    /// written when it was the only one and the slot table named it ([`CoreHot::mount_series`]), else `None`: what
    /// the fold writes its later widths by ([`Self::count_width_again`]).
    ///
    /// How often: once per trade-count bar the count fold folds (`fold_count_bar`: the history stepper's count door,
    /// `crate::history::CoreStepper::count_moment`, and a live count bar's close) and at a live count series' updates
    /// and seed (`count_bar_close`, `count_bar_seed`); never for a time-bar series.
    pub(crate) fn count_width(&mut self, id: usize, width: i64) -> Option<usize> {
        let mut written = None;
        let mut alone = true;
        for slot in 0..self.hot.mounts.len() {
            if self.mount_series_id(slot) != Some(id) {
                continue;
            }
            Self::set_count_width(
                &mut self.hot.mount_bar_ms,
                &mut self.hot.mount_brokers,
                slot,
                width,
            );
            // a second slot, or one only its names found, leaves the fold's later widths to the scan
            alone &=
                written.is_none() && self.hot.mount_series.get(slot).is_some_and(Option::is_some);
            written = Some(slot);
        }
        written.filter(|_| alone)
    }

    /// [`Self::count_width`] again within the fold that asked it, `slot` its answer: that slot's width written
    /// straight, else the scan. The answer stands for the fold: no fold moves a mount (a mount change is a command, and
    /// ends in `rebuild_mount_numbers`) and a filed series changes no id the slot table holds, so a scan finds the slot
    /// it found (a debug build scans and checks).
    ///
    /// How often: once per later width the fold that asked [`Self::count_width`] writes for the same bar
    /// (`fold_count_bar`); never for a time-bar series.
    pub(crate) fn count_width_again(&mut self, slot: Option<usize>, id: usize, width: i64) {
        let Some(slot) = slot else {
            self.count_width(id, width);
            return;
        };
        debug_assert!(
            (0..self.hot.mounts.len()).filter(|&s| self.mount_series_id(s) == Some(id)).eq([slot]),
            "series {id}'s count slot moved within its fold"
        );
        Self::set_count_width(&mut self.hot.mount_bar_ms, &mut self.hot.mount_brokers, slot, width);
    }

    /// [`Self::count_width`] at one point of a count step of a HISTORY RUN (the `COUNT` copies of
    /// `CoreThread::fold_run_bar` and `CoreThread::fold_run_plain`): the same slots, read off the resolved table
    /// ([`CoreHot::mount_series`]) with no name asked, as a run meets no slot unresolved (filing a series resolves
    /// every slot that names it, `resolve_unfiled_mount_series`; a mount change rebuilds the table). The per-bar
    /// fold's first write scans, asking each slot through `mount_series_id`, out of line (52 instructions a write:
    /// callgrind of `core-count`, 2026-12-08). A debug build checks the slots are the scan's.
    ///
    /// How often: at each point a history run's count step writes a width (the `COUNT` copies of `fold_run_bar`,
    /// `fold_run_plain` and their rests, `run_count_tail`, `run_plain_count_closed`): about once per trade-count bar of
    /// the run; never for a time-bar series.
    pub(crate) fn run_count_width(&mut self, id: usize, width: i64) {
        debug_assert!(
            (0..self.hot.mounts.len())
                .filter(|&slot| self.mount_series_id(slot) == Some(id))
                .eq((0..self.hot.mount_series.len())
                    .filter(|&slot| self.hot.mount_series[slot] == Some(id))),
            "series {id}'s count slots are its resolved ones"
        );
        // the slot table borrowed beside the two fields a write writes, so the walk keeps it in registers (through
        // `&mut self` each write reloaded it and checked the slot again: 31 instructions a write, callgrind)
        let CoreThread { hot: CoreHot { mount_series, mount_bar_ms, mount_brokers, .. }, .. } =
            self;
        for (slot, series) in mount_series.iter().enumerate() {
            if *series == Some(id) {
                Self::set_count_width(mount_bar_ms, mount_brokers, slot, width);
            }
        }
    }

    /// Mount slot `slot`'s bar length written as `width`: its [`CoreHot::mount_bar_ms`] and its parked bar-step
    /// broker's (`LiveBrokerState::bar_ms`), the two fields handed apart from the core. The write of
    /// [`Self::count_width`], [`Self::count_width_again`] and [`Self::run_count_width`].
    ///
    /// How often: once per slot a count bar's width is written to ([`Self::count_width`], [`Self::count_width_again`],
    /// [`Self::run_count_width`]): about once per trade-count bar; never for a time-bar series.
    fn set_count_width(
        mount_bar_ms: &mut [Option<i64>],
        mount_brokers: &mut [Option<Box<MountBroker>>],
        slot: usize,
        width: i64,
    ) {
        if let Some(ms) = mount_bar_ms.get_mut(slot) {
            *ms = Some(width);
        }
        if let Some(Some(mb)) = mount_brokers.get_mut(slot) {
            mb.broker.bar_ms = width;
        }
    }

    /// Mount `slot`'s budget's `max_leverage` as stated: the `mount` half of what its strategy reads, judged at the read
    /// as the drain judges it (`vike_risk::mount_leverage_cap`). A cold fact, read by no bar step: one read of
    /// [`RARE_MOUNT_LEVERAGE_CAP`] while no budget caps a leverage, the slot's budget out of line.
    ///
    /// How often: once per delivery to a slot (`deliver_to_slot_as`: each order event and each fill a mount hears),
    /// once per leverage row resolved (`leverage_row_now`) and once per slot broker made (`new_mount_broker`).
    pub(crate) fn mount_max_leverage(&self, slot: usize) -> Option<f64> {
        if self.rare & RARE_MOUNT_LEVERAGE_CAP == 0 {
            return None;
        }
        self.mount_max_leverage_stated(slot)
    }

    /// Whether mount `slot`'s step lends more than its own figures ([`Self::lend_step_extras`]): a declared mount
    /// (`declared`, its step plan's) or one that reads inputs. A plain mount's step reads this and nothing else of it. A
    /// history run keeps it in its hearer rows (`runtime/plans.rs`'s `StepHearer`): only writer 1 moves a mount's inputs.
    ///
    /// How often: once per tick step (`step_mount_on_tick_as`, `tick_step_plain`), wherever a history run's quote path
    /// computes what a quote owes (`run_quote_owes`), once per bar step a moved plan generation sends to the tables
    /// ([`Self::step_mount_on_bar_over`]) and once per hearer row resolved (`step_hearer_now`); a history run's bar
    /// step reads its row's copy instead.
    pub(in crate::runtime) fn step_has_extras(&self, slot: usize, declared: bool) -> bool {
        declared || (self.rare & RARE_INPUTS != 0 && self.slot_reads_inputs(slot))
    }

    /// Put mount `slot`'s step broker back in its slot after the drain of a hook that buffered something
    /// (`drain_step_buffered`): an input set and a declared mount's tables go back (a held refcount makes the next
    /// write copy), and the buffers are cleared with the broker's field (`drop_buffered`: what the drain left, a
    /// not-yet-priced mount's discarded output, and the field the drain leaves set; `quiet`: the drain found nothing
    /// buffered, `drain_broker`'s answer, so nothing is left to drop), as a fresh broker's were. The status copy stays:
    /// it is the slot's until a writer moves it; the ledger is lent again when a fill booked while the broker was out of
    /// its slot replaced the slot's (`MountBroker::lend_ledger`). A broker a hook nested in the drain made in the slot
    /// meanwhile gives way to this one, never with a buffered row unsaid (`say_dropped_buffers`).
    ///
    /// How often: once per drain of a step or a delivery ([`Self::drain_step_buffered`]): each bar step, tick step and
    /// delivery whose hook buffered a verb or a forecast or read an input; never for a quiet one.
    pub(in crate::runtime) fn park_mount_broker(
        &mut self,
        slot: usize,
        mut mb: Box<MountBroker>,
        declared: bool,
        quiet: bool,
    ) {
        let b = &mut *mb.broker;
        if b.inputs.is_some() {
            b.inputs = None;
        }
        if declared {
            b.positions.clear();
            b.prices.clear();
            // kept for the next hook while a history run keeps them (`CoreCold::keep_bar_views`)
            if !self.cold.keep_bar_views {
                b.bar_views.clear();
                b.leg_values = None;
            }
        }
        if !quiet && b.buffers_anything() {
            drop_buffered(b);
        }
        // a fill booked while the broker was out of its slot replaced the slot's ledger (`book_closed_trade`)
        if !same_ledger(&mb.broker.closed_trades, &self.hot.mount_closed[slot]) {
            mb.lend_ledger(self.hot.mount_closed[slot].clone());
        }
        if self.hot.mount_brokers.len() <= slot {
            self.hot.mount_brokers.resize_with(slot + 1, || None);
        }
        if let Some(nested) = self.hot.mount_brokers[slot].replace(mb)
            && !nested.broker.buffers_empty()
        {
            self.say_dropped_buffers(slot, &nested.broker);
        }
    }

    /// P3 of a moment ([`CoreThread::fold_moment`]), the CLOSING PRICE of series `id`'s closed bar, the last of
    /// `history` (its closed history with the bar LAST): the account mark and the price board of `route`, the series'
    /// account ([`CoreThread::series_account`]), then the venue's other accounts. `key` is the series'
    /// instrument, typed when it was filed. The bar, or `None` when that engine is absent or does not take
    /// the series' symbol: the bar then reaches no account check, conditional or strategy.
    ///
    /// `inline(always)`: as every phase both moment folds call; F0 2026-12-08, the 13 bar-fold phase marks unmarked
    /// together: core-msg +91/bar, folio 100 full +4279/step.
    ///
    /// How often: once per member of each moment the moment folds fold (`fold_moment`, `fold_moment_one`,
    /// `fold_count_bar`): the history stepper's moment and count doors, and every live moment. A history run's step
    /// writes its closing price through [`Self::run_mark`] or in its plain fold.
    #[inline(always)]
    pub(crate) fn moment_mark<'h>(
        &mut self,
        id: usize,
        key: vike_model::InstrumentKey,
        route: Option<usize>,
        history: &'h BarHistory,
    ) -> Option<&'h Bar> {
        let bar = history.last()?;
        // (1)+(2) fire for EVERY closed bar of any symbol any engine accepts — manual
        // ticket orders paper-fill on live bars even without a strategy mount
        // `route` is the series' account (`CoreThread::account_of`: the venue's default account, else its first
        // running one), resolved by the series (`CoreThread::series_route`) and not again per bar.
        let engine_index = route?;
        // (1) happened in P1 (`moment_fill_at_open`): paper fills + their `on_fill` deliveries fold
        // BEFORE the bar joins the cache (backtest ordering: fill → on_fill → index/price
        // advance → on_bar)
        // (2) mark to the close (the engine sets price=close after fills). THIS IS THE LOSSLESS
        // closed-bar lane, and it fires for exactly the symbols an engine holds positions in —
        // the most frequent writer of a venue mark, which `MarkSource::BarClose`'s law keeps from
        // stomping a fresher one before the margin-call sweep (P4) reads it.
        // By the series' typed key (`key`) and, from its second close on, at the cell the last close
        // wrote (`CoreSeries::mark_slots`, trusted while its layout stamp stands, else checked by handle): nothing
        // compared as text, nothing hashed.
        let series = &mut self.hot.bars.as_mut_slice()[id];
        let kept = match &mut series.mark_slots {
            Some(kept) if kept.engine == engine_index => &mut kept.slots,
            other => {
                let fresh = crate::runtime::series::SeriesMarkSlots {
                    engine: engine_index,
                    slots: Default::default(),
                };
                &mut other.insert(fresh).slots
            }
        };
        let engine = if engine_index == 0 {
            &mut self.hot.engine
        } else {
            &mut self.hot.extra_engines[engine_index - 1].1
        };
        // the engine's own clock stamps the cell's last price (the account mark), the bar's time its rung
        // (`Engine::write_bar_close`)
        let now = engine.now_ms;
        // the series' key names the engine's own venue: the series routes to its venue's engine (`series_route`)
        debug_assert_eq!(key.venue, engine.venue, "series {id} reached another venue's engine");
        engine.write_bar_close(key, kept, bar.close, bar.timestamp, now);
        // …and onto the venue's OTHER accounts: a bar close is a fact about the exchange, and a
        // second account of it must be able to price its own positions. Only a multi-account core has any.
        if self.rare & RARE_MULTI_ACCOUNT != 0 {
            self.mirror_bar_close(id, key, bar.close, now, bar.timestamp);
        }
        self.hot.dirty = true;
        Some(bar)
    }

    /// P3 of a HISTORY RUN's step ([`Self::moment_mark`]'s write, for `CoreThread::fold_run_bar` and
    /// `CoreThread::fold_run_moment`): the closing price of the last bar of `history`, written for the run's `account`
    /// at the cell the run keeps (`mark`, its plan's), so a step reads no series and asks no kept slot of it. The bar,
    /// or `None` when the plan has no account.
    ///
    /// `inline(always)`: its two callers are the run folds named above, once a step and member; out of line it was a
    /// frame a member (-166.7 instructions a 10-symbol full step, -2590 a 100-symbol one).
    ///
    /// How often: once per member of each history-run step that leaves the plain path (`fold_run_bar_after_open`,
    /// `fold_run_moment_after_open`); a plain step writes its closing price in its own fold.
    #[inline(always)]
    pub(crate) fn run_mark<'h>(
        &mut self,
        key: vike_model::InstrumentKey,
        account: Option<usize>,
        mark: &mut vike_execution::price_board::BarCloseSlots,
        history: &'h BarHistory,
    ) -> Option<&'h Bar> {
        let bar = history.last()?;
        let engine_index = account?;
        let engine = if engine_index == 0 {
            &mut self.hot.engine
        } else {
            &mut self.hot.extra_engines[engine_index - 1].1
        };
        let now = engine.now_ms;
        debug_assert_eq!(key.venue, engine.venue, "a run's series reached another venue's engine");
        engine.write_bar_close(key, mark, bar.close, bar.timestamp, now);
        // a run's mirror keeps no row: the series id here cost every run member an instruction (folio 100, +5.59/step)
        if self.rare & RARE_MULTI_ACCOUNT != 0 {
            self.mirror_venue_price(key, bar.close, MarkSource::BarClose, now, Some(bar.timestamp));
        }
        self.hot.dirty = true;
        Some(bar)
    }

    /// P4 of a moment ([`CoreThread::fold_moment`]), the ACCOUNT CHECKS at the moment's open `open_ms`, after every
    /// closing price: the margin call, the coin seeds, the drawdown latch and the mount budgets, in that order, each
    /// behind its own switch.
    ///
    /// `inline(always)`: a moment's phase, which both folds call; F0 2026-12-08, the 13 bar-fold phase marks unmarked
    /// together: core-msg +91/bar, folio 100 full +4279/step.
    ///
    /// How often: once per moment the moment folds fold (`fold_moment`, `fold_moment_one`, `fold_count_bar`) and once
    /// per history-run step that leaves the plain path (`fold_run_bar_after_open`, `fold_run_moment_after_open`); each
    /// of its four sweeps only behind its own switch.
    #[inline(always)]
    pub(crate) fn moment_account_checks(&mut self, open_ms: i64) {
        // Phase B margin-call sweep (opt-in): LEAN's cadence is a 5-min timer; the vike
        // twin sweeps per closed bar of the engine's own series — marks are fresh here and
        // this is the per-bar path, never the event fold (latency gate untouched). A bar may be
        // hours apart, so the CLOCK sweeps every engine too (`sweep_risk_clock`, owner ruling
        // 2026-10-25); this bar pass is the one that prices a mounted engine permissively.
        if let Some(config) = self.hot.config.margin_call {
            self.sweep_margin_call(&config, open_ms);
        }
        // A coin ledger's seed is held in coin from its first priced pass, latch or not: the sizing
        // cap reads it (`hold_coin_seeds`, decision 0258). A lone engine that is no coin ledger holds none, asked here
        // so the sweep is not called.
        if !(self.hot.extra_engines.is_empty() && self.hot.engine.account.coin_key().is_none()) {
            self.hold_coin_seeds();
        }
        // Equity-drawdown latch (audit exec#4): same per-closed-bar cadence + equity source as
        // the margin-call sweep above (marks fresh, off the event fold). Disabled unless opted in.
        if let Some(threshold) = self.hot.config.max_drawdown {
            self.sweep_drawdown_latch(threshold);
        }
        // Per-mount BUDGET latch (steal/core-per-mount-budget): the SCOPED sibling of the drawdown
        // latch above — same per-closed-bar cadence + resolver-priced source, but it latches ONE
        // mount at a time (cancel its orders + optional flatten) instead of the whole account, so
        // other mounts keep trading. Gated to one test of the rare word when no mount has an active
        // budget (the default). Runs BEFORE the strategy step
        // (P6) so a mount latched this bar has its own post-latch orders refused at the drain.
        if self.rare & RARE_MOUNT_BUDGET != 0 {
            self.sweep_mount_budgets(open_ms);
        }
    }

    /// P6 of a moment ([`CoreThread::fold_moment`]), the STRATEGIES: every mount that hears series `id` steps on its
    /// closed `bar`, the last of `history`, in mount order (`symbol` the series' symbol, interned).
    /// A `fill = "close"` step leaves its orders to the moment's close fills (P7, [`CoreThread::fill_held_closes`]).
    ///
    /// `inline(always)`: a moment's phase, which both folds call; F0 2026-12-08, the 13 bar-fold phase marks unmarked
    /// together: core-msg +91/bar, folio 100 full +4279/step.
    ///
    /// How often: once per member of each moment the moment folds step (`fold_moment`, `fold_moment_one`,
    /// `fold_count_bar`): the history stepper's moment and count doors, and every live moment.
    #[inline(always)]
    pub(crate) fn moment_steps<const SHARED: bool>(
        &mut self,
        id: usize,
        symbol: vike_marketdata::Symbol,
        bar: &Bar,
        history: &BarHistory,
    ) {
        // (3) the strategy step for EVERY mount that hears this closed bar (`Audience::Bar`: who
        // that is, and why EVERY and not the first, is `mount_hears`'s). Mount order; each mount's
        // orders drain before the next mount steps, as on the feed-status lane. The hearers are the
        // series' (`bar_hearer`: the rule asked once per series and mount change), read by number.
        //
        // An index loop rather than an iterator or a collected `Vec`: each step needs `&mut self`,
        // and collecting would allocate per bar. A step borrows only its own slot, and leaves it as it
        // found it before its drain, so later slots read as they did before it ran.
        let step = SeriesBar { id, symbol, bar, history };
        let mut k = 0;
        loop {
            // the hearer's step row at this plan generation, which a step before it may have moved
            let hearer = match self.hot.bar_audience.get(id) {
                Some(Some(row)) if row.at == self.hot.plan_gen => match row.steps.get(k) {
                    Some(&hearer) => hearer,
                    None => break,
                },
                _ => match self.bar_hearer_row(id, k) {
                    Some(hearer) => hearer,
                    None => break,
                },
            };
            k += 1;
            // a slot a hook's panic emptied, which the rule answers `false` for, or one its policy stopped
            if self.hot.mounts[hearer.slot].is_none() || hearer.stopped {
                continue;
            }
            // the strategy sees the full closed series (no look-ahead: only <= this bar); an input bar closing at
            // this same instant was waited for by the live moment (`moment.rs`)
            self.step_mount_heard::<SHARED>(&hearer, &step);
        }
    }

    /// [`Self::step_mount_on_bar_over`] past its reads of the slot's cold facts, `hearer` (`runtime/plans.rs`'s
    /// [`StepHearer`], not stopped): the mount's start check and status tell, then the step. A history run's hearer
    /// row comes here straight while its plan generation stands (`runtime/hot/dispatch.rs`'s `run_steps`). No status tell
    /// moves a fact the row holds (a stop it asks for moves the plans, and this step then ends): a debug build asserts
    /// the row equals the tables after the tell.
    ///
    /// `inline(always)`: its callers (`step_mount_on_bar_over`, `run_steps`, `moment_steps`' live loop) take it once a
    /// hearer; out of line it
    /// was a frame a hearer step (-103.2 instructions a 10-symbol full step, -1385 a 100-symbol one, -4 a message bar).
    /// A DECLARED mount's step (its tables and its legs' quotes) is its own copy, out of line
    /// ([`Self::step_declared_heard`]), so every other mount's carries none of it.
    ///
    /// How often: once per hearer of each member a moment fold steps ([`Self::moment_steps`]), of each history-run step
    /// that leaves the plain path (`run_steps`, and [`Self::step_mount_on_bar_over`] for the hearers left once a step
    /// moved the plan generation) and of each held step released (`step_released`).
    #[inline(always)]
    pub(crate) fn step_mount_heard<const SHARED: bool>(
        &mut self,
        hearer: &StepHearer,
        step: &SeriesBar<'_>,
    ) {
        if hearer.plan.declared {
            self.step_declared_heard::<SHARED>(hearer, step);
        } else {
            self.step_mount_heard_as::<false, SHARED>(hearer, step);
        }
    }

    /// [`Self::step_mount_heard`]'s body, `DECLARED` the hearer's plan's: a declared mount's bar rows and leg values
    /// lent, and its legs' positions and prices answered at the ask (`StepLane::DeclaredBar`).
    /// `inline(always)`: the body of its one caller each copy, in line in every hearer loop; with the
    /// declared copy's legs in the one body F0 2026-12-14 read folio-core 10000 100 +333 instr/step.
    ///
    /// `SHARED` (a compile-time word of its caller, never a flag a hearer tests): the moment's steps share one
    /// strategy equity per account ([`CoreHot::moment_equity_on`], opened by [`Self::moment_equity_open`]), so a
    /// hearer is lent the moment's ([`StepEquityShared`], kept in its engine under the moment's number); a one-member
    /// moment's step (`false`) values its own ([`StepEquity`]).
    ///
    /// How often: once per [`Self::step_mount_heard`]: the `false` copy for every hearer that declared no leg, the
    /// `true` copy for a declared hearer ([`Self::step_declared_heard`]).
    #[inline(always)]
    #[expect(
        clippy::too_many_lines,
        reason = "four lanes' quotes, the slot's share and the step in one body, not cut yet"
    )]
    pub(in crate::runtime) fn step_mount_heard_as<const DECLARED: bool, const SHARED: bool>(
        &mut self,
        hearer: &StepHearer,
        step: &SeriesBar<'_>,
    ) {
        debug_assert_eq!(DECLARED, hearer.plan.declared, "a hearer's step copy");
        debug_assert!(
            !SHARED || self.hot.moment_equity_on,
            "a shared step's moment opened its equity"
        );
        let mount_slot = hearer.slot;
        debug_assert!(
            self.hot.mounts[mount_slot].is_some(),
            "a bar step's caller skips an empty slot"
        );
        // start, status, hook (decision 0305): the mount started at this moment's open if not before
        // (`start_moment_hearers`, before the fills at it); the tell's policy may stop it, its hook may empty the slot
        debug_assert!(
            self.hot.mount_policy.get(mount_slot).is_none_or(|p| p.started),
            "a bar's hearer starts at its moment's open"
        );
        if self.rare & RARE_STATUS_TELL != 0 && self.tell_status_at_close(hearer, step) {
            return;
        }
        debug_assert_eq!(
            *hearer,
            self.step_hearer_now(mount_slot),
            "slot {mount_slot}'s step row moved with no writer moving the plan generation"
        );
        let plan = hearer.plan;
        let meidx = plan.engine;
        // a bar's hearer sits on the bar's venue (`Audience::Bar`): the drain's is the mount's own
        debug_assert_eq!(
            self.hot.bars.get_index(step.id).map(|(k, _)| k.instrument.venue),
            self.hot.mounts[mount_slot].as_ref().map(|m| m.venue),
            "a bar's hearer sits on its venue"
        );
        // The slot's own broker, its slow reads current, in its slot; below, what moves per step.
        self.ready_mount_broker(mount_slot);
        // its strategy's warmup, asked at the slot's first step out of the step's line, as the plain step asks it: in
        // the line, its call kept a hearer's values on the stack across the strategy's call (F0 2026-12-11, +3 a hearer)
        if self.hot.mount_brokers[mount_slot].as_ref().is_some_and(|mb| mb.warmup.is_none()) {
            self.ask_warmup(mount_slot);
        }
        // A DECLARED mount's per-symbol tables and a mount's inputs as of the bar's CLOSE, where a bar step decides
        // (decision 0271), lent out of this line; a mount with neither keeps its broker's empty.
        if hearer.extras {
            self.lend_step_extras(mount_slot, DECLARED, step.bar.timestamp, true);
        }
        // a step with no tail and no tables to give back: quiet, it ends here
        let plain = !(plan.tail || DECLARED);
        // The step's borrows, apart: the slot's mount and its broker (under the slot's hold) and the engine the
        // strategy reads (a `&` borrow: nothing below can move it), so the strategy call aliases nothing else. The
        // account's strategy equity is valued when the strategy asks (`StepEquity`, at the engine's seed; `SHARED`: the
        // moment's one, `StepEquityShared`), and a declared mount's legs' positions and prices too (`StepLegQuotes`, off
        // the slot's rows the lend made ready).
        let CoreThread {
            hot:
                CoreHot {
                    mounts,
                    mount_brokers,
                    mount_attribution,
                    engine,
                    extra_engines,
                    config,
                    moment_equity_gen,
                    ..
                },
            cold,
            ..
        } = &mut *self;
        let primary = &*engine;
        let (engine, seed) = if meidx == 0 {
            (primary, config.seed_cash)
        } else {
            let (seed, engine) = &extra_engines[meidx - 1];
            (engine, *seed)
        };
        // `SHARED`: a moment whose steps share one equity per account (`StepEquityShared`, kept in the engine under the
        // moment's number); else the step's own (`StepEquity`). Each lane's quotes are built in its arm, so a copy builds
        // only its own.
        use crate::runtime::broker::slot::StepLane;
        let (equity, shared, legs, legs_shared);
        let lane = if DECLARED {
            let view_rows = &cold.mount_view_rows;
            let ledgers: &Vec<_> = mount_attribution;
            let (extras, prices) = (&*extra_engines, &config.price_config);
            if SHARED {
                let moment = *moment_equity_gen;
                let equity = StepEquityShared { engine, seed, config: prices, moment };
                legs_shared = StepLegQuotes {
                    equity,
                    view_rows,
                    slot: mount_slot,
                    ledgers,
                    primary,
                    extras,
                    config: prices,
                    skip: None,
                };
                StepLane::DeclaredBar(&legs_shared, engine.venue)
            } else {
                let equity = StepEquity::of(engine, seed, prices);
                legs = StepLegQuotes {
                    equity,
                    view_rows,
                    slot: mount_slot,
                    ledgers,
                    primary,
                    extras,
                    config: prices,
                    skip: None,
                };
                StepLane::DeclaredBar(&legs, engine.venue)
            }
        } else if SHARED {
            let (config, moment) = (&config.price_config, *moment_equity_gen);
            shared = StepEquityShared { engine, seed, config, moment };
            StepLane::BarAsked(&shared)
        } else {
            equity = StepEquity::of(engine, seed, &config.price_config);
            StepLane::BarAsked(&equity)
        };
        let stepped = bar_step_call!(
            &mut mounts[mount_slot],
            &mut mount_brokers[mount_slot],
            engine,
            cold,
            mount_slot,
            None::<f64>,
            step.bar,
            step.symbol,
            step.history,
            lane,
            None::<usize>,
            &*mount_attribution
        );
        let Some(quiet) = stepped else { return };
        if quiet && plain {
            if self.hot.mount_states[mount_slot] != MountState::Pending {
                self.hot.dirty = true;
            }
        } else {
            self.end_bar_step_rare(mount_slot, step, quiet);
        }
        self.end_paper_hold(mount_slot);
    }

    /// [`Self::step_mount_heard`] for a hearer of a history run's PLAIN step (`runtime/hot/dispatch.rs`'s
    /// `fold_run_plain`, while the run's word `run_owes` is zero), the account's strategy equity lent on `LANE`
    /// ([`PLAIN_ASKED`]: valued when its strategy asks, the step's own, `StepEquity`; [`PLAIN_WRITTEN`]: `equity`, a plain
    /// moment's one valuation, written before the call; [`PLAIN_MOMENT`]: a plain moment's or a one-series step's one,
    /// which the engine keeps once a strategy asked it, `Engine::moment_equity`): no status to tell, no tables or inputs to lend,
    /// no step hook (a `fill = "close"` hold opens only for a step that buffered, `fold_run_plain`'s `CLOSE` copy),
    /// the primary engine's, so the step is the slot's broker
    /// made current and the strategy call (`bar_step_call!`, the same text). `true` when the step was quiet and so
    /// ended here (or the slot is empty); `false` when its strategy buffered something, whose end the caller hands to
    /// [`Self::end_plain_step_rare`].
    ///
    /// The slot's mount and its step broker are looked up ONCE, into the two cells its readiness reads and the step's
    /// hold then borrows (`bar_step_call!`), and its readiness is proved once, the warmup it reads handed to the step: a
    /// slot a hook's panic emptied (decision 0302) steps nothing, and a broker not made yet, whose copies a writer moved
    /// (`ready_mount_broker`'s test) or that has not asked its strategy's warmup yet is made current out of line, then
    /// the step is taken again ([`Self::step_heard_plain_unready`]). [`PLAIN_ASKED`] (a core of several engines' moment)
    /// reads the slot again in the step (`bar_step_call!` indexes it), as the declared hearer's beside it in that loop
    /// does. It writes no `dirty`: the plain fold set it at the step's append, before any hearer. The series' closed
    /// `bar`, its `symbol` and its `history` are read where the plain fold holds them (its member, its run), so a plain
    /// step builds no [`SeriesBar`].
    ///
    /// `inline(always)`: its hot callers are the two plain folds (`fold_run_plain`, `fold_run_moment_plain`), once a
    /// hearer; out of line it was a frame a hearer step (−108 instructions a 10-symbol idle step, −1098 a 100-symbol).
    ///
    /// How often: once per hearer of each plain step of a history run (`fold_run_plain`, `run_moment_plain_steps`):
    /// every bar of a usual backtest; once more for a step taken again after its broker was made current
    /// ([`Self::step_heard_plain_unready`]).
    #[inline(always)]
    #[expect(
        clippy::too_many_lines,
        reason = "three lanes' strategy calls and a debug build's asserts in one body, not cut yet"
    )]
    pub(crate) fn step_heard_plain<const LANE: u8>(
        &mut self,
        hearer: &StepHearer,
        symbol: vike_marketdata::Symbol,
        bar: &Bar,
        history: &BarHistory,
        equity: f64,
    ) -> bool {
        let mount_slot = hearer.slot;
        // a debug build's checks of a ready slot's step, read off the tables before the step borrows its cells
        #[cfg(debug_assertions)]
        if matches!(
            (self.hot.mounts.get(mount_slot), self.hot.mount_brokers.get(mount_slot)),
            (Some(Some(_)), Some(Some(mb)))
                if mb.trading_seen == Some(self.hot.mount_trading_gen) && mb.warmup.is_some()
        ) {
            assert!(
                self.hot.mount_brokers[mount_slot].as_ref().is_some_and(|mb| same_ledger(
                    &mb.broker.closed_trades,
                    &self.hot.mount_closed[mount_slot]
                )),
                "slot {mount_slot}'s closed-trade ledger was replaced with no writer lending it to the slot's broker again"
            );
            assert!(
                self.rare & RARE_STATUS_TELL == 0 && !hearer.stopped && !hearer.extras,
                "a plain step tells no status, steps no stopped mount and lends nothing"
            );
            assert_eq!(
                *hearer,
                self.step_hearer_now(mount_slot),
                "slot {mount_slot}'s step row moved with no writer moving the plan generation"
            );
            assert!(
                hearer.plan.engine == 0 && !hearer.plan.bar_step && !hearer.plan.declared,
                "a plain step's hearer trades on the primary with no step hook and no tables"
            );
            assert!(
                LANE != PLAIN_WRITTEN || equity.to_bits() == self.broker_equity(0).to_bits(),
                "a plain moment's equity is the account's"
            );
        }
        if LANE == PLAIN_ASKED {
            // a core of several engines' moment (`fold_run_moment_plain::<true>`): the slot read again in the step, as
            // its declared hearer's beside it is; the two cells and the warmup held across that loop cost an xv-core
            // step +4 instructions in registers (F0 2026-12-24, xv-core and its --idle row)
            match (self.hot.mounts.get(mount_slot), self.hot.mount_brokers.get(mount_slot)) {
                (Some(Some(_)), Some(Some(mb)))
                    if mb.trading_seen == Some(self.hot.mount_trading_gen)
                        && mb.warmup.is_some() => {}
                (Some(Some(_)), _) => {
                    return self
                        .step_heard_plain_unready::<LANE>(hearer, symbol, bar, history, equity);
                }
                _ => return true,
            }
            let CoreThread {
                hot: CoreHot { mounts, mount_brokers, mount_attribution, engine, config, .. },
                cold,
                ..
            } = &mut *self;
            let engine = &*engine;
            let asked = StepEquity::of(engine, config.seed_cash, &config.price_config);
            let stepped = bar_step_call!(
                &mut mounts[mount_slot],
                &mut mount_brokers[mount_slot],
                engine,
                cold,
                mount_slot,
                None::<f64>,
                bar,
                symbol,
                history,
                crate::runtime::broker::slot::StepLane::BarAsked(&asked),
                None::<usize>,
                &*mount_attribution
            );
            debug_assert!(
                self.hot.dirty,
                "a plain fold marks its step's publish at the append, before any hearer"
            );
            return !matches!(stepped, Some(false));
        }
        let CoreThread {
            hot: CoreHot { mounts, mount_brokers, mount_attribution, engine, mount_trading_gen, .. },
            cold,
            ..
        } = &mut *self;
        // the slot's two cells, looked up once: an empty slot steps nothing
        let Some(mount) = mounts.get_mut(mount_slot).filter(|mount| mount.is_some()) else {
            return true;
        };
        let broker = mount_brokers.get_mut(mount_slot);
        // ready: its copies current and its warmup asked, the figure the step reads
        let warmup = match broker.as_deref() {
            Some(Some(mb)) if mb.trading_seen == Some(*mount_trading_gen) => mb.warmup,
            _ => None,
        };
        let (Some(broker), Some(warmup)) = (broker, warmup) else {
            return self.step_heard_plain_unready::<LANE>(hearer, symbol, bar, history, equity);
        };
        let engine = &*engine;
        let stepped = match LANE {
            PLAIN_WRITTEN => bar_step_call!(
                mount,
                broker,
                engine,
                cold,
                mount_slot,
                Some(equity),
                bar,
                symbol,
                history,
                crate::runtime::broker::slot::StepLane::Bar,
                Some(warmup),
                &*mount_attribution
            ),
            _ => bar_step_call!(
                mount,
                broker,
                engine,
                cold,
                mount_slot,
                None::<f64>,
                bar,
                symbol,
                history,
                crate::runtime::broker::slot::StepLane::BarAsked(engine),
                Some(warmup),
                &*mount_attribution
            ),
        };
        debug_assert!(
            LANE != PLAIN_MOMENT
                || self
                    .hot
                    .engine
                    .moment_equity_asked()
                    .is_none_or(|kept| kept.to_bits() == self.broker_equity(0).to_bits()),
            "a plain moment's equity, kept at its first ask, is the account's"
        );
        debug_assert!(
            self.hot.dirty,
            "a plain fold marks its step's publish at the append, before any hearer"
        );
        // both were read above, so the strategy was called (`None` cannot come back)
        !matches!(stepped, Some(false))
    }

    /// [`Self::step_heard_plain`] for a DECLARED hearer of a plain moment on a core of several engines
    /// (`runtime/hot/dispatch.rs`'s `fold_run_moment_plain::<true>`): the slot's broker made current and its warmup asked (as
    /// `step_mount_heard` does before it lends), its bar rows and leg values lent into it, in its slot, and the step on
    /// the [`StepLane::DeclaredBar`](crate::runtime::broker::slot::StepLane) lane, whose legs' positions and prices are
    /// answered when the strategy asks ([`StepLegQuotes`], off the slot's rows, `CoreCold::mount_view_rows`) instead of
    /// written first, as the rare step's, a tick step's and an order event's are (most steps read none). A quiet step
    /// leaves its bar rows and leg values in the broker for the next plain step, which keeps them while they still name
    /// its series
    /// (`keep_bar_views_in_slot`; the run's end lets them go, `release_kept_views`), and one that buffered something
    /// leaves them to its drain (`end_plain_step_rare` with `declared`, whose park empties them, as the rare step's
    /// does). A slot a hook's panic emptied steps nothing.
    ///
    /// `inline(always)`: its one caller is `fold_run_moment_plain::<true>`, once a declared hearer; out of line it was a
    /// frame a cross-venue step (xv-core -4.0 instructions an idle step, -9.6 a full one).
    ///
    /// How often: once per declared hearer of each plain moment of a history run on a core of several engines
    /// (`run_moment_plain_steps`).
    #[inline(always)]
    pub(crate) fn step_heard_plain_declared(
        &mut self,
        hearer: &StepHearer,
        step: &SeriesBar<'_>,
    ) -> bool {
        let slot = hearer.slot;
        // the slot's mount and broker read once, as `step_heard_plain` reads them: a broker not made yet, whose copies a
        // writer moved or that has not asked its warmup is made current out of line (`step_heard_plain_unready`'s two)
        match (self.hot.mounts.get(slot), self.hot.mount_brokers.get(slot)) {
            (Some(Some(_)), Some(Some(mb)))
                if mb.trading_seen == Some(self.hot.mount_trading_gen) && mb.warmup.is_some() => {}
            (Some(Some(_)), _) => {
                self.refresh_slot_broker(slot);
                self.ask_warmup(slot);
            }
            _ => return true,
        }
        self.ready_view_rows(slot);
        self.keep_bar_views_in_slot(slot);
        debug_assert!(
            self.hot.mount_brokers[slot].as_ref().is_some_and(|mb| same_ledger(
                &mb.broker.closed_trades,
                &self.hot.mount_closed[slot]
            )),
            "slot {slot}'s closed-trade ledger was replaced with no writer lending it to the slot's broker again"
        );
        debug_assert!(
            self.rare & RARE_STATUS_TELL == 0
                && !hearer.stopped
                && hearer.plan.engine == 0
                && !hearer.plan.tail
                && hearer.plan.declared,
            "a plain declared step tells no status, steps no stopped mount and trades on the primary with no tail"
        );
        debug_assert_eq!(
            *hearer,
            self.step_hearer_now(slot),
            "slot {slot}'s step row moved with no writer moving the plan generation"
        );
        let CoreThread {
            hot:
                CoreHot {
                    mounts, mount_brokers, mount_attribution, engine, extra_engines, config, ..
                },
            cold,
            ..
        } = &mut *self;
        let legs = StepLegQuotes {
            equity: StepEquity::of(engine, config.seed_cash, &config.price_config),
            view_rows: &cold.mount_view_rows,
            slot,
            ledgers: &*mount_attribution,
            primary: &*engine,
            extras: &*extra_engines,
            config: &config.price_config,
            skip: None,
        };
        let engine = &*engine;
        let stepped = bar_step_call!(
            &mut mounts[slot],
            &mut mount_brokers[slot],
            engine,
            cold,
            slot,
            None::<f64>,
            step.bar,
            step.symbol,
            step.history,
            crate::runtime::broker::slot::StepLane::DeclaredBar(&legs, engine.venue),
            None::<usize>,
            &*mount_attribution
        );
        // both were read above, so the strategy was called (`None` cannot come back); a quiet step leaves its bar rows
        // and leg values for the next plain step (`keep_bar_views_in_slot`), a debug build's positions and prices not
        let quiet = !matches!(stepped, Some(false));
        #[cfg(debug_assertions)]
        if quiet && let Some(Some(mb)) = self.hot.mount_brokers.get_mut(slot) {
            mb.broker.positions.clear();
            mb.broker.prices.clear();
        }
        quiet
    }

    /// The end of a history run's plain step whose strategy buffered something ([`Self::step_heard_plain`] answered
    /// `false`): [`Self::end_bar_step_rare`]'s for a step that was not quiet on a hearer with no step hook (a
    /// `fill = "close"` hearer's hold `fold_run_plain`'s `CLOSE` copy opened), on the primary engine (its plan's,
    /// asserted), at the core's clock (its [`Self::bar_step_clock`] on history, asserted), `DECLARED` its plan's (a
    /// declared hearer's tables, lent by [`Self::step_heard_plain_declared`], go back at its drain's park), then
    /// [`Self::end_paper_hold`], as [`Self::step_mount_heard`] ends it.
    ///
    /// How often: once per plain step of a history run whose strategy buffered something (`run_plain_rest`,
    /// `run_moment_plain_rest`): about once per order-placing bar; never for a quiet step.
    pub(crate) fn end_plain_step_rare<const DECLARED: bool>(
        &mut self,
        mount_slot: usize,
        step: &SeriesBar<'_>,
    ) {
        debug_assert!(
            {
                let plan = self.step_hearer_now(mount_slot).plan;
                plan.engine == 0 && !plan.bar_step && plan.declared == DECLARED
            },
            "a plain step's hearer trades on the primary with no step hook"
        );
        self.end_step_drain(
            mount_slot,
            false,
            DECLARED,
            DrainVenue::Step(0),
            Some(step.id),
            step.symbol,
            |core, mb| {
                // the bar step's clock without its floor: a history run stamps each moment's close before its steps
                debug_assert_eq!(
                    core.core_clock(),
                    core.bar_step_clock(mb),
                    "a plain step drains at its bar's close"
                );
                core.core_clock()
            },
        );
        self.end_paper_hold(mount_slot);
    }

    /// [`Self::step_mount_on_bar_over`]'s end of a step that is not a plain quiet one (`quiet`: it buffered nothing
    /// and read no input), its plan read again: its tail opened (a `fill = "close"` mount on a paper engine: what this
    /// step places fills at this bar's close, P7; a mount whose strategy hears steps: its step once this was its last
    /// series of the moment, at the step's end, `end_paper_hold`), then [`Self::end_step_drain`] on the step's engine.
    ///
    /// How often: once per [`Self::step_mount_heard_as`] step that is not a plain quiet one: its strategy buffered
    /// something or read an input, its plan has a tail, or the mount declared a leg.
    fn end_bar_step_rare(&mut self, mount_slot: usize, step: &SeriesBar<'_>, quiet: bool) {
        let plan = self.step_plan(mount_slot);
        if plan.tail {
            self.open_step_tail(mount_slot, plan, step.id, step.bar.timestamp);
        }
        self.end_step_drain(
            mount_slot,
            quiet,
            plan.declared,
            DrainVenue::Step(plan.engine),
            Some(step.id),
            step.symbol,
            Self::bar_step_clock,
        );
    }

    /// **THE CORE CLOCK, the one clock an order is born on** (T2): the reading of the message or moment being folded
    /// (`OrderWindows::now_ms`, which [`Self::stamp_clock_at`] writes on every message, every history step and every
    /// timer advance), the engine's before the first. A birth reads it, or [`Self::core_clock_of`], its per-engine form:
    /// a bar step's drain (never before its bar's close, [`Self::bar_step_clock`]), an order event's delivery, a hook
    /// that a status, a feed, a flow or a parameter change runs, the status a bar step tells (at its close,
    /// [`Self::tell_status_at_close`]), an operator's order at its entry, a held release, an emulated child, a fired
    /// held stop, a mount's stop and resume, an OTO child the client pump releases. Never an engine's `now_ms`, which
    /// every order a moment lowers moves to its own time (`lower_submit`): a fired stop or the account checks' order,
    /// lowered at the bar's OPEN, would date what follows it in the fold there (the T2 round-3 re-review's C1, round
    /// 4's I1).
    ///
    /// **Its one floor** ([`Self::seen_clock`]): what a mount's hook or an order event's delivery places is never born
    /// before the close of the newest bar its mount was lent, so a live core whose source runs ahead of its clock dates
    /// the order a midnight fold delivers at or after midnight. These keep their own time, by design: a tick step's
    /// drain (the tick's), an `on_fill`'s (the fill's, at a moment's open the close of the bar its mount was told last),
    /// a fired order (its trigger's), `on_start` at a moment's open (`start_moment_hearers`, and a held step's start in
    /// `moment.rs`), the mark and the reference-quote hooks at their `ts` (`drive_strategy_mark`,
    /// `drive_strategy_reference_quote`; their orders floored as every hook's), and a rebalance's children and a
    /// cancel-first replacement, at the boundary's fresh `config.clock` reading, never earlier than this clock.
    /// Residual: a sandboxed hook's non-bar reply (`apply_mount_reply`) drains `Lent` against its mount's series as it
    /// stands when the reply lands, so a reply that crosses a bar's close is born at a close its hook was never lent (a
    /// millisecond race, felt only at midnight).
    ///
    /// How often: once per birth: each order-event batch delivered (`dispatch_order_events`, `deliver_order_ends`),
    /// each bar step that drains ([`Self::bar_step_clock`]) and each plain step that buffered
    /// ([`Self::end_plain_step_rare`]), each book message with a two-sided top (`dispatch`), each contingency driven at
    /// a terminal order and each book the ingest pumps fold ([`Self::core_clock_of`]), an operator's or a routed
    /// order's entry, an emulated child, a held release, a mount's stop or resume, and each hook a status, a feed, a
    /// flow or a parameter change runs. One read of the clock the fold stamped.
    pub(crate) fn core_clock(&self) -> i64 {
        self.hot.order_windows.now_ms().unwrap_or(self.hot.engine.now_ms)
    }

    /// A bar step's drain time ([`Self::end_bar_step_rare`]'s): [`Self::core_clock`], never before the step's own close
    /// (its broker's open and bar length, the law `LiveBroker::now` reads), so a live source whose clock runs ahead of
    /// the core's never dates a day's last bar's order on the old day. On history the two are equal.
    ///
    /// How often: once per bar step that drains ([`Self::end_step_drain`]'s `now`, handed by
    /// [`Self::end_bar_step_rare`]); never for a quiet step.
    fn bar_step_clock(&self, mb: &MountBroker) -> i64 {
        self.core_clock().max(vike_marketdata::interval::bar_close(mb.broker.now, mb.broker.bar_ms))
    }

    /// The end of a bar or tick step that is not a plain quiet one (`quiet`: it buffered nothing and read no input):
    /// its broker, unless the step is quiet and no `declared` mount's, out of the slot
    /// (a hook the drain reaches may take the slot's) and drained on `venue` (`drain_step_buffered`, which gives a
    /// declared mount's tables back) at `now`'s answer over the drained broker, asked only for a step that drains: a
    /// tick step's own time, a bar step's the core's clock ([`Self::bar_step_clock`], a fn item, so its caller passes
    /// nothing; the clock or an `Option` of it handed in cost `core-msg`'s every bar 1 instruction, F0 2026-12-22);
    /// else the quiet step answered in place.
    ///
    /// How often: once per bar step that is not a plain quiet one ([`Self::end_bar_step_rare`]), once per plain step
    /// that buffered ([`Self::end_plain_step_rare`]) and once per tick step that is not a plain quiet one
    /// (`step_mount_on_tick_as`, `quote_plain_rest`).
    pub(in crate::runtime) fn end_step_drain(
        &mut self,
        mount_slot: usize,
        quiet: bool,
        declared: bool,
        venue: DrainVenue,
        bar_series: Option<usize>,
        symbol: vike_marketdata::Symbol,
        now: impl FnOnce(&Self, &MountBroker) -> i64,
    ) {
        let drained =
            if quiet && !declared { None } else { self.hot.mount_brokers[mount_slot].take() };
        match drained {
            Some(mb) => {
                let now = now(self, &mb);
                self.drain_step_buffered(mount_slot, mb, venue, bar_series, symbol, now, declared)
            }
            None if quiet && self.hot.mount_states[mount_slot] != MountState::Pending => {
                self.hot.dirty = true;
            }
            None => {}
        }
    }

    /// The drain of a step that buffered a verb or a forecast or read an input (a bar step's,
    /// [`Self::step_mount_on_bar_over`], or a tick step's, `step_mount_on_tick`), `mb` its broker, out of the slot: a
    /// bar step's forecasts journaled at the CLOSE of series `bar_series`' bar, where it decided, then its orders
    /// drained on `venue` through the one live path (`drain_broker`), then the broker parked back
    /// (`park_mount_broker`: the inputs and a declared mount's tables let go, anything the drain left dropped) before
    /// the close's fills.
    ///
    /// **A bar step's drain runs at the step's clock** (T2, the coordinator's ruling of 2026-12-22): its callers
    /// (`end_plain_step_rare`, `end_bar_step_rare`) hand it the core's clock ([`Self::core_clock`], the reading
    /// stamped once per message, which no order lowered earlier in the moment moves), which is the bar's CLOSE, where
    /// its strategy decided (`LiveBroker::now`): on the history core by construction (the stepper stamps each
    /// moment's close before its steps, `stamp_clock_at` then `fold_run_plain`), on the live core the reading taken when the
    /// close was heard, never before the close ([`Self::bar_step_clock`]). So its orders are born, judged and lowered
    /// when they were decided, with no per-order arithmetic: a `day` order placed on a UTC day's last bar lives the
    /// next day, and a daily bar's lives the day after its bar, a stop fired at its open or not. The live clock is
    /// never set back to the close: its other readers want the wall (a mark's freshness, a moment's deadline, the
    /// order watchdog, a timer). A tick step keeps its tick's time and an `on_fill` its fill's; an order event's
    /// delivery is floored at the close of the newest bar its mount was lent ([`Self::seen_clock`]).
    ///
    /// How often: once per step or delivery whose broker buffered a verb or a forecast or read an input
    /// (`end_step_drain`, `deliver_to_slot`): every order-placing step of a usual run; never for a quiet one.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn drain_step_buffered(
        &mut self,
        mount_slot: usize,
        mut mb: Box<MountBroker>,
        venue: DrainVenue,
        bar_series: Option<usize>,
        symbol: vike_marketdata::Symbol,
        now: i64,
        declared: bool,
    ) {
        // (the series' words are read only for a step that published one)
        if !mb.broker.forecasts.is_empty()
            && let Some(id) = bar_series
            && let Some(key) = self.hot.bars.get_index(id).map(|(k, _)| k.instrument)
        {
            self.journal_bar_forecasts(mount_slot, key.venue, key.symbol, &mut mb.broker);
        }
        let quiet = self.drain_broker(&mut mb.broker, venue, symbol, now, mount_slot);
        self.park_mount_broker(mount_slot, mb, declared, quiet);
    }

    /// Keep `equity`, the strategy equity a bar step of engine `engine_index` was lent (`broker_equity`), with what it
    /// was valued under: the engine layout (`plan_gen`), the account's `valuation_writes` and the clock
    /// ([`Self::equity_clock`]). Called at the start of that step's drain, where
    /// nothing has folded since the valuation (the hook only buffers). ⚠ That key counts no MARK write (a closing price
    /// or a tick moves the board and the account mark with no count, as the moment cache's own clear says), so
    /// what is kept lives only as long as no price can have been written: to the end of the fold that stepped
    /// (`CoreThread::fold_guarded` drops it after its deliveries) and never into another moment's fold of the same
    /// dispatch (the moment assembly's `fold_held` drops it before the fold's closing prices).
    ///
    /// How often: once per bar step's drain whose broker was lent a valued equity (`drain_opening` on a step's venue):
    /// at most once per order-placing bar step; never for a step whose strategy asked no equity.
    pub(crate) fn keep_step_equity(&mut self, engine_index: usize, equity: f64) {
        let key = (
            self.hot.plan_gen,
            self.engine(engine_index).account.valuation_writes(),
            self.equity_clock(engine_index),
        );
        self.hot.step_equity = Some((engine_index, key, equity));
    }

    /// **The clock a kept strategy equity's key holds** ([`Self::keep_step_equity`]): the engine's `now_ms` while the
    /// price config's freshness windows read it, else the core clock's reading of the message (or the history
    /// moment) folding (`crate::snapshot::OrderWindows::now_ms`, which `stamp_clock_at` writes). A config with no
    /// window reads no clock (`vike_execution::price_board::PriceBoardConfig::reads_clock`), so the step's own order,
    /// whose lowering stamps the engine with the step's time, moves nothing the valuation reads and keeps the key; a
    /// later message still moves it, which is what catches a price that message wrote where no guard dropped the kept
    /// equity (a test that drives `dispatch` itself).
    ///
    /// How often: once per kept step equity written or asked ([`Self::keep_step_equity`], [`Self::kept_step_equity`]:
    /// each order event a mount hears) and once per moment equity valued out of line ([`Self::broker_equity_shared`]).
    pub(in crate::runtime) fn equity_clock(&self, engine_index: usize) -> i64 {
        if self.hot.config.price_config.reads_clock() {
            self.engine(engine_index).now_ms
        } else {
            self.hot.order_windows.now_ms().unwrap_or(i64::MIN)
        }
    }

    /// **The strategy equity an order event's hook reuses** for engine `engine_index`: the equity the bar step that
    /// placed the order was lent ([`Self::keep_step_equity`]) when the delivery comes in the SAME fold and the key still
    /// stands (nothing folded into the account, the clock and the engine layout unmoved: the order events a moment's
    /// own orders raise, delivered at the end of its fold), else `None`, and the hook values it when it asks
    /// (`Engine::sizing_equity` at the engine's seed and the core's price config, [`Self::broker_equity`]'s answer).
    /// Under a price config with no freshness window the key's clock is the message's, not the engine's
    /// ([`Self::equity_clock`]), so the order's own lowering keeps it. The one formula either way: a debug build values
    /// it afresh at every reuse and asserts the bits are equal.
    ///
    /// How often: once per order event delivered to a mount (`deliver_order_event`).
    pub(crate) fn kept_step_equity(&self, engine_index: usize) -> Option<f64> {
        let (kept, key, equity) = self.hot.step_equity?;
        let engine = self.engine(engine_index);
        if kept != engine_index
            || key
                != (
                    self.hot.plan_gen,
                    engine.account.valuation_writes(),
                    self.equity_clock(engine_index),
                )
        {
            return None;
        }
        debug_assert_eq!(
            equity.to_bits(),
            engine
                .sizing_equity(self.seed_of(engine_index), &self.hot.config.price_config)
                .to_bits(),
            "engine {engine_index}'s strategy equity moved since its bar step valued it: the step's {equity} would be \
             reused"
        );
        Some(equity)
    }

    /// **P6 of a moment that shares one strategy equity begins** ([`CoreHot::moment_equity_on`]): the moment's closing
    /// prices moved what every engine's kept equity read, with no write counted, so the moment takes a number of its own
    /// ([`CoreHot::moment_equity_gen`], the first word of the key an engine keeps it under), which its bar steps
    /// ([`StepEquityShared`]) and [`Self::broker_equity`] then share while its key stands: what an engine kept in an
    /// earlier moment never answers, and no engine is written to open one (two stores: a write per engine here cost
    /// `xv-core` +6 instructions a step, F0 2026-12-26).
    ///
    /// How often: once per moment that is not plain of a several-series run or a live moment of several members
    /// (`fold_moment`, `fold_run_moment_after_open`, `run_moment_plain_rest`, a held step's release); never on a plain
    /// step or a one-member moment.
    #[inline]
    pub(in crate::runtime) fn moment_equity_open(&mut self) {
        self.hot.moment_equity_gen += 1;
        self.hot.moment_equity_on = true;
    }
}
