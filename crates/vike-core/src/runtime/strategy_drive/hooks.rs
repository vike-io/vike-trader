//! The root page of the non-bar strategy hooks. The code is two more files: `crates/vike-core/src/runtime/hot/hooks.rs`
//! (the tick lane a usual run steps on every quote) and `crates/vike-core/src/runtime/cold/hooks.rs` (a declared
//! core's tick, the status tell, the rare and the live-only lanes). This page keeps the hook lanes' shared step
//! (`step_mount_hook`, `step_mount_hook_any`), the status tell's dispatch (`tell_statuses`) and a mount's bar step
//! (`deliver_bar_step`): `step_mount_hook` carries `#[inline(always)]`, which `runtime/cold/` refuses, and the
//! other three name what the strategy drive keeps to its own children (`drain_broker`, `tell_resizes`,
//! `bar_step_close`).
//!
//! The non-bar strategy hooks: tick, feed status, flow, mark, reference quote, params.

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// ONE mount's step on a non-bar lane, the body every hook in this file shares: its
    /// [`LiveBroker`] over the mount's own engine (`EngineRoute::Mount`, else the primary; per
    /// MOUNT, because two mounts on one pair may name two accounts) and the closed-bar history
    /// `on_bar` would see for the mount's own `(venue, symbol)` at its interval, `hook` over the TAKEN
    /// mount, the slot restored, then its orders drained on that pair at `now`. Every hook lane steps a mount on its
    /// own pair, so the pair is the one filed by number where the mount entered ([`Self::mount_v`]): no hook reads its
    /// text. `price: None` is that engine's standing mark of the pair, else 0.0 (no price rides a status
    /// change, a toxicity reading, a mark of another symbol or a re-tune).
    ///
    /// `inline(always)`: live path, runtime_latency only; no F0 row. The tick lane runs it per market message, and
    /// every caller held this body inline before it was shared (generic over `hook`, so each caller keeps its own
    /// copy).
    ///
    /// A mount its not-active policy STOPPED hears no hook (`mount_policy.rs`): one `Vec` read. Only the hook is
    /// cut: the market message it rode already moved marks, filled paper and fed every input before this.
    /// The mount hears its lazy `on_start` first, then a trading status that moved or one it was never told
    /// ([`Self::tell_status_if_due`]), then the hook.
    #[inline(always)]
    pub(in crate::runtime) fn step_mount_hook(
        &mut self,
        mount_slot: usize,
        price: Option<f64>,
        now: i64,
        hook: impl FnOnce(&mut Self, &mut Mount, &mut LiveBroker),
    ) {
        if self.mount_is_stopped(mount_slot) || self.hot.mounts[mount_slot].is_none() {
            return;
        }
        // start, status, hook (decision 0305): the tell's policy may stop the mount, its hook may empty the slot
        self.ensure_mount_started(mount_slot, now);
        self.tell_status_if_due(now);
        if self.mount_is_stopped(mount_slot) || self.hot.mounts[mount_slot].is_none() {
            return;
        }
        self.step_mount_hook_any(mount_slot, price, now, hook);
    }

    /// [`Self::step_mount_hook`] whether or not the mount is stopped: the policy's own `on_stop`, the resume's
    /// `on_start`, and a sandboxed mount's answer to a hook it was asked before its stop. Each one's orders meet the
    /// drain as any hook's, and a stopped mount's opening ones are refused there (`broker_drain.rs`'s `OpeningHold`).
    pub(crate) fn step_mount_hook_any(
        &mut self,
        mount_slot: usize,
        price: Option<f64>,
        now: i64,
        hook: impl FnOnce(&mut Self, &mut Mount, &mut LiveBroker),
    ) {
        let own = self.hot.mounts[mount_slot].as_ref().expect("just found");
        // the mount's own venue, typed (every hook lane steps a mount on its own venue: asserted below), routed by value
        let engine_index =
            self.route_of_venue(EngineRoute::Mount(mount_slot), own.venue).unwrap_or(0);
        // the mount's own instrument, filed by number where it mounted: the series, the mark below, the broker's reads
        // and the drain key by it
        let key = self.mount_v(mount_slot);
        // the step sees the SAME closed-bar history on_bar would (the mount's series): a core with none asks nothing
        let series = self.series_of(key, self.mount_interval(mount_slot));
        let bars_arc = series.map(|id| self.hot.bars[id].closed.clone()).unwrap_or_default();
        let index = bars_arc.len().saturating_sub(1);
        // a hook with no price of its own: the account's mark of the lane's instrument
        let price =
            price.unwrap_or_else(|| self.engine(engine_index).account_mark(key).unwrap_or(0.0));
        // BEFORE the take: `declared_views` reads the mount's own (venue, symbol, interval) out of
        // `self.hot.mounts` (empty tables for a single-symbol mount, hence byte-identical).
        let views = self.declared_views(mount_slot, None);
        let equity = self.broker_equity(engine_index);
        // take/replace so the strategy call can't alias the rest of the core state
        let mut mount = self.hot.mounts[mount_slot].take().expect("just found");
        let engine = self.engine(engine_index);
        // the grid the gate rounds the mount's own symbol's orders on
        let [lot_size, tick_size, min_qty, min_notional] =
            crate::runtime::broker::slot::grid_limits(&engine.gate.limits, || key.symbol);
        let (position, average_price_value) =
            engine.position_and_average_of_key(key.symbol, vike_model::events::PositionSide::Both);
        // Read before `reads` is built, not inside it: a call that follows `views` into the literal must drop the moved
        // tables if it unwinds, and for that cleanup alone the step kept a second copy of them (88 bytes, 12
        // instructions a hook) whenever the compiler knew nothing of what their drop does with the copy's address: a
        // regroup of the crate's codegen units decides that (F0 2026-12-25, the sampled bench's `rules` row).
        let contract_value = engine.account.base_value_of_key(key.symbol);
        let quote_rate = engine.account.quote_rate_of(key.symbol);
        let reads = BrokerReads {
            data_delay: self.cold.mount_delays[mount_slot],
            trading_status: self.cold.mount_trading.get(mount_slot).cloned().unwrap_or_default(),
            inputs: self.inputs_at(mount_slot, now),
            closed_trades: self.hot.mount_closed[mount_slot].clone(),
            views,
            position,
            average_price: average_price_value,
            price,
            equity,
            bars: bars_arc,
            index,
            now,
            contract_value,
            quote_rate,
            lot_size,
            tick_size,
            min_qty,
            min_notional,
        };
        // the slot's own broker: it holds the slot's leverage row, so the hook carries nothing for it
        let mut ctx = self.lend_broker(mount_slot, reads);
        // every hook lane steps a mount on its own pair (`Audience`; the reference lane too): the filed key is the
        // mount's own, and so the drain's
        debug_assert_eq!(mount.venue, key.venue, "a hook steps a mount on its own venue");
        debug_assert_eq!(mount.symbol, key.symbol.as_str(), "a hook's mount is its own symbol");
        hook(self, &mut mount, &mut LiveBroker::new(&mut ctx));
        self.hot.mounts[mount_slot] = Some(mount);
        self.drain_broker(&mut ctx, DrainVenue::Lent, key.symbol, now, mount_slot);
        self.park_broker(mount_slot, ctx);
    }

    /// [`Self::drive_strategy_trading_status`] at `now`: the boundary's clock, or the hook's own instant. With a change
    /// queued ([`CoreCold::status_queued`]) the tell goes change by change ([`Self::tell_queued_statuses`]); with none
    /// (a start, a resume, a mount change) each slot hears what stands now, slot by slot.
    pub(in crate::runtime) fn tell_statuses(&mut self, now: i64) {
        if self.cold.status_queued {
            self.tell_queued_statuses(now);
        } else {
            self.tell_standing_statuses(now);
        }
        // then the account rules' cuts this tell was asked for (`broker_drain.rs`'s `tell_orders_resized`)
        if !self.cold.resizes_due.is_empty() {
            self.tell_resizes(now);
        }
    }

    /// **Mount `slot`'s STEP** (`vike_model::Strategy::on_bar_step`), asked at the end of its bar step on series `id`
    /// (whose bar opened at `open_ms`) when its strategy hears steps ([`Self::open_step_tail`]): delivered when no other
    /// series of the mount has a bar at this instant still to step in this moment (one RANKED after `id`,
    /// [`Self::series_rank`]: P6's order), so the step follows the mount's last series and comes before the next
    /// mount's bars, as the simulator's portfolio fan-out hands it (decision 0300 item 4). Its bars are the mount's own
    /// series, then its declared legs in order, each the bar at this instant or none. Over the mount's own series, past
    /// warmup, its orders a bar step's: a `fill = "close"` mount on a paper engine fills them at this close (P7), and its
    /// forecasts are stamped at the close. Once per slot and instant. Cold: only a strategy that hears steps comes here.
    #[cold]
    #[inline(never)]
    pub(crate) fn deliver_bar_step(&mut self, slot: usize, id: usize, open_ms: i64) {
        if self.hot.mounts[slot].is_none() {
            return;
        }
        // the mount's own pair and its legs' symbols, each filed by number where it entered: no text is read here
        let vike_model::InstrumentKey { venue, symbol } = self.mount_v(slot);
        let interval = self.mount_interval(slot);
        if self.cold.bar_step_told.get(slot).copied().flatten() == Some(open_ms) {
            return;
        }
        // the mount's series, its own first, then its legs (a leg on another venue hears no bar: none)
        let series: Vec<Option<usize>> = std::iter::once(symbol)
            .chain(self.hot.mount_symbols[slot].iter().map(|leg| leg.symbol_key))
            .map(|symbol| self.series_of(vike_model::InstrumentKey { venue, symbol }, interval))
            .collect();
        let at = |core: &Self, x: usize| {
            core.hot.bars[x].closed.last().map(|b| b.timestamp) == Some(open_ms)
        };
        let rank = self.series_rank(id);
        for &x in series.iter().flatten() {
            if x != id && at(self, x) && self.series_rank(x) > rank {
                return; // a later member of the moment is the mount's last: the step waits for it
            }
        }
        if self.cold.bar_step_told.len() <= slot {
            self.cold.bar_step_told.resize(slot + 1, None);
        }
        self.cold.bar_step_told[slot] = Some(open_ms);
        let histories: Vec<Option<BarHistory>> = series
            .iter()
            .map(|x| x.filter(|&x| at(self, x)).map(|x| self.hot.bars[x].closed.clone()))
            .collect();
        let bars: Vec<Option<&Bar>> =
            histories.iter().map(|h| h.as_ref().and_then(|h| h.last())).collect();
        let step = vike_model::BarStep { timestamp: open_ms, bars: &bars, joined: &[], left: &[] };
        let closes = self.closes_on_paper(slot);
        if closes {
            self.hold_paper_close_now(slot);
        }
        // the step decides at its close, as `on_bar` does (`LiveBroker::now`): its strategy reads the clock and its
        // inputs there (the simulator's step reads them as of the close too); its drain runs at the core's clock, never
        // before the close, as `on_bar`'s does (`CoreThread::bar_step_clock`: the close on history, the reading at the
        // close live); its forecasts are journaled at the close of the open the broker holds again
        let (close, drain_at) = self.bar_step_close(slot, open_ms);
        self.step_mount_hook(slot, None, drain_at, |core, mount, ctx| {
            if ctx.index >= mount.strategy.warmup() {
                ctx.inputs = core.inputs_at_close(slot, open_ms);
                ctx.now = close;
                mount.strategy.on_bar_step(ctx, &step);
                ctx.now = open_ms;
                core.journal_bar_forecasts(slot, venue, symbol, ctx);
            }
        });
        if closes {
            self.end_paper_hold(slot);
        }
    }
}
