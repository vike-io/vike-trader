//! The DISPATCH thread: the one thread that owns an account's `ExecutionClient`.
//!
//! The trait's methods take `&mut self` and its contract says they run on ONE thread and return at once,
//! so every command a lease reads is queued here (`AccountSession::enqueue`) and executed in order.
//! The queue is the order of arrival: one TCP connection preserves the client's order, a reconnect is
//! fenced (the previous connection is read to its end before the next is answered), and this thread
//! drains FIFO, so a `cancel` sent after an `adopt_restored` sees what it taught.
//!
//! # What this thread does besides forwarding
//!
//! * **Dedup.** A `Submit` whose `(account, order client id)` the account has already seen is NOT sent again
//!   (`crate::trade::dedup`): the order client id is minted by the core, so a second sight is a retry. It was
//!   acknowledged when it was read; nothing more is owed.
//! * **By key.** A command names its orders by their KEYS in the daemon's table (the lease's reader translated them,
//!   `crate::trade::lease`): the dedup set, the first-wins memory and the resting ledger go by the key, and EVERY call
//!   into the bridge (`ExecutionClient::submit` and its kin; a confirm, a resolve's re-query, a wire-id ask and a
//!   teaching too) is handed the key with the daemon's table. A door that answers `Err` sent nothing, and what the
//!   contract owes is answered here (`key_refused`; a re-query owes no event, so its refusal is a log line).
//! * **The HALT gate**, at the submit and modify seam, on the gatewayhub's OWN halt path (the one file
//!   `vike_boot::halt` resolved for this process): while the sentinel exists a submit that opens risk is
//!   refused with the terminal `OrderRejected` the contract requires, and a modify with the non-terminal
//!   `OrderModifyRejected`, each built by the bridge's own builder (`vike_execution::halt::halt_submit_rejected`,
//!   `halt_modify_rejected`). A reducing submit is admitted per `vike_execution::halt::halt_admits_submit_under`
//!   and the account's `halt_admit` mode. **A cancel is never gated** and neither is `confirm`: halt must let an
//!   operator exit, never trap a position. The bridge's own gate (`ExecutionClientActor`) is behind this one; this is the second wall at
//!   the seam, not a replacement.
//! * **`Budget::spend_keyed`** once per order-class command (submit, cancel, modify), under the key the session
//!   worked out once for the symbol (`crate::trade::order_symbol_facts`). The budget is in shadow
//!   mode and refuses nothing; the verdict is still honoured here, so the day it enforces an order is
//!   refused loudly (a synthesized reject) and never vanishes.
//! * **`WireIds` and `ResolveOrders`**, the query-only request frames (`crate::trade::resolve`).
//!
//! # Teardown
//!
//! `ExecutionClientDispatchCommand::Stop` (or a closed channel) ends the loop AFTER every command queued before it ran, then
//! `begin_detach` and `detach` on the client, in that order, and drops it. Nothing here cancels a resting
//! order: that is the client's own `cancel_orders_on_shutdown` sweep, which the tradehub sends as
//! ordinary cancels before it detaches (owner ruling D6).

use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::time::Instant;

use vike_execution::ExecutionClient;
use vike_execution::execution_engine::{RefusalExecutionOrder, TRIGGER_MODIFY_UNSUPPORTED_REASON};
use vike_execution::halt::{
    PositionEvidence, halt_admits_submit_under, halt_modify_rejected, halt_submit_rejected,
    sentinel_engaged,
};
use vike_gatewayhub_client::proto::TradeDown;
use vike_gatewayhub_client::refusals::RefusalGatewayhubTrade;
use vike_model::OrderCancelIntent;
use vike_model::events::{Event, OrderCancelRejected, OrderModifyRejected, OrderRejected};
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{HaltAdmit, OrderRequest};
use vike_order_sessions::OrderSessions;
use vike_venues::BudgetClass;

use super::dedup::DedupSet;
use super::lease::TradeLeaseHold;
use super::resolve::{resolve_rows, wire_pairs};
use super::session::AccountSession;
use crate::budget::ceiling::BudgetCeilingAxis;
use crate::budget::ledger::Budget;
use crate::budget::mode::BudgetAdmission;

/// The words of the terminal reject of an order the budget refused (unreachable while the budget is in
/// shadow mode: the refusal exists so the day it enforces, an order does not vanish), its `error`'s
/// (`RefusalGatewayhubTrade::BudgetExhausted`).
pub const BUDGET_REFUSED_REASON: &str =
    vike_gatewayhub_client::refusals::RefusalGatewayhubTradeId::BudgetExhausted.template();

/// One thing to do to the account's `ExecutionClient`, in the order it arrived.
pub enum ExecutionClientDispatchCommand {
    /// `submit`.
    Submit {
        /// The order.
        order: Box<OrderRequest>,
    },
    /// `submit_batch`.
    SubmitBatch {
        /// The orders.
        orders: Vec<OrderRequest>,
    },
    /// `cancel`.
    Cancel {
        /// The order's key.
        key: OrderIdKey,
        /// Why.
        intent: OrderCancelIntent,
    },
    /// `cancel_batch`.
    CancelBatch {
        /// The orders' keys.
        keys: Vec<OrderIdKey>,
        /// Why.
        intent: OrderCancelIntent,
    },
    /// `modify`.
    Modify {
        /// The whole resting order.
        order: Box<OrderRequest>,
        /// The requested quantity.
        new_qty: Option<f64>,
        /// The requested price.
        new_price: Option<f64>,
        /// The requested trigger: `Some` goes to `modify_trigger`, `None` to `modify`.
        new_trigger_price: Option<f64>,
    },
    /// `confirm` of the order with this key.
    Confirm(OrderIdKey),
    /// `adopt_restored`.
    Adopt {
        /// The restored orders.
        orders: Vec<vike_execution::RestoredOrder>,
    },
    /// The boot wire-id prefetch; answered through `to`.
    WireIds {
        /// The request id.
        rid: u64,
        /// The orders' keys.
        keys: Vec<OrderIdKey>,
        /// The lease that asked.
        to: Arc<TradeLeaseHold>,
    },
    /// The query-only resolution of unacknowledged submits; answered through `to`.
    Resolve {
        /// The request id.
        rid: u64,
        /// The orders' keys.
        keys: Vec<OrderIdKey>,
        /// The lease that asked.
        to: Arc<TradeLeaseHold>,
    },
    /// End the loop after everything queued before this.
    Stop,
}

/// What the dispatch thread owns.
pub struct ExecutionClientDispatchContext {
    /// The bound client.
    pub client: Box<dyn ExecutionClient<Sessions = OrderSessions> + Send>,
    /// The session whose ring the synthesized events go to.
    pub session: Arc<AccountSession>,
    /// The venue (a `vike_model::VENUES` slug).
    pub venue: String,
    /// The engine symbol the adapter was started on: the market a cancel is counted against (a cancel
    /// names no symbol).
    pub symbol: vike_marketdata::Symbol,
    /// The order-class budget.
    pub budget: Arc<Budget>,
    /// The HALT sentinel's path; `None` = no gate at this seam.
    pub halt_path: Option<PathBuf>,
    /// The halt-admit mode the start carried.
    pub halt_admit: HaltAdmit,
    /// Whether the venue can re-query an order by order client id.
    pub resolves_by_order_client_id: bool,
    /// The recent-submit set.
    pub dedup: DedupSet,
    /// Set by the dispatch thread when the bridge panicked: the session reads it to report the adapter
    /// dead and to build a fresh one at the next start (`run`'s doc).
    pub dead: Arc<AtomicBool>,
    /// The grid detector's table (`TradeLane::grid_cells`): an order on a SUPERSEDED symbol off the grid the venue
    /// announced is refused here (decision 0337's rule 4). `None`: no grid is lent, nothing is judged.
    pub grids: Option<Arc<crate::trade::adapters::grid_cells::GridCells>>,
}

/// What the contract owes for a command the bridge was handling when it panicked: set just before the
/// bridge call, cleared just after, so a command the gate already answered (a duplicate, a HALT or budget
/// refusal) is never answered twice.
#[derive(Debug)]
enum Owed {
    /// A submit: a terminal `OrderRejected`.
    Reject { key: OrderIdKey, timestamp: i64 },
    /// A cancel: a non-terminal `OrderCancelRejected`.
    CancelAdvisory { key: OrderIdKey },
    /// A modify: a non-terminal `OrderModifyRejected`, stamped when it is made.
    ModifyAdvisory { key: OrderIdKey },
}

/// The thread body. Returns when the channel closes or `Stop` is read.
///
/// ⚠ **A panic in the bridge ends the ADAPTER, visibly, never the queue.** Each command runs under
/// `catch_unwind`; on a panic the adapter is marked dead (`ExecutionClientDispatchContext::dead`, which `start_adapter` and the
/// status report read), the command being handled gets the event the contract owes it, a reconcile is
/// asked for, and this thread keeps draining: every command read from then on is answered as a command to
/// an adapter that is gone, until the session tears the adapter down (`Stop`). It never exits on its own,
/// so no command acknowledged into the queue can be dropped with a closed channel.
pub fn run(rx: Receiver<ExecutionClientDispatchCommand>, mut ctx: ExecutionClientDispatchContext) {
    let mut owed: Vec<Owed> = Vec::new();
    let mut failed = false;
    while let Ok(cmd) = rx.recv() {
        if matches!(cmd, ExecutionClientDispatchCommand::Stop) {
            break;
        }
        // `ctx.dead` is also raised from OUTSIDE (the session's link supervisor takes the adapter down for a
        // lost venue link): what is still queued behind that moment is answered, never handed to a bridge
        // that is going away.
        if failed || ctx.dead.load(Ordering::SeqCst) {
            answer_dead(&ctx, cmd);
            continue;
        }
        if let Err(payload) = catch_unwind(AssertUnwindSafe(|| handle(&mut ctx, cmd, &mut owed))) {
            failed = true;
            adapter_failed(&ctx, &*payload, std::mem::take(&mut owed));
        }
    }
    // Phase one, then phase two, on the same client: idempotent with each other by contract. A client that
    // panicked once may panic again; the teardown goes on.
    let _ = catch_unwind(AssertUnwindSafe(|| ctx.client.begin_detach()));
    let _ = catch_unwind(AssertUnwindSafe(|| ctx.client.detach()));
}

/// The bridge panicked: mark the adapter dead, say what happened to the command in hand and ask the
/// attached client for a reconcile pass (the order it was submitting may be at the venue).
fn adapter_failed(
    ctx: &ExecutionClientDispatchContext,
    payload: &(dyn Any + Send),
    owed: Vec<Owed>,
) {
    ctx.dead.store(true, Ordering::SeqCst);
    // Bounded: a panic message can be any length, and this is one ERROR line.
    let why: String = vike_utility::panic::payload_text(payload).chars().take(200).collect();
    tracing::error!(
        venue = %ctx.venue,
        panic = %why,
        in_flight = owed.len(),
        "TRADE-LINK: the venue adapter panicked and is dead; its queued commands are answered as \
         failed and a start of the adapter builds a fresh one"
    );
    let failed =
        RefusalGatewayhubTrade::AdapterFailed.checked_error().map(vike_errors::NestedError::new);
    let error = failed;
    for item in owed {
        let event = match item {
            Owed::Reject { key, timestamp: ts } => Event::OrderRejected(OrderRejected {
                cause: None,
                order_client_id: key,
                timestamp: ts,
                error,
            }),
            Owed::CancelAdvisory { key } => Event::OrderCancelRejected(OrderCancelRejected {
                order_client_id: key,
                timestamp: 0,
                error,
            }),
            Owed::ModifyAdvisory { key } => Event::OrderModifyRejected(OrderModifyRejected {
                order_client_id: key,
                // stamped when made: `vike_bridge_core::rest::modify_answer_time`'s rule (sessions name no bridge crate)
                timestamp: vike_model::now_ms(),
                denial: None,
                error,
            }),
        };
        ctx.session.emit_event(event);
    }
    ctx.session.reconcile_now("the venue adapter failed");
}

/// A command read after the adapter died: the event the contract owes, or an empty answer for a query.
fn answer_dead(ctx: &ExecutionClientDispatchContext, cmd: ExecutionClientDispatchCommand) {
    match cmd {
        ExecutionClientDispatchCommand::WireIds { rid, to, .. } => {
            to.send(TradeDown::WireIdsReply { rid, pairs: Vec::new() });
        }
        ExecutionClientDispatchCommand::Resolve { rid, keys, to } => {
            let results = resolve_rows(&keys, |_| false, false, |_| {});
            to.send(TradeDown::OrdersResolved { rid, results });
        }
        other => ctx.session.synthesize(other),
    }
}

fn handle(
    ctx: &mut ExecutionClientDispatchContext,
    cmd: ExecutionClientDispatchCommand,
    owed: &mut Vec<Owed>,
) {
    match cmd {
        ExecutionClientDispatchCommand::Submit { order } => {
            let halted = halt_engaged(ctx);
            if let Some(order) = vet_submit(ctx, *order, halted, owed) {
                if let Err(why) = ctx.client.submit(&order, ctx.session.order_sessions()) {
                    key_refused(ctx, owed, why);
                }
                owed.clear();
            }
        }
        ExecutionClientDispatchCommand::SubmitBatch { orders } => {
            let halted = halt_engaged(ctx);
            let mut admitted = Vec::with_capacity(orders.len());
            for order in orders {
                if let Some(order) = vet_submit(ctx, order, halted, owed) {
                    admitted.push(order);
                }
            }
            if !admitted.is_empty()
                && let Err(why) = ctx.client.submit_batch(&admitted, ctx.session.order_sessions())
            {
                key_refused(ctx, owed, why);
            }
            owed.clear();
        }
        ExecutionClientDispatchCommand::Cancel { key, intent } => {
            spend(ctx, ctx.symbol, 1);
            owed.push(Owed::CancelAdvisory { key });
            if let Err(why) = ctx.client.cancel(key, ctx.session.order_sessions(), intent) {
                key_refused(ctx, owed, why);
            }
            owed.clear();
        }
        ExecutionClientDispatchCommand::CancelBatch { keys, intent } => {
            spend(ctx, ctx.symbol, u64::try_from(keys.len()).unwrap_or(u64::MAX));
            owed.extend(keys.iter().map(|&key| Owed::CancelAdvisory { key }));
            if let Err(why) = ctx.client.cancel_batch(&keys, ctx.session.order_sessions(), intent) {
                key_refused(ctx, owed, why);
            }
            owed.clear();
        }
        ExecutionClientDispatchCommand::Modify { order, new_qty, new_price, new_trigger_price } => {
            let key = order.order_client_id;
            if halt_engaged(ctx) {
                // Conservative, as the bridge is: a modify can add size or chase price, and reduce-only
                // cannot be inferred here, so under HALT the exit path is cancel. Announced, never
                // silent: the advisory is non-terminal and the resting order keeps its terms.
                // stamped when made: `vike_bridge_core::rest::modify_answer_time`'s rule
                ctx.session.emit_event(halt_modify_rejected(key, vike_model::now_ms()));
                return;
            }
            // Rule 4 (decision 0337): the new terms must lie on the grid the venue announced; the order keeps its own.
            if let Some(why) = ctx.grids.as_ref().and_then(|grids| {
                grids.modify_refusal(&order, new_qty, new_price, new_trigger_price)
            }) {
                ctx.session.emit_event(Event::OrderModifyRejected(OrderModifyRejected {
                    order_client_id: key,
                    // stamped when made: `vike_bridge_core::rest::modify_answer_time`'s rule
                    timestamp: vike_model::now_ms(),
                    denial: None,
                    error: why.checked_error().map(vike_errors::NestedError::new),
                }));
                return;
            }
            spend(ctx, order.symbol, 1);
            owed.push(Owed::ModifyAdvisory { key });
            let sessions = ctx.session.order_sessions();
            match new_trigger_price {
                None => {
                    if let Err(why) = ctx.client.modify(&order, sessions, new_qty, new_price) {
                        key_refused(ctx, owed, why);
                    }
                }
                // A bridge that cannot move a trigger refuses in words (the trait's default): told
                // upward as the non-terminal advisory, never the limit moved alone.
                Some(t) => match ctx.client.modify_trigger(&order, sessions, new_qty, new_price, t)
                {
                    Ok(()) => {}
                    Err(why) if why == vike_execution::ORDER_KEY_NOT_IN_TABLE => {
                        key_refused(ctx, owed, why);
                    }
                    Err(why) => {
                        // The trait's default refusal is typed, its `error` alone; a bridge's own words carry no error.
                        let error = (why == TRIGGER_MODIFY_UNSUPPORTED_REASON)
                            .then(|| {
                                RefusalExecutionOrder::TriggerModifyUnsupported {
                                    venue: order.venue,
                                }
                                .checked_error()
                            })
                            .flatten()
                            .map(vike_errors::NestedError::new);
                        ctx.session.emit_event(Event::OrderModifyRejected(OrderModifyRejected {
                            order_client_id: key,
                            // stamped when made: `vike_bridge_core::rest::modify_answer_time`'s rule
                            timestamp: vike_model::now_ms(),
                            denial: None,
                            error,
                        }));
                    }
                },
            }
            owed.clear();
        }
        ExecutionClientDispatchCommand::Confirm(key) => {
            confirm(&mut *ctx.client, ctx.session.order_sessions(), &ctx.venue, key);
        }
        ExecutionClientDispatchCommand::Adopt { orders } => {
            ctx.client.adopt_restored(&orders, ctx.session.order_sessions());
        }
        ExecutionClientDispatchCommand::WireIds { rid, keys, to } => {
            let sessions = ctx.session.order_sessions();
            let pairs = wire_pairs(&keys, sessions, |key| ctx.client.wire_id_for(key, sessions));
            to.send(TradeDown::WireIdsReply { rid, pairs });
        }
        ExecutionClientDispatchCommand::Resolve { rid, keys, to } => {
            let results = {
                let dedup = &ctx.dedup;
                let client = &mut *ctx.client;
                let (sessions, venue) = (ctx.session.order_sessions(), &ctx.venue);
                resolve_rows(
                    &keys,
                    |key| dedup.contains(key),
                    ctx.resolves_by_order_client_id,
                    |key| confirm(&mut *client, sessions, venue, key),
                )
            };
            to.send(TradeDown::OrdersResolved { rid, results });
        }
        ExecutionClientDispatchCommand::Stop => {}
    }
}

/// The bridge's re-query of the order keyed `key` (`confirm`, run off this thread by the bridge). A refused one runs
/// none: a re-query owes no event (`AccountSession::synthesize`), so the refusal is told in the log and the core's
/// stuck-order ladder decides the order, as it does for a venue with no lookup.
fn confirm(
    client: &mut dyn ExecutionClient<Sessions = OrderSessions>,
    sessions: &Arc<OrderSessions>,
    venue: &str,
    key: OrderIdKey,
) {
    if let Err(why) = client.confirm(key, sessions) {
        tracing::error!(venue, key = key.number(), "TRADE-LINK: {why}; the confirm was not run");
    }
}

/// Whether the HALT sentinel exists NOW (a filesystem `exists()`, evaluated once per command).
fn halt_engaged(ctx: &ExecutionClientDispatchContext) -> bool {
    sentinel_engaged(ctx.halt_path.as_deref())
}

/// Dedup, the HALT gate and the budget for ONE submit. `Some` = send it; `None` = it was a duplicate or was refused
/// here (with its terminal event already in the ring).
fn vet_submit(
    ctx: &mut ExecutionClientDispatchContext,
    order: OrderRequest,
    halted: bool,
    owed: &mut Vec<Owed>,
) -> Option<OrderRequest> {
    let key = order.order_client_id;
    // Only LOOK here; the order client id is remembered once the order is admitted. An order this gate refuses
    // (HALT, budget) was never sent, so the core's retry of the same order client id is a new decision, not a
    // duplicate to swallow.
    if ctx.dedup.contains(key) {
        tracing::debug!(
            order_client_id = %ctx.session.order_sessions().display(key),
            "TRADE-LINK: a duplicate submit (same order client id) was acknowledged and not re-sent"
        );
        return None;
    }
    if halted && !halt_admits_submit_under(&order, ctx.halt_admit, PositionEvidence::NO_BOOK) {
        ctx.session.emit_event(halt_submit_rejected(key, order.timestamp));
        return None;
    }
    // Rule 4 (decision 0337): a symbol whose new grid the datahub has not recorded signs only an order on it.
    if let Some(why) = ctx.grids.as_ref().and_then(|grids| grids.order_refusal(&order)) {
        reject(ctx, &order, key, &why);
        return None;
    }
    if spend(ctx, order.symbol, 1) == BudgetAdmission::Refuse {
        reject(ctx, &order, key, &RefusalGatewayhubTrade::BudgetExhausted);
        return None;
    }
    // This dedup set is per ADAPTER (a panic rebuild or a changed start empties it), so an order client id admitted here may
    // have lived before in this session: from now on it is a new order to the ring's first-wins memory too.
    ctx.dedup.first_sight(key);
    ctx.session.forget_order_facts(key);
    owed.push(Owed::Reject { key, timestamp: order.timestamp });
    Some(order)
}

/// The terminal `OrderRejected` of an order (`key`: its) that never reached the adapter, `why` its `error` alone.
fn reject(
    ctx: &ExecutionClientDispatchContext,
    order: &OrderRequest,
    key: OrderIdKey,
    why: &RefusalGatewayhubTrade,
) {
    ctx.session.emit_event(Event::OrderRejected(OrderRejected {
        cause: None,
        order_client_id: key,
        timestamp: order.timestamp,
        error: why.checked_error().map(vike_errors::NestedError::new),
    }));
}

/// What a door's refusal (`why`, e.g. `vike_execution::ORDER_KEY_NOT_IN_TABLE`: a key this daemon's table did not give,
/// which renders empty) owes each order `owed` holds: a submit its terminal `OrderRejected`, a cancel or a modify the
/// non-terminal advisory, each saying nothing was sent (plan D §9.6: never an empty id at a venue, never a silent
/// drop). The bridge sent nothing. Every key here is the daemon's table's own: the lease's reader translated it there.
fn key_refused(ctx: &ExecutionClientDispatchContext, owed: &mut Vec<Owed>, why: &'static str) {
    tracing::error!(
        venue = %ctx.venue,
        orders = owed.len(),
        "TRADE-LINK: {why}; nothing was sent and each order named is answered"
    );
    // The one refusal a door names here is a key this daemon's table did not give, its `error` alone; any other words
    // carry no error (they are in the line above).
    let error = (why == vike_execution::ORDER_KEY_NOT_IN_TABLE)
        .then(|| RefusalExecutionOrder::OrderKeyNotInTable.checked_error())
        .flatten()
        .map(vike_errors::NestedError::new);
    for item in owed.drain(..) {
        let event = match item {
            Owed::Reject { key, timestamp } => Event::OrderRejected(OrderRejected {
                cause: None,
                order_client_id: key,
                timestamp,
                error,
            }),
            Owed::CancelAdvisory { key } => Event::OrderCancelRejected(OrderCancelRejected {
                order_client_id: key,
                timestamp: 0,
                error,
            }),
            Owed::ModifyAdvisory { key } => {
                Event::OrderModifyRejected(OrderModifyRejected {
                    order_client_id: key,
                    // stamped when made: `vike_bridge_core::rest::modify_answer_time`'s rule
                    timestamp: vike_model::now_ms(),
                    denial: None,
                    error,
                })
            }
        };
        ctx.session.emit_event(event);
    }
}

/// Count `cost` order-class units against the venue's order meter on `symbol`'s market, under the key the session
/// worked out once for the symbol (`crate::trade::order_symbol_facts`).
fn spend(
    ctx: &ExecutionClientDispatchContext,
    symbol: vike_marketdata::Symbol,
    cost: u64,
) -> BudgetAdmission {
    let on = ctx.session.order_budget(symbol);
    ctx.budget.spend_keyed(
        on.key,
        on.market,
        BudgetCeilingAxis::Orders,
        BudgetClass::Order,
        cost,
        Instant::now(),
    )
}

#[cfg(test)]
#[path = "dispatch_tests.rs"]
mod dispatch_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_budget_refusal_reason_is_a_sentence_an_operator_can_grep() {
        assert!(BUDGET_REFUSED_REASON.starts_with("gatewayhub:"));
    }

    /// **The budget's reject carries its catalog `error` alone, and a screen reads the words it always had**, byte
    /// for byte, under its own id (it carried only the `order.not_sent` id word before, which named no words).
    #[test]
    fn the_budget_refusal_is_its_error_and_a_screen_reads_its_old_words() {
        let error = RefusalGatewayhubTrade::BudgetExhausted
            .checked_error()
            .expect("the refusal renders back to its words");
        let old = "gatewayhub: the venue's order budget is exhausted";
        assert_eq!(
            Some(vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &error)).as_deref(),
            Some(old)
        );
        assert_eq!(
            vike_errors_table::shown_of(vike_errors::HubKey::LOCAL, &error),
            format!("error [gatewayhub.trade.budget_exhausted]: {old}")
        );
    }
}
