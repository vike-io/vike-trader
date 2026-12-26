//! Engine output/snapshot types: `AppliedFill` + `OrderEventOut` (per-transition captures the
//! runtime delivers to a mounted strategy), `AppliedLiquidation` (what the account booked for a venue
//! liquidation, for the mounts' ledgers) and `ReconcileSnapshot` (REST-truth session-start
//! mirror). Re-exported by `mod.rs`.

use vike_model::events::{FillEvent, PositionSide};

use vike_model::OrderRecord;

/// One account-accepted fill captured for `Strategy::on_fill` delivery, with the ledger state
/// snapshotted at the fold — per fill, not per batch — so the handler sees exactly what the
/// backtest engine's `fire_on_fill` would show after the same fill.
#[derive(Debug, Clone)]
pub struct AppliedFill {
    /// The core's number for the fill's order: the handle of the registry order the fill names, read once at the
    /// fold (`None`: an order this engine does not hold by a number, or a commission correction). The core reads its
    /// per-order facts by it and never looks the fill's order client id up again.
    pub order_core_id: Option<crate::OrderCoreId>,
    pub fill: FillEvent,
    /// signed BOTH-leg position immediately after this fill folded
    pub position_after: f64,
    /// that position's average entry price immediately after this fill folded (`0.0` when flat):
    /// the average-price read a strategy's broker answers on the fill lane, from the same lookup
    pub average_after: f64,
    /// `Engine::resolved_equity(equity_seed)` immediately after this fill folded (a long at the bid, a short
    /// at the ask), capped by `Engine::cap_sizing_equity`
    pub equity_after: f64,
    /// What the account folded this fill WITH, when the account holds a foreign-quoted symbol; `None`
    /// otherwise (every single-currency account, and then the mount ledger reads exactly what it
    /// always read). A per-mount ledger that re-folds a fill from the fill alone, at the time it is
    /// dispatched, would price it at a rate that may have moved since the account folded it, and
    /// would add a commission in the symbol's currency to a ledger in the account's.
    pub fx: Option<AppliedFx>,
    /// How the book made the fill (`vike_model::Fill::mode`): `Venue` as folded, which the runtime that drained an
    /// in-process book's events overwrites with the call that made the fill (the live core's `pump_client`).
    /// `FillEvent`, a journal and wire type, carries none and must not.
    pub mode: vike_model::FillMode,
    /// The order's status once the step this fill took folded, so the core ends the order at the fill that left it
    /// `Filled` (two fills of one order in one pump: `PartiallyFilled`, then `Filled`). Read off the registry at the
    /// fold (`None`: an order it does not hold, or a commission correction), then written by the step that moves the
    /// order onto its newest fill still in the buffer: a paper book's typed wrap (`Engine::fold_book_at`), a venue's
    /// `OrderPartiallyFilled` / `OrderFilled` (`Engine::fold_numbered`) or a kept one replayed. A step in a later message
    /// finds no fill to write onto (the core delivered it), and the wrap's own capture tells the end: so on every live
    /// venue, whose gateway sends each event as its own message, a fill keeps the status read at its fold.
    pub status_after: Option<vike_model::OrderStatus>,
}

impl AppliedFill {
    /// Whether this is not a fill but a COMMISSION CORRECTION of one the account already folded
    /// (`Event::CommissionCorrection`, decision 0238): a fill of zero quantity and no side whose `fx.charge` is
    /// the CHANGE the account booked. A per-mount ledger takes the charge into its `commissions_paid` and moves
    /// no position; a strategy hears nothing (there was no execution). Read off the fill itself rather
    /// than a flag, so the hot `Fill` arm that builds the ordinary entry carries nothing extra.
    pub fn is_commission_only(&self) -> bool {
        self.fill.side == 0 && self.fill.last_qty == 0.0
    }
}

/// The two numbers a per-mount ledger must take from the account instead of recomputing: see
/// [`AppliedFill::fx`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AppliedFx {
    /// The contract value the account folded the fill with: the EFFECTIVE value, in the account's
    /// currency.
    pub value: vike_model::ContractValue,
    /// The commission as the account booked it into its ledger, in the account's currency (`0.0`
    /// when the commission was in a currency the account cannot convert and was left out).
    pub charge: f64,
}

/// What the account booked for ONE venue liquidation (`Account::apply_liquidation`), as of the moment it folded it: the
/// numbers a per-mount ledger takes instead of working them out again from the event ([`AppliedFill`]'s twin for a
/// forced close that reaches no strategy as a fill). The engine keeps the newest for its core
/// (`Engine::take_applied_liquidation`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AppliedLiquidation {
    /// The symbol liquidated, on the account's own venue.
    pub symbol: vike_marketdata::Symbol,
    /// The side of the position the event names: `1` a long, `-1` a short, as closed; `0` when the account held nothing
    /// of a one-way position.
    pub side: i32,
    /// How much of it the account closed: the event's quantity clamped to what it held (`0.0`: it held nothing, and
    /// booked nothing, not even the fee).
    pub qty: f64,
    /// The account holds nothing of that position after the event.
    pub flat: bool,
    /// The liquidation price it closed at.
    pub price: f64,
    /// The contract value the account folded the close with: the EFFECTIVE value, in the account's currency.
    pub value: vike_model::ContractValue,
    /// The fee as the account booked it into its ledger, in the account's currency (`0.0` when it booked none: a fee
    /// in a currency the account cannot convert, or nothing held).
    pub charge: f64,
    /// The event's own time.
    pub timestamp: i64,
}

/// One NON-FILL order-lifecycle transition captured for `Strategy::on_order_event` delivery, tagged
/// with the order's (venue, symbol) so the runtime routes it to the owning mount — the on_fill
/// lane's twin (see [`AppliedFill`]). Captured at the ONE FSM-apply site (accept/reject/cancel/
/// expire) plus the `RiskGate` veto site (deny — a denied order never enters the registry). Only
/// gathered when `collect_applied_fills` is set. Not serialized (deliveries are not replayed).
#[derive(Debug, Clone)]
pub struct OrderEventOut {
    /// The core's number for the order (its registry handle's, or the one its submit was given): `None` for an order
    /// no core numbered. The core reads its per-order facts by it and never looks the order client id up again.
    pub order_core_id: Option<crate::OrderCoreId>,
    /// The order's instrument: its venue, read once from its request where it entered (its registry handle's, or the
    /// denied request's at the denial; a request naming a word that is no venue names the engine's own), and its
    /// symbol, interned once at its registration (no name is cloned per event).
    pub key: vike_model::InstrumentKey,
    /// The order's client id as its key, the event's name for it: the runtime's, for the order no number names and
    /// for a person's line (its text read through the core's table there). It stays out of [`Self::event`], which is
    /// what a strategy hears (plan D's B3).
    pub order_client_id: vike_model::orders::client_id::OrderIdKey,
    pub event: vike_model::OrderEvent,
}

/// Reconcile snapshot (REST truth at session start). Applied only by
/// `Engine::apply_snapshot`, which no runtime path calls (tests and the frozen
/// `fixtures/r5/` replay); the live reconcile carries reports (`Command::ReconcileReports`).
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ReconcileSnapshot {
    /// (symbol, signed qty), index-aligned with `position_sides`
    pub positions: Vec<(String, f64)>,
    pub open_orders: Vec<OrderRecord>,
    /// (symbol, average_price), index-aligned with `position_sides`
    pub position_average_price: Vec<(String, f64)>,
    pub position_mark_price: Vec<(String, f64)>,
    /// (symbol, side) per row; empty = a net/spot snapshot (every row [`PositionSide::Both`]).
    /// Serialized as the side's own uppercase word (`"BOTH"`/`"LONG"`/`"SHORT"`).
    pub position_sides: Vec<(String, PositionSide)>,
    /// TOTAL venue wallet balance — MUST include isolated-margin allocations (Binance
    /// `balance` and Bybit `walletBalance` both do): the margin-call watchdog's isolated arm
    /// subtracts each reported isolated wallet from the cross pool's equity, so a venue
    /// feeding a cross-only balance here would silently double-subtract them (see
    /// `vike_risk::margin_call::check_margin_call`).
    pub balance: f64,
    /// (symbol, venue-REPORTED margin mode, isolated-wallet balance) — index-aligned with
    /// `positions`, like `position_sides`. EMPTY = the venue reported no margin info, and
    /// `apply_snapshot` carries each prior entry's mode forward. Non-empty rows OVERWRITE the
    /// entry's carrier with venue truth, including a Cross report flipping a stale local Isolated
    /// back (the venue is the mode authority). `#[serde(default)]` reads a pre-field record;
    /// skip-if-empty keeps a no-margin snapshot's JSON byte-identical to pre-field records.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub position_margin: Vec<(String, vike_model::MarginMode, Option<f64>)>,
}
