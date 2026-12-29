//! The `ExecutionClient` seam: submit, cancel, modify, modify_semantics, poll_events and on_bar.

use std::sync::Arc;
use vike_execution::{BookEventKind, ExecutionClient};
use vike_fills::fill_model::{post_only_would_cross, trailing_seed};

use vike_marketdata::{Bar, BarSides, Symbol};
use vike_model::events::{Event, OrderAccepted, OrderRejected, OrderSubmitted, RejectCause};
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{
    ContractValue, FillMode, OrderKind, OrderRelease, OrderRequest, OrderResting, OrderType,
    TimeInForce,
};
use vike_order_sessions::OrderSessions;

/// A door's answer (`ExecutionClient`'s): a paper book reaches every order it is handed, so only a trigger modify's
/// refusal in the engine's words is an `Err`; every other refusal is an event.
type Sent = Result<(), &'static str>;

use super::combo::RestingCombo;
use super::watched::{BUSY_KIND_LISTS, BUSY_KIND_RESTING, BUSY_QUOTED, BUSY_TERMS};
use super::{
    ExecutionClientPaper, KeptBar, LastBar, OwnFacts, foreign_quote_refusal, paper_contract_value,
};
use crate::refusals::{RefusalPaperOrder, refusal_error};

impl ExecutionClientPaper {
    /// The book's ONE submit, the body of `ExecutionClient::submit` (`PLAIN` false: every order, as ever) and of
    /// `ExecutionClient::submit_born_plain` (`PLAIN` true). A PLAIN request ([`OrderRequest::is_plain`]: held as a
    /// `vike_model::OrderRequestPlain` at the door, and asserted here in a debug build as the gate sent it,
    /// [`OrderRequest::is_plain_sent`]: its grid may have snapped a far limit off the finite numbers, and the full
    /// door rests that order too) carries no term the kind arms read, so that copy holds none of them: the trigger, peg,
    /// attribute and adjustment rules, the auction, combo, release and OUO refusals, the post-only check, the
    /// deadline, the links, the combo book and the trigger arm, and the reduce-only arm unless `REDUCE_ONLY`. What the
    /// BOOK decides stays in both: the halt, the symbol's facts, the quantity, a quote side missing, the closed bars,
    /// the terms and the standing quote. `REDUCE_ONLY` (`ExecutionClient::submit_born_plain_reduce_only`'s copy, `false`
    /// with `PLAIN` off, where the flag is read as ever): the plain order is reduce-only, its caller's word (a debug
    /// build asserts it is the request's), so its copy rests it under the reduce-only law as the full door does, and
    /// the copy of a plain order that is not reduce-only reads no flag. How often: once per order the book is sent.
    fn submit_as<const PLAIN: bool, const REDUCE_ONLY: bool>(
        &mut self,
        request: &OrderRequest,
    ) -> Sent {
        debug_assert!(
            !PLAIN || (request.is_plain_sent() && request.reduce_only == REDUCE_ONLY),
            "the plain door took an order that is not plain, or was told the wrong reduce-only flag"
        );
        // this submit's alone, however it ends
        let keyed = self.submitting.take();
        self.answer(BookEventKind::Submitted, request, || {
            Event::OrderSubmitted(OrderSubmitted {
                order_client_id: request.order_client_id,
                timestamp: request.timestamp,
            })
        });
        // HALT kill-switch, when this book was mounted with one (`with_halt_path`; `None` on every
        // simulation path short-circuits above without a syscall). While the sentinel exists, refuse
        // a submit that OPENS or ADDS risk and synthesize the terminal rejection through the normal
        // event path, so the intent never silently vanishes — the same emitter-split contract a live
        // adapter honours, and checked here BEFORE the combo/contingency arms so a halted mount
        // refuses every shape of opening order identically.
        //
        // ⚠ A REDUCING SUBMIT IS ADMITTED (`vike_risk::trading_status_admits` at
        // `vike_execution::halt::halt_file_status` with no position, shared verbatim with `ExecutionClientActor`
        // and hyperliquid): a halt must never trap an operator in a position, and `OrderIntent::Flatten` mints
        // exactly this shape, so `market-exit` still works on a halted paper mount. Cancel is never gated at
        // all — it does not pass through here.
        if self.halt_engaged()
            && vike_risk::trading_status_admits(
                &vike_execution::halt::halt_file_status(),
                vike_risk::OrderShape::of_submit(request),
                None,
            )
            .is_err()
        {
            self.emit(vike_execution::halt::halt_submit_rejected(
                request.order_client_id,
                request.timestamp,
            ));
            return Ok(());
        }
        // A symbol whose NAME says it is quoted in another fiat currency is refused in words: this
        // book is one dollar ledger with no rate source, so an accepted order would book yen or
        // pounds as dollars at par (decision 0183, items 7 and 13). Same terminal shape as the HALT
        // refusal above, so the intent never silently vanishes. A coin-margined contract whose unit
        // only its instrument row states is refused the same way: this book holds no row
        // (`Self::unit`: an IG epic until the engine states its size). So is an option, or a combo with an option leg, whose commission this
        // book could only charge on the premium (`option_commission_refusal`).
        // The book's own symbol (every order a single book takes) is judged by its facts read once
        // (`own_facts`): an order by its interned symbol (the one `submit_numbered` hands, else the request's), a
        // handle compare. Only a name that is not the book's is trimmed to ask whether it names none. The book's own
        // admitted symbol with no option commission to price and no combo leg (every order a backtest places) is this one
        // test; anything else is asked out of line (`unpriced_refused`).
        let own = match keyed {
            Some(symbol) => symbol == self.key.symbol,
            None => request.symbol == self.key.symbol,
        };
        let unnamed = !own && request.symbol.trim().is_empty();
        let facts = (own || unnamed).then(|| self.own_facts()).flatten();
        let symbol = if unnamed { self.key.symbol } else { request.symbol };
        if (facts.is_none_or(|f| f.priced_by_source) || (!PLAIN && !request.combo_legs.is_empty()))
            && self.unpriced_refused(request, facts, symbol)
        {
            return Ok(());
        }
        // An order with no size to fill (not a finite quantity above zero) is refused in words: it
        // could only rest, then leave the book at its trigger with nothing filled.
        if !(request.qty.is_finite() && request.qty > 0.0) {
            return self.refuse(request, RefusalPaperOrder::QtyNotFinite { qty: request.qty });
        }
        // A TRIGGER kind (stop, stop-limit, take-profit, the three trailing kinds) without the
        // terms it fires on is refused in the shared rule's words
        // (`vike_model::order_terms_refusal`), never rested: the fill law reads its trigger (a
        // trailing kind's trail) with an `expect`, so one without would panic the book at the
        // next bar. A market-to-limit stating a limit price is refused by the same rule, as the
        // lowering would drop that price, and so is a percent trail on a kind that does not trail.
        // A trailing kind this book cannot trail is refused next (`trailing_refusal`). A PEGGED
        // order follows the venue's book, which this book does not hold, so it is refused by name,
        // never lowered to the market order its kind would fall to. Every other kind skips this at
        // one match. An order attribute and a stop's adjustment are judged by their shared rules
        // after it (`vike_model::attributes_refusal`, `vike_model::stop_adjust_refusal`): the lowering
        // drops one on a kind it does not belong to, and the adjustment law moves the stop by it. Every refusal is
        // the record's `error` alone (its gate: the words it renders back to), a shared rule's and this book's own.
        let kind = &request.order_type;
        // The KIND rules, from here to the post-only check: each reads a term a plain order carries none of (its
        // kind is a market or a limit, `Gtc`, with no trail, peg, attribute, adjustment, release, combo leg or
        // link), so the plain copy holds none of them.
        if !PLAIN {
            let typed = |why: vike_model::RefusalOrderTerms| refusal_error(&why);
            let refusal = if kind.is_trigger()
                || *kind == OrderType::MarketToLimit
                || request.trail_percent.is_some()
            {
                vike_model::order_terms_refusal(
                    kind,
                    request.price,
                    request.trigger_price,
                    request.trail,
                    request.limit_offset,
                    request.peg.as_ref(),
                    request.trail_percent,
                )
                .map(typed)
                .or_else(|| self.trailing_refusal(request).map(|why| refusal_error(&why)))
            } else if *kind == OrderType::Pegged {
                Some(refusal_error(&RefusalPaperOrder::Pegged))
            } else {
                None
            }
            // each shared rule is asked only of an order that carries what it judges (it answers `None` to none)
            .or_else(|| {
                request.attributes.as_ref().and_then(|attributes| {
                    vike_model::attributes_refusal(kind, request.time_in_force, Some(attributes))
                        .map(typed)
                })
            })
            .or_else(|| {
                request.adjust.as_ref().and_then(|adjust| {
                    vike_model::stop_adjust_refusal(
                        kind,
                        request.side,
                        request.trigger_price,
                        Some(adjust),
                    )
                    .map(typed)
                })
            });
            if let Some(error) = refusal {
                return self.reject(request, None, error);
            }
            // An AUCTION lifetime takes part in the auction that opens or closes a session, and this
            // book has no session calendar to find one: refused by name, never priced on the next bar
            // (an opening auction's market-to-limit too). A combo with a release is refused too: the
            // combo book fills on fresh marks and holds nothing back, so it would ignore the release.
            // So is a release whose price condition names another symbol, or any venue (a price read on
            // another venue): this book reads its own symbol's price only, and would hold it forever.
            let foreign_condition = request
                .release
                .and_then(|r| r.price)
                .filter(|c| c.venue.is_some() || c.symbol != self.key.symbol);
            if request.time_in_force.is_auction() {
                let tif = request.time_in_force;
                return self.refuse(request, RefusalPaperOrder::AuctionNoCalendar { tif });
            } else if !request.combo_legs.is_empty() && request.release.is_some() {
                return self.refuse(request, RefusalPaperOrder::ComboRelease);
            } else if !request.combo_legs.is_empty()
                && let Some(refusal) = combo_refusal(request)
            {
                return self.refuse(request, RefusalPaperOrder::ComboRefused { refusal });
            } else if let Some(c) = foreign_condition {
                let (read, own) = (c.symbol, self.key.symbol);
                let why = match c.venue {
                    Some(venue) => RefusalPaperOrder::ReleaseReadsOtherVenue { read, venue, own },
                    None => RefusalPaperOrder::ReleaseReadsOtherSymbol { read, own },
                };
                return self.refuse(request, why);
            } else if let Some(why) = self.ouo_combo_refusal(request) {
                return self.refuse(request, why);
            }
            // A COMBO carrying contingency links is REJECTED terminally, not accepted-and-ignored:
            // the OTO-hold check lives in the single-symbol fill pass only (`fill_combos` never
            // consults `contingency.active`, so a "held" combo child would fill immediately) and the
            // expire-cascade sweeps `pending` only. Silently recording the links while enforcing none
            // of them is the one thing this book must never do — the dead-path rule says reject loud.
            // (`Submitted -> Rejected` with no `OrderAccepted`, same shape as the multi-router's
            // no-book arm.) A combo may still act as an OTO PARENT of plain children — the parent
            // itself carries no link fields — and a PLAIN order may OCO-link a combo (enforced in
            // `apply_contingency`).
            if !request.combo_legs.is_empty()
                && (request.parent_order_id.is_some()
                    || !request.linked_order_ids.is_empty()
                    || request.contingency_type.is_some())
            {
                return self.refuse(request, RefusalPaperOrder::ComboNoContingency);
            }
            // A POST-ONLY (maker-only) order is judged ONCE, here, against what the market offered at the
            // last bar: a crossing one is refused and nothing rests (vike-fills' law, shared with the
            // simulator), exactly the answer a venue gives. One with a release is judged at the bar that
            // releases it instead (`on_bar`), against the market it then arrives in. Every other TIF
            // skips this at one enum compare.
            if request.time_in_force == TimeInForce::PostOnly && self.post_only_refused(request) {
                return Ok(());
            }
        }
        // A market order that would meet the current quote now (no parent holds it, no release, the book
        // not held for a close) and whose side that quote does not state is refused at once, never
        // filled at an older quote nor left waiting (the owner, 2026-11-17).
        if *kind == OrderType::Market
            && (PLAIN
                || (request.combo_legs.is_empty()
                    && request.parent_order_id.is_none()
                    && request.release.is_none()))
            && self.quoted()
            && !self.held_for_close
            && self.side_unquoted(request.side)
        {
            let why = RefusalPaperOrder::no_quote_side(request.side, self.key.symbol);
            return self.refuse(request, why);
        }
        self.answer(BookEventKind::Accepted, request, || {
            Event::OrderAccepted(OrderAccepted {
                order_client_id: request.order_client_id,
                // a paper book has no venue: our key already names the order
                venue_order_id: None,
                timestamp: request.timestamp,
            })
        });
        // the number the match names this order by from here on (a plain order's `qid`)
        self.order_n += 1;
        let key = self.order_n;
        // record a TIF deadline for an EXPIRING time-in-force only — `Gtc` (the default) records
        // nothing, so the resting book behaves exactly as it did before. See `expire_due`.
        if !PLAIN && matches!(request.time_in_force, TimeInForce::Gtd | TimeInForce::Day) {
            // its deadline, once: the day it was born on, or its release's (`keep_deadline`)
            self.keep_deadline(key, request, None);
        }
        // record OTO/OCO linkage for a bracket leg — plain orders add nothing, so the fill path
        // stays byte-identical (contingency map empty ⇒ `apply_contingency` is a no-op).
        if !PLAIN
            && (request.parent_order_id.is_some()
                || !request.linked_order_ids.is_empty()
                || request.contingency_type.is_some())
        {
            // a held exit (has a parent) arms on the parent's fill; an entry is active now —
            // the shared resolver's own insert law (`ContingencyBook::insert`).
            self.contingency.insert(
                request.order_client_id,
                request.contingency_type,
                request.parent_order_id,
                request.linked_order_ids.clone(),
            );
            // asked by key once, here; the match reads `held` (a combo carries no links)
            if self.contingency.is_held(request.order_client_id) {
                self.held.push(key);
            }
        }
        // A COMBO (non-empty `combo_legs`) rests in its own book, never in `pending`: its `symbol`
        // is empty until a venue resolves the combo instrument and its `price` is a signed NET, so
        // lowering it to a `OrderResting` would hand the single-symbol fill primitives a limit
        // order on no instrument at a possibly-negative price. Empty legs = not a combo = every
        // pre-existing order, which takes the original path below byte-identically.
        if !PLAIN && !request.combo_legs.is_empty() {
            self.combos.edit(&mut self.busy).push((
                request.order_client_id,
                RestingCombo {
                    side: request.side,
                    qty: request.qty,
                    // `price` carries the SIGNED net limit verbatim (`build_combo`); a market
                    // combo, or one priced by its legs (limits on `legs`), carries `None`.
                    // Neither is clamped or absolute-valued here.
                    net_limit: request.price,
                    legs: request.combo_legs.clone(),
                    placed_after: self.closed_through,
                    taken: request.timestamp,
                    // the core says the next bars' close before it hands them (`moment_close`)
                    moment_close: None,
                },
            ));
        } else {
            // pushed as `from_request` returns it, then patched in the book's slot, not in this frame; a plain order
            // by its own lowering, which dispatches on no kind (`OrderResting::from_request_plain`)
            let resting = if PLAIN {
                // the request `submit_born_plain` took held plain: this body, the full door's too, holds it untyped
                OrderResting::from_request_plain(vike_model::OrderRequestPlain::promise(request))
            } else {
                OrderResting::from_request(request)
            };
            let order = self.pending.edit(&mut self.busy).push_mut(resting);
            order.qid = key;
            // accepted here as the core accepts it: its law is read at the fill (`judge`, the position it reduces),
            // and it tells an order-list entry from an exit inside one bar (`ContingencyKeyBook::is_list_entry`); a
            // plain order's copy reads the flag only where its caller said it is reduce-only (`REDUCE_ONLY`)
            if !PLAIN || REDUCE_ONLY {
                order.reduce_only = request.reduce_only;
                if request.reduce_only {
                    self.reduce_only_rests = true;
                    self.lone_pass_max = 0;
                }
            }
            if !PLAIN {
                // an order of a kind sends the bar's pass the kind way from here on (`BUSY_KIND_RESTING`)
                if !matches!(order.kind, OrderKind::Market | OrderKind::Limit) {
                    self.busy |= BUSY_KIND_RESTING;
                }
            }
            // submitted after bars the core said closed (`bars_closed`): it takes part in no event stamped before
            // them, the bar that opened before them included (the moments spec's §3.8). The order's own release is
            // the deferral every fill lane reads (`OrderResting::is_held`); one it already states keeps the later
            // instant and its price condition (a plain order states none). Only the RESTING order carries it: the
            // request's release, which defers a post-only check and anchors a day, stays the sender's.
            if self.closed_through > i64::MIN {
                let own = if PLAIN { None } else { order.release };
                let at = own.map_or(self.closed_through, |r| r.at.max(self.closed_through));
                order.release = Some(OrderRelease { at, price: own.and_then(|r| r.price) });
            }
            // the core's clock as the book took it (its stamp): a bar handed later that closed before it takes no part
            // in it (`hold_taken_after_close`)
            self.ids.push((key, request.order_client_id, self.numbering, request.timestamp));
            self.taken_last = self.taken_last.max(request.timestamp);
            if !PLAIN && request.time_in_force == TimeInForce::PostOnly && request.release.is_some()
            {
                self.post_only_at_release.edit(&mut self.busy).push(key);
            }
            // A TRIGGER kind never meets the standing quote at its submit, nor the close of the bar a
            // `fill = "close"` strategy placed it on (`close_waits`): the core judges its arm from the next
            // price, never at the arm, so a stop the price is already past meets the next quote (R22). A
            // market or limit order pays this one test, as it paid the trailing test it replaces (F0).
            if !PLAIN && kind.is_trigger() {
                if kind.is_trailing() {
                    // it trails from the last price by the core's law (`trailing_seed`; `trailing_refusal`
                    // refused one with no price above 0); one with an activation is armed by that price only
                    // once it has reached the level, else not yet (`None`)
                    let last = self.trail_from(request.side);
                    if let Some(order) = self.pending.edit(&mut self.busy).last_mut() {
                        order.extreme = trailing_seed(order.side, last, order.activation);
                    }
                }
                if self.held_for_close {
                    self.close_waits.push(key);
                }
                // the opt-in exchange models' word on it (`client/models.rs`: in flight, a quote)
                if self.terms.is_some() {
                    self.terms_submitted(key, request);
                }
                return Ok(());
            }
            // a book given opt-in terms takes their door (`client/models.rs`'s `submit_with_terms`): their word on it,
            // then this meet by the book options' law where they are on, so the plain book's meet below carries none
            if self.terms.is_some() {
                self.submit_with_terms(key, request);
                return Ok(());
            }
            // A book the venue's quotes reach meets a new order at the standing quote, as the venue does
            // (decision 0285's amendment of 2026-11-16): a market order fills now, a buy at the ask and a
            // sell at the bid, and a limit the quote is already through fills there, stamped no earlier
            // than the order. Not while no quote has come since the last bar: the order a strategy places
            // on a bar waits for the next bar's first quote (`on_tick_quote_key`), and a series no quote reaches
            // fills on its bars as before. Nor while the core holds the book for a `fill = "close"`
            // strategy's bar orders (`hold_for_close`): `fill_at_close` fills them at their bar's close
            // next, whatever quote came after that bar. A combo never meets it (it rests in its own book).
            if self.quoted()
                && !self.held_for_close
                && let Some((bid, ask, at)) = self.quote
            {
                let at = at.max(request.timestamp);
                let order = [key];
                match (bid, ask) {
                    (Some(bid), Some(ask)) => {
                        let arrival = self.last_taker();
                        self.judge_at(bid, ask, at, arrival, Some(&order), FillMode::Tick);
                    }
                    _ => self.meet_one_sided(bid, ask, at, Some(&order)),
                }
            }
        }
        Ok(())
    }
}

impl ExecutionClient for ExecutionClientPaper {
    type Sessions = OrderSessions;

    fn submit(&mut self, request: &OrderRequest, _sessions: &Arc<OrderSessions>) -> Sent {
        self.submit_as::<false, false>(request)
    }

    /// [`ExecutionClient::cancel_numbered`] of an order by its key alone, sent for no cause the book is told:
    /// `user`.
    fn cancel(
        &mut self,
        key: OrderIdKey,
        sessions: &Arc<OrderSessions>,
        intent: vike_model::OrderCancelIntent,
    ) -> Sent {
        self.cancel_numbered(key, sessions, None, intent, vike_model::events::CancelCause::User)
    }

    /// The one cancel door. A resting order the core numbered is taken out by its number, and its `OrderCanceled`
    /// names it by it; any other (a combo, an order its submit gave no number) by its key: every resting order keyed
    /// `key`, a resting combo as ONE order (all legs at once: it never half-cancels). The `OrderCanceled` states
    /// `cause`, the cause the cancel was sent for (decision 0339).
    fn cancel_numbered(
        &mut self,
        key: OrderIdKey,
        _sessions: &Arc<OrderSessions>,
        order: Option<vike_execution::OrderCoreId>,
        _intent: vike_model::OrderCancelIntent,
        cause: vike_model::events::CancelCause,
    ) -> Sent {
        // sent on the quote clock under the opt-in latency gate, it waits in flight (`client/latency.rs`)
        if self.terms.is_some() && self.hold_cancel(key, order, cause) {
            return Ok(());
        }
        if let Some((o, key)) = order.and_then(|o| Some((o, self.unrest_numbered(o)?))) {
            self.end_canceled(key, true, Some(o), cause);
            return Ok(());
        }
        // by its key from here on, the gate asked again by the key alone when the number found nothing
        if order.is_some() && self.terms.is_some() && self.hold_cancel(key, None, cause) {
            return Ok(());
        }
        let rested = self.unrest(key);
        let combos = self.combos.len();
        if let Some(held) = self.combos.edit_held(&mut self.busy) {
            held.retain(|(resting, _)| *resting != key);
        }
        let combo = self.combos.len() != combos;
        self.end_canceled(key, rested.is_some() || combo, rested.flatten(), cause);
        Ok(())
    }

    /// Each order by [`ExecutionClient::cancel_numbered`], in order: what the default batch does by key.
    fn cancel_batch_numbered(
        &mut self,
        keys: &[OrderIdKey],
        sessions: &Arc<OrderSessions>,
        orders: &[Option<vike_execution::OrderCoreId>],
        intent: vike_model::OrderCancelIntent,
        cause: vike_model::events::CancelCause,
    ) -> Sent {
        for (at, &key) in keys.iter().enumerate() {
            self.cancel_numbered(key, sessions, orders.get(at).copied().flatten(), intent, cause)?;
        }
        Ok(())
    }

    /// Modify a resting order in place (RUST-NATIVE; no Python twin — `sim_exchange.py` has no
    /// modify). Updates the resting `OrderResting`'s size and the price the FSM moves (a stop's
    /// trigger, every other kind's limit; a stop-limit's or take-profit's trigger never moves here)
    /// and emits `OrderModified`; the fill on the next bar then uses the new terms. No-op if the
    /// order already filled/canceled (it is no longer in `pending`). An untriggered trailing order
    /// has no price, so a modify naming one is refused whole (`vike_execution::execution_engine::TRAILING_MODIFY_REASON`); its size
    /// alone moves. So is an adjustable stop's (`vike_execution::execution_engine::ADJUSTABLE_MODIFY_REASON`),
    /// whose price its adjustment may already have made its target's.
    ///
    /// ⚠ **`resting.size = q` MAKES THE MODIFY'S QTY THE ORDER'S REMAINING SIZE**, which is neither
    /// venue convention — see [`ExecutionClient::modify_semantics`] below and
    /// `vike_venues::ModifySemantics`. Whatever executed before the modify is not deducted from `q`
    /// here and `OrderResting` carries no execution history at all, so `q` is exactly what the next
    /// `on_bar` will fill. This is what the declaration on this client must keep saying.
    ///
    /// ⚠ **HALT BLOCKS A MODIFY OUTRIGHT — there is no reducing exemption here, unlike
    /// [`ExecutionClient::submit`].** A modify can add size or chase price, and "does this reduce?"
    /// cannot be inferred from the request: `order.reduce_only` describes the ORIGINAL order, and
    /// `new_qty` is neither reliably a delta nor reliably a remainder (see [`Self::modify_semantics`]
    /// — this book's own answer is `InPlaceRemaining`, and the venues disagree). So the exit path
    /// under a halt is CANCEL, which is never gated, and never modify.
    ///
    /// This arm exists because the arm in [`ExecutionClient::submit`] did and this one did not, and
    /// a paper mount that refused new risk while still admitting a modify that ADDS it is not the
    /// same kill switch a live venue has. `crates/vike-bridge-core/src/exec_actor.rs`'s `modify` is
    /// the copy this mirrors.
    ///
    /// ⚠ **It mirrored it down to the SILENCE, and that is what changed.** Both returned with no
    /// event at all, so a halted modify was byte-indistinguishable from one the adapter had lost —
    /// `docs/ops/kill-switches.md`'s gap 5, open on three clients of four. All four now emit the
    /// same NON-terminal [`Event::OrderModifyRejected`] carrying
    /// [`vike_execution::halt::HALT_REJECT_REASON`]. Non-terminal is load-bearing: the FSM maps it back
    /// to MODIFIABLE (`vike_model::OrderRecord`), so the resting order still keeps its terms and the
    /// VERDICT — a modify is refused outright, with no reducing exemption on any client — is
    /// untouched. The fix landed for all three at once for the reason this doc already gave: the
    /// whole point of the arm is that paper and live agree.
    fn modify(
        &mut self,
        order: &OrderRequest,
        _sessions: &Arc<OrderSessions>,
        new_qty: Option<f64>,
        new_price: Option<f64>,
    ) -> Sent {
        self.modify_resting(order, None, new_qty, new_price);
        Ok(())
    }

    /// [`ExecutionClient::modify`] of the order the core numbered `number`: found by the number and answered by it.
    fn modify_numbered(
        &mut self,
        order: &OrderRequest,
        _sessions: &Arc<OrderSessions>,
        number: Option<vike_execution::OrderCoreId>,
        new_qty: Option<f64>,
        new_price: Option<f64>,
    ) -> Sent {
        self.modify_resting(order, number, new_qty, new_price);
        Ok(())
    }

    /// [`ExecutionClient::modify_numbered_in_place`]: the move [`Self::modify_numbered`] makes, with no answer, where it
    /// would make it and answer nothing else (`ExecutionClientPaper::modify_in_place`).
    fn modify_numbered_in_place(
        &mut self,
        order: &OrderRequest,
        number: vike_execution::OrderCoreId,
        new_qty: Option<f64>,
        new_price: Option<f64>,
    ) -> bool {
        self.modify_in_place(order, number, new_qty, new_price)
    }

    /// [`ExecutionClient::modify_trigger`] of the order the core numbered `number`: found by the number and answered
    /// by it.
    fn modify_trigger_numbered(
        &mut self,
        order: &OrderRequest,
        _sessions: &Arc<OrderSessions>,
        number: Option<vike_execution::OrderCoreId>,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger_price: f64,
    ) -> Result<(), &'static str> {
        self.modify_trigger_resting(order, number, new_qty, new_price, new_trigger_price)
    }

    /// Move a resting order's TRIGGER in place, beside its size and limit, exactly where the FSM
    /// moves them (`vike_model::modified_prices`: an untriggered stop-limit's or take-profit's
    /// trigger in `price` and its limit in `limit`; a stop's one price is its trigger, so
    /// `new_price` is not read), and say so with `OrderModified { new_trigger_price }`. An order
    /// whose trigger has fired rests as the plain `Limit` it released, and every other kind has no
    /// trigger: refused in the engine's words (`TRIGGER_MODIFY_NO_TRIGGER_REASON`), nothing moved; a
    /// trailing kind in its trailing words, and an adjustable stop in `ADJUSTABLE_MODIFY_REASON`.
    /// HALT blocks it as it blocks [`ExecutionClient::modify`], with the same event; an order no
    /// longer resting is a no-op, as there.
    fn modify_trigger(
        &mut self,
        order: &OrderRequest,
        _sessions: &Arc<OrderSessions>,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger_price: f64,
    ) -> Sent {
        self.modify_trigger_resting(order, None, new_qty, new_price, new_trigger_price)
    }

    /// ⚠ **THE PAPER BOOK IS NOT THE VENUE IT IS MOUNTED UNDER.** `vike_tradehub_core::make_engine` builds
    /// the `Engine` with the REAL venue string even when the mount fell back to this client
    /// (a `paper` ceiling, a bridge's `VenueAdapterExecutionOutcome::NotRunning`, or a venue this build does not compile),
    /// and `vike_tradehub_core::build_paper_strategy_core_with` does the same with its profile's venue — so without this declaration a paper mount on binance/okx/bybit would have its modifies
    /// judged under `vike_venues::ModifySemantics::InPlaceTotal`, i.e. the gate would assume
    /// `q − filled_qty` can still execute while [`ExecutionClientPaper::modify`] above puts the whole
    /// `q` back on the book. That under-states projected exposure and under-charges margin, in the
    /// crate whose whole job is that "backtest == paper == live" is checkable.
    ///
    /// It is inert TODAY only by accident — a partially filled paper order leaves `pending` and
    /// never re-rests, so `modify` finds nothing and no modify of a partially filled order exists to
    /// mis-judge. Accidents are not gates, and this crate is the wrong place to keep one.
    fn modify_semantics(&self) -> Option<vike_venues::ModifySemantics> {
        Some(vike_venues::ModifySemantics::InPlaceRemaining)
    }

    /// The book's events, in order. A typed answer ([`ExecutionClientPaper::answering_typed`]) has no event here: a
    /// typed book is drained by [`Self::poll_numbered`], the core's pump, and a typed answer met here is skipped.
    fn poll_events(&mut self) -> Option<Event> {
        loop {
            match self.events.pop_front()? {
                vike_execution::Polled::Event(event, _) => return Some(event),
                vike_execution::Polled::Book(answer) => {
                    debug_assert!(false, "a typed answer polled as an event: {answer:?}");
                }
            }
        }
    }

    /// Every event of `request` this submit emits names it by `order`, and so does every fill of it while it rests;
    /// `symbol` (its interned symbol) tells the submit whether it is the book's own.
    fn submit_numbered(
        &mut self,
        request: &OrderRequest,
        sessions: &Arc<OrderSessions>,
        order: Option<vike_execution::OrderCoreId>,
        symbol: Symbol,
    ) -> Sent {
        self.numbering = order;
        self.submitting = Some(symbol);
        let sent = self.submit(request, sessions);
        self.numbering = None;
        sent
    }

    /// [`Self::submit_numbered`] with the submit's typed `Submitted` and `Accepted` handed back, the last one returned,
    /// instead of queued (plan D's C2); every other answer is queued as ever, and a book that does not answer typed
    /// queues all and returns `None`.
    fn submit_born(
        &mut self,
        request: &OrderRequest,
        sessions: &Arc<OrderSessions>,
        order: vike_execution::OrderCoreId,
        symbol: Symbol,
    ) -> Result<Option<vike_model::LifecycleStep>, &'static str> {
        self.born = Some(None);
        let sent = self.submit_numbered(request, sessions, Some(order), symbol);
        let last = self.born.take().flatten();
        sent.map(|()| last)
    }

    /// [`Self::submit_born`] of an order held PLAIN (`vike_model::OrderRequestPlain`): the same answers through the
    /// same doors, by the copy of the submit that holds no kind arm ([`ExecutionClientPaper::submit_as`]). How often:
    /// once per plain order a history core's drain sends.
    fn submit_born_plain(
        &mut self,
        request: vike_model::OrderRequestPlain<&OrderRequest>,
        _sessions: &Arc<OrderSessions>,
        order: vike_execution::OrderCoreId,
        symbol: Symbol,
    ) -> Result<Option<vike_model::LifecycleStep>, &'static str> {
        self.born = Some(None);
        self.numbering = Some(order);
        self.submitting = Some(symbol);
        let sent = self.submit_as::<true, false>(request.into_inner());
        self.numbering = None;
        let last = self.born.take().flatten();
        sent.map(|()| last)
    }

    /// [`Self::submit_born_plain`] of a plain order that is reduce-only (the core's plain market close): the copy of
    /// the submit that holds no kind arm but the reduce-only one, so it rests under the reduce-only law as the full
    /// door rests it. How often: once per plain reduce-only order a history core's drain sends.
    fn submit_born_plain_reduce_only(
        &mut self,
        request: vike_model::OrderRequestPlain<&OrderRequest>,
        _sessions: &Arc<OrderSessions>,
        order: vike_execution::OrderCoreId,
        symbol: Symbol,
    ) -> Result<Option<vike_model::LifecycleStep>, &'static str> {
        self.born = Some(None);
        self.numbering = Some(order);
        self.submitting = Some(symbol);
        let sent = self.submit_as::<true, true>(request.into_inner());
        self.numbering = None;
        let last = self.born.take().flatten();
        sent.map(|()| last)
    }

    fn poll_numbered(&mut self) -> Option<vike_execution::Polled> {
        self.events.pop_front()
    }

    /// Exactly whether [`Self::poll_events`] would return an event: the book's queue holds one.
    fn has_events(&self) -> bool {
        !self.events.is_empty()
    }

    /// `true`: every fill this book emits (`emit_fill`, `emit_combo_fills`, each pushing the bare fill and its wrap
    /// once, or a typed book's one `BookFill` whose id the engine writes from it) carries the id `next_trade_id` just
    /// minted, `paper-<order client id>-<n>`, with `n` this book's own counter (`fill_n`: zero at construction, only
    /// ever incremented), so no two of its fills share an id.
    fn mints_unique_trade_ids(&self) -> bool {
        true
    }

    /// The engine stated `symbol`'s unit from the venue's facts: kept for a symbol whose NAME fixes none, so the
    /// book takes its orders and values them, and their commissions, at it (`Self::unit`). A symbol its name values keeps
    /// the name's, and so does a coin-settled option (`vike_catalog::is_coin_settled_option`), refused for its coin
    /// premium, not for its unit.
    fn on_contract_value(&mut self, symbol: Symbol, value: ContractValue) {
        if !vike_catalog::is_coin_settled_option(self.venue.word(), &symbol)
            && paper_contract_value(self.venue, symbol).is_err()
        {
            // only the book's own symbol is stated (the engine states its mounted symbol, the multi-book routes
            // to the symbol's own book), and only its unit is read
            if symbol == self.key.symbol {
                self.stated_unit = Some(value);
            }
            // a stated unit is read again at the next submit, and at a combo leg's next fill
            self.own_facts = None;
            self.leg_units.clear();
        }
    }

    /// The engine's position in this book's own symbol, at a restore, becomes the book's: its reduce-only law and its
    /// bracket cap read it (decision 0237's amendment of 2026-12-09), on the lot the book holds (`0.0`: none yet, as it
    /// stands). Another symbol's is not this book's.
    fn on_position(&mut self, symbol: Symbol, size: f64) {
        if symbol == self.key.symbol {
            self.position = vike_model::position_on_lot(size, Some(self.lot));
        }
    }

    /// The engine's lot of this book's own symbol becomes the book's: its position is put on it now (a restored one,
    /// or a sum made before the book knew it) and at each fill after (`emit_fill`), as the account's is. The engine says
    /// it where it changes (its assembly, an admission, a release, the boot restore), never per order or per fill.
    /// Another symbol's is not this book's.
    fn on_lot(&mut self, symbol: Symbol, lot: f64) {
        if symbol == self.key.symbol && lot != self.lot {
            self.lot = lot;
            self.position = vike_model::position_on_lot(self.position, Some(lot));
        }
    }

    /// The engine's rate of this book's own symbol: a schedule whose money amount is the account's is written in
    /// quote money at it (`state_commission_in_quote`, cold). The engine says it where the rate changes, never per
    /// order or per fill. Another symbol's is not this book's.
    fn on_quote_rate(&mut self, symbol: Symbol, rate: f64) {
        if symbol == self.key.symbol {
            self.state_commission_in_quote(rate);
        }
    }

    /// A journaled resting order rests again at the boot (decision 0127's amendment of 2026-12-09): `restore.rs`'s
    /// `rest_journaled`, out of this file (its module doc says why).
    fn rest_restored(
        &mut self,
        rec: &vike_model::OrderRecord,
        mark: Option<f64>,
        last_fill_n: u64,
    ) -> bool {
        self.rest_journaled(rec, mark, last_fill_n)
    }

    /// The engine's `fill_pending` twin over the resting book, on a bar with no quote sides.
    fn on_bar(&mut self, bar: &Bar) {
        self.on_bar_sides(bar, None);
    }

    /// The engine's `fill_pending` twin over the resting book. With `sides` (a bar folded from
    /// quotes) every order is judged on its side's path, a buy on the ask's and a sell on the bid's
    /// (`vike_fills::fill_model::side_bar`, owner 2026-11-16), and so are the post-only reference and
    /// the price a trailing order trails from; `None` is `bar` itself, the r7 path byte for byte.
    /// `bar` stays the clock, a release's price condition and the path the bracket resolution orders
    /// several fills of one bar by.
    ///
    /// Where QUOTES judged the book through the bar's window (`on_tick_quote_key`, decision 0285's amendment of
    /// 2026-11-16) they were the clock: the bar judges no order then (its path holds prices from before
    /// an order placed inside it) and keeps their post-only reference, and only its close, its combo
    /// marks and the deadlines move. A series no quote reaches fills on its bars exactly as before.
    ///
    /// An IDLE book's own bar with no sides and no quote since the bar before judges nothing and marks nothing: the
    /// book keeps its prices (`KeptBar`) and the two references are made from them where they are read
    /// ([`ExecutionClientPaper::keep_idle_bar`]). Every other bar is [`ExecutionClientPaper::on_bar_eager`]'s, out of
    /// line, so the idle bar (most of a backtest's) carries none of its frame.
    fn on_bar_sides(&mut self, bar: &Bar, sides: Option<&BarSides>) {
        // whether this bar is this book's own symbol: the one whose bar judges the resting orders, the
        // one price a release's condition reads here, the one a trailing order submitted after it trails
        // from, the one a post-only order is judged against, and the one whose quotes are the clock (its
        // bar ends their window; another symbol's bar leaves them standing)
        let own_bar = bar.symbol.is_none_or(|s| s == self.key.symbol);
        if !self.keep_idle_bar(bar, sides, own_bar) {
            self.on_bar_eager(bar, sides, own_bar);
        }
    }

    /// One QUOTE of `symbol` (decision 0285's amendment of 2026-11-16): the book's clock wherever the
    /// node folds the venue's quotes. Every resting order is judged on it at once, by the bar laws on a
    /// bar of one price per side (a buy at the ask, a sell at the bid; a limit at its level, a stop at
    /// the side that touched it: `vike_fills::fill_model::side_bar`, `FillModelTick`'s quote rule), and
    /// a fill is stamped with the quote's time. Another symbol's quote judges nothing. A quote that
    /// states one side or none (a side that is not a finite price above zero) is the current market
    /// too: an order meets it only on the side it needs, and a market order whose side it does not
    /// state is refused (`meet_one_sided`). Combos keep the bar clock (`fill_combos`).
    ///
    /// The book's one quote door: `symbol` is the handle the core's tick row holds, matched with this book's own by
    /// handle, which equals another exactly when their texts do; an empty name reaches every book.
    fn on_tick_quote_key(&mut self, symbol: Symbol, bid: f64, ask: f64, timestamp: i64) {
        if symbol != self.key.symbol && !symbol.as_str().is_empty() {
            return;
        }
        self.quote_now(bid, ask, timestamp);
    }

    /// One TRADE PRINT of `symbol`: the market context a quote fill's impact charge measures
    /// (`client/slippage.rs`), matched by handle as [`Self::on_tick_quote_key`] matches. A plain book judges no order on
    /// it; one with its book options on judges every resting order on it by the tick law first
    /// (`client/book_fill.rs`'s `trade_now`), so a fill on the print is never charged against the print itself.
    /// Nothing without terms, so a book given none reads one pointer.
    fn on_tick_trade_key(&mut self, symbol: Symbol, price: f64, size: f64, timestamp: i64) {
        if symbol != self.key.symbol && !symbol.as_str().is_empty() {
            return;
        }
        let Some(terms) = self.terms.as_ref() else { return };
        let (impact, book) = (terms.impact.is_some(), terms.book.is_some());
        if book {
            self.trade_now(price, size, timestamp);
        }
        if impact {
            self.keep_print_for_impact(self.key.symbol, price, size);
        }
    }

    /// Whether the book options are on (`client/book_fill.rs`): the core asks once, never per book.
    fn takes_l2_books(&self) -> bool {
        self.book_options()
    }

    /// One L2 BOOK of `symbol`, matched by handle as [`Self::on_tick_quote_key`] matches: kept, with the queue estimates it
    /// moves, by a book whose book options are on (`client/book_fill.rs`'s `keep_book`). It judges no order.
    fn on_l2_book(&mut self, symbol: Symbol, book: &Arc<vike_marketdata::L2Book>) {
        if symbol != self.key.symbol && !symbol.as_str().is_empty() {
            return;
        }
        if self.book_options() {
            self.keep_book(book);
        }
    }

    /// Whether the book was given an in-bar rule that reads the core's facts (`with_in_bar`): the core asks once, never
    /// per order.
    fn wants_in_bar_facts(&self) -> bool {
        self.terms.as_ref().is_some_and(|t| t.in_bar.is_some())
    }

    /// The facts of the order the core submits next, kept until that submit claims them (`client/in_bar.rs`). A single
    /// book's orders are all its own, so the symbol is not read.
    fn in_bar_facts(
        &mut self,
        _symbol: Symbol,
        order: OrderIdKey,
        facts: vike_model::InBarOrderFacts,
    ) {
        self.in_bar_told(order, facts);
    }

    /// The orders keyed `keys`, judged at the CLOSE of the last bar of this book's symbol
    /// (each side's close where the bar carried quote sides, else the bar's: `LastBar::close`) and stamped
    /// with that bar's END, its window's start (`LastBar::window_start`) plus `bar_width_ms`: what a
    /// `fill = "close"` strategy placed on that bar fills at, the backtest's `InBarRules::fill_at_close`.
    /// A venue candle is stamped at its window's start and a synthesizer's bar at its end; their sides
    /// state the start either way, so both fill at the end. Every other resting order is left as it
    /// is. Nothing before the first bar.
    fn fill_at_close(&mut self, keys: &[OrderIdKey], bar_width_ms: i64) {
        if keys.is_empty() {
            return;
        }
        let qids: Vec<u64> = self.ids.iter().filter(|e| keys.contains(&e.1)).map(|e| e.0).collect();
        self.fill_keys_at_close(&qids, bar_width_ms);
    }

    /// [`ExecutionClient::fill_at_close`] of the orders the core numbered `orders`, found by their numbers.
    fn fill_at_close_numbered(
        &mut self,
        orders: &[vike_execution::OrderCoreId],
        bar_width_ms: i64,
    ) {
        if orders.is_empty() {
            return;
        }
        let keys: Vec<u64> = self
            .ids
            .iter()
            .filter(|e| e.2.is_some_and(|n| orders.contains(&n)))
            .map(|e| e.0)
            .collect();
        self.fill_keys_at_close(&keys, bar_width_ms);
    }

    /// The orders keyed `keys`, judged at the OPEN of the last bar of this book's symbol (each side's open
    /// where the bar carried quote sides, else the bar's: `LastBar::open`) and stamped with that bar's window start
    /// (`LastBar::window_start`): a rebalance's increases released once its reductions filled at that open, the
    /// simulator's release at the step's open (spec §3.4). Every other resting order is left as it is. Nothing before
    /// the first bar; on the quote clock the named orders met the standing quote at their submit, so none rests.
    fn fill_at_open(&mut self, named: &[OrderIdKey]) {
        if named.is_empty() {
            return;
        }
        let Some(LastBar { open: (buy, sell), window_start: start, .. }) = self.last_bar() else {
            return;
        };
        let keys: Vec<u64> =
            self.ids.iter().filter(|e| named.contains(&e.1)).map(|e| e.0).collect();
        // the core names them to meet that open on purpose: the deferral `bars_closed` gave them at their submit (a
        // release AT the closed instant, no price condition; the core names only what it placed since that instant was
        // said) would hold them past it, so it is taken off. Any other release stays: the take law's hold of an order
        // taken after that bar closed is one past a bar's stamp (`hold_taken_after_close`), never a closed instant
        let closed = self.closed_through;
        for order in self.pending.edit(&mut self.busy).iter_mut().filter(|o| keys.contains(&o.qid))
        {
            if order.release.is_some_and(|r| r.price.is_none() && r.at == closed) {
                order.release = None;
            }
        }
        let arrival = self.last_taker();
        self.judge_at(sell, buy, start, arrival, Some(&keys), FillMode::NextOpen);
    }

    /// While `hold` is set, `submit` leaves a new order resting for `fill_at_close` (the trait's doc).
    fn hold_for_close(&mut self, hold: bool) {
        self.held_for_close = hold;
    }

    fn bars_closed(&mut self, close_ms: i64) {
        self.closed_through = self.closed_through.max(close_ms);
    }

    /// Every resting combo clocked by `close_ms` (`RestingCombo::moment_close`); nothing on a book that rests none.
    fn moment_close(&mut self, close_ms: i64) {
        for (_, combo) in self.combos.edit_held(&mut self.busy).into_iter().flatten() {
            combo.moment_close = Some(close_ms);
        }
    }

    fn share_order_sessions(&mut self, sessions: &Arc<OrderSessions>) {
        self.sessions = Arc::clone(sessions);
    }
}

impl ExecutionClientPaper {
    /// `on_bar_sides`' IDLE bar (its doc), `own_bar` whether `bar` is this book's own symbol's: nothing resting, no
    /// held post-only order, no combo or leg mark, no deadline, no term the bars work by (the facts of the book's money
    /// are none), no quote sides and no quote window to close (`quoted` already false), where the eager branch would
    /// only write the two references. Such a bar's prices are
    /// kept and the answer is `true`; any other bar is left untouched (`false`) for [`Self::on_bar_eager`]. It calls
    /// nothing and queues no event, so a caller holds it in line (`ExecutionClientPaperMulti`'s `on_bar_sides_at` too).
    /// A book whose idle word (`busy`) says idle reads that one byte; a stale one asks the seven tests once
    /// ([`Self::settle_idle`]). `#[inline]`: held in line in its callers' codegen units whatever rustc merges (the
    /// multi book's `on_bar_sides_at` is in another).
    #[inline]
    pub(crate) fn keep_idle_bar(
        &mut self,
        bar: &Bar,
        sides: Option<&BarSides>,
        own_bar: bool,
    ) -> bool {
        let idle = own_bar && sides.is_none() && (self.busy == 0 || self.settle_idle());
        // the word's law (`client/watched.rs`), checked on every bar of every debug run
        debug_assert!(
            self.busy != 0 || self.lists_idle(),
            "the idle word says idle while the book holds something"
        );
        if idle {
            self.kept = Some(KeptBar::of(bar));
            // the taker is the kept bar's until a quote writes its own (`Self::last_taker`)
            self.last_taker = None;
        }
        idle
    }

    /// The idle bar's seven tests, the truth the idle word (`busy`) stands for: no quote since the last own bar,
    /// nothing resting, no held post-only order, no combo or leg mark, no deadline and no term the bars work by. The
    /// four kind lists are read only while their bit says one may hold something (`BUSY_KIND_LISTS`); while it is
    /// clear the bit is their answer, held to the lists themselves on every debug run. A term is its bit
    /// (`BUSY_TERMS`), held on every debug run to the terms the book was given by name (`Self::armed_terms`).
    #[inline]
    fn lists_idle(&self) -> bool {
        let kinds = self.busy & BUSY_KIND_LISTS != 0;
        debug_assert!(
            kinds || self.kind_lists_empty(),
            "the kind bit says empty while a kind list holds something"
        );
        let terms = self.busy & BUSY_TERMS != 0;
        debug_assert!(
            terms || self.armed_terms().is_empty(),
            "the terms bit says none while the book holds a term its bars work by"
        );
        !self.quoted() && self.pending.is_empty() && (!kinds || self.kind_lists_empty()) && !terms
    }

    /// The four lists only a rare order kind fills, all empty: no held post-only order, no combo or leg mark and no
    /// deadline. What a clear `BUSY_KIND_LISTS` stands for. How often: once per settle of a book whose bit is set,
    /// once per bar of the kind body (`on_bar_with_kind_lists`), and at the bar doors of a debug build.
    #[inline]
    pub(super) fn kind_lists_empty(&self) -> bool {
        self.post_only_at_release.is_empty()
            && self.combos.is_empty()
            && self.leg_marks.is_empty()
            && self.expiry.is_empty()
    }

    /// A stale idle word asks [`Self::lists_idle`]; when the book is idle the word becomes `0`, the ONE place it does,
    /// and the answer is `true`.
    #[inline]
    fn settle_idle(&mut self) -> bool {
        let idle = self.lists_idle();
        if idle {
            self.busy = 0;
        }
        idle
    }

    /// Whether a quote judged the book since its last own bar (the idle word's `BUSY_QUOTED`, the `busy` field's doc).
    #[inline]
    pub(super) fn quoted(&self) -> bool {
        self.busy & BUSY_QUOTED != 0
    }

    /// Why an OUO link between a plain order and a COMBO cannot rest here, or `None`: this book never
    /// resizes a combo (`apply_contingency` reduces `pending` only, and a combo counts combo units),
    /// so the link would never be enforced. Either side is refused, whichever arrives second: an OUO
    /// order linking a resting combo, or a combo a resting OUO order links.
    ///
    /// `#[inline]`: a plain order (no combo, no OUO link) is one test in the caller's frame.
    #[inline]
    fn ouo_combo_refusal(&self, request: &OrderRequest) -> Option<RefusalPaperOrder> {
        if request.combo_legs.is_empty()
            && request.contingency_type != Some(vike_model::ContingencyType::Ouo)
        {
            return None;
        }
        self.ouo_combo_link_refusal(request)
    }

    /// [`Self::ouo_combo_refusal`] of a combo or an OUO order.
    #[cold]
    #[inline(never)]
    fn ouo_combo_link_refusal(&self, request: &OrderRequest) -> Option<RefusalPaperOrder> {
        let ouo = Some(vike_model::ContingencyType::Ouo);
        let order_client_id = request.order_client_id;
        let other = if request.combo_legs.is_empty() {
            if request.contingency_type != ouo {
                return None;
            }
            let mut linked = request.linked_order_ids.iter().copied();
            linked.find(|id| self.combos.iter().any(|(c, _)| c == id))?
        } else {
            if self.contingency.is_empty() {
                return None;
            }
            let mut legs = self.contingency.snapshot().into_iter();
            legs.find(|leg| leg.kind == ouo && leg.linked.contains(&order_client_id))?
                .order_client_id
        };
        let (order, other) = (self.sessions.render(order_client_id), self.sessions.render(other));
        Some(RefusalPaperOrder::OuoComboLink { order: Box::new(order), other: Box::new(other) })
    }

    /// `submit`'s refusal of a symbol this one-dollar book cannot price or charge (the comment there), emitted, and
    /// `true`; `false` when the order may go on. `facts` are the book's own symbol's ([`Self::own_facts`]), `None`
    /// for another symbol and while the book's own is refused. Out of line: `submit` asks only an order its own
    /// facts do not settle (another symbol, an option commission its source must price, a combo's legs).
    #[cold]
    #[inline(never)]
    fn unpriced_refused(
        &mut self,
        request: &OrderRequest,
        facts: Option<OwnFacts>,
        symbol: Symbol,
    ) -> bool {
        let refusal = match facts {
            Some(_) => None,
            None => foreign_quote_refusal(self.venue, symbol).or_else(|| self.unit(symbol).err()),
        };
        let Some(why) = refusal.or_else(|| {
            facts
                .is_none_or(|f| f.priced_by_source)
                .then(|| self.option_commission_refusal(symbol, request.timestamp))
                .flatten()
                .or_else(|| {
                    let mut legs = request.combo_legs.iter();
                    legs.find_map(|leg| {
                        self.option_commission_refusal(leg.symbol, request.timestamp)
                    })
                })
        }) else {
            return false;
        };
        let _ = self.refuse(request, why);
        true
    }

    /// Why this book cannot rest a trailing kind whose terms the shared rule passed, or `None` (and
    /// `None` for every other kind). One with no activation (a trailing take-profit never has one)
    /// trails from the price [`Self::trail_from`] reads, by a price or a percent of it, so before
    /// the first bar, or at a price at or under 0, there is nothing to trail from
    /// (`vike_fills::fill_model::trailing_seed`, the core's law); one with an activation waits,
    /// unactivated, for the price.
    fn trailing_refusal(&self, request: &OrderRequest) -> Option<RefusalPaperOrder> {
        let kind = &request.order_type;
        if !kind.is_trailing() || request.trigger_price.is_some() {
            return None;
        }
        let none = self.last_bar().is_none()
            || trailing_seed(request.side, self.trail_from(request.side), None).is_none();
        none.then(|| RefusalPaperOrder::TrailingNoPrice { kind: kind.clone() })
    }

    /// The price a trailing order of `side` placed now trails from: where quotes reach the book the standing quote's
    /// side, as the core's arm seeds from its side's price (R22), so it is never past its stop at its submit; else the
    /// close of the last bar on its side.
    fn trail_from(&self, side: i32) -> Option<f64> {
        let standing = self.quote.filter(|_| self.quoted() && !self.held_for_close);
        standing
            .and_then(|(bid, ask, _)| if side > 0 { ask } else { bid })
            .or_else(|| self.last_bar().map(|b| if side > 0 { b.close.0 } else { b.close.1 }))
    }

    /// The terminal `OrderRejected` of a refusal in this book's own words ([`RefusalPaperOrder`]), as
    /// [`refusal_error`] carries it. Out of line, as [`refusal_error`] is.
    #[cold]
    #[inline(never)]
    fn refuse(&mut self, request: &OrderRequest, why: RefusalPaperOrder) -> Sent {
        self.reject(request, None, refusal_error(&why))
    }

    /// [`Self::refuse`] under the reject's `cause` (a post-only cross's).
    #[cold]
    #[inline(never)]
    fn refuse_as(
        &mut self,
        request: &OrderRequest,
        cause: Option<RejectCause>,
        why: RefusalPaperOrder,
    ) -> Sent {
        self.reject(request, cause, refusal_error(&why))
    }

    /// The terminal `OrderRejected` of a refusal's `error` ([`refusal_error`]'s).
    #[cold]
    #[inline(never)]
    fn reject(
        &mut self,
        request: &OrderRequest,
        cause: Option<RejectCause>,
        error: Option<vike_errors::NestedError>,
    ) -> Sent {
        self.emit(Event::OrderRejected(OrderRejected {
            cause,
            order_client_id: request.order_client_id,
            timestamp: request.timestamp,
            error,
        }));
        Ok(())
    }

    /// Whether a POST-ONLY submit is refused (its terminal `OrderRejected` emitted), else it may rest.
    ///
    /// Two refusals: an order that is not a LIMIT with a price (no cause: a malformed request, the
    /// same words every venue adapter gives), and a limit order that would TAKE liquidity against
    /// what the last bar offered (`RejectCause::PostOnlyWouldCross`, nothing rests and nothing
    /// fills). Before the first bar there is no price to judge against, so the order rests, as it
    /// would on a venue whose book this book has not been shown yet. An order with a release is
    /// not judged here at all: `on_bar` judges it at the bar that releases it.
    fn post_only_refused(&mut self, request: &OrderRequest) -> bool {
        let (OrderType::Limit, Some(limit_px)) = (&request.order_type, request.price) else {
            let _ = self.refuse(request, RefusalPaperOrder::PostOnlyNotLimit);
            return true;
        };
        // one with a release meets the market at its release, not now (`on_bar`)
        if request.release.is_some() {
            return false;
        }
        let Some(taker) = post_only_cross(self.last_taker(), request.side, limit_px) else {
            return false;
        };
        let why = RefusalPaperOrder::post_only_cross(request.side, limit_px, taker, false);
        let _ = self.refuse_as(request, Some(RejectCause::PostOnlyWouldCross), why);
        true
    }
}

/// The price a post-only `side` order at `limit_px` would TAKE against `reference` (what the last bar offered:
/// `(for a buy, for a sell)`: the ask a buy meets, the bid a sell meets); `None` when it may rest, or when there is
/// no reference yet (before the first bar).
pub(super) fn post_only_cross(
    reference: Option<(f64, f64)>,
    side: i32,
    limit_px: f64,
) -> Option<f64> {
    let (buy_ref, sell_ref) = reference?;
    let taker_price = if side > 0 { buy_ref } else { sell_ref };
    post_only_would_cross(side, limit_px, taker_price).then_some(taker_price)
}

/// A combo request (a caller may build one by hand) judged by the books' ONE combo rule
/// (`OrderCombo::book_refusal`: the model's `validate`, a leg-limit mix this book would read half of or one
/// instrument in two legs, then a lifetime other than GTC, which this book does not rest), the simulator's
/// too; `None` when it may rest.
fn combo_refusal(request: &OrderRequest) -> Option<vike_model::ComboError> {
    let spec = vike_model::OrderCombo {
        venue: request.venue,
        side: request.side,
        qty: request.qty,
        legs: request.combo_legs.clone(),
        net_limit: request.price,
        time_in_force: request.time_in_force,
        account: None,
        order_client_id: None,
    };
    spec.book_refusal()
}
