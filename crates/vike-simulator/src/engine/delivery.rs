//! Fill and order delivery: the latency-gated `on_fill` path, due-fill and due-order release, the volume clamp.

use vike_fills::fill_resolution::VolumeCapRest;
use vike_model::{Fill, OrderEvent, OrderResting, Strategy};

use crate::refusals::push_drop;

use super::{InBar, OrderBrokerSimulator, StrategyEngine};

impl<S: Strategy<OrderBrokerSimulator>> StrategyEngine<S> {
    /// Deliver a fill to the strategy.
    ///
    /// Immediate unless the opt-in latency gate is ARMED, in which case the fill is held until
    /// `exchange_timestamp + response()` — the response leg. `exchange_timestamp` is `core.now`, the timestamp of the
    /// tick whose matching produced the fill. Held fills are released by
    /// [`Self::deliver_due_fills`] at the top of each subsequent tick, and flushed once at the
    /// end of `run_ticks` so nothing is silently swallowed.
    pub(super) fn fire_on_fill(&mut self, fill: Fill) {
        // a portfolio run's fill into the book of the mount that placed it (no-op on a plain run)
        self.core.attribute_fill(&fill);
        self.deliver_fill(fill);
    }

    /// [`Self::fire_on_fill`] for a fill the lane already put into its mount's book
    /// (`OrderBrokerSimulator::attribute_fill`): the three lanes that arm an OTO child on the fill
    /// (`OrderBrokerSimulator::resolve_group_fill`) attribute it first, so the child's leverage cap
    /// reads a mount book that holds the parent fill.
    ///
    /// `inline(never)`: the call every lane made on main; inlined, its flag store moves the tick loop's registers
    /// (`Self::fire_on_fill` is inlined there), F0 tick-sim +1.00/quote (2026-12-24).
    #[inline(never)]
    pub(super) fn deliver_fill(&mut self, fill: Fill) {
        self.core.in_bar.delivering_from = InBar::FILL;
        self.deliver_marked_fill(fill);
    }

    /// [`Self::deliver_fill`] once its caller wrote whose fill it is into `InBar::delivering_from`:
    /// `Self::dispatch_fill` its slot, in place of the delivery's own flag store, so the slot costs no store (passed
    /// as an argument it cost one per fill, F0 sim +0.05/bar).
    pub(super) fn deliver_marked_fill(&mut self, fill: Fill) {
        // the venue knows the order filled now; a held fill's end waits for it (`deliver_order_ends`)
        if let Some(key) = fill.order_strategy_id {
            self.core.note_seam_fill(key);
        }
        if let Some(g) = self.core.latency.as_ref() {
            let desc =
                vike_fills::latency::LatencyOrder::new(fill.side, fill.size, Some(fill.price));
            let visible_ns = self
                .core
                .now
                .saturating_mul(1_000_000)
                .saturating_add(g.response_ns(self.core.now, &desc));
            self.deferred_fills.push((visible_ns, fill));
            // delivered later, under no flag (`Self::deliver_due_fills`)
            self.core.in_bar.delivering_from = InBar::NONE;
            return;
        }
        // what `InBarRules::queue_order` and `InBarRules::trail_from_fill` read while it is delivered, and what
        // tells `OrderBroker::now` the hook is a fill's, no decision (it answers the fill's own time)
        self.core.in_bar.delivering_price = fill.price;
        // a strategy the not-active policy stopped hears nothing more (`advance_trading_status`)
        if !self.core.strategy_stopped {
            self.strategy.on_fill(&mut self.core, &fill);
        }
        self.core.in_bar.delivering_from = InBar::NONE;
    }

    /// Release every response-delayed fill whose visibility stamp has arrived at `timestamp_ms`, in
    /// occurrence order. No-op (and no allocation) when nothing is deferred.
    pub(super) fn deliver_due_fills(&mut self, ts_ms: i64) {
        if self.deferred_fills.is_empty() {
            return;
        }
        let now_ns = ts_ms.saturating_mul(1_000_000);
        let mut due: Vec<Fill> = Vec::new();
        let mut still: Vec<(i64, Fill)> = Vec::new();
        for (vis, f) in self.deferred_fills.drain(..) {
            if vis <= now_ns {
                due.push(f);
            } else {
                still.push((vis, f));
            }
        }
        self.deferred_fills = still;
        for f in due {
            // The shadow moves with the DELIVERY, not with the match — that is what makes a
            // position-polling strategy (`SpreadMaker`) actually feel the response leg. Advanced
            // BEFORE the callback so `on_fill` reads an inventory that already includes this fill.
            self.core.advance_shadow(&f);
            // The callback may itself submit — which re-enters the (still armed) gate, so the
            // reaction is delayed by a fresh entry latency, exactly like the live path.
            if !self.core.strategy_stopped {
                let deciding = std::mem::take(&mut self.core.deciding);
                self.strategy.on_fill(&mut self.core, &f);
                self.core.deciding = deciding;
            }
        }
    }

    /// Deliver EVERY still-held fill regardless of its visibility stamp — the end-of-run flush.
    /// A backtest must not end with fills the strategy was never told about (its `on_stop`
    /// accounting would disagree with `TradingRecord`).
    pub(super) fn flush_deferred_fills(&mut self) {
        for (_, f) in std::mem::take(&mut self.deferred_fills) {
            self.core.advance_shadow(&f);
            if !self.core.strategy_stopped {
                let deciding = std::mem::take(&mut self.core.deciding);
                self.strategy.on_fill(&mut self.core, &f);
                self.core.deciding = deciding;
            }
        }
    }

    /// Deliver the ends of the orders the strategy placed through the seam (`OrderBrokerSimulator::ended_seam_orders`)
    /// to `Strategy::on_order_event`, as live sends them, under each order's id: after the order's fill (live fires
    /// `on_fill` first: a fill of an order reaches the strategy BEFORE that order's terminal event, a `Filled` and a
    /// `Canceled` that caps a partial fill alike, the one order both engines deliver in) and before the strategy's
    /// next market hook. Both run loops call it right before every market hook (`on_bar`; `on_tick_quote`,
    /// `on_tick_trade`, `on_l2_book`), and never while a fill is delivered. An end whose order's fill the opt-in
    /// latency model still holds waits for that fill's delivery (matched by the order's id). A strategy that
    /// declared it hears no order event ([`Self::hears_order_events`]) is handed none, its fills still. No-op, and
    /// nothing allocated, for a run that placed no order through the seam. `BAR_RUN`: the bar loop's call, where the
    /// run DECIDES (`OrderBrokerSimulator::deciding`) and an end's hook clears it; the tick lane's instance pays
    /// nothing for it.
    pub(super) fn deliver_order_ends<const BAR_RUN: bool>(&mut self) {
        // a step with no seam order filed, ended or parented (every step of a run that places none) pays this test
        if self.core.seam_quiet() {
            return;
        }
        let mut ends = self.core.ended_seam_orders();
        // nothing ended (most steps): no buffer left the broker
        if ends.is_empty() {
            return;
        }
        if !self.deferred_fills.is_empty() {
            let held = |e: &OrderEvent| {
                self.deferred_fills.iter().any(|(_, f)| f.order_strategy_id == e.order_strategy_id)
            };
            let (wait, now): (Vec<_>, Vec<_>) = ends.into_iter().partition(held);
            self.core.seam_ended.extend(wait);
            ends = now;
        }
        // its ends are heard by nothing (`advance_trading_status`), nor by a strategy that declared it hears none;
        // and none is left when every end waits on a held fill
        if self.core.strategy_stopped || !self.hears_order_events || ends.is_empty() {
            return;
        }
        // an order's end is no decision: its hook reads the clock, not a bar's close (`OrderBrokerSimulator::deciding`)
        if BAR_RUN {
            self.core.deciding = false;
        }
        // heard in place, each end read where it lies; the buffer goes back for the next ends
        for event in &ends {
            self.strategy.on_order_event(&mut self.core, event);
        }
        if BAR_RUN {
            self.core.deciding = true;
        }
        self.core.keep_ends_buffer(ends);
    }

    /// Apply every in-flight order action whose delivery stamp has arrived at `timestamp_ms`. No-op
    /// when the gate is not armed.
    pub(super) fn deliver_due_orders(&mut self, ts_ms: i64) {
        // The drain is scoped so the `&mut core.latency` borrow ends before `apply_in_flight`
        // takes `&mut core` (the queue is drained into an owned Vec).
        let due = {
            let Some(g) = self.core.latency.as_mut() else { return };
            if g.in_flight_len() == 0 {
                return;
            }
            g.drain_due(ts_ms)
        };
        for f in due {
            self.core.apply_in_flight(f.action);
        }
    }

    /// The per-fill volume cap (`volume_limit`), the one law the paper book applies too
    /// (`vike_fills::fill_resolution::volume_cap`): clamp `size` down to `volume_limit * traded`. The ONE
    /// site shared by every fill-dispatch site — the three `fill_pending*` lanes (via
    /// [`Self::dispatch_fill`]) and both `fill_step_gated` loops. Returns the (possibly clamped) size.
    /// What it cut off goes by `vike_fills::fill_resolution::volume_cap_rest`: a market-to-limit's
    /// remainder, and an opening auction's, rests (`StrategyEngine::rest_remainder`); an ALL-OR-NONE limit is
    /// held WHOLE (`0.0`, nothing dropped, it rests as it was); every other kind's is recorded under
    /// `"volume_cap"` in `dropped`, and the end of an order an id names says it
    /// (`OrderBrokerSimulator::note_volume_capped`).
    ///
    /// `vol` is the event's traded volume, in the unit the symbol's series counts: the order's own unit
    /// (a linear base, an inverse venue's contracts), compared with the size; or, for a series that counts
    /// the settle coin (`StrategyEngineConfig::coin_volume`, deribit's inverse candles), the coin the order is
    /// worth at the fill `price`, scaled down by the share of it the cap allows. NaN for an event that
    /// states none (a quote on the tick lanes), which the cap never cuts: an `f64` and not an `Option`, so the
    /// bar lanes' fill path passes what it always passed (F0).
    #[inline]
    pub(super) fn volume_clamp(
        &mut self,
        si: usize,
        o: &OrderResting,
        size: f64,
        vol: f64,
        price: f64,
    ) -> f64 {
        match self.core.volume_limit {
            None => size,
            Some(vl) => self.volume_clamped(si, o, size, vol, price, vl),
        }
    }

    /// [`Self::volume_clamp`] with a cap set (`vl`). Out of line and cold: no default run sets one, and inlined
    /// into the fill lanes it would cost every fill of those runs (F0).
    #[cold]
    #[inline(never)]
    fn volume_clamped(
        &mut self,
        si: usize,
        o: &OrderResting,
        size: f64,
        vol: f64,
        price: f64,
        vl: f64,
    ) -> f64 {
        let traded = (!vol.is_nan()).then_some(vol);
        let coin = self.core.coin_volume_of(si, size, price);
        let Some(allowed) = vike_fills::fill_resolution::volume_cap(size, vl, traded, coin) else {
            return size;
        };
        match vike_fills::fill_resolution::volume_cap_rest(o.kind, o.all_or_none) {
            VolumeCapRest::HeldWhole => return 0.0,
            VolumeCapRest::Rests => {}
            VolumeCapRest::Ends => {
                let why = vike_model::RefusalOrderDenial::VolumeCap;
                push_drop(
                    &mut self.core.dropped,
                    &self.core.symbols[si],
                    &why,
                    size - allowed,
                    0.0,
                );
                // nothing for an order no id names (an inherent verb's)
                if let Some(key) = o.strategy_id {
                    self.core.note_volume_capped(key);
                }
            }
        }
        allowed
    }
}
