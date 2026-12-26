//! HOT: the backtest path of the order events and the applied fills: every order event, fill and prune of a usual run.
//! The role's contract and the types both sides name: `crates/vike-core/src/runtime/strategy_drive/order_events.rs`;
//! its rare arms: `crates/vike-core/src/runtime/cold/order_events.rs`.

use crate::runtime::strategy_drive::broker_drain::DrainVenue;
#[cfg(debug_assertions)]
use crate::runtime::strategy_drive::order_events::delivery_price;
use crate::runtime::strategy_drive::order_events::{DeliveryQuotes, DeliveryReads, Lends};
use crate::runtime::strategy_drive::{StepEquity, StepLegQuotes};

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// Deliver buffered NON-FILL order-lifecycle transitions (accept / reject / deny / cancel /
    /// expire) to the mounted strategy that OWNS each order — the occasional-order-outcome twin of
    /// [`Self::dispatch_applied_fills`], and the delivery half of `Strategy::on_order_event`.
    /// Each `vike_execution::OrderEventOut` was captured at the engine
    /// fold WITH its (venue, symbol) — from the just-advanced registry order, or the request for a
    /// `RiskGate` deny (a denied order never reaches the registry) — so this routes it to the mount
    /// that MINTED the order ([`Self::mount_for_order`]), exactly as a fill is routed, builds the same
    /// `LiveBroker` snapshot, calls the hook, and drains any orders it buffers through the one live
    /// path. An order NO mount minted (an operator ticket, a reconcile-adopted venue order, a
    /// liquidation) or one whose mount is unmounted reaches NO mount: it is not an order any live strategy caused, so
    /// no `on_order_event` hears it (decision 0116); the account and the residual row take it.
    ///
    /// Fills are NOT here (they stay on [`Self::dispatch_applied_fills`], which is why
    /// `OrderEvent::from_event` returns `None` for them — no double-delivery). NOT warmup-gated (an order outcome is an
    /// account fact regardless of bar count, mirroring `on_fill`). Its one caller asks whether a batch is buffered.
    ///
    /// How often: once per pump that brought an order event (order cadence: a submit's reply, a cancel), in a backtest
    /// and live; never per bar or quote that brought none.
    ///
    /// **A fill of an order reaches `on_fill` BEFORE that order's terminal event** (the one delivery order of both
    /// engines, decision 0313; the simulator's `StrategyEngine::deliver_order_ends`): a TERMINAL event is held back
    /// into `CoreHot::spare_order_ends`, which [`Self::dispatch_applied_fills_pending`] delivers after the fills
    /// this pump folded, so a fill and the `Canceled` that caps it (a volume cap, a capped reduce) or the `Filled` of
    /// its order reach the strategy fill first. A non-terminal event (an `Accepted`) goes at once, before its order's
    /// fills.
    ///
    /// Each event is delivered where it lies in the batch, never moved (an `OrderEventOut` is 72 bytes): the batch
    /// itself is what waits in that field when it holds an end, and [`Self::deliver_order_ends`] empties it. The pump's
    /// own code so names no `OrderEventOut` it could drop, and its codegen does not move with the event's kind (F0 of
    /// 2026-12-12).
    #[inline(never)]
    fn dispatch_order_events(&mut self) {
        // its one caller asked (`dispatch_applied_fills_pending`)
        debug_assert!(
            !self.hot.engine.order_events.is_empty()
                || self.hot.extra_engines.iter().any(|(_, e)| !e.order_events.is_empty()),
            "an empty batch is not dispatched"
        );
        if self.hot.mounts.is_empty() && self.rare & RARE_EMULATED_WORKING == 0 {
            self.hot.engine.order_events.clear();
            for (_, e) in self.hot.extra_engines.iter_mut() {
                e.order_events.clear();
            }
            return;
        }
        // A non-terminal event (an `Accepted`, a refused modify) has three readers in `deliver_order_event`: a mount
        // that hears its orders' updates (`vike_model::StrategyHears::ORDER_UPDATES`; `vike_tactics::RuleRun` hears
        // none), the ownership log (an `Accepted`'s venue id) and a working emulated law. With none of them only the
        // events heard with the ends are kept: the ends (their terminal note is the core's own bookkeeping) and a
        // modify our gate refused, which a mount hearing its orders' ends hears too
        // (`vike_model::OrderEventKind::is_heard_with_ends`: a refused modify of a restored order can be its end, as
        // `vike_tactics::RuleRun` reads it). No delivery is built for the rest.
        if self.rare & (HEARS_ORDER_UPDATES | RARE_ORDER_OWNERS | RARE_EMULATED_WORKING) == 0
            && !self.keep_order_ends()
        {
            return;
        }
        // The engines' buffers are swapped with the core's spare (cleared after), so their capacity is kept: a
        // message that brings an outcome allocates no buffer.
        let spare = std::mem::take(&mut self.hot.spare_order_events);
        let mut evs = std::mem::replace(&mut self.hot.engine.order_events, spare);
        for (_, e) in self.hot.extra_engines.iter_mut() {
            evs.append(&mut e.order_events);
        }
        // the core clock, never the engine's, which a fire, an `on_fill` or the account checks lowered at the open
        let now = self.core_clock();
        let mut held_end = false;
        for oe in evs.iter_mut() {
            // one test for an `Accepted`, as when the ends alone were asked
            if !oe.event.kind.is_heard_with_ends() {
                self.deliver_order_event::<false, false>(oe, now);
            } else if oe.event.kind.is_terminal() {
                held_end = true;
            } else {
                self.deliver_refused_modify(oe, now);
            }
        }
        if held_end {
            self.retire_held_ends(&evs);
            // the batch waits for the pump's fills; the ends' empty buffer is the engines' next spare
            debug_assert!(self.hot.spare_order_ends.is_empty(), "one batch is held a pump");
            std::mem::swap(&mut evs, &mut self.hot.spare_order_ends);
        } else {
            evs.clear();
        }
        self.hot.spare_order_events = evs;
        self.hot.dirty = true;
    }

    /// [`Self::dispatch_order_events`] on a core where no non-terminal event has a reader but the ends': every engine's
    /// buffer keeps the events heard with the ends alone (in order: the terminal ones and a refused modify,
    /// `vike_model::OrderEventKind::is_heard_with_ends`), and the answer is whether one is left. What
    /// `deliver_order_event` did with a dropped event was nothing but read it: no mount hears it, no log records it, no
    /// law works.
    ///
    /// How often: once per pump that brought an order event on a core whose mounts hear no order updates (most
    /// backtests), in a backtest and live.
    #[inline(never)]
    fn keep_order_ends(&mut self) -> bool {
        // a buffer with no end is cleared, not walked by `retain` (an `Accepted` alone is the common batch); `inline`:
        // not generic, it is otherwise this crate's call from the core's (callgrind: 37 instr a buffer out of line)
        #[inline]
        fn keep(events: &mut Vec<vike_execution::execution_engine::OrderEventOut>) -> bool {
            if events.is_empty() {
                return false;
            }
            if events.iter().any(|oe| oe.event.kind.is_heard_with_ends()) {
                events.retain(|oe| oe.event.kind.is_heard_with_ends());
                true
            } else {
                events.clear();
                false
            }
        }
        // as a delivery round does, whatever it delivered
        self.hot.dirty = true;
        let mut left = keep(&mut self.hot.engine.order_events);
        for (_, e) in self.hot.extra_engines.iter_mut() {
            left |= keep(&mut e.order_events);
        }
        left
    }

    /// Deliver ONE order event to the mount that minted its order (the body of [`Self::dispatch_order_events`]).
    /// `TERMINAL` is the event's `OrderEventKind::is_terminal` and `WITH_ENDS` its `OrderEventKind::is_heard_with_ends`,
    /// which its caller asked already (it held the ends back): a copy each, so each caller holds the one it calls (the
    /// pump's, for every `Accepted`, no ends' branch) and its frame goes with it.
    ///
    /// How often: once per order event delivered (order cadence), in a backtest and live.
    pub(in crate::runtime) fn deliver_order_event<const TERMINAL: bool, const WITH_ENDS: bool>(
        &mut self,
        oe: &mut vike_execution::execution_engine::OrderEventOut,
        now: i64,
    ) {
        let terminal = TERMINAL;
        debug_assert_eq!(terminal, oe.event.kind.is_terminal(), "{:?}", oe.event.kind);
        debug_assert_eq!(WITH_ENDS, oe.event.kind.is_heard_with_ends(), "{:?}", oe.event.kind);
        // The order's number, as the engine captured it (one hash only for an order it held without one).
        // (the buffers are pooled, so the fallback asks by the name alone: the one order of it)
        // Its facts are read ONCE, here: the mount that minted it and the id it is stamped with. Nothing below writes
        // them before they are read (a terminal's note retires the id from the index and keeps it in the facts; the
        // venue id's record and the emulation law write no facts). F0 2026-12-15, with the start check below: core full
        // -2.39 instr/bar, xv-core -7.46/step, folio-core 10 -23.87/step.
        let (order, held) = match oe.order_core_id.and_then(|s| Some((s, self.hot.orders.get(s)?)))
        {
            Some((s, f)) => (Some(s), Some((f.mount, f.strategy_id))),
            // the fallback alone asks the index, by the event's key
            None => (self.hot.orders.id_of_key(oe.order_client_id), None),
        };
        // A TERMINAL outcome makes this order's attribution entry retirable. Queued HERE, at the
        // top, BEFORE the routing return below, so an event whose mount cannot be resolved
        // still bounds the map. Nothing is erased yet — see `note_terminal_order_client_id`. The
        // classification is `OrderEventKind::is_terminal`, spelled once in vike-model, so a new
        // variant cannot default to "not terminal" here while a strategy treats it as a death.
        // After its terminal no id names the order (the note retires it): a modify of it is `NoSuchOrder`, as on
        // the simulator, and a cancel a no-op; its facts keep the id, so the stamp below still reads it.
        if terminal {
            self.note_terminal_order_client_id(order, now);
            // a history run keeps each rejection for its record (`CoreCold::history_rejections`; a live core keeps none)
            if let vike_model::OrderEventKind::Rejected { error, .. } = oe.event.kind {
                self.keep_rejection(oe, error, now);
            }
        } else if self.rare & RARE_ORDER_OWNERS != 0
            && matches!(oe.event.kind, vike_model::OrderEventKind::Accepted)
        {
            // The venue acknowledged the order: its id goes on the ownership line (order cadence). A core
            // with no ownership log (a history core) does not call the cold helper to hear it return.
            self.record_venue_id(order);
        }
        // The order kinds a plain core holds none of, ONE test of the word (`RARE_ORDER_KINDS`): a working emulated
        // order's CHILD (`emulated.rs`: its law hears it, its owner never does) and a rebalance's child (its event takes
        // the rebalance's id).
        if self.rare & RARE_ORDER_KINDS != 0 && self.order_kinds_hear_event(oe, order) {
            return;
        }
        debug_assert!(
            self.rare & RARE_ORDER_KINDS != 0 || self.hot.orders.strategy_ids(order).1.is_none(),
            "an order's facts carry a rebalance's id, the core's bit is clear"
        );
        // Route to the mount that MINTED this order (bug B) — exactly the key
        // `dispatch_applied_fills` routes a fill by. An order NO mount minted (operator ticket,
        // liquidation, adopted venue order) is nobody's: it reaches no mount (decision 0116), and
        // neither does a straggler of an unmounted mount.
        let (mount, strategy_id) = match held {
            Some(held) => held,
            None => (
                order.and_then(|o| self.hot.orders.mount(o)),
                self.hot.orders.strategy_ids(order).0,
            ),
        };
        // `mount_for_order`'s answer, off the facts read above
        let mount = mount.filter(|&i| self.hot.mounts.get(i).is_some_and(Option::is_some));
        debug_assert_eq!(
            mount,
            self.mount_for_order(order),
            "the order's mount moved since its facts were read"
        );
        let Some(mount_slot) = mount else {
            // The operator's trace of a TERMINAL outcome that used to reach a strategy: only when
            // a live mount sits on the pair, so the 64-line ring is not churned by events no
            // mount ever heard. Never reached on a mount-less core (the early return above);
            // on a mounted one it runs at ORDER cadence, never per market message.
            if terminal {
                self.say_unrouted_event(oe);
            }
            return;
        };
        // Stamp the id the strategy holds for this order off the order's own facts: one load, no lookup (decision
        // 0313); its rebalance's was stamped past the word's test above (`order_kinds_hear_event`). An id ALREADY on
        // the event rides through: its producers are the drain's own refusals (`deny_legs_as`, the strategy's `deny`,
        // a modify by an id naming no order), whose refusal id names no order of the strategy's but whose id the
        // strategy holds.
        oe.event.order_strategy_id = oe.event.order_strategy_id.or(strategy_id);
        // A mount hears its orders' events by its strategy's DECLARATION alone (`Strategy::hears_order_events` and
        // `Strategy::hears`: their updates, their ends, read once in the slot's plan, `runtime/plans.rs`), never by the
        // order's label: an order placed with an empty label is heard as any other. An order no placing verb made (an
        // inherent verb's) has no id, so no event of it is a strategy's to hear (`OrderEvent::order_strategy_id` is
        // always `Some` in one delivered), as the simulator files none for it; its fills still reach `on_fill`.
        // (the slot holds its mount: `mount` was filtered by it above, and nothing since wrote a slot)
        // A mount its not-active policy stopped hears nothing (`mount_policy.rs`); its id retired above.
        let plan = self.step_plan(mount_slot);
        // a modify our gate refused is heard with the ends too (`vike_model::StrategyHears::ORDER_ENDS`)
        let heard = if TERMINAL {
            plan.order_ends
        } else if WITH_ENDS {
            plan.order_updates || plan.order_ends
        } else {
            plan.order_updates
        };
        if oe.event.order_strategy_id.is_none() || !heard || self.mount_is_stopped(mount_slot) {
            return;
        }
        debug_assert!(self.hot.mounts[mount_slot].is_some(), "slot {mount_slot} lost its mount");
        debug_assert!(
            WITH_ENDS || self.rare & HEARS_ORDER_UPDATES != 0,
            "slot {mount_slot} hears its orders' updates, the core's bit is clear"
        );
        // The MOUNT's engine — this event is being delivered to `mount_slot`, so its context must be
        // that mount's book. `EngineRoute::Mount` falls back to the payload venue for a
        // cross-venue order, which is what a declared foreign leg's event is.
        let engine_index =
            self.route_of_venue(EngineRoute::Mount(mount_slot), oe.key.venue).unwrap_or(0);
        // no price rides an order event: the hook's is the standing mark of the order's typed key, else 0.0
        // (`delivery_price`), valued when the hook asks (`DeliveryQuotes`)
        let mark = Some(oe.key);
        // the order-event step sees the SAME closed-bar history on_bar would (the mount's series, borrowed at the hook)
        let series = self.mount_series_id(mount_slot);
        // The declared per-symbol read tables (`deliver_to_slot`, a declared mount only: none for a
        // single-symbol mount, which is what keeps this byte-identical). The DISPATCHING symbol here is the ORDER's,
        // which for a declared-multi mount is routinely a leg's rather than the mount's own —
        // so without this an `on_order_event` reading `position(mount_symbol)` fell through to
        // the scalar below and answered about the order's instrument instead.
        // start, status, event (decision 0305): the tell's policy may stop the mount, its hook may empty the slot; asked
        // again only when one of them runs (`mount_unstarted_or_told`), which values the price before their hooks
        let price = if self.mount_unstarted_or_told(mount_slot) {
            let started = self.mount_started_and_told(mount_slot, now, engine_index, mark, None);
            let Some(price) = started else { return };
            price
        } else {
            f64::NAN
        };
        // the equity is valued when the hook asks (`Lends::AtTheAsk`), the placing step's while its key stands
        let kept = self.kept_step_equity(engine_index);
        let reads = DeliveryReads {
            engine: engine_index,
            symbol: oe.key.symbol,
            price,
            mark,
            now,
            skip: None,
            lends: Lends::AtTheAsk { series, kept },
        };
        // the slot's mount and its broker, borrowed in place for the event (`deliver_to_slot`)
        self.deliver_to_slot::<true>(
            mount_slot,
            plan.declared,
            reads,
            DrainVenue::Of(oe.key.venue),
            |mount, broker| {
                mount.strategy.on_order_event(broker, &oe.event);
            },
        );
    }

    /// The terminal events of the batch [`Self::dispatch_order_events`] held back, delivered after the pump's fills, in
    /// order (its other events were delivered then), and the batch emptied.
    ///
    /// How often: once per pump that ended an order by an event (a cancel, a reject, a deny, an expiry), in a backtest
    /// and live; never for an order its fill ended.
    #[inline(never)]
    fn deliver_order_ends(&mut self) {
        let now = self.core_clock();
        let mut batch = std::mem::take(&mut self.hot.spare_order_ends);
        for oe in batch.iter_mut() {
            if oe.event.kind.is_terminal() {
                self.deliver_order_event::<true, true>(oe, now);
            }
        }
        batch.clear();
        self.hot.spare_order_ends = batch;
        self.hot.dirty = true;
    }

    /// Deliver account-applied fills to the mounted strategy — the live twin of the backtest
    /// engine's synchronous `on_fill` firing point. Each fill was captured post-dedup at the
    /// ONE `Account::apply_fill` site ([`Engine::applied_fills`]) WITH its per-fill
    /// position/equity snapshot, so a WS reconnect replay can never double-fire and a
    /// multi-fill batch shows each handler the state after ITS fill, not the batch's.
    /// `ctx.price` is the standing mark (in the paper bar path that is the PRIOR close —
    /// the backtest fill-phase price), falling back to the fill's own price pre-first-mark.
    /// NOT warmup-gated: the backtest `fire_on_fill` is unconditional, and a fill is an account
    /// fact regardless of bar count.
    ///
    /// **Only the mount that MINTED a fill's order hears it** ([`Self::mount_for_order`]). A fill for
    /// an order client id no mount minted (an operator ticket, a reconcile-synthesised `EXT-*`, a Polymarket
    /// settlement, a liquidation, a straggler of an unmounted mount) reaches NO mount's `on_fill`
    /// and books into no live mount's ledger, yet the ACCOUNT folded it already, so a strategy sees
    /// it through `OrderBroker::position` on its next hook (decision 0116). The backtest has no operator
    /// tickets to deliver, so this is parity (the accepted gap is settlement and liquidation, which
    /// the simulator still fires; see the decision). One asymmetry: a straggler of an UNMOUNTED
    /// mount still moves that tombstone's ledger (its order's facts outlive the slot) while delivery
    /// skips it.
    /// Fills folded WHILE a handler runs are delivered next round — bounded rounds here;
    /// leftovers drain at the next message, the idle branch, and teardown.
    ///
    /// `#[inline]`: every message, bar and pump asks it, and most bring no order outcome. On a core of one engine
    /// with nothing buffered and no terminal entry aged out, the body below would deliver nothing and prune
    /// nothing, so it is not called (its own checks, asked here first), and any other case goes straight to the
    /// rounds ([`Self::dispatch_applied_fills_rounds`]); a core of several engines asks every engine first
    /// ([`Self::dispatch_applied_fills_pending`]).
    ///
    /// How often: every message, bar, quote and pump, in a backtest and live (most return at its first checks).
    #[inline]
    pub(crate) fn dispatch_applied_fills(&mut self) {
        if !self.hot.extra_engines.is_empty() {
            self.dispatch_applied_fills_pending();
            return;
        }
        if self.hot.engine.order_events.is_empty()
            && self.hot.engine.applied_fills.is_empty()
            && !self.terminal_prune_due()
        {
            return;
        }
        self.dispatch_applied_fills_rounds();
    }

    /// Whether [`Self::dispatch_applied_fills`] has anything to do but its debug checks: an order event or a fill
    /// buffered in some engine, or a terminal entry aged out (its prune). What a paper quote whose books made no event
    /// asks before calling it (`CoreThread::quote_paper_books`).
    ///
    /// How often: every paper quote whose books made no event, in a backtest and live.
    #[inline]
    pub(crate) fn deliveries_owed(&self) -> bool {
        !self.hot.engine.order_events.is_empty()
            || !self.hot.engine.applied_fills.is_empty()
            || self.terminal_prune_due()
            || self
                .hot
                .extra_engines
                .iter()
                .any(|(_, e)| !e.order_events.is_empty() || !e.applied_fills.is_empty())
    }

    /// [`Self::dispatch_applied_fills`] on a core of SEVERAL engines, every call: the deliveries
    /// ([`Self::dispatch_applied_fills_rounds`]) when an engine buffered an order event or a fill, else the prune alone,
    /// through no frame of the rounds' (callgrind 2026-12-16, `xv-core`: 0.4 entries a step found nothing, each paying
    /// that frame).
    ///
    /// How often: every message, step and pump of a core of several engines, in a backtest and live.
    #[inline(never)]
    fn dispatch_applied_fills_pending(&mut self) {
        if self.hot.engine.order_events.is_empty()
            && self.hot.engine.applied_fills.is_empty()
            && self
                .hot
                .extra_engines
                .iter()
                .all(|(_, e)| e.order_events.is_empty() && e.applied_fills.is_empty())
        {
            self.prune_terminal_order_client_ids();
            #[cfg(debug_assertions)]
            {
                self.debug_check_order_ids();
                self.debug_check_rare();
            }
            return;
        }
        self.dispatch_applied_fills_rounds();
    }

    /// The deliveries, then the prune: an engine buffered an order event or a fill, or (a core of one engine, whose door
    /// asked) a terminal entry aged out, and every round below then finds nothing.
    ///
    /// How often: once per pump that buffered an order event or a fill or whose prune is due (order cadence), in a
    /// backtest and live.
    #[inline(never)]
    #[expect(
        clippy::too_many_lines,
        reason = "the fill loop with its rare arms in line, not cut yet"
    )]
    fn dispatch_applied_fills_rounds(&mut self) {
        // Deliver the NON-terminal order-lifecycle transitions FIRST (an accept, a refused modify), so
        // an accept-then-fill sequence reaches the strategy in order, and hold every TERMINAL one (a
        // reject, a deny, a cancel, an expiry) until this pump's fills are delivered: a fill of an order
        // reaches `on_fill` before its order's end, on both engines (decision 0313). Cheap when nothing
        // is buffered (a length check). Folded into this one method so ALL its call sites — per-message,
        // idle, and the two teardown drains — deliver order events too, with no new call sites.
        // asked here, so a round that brought only fills calls nothing for the order events (on a core of several
        // engines too: their buffers are read here, so no empty batch pays the call)
        if !self.hot.engine.order_events.is_empty()
            || self.hot.extra_engines.iter().any(|(_, e)| !e.order_events.is_empty())
        {
            self.dispatch_order_events();
        }
        for _ in 0..8 {
            // NB `break`, not `return`: the prune sweep at the tail must run on the COMMON path
            // (nothing buffered) too, or `order_client_id_mount` would only ever be bounded on a dispatch that
            // happened to carry fills.
            if self.hot.engine.applied_fills.is_empty()
                && self.hot.extra_engines.iter().all(|(_, e)| e.applied_fills.is_empty())
            {
                break;
            }
            if self.hot.mounts.is_empty()
                && self.rare & RARE_EMULATED_WORKING == 0
                && !self.pending_owners_wait()
            {
                self.applied_fills_clear();
                break;
            }
            // swapped with the core's spare, as the order events above: the buffers keep their capacity
            let spare = std::mem::take(&mut self.hot.spare_applied_fills);
            let mut fills = std::mem::replace(&mut self.hot.engine.applied_fills, spare);
            for (_, e) in self.hot.extra_engines.iter_mut() {
                fills.append(&mut e.applied_fills);
            }
            // read in place, not moved out one by one; the buffer is cleared after the round. What is left of the round
            // after a fill is its iterator's (a margin call's close, `book_margin_call_fill`): the `for` loop's own
            // iterator, named.
            let mut round = fills.iter();
            while let Some(af) = round.next() {
                // The fill's order by its number, as the engine captured it at the fold (a hash only for an order its
                // engine held without one), and what this lane reads off its facts, in one read (`FillFacts`): every
                // per-order read below is by number.
                let (order, facts) = self.fill_facts(af.order_core_id, &af.fill.order_client_id);
                let f = &af.fill;
                // steal/core-per-mount-budget ATTRIBUTION: fold this fill into its ORIGINATING
                // mount's ledger (order client id -> mount), the weighted-average-cost fold `Account::fold`
                // itself runs (both call `vike_model::compute_fill`), so a mount that trades one
                // symbol tracks the same position the account does. Keyed by order client id — the SAME key the
                // strategy routing below now uses, so ledger and callback can never disagree about
                // which mount owns a fill; a fill whose order client id no mount minted (a manual ticket /
                // margin-call liquidation) is simply not attributed (see the residual view).
                // Off the p99 hot fold (fills are order cadence); runs even with no budget
                // (attribution is always-on + read-only).
                // (its facts' mount, else `mount_of_fill`'s fallback for an order whose entry was retired)
                let attributed =
                    facts.mount.or_else(|| self.mount_of_fill(order, &f.order_client_id));
                // ⚠ THE ORDER's OWN ENGINE, from the submit-time `order_client_id_venue` map, falling back to
                // the venue lookup for an order client id this process never submitted: the account the row
                // below keys by and the registry the completion below asks. Read once: nothing between the two
                // writes the map. Asking the wrong account's registry answers about an order it has never heard
                // of — which reads as "not completed" and leaves the attribution entry unretirable.
                let reidx = self.engine_of_fill(facts.engine, f);
                // The mount's route of the fill's venue, resolved once per fill: the engine its ledger row, its
                // account and its hook read below; and the mount's STEP PLAN, read once per fill (`runtime/plans.rs`):
                // its engine and that engine's venue, whether it declared a leg, what it hears. Nothing below writes a
                // fact the row reads (only a mount change does, writer 1), so the delivery reads it as it stood here.
                let mut routed = None;
                if let Some(midx) = attributed
                    && midx < self.hot.mount_attribution.len()
                {
                    let plan = self.step_plan(midx);
                    // The ACCOUNT the fill booked on (decision 0293): `None` when it is the book the row's
                    // route resolves for the venue (every fill of a mount with no leg on another account,
                    // so those rows stay as they were), else the order's own engine's account, which keys
                    // its own row so two accounts of one venue on one symbol never merge.
                    let order_engine = reidx;
                    // the route: the plan's engine for a fill on its venue (`route_of_key`'s first answer), else the law
                    let row_engine = if f.venue == plan.engine_venue {
                        plan.engine
                    } else {
                        self.route_of_key(EngineRoute::Mount(midx), f.venue).unwrap_or(0)
                    };
                    debug_assert_eq!(
                        row_engine,
                        self.route_of_key(EngineRoute::Mount(midx), f.venue).unwrap_or(0),
                        "slot {midx}'s planned route"
                    );
                    routed = Some((row_engine, plan));
                    let row_account = self.mount_row_account_key(row_engine, f.venue, order_engine);
                    let aeidx = if row_account.is_some() { order_engine } else { row_engine };
                    // ⚠ An account holding a foreign-quoted symbol hands over what it folded THIS fill
                    // with — the effective contract value (the unit times the rate in force at the
                    // fold) and the commission as booked in the account's currency — because
                    // re-reading the value here could price the fill at a rate that has since moved
                    // (the bounded drain above leaves fills for the next message) and the raw
                    // commission may be in the symbol's currency. Every other account has `None`
                    // and reads the value it always read, and the commission THE ACCOUNT booked
                    // (`Account::commission_in_quote`, a pure function of the fill and that value):
                    // the raw figure on every linear contract, the coin commission at the fill price on an
                    // INVERSE one (deribit's commission is ETH, so the raw ~1/2380 of its dollar value used
                    // to reach the mount's net PnL, the drawdown latch and the per-mount budget).
                    let (value, commission) = self.fill_row_terms(af, aeidx);
                    // The row of the fill's own instrument: the same fold on every row. A slot that declared no leg
                    // (its plan's) books into its own row while its ledger holds no leg row (`fill_row_is_own`'s first
                    // answer), else that law.
                    let own_row = row_account.is_none()
                        && (!plan.declared && self.hot.mount_attribution[midx].legs.is_empty()
                            || self.fill_row_is_own(midx, f.venue, f.symbol));
                    debug_assert_eq!(
                        own_row,
                        row_account.is_none() && self.fill_row_is_own(midx, f.venue, f.symbol),
                        "slot {midx}'s planned own row"
                    );
                    let attr = if own_row {
                        &mut self.hot.mount_attribution[midx]
                    } else {
                        // the row's key is the fill's own, its handles as they came: no lookup
                        let key = vike_model::InstrumentKey { venue: f.venue, symbol: f.symbol };
                        self.hot.mount_attribution[midx].leg_mut(key, row_account.as_ref())
                    };
                    // A COMMISSION CORRECTION of a fill the account already folded (`Event::CommissionCorrection`,
                    // decision 0238) moves no position: only the commission, by the change the account booked.
                    if af.is_commission_only() {
                        attr.commissions_paid += commission;
                    } else {
                        attr.fold_fill(f.side, f.last_qty, f.last_price, value, commission);
                    }
                    // …and the row as it now stands: on its engine's lot, then in the ownership file
                    // (`Self::after_row_fold`). One byte while there is neither (`RARE_ROW_AFTER_FOLD`).
                    if self.rare & RARE_ROW_AFTER_FOLD != 0 {
                        self.after_row_fold(af, midx, (own_row, row_account), aeidx);
                    }
                }
                // A commission correction is no execution: no order completes by it, and no strategy hears it.
                if af.is_commission_only() {
                    // …but a waiting mount's own one moves its pending row (`Self::fold_unbound_fill`; its fill is
                    // folded in `Self::fill_without_mount`). One bit read while none waits.
                    if self.rare & RARE_PENDING_OWNERS != 0 && routed.is_none() {
                        self.fold_unbound_fill(af, order, reidx);
                    }
                    continue;
                }
                // A FULLY-FILLED order is terminal too — but `OrderEvent::from_event` returns
                // `None` for fills, so it never appears on the order-event lane above. This is the
                // ONLY place a filled order's attribution entry can be made retirable, and for a
                // maker it is the MAJORITY of them. The order's status the step of THIS fill left
                // (`AppliedFill::status_after`, filed at the fold) is the authority on whether this fill
                // completed the order. Queued, never erased here: the linger window is exactly what
                // protects the NEXT fill on this order client id if one still comes.
                let completed = match af.status_after {
                    // A fill ends its order here only when its step left it `Filled` (B9, B9-2): an order the pump
                    // filled 1 + 1 reads `PartiallyFilled` at the first and ends once, after the second; an order a
                    // later event of the pump ended (a volume cap's `Canceled` after its part fill) is ended by that
                    // event, held for after the fills (`dispatch_order_events`, which retired its id already,
                    // `retire_held_ends`) and heard by it, never as a `Filled`.
                    Some(status) => status == vike_model::OrderStatus::Filled,
                    // An order the restore found FILLED WHILE DOWN is in no registry: the fill of it the book folds that
                    // takes the last of what was left of it ends it for its mount, once (decision 0303), so every
                    // partial fill before it reaches the mount under the order's id.
                    // one bit read while the restore found none (`rare`)
                    None => match order {
                        Some(o) => {
                            self.rare & RARE_RESTORE_FILLED != 0
                                && self.restore_fill_ends(o, f.last_qty)
                        }
                        None => false,
                    },
                };
                if completed {
                    // its end: no id names it any more (the note retires it, `deliver_order_event`'s rule); its facts
                    // keep the id
                    let ts = self.hot.engine.now_ms;
                    self.note_terminal_order_client_id(order, ts);
                }
                // The order kinds a plain core holds none of, ONE test of the word (`RARE_ORDER_KINDS`). A working
                // emulated order's CHILD (`emulated.rs`): it counts toward its parent, and its owner hears it under the
                // PARENT's id, never the child's end. A rebalance's child: its fill names its rebalance (decision 0313).
                let (parent, rebalance_strategy_id) = if self.rare & RARE_ORDER_KINDS == 0 {
                    debug_assert!(
                        self.hot.orders.strategy_ids(order).1.is_none(),
                        "an order's facts carry a rebalance's id, the core's bit is clear"
                    );
                    (None, None)
                } else {
                    self.order_kinds_hear_fill(f, order, af.mode, completed)
                };
                let completed = completed && parent.is_none();
                // Route each fill to the mount that MINTED its order client id (bug B) — the same exact key the
                // attribution fold just used, so for a LIVE mount the ledger and the callback cannot
                // disagree about which mount a fill belongs to (an UNMOUNTED mount's tombstone ledger
                // still takes its straggler; delivery skips it). A fill no mount minted reaches NO
                // mount (decision 0116): the account already took it, a strategy reads the move through
                // `broker.position`, and it sits in the residual row, not in any ledger.
                let Some(mount_slot) =
                    attributed.filter(|&i| self.hot.mounts.get(i).is_some_and(Option::is_some))
                else {
                    self.fill_without_mount(
                        af,
                        round.as_slice(),
                        reidx,
                        completed,
                        parent.is_some(),
                    );
                    continue;
                };
                // `mount_slot` is the attributed mount: its route and its plan, read above with its ledger row (a live
                // slot has one)
                let (routed, plan) = routed.unwrap_or_else(|| {
                    let route = self.route_of_key(EngineRoute::Mount(mount_slot), f.venue);
                    (route.unwrap_or(0), self.step_plan(mount_slot))
                });
                // The strategy's NAME of the filled instrument: a leg it names by its account
                // (`SYMBOL@venue/LABEL`, decision 0293) hears its fills under that name, read off the
                // order's own engine (`reidx`, its account); every other fill as before, and a slot that declared no
                // leg (its plan's) names none.
                let leg_name = if plan.declared {
                    self.leg_name_of_fill(mount_slot, f.venue, f.symbol, reidx)
                } else {
                    None
                };
                debug_assert_eq!(
                    leg_name,
                    self.leg_name_of_fill(mount_slot, f.venue, f.symbol, reidx),
                    "slot {mount_slot}'s planned leg name"
                );
                let feidx = if leg_name.is_none() { routed } else { reidx };
                let value = self.engine(feidx).account.base_value_of_key(f.symbol);
                // The id the strategy holds for the order behind this fill, so the fill names its order (decision
                // 0313): read off its facts above, no lookup (nothing since moved them: its end retires the id but
                // keeps it); an emulated CHILD's fill names its PARENT's (the one order its owner sees, `emulated.rs`),
                // read off the parent's number. Its rebalance's id was read past the word's test above.
                let order_strategy_id = match parent {
                    Some(parent) => self.hot.orders.strategy_ids(Some(parent)).0,
                    None => facts.strategy_id,
                };
                // the order's death below is an order event: heard by the mount's declaration (`Strategy::
                // hears_order_events`, its ends in `Strategy::hears`, its plan's), of an order a placing verb made
                // (`deliver_order_event`'s rule); the fill itself is heard by `StrategyHears::FILLS`
                let death_heard = completed && order_strategy_id.is_some() && plan.order_ends;
                let fill = Fill {
                    side: f.side,
                    size: f.last_qty,
                    price: f.last_price,
                    // In the money the contract settles in, the one the strategy's own PnL fold books:
                    // an inverse commission the paper book states in dollars reaches it as the coin a venue states.
                    commission: vike_execution::Account::commission_in_settle(value, f),
                    timestamp: f.timestamp,
                    is_maker: f.liquidity_side.is_maker(),
                    // the fill's own interned name, or the leg's (interned above; a leg fill only)
                    symbol: leg_name.unwrap_or(f.symbol),
                    // the call that made the book fill (`pump_client_as`), or a venue's own
                    mode: af.mode,
                    order_strategy_id,
                    rebalance_strategy_id,
                };
                // the hook's price: the account mark of the fill's own interned symbol, on its engine's venue when the
                // fill names it (every fill of a mount's own book: one compare; no text compared, nothing interned again),
                // where it is above zero, else the fill's price (`delivery_price`), valued when the hook asks
                // (`DeliveryQuotes`)
                let e = self.engine(feidx);
                let venue =
                    if f.venue == e.venue { Some(e.venue) } else { self.kept_venue(f.venue) };
                let mark = venue.map(|venue| vike_model::InstrumentKey { venue, symbol: f.symbol });
                // the mount's own series, by its slot's id (empty before its first bar; none for a mount with no series),
                // read where it lies by the booking and the hook, never by a refcount
                let series = self.mount_series_id(mount_slot);
                // pre-seed the cache may be empty: index 0 with empty bars (`deliver_to_slot`) — the same
                // contract as the tick lane (strategies must not index blindly pre-bars)
                // The mount's CLOSED TRADES take this fill BEFORE its strategy hears it, so the rows it closed
                // are in what the broker below lends (`closed_trades.rs`, the simulator's booking), on the
                // mount's bar length by its slot.
                let fx = af.fx.map(|fx| (fx.value, fx.charge));
                let bar_ms = self.mount_bar_ms(mount_slot);
                self.book_closed_trade(mount_slot, &fill, fx, value, (series, bar_ms));
                // The declared per-symbol read tables (`deliver_to_slot`, a declared mount only: none for a
                // single-symbol mount, which is what keeps this byte-identical). ⚠ The FILL's symbol is the
                // dispatching one, so it gets NO row and `position(f.symbol)` keeps answering from
                // the `af.position_after` scalar below — the state after THIS fill rather than after
                // the whole batch, which is the guarantee `applied_fills`' per-fill snapshot exists
                // for. Every OTHER declared instrument now answers about itself instead of about the
                // filled one — a misread `vike_market_making::xemm`'s `HedgeLedger` used to name as one of its
                // three reasons for folding its own fill stream rather than reading the `OrderBroker`
                // seam. That doc is amended: two of the three were THIS defect and its cross-venue
                // sibling; what survives is intrinsic (a symbol-less position read, and
                // in-flight hedge state no broker read of any shape can see).
                // A mount its not-active policy stopped hears nothing (`mount_policy.rs`): its ledger and its
                // closed trades took the fill above.
                if self.mount_is_stopped(mount_slot) || self.hot.mounts[mount_slot].is_none() {
                    continue;
                }
                // start, status, fill (decision 0305): the tell's policy may stop the mount, its hook may empty the
                // slot; asked again only when one of them runs (`mount_unstarted_or_told`; F0 2026-12-15: core full
                // -0.62 instr/bar, xv-core -2.73/step), which values the price before their hooks
                let price = if self.mount_unstarted_or_told(mount_slot) {
                    let at = fill.timestamp;
                    match self.mount_started_and_told(mount_slot, at, feidx, mark, Some(fill.price))
                    {
                        Some(price) => price,
                        None => continue,
                    }
                } else {
                    f64::NAN
                };
                // a strategy deaf to its fills (`StrategyHears::FILLS`, its plan's) is handed none: its ledger and its
                // closed trades took this one above, and its order's end, when it hears ends, rides the delivery alone.
                // (`DEAF_TO_FILLS` clear says every live slot's is set: its one writer, `rebuild_mount_numbers`, asks the
                // same declaration, `order_and_fill_hearing`.)
                let fill_heard = plan.fills;
                debug_assert!(
                    self.rare & DEAF_TO_FILLS != 0 || fill_heard,
                    "slot {mount_slot} is deaf to fills"
                );
                // the start and the tell above run hooks: none moves the row read once at the top of this fill
                debug_assert_eq!(
                    plan,
                    self.step_plan(mount_slot),
                    "slot {mount_slot}'s plan moved within its fill"
                );
                if !fill_heard && !death_heard {
                    continue;
                }
                let reads = DeliveryReads {
                    engine: feidx,
                    symbol: f.symbol,
                    price,
                    mark,
                    now: fill.timestamp,
                    skip: Some(fill.symbol),
                    lends: Lends::Fill {
                        position: af.position_after,
                        average_price: af.average_after,
                        value,
                        equity: af.equity_after,
                        series,
                        price: fill.price,
                    },
                };
                let venue = DrainVenue::Fill(feidx, f.venue);
                self.deliver_to_slot::<false>(
                    mount_slot,
                    plan.declared,
                    reads,
                    venue,
                    |mount, broker| {
                        if fill_heard {
                            mount.strategy.on_fill(broker, &fill);
                        }
                        // ...and, when THIS fill completed the order, the order's DEATH — the third way a
                        // resting order dies, and for a maker the most common. `on_fill` above cannot carry
                        // it: `Fill` has no order-client-id and no remaining quantity, so a strategy could
                        // only guess (and guesses wrong on any partial-fill sequence). Delivered
                        // SECOND and on the SAME `LiveBroker` snapshot, so the money is folded before the
                        // slot is freed and anything either hook buffers drains together through the one
                        // live path. `completed` is the status this fill's step left, already read above —
                        // the authority — so this adds no new judgement, only a delivery.
                        if death_heard {
                            mount.strategy.on_order_event(
                                broker,
                                &vike_model::OrderEvent {
                                    order_strategy_id,
                                    rebalance_strategy_id,
                                    kind: vike_model::OrderEventKind::Filled,
                                },
                            );
                        }
                    },
                );
            }
            fills.clear();
            self.hot.spare_applied_fills = fills;
            self.hot.dirty = true;
        }
        // the ends held back above, after the fills (the one delivery order)
        if !self.hot.spare_order_ends.is_empty() {
            self.deliver_order_ends();
        }
        // AFTER every delivery round, never before: a fill buffered for THIS dispatch must have had
        // its chance to find its owner before any entry is retired.
        self.prune_terminal_order_client_ids();
        #[cfg(debug_assertions)]
        {
            self.debug_check_order_ids();
            self.debug_check_rare();
        }
    }

    /// The value and the commission a ledger row folds applied fill `af` with, the fill booked on engine `e`'s account:
    /// what an account holding a foreign-quoted symbol folded THIS fill with (`AppliedFill::fx`, the effective value and
    /// the commission booked in the account's currency), else the value that account reads and the commission it booked
    /// (`vike_execution::Account::commission_in_quote`).
    /// How often: once per fill of a mount's order, in line in the fill lane (every fill of a usual run); and once per
    /// forced-close fill a mount holds (`CoreThread::book_margin_call_fill`), never on a bench row.
    #[inline]
    pub(crate) fn fill_row_terms(
        &self,
        af: &vike_execution::execution_engine::AppliedFill,
        e: usize,
    ) -> (vike_model::ContractValue, f64) {
        let f = &af.fill;
        match af.fx {
            Some(fx) => (fx.value, fx.charge),
            None => {
                let value = self.engine(e).account.contract_value_of_key(f.symbol);
                (value, vike_execution::Account::commission_in_quote(value, f))
            }
        }
    }

    /// Whether a fill of `(venue, symbol)` books into mount `midx`'s OWN ledger row
    /// ([`MountAttribution`]). A mount with no legs (none declared, none restored) has one row, whatever
    /// the fill says: that is what keeps its fold and its bytes as they were. A tombstone's declared
    /// legs are cleared with its slot, so its rows answer for it: its straggler still finds its row.
    /// The leverage judge reads the row an order's fill would book into by it (`leverage_refusal_on`), the order's
    /// venue and symbol as sent, typed.
    ///
    /// How often: once per fill of a mount that declared legs or booked a leg row, and once per order the leverage
    /// judge weighs, in a backtest and live.
    pub(crate) fn fill_row_is_own(
        &self,
        midx: usize,
        venue: vike_model::Venue,
        symbol: vike_marketdata::Symbol,
    ) -> bool {
        if self.hot.mount_symbols[midx].is_empty()
            && self.hot.mount_attribution[midx].legs.is_empty()
        {
            return true;
        }
        // the venue compared as a value, the symbol as the mount's key's handle (cold: a mount that booked a leg row)
        self.mount_v(midx) == vike_model::InstrumentKey { venue, symbol }
    }

    /// **A delivery's hook over mount `slot`'s own step broker, IN its slot** (an order event, a fill and its order's
    /// end): the broker brought up to date where it stands (`ready_mount_broker`: its copies and the ledger taken again
    /// only when they moved), `reads` written over it, and the figures of `reads.symbol` off engine `reads.engine`: a
    /// fill's written (its own position and contract value, the quote rate), an order event's answered at the ask
    /// (`Lends::AtTheAsk`: `StepReads`, as a tick step lends them; a debug build writes them too and asserts every
    /// answer); the grid is the slot's copy, never written here (`refresh_mount_trading`). Every field a lent spare was
    /// written (`BrokerReads`) reads the same here, so the hook reads what it read before. The slot's mount and its
    /// broker are borrowed apart under the slot's hold (`broker/slot.rs`'s `SlotHold`), as a step borrows them: an unwind out of `hook` empties the slot (decision 0302). The series'
    /// history is borrowed for the hook where it lies, a fill's and an order event's alike; a
    /// hook that buffered something is drained on `venue` with its broker out of the slot (`drain_step_buffered`), one
    /// that buffered nothing is answered in place. `declared` is the slot's plan's (`StepPlan::declared`: its mount
    /// declared legs), which its caller read.
    ///
    /// How often: once per order event or fill a mount hears, in a backtest and live.
    ///
    /// `inline(always)`: each copy (an order event's hook, a fill's) has one caller, once an order: their frames go,
    /// F0 core full -0.93 instr/bar, folio-core 10 -9.48/step, tick-core 100 -0.31/tick. A DECLARED mount's delivery
    /// (its tables and its legs' quotes) is its own copy, out of line ([`Self::deliver_to_declared_slot`]), so every
    /// other mount's carries none of it. `AT_THE_ASK` is `reads.lends`' kind (`Lends::AtTheAsk`, else `Lends::Fill`),
    /// which each caller builds: a const, so the declared copy of each carries its own arm alone (callgrind of #4780:
    /// the other arm pushed the slot's broker pointer onto the stack, xv-core +2.47 instr a step).
    #[inline(always)]
    fn deliver_to_slot<const AT_THE_ASK: bool>(
        &mut self,
        slot: usize,
        declared: bool,
        reads: DeliveryReads,
        venue: DrainVenue,
        hook: impl FnOnce(&mut Mount, &mut LiveBroker),
    ) {
        if declared {
            self.deliver_to_declared_slot::<AT_THE_ASK>(slot, reads, venue, hook);
        } else {
            self.deliver_to_slot_as::<false, AT_THE_ASK>(slot, reads, venue, hook);
        }
    }

    /// [`Self::deliver_to_slot`]'s body, `DECLARED` whether the slot's mount declared legs: its bar rows and leg values
    /// lent, and its legs' positions and prices answered at the ask: an order event's on its lane
    /// (`StepLane::DeclaredTick`), a fill's, whose broker reads every other figure off the fields the fill wrote, on
    /// `LiveBroker::filling` (the fill's own symbol given no row). `AT_THE_ASK`: [`Self::deliver_to_slot`]'s.
    ///
    /// How often: as [`Self::deliver_to_slot`].
    ///
    /// `inline(always)`: the body of its one caller each copy, in line in both delivery loops as before; with the
    /// declared copy's legs in the one body F0 2026-12-14 read tick-core 100 +0.32 instr/quote, tick-core-msg 100
    /// +8.24.
    #[inline(always)]
    #[expect(
        clippy::too_many_lines,
        reason = "both lends' arms and the declared copy's in one body, not cut yet"
    )]
    pub(in crate::runtime) fn deliver_to_slot_as<const DECLARED: bool, const AT_THE_ASK: bool>(
        &mut self,
        slot: usize,
        reads: DeliveryReads,
        venue: DrainVenue,
        hook: impl FnOnce(&mut Mount, &mut LiveBroker),
    ) {
        let DeliveryReads { engine: engine_index, symbol, price, mark, now, skip, lends } = reads;
        // a debug build values the hook's price before the hook too, which its every answer at the ask is asserted
        // equal to (`DeliveryQuotes`)
        #[cfg(debug_assertions)]
        let valued = {
            let fill_price = match &lends {
                Lends::Fill { price, .. } => Some(*price),
                Lends::AtTheAsk { .. } => None,
            };
            let mark = mark.and_then(|key| self.mount_account_mark(slot, engine_index, key));
            delivery_price(mark, fill_price)
        };
        let declared = DECLARED;
        debug_assert_eq!(
            declared,
            self.rare & RARE_MOUNT_MULTI != 0 && !self.hot.mount_symbols[slot].is_empty(),
            "slot {slot}'s delivery copy"
        );
        self.ready_mount_broker(slot);
        // a single-symbol mount's broker reads none (its views would be empty); a declared one's legs' positions and
        // prices are the hook's to ask (`legs` below), a fill's own symbol given none (`skip`)
        if declared {
            self.lend_bar_views_in_slot(slot);
            #[cfg(debug_assertions)]
            self.write_leg_quotes(slot, skip);
        }
        let inputs = self.inputs_at(slot, now);
        let max_leverage = self.mount_max_leverage(slot);
        let seed = self.seed_of(engine_index);
        let CoreThread {
            hot: CoreHot { mounts, mount_brokers, engine, extra_engines, bars, config, .. },
            cold,
            ..
        } = &mut *self;
        let primary = &*engine;
        let engine = if engine_index == 0 { primary } else { &extra_engines[engine_index - 1].1 };
        // an order event's strategy equity, valued when its hook asks: the placing step's while its key stands
        let kept = match &lends {
            Lends::AtTheAsk { kept, .. } => *kept,
            Lends::Fill { .. } => None,
        };
        let legs = declared.then(|| StepLegQuotes {
            equity: StepEquity {
                engine,
                seed,
                config: &config.price_config,
                kept: std::cell::Cell::new(kept),
            },
            rows: &cold.mount_view_rows[slot].1[..],
            primary,
            extras: &extra_engines[..],
            config: &config.price_config,
            skip,
        });
        let hold = crate::runtime::broker::slot::SlotHold {
            mount: &mut mounts[slot],
            broker: &mut mount_brokers[slot],
        };
        let delivered = match (hold.mount.as_deref_mut(), hold.broker.as_deref_mut()) {
            (Some(mount), Some(mb)) => 'deliver: {
                // the delivery's quotes, borrowed by its broker for the hook (`DeliveryQuotes`): its price valued when
                // the hook asks, with a declared mount's legs (an order event's equity among them), or an order
                // event's equity alone (a fill's hook reads its equity from the field)
                let priced: DeliveryQuotes<'_, C, StepLegQuotes<'_, C>>;
                let asked: DeliveryQuotes<'_, C, StepEquity<'_, C>>;
                let b = &mut *mb.broker;
                // `NAN` where the hook's price is valued at the ask (`LiveBroker::price_now`)
                b.price = price;
                debug_assert!(b.bars.is_empty(), "a parked mount broker holds a series' history");
                b.now = now;
                b.inputs = inputs;
                #[cfg(debug_assertions)]
                let lent = b.ids;
                // the delay label is the slot's copy, taken when a new label moved the copies (`ready_mount_broker`)
                debug_assert_eq!(
                    b.data_delay, cold.mount_delays[slot],
                    "slot {slot}'s delay label"
                );
                let limits = &engine.gate.limits;
                // the leverage ceiling's inputs: the slot's cap, and the margin off the delivery's own engine
                b.set_leverage_inputs(max_leverage, limits.initial_margin_requirement);
                let mut broker = match lends {
                    Lends::Fill {
                        position,
                        average_price,
                        value,
                        equity,
                        series,
                        price: fill_price,
                    } if !AT_THE_ASK => {
                        b.equity = equity;
                        b.set_position(position, average_price);
                        b.set_contract_value(value);
                        mb.value_seen = Some((engine.account.values_epoch(), symbol));
                        b.set_quote_rate(engine.account.quote_rate_of(symbol));
                        // the series' history, borrowed for the hook where it lies (a mount with no series reads the
                        // broker's own empty one)
                        let history = series.map(|id| &bars[id].closed);
                        b.index = history.map_or(0, |h| h.len().saturating_sub(1));
                        priced = DeliveryQuotes {
                            quotes: legs,
                            engine,
                            mark,
                            seen: &mb.mark_seen,
                            fill_price: Some(fill_price),
                            #[cfg(debug_assertions)]
                            valued,
                        };
                        // a fill's broker reads its fields and its series' history, a declared mount's legs and its
                        // price at the ask
                        let fill_legs = priced
                            .quotes
                            .as_ref()
                            .map(|l| l as &dyn crate::runtime::broker::slot::StepQuotes);
                        LiveBroker::filling(&mut mb.broker, history, fill_legs, &priced)
                    }
                    Lends::AtTheAsk { series, .. } if AT_THE_ASK => {
                        let history = series.map(|id| &bars[id].closed);
                        b.index = history.map_or(0, |h| h.len().saturating_sub(1));
                        // the lane's quotes: a declared mount's legs (its equity among them), else the equity alone,
                        // each with the hook's price
                        let quotes: &dyn crate::runtime::broker::slot::StepQuotes = match legs {
                            Some(legs) => {
                                priced = DeliveryQuotes {
                                    quotes: Some(legs),
                                    engine,
                                    mark,
                                    seen: &mb.mark_seen,
                                    fill_price: None,
                                    #[cfg(debug_assertions)]
                                    valued,
                                };
                                &priced
                            }
                            None => {
                                asked = DeliveryQuotes {
                                    quotes: Some(StepEquity {
                                        engine,
                                        seed,
                                        config: &config.price_config,
                                        kept: std::cell::Cell::new(kept),
                                    }),
                                    engine,
                                    mark,
                                    seen: &mb.mark_seen,
                                    fill_price: None,
                                    #[cfg(debug_assertions)]
                                    valued,
                                };
                                &asked
                            }
                        };
                        // a debug build writes the reads too, as a step does, and asserts every answer at the ask
                        // equals its field
                        // (the equity is not written: it is answered at the ask alone, `LiveBroker::equity_now`)
                        if cfg!(debug_assertions) {
                            let (position, average) = engine.position_and_average_of_key(
                                symbol,
                                vike_model::events::PositionSide::Both,
                            );
                            b.set_position(position, average);
                            let value_key = (engine.account.values_epoch(), symbol);
                            if mb.value_seen != Some(value_key) {
                                b.set_contract_value(engine.account.base_value_of_key(symbol));
                                mb.value_seen = Some(value_key);
                            }
                            b.set_quote_rate(engine.account.quote_rate_of(symbol));
                        }
                        let step = crate::runtime::broker::slot::StepReads {
                            account: &engine.account,
                            limits,
                            position_key: (
                                vike_model::InstrumentKey { venue: engine.venue, symbol },
                                vike_model::events::PositionSide::Both,
                            ),

                            seen: &mb.position_seen,
                            // the equity and the price answered at the ask, and a declared mount's legs' positions and
                            // prices too
                            lane: if declared {
                                crate::runtime::broker::slot::StepLane::DeclaredTick(quotes)
                            } else {
                                crate::runtime::broker::slot::StepLane::TickAsked(quotes)
                            },
                            history,
                        };
                        LiveBroker::stepping(&mut mb.broker, step)
                    }
                    // every caller builds the kind it names (`deliver_to_slot`): a copy handed the other's delivers
                    // nothing, its slot as it stood
                    _ => {
                        std::hint::cold_path();
                        break 'deliver None;
                    }
                };
                #[cfg(debug_assertions)]
                broker.debug_check_step_reads();
                hook(mount, &mut broker);
                // `drain_broker`'s quiet answer, read in place: a hook that buffered nothing and read no input
                let b = &mut *mb.broker;
                #[cfg(debug_assertions)]
                b.debug_check_buffered(lent);
                let quiet = b.inputs.is_none() && !b.buffers_anything();
                if quiet && declared {
                    b.positions.clear();
                    b.prices.clear();
                    // kept for the next hook while a history run keeps them (`CoreCold::keep_bar_views`)
                    if !cold.keep_bar_views {
                        b.bar_views.clear();
                        b.leg_values = None;
                    }
                }
                Some(quiet)
            }
            // checked by the caller (the slot's mount) and made above (its broker)
            _ => None,
        };
        // The hook returned: the slot keeps its mount, and its broker unless the hook buffered something, whose drain
        // takes the broker out of the slot (a hook the drain reaches may take the slot's).
        let drained = match delivered {
            Some(false) => hold.broker.take(),
            _ => None,
        };
        std::mem::forget(hold);
        let Some(quiet) = delivered else { return };
        match drained {
            Some(mb) => self.drain_step_buffered(slot, mb, venue, None, symbol, now, declared),
            None if quiet && self.hot.mount_states[slot] != MountState::Pending => {
                self.hot.dirty = true
            }
            None => {}
        }
    }

    /// Queue `order_client_id`'s attribution entry for retirement, stamped `now` — called when its order is
    /// first observed TERMINAL (a non-fill lifecycle transition in [`Self::dispatch_order_events`],
    /// or a fill that COMPLETED it in [`Self::dispatch_applied_fills`]).
    ///
    /// **This ERASES NOTHING.** `Event::Fill` is a SEPARATE event from the FSM terminal that
    /// accompanies it, the two carry no ordering contract, and `Account::apply_fill` folds a fill
    /// regardless of FSM state (the terminal-drop guard is on the FSM lane only) — so a partial fill
    /// racing its own cancel ack, or a reconnect re-delivering executions, lands after the order is
    /// terminal. With the entry already gone that fill is UNATTRIBUTED and books into the residual row instead of
    /// the mount that traded it. So the entry LINGERS for [`ORDER_CLIENT_ID_PRUNE_LINGER_MS`] and
    /// [`Self::prune_terminal_order_client_ids`] retires it later. A history core's lingers 0 (`assemble_core`, the
    /// owner's «yes» of 2026-12-15): its paper books answer every event of an order in the fold that made it, before
    /// the dispatch tail the prune runs on, so the order is freed at the end of the dispatch that saw it end.
    ///
    /// Only order client ids `order_client_id_mount` or `order_client_id_venue` actually holds are queued (an order on a
    /// default account that no mount minted has nothing to retire). The engine row goes with the entry, and after it
    /// a late event finds its engine by [`Self::engine_of_order_key`]. A repeat — an order seen
    /// terminal more than once — simply queues a second entry; the later `remove` is a no-op, which
    /// is cheaper than de-duplicating on the way in.
    ///
    /// By number: every numbered order is queued (an order no mount and no row names is only freed at its turn, the
    /// prune's effects are its tracked orders' alone, as before), and an order the core never numbered is in none of
    /// the stores the prune bounds.
    ///
    /// **Its id is retired in the same read of its facts** (`CoreOrders::retire_id`): after its terminal no id names
    /// the order, so a modify of it is `NoSuchOrder`, as on the simulator, and a cancel a no-op; its facts keep the id,
    /// so a late event or fill is still stamped with it.
    ///
    /// How often: once per order's end (an end event, the fill that ended it), in a backtest and live.
    pub(crate) fn note_terminal_order_client_id(&mut self, order: Option<OrderCoreId>, now: i64) {
        let Some(order) = order else { return };
        if self.hot.orders.retire_id(order) {
            self.hot.order_client_id_terminal.push_back((order, now));
        }
    }

    /// Whether the oldest queued terminal entry has aged past [`ORDER_CLIENT_ID_PRUNE_LINGER_MS`] at the engine's
    /// clock: what [`Self::prune_terminal_order_client_ids`] retires next.
    ///
    /// How often: every message, bar, quote and pump (one compare), in a backtest and live.
    #[inline]
    fn terminal_prune_due(&self) -> bool {
        // the head's due time is kept with the queue (`TerminalQueue`): one compare per message
        self.hot.order_client_id_terminal.due_at(self.hot.engine.now_ms)
    }

    /// Retire every queued attribution entry that has been terminal for at least
    /// [`ORDER_CLIENT_ID_PRUNE_LINGER_MS`] — the drain half of [`Self::note_terminal_order_client_id`], and the bound on
    /// the growth of `order_client_id_mount` and of `order_client_id_venue`.
    ///
    /// The queue is append-ordered on a monotone core clock, so the eligible entries are a PREFIX:
    /// pop from the front while the head has aged out, stop at the first that has not. An empty
    /// queue — and a queue whose head is still fresh, which is the steady state — costs one
    /// comparison (`TerminalQueue::due_at`).
    ///
    /// How often: once per delivery round and per pending check of a core of several engines, in a backtest and live.
    ///
    /// `#[inline]`: that one comparison is asked here, the sweep called only when an entry is due.
    #[inline]
    fn prune_terminal_order_client_ids(&mut self) {
        if self.terminal_prune_due() {
            self.prune_due_terminal_order_client_ids();
        }
    }

    /// [`Self::prune_terminal_order_client_ids`]'s sweep, once the head is due. Each order's facts are read ONCE, by its
    /// number: its mount and its row taken in that read (what the free and the forget below read), then its registry
    /// row freed and its facts released. An order its registry freed BY ITS NUMBER is released with no `unbind` round
    /// over the engines (`CoreThread::release_order`'s): a number is bound in one registry at most (one order client
    /// id on two engines is two orders under two numbers, decision 0207's point 5), and that registry dropped the binding
    /// with the row (`OrderRegistry::free_finished_core_id`). F0 2026-12-15: core full -1.76 instr/bar, xv-core
    /// -12.22/step, folio-core 10 -17.38/step.
    ///
    /// How often: once per dispatch whose oldest terminal entry aged out (order cadence; a history core, which keeps
    /// no linger, every dispatch after an order's end), in a backtest and live.
    #[inline(never)]
    fn prune_due_terminal_order_client_ids(&mut self) {
        while self.terminal_prune_due() {
            let Some((order, _)) = self.hot.order_client_id_terminal.pop_front() else {
                break;
            };
            // a repeat entry of an order already freed, or one freed since (its number answers nothing)
            let Some(facts) = self.hot.orders.get_mut(order) else { continue };
            let (mount, row) = (facts.mount.take(), facts.row.take());
            // An order neither a mount nor a row names was never the prune's to bound: its number just goes. A history
            // core's engine frees the finished order here, at the tail of the dispatch that saw it end (it keeps no
            // linger), its id with it (`OrderRegistry::free_finished`). A live engine frees nothing: bool reads.
            let mut freed = false;
            if (mount.is_some() || row.is_some())
                && (self.hot.engine.registry.frees_finished()
                    || self.hot.extra_engines.iter().any(|(_, e)| e.registry.frees_finished()))
            {
                // its row, else what `engine_of_order` answers for an order with none (its row taken above was none);
                // a core of one engine has no other answer than engine 0, so it asks nothing
                let engine_index = match row {
                    Some(engine) => engine,
                    None if self.hot.extra_engines.is_empty() => 0,
                    None => self.engine_of_rowless(order),
                };
                // held under its number: freed by it (one find), or kept while it has not finished
                freed = self.engine_mut(engine_index).registry.free_finished_core_id(order);
                if !freed {
                    self.free_finished_unnumbered(engine_index, order);
                }
            }
            if mount.is_some()
                && self.rare & (RARE_RESTORED_ORDERS | RARE_RESTORE_FILLED | RARE_ORDER_OWNERS) != 0
            {
                self.forget_pruned_mount_order(order);
            }
            if freed {
                // the one registry that bound its number dropped it with the row: nothing is left to unbind
                debug_assert!(
                    (0..=self.hot.extra_engines.len()).all(|i| self
                        .engine(i)
                        .registry
                        .position_of(order)
                        .is_none()),
                    "a number freed by its registry is still bound in one"
                );
                self.hot.orders.release(order);
            } else {
                self.release_order(order);
            }
        }
    }

    /// The engine whose registry frees the order numbered `order`, which kept no row, on a core of several engines (the
    /// prune's question): one sent to the primary needs none there, which is what its name answers too
    /// (`engine_without_row`: engine 0's registry holds it, and needs no row), read by number with no text rendered or
    /// parsed; any other, by its name.
    ///
    /// How often: once per pruned order that kept no row, on a core of several engines (the `xv-core` rows), in a
    /// backtest and live; out of line with no `#[cold]`, which cost xv-core 1.2 instr a fill (F0 2026-12-24).
    #[inline(never)]
    fn engine_of_rowless(&self, order: OrderCoreId) -> usize {
        if self.hot.orders.get(order).is_some_and(|f| f.engine == Some(0))
            && !self.order_client_id_row_needed(0)
        {
            return 0;
        }
        self.engine_of_order(order).unwrap_or(0)
    }

    /// **THE one write of a mount's ownership of an order it minted**: the order numbered `order` belongs to mount
    /// `mount_index` in its facts, and — when the ownership file is on — that is recorded
    /// as an `own` under the mount's ID, so the order still has its owner after a restart (decision
    /// 0113). Called by every site that lowers an order a mount's strategy caused: the strategy
    /// submit choke point ([`Self::apply_strategy_intent`]), a fired stop
    /// ([`Self::submit_fired`]) and the budget latch's flatten ([`Self::latch_mount`]).
    ///
    /// NOT for an undeclared-symbol refusal id (`deny_undeclared_symbol`): nothing was submitted, so there is no order
    /// to own across a restart. The record is one channel send.
    ///
    /// The same ONE record also says WHAT the order was, so a restart can put it back under its
    /// id: `owned` is the id the strategy holds for it and the label it placed it with (decision 0313; only
    /// [`Self::drain_broker`]'s placing verbs, one per leg of a list, and a fire of an arm one of them made know
    /// them, and they know them BEFORE this call, which is why they are a parameter and not a second record), and
    /// the venue, symbol and account are read
    /// off the order the engine just registered ([`Self::minted_facts`]). Pass `None` for an order no placing verb
    /// made (an inherent verb's). The order is FILED under its id here, at its mint ([`Self::own_order`]).
    ///
    /// `order` is the number its lowering gave it (`number_lowered`: every order a lowering sends is numbered, its key
    /// filed beside its facts), so nothing is asked by name: the record's text is rendered from it, once, for the file.
    ///
    /// How often: once per order a mount's strategy minted (order cadence), in a backtest and live.
    pub(crate) fn own_order_client_id(
        &mut self,
        order: OrderCoreId,
        mount_index: usize,
        owned: Option<(vike_model::OrderStrategyId, &str)>,
    ) {
        if self.rare & RARE_ORDER_OWNERS != 0 {
            self.record_own(order, mount_index, owned);
        }
        self.own_order(order, mount_index, owned.map(|(id, _)| id));
    }

    /// File the order numbered `order` as mount `mount_index`'s, and under `id` in the mount's id index when a placing
    /// verb minted one (the rebalance it is a child of, [`CoreCold::placing_rebalance`], after it):
    /// [`Self::own_order_client_id`]'s last step, and the whole of it for an order a submit returned by number only,
    /// `CoreHot::submit_by_number`, which is asked only where no ownership line is written. An order the id named
    /// before (a replaced order, which ended or is ending) is no longer named by it.
    ///
    /// How often: as [`Self::own_order_client_id`], and once per order a submit returned by number only.
    pub(crate) fn own_order(
        &mut self,
        order: OrderCoreId,
        mount_index: usize,
        id: Option<vike_model::OrderStrategyId>,
    ) {
        // the mount and the id written in one find of its facts (`CoreOrders::own_and_file`)
        if let Some(old) = self.hot.orders.own_and_file(order, mount_index, id) {
            self.release_order(old);
        }
        // one test of the word while no rebalance places
        if self.rare & RARE_PLACING_REBALANCE != 0 {
            self.file_placing_rebalance(order, id.is_some());
        }
    }
}
