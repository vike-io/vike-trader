//! Engine — the live composition root: account/gate/registry/client for ONE
//! (venue, symbol).
//!
//! `submit_order` runs the gate and publishes `OrderDenied` on veto, else calls `client.submit`.
//! `on_event` folds the venue stream: a bare `FillEvent` → `Account::apply_fill`, which is
//! IDEMPOTENT PER `trade_id` itself (the reconnect dedup lives on `Account`, see `account.rs`'s
//! module doc; this fold reads the [`crate::account::FillFold`] verdict back), admitted by mounted
//! symbol (`accepts_symbol_key`) or by order client id ownership (`owns_fill_symbol`: fills of orders THIS engine
//! manages fold even under never-mounted symbols, a combo's aggregate net-price print never does);
//! `Order*` lifecycle → the `OrderRecord` registry with the SEPARATE `seen_fsm_trade_ids` wrap
//! dedup; liquidation frames dedup via `seen_liquidation_ids`. The cancel-vs-fill race guard (LEAN
//! `CancelPendingOrders`): a venue-seeded PENDING_CANCEL order is restored to its pre-cancel live
//! status before a fill wrap / cancel-reject applies, so the FSM table never drops venue truth.
//! This engine folds state only: durable persistence is the runtime's command journal and its
//! materialized `exec_fill`/`execution_order` series.

use std::collections::HashSet;
use vike_model::OrderRequest;
use vike_model::RefusalOrderDenial;
use vike_model::events::{Event, OrderDenied};

use crate::Account;
use crate::bus::EventBusOutbox;
use vike_model::OrderClientId;
use vike_model::TradingState;
use vike_model::orders::client_id::{OrderIdKey, OrderSessionsRender};
use vike_risk::RiskContext;
use vike_risk::{RefusalExecutionRisk, RiskGate};

// Re-exported so `execution_engine::X` and the crate-root `vike_execution::X` are the paths imported.
mod client;
mod reconcile;
// The in-process doubles exist only under `cfg(test)` or the `test-support` feature (a DEV edge
// only): a `TestExecutionClient` fills every order instantly, so it must never ship in the
// order-signing daemon. `crates/vike-ops/tests/architecture/test_surface_gate.rs` refuses an
// ungated double and a shipped edge enabling the feature alike.
#[cfg(any(test, feature = "test-support"))]
pub(crate) mod test_clients;

#[cfg(debug_assertions)]
pub use cancel_modify::modifies_in_place_on_this_thread;
pub use client::{
    ExecutionClient, JournalCannotWrite, ORDER_KEY_NOT_IN_TABLE, OrderSendFence, RestoredOrder,
    render_order_key,
};
pub use fold::{FillDrop, FillDropId};
pub use funding::{FundingDue, FundingNote, funding_gap};
pub use order_chains::OrderChainMembers;
#[cfg(debug_assertions)]
pub use order_registry::flat_rows_on_this_thread;
pub use order_registry::{OrderFigures, OrderHandle, OrderRegistry, OrderRegistryOrders};
pub use queries::{
    AdmitOutcome, MAX_EXTRA_SYMBOLS, NothingToReduce, UNADMIT_QUIET_MS, UnadmitOutcome,
    UnansweredCommand,
};
pub use reconcile::{AppliedFill, AppliedFx, AppliedLiquidation, OrderEventOut, ReconcileSnapshot};
pub use snapshot::{ENDED_ORDER_KEEP_MS, JOURNAL_CLOSED_PNLS};

mod cancel_modify;
mod fold;
mod funding;
mod order_chains;
mod order_registry;
mod queries;
mod reconcile_apply;
mod snapshot;
mod valuation;

/// One open position priced only off a STALE last-known value: a row of
/// [`Engine::stale_marks`] (`age_ms` = how far past the engine clock the value's
/// timestamp sits). NOT journaled — a live health signal derived from non-persisted market data,
/// like the `PriceBoard` it reads.
#[derive(Debug, Clone, PartialEq)]
pub struct StaleMark {
    pub venue: vike_model::Venue,
    pub symbol: vike_marketdata::Symbol,
    pub position_side: vike_model::events::PositionSide,
    pub source: crate::price_board::PriceSource,
    pub age_ms: i64,
}

/// Reconcile drift tolerance: a position-size / balance divergence within
/// `DRIFT_ABS_TOLERANCE + DRIFT_REL_TOLERANCE * |venue|` is float noise (venue rounding, last-ulp wire
/// re-encode), NOT drift. The absolute floor covers values near zero.
const DRIFT_REL_TOLERANCE: f64 = 1e-6;
const DRIFT_ABS_TOLERANCE: f64 = 1e-8;

/// **The ONE absolute quantity tolerance**: two quantities within it are the same quantity. It is
/// `ReconcileLocalView::quantity_tolerance` for [`Engine::local_view`] and the "flat" width of `recon::resolve`'s
/// `unpriced_position_hold` (a venue qty within it is dust, the same line `diff` draws), and every other
/// absolute size comparison reads it rather than restating `1e-9`: vike-core's reconcile-stop cover, the
/// paper book's partial-or-whole verdict, the gatewayhub's session link and the bridges' fill and size
/// compares. A RELATIVE slack is another rule (`crate::emulated::DONE_EPS`).
pub const LOCAL_VIEW_QUANTITY_TOLERANCE: f64 = 1e-9;

/// The words the error of the [`Event::OrderModifyRejected`] that `Engine::modify_order` publishes
/// for a venue whose modify convention is `ModifySemantics::Unsupported` renders, after the venue name and a
/// colon ([`RefusalExecutionOrder::ModifyUnsupported`]).
pub const MODIFY_UNSUPPORTED_REASON: &str =
    "this venue has no order modify; the order keeps its terms";

/// The words the error renders on the [`Event::OrderRejected`] of a submit, and on the [`Event::OrderModifyRejected`]
/// of a modify (after the venue name and a colon), that the journal could not record ([`JournalCannotWrite`]): decision 0279's
/// addendum of 2026-11-23. [`RefusalExecutionOrder::JournalCannotWrite`]'s literal, its one home.
pub const JOURNAL_CANNOT_WRITE_REASON: &str =
    RefusalExecutionOrderId::JournalCannotWrite.template();

vike_errors::error_enum! {
    /// **The engine's own refusals of an order or a modify** (decision 0319), each literal the words the event always
    /// said, now its error's `Display`, byte for byte: a modify the venue cannot do (the venue's word, then
    /// the capability's sentence, whose `pub const` is what other crates match), an order or a modify the journal
    /// could not record, and a modify the pre-trade gate or a spot cash rule refused (`risk: `, then the gate's
    /// refusal). A cold site sets `error` through `checked_error()`; [`RefusalExecutionOrder::ModifyRisk`], a gate
    /// lane, builds it from its figures (`vike_risk::RefusalExecutionRisk`'s doc), and
    /// `crates/vike-execution/src/refusal_tests.rs` proves every variant renders back to its words. The
    /// `ModifyReplacementRefused*` four carry a refusal only a screen's table says (`crate::modify::CarriedError`), so
    /// their `Display` names it by number and `crates/vike-execution/src/modify_tests.rs` proves the table renders them.
    /// Each `outcome` is what the refused write DID: what the `RefusalOrderId` its producers once set beside it said,
    /// and `NotSent` for the two that set none (`ModifyRisk`, our gate's; `EmulatedModify`, the node's), pinned by
    /// `crates/vike-execution/src/refusal_tests.rs`'s `did`.
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalExecutionOrder with ids RefusalExecutionOrderId {
        /// [`MODIFY_UNSUPPORTED_REASON`] on `venue`.
        ModifyUnsupported { venue: vike_model::Venue } => outcome NotSent, "execution.modify.unsupported":
            "{venue}: this venue has no order modify; the order keeps its terms",
        /// [`MODIFY_LIFETIME_UNKNOWN_REASON`] on `venue`.
        ModifyLifetimeUnknown { venue: vike_model::Venue } => outcome NotSent, "execution.modify.lifetime_unknown":
            "{venue}: this order came back from the venue after a restart and nothing remembers its lifetime, and \
             this modify would send one, so it was NOT sent and the order keeps its terms: cancel it and place the \
             new terms",
        /// [`MIT_PRICE_MODIFY_REASON`] on `venue`.
        MitPriceModify { venue: vike_model::Venue } => outcome NotSent, "execution.modify.mit_price":
            "{venue}: this market-if-touched order has no limit price to move, so nothing was sent and the order \
             keeps its terms: move its trigger with a new trigger price",
        /// [`TRAILING_MODIFY_REASON`] on `venue`.
        TrailingModify { venue: vike_model::Venue } => outcome NotSent, "execution.modify.trailing":
            "{venue}: a resting trailing order is not changed in place, and placing it again would restart its \
             trail, so nothing was sent and the order keeps its terms: cancel it and place a new one",
        /// [`ADJUSTABLE_MODIFY_REASON`] on `venue`.
        AdjustableModify { venue: vike_model::Venue } => outcome NotSent, "execution.modify.adjustable":
            "{venue}: an adjustable stop's price is not changed: its adjustment may already have made it another \
             stop, a stop-limit or a trailing stop, so nothing was sent and the order keeps its terms: cancel it \
             and place a new one",
        /// [`TRIGGER_MODIFY_NO_TRIGGER_REASON`] on `venue`.
        TriggerModifyNoTrigger { venue: vike_model::Venue } => outcome NotSent, "execution.modify.no_trigger":
            "{venue}: this order has no trigger to move (its kind has none, or its trigger has fired), so nothing \
             was sent and the order keeps its terms",
        /// A modify the journal could not record (`JournalCannotWrite`), on `venue`.
        ModifyJournalCannotWrite { venue: vike_model::Venue }
            => outcome NotSent, "execution.modify.journal_cannot_write":
            "{venue}: NOT SENT: the command journal could not record this order within 1 s (the filesystem \
             stalled, or the disk is full, read-only or failing), so nothing that can open risk leaves; cancels \
             and orders that close a position still do",
        /// An order the journal could not record (`JournalCannotWrite`): [`JOURNAL_CANNOT_WRITE_REASON`].
        JournalCannotWrite => outcome NotSent, "execution.order.journal_cannot_write":
            "NOT SENT: the command journal could not record this order within 1 s (the filesystem stalled, or the \
             disk is full, read-only or failing), so nothing that can open risk leaves; cancels and orders that \
             close a position still do",
        /// A modify the pre-trade gate or a spot cash rule ahead of it refused (`Engine`'s `gate_modify`).
        ModifyRisk { refusal: vike_risk::RefusalExecutionRisk }
            => carries refusal, outcome NotSent, "execution.modify.risk":
            "risk: {refusal}",
        /// A cancel-then-new modify of an order that does not rest (`Engine::plan_replacement`).
        ReplaceNotResting => "execution.modify.not_resting":
            "the order is not resting at the venue, so there is nothing to change",
        /// A cancel-then-new modify with nothing of the order left to place (`Engine::plan_replacement`).
        ReplaceNothingLeft => "execution.modify.nothing_left":
            "nothing of the order is left unfilled, so there is nothing to place again",
        /// [`TRIGGER_MODIFY_UNSUPPORTED_REASON`] on `venue`: a trigger modify a client that cannot move one answers
        /// (`vike_bridge_core::rest::VenueRest::modify_trigger`'s default).
        TriggerModifyUnsupported { venue: vike_model::Venue }
            => outcome NotSent, "execution.modify.trigger_unsupported":
            "{venue}: this venue's adapter cannot move a resting order's trigger in place, so nothing was sent and \
             the order keeps its terms: cancel it and place one at the new trigger",
        /// A key an order door's session table did not give ([`ORDER_KEY_NOT_IN_TABLE`], its one home): nothing
        /// was sent.
        OrderKeyNotInTable => outcome NotSent, "execution.order.key_not_in_table":
            "order key not in this process's table",
        /// An order its client did not send (an [`ExecutionClient`] door's `Err`), in the client's own words `why`.
        ClientNotSent { why: &'static str } => outcome NotSent, "execution.order.client_not_sent": "{why}",
        /// A modify or a trigger modify its client did not send (an [`ExecutionClient`] door's `Err`), on `venue`, in
        /// the client's own words `why`.
        ModifyClientNotSent { venue: vike_model::Venue, why: &'static str }
            => outcome NotSent, "execution.modify.client_not_sent": "{venue}: {why}",
        /// A cancel-then-new modify whose replacement `new` `judge` refused with the typed `inner` (its record's id
        /// `refusal`; `gate` the denial's ` [<id>]` when our gate refused it), the old order `old` standing
        /// (`crate::modify::ModifyEnd::refusal`, [`crate::modify::ModifyEnd::words`]'s words).
        ModifyReplacementRefused {
            judge: &'static str,
            new: Box<str>,
            refusal: Box<str>,
            inner: crate::modify::CarriedError,
            gate: Box<str>,
            old: Box<str>,
        } => "execution.modify.replacement_refused":
            "{judge} REFUSED the replacement {new} (error [{refusal}]: {inner}){gate}; the old order {old} STANDS \
             unchanged",
        /// [`Self::ModifyReplacementRefused`] after the old order `old` was cancelled: nothing of the order rests.
        ModifyReplacementRefusedGone {
            old: Box<str>,
            judge: &'static str,
            new: Box<str>,
            refusal: Box<str>,
            inner: crate::modify::CarriedError,
            gate: Box<str>,
        } => "execution.modify.replacement_refused_gone":
            "the old order {old} was cancelled but {judge} REFUSED the replacement {new} (error [{refusal}]: \
             {inner}){gate}: the order is GONE, place it again",
        /// [`Self::ModifyReplacementRefused`] of a refusal whose record carried no id.
        ModifyReplacementRefusedBare {
            judge: &'static str,
            new: Box<str>,
            inner: crate::modify::CarriedError,
            gate: Box<str>,
            old: Box<str>,
        } => "execution.modify.replacement_refused_bare":
            "{judge} REFUSED the replacement {new} ({inner}){gate}; the old order {old} STANDS unchanged",
        /// [`Self::ModifyReplacementRefusedGone`] of a refusal whose record carried no id.
        ModifyReplacementRefusedBareGone {
            old: Box<str>,
            judge: &'static str,
            new: Box<str>,
            inner: crate::modify::CarriedError,
            gate: Box<str>,
        } => "execution.modify.replacement_refused_bare_gone":
            "the old order {old} was cancelled but {judge} REFUSED the replacement {new} ({inner}){gate}: the order \
             is GONE, place it again",
        /// A cancel-then-new modify whose replacement `new` `judge` refused with no typed refusal, the old order `old`
        /// standing: every ending but a typed refusal's is [`crate::modify::ModifyEnd::ending`]'s, in
        /// [`crate::modify::ModifyEnd::words`]' words with no reason.
        ModifyReplacementRefusedUnstated { judge: &'static str, new: Box<str>, gate: Box<str>, old: Box<str> }
            => "execution.modify.replacement_refused_unstated":
            "{judge} REFUSED the replacement {new}{gate}; the old order {old} STANDS unchanged",
        /// [`Self::ModifyReplacementRefusedUnstated`] after the old order `old` was cancelled: nothing rests.
        ModifyReplacementRefusedUnstatedGone { old: Box<str>, judge: &'static str, new: Box<str>, gate: Box<str> }
            => "execution.modify.replacement_refused_unstated_gone":
            "the old order {old} was cancelled but {judge} REFUSED the replacement {new}{gate}: the order is GONE, \
             place it again",
        /// The venue did not answer the replacement `new` within `secs`; the old order `old` stands.
        ModifyReplacementSilent { new: Box<str>, secs: i64, old: Box<str> } => outcome OutcomeUnknown,
            "execution.modify.replacement_silent":
            "the venue did not answer the replacement {new} within {secs} s; it is being cancelled and the old order \
             {old} STANDS unchanged",
        /// [`Self::ModifyReplacementSilent`] after the old order `old` was cancelled: the replacement may still rest.
        ModifyReplacementSilentGone { old: Box<str>, new: Box<str>, secs: i64 } => outcome OutcomeUnknown,
            "execution.modify.replacement_silent_gone":
            "the old order {old} was cancelled and the venue has not answered the replacement {new} within {secs} s: \
             it may still be placed, check the open orders before placing it again",
        /// The replacement `new` is in force, the old order `old`'s cancel unconfirmed within `secs`: both rest.
        ModifyOldNotCancelled { new: Box<str>, old: Box<str>, secs: i64 } => outcome OutcomeUnknown,
            "execution.modify.old_not_cancelled":
            "the replacement {new} is in force but the venue did not confirm the cancel of the old order {old} within \
             {secs} s: BOTH rest, cancel {old} by hand",
        /// Cancel-first: the old order `old`'s cancel unconfirmed for `secs`; nothing was placed.
        ModifyCancelUnconfirmed { old: Box<str>, secs: i64 } => outcome OutcomeUnknown,
            "execution.modify.cancel_unconfirmed":
            "the venue did not confirm the cancel of {old} for {secs} s, so nothing was placed and the order is left \
             as it is; if it is cancelled later it is GONE and must be placed again",
        /// A restart cut the cancel-first move of `old`, and nothing proved its end: nothing was placed.
        ModifyResumeUnconfirmed { old: Box<str> } => outcome OutcomeUnknown,
            "execution.modify.resume_unconfirmed":
            "a restart cut the move of {old} while its cancel was out, and its end is unconfirmed: nothing was placed; \
             check the open orders: if {old} still rests it is unchanged, else the order is GONE and must be placed \
             again",
        /// A cancel withdrew the resumed cancel-first move of `old` before its end was proven: nothing was placed.
        ModifyWithdrawnUnproven { old: Box<str> } => outcome OutcomeUnknown,
            "execution.modify.withdrawn_unproven":
            "the move of {old} was withdrawn before its old order's end was proven: nothing was placed; a reconcile \
             pass will tell whether {old} still rests, or check the open orders: if it does, cancel it again",
        /// The old order `old` filled during the modify, before any replacement was placed.
        ModifyOldFilled { old: Box<str> } => "execution.modify.old_filled":
            "the order {old} FILLED before it could be changed; nothing is left to move",
        /// [`Self::ModifyOldFilled`] after the replacement was placed: it is being cancelled.
        ModifyOldFilledReplacementCancelled { old: Box<str> } => "execution.modify.old_filled_replacement_cancelled":
            "the order {old} FILLED before it could be changed; nothing is left to move and the replacement is being \
             cancelled",
        /// The old order `old` was cancelled by someone else during the modify, before any replacement was placed.
        ModifyOldGone { old: Box<str> } => "execution.modify.old_gone":
            "the order {old} was cancelled by someone else before it could be changed",
        /// [`Self::ModifyOldGone`] after the replacement was placed: it is being cancelled.
        ModifyOldGoneReplacementCancelled { old: Box<str> } => "execution.modify.old_gone_replacement_cancelled":
            "the order {old} was cancelled by someone else before it could be changed; the replacement is being \
             cancelled",
        /// The replacement `new` ended on its own while the old order `old` was moved; `old` is cancelled too.
        ModifyNewGone { new: Box<str>, old: Box<str> } => "execution.modify.new_gone":
            "the replacement {new} ended on its own (cancelled or expired) while {old} was being moved; {old} is \
             cancelled too, nothing of this order rests",
        /// New-first: the old order `old` is cancelled and the replacement `new` is gone as well.
        ModifyBothGone { old: Box<str>, new: Box<str> } => "execution.modify.both_gone":
            "the old order {old} was cancelled and the replacement {new} is gone as well: NOTHING of this order \
             rests, place it again",
        /// Cancel-first: the old order `old` is gone (cancelled, expired or liquidated) with `filled` filled, leaving
        /// nothing to place (what is left is nothing or floors to no whole lot).
        ModifyGoneNothingLeft { old: Box<str>, filled: f64 } => "execution.modify.gone_nothing_left":
            "the order {old} is gone with {filled} filled: nothing is left to place",
        /// A modify of an emulated parent, `order` naming it as its engine does (`crate::emulated::modify_refusal`).
        EmulatedModify { order: String } => outcome NotSent, "execution.modify.emulated":
            "order {order} NOT modified: it is an emulated order (its venue does not hold the kind), so it cannot be \
             changed: cancel it and send it again",
    }
}

/// The `Canceled` a strategy hears when the law of its emulated order ended it short, `ended` its law's end
/// ([`crate::emulated::OrderEmulationLaw::ended`], the error the live core journals), the same on both engines.
/// Cold: once per such end.
pub fn law_ended(ended: &crate::emulated::OrderEmulationEnded) -> vike_model::OrderEventKind {
    let error = ended.error_code();
    vike_model::OrderEventKind::Canceled {
        cause: vike_model::events::CancelCause::Node,
        error: Some(vike_errors::NestedError::new(error)),
    }
}

/// The words the error renders on the [`Event::OrderModifyRejected`] for an order whose lifetime nobody knows
/// (`vike_model::OrderRecord`'s `lifetime_unknown`), when the modify would send a lifetime: the registry's
/// default would replace the order's own in silence.
pub const MODIFY_LIFETIME_UNKNOWN_REASON: &str = "this order came back from the venue after a restart and \
     nothing remembers its lifetime, and this modify would send one, so it was NOT sent and the order keeps \
     its terms: cancel it and place the new terms";

/// The words the error renders on the [`Event::OrderModifyRejected`] for a modify of a trigger this client cannot move
/// in place: `ExecutionClient::modify_trigger`'s default answer, after the venue name and a colon.
pub const TRIGGER_MODIFY_UNSUPPORTED_REASON: &str = "this venue's adapter cannot move a resting \
     order's trigger in place, so nothing was sent and the order keeps its terms: cancel it and place \
     one at the new trigger";

/// The words the error renders on the [`Event::OrderModifyRejected`] for a modify that names a trigger price the order
/// cannot take: its kind has no trigger, or its trigger has fired and it rests as the limit it released.
pub const TRIGGER_MODIFY_NO_TRIGGER_REASON: &str = "this order has no trigger to move (its kind has \
     none, or its trigger has fired), so nothing was sent and the order keeps its terms";

/// The words the error renders on the [`Event::OrderModifyRejected`] for a modify that names a `new_price` on a
/// market-if-touched (a take-profit resting with no limit). Its one price is its trigger, and a limit
/// landed on it (`vike_model::modified_prices`) would turn it into a limit-if-touched: on a
/// cancel-then-new venue the replacement could then be refused AFTER the original was cancelled.
pub const MIT_PRICE_MODIFY_REASON: &str = "this market-if-touched order has no limit price to move, \
     so nothing was sent and the order keeps its terms: move its trigger with a new trigger price";

/// The words the error renders on the [`Event::OrderModifyRejected`] for a modify of a trailing order
/// (`OrderType::is_trailing`). No adapter moves a resting trailing order in place, and a cancel-then-new
/// would restart its trail from the price at placement, so the stop could step back: a price, an
/// activation, a trail or an offset is never moved, and its size moves only on a client that declares
/// its own modify convention (the paper book, in place). The paper book refuses in these words too.
pub const TRAILING_MODIFY_REASON: &str = "a resting trailing order is not changed in place, and placing \
     it again would restart its trail, so nothing was sent and the order keeps its terms: cancel it and \
     place a new one";

/// The words the error renders on the [`Event::OrderModifyRejected`] for a modify that names a price or a trigger price
/// on an ADJUSTABLE stop (`OrderRequest::adjust`). Once its level is reached the order becomes its
/// target in place (`vike_model::apply_stop_adjust`: another stop, a stop-limit or a trailing stop),
/// so the price named has no one meaning, and a re-place would have to restate an adjustment the venue
/// may already have made. Its size moves only on a client that moves it in place (the paper book). The
/// paper book, this engine's modify and its cancel-then-new plan refuse in these words.
pub const ADJUSTABLE_MODIFY_REASON: &str = "an adjustable stop's price is not changed: its adjustment \
     may already have made it another stop, a stop-limit or a trailing stop, so nothing was sent and \
     the order keeps its terms: cancel it and place a new one";

/// The case a modify is judged in by [`modify_prices_admitted`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModifyPricesCase {
    /// The order's trigger has fired: a trigger kind rests as the limit it released, with no trigger to move.
    pub fired: bool,
    /// The client moves the order in place (a native modify), not by a cancel then a new order.
    pub in_place: bool,
}

/// The modify verb's own refusals, ONE law for this engine's modify ([`Engine::modify_order_with_trigger`]), its
/// cancel-then-new plan ([`Engine::plan_replacement`]) and the simulator's order seam (`vike_simulator`'s
/// `OrderBroker::modify`), judged in this order: a new price on a market-if-touched
/// ([`MIT_PRICE_MODIFY_REASON`]), a trailing order ([`TRAILING_MODIFY_REASON`]) and an adjustable stop
/// ([`ADJUSTABLE_MODIFY_REASON`]), the last two passing only a size-only change on a client that moves the order
/// in place ([`ModifyPricesCase::in_place`]), then a trigger price named on an order with no trigger to move
/// (`seam_prices`: its kind has none, or it fired, [`ModifyPricesCase::fired`]). The order is its type, its `price`
/// as its request states it and whether it is adjustable. `Ok` is the modify's two prices in the client seam's terms.
pub fn modify_prices_admitted(
    (order_type, price, adjustable): (&vike_model::OrderType, Option<f64>, bool),
    ModifyPricesCase { fired, in_place }: ModifyPricesCase,
    (new_price, new_trigger_price): (Option<f64>, Option<f64>),
    venue: vike_model::Venue,
) -> Result<(Option<f64>, Option<f64>), RefusalExecutionOrder> {
    let priced = new_price.is_some() || new_trigger_price.is_some();
    if mit_price_modify(order_type, price, new_price) {
        return Err(RefusalExecutionOrder::MitPriceModify { venue });
    }
    if trailing_modify_refused(order_type, priced, in_place) {
        return Err(RefusalExecutionOrder::TrailingModify { venue });
    }
    if adjustable_modify_refused(adjustable, priced, in_place) {
        return Err(RefusalExecutionOrder::AdjustableModify { venue });
    }
    seam_prices(order_type, fired, new_price, new_trigger_price)
        .ok_or(RefusalExecutionOrder::TriggerModifyNoTrigger { venue })
}

/// Is this modify of a trailing order refused ([`TRAILING_MODIFY_REASON`])? Every one is, except a
/// size-only change (`priced` false) on a client that moves it in place (`in_place`).
fn trailing_modify_refused(
    order_type: &vike_model::OrderType,
    priced: bool,
    in_place: bool,
) -> bool {
    order_type.is_trailing() && (priced || !in_place)
}

/// Is this modify of an ADJUSTABLE stop refused ([`ADJUSTABLE_MODIFY_REASON`])? As a trailing order's:
/// every one is, before and after its adjustment, except a size-only change on a client that moves it
/// in place (`in_place`).
fn adjustable_modify_refused(adjustable: bool, priced: bool, in_place: bool) -> bool {
    adjustable && (priced || !in_place)
}

/// Does this modify name a `new_price` on a market-if-touched ([`MIT_PRICE_MODIFY_REASON`]): a take-profit whose
/// request states no limit `price`?
fn mit_price_modify(
    order_type: &vike_model::OrderType,
    price: Option<f64>,
    new_price: Option<f64>,
) -> bool {
    *order_type == vike_model::OrderType::TakeProfit && price.is_none() && new_price.is_some()
}

/// Has this resting order's trigger fired? `OrderTriggered`, or any fill (only a fired trigger order
/// has one): a stop-limit or a take-profit then rests as the plain limit it released.
fn trigger_fired(status: vike_model::OrderStatus, filled_qty: f64) -> bool {
    status == vike_model::OrderStatus::Triggered || filled_qty > 0.0
}

/// A modify's two prices in the CLIENT seam's terms, `(new_price, new_trigger_price)`. A stop's one price
/// is its trigger and rides `new_price`, as it always has (an explicit trigger wins,
/// `vike_model::modified_prices`), so a trigger reaches `ExecutionClient::modify_trigger` only on a
/// stop-limit or a take-profit. With no trigger named this is `(new_price, None)` for every kind. `None`
/// when a trigger price is named on an order with no trigger to move: its kind has none, or `fired`.
fn seam_prices(
    order_type: &vike_model::OrderType,
    fired: bool,
    new_price: Option<f64>,
    new_trigger_price: Option<f64>,
) -> Option<(Option<f64>, Option<f64>)> {
    if vike_model::modified_price_is_trigger(order_type) {
        return Some((new_trigger_price.or(new_price), None));
    }
    let (limit, trigger) = vike_model::modified_prices(order_type, new_price, new_trigger_price);
    if new_trigger_price.is_some() && (trigger.is_none() || fired) {
        return None;
    }
    Some((limit, trigger))
}

/// True when locally-folded `local` and venue-truth `venue` differ by more than the reconcile
/// drift tolerance — the single decision site for [`Engine::diff_snapshot`].
#[inline]
fn drift_diverges(local: f64, venue: f64) -> bool {
    (local - venue).abs() > DRIFT_ABS_TOLERANCE + DRIFT_REL_TOLERANCE * venue.abs()
}

/// **The gate's per-order WARN of a denied submit**, the one spelling of the line. [`Engine::submit_order`] and the
/// batch say it for every denial; `vike_core`'s strategy path says a streak's first and counts the rest
/// (`crates/vike-core/src/runtime/cold/denial_streaks.rs`'s `log_strategy_denial`). Per-ORDER, never per-tick:
/// fault-adjacent, off the measured hop. `reason` is put into words only when the line is written.
#[cold]
#[inline(never)]
pub fn warn_order_denied(order_client_id: &dyn std::fmt::Display, reason: &dyn std::fmt::Display) {
    tracing::warn!(target: "vike_execution::risk", order_client_id = %order_client_id, reason = %reason, "order denied by RiskGate");
}

/// [`warn_order_denied`] for a denied MODIFY: the engine's modify gate says it unless the caller took the denial
/// ([`Engine::modify_denial_for_caller`]).
#[cold]
#[inline(never)]
pub fn warn_modify_denied(order_client_id: &dyn std::fmt::Display, reason: &dyn std::fmt::Display) {
    tracing::warn!(
        target: "vike_execution::risk",
        order_client_id = %order_client_id,
        reason = %reason,
        "modify denied by RiskGate",
    );
}

/// **Who says a modify's pre-trade denial** ([`Engine::modify_denial_for_caller`]): the gate's, and the spot cash
/// rules' ahead of it.
#[derive(Debug, Default)]
pub enum ModifyDenialSlot {
    /// The engine says each one per order ([`warn_modify_denied`]): every caller but one.
    #[default]
    Unarmed,
    /// `vike_core`'s strategy path took the denial of the modify in progress, and none came yet.
    Armed,
    /// The denial the caller takes, unsaid: its lane and the typed refusal (put into words only by the line that
    /// says it).
    Denied(Option<RefusalOrderDenial>, RefusalExecutionRisk),
}

/// Live composition root. Drive orders with `submit_order`; read `.account` / `.registry`.
pub struct Engine<C: ExecutionClient> {
    pub account: Account,
    /// Read-side price board: per-source price cells the resolver walks on COLD paths only. Fed
    /// alongside `account.set_mark` at the write sites; never read in the fold. Deliberately
    /// outside `EngineSnapshot` (journal hash-fence freeze).
    pub price_board: crate::price_board::PriceBoard,
    /// Resolver knobs for the ENGINE-INTERNAL decision sites (the pre-trade gate's
    /// `resolved_equity` / `resolved_margin_in_use_by` reads). The runtime sets it from
    /// `CoreConfig::price_config` at spawn, the source every vike-core caller passes, so one config
    /// governs every resolver read. Default permissive (mark enabled, no freshness windows). NOT
    /// serialized: config, re-imposed by the runtime on restore like `equity_seed`.
    pub price_config: crate::price_board::PriceBoardConfig,
    pub gate: RiskGate,
    pub client: C,
    /// The journal's send fence (decision 0279), run by [`Self::fence_send`] before every
    /// call that sends an order effect out through `client`. `None` (the default) waits for nothing.
    pub send_fence: Option<OrderSendFence>,
    /// The CANONICAL venue id (`"binance"`): the key every per-venue capability table is looked
    /// up under ([`vike_venues::capabilities_for`], [`vike_venues::modify_semantics`],
    /// [`vike_venues::commission_schedule_for`], `vike_venues::venue_time_in_force::venue_time_in_force`,
    /// [`fn@vike_venues::venue_margin_support`]), and the label of this engine's `Account` position
    /// keys, its registry's `OrderRequest::venue`s and its published `VenueBlock::venue`, so every
    /// self-comparison in this file reads THIS field, not [`Self::route_key`].
    ///
    /// ⚠ It must stay a roster id ([`vike_model::VENUES`]). Every one of those tables is
    /// fail-closed on a miss — `capabilities_for` answers `VenueCapabilities::UNSUPPORTED` (preflight rejects every
    /// order) and `modify_semantics` answers `ModifySemantics::Unknown`, which SILENTLY changes what
    /// a modify's quantity means. So an account-distinguishing label goes on [`Self::route_key`]:
    /// decorating THIS field is the `"binance#2"` trap, gated by
    /// `crates/vike-execution/tests/engine/route_key.rs`.
    pub venue: vike_model::Venue,
    /// The ROUTING key: which ACCOUNT's engine this is, so which engine an inbound venue-tagged payload
    /// belongs to, unique per venue ACCOUNT rather than per venue. `vike_core`'s
    /// `CoreThread::engine_index_for_route_key` matches on this and nothing else.
    ///
    /// **Typed** ([`vike_model::accounts::account_keys::AccountRef`], `Copy`): a venue and an interned
    /// label, compared without reading text (the owner's rule of 2026-11-27). Its WORD
    /// ([`vike_model::accounts::account_keys::AccountRef::word`], `binance`, `bybit#DEMO`) is text only
    /// at a boundary: a log line, a refusal sentence, the journal's `crate::EngineSnapshot::route_key`.
    ///
    /// **Not a synonym of [`Self::venue`].** `venue` answers "what does this venue support" (shared
    /// by every account on it), `route_key` "which of this process's engines is this fill for". As
    /// one field, two accounts of one venue could not share a process: labelling both `"binance"`
    /// folded both accounts' fills into the first match's book (and reconcile's `PositionDrift`
    /// rewrote each onto the other's number), while `"binance#2"` broke every capability lookup.
    ///
    /// [`Self::new`] seeds the venue's DEFAULT account
    /// ([`vike_model::accounts::account_keys::AccountRef::sole_account_of`]); the mount sets a labelled
    /// account's key after it (`vike_tradehub_core`'s `assemble_engine`, from the account row's label),
    /// and [`Self::from_snapshot`] reads it back from the journal. A label is `[A-Z0-9]+`, so the word is
    /// path-safe: `vike_boot::live_lock::LiveLock::acquire` names its `LIVE-<word>.lock` sentinel after it.
    pub route_key: vike_model::accounts::account_keys::AccountRef,
    /// **This engine STANDS IN for [`Self::route_key`]'s account without being its book**: `vike_core`'s
    /// placeholders (an account that did not start, a core with no account at all) and a replay core's
    /// primary restored from a journaled TOMBSTONE (a stopped primary a newer engine of its account replaced).
    /// No route-key lookup answers it (`vike_core`'s `engine_index_for_route_key` skips it), so its key
    /// can be the account's own and still never take that account's payloads.
    ///
    /// The typed form of what the text key's [`crate::RETIRED_ROUTE_KEY_SUFFIX`] said: its journal snapshot carries
    /// its key and [`crate::EngineSnapshot::stand_in`] ([`Self::journal_snapshot`], journal format 40) and is read back
    /// a stand-in by [`Self::from_snapshot`]. `false` from [`Self::new`]; `state_hash` hashes it only as the word a
    /// build before format 40 wrote (`EngineSnapshot::route_word`).
    pub stand_in: bool,
    /// The mounted symbol, interned at [`Self::new`]; serialized (in [`crate::EngineSnapshot`]) as its text.
    pub symbol: vike_marketdata::Symbol,
    /// **The tier of the account this engine runs** — and so what its orders go to, since an
    /// account runs at the tier its active row states or not at all (decision 0156): `paper` is a
    /// simulated book (no order leaves the process), `demo` the venue's demo/testnet/sandbox
    /// account, `live` a real-money one. Published per account as [`crate::VenueBlock::tier`].
    ///
    /// Set by the mount (`vike_tradehub_core`'s `assemble_engine` and `paper_engine`) through
    /// [`Self::set_tier`], the one place that builds an engine around a venue client. [`Self::new`]
    /// seeds `Paper` whatever client it is handed; nothing infers the tier from the client.
    /// [`Self::from_snapshot`] takes it from the snapshot when that carries one
    /// ([`crate::EngineSnapshot::tier`]) and seeds `Paper` otherwise.
    ///
    /// ⚠ **`Paper` is the SEED, not proof**: an engine that says `Paper` has not been shown to be a
    /// simulated book. A caller that builds an engine around a real client must set this itself.
    /// (`EngineMode`, the second paper/demo/live enum that once stood here to name a paper
    /// engine under a `live` account, went with decision 0156.) Only a tier that was SET (or that
    /// is not `Paper`) is written to the snapshot, so a boot restore can tell "this was a paper
    /// book" from "nobody said".
    pub tier: vike_model::AccountTier,
    /// Set by [`Self::set_tier`]: the mount TOLD this engine its tier. It decides one case alone,
    /// `Paper`: [`crate::EngineSnapshot::tier`] is written when the tier is anything but `Paper`, or
    /// when this is set, so an engine that was never told (the seed) writes nothing and keeps its
    /// canonical JSON, while a `paper` account's engine says so.
    tier_set: bool,
    /// The effective commission schedule the mount resolved for this engine: the LIVE account-actual rate
    /// when a `ReconcileClient::fetch_commission_rates` producer returned one, else the static
    /// [`vike_venues::commission_schedule_for`] default. Read-only, for cost display (the snapshot's
    /// `VenueBlock.commission_schedule`); it does NOT drive the fold — live fills report the venue's real
    /// commission and a paper engine's `ExecutionClientPaper` carries its own schedule. `None`
    /// until the mount sets it (a GUI-only / test engine never does).
    pub commission_schedule: Option<vike_model::CommissionSchedule>,
    /// `Account::apply_account_state` quote-asset selector (default `DEFAULT_QUOTE_ASSET`, a guess).
    /// It is also THE ACCOUNT'S CURRENCY, the one every foreign-quoted symbol's rate is expressed in;
    /// read [`Self::account_currency_known`] before trusting it as that, and set it with
    /// [`Self::set_account_currency`], which also normalises the code.
    pub quote_asset: vike_model::Asset,
    /// Set by [`Self::set_account_currency`]: the node TOLD this engine its currency. It is read only
    /// through [`Self::account_currency_known`], which also counts any `quote_asset` other than the
    /// constructor's guess as told, so the flag decides one case alone: an account whose real
    /// currency IS `"USDT"`. That is why it is the only part of this fact in `EngineSnapshot`
    /// (`account_currency_set`, written for that case only): the rest is `quote_asset`, which the
    /// snapshot always carried, so a replay takes the verdict the live engine took and no engine
    /// that was never told, or told another currency, changes a byte of its canonical JSON.
    account_currency_set: bool,
    /// Set by [`Self::set_account_currency_assumed`]: the currency the node told this engine ([`Self::set_account_currency`]) is
    /// only the ruling's ASSUMED USD (the venue stated none, or the read failed: decision 0189), not the venue's
    /// word. PRESENTATION only (`VenueBlock::currency_assumed`): nothing folds on it, so it is neither journaled nor in
    /// `EngineSnapshot`, and the assembly that told the currency tells this again at every start.
    account_currency_assumed: bool,
    /// Set by [`Self::set_native_time_release`]: this account's VENUE holds a TIME-only release itself (decision
    /// 0267's 2.6: IBKR's `goodAfterTime`). Configuration the assembly tells at every start, carried in
    /// [`crate::EngineSnapshot::native_time_release`] (not hashed) so a replay core rebuilt from a `Snapshot` decides
    /// a submit's release as the live engine did.
    native_time_release: bool,
    /// The 2-character ACCOUNT CODE this engine stamps into its order client ids (decision 0270: base36 of the
    /// account's vike.db `account.id`), set by the composition root; `OrderClientIdAccountCode::NONE` (`00`) until it is.
    /// Configuration, never read by the fold: carried in [`crate::EngineSnapshot::account_code`] (not hashed)
    /// so a replay core rebuilt from a `Snapshot` builds the minting plan the live engine had.
    pub account_code: vike_model::orders::client_id::OrderClientIdAccountCode,
    /// The LENGTH of the venue's configured broker code (Binance's `BINANCE_BROKER_CODE`; never the value), the
    /// input the engine's id shape is fitted to (decision 0270); `0` for none. Carried like
    /// [`Self::account_code`].
    pub broker_code_len: u8,
    /// **When this process started the account's link to its venue** (wall clock, ms): set by the composition
    /// root right before it asks its backend for the account's venue adapter (`vike_tradehub_core`'s
    /// `make_engine_for_account`, the boot's and a hot start's one path), so the link came up at or after it.
    /// `None` for an engine no venue link was started for (paper, a replay core's, a test's). Read by ONE cold step,
    /// the reconcile pass's booking of our own fills that landed while the node was down (`vike_core`'s
    /// `book_own_fills_filled_while_down`, decisions 0043 and 0120 as amended 2026-11-20), whose window ends at the
    /// earliest of these over the engines that may share the account's book ([`Self::venue_book`]). Configuration:
    /// never read by the fold, never in `EngineSnapshot` or `state_hash`, not journaled.
    pub venue_link_started_ms: Option<i64>,
    /// **The venue BOOK this engine's account trades**, as the arming table resolved it: the identity the
    /// shared-book warning compares (`vike_config::shared_books`), set by the composition root beside
    /// [`Self::venue_link_started_ms`]. `None` when it could not be told (a venue whose credentials name no account
    /// and no book was recorded) or no venue link was started. Read by the same cold step only: an engine of the same
    /// venue and tier on the same book, or on a book either side cannot tell, may fold the account's fills, so its
    /// link start bounds the window too. Configuration like [`Self::venue_link_started_ms`].
    pub venue_book: Option<vike_model::BookId>,
    /// [`Self::ledger_currency_key`]'s answer, kept so the publish interns nothing (it runs per event on a
    /// sporadic feed). Derived from `quote_asset` and `account_currency_set` by `refresh_ledger_currency`, which
    /// the three places that write them call: the constructor, [`Self::set_account_currency`] and
    /// [`Self::from_snapshot`]. ⚠ A direct write to `quote_asset` does not refresh it; say a currency
    /// through `set_account_currency`.
    ledger_currency: crate::Interned,
    /// perp: force reduce_only on submit_close flattens (read by the GUI ticket path)
    pub reduce_only_on_close: bool,
    /// Every order this engine holds, ended ones too (decision 0207), with the index of the live ones the
    /// per-publish and per-submit walks read ([`OrderRegistryOrders::live`]).
    pub registry: OrderRegistry<C::Sessions>,
    pub trading_state: TradingState,
    /// wall-clock the runtime stamps before each dispatch (persistence `updated_ts`)
    pub now_ms: i64,
    /// When true (a REPLAY core's engines only: `vike_core`'s assembly sets it), every pre-trade decision that read
    /// data the command journal does not hold, a mark, a price or a book (`RiskGate::last_verdict_read_market_data`,
    /// the paper cash rule's prices, and the mark floor a snapshot-built engine never runs), files its order client
    /// id in [`Self::market_dependent`]: a replay may decide such an order otherwise than the live core did, so its
    /// execution reports are not regenerated (package 2's C.1b). Default false: the live engine pays one bool per
    /// order and files nothing.
    pub record_market_dependent: bool,
    /// The orders whose pre-trade decision read market data, while [`Self::record_market_dependent`].
    pub market_dependent: Vec<OrderIdKey>,
    /// When true (the runtime sets it iff a strategy is mounted), every fill the account fold
    /// ACCEPTS (post-dedup) is also buffered in `applied_fills` for `Strategy::on_fill`
    /// delivery. Capturing at the one `apply_fill` site means a WS reconnect replay can never
    /// double-fire the handler. Default false so a GUI-only engine never grows the buffer.
    pub collect_applied_fills: bool,
    /// fills accepted since the runtime last drained (see `collect_applied_fills`)
    pub applied_fills: Vec<AppliedFill>,
    /// NON-FILL order-lifecycle transitions (accept/reject/deny/cancel/expire) captured for
    /// `Strategy::on_order_event` delivery, gated by the SAME `collect_applied_fills` flag. Each
    /// carries the order's (venue, symbol) so the runtime routes it to the owning mount like
    /// `applied_fills`. Not serialized (deliveries are not replayed).
    pub order_events: Vec<OrderEventOut>,
    /// seed for the per-fill `equity_after` snapshot (the runtime's `seed_cash`)
    pub equity_seed: f64,
    /// **A COIN LEDGER's configured seed held in its settle coin** (decision 0258): the seed divided by the coin's
    /// price at the core's first risk pass (bar or clock) that can price it, whether or not the drawdown latch is
    /// armed ([`Self::hold_seed_in_coin`]), worth that coin at every later price. `None` until then and on every
    /// other engine. The latch's base and the sizing cap
    /// ([`Self::cap_at_coin_seed`]) read it. Core-local, NOT serialized: a restart converts the seed again.
    pub coin_seed: Option<f64>,
    /// Multi-symbol opt-in (RUST-NATIVE): additional symbols this engine accepts venue events for
    /// (fills/funding/liquidations fold into the one multi-symbol Account). Empty (default) = the
    /// single-symbol filter. PRIVATE so its interned twin cannot drift: read it with
    /// [`Self::extra_symbols`], write it with [`Self::set_extra_symbols`] / [`Self::push_extra_symbol`].
    extra_symbols: Vec<vike_marketdata::Symbol>,
    /// [`Self::extra_symbols`] as a set: what [`Self::accepts_symbol_key`] looks a handle up in, one
    /// probe of its stored hash (`WordHash`, no text read) however many symbols the engine takes. Written only
    /// beside `extra_symbols`. A map to `()` asked with `get`, not a `HashSet`: `queries.rs`'s `extra_handles_hold`
    /// says why.
    extra_handles: std::collections::HashMap<
        vike_marketdata::Symbol,
        (),
        std::hash::BuildHasherDefault<vike_marketdata::WordHash>,
    >,
    /// One DENSE slot per account position, at the position's index in `account.positions` (its insertion order, the
    /// order every equity sum folds in): the key it was filled for, the price-board cell its valuation reads and its
    /// contract value. The equity walks read a slot only when it is the position's and the board's cells and the
    /// contract values are as they were when it was filled (`valuation_key`); anything else is looked up by handle as
    /// before, so a stale slot (a restore, a `forget`, a test writing `positions`) is never read. Filled by
    /// [`Self::sync_valuation_slots`] when a position, a cell or a value appeared or moved; never on the walk.
    valuation_slots: Vec<valuation::ValuationSlot>,
    /// `(positions, board cells and generation, contract-value epoch)` when `valuation_slots` was filled.
    valuation_key: (usize, (usize, u64), u64),
    /// The fill scope ([`Self::open_fill_scope`]; the rule is the module doc of
    /// `crates/vike-execution/src/execution_engine/valuation/increment.rs`), its base and a plain moment's kept strategy
    /// equity ([`Self::moment_equity`]), boxed so the engine every lane walks grows by one pointer (rare state never in
    /// the hot struct: no unscoped fill reads it). Core-local: not in `EngineSnapshot`, not hashed, not journaled.
    equity_cold: Box<valuation::EquityIncrement>,
    /// [`Self::extra_symbols`] as the read model publishes it: the last list [`Self::published_extra_symbols`]
    /// was asked for, kept so a publish that finds the symbols unchanged shares it instead of copying
    /// every name. A cache of a public field that tests and builders assign directly, so it holds no
    /// state of its own: it is compared with the field on every read, never trusted, and it is outside
    /// `EngineSnapshot`. A `Mutex` only so the engine stays `Sync`; one thread reads it.
    extra_symbols_published: std::sync::Mutex<crate::SymbolList>,
    // There is no `seen_trade_ids` field: the bare-`Event::Fill` dedup ledger is `Account`'s own
    // set, consulted inside `Account::apply_fill`, so no path can bypass it and no second copy can
    // disagree; `Self::seen_trade_ids()` reads it through for the snapshot/`local_view`
    // (`EngineSnapshot::seen_trade_ids` on the wire). The two sets below guard DIFFERENT
    // aggregates: the `OrderRecord` FSM's `filled_qty`/`average_fill_price`, and the liquidation lane.
    // The FSM set maps each id to the engine day it was folded on, what the journal `Snapshot` windows it
    // by (`crate::account::fill_window`); the liquidation set is one id per liquidation and rides whole.
    // The FSM set grows by one id per fill wrap, like the account's, so it is the same
    // `TradeIdLedger`: its growth never rehashes every id on the core thread.
    seen_fsm_trade_ids: crate::account::trade_id_ledger::TradeIdLedger<u32>,
    /// A history core's engine over a book that mints every trade id once ([`Self::trust_own_book_trade_ids`]):
    /// the fills ITS OWN book emits skip both trade-id ledgers. `false` on every live engine.
    own_book_ids_unique: bool,
    /// True only while the core folds an event this engine's own client emitted, on an engine with
    /// `own_book_ids_unique` ([`Self::fold_own_book`]): what lets a fill skip the ledgers.
    folding_own_book: bool,
    /// How many days of fold [`Self::journal_snapshot`] keeps of the two trade-id sets: sized to the node's
    /// reconcile read-back by [`Self::size_fill_window`], [`crate::account::fill_window::WIDEST_WINDOW_DAYS`]
    /// until then. Configuration, carried in [`crate::EngineSnapshot::fill_window_days`] (not hashed) so a replay
    /// core keeps what the live engine kept; a boot restore leaves the mount's.
    fill_window_days: u32,
    /// The liquidation frames folded, by their typed trade id (a venue's text, typed once per liquidation).
    seen_liquidation_ids: HashSet<vike_model::events::TradeId>,
    /// How many ENDED orders the snapshot this engine was rebuilt from left out of its registry
    /// ([`crate::EngineSnapshot::ended_orders_left_out`]), so the next [`Self::journal_snapshot`] counts
    /// them too. `0` on every engine `new` built, and after `restore_runtime_state` (which restores no
    /// registry).
    ended_orders_left_out: u64,
    /// The fresh-mint members of the open modify chains the snapshot this engine was rebuilt from carried
    /// ([`crate::EngineSnapshot::chain_members`]), so a cancel naming a member the registry does not hold reaches its
    /// chain's live order. Empty on every engine `new` built.
    chains: OrderChainMembers,
    /// Count of terminal events that failed to apply while the order was still LIVE (a genuinely
    /// lost terminal — the order may be stranded). Benign idempotent replays on already-terminal
    /// orders are NOT counted. Read by monitoring/tests; never affects the fold.
    pub closing_events_dropped_order_still_live: u64,
    /// Count of lifecycle events whose order client id was not in the registry (pre-restart order absent from
    /// reconcile, external-account order, or a bug). The event is still dropped — this only makes
    /// the drop visible.
    pub events_dropped_order_unknown: u64,
    /// Count of venue LIVENESS/EXECUTION events (`OrderAccepted`/`OrderPartiallyFilled`/
    /// `OrderFilled`) dropped because the order was ALREADY terminalized via a KILL path
    /// (`Rejected`/`Canceled`/`Expired`/`Denied`): the signature of a premature terminal
    /// (classically the watchdog's stage-2 phantom-reject racing a slow venue confirm) leaving a
    /// real venue position STRANDED. `closing_events_dropped_order_still_live` misses it (its
    /// `!status_after.is_terminal()` guard is false once the order is terminal). Benign same-state
    /// terminal replays are NOT counted. Observability only: never changes WHAT is dropped. Not
    /// serialized (a live health signal, like `events_dropped_order_unknown`).
    pub events_dropped_order_already_closed: u64,
    /// HOSTILE-VENUE observability: count of money-lane events (`Fill`/`Funding`/`AccountState`/
    /// `PositionLiquidated`) refused because a folded f64 was NOT FINITE — see
    /// [`vike_model::FiniteNumbers`] for how `"NaN"` reaches a typed field off the wire, and why
    /// one such value poisons the ledger IRRECOVERABLY.
    ///
    /// **Never routine**: the other drop counters have benign explanations, a non-finite venue
    /// number has NONE, so the fold logs it at ERROR. Never affects anything but the one event it
    /// rejects.
    pub events_dropped_number_not_finite: u64,
    /// WHY a registry order was refused: the `error` of the `OrderRejected`, `OrderDenied` or
    /// `OrderModifyRejected` that refused it, keyed by order client id, for the published `OrderView::error`
    /// (`Engine::rejection`). No words: a screen renders the error (SPEC_NO_TEXT §5.2); a refusal that carried none
    /// keeps nothing. The FSM keeps no refusal (`OrderRecord` carries the request and the lifecycle state only),
    /// and the refusal otherwise lives only in the event journal. A SIDE TABLE on purpose: it is
    /// not in `EngineSnapshot`, `state_hash` or the journal's `Snapshot`, so nothing recorded moves;
    /// a restored order is therefore listed without one. Bounded at
    /// `MAX_REJECTION_REASONS`, oldest evicted. A gate veto never enters the registry (it has
    /// no `OrderView` row), so its refusal is not here. Written only on a rejection, never on the
    /// per-message path. The error is a `KeptError`: held for the node's life, its words must not be
    /// handles into the bounded text table (`crates/vike-errors/CLAUDE.md`).
    rejection_reasons: queries::KeyedTable<vike_errors::KeptError>,
    /// The LIMIT price of the MODIFY this engine sent to the venue on each order and the venue has not
    /// answered yet (`OrderModified` / `OrderModifyRejected` forget it), with the engine clock of the
    /// send, keyed by order client id, for the published `OrderView::pending_price`. The registry keeps
    /// the resting terms until the venue confirms, and the published snapshot is coalesced on top of
    /// that, so a reader that sizes a qty-only modify (the control door) would otherwise price it at a
    /// stale limit. A SIDE TABLE on purpose, like `rejection_reasons`: not in `EngineSnapshot`,
    /// `state_hash` or the journal's `Snapshot` (a restart has no modify in flight). Written only by
    /// `modify_order` and cleared on the two modify answers, never on the per-message path; bounded at
    /// `MAX_PENDING_MODIFIES` (oldest evicted) and read only for `PENDING_MODIFY_TTL_MS`, so an answer
    /// that never comes cannot leave a price behind for good (the next priced modify also sweeps the
    /// entries past it and those of orders that ended unanswered). Only a modify of the LIMIT price is
    /// kept (`vike_model::modified_price_is_trigger`): a stop's modify moves its trigger, which the
    /// view's `price` does not carry.
    pending_modify_price: queries::KeyedTable<(f64, i64)>,
    /// The side tables no publish and no message reads ([`EngineCold`]), boxed so the engine every lane walks holds
    /// one pointer for them, as [`Self::equity_cold`] does. The two a publish reads (`rejection_reasons`,
    /// `pending_modify_price`, per order row) stay above.
    cold: Box<EngineCold>,
    /// The VENUE's own net position per symbol, as the last reconcile pass for this account
    /// reported it (`vike_core`'s `reconcile_reports` replaces the whole map each pass; empty until
    /// the first). It is EVIDENCE for one decision only: [`Self::cover_position_size_of_key`], which lets a
    /// reduce-only order close a position the venue holds and this book has not folded (reconcile
    /// HOLDS it under `quarantine`) instead of being refused as an opening order by the
    /// account-exposure lane. Never read by the fold, never in `EngineSnapshot` or `state_hash`; a
    /// replay rebuilds it from the journaled `ReconcileReports`.
    pub venue_reported_positions: std::collections::HashMap<vike_marketdata::Symbol, f64>,
    /// The venue's own "nothing to reduce" answers to this engine's reduce-only closes, waiting for
    /// the core's cold sweep to take them (`Engine::take_nothing_to_reduce`). Written only
    /// on a typed rejection (`RejectCause::NothingToReduce`), from the same cold `OrderRejected` arm
    /// of the lifecycle fold that records `rejection_reasons`; never on the per-message path. Not in
    /// `EngineSnapshot`, `state_hash` or the journal's `Snapshot` (the claim is re-derived by the next
    /// refused close), so nothing recorded moves.
    nothing_to_reduce: Vec<NothingToReduce>,
    /// The fills the account refused as UNPROVEN (`crate::account::FillFold::Unproven`: no stamp, an id the
    /// windowed ledger does not hold), waiting for the core to hold them for the operator
    /// ([`Self::take_unproven_fills`]). Written only by the cold refusal of the `Fill` arm, never on an
    /// ordinary fill; not in `EngineSnapshot`, `state_hash` or the journal's `Snapshot`, like `nothing_to_reduce`
    /// (a refold refuses the same fill and parks it again).
    unproven_fills: Vec<vike_model::events::FillEvent>,
    /// **The route key of the engine whose book shares this engine's ACCOUNT-exposure ceiling**, or
    /// `None` (every engine but one): the Binance lane twin names its parent (the bare venue id), the
    /// two engines being one row of the account table over one set of keys and one stated
    /// `max_exposure`. The ceiling is armed per engine, so each of the two judged only its own book
    /// and the row's combined bound was twice the figure (decision 0184). Configuration, set by the
    /// mount that builds the twin (`vike_tradehub_core`'s `assemble.rs`) and read by ONE cold timer
    /// of the core (`vike_core`'s `refresh_exposure_pairs`), which resolves the partner by this key and
    /// hands each of the two the other's exposure as [`Self::sibling_exposure`]. Never read by the
    /// fold, never in `EngineSnapshot` or `state_hash`, not journaled.
    pub exposure_partner: Option<vike_model::accounts::account_keys::AccountRef>,
    /// **The partner engine's gross exposure** (positions and live un-filled orders, as the account
    /// ceiling counts them: [`Self::resolved_account_exposure_excluding`] over its whole book), as the
    /// core last handed it over (about once a second), and `0.0` for an engine with no partner or
    /// before the first hand-over. The engine's `risk_context` adds it to the exposure the ceiling counts,
    /// inside the branch that runs only when the ceiling is armed, so the row is bounded by ONE
    /// figure. Only a finite number is ever written (a partner book the core cannot value leaves the
    /// last finite figure standing: a pair that cannot be valued is no worse than the 2x it
    /// replaces). Configuration-like state: never in `EngineSnapshot` or `state_hash`, not journaled
    /// (a replay has no marks either, so a replayed verdict that counted it is the class of every
    /// mark-dependent cap).
    pub sibling_exposure: f64,
    /// The order client id of the order the submit in progress REPLACES: `vike_core`'s cancel-then-new machine
    /// (`crates/vike-core/src/runtime/cold/modify.rs`'s `place_replacement`) sets it around the
    /// replacement's submit and clears it after. A replacement placed new-first (a reduce-only stop on a
    /// cancel-then-new venue) has both orders live for a moment, so the spot rule
    /// (`Engine::cash_oversell_denial`) leaves this one out of the sells already out. Transient: never in
    /// `EngineSnapshot` or `state_hash`, not journaled (a replay re-runs the same cancel-then-new code).
    pub replacing: Option<OrderIdKey>,
    /// The other legs of the linked group (one order list or bracket) of the order the submit in progress
    /// places: `vike_core`'s contingency drive sets it around a linked leg's submit and clears it after. The
    /// spot rule (`Engine::cash_oversell_denial`) counts the group at its largest single claim, not
    /// the sum of its legs (a ladder's stop and its targets each cover the position, and an OUO fill takes
    /// from the others what it fills). Transient as [`Self::replacing`].
    pub linked_exits: Option<LinkedExits<OrderIdKey>>,
    /// **A modify's pre-trade denial left for the CALLER to say** (`modify denied by RiskGate`): the gate's and the spot
    /// cash rules' alike. [`ModifyDenialSlot::Unarmed`] for every caller but one: the modify gate (`gate_modify`) says
    /// each denial per order ([`warn_modify_denied`]). `vike_core`'s strategy path arms it around one modify and takes
    /// back the [`ModifyDenialSlot::Denied`] unsaid, to say a streak's first and count the rest
    /// (`crates/vike-core/src/runtime/cold/denial_streaks.rs`'s `judged_modify`), under a drop guard (`ModifyDenialArmed`)
    /// so a panic cannot leave it armed. Transient as [`Self::replacing`].
    pub modify_denial_for_caller: ModifyDenialSlot,
    /// A PAPER engine's funding clocks, one per perpetual the core told it a funding rate for
    /// ([`Self::note_funding_rate`]); empty on every other engine. Snapshotted, NOT hashed
    /// (`crate::EngineSnapshot::funding_clocks`). Never read or written by the per-message fold: the
    /// funding-rate lane writes it, and only the cold `Funding` arm of the fold advances its
    /// `settled_timestamp`.
    funding_clocks: Vec<crate::FundingClock>,
}

/// The linked group of the order being placed ([`Engine::linked_exits`]): its legs in SETS, each
/// set's legs summing (a ladder's targets each hold a part) and the sets ALTERNATIVES to one another (the
/// stop, or the targets: whichever fills first takes the other's size), so the group claims the largest
/// set. `own` is the set the order being placed belongs to; the other order client ids are its live legs.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct LinkedExits<K = OrderClientId> {
    pub sets: Vec<Vec<K>>,
    pub own: usize,
}

/// **The engine's cold side tables** ([`Engine`]'s `cold`): written by a command's send and the cold answer arms of the
/// fold, read by the reconcile pass, the watchdog's own clock and a cancel-first modify, never per message. None is in
/// `EngineSnapshot`, `state_hash` or the journal's `Snapshot`.
#[derive(Default)]
struct EngineCold {
    /// The engine clock of the last MODIFY this engine sent on each order, or of the last modify
    /// ANSWER it folded (`OrderModified`, `OrderModifyRejected`), whichever is later, keyed by client
    /// order id: what a reconcile pass asks before it compares the order's terms with the venue's row
    /// ([`Engine::modify_settling`]). A row read before the venue took a modify, or before its answer
    /// folded here, disagrees with the book for a moment and is no drift. A SIDE TABLE like
    /// `pending_modify_price` (not in `EngineSnapshot`, `state_hash` or the `Snapshot`), written only by a
    /// modify send and the two answers' cold fold arm, never on the per-message path; bounded at
    /// `MAX_PENDING_MODIFIES` (oldest evicted) and swept of entries past `MODIFY_SETTLE_MS` at each write.
    modify_marks: queries::KeyedTable<i64>,
    /// The engine clock of the first CANCEL this engine sent on each order that the venue has not answered
    /// (`OrderCanceled` / `OrderCancelRejected` forget it), keyed by order client id: what the core's watchdog
    /// rung for unanswered commands reads (`vike_core`'s `sweep_unanswered_commands`, which also forgets an
    /// order that ended another way, so the fold's fill arms stay untouched). A SIDE TABLE like
    /// `pending_modify_price` (not in `EngineSnapshot`, `state_hash` or the journal's `Snapshot`: a restart
    /// has no cancel in flight), written only by a cancel send and the cold answer arms of the fold; a cancel
    /// sent while `MAX_UNANSWERED_COMMANDS` are unanswered is not noted.
    unanswered_cancels: queries::KeyedTable<i64>,
    /// [`Self::unanswered_cancels`] for a MODIFY (`OrderModified` / `OrderModifyRejected` forget it).
    unanswered_modifies: queries::KeyedTable<i64>,
    /// The FINAL filled quantity the venue's own cancel answer stated per order (`OrderCanceled::filled_qty`), keyed
    /// by order client id ([`Engine::filled_at_cancel`], read through [`Engine::final_filled`]): what a cancel-first
    /// modify sizes its replacement from beside the order's folded fills (`vike_core`'s `left_to_place`). A SIDE TABLE
    /// like `pending_modify_price` (not in `EngineSnapshot`, `state_hash` or the journal's `Snapshot`: a restart has no
    /// modify in flight, and a refold rebuilds it from the journaled cancel), written by the cold `OrderCanceled` arm
    /// of the fold for a cancel that states one and by a cancel-first modify, which pins the entry it awaits
    /// (`queries::CancelCount`); bounded at `MAX_PENDING_MODIFIES`, the oldest evicted that no modify awaits.
    filled_at_cancel: queries::KeyedTable<queries::CancelCount>,
    /// **The orders NO registry holds whose end a resumed modify awaits** (a cancel-first modify a restart cut, resumed by
    /// the boot: `crates/vike-core/src/runtime/cold/modify.rs`'s `restore_modifies`), each with what the venue said of it
    /// ([`UnheldCancel`], read through [`Engine::unheld_cancel`]): the fold drops an unknown order's lifecycle event, and
    /// only this keeps its answer (`Engine::note_unheld_cancel_end`, out of line in that drop). Empty on every engine
    /// whose core resumes no modify, so the drop pays one length read.
    unheld_cancels: Vec<(OrderIdKey, UnheldCancel)>,
    /// **What the account booked for the venue liquidation this engine folded last** ([`AppliedLiquidation`], read once
    /// through [`Engine::take_applied_liquidation`]): written by the `PositionLiquidated` arm of the fold at every
    /// liquidation it applies (`None` for another venue's), so a reader after an `Applied` fold never meets an older
    /// event's. A SIDE TABLE like the others here: a core reads it in the dispatch that folded the event.
    applied_liquidation: Option<AppliedLiquidation>,
    /// **The partner engine's open-position counts** ([`Engine::open_positions_excluding`] over its whole book), as
    /// the core last handed them over with [`Engine::sibling_exposure`] ([`Engine::set_sibling_open_positions`]),
    /// and zero for an engine with no partner or before the first hand-over. The engine's `risk_context` adds them
    /// to its own counts inside the branch that runs only when an open-position limit is stated (RISK-10), so the
    /// row's two engines are held to ONE limit; a symbol both hold is counted twice (errs high). Here, not beside
    /// `sibling_exposure`, because only a lane twin with a count limit reads it (`vike_core`'s `CoreHot` size
    /// fence). Configuration-like state: never in `EngineSnapshot` or `state_hash`, not journaled.
    sibling_open_positions: vike_risk::RiskOpenPositions,
}

/// What the venue said of an order NO registry holds whose end a resumed modify awaits (`EngineCold`'s `unheld_cancels`).
/// Its final filled quantity, when the cancel's answer states one, is `Engine::filled_at_cancel`'s.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct UnheldCancel {
    /// How it ended: `Filled`, `Canceled` or `Expired`; `None` until the venue says. A fill is never overwritten.
    pub end: Option<vike_model::OrderStatus>,
    /// It traded part of itself (an `OrderPartiallyFilled`), by a size that event alone does not total.
    pub traded: bool,
}

/// The bound on `Engine::rejection_reasons`: the newest this many refusals keep their
/// error.
const MAX_REJECTION_REASONS: usize = 1024;

/// The bound on `Engine::pending_modify_price`: the newest this many modifies in flight keep
/// their price.
const MAX_PENDING_MODIFIES: usize = 256;

/// The bound on `EngineCold::unanswered_cancels` and on `EngineCold::unanswered_modifies`: a command sent while this
/// many of its kind are unanswered is not watched (nothing is evicted, so a watched one is never forgotten).
const MAX_UNANSWERED_COMMANDS: usize = 4096;

/// How long (engine clock) a modify's price is published as pending when the venue has not answered:
/// far over any venue's modify round trip and the publisher's coalescing, short enough that a lost
/// answer does not leave a stale price on the order for long.
pub(crate) const PENDING_MODIFY_TTL_MS: i64 = 30_000;

/// How long (engine clock) after a modify was sent or answered a reconcile pass leaves the order's
/// terms alone ([`Engine::modify_settling`]): one pass at the 60 s reconcile interval default.
/// A pass reads the venue's rows before it reaches the fold, so a row it compares may predate a modify
/// answered since the previous pass; a drift that outlives this is the next pass's to raise.
pub const MODIFY_SETTLE_MS: i64 = 60_000;

/// What [`Engine::quote_asset`] is until somebody sets it: the constructor's guess, not a
/// statement about any account (`Engine::account_currency_known`). `pub` so a reader that asks "is this
/// label still the guess?" (vike-tradehub-core's restored engines) reads this one spelling.
pub const DEFAULT_QUOTE_ASSET: vike_model::Asset = vike_model::Asset::USDT;

impl<C: ExecutionClient> Engine<C> {
    /// Wait on [`Self::send_fence`], if any (decision 0279). Every
    /// call in this crate that sends an order effect out through `client` comes right after one, and
    /// a caller outside it that calls `client` directly calls this first. `Err` when the journal could not
    /// record the effect: the caller sends it only if it cannot open risk (decision 0279's addendum of
    /// 2026-11-23: a cancel, a confirm, [`Self::leaves_unrecorded`]).
    #[inline]
    pub fn fence_send(&self) -> Result<(), JournalCannotWrite> {
        match &self.send_fence {
            Some(f) => f.wait(),
            None => Ok(()),
        }
    }

    /// Whether `request` may leave although the journal could not record it: only an exit the position COVERS
    /// (`vike_model::is_covered_reduce` on the coverage the gate judges it by, read on its lot as the gate reads a
    /// reduce: [`Self::cover_on_lot_of_key`]), the one order a halt admits, so a journal outage never traps a
    /// position. Anything else is refused NOT SENT ([`JOURNAL_CANNOT_WRITE_REASON`]).
    pub fn leaves_unrecorded(&self, request: &OrderRequest) -> bool {
        let order = (request.side, request.qty, request.reduce_only);
        let (position, qty) =
            self.cover_on_lot_of_key(request.symbol, order, &request.order_client_id);
        vike_model::is_covered_reduce(request.side, position, qty)
    }

    /// End a registered order the journal could not record, NOT SENT: a terminal [`Event::OrderRejected`] with
    /// [`JOURNAL_CANNOT_WRITE_REASON`] into `outbox`, which the core folds like any refusal. Cold: a journal outage.
    #[cold]
    #[inline(never)]
    fn refuse_unrecorded(&self, request: &OrderRequest, now_ms: i64, outbox: &mut EventBusOutbox) {
        tracing::warn!(target: "vike_execution::oms",
            order_client_id = %self.registry.sessions().display(request.order_client_id),
            "order NOT SENT: the journal could not record it");
        outbox.publish(Event::OrderRejected(vike_model::events::OrderRejected {
            order_client_id: request.order_client_id,
            timestamp: now_ms,
            cause: None,
            error: Some(vike_errors::NestedError::new(
                RefusalExecutionOrder::JournalCannotWrite.error_code(),
            )),
        }));
    }

    /// The client refused to send `request` (an [`ExecutionClient`] door's `Err`: a key its table did not give,
    /// [`ORDER_KEY_NOT_IN_TABLE`]): the order's terminal `OrderRejected`, NOT SENT, as the gatewayhub's dispatcher
    /// answers one. Cold: the engine's own table minted every key it sends.
    #[cold]
    #[inline(never)]
    fn refuse_not_sent(
        &self,
        request: &OrderRequest,
        why: &'static str,
        now_ms: i64,
        outbox: &mut EventBusOutbox,
    ) {
        tracing::error!(target: "vike_execution::oms",
            order_client_id = %self.registry.sessions().display(request.order_client_id),
            "order NOT SENT: {why}");
        outbox.publish(Event::OrderRejected(vike_model::events::OrderRejected {
            order_client_id: request.order_client_id,
            timestamp: now_ms,
            cause: None,
            error: Some(vike_errors::NestedError::new(
                RefusalExecutionOrder::ClientNotSent { why }.error_code(),
            )),
        }));
    }

    /// The client refused to send a cancel or a confirm of the orders keyed `keys` (an [`ExecutionClient`] door's
    /// `Err`): nothing left, and the caller sees no cancel issued. Cold, as [`Self::refuse_not_sent`].
    #[cold]
    #[inline(never)]
    fn note_not_sent(&self, door: &'static str, keys: &[OrderIdKey], why: &'static str) {
        for &key in keys {
            tracing::error!(target: "vike_execution::oms",
                order_client_id = %self.registry.sessions().display(key),
                "{door} NOT SENT: {why}");
        }
    }

    /// `venue` seeds BOTH [`Self::venue`] and [`Self::route_key`] (the venue's default account): a fresh
    /// engine is the single-account shape. A labelled account sets [`Self::route_key`] afterwards (kept off
    /// the signature so the many construction sites need not pass one).
    ///
    /// An engine MOUNTED on an inverse contract keeps its account's books in the contract's settle coin
    /// ([`Account::set_coin_books`], decision 0258).
    pub fn new(
        mut account: Account,
        gate: RiskGate,
        client: C,
        venue: vike_model::Venue,
        symbol: &str,
    ) -> Self {
        // the mounted symbol, interned once here
        let symbol = vike_marketdata::Symbol::new(symbol);
        account.set_coin_books(symbol);
        account.note_premium_paid(symbol);
        let mut engine = Engine {
            account,
            gate,
            client,
            send_fence: None,
            venue,
            route_key: vike_model::accounts::account_keys::AccountRef::sole_account_of(venue),
            stand_in: false,
            symbol,
            tier: vike_model::AccountTier::Paper,
            tier_set: false,
            commission_schedule: None,
            quote_asset: DEFAULT_QUOTE_ASSET,
            account_currency_set: false,
            account_currency_assumed: false,
            native_time_release: false,
            account_code: vike_model::orders::client_id::OrderClientIdAccountCode::NONE,
            broker_code_len: 0,
            venue_link_started_ms: None,
            venue_book: None,
            ledger_currency: crate::Interned::default(),
            reduce_only_on_close: false,
            registry: OrderRegistry::default(),
            trading_state: TradingState::Active,
            price_board: crate::price_board::PriceBoard::default(),
            price_config: crate::price_board::PriceBoardConfig::default(),
            now_ms: 0,
            record_market_dependent: false,
            market_dependent: Vec::new(),
            collect_applied_fills: false,
            applied_fills: Vec::new(),
            order_events: Vec::new(),
            equity_seed: 0.0,
            coin_seed: None,
            extra_symbols: Vec::new(),
            extra_handles: std::collections::HashMap::default(),
            valuation_slots: Vec::new(),
            valuation_key: (0, (0, 0), 0),
            equity_cold: Box::default(),
            extra_symbols_published: std::sync::Mutex::default(),
            seen_fsm_trade_ids: Default::default(),
            own_book_ids_unique: false,
            folding_own_book: false,
            fill_window_days: crate::account::fill_window::WIDEST_WINDOW_DAYS,
            seen_liquidation_ids: HashSet::new(),
            ended_orders_left_out: 0,
            chains: OrderChainMembers::default(),
            closing_events_dropped_order_still_live: 0,
            events_dropped_order_unknown: 0,
            events_dropped_order_already_closed: 0,
            events_dropped_number_not_finite: 0,
            rejection_reasons: queries::KeyedTable::default(),
            pending_modify_price: queries::KeyedTable::default(),
            cold: Box::default(),
            venue_reported_positions: std::collections::HashMap::new(),
            nothing_to_reduce: Vec::new(),
            unproven_fills: Vec::new(),
            exposure_partner: None,
            sibling_exposure: 0.0,
            replacing: None,
            linked_exits: None,
            modify_denial_for_caller: ModifyDenialSlot::Unarmed,
            funding_clocks: Vec::new(),
        };
        // the client names its orders under the registry's table from the start
        engine.client.share_order_sessions(engine.registry.sessions());
        // ...and holds the mounted symbol on the gate's lot from its first fill
        engine.state_lot(symbol);
        engine
    }

    /// Read every key under `sessions` from here on (the core's one table): the registry takes it before it holds an
    /// order ([`OrderRegistry::share_sessions`]), and the client keeps it ([`ExecutionClient::share_order_sessions`]).
    pub fn share_sessions(&mut self, sessions: std::sync::Arc<C::Sessions>) {
        self.client.share_order_sessions(&sessions);
        self.registry.share_sessions(sessions);
    }

    /// Hand the core the fills the account refused as unproven since the last take (`vike_core`'s
    /// `hold_unproven_fills` holds each as a reconcile row; none is ever booked from here).
    pub fn take_unproven_fills(&mut self) -> Vec<vike_model::events::FillEvent> {
        std::mem::take(&mut self.unproven_fills)
    }

    /// The partner engine's open-position counts as last handed over (`EngineCold`'s `sibling_open_positions`).
    /// How often: once per order judged on an engine that states an open-position limit.
    #[must_use]
    pub fn sibling_open_positions(&self) -> vike_risk::RiskOpenPositions {
        self.cold.sibling_open_positions
    }

    /// Hand this engine its lane twin partner's open-position counts (`vike_core`'s `refresh_exposure_pairs`).
    /// How often: once per `EXPOSURE_PAIR_TICK_MS` on a node where an engine names a partner.
    pub fn set_sibling_open_positions(&mut self, open: vike_risk::RiskOpenPositions) {
        self.cold.sibling_open_positions = open;
    }

    /// Hand the caller, once, what the account booked for the venue liquidation this engine folded last
    /// ([`AppliedLiquidation`]: the quantity it closed and the fee it charged, as of that fold): what a mount's share
    /// and its closed trades take for the event (`vike_core`'s `book_liquidation`), so neither works the event out a
    /// second time. `None` when the account's venue is not the event's, or it was taken already.
    /// How often: once per venue liquidation folded `Applied` on a core with a mount; never per fill or per bar.
    pub fn take_applied_liquidation(&mut self) -> Option<AppliedLiquidation> {
        self.cold.applied_liquidation.take()
    }

    /// Cold-start dedup seed from a durable source (e.g. the replayed command journal), applied
    /// once at startup. Delegates to [`Account::seed_seen_fill_ids`]: the same set
    /// `Account::apply_fill` consults, not a copy.
    pub fn seed_seen_trade_ids<I: IntoIterator<Item = vike_model::events::TradeId>>(
        &mut self,
        ids: I,
    ) {
        self.account.seed_seen_fill_ids(ids);
    }

    /// The bare-fill dedup ledger, read-only, THROUGH to [`Account::seen_fill_ids`] (no copy of the set, so
    /// this reader and the guard in `Account::apply_fill` cannot diverge), each id's text written under the
    /// registry's table. `pub` for the reconcile `ReconcileLocalView`, the `EngineSnapshot` wire and the
    /// journal cross-check; cold.
    pub fn seen_trade_ids(&self) -> impl Iterator<Item = String> + '_ {
        let sessions = self.registry.sessions();
        self.account.seen_fill_ids().map(move |id| id.text_in(sessions).to_string())
    }

    /// **A history core's opt-in** (`vike_core::history::CoreStepper::new`; no live engine calls it): from here on the
    /// fills this engine's OWN client emits skip both trade-id ledgers (the account's `seen_fill_ids` and the FSM's
    /// `seen_fsm_trade_ids`) when the client mints each trade id once ([`ExecutionClient::mints_unique_trade_ids`]),
    /// because a ledger exists to drop a venue's REDELIVERY and such a book delivers nothing twice. A fill from any
    /// other source (a message the caller sends, a reconcile) is folded through both ledgers as on a live engine.
    /// So a question by trade id about one of the book's own fills (`Account::has_folded_fill`, a commission
    /// correction, a reconcile report) does not find it.
    pub fn trust_own_book_trade_ids(&mut self) {
        self.own_book_ids_unique = self.client.mints_unique_trade_ids();
    }

    /// Bracket the fold of an event this engine's own client emitted (`vike_core`'s `pump_client`): `true` before
    /// it is published, `false` after. Inert on an engine that did not [`Self::trust_own_book_trade_ids`].
    pub fn fold_own_book(&mut self, own: bool) {
        self.folding_own_book = own && self.own_book_ids_unique;
    }

    /// Gate the order; publish OrderDenied on veto or submit to the venue. `now_ms` is the injected
    /// clock. What [`Self::gate_verdict`] then [`Self::submit_judged`] do: a caller that must act between the
    /// verdict and the send (the core's coalesced denials) calls the two itself.
    pub fn submit_order(
        &mut self,
        request: &OrderRequest,
        now_ms: i64,
        outbox: &mut EventBusOutbox,
    ) {
        self.submit_order_as(request, None, now_ms, outbox);
    }

    /// [`Self::submit_order`] of an order the core numbered `id` (`crate::OrderCoreId`): the number rides the
    /// registration (`OrderRegistry::insert_full_as`) and every output the fold captures for the order. The
    /// judgement stays its `Result` ([`Self::gate_judgement`]), as the owned submit's does: no `RiskVerdict` carries
    /// a copy of the order to its registration ([`Self::submit_judged_lent`]).
    pub fn submit_order_as(
        &mut self,
        request: &OrderRequest,
        id: Option<crate::OrderCoreId>,
        now_ms: i64,
        outbox: &mut EventBusOutbox,
    ) {
        let judged = self.gate_judgement::<false, false>(request, None, None, now_ms);
        if let Err(refusal) = &judged {
            warn_order_denied(&self.registry.sessions().display(request.order_client_id), refusal);
        }
        self.submit_judged_lent(request, judged, id, now_ms, outbox);
    }

    /// [`Self::submit_order_as`] of an order its caller hands over: the gate judges it where it lies
    /// ([`Self::judge_in_place`]) and the registry keeps it, so the order is never copied. The same gate, the
    /// same registration, the same send, in the same order. `Err` gives back an order the gate refused (its
    /// `OrderDenied` is in `outbox`, the order as it came); `Ok`: the order is registered and sent, and its box comes
    /// back for the caller's next order to overwrite ([`OrderRegistryOrders::boxed`]: emptied, or a freed order's request in
    /// it). The order comes in the box its caller built
    /// it in and leaves it only for its record; a history core's numbered order keeps the box as its flat row, and a
    /// freed row's box comes back in its place ([`OrderRegistryOrders::insert_flat`]: the old order in it for the caller to
    /// overwrite). `names`: [`Self::submit_judged_as`]'s; the
    /// gate reads the order's position by their symbol ([`Self::gate_verdict`]'s `key`). `hint_slot`: [`Self::gate_verdict`]'s.
    /// `by_return`: [`Self::send_registered`]'s, whose last step answered by return comes back beside the box.
    pub fn submit_order_owned(
        &mut self,
        request: Box<OrderRequest>,
        id: Option<crate::OrderCoreId>,
        names: Option<(vike_model::Venue, vike_marketdata::Symbol)>,
        hint_slot: Option<usize>,
        by_return: bool,
        now_ms: i64,
        outbox: &mut EventBusOutbox,
    ) -> Result<(Box<OrderRequest>, Option<vike_model::LifecycleStep>), Box<OrderRequest>> {
        self.submit_owned::<false, false>(request, id, names, hint_slot, by_return, now_ms, outbox)
    }

    /// [`Self::submit_order_owned`] of an order HELD PLAIN (`vike_model::OrderRequestPlain`, which only
    /// `vike_model::OrderRequestPlain::write` makes: a market or a limit at a finite price, `Gtc`, with no trigger,
    /// release, link, combo leg or other term; a debug build asserts it all the same): the same gate, registration
    /// and send in the same order, the same events and the same answer, by the copy of that path that asks nothing
    /// only another kind carries. The gate judges no trigger (`vike_risk::RiskGate::check_terms_plain`), no trigger is
    /// written back, and an order answered by return is sent by `ExecutionClient::submit_born_plain`. An order of any
    /// other kind cannot be handed here: it takes [`Self::submit_order_owned`], which is right for every order.
    ///
    /// `REDUCE_ONLY`: the order's reduce-only flag, its caller's word (a debug build asserts it is the request's). A
    /// plain order that is not reduce-only is judged against the book's own position with no flag read
    /// ([`Self::order_cover`]) by a gate copy that holds no reduce-only lane; a reduce-only one (the core's plain market
    /// close) is judged as the full door judges it, its cover, its trading status and its overshoot, and answered by
    /// return it is sent by `ExecutionClient::submit_born_plain_reduce_only`. How often: once per plain order.
    pub fn submit_order_owned_plain<const REDUCE_ONLY: bool>(
        &mut self,
        request: vike_model::OrderRequestPlain<Box<OrderRequest>>,
        id: Option<crate::OrderCoreId>,
        names: Option<(vike_model::Venue, vike_marketdata::Symbol)>,
        hint_slot: Option<usize>,
        by_return: bool,
        now_ms: i64,
        outbox: &mut EventBusOutbox,
    ) -> Result<(Box<OrderRequest>, Option<vike_model::LifecycleStep>), Box<OrderRequest>> {
        debug_assert!(
            request.is_plain() && request.reduce_only == REDUCE_ONLY,
            "the engine's plain door took an order that is not plain, or was told the wrong reduce-only flag"
        );
        self.submit_owned::<true, REDUCE_ONLY>(
            request.into_inner(),
            id,
            names,
            hint_slot,
            by_return,
            now_ms,
            outbox,
        )
    }

    /// The one body of [`Self::submit_order_owned`] (`PLAIN` false) and [`Self::submit_order_owned_plain`] (`PLAIN`
    /// true, `REDUCE_ONLY` its): judge the order where it lies, then register and send it.
    #[inline]
    fn submit_owned<const PLAIN: bool, const REDUCE_ONLY: bool>(
        &mut self,
        mut request: Box<OrderRequest>,
        id: Option<crate::OrderCoreId>,
        names: Option<(vike_model::Venue, vike_marketdata::Symbol)>,
        hint_slot: Option<usize>,
        by_return: bool,
        now_ms: i64,
        outbox: &mut EventBusOutbox,
    ) -> Result<(Box<OrderRequest>, Option<vike_model::LifecycleStep>), Box<OrderRequest>> {
        let key = names.map(|(_, symbol)| symbol);
        let judged =
            self.judge_in_place::<PLAIN, REDUCE_ONLY>(&mut request, key, hint_slot, now_ms);
        if let Err(refusal) = &judged {
            warn_order_denied(&self.registry.sessions().display(request.order_client_id), refusal);
        }
        self.submit_judged_owned::<PLAIN, REDUCE_ONLY>(
            request, judged, id, names, by_return, now_ms, outbox,
        )
    }

    /// [`Self::gate_verdict`] of an order its caller owns: an admitted order's grid terms are written into it
    /// (`vike_risk::GridTerms::apply_to`), judged before they are ([`Self::gate_judgement`]). The judgement stays its `Result`:
    /// a `RiskVerdict` carries an `Option<OrderRequest>` (≈600 B), empty here, and moved it out twice per order.
    /// `PLAIN`: the gate judged no trigger and the order names none, so its price and size alone are written.
    /// `REDUCE_ONLY`: [`Self::gate_judgement`]'s.
    fn judge_in_place<const PLAIN: bool, const REDUCE_ONLY: bool>(
        &mut self,
        request: &mut OrderRequest,
        key: Option<vike_marketdata::Symbol>,
        hint_slot: Option<usize>,
        now_ms: i64,
    ) -> Result<(), RefusalExecutionRisk> {
        let terms = self.gate_judgement::<PLAIN, REDUCE_ONLY>(request, key, hint_slot, now_ms)?;
        if PLAIN {
            debug_assert!(terms.trigger_price.is_none() && request.trigger_price.is_none());
            (request.price, request.qty) = (terms.price, terms.qty);
        } else {
            terms.apply_to(request);
        }
        Ok(())
    }

    /// [`Self::submit_judged_as`] of an order handed over ([`Self::submit_order_owned`]), its records written.
    /// `PLAIN` and `REDUCE_ONLY`: [`Self::send_registered`]'s.
    #[tracing::instrument(level = "info", target = "vike_execution::oms", skip_all, fields(order_client_id = %self.registry.sessions().display(request.order_client_id)))]
    fn submit_judged_owned<const PLAIN: bool, const REDUCE_ONLY: bool>(
        &mut self,
        mut request: Box<OrderRequest>,
        judged: Result<(), RefusalExecutionRisk>,
        id: Option<crate::OrderCoreId>,
        names: Option<(vike_model::Venue, vike_marketdata::Symbol)>,
        by_return: bool,
        now_ms: i64,
        outbox: &mut EventBusOutbox,
    ) -> Result<(Box<OrderRequest>, Option<vike_model::LifecycleStep>), Box<OrderRequest>> {
        if let Err(refusal) = judged {
            self.publish_denial(&request, &refusal, id, outbox);
            return Err(request);
        }
        // a history core's numbered order is a flat row that keeps the box it came in (plan D's N7)
        let (at, request) = match id.filter(|&number| self.registry.takes_flat(number)) {
            Some(number) => self.registry.insert_flat(request, number, names, now_ms),
            None => (self.register(&mut request, id, names, now_ms), request),
        };
        let last = self.send_registered::<PLAIN, REDUCE_ONLY>(at, true, by_return, now_ms, outbox);
        Ok((request, last))
    }

    /// [`Self::submit_judged_as`] of the lent submit's judgement ([`Self::submit_order_as`]), its records written: an
    /// admitted order is copied ONCE, its grid terms written into the copy its registration keeps; a refused one's
    /// `OrderDenied` is published. Its span is the one this lane always opened, `submit_judged_as`'s.
    #[tracing::instrument(name = "submit_judged_as", level = "info", target = "vike_execution::oms", skip_all, fields(order_client_id = %self.registry.sessions().display(request.order_client_id)))]
    fn submit_judged_lent(
        &mut self,
        request: &OrderRequest,
        judged: Result<vike_risk::GridTerms, RefusalExecutionRisk>,
        id: Option<crate::OrderCoreId>,
        now_ms: i64,
        outbox: &mut EventBusOutbox,
    ) {
        match judged {
            Ok(terms) => {
                let mut admitted = request.clone();
                terms.apply_to(&mut admitted);
                let at = self.register(&mut admitted, id, None, now_ms);
                self.send_registered::<false, false>(at, true, false, now_ms, outbox);
            }
            Err(refusal) => self.publish_denial(request, &refusal, id, outbox),
        }
    }

    /// [`Self::submit_order`] past its gate: register and send what `verdict` (this engine's
    /// [`Self::gate_verdict`] on `request`, nothing changed since) admitted, or publish its denial.
    /// It says no WARN of a denial: its caller does ([`warn_order_denied`]).
    /// `recorded` is whether the caller's write-ahead records of the order reached the journal: an
    /// admitted order they did not is refused NOT SENT as one the fence refuses is. Coarse per-ORDER
    /// span (NOT per-message): `skip_all` keeps the hot path free of arg formatting; only the order
    /// client id is recorded. No subscriber = a cheap no-op (the latency gate).
    pub fn submit_judged(
        &mut self,
        request: &OrderRequest,
        verdict: vike_risk::RiskVerdict,
        recorded: bool,
        now_ms: i64,
        outbox: &mut EventBusOutbox,
    ) {
        self.submit_judged_as(request, verdict, recorded, None, None, now_ms, outbox);
    }

    /// [`Self::submit_judged`] of an order the core numbered `id`. `names`: the order's `(venue, symbol)` as its caller
    /// holds them interned (a mount's own series'), the request's own typed fields; `None` reads those
    /// (`OrderRegistry::insert_boxed_as`).
    #[tracing::instrument(level = "info", target = "vike_execution::oms", skip_all, fields(order_client_id = %self.registry.sessions().display(request.order_client_id)))]
    pub fn submit_judged_as(
        &mut self,
        request: &OrderRequest,
        verdict: vike_risk::RiskVerdict,
        recorded: bool,
        id: Option<crate::OrderCoreId>,
        names: Option<(vike_model::Venue, vike_marketdata::Symbol)>,
        now_ms: i64,
        outbox: &mut EventBusOutbox,
    ) {
        if let Some(at) = self.register_or_deny(request, verdict, id, names, now_ms, outbox) {
            self.send_registered::<false, false>(at, recorded, false, now_ms, outbox);
        }
    }

    /// Send the order registered at position `at`, or refuse it NOT SENT when its records did not reach the journal
    /// (`recorded`, [`Self::submit_judged`]'s doc): the one send of a registered order. `by_return`: the core's word that
    /// the pump after this submit would fold its book's answers to it first (plan D's C2, a history core's drain submit):
    /// a numbered order is then sent by `ExecutionClient::submit_born`, and the last step its book answered by return
    /// is handed back for the core to fold that order's steps, stamped with the request's time, where that pump would
    /// have (`vike_core`'s `CoreThread::fold_born`). `PLAIN` ([`Self::submit_order_owned_plain`]): the order is a plain
    /// one, and answered by return it is sent by `ExecutionClient::submit_born_plain` (by
    /// `ExecutionClient::submit_born_plain_reduce_only` where `REDUCE_ONLY` says it is reduce-only), the same door for a
    /// book that can skip what a plain order cannot meet; sent any other way it takes the door every order takes.
    fn send_registered<const PLAIN: bool, const REDUCE_ONLY: bool>(
        &mut self,
        at: usize,
        recorded: bool,
        by_return: bool,
        now_ms: i64,
        outbox: &mut EventBusOutbox,
    ) -> Option<vike_model::LifecycleStep> {
        // what is sent is the registered request itself (the gate's, moved in): no copy of the order
        let Some(req) = self.registry.figures_at(at).map(|o| o.request) else {
            return None; // unreachable: registered just now
        };
        if (recorded && self.fence_send().is_ok()) || self.leaves_unrecorded(req) {
            // the order's number and interned symbol ride along: an in-process book names its events by the one and
            // finds its book by the other
            let (order, symbol) = match self.registry.handle(at) {
                Some(h) => (h.order_core_id, h.symbol),
                None => (None, req.symbol),
            };
            let sessions = self.registry.sessions();
            let sent = match order.filter(|_| by_return) {
                Some(order) => {
                    let born = if PLAIN && REDUCE_ONLY {
                        // as below, and the request's flag is the one its door was told
                        let req = vike_model::OrderRequestPlain::promise(req);
                        self.client.submit_born_plain_reduce_only(req, sessions, order, symbol)
                    } else if PLAIN {
                        // the request `submit_order_owned_plain` took held plain: the gate's price and size are all
                        // that was written into it since (`judge_in_place`)
                        let req = vike_model::OrderRequestPlain::promise(req);
                        self.client.submit_born_plain(req, sessions, order, symbol)
                    } else {
                        self.client.submit_born(req, sessions, order, symbol)
                    };
                    match born {
                        Ok(last) => {
                            #[cfg(debug_assertions)]
                            if last.is_some() {
                                crate::book_event::note_birth();
                            }
                            return last;
                        }
                        Err(why) => Err(why),
                    }
                }
                None => self.client.submit_numbered(req, sessions, order, symbol),
            };
            if let Err(why) = sent {
                self.refuse_not_sent(req, why, now_ms, outbox);
            }
        } else {
            self.refuse_unrecorded(req, now_ms, outbox);
        }
        None
    }

    /// **Tell the client the lot this engine holds `symbol` on** (`ExecutionClient::on_lot`, `0.0` for none), where it
    /// can change: the engine's assembly, a symbol joining it, an admission's grid (a datahub grid move comes as one;
    /// an admission of the mount's grid re-states each extra symbol that falls back to it) or its removal, and the
    /// boot restore. So a book that keeps its own position holds it on that lot from its first fill there, and no
    /// send pays a grid read. The account's positions of the symbol keep it too (`Account::note_lot`), so a restored
    /// one is published with its lot before its next fill. Cold: never on the fold or a send.
    #[cold]
    #[inline(never)]
    pub(crate) fn state_lot(&mut self, symbol: vike_marketdata::Symbol) {
        let lot = self.gate.limits.grid_for(symbol).lot_size;
        self.account.note_lot(symbol, lot);
        self.client.on_lot(symbol, lot.unwrap_or(0.0));
    }

    /// **Tell the client the rate this engine books `symbol`'s money at** (`ExecutionClient::on_quote_rate`), where
    /// it can change: an admitted rate (`Self::admit_quote_rate`, an admitted symbol's own) and the boot restore.
    /// The STANDING rate, read back after the account judged the offer (an older offer keeps the one it had).
    /// Nothing for a symbol quoted in the account's own currency, nor for one with no usable rate yet. So a book
    /// whose commission's money amount is the account's writes it in quote money once per rate, and no fill pays
    /// a rate read. shortcut: a taken rate also moves every OTHER symbol quoted in the same currency, and those
    /// are told at their own admission, which every rate source makes in the same step (a history core's rated
    /// list, the node's refresh); state them here if a source ever rates one symbol for several.
    ///
    /// How often: once per accepted rate admission of a symbol quoted in another currency (a bar of its rate pair
    /// on history, the node's rate timer live) and once per such symbol at the boot restore. Never on the fold, a
    /// send or a fill, and never on an engine that converts nothing.
    #[cold]
    #[inline(never)]
    pub(crate) fn state_quote_rate(&mut self, symbol: vike_marketdata::Symbol) {
        if !self.account.is_foreign_quoted(symbol) {
            return;
        }
        let rate = self.account.quote_rate_of(symbol);
        if rate.is_finite() && rate > 0.0 {
            self.client.on_quote_rate(symbol, rate);
        }
    }

    /// The pre-trade gate's verdict on `request` judged WHOLE, registering nothing, publishing nothing
    /// and taking no rate-limit slot (`RiskGate::check_modify`'s lanes over an order with nothing
    /// executed): an EMULATED parent (decision 0275) at accept, so a parent over a per-order ceiling is
    /// refused whole and never passes slice by slice. Each child meets the full gate again when it is
    /// sent. `Err` carries the gate's refusal. Per accepted emulated order, never on the fold.
    pub fn judge_whole(
        &mut self,
        request: &OrderRequest,
        now_ms: i64,
    ) -> Result<(), RefusalExecutionRisk> {
        let (early, overbuy_ran) = self.early_denial(request);
        if let Some(refusal) = early {
            if self.record_market_dependent {
                self.note_market_dependent(request, overbuy_ran, false);
            }
            return Err(refusal);
        }
        let rows = self.gate.limits.symbol_limits(request.symbol);
        let ctx = self.risk_context(request, None, &rows, now_ms);
        let verdict = self.gate.check_modify(request, &ctx, 0.0);
        if self.record_market_dependent {
            self.note_market_dependent(request, true, true);
        }
        if verdict.ok {
            return Ok(());
        }
        // a refused verdict always carries its refusal (`RiskGate::check_modify`)
        Err(verdict
            .refusal
            .unwrap_or(RefusalExecutionRisk::Plain { denial: RefusalOrderDenial::Unstated }))
    }

    /// The engine's own gates ahead of the `RiskGate`, in their order: the symbol admission and the spot sell
    /// rule, then the paper spot buy rule, each as its refusal. The flag is whether the buy rule ran
    /// (it reads prices: `note_market_dependent`). Cold: one call per order.
    fn early_denial(&self, request: &OrderRequest) -> (Option<RefusalExecutionRisk>, bool) {
        let early = self
            .symbol_denial(request.symbol)
            .map(|denial| RefusalExecutionRisk::Plain { denial })
            .or_else(|| self.cash_oversell_denial(request));
        let overbuy_ran = early.is_none();
        let early = early.or_else(|| self.cash_overbuy_denial(request));
        (early, overbuy_ran)
    }

    /// **File `request`'s order client id as decided on market data** ([`Self::market_dependent`]) when the decision
    /// just made read data the journal does not hold: the gate's verdict (`gate_ran`) says whether it did, the paper
    /// cash rule (`overbuy_ran`) reads prices whenever it judges a buy, and the MARK FLOOR, which a snapshot-built
    /// engine never runs (`RiskGate::require_mark`), would have judged an order on the mounted symbol of an engine that
    /// holds no mark of its own. Called only while [`Self::record_market_dependent`]: a replay core's engines.
    #[cold]
    #[inline(never)]
    fn note_market_dependent(&mut self, request: &OrderRequest, overbuy_ran: bool, gate_ran: bool) {
        let symbol = if request.symbol.is_empty() { self.symbol } else { request.symbol };
        let unmarked = symbol == self.symbol
            && !self
                .resolved_position_price(
                    self.instrument(symbol),
                    self.gate_position_size_of_key(symbol),
                    &self.price_config,
                )
                .is_some_and(|m| m.is_finite() && m > 0.0);
        let read = (gate_ran && self.gate.last_verdict_read_market_data())
            || (overbuy_ran && self.cash_overbuy_reads_prices(request))
            || (gate_ran && unmarked);
        if read {
            self.market_dependent.push(request.order_client_id);
        }
    }

    /// Risk-gate + register one intent. Returns the (possibly gate-adjusted) request to send to the
    /// venue, or `None` after publishing `OrderDenied`. Shared by `submit_order` and
    /// `submit_order_batch` so the veto/registration path is identical single or batched.
    fn gate_and_register(
        &mut self,
        request: &OrderRequest,
        id: Option<crate::OrderCoreId>,
        now_ms: i64,
        outbox: &mut EventBusOutbox,
    ) -> Option<OrderRequest> {
        let verdict = self.gate_verdict(request, None, None, now_ms);
        if !verdict.ok {
            warn_order_denied(&self.registry.sessions().display(request.order_client_id), &verdict);
        }
        let at = self.register_or_deny(request, verdict, id, None, now_ms, outbox)?;
        self.registry.figures_at(at).map(|registered| registered.request.clone())
    }

    /// **The pre-trade gate's verdict on `request`, as [`Self::submit_order`] judges it**: the engine's own
    /// gates ([`Self::early_denial`]), then the `RiskGate` (an admitted order takes its rate-limit slot here).
    /// Registers and publishes nothing; [`Self::submit_judged`] acts on it. `key`: the order's symbol INTERNED, when its
    /// caller holds it (a strategy's order, typed at the drain), by which the order's position is read with no text
    /// compared; `None` reads it by `request.symbol`. `hint_slot`: the caller's dense number for where the order was born
    /// (`vike_core`: its mount's own series id), under which the gate keeps the number of the order's row of per-symbol
    /// limits and reads it by that number next time (`RiskGate::symbol_limits_of`); `None` finds the row by handle.
    pub fn gate_verdict(
        &mut self,
        request: &OrderRequest,
        key: Option<vike_marketdata::Symbol>,
        hint_slot: Option<usize>,
        now_ms: i64,
    ) -> vike_risk::RiskVerdict {
        match self.gate_judgement::<false, false>(request, key, hint_slot, now_ms) {
            Ok(terms) => {
                let mut admitted = request.clone();
                terms.apply_to(&mut admitted);
                vike_risk::RiskVerdict { ok: true, request: Some(admitted), refusal: None }
            }
            Err(refusal) => vike_risk::RiskVerdict::denied(refusal),
        }
    }

    /// The one judgement both verdicts are: the engine's own gates ([`Self::early_denial`]), then the `RiskGate`
    /// (`vike_risk::RiskGate::check_terms`), and the market-dependence note of a replay core, all on the order as it came.
    /// An admitted order's grid terms, or the typed refusal, put into words by nobody here: no `RiskVerdict` until a
    /// public door builds one. `PLAIN` ([`Self::submit_order_owned_plain`]): the order is a plain one, judged by
    /// `vike_risk::RiskGate::check_terms_plain` against its cover ([`Self::order_cover`]); `REDUCE_ONLY`: that
    /// order's reduce-only flag, its caller's word (`false` with `PLAIN` off, where the flag is read as ever), judged
    /// by `vike_risk::RiskGate::check_terms_plain_reduce_only`.
    fn gate_judgement<const PLAIN: bool, const REDUCE_ONLY: bool>(
        &mut self,
        request: &OrderRequest,
        key: Option<vike_marketdata::Symbol>,
        hint_slot: Option<usize>,
        now_ms: i64,
    ) -> Result<vike_risk::GridTerms, RefusalExecutionRisk> {
        // ONE handle for the order's symbol in a verdict: the rows below are read by the key, the gate's band lane by
        // `request.symbol` (`vike_risk`'s `band_refusal`)
        debug_assert_eq!(
            key.unwrap_or(request.symbol),
            request.symbol,
            "an order's interned key is not its own symbol"
        );
        let (early, overbuy_ran) = self.early_denial(request);
        let gate_ran = early.is_none();
        let judged = match early {
            Some(refusal) => Err(refusal),
            None => {
                // the order's per-symbol limits, read ONCE, by number: the context and every lane read these
                let rows = self.gate.symbol_limits_of(key.unwrap_or(request.symbol), hint_slot);
                let ctx = if self.gate.arms_nothing() {
                    self.bare_risk_context::<PLAIN, REDUCE_ONLY>(request, key, now_ms)
                } else {
                    self.risk_context(request, key, &rows, now_ms)
                };
                if PLAIN {
                    // the request `submit_order_owned_plain` took held plain, as it came
                    let request = vike_model::OrderRequestPlain::promise(request);
                    if REDUCE_ONLY {
                        self.gate.check_terms_plain_reduce_only(request, &rows, &ctx)
                    } else {
                        self.gate.check_terms_plain(request, &rows, &ctx)
                    }
                } else {
                    self.gate.check_terms(request, &rows, &ctx)
                }
            }
        };
        if self.record_market_dependent {
            self.note_market_dependent(request, overbuy_ran, gate_ran);
        }
        judged
    }

    /// [`Self::risk_context`] for a gate that arms nothing ([`RiskGate::arms_nothing`]): the four facts such a gate
    /// reads, each built as [`Self::risk_context`] builds it (the covered position, the trading state, the clock, the
    /// quote leg's staleness), and every figure only an armed lane reads (contract value, mark, equity, margin,
    /// exposure, rate) at its default. So the verdict is the full context's, without its lookups of a price, a value
    /// and an exposure. `key`: [`Self::gate_verdict`]'s. `PLAIN` and `REDUCE_ONLY`: [`Self::order_cover`]'s.
    fn bare_risk_context<const PLAIN: bool, const REDUCE_ONLY: bool>(
        &self,
        request: &OrderRequest,
        key: Option<vike_marketdata::Symbol>,
        now_ms: i64,
    ) -> RiskContext {
        RiskContext {
            position_size: self.order_cover::<PLAIN, REDUCE_ONLY>(request, key),
            trading_state: self.trading_state,
            now_ms,
            quote_stale: self.account.quote_leg(request.symbol, now_ms).1,
            ..RiskContext::default()
        }
    }

    /// The covered position `request` is judged against (`Self::cover_position_size`), by its interned symbol (`key`
    /// when the caller holds it, the request's own otherwise): [`Self::bare_risk_context`]'s read ([`Self::risk_context`]
    /// starts the same law from the position it already read, `Self::cover_position_size_from_own`). `PLAIN` and not
    /// `REDUCE_ONLY`: the order is a plain one its caller said is not reduce-only, so its cover is the book's own
    /// position with no flag read (`Self::cover_position_size_of_key` answers the venue's evidence to a reduce-only
    /// order alone); a plain reduce-only order's is read as every order's.
    #[inline]
    fn order_cover<const PLAIN: bool, const REDUCE_ONLY: bool>(
        &self,
        request: &OrderRequest,
        key: Option<vike_marketdata::Symbol>,
    ) -> f64 {
        if PLAIN && !REDUCE_ONLY {
            return self.gate_position_size_of_key(key.unwrap_or(request.symbol));
        }
        let (reduce_only, side, judging) =
            (request.reduce_only, request.side, &request.order_client_id);
        self.cover_position_size_of_key(key.unwrap_or(request.symbol), reduce_only, side, judging)
    }

    /// Register what `verdict` admitted, or publish its `OrderDenied`: the second half of
    /// [`Self::gate_and_register`]. Its WARN is its caller's ([`warn_order_denied`]). `Some` is the registry
    /// position of the order it registered: the verdict's request, moved in.
    fn register_or_deny(
        &mut self,
        request: &OrderRequest,
        verdict: vike_risk::RiskVerdict,
        id: Option<crate::OrderCoreId>,
        names: Option<(vike_model::Venue, vike_marketdata::Symbol)>,
        now_ms: i64,
        outbox: &mut EventBusOutbox,
    ) -> Option<usize> {
        let Some(mut req) = (if verdict.ok { verdict.request } else { None }) else {
            // a refused verdict always carries its refusal (`RiskVerdict::denied`); `Unstated` only for one built by hand
            let unstated = RefusalExecutionRisk::Plain { denial: RefusalOrderDenial::Unstated };
            let refusal = verdict.refusal.unwrap_or(unstated);
            self.publish_denial(request, &refusal, id, outbox);
            return None;
        };
        Some(self.register(&mut req, id, names, now_ms))
    }

    /// Register the admitted order `req` under the core's number `id`: its record, stamped on the injected clock. The
    /// registry position it took. `names`: [`Self::submit_judged_as`]'s. The order is moved out of `req`, which keeps
    /// what [`OrderRegistry::boxed`] hands back.
    fn register(
        &mut self,
        req: &mut OrderRequest,
        id: Option<crate::OrderCoreId>,
        names: Option<(vike_model::Venue, vike_marketdata::Symbol)>,
        now_ms: i64,
    ) -> usize {
        let key = req.order_client_id;
        let mut mo = self.registry.boxed(req);
        mo.created_ms = Some(now_ms); // audit C3: stamp on the injected clock the watchdog sweeps on
        self.registry.insert_boxed_as(key, mo, id, names).0
    }

    /// Publish the `OrderDenied` of `request`, refused by `refusal`, and capture it for the strategy. Its `error` is
    /// built from the refusal's figures ([`RefusalExecutionRisk::code`]) and nothing is put into words (SPEC_NO_TEXT
    /// §5): the denial's one added cost is that code's `Box`.
    ///
    /// The event and the strategy's `Denied` share ONE handle of that code, interned once: a second intern of the same
    /// code answers the same handle, for one more lock and lookup of the process's error table.
    fn publish_denial(
        &mut self,
        request: &OrderRequest,
        refusal: &RefusalExecutionRisk,
        id: Option<crate::OrderCoreId>,
        outbox: &mut EventBusOutbox,
    ) {
        let denial = refusal.denial();
        let error = vike_errors::NestedError::new(refusal.code());
        let denied = OrderDenied {
            order_client_id: request.order_client_id,
            timestamp: request.timestamp,
            denial: Some(denial),
            error: Some(error),
        };
        // Capture the veto for `Strategy::on_order_event` HERE: a denied order never enters
        // the registry, so the FSM-apply capture site cannot see it. Gated on the same mount
        // flag as `applied_fills`, so a GUI-only engine and the latency gate pay nothing.
        if self.collect_applied_fills {
            self.order_events.push(OrderEventOut {
                order_core_id: id,
                key: vike_model::InstrumentKey { venue: request.venue, symbol: request.symbol },
                order_client_id: denied.order_client_id,
                event: vike_model::OrderEvent {
                    // The ENGINE holds no strategy's order ids — the runtime does, and it
                    // stamps them at delivery. See `OrderEvent::order_strategy_id`.
                    order_strategy_id: None,
                    rebalance_strategy_id: None,
                    kind: vike_model::OrderEventKind::Denied {
                        error,
                        denial: denied.denial.unwrap_or(RefusalOrderDenial::Unstated),
                    },
                },
            });
        }
        outbox.publish(Event::OrderDenied(denied));
    }

    /// Build the [`RiskContext`] one gate call judges `request` against. Shared by submit and
    /// MODIFY ([`Self::modify_order`]): a modify that raises qty is economically a bigger order,
    /// and sharing the BUILDER rather than a copy keeps both judged on the same
    /// equity/margin/mark/multiplier basis — a divergence there is exactly what the one-price law
    /// exists to stop.
    ///
    /// `key`: [`Self::gate_verdict`]'s (the order's two position reads by handle); every other read keeps the text.
    fn risk_context(
        &self,
        request: &OrderRequest,
        key: Option<vike_marketdata::Symbol>,
        rows: &vike_model::SymbolLimits,
        now_ms: i64,
    ) -> RiskContext {
        // Margin fields are computed ONLY when the margin lane is armed (`initial_margin_for`):
        // resolved_equity is O(positions) per order.
        //
        // THE CONTRACT VALUE IS LANE-INDEPENDENT (the #458 multiplier-in-context class).
        // `ctx.contract_value` feeds the gate's notional (`ContractValue::order_notional`, read by
        // min_notional AND max_notional_per_order — see `vike_risk`), not only the buying-power
        // lane, so it is minted HERE, outside the `initial_margin_for` arm: an engine with notional caps but
        // no margin lane (the live default with no configured leverage) must still judge a
        // inverse instrument (deribit perps) at its real KIND, as the backtest would.
        // `contract_value_of` returns the default (`Linear`, 1.0) for any symbol outside the grid.
        let value = self.account.contract_value_of_key(request.symbol);
        // ...and so is the CURRENCY it is quoted in: the rate the value already carries (the gate
        // converts the venue's own `min_notional` with it) and whether it has gone stale at this
        // order's `now_ms`. `(1.0, false)` after one `Option` check on every single-currency account.
        let (quote_rate, quote_stale) = self.account.quote_leg(request.symbol, now_ms);
        // Hedge-aware coverage basis, computed ONCE for the reversal credit and the ctx (see
        // `gate_position_size`). Keyed on the ORDER's symbol, like `multiplier` and `initial_margin_for`: an
        // engine also accepts `extra_symbols`, and reading the mount's position would judge a
        // foreign-symbol order against a MIXTURE of two instruments.
        let pos = match key {
            Some(symbol) => self.gate_position_size_of_key(symbol),
            None => self.gate_position_size_of_key(request.symbol),
        };
        // The symbol the FLOOR prices the order under: an EMPTY symbol is the mounted one (`symbol_denial`'s
        // doc: the adapters read it so and sign it on the mounted symbol), so on an ARMED engine a blank
        // symbol is looked up, and judged, at the mounted symbol's mark; looked up as `""` it finds nothing
        // and the order is priced at notional zero, which is the hole the floor closes. Only an armed
        // engine reads it so: every other engine judges a blank symbol exactly as it always did.
        // shortcut: only this lookup reads a blank symbol as the mounted one; the contract value, quote
        // leg, position and margin reads keep `""` (a blank-symbol close is never seen as covered, which
        // can only deny more), upgrade by normalising the symbol once for every read, as a change of its
        // own for the whole fleet.
        let floor_symbol = if self.gate.require_mark && request.symbol.is_empty() {
            self.symbol
        } else {
            request.symbol
        };
        // The ENGINE's own price for the order's symbol, before any fallback: the valuation basis below
        // takes the order's price when this is absent, which hides the absence from the gate.
        let own_mark =
            self.resolved_position_price(self.instrument(floor_symbol), pos, &self.price_config);
        // The mark floor's fact. `&&` stops at the bool, so an engine without the floor compares no
        // handle and looks at no mark.
        let unmarked = self.gate.require_mark
            && floor_symbol == self.symbol
            && !own_mark.is_some_and(|m| m.is_finite() && m > 0.0);
        // the order's per-symbol limits, the gate's own read (`rows`)
        let (equity, margin_used, closing_credit) =
            if let Some(initial_margin_requirement) = rows.initial_margin {
                // THE gate's margin (`gate_margin_used`, the combo's too), resolver-priced so the
                // margin numerator shares `resolved_equity`'s price basis (one price law): the open
                // positions, each falling back to the ORDER symbol's `initial_margin_requirement`, plus what this engine's
                // live un-filled orders committed, or a second order is judged as if the first
                // committed nothing.
                let used = self.gate_margin_used(
                    &self.price_config,
                    initial_margin_requirement,
                    &request.order_client_id,
                );
                // Direction-reversing order: credit the margin the close frees + the LEAN re-open
                // credit (single-requirement model: mm == im in the gate), priced through the SAME
                // resolver as `used` and `resolved_equity` (the position's own symbol/side chain):
                // a raw stale-high mark would credit margin `used` never charged.
                //
                // A `Missing` resolution credits NOTHING, matching `resolved_margin_in_use_by`,
                // which drops an unpriceable position from `used`: a position that consumed no
                // margin frees none. The two ends are CONSISTENT, not both conservative — zeroing
                // the credit denies more, while dropping the position from `used` inflates free
                // buying power (the ANTI-conservative one). Do not read `Missing` as uniformly
                // safe.
                let credit = if vike_model::is_reducing_direction(request.side, pos) {
                    let px = self
                        .resolved_position_price(
                            self.instrument(request.symbol),
                            pos,
                            &self.price_config,
                        )
                        .unwrap_or(0.0);
                    value.margin_credit(pos, px, initial_margin_requirement)
                } else {
                    0.0
                };
                // One-price law: the SAME resolver-priced equity the watchdog/strategy/snapshot
                // read, not the mark-only `equity_all`.
                //
                // ⚠ `sizing_equity`, not `resolved_equity`: this lane SPENDS against equity, so
                // `RiskLimits::max_sizing_equity` applies and a lower figure can only refuse
                // sooner. The margin-CALL sweep keeps the uncapped resolver —
                // `Self::sizing_equity`'s doc carries the asymmetry.
                (self.sizing_equity(self.equity_seed, &self.price_config), used, credit)
            } else {
                (0.0, 0.0, 0.0)
            };
        let mut ctx = RiskContext {
            // ⚠ NOT `pos` for a reduce-only order on a flat book: `cover_position_size` answers the
            // venue's own reported position there (reconcile's evidence), so a covered close of a
            // position this book has not folded yet is not judged an OPENING order. `pos` stays the
            // book's truth for the margin credit above, which must never credit a position the
            // engine does not hold. The cover starts from that same `pos`, read once (same symbol, same book).
            position_size: self.cover_position_size_from_own(
                pos,
                key.unwrap_or(request.symbol),
                request.reduce_only,
                request.side,
                &request.order_client_id,
            ),
            // The priceless (market/stop) notional+exposure reference, on the ONE resolver basis
            // shared with equity/margin/credit (the position's own side chain, like the credit).
            // ⚠ **THE MARK FIRST, the order's own price only as a last resort**: the field is the
            // VALUATION basis, not an order price. Reading `request.price` first would silently
            //
            //  * judge the gate's (`vike_risk`) projected-exposure cap (`ctx.contract_value.gross_notional(pos +
            //    side*qty, ctx.mark_price)`) at a resting limit's price instead of the mark, and
            //  * kill the gate's PRICE COLLAR (`|req.price - ctx.mark_price| > band`) for every
            //    limit order: with the two equal the difference is ZERO.
            //
            // The NOTIONAL lanes do not read this field for a priced order: `check_inner`'s
            // `ref_price` is the order's own price, else its trigger, else this mark (a MARKET order
            // has no price of its own, whatever it names).
            //
            // ⚠ `request.price` stays as the final fallback rather than letting an unresolvable
            // mark drop to `0.0`: a `0.0` mark makes projected exposure 0, which VACATES the
            // exposure cap at any size (`check_combo` hard-denies `"leg X: no-mark"` for this
            // reason). Keep it deliberately. ⚠ NOT a MARKET order's: it would size the order at the
            // number it names, so it takes the road of a market order that names none.
            //
            // ⚠ **NaN is the "unpriced" answer of the MARK FLOOR** (`RiskGate::require_mark`): the
            // engine's MOUNTED symbol with no mark of its own (absent, zero, negative or
            // non-finite) answers NaN instead of the order's price or 0.0, and the gate denies an
            // opening order on it `no-mark-for-mounted-symbol`. The same convention as
            // `account_exposure_excl_order` below: a non-finite figure says "cannot be valued".
            // ⚠ **NOT a freshness test.** `own_mark` is read under `self.price_config`, which every shipped
            // path leaves at `PriceBoardConfig::default()` (no freshness window), so a price the engine EVER saw
            // stands: the floor says "never priced since boot", not "priced now", and a mark from a dead
            // feed passes it for ever. An OPEN LIMIT, deliberately left open (a freshness window is a
            // behaviour change of its own).
            mark_price: if unmarked {
                f64::NAN
            } else {
                own_mark
                    // An ADMITTED symbol never takes the order's own price as its mark: that makes the
                    // collar compare the price with itself (a limit at 100x the market passes) and
                    // the exposure caps read the order's number. With no mark it is 0.0, and the gate
                    // denies an opening order on that symbol `no-reference-price`.
                    .or((!matches!(request.order_type, vike_model::OrderType::Market)
                        && !rows.on_demand)
                        .then_some(request.price)
                        .flatten())
                    .unwrap_or(0.0)
            },
            trading_state: self.trading_state,
            now_ms,
            equity,
            margin_used,
            closing_credit,
            contract_value: value,
            quote_rate,
            quote_stale,
            // The ACCOUNT-aggregate ceiling's other half, folded ONLY when that ceiling is armed
            // (O(positions + live orders); a deployment without `max_account_exposure` pays
            // nothing). The `0.0` is inert: only that lane reads the field.
            //
            // ⚠ `request.order_client_id` is the JUDGED order, excluded from the resting-order
            // half: on a MODIFY (`modify_order` builds this ctx from the projected request under
            // the resting order's own order client id) it is in the registry, and counting it as well as
            // projecting it would refuse the modify at a ceiling it was admitted under at submit.
            //
            // ⚠ PLUS the partner engine's book (`Self::sibling_exposure`, `0.0` for an engine with no
            // partner): the row's ONE ceiling, not one per engine. A non-finite own figure stays
            // non-finite (`INFINITY + x`), so the fail-closed denial is untouched. Per-order cost: one
            // f64 load and add, inside the armed branch.
            account_exposure_excl_order: if self.gate.limits.max_account_exposure.is_some() {
                self.resolved_account_exposure_excluding(
                    &request.symbol,
                    &request.order_client_id,
                    &self.price_config,
                ) + self.sibling_exposure
            } else {
                0.0
            },
            // The open-position limits' counts (RISK-10), gathered ONLY when one of them is stated, the same
            // branch shape as the account ceiling's: the account's OTHER symbols that hold a slot, with the
            // judged order left out (on a MODIFY it is in the registry, under the same order client id), plus the
            // partner engine's counts (`Self::sibling_open_positions`, zero with no partner). Zero is inert: only
            // that lane reads it. Limits KNOWN to state none answer by their kept byte
            // (`vike_risk::GateLimits::open_positions_unarmed`) and keep the zero written here; any other limits
            // are asked out of line below (`Self::open_positions_gathered`), so an answer not kept yet never skips
            // the gather.
            open_positions_excl_symbol: vike_risk::RiskOpenPositions::default(),
        };
        if !self.gate.limits.open_positions_unarmed() {
            ctx.open_positions_excl_symbol = self
                .open_positions_gathered(key.unwrap_or(request.symbol), &request.order_client_id);
        }
        ctx
    }

    /// [`Self::risk_context`]'s open-position counts on limits not known to state none: when they state one
    /// (`vike_model::RiskLimits::arms_open_positions`), the account's OTHER symbols that hold a slot, the judged order
    /// (`order_client_id`) left out, plus the partner engine's counts; when they state none, zero.
    ///
    /// How often: once per order judged on an engine whose limits state an open-position limit, and on one whose
    /// gate has not counted its limits since their last write (the first order after it).
    #[cold]
    #[inline(never)]
    fn open_positions_gathered(
        &self,
        symbol: vike_marketdata::Symbol,
        order_client_id: &OrderIdKey,
    ) -> vike_risk::RiskOpenPositions {
        if !self.gate.limits.arms_open_positions() {
            return vike_risk::RiskOpenPositions::default();
        }
        self.open_positions_excluding(symbol, order_client_id, None)
            .saturating_add(self.cold.sibling_open_positions)
    }

    /// The gate's word on `request`, an order that OPENS right behind a close of the whole position in its symbol (the
    /// part of a fired stop larger than its position, `vike_core`'s `submit_fired`), on the book that close leaves: flat,
    /// its margin free. `None` admits it. The order then crosses [`Self::submit_order`] as ever, where the gate still reads
    /// the whole position (the close has not filled) and cannot judge it: a covered reduce up to the position's size, too
    /// small a flip past it.
    ///
    /// Every lane but the throttle ([`vike_risk::RiskGate::check_modify`], nothing executed): the slot is the send's. It reads
    /// marks, which a replay does not have, so the caller journals the order only once admitted and a replay never asks.
    pub fn denial_past_close(
        &mut self,
        request: &OrderRequest,
        now_ms: i64,
    ) -> Option<vike_risk::RiskVerdict> {
        let rows = self.gate.limits.symbol_limits(request.symbol);
        let mut ctx = self.risk_context(request, None, &rows, now_ms);
        ctx.position_size = 0.0;
        // `closing_credit` is what the position frees plus the re-open credit of ONE order that reverses it. This order only
        // opens and pays its whole margin, so its credit is the freed half: the verdict the whole reversal would get.
        // shortcut: an isolated position is credited though `margin_used` never charged it, as `risk_context` credits every
        // reversal; upgrade both together.
        ctx.closing_credit /= 2.0;
        let verdict = self.gate.check_modify(request, &ctx, 0.0);
        (!verdict.ok).then_some(verdict)
    }

    /// Batch-submit (RUST-NATIVE HFT surface). Each order is risk-gated + registered independently
    /// — a denied order emits `OrderDenied` and drops from the batch, the rest still go — and the
    /// accepted orders reach the venue in ONE `client.submit_batch` call.
    #[tracing::instrument(level = "info", target = "vike_execution::oms", skip_all, fields(n = requests.len()))]
    pub fn submit_order_batch(
        &mut self,
        requests: &[OrderRequest],
        now_ms: i64,
        outbox: &mut EventBusOutbox,
    ) {
        self.submit_order_batch_as(requests, &[], now_ms, outbox);
    }

    /// [`Self::submit_order_batch`] of orders the core numbered: `ids[k]` is `requests[k]`'s (missing: none).
    pub fn submit_order_batch_as(
        &mut self,
        requests: &[OrderRequest],
        ids: &[Option<crate::OrderCoreId>],
        now_ms: i64,
        outbox: &mut EventBusOutbox,
    ) {
        let mut accepted: Vec<OrderRequest> = Vec::with_capacity(requests.len());
        for (k, r) in requests.iter().enumerate() {
            let id = ids.get(k).copied().flatten();
            if let Some(req) = self.gate_and_register(r, id, now_ms, outbox) {
                accepted.push(req);
            }
        }
        if !accepted.is_empty() && self.fence_send().is_err() {
            let (exits, refused): (Vec<_>, Vec<_>) =
                accepted.into_iter().partition(|r| self.leaves_unrecorded(r));
            for r in &refused {
                self.refuse_unrecorded(r, now_ms, outbox);
            }
            accepted = exits;
        }
        if !accepted.is_empty()
            && let Err(why) = self.client.submit_batch(&accepted, self.registry.sessions())
        {
            for r in &accepted {
                self.refuse_not_sent(r, why, now_ms, outbox);
            }
        }
    }
}

#[cfg(test)]
mod execution_engine_tests;

#[cfg(test)]
mod mark_basis_tests;
