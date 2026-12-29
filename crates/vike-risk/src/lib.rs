//! **Every risk rule in one crate** (decision 0322): figures in, verdict out.
//!
//! A rule here takes the numbers its caller gathered and answers a verdict. It opens no network, writes no journal,
//! reads no clock, logs nothing and does no I/O. The callers keep the gathering and the acting: `vike-execution`'s
//! `Engine` and the simulator ask the same pre-trade gate, and the live core gathers the account's figures, applies the
//! latch's verdict (`raise_trading_state`), journals it and runs the 30 s clock. The risk CONFIG stays in `vike-model`
//! (decision 0114).
//!
//! The pre-trade RiskGate — one extensible stage every order crosses.
//! PURE: owns no bus, publishes nothing; the engine acts on the
//! verdict, so risk rules run identically in backtest / paper / live.
//!
//! PARITY: Python `round()` is round-half-to-EVEN (banker's) → `f64::round_ties_even`.
//!
//! RUST-NATIVE deviations from the (retired) Python oracle, both aligning the gate with
//! `OrderBrokerSimulator::apply_fill` (the backtest reference) so live and backtest verdicts agree:
//! * the min-qty / min-notional floors gate OPENING orders only — a covered reduce/close is exempt
//!   (the anti-stranding rule);
//! * notional is read through the contract value (`ctx.contract_value`, decision 0170): a LINEAR
//!   contract is `qty × ref_price × unit` exactly as the gate's own margin calc and OrderBrokerSimulator's fill
//!   gate spell it (`unit` defaults to 1.0), an INVERSE one is `qty × unit` and the price does not enter.
//!
//! # Pre-trade impact (OPT-IN, RUST-NATIVE — no Python twin)
//!
//! [`RiskLimits::max_slippage_bps`] / [`RiskLimits::require_fillable`] add a walk-the-book
//! veto, priced by the contract's own taker price (`vike_model::ContractValue::taker_price` of
//! `ctx.contract_value`: harmonic on an inverse contract). **Where it runs is deliberate**: neither the
//! gate nor `Engine` owns a book (`RiskContext` is a `Copy` scalar struct, and the L2
//! lane `vike_execution::BookUpdate` is folded by the vike-core runtime), and plumbing one into
//! `apply_intent` would put a map lookup on the per-order path of the single-writer fold for a
//! knob that is off by default. So `impact_veto` / `fillable_veto` (the private child
//! `impact.rs`) are PURE free functions, [`RiskGate::check_with_book`] is the book-aware
//! entry point, and [`RiskGate::check`] is exactly `check_with_book(.., None)`.
//!
//! **Caller contract:** the entry point is for a site holding BOTH the intent and a live book for
//! `(venue, symbol)`. **No such site exists today**: the runtime folds `BookUpdate` by value and
//! keeps no per-`(venue, symbol)` book map, so a strategy/mount with its own `on_l2_book` view
//! is the cheaper first caller. Until one opts in the knobs are inert, and with both knobs off
//! `check_with_book` does no book work (not even a walk).
//!
//! **What the veto judges:** only the part of an order that can take DISPLAYED liquidity right
//! now (`take_scope`). Passive limits, stops and take-profits are never vetoed, and a covered
//! reduce is bypassed, mirroring the buying-power check.
//!
//! # The trading status: ONE predicate for what a state admits
//!
//! [`trading_status_admits`] is the whole rule of what a `vike_model::TradingStatus` lets through, with the
//! position when the caller holds it and without it when it does not:
//! - The gate's state arms call it with the position ([`RiskGate::check`]'s early arm and its re-check on the
//!   normalized size, [`RiskGate::check_modify`] through the same body, [`RiskGate::check_combo`]'s whole-combo
//!   arm): `Reducing` admits what asserts `reduce_only` or opposes the position, `Halted` only a covered
//!   reduce. The gate knows only the engine's bare `TradingState` ([`RiskContext::trading_state`]), so it
//!   builds the status from it; the verdicts, reasons and denials are what the inline arms returned.
//! - An execution client calls it WITHOUT the position under an engaged HALT file (`vike_execution::halt`'s
//!   `halt_file_status`): it holds no book, so a `reduce_only` submit is trusted on its flag and
//!   a modify is refused, the belt's rule as it always was (`vike_execution::halt`'s module doc carries the residual).
//! - vike-core's drain calls [`trading_status_admits_whole`] (an order list's, a bracket's or a combo's legs
//!   judged as one) with the position, for a strategy's every verb BEFORE its id is minted, on the folded
//!   status of the route it trades (decision 0305's step 3,
//!   `crates/vike-core/src/runtime/cold/status_gate.rs`).
//! - A cause under which no order LEAVES refuses every order, a covered reduce too (the predicate's doc).
//! - A cancel is never judged.
//!
//! ⚠ The gate keeps judging the engine's OWN journaled state, never the core's folded status (vike-core's status
//! cache): a gate that read the facts no journal holds (the HALT file, a link down) would refuse live what a
//! replay admits.
//!
//! Beside it, [`not_active_policy_actions`]: what a mount's `vike_model::NotActivePolicy` asks on a change
//! of its status ([`PolicyActions`]: cancel its opening orders, stop it). It refuses nothing and opens
//! nothing; the backtest's simulator executes it today, the live core with the status producer. The status it
//! is asked of is the mount's own, [`trading_status_mount`]: its account's folded with its budget latch.
//!
//! # Combo orders (OPT-IN entry point — combo-orders spec §5)
//!
//! [`RiskGate::check_combo`] crosses a multi-leg combo as an ATOMIC batch of synthetic per-leg
//! checks: all legs pass or the whole combo yields ONE denial naming the failing leg, and it
//! consumes exactly ONE throttle slot (it is one venue order). Legs ACCUMULATE, so a combo is
//! never admitted where the same legs sent sequentially would be refused. Both entry points share
//! `check_inner`; the ONLY difference is who consumes the rate slot.
//!
//! # Modifying a PARTIALLY FILLED order (the `already_executed` parameter)
//!
//! [`RiskGate::check_modify`] judges the PROJECTED order, and on an IN-PLACE modify venue its qty is
//! the order's new TOTAL, executed part included — lots the position already holds, so
//! `position + side × qty` counted them TWICE. The caller-supplied `already_executed` is netted out
//! by [`still_executable`] in the lanes that project the post-order world and in NO other lane
//! (that function is the authority on which, and why). `0.0` on every non-modify path.
//!
//! ⚠ **The gate does not, and must not, derive that number itself.** It is a PER-VENUE fact
//! (`vike_model`'s `ModifySemantics`): a CANCEL-REPLACE venue (hyperliquid rests a whole fresh
//! order) must net NOTHING, and subtracting there would ADMIT an order this gate should refuse.
//! `Engine::modify_order` owns the lookup; the gate stays pure and venue-agnostic.
//!
//! # Fat-finger price collar (OPT-IN, RUST-NATIVE — no Python twin)
//!
//! [`RiskLimits::price_collar`] (+ the per-symbol collar in [`RiskLimits::symbol_rows`]) is the
//! one axis that compares the order's own PRICE to the mark. Every size axis measures a MAGNITUDE,
//! so a limit BUY at 10× the mark (or a Polymarket `0.55` sent as `0.055`) passes them all. An
//! OPENING order carrying a limit or trigger price is DENIED (`"price-collar"`) when
//! `|price − ctx.mark_price|` exceeds `max(pct × mark, abs_floor)`, both prices TICK-ROUNDED so a
//! limit and the equivalent trigger get the same verdict at the band edge. **BOTH halves of the
//! band are required** ([`PriceCollar::band`] takes the MAX): a pure percentage denies ordinary
//! quoting on a `0.02` mark, and a pure absolute floor is useless on a `100_000` mark.
//!
//! Skips: an UNPRICED mark (non-finite or ≤ 0 — the mount's readiness gate guarantees
//! priced-before-order-flow, so a deny would be a pure false positive); a COMBO's net price (the
//! SIGNED net across legs, in no single instrument's mark units — [`RiskGate::check_combo`] clears
//! each leg's price, so legs carry none to collar); and ⚠ a COVERED REDUCE, which here is the
//! difference between a safety knob and a catastrophe: a protective bracket leg
//! (`vike_model::build_bracket`'s stop-loss / take-profit, `reduce_only: true`) is priced far from
//! the mark BY DESIGN, and collaring it would veto exactly the order that limits the loss. An
//! uncovered order OPENS exposure whatever the caller tagged it, and is collared.
//!
//! # The ACCOUNT-aggregate exposure ceiling (OPT-IN, RUST-NATIVE — no Python twin)
//!
//! [`RiskLimits::max_account_exposure`] caps the WHOLE ACCOUNT's projected gross open notional —
//! the axis [`RiskLimits::max_total_exposure`] is named for and is not: the per-symbol cap has no
//! memory of the other symbols, so a strategy inside it on ten symbols is inside nothing at the
//! account. **The two lanes are independent, both may deny, and they carry DIFFERENT reasons**
//! (`"over-max-exposure"` for the symbol, `"over-account-exposure"` for the account) so a refusal
//! says which ceiling stopped it; the account one also carries the projected total and the cap.
//!
//! **The unit is the ENGINE — one `(venue, AccountLabel)`.** `vike_tradehub_core::make_engine_for_account`
//! builds one `Engine`, so one `RiskGate` and one copy of this cap, per account addressed
//! by `vike_execution::Engine::route_key`, narrowed by that account row's own `max_exposure`
//! when it states one (`vike-trader account set-exposure`). ⚠ **Where two labels share ONE
//! venue book the ceiling multiplies, and the tree detects that rather than refusing it**: the
//! `vike_config::venue_accounts` shared-BOOK rule is REPORTED and both engines mount
//! (`docs/decisions/0013-degrade-vs-refuse.md`). A DECLARED residual:
//! `vike_tradehub_core::make_engine_accounts`' shared-book `warn!` names this ceiling and its value when
//! armed (`vike_tradehub_core::shared_book_ceiling_note`). A cross-VENUE total is deliberately not
//! measured: that is a portfolio, and no engine holds it.
//!
//! **How the number is assembled** (`Engine::risk_context`, the producer):
//! [`RiskContext::account_exposure_excl_order`] is this account's gross exposure with the ORDER
//! UNDER JUDGEMENT left out — every other symbol's position plus every live un-filled order but
//! this one — and the gate adds the order symbol's own PROJECTED notional back on, so the
//! comparison answers "what will this account hold AFTER this order". Counting the RESTING orders
//! stops N orders submitted inside one fill window from each being judged as though the others
//! committed nothing.
//!
//! ⚠ **A COVERED REDUCE BYPASSES THIS AXIS**, deliberately: an account over its ceiling (after an
//! operator LOWERS the number, or a mark moves) must still be closable, and an ACCOUNT total does
//! not shrink in the symbols the order does not touch, so the first flatten leg of a panic exit
//! would be refused by the ceiling it is trying to get back under (`docs/ops/kill-switches.md`: a
//! ceiling may never trap you in a position).
//!
//! `None` (the default) for this cap or the collar means the axis does not exist: no sum is
//! folded, no comparison runs, and the serialized [`RiskLimits`] is byte-identical, so
//! `vike_execution::state_hash` and every recorded journal are unaffected.

pub mod account_rules;
pub mod basis;
pub mod budget;
pub mod cash_gate;
pub mod closing_only;
pub mod drawdown;
pub mod liquidation;
pub mod margin_call;

use std::collections::VecDeque;
use vike_math::summation::CompensatedSum;
#[cfg(doc)]
use vike_model::PriceCollar;
use vike_model::accounts::account_keys::AccountRef;
use vike_model::{
    NotActivePolicy, OrderRequest, OrderType, RefusalOrderDenial, RiskLimits, TradingState,
    TradingStatus, TradingStatusCause, round_to,
};

pub use types::{GridTerms, RiskContext, RiskOpenPositions, RiskVerdict};

mod gate;
mod impact;
mod throttle;
mod types;

/// The part of an order that can still MOVE the position: its quantity minus whatever of it has
/// ALREADY executed and is therefore already counted inside [`RiskContext::position_size`].
///
/// On an IN-PLACE modify venue a modify's quantity is the order's new TOTAL, executed part
/// included, while the position already holds those lots, so `position + side × qty` counted them
/// twice and the gate refused exactly the quotes that were WORKING. `vike_model`'s
/// `ModifySemantics` is the per-venue authority on whether the netting applies (a cancel-replace
/// venue rests a FRESH order and keeps the whole qty); this function is only the arithmetic.
///
/// # Which lanes use it, and which deliberately do NOT
///
/// The lanes that project the POST-ORDER WORLD use it: `RiskGate::check_inner`'s halt-exemption
/// coverage, its reduce-only overshoot guard, the `over-max-exposure` cap and the buying-power
/// charge. The lanes that judge the ORDER AS IT GOES ON THE WIRE keep the whole quantity —
/// `below-min-qty`, `below-min-notional`, `over-max-notional` and the price collar: on an in-place
/// venue the wire really carries the total, so netting there would stop the per-order cap capping
/// what is sent, and the venue floors would judge a number the venue never sees.
///
/// # THE INVARIANT THIS ARITHMETIC RESTS ON
///
/// **`already_executed` must be a quantity that is ALREADY inside [`RiskContext::position_size`].**
/// Netting a lot that never moved the position SILENTLY REDUCES measured risk. The single caller,
/// `crates/vike-execution/src/execution_engine/cancel_modify.rs`'s `modify_order`, satisfies it by construction on
/// the venue lane: a fill arrives as the bare `Event::Fill` the `Account` folds AND as the
/// `OrderPartiallyFilled` wrap the FSM folds into `OrderRecord::filled_qty`, both off the same
/// venue event. ⚠ **They are deduped by two SEPARATE id sets** (`seen_trade_ids` and
/// `seen_fsm_trade_ids`), so the coupling is a property of the lane, not of the data structure: a
/// wrap delivered without its bare fill would inflate `filled_qty` while the position stayed put.
/// `crates/vike-execution/tests/engine/partial_fill_modify_accounting.rs`'s
/// `the_netting_assumes_filled_quantity_is_inside_the_position` pins the invariant and that residual.
///
/// # Guards
///
/// * **`0.0` returns `qty` UNTOUCHED**, not `(qty - 0.0).max(0.0)`: this runs BEFORE the gate's
///   `non-positive-size` check, so `qty` may be NaN or negative, and `f64::max` returns the
///   non-NaN operand — a `.max(0.0)` on the submit path would turn a NaN qty into `0.0`.
/// * **A garbage `already_executed` nets NOTHING**: only a FINITE, STRICTLY POSITIVE value takes
///   the netting arm; `-0.0`, negative, `NaN` and `±INFINITY` return `qty` verbatim. A NaN or
///   `+INFINITY` would otherwise collapse the remainder to `0.0` and vacate the exposure and margin
///   projections. `vike_venues::ModifySemantics::already_in_position` screens the same values; the
///   guard is duplicated because this fn is `pub`, so its safety must not depend on the caller.
/// * **The clamp at `0.0`**: a modify BELOW the executed qty leaves nothing executable, and a
///   negative remainder would under-state the exposure projection while
///   `vike_model::initial_margin` charges its magnitude and `vike_model::is_covered_reduce` gets a
///   negative qty. The venues refuse such a modify today; that is THEIR guard, and
///   `a_modify_below_the_executed_quantity_is_judged_as_a_zero_remainder` pins this one.
#[must_use]
#[inline]
pub fn still_executable(qty: f64, already_executed: f64) -> f64 {
    // Finite and strictly positive, as one compare of the bits: those of a positive finite f64 run from 1 to
    // `f64::MAX`'s, and `±0.0`, a negative, NaN and `±INFINITY` all fall outside. The two tests it replaces were
    // lowered to a sixteen-instruction class test on every order the gate judges.
    if already_executed.to_bits().wrapping_sub(1) < f64::MAX.to_bits() {
        (qty - already_executed).max(0.0)
    } else {
        qty
    }
}

/// **One modify's size** (door spec §9 item 3): `(sent, executes)` for a modify of an order of `qty` that has `filled`,
/// to `new_qty` (`None`: a modify of its prices alone), by how the venue takes it (`mode`,
/// `vike_venues::venue_modify_mode::modify_mode`) and what its size means there (`semantics`,
/// `vike_venues::modify_semantics`). `sent` is the size the venue is sent; `executes` the part that can still move the
/// position, which every judge of the modify reads (the gate, the per-owner law, the ceiling's exemption):
/// - `Native`: sent `new_qty`, else the order's own `qty`; executes [`still_executable`] of `new_qty` past what the venue
///   counts as already in the position (`ModifySemantics::already_in_position`), else the unfilled part;
/// - `CancelThenNew`: a fresh order of `new_qty`, else of the unfilled part (`plan_replacement`'s size): sent and
///   executes alike;
/// - `Refused`: `None`, and `None` too when the size sent is not a positive finite number.
#[must_use]
#[inline]
pub fn modify_executes(
    mode: vike_venues::venue_modify_mode::ModifyMode,
    semantics: vike_venues::ModifySemantics,
    qty: f64,
    filled: f64,
    new_qty: Option<f64>,
) -> Option<(f64, f64)> {
    use vike_venues::venue_modify_mode::ModifyMode;
    let unfilled = (qty - filled).max(0.0);
    let (sent, executes) = match mode {
        ModifyMode::Refused => return None,
        ModifyMode::Native => (
            new_qty.unwrap_or(qty),
            new_qty
                .map_or(unfilled, |q| still_executable(q, semantics.already_in_position(filled))),
        ),
        ModifyMode::CancelThenNew => {
            let sent = new_qty.unwrap_or(unfilled);
            (sent, sent)
        }
    };
    (sent.is_finite() && sent > 0.0).then_some((sent, executes))
}

/// What [`trading_status_admits`] judges.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OrderShape {
    /// A submit, or the order a modify projects when the caller holds it: its side, its STILL-EXECUTABLE
    /// quantity ([`still_executable`]) and its `reduce_only` flag.
    Order { side: i32, qty: f64, reduce_only: bool },
    /// A modify judged without its projected order (an execution client's): refused under every status but
    /// `Active`. A caller that holds the projected order judges it as an [`OrderShape::Order`] instead
    /// (the gate's `check_modify`).
    Modify,
    /// A multi-leg combo as ONE order. It has no position of its own to cover it, so `Halted` refuses it
    /// whole; under `Reducing` it passes here and each leg is judged as an [`OrderShape::Order`].
    Combo,
    /// A cancel, of one order or many: never judged, in any state.
    Cancel,
}

impl OrderShape {
    /// A submit as its request states it: its side, its whole quantity and its `reduce_only` flag.
    #[must_use]
    pub fn of_submit(request: &OrderRequest) -> Self {
        OrderShape::Order { side: request.side, qty: request.qty, reduce_only: request.reduce_only }
    }
}

/// **What a trading status admits — the ONE predicate** (the module doc's "The trading status").
/// `position` is the signed position the order trades, or `None` when the caller does not know it (an
/// execution client, which holds no book); a combo and a cancel never read it. A `Some` caller passes `order`'s
/// size and `position` on the lot (`vike_model::reduce_on_lot`, decision 0346).
///
/// - `Active` admits everything.
/// - `Reducing` admits an order that asserts `reduce_only` or opposes the position: the flag is trusted on
///   purpose, it is the state you trade out of. A combo passes, its legs judged one by one.
/// - `Halted` admits only a COVERED reduce (`vike_model::is_covered_reduce`: it opposes the position and the
///   position covers it), never the flag, so a flat-book `reduce_only` order and a reversal through flat
///   are refused. A combo is refused whole.
/// - With the position UNKNOWN, `Reducing` and `Halted` admit an order that asserts `reduce_only` and
///   nothing else (the flag is the only evidence there is: the HALT file's belt, `vike_execution::halt`).
/// - A modify judged without its projected order is refused under `Reducing` and `Halted`; a cancel is never
///   judged.
/// - A cause under which no order LEAVES (the account does not run, was stopped, holds its orders, or its
///   link to the gatewayhub or the venue is down) admits no order, a covered reduce neither: it could not
///   reach the venue (decision 0305's verb table, its "not running or stopped" and "link down" columns). A
///   `Fault` neither: a core in its safe state is never traded on again until it restarts (decision 0302).
///
/// A refusal is named by the status's cause where the cause has a denial of its own, else by its state
/// (`halted`, `reduce-only`).
///
/// ⚠ Precondition: an [`OrderShape::Order`]'s `side` is `+1` or `-1` and its `qty` a size, which the gate
/// checks around it (`invalid-side`, `non-positive-size`); a caller outside the gate validates them first.
#[inline]
pub fn trading_status_admits(
    status: &TradingStatus,
    order: OrderShape,
    position: Option<f64>,
) -> Result<(), RefusalOrderDenial> {
    use TradingStatusCause as C;
    let state = status.state();
    let sends_nothing = matches!(
        status.cause(),
        Some(
            C::AccountNotRunning(_)
                | C::OrdersHeld
                | C::AccountStopped
                | C::GatewayLinkDown
                | C::VenueLinkDown
                | C::Fault
        )
    );
    let admitted = match (state, order) {
        (TradingState::Active, _) | (_, OrderShape::Cancel) => true,
        _ if sends_nothing => false,
        (_, OrderShape::Modify) => false,
        (TradingState::Reducing, OrderShape::Combo) => true,
        (TradingState::Halted, OrderShape::Combo) => false,
        (_, OrderShape::Order { side, qty, reduce_only }) => match position {
            None => reduce_only,
            Some(position) if state == TradingState::Reducing => {
                reduce_only || vike_model::is_reducing_direction(side, position)
            }
            Some(position) => vike_model::is_covered_reduce(side, position, qty),
        },
    };
    if admitted {
        return Ok(());
    }
    // the state's own word, for a cause whose refusal is the state's
    let by_state = if state == TradingState::Halted {
        RefusalOrderDenial::Halted
    } else {
        RefusalOrderDenial::ReduceOnly
    };
    // ⚠ EXHAUSTIVE on purpose, no `_` arm: a new cause does not compile until it names its refusal.
    Err(match status.cause() {
        None
        | Some(
            C::Operator
            | C::OperatorAccount
            | C::AccountHold
            | C::Restored
            | C::SilenceDeadman
            | C::LinkDeadman
            | C::Fault
            | C::JournalFence
            | C::DrawdownLatch
            | C::Unknown,
        ) => by_state,
        Some(C::HaltFile) => RefusalOrderDenial::HaltFile,
        Some(C::AccountNotRunning(_)) => RefusalOrderDenial::AccountNotRunning,
        Some(C::OrdersHeld) => RefusalOrderDenial::OrdersHeld,
        Some(C::AccountStopped) => RefusalOrderDenial::AccountStopped,
        Some(C::GatewayLinkDown) => RefusalOrderDenial::GatewayLinkDown,
        Some(C::VenueLinkDown) => RefusalOrderDenial::VenueLinkDown,
        Some(C::MountBudgetLatch) => RefusalOrderDenial::MountBudgetLatch,
        Some(C::AwaitingFirstBalance) => RefusalOrderDenial::AwaitingFirstBalance,
        Some(C::AwaitingReconcile) => RefusalOrderDenial::AwaitingReconcile,
    })
}

/// **The whole rule**: an order list's, a bracket's or a combo's `legs` (each its [`OrderShape`] and the
/// position it trades) are admitted together or refused together, by the first refused leg's denial.
/// vike-core's drain asks it for every strategy verb before the mint
/// (`crates/vike-core/src/runtime/cold/status_gate.rs`).
pub fn trading_status_admits_whole(
    status: &TradingStatus,
    legs: impl IntoIterator<Item = (OrderShape, Option<f64>)>,
) -> Result<(), RefusalOrderDenial> {
    legs.into_iter()
        .try_for_each(|(order, position)| trading_status_admits(status, order, position))
}

/// What a mount's [`NotActivePolicy`] asks of the code that runs the mount on ONE change of its status:
/// [`not_active_policy_actions`]'s answer. Two facts and nothing else: no field, here or in the decision,
/// can say "trade" or set a `TradingState`, which is the guarantee that a policy only narrows and never
/// opens the gate (decision 0305, verdict 8). Each executor runs it its own way: the live core through
/// the path its mount latch cancels by, the simulator through its own cancel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PolicyActions {
    /// Cancel the mount's own working orders that open (every one not `reduce_only`; a bracket's exits
    /// rest reduce-only and stay), and disarm its opening conditional and held-for-release orders:
    /// [`Self::cancels`] is the one rule per order.
    pub cancel_own_opening: bool,
    /// Then hand the strategy its `on_stop` and stop the mount: no hook reaches it any more, and only an
    /// operator's command for the mount starts it again.
    pub stop_mount: bool,
}

impl PolicyActions {
    /// **What a link dead-man trip cancels** (decision 0343): every owner's working orders of the dead venue that
    /// OPEN, and nothing that only reduces, so a stop, a take-profit or a bracket exit keeps protecting what it
    /// covers through the outage and after the release, and nothing has to be put back. [`Self::cancels`] is the one
    /// test per order, the not-active policy's own; the trip stops no mount. The silence dead-man's trip takes the
    /// same, on every venue.
    pub const DEAD_MAN_LINK_TRIP: PolicyActions =
        PolicyActions { cancel_own_opening: true, stop_mount: false };

    /// Whether these actions cancel a working order that states `reduce_only`: only an opening one is
    /// cancelled, so the mount's reduce-only stops and exits keep protecting what it holds.
    #[must_use]
    pub const fn cancels(self, reduce_only: bool) -> bool {
        self.cancel_own_opening && !reduce_only
    }
}

vike_errors::error_enum! {
    /// **A refusal of the pre-trade gate, of a spot cash rule ahead of it or of a mount's leverage cap, with the
    /// figures it names** (decision 0319). Each literal is the words the refusal always carried, now its
    /// `Display`, byte for byte. ⚠ ITS `error` IS BUILT FROM THE FIGURES THE LANE ALREADY HOLDS
    /// ([`RefusalExecutionRisk::code`], `error_code()`, never `checked_error()`): on the core thread a denial
    /// formats nothing more, takes no lock and allocates nothing for it (the owner's Q2 of 2026-12-11), and
    /// `crates/vike-execution/src/refusal_tests.rs` proves every variant renders back to its words. A lane
    /// that names no figure is [`RefusalExecutionRisk::Plain`], whose `error` is its denial's own.
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalExecutionRisk with ids RefusalExecutionRiskId {
        /// A spot (cash) account's sell passes what it holds ([`cash_oversell_refusal`]): `free` is its long less
        /// what its other live sells claim, `qty` what this one sells.
        CashOversell { free: f64, qty: f64 } => "execution.risk.cash_oversell":
            "a spot account cannot sell more than it holds: it has {free}, this sells {qty}; nothing was sent",
        /// A paper spot (cash) book's buy costs more than its free cash, the commission included (`Engine`'s
        /// `cash_overbuy_denial`).
        CashOverbuy { free: f64, cost: f64 } => "execution.risk.cash_overbuy":
            "a spot account cannot buy more than its free cash pays for, the commission included: it has {free:.2}, \
             this costs {cost:.2}; nothing was sent",
        /// A mount's leverage cap cannot value the order ([`judge_mount_leverage`]: no price of its own, no mark).
        MountLeverageUnpriced => "execution.risk.mount_leverage_unpriced":
            "over-mount-leverage: this order's value cannot be known (no price of its own and no mark on its \
             instrument), so the mount's leverage cannot be judged; an opening order is refused, a reduce is not",
        /// The order takes a mount's gross notional past its leverage cap ([`mount_leverage_refusal`]).
        MountLeverageOver { gross_notional_after: f64, cap: f64, sizing_equity: f64 }
            => "execution.risk.mount_leverage_over":
            "over-mount-leverage: this order takes the mount's gross notional, with the mount's resting orders, to \
             {gross_notional_after}, past {cap} times its account's sizing equity of {sizing_equity}; an opening \
             order is refused, a reduce is not",
        /// An opening order of a mount its not-active policy `stop` stopped, refused by the live drain and the
        /// simulator alike: a stopped mount may close (a covered reduce passes), never open (decision 0305).
        MountStopped => "execution.risk.mount_stopped":
            "mount-stopped: the mount's not-active policy `stop` stopped it, so it opens nothing until the operator \
             resumes it (`vike-trader trade strategy resume`); a covered reduce passes (decision 0305)",
        /// The account's exposure cannot be valued, so its ceiling cannot be judged.
        AccountExposureUnpriced => "execution.risk.account_exposure_unpriced":
            "account-exposure-unpriced (an open position or live order on this account has no price yet, so \
             max_account_exposure cannot be judged)",
        /// The account's projected exposure passes its ceiling: the projection and the ceiling.
        OverAccountExposure { projected: f64, cap: f64 } => "execution.risk.over_account_exposure":
            "over-account-exposure (projected {projected:.2} > max_account_exposure {cap:.2})",
        /// A combo names `symbol` in two legs.
        RepeatedLegSymbol { symbol: vike_marketdata::Symbol } => "execution.risk.repeated_leg_symbol":
            "repeated-leg-symbol ({symbol})",
        /// A combo leg's size `qty` is not a multiple of its lot: its grid takes `admitted`.
        LegOffGridQty { symbol: vike_marketdata::Symbol, qty: f64, admitted: f64 }
            => "execution.risk.leg_off_grid_qty":
            "leg {symbol}: off-grid-qty ({qty} is not a lot multiple; the grid takes {admitted})",
        /// A combo's leg on `symbol` refused by `refusal` (its ratio, its mark, a gate lane, the spot sell rule).
        Leg { symbol: vike_marketdata::Symbol, refusal: Box<RefusalExecutionRisk> } => carries refusal,
            "execution.risk.leg": "leg {symbol}: {refusal}",
        /// An emulated parent (decision 0275) the gate refuses whole at its accept (`Engine::judge_whole`), by
        /// `refusal` (`vike_core`'s emulated-order accept).
        EmulatedParent { refusal: Box<RefusalExecutionRisk> } => carries refusal, "execution.risk.emulated_parent":
            "EMULATED_PARENT_DENIED: the pre-trade gate refuses it whole: {refusal}",
        /// A reduce-only order whose size its lot rounds past the `position` it reduces, which holds no whole `lot`, so
        /// no size on the lot can reduce it and the position stays as it is ([`RiskGate`]'s reduce-only floor).
        ReduceOnlyOvershoot { position: f64, lot: f64 } => "execution.risk.reduce_only_overshoot":
            "reduce-only-overshoot: the position of {position} holds no whole lot of {lot}, so no order on the lot can \
             reduce it and it stays as it is; nothing was sent",
        /// A lane that names no figure: its denial's word.
        Plain { denial: RefusalOrderDenial } => carries denial, "execution.risk.plain": "{denial}",
        /// The order's price, trigger price or quantity is no finite number (`vike_model::non_finite_refusal`, the
        /// one law the gate applies at its entry, cap or no cap, the owner's «fix» of 2026-12-21): `terms` names it.
        Terms { terms: Box<vike_model::RefusalOrderTerms> } => carries terms, "execution.risk.terms": "{terms}",
        /// The order's `price` lies off the venue's BANDED price grid there, which moves in steps of `tick`
        /// (`vike_model::GridTickBands`: an IBKR market rule, the datahub's row of the symbol), so the venue would
        /// refuse it ([`RiskGate`]'s band lane: the one law, no bridge keeps a copy). The lane is
        /// `RefusalOrderDenial::BrokenTerms` (its price cannot be placed as stated), so its figured variant is named
        /// for it (decision 0319); its id says which terms: `execution.risk.price_off_band`.
        BrokenTerms { price: f64, tick: f64 } => "execution.risk.price_off_band":
            "price-off-band: {price} is not on the venue's price grid at that price, which moves in steps of \
             {tick} there; nothing was sent",
        /// The account's open risk to its stops already takes `open` of its `cap`
        /// (`[risk] open_risk_percent_max` of its sizing equity), so an opening order is left nothing
        /// ([`account_rules::open_risk_cut`]).
        OpenRiskFull { open: f64, cap: f64 } => "execution.risk.open_risk_full":
            "open-risk-full: the account's open risk to its stops is {open:.2} of the {cap:.2} its \
             open_risk_percent_max allows, so this opening order is refused; a reduce is not",
        /// A position or an order of the account, or the order itself, has no price, so the open-risk ceiling
        /// cannot be judged: refused, fail closed.
        OpenRiskUnpriced => "execution.risk.open_risk_unpriced":
            "open-risk-full: a position or an order of this account has no price yet, so its open risk cannot \
             be judged; an opening order is refused, a reduce is not",
    }
}

impl RefusalExecutionRisk {
    /// The lane that refused: the typed word the strategy hears and the `denial` the record carries. A leg's is the
    /// lane of the refusal it carries.
    #[must_use]
    pub fn denial(&self) -> RefusalOrderDenial {
        match self {
            Self::CashOversell { .. } => RefusalOrderDenial::CashOversell,
            Self::CashOverbuy { .. } => RefusalOrderDenial::CashOverbuy,
            Self::MountLeverageUnpriced | Self::MountLeverageOver { .. } => {
                RefusalOrderDenial::OverMountLeverage
            }
            Self::MountStopped => RefusalOrderDenial::MountStopped,
            Self::AccountExposureUnpriced => RefusalOrderDenial::AccountExposureUnpriced,
            Self::OverAccountExposure { .. } => RefusalOrderDenial::OverAccountExposure,
            Self::RepeatedLegSymbol { .. } => RefusalOrderDenial::RepeatedLegSymbol,
            Self::LegOffGridQty { .. } => RefusalOrderDenial::LegOffGridQty,
            Self::ReduceOnlyOvershoot { .. } => RefusalOrderDenial::ReduceOnlyOvershoot,
            Self::Leg { refusal, .. } | Self::EmulatedParent { refusal } => refusal.denial(),
            Self::Plain { denial } => *denial,
            Self::Terms { .. } => RefusalOrderDenial::BrokenTerms,
            Self::OpenRiskFull { .. } | Self::OpenRiskUnpriced => RefusalOrderDenial::OpenRiskFull,
            Self::BrokenTerms { .. } => RefusalOrderDenial::BrokenTerms,
        }
    }

    /// **This refusal as it travels** (decision 0319), built from the figures it holds with no format, no lock and
    /// no allocation (a figure is an inline param; only a non-finite one, or a leg's symbol, is a text): a plain
    /// lane's is its denial's own code, every other variant's its own. Its render is its `Display`: the variant
    /// test proves it per variant (the type's doc).
    #[must_use]
    pub fn code(&self) -> vike_errors::ErrorCode {
        match self {
            Self::Plain { denial } => denial.error_code(),
            figures => figures.error_code(),
        }
    }
}

/// **The one decision of a mount's not-active policy** (decision 0305, verdict 8's table), for the change
/// of its status from `old` to `new`; pure, shared by the live core and the simulator.
///
/// The policy acts when the status LEAVES `Active` for a cause it answers, once: when `new` is such a status
/// and `old` was not (`Active`, or a status the policy lets pass, below). Moving on between two answered
/// statuses is nothing (the first change acted), and so is everything under `keep_running`.
///
/// - **Passed, nothing:** `Active` (the strategy hears it and quotes again; a stopped mount stays stopped);
///   a LINK cause (`GatewayLinkDown`, `VenueLinkDown`: a cancel could not be delivered, and the link dead-man
///   cancels after its grace); and the two waits that lift by themselves, `AwaitingReconcile` (the tail of a
///   link episode, verdict 10: the strategy waits for the pass, then trades) and `AwaitingFirstBalance` (an
///   account coming UP, verdict 11). So a link blip and its reconcile pass stop nothing, and a mount whose
///   account starts late never left `Active`.
/// - **The link dead-man tripping** (`LinkDeadman`, out of a link cause): `pause` adds nothing to the
///   dead-man's own cancel, `stop` stops the mount.
/// - **Any other cause**: `pause` cancels the mount's own opening orders, `stop` does that and stops it.
///
/// It never closes a position (decision 0169), and the status itself is the producer's: nothing here
/// lifts or sets one. Called on a TRANSITION; the status a mount starts at is no transition.
#[must_use]
pub fn not_active_policy_actions(
    old: &TradingStatus,
    new: &TradingStatus,
    policy: NotActivePolicy,
) -> PolicyActions {
    use TradingStatusCause as C;
    let passed = |s: &TradingStatus| {
        s.state() == TradingState::Active
            || matches!(
                s.cause(),
                Some(
                    C::GatewayLinkDown
                        | C::VenueLinkDown
                        | C::AwaitingReconcile
                        | C::AwaitingFirstBalance
                )
            )
    };
    if passed(new) || !passed(old) {
        return PolicyActions::default();
    }
    // the dead-man cancelled what the link held: `pause` adds nothing, `stop` still stops
    let cancel_own_opening = new.cause() != Some(C::LinkDeadman);
    match policy {
        NotActivePolicy::KeepRunning => PolicyActions::default(),
        NotActivePolicy::Pause => PolicyActions { cancel_own_opening, stop_mount: false },
        NotActivePolicy::Stop => PolicyActions { cancel_own_opening, stop_mount: true },
    }
}

/// **A mount's trading status** (decision 0305): `status`, its account's (folded with its legs' accounts'), folded
/// with its budget latch when it is latched (`latched_since`: `MountBudgetLatch` at `Reducing` on `route`, the mount's
/// own account, standing since then), so a latched mount is never more `Active` than its latch and a stricter account
/// still wins. The one law [`not_active_policy_actions`] is asked of per mount: vike-core's status cache folds each
/// mount by it (`crates/vike-core/src/runtime/cold/trading_status.rs`'s `fold_mount` and `leg_status`), and the
/// simulator's trading-status schedule answers a latched mount's change by it.
#[must_use]
pub fn trading_status_mount(
    status: TradingStatus,
    route: Option<AccountRef>,
    latched_since: Option<i64>,
) -> TradingStatus {
    let Some(since_ms) = latched_since else { return status };
    status.fold(TradingStatus::caused(route, TradingStatusCause::MountBudgetLatch, since_ms))
}

/// How much of a live, un-filled order the margin and exposure lanes count, the ONE rule live's
/// `Engine::counted_remaining` and the backtest's `OrderBrokerSimulator` folds both ask: `remaining`,
/// gross, unless the order commits nothing, for a non-finite or non-positive remainder, or for a
/// covered reduce against `position` (it frees margin rather than consuming it, and charging it
/// would deny flattens during a drawdown).
///
/// [`vike_model::is_covered_reduce`] takes no `reduce_only` flag: a flag arm would be implied by the
/// first, so a `reduce_only` order is judged the same either way.
///
/// **The cover is read on the lot** (decision 0346, `vike_model::reduce_on_lot`): an exit of the whole of a position a
/// float dust off it (`0.3 - 0.1` held, `0.2` resting) commits nothing. `lot` is the gate's lot for the symbol, asked
/// only when an order opposing the position misses covering it by no more than any lot's dust
/// ([`reduce_miss_is_dust`]); every other answer is the raw one, and the same with the lot read or not (the proof is
/// the rounding spec's site #47).
///
/// How often: once per live un-filled order per exposure or margin fold (the engine's `counted_remaining` and
/// `counted_legs`, the simulator's folds); the lot is read on a stop-and-reverse or an exit larger than the position
/// only.
#[must_use]
#[inline]
pub fn committed_quantity(
    remaining: f64,
    side: i32,
    position: f64,
    lot: impl Fn() -> Option<f64>,
) -> Option<f64> {
    // Spelled so NaN is visible.
    if !remaining.is_finite() || remaining <= 0.0 {
        return None;
    }
    if vike_model::is_covered_reduce(side, position, remaining) {
        return None;
    }
    // an opposing order its position does not cover is asked out of line, a yes or no through a `dyn` lot made in
    // this arm (`&lot` would be stored on every call), so the caller's frame holds no dust test and no closure, and the
    // one answer is `remaining` (F0 `sampled-core 100000 rules`: +11 instructions an order with them in line)
    if vike_model::is_reducing_direction(side, position)
        && covers_on_lot(remaining, side, position, &move || lot())
    {
        return None;
    }
    Some(remaining)
}

/// Whether a reduce of `qty` that misses covering `held` (`qty > held`) could still cover it on SOME lot: on one
/// multiple `k · lot` with `k ≥ 1`, the two snaps of `vike_model::reduce_on_lot` sum to at most `2e-9 · lot` plus four
/// ULPs of each, and `lot ≤ held · (1 + 1e-9)`. A miss past this is an open on every lot, read with none.
///
/// How often: per [`committed_quantity`] call on an opposing order its position does not cover.
#[inline]
fn reduce_miss_is_dust(qty: f64, held: f64) -> bool {
    qty - held <= 2e-9 * qty.max(held) + 8.0 * f64::EPSILON * (qty + held)
}

/// Whether an order of `remaining` opposing `position`, which does not cover it raw, covers it on the lot: never past
/// any lot's dust ([`reduce_miss_is_dust`]), else as `vike_model::reduce_on_lot` reads both.
///
/// How often: rare, a stop-and-reverse or an exit larger than its position; the lot read only within dust of its size.
#[cold]
#[inline(never)]
fn covers_on_lot(remaining: f64, side: i32, position: f64, lot: &dyn Fn() -> Option<f64>) -> bool {
    if !reduce_miss_is_dust(remaining, position.abs()) {
        return false;
    }
    let (position, qty) = vike_model::reduce_on_lot(side, position, remaining, lot());
    vike_model::is_covered_reduce(side, position, qty)
}

/// **A spot (CASH) account cannot sell more base than it holds**: the verdict on a SELL of `qty`, the ONE
/// rule live's `Engine::cash_oversell_denial` and the backtest's `OrderBrokerSimulator` both ask. What is free
/// is the long `position` holds (none when flat or short) less `out`, the remaining quantity of every
/// live sell already out on the symbol but those of this order's own linked group. `group` is that group
/// when the order is a leg of one (`vike_execution::execution_engine::LinkedExits`): each set's live legs'
/// remaining quantity, and the set this order belongs to; the group claims its largest set (this order
/// added to its own), never the sum of every leg. Refused ([`RefusalExecutionRisk::CashOversell`]) when the claim
/// passes what is free by more than the float dust of that difference ([`vike_model::cap_on_step`], decision 0346:
/// the scale the larger of the position and what is out, a step the symbol's `lot`, none without one).
///
/// How often: once per sell judged on a spot (cash) account.
#[must_use]
pub fn cash_oversell_refusal(
    position: f64,
    out: f64,
    group: Option<(&[f64], usize)>,
    qty: f64,
    lot: Option<f64>,
) -> Option<RefusalExecutionRisk> {
    let free = (position.max(0.0) - out).max(0.0);
    let claim = group.map_or(qty, |(sets, own)| {
        sets.iter()
            .enumerate()
            .map(|(i, live)| live + if i == own { qty } else { 0.0 })
            .fold(0.0, f64::max)
    });
    // the plain comparison first: the dust is read only past it (`oversell_past_dust`)
    (claim > free && oversell_past_dust(claim, free, position, out, lot))
        .then_some(RefusalExecutionRisk::CashOversell { free, qty })
}

/// [`cash_oversell_refusal`]'s float dust: whether `claim`, already past `free`, is past it by more than
/// [`vike_model::cap_on_step`] of it (the scale the larger of the position and what is out, a step the `lot`, none
/// without one). The same verdict as asking it alone: the dust is never negative, so a claim past the dust's cap is
/// past `free`, and a NaN one is past neither.
///
/// How often: once per sell on a spot (cash) account whose claim passes what is free (a refusal, or float dust).
#[cold]
#[inline(never)]
fn oversell_past_dust(claim: f64, free: f64, position: f64, out: f64, lot: Option<f64>) -> bool {
    claim > vike_model::cap_on_step(free, position.abs().max(out), lot.unwrap_or(0.0))
}

/// **A paper spot (CASH) book cannot buy more than its free cash pays for, the commission included**: the verdict on a
/// buy that costs `cost` (its notional plus the taker commission) against the `free` cash its engine gathered
/// (`vike_execution::Engine`'s `cash_overbuy_denial`, whose doc says what both figures hold). The twin of
/// [`cash_oversell_refusal`]. Refused ([`RefusalExecutionRisk::CashOverbuy`]) past `free` by more than the float
/// dust of that sum ([`vike_model::cap_on_step`], decision 0346): `scale` is the largest of [`cash_free`]'s four
/// terms and `lot_cost` what one lot of the buy costs ([`cash_buy_cost`] of a lot, `0.0` with no lot).
///
/// How often: once per buy judged on a paper spot (cash) book.
#[must_use]
#[inline]
pub fn cash_overbuy_refusal(
    free: f64,
    cost: f64,
    scale: f64,
    lot_cost: f64,
) -> Option<RefusalExecutionRisk> {
    // the plain comparison first: the dust is read only past it (`past_dust`)
    (cost > free && past_dust(cost, free, scale, lot_cost))
        .then_some(RefusalExecutionRisk::CashOverbuy { free, cost })
}

/// **Whether `figure`, already past `cap`, is past it by more than its float dust**: `figure >`
/// [`vike_model::cap_on_step`]`(cap, scale, step_value)`, asked only once the plain `figure > cap` holds, which is
/// the same verdict (decision 0346): the dust is never negative and is none when it is not finite, so a figure past
/// the dust's cap is past `cap`, and a NaN figure or cap is past neither.
///
/// How often: once per judgement whose figure passes its plain cap (a refusal, or float dust at the cap).
#[cold]
#[inline(never)]
fn past_dust(figure: f64, cap: f64, scale: f64, step_value: f64) -> bool {
    figure > vike_model::cap_on_step(cap, scale, step_value)
}

/// **The free cash a paper spot (CASH) buy may spend**, the `free` [`cash_overbuy_refusal`] judges against:
/// `equity - cash_held - margin_in_use - buys_out`, in that order. The ONE list of its terms; each engine gathers
/// them from its own book (`vike_execution::Engine`'s `cash_overbuy_denial`, the backtest's
/// `OrderBrokerSimulator::cash_buy_refusal`), each sum compensated:
/// - `equity`: the account's equity. A paper balance is a DELTA (seed, realized PnL, commissions), so the coins it holds
///   were never paid out of it;
/// - `cash_held`: every holding of a `Cash` symbol, gross, at its price;
/// - `margin_in_use`: the margin of every symbol that is not `Cash`, its position and its live orders, each at the
///   market's price and at [`cash_margin_rate`];
/// - `buys_out`: every live buy already out on a `Cash` symbol, at its own price (a limit's, else a stop's
///   trigger), else the market's; the judged order itself left out (a modify), an order in flight counted.
///
/// On a margin account `cash_held` and `buys_out` are 0, and the figure is `equity - margin_in_use`, its free
/// margin.
#[must_use]
pub fn cash_free(equity: f64, cash_held: f64, margin_in_use: f64, buys_out: f64) -> f64 {
    equity - cash_held - margin_in_use - buys_out
}

/// **The margin rate [`cash_free`]'s `margin_in_use` holds `symbol` at**, a paper spot buy of `buy_symbol` being
/// judged: `symbol`'s own initial-margin rate ([`RiskLimits::initial_margin_for`]: its row, else the engine-wide
/// rate), else `buy_symbol`'s, else 1, the full price. `limits` is the engine's pre-trade limits; `None` (a backtest
/// with no gate armed) is 1. A leverage stated outside the limits is no rate here.
#[must_use]
pub fn cash_margin_rate(
    limits: Option<&RiskLimits>,
    symbol: vike_marketdata::Symbol,
    buy_symbol: vike_marketdata::Symbol,
) -> f64 {
    let rate = |s| limits.and_then(|l| l.initial_margin_for(s));
    rate(symbol).or_else(|| rate(buy_symbol)).unwrap_or(1.0)
}

/// **What a paper spot (CASH) buy costs**, the `cost` [`cash_overbuy_refusal`] judges: `qty` at `price` (its own,
/// else the market's) through its contract `value` ([`vike_model::ContractValue::gross_notional`]), plus `fee`,
/// the whole order's taker commission. The other half of [`cash_free`].
#[must_use]
pub fn cash_buy_cost(
    value: vike_model::ContractValue,
    qty: f64,
    price: f64,
    commission: f64,
) -> f64 {
    value.gross_notional(qty, price) + commission
}

/// **An order on a symbol its engine was not told about** (decision 0173): `symbol-not-admitted` when
/// [`RiskLimits::deny_unadmitted_symbols`] is set, `symbol` is not empty (an empty one is the mounted symbol) and
/// `admitted` answers `false` (`vike_execution::Engine::accepts_symbol_key`, the gather). `admitted` is asked only
/// when the first two hold, as the engine's own test was: an engine that does not deny pays for no lookup.
#[must_use]
#[inline]
pub fn symbol_refusal(
    limits: &RiskLimits,
    symbol: vike_marketdata::Symbol,
    admitted: impl FnOnce() -> bool,
) -> Option<RefusalOrderDenial> {
    (limits.deny_unadmitted_symbols && !symbol.is_empty() && !admitted())
        .then_some(RefusalOrderDenial::SymbolNotAdmitted)
}

/// Where an order's TRIGGER goes on its symbol's `tick`: the model's side-directed snap (decision 0269
/// row 27, the owner's G1), so one stop rests at one price on every venue whatever that venue would do
/// with an off-grid one. A STOP's goes away from the market ([`vike_model::snap_stop`]: a buy up, a sell
/// down), so it never fires before its level; a STOP-LIMIT's and a TAKE-PROFIT's go as a limit's price
/// ([`vike_model::snap_limit`]: a buy down, a sell up). It moves a trigger by less than one tick.
///
/// Left as stated: any other kind's trigger (a trailing order's is its ACTIVATION, whose side is the
/// venue's), no tick, and a non-finite trigger, which the snap would turn into a NaN that every cap
/// below lets through where an infinity is caught.
///
/// The gate's rule, and also the rule of the two places that hold a stop and FIRE it themselves, the
/// core's held arms and the backtest simulator ([`working_trigger_on_grid`]), so a stop fires where the
/// venue would have rested it.
pub fn trigger_on_grid(order_type: &OrderType, side: i32, trigger: f64, tick: Option<f64>) -> f64 {
    match order_type {
        _ if !trigger.is_finite() => trigger,
        OrderType::Stop => vike_model::snap_stop(side, trigger, tick),
        OrderType::StopLimit | OrderType::TakeProfit => vike_model::snap_limit(side, trigger, tick),
        _ => trigger,
    }
}

/// **`request`'s `(price, qty, trigger_price)` on its symbol's grid** of `tick` and `lot` (`None`: that one is left as
/// stated), by the gate's normalize itself ([`sent_terms`]): a limit's price on the tick in the trader's favour (a buy
/// down, a sell up; a stop's one price, which IS its trigger, as its trigger), the size to the lot, a trigger by
/// [`trigger_on_grid`]. The ONE law a bridge that signs only on the grid it is lent (decision 0337 item 4) puts an order
/// on that grid with, so a limit the gate held no tick for never goes out a tick worse than the trader stated.
#[must_use]
#[inline]
pub fn order_on_grid(
    request: &vike_model::OrderRequest,
    tick: Option<f64>,
    lot: Option<f64>,
) -> (Option<f64>, f64, Option<f64>) {
    let terms = (request.price, request.trigger_price);
    let (price, trigger, qty) =
        sent_terms(&request.order_type, request.side, terms, request.qty, (tick, lot));
    (price, qty, trigger)
}

/// [`RiskGate`]'s band lane on limits that may hold a banded grid: `held` learns whether they do
/// ([`RiskLimits::holds_tick_bands`], kept until their next write), and the bands of the order's symbol
/// ([`RiskLimits::tick_bands_for`]) judge each of its prices ([`off_band`]): the first price off its band and the band's
/// tick there, which the gate refuses as `BrokenTerms` at its call, naming its lane. Cold: limits that hold none answer
/// by their kept byte, in the gate's frame. The symbol is `request.symbol`, the one handle its rows were read by: a
/// caller's interned key IS the order's own symbol (`vike_execution`'s `OrderHandle::of` debug-asserts it).
#[cold]
#[inline(never)]
fn band_refusal(
    limits: &RiskLimits,
    held: &mut Option<bool>,
    request: &vike_model::OrderRequest,
    price: Option<f64>,
    trigger: Option<f64>,
) -> Option<(f64, f64)> {
    if !*held.get_or_insert_with(|| limits.holds_tick_bands()) {
        return None;
    }
    let bands = limits.tick_bands_for(request.symbol)?;
    off_band(bands, request, price, trigger)
}

/// **The first price of `request` off `bands`** ([`vike_model::GridTickBands::off_band`]): its `price` and `trigger` as
/// the gate put them on its tick, then an adjustment's level and its target's stop and limit
/// (`vike_model::OrderStopAdjust`), with the band's tick there; `None` when each lies on its band.
#[cold]
fn off_band(
    bands: vike_model::GridTickBands,
    request: &vike_model::OrderRequest,
    price: Option<f64>,
    trigger: Option<f64>,
) -> Option<(f64, f64)> {
    let adjusted = request.adjust.map(|a| {
        let limit = match a.to {
            vike_model::OrderStopAdjustTo::StopLimit { limit, .. } => Some(limit),
            vike_model::OrderStopAdjustTo::Stop { .. }
            | vike_model::OrderStopAdjustTo::Trailing { .. } => None,
        };
        [Some(a.at), Some(a.to.stop()), limit]
    });
    [price, trigger]
        .into_iter()
        .chain(adjusted.into_iter().flatten())
        .flatten()
        .find_map(|p| bands.off_band(p).map(|tick| (p, tick)))
}

/// [`RiskGate`]'s reduce-only ROUND-DOWN (the gate's doc at its one call): `qty`, on `lot`, goes down to the whole lots
/// the `position` holds, its executed part kept, with its still-executable size read on the lot as the gate reads it.
/// `stands` is the position as it stands and `position` as its lot reads it. The lot the reduce is read on is found
/// again here ([`vike_model::reduce_lot`], the gate's lot arm's own), not carried out of that arm: carried, it lived
/// across the status arm on every order the gate judges. A position holding no whole lot is refused, naming it. Out of
/// the gate's frame: an order that fits its position never comes here.
#[cold]
#[inline(never)]
fn reduce_only_round_down(
    lot: Option<f64>,
    side: i32,
    (stands, position): (f64, f64),
    qty: f64,
    already_executed: f64,
) -> Result<(f64, f64), RefusalExecutionRisk> {
    let step = lot.unwrap_or(0.0);
    let held = vike_model::floor_to_step(position.abs(), step);
    if held <= 0.0 {
        return Err(RefusalExecutionRisk::ReduceOnlyOvershoot { position, lot: step });
    }
    let qty = held + (qty - still_executable(qty, already_executed));
    let on = vike_model::reduce_lot(lot, side, stands);
    Ok((qty, vike_model::position_on_lot(still_executable(qty, already_executed), on)))
}

/// `request` put on a lent `grid` in place by [`order_on_grid`], the grid read as the gate reads one
/// (`vike_model::nz_step`: a `0.0` is no step): what a bridge that signs only on the grid it is lent sends.
pub fn put_order_on_grid(
    request: &mut vike_model::OrderRequest,
    grid: &vike_model::SymbolProperties,
) {
    use vike_model::nz_step;
    let (price, qty, trigger_price) =
        order_on_grid(request, nz_step(grid.tick_size), nz_step(grid.step_size));
    (request.price, request.qty, request.trigger_price) = (price, qty, trigger_price);
}

/// A modify's new `price` of `order` on a lent `grid`, as [`put_order_on_grid`] puts an order's own price.
#[must_use]
pub fn modified_price_on_grid(
    order: &vike_model::OrderRequest,
    price: f64,
    grid: &vike_model::SymbolProperties,
) -> f64 {
    let grid = (vike_model::nz_step(grid.tick_size), None);
    let (on, _, _) = sent_terms(&order.order_type, order.side, (Some(price), None), 0.0, grid);
    on.unwrap_or(price)
}

/// A modify's new `qty` on a lent `grid`: to the lot, as [`put_order_on_grid`] puts a submit's size.
#[must_use]
pub fn modified_qty_on_grid(qty: f64, grid: &vike_model::SymbolProperties) -> f64 {
    round_to(qty, vike_model::nz_step(grid.step_size))
}

/// [`trigger_on_grid`] for an order that rests where it fires (a core-held arm, a backtest's resting
/// order), whose `price` is its trigger: a stop's, a stop-limit's and a take-profit's go on the grid,
/// any other kind is left as it is.
pub fn working_trigger_on_grid(order: &mut vike_model::OrderResting, tick: Option<f64>) {
    use vike_model::OrderKind;
    let order_type = match order.kind {
        OrderKind::Stop => OrderType::Stop,
        OrderKind::StopLimit => OrderType::StopLimit,
        OrderKind::TakeProfit => OrderType::TakeProfit,
        _ => return,
    };
    order.price = order.price.map(|p| trigger_on_grid(&order_type, order.side, p, tick));
}

/// **The price, trigger and size an order goes out at on its symbol's grid** (`tick`, `lot`): the gate's normalize
/// ([`RiskGate`]), the tradehub door's, which judges an order on the grid it holds, and a bridge's on the grid it is lent
/// ([`order_on_grid`]). A limit's price goes on the tick in the trader's favour and the size on the lot
/// (`vike_model::sent_on_grid`); the trigger, and a stop's one price, which IS its trigger (a modify projects it into
/// `price`: `vike_model::modified_price_is_trigger`), go by [`trigger_on_grid`].
/// `inline(always)`: the gate's normalize of every order (`RiskGate::judge`); `#[inline]` left it out of line and its
/// tuples went through the stack both ways, +75 instr an order (F0 2026-12-22: core +3.28 instr/bar, -0.40 with it).
#[inline(always)]
#[must_use]
pub fn sent_terms(
    order_type: &OrderType,
    side: i32,
    (price, trigger): (Option<f64>, Option<f64>),
    qty: f64,
    (tick, lot): (Option<f64>, Option<f64>),
) -> (Option<f64>, Option<f64>, f64) {
    let on_grid = |p: f64| trigger_on_grid(order_type, side, p, tick);
    let sent = |limit| vike_model::sent_on_grid(side, limit, qty, tick, lot);
    // the kind is asked only of an order that states a price: its test is not free (`OrderType` has a word variant)
    let (price, qty) = match price {
        None => sent(None),
        Some(p) if vike_model::modified_price_is_trigger(order_type) => {
            (Some(on_grid(p)), sent(None).1)
        }
        Some(p) => sent(Some(p)),
    };
    (price, trigger.map(on_grid), qty)
}

/// **The limit an order is judged at** from its `price` as it goes out ([`sent_terms`]): none for a MARKET order,
/// which fills at the market whatever price it names; a DISCRETIONARY limit's worst price, L + d for a buy and L − d
/// for a sell (decision 0267); else its price. The gate's collar, notional and margin read it, and the tradehub door
/// sizes an order at it, or at its trigger when it has none.
#[inline]
#[must_use]
pub fn judged_limit(
    order_type: &OrderType,
    side: i32,
    price: Option<f64>,
    discretion: Option<f64>,
) -> Option<f64> {
    // no price, no limit, whatever the kind; the kind is asked only of an order that states one
    let p = price?;
    if matches!(order_type, OrderType::Market) {
        return None;
    }
    Some(match discretion {
        Some(d) if side > 0 => p + d,
        Some(d) => p - d,
        None => p,
    })
}

/// Apply [`RiskLimits::max_sizing_equity`] to an already-resolved equity, the ONE place the ceiling
/// is applied: `Engine::cap_sizing_equity` and the backtest's `OrderBrokerSimulator::gate_order` both
/// call it. `None` returns the figure verbatim (bit-identical, not `min`'d against an infinity).
///
/// ⚠ **A comparison, deliberately NOT `f64::min`.** `min` returns the OTHER operand for a NaN, so a
/// poisoned equity (`Account::equity_all` goes NaN off one NaN mark slot) would come out as the
/// operator's ceiling — a plausible number the gate ADMITS against, where the NaN would have failed
/// every comparison and denied. A cap may only LOWER a real figure; `NaN > cap` is false, so the NaN
/// passes through to every downstream guard.
#[must_use]
#[inline]
pub fn capped_equity(ceiling: Option<f64>, equity: f64) -> f64 {
    match ceiling {
        Some(cap) if equity > cap => cap,
        _ => equity,
    }
}

/// **A COIN LEDGER sizes from its starting capital, never from the venue's wallet** (decision 0258, the owner's
/// ruling of 2026-11-15: a 100 BTC wallet with a 1000 USD seed sizes from 1000), the ONE rule
/// `vike_execution::Engine::cap_at_coin_seed` gathers for at every acting site, before [`capped_equity`].
///
/// On a coin ledger whose coin is priced at `rate` and whose wallet is adopted (`authoritative`), `equity` is the whole
/// wallet in dollars, so it is capped at `seed + own PnL`: what the wallet holds beyond this engine's own realized PnL,
/// commissions and funding (`wallet_beyond_own`, in coin: the venue's money, not this engine's), valued at `rate`, less the
/// seed (`coin_seed`, the seed held in coin, at `rate`; `seed` itself until it is converted), comes off it when it is
/// positive. `equity` comes back verbatim for a delta balance (it reads `seed + own PnL` already) and a wallet holding
/// no more than that, and `wallet_beyond_own` is asked only of an adopted wallet. An engine that is no coin ledger has
/// no `rate` and never calls this: its gather returns first, so the per-fill path reads nothing for it.
#[must_use]
#[inline]
pub fn coin_seed_capped_equity(
    equity: f64,
    rate: f64,
    authoritative: bool,
    seed: f64,
    coin_seed: Option<f64>,
    wallet_beyond_own: impl FnOnce() -> f64,
) -> f64 {
    if !authoritative {
        return equity;
    }
    let base = coin_seed.map_or(seed, |coin| coin * rate);
    let over = wallet_beyond_own() * rate - base;
    if over > 0.0 { equity - over } else { equity }
}

/// One row of a mount's book as [`judge_mount_leverage`] reads it: the mount's attributed position on one
/// instrument (a `vike_execution::MountAttribution` row's `size` and `average_price`), keyed as its engine keys the
/// row, that instrument's MARK now (`None` when nothing prices it), its contract value, and the mount's RESTING
/// orders on it (`resting`). Empty `resting` judges as before, bit for bit.
#[derive(Debug, Clone)]
pub struct MountLeverageRow<K> {
    pub key: K,
    pub size: f64,
    pub average_price: f64,
    pub price: Option<f64>,
    pub value: vike_model::ContractValue,
    /// **The mount's set R on this row, the ONE list of its rules** (decision 0249's amendment of 2026-12-19); the
    /// live core (`vike_core`'s `leverage_resting`) and the simulator (`OrderBrokerSimulator::leverage_resting`)
    /// each hand their own book by it. Every order of the MOUNT still resting or held, each one leg
    /// ([`mount_leverage_resting_leg`]: what is still to fill at its own price), on the row its fill would book
    /// into (a row the mount holds nothing of counts too):
    /// - its own orders at a venue, in flight to it, and the orders the engine holds itself: an OTO child waiting
    ///   for its parent's fill, an order held for its release, an emulated parent's UNSENT remainder (its live
    ///   child is an order of its own);
    /// - an arm the engine fires itself at its trigger, a trailing one at its level now (none yet: at the mark);
    /// - a COMBO leg by leg, each on its own row, at its leg's limit.
    ///
    /// Linked by index within the row as an order list links them: an OTO child's `parent` an earlier leg (a child
    /// whose parent is not here counts ALONE, the careful side), OCO and OUO siblings `linked`. Left out: the
    /// verb's OWN unit (the order a modify names and its list's legs), an order whose cancel is out with the held
    /// children it takes, and what the hook being judged freed first (its cancels, a mass cancel's reach, a
    /// size-only decrease counted at its new size).
    pub resting: Vec<MountLeverageLeg>,
}

/// **One RESTING order of a mount as its leverage cap counts it**, the leg [`MountLeverageRow::resting`] holds, both
/// engines' one valuation: `side` · `left` (what is still to fill) at the price [`mount_leverage_price`] puts it
/// at, of its `limit` and `trigger` and a discretionary limit's `discretion` (`None`: a market order, valued at the
/// mark). Its links are empty: the caller sets `parent` and `linked` by index within its row.
#[must_use]
pub fn mount_leverage_resting_leg(
    side: i32,
    left: f64,
    (limit, trigger): (Option<f64>, Option<f64>),
    discretion: Option<f64>,
) -> MountLeverageLeg {
    let price = mount_leverage_price(side, (limit, trigger), discretion);
    MountLeverageLeg { side, quantity: left, price, ..Default::default() }
}

/// One leg of an order [`judge_mount_leverage`] judges, or of an order RESTING on a row ([`MountLeverageRow::resting`]):
/// a single order is one leg, a modify the unit [`mount_leverage_modify_unit`] judges it as, an order list one per
/// leg, a combo one per leg row. `side` · `quantity`, its OWN price (its limit or trigger,
/// a discretionary limit's worst; `None` for a market order), the earlier leg whose fill arms it (an OTO
/// `parent`), and the legs it is an ALTERNATIVE to (`vike_model::OrderListLeg::linked`, OCO or OUO: of a
/// linked set one leg at most counts).
#[derive(Debug, Clone, Default)]
pub struct MountLeverageLeg {
    pub side: i32,
    pub quantity: f64,
    pub price: Option<f64>,
    pub parent: Option<usize>,
    pub linked: Vec<usize>,
}

/// **The mount leverage cap [`judge_mount_leverage`] holds a mount to**, of its figure `cap`
/// ([`vike_model::MountBudget::max_leverage`]): the figure when it is finite and at least 1, else none (OFF). What a
/// strategy reads as its own cap (`vike_model::OrderBroker::leverage_ceiling`'s `mount`), so it reads the
/// judge's.
#[must_use]
pub fn mount_leverage_cap(cap: Option<f64>) -> Option<f64> {
    cap.filter(|c| c.is_finite() && *c >= 1.0)
}

/// **The ONE judge of a mount's leverage cap** ([`vike_model::MountBudget::max_leverage`]), a SOFT pre-trade
/// budget judged per verb, the live drain's (`vike_core`'s `leverage_refusal_on`) and the backtest's
/// (`OrderBrokerSimulator::leverage_refusal`): why ONE verb is refused, or `None`. The verb is `order`, the
/// rows it trades (`(key, contract value, legs there)` each): one row for an order, a list, a bracket or a
/// modify, one row per leg for a COMBO, which fills all its legs or none. It is judged against the mount's OWN
/// attributed `rows`, never the account's positions, WITH the mount's resting orders on each of them
/// ([`MountLeverageRow::resting`], decision 0249's amendment of 2026-12-19). Both engines hand every order of the
/// mount still resting, the verbs already let through in the same hook included, so a hook's verbs are summed in
/// the order they are judged and a repeated amend cannot ratchet. The engine's `RiskGate` is the account's hard
/// limit.
///
/// 1. The verb's OUTCOMES on each row it trades, in QUANTITY: a single row's two reach extremes (an OTO
///    child counting only where its parent filled, at any depth, and of linked legs, OCO or OUO, the worst
///    single one, never their sum), a combo's none or all.
/// 2. A COVERED REDUCE (every outcome moves every row it trades only toward flat) passes unjudged,
///    reduce-only or not, whatever rests; any other verb is judged, a reduce-only order too (its fill is
///    bounded by the ACCOUNT's position, which a sibling's holding can make larger than the mount's).
/// 3. Each row's resting orders reach two extremes by the same rule (an OTO child where its parent filled,
///    linked legs as alternatives): all its resting sells filled, or all its buys. After an outcome each row
///    takes the WORSE of the two, never their sum, so a two-sided quote counts its larger side and an exit
///    resting inside the row's position adds nothing; a row the mount holds nothing of but rests orders on
///    counts too.
/// 4. Each outcome's gross notional: every other row at its mark (a row nothing prices at its own
///    `average_price`: a settled or expired leg no mount closed must not block the mount for ever), plus
///    each row an order moves NETTED: its size after the outcome (long 100, sell 200 is 100 short, not 300),
///    valued at the larger notional (through the row's `ContractValue`) of the mark and every order price,
///    the verb's or a resting one's, that moves it there, so a sell through the market counts at the market
///    and a buy limit above the market at its limit, and an exit never offsets exposure as profit. A buy above
///    the mark revalues the WHOLE row after it, what the mount already held included, at that price. A leg
///    moving a row with no price of its own and no mark is of UNKNOWN value and REFUSED: fail closed. Summed
///    by the house compensated sum; each outcome then meets [`mount_leverage_refusal`], the comparison,
///    against `sizing_equity`.
///
/// Empty `resting` on every row judges as the rule did before it, bit for bit. Refuse-only: never a clamp,
/// never a latch, never a venue write.
#[must_use]
pub fn judge_mount_leverage<K: PartialEq>(
    cap: Option<f64>,
    sizing_equity: f64,
    rows: &[MountLeverageRow<K>],
    order: &[(&K, vike_model::ContractValue, &[MountLeverageLeg])],
) -> Option<RefusalExecutionRisk> {
    let mut scratch = MountLeverageScratch::default();
    judge_mount_leverage_in(cap, sizing_equity, rows, (order.len(), &|i| order[i]), &mut scratch)
}

/// The working memory of [`judge_mount_leverage_in`]: grown to the largest verb and row it judged and never shrunk, so a
/// caller that keeps one judges with no allocation once warm (the live core's drain, decision 0249's amendment of
/// 2026-12-19: no allocation per order).
#[derive(Debug, Default)]
pub struct MountLeverageScratch {
    /// [`reach`]'s linked sets, one slot per leg.
    set: Vec<usize>,
    /// [`reach`]'s alternatives, per `(parent, linked set)`: the least and the most one member adds.
    options: Vec<(Option<usize>, usize, f64, f64)>,
    traded: Vec<TradedRow>,
}

/// One row a verb trades, as [`judge_mount_leverage_in`] keeps it: its row's index in `rows`, its two outcomes' shifts
/// and what its resting orders reach.
type TradedRow = (Option<usize>, [f64; 2], (f64, f64));

/// One row of the verb [`judge_mount_leverage_in`] judges, as its caller hands it at an index: the row's key, its
/// contract value and the verb's legs there.
pub type MountLeverageVerbRow<'a, K> = (&'a K, vike_model::ContractValue, &'a [MountLeverageLeg]);

impl MountLeverageScratch {
    /// The room it holds, the sum of its buffers' capacities: what a caller reads to prove it is reused.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.set.capacity() + self.options.capacity() + self.traded.capacity()
    }
}

/// [`judge_mount_leverage`] with its working memory in `scratch`, the verb as `(rows it trades, the row at an index)`:
/// the one judge, allocation-free once `scratch` is warm. The same verdict, bit for bit.
#[must_use]
pub fn judge_mount_leverage_in<'a, K: PartialEq + 'a>(
    cap: Option<f64>,
    sizing_equity: f64,
    rows: &[MountLeverageRow<K>],
    (verb_rows, verb): (usize, &dyn Fn(usize) -> MountLeverageVerbRow<'a, K>),
    scratch: &mut MountLeverageScratch,
) -> Option<RefusalExecutionRisk> {
    let cap = mount_leverage_cap(cap)?;
    let unknown = || Some(RefusalExecutionRisk::MountLeverageUnpriced);
    if (0..verb_rows).flat_map(|i| verb(i).2).any(|l| !l.quantity.is_finite()) {
        return unknown();
    }
    let combo = verb_rows > 1;
    let MountLeverageScratch { set, options, traded } = scratch;
    // per traded row: its row, its shift in each of the two outcomes, and what its resting orders reach
    traded.clear();
    for i in 0..verb_rows {
        let (key, _, legs) = verb(i);
        let own = rows.iter().position(|r| r.key == *key);
        let (down, up) = reach(legs, set, options);
        let shifts = if combo { [0.0, down + up] } else { [down, up] };
        let rest = own.map_or((0.0, 0.0), |o| resting_reach(&rows[o].resting, set, options));
        traded.push((own, shifts, rest));
    }
    let held = |own: Option<usize>| own.map_or(0.0, |o| rows[o].size);
    let covered = traded.iter().all(|&(own, shifts, _)| {
        let held = held(own);
        shifts.iter().all(|s| held + s >= held.min(0.0) && held + s <= held.max(0.0))
    });
    if covered {
        return None;
    }
    if rows.iter().flat_map(|r| &r.resting).any(|l| !l.quantity.is_finite()) {
        return unknown();
    }
    let notional_of = |r: &MountLeverageRow<K>| {
        r.value.gross_notional(r.size, mark(r.price).unwrap_or(r.average_price))
    };
    let mut others = CompensatedSum::default();
    for r in rows.iter().filter(|r| !(0..verb_rows).any(|i| r.key == *verb(i).0)) {
        if r.resting.is_empty() {
            if r.size != 0.0 {
                others.add(notional_of(r));
            }
            continue;
        }
        let rest = resting_reach(&r.resting, set, options);
        let moved = (r.size, 0.0, rest);
        match worse_after(Some(r), r.value, moved, &[], &r.resting) {
            Ok(Some(notional)) => others.add(notional),
            Ok(None) => {}
            Err(why) => return Some(why),
        }
    }
    for outcome in 0..2 {
        let mut gross = CompensatedSum::default();
        gross.add(others.total());
        for (i, &(own, shifts, rest)) in traded.iter().enumerate() {
            let (_, value, legs) = verb(i);
            let moved = (held(own), shifts[outcome], rest);
            let own = own.map(|o| &rows[o]);
            let resting = own.map_or(&[][..], |r| &r.resting[..]);
            match worse_after(own, value, moved, legs, resting) {
                Ok(Some(notional)) => gross.add(notional),
                Ok(None) => {}
                Err(why) => return Some(why),
            }
        }
        let why = mount_leverage_refusal(Some(cap), gross.total(), sizing_equity);
        if why.is_some() {
            return why;
        }
    }
    None
}

/// What a row's resting orders reach together ([`reach`]); nothing for none.
fn resting_reach(
    resting: &[MountLeverageLeg],
    set: &mut Vec<usize>,
    options: &mut Vec<(Option<usize>, usize, f64, f64)>,
) -> (f64, f64) {
    if resting.is_empty() {
        return (0.0, 0.0);
    }
    reach(resting, set, options)
}

/// The gross notional of row `own` (valued through `value`) after one outcome of a verb, at the WORSE of its resting
/// orders' two extremes: `held` moved by the verb's `shift` and by `rest`'s down or up ([`row_after`]). `None` when
/// the row ends flat either way.
fn worse_after<K>(
    own: Option<&MountLeverageRow<K>>,
    value: vike_model::ContractValue,
    (held, shift, (down, up)): (f64, f64, (f64, f64)),
    verb: &[MountLeverageLeg],
    resting: &[MountLeverageLeg],
) -> Result<Option<f64>, RefusalExecutionRisk> {
    let first = row_after(own, value, (held, shift, down), verb, resting)?;
    if down.to_bits() == up.to_bits() {
        return Ok(first);
    }
    let second = row_after(own, value, (held, shift, up), verb, resting)?;
    Ok(match (first, second) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    })
}

/// The gross notional of row `own` after `held` is moved by `shift` of the verb's legs and `rest` of its resting
/// orders: `None` flat; the row as it stands when nothing moves it (at its mark, else its average entry); otherwise
/// the larger notional of the mark and every leg's own price, the verb's or a resting one's, that moves it that way.
/// A moving leg with no price and no mark is of unknown value.
fn row_after<K>(
    own: Option<&MountLeverageRow<K>>,
    value: vike_model::ContractValue,
    (held, shift, rest): (f64, f64, f64),
    legs: &[MountLeverageLeg],
    resting: &[MountLeverageLeg],
) -> Result<Option<f64>, RefusalExecutionRisk> {
    let after = if rest == 0.0 { held + shift } else { held + shift + rest };
    if after == 0.0 {
        return Ok(None);
    }
    if shift == 0.0 && rest == 0.0 {
        let notional_of = |r: &MountLeverageRow<K>| {
            r.value.gross_notional(r.size, mark(r.price).unwrap_or(r.average_price))
        };
        return Ok(Some(own.map_or(0.0, notional_of)));
    }
    let own_mark = own.and_then(|r| mark(r.price));
    let mut notional = own_mark.map_or(0.0, |p| value.gross_notional(after, p));
    let signed = |l: &&MountLeverageLeg| f64::from(l.side) * l.quantity;
    let verb = legs.iter().filter(|l| signed(l) * shift > 0.0);
    let rests = resting.iter().filter(|l| signed(l) * rest > 0.0);
    for leg in verb.chain(rests) {
        // no price of its own and no mark: of unknown value
        let price =
            mark(leg.price).or(own_mark).ok_or(RefusalExecutionRisk::MountLeverageUnpriced)?;
        notional = notional.max(value.gross_notional(after, price));
    }
    Ok(Some(notional))
}

/// The price the mount leverage cap values an order's leg at, both engines' one rule: its LIMIT (a
/// discretionary limit's worst it may fill at, `vike_model::OrderResting::discretion_limit`, the one place the
/// discretion is applied), else its trigger; `None` for a market order.
#[must_use]
pub fn mount_leverage_price(
    side: i32,
    (limit, trigger): (Option<f64>, Option<f64>),
    discretion: Option<f64>,
) -> Option<f64> {
    let resting = vike_model::OrderResting {
        discretionary_amount: discretion,
        ..vike_model::OrderResting::new(vike_model::OrderKind::Limit, side, 0.0)
    };
    limit.map(|p| resting.discretion_limit(p)).or(trigger)
}

/// The order a MODIFY names, as [`mount_leverage_modify_unit`] reads it: its `side`,
/// what is `left` to fill (all of
/// a held OTO child), its kind as a modify's prices land on it (`vike_model::modified_prices`; `None` for a
/// kind no price lands on), its `limit` and `trigger` and a discretionary limit's `discretion` before the
/// modify, and whether it is `reduce_only`.
#[derive(Debug, Clone)]
pub struct MountLeverageModified {
    pub side: i32,
    pub left: f64,
    pub kind: Option<OrderType>,
    pub limit: Option<f64>,
    pub trigger: Option<f64>,
    pub discretion: Option<f64>,
    pub reduce_only: bool,
}

/// **What a mount's leverage cap judges a MODIFY as** (the live core's `modify_leverage_hold`, the simulator's
/// `OrderBrokerSimulator::modify_leverage_legs`; decision 0249's amendment of 2026-12-19), for [`judge_mount_leverage`], or nothing when it passes unjudged: the WHOLE
/// unit the order rests in at its new terms, never its growth alone, so neither a repeated top-up nor an exit grown
/// in steps can ratchet past the cap. `unit` is that unit as it rests (the order alone, or every leg of its order
/// list still resting or held, each what is still to fill, linked by index as a list's legs are), leg `at` the
/// order (`order`, as it rests) the modify names; the caller leaves the unit out of the mount's resting orders.
/// `held_row` is what the mount holds on its row. `true`: judge the unit, leg `at` now at its new terms (in place, so
/// the caller's buffer is reused); `false`: it passes unjudged and the unit is untouched.
///
/// - A size-only modify that does not grow what rests passes (a decrease never adds exposure).
/// - A REDUCE-ONLY order repriced while the mount's row, or the position its own list puts on (`held_row` and the
///   legs that arm it, its `parent` chain in `unit`), covers it adds no exposure and passes.
/// - Anything else is the unit with leg `at` resting `new_qty` (else what is left) at the price its new terms put
///   it at (a stop's one price is its trigger, a stop-limit keeps its limit: [`mount_leverage_price`]).
#[must_use]
pub fn mount_leverage_modify_unit(
    order: &MountLeverageModified,
    (new_qty, new_price, new_trigger): (Option<f64>, Option<f64>, Option<f64>),
    held_row: f64,
    unit: &mut [MountLeverageLeg],
    at: usize,
) -> bool {
    let priced = new_price.is_some() || new_trigger.is_some();
    let quantity = if priced {
        new_qty.unwrap_or(order.left)
    } else {
        match new_qty.filter(|q| *q > order.left) {
            Some(q) => q,
            None => return false,
        }
    };
    if quantity.is_nan() || quantity <= 0.0 || at >= unit.len() {
        return false;
    }
    if priced && order.reduce_only {
        // what its row and the legs that arm it put on, each an earlier leg than the one it arms
        let mut after = CompensatedSum::default();
        after.add(held_row);
        let mut leg = at;
        while let Some(parent) = unit[leg].parent.filter(|&p| p < leg) {
            after.add(f64::from(unit[parent].side) * unit[parent].quantity);
            leg = parent;
        }
        let (after, exit) = (after.total(), f64::from(order.side) * quantity);
        if exit * after < 0.0 && exit.abs() <= after.abs() {
            return false;
        }
    }
    let price = modified_price(order, new_price, new_trigger);
    let leg = &mut unit[at];
    (leg.side, leg.quantity, leg.price) = (order.side, quantity, price);
    true
}

/// The price `order` rests at after a modify naming `new_price` / `new_trigger`: where those land on its kind
/// (`vike_model::modified_prices`), the rest of its terms kept, through [`mount_leverage_price`].
fn modified_price(
    order: &MountLeverageModified,
    new_price: Option<f64>,
    new_trigger: Option<f64>,
) -> Option<f64> {
    let (limit, trigger) = match &order.kind {
        Some(kind) => vike_model::modified_prices(kind, new_price, new_trigger),
        None => (None, None),
    };
    let terms = (limit.or(order.limit), trigger.or(order.trigger));
    mount_leverage_price(order.side, terms, order.discretion)
}

/// A price that is a mark: finite and above zero.
fn mark(price: Option<f64>) -> Option<f64> {
    price.filter(|p| p.is_finite() && *p > 0.0)
}

/// How far `legs`' fills can move their row: `(down, up)`, the least and the most they add of each leg's signed
/// quantity, in the caller's working memory (`set`, `options`). A leg counts only where its parent filled (a leg whose
/// parent is no earlier leg counts alone), and of a linked set under one parent (OCO, OUO) one leg at most,
/// the worst: siblings that exclude each other are alternatives, never a sum. One walk, children first.
fn reach(
    legs: &[MountLeverageLeg],
    set: &mut Vec<usize>,
    options: &mut Vec<(Option<usize>, usize, f64, f64)>,
) -> (f64, f64) {
    let n = legs.len();
    let root = |set: &[usize], mut i: usize| {
        while set[i] != i {
            i = set[i];
        }
        i
    };
    set.clear();
    set.extend(0..n);
    for (i, leg) in legs.iter().enumerate() {
        for &j in leg.linked.iter().filter(|&&j| j < n) {
            let (a, b) = (root(set, i), root(set, j));
            set[a.max(b)] = a.min(b);
        }
    }
    // per (parent, linked set): the least and the most one member of it adds
    options.clear();
    let under = |options: &[(Option<usize>, usize, f64, f64)], parent: Option<usize>, own: f64| {
        let (mut down, mut up) = (CompensatedSum::default(), CompensatedSum::default());
        down.add(own);
        up.add(own);
        for &(_, _, d, u) in options.iter().filter(|o| o.0 == parent) {
            down.add(d.min(0.0));
            up.add(u.max(0.0));
        }
        (down.total(), up.total())
    };
    for i in (0..n).rev() {
        let signed = f64::from(legs[i].side) * legs[i].quantity;
        let (d, u) = under(options, Some(i), signed);
        let parent = legs[i].parent.filter(|&p| p < i);
        let linked = root(set, i);
        match options.iter_mut().find(|o| o.0 == parent && o.1 == linked) {
            Some(o) => (o.2, o.3) = (o.2.min(d), o.3.max(u)),
            None => options.push((parent, linked, d, u)),
        }
    }
    under(options, None, 0.0)
}

/// **The comparison of a mount's leverage cap** ([`vike_model::MountBudget::max_leverage`]): why an
/// OPENING order is refused, or `None`. [`judge_mount_leverage`] is its caller, which decides what
/// is judged and nets `gross_notional_after`, the mount's gross notional after the order;
/// `sizing_equity` is its account engine's ACTING equity (decision 0048).
///
/// `cap` `None`, or not a finite figure `>= 1.0`, is OFF. Otherwise the order passes while
/// `gross_notional_after <= cap × sizing_equity` and the float dust of the two ([`vike_model::cap_on_step`],
/// decision 0346: their own ulps, no lot reaches this judge), written as that comparison so a NaN figure
/// refuses (fail closed), as does a positive notional on an equity at or below zero.
/// Refuse-only: never a clamp, never a latch, never a venue write.
#[must_use]
pub fn mount_leverage_refusal(
    cap: Option<f64>,
    gross_notional_after: f64,
    sizing_equity: f64,
) -> Option<RefusalExecutionRisk> {
    let cap = cap.filter(|c| c.is_finite() && *c >= 1.0)?;
    let room = cap * sizing_equity;
    // the plain comparison first, the dust only past it: within the room is within its dust's cap, and a NaN is
    // within neither (`past_dust`, asked of the failing side)
    if gross_notional_after <= room
        || (gross_notional_after > room
            && !past_dust(gross_notional_after, room, room.max(gross_notional_after), 0.0))
    {
        return None;
    }
    Some(RefusalExecutionRisk::MountLeverageOver { gross_notional_after, cap, sizing_equity })
}

/// Keep row number `n` as `slot`'s hint ([`RiskGate::symbol_limits_of`]), the table grown to reach the slot with
/// `u32::MAX` (none) in the slots between; a number past `u32` is not kept (the slot then finds its row each time).
/// Run only when a slot's row moved or it had none.
fn keep_row_hint(hints: &mut Vec<u32>, slot: usize, n: usize) {
    let Ok(n) = u32::try_from(n) else { return };
    if hints.len() <= slot {
        hints.resize(slot + 1, u32::MAX);
    }
    hints[slot] = n;
}

/// **The gate's limits**: read as [`RiskLimits`] through `Deref`, written only through `DerefMut`, which forgets the
/// [`RiskLimits::arms_nothing`] answer [`RiskGate::arms_nothing`] keeps, the [`RiskLimits::arms_grid_alone`] answer
/// [`RiskGate::arms_grid_alone`] keeps, the band lane's
/// [`RiskLimits::holds_tick_bands`], the fill fold's [`RiskLimits::holds_lot`] and the open-position lane's
/// [`RiskLimits::arms_open_positions`]. So every writer (a settings reload, a mount's own limits, an operator verb, a
/// restore, the simulator's grid refresh) ends the answers it could leave stale, with no list of writers to keep: a
/// write that bypasses `DerefMut` does not compile. A write borrow that changes nothing costs one recount, never a
/// stale answer.
pub struct GateLimits {
    limits: RiskLimits,
    /// [`RiskLimits::arms_nothing`] of `limits` since the last write borrow; `None` until asked.
    nothing_armed: Option<bool>,
    /// [`RiskLimits::arms_grid_alone`] of `limits` since the last write borrow; `None` until a history core's modify
    /// asks (`RiskGate::arms_grid_alone`).
    grid_alone: Option<bool>,
    /// [`RiskLimits::holds_tick_bands`] of `limits` since the last write borrow; `None` until the band lane asks.
    bands_held: Option<bool>,
    /// [`RiskLimits::holds_lot`] of `limits` since the last write borrow; `None` until a fill asks.
    lot_held: Option<bool>,
    /// [`RiskLimits::arms_open_positions`] of `limits` since the last write borrow; `None` until
    /// [`RiskGate::arms_nothing`] counts it or the open-position lane asks.
    open_positions_armed: Option<bool>,
}

impl GateLimits {
    /// **Whether these limits are KNOWN to state no open-position limit** (RISK-10): the kept
    /// [`RiskLimits::arms_open_positions`] answer is "none". `false` when they state one AND when the answer is not
    /// kept yet (no order judged since the last write), so a reader that skips the lane's work on `true` never skips
    /// it on limits that state one: it counts again ([`RiskLimits::arms_open_positions`]) and finds out. The engine's
    /// gather of the lane's counts reads it (`vike_execution`'s `Engine::risk_context`): one byte per order.
    #[inline]
    #[must_use]
    pub fn open_positions_unarmed(&self) -> bool {
        self.open_positions_armed == Some(false)
    }
}

impl std::ops::Deref for GateLimits {
    type Target = RiskLimits;
    fn deref(&self) -> &RiskLimits {
        &self.limits
    }
}

impl std::ops::DerefMut for GateLimits {
    fn deref_mut(&mut self) -> &mut RiskLimits {
        let kept = (None, None, None, None, None);
        (
            self.nothing_armed,
            self.grid_alone,
            self.bands_held,
            self.lot_held,
            self.open_positions_armed,
        ) = kept;
        &mut self.limits
    }
}

/// Pre-trade gate; one per venue/account session. The throttle window is shared across ALL
/// symbols routed through it (a session-level order-rate limit).
pub struct RiskGate {
    pub limits: GateLimits,
    /// **The mark floor** (default `false`): an OPENING order on the engine's MOUNTED symbol is denied
    /// `no-mark-for-mounted-symbol` while the engine holds no mark for it, meaning NONE AT ALL: absent,
    /// zero, negative or non-finite (the producer says so with a NaN [`RiskContext::mark_price`]).
    /// Without it, an engine nobody prices prices a market order at 0.0 and `over-max-notional`,
    /// `over-max-exposure`, `over-account-exposure` and `insufficient-margin` all see notional zero and
    /// pass: the engine's own comment, "a 0.0 mark VACATES the exposure cap at any size". A covered
    /// reduce is never held up by it.
    ///
    /// ⚠ **"Never priced since boot", NOT "priced now".** The floor tests presence, not age: every
    /// shipped path leaves the engine's `price_config` at `PriceBoardConfig::default()`, which sets no freshness
    /// window, so a mark the engine ever held stands for ever and one from a dead feed passes the
    /// floor. Open limit; a window is a behaviour change of its own.
    ///
    /// ⚠ NOT part of [`RiskLimits`] and not serialized, on purpose: `EngineSnapshot` carries the limits,
    /// so a flag in them would reach `Engine::from_snapshot`'s replay engine, which has no
    /// market data at all and would deny every opening order the live run admitted. The live assembly
    /// (`vike_tradehub_core`'s `assemble_engine`) sets it; a snapshot-built engine never has it.
    pub require_mark: bool,
    order_times: VecDeque<i64>,
    /// Whether the last verdict read data a journal does not hold ([`Self::last_verdict_read_market_data`]).
    read_market_data: bool,
    /// The row of [`RiskLimits::symbol_rows`] each caller's slot last found, `u32::MAX` for none: the number an
    /// order born at that slot is read by next time ([`Self::symbol_limits_of`]). A hint and nothing more: every
    /// read confirms it against the order's handle, so a number kept across a write of the limits (a re-admission,
    /// a restore, limits replaced whole) is found again, never read stale. Empty until a slot finds a row.
    row_hints: Vec<u32>,
}

#[cfg(test)]
mod tests;
