//! The venue-event fold: the engine's `EventHandler::on_event` and its lifecycle helpers.

use vike_model::FiniteNumbers;
use vike_model::events::{Event, FillEvent, OrderLiquidated, PositionLiquidated, PositionSide};

use crate::bus::{EventBusFold, EventBusOutbox, EventHandler};
use vike_model::OrderStatus;
use vike_model::orders::client_id::OrderIdKey;

use super::{AppliedFill, AppliedFx, Engine, ExecutionClient, OrderEventOut, UnansweredCommand};

mod book;
mod fill_drop;

/// The most fills one engine parks as unproven ([`Engine::take_unproven_fills`]) between two takes of
/// the core; past it the oldest goes (the core takes them at every reconcile pass and stuck-order sweep).
const MAX_UNPROVEN_FILLS: usize = 64;

vike_errors::error_enum! {
    /// Why [`Engine::fill_drop_reason`] says the fold would drop a fill: one variant per guard of
    /// the `Fill` arm of [`EventHandler::on_event`], in the order the fold meets them. A catalog value, so the
    /// reason travels typed (a refused reconcile confirm nests it, `vike_core::NoteCoreReconWhy::FillWouldDrop`);
    /// each template is the reason in an operator's words.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum FillDrop with ids FillDropId {
        /// Neither the engine's mounted symbol nor an admitted one, and no order of its registry names it.
        UntradedSymbol => "execution.fill_drop.untraded_symbol":
            "it is not a symbol this account's engine trades (neither its mounted symbol nor an admitted one)",
        /// A fill with no order client id on a spot pair (a `Cash` symbol): a trade placed by hand in the venue's
        /// app, the user's and not the strategy's (the spot rule).
        HandTrade => "execution.fill_drop.hand_trade":
            "it names no order of ours on a spot pair: a trade placed by hand in the venue's app is the user's, not \
             the strategy's",
        /// An inverse engine with no contract row for the symbol: folding it as linear books PnL wrong by the price.
        UnknownContractKind => "execution.fill_drop.unknown_contract_kind":
            "this inverse engine does not know the symbol's contract kind, and folding it as linear would book its \
             PnL wrong by the price",
        /// A ledger holding foreign-quoted symbols, and this one's quote currency is not known to it.
        UnknownQuoteCurrency => "execution.fill_drop.unknown_quote_currency":
            "this engine holds symbols quoted in another currency and does not know this symbol's, so folding it at \
             par would be wrong by the whole rate",
        /// Declared quoted in another currency, no conversion rate yet, and the fill is not of an order it owns.
        UnratedQuote => "execution.fill_drop.unrated_quote":
            "the symbol is declared quoted in another currency and the engine holds no conversion rate for it yet",
        /// A number of the fill is not finite.
        NonFinite => "execution.fill_drop.non_finite": "a number of the fill is not finite",
        /// The fill names another venue than the account's.
        ForeignVenue => "execution.fill_drop.foreign_venue": "the fill names another venue than this account's",
        /// The trade id is already folded into the account (booked once, or reused by another fill).
        AlreadyFolded => "execution.fill_drop.already_folded":
            "its trade id is already folded into this account (booked once already, or reused by another fill)",
        /// The account's ledger keeps a window of days (`crate::account::fill_window`), and the fill is stamped
        /// before it or not stamped at all, so it cannot be told from a re-delivery of one the window left out.
        BeforeDedupWindow => "execution.fill_drop.before_dedup_window":
            "it carries no timestamp, or one before the days of fills this account's ledger remembers, so it cannot \
             be told from a fill booked before them",
    }
}

impl<C: ExecutionClient> Engine<C> {
    /// The registry position of the order `order_client_id` names: by `order`, the core's number of it
    /// ([`Self::fold_numbered`]), while the registry holds the order under that number, else by the name. The number
    /// answers the order the name does (a debug build checks), with no hash of the name. A number a registry that holds
    /// every order under its number does not hold names no order (`OrderRegistry::finds_by_number_alone`: a history
    /// core's, plan D's N2), so its name is not asked either (a debug build checks no order holds it).
    fn position_named(
        &self,
        order_client_id: &OrderIdKey,
        order: Option<crate::OrderCoreId>,
    ) -> Option<usize> {
        if let Some(id) = order {
            if let Some(at) = self.registry.position_of(id) {
                debug_assert_eq!(
                    self.registry.figures_at(at).map(|o| o.request.order_client_id),
                    Some(*order_client_id),
                    "an event's number names the order its name does"
                );
                return Some(at);
            }
            if self.registry.finds_by_number_alone() {
                debug_assert!(
                    self.registry.len() > 512
                        || self
                            .registry
                            .values()
                            .all(|o| o.request.order_client_id != *order_client_id),
                    "a registry of numbered orders holds no order of a number it does not hold"
                );
                return None;
            }
        }
        self.registry.get_index_of(order_client_id)
    }

    /// Most-recent live order on this symbol/side — the leg a liquidation force-closed.
    /// One-way (BOTH) keys by symbol only; hedge (LONG/SHORT) also requires the order's leg
    /// (from request.side: +1 → LONG, -1 → SHORT) to match. Reversed insertion-order scan,
    /// first non-terminal wins. None if nothing matches (Account still flattens by key). Asked only for a frame the
    /// account closed something for.
    fn order_client_id_for_position(&self, event: &PositionLiquidated) -> Option<OrderIdKey> {
        let want_side = match event.position_side {
            PositionSide::Long | PositionSide::Short => Some(event.position_side),
            PositionSide::Both => None,
        };
        for (_, mo) in self.registry.iter().rev() {
            // ⚠ POSITIVE selection on the FSM's OWN allowed-from set, not a negation of a few
            // statuses: newest-first, an order `order.rs`'s `transition` refuses for
            // `OrderLiquidated` (e.g. still SUBMITTED) would shadow the ACCEPTED leg actually
            // force-closed. `can_receive_liquidation` makes the picker and the applier one
            // predicate, so they cannot drift.
            if mo.request.symbol != event.symbol || !mo.status.can_receive_liquidation() {
                continue;
            }
            if let Some(want) = want_side {
                let order_leg =
                    if mo.request.side > 0 { PositionSide::Long } else { PositionSide::Short };
                if order_leg != want {
                    continue;
                }
            }
            return Some(mo.request.order_client_id);
        }
        None
    }

    /// The tail of the fold for an `OrderAccepted` that just landed on an order still holding what it kept
    /// while it waited (W19g): replay it (`OrderRecord::replay_deferred`: a fill, cancel or expiry that
    /// came BEFORE the answer), mark the replayed fills in the FSM-side dedup set (so the venue's
    /// redelivery of one is dropped, not counted twice), and tell the strategy the answer and then each
    /// replayed outcome, in that order. Takes the place of the ordinary tail, which it must not repeat for
    /// the answer.
    ///
    /// Two callers, both COLD and both in `on_event`'s order arm: the bare `OrderAccepted` that
    /// `OrderRecord::apply_over_lost_prefix` just landed on an `Initialized` order (the `Err` branch), and
    /// an ORDINARY `Submitted -> Accepted` walk that finds the buffer non-empty (the `else` of that branch:
    /// the fill came first, then `OrderSubmitted`, then the accept, so the order was never `Initialized` at
    /// its accept). Deterministic: a pure function of the order's own state, which the `Snapshot` carries, so a
    /// refold lands what the live run did.
    #[cold]
    #[inline(never)]
    fn land_lost_prefix_answer(
        &mut self,
        order_client_id: OrderIdKey,
        answer: &Event,
    ) -> EventBusFold {
        let Some(at) = self.registry.get_index_of(&order_client_id) else {
            return EventBusFold::Dropped; // unreachable (the caller just applied to it) — but never panic in the fold
        };
        let Some(&handle) = self.registry.handle(at) else {
            return EventBusFold::Dropped;
        };
        let Some((mo, sessions)) = self.registry.get_index_mut_and_sessions(at) else {
            return EventBusFold::Dropped;
        };
        let seen = &self.seen_fsm_trade_ids;
        // each kept fill is averaged by its OWN symbol's value, as the ordinary arm does (a combo leg's)
        let account = &self.account;
        let replayed = mo.replay_deferred(
            |s| account.contract_value_of_key(s),
            |tid| {
                seen.contains_key(&crate::account::trade_id_ledger::ledger_form(
                    tid,
                    Some(sessions),
                ))
            },
        );
        let day = crate::account::fill_window::day_of(self.now_ms);
        for event in &replayed {
            let tid = match event {
                Event::OrderPartiallyFilled(w) => Some(&w.fill.trade_id),
                Event::OrderFilled(w) => Some(&w.fill.trade_id),
                // every other event: carries no fill
                _ => None,
            };
            if let Some(tid) = tid {
                let id = crate::account::trade_id_ledger::ledger_form(
                    tid,
                    Some(&**self.registry.sessions()),
                )
                .into_owned();
                self.seen_fsm_trade_ids.insert(id, day);
            }
        }
        // the kept wraps moved the order: its status onto its newest fill still in the buffer (`AppliedFill::status_after`)
        if self.collect_applied_fills
            && replayed
                .iter()
                .any(|e| matches!(e, Event::OrderPartiallyFilled(_) | Event::OrderFilled(_)))
        {
            let status = self.registry.figures_at(at).map(|o| o.status);
            if let Some(af) = self.newest_applied_fill_mut(handle.order_core_id, order_client_id) {
                af.status_after = status;
            }
        }
        if self.collect_applied_fills {
            for event in std::iter::once(answer).chain(replayed.iter()) {
                if let Some(lc) = vike_model::OrderEvent::from_event(event) {
                    self.order_events.push(OrderEventOut {
                        order_core_id: handle.order_core_id,
                        key: vike_model::InstrumentKey {
                            venue: handle.venue,
                            symbol: handle.symbol,
                        },
                        // the answer and every replayed outcome are this order's
                        order_client_id,
                        event: lc,
                    });
                }
            }
        }
        EventBusFold::Applied
    }

    /// The newest fill of the order numbered `id` / keyed `key` the delivery buffer holds, a commission correction
    /// skipped (no execution): by number when both sides have one (the same name resolves to the same handle), else by
    /// name, so two orders no core numbered never compare equal. Asked from the back, so the fill just folded (the
    /// usual one) is one compare.
    fn newest_applied_fill_mut(
        &mut self,
        id: Option<crate::OrderCoreId>,
        key: OrderIdKey,
    ) -> Option<&mut AppliedFill> {
        self.applied_fills.iter_mut().rev().find(|af| {
            !af.is_commission_only()
                && match (af.order_core_id, id) {
                    (Some(a), Some(b)) => a == b,
                    _ => af.fill.order_client_id == key,
                }
        })
    }

    /// The order a LIFECYCLE event walks through its FSM: `Event::order_client_id` less the three
    /// events that name an order and are folded elsewhere. Every other order event is lifecycle-dispatched,
    /// the Rust-native modify and the cancel/modify-reject advisories included (a self-transition, so
    /// the failed intent is journaled).
    fn lifecycle_order_client_id(event: &Event) -> Option<&OrderIdKey> {
        match event {
            // A bare fill is the account's fold; OrderLiquidated is applied by the PositionLiquidated
            // branch; a commission correction of a folded fill is the account's ledger, not the order's FSM.
            Event::Fill(_) | Event::OrderLiquidated(_) | Event::CommissionCorrection(_) => None,
            // an account rule's cut is the strategy's news, no step of the order (`vike_model::events::OrderResized`)
            Event::OrderResized(_) => None,
            lifecycle => lifecycle.order_client_id(),
        }
    }
}

/// A terminal lifecycle event: one that (in a legal transition) closes the order. Used by the
/// `closing_events_dropped_order_still_live` check to tell a genuinely-lost terminal from a benign replay.
fn is_terminal_event(event: &Event) -> bool {
    event.ended_order().is_some()
}

/// A venue LIVENESS or EXECUTION event: the venue asserting the order is working (`OrderAccepted`)
/// or has executed (`OrderPartiallyFilled`/`OrderFilled`). Distinct from [`is_terminal_event`]:
/// `OrderAccepted`/`OrderPartiallyFilled` are non-terminal, but all three prove the venue considered
/// the order LIVE — so one arriving (and failing to apply) on an already-terminalized order is the
/// stranded-position signal `events_dropped_order_already_closed` counts.
fn is_liveness_or_fill_event(event: &Event) -> bool {
    matches!(
        event,
        Event::OrderAccepted(_) | Event::OrderPartiallyFilled(_) | Event::OrderFilled(_)
    )
}

/// A KILL terminal: an order closed WITHOUT completing (venue/gate rejected, canceled, expired, or
/// denied it). Excludes `Filled` (legitimate completion — a duplicate fill is benign, not a strand)
/// and `Liquidated` (a live perp force-close, not `is_terminal`). A venue liveness/fill event landing
/// on one of these is a contradiction: the order the venue is executing is one we believe we killed.
fn is_kill_terminal(status: OrderStatus) -> bool {
    matches!(
        status,
        OrderStatus::Rejected | OrderStatus::Canceled | OrderStatus::Expired | OrderStatus::Denied
    )
}

/// A fill the fold's fill arm reads ([`Engine::fold_fill`]): lent by its event, or owned by a typed answer
/// (`Engine::fold_book`), which the applied-fill capture then takes instead of a copy.
enum FillIn<'a> {
    Lent(&'a FillEvent),
    Owned(FillEvent),
}

impl FillIn<'_> {
    fn get(&self) -> &FillEvent {
        match self {
            FillIn::Lent(fill) => fill,
            FillIn::Owned(fill) => fill,
        }
    }
}

impl<C: ExecutionClient> EventHandler for Engine<C> {
    fn on_event(&mut self, event: &Event, _outbox: &mut EventBusOutbox) -> EventBusFold {
        self.fold_numbered(event, None)
    }

    fn on_event_numbered(
        &mut self,
        event: &Event,
        order: Option<crate::OrderCoreId>,
        _outbox: &mut EventBusOutbox,
    ) -> EventBusFold {
        self.fold_numbered(event, order)
    }
}

impl<C: ExecutionClient> Engine<C> {
    /// **The fill arm of the fold** ([`Self::fold_numbered`]'s `Event::Fill`, and a typed fill's bare half,
    /// [`Self::fold_book`]): `input` lent by the event, or owned by the typed answer, whose fill the applied-fill
    /// capture then takes instead of a copy. Every rule below reads the fill as the event's arm read it. `at`: the
    /// registry position of the order `order` numbers, when the caller already found it ([`Self::fold_book`]); `None`
    /// finds it by [`Self::position_named`].
    ///
    /// `SCOPED`: the fill folds inside a fill scope ([`Self::fold_book_scoped`], [`Self::fold_fill_scoped`]), so its
    /// `AppliedFill::equity_after` is moved from the scope's base (the module doc of
    /// `crates/vike-execution/src/execution_engine/valuation/increment.rs`). A compile-time word, not a flag: every other
    /// caller folds `fold_fill::<false>`, main's code with no test for a scope.
    fn fold_fill<const SCOPED: bool>(
        &mut self,
        input: FillIn<'_>,
        order: Option<crate::OrderCoreId>,
        at: Option<usize>,
    ) -> EventBusFold {
        let fill: &FillEvent = input.get();
        let accepted = self.accepts_symbol_key(fill.symbol);
        if !accepted && !self.owns_fill_symbol(fill) {
            // account-wide WS stream: not this engine's order — OR our own combo's aggregate
            // net-price print, which must never fold (see `owns_fill_symbol`). Either way the
            // wallet moved and this ledger did not.
            self.account.note_unfolded_cash();
            return EventBusFold::Dropped;
        }
        // A HAND TRADE on a spot pair is the user's (the spot rule): not folded, `trade_id` not burned.
        if self.is_hand_trade(fill) {
            return self.keep_hand_trade_out(fill);
        }
        // An INVERSE engine cannot value a fill on an instrument it did not read the row of
        // (decision 0170): folding it as `Linear` 1.0 books PnL wrong by the price. Dropped, and
        // said at `error!` (a real fill the ledger will not carry; reconcile re-converges the
        // mounted symbol only).
        if self.account.kind_is_unknown_for(&fill.symbol) {
            tracing::error!(
                target: "vike_execution::account",
                venue = %fill.venue,
                symbol = %fill.symbol,
                trade_id = %fill.trade_id,
                "DROPPED a fill on an instrument whose contract kind this inverse engine does not \
                 know — folding it as a linear contract would book its PnL wrong by the price"
            );
            return EventBusFold::Dropped;
        }
        // ...and the same for the CURRENCY and the RATE of an account holding a foreign-quoted symbol
        // (`Self::foreign_quote_refusal`): one `Option` test for every other account, both guards out of line.
        if self.account.has_foreign_quote()
            && let Some(refused) = self.foreign_quote_refusal(fill, accepted)
        {
            return refused;
        }
        // HOSTILE-VENUE GUARD, BEFORE the dedup insert so a rejected fill does not burn its
        // `trade_id` (a well-formed retransmission with the same id must still fold). See
        // `vike_model::FiniteNumbers`.
        if !fill.numbers_finite() {
            return self.refuse_nonfinite("Fill", &fill.symbol, fill.order_client_id);
        }
        // Reconnect-replay dedup. ⚠ The check is inside `Account::apply_fill`, on the aggregate
        // that owns the money; this site only OBSERVES the verdict, because several paths can
        // deliver an already-folded fill (`exec_actor::run_loop`'s history resync,
        // `run_user_resync`'s replay, hyperliquid's per-reconnect `userFills` snapshot)
        // and a guard in front of the mutation protects only the callers that remember it. The
        // guard is TOTAL: `fill.trade_id` is a `TradeId`, which cannot be empty (#1341).
        //
        // Anything but `Applied` is a refusal and the fill goes no further: a `Duplicate` is a
        // reconnect replay, a `Collision` is a DIFFERENT fill that reused a trade id. Either way the
        // account moved nothing, so no mark, no `AppliedFill` (a strategy's `on_fill` and the
        // per-mount ledger would book what the account does not hold) and no `EventBusFold::Applied`.
        // a fill the engine's own book minted once skips the ledger (`Engine::trust_own_book_trade_ids`), and so its day
        let folded = if self.folding_own_book {
            self.account.apply_unique_fill_at(fill, self.now_ms)
        } else {
            let day = crate::account::fill_window::day_of(self.now_ms);
            self.account.apply_fill_on_day(fill, day, self.registry.sessions(), self.now_ms)
        };
        match folded {
            crate::account::FillFold::Applied => {}
            // No stamp under a floor: nothing proves it new. Parked for the operator, never booked.
            crate::account::FillFold::Unproven => return self.park_unproven_fill(fill),
            _ => return EventBusFold::Dropped, // the account refused it, nothing moved
        }
        // The size grid the gate holds the symbol to: the position the fill left is put on it (the owner's ruling of
        // 2026-12-22, `Account::put_position_on_lot`), before anything reads it. One kept byte while the gate holds no
        // lot (`RiskGate::holds_lot`). The client was told it where it changed (`Engine::state_lot`), never here.
        if self.gate.holds_lot() {
            self.put_fill_on_lot(fill.symbol, fill.position_side);
        }
        if let Some(mp) = fill.mark_price {
            // `mark_price` is deliberately NOT part of `numbers_finite` (a decorative field must
            // not discard a money event); `Account::set_mark_from`, THE single writer of the
            // mark slot, guards it. ⚠ `mp > 0.0` alone does NOT: `+inf > 0.0` is TRUE.
            if mp > 0.0 {
                // `fill.mark_price` is the venue's mark at fill time — a genuine venue mark.
                // Aged on the CORE clock (`now_ms`), not `fill.ts`: see `set_mark_from`. Keyed by this
                // engine's own venue (the fill's, compared above) and the fill's interned symbol.
                let key = vike_model::InstrumentKey { venue: self.venue, symbol: fill.symbol };
                self.write_venue_mark(key, mp, crate::MarkSource::VenueMark, self.now_ms);
                if self.price_board.set_mark(key, mp, fill.timestamp) {
                    self.sync_valuation_slots();
                }
                // a price moved: the fill scope's base no longer stands, this fill is valued in full (an unscoped
                // fill inside a scope drops it by its account write, which the next scoped fill finds)
                if SCOPED {
                    self.drop_fill_equity_base();
                }
            }
        }
        if self.collect_applied_fills {
            // Snapshot the state HERE, per fill — a multi-fill batch must deliver each
            // `on_fill` with the position/equity after THAT fill, exactly matching the
            // backtest engine's synchronous firing point (fold → fire, one at a time).
            // Keyed on the FILL's symbol, not the engine's primary: `position_size` reads
            // `self.symbol`, another instrument on an engine with `extra_symbols`. The `Both`
            // bucket stays on purpose (hedge mode is a separate concern).
            let (position_after, average_after) =
                self.position_and_average_of_key(fill.symbol, PositionSide::Both);
            // The fill may have opened a position: the dense valuation table catches up before its equity.
            self.sync_valuation_slots();
            // The fill's order client id becomes the core's number HERE, once (the conversion at entry): the
            // registry's one probe (none when the caller found the order), then its handle. Only while a strategy is
            // mounted (`collect_applied_fills`).
            let held = at.or_else(|| self.position_named(&fill.order_client_id, order));
            let order = held.and_then(|at| self.registry.handle(at)).and_then(|h| h.order_core_id);
            // the order's status now, until the step this fill took writes its own (`AppliedFill::status_after`)
            let status_after = held.and_then(|at| self.registry.figures_at(at)).map(|o| o.status);
            // ⚠ CAPPED: a strategy-facing equity (the `ctx.equity` a `Strategy::on_fill`
            // handler sizes from); uncapped it would be the one hole in the ceiling.
            // `Self::equity_after_fill` is `Self::sizing_equity` itself: RESOLVER-priced
            // (owner, 2026-11-15): a long at the bid, a short at the ask, never the account
            // slot's mid. With the board holding only what the slot holds (a bar close, a
            // venue mark) it is `Account::equity_all`'s figure, capped. A SCOPED fill's walked
            // term is moved by this fill alone (`Self::fill_equity_scoped`, the same figure).
            let equity_after =
                if SCOPED { self.fill_equity_scoped(fill) } else { self.equity_after_fill() };
            // What the account folded the fill WITH, for the per-mount ledger; only an
            // account holding a foreign-quoted symbol pays for it.
            let fx = self.account.has_foreign_quote().then(|| self.account.applied_fx(fill));
            // a typed fill's own, else the event's copy: one push an arm, so each builds its row in place (one
            // `FillEvent` taken from either arm cost a 168-byte copy a fill on every core row, F0 of the rebalance law);
            // its mode a venue's own, until the runtime that drained an in-process book states its call
            match input {
                FillIn::Lent(fill) => self.applied_fills.push(AppliedFill {
                    order_core_id: order,
                    position_after,
                    average_after,
                    equity_after,
                    fill: fill.clone(),
                    fx,
                    mode: vike_model::FillMode::Venue,
                    status_after,
                }),
                FillIn::Owned(fill) => self.applied_fills.push(AppliedFill {
                    order_core_id: order,
                    position_after,
                    average_after,
                    equity_after,
                    fill,
                    fx,
                    mode: vike_model::FillMode::Venue,
                    status_after,
                }),
            }
        }
        EventBusFold::Applied
    }

    /// **A venue fill folded inside a fill scope** ([`Self::open_fill_scope`]): [`Self::fold_numbered`]'s fill arm
    /// with its `AppliedFill::equity_after` moved from the scope's base. For a caller that holds a fill event between
    /// the scope's open and close; a paper book's typed fill takes [`Self::fold_book_scoped`].
    pub fn fold_fill_scoped(
        &mut self,
        fill: &FillEvent,
        order: Option<crate::OrderCoreId>,
    ) -> EventBusFold {
        self.fold_fill::<true>(FillIn::Lent(fill), order, None)
    }

    /// The venue's answer to a cancel the core sent for an order no registry holds (`EngineCold`'s `unheld_cancels`), read
    /// off the lifecycle event the fold dropped for it: a cancel or an expiry ends it, a whole fill ends it filled and is
    /// never overwritten, a partial fill says it traded; a cancel that states the order's final filled quantity
    /// (`OrderCanceled::filled_qty`) is noted as a registry order's is ([`Self::filled_at_cancel`]). Every other event,
    /// and an order no unheld cancel names, is nothing. Cold and out of line: reached only from the fold's unknown-order
    /// drop, while an unheld cancel is out.
    #[cold]
    #[inline(never)]
    fn note_unheld_cancel_end(&mut self, order_client_id: OrderIdKey, event: &Event) {
        let Some((_, told)) =
            self.cold.unheld_cancels.iter_mut().find(|(k, _)| *k == order_client_id)
        else {
            return;
        };
        let end = match event {
            Event::OrderCanceled(_) => OrderStatus::Canceled,
            Event::OrderExpired(_) => OrderStatus::Expired,
            Event::OrderFilled(_) => OrderStatus::Filled,
            Event::OrderPartiallyFilled(_) => {
                told.traded = true;
                return;
            }
            _ => return,
        };
        if told.end != Some(OrderStatus::Filled) {
            told.end = Some(end);
        }
        if let Event::OrderCanceled(c) = event
            && let Some(filled) = c.filled_qty
        {
            self.note_filled_at_cancel(order_client_id, filled);
        }
    }

    /// [`Self::fold_fill`]'s two guards of an account holding a foreign-quoted symbol, out of line (every other account
    /// pays one `Option` test for both): the refusal of `fill`, `accepted` its symbol, or `None` to fold it.
    #[cold]
    #[inline(never)]
    fn foreign_quote_refusal(&mut self, fill: &FillEvent, accepted: bool) -> Option<EventBusFold> {
        // The CURRENCY. Once this ledger holds a symbol quoted in a currency other than the account's, a fill on a
        // symbol it never admitted (it reached here only by the order client id of an order it owns: a combo leg, an
        // option ticket) has a currency the engine does not know, and folding it at par would book it wrong by the
        // whole rate (150x for a JPY pair). Dropped and said at `error!`; reconcile re-converges the mounted symbol.
        if !accepted {
            tracing::error!(
                target: "vike_execution::account",
                venue = %fill.venue,
                symbol = %fill.symbol,
                trade_id = %fill.trade_id,
                "DROPPED a fill on a symbol whose quote currency this engine does not know — \
                 folding it as if it were quoted in the account's currency would book its PnL \
                 wrong by the whole conversion rate"
            );
            self.account.note_unfolded_cash();
            return Some(EventBusFold::Dropped);
        }
        // The RATE. A fill on an accepted symbol that is DECLARED quoted in another currency and has no rate row yet
        // (the mounted symbol of a ledger not in its money, in the first seconds after a start) would be booked at the
        // venue's own unit, i.e. at par, wrong by the whole rate. The node's own orders cannot open there
        // (`quote-rate-stale`) and a fill of an order this engine owns (a covered reduce) goes through; one that came
        // from outside it (a venue-UI trade, an order the registry never held) is HELD: not folded, its `trade_id` not
        // burned, so reconcile raises it and a redelivery after the rate lands folds at that rate.
        if self.account.quote_unrated(fill.symbol) && !self.owns_fill_symbol(fill) {
            return Some(self.hold_unrated_fill(fill));
        }
        None
    }

    /// The position a fill (or a forced close) of `symbol` left on `side`, put on the lot the gate holds the symbol to
    /// (`Account::put_position_on_lot`; none, nothing moves). Out of line: a gate holding no lot never calls it.
    #[inline(never)]
    fn put_fill_on_lot(&mut self, symbol: vike_marketdata::Symbol, side: PositionSide) {
        if let Some(lot) = self.gate.limits.lot_for(symbol) {
            let instrument = vike_model::InstrumentKey { venue: self.account.venue, symbol };
            self.account.put_position_on_lot((instrument, side), lot);
        }
    }

    /// **THE fold of one event**, the one body [`EventHandler::on_event`] runs with no number. `order` is the core's
    /// number of the order the event names, when its sender knew it (the in-process book's own event,
    /// `ExecutionClient::poll_numbered`): the order is found by it, else by its name, so the two answer the
    /// same order and every rule below runs as it always did. A number this registry does not hold (another
    /// engine's, a freed one) is no answer: the name decides, but on a registry of numbered orders
    /// (`OrderRegistry::finds_by_number_alone`) it names none (`position_named`).
    /// How often: once per venue event an engine folds, so every order event and fill of a run; its liquidation arm
    /// once per venue liquidation.
    pub fn fold_numbered(
        &mut self,
        event: &Event,
        order: Option<crate::OrderCoreId>,
    ) -> EventBusFold {
        if let Event::Fill(fill) = event {
            return self.fold_fill::<false>(FillIn::Lent(fill), order, None);
        }
        if let Some(order_client_id) = Self::lifecycle_order_client_id(event) {
            // ONE lookup for the whole event, by the order's number when the event came with it, else by the key the
            // order client id splits into: every registry read and write below names the order by its registry position
            // (nothing in this arm removes an order, so the position holds).
            let Some(at) = self.position_named(order_client_id, order) else {
                // A lifecycle event for an unknown order (pre-restart order absent from reconcile,
                // an external-account order, or a bug): dropped, but counted + logged at debug (not
                // warn: a shared exchange account legitimately streams other sources' orders).
                self.events_dropped_order_unknown += 1;
                tracing::debug!(target: "vike_execution::execution_engine", order_client_id = %self.registry.sessions().display(*order_client_id), "lifecycle event for unknown order dropped");
                if !self.cold.unheld_cancels.is_empty() {
                    self.note_unheld_cancel_end(*order_client_id, event);
                }
                return EventBusFold::Dropped;
            };
            // the order's key: every book below is by key
            let key = *order_client_id;
            let order_client_id = key;
            // FSM-side fill dedup: a reconnect-replayed fill re-emits the wrap, which would re-run
            // accumulate_fill and double-count filled_qty/average_fill_price. A SEPARATE set: the
            // Account's ledger was already consumed by the preceding bare FillEvent.
            // `Option<&TradeId>`: `None` means only "this lifecycle event carries no fill", and
            // `Some` is always a real id (an empty-string sentinel once conflated the two).
            let tid: Option<&vike_model::events::TradeId> = match event {
                Event::OrderPartiallyFilled(w) => Some(&w.fill.trade_id),
                Event::OrderFilled(w) => Some(&w.fill.trade_id),
                // every other event: not this tap's business (audited 2026-10, I-21)
                _ => None,
            };
            // the typed id (a paper id is numbers: no text written) and its one hash in the FSM set, for this probe
            // and the insert below; none for a fill the engine's own book minted once
            // (`Engine::trust_own_book_trade_ids`), which the set is not asked about and does not keep
            let own_book = self.folding_own_book;
            let tid_key = tid.filter(|_| !own_book).map(|t| {
                let id = crate::account::trade_id_ledger::ledger_form(
                    t,
                    Some(&**self.registry.sessions()),
                );
                let hash = self.seen_fsm_trade_ids.hash_of(&id);
                (id, hash)
            });
            if let Some((id, hash)) = &tid_key
                && self.seen_fsm_trade_ids.get_hashed(*hash, id).is_some()
            {
                return EventBusFold::Dropped; // reconnect replay — the FSM already advanced for this fill
            }
            let wrap_fill = match event {
                Event::OrderPartiallyFilled(w) => Some(&w.fill),
                Event::OrderFilled(w) => Some(&w.fill),
                // every other event: not this tap's business (audited 2026-10, I-21)
                _ => None,
            };
            // The FLOOR, the FSM side (`crate::account::fill_window`): a wrap whose id the set does not hold and
            // whose stamp is before the floor, or absent under one, may re-deliver an id the `Snapshot`'s window
            // dropped (an order still resting re-lists its old fills), so it is refused as the account refuses the
            // bare fill (`Account::apply_fill_on_day`) and `accumulate_fill` never counts it twice. Two `Option`
            // tests on a fill wrap; nothing on a ledger that holds no floor.
            if let Some(f) = wrap_fill
                && (self.account.before_fill_floor(f.timestamp)
                    || self.account.unprovable_fill(f.timestamp))
            {
                return EventBusFold::Dropped;
            }
            // HOSTILE-VENUE GUARD, the FSM side: a fill WRAP's embedded `FillEvent` is a second,
            // independent path to a poisoned number (`accumulate_fill` folds it into
            // `filled_qty`/`average_fill_price`), and a NaN `average_fill_price` makes every later
            // `remaining_qty` comparison false, so the order never completes.
            if let Some(f) = wrap_fill
                && !f.numbers_finite()
            {
                return self.refuse_nonfinite("fill wrap", &f.symbol, key);
            }
            // The fill's contract averages it into `average_fill_price` (harmonic on an inverse contract):
            // one `Copy` grid lookup, on a fill wrap only.
            let value = wrap_fill.map_or_else(vike_model::ContractValue::default, |f| {
                self.account.contract_value_of_key(f.symbol)
            });
            let Some(mo) = self.registry.get_index_mut(at) else {
                return EventBusFold::Dropped; // unreachable (checked above) — but never panic in the fold
            };
            // --- Cancel-vs-fill race guard (LEAN `CancelPendingOrders` semantics) ---
            // A local cancel never mutates status (`cancel_order` is fire-and-forget), but an order
            // can sit at PENDING_CANCEL via venue-status seeding (`reregister_orders` / the
            // journal-view path), and the r5 fixture-pinned FSM table rejects fills from that state
            // and leaves a cancel-reject inert — dropping venue truth and stranding the order until
            // a reconcile reap mislabels a FILLED order CANCELED. So restore the pre-cancel live
            // status HERE, before the one `apply` site (`OrderRecord::resolve_pending_cancel`),
            // and the event applies through the UNCHANGED table. Only a fill wrap or the venue's
            // cancel-reject resolve it; `OrderCanceled` does NOT (PENDING_CANCEL → CANCELED is the
            // legal ack edge). Fold-deterministic: no new state, replay and state-hash unchanged.
            if matches!(
                event,
                Event::OrderPartiallyFilled(_)
                    | Event::OrderFilled(_)
                    | Event::OrderCancelRejected(_)
            ) && mo.resolve_pending_cancel()
            {
                // Per-ORDER fault-adjacent boundary (the race is rare) — never per-message.
                tracing::warn!(
                    target: "vike_execution::oms",
                    // the key as it is: `mo` holds the registry, so its table renders nothing here (a rare race)
                    order_client_id = ?order_client_id,
                    restored = mo.status.as_str(),
                    "cancel-vs-fill race: PENDING_CANCEL order restored to its pre-cancel status so the venue event applies"
                );
            }
            let apply_result = mo.apply_valued(event, value);
            if apply_result.is_err() && mo.status == OrderStatus::Initialized {
                // COLD (an `Err` on an order that never left `Initialized`): the venue's ANSWER may be all
                // that survives of an order whose `OrderSubmitted` was lost (the resolution of an UNKNOWN
                // submit, W19-D1). `apply_over_lost_prefix` walks the missing hop for a bare
                // `OrderAccepted` that names the venue's order; a fill, cancel or expiry that came BEFORE
                // that answer is kept on the order (W19g) and `land_lost_prefix_answer` replays it. No
                // work, no branch beyond the `Err` test above, on the ordinary path (but for the one
                // compare of the `else if` below).
                if matches!(event, Event::OrderAccepted(_)) {
                    if mo.apply_over_lost_prefix(event).is_ok() {
                        return self.land_lost_prefix_answer(key, event);
                    }
                } else {
                    mo.defer_refused(event);
                }
            } else if matches!(event, Event::OrderAccepted(_))
                && apply_result.is_ok()
                && !mo.deferred_events.is_empty()
            {
                // COLD (an ordinary accept that finds the order holding a kept event): a fill reached the
                // fold before `OrderSubmitted`, was refused from `Initialized` and kept, and the order then
                // walked `Submitted -> Accepted` the ordinary way, so the branch above never ran for its
                // accept and nothing would replay the kept event (it rested `Accepted` with the venue
                // holding it filled). The same replay, the same rule. The test order matters: the event
                // kind first (false for every other lifecycle event: one compare), the buffer only for an
                // accept, so the ordinary road reads nothing it did not read before.
                return self.land_lost_prefix_answer(key, event);
            }
            let status_after = mo.status; // Copy — releases the &mut mo borrow for the counter below
            if apply_result.is_err() {
                // Normally a benign idempotent/out-of-order WS replay — but a TERMINAL event
                // failing on a still-LIVE order is a genuinely-lost terminal (e.g. OrderCanceled
                // before OrderAccepted): the order can stay live forever. Count + warn on THAT case
                // only (recovery needs reconcile).
                if is_terminal_event(event) && !status_after.is_terminal() {
                    self.closing_events_dropped_order_still_live += 1;
                    tracing::warn!(
                        target: "vike_execution::execution_engine",
                        order_client_id = %self.registry.sessions().display(order_client_id),
                        status = status_after.as_str(),
                        "terminal event dropped on a live order (out-of-order); order may be stranded"
                    );
                } else if is_liveness_or_fill_event(event) && is_kill_terminal(status_after) {
                    // A venue liveness/execution event dropped onto an order we ALREADY killed (the
                    // watchdog stage-2 phantom-reject signature): a live position may be stranded.
                    // The branch above cannot see it (`is_terminal()` is TRUE here). Still dropped;
                    // counted + warned.
                    self.events_dropped_order_already_closed += 1;
                    tracing::warn!(
                        target: "vike_execution::execution_engine",
                        order_client_id = %self.registry.sessions().display(order_client_id),
                        status = status_after.as_str(),
                        "venue liveness/fill event dropped onto an already-terminalized order; a live position may be STRANDED (premature terminal, e.g. watchdog phantom-reject)"
                    );
                }
                return EventBusFold::Dropped; // idempotent/out-of-order WS replay — skip (Fix 2)
            }
            // WHY a refused order was refused (`OrderView::error`): cold, only on a rejection.
            match event {
                Event::OrderRejected(r) => {
                    self.note_rejection(
                        order_client_id,
                        r.error.map(vike_errors::NestedError::written).as_ref(),
                    );
                    // The typed "nothing to reduce" (cold, rejections only): the engine parks the
                    // claim, the core's cold sweep holds it for the operator. Nothing is folded here.
                    if r.cause == Some(vike_model::events::RejectCause::NothingToReduce) {
                        self.note_nothing_to_reduce(key);
                    }
                }
                Event::OrderDenied(d) => self.note_rejection(
                    order_client_id,
                    d.error.map(vike_errors::NestedError::written).as_ref(),
                ),
                // A refused MODIFY leaves the order live with its terms: its refusal is what
                // `order ls` shows beside it, until a modify lands (`OrderModified` forgets it).
                Event::OrderModifyRejected(m) => {
                    self.note_rejection(
                        order_client_id,
                        m.error.map(vike_errors::NestedError::written).as_ref(),
                    );
                    self.forget_pending_modify(order_client_id);
                    self.note_modify(order_client_id, self.now_ms);
                    self.forget_unanswered(&order_client_id, UnansweredCommand::Modify);
                }
                Event::OrderModified(_) => {
                    self.forget_rejection(order_client_id);
                    self.forget_pending_modify(order_client_id);
                    self.note_modify(order_client_id, self.now_ms);
                    self.forget_unanswered(&order_client_id, UnansweredCommand::Modify);
                }
                // The venue answered a cancel (`EngineCold::unanswered_cancels`), and may have stated how much of the
                // order filled in all (`Engine::filled_at_cancel`).
                Event::OrderCanceled(c) => {
                    self.forget_unanswered(&order_client_id, UnansweredCommand::Cancel);
                    if let Some(filled) = c.filled_qty {
                        self.note_filled_at_cancel(order_client_id, filled);
                    }
                }
                Event::OrderCancelRejected(_) => {
                    self.forget_unanswered(&order_client_id, UnansweredCommand::Cancel);
                }
                _ => {}
            }
            if let Some((id, hash)) = tid_key {
                // mark seen only after a successful apply (`Some` ⇒ a real id), at the day it folded on.
                let day = crate::account::fill_window::day_of(self.now_ms);
                self.seen_fsm_trade_ids.insert_hashed(hash, id.into_owned(), day);
            }
            // Capture the NON-FILL lifecycle transition for `Strategy::on_order_event`
            // (`from_event` is None for fills, which take the `on_fill` lane). (venue, symbol)
            // come from the advanced order. A DENIED order is captured at the RiskGate veto site
            // instead (it never enters the registry).
            // The order's number and interned names ride the capture: no name is cloned.
            if self.collect_applied_fills
                && let Some(lc) = vike_model::OrderEvent::from_event(event)
                && let Some(&h) = self.registry.handle(at)
            {
                self.order_events.push(OrderEventOut {
                    order_core_id: h.order_core_id,
                    key: vike_model::InstrumentKey { venue: h.venue, symbol: h.symbol },
                    order_client_id,
                    event: lc,
                });
            }
            // The order's death by a fill (`OrderEventKind::Filled`) rides its money: the core's
            // applied-fill delivery ends the order at the fill whose `status_after` this wrap writes,
            // which it finds while the bare fill waits for delivery (it folded in the same message: an
            // in-process client's pump, a paper book's or a test client's). A bare fill that came in an
            // EARLIER message (every live venue: its gateway sends each event as its own message,
            // `Ingest::GatewayEvent`) leaves nothing to carry it, and a strategy that frees its child on
            // the death (an executor's slot) would wait for ever. So the wrap that ends the order says it, exactly
            // when its money was already folded and is not still waiting for delivery. Cold: fill wraps
            // only, on an engine a strategy is mounted on.
            // The delivery's buffer first: its newest fill of the order is THIS wrap's own (the last one) whenever the
            // bare fill folded in the same message, and the ledger probe (a hash of the trade id) is then not asked.
            // A wrap that folds BEFORE its bare fills, each its own message, leaves each of them `Filled` as main did:
            // each ends the order. Hyperliquid's bridge holds its `OrderFilled` until its `userFills` rows went out
            // (`crates/bridges/hyperliquid/src/execution/registry.rs`'s `hold_wrap`); one its deadline lets go first
            // still does (a known gap, its own follow-up: an order ended by its filled quantity reaching its size).
            let handle = self.registry.handle(at).copied();
            if self.collect_applied_fills
                && let Some(t) = tid
            {
                if let Some(af) =
                    self.newest_applied_fill_mut(handle.and_then(|h| h.order_core_id), key)
                {
                    af.status_after = Some(status_after);
                } else if status_after == vike_model::OrderStatus::Filled
                    && self.account.has_folded_fill(t)
                    && let Some(h) = handle
                {
                    self.order_events.push(OrderEventOut {
                        order_core_id: h.order_core_id,
                        key: vike_model::InstrumentKey { venue: h.venue, symbol: h.symbol },
                        order_client_id,
                        event: vike_model::OrderEvent {
                            order_strategy_id: None,
                            rebalance_strategy_id: None,
                            kind: vike_model::OrderEventKind::Filled,
                        },
                    });
                }
            }
            return EventBusFold::Applied;
        }
        if let Event::Funding(event_value) = event {
            if !self.accepts_symbol_key(event_value.symbol) {
                return EventBusFold::Dropped;
            }
            // …and the ROUTING backstop, the twin of the `AccountState` arm's: a stamped key naming
            // another account of this exchange must not fold here. Load-bearing: `accepts_symbol_key`
            // is TRUE on both engines when two accounts trade one instrument. An unstamped payload
            // (`None`, every single-account box) skips it.
            if let Some(key) = event_value.route_key
                && key != self.route_key
            {
                return EventBusFold::Dropped;
            }
            // HOSTILE-VENUE GUARD: `amount` lands straight on `balance`/`funding_paid`.
            if !event_value.numbers_finite() {
                return self.refuse_nonfinite("Funding", &event_value.symbol, OrderIdKey::EMPTY);
            }
            self.account.apply_funding(event_value);
            // A paper engine's funding clock counts the settlement as booked (`funding.rs`): one
            // `is_empty` on every other engine.
            if !self.funding_clocks.is_empty() {
                self.settle_funding_clock(event_value.symbol, event_value.timestamp);
            }
            return EventBusFold::Applied;
        }
        if let Event::AccountState(event_value) = event {
            // LABEL vs LABEL, so it reads `venue`, NOT `route_key`: `vike_core`'s `route_event` has
            // ALREADY chosen this engine, and this filters an account-wide stream ("is this
            // payload from my exchange"). `AccountState::venue` is always a canonical roster id,
            // so comparing it against a decorated route_key would silently drop every
            // AccountState for that engine.
            if event_value.venue != self.venue {
                return EventBusFold::Dropped;
            }
            // …and the SECOND filter, about routing, firing only on a stamped `route_key`
            // (`vike_tradehub_core::account_event_sender`). `vike_core::CoreThread::route_event` already
            // sends a stamped payload to its engine; this is the backstop for a key naming NO
            // mounted engine, which falls through to the venue lookup and would otherwise
            // overwrite the DEFAULT account's balance with a labelled account's money. Unstamped
            // (`None`: every single-account box, and every correction `vike_execution::recon::resolve`
            // synthesizes) skips it.
            if let Some(key) = event_value.route_key
                && key != self.route_key
            {
                return EventBusFold::Dropped;
            }
            // HOSTILE-VENUE GUARD: an AUTHORITATIVE balance assignment — the most damaging of the
            // four, since it OVERWRITES `balance` outright (and flips `balance_mode`) rather than
            // accumulating into it.
            if !event_value.numbers_finite() {
                return self.refuse_nonfinite("AccountState", "", OrderIdKey::EMPTY);
            }
            self.account.apply_account_state_at(event_value, self.quote_asset, self.now_ms);
            return EventBusFold::Applied;
        }
        if let Event::PositionLiquidated(event_value) = event {
            if !self.accepts_symbol_key(event_value.symbol) {
                self.account.note_unfolded_cash();
                return EventBusFold::Dropped;
            }
            // The routing backstop (as in the funding arm), BEFORE the dedup: `seen_liquidation_ids` is
            // per-engine, so it cannot stand in for routing. The most damaging arm:
            // `apply_liquidation` CLOSES the position and books the realized PnL.
            if let Some(key) = event_value.route_key
                && key != self.route_key
            {
                return EventBusFold::Dropped;
            }
            // HOSTILE-VENUE GUARD: `liquidation_price` reaches `compute_fill` and `fee` reaches `balance`.
            if !event_value.numbers_finite() {
                return self.refuse_nonfinite(
                    "PositionLiquidated",
                    &event_value.symbol,
                    OrderIdKey::EMPTY,
                );
            }
            // Liquidation dedup: a WS reconnect can replay a partial liq frame. Mirror the
            // FillEvent guard — a frame with no trade id skips dedup and always applies (the legacy
            // whole-flatten path); a distinct id closes its own clamped qty exactly once.
            if let Some(id) = &event_value.trade_id {
                if self.seen_liquidation_ids.contains(id) {
                    return EventBusFold::Dropped; // reconnect replay — drop
                }
                self.seen_liquidation_ids.insert(id.clone());
            }
            let closed = self.apply_liquidation(event_value);
            // the position the forced close left, on the lot, as a fill leaves it (another venue's closed none)
            if event_value.venue == self.account.venue && self.gate.holds_lot() {
                self.put_fill_on_lot(event_value.symbol, event_value.position_side);
            }
            // The order the forced close took, only when the account CLOSED something for this frame: one for a
            // position it holds nothing of (an id-less frame delivered again among them) took no order, and an
            // order marked `Liquidated` is never canceled or modified again (decision 0190's amendment of 2026-12-25).
            if closed
                && let Some(order_client_id) = self.order_client_id_for_position(event_value)
                && let Some(mo) = self.registry.get_mut(&order_client_id)
            {
                let liquidation = Event::OrderLiquidated(OrderLiquidated {
                    order_client_id: *mo.order_client_id(),
                    liquidation_price: event_value.liquidation_price,
                    timestamp: event_value.timestamp,
                });
                // ⚠ `order_client_id_for_position` selects on the FSM's own allowed-from set, so this cannot
                // be refused; log rather than discard — if it fires, the picker and the applier
                // have drifted apart.
                if let Err(e) = mo.apply(&liquidation) {
                    tracing::warn!(
                        target: "vike_execution::execution_engine",
                        order_client_id = ?order_client_id,
                        status = ?mo.status,
                        error = %e,
                        "liquidation leg refused the OrderLiquidated transition — the picker \
                         and the FSM disagree about which orders can receive it"
                    );
                }
            }
            return EventBusFold::Applied;
        }
        // LAST on purpose: an adjustment is rare, and every hotter event (fills, the order lifecycle,
        // funding, account state) has returned above, so this arm costs them nothing.
        if let Event::CommissionCorrection(event_value) = event {
            return self.fold_commission_correction(event_value);
        }
        // PositionOpened/Changed/Closed: derived read-model events — no engine state to fold.
        EventBusFold::Dropped
    }
}

impl<C: ExecutionClient> Engine<C> {
    /// The account's fold of a venue liquidation ([`crate::Account::apply_liquidation`]), what it booked kept for the
    /// core's mounts ([`Self::take_applied_liquidation`]). Answers whether the account CLOSED something for the event
    /// (a quantity above zero): only then does the fold mark an order `Liquidated`. Out of line, so the fold's own
    /// function makes the one call it always made here and names no cold table for it.
    /// How often: once per venue liquidation the engine applies; never per fill or per bar.
    #[cold]
    #[inline(never)]
    fn apply_liquidation(&mut self, event: &PositionLiquidated) -> bool {
        self.cold.applied_liquidation = self.account.apply_liquidation(event);
        self.cold.applied_liquidation.is_some_and(|applied| applied.qty > 0.0)
    }

    /// Fold one LATER correction of a folded fill's commission (decision 0238): the account books the
    /// difference to what it already booked under the trade id ([`Account::apply_commission_correction`]), and
    /// the per-mount ledger is handed the same change as a fee-only [`AppliedFill`] (zero quantity,
    /// [`AppliedFill::is_commission_only`]) so a mount's `commissions_paid` follows its account's. No symbol or
    /// route-key filter: the fill ledger the account checks first is the ownership test (a trade id this
    /// account never folded books nothing), and `vike_core` routed the event by its order client id like a fill.
    /// `#[cold]`, out of line: this is not the per-message fold.
    #[cold]
    #[inline(never)]
    fn fold_commission_correction(
        &mut self,
        event: &vike_model::events::CommissionCorrectionEvent,
    ) -> EventBusFold {
        // HOSTILE-VENUE GUARD, BEFORE the ledger moves: `extra_commission` lands on `balance`.
        if !event.numbers_finite() {
            return self.refuse_nonfinite(
                "CommissionCorrection",
                &event.symbol,
                event.order_client_id,
            );
        }
        let crate::account::CommissionFold::Applied { charge } =
            self.account.apply_commission_correction(event)
        else {
            return EventBusFold::Dropped; // unchanged, unknown fill or foreign venue: nothing moved
        };
        if self.collect_applied_fills {
            let (position_after, average_after) =
                self.position_and_average_of_key(event.symbol, PositionSide::Both);
            self.sync_valuation_slots();
            let order = self
                .registry
                .get_index_of(&event.order_client_id)
                .and_then(|at| self.registry.handle(at))
                .and_then(|h| h.order_core_id);
            self.applied_fills.push(AppliedFill {
                order_core_id: order,
                fill: event.as_commission_only_fill(),
                position_after,
                average_after,
                equity_after: self.equity_after_fill(),
                fx: Some(AppliedFx {
                    value: self.account.contract_value_of_key(event.symbol),
                    charge,
                }),
                mode: vike_model::FillMode::Venue,
                // no execution: no order steps by it
                status_after: None,
            });
        }
        EventBusFold::Applied
    }
}

#[cfg(test)]
mod tests;
