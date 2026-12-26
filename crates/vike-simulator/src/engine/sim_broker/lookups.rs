//! Symbol lookups, the resolution latch, order-intake plumbing and the strategy-facing reads.

use vike_analytics::record::DataWarning;
use vike_marketdata::Symbol;
use vike_math::summation::{CompensatedSum, compensated_sum};
use vike_model::{
    ContractValue, Fill, FillMode, NotionalKind, OrderResting, Position, RefusalBacktestOrder,
    SymbolId, SymbolProperties,
};

use super::data_notes::NoteSimulatorData;
use super::ledger_events::LedgerEventKind;
#[cfg(doc)]
use super::params::StrategyEngineConfig;
use super::state::{OrderBrokerSimulator, OrderHeldEntry, SizingGateTerms};
use crate::refusals::{Refused, drop_order};
#[cfg(doc)]
use vike_model::run_request::decide::DecideMode;

/// The unrealized PnL of `pos` at `px`, in the money its contract SETTLES in: linear `size·(px −
/// avg)·mult`, the product every site of this crate spelled (`ContractValue::unrealized_pnl`'s linear
/// arm is the same two-operand products, which commute bit for bit), inverse the coin PnL
/// `s·u·(1/avg − 1/px)` through `ContractValue::in_settle`.
#[inline]
pub(crate) fn settle_unrealized_pnl(value: ContractValue, pos: &Position, px: f64) -> f64 {
    value.in_settle(value.unrealized_pnl(pos.average_price, px, pos.size), px)
}

/// THE equity fold, the live core's law (`vike_execution::delta_equity`, so a backtest and a paper mount of one
/// book read the same bits): the `seed`, the `balance`, the `realized` PnL, and each booked symbol's unrealized PnL
/// at `leg(si)` = (value, position, price) in the ledger's money ([`settle_unrealized_pnl`]), summed by
/// `compensated_sum` in `book` order (each symbol's first fill first, the order of the core's
/// `Account::positions`). `OrderBrokerSimulator::equity_now`, the tick loop's peak (`StrategyEngine::run_ticks`)
/// and `rebuild_equity_curve` (`ledger_events.rs`) fold through it. The sum is `compensated_sum`'s own fold,
/// `CompensatedSum`, whose `#[inline]` steps are copied into each caller: `compensated_sum` itself is a generic thin
/// LTO left out of line in the tick loop's bench binary (21 instr per quote idle, 57 holding, 2026-12-02).
#[inline]
pub(crate) fn equity_of(
    seed: f64,
    balance: f64,
    realized: f64,
    book: &[usize],
    leg: impl Fn(usize) -> (ContractValue, Position, f64),
) -> f64 {
    // A flat book sums nothing: `CompensatedSum::total` of no item is `+0.0`, so this is the fold's own answer to the
    // bit, and a flat step skips the fold's tail (the carry test, and the jump into it that LLVM adds when it peels the
    // loop's first item: `sim --idle` and `tick-sim 0` +1 instr a step, 2026-12-09).
    if book.is_empty() {
        return vike_execution::delta_equity(seed, balance, realized, 0.0);
    }
    let mut unrealized = CompensatedSum::default();
    for &si in book {
        let (value, pos, price) = leg(si);
        unrealized.add(settle_unrealized_pnl(value, &pos, price));
    }
    vike_execution::delta_equity(seed, balance, realized, unrealized.total())
}

/// Why a strategy's tick came from the kept row (`OrderBrokerSimulator::kept_tick_read`'s bits): no dated
/// record at `now`, or a dated record that states no tick.
pub(crate) const KEPT_NO_RECORD: u8 = 1;
pub(crate) const KEPT_RECORD_WITHOUT_TICK: u8 = 2;

/// `grid`, unless it states no field at all: a grid of nothing is no grid.
pub(crate) fn grid_stating_any(grid: vike_model::Grid) -> Option<vike_model::Grid> {
    [grid.tick_size, grid.lot_size, grid.min_notional, grid.min_qty]
        .iter()
        .any(Option::is_some)
        .then_some(grid)
}

impl OrderBrokerSimulator {
    /// Whether the run's series is a trade-count one (decision 0315), whose bars carry their closes. Not generic, so a
    /// program builds it once, whatever strategies it runs.
    #[inline]
    pub(crate) fn is_counted(&self) -> bool {
        self.bars.first().is_some_and(|series| series.closes().is_some())
    }

    /// The close of a trade-count run's bar `i` (its one slot's); `0` when the series carries no closes, which
    /// `StrategyEngine::run_counted` refused before its loop.
    #[inline]
    pub(crate) fn count_close(&self, i: usize) -> i64 {
        self.bars[0].closes().map_or(0, |closes| closes[i])
    }

    /// **The bar a fill of `symbols[si]` at `ts` is booked in** (its closed trades): the last bar of the series opened
    /// at or before `ts`, `0` before the first and with none; a tick run's series is its CLOSED bars
    /// (`StrategyEngine::run_ticks`), so there the last bar closed by the fill. Asked first at the series' newest bar,
    /// where a tick run's fills land, then at the step's own bar, where a bar run's land, before any search: a bar
    /// run searched its whole series on every fill until then.
    ///
    /// A TRADE-COUNT run (decision 0315) books a fill in the bar of the step it happens in and never a later one, as
    /// live does (the owner's Т1 and Т2, 2026-12-02): its next bars may open in the fill's millisecond (a burst, or a
    /// close fill whose next bar's first trade shares it), and none of them had begun. Its close fill is the bar
    /// before the step's: the close pass walks at the next step's head, and a count run rebalances nothing, so it has
    /// no close pass at its own step's end. A close fill never takes the step's answer, so a time series' (at the next
    /// open, or at a gap's close) is the search's, as before.
    pub(crate) fn fill_bar(&self, si: usize, ts: i64) -> usize {
        let (bars, i) = (&self.bars[si], self.step);
        match bars.last() {
            // no bar (a tick run before its first close, or one with no bars)
            None => return 0,
            // a count series' newest bar is its own step's only up to it (the search's tail caps it)
            Some(b) if b.timestamp <= ts && bars.closes().is_none() => return bars.len() - 1,
            Some(_) => {}
        }
        if self.fill_mode != FillMode::Close
            && bars.get(i).is_some_and(|b| b.timestamp <= ts)
            && bars.get(i + 1).is_some_and(|b| b.timestamp > ts)
        {
            return i;
        }
        self.fill_bar_past_step(si, ts)
    }

    /// [`Self::fill_bar`] for a fill its step's own bar does not hold, or a close fill: the series' newest bar when it
    /// opened by `ts`, else the search; a trade-count run's never past the bar of its step.
    fn fill_bar_past_step(&self, si: usize, ts: i64) -> usize {
        let bars = &self.bars[si];
        let bar = if bars.last().is_some_and(|b| b.timestamp <= ts) {
            bars.len() - 1
        } else {
            bars.partition_point(|b| b.timestamp <= ts).saturating_sub(1)
        };
        if !self.is_counted() {
            return bar;
        }
        let own = match self.fill_mode {
            FillMode::Close => self.step.saturating_sub(1),
            _ => self.step,
        };
        bar.min(own)
    }

    /// Move the clock to `now`, every drop pushed since the clock last moved stamped first with the time
    /// it was refused at ([`Self::stamp_drops`]). The run loops move the clock only through here, but for the tick
    /// loop's common move and the bar loop's every move, which write these two steps in place
    /// (`StrategyEngine::tick_clock_to`, `StrategyEngine::run_bars` with `StrategyEngine::step_rare`).
    pub(crate) fn set_now(&mut self, now: i64) {
        self.stamp_drops();
        self.now = now;
    }

    /// Stamp every drop [`Self::dropped`] gained since the last stamp with [`Self::now`], the time it was
    /// refused at ([`Self::dropped_at`]). A run calls it once more before its result is read.
    /// `#[inline]`: the tick loop's clock calls it (`StrategyEngine::tick_clock_to`); left to thin LTO it went out of
    /// line with an edit in other crates and the loop spilled `self`, +7 instr a quote (F0 2026-12-22, `tick-sim`).
    #[inline]
    pub(crate) fn stamp_drops(&mut self) {
        self.dropped_at.resize(self.dropped.len(), self.now);
    }

    /// The time an order sent now is JUDGED at: a bar step's close in its decision (`on_bar`, `on_bar_step` and the
    /// capped verbs they leave, [`Self::deciding`] at the step's close point), as the live core judges a bar step's
    /// (`bar_step_close`, decision 0271); the clock ([`Self::now`]) everywhere else: a fill under delivery
    /// (`InBar::delivering`), the step's fills before its close (`Self::index` short of `Self::step`), the engine's
    /// own work ([`Self::engine_work`]), the tick lane. Asked only where an order is judged or dropped, so the bar
    /// loop keeps the clock at the open and pays nothing for it; the clock itself on a run that states no bar length.
    /// `inline(always)`: field loads in each order site's frame, never a call handed the broker; out of line F0 sim
    /// +0.4 to +0.6 instr/bar (2026-12-23, `crate::refusals::drop_order`).
    #[inline(always)]
    pub(crate) fn judge_now(&self) -> i64 {
        let deciding = self.deciding && self.in_bar.delivering().is_none() && !self.engine_work;
        if deciding && self.index == self.step { self.inputs.close_of(self.now) } else { self.now }
    }

    /// `(clock, judged)`: [`Self::now`] and [`Self::judge_now`], what a drop is stamped by
    /// (`crate::refusals::push_drop_judged`).
    /// `inline(always)`: as [`Self::judge_now`], in every `drop_order!` site's cold branch; out of line F0 sim +0.4 to
    /// +0.6 instr/bar (2026-12-23).
    #[inline(always)]
    pub(crate) fn drop_clock(&self) -> (i64, i64) {
        (self.now, self.judge_now())
    }

    /// `symbol`'s index, `""` the mounted one as on the order seam ([`Self::seam_si`], decision
    /// 0277: the meaning the live broker gives it); a symbol the run does not hold panics.
    pub(super) fn index(&self, symbol: &str) -> usize {
        self.seam_si(symbol).unwrap_or_else(|| panic!("unknown symbol {symbol:?}"))
    }

    /// The index of the symbol a `vike_model::OrderBroker` verb names: `""` is the mounted one
    /// ([`Self::HFT_SI`]; a portfolio run's mount's own, `Self::own_slot`), any other its own; `None`
    /// for a symbol the run does not hold.
    pub(super) fn seam_si(&self, symbol: &str) -> Option<usize> {
        match symbol {
            "" => Some(self.own_slot()),
            named => self.symbols.iter().position(|s| s == named),
        }
    }

    /// The run slot the strategy's symbol `id` names: the current mount's symbol `id` (`Self::slot_of`; on a
    /// plain run `id` itself, [`SymbolId::OWN`] the mounted one, [`Self::HFT_SI`]); `None` past its universe,
    /// which every read answers as a symbol not traded and every verb refuses.
    #[inline]
    pub(super) fn id_si(&self, id: SymbolId) -> Option<usize> {
        let si = self.slot_of(id.index());
        // `symbol` is indexed like `symbols`: checked against the table the reads then index, the check is their
        // bounds check too
        (si < self.symbol.len()).then_some(si)
    }

    /// The text `id` is recorded under: its symbol's name, or for an id past the universe its words
    /// (`vike_model::OutsideNames::words`: an outside name's exact text) (a refusal's words and its `dropped` row;
    /// never a lookup).
    pub(super) fn id_text(&self, id: SymbolId) -> String {
        match self.id_si(id) {
            Some(si) => self.symbols[si].clone(),
            None => self.outside.borrow().words(id),
        }
    }

    /// A forecast on `id`, past the universe, refused (`OrderBroker::publish_forecast`): said at `warn!` once per
    /// name, in words naming its text (`vike_model::OutsideNames::refuse_forecast`).
    #[cold]
    pub(super) fn refuse_forecast(&self, id: SymbolId) {
        if let Some(said) = self.outside.borrow_mut().refuse_forecast(id) {
            tracing::warn!(target: "vike_simulator::broker", "{said}");
        }
    }

    /// The door's answer for `name`, a text the universe does not hold (`OrderBroker::symbol`): its own id outside
    /// the universe, from the run's table, said at `warn!` at its first ask.
    #[cold]
    pub(super) fn outside_id(&self, name: &str) -> SymbolId {
        let (id, said) = self.outside.borrow_mut().door(name);
        if let Some(said) = said {
            tracing::warn!(target: "vike_simulator::broker", symbol = name, "{said}");
        }
        id
    }

    /// The PIT grid for `symbols[si]` at `ts`, or `None` when there is no filter source, no venue
    /// key, or no record — in which case the fill path stays unconstrained.
    pub(super) fn grid_for(&self, si: usize, ts: i64) -> Option<SymbolProperties> {
        let (venue, f) = (self.venue.as_deref()?, self.properties.as_ref()?);
        f(venue, &self.symbols[si], ts)
    }

    /// The per-symbol VENUE HOLD table in NANOSECONDS the latency gate arms with, indexed like
    /// [`Self::symbols`] — each market's `SymbolProperties::taker_hold_ms` at `ts`, resolved ONCE
    /// through the same PIT [`StrategyEngineConfig::properties`] seam the fill grid uses (so a replay reads
    /// the hold the venue declared for that market, not a global constant).
    ///
    /// `ts` is the RUN START, not each action's stamp: a venue hold is a standing property of the
    /// market, and re-resolving it per submitted action would put a PIT lookup on the order path
    /// and let the in-flight queue's ordering drift mid-run.
    ///
    /// Returns EMPTY — the byte-identical, frozen path — with no properties source, no venue key,
    /// or when no symbol declares a hold (which is every venue but Polymarket).
    pub(crate) fn taker_hold_table_ns(&self, ts: i64) -> Vec<i64> {
        if self.venue.is_none() || self.properties.is_none() {
            return Vec::new();
        }
        let table: Vec<i64> = (0..self.symbols.len())
            .map(|si| {
                self.grid_for(si, ts)
                    .map_or(0, |p| i64::from(p.taker_hold_ms).saturating_mul(1_000_000))
            })
            .collect();
        if table.iter().all(|&h| h == 0) { Vec::new() } else { table }
    }

    /// The perp funding rate for `symbols[si]` at `ts` from the optional
    /// [`StrategyEngineConfig::funding_source`] seam, or `None` when there is no source, no venue key, or
    /// no funding event at this ts — in which case the bar charges no funding.
    pub(crate) fn funding_rate_for(&self, si: usize, ts: i64) -> Option<f64> {
        let (venue, f) = (self.venue.as_deref()?, self.funding_source.as_ref()?);
        f(venue, &self.symbols[si], ts)
    }

    /// Does `symbols[si]` take its funding from [`StrategyEngineConfig::funding_schedule`]? The
    /// [`StrategyEngineConfig::funding_source`] is then not asked for it.
    pub(crate) fn has_funding_schedule(&self, si: usize) -> bool {
        self.funding_schedule.get(si).is_some_and(Option::is_some)
    }

    /// Whether a scheduled funding of `symbols[si]` is due at or before `ts` and not yet charged:
    /// [`Self::charge_funding_schedule`]'s first test, which the tick loop asks per event so its call to that charge
    /// sits on the rare branch only (`run_ticks`' `charge_funding`).
    #[inline]
    pub(crate) fn funding_due(&self, si: usize, ts: i64) -> bool {
        let Some(Some(list)) = self.funding_schedule.get(si) else { return false };
        list.get(self.funding_next[si]).is_some_and(|c| c.timestamp_ms <= ts)
    }

    /// Charge every scheduled funding of `symbols[si]` due at or before `ts` and not yet charged, on
    /// the position held NOW (the caller runs this before the step's or tick's fills), each at its own
    /// mark, else at `price` (the bar's open, the tick's price), through
    /// `ContractValue::funding`. Folds `cash` and `funding_paid` and emits the
    /// mirror row exactly as the bar rule does. No-op without a schedule.
    pub(crate) fn charge_funding_schedule(&mut self, si: usize, ts: i64, price: f64) {
        loop {
            let Some(Some(list)) = self.funding_schedule.get(si) else { return };
            let Some(&charge) = list.get(self.funding_next[si]).filter(|c| c.timestamp_ms <= ts)
            else {
                return;
            };
            self.funding_next[si] += 1;
            let size = self.symbol[si].pos.size;
            if size == 0.0 {
                continue;
            }
            let mark = charge.mark.unwrap_or(price);
            let fc = self.value_of_index(si).funding(size, mark, charge.rate);
            self.cash -= fc;
            self.balance -= fc;
            self.log_ledger(si, LedgerEventKind::Funding { amount: fc });
            self.funding_paid -= fc;
            if fc != 0.0
                && let Some(sink) = &mut self.mirror_funding
            {
                sink.push(super::state::MirrorFunding {
                    symbol: self.symbols[si].clone(),
                    amount: -fc,
                    timestamp: charge.timestamp_ms,
                });
            }
        }
    }

    // --- membership / caps ---

    pub fn is_active(&self, symbol: &str) -> bool {
        self.is_active_index(self.index(symbol))
    }

    pub(crate) fn is_active_index(&self, si: usize) -> bool {
        match &self.active_mask {
            None => true,
            Some(mask) => {
                let symbol = &self.symbols[si];
                mask.iter().find(|(s, _)| s == symbol).map(|(_, m)| m[self.step]).unwrap_or(true)
            }
        }
    }

    // --- binary-resolution latch (the opt-in `StrategyEngineConfig::resolution` lane) ---

    /// Has `symbol` already resolved in this run (see [`StrategyEngineConfig::resolution`])? Once true it
    /// stays true — the market is settled, so the engine REFUSES every further order for it on
    /// both lanes. Always `false` when no resolution source is configured. A strategy can read
    /// this before quoting to avoid pushing orders that would be dropped.
    ///
    /// Total: an UNKNOWN symbol answers `false` rather than panicking (unlike the write verbs'
    /// `index()`) — see the body for why a predicate differs from a write verb here.
    pub fn is_resolved(&self, symbol: &str) -> bool {
        // TOTAL on purpose — an unknown symbol is `false`, not a panic. This is public read-only
        // getter surface a strategy calls to decide whether to quote, typically from inside
        // `on_fill` / `on_bar` where a panic aborts the whole backtest. The engine's other
        // `index()` callers are WRITE verbs, where an unknown symbol is a genuine strategy bug
        // worth failing loudly on; a predicate has an honest answer for a symbol this run never
        // registered — it has not resolved here — so it returns that instead.
        match self.symbols.iter().position(|s| s == symbol) {
            Some(si) => self.is_resolved_index(si),
            None => false,
        }
    }

    /// `resolved` is EMPTY unless a resolution source is configured, so the default (parity-gated)
    /// order-intake path costs exactly one `is_empty` branch and never indexes.
    #[inline]
    pub(crate) fn is_resolved_index(&self, si: usize) -> bool {
        !self.resolved.is_empty() && self.resolved[si]
    }

    /// Latch `symbols[si]` as resolved (idempotent). Called by the engine's resolution sweep
    /// BEFORE it settles, so the settlement's own `on_fill` re-entry is already refused.
    pub(crate) fn mark_resolved(&mut self, si: usize) {
        if !self.resolved.is_empty() {
            self.resolved[si] = true;
        }
    }

    // --- option-expiry payout (the opt-in `StrategyEngineConfig::option_specs` lane) ---

    /// The PER-CONTRACT intrinsic settlement value for `symbols[si]` when it is a configured option
    /// that has expired at/before `probe_timestamp`, and the underlying's mark `u` it was read against
    /// (what a delivery fee is a share of, [`StrategyEngineConfig::delivery_fees`]), else `None`.
    /// CALL → `max(0, u − strike)`, PUT → `max(0, strike − u)`, where `u` is the engine's own mark
    /// for the option's `underlying` symbol ([`Self::price_of`] — the same last-seen-price field
    /// `equity_now` marks against).
    ///
    /// Returns `None` — the option is NOT settled — when: there is no source; the symbol is not an
    /// option (the source returns `None`); the spec names NO underlying (`underlying: None`, also
    /// reported once per symbol with a `tracing` warning — the rule is
    /// `crates/vike-simulator/src/engine/settlement.rs`'s module doc); the option has not yet expired
    /// (`probe_timestamp < expiry_ms`); the `underlying` names no registered symbol (no mark to settle
    /// against); or the underlying has NO PRICE yet, its mark not a finite price above zero (the rule
    /// `judge_exercise` refuses an exercise by): a tick run's symbol is marked `0.0` until its first
    /// event, and a put settled against that would be paid its whole strike. Such an option stays held
    /// and is probed again at the next event; the run's data warnings say so once
    /// ([`Self::report_option_unsettled`]).
    ///
    /// The per-contract value is intentionally NOT scaled by the contract size here — the shared
    /// [`Self::settle_at_payout`] fold applies the option symbol's multiplier (its contract size) to
    /// `qty × payout`, exactly as it did on the entry fill, so
    /// `max(0, u − K)·contract_size·qty` falls out with no second scaling and no risk of
    /// double-applying it.
    pub(crate) fn option_payout(&mut self, si: usize, probe_timestamp: i64) -> Option<(f64, f64)> {
        let source = self.option_specs.as_ref()?;
        let spec = source(&self.symbols[si])?;
        let Some(underlying) = spec.underlying.as_deref() else {
            if self.report_option_unsettled(si) {
                tracing::warn!(
                    symbol = %self.symbols[si],
                    "option spec names no underlying: the option has no engine mark to settle \
                     against, so a position in it is NOT settled at expiry and stays held (marked at \
                     its own last price); give the spec an `underlying` that is a registered symbol \
                     of the run"
                );
            }
            return None;
        };
        if probe_timestamp < spec.expiry_ms {
            return None;
        }
        let under_si = self.symbols.iter().position(|s| s == underlying)?;
        let u = self.symbol[under_si].price;
        if !(u.is_finite() && u > 0.0) {
            if self.report_option_unsettled(si) {
                let note = NoteSimulatorData::OptionUnsettled {
                    symbol: self.symbols[si].clone(),
                    expiry_ms: spec.expiry_ms,
                    underlying: underlying.to_string(),
                    at: probe_timestamp,
                };
                self.data_warnings.push(DataWarning::of(&note));
            }
            return None;
        }
        Some((vike_options::intrinsic(spec.right, spec.strike, u), u))
    }

    /// Latch `symbols[si]`'s "could not settle, said so" (`option_unsettled_reported`): `true` on the
    /// first call only, so a probe at every event reports once.
    fn report_option_unsettled(&mut self, si: usize) -> bool {
        self.option_unsettled_reported.get_mut(si).is_some_and(|r| !std::mem::replace(r, true))
    }

    /// The ONE order-intake choke point for the `pending` book, a quote's included: push `o`
    /// onto `symbols[si]`'s book UNLESS that symbol has resolved, in which case the order is REFUSED.
    /// Resolution is terminal — the market cannot trade again — so a strategy that submits from
    /// inside `on_fill` (the classic re-hedge / re-enter pattern) can never re-open a position in
    /// a market that settled in this very step, which would otherwise fill against the resolution
    /// bar's stale price and be settled again on the next step.
    ///
    /// Refusals are deliberately NOT recorded in `dropped`: a maker re-quoting on every tick after
    /// resolution would grow that diagnostics vec without bound. [`Self::is_resolved`] is the read
    /// a strategy or test uses instead, and the settlement itself is in [`Self::settlements`].
    ///
    /// It is also where an order submitted inside [`Self::submit_released`] is HELD instead
    /// (`OrderBrokerSimulatorSymbolState::held`, with the gate terms `Self::gate_order` deferred): the accept-time
    /// refusals run now, in words, in `dropped` — a release not in the future
    /// (`vike_model::lifetime_refusal`'s words), a price condition read on another venue (the run
    /// names an instrument by its symbol alone) and one on a symbol the run does not carry (it could
    /// never be met).
    ///
    /// A trigger joins the book on the grid (`Self::triggers_on_grid`), so it fires where a venue
    /// would have rested it.
    #[inline]
    pub(super) fn push_pending(&mut self, si: usize, mut o: OrderResting) {
        // a portfolio run's every order names its mount (`mounts.rs`); a plain run mints as before
        if o.qid == 0 && self.is_mounted() {
            o.qid = self.next_queue_id();
        }
        if self.is_resolved_index(si) {
            return;
        }
        self.triggers_on_grid(si, &mut o);
        if let Some(release) = self.releasing {
            self.hold_released(si, o, release);
            return;
        }
        // Opt-in latency gate (tick replay only; `None` everywhere else = the frozen path).
        if self.latency.is_some() {
            let desc = vike_fills::latency::LatencyOrder::new(o.side, o.size, o.price);
            let (now, size, weight) = (self.now, o.size, o.weight);
            let g = self.latency.as_mut().expect("checked Some");
            let sent = g.submit(
                now,
                &desc,
                vike_fills::latency::LatencyModelInFlightAction::Push { si, order: o },
            );
            if !sent {
                self.record_latency_reject(si, size, weight);
            }
            return;
        }
        // last, unless `InBarRules::queue_order` places it
        let at = self.queue_at(si, &o);
        self.symbol[si].pending.insert(at, o);
    }

    /// [`Self::push_pending`] of `o`, sent inside `release` ([`Self::submit_released`]): its accept-time refusals
    /// judged at the time it is judged ([`Self::judge_now`]), else held. Out of line, so an order sent outside a
    /// release pays nothing for it.
    #[cold]
    #[inline(never)]
    fn hold_released(&mut self, si: usize, o: OrderResting, release: vike_model::OrderRelease) {
        let gate = self.held_terms.take();
        let (market, gtc) = (vike_model::OrderType::Market, vike_model::TimeInForce::Gtc);
        let foreign =
            release.price.filter(|c| !self.symbols.iter().any(|s| s == c.symbol.as_str()));
        // decision 0267's 2.13: reopens when the simulator keys an instrument by (venue, symbol)
        let on_venue: Option<Refused> = release
            .price
            .and_then(|c| c.venue)
            .map(|venue| RefusalBacktestOrder::ConditionOtherVenue { venue }.into());
        let now = self.judge_now();
        let why = vike_model::lifetime_refusal(&market, gtc, None, Some(release), now)
            .map(Refused::from)
            .or(on_venue)
            .or_else(|| {
                foreign.map(|c| {
                    RefusalBacktestOrder::ConditionSymbolNotInRun { symbol: c.symbol }.into()
                })
            });
        match why {
            Some(why) => drop_order!(self, &self.symbols[si], &why, o.size, o.weight),
            None => self.symbol[si].held.push(OrderHeldEntry { release, gate, order: o }),
        }
    }

    /// The owner's G1, where the simulator fires a stop itself: `o`'s trigger (a stop's, a
    /// stop-limit's, a take-profit's) and the protective stop an entry carries
    /// (`OrderResting::stop`, a stop of the closing side) go on the grid the gate holds
    /// `symbols[si]` to ([`Self::tick_of`]) by the live gate's own rule
    /// (`vike_risk::trigger_on_grid`). No grid: as stated, byte for byte.
    fn triggers_on_grid(&self, si: usize, o: &mut OrderResting) {
        use vike_model::{OrderKind, OrderType};
        let trigger_kind =
            matches!(o.kind, OrderKind::Stop | OrderKind::StopLimit | OrderKind::TakeProfit);
        if !trigger_kind && o.stop.is_none() {
            return; // no level to put on the grid, so no grid lookup
        }
        let tick = self.tick_of(si);
        vike_risk::working_trigger_on_grid(o, tick);
        let side = -o.side;
        o.stop = o.stop.map(|s| vike_risk::trigger_on_grid(&OrderType::Stop, side, s, tick));
    }

    /// The tick the gate holds `symbols[si]` to now ([`Self::gate_grid`]): never the kept row's, which a
    /// strategy alone reads.
    pub(super) fn tick_of(&self, si: usize) -> Option<f64> {
        self.gate_grid(si).and_then(|g| g.tick_size)
    }

    /// The grid this broker's pre-trade gate holds `symbols[si]` to: the instrument data's point-in-time
    /// properties at [`Self::judge_now`] when a properties source is configured (the lookup the gate refresh and the
    /// fill path read), else an armed gate's own `risk_limits`. `None` with neither, with no record then, or for an
    /// unknown index; a grid that states nothing is `None` too.
    pub(crate) fn gate_grid(&self, si: usize) -> Option<vike_model::Grid> {
        if si >= self.symbols.len() {
            return None;
        }
        let grid = if self.venue.is_some() && self.properties.is_some() {
            // limits built from one record hold no per-symbol row: their grid is the record's, whatever the symbol
            let limits =
                vike_model::RiskLimits::from_properties(&self.grid_for(si, self.judge_now())?);
            limits.symbol_limits_at(None).grid
        } else {
            self.risk_gate.as_ref()?.limits.grid_for(self.symbol_of(si))
        };
        grid_stating_any(grid)
    }

    /// The lot [`Self::gate_grid`] holds `symbols[si]` to, what a fill's position is put on, in a run that holds one
    /// ([`Self::lot_held`], the one flag a fill tests first): the dated record's under a properties source, else the
    /// gate's limits', read with no grid built (`vike_model::RiskLimits::lot_for`). Out of line: a run with no lot never
    /// calls it.
    #[inline(never)]
    pub(crate) fn held_lot(&self, si: usize) -> Option<f64> {
        if self.venue.is_some() && self.properties.is_some() {
            return self.gate_grid(si)?.lot_size;
        }
        self.risk_gate.as_ref()?.limits.lot_for(self.symbol_of(si))
    }

    /// The tick a STRATEGY reads for `symbols[si]` (`vike_model::OrderBroker::instrument_grid`; the owner's
    /// ruling of 2026-11-19): the tick the run's `risk_limits` state, else the dated record's (the gate's
    /// under a properties source, else [`Self::dated_record`]), else the CURRENT kept row's
    /// ([`StrategyEngineConfig::kept_ticks`], noted for the run's data warnings), else none.
    pub(crate) fn strategy_tick(&self, si: usize, gate: Option<vike_model::Grid>) -> Option<f64> {
        let stated = self.stated_tick_by_si.get(si).copied().flatten();
        stated.or_else(|| gate?.tick_size).or_else(|| {
            let snapping = self.venue.is_some() && self.properties.is_some();
            let record = if snapping { None } else { self.dated_record(si) };
            if let Some(Some(tick)) = record {
                return Some(tick);
            }
            let kept = self.kept_tick_by_si.get(si).copied().flatten()?;
            let dated =
                record.is_some() || (snapping && self.grid_for(si, self.judge_now()).is_some());
            let why = if dated { KEPT_RECORD_WITHOUT_TICK } else { KEPT_NO_RECORD };
            let read = &self.kept_tick_read[si];
            read.set(read.get() | why);
            Some(kept)
        })
    }

    /// The dated properties record of `symbols[si]` in a run that does not snap
    /// ([`StrategyEngineConfig::dated_ticks`]): `None` with no record (or no source), else its tick, `None`
    /// when it states none. The record in force when `now`'s UTC day began, asked once per symbol per day.
    fn dated_record(&self, si: usize) -> Option<Option<f64>> {
        use vike_model::time::MS_PER_DAY;
        let (source, cell) = (self.dated_ticks.as_ref()?, self.dated_tick_day.get(si)?);
        let day = self.judge_now().div_euclid(MS_PER_DAY);
        let (asked, record) = cell.get();
        let record = if asked == day {
            record
        } else {
            let record = source(&self.symbols[si], day.saturating_mul(MS_PER_DAY));
            cell.set((day, record));
            record
        };
        record.map(|t| (t.is_finite() && t > 0.0).then_some(t))
    }

    /// One line in the run's data warnings for each symbol whose tick a strategy read from its CURRENT kept
    /// row ([`Self::strategy_tick`]), once per run: the end of each run loop calls it.
    pub(crate) fn note_kept_ticks(&mut self) {
        let snapping = self.venue.is_some() && self.properties.is_some();
        let dated = snapping || self.dated_ticks.is_some();
        for (si, read) in self.kept_tick_read.iter().enumerate() {
            let why = read.replace(0);
            let Some(tick) = self.kept_tick_by_si[si].filter(|_| why != 0) else { continue };
            // what is exactly true: a grid read carried it, whichever of its fields the reader used
            let symbol = self.symbols[si].clone();
            // a run that does not snap asks for the record in force when each UTC day began (`dated_record`)
            let note = match (dated, why, snapping) {
                (false, _, _) => NoteSimulatorData::KeptTickUndated { symbol, tick },
                (true, KEPT_NO_RECORD, true) => {
                    NoteSimulatorData::KeptTickNoRecordForDates { symbol, tick }
                }
                (true, KEPT_NO_RECORD, false) => {
                    NoteSimulatorData::KeptTickNoRecordForDays { symbol, tick }
                }
                (true, KEPT_RECORD_WITHOUT_TICK, _) => {
                    NoteSimulatorData::KeptTickRecordWithoutTick { symbol, tick }
                }
                (true, _, true) => NoteSimulatorData::KeptTickMixedDates { symbol, tick },
                (true, _, false) => NoteSimulatorData::KeptTickMixedDays { symbol, tick },
            };
            self.data_warnings.push(DataWarning::of(&note));
        }
    }

    /// Release every held order of `symbols[si]` whose release holds at `ts` (`Release::holds`, a
    /// price condition read on [`Self::release_price`]), as the live core's release timer does: in
    /// release-time order, each is judged by the pre-trade gate NOW, against the account as it is at
    /// its release, and placed as [`Self::push_pending`] places any order, so it takes part in the
    /// event at `ts`. Every fill lane calls this before its pass over `pending`. The simulator holds
    /// no lifetime on any order, so no expiry can pass while one is held (the core's other release
    /// check). One `is_empty` while nothing is held.
    pub(crate) fn release_held(&mut self, si: usize, ts: i64) {
        if self.symbol[si].held.is_empty() {
            return;
        }
        let held = std::mem::take(&mut self.symbol[si].held);
        let (mut due, still): (Vec<OrderHeldEntry>, Vec<OrderHeldEntry>) =
            held.into_iter().partition(|h| h.release.holds(ts, |s| self.release_price(s.as_str())));
        due.sort_by_key(|h| h.release.at);
        // The due orders stay held behind the ones not due while each is released in turn, so the mount leverage cap
        // counts the others of this moment still held beside the one it judges, as live's held releases do.
        let kept = still.len();
        self.symbol[si].held = still;
        self.symbol[si].held.extend(due);
        while self.symbol[si].held.len() > kept {
            let OrderHeldEntry { gate, mut order, .. } = self.symbol[si].held.remove(kept);
            if let Some(SizingGateTerms { order_type, price, trigger }) = gate {
                let (side, size, weight) = (order.side, order.size, order.weight);
                // judged outside a hook: under the mount that placed it (`mounts.rs`)
                let hook = std::mem::replace(&mut self.mount, Self::mount_of(order.qid));
                // the mount leverage cap first, the order as live judges each release, at the one price of its terms:
                // its refusal ENDS the held order as live's does, heard (`Self::end_refused_release`)
                let terms = (price, trigger);
                let leg = [vike_risk::mount_leverage_resting_leg(
                    side,
                    size,
                    terms,
                    order.discretionary_amount,
                )];
                if let Some(why) = self.leverage_refusal(&[(si, &leg[..])], &[]) {
                    self.mount = hook;
                    self.end_refused_release(si, &order, why);
                    continue;
                }
                order.size = self.gate_order(si, side, size, weight, order_type, price, trigger);
                self.mount = hook;
                if order.size <= 0.0 {
                    continue;
                }
            }
            self.push_pending(si, order);
        }
    }

    /// A held order the mount leverage cap refused at its release ENDS, as the live core ends it (a
    /// journaled cancel of the held order): the refusal is recorded in [`Self::dropped`], and the order's mount
    /// hears `Canceled` for `CancelCause::ReleaseRefused` under the order's id. An inherent verb's
    /// order (every held verb today places one: the seam's orders take no release) has no id and reports no event.
    fn end_refused_release(
        &mut self,
        si: usize,
        order: &OrderResting,
        why: vike_risk::RefusalExecutionRisk,
    ) {
        drop_order!(self, &self.symbols[si], &why, order.size, order.weight);
        let Some(key) = order.strategy_id else { return };
        let cause = vike_model::events::CancelCause::ReleaseRefused;
        self.file_event(key, vike_model::OrderEventKind::Canceled { cause, error: None });
        self.unfile_order(key);
    }

    /// Record an order-path action the latency model REJECTED (a negative entry latency: the
    /// request never reached the matching engine) in the existing `dropped` diagnostics channel,
    /// under the kind `"latency_reject"` — the same convention `"volume_cap"` uses.
    ///
    /// Without this a calibrated series with a rejection burst silently swallows a large fraction
    /// of a strategy's orders and the run reports nothing, leaving "why did my maker stop quoting"
    /// undiagnosable. Bounded by the number of actions the strategy issues, unlike the
    /// post-resolution refusals `push_pending` deliberately does not record.
    pub(super) fn record_latency_reject(&mut self, si: usize, size: f64, weight: f64) {
        let why = vike_model::RefusalOrderDenial::LatencyReject;
        drop_order!(self, &self.symbols[si], &why, size, weight);
    }

    /// Apply ONE delivered in-flight action — the drain's per-action dispatch. Each arm is the
    /// zero-latency body of the matching strategy verb, so the delayed path and the immediate
    /// path share their semantics verbatim (including the resolution refusal, re-checked HERE
    /// because a market can resolve while an action is still in flight).
    pub(crate) fn apply_in_flight(
        &mut self,
        action: vike_fills::latency::LatencyModelInFlightAction,
    ) {
        use vike_fills::latency::LatencyModelInFlightAction as A;
        match action {
            A::Push { si, order } => {
                if !self.is_resolved_index(si) {
                    self.symbol[si].pending.push(order);
                }
            }
            A::CancelAll { si } => self.pull_book_orders(si),
            A::ModifyQueueId { si, qid, new_qty, new_price, new_trigger } => {
                self.modify_queue_id(si, qid, new_qty, new_price, new_trigger);
            }
            A::CancelQueueId { si, qid } => self.cancel_queue_id(si, qid),
        }
    }

    // The three open-position caps below count POSITIONS (`pos.size != 0.0`), never resting or
    // in-flight orders, and are consulted at FILL time (`dispatch_fill`), not at submit. The
    // opt-in latency gate is therefore inert for them by construction: an order held in flight is
    // no more a position than the resting `pending` order it would otherwise have been, and by the
    // time it can breach a cap it has been delivered and filled through the same check. This is
    // NOT the shape `cap_to_leverage` has — that one is a pre-trade check that sums PENDING
    // notional, so it does have to see the in-flight queue (see there).
    pub(crate) fn at_open_cap(&self) -> bool {
        let cap = self.max_open_positions;
        cap != 0 && self.symbol.iter().filter(|st| st.pos.size != 0.0).count() >= cap
    }

    pub(crate) fn at_long_cap(&self) -> bool {
        let cap = self.max_open_long;
        cap != 0 && self.symbol.iter().filter(|st| st.pos.size > 0.0).count() >= cap
    }

    pub(crate) fn at_short_cap(&self) -> bool {
        let cap = self.max_open_short;
        cap != 0 && self.symbol.iter().filter(|st| st.pos.size < 0.0).count() >= cap
    }

    // --- ATR helper ---

    /// Mean true range over the last `n` bars up to (and including) the current step.
    pub(super) fn atr(&self, si: usize, n: usize) -> f64 {
        let bars = &self.bars[si];
        if bars.is_empty() {
            return 0.0;
        }
        let end = self.step + 1;
        let start = 1.max(end.saturating_sub(n));
        if end < 2 {
            return 0.0;
        }
        let mut trs: Vec<f64> = Vec::new();
        for i in start..end {
            let bar = &bars[i];
            let previous_close = bars[i - 1].close;
            let tr = (bar.high - bar.low)
                .max((bar.high - previous_close).abs())
                .max((bar.low - previous_close).abs());
            trs.push(tr);
        }
        if trs.is_empty() { 0.0 } else { compensated_sum(trs.iter().copied()) / trs.len() as f64 }
    }

    // --- reads ---

    pub fn position_of(&self, symbol: &str) -> Position {
        self.symbol[self.index(symbol)].pos
    }

    pub fn price_of(&self, symbol: &str) -> f64 {
        self.symbol[self.index(symbol)].price
    }

    /// `symbols[si]`'s LINEAR factor, read off its contract value ([`Self::value_of_index`]), never a
    /// second store: an unlisted symbol's value is `ContractValue::linear` of its multiplier, so this
    /// is that multiplier bit for bit. TEST-ONLY: every money site of the engine reads the value's own
    /// methods (owner, 2026-11-09), so only the verbatim copies of the code they replaced
    /// (`crates/vike-simulator/src/engine/tests/liquidation_fold.rs`) read the bare factor.
    #[cfg(test)]
    #[inline]
    pub(crate) fn multiplier_of_index(&self, si: usize) -> f64 {
        self.value_by_si[si].per_unit
    }

    /// `symbols[si]`'s contract value ([`StrategyEngineConfig::contract_values`]): `ContractValue::linear` of
    /// its multiplier for every symbol the run did not list, so a ledger site that reads it books a
    /// linear symbol bit for bit as it did through the bare multiplier.
    #[inline]
    pub(crate) fn value_of_index(&self, si: usize) -> ContractValue {
        self.value_by_si[si]
    }

    /// [`Self::after_step`]'s bit: the closed-trade ledger is marked each bar and reported.
    pub(crate) const AFTER_STEP_CLOSED_TRADES: u8 = 1;
    /// [`Self::after_step`]'s bit: a rebalance is in flight, released after the step's hooks.
    pub(crate) const AFTER_STEP_REBALANCE: u8 = 2;
    /// [`Self::after_step`]'s bit: a capped hook's lists and modifies wait for its end ([`Self::hook_verbs`]).
    pub(crate) const AFTER_STEP_HOOK_VERBS: u8 = 4;
    /// [`Self::after_step`]'s bit: a mount latched this step, and live has delivered the `Canceled` of its orders by the
    /// step's end ([`Self::retire_latch_keys`]).
    pub(crate) const AFTER_STEP_LATCH: u8 = 8;

    /// Whether [`StrategyEngineConfig::closed_trades`] was stated: the ledger is marked each bar and reported.
    #[inline]
    pub(crate) fn closed_trade_report(&self) -> bool {
        self.after_step & Self::AFTER_STEP_CLOSED_TRADES != 0
    }

    /// The closed-trade statistics ([`StrategyEngineConfig::closed_trades`]), the open lots marked at each
    /// symbol's last price; `None` when the run did not arm them. Called once, at the end of a run.
    pub(crate) fn closed_trade_metrics(&self) -> Option<vike_trade_ledger::TradeClosedMetrics> {
        if !self.closed_trade_report() {
            return None;
        }
        let mut m = self.closed_trades.metrics(|symbol| self.ledger_mark(symbol));
        // A count of what the engine already did, no behaviour of its own.
        m.account.margin_calls = self.shortfall_cover_fills as usize;
        Some(m)
    }

    /// `symbol`'s last price and contract value, what a closed-trade ledger marks its open lots at: its slot
    /// found by its handle, every slot interned at construction once the report is armed (the only time a
    /// ledger is marked: [`Self::closed_trade_report`]).
    pub(crate) fn ledger_mark(&self, symbol: Symbol) -> Option<(f64, ContractValue)> {
        let si = self.symbol_keys.iter().position(|k| *k == Some(symbol))?;
        Some((self.symbol[si].price, self.value_of_index(si)))
    }

    /// Step `step`'s bars are done: the closed-trade ledger ([`StrategyEngineConfig::closed_trades`]) meets
    /// each symbol's bar walk, then samples the equity at `ts` with every symbol at its close; so does
    /// each mount's of a portfolio run. A no-op when the run did not arm it.
    pub(crate) fn mark_closed_trades(&mut self, step: usize, ts: i64) {
        if !self.closed_trade_report() {
            return;
        }
        // Every slot was interned at construction, the report armed (`StrategyEngine::new_shared`).
        let (keys, bars) = (&self.symbol_keys, &self.bars);
        let (symbol_name, values) = (&self.symbol, &self.value_by_si);
        let mark = |ledger: &mut vike_trade_ledger::TradeClosedLedger| {
            for (si, key) in keys.iter().enumerate() {
                let Some(symbol) = *key else { continue };
                let b = &bars[si][step];
                let walk = b.path_points();
                ledger.mark_bar(symbol, step, &walk);
            }
            ledger.mark_close(ts, |symbol| {
                let si = keys.iter().position(|k| *k == Some(symbol))?;
                Some((symbol_name[si].price, values[si]))
            });
        };
        mark(&mut self.closed_trades);
        for mount in &mut self.mounts {
            mark(&mut mount.closed);
        }
    }

    /// An order of `size` on `symbols[si]` in the settle coin it is worth at `price`
    /// (`vike_fills::market_impact::settle_coin_quantity`, `|q|·u/p`, the impact law's own), when
    /// that symbol's series counts volume in the coin ([`StrategyEngineConfig::coin_volume`]); `None`
    /// when its volume counts the order's own unit, so the volume cap compares the size itself.
    #[inline]
    pub(crate) fn coin_volume_of(&self, si: usize, size: f64, price: f64) -> Option<f64> {
        self.coin_volume_by_si[si].then(|| {
            vike_fills::market_impact::settle_coin_quantity(self.value_of_index(si), size, price)
        })
    }

    /// `symbols[si]`'s realized plus unrealized PnL at its last price: the per-symbol curve and
    /// `per_symbol_pnl`, in the ledger's money ([`settle_unrealized_pnl`]).
    pub(crate) fn symbol_pnl(&self, si: usize) -> f64 {
        let st = &self.symbol[si];
        st.realized + settle_unrealized_pnl(self.value_of_index(si), &st.pos, st.price)
    }

    /// The equity an order on `symbols[si]` is sized and gated against, in that symbol's QUOTE currency:
    /// [`Self::equity_now`] on a linear symbol, and on an inverse one the coin ledger's equity valued at
    /// that contract's own price (decision 0258's `r`), the dollars its face and every ceiling are in.
    pub(crate) fn sizing_equity(&self, si: usize) -> f64 {
        self.in_quote(si, self.equity_now())
    }

    /// An `amount` of the ledger's money in `symbols[si]`'s QUOTE currency: itself on a linear symbol,
    /// and on an inverse one a coin amount valued at that contract's own price (decision 0258's `r`).
    pub(crate) fn in_quote(&self, si: usize, amount: f64) -> f64 {
        self.value_of_index(si).in_quote(amount, self.symbol[si].price)
    }

    /// The price that values ONE unit of a coin ledger's money in dollars (decision 0258's `r`: the
    /// contract's own price), or `None` on a run with no inverse symbol, whose money is the quote
    /// currency already. The first inverse symbol's last price, in `symbols` order.
    pub fn settle_price(&self) -> Option<f64> {
        (0..self.symbols.len())
            .find(|&si| self.value_of_index(si).kind == NotionalKind::Inverse)
            .map(|si| self.symbol[si].price)
    }

    /// THE cross-sectional walk order — every fold over the whole book goes through here rather
    /// than over `0..symbols.len()` directly, so there is ONE place that decides whether a
    /// portfolio read is a property of the instrument SET or of the list the caller typed.
    ///
    /// ⚠ Under [`DecideMode::Sequential`] this is the identity permutation, so a fold routed
    /// through it visits the same indices in the same sequence as the raw range it replaced and
    /// the result is bit-for-bit the frozen one. That equality is the whole reason the indirection
    /// is safe to add to a parity-frozen path: nothing about the default answer changes, only
    /// where the order comes from.
    #[inline]
    pub(crate) fn cross_section(&self) -> &[usize] {
        &self.cross_section
    }

    /// The equity by the live core's law ([`equity_of`], `vike_execution::delta_equity`): seed + balance +
    /// realized + Σ unrealized at each symbol's last price, the sum `compensated_sum` in first-fill order. Every term
    /// is in the ledger's money, so a coin ledger's equity is in its coin. Not [`Self::cash`] plus the holdings: that
    /// figure is the same number rounded along another path, and the cash rules keep it.
    pub fn equity_now(&self) -> f64 {
        equity_of(self.seed, self.balance, self.realized_pnl, &self.book, |si| {
            (self.value_of_index(si), self.symbol[si].pos, self.symbol[si].price)
        })
    }

    /// Resting orders the MATCHING ENGINE holds for `symbol`.
    ///
    /// HAZARD under the opt-in latency gate: an order the strategy has submitted but that is still
    /// in flight is in NEITHER this slice nor the position — it does not exist anywhere the
    /// strategy can see it except [`Self::in_flight_of`]. The common idiom
    /// `if ctx.pending_of(s).is_empty() { ctx.submit_limit(..) }` therefore re-fires on every tick
    /// of the entry-latency window and can rest N duplicate orders; write it as
    /// `if ctx.pending_of(s).is_empty() && ctx.in_flight_of(s) == 0 { .. }` instead. (An order
    /// placed through the seam is tracked by the id its place returned instead.)
    /// The slice holds every resting order, the maker law's quotes (`OrderBrokerSimulatorSymbolState::quotes`) too.
    pub fn pending_of(&self, symbol: &str) -> &[OrderResting] {
        &self.symbol[self.index(symbol)].pending
    }

    /// The orders resting on `symbol`'s book that an id names, each with the id its strategy holds, in book
    /// order: one placed through `vike_model::OrderBroker`, a quote included, and an emulated order's child under
    /// the key its parent's law holds. Not one that has filled or been cancelled, nor one still in flight.
    pub fn seam_orders_of(
        &self,
        symbol: &str,
    ) -> Vec<(vike_model::OrderStrategyId, &OrderResting)> {
        let si = self.index(symbol);
        let named = |o: &OrderResting| {
            let key = o.strategy_id?;
            Self::split_key(key).map_or(Some(key), |(_, id)| id)
        };
        self.symbol[si].pending.iter().filter_map(|o| named(o).map(|id| (id, o))).collect()
    }

    /// The armed protective stop level for `symbol`, or `None` when nothing is armed. Read-only
    /// view of the implicit bracket `submit(.., stop)` arms — the level `check_stop` breaches
    /// against, and the OCO sibling a closing-side limit fill disarms.
    pub fn protective_stop_of(&self, symbol: &str) -> Option<f64> {
        self.symbol[self.index(symbol)].stop
    }

    /// How many NEW-ORDER actions for `symbol` are held in flight by the opt-in latency gate —
    /// submitted by the strategy, not yet visible to the matching engine. Always `0` when the
    /// gate is not armed, which is every path but a `run_ticks` replay with
    /// `StrategyEngineConfig::latency_model = Some(..)`. Pair it with [`Self::pending_of`] (see the
    /// duplicate-submit hazard documented there).
    ///
    /// Total on an unknown symbol (`0`) rather than a panic, like [`Self::is_resolved`]: it is a
    /// read a strategy calls to decide whether to quote.
    pub fn in_flight_of(&self, symbol: &str) -> usize {
        let (Some(g), Some(si)) =
            (self.latency.as_ref(), self.symbols.iter().position(|s| s == symbol))
        else {
            return 0;
        };
        g.in_flight_orders_for(si)
    }

    /// Advance the strategy-visible shadow position by ONE fill the response leg has DELIVERED.
    /// No-op (and no symbol lookup) unless the gate is armed — `shadow_pos` is empty otherwise.
    /// `Fill::symbol` is always `symbols[si]` (see `apply_fill`), so the lookup always resolves;
    /// an unrecognized symbol is skipped rather than panicking inside a delivery loop.
    pub(crate) fn advance_shadow(&mut self, fill: &Fill) {
        if self.shadow_pos.is_empty() {
            return;
        }
        if let Some(si) = self.symbols.iter().position(|s| *s == fill.symbol) {
            self.shadow_pos[si] += fill.side as f64 * fill.size;
        }
    }
}
