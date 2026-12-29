//! The fold of a paper book's typed answers (decision 0310): a [`crate::BookEvent`] folded by
//! position, and its rendering as the venue events it stands for.

use vike_model::events::{Event, FillEvent, PositionSide};
use vike_model::orders::client_id::OrderIdKey;

use crate::bus::EventBusFold;
use crate::execution_engine::{Engine, ExecutionClient, OrderEventOut};

use super::FillIn;

impl<C: ExecutionClient> Engine<C> {
    /// **A paper book's typed answer** ([`crate::BookEvent`], decision 0310), folded as the book's `Event`s of the same
    /// step are by [`Self::fold_numbered`]: the order found by its number, the transition table's step taken
    /// (`vike_model::OrderRecord::take_book_step`, `take_book_fill`), an `Accepted` captured for the strategy as its
    /// `Event`'s capture is. A fill folds its bare half through the fill arm ([`Self::fold_fill`], the one fill rule set),
    /// its fill written once and kept by the applied-fill capture, then its wrap ([`Self::fold_book_wrap`]). An answer
    /// the table refuses from the order's status, or one that finds the order holding a kept event (the lost-prefix
    /// replay), takes the `Event` road whole: its `Event` is written ([`Self::book_event_as_events`]) and folded, so those
    /// rules keep one home. An order this registry holds no number for is dropped and counted, as an unknown order's
    /// event is.
    pub fn fold_book(&mut self, answer: crate::BookEvent) -> EventBusFold {
        self.fold_book_at(self.registry.position_of(answer.order), answer)
    }

    /// **[`Self::fold_book`] inside a fill scope** ([`Self::open_fill_scope`]): a typed fill's bare half folds with its
    /// `AppliedFill::equity_after` moved from the scope's base (`fold_fill::<true>`), then its wrap as
    /// [`Self::fold_book_at`] folds it; every other answer, and a fill of an order this registry does not hold, is
    /// [`Self::fold_book_at`]'s. `vike_core`'s fills at the open of a moment call it, so [`Self::fold_book`] keeps main's
    /// code with no test for a scope.
    pub fn fold_book_scoped(&mut self, answer: crate::BookEvent) -> EventBusFold {
        let at = self.registry.position_of(answer.order);
        if let (Some(at), crate::BookEventKind::Fill(f)) = (at, answer.kind)
            && let Some(fill) = self.book_fill_event(at, answer.at, &f)
        {
            self.fold_fill::<true>(FillIn::Owned(fill), Some(answer.order), Some(at));
            return self.fold_book_wrap::<true>(answer, &f, at);
        }
        self.fold_book_at(at, answer)
    }

    /// [`Self::fold_book`] of an order its caller already found: `at` is `OrderRegistry::position_of(answer.order)`,
    /// read before the answers of that order it folds (no fold moves an order: only a free does, after its linger).
    /// `vike_core`'s born fold step by step finds its order once for both its steps; [`Self::fold_book_born`] is its
    /// one write.
    pub fn fold_book_at(&mut self, at: Option<usize>, answer: crate::BookEvent) -> EventBusFold {
        let Some(at) = at else {
            self.events_dropped_order_unknown += 1;
            tracing::debug!(target: "vike_execution::execution_engine", order = ?answer.order, "typed answer for unknown order dropped");
            return EventBusFold::Dropped;
        };
        if let crate::BookEventKind::Fill(f) = answer.kind {
            let Some(fill) = self.book_fill_event(at, answer.at, &f) else {
                return EventBusFold::Dropped; // unreachable (`at` is held)
            };
            // the order found once: the bare half and the wrap name it by `at` (neither moves an order)
            self.fold_fill::<false>(FillIn::Owned(fill), Some(answer.order), Some(at));
            return self.fold_book_wrap::<false>(answer, &f, at);
        }
        let step = answer.kind.step();
        // a history core's flat row takes the step on its own (plan D's N7), the same table; any other row lends its record
        match self.registry.take_flat_book_step(at, step) {
            Some(true) => {}
            Some(false) => return self.fold_book_as_event(&answer),
            None => {
                let Some(mo) = self.registry.get_index_mut(at) else {
                    return EventBusFold::Dropped; // unreachable (checked above) — but never panic in the fold
                };
                if !mo.can_take(step) || !mo.deferred_events.is_empty() {
                    return self.fold_book_as_event(&answer);
                }
                if mo.take_book_step(step).is_err() {
                    return EventBusFold::Dropped; // unreachable (`can_take` above)
                }
            }
        }
        // `vike_model::OrderEvent::from_event`'s capture of the book's `OrderAccepted`: its key is the order's own
        if self.collect_applied_fills
            && matches!(answer.kind, crate::BookEventKind::Accepted)
            && let Some(&h) = self.registry.handle(at)
            && let Some(key) = self.registry.key_at(at)
        {
            self.order_events.push(OrderEventOut {
                order_core_id: h.order_core_id,
                key: vike_model::InstrumentKey { venue: h.venue, symbol: h.symbol },
                order_client_id: key,
                event: vike_model::OrderEvent {
                    order_strategy_id: None,
                    rebalance_strategy_id: None,
                    kind: vike_model::OrderEventKind::Accepted,
                },
            });
        }
        EventBusFold::Applied
    }

    /// **A born order's answers up to `last`, folded in ONE write** (`vike_core`'s born fold, plan D's C2): `last` is
    /// the last step its book answered by return, `Submitted` or `Accepted` after it, and every step before it folds
    /// with it, as [`Self::fold_book_at`] of each in turn folds them on a row still `Initialized`, flat or kept as a
    /// record: the row's status written once (`OrderRegistry::take_book_born`), an `Accepted` captured for the strategy
    /// as that fold captures it. `false`, nothing folded, for any other order at `at` (none, a row past `Initialized`, a
    /// record holding a kept event): its caller folds it step by step. A debug build folds the steps the general way
    /// first, puts the order back, and compares.
    ///
    /// How often: once per drained submit a history core's book answered by return.
    #[inline]
    pub fn fold_book_born(&mut self, at: Option<usize>, last: crate::BookEvent) -> bool {
        let Some(at) = at else { return false };
        let accepted = match last.kind {
            crate::BookEventKind::Submitted => false,
            crate::BookEventKind::Accepted => true,
            crate::BookEventKind::Fill(_) => return false,
        };
        #[cfg(debug_assertions)]
        let (general, from, dropped) = (
            self.fold_book_born_general(at, last),
            self.order_events.len(),
            self.events_dropped_order_unknown,
        );
        let Some((h, key)) = self.registry.take_book_born(at, accepted) else {
            #[cfg(debug_assertions)]
            assert!(general.is_none(), "the steps folded a born order the one write does not");
            return false;
        };
        // `fold_book_at`'s capture of the book's `OrderAccepted`, written as it writes it (a debug build compares them)
        if accepted && self.collect_applied_fills {
            self.order_events.push(OrderEventOut {
                order_core_id: h.order_core_id,
                key: vike_model::InstrumentKey { venue: h.venue, symbol: h.symbol },
                order_client_id: key,
                event: vike_model::OrderEvent {
                    order_strategy_id: None,
                    rebalance_strategy_id: None,
                    kind: vike_model::OrderEventKind::Accepted,
                },
            });
        }
        #[cfg(debug_assertions)]
        {
            let one = vec![EventBusFold::Applied; 1 + usize::from(accepted)];
            let one = format!("{one:?} {}", self.born_folded(at, from, dropped));
            assert_eq!(
                general.as_deref(),
                Some(one.as_str()),
                "a born order's one write is not what its steps fold"
            );
        }
        true
    }

    /// (debug builds) [`Self::fold_book_born`]'s twin: the steps up to `last` folded the general way, each by
    /// [`Self::fold_book_at`], what they folded read ([`Self::born_folded`]), and the order put back as it was. `None`
    /// for an order the one write does not take (no row still `Initialized` at `at`, or a record holding a kept event).
    #[cfg(debug_assertions)]
    fn fold_book_born_general(&mut self, at: usize, last: crate::BookEvent) -> Option<String> {
        let row = self.registry.born_row_state(at)?;
        if row.0 != vike_model::OrderStatus::Initialized {
            return None;
        }
        let (from, dropped) = (self.order_events.len(), self.events_dropped_order_unknown);
        let submitted = crate::BookEvent { kind: crate::BookEventKind::Submitted, ..last };
        let mut folds = vec![self.fold_book_at(Some(at), submitted)];
        if matches!(last.kind, crate::BookEventKind::Accepted) {
            folds.push(self.fold_book_at(Some(at), last));
        }
        let folded = format!("{folds:?} {}", self.born_folded(at, from, dropped));
        self.order_events.truncate(from);
        self.events_dropped_order_unknown = dropped;
        self.registry.put_born_row_back(at, row);
        Some(folded)
    }

    /// (debug builds) What a born fold of the order at `at` left: its row (`OrderRegistry::born_row_state`), the order
    /// events captured past `from` and the answers dropped past `dropped`.
    #[cfg(debug_assertions)]
    fn born_folded(&self, at: usize, from: usize, dropped: u64) -> String {
        let row = self.registry.born_row_state(at);
        let events = &self.order_events[from..];
        format!("{row:?} {events:?} {}", self.events_dropped_order_unknown - dropped)
    }

    /// A typed `Submitted` or `Accepted` the table does not take from where the order stands: folded as the event the
    /// book would have written ([`Self::book_event_as_events`]), on the event road.
    fn fold_book_as_event(&mut self, answer: &crate::BookEvent) -> EventBusFold {
        match self.book_event_as_events(answer) {
            Some((event, _)) => self.fold_numbered(&event, Some(answer.order)),
            None => EventBusFold::Dropped,
        }
    }

    /// **A typed fill's wrap** ([`Self::fold_book`], after its bare half folded): the step `OrderFilled` /
    /// `OrderPartiallyFilled` takes on a plain order of the engine's own book, as [`Self::fold_numbered`]'s lifecycle arm
    /// takes the wrap (a `PendingCancel` order restored first, the fill accumulated by the one running VWAP). Every
    /// branch that arm reads the wrap's event for takes the event road whole (the wrap written from the order's name,
    /// [`Self::book_event_as_events`]): a fill stamped before the ledger's floor or with no stamp under one, a number not
    /// finite, a combo's wrap, a step the table refuses, a kept event to replay, a fill not folded by its own book (whose
    /// trade id the FSM's set would be asked about), and, while a strategy is mounted, a wrap whose bare fill left no
    /// applied fill to carry the order's death (the arm's `Filled` capture). `at`: the order's registry position, as
    /// [`Self::fold_book`] found it.
    ///
    /// `SCOPED` names its caller and changes nothing in the body: each entry ([`Self::fold_book_at`] `false`,
    /// [`Self::fold_book_scoped`] `true`) keeps a copy with one caller, which LLVM inlines as main does. One copy with two
    /// callers went out of line (F0 core +0.05, core-msg +0.06 instr/bar), and `inline(always)` changed `fold_book_at`'s
    /// code (F0 xv-core +0.26/step).
    fn fold_book_wrap<const SCOPED: bool>(
        &mut self,
        answer: crate::BookEvent,
        f: &crate::BookFill,
        at: usize,
    ) -> EventBusFold {
        let step = answer.kind.step();
        let order = Some(answer.order);
        let plain = self.folding_own_book
            && !self.account.before_fill_floor(answer.at)
            && !self.account.unprovable_fill(answer.at)
            && f.last_qty.is_finite()
            && f.last_price.is_finite()
            && f.commission.is_finite()
            && (!self.collect_applied_fills
                || self.applied_fills.iter().any(|af| af.order_core_id == order))
            && self.registry.plain_at(at);
        let value = self.account.contract_value_of_key(f.symbol);
        // a history core's flat row takes the wrap on its own (plan D's N7), the same table and running VWAP
        if plain {
            match self.registry.take_flat_book_fill(at, step, f.last_qty, f.last_price, value) {
                Some(true) => {
                    self.book_fill_status_after(order, f.full);
                    return EventBusFold::Applied;
                }
                Some(false) => {
                    return self.fold_book_wrap_as_event(&answer, order);
                }
                None => {}
            }
        }
        let Some(mo) = self.registry.get_index_mut(at) else {
            return EventBusFold::Dropped; // unreachable (checked above) — but never panic in the fold
        };
        if !plain || !mo.can_take(step) {
            return self.fold_book_wrap_as_event(&answer, order);
        }
        if mo.take_book_fill(step, f.last_qty, f.last_price, value).is_err() {
            return EventBusFold::Dropped; // unreachable (`plain` and `can_take` above)
        }
        self.book_fill_status_after(order, f.full);
        EventBusFold::Applied
    }

    /// [`crate::execution_engine::AppliedFill::status_after`] of the book fill a wrap took (`full`: the step `Filled`,
    /// else `PartiallyFilled`, `LifecycleStep::takes_from`'s target), onto the newest fill of `order` in the buffer: the
    /// one [`Self::fold_fill`] just pushed (the last, one compare; no book writes a commission correction). Nothing
    /// while no strategy is mounted (the buffer is empty).
    #[inline]
    fn book_fill_status_after(&mut self, order: Option<crate::OrderCoreId>, full: bool) {
        if let Some(af) = self.applied_fills.iter_mut().rev().find(|af| af.order_core_id == order) {
            af.status_after = Some(if full {
                vike_model::OrderStatus::Filled
            } else {
                vike_model::OrderStatus::PartiallyFilled
            });
        }
    }

    /// A typed fill's wrap [`Self::fold_book_wrap`] does not take on the table: folded as the wrap event the book would
    /// have written ([`Self::book_event_as_events`]), on the event road. Cold and out of line: a plain fill of the
    /// engine's own book never comes here, and the wrap's copies stay small.
    #[cold]
    #[inline(never)]
    fn fold_book_wrap_as_event(
        &mut self,
        answer: &crate::BookEvent,
        order: Option<crate::OrderCoreId>,
    ) -> EventBusFold {
        match self.book_event_as_events(answer) {
            Some((_, Some(wrap))) => self.fold_numbered(&wrap, order),
            _ => EventBusFold::Dropped,
        }
    }

    /// The key of the order the core numbered `order`, while this registry holds it under that number.
    pub fn order_key(&self, order: crate::OrderCoreId) -> Option<OrderIdKey> {
        let at = self.registry.position_of(order)?;
        self.registry.key_at(at)
    }

    /// The `FillEvent` a paper book writes for its typed fill `f` of the order at registry position `at`, stamped
    /// `timestamp`: the order's name and the trade id `paper-<order client id>-<n>`, written as the book writes them.
    fn book_fill_event(&self, at: usize, timestamp: i64, f: &crate::BookFill) -> Option<FillEvent> {
        let key = self.registry.figures_at(at)?.request.order_client_id;
        Some(FillEvent {
            trade_id: vike_model::events::TradeId::paper(key, f.n),
            order_client_id: key,
            venue: f.venue,
            symbol: f.symbol,
            side: f.side,
            last_qty: f.last_qty,
            last_price: f.last_price,
            commission: f.commission,
            commission_asset: f.commission_asset,
            liquidity_side: f.liquidity_side,
            timestamp,
            mark_price: None,
            position_side: PositionSide::Both,
        })
    }

    /// The `Event`s a paper book writes for its typed `answer` (decision 0310), byte for byte, in its order: what the
    /// bus, a journal or a report reads in its place. A fill is two, the bare `Fill` and its wrap; every other answer
    /// one. `None` when this registry holds no order under its number.
    pub fn book_event_as_events(
        &self,
        answer: &crate::BookEvent,
    ) -> Option<(Event, Option<Event>)> {
        let at = self.registry.position_of(answer.order)?;
        let key = self.registry.key_at(at)?;
        Some(match answer.kind {
            crate::BookEventKind::Submitted => (
                Event::OrderSubmitted(vike_model::events::OrderSubmitted {
                    order_client_id: key,
                    timestamp: answer.at,
                }),
                None,
            ),
            crate::BookEventKind::Accepted => (
                Event::OrderAccepted(vike_model::events::OrderAccepted {
                    order_client_id: key,
                    // a paper book has no venue: our key already names the order (`OrderRecord::take_book_step`)
                    venue_order_id: None,
                    timestamp: answer.at,
                }),
                None,
            ),
            crate::BookEventKind::Fill(f) => {
                let fill = self.book_fill_event(at, answer.at, &f)?;
                let wrap = if f.full {
                    Event::OrderFilled(vike_model::events::OrderFilled {
                        order_client_id: key,
                        fill: fill.clone(),
                        timestamp: answer.at,
                    })
                } else {
                    Event::OrderPartiallyFilled(vike_model::events::OrderPartiallyFilled {
                        order_client_id: key,
                        fill: fill.clone(),
                        timestamp: answer.at,
                    })
                };
                (Event::Fill(fill), Some(wrap))
            }
        })
    }
}
