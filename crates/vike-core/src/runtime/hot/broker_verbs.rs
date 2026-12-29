//! HOT: the verbs' backtest half: the sizing verbs, a declared mount's `bars` read (`declared_bars`) and the
//! `OrderBroker` impl WHOLE (one trait impl is one block, so its rare methods sit here too). The live-only inherent
//! verbs of [`LiveBrokerState`] are `crates/vike-core/src/runtime/cold/broker_verbs.rs`; the role's root page is
//! `crates/vike-core/src/runtime/broker/mod.rs`.
//!
//! The VERBS a strategy sends through its [`LiveBroker`]: the sizing ones (`order_target` and its value, percent
//! and holdings twins), the inherent ones of [`LiveBrokerState`] (the live-only order kinds, brackets, lists and
//! combos) and the `OrderBroker` impl, its reads included. Every verb BUFFERS, through the one door
//! ([`LiveBrokerState::buffer`], which marks the broker as holding something: a buffer has no other write; a verb
//! that buffers anything past a submission, a modify, a cancel, a bracket, a list, a combo, an arm or a mass cancel,
//! through its other leaf, [`LiveBrokerState::buffer_past_submissions`], which also tells the drain's fast path so);
//! the drain acts on them (`strategy_drive/broker_drain.rs`). A market order or a limit at a finite price, `Gtc`, with
//! no term is buffered PLAIN (`BufferedSubmit::plain`: `place`, `order_target` and its twins, `set_holdings`).

use crate::runtime::broker::Lent;
use crate::runtime::broker::slot::{StepLane, StepReads};
use vike_model::SymbolId;

use super::*;

impl LiveBroker<'_> {
    /// [`OrderBroker::bars`] of a read other than a plain mount's own symbol: a declared leg's series by its key, the
    /// mount's history on a mount with no table, an empty slice for a symbol it does not trade. Out of line, as
    /// [`LiveBrokerState::leg_status`] is, so the own symbol's read (a single-symbol mount asks it every bar) saves no
    /// register: inlined, this walk's loop made every `bars` call save two more (F0 2026-12-14, callgrind: +4 instr
    /// a call, +0.4 a step on the core rows).
    ///
    /// How often: once per `bars` read naming a symbol other than a plain mount's own (a declared mount's legs), in a
    /// backtest and live.
    #[inline(never)]
    fn declared_bars(&self, symbol: SymbolId) -> &[Bar] {
        let Some(symbol) = self.read_key(symbol) else { return &[] };
        if self.bar_views.is_empty() {
            return self.history().as_slice();
        }
        match self.bar_views.iter().find(|(s, _)| *s == symbol) {
            Some((_, series)) => series.as_slice(),
            None => &[],
        }
    }

    /// Rebalance to an absolute SIGNED position size: submit the market delta when
    /// `|target - position| > 1e-12`, else no-op.
    ///
    /// How often: once per call a strategy makes, and per value-, percent- or holdings-sized verb that reaches it
    /// (every bar of a strategy that sizes so), in a backtest and live.
    pub fn order_target(&mut self, target_size: f64) {
        let delta = target_size - self.position_now().0;
        if delta.abs() > 1e-12 {
            self.buffer().submissions.push(BufferedSubmit {
                symbol: None,
                side: if delta > 0.0 { 1 } else { -1 },
                qty: delta.abs(),
                order_type: vike_model::OrderType::Market,
                price: None,
                trigger: None,
                reduce_only: false,
                time_in_force: vike_model::TimeInForce::Gtc,
                // a market order, `Gtc`, no term: plain as `OrderBroker::place`'s is (`BufferedSubmit::plain`)
                plain: true,
                ..Default::default()
            });
        }
    }

    /// Rebalance to a target VALUE. `value` is in the ACCOUNT's money,
    /// the money [`OrderBroker::equity`] reports (a coin ledger's equity too is its coin valued in that money,
    /// decision 0258), and the size is `value` over what one unit is worth there
    /// (`vike_model::ContractValue::units_worth`): a linear contract's `price · per_unit`, an inverse
    /// one's face (1,000 on Deribit's `BTC-PERPETUAL` is 1,000 contracts at any price), each times
    /// decision 0183's [`LiveBrokerState::quote_rate`]. No-op without a usable price or without the rate.
    ///
    /// How often: once per call a strategy makes (every bar of a strategy that sizes by value), in a backtest and live.
    pub fn order_target_value(&mut self, value: f64) {
        let price = self.price_now();
        if price <= 0.0 {
            return;
        }
        let units = self.value_now().units_worth(value, price, self.quote_rate_now());
        if let Some(units) = LiveBrokerState::said(units, "order_target_value") {
            self.order_target(units);
        }
    }

    /// Rebalance to a fraction of current equity: the value `pct · equity` sized as
    /// [`Self::order_target_value`] sizes it.
    ///
    /// How often: once per call a strategy makes (every bar of a strategy that sizes by percent), in a backtest and
    /// live.
    pub fn order_target_percent(&mut self, pct: f64) {
        let price = self.price_now();
        if price <= 0.0 {
            return;
        }
        let units =
            self.value_now().units_worth(pct * self.equity_now(), price, self.quote_rate_now());
        if let Some(units) = LiveBrokerState::said(units, "order_target_percent") {
            self.order_target(units);
        }
    }

    /// LEAN `SetHoldings` twin — the margin-aware upgrade over [`Self::order_target_percent`]:
    /// sizes with the `amount_to_order` walk so the position lands AT or UNDER the
    /// target on the lot grid, making repeated `set_holdings(x)` a no-op once filled (the
    /// LEAN idempotence law). Without a configured lot grid it falls back to the
    /// `order_target_percent` path. The walk's unit is one unit's worth by the same law
    /// (`vike_model::ContractValue::unit_value`).
    ///
    /// How often: once per call a strategy makes (every bar of a strategy that sizes so), in a backtest and live.
    pub fn set_holdings(&mut self, pct: f64) {
        let price = self.price_now();
        if price <= 0.0 {
            return;
        }
        let lot_size = self.limits_now()[0];
        if lot_size > 0.0 {
            let unit = self.value_now().unit_value(price, self.quote_rate_now());
            let Some(unit) = LiveBrokerState::said(unit, "set_holdings") else { return };
            let target_notional = pct * self.equity_now();
            let delta = amount_to_order(self.position_now().0, target_notional, unit, lot_size);
            if delta.abs() > 1e-12 {
                self.buffer().submissions.push(BufferedSubmit {
                    symbol: None,
                    side: if delta > 0.0 { 1 } else { -1 },
                    qty: delta.abs(),
                    order_type: vike_model::OrderType::Market,
                    price: None,
                    trigger: None,
                    reduce_only: false,
                    time_in_force: vike_model::TimeInForce::Gtc,
                    // plain, as `order_target`'s
                    plain: true,
                    ..Default::default()
                });
            }
        } else {
            self.order_target_percent(pct);
        }
    }
}

/// The live ORDER seam (`vike_model::OrderBroker`, decision 0269): every verb BUFFERS into the drain
/// queues its inherent twins fill. **Every placing verb mints the mount's next id at the call and returns it**
/// (decision 0313; [`LiveBrokerState::ids`], the mount's counter the core lends the hook), a refused order's
/// included: a place is a submission in the ORDER lane carrying its id and its label, `Gtc`, so it meets the drain's
/// order-terms and lifetime rules and the venue's capability row as the inherent twin of its kind does (a stop in
/// the order lane, as [`LiveBrokerState::submit_stop_reduce`]'s, never the core's own conditional book; a pegged
/// order or an iceberg the core emulates where its venue holds neither, decision 0275), and the drain files the order
/// client id it mints under the id; a group is [`LiveBrokerState::submit_group`]'s with each leg's id, minted in leg
/// order; modify and cancel buffer the id they name, resolved by the mount's index of its ids at the drain. The label
/// is words for people: the drain carries it to the ownership line and compares it nowhere. A paper engine is this
/// path too.
///
/// The symbol a verb names (by its id, decision 0318) rides the submission as the core's KEY, the universe's handle for
/// it (`LiveBrokerState::key_of`: [`SymbolId::OWN`] is `None`), so the drain's one rule resolves it by handle,
/// comparing no text (`resolve_intent_key`: a mount that declared no
/// symbols trades its own and REFUSES an order naming another; a declared one the named symbol, `None` its
/// own, refusing one it did not declare). An id names one order of the MOUNT whatever its symbol, so a
/// modify or a cancel names no symbol. An order list carries the symbol
/// `place_group` names and the drain resolves it the same way (decision 0277's
/// item 6 left it on the dispatching series). A read finds its rows by the name its id stands for
/// (`LiveBrokerState::read_key`); an id past the universe reads as a symbol not traded.
///
/// ⚠ The READS do not ignore the `symbol` argument either:
///
/// - `position`/`price` answer per symbol out of the tables `CoreThread::declared_views` builds
///   (again empty, hence scalar, for an undeclared mount) — on EVERY strategy-hook lane, not just
///   the bar/tick/reference-quote ones, and resolved against the leg's OWN venue's engine.
/// - `bars` answers per symbol too, out of [`LiveBrokerState::bar_views`], off that same pass and that
///   same per-leg venue rule.
/// - a symbol a DECLARED mount does not carry gets the EMPTY answer — `0.0` / `0.0` / `&[]` — and
///   never the dispatching series' numbers. See [`LiveBrokerState::carries`] for the partition and the
///   header of `OrderBroker::position` below for why empty is the right shape.
impl OrderBroker for LiveBroker<'_> {
    /// Every kind, labelled or not (decision 0313: the label decides nothing): its kind, its limit (`price`), its
    /// trigger (a trailing kind's activation) and its trail, the row the inherent verbs of its kind buffer, field for
    /// field; the two working kinds carry their peg or their visible size, native where the venue holds them and
    /// emulated by the core elsewhere (decision 0275).
    ///
    /// How often: once per order a strategy places (every order of a usual run), in a backtest and live.
    fn place(
        &mut self,
        symbol: SymbolId,
        label: &str,
        side: i32,
        qty: f64,
        order: vike_model::OrderPlacement,
        reduce_only: bool,
    ) -> vike_model::OrderStrategyId {
        use vike_model::OrderPlacement;
        let id = self.state.ids.mint();
        // no term rule of the drain can refuse a market or a limit at a finite price (`BufferedSubmit::plain`)
        let plain = match order {
            OrderPlacement::Market => true,
            OrderPlacement::Limit { price } => price.is_finite(),
            _ => false,
        };
        let (order_type, price, trigger, trail) = order.request_terms();
        // a trail, a working kind's peg or visible size: the only terms a place carries beyond its kind's
        let terms = match order {
            OrderPlacement::Pegged { peg } => {
                Some(BufferedSubmitTerms { peg: Some(peg), ..Default::default() })
            }
            OrderPlacement::Iceberg { display, .. } => {
                Some(BufferedSubmitTerms { display_quantity: Some(display), ..Default::default() })
            }
            _ if trail.is_some() => Some(BufferedSubmitTerms { trail, ..Default::default() }),
            _ => None,
        };
        let symbol = self.key_of(symbol);
        self.buffer().submissions.push(BufferedSubmit {
            symbol,
            side,
            qty,
            order_type,
            price,
            trigger,
            reduce_only,
            id: Some(id),
            // an unlabelled order (most) copies no text: the empty label is a constant
            label: if label.is_empty() {
                compact_str::CompactString::default()
            } else {
                compact_str::CompactString::new(label)
            },
            terms: terms.map(Box::new),
            plain,
            ..Default::default()
        });
        id
    }

    /// The live meaning ([`OrderBroker::place`] with `reduce_only`); a broker whose book asked for the in-bar facts
    /// (`LiveBrokerState::in_bar_facts`) also notes the exit the leg is one of, its first leg (`joins`, else the leg
    /// itself), which the drain tells that book before the leg's submit.
    ///
    /// How often: once per exit leg a strategy places, in a backtest and live.
    fn place_exit_leg(
        &mut self,
        symbol: SymbolId,
        joins: Option<vike_model::OrderStrategyId>,
        label: &str,
        side: i32,
        qty: f64,
        order: vike_model::OrderPlacement,
    ) -> vike_model::OrderStrategyId {
        let id = OrderBroker::place(self, symbol, label, side, qty, order, true);
        if self.state.in_bar_facts {
            self.state.note_exit_leg(joins.unwrap_or(id));
        }
        id
    }

    /// The history core's configured answer (`CoreConfig::rests_reduce_only_while_flat`, which a live core refuses):
    /// `false` on every live broker, the trait's own.
    ///
    /// How often: once per exit a tactics strategy issues with its entry (`vike_tactics`' OTO question), in a backtest
    /// and live.
    fn rests_reduce_only_while_flat(&self) -> bool {
        self.state.rests_reduce_only_while_flat
    }

    /// One id per leg, minted in leg order, none for an empty group.
    ///
    /// How often: once per order list a strategy places; never on a usual run.
    fn place_group(
        &mut self,
        symbol: SymbolId,
        legs: Vec<(String, vike_model::OrderListLeg)>,
    ) -> Vec<vike_model::OrderStrategyId> {
        let ids: Vec<vike_model::OrderStrategyId> =
            legs.iter().map(|_| self.state.ids.mint()).collect();
        let (labels, legs) = legs.into_iter().unzip();
        let symbol = self.key_of(symbol);
        self.buffer_past_submissions().order_lists.push(BufferedOrderList {
            legs: Ok(legs),
            ids: ids.clone(),
            labels,
            symbol,
        });
        ids
    }

    /// Resolved at drain time by the mount's index of its ids: an id naming no working order (never placed, refused,
    /// ended) is heard `ModifyDenied` (`RefusalOrderDenial::NoSuchOrder`), one of a rebalance's `ModifyDenied`
    /// (`RefusalOrderDenial::RebalanceChild`); else gated by `Engine::modify_order`. A `new_trigger` also
    /// moves a trigger order's TRIGGER (`OrderIntent::Modify::new_trigger_price`; where each price
    /// lands is `vike_model::modified_prices`): a held order is edited in place; a resting stop takes
    /// it natively, a stop-limit's or a take-profit's trigger moves by cancel-then-new where its venue
    /// modifies that way and is refused in words elsewhere (`OrderModifyRejected`, the order keeps its
    /// terms).
    ///
    /// How often: once per modify a strategy sends; never on a usual run.
    fn modify(
        &mut self,
        order: vike_model::OrderStrategyId,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger: Option<f64>,
    ) {
        self.buffer_past_submissions().modifications.push(BufferedModify {
            order,
            new_qty,
            new_price,
            new_trigger_price: new_trigger,
        });
    }

    /// Resolved at drain time by the mount's index of its ids: a no-op for an id naming no working order; a
    /// rebalance's id, or one of its children's, ends the rebalance.
    ///
    /// How often: once per cancel a strategy sends; never on a usual run.
    fn cancel(&mut self, order: vike_model::OrderStrategyId) {
        self.buffer_past_submissions().cancels.push(order);
    }

    /// Buffered in the order lane like any submission, so it keeps its place among them, under the id it mints; the
    /// drain denies it with the strategy's `error`, written here once, into the boxed terms it waits in, and read
    /// there (`BufferedSubmitTerms::refused`, `deny_legs_as_parts`).
    ///
    /// How often: once per order a strategy denies itself; never on a usual run.
    fn deny(
        &mut self,
        symbol: SymbolId,
        label: &str,
        qty: f64,
        error: vike_errors::ErrorCode,
    ) -> vike_model::OrderStrategyId {
        let id = self.state.ids.mint();
        let symbol = self.key_of(symbol);
        self.buffer().submissions.push(BufferedSubmit {
            symbol,
            qty,
            id: Some(id),
            label: compact_str::CompactString::new(label),
            terms: Some({
                // the box first, then the refusal straight into it: no terms are built beside it and copied over
                let mut terms = Box::<BufferedSubmitTerms>::default();
                terms.refused = Some(error);
                terms
            }),
            ..Default::default()
        });
        id
    }

    /// Worked by the core with the one law the simulator works it with (`vike_execution::rebalance`'s `RebalanceLaw`,
    /// `crates/vike-core/src/runtime/cold/rebalance.rs`). Buffered in the order lane ([`BufferedSubmit::rebalance`]), so the
    /// drain judges it as any verb the strategy sent; `OrderBrokerSimulator`'s `rebalance` is the backtest twin. The
    /// mount's next id is stamped on the request (`RebalanceRequest::id`) and answered: its own events are heard
    /// under it. Each leg is the universe's handle for its id, the symbol its name always made (an id past the
    /// universe its words, which the law refuses as undeclared).
    ///
    /// How often: once per rebalance a strategy asks; never on a usual run.
    fn rebalance(
        &mut self,
        label: &str,
        legs: &[(SymbolId, f64)],
        options: vike_model::RebalanceOptions,
    ) -> vike_model::OrderStrategyId {
        let id = self.state.ids.mint();
        let legs = legs
            .iter()
            .map(|&(symbol, weight)| vike_model::RebalanceLeg { leg: self.leg_key(symbol), weight })
            .collect();
        let request =
            vike_model::RebalanceRequest { label: label.to_string(), id: Some(id), legs, options };
        self.buffer().submissions.push(BufferedSubmit {
            id: Some(id),
            rebalance: Some(Box::new(request)),
            ..Default::default()
        });
        id
    }

    /// Buffered beside the orders and journaled by the drain, never sent (see [`LiveBrokerState::forecasts`]).
    /// Journaled under the universe's name for its id: the own id's the mount's own, whichever series dispatched
    /// (`None` with no universe, a spare's: the drain's series). An id past the universe is refused
    /// (`LiveBrokerState::refuse_forecast`).
    ///
    /// How often: once per forecast a strategy publishes; never on a usual run.
    fn publish_forecast(&mut self, symbol: SymbolId, forecast: vike_model::Forecast) {
        let name = match self.universe_names().get(symbol.index()) {
            Some(name) => Some(name.clone()),
            None if symbol == SymbolId::OWN => None,
            None => return self.refuse_forecast(symbol),
        };
        self.buffer().forecasts.push((name, forecast));
    }

    /// With [`OrderBroker::position`]'s partition: the dispatching series' average (any symbol on a mount
    /// that declared none), `0.0` flat or for a symbol a declared mount does not carry, and NaN for a
    /// declared symbol with a row in the table (the mount's own, [`SymbolId::OWN`], included), whose average the
    /// core does not carry to a dispatch; the fill lane's own symbol answers the fill's average.
    ///
    /// How often: once per average price read a strategy asks, in a backtest and live.
    fn average_price(&self, symbol: SymbolId) -> f64 {
        if !self.own_plain(symbol) {
            let Some(symbol) = self.read_key(symbol) else { return 0.0 };
            match self.declared_position(symbol) {
                Some(_) => return f64::NAN,
                None if !self.carries(symbol) => return 0.0,
                None => {}
            }
        }
        let (position, average) = self.position_now();
        if position != 0.0 { average } else { 0.0 }
    }
    /// ## What an UNCARRIED symbol answers, and why it is `0.0` rather than the mount's number
    ///
    /// A mount that DECLARED its instruments has said which book it trades. A symbol outside that
    /// set is one this broker cannot address: `resolve_intent_key` REFUSES an order for it (a
    /// `Denied` lifecycle event plus an operator ring line), no fill can ever carry it, and no
    /// engine row is read for it. `0.0` is therefore the literal truth about THIS MOUNT — it holds
    /// none of that instrument, and by construction never can.
    ///
    /// The rejected alternatives, in order of how tempting they are:
    ///
    /// - **the dispatching series' position**: a number about a DIFFERENT instrument, indistinguishable
    ///   from a real one. This is the whole defect — the file `strategies/pairs/pairs_zscore.rs`'s
    ///   `PairsZScore` closing leg A with leg B's signed size is what it costs.
    /// - **`0.0` unconditionally**, i.e. for a single-symbol mount too: that breaks every strategy
    ///   running today, which passes the mount's own symbol (or [`SymbolId::OWN`]) to mean "mine" and
    ///   would start reading flat. Hence [`LiveBrokerState::carries`]' empty-table arm.
    /// - **panic, as `OrderBrokerSimulator::index` does** on an unknown symbol: a backtest may die naming the
    ///   symbol — nothing is at risk but the run. The live core thread folds venue events for every
    ///   mount on the process; killing it because one strategy asked a question flattens nothing,
    ///   cancels nothing, and strands real resting orders at the venue.
    ///
    /// The parity that matters is preserved, and it is not "the same number": NEITHER engine answers
    /// about a different instrument. `crates/vike-simulator/tests/parity/multi_symbol_read_parity.rs` is the
    /// gate for the carried half, where the two engines genuinely must agree.
    ///
    /// How often: once per position read a strategy asks (every bar of a usual run), in a backtest and live.
    fn position(&self, symbol: SymbolId) -> f64 {
        // F0 2026-12-12 moved this read a step with its codegen unit's neighbours
        if self.own_plain(symbol) {
            return self.position_now().0;
        }
        let Some(symbol) = self.read_key(symbol) else { return 0.0 };
        match self.declared_position(symbol) {
            Some(pos) => pos,
            None if self.carries(symbol) => self.position_now().0,
            None => 0.0,
        }
    }

    /// Per symbol, with [`OrderBroker::position`]'s partition — plus one RESIDUAL, stated rather than
    /// glossed: a declared leg the price resolver could not answer for (no mark, no quote, no trade,
    /// no bar — `CoreThread::push_view` writes no price row for it) still falls through to the
    /// scalar, i.e. to the DISPATCHING series' price. It is carried, so `carries` says nothing about
    /// it; the tables cannot tell that case apart from the fill lane's dispatching symbol, whose
    /// scalar IS its own price. Closing it means teaching `LiveBroker` which symbol dispatched, a
    /// second field on a struct built per market message — a separate change with its own latency
    /// argument. The uncarried case is unaffected: it never reaches the scalar at all.
    ///
    /// How often: once per price read a strategy asks (most strategies, every bar), in a backtest and live.
    fn price(&self, symbol: SymbolId) -> f64 {
        if self.own_plain(symbol) {
            return self.price_now();
        }
        let Some(symbol) = self.read_key(symbol) else { return 0.0 };
        match self.declared_price(symbol) {
            Some(px) => px,
            None if self.carries(symbol) => self.price_now(),
            None => 0.0,
        }
    }

    /// How often: once per equity read a strategy asks, in a backtest and live.
    fn equity(&self) -> f64 {
        self.equity_now()
    }

    /// Closed bars of `symbol` — the per-symbol table [`LiveBrokerState::bar_views`], falling back to the
    /// DISPATCHING series only where that is the contract rather than an accident.
    ///
    /// For a single-symbol mount the table is empty and the dispatching series answers, byte-identically.
    /// A mount that DECLARED a second leg is not a single-symbol broker: answering `bars(leg_b)` during a
    /// leg-A bar with leg A's history would have a strategy computing a spread from it read one leg
    /// twice — silently, and only when live, since `OrderBrokerSimulator::bars` indexes by symbol.
    ///
    /// A DECLARED mount asked about a symbol it does not carry gets an EMPTY slice: the only shape a
    /// `&[Bar]` return can express for "I have no history of that", and the one a strategy already
    /// handles (`bars(x).last()` is `None`, every indicator warmup gate is unmet). It cannot be
    /// mistaken for another instrument's history. See
    /// [`OrderBroker::position`] for the full argument over the alternatives.
    ///
    /// ⚠ COST, since this struct is built once per SUBSCRIBED MOUNT per market message on
    /// `CoreThread::drive_strategy_tick` — the fold the `p99 < 10µs` gate protects: a single-symbol
    /// mount pays one `Vec::new()` and one more drop, no allocation and no engine read, because
    /// `CoreThread::declared_views` early-returns `Default` for it. Only a declared-multi mount
    /// materializes rows, and `crates/vike-core/tests/runtime_latency.rs`'s `mounted-multi` variant
    /// is the lane that measures them.
    ///
    /// How often: once per history read a strategy asks (most strategies, every bar), in a backtest and live.
    fn bars(&self, symbol: SymbolId) -> &[Bar] {
        if self.own_plain(symbol) {
            return self.history().as_slice();
        }
        self.declared_bars(symbol)
    }

    /// How often: once per index read a strategy asks, in a backtest and live.
    fn index(&self) -> usize {
        self.index
    }

    /// The hook's time, except on a BAR STEP (`StepReads::lane`): there the bar's CLOSE (the slot's
    /// `LiveBrokerState::bar_ms` after the state's `now`, the open), where the step decides, by the one law the
    /// simulator's bar step reads too (`vike_marketdata::interval::bar_close`); its drain runs at the core's clock,
    /// which is that close (`CoreThread::drain_step_buffered`'s doc), so its orders are born, judged and lowered
    /// there. A tick step lends
    /// the same kept broker and reads the tick's time.
    ///
    /// How often: once per clock read a strategy asks, in a backtest and live.
    fn now(&self) -> i64 {
        match self.step {
            Lent::Step(StepReads {
                lane:
                    StepLane::Bar
                    | StepLane::BarAsked(_)
                    | StepLane::DeclaredBar(..)
                    | StepLane::BarWarm(_),
                ..
            }) => vike_marketdata::interval::bar_close(self.now, self.bar_ms),
            _ => self.now,
        }
    }

    /// The mount's OWN stream label (decision 0140). Answered for [`SymbolId::OWN`] and, on a single-symbol mount
    /// (the empty `bar_views` table, where [`OrderBroker::bars`] already licenses ignoring the name), for
    /// any symbol; on a multi-symbol mount for its own symbol's name too. A declared LEG reads its
    /// own stream's label from [`LiveBrokerState::leg_values`]; a symbol the mount did not declare, `None`.
    ///
    /// How often: once per delay label a strategy reads, in a backtest and live.
    fn data_delay(&self, symbol: SymbolId) -> Option<vike_model::StreamDelay> {
        if symbol == SymbolId::OWN {
            return self.data_delay;
        }
        self.leg_delay(symbol)
    }

    /// `None`: the MOUNT-WIDE status (`MountTradingStatus::mount`), what every order of the mount is judged against.
    /// A symbol: the status of the route its orders go to (decision 0305), as [`Self::data_delay`] answers: the
    /// mount's own for its own symbol (and any symbol on an undeclared mount), a declared LEG's own; an id past the
    /// universe is answered with the own route's, whose drain refuses its orders anyway.
    ///
    /// How often: once per trading status a strategy reads, in a backtest and live.
    fn trading_status(&self, symbol: Option<SymbolId>) -> vike_model::TradingStatus {
        *match symbol {
            None => &self.trading_status.mount,
            Some(symbol) if symbol == SymbolId::OWN => &self.trading_status.own,
            Some(symbol) => self.leg_status(symbol),
        }
    }

    /// The mount's own cap, a cold fact of the slot judged as the drain judges it
    /// (`vike_risk::mount_leverage_cap`), and the leverage its account's engine margins at: its margin
    /// on a bar step read off the step's engine now (`StepReads`), on every other lane as the lane wrote it
    /// ([`LiveBrokerState::set_leverage_inputs`]). Worked out here, at the ask, so no hook pays for it. Read only:
    /// nothing a strategy sends moves either.
    ///
    /// How often: once per leverage ceiling a strategy reads, in a backtest and live.
    fn leverage_ceiling(&self) -> vike_model::LeverageCeiling {
        let margin = match self.step() {
            Some(step) => step.limits.initial_margin_requirement,
            None => self.state.initial_margin_requirement,
        };
        vike_model::LeverageCeiling {
            mount: vike_risk::mount_leverage_cap(self.state.max_leverage),
            account: vike_model::LeverageCeiling::margined_at(margin),
        }
    }

    /// The bars of the input declared at place `input` that had CLOSED by this dispatch's decision (decision 0271),
    /// oldest first, from the mount's view: the backtest's as-of rule (`OrderBroker::input` is the last of them). Empty
    /// before its first bar closes, for a place past the inputs declared, and on a mount that reads no input. The view
    /// holds what the mount read at its start (the tradehub reads as deep as a backtest: a longer input's whole stored
    /// history, any other its last `INPUT_HISTORY_BARS`) and every bar since. `input_whole` keeps the trait's default
    /// `None`: a live mount serves no whole series.
    ///
    /// How often: once per input read a strategy asks, in a backtest and live.
    fn input_bars(&self, input: vike_model::InputId) -> &[Bar] {
        self.inputs.as_ref().map_or(&[], |inputs| inputs.closed_bars(input))
    }

    /// The rows of the perp-metrics input declared at place `input` seen by this dispatch's decision (`ts <= at`,
    /// decision 0328), oldest first, from the mount's view: what the mount read at its start (the series' stored
    /// history) and every row its host's timer re-read since. Empty before its first row, for a place past the inputs
    /// declared or naming a bar input, and on a mount that reads no input.
    ///
    /// How often: once per perp-metrics input read a strategy asks, in a backtest and live.
    fn perp_metrics(&self, input: vike_model::InputId) -> &[vike_marketdata::PerpMetric] {
        self.inputs.as_ref().map_or(&[], |inputs| inputs.perp_metrics(input))
    }

    /// The rows of `symbol`'s own perp seen by this dispatch's decision (`ts <= at`), when the strategy declared the
    /// short form `perp_metrics`: the mount's own symbol's at its id, each declared leg's at its own, each opened at
    /// mount and filed under the id once (`crate::runtime::inputs`' "Perp metrics"). Empty otherwise.
    ///
    /// How often: once per perp-metrics read of a symbol a strategy asks, in a backtest and live.
    fn perp_metrics_of(&self, symbol: SymbolId) -> &[vike_marketdata::PerpMetric] {
        self.inputs.as_ref().map_or(&[], |inputs| inputs.perp_metrics_of(symbol))
    }

    /// The mount's closed trades, booked by the simulator's ledger from every fill delivered to it, a fill's
    /// rows before the strategy hears it (`crates/vike-core/src/runtime/mount/closed_trades.rs`'s module doc): ALWAYS
    /// `Some`, an empty slice before the first close. Rows from before a restart are not in it.
    ///
    /// How often: once per closed-trade read a strategy asks, in a backtest and live.
    fn closed_trades(&self) -> Option<&[vike_model::TradeClosedRow]> {
        Some(self.closed_trades.as_deref().map_or(&[], |ledger| ledger.rows()))
    }

    /// The gate's grid for the mount's OWN symbol, answered as [`Self::data_delay`] is; a declared
    /// LEG's from [`LiveBrokerState::leg_values`] (the row its engine's gate rounds the leg's orders on,
    /// `vike_model::RiskLimits::grid_for`); `None` when the gate holds no grid at all, or none of its
    /// own for the leg, and for a symbol the mount did not declare.
    ///
    /// How often: once per grid read a strategy asks (every order of a strategy that rounds), in a backtest and live.
    fn instrument_grid(&self, symbol: SymbolId) -> Option<vike_model::Grid> {
        if symbol != SymbolId::OWN {
            let symbol = self.read_key(symbol)?;
            if !self.names_own(symbol) {
                let legs = self.leg_values.as_deref()?;
                return legs.iter().find(|(s, ..)| *s == symbol).and_then(|(_, _, grid, _)| *grid);
            }
        }
        let nz = vike_model::nz_step;
        let [lot_size, tick_size, min_qty, min_notional] = self.limits_now();
        let grid = vike_model::Grid {
            tick_size: nz(tick_size),
            lot_size: nz(lot_size),
            min_notional: nz(min_notional),
            min_qty: nz(min_qty),
        };
        [grid.tick_size, grid.lot_size, grid.min_notional, grid.min_qty]
            .iter()
            .any(Option::is_some)
            .then_some(grid)
    }

    /// The mounted symbol's value in the ACCOUNT's currency on a single-symbol mount
    /// ([`Self::value_in_account_now`]; the empty `bar_views` table, as [`Self::data_delay`] answers); on a declared
    /// mount every symbol, [`SymbolId::OWN`] the mount's own, reads [`LiveBrokerState::leg_values`] (the mount's own
    /// row first). Either way the value the symbol's account books it by, a symbol quoted in another currency at its
    /// rate (decision 0183), so a strategy's PnL fold and the ledger cannot disagree and a size worked out from the
    /// account's money buys that money. A symbol the mount did not declare is `None`.
    ///
    /// How often: once per contract value read a strategy asks, in a backtest and live.
    fn contract_value(&self, symbol: SymbolId) -> Option<vike_model::ContractValue> {
        if self.own_plain(symbol) {
            return Some(self.value_in_account_now());
        }
        let symbol = self.read_key(symbol)?;
        if self.bar_views.is_empty() {
            return Some(self.value_in_account_now());
        }
        self.leg_values.as_deref()?.iter().find(|(s, ..)| *s == symbol).map(|(_, v, ..)| *v)
    }

    /// The mount's universe (`LiveBrokerState::universe`): its own symbol, then its declared legs.
    ///
    /// How often: once per universe read a strategy asks (at its start, mostly).
    fn symbols(&self) -> vike_model::SymbolIds {
        vike_model::SymbolIds::new(self.universe_names().len())
    }

    /// The trading day `symbol`'s market keeps (decision 0329), typed once when the mount's universe was built
    /// (`MountUniverse::market_days`, off `CoreConfig::series_calendar`); the UTC day for an id past the universe and on
    /// a core with no series calendar.
    ///
    /// How often: once per market day a strategy asks (at its start, mostly).
    fn market_day(&self, symbol: SymbolId) -> vike_model::MarketDayKind {
        let days = self.universe.as_deref().map_or(&[][..], |u| u.market_days.as_slice());
        days.get(symbol.index()).copied().unwrap_or_default()
    }

    /// The universe's name of `id` (its own symbol, a declared leg's `SYMBOL@venue/LABEL`), `""` past it.
    ///
    /// How often: once per symbol name a strategy asks (at its start, mostly).
    fn symbol_name(&self, id: SymbolId) -> &str {
        self.universe_names().get(id.index()).map_or("", String::as_str)
    }

    /// The trait's door over [`Self::symbols`]; a name the mount does not trade gets its own id outside the universe
    /// from the slot's table, said at `warn!` at its first ask (`LiveBrokerState::outside_id`).
    ///
    /// How often: once per name a strategy asks the door for (at its start, mostly).
    fn symbol(&self, name: &str) -> Option<vike_model::SymbolId> {
        if name.is_empty() {
            return Some(vike_model::SymbolId::OWN);
        }
        match self.universe_names().iter().position(|s| s == name) {
            Some(at) => Some(vike_model::SymbolId::from_index(at)),
            None => self.outside_id(name),
        }
    }

    /// A row's handle matched against the universe's handles (`LiveBrokerState::universe`), no text read.
    ///
    /// How often: once per row a controller strategy keys by its universe (`vike_strategy`'s controller), in a backtest
    /// and live.
    fn symbol_id(&self, symbol: vike_marketdata::Symbol) -> Option<vike_model::SymbolId> {
        let keys = self.universe.as_deref().map_or(&[][..], |u| &u.keys);
        keys.iter().position(|k| *k == symbol).map(vike_model::SymbolId::from_index)
    }
}
