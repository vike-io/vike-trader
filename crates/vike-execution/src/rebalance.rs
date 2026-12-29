//! The LAW of a rebalance to target weights: the pure [`plan`] and the pure [`fit`] (the rebalance
//! specification's plan law and the owner's rulings of 2026-11-28; the state machine over them comes next).
//!
//! One law under both engines, the `crate::emulated` precedent (decision 0275): the simulator (layer 25) and the
//! live core (layer 30) both call these two functions, so a basket is sized alike in a backtest and live. Plain
//! data in, plain data out: a [`RebalanceBook`] the caller fills from its own engine (equity, free cash, each
//! leg's position, price, contract value, grid and margin mode, the call's buffer and minimum), no engine
//! state, no clock, no I/O. Nothing here places an order: the caller sends each child through its own order
//! seam, where every existing rule still judges it (the fit only picks a size the rules should pass).
//!
//! # The rule, one for both sides
//!
//! * **[`plan`]: reductions first.** Each leg's target is `T = ContractValue::units_worth(weight · equity,
//!   price, rate)`, the target-percent law (`crates/vike-simulator/src/engine/sim_broker/intake.rs`'s
//!   `strategy_order_target_percent`), worked out ONCE, at the plan. A leg within [`DEAD_ZONE_UNITS`] of its
//!   target sends nothing; a leg with no usable price or rate HOLDS (`NoReferencePrice` / `QuoteRateStale`).
//!   - A REDUCTION (same side, `|T| < |pos|`) is a reduce-only market order of `floor_to_step(|Δ|)`, so it never
//!     passes the target; at `T = 0` it is exactly `|pos|`, unrounded, so no dust stays.
//!   - A SIGN FLIP is always two children: the reduce-only close of `|pos|` (wave 1) and the open of
//!     `floor_to_step(|T|)` (wave 2).
//!   - An INCREASE (from flat, or the same side) is `floor_to_step(|Δ|)`, wave 2.
//!   - Minimums judge OPENING children only (the venue's `min_qty` and `min_notional`, and the call's
//!     `min_order`); a reduction is exempt, as a covered reduce is at the gate. An increase below a minimum is
//!     held at the plan in the gate's own words.
//! * **[`fit`]: the increases are sized once EVERY reduction has ended** (filled, refused, cancelled), on the book
//!   as it stands then: the cash the sells actually raised, never the cash they were expected to raise. A budget
//!   enters only where the same rule already judges the child on both sides:
//!   - C1, cash, on `MarginMode::Cash` legs: `Σ notional · (1 + fee) ≤ free_cash − buffer · equity`
//!     (`CashOverbuy`, the paper book's `cash_overbuy_denial` and the simulator's
//!     `OrderBrokerSimulator::cash_buy_refusal`, both at the submit);
//!   - C2, the mount's leverage cap when armed: `mount_gross + Σ notional ≤ cap · equity` (`OverMountLeverage`,
//!     `crates/vike-risk/src/lib.rs`'s `judge_mount_leverage`);
//!   - C3, the account's margin when armed: `Σ notional · margin_rate ≤ buying_power − buffer · equity`
//!     (`InsufficientMargin`).
//!
//!   Nothing armed binds nothing: the scale is 1 and the venue judges, as today.
//!
//! # The owner's rulings (2026-11-28)
//!
//! 1. **Not enough for every increase: EVERY increase is cut by ONE scale**, `s = min(1, min_c budget_c /
//!    cost_c)`, then `floor_to_step(s · q)`: the ratios the strategy asked for are kept and the order it listed
//!    the legs in decides nothing. A child cut to nothing is denied in the binding budget's words; a child cut
//!    below a minimum in the minimum's. What a dropped child would have spent is not handed to the others.
//! 4. **The cash buffer defaults to 0.25 % of equity** ([`DEFAULT_CASH_BUFFER`]); the call may state its own
//!    ([`RebalanceBook::buffer`]).
//!
//! Rulings 2 (a restart between the waves sends no increase) and 3 (a new rebalance replaces the one in flight)
//! are the machine's, [`RebalanceLaw`] below.
//!
//! # Refused whole
//!
//! [`plan`] refuses the whole request ([`RebalanceBroken`], nothing sent) for no leg, a leg named twice, a weight
//! that is not finite, a negative weight on a `Cash` leg, legs on two accounts (v1: one account, one cash pool),
//! a position that is not finite, no positive equity, or a book number out of range. A leg the mount never
//! declared is the caller's to refuse ([`RebalanceBroken::Undeclared`]): it has no row to put in the book. The
//! strategy hears every one as `RefusalOrderDenial::BrokenRebalance`, the reason [`RebalanceBroken`]'s words.
//!
//! # The machine (decision 0312): [`RebalanceLaw`]
//!
//! One rebalance in flight per mount, worked by BOTH engines with this one type over their own order seam
//! ([`RebalanceSeam`]: the book they read, whether an order still works, the orders they hold on a leg). The law
//! never sends anything itself: each step returns its [`RebalanceAct`]s, and the engine carries each out through
//! the verbs a strategy's own order takes (a market child through the seam's `place`, judged by every rule a
//! hand-placed order of its kind meets), so nothing goes around the gate, the trading status or the door.
//!
//! **It addresses every order by its `vike_model::OrderStrategyId`, never by text** (decision 0313): the orders
//! it waits for, cancels and asks about, and its own children. A child's id is minted by the ENGINE when it
//! carries a [`RebalanceAct::Place`] through the mount's `OrderBroker::place` (the mount's counter), so the
//! engine names it back at once with [`RebalanceLaw::placed`], once per `Place`, in the order the acts came,
//! before the law's next step. A child the engine has not named yet has no id ([`RebalanceChild::id`] `None`):
//! the law cannot ask about it, so it counts as ended. That is only ever a law restored from a state saved
//! before its children were named, and a restored law sends nothing more (ruling 2), so it never sends twice;
//! the engine names them again from its own journal ([`RebalanceLaw::placed`] takes an id it holds as nothing).
//! The request's own id is [`RebalanceRequest::id`] (stamped by the broker); its label and each child's
//! ([`child_label`]) are words for people, compared nowhere.
//!
//! * **Accept** ([`RebalanceLaw::accept`]): the request is checked on the book now and refused whole, nothing sent,
//!   when [`plan`] refuses it; then wave 0 cancels the mount's working OPENING orders on the legs (a reduce-only
//!   exit stays), and the plan waits for each, and for a replaced rebalance's children, to end. With nothing to
//!   wait for it plans at once.
//! * **Clearing → Reducing**: [`plan`] on the book once wave 0 ended (a fill racing a cancel counts); its held legs
//!   are denied in the gate's words, its reductions sent as reduce-only market children labelled `<leg>/<label>`.
//! * **Reducing → Increasing**, once EVERY reduction ended (filled, refused, cancelled by its venue): a flip whose
//!   close did not reach zero sends no open (the coordinator's decision: no order on a plan that no longer holds);
//!   a leg the close left flat has its reduce-only exits cancelled; then [`fit`] on the book as it stands, and the
//!   fitted increases are sent. With no reduction the fit runs at the plan.
//! * **End**, once every increase ended: `Filled` when everything went as planned, else `Canceled` by the node
//!   (`CancelCause::Node`), its error [`RebalanceEnded::Short`] listing what fell short (a leg held, a cut scale, a
//!   child that filled less). Every end the law or its engine decides is [`RebalanceEnded`]'s; an end carries no
//!   words (SPEC_NO_TEXT §3.4).
//! * **Interrupted** ([`RebalanceLaw::end_by`]): a cancel the law did not send (of a child or of the rebalance's own
//!   id, a mass-cancel, a flatten, an unmount) or a new rebalance (ruling 3) ends it, `Canceled` by its user
//!   (`CancelCause::User`): its working children are cancelled, nothing more is sent.
//! * **Restart** ([`RebalanceLaw::restored`], ruling 2): before the plan it ends at once; between the waves the
//!   reductions are waited for and then it ends with no increase sent; while the increases work it ends as usual.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use vike_marketdata::Symbol;
use vike_math::summation::compensated_sum;
use vike_model::events::CancelCause;
use vike_model::{
    ContractValue, Grid, MarginMode, OrderEventKind, OrderStrategyId, RebalanceRequest,
    RefusalOrderDenial, cap_on_step, closing_side, floor_to_step,
};

// The machine's steps over the seam (`RebalanceLaw`'s impl).
mod law;

/// The cash a rebalance keeps back unless the call states its own: 0.25 % of equity (the owner's ruling of
/// 2026-11-28, LEAN's default). It pays for slippage and the move between the sizing and the fill.
pub const DEFAULT_CASH_BUFFER: f64 = 0.0025;

/// A leg this close to its target, in units, sends nothing: the target-percent verb's dead zone.
pub const DEAD_ZONE_UNITS: f64 = 1e-12;

/// Everything [`plan`] and [`fit`] read, filled by the caller from its engine: at the plan, and again from the
/// book after the reductions when it fits (the fit reads no weight and no position).
#[derive(Debug, Clone, PartialEq)]
pub struct RebalanceBook {
    /// The equity the weights are shares of, in the account's money (the engine's sizing equity).
    pub equity: f64,
    /// The cash a buy on a `Cash` leg may spend (C1): the account's equity less what its holdings claim, by
    /// [`rebalance_free_cash`] on both engines.
    pub free_cash: f64,
    /// The taker commission as a fraction of notional, charged on every increase in the cash budget.
    pub commission_rate: f64,
    /// The mount's leverage cap (C2), `None` when none is armed.
    pub max_leverage: Option<f64>,
    /// The mount's gross notional now, every row it holds (a leg or not): what C2 adds the increases to.
    pub mount_gross: f64,
    /// The account's free buying power (C3), `None` when the account margin is not armed.
    pub buying_power: Option<f64>,
    /// The cash kept back from C1 and C3, a fraction of `equity` ([`DEFAULT_CASH_BUFFER`] unless the call states one).
    pub buffer: f64,
    /// The smallest increase worth sending, a fraction of `equity`; `0` sends any size the venue takes.
    pub min_order: f64,
    /// The legs the request names, in its order (the order both waves are sent in).
    pub legs: Vec<RebalanceBookLeg>,
}

impl Default for RebalanceBook {
    /// An empty book with the default buffer: no equity, no cash, no commission, nothing armed, no leg.
    fn default() -> Self {
        RebalanceBook {
            equity: 0.0,
            free_cash: 0.0,
            commission_rate: 0.0,
            max_leverage: None,
            mount_gross: 0.0,
            buying_power: None,
            buffer: DEFAULT_CASH_BUFFER,
            min_order: 0.0,
            legs: Vec::new(),
        }
    }
}

/// One leg of the book: what the request asks of it and how the engine holds and prices it now.
#[derive(Debug, Clone, PartialEq)]
pub struct RebalanceBookLeg {
    /// The leg as the request names it; every child and every denial names it back.
    pub leg: Symbol,
    /// The account (engine route key) the leg trades on.
    pub account: Symbol,
    /// The target share of equity; negative is short. Read by [`plan`] only.
    pub weight: f64,
    /// The signed position now, in units. Read by [`plan`] only.
    pub position: f64,
    /// The price a market order is sized at: the plan's close, the fill point at the release.
    pub price: f64,
    /// The contract value in the symbol's quote money.
    pub value: ContractValue,
    /// Account-currency units per one unit of the quote currency (`1.0` in the account's own money).
    pub rate: f64,
    /// The instrument's grid: the lot a size is floored to, and the venue's minimums.
    pub grid: Grid,
    /// `MarginMode::Cash` is a spot leg: it cannot be short and its buys draw on the free cash (C1).
    pub margin_mode: MarginMode,
    /// The initial-margin rate a notional draws on the buying power at (C3); read only when C3 is armed.
    pub margin_rate: f64,
}

/// One symbol the account holds, or works an order on, as [`rebalance_free_cash`] takes it out of the equity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RebalanceHolding {
    /// The symbol: the key the terms are summed in the order of.
    pub symbol: Symbol,
    /// Its contract value in the account's money.
    pub value: ContractValue,
    /// The price it is valued at: the engine's own for the symbol now.
    pub price: f64,
    /// Its position, in units (the sign is not read: a holding is its size).
    pub position: f64,
    /// The units its working orders commit (`vike_risk::committed_quantity` of each, summed).
    pub committed: f64,
    /// The share of its gross notional the cash cannot spend: `1` on a `MarginMode::Cash` symbol (the whole
    /// holding), else its initial-margin rate (`1` when none is stated).
    pub rate: f64,
}

/// **THE free cash a rebalance reads** ([`RebalanceBook::free_cash`]): `equity` less every holding's claim,
/// `(|position| + committed) · price · unit · rate` (`ContractValue::gross_by_unit`), the terms summed compensated
/// in the order of their symbols' names, a zero term skipped. One function for both engines (the coordinator's
/// ruling on the parity scenarios S1, S2, S7): the simulator keeps a cash ledger and the live core does not, so each
/// passes its own equity and holdings and both get the same bits from the same book, whatever order either keeps
/// its symbols in. Read by a rebalance's book only: every engine's cash RULE (`Engine::cash_overbuy_denial`, the
/// simulator's `OrderBrokerSimulator::cash_buy_refusal`, both at the submit) keeps its own figure.
pub fn rebalance_free_cash(equity: f64, holdings: &mut [RebalanceHolding]) -> f64 {
    holdings.sort_by(|a, b| a.symbol.as_str().cmp(b.symbol.as_str()));
    let claim = |h: &RebalanceHolding| {
        (h.value.gross_by_unit(h.position, h.price) + h.value.gross_by_unit(h.committed, h.price))
            * h.rate
    };
    // a zero term would still move a compensated sum's carry: one engine lists a flat symbol, the other may not
    equity - compensated_sum(holdings.iter().map(claim).filter(|&c| c != 0.0))
}

/// One child market order: buy (`side` 1) or sell (-1) `quantity` units of `leg`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RebalanceOrder {
    pub leg: Symbol,
    pub side: i32,
    pub quantity: f64,
}

/// A leg that sends nothing, and the words the strategy hears for it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RebalanceDenied {
    pub leg: Symbol,
    pub denial: RefusalOrderDenial,
}

/// What [`plan`] decided, every list in the request's leg order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RebalancePlan {
    /// Wave 1: reduce-only market orders (reductions, the close of a flip, a close to zero).
    pub reductions: Vec<RebalanceOrder>,
    /// Wave 2 as wanted, before [`fit`]: increases and the open of a flip.
    pub increases: Vec<RebalanceOrder>,
    /// Legs held at the plan: no usable price or rate, or an increase below a minimum.
    pub held: Vec<RebalanceDenied>,
}

/// What [`fit`] sized: the orders in the increases' order, the denials those it could not price first.
#[derive(Debug, Clone, PartialEq)]
pub struct RebalanceFit {
    /// The one scale every increase was cut by (ruling 1); `1.0` when nothing binds.
    pub scale: f64,
    /// The budget that cut, in its gate's words; `None` when nothing binds.
    pub binding: Option<RefusalOrderDenial>,
    /// Wave 2 as sent: each increase at its cut size.
    pub orders: Vec<RebalanceOrder>,
    /// Increases sent nothing: cut to nothing, below a minimum, or no usable price at the release.
    pub denied: Vec<RebalanceDenied>,
}

vike_errors::error_enum! {
    /// Why a whole rebalance is refused and nothing is sent, each with its catalog id (decision 0319): the strategy
    /// hears every one as `RefusalOrderDenial::BrokenRebalance`, in these words.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub enum RebalanceBroken with ids RebalanceBrokenId {
        /// The request names no leg.
        NoLegs => "execution.rebalance.no_legs": "it names no leg",
        /// The request names this leg twice.
        DuplicateLeg { leg: Symbol } => "execution.rebalance.duplicate_leg": "it names {leg} twice",
        /// This leg's weight is not a finite number.
        WeightNotFinite { leg: Symbol } => "execution.rebalance.weight_not_finite":
            "the weight of {leg} is not a number",
        /// This `Cash` leg has a negative weight: a spot account cannot be short.
        ShortCashLeg { leg: Symbol } => "execution.rebalance.short_cash_leg":
            "{leg} is a spot leg, and a spot account cannot be short",
        /// This leg trades on another account than the first leg (v1 rebalances one account).
        TwoAccounts { leg: Symbol } => "execution.rebalance.two_accounts":
            "{leg} trades on another account than its first leg (one account a rebalance)",
        /// This leg's position is not a finite number.
        PositionNotFinite { leg: Symbol } => "execution.rebalance.position_not_finite":
            "the position of {leg} is not a number",
        /// The equity is not a finite positive number: there is nothing to take a share of.
        NoEquity => "execution.rebalance.no_equity": "the equity is not a positive number",
        /// This field of the book is not a usable number (not finite, or out of its range).
        BrokenBook { field: &'static str } => "execution.rebalance.broken_book":
            "the book's {field} is not a usable number",
        /// The mount runs on trade-count bars (`"60t"`, decision 0315), where no rebalance runs at first (the owner's
        /// Т3, 2026-12-02), as no portfolio does: refused by the engine before any book is built.
        CountBars => "execution.rebalance.count_bars":
            "a mount on trade-count bars rebalances nothing yet: run the rebalance on time bars",
        /// The mount did not declare this leg (refused by the engine that builds the book).
        Undeclared { leg: Symbol } => "execution.rebalance.undeclared":
            "{leg} is not a symbol this mount declared",
    }
}

vike_errors::error_enum! {
    /// Why one leg of a working rebalance sends nothing ([`RebalanceAct::Deny`]), with its catalog id: the error its
    /// `Denied` carries on both engines, the gate's lane that held it first, as every gate refusal's words are.
    #[derive(Debug, Clone, PartialEq)]
    pub enum RebalanceLegDenied with ids RebalanceLegDeniedId {
        /// The rebalance `name` ([`rebalance_name`]) sends nothing on `leg`, which `denial` held.
        SendsNothing { denial: RefusalOrderDenial, name: String, leg: Symbol } => "execution.rebalance.sends_nothing":
            "{denial}: {name} sends nothing on {leg}",
    }
}

/// The LABEL a child of the rebalance labelled `label` is placed with on `leg`, and its leg's denials are labelled
/// with: `<leg>/<label>`. Words for people (decision 0313): nothing addresses an order by it.
pub fn child_label(leg: Symbol, label: &str) -> String {
    format!("{leg}/{label}")
}

/// How a rebalance is named in every word about it: `rebalance <id> (<label>)`, the id alone for an empty label,
/// the label alone before the broker stamped an id. The law's end words and the engines' own (`superseded by …`)
/// name it so.
pub fn rebalance_name(request: &RebalanceRequest) -> String {
    match (request.id, request.label.is_empty()) {
        (Some(id), false) => format!("rebalance {id} ({})", request.label),
        (Some(id), true) => format!("rebalance {id}"),
        (None, _) => format!("rebalance {}", request.label),
    }
}

/// Where a [`RebalanceLaw`] stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RebalancePhase {
    /// Wave 0: the orders it cancelled (and a replaced rebalance's children) are ending; nothing is planned yet.
    Clearing,
    /// Wave 1: the reductions work; the increases wait for every one to end.
    Reducing,
    /// Wave 2: the fitted increases work.
    Increasing,
}

/// One child the law sent: a market order of `qty` on `leg`, labelled `label`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RebalanceChild {
    pub leg: Symbol,
    /// Words for people ([`child_label`]), compared nowhere.
    pub label: String,
    pub side: i32,
    pub qty: f64,
    /// Wave 1 (a reduction, a flip's close) is reduce-only; wave 2 is not.
    pub reduce_only: bool,
    /// The id the engine's `place` returned for it ([`RebalanceLaw::placed`]); `None` in a [`RebalanceAct::Place`]
    /// and until the engine names it.
    pub id: Option<OrderStrategyId>,
}

/// What a step of the law asks its engine to do, in order, through the verbs a strategy's own order takes.
#[derive(Debug, Clone, PartialEq)]
pub enum RebalanceAct {
    /// Cancel the order this id names: wave 0's, a stale exit's, a working child's at an interruption.
    Cancel(OrderStrategyId),
    /// Send a market child, then name its id back ([`RebalanceLaw::placed`]).
    Place(RebalanceChild),
    /// A leg sends nothing: heard as `Denied` in `denial`'s lane, labelled `label`, its error `refusal`'s.
    Deny { leg: Symbol, label: String, denial: RefusalOrderDenial, refusal: RebalanceLegDenied },
    /// The rebalance ended: heard under its own id.
    End(RebalanceEnd),
}

/// How a rebalance ended, as its strategy hears it under the rebalance's id (`crate::RebalanceVerb::End` journals it).
#[derive(Debug, Clone, PartialEq)]
pub enum RebalanceEnd {
    /// Everything went as planned.
    Filled,
    /// It ended short, or was interrupted: `cause` says who ended it, as a type (`User` for an interruption its user
    /// asked for, [`RebalanceLaw::end_by`]; `Node` for an end the law or its engine decided, `error` then saying why,
    /// [`RebalanceEnded`]), never in words.
    Canceled { cause: CancelCause, error: Option<vike_errors::NestedError> },
}

impl RebalanceEnd {
    /// The node's end, for `why` (its error).
    #[must_use]
    pub fn by_node(why: &RebalanceEnded) -> Self {
        RebalanceEnd::Canceled {
            cause: CancelCause::Node,
            error: Some(vike_errors::NestedError::new(why.error_code())),
        }
    }

    /// What its strategy hears under the rebalance's id: its cause and its error, never words (SPEC_NO_TEXT §2; the
    /// error's words are a screen's).
    #[must_use]
    pub fn heard(&self) -> OrderEventKind {
        match self {
            RebalanceEnd::Filled => OrderEventKind::Filled,
            RebalanceEnd::Canceled { cause, error } => {
                OrderEventKind::Canceled { cause: *cause, error: *error }
            }
        }
    }
}

vike_errors::error_enum! {
    /// Why the NODE ended a rebalance before its plan was through (its end is `Canceled` with `CancelCause::Node` and
    /// this error), each with its catalog id: its strategy decides on the cause, a screen renders these words. The
    /// words inside are the law's own (its notes, saved in its state) until that state is typed.
    #[derive(Debug, Clone, PartialEq)]
    pub enum RebalanceEnded with ids RebalanceEndedId {
        /// Every child ended and some fell short of its size; `notes` lists them.
        Short { name: String, notes: String } => "execution.rebalance.ended_short":
            "{name} ended short: {notes}",
        /// It ended before its plan was through (not planned or not released on the book, a restart, a request its
        /// engine could not accept or hold), `why` the law's or its engine's words.
        Stopped { name: String, why: String } => "execution.rebalance.stopped": "{name}: {why}",
    }
}

/// What an engine lends the law: the book it reads now, and the mount's orders by their ids.
pub trait RebalanceSeam {
    /// The book of `request`'s legs now (each leg's weight from the request): the equity, the free cash, each leg's
    /// position, its price a market order is sized at, its contract, grid and margin mode, the budgets armed. The
    /// law sets the buffer and the minimum from the request itself. An undeclared leg is
    /// [`RebalanceBroken::Undeclared`].
    fn book(&self, request: &RebalanceRequest) -> Result<RebalanceBook, RebalanceBroken>;
    /// Whether the mount's order `order` still works (it has no end yet).
    fn works(&self, order: OrderStrategyId) -> bool;
    /// The ids of the mount's working orders on `leg`: its reduce-only ones with `reduce_only` (the exits a flat leg
    /// sheds), its opening ones without (what wave 0 cancels), in the order the mount placed them.
    fn working_on(&self, leg: Symbol, reduce_only: bool) -> Vec<OrderStrategyId>;
}

/// A rebalance in flight (module doc, "The machine"): its request, where it stands and what it sent. Serde: the
/// state a live core journals at each step and keeps in its `Snapshot`, so a restart restores it. A state saved
/// before the ids (format 37's, its waits and children by tag) does not read, and its rebalance ends in words.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RebalanceLaw {
    pub request: RebalanceRequest,
    pub phase: RebalancePhase,
    /// Wave 0's orders (and a replaced rebalance's children): the plan waits for each to end.
    pub waiting: Vec<OrderStrategyId>,
    /// Every child sent, both waves, in send order.
    pub children: Vec<RebalanceChild>,
    /// Wave 2 as the plan wanted it, before the fit.
    pub wanted: Vec<RebalanceOrder>,
    /// Each leg's position at the plan, and once wave 1 ended: what the end judges each child's fill by.
    pub at_plan: Vec<(Symbol, f64)>,
    pub at_release: Vec<(Symbol, f64)>,
    /// What fell short so far, in words, for the end.
    pub notes: Vec<String>,
    /// Restored by a restart between the waves (ruling 2): no increase is sent.
    pub restarted: bool,
}

/// The reductions and the wanted increases that take `book` to its targets, or why the request is refused whole.
pub fn plan(book: &RebalanceBook) -> Result<RebalancePlan, RebalanceBroken> {
    book_refusal(book)?;
    request_refusal(&book.legs)?;
    let mut plan = RebalancePlan::default();
    for leg in &book.legs {
        let (value, target) = match target_of(leg, book.equity) {
            Ok(sized) => sized,
            Err(denial) => {
                plan.held.push(RebalanceDenied { leg: leg.leg, denial });
                continue;
            }
        };
        let pos = leg.position;
        let delta = target - pos;
        if delta.abs() <= DEAD_ZONE_UNITS {
            continue;
        }
        let lot = leg.grid.lot_size.unwrap_or(0.0);
        let flips = pos != 0.0 && target != 0.0 && (pos > 0.0) != (target > 0.0);
        if !flips && pos != 0.0 && target.abs() < pos.abs() {
            let quantity = if target == 0.0 { pos.abs() } else { floor_to_step(delta.abs(), lot) };
            // a reduction within one lot of the target is at the target on the grid
            if quantity > 0.0 {
                plan.reductions.push(RebalanceOrder {
                    leg: leg.leg,
                    side: closing_side(pos),
                    quantity,
                });
            }
            continue;
        }
        if flips {
            plan.reductions.push(RebalanceOrder {
                leg: leg.leg,
                side: closing_side(pos),
                quantity: pos.abs(),
            });
        }
        let quantity = floor_to_step(if flips { target.abs() } else { delta.abs() }, lot);
        if quantity <= 0.0 {
            continue;
        }
        match opening_denial(leg, value, quantity, book) {
            Some(denial) => plan.held.push(RebalanceDenied { leg: leg.leg, denial }),
            None => plan.increases.push(RebalanceOrder {
                leg: leg.leg,
                side: if target > 0.0 { 1 } else { -1 },
                quantity,
            }),
        }
    }
    Ok(plan)
}

/// The `increases` [`plan`] wanted, sized on `book` as it stands once every reduction has ended (ruling 1: one
/// scale for all of them), or why the book cannot size anything.
pub fn fit(
    book: &RebalanceBook,
    increases: &[RebalanceOrder],
) -> Result<RebalanceFit, RebalanceBroken> {
    book_refusal(book)?;
    let mut denied = Vec::new();
    let mut wanted = Vec::with_capacity(increases.len());
    for order in increases {
        match wanted_on(book, order) {
            Ok(want) => wanted.push(want),
            Err(denial) => denied.push(RebalanceDenied { leg: order.leg, denial }),
        }
    }
    // every sum runs in the legs' name order, so the order the request listed them in moves no bit of a size
    let mut by_name: Vec<usize> = (0..wanted.len()).collect();
    by_name.sort_by(|&a, &b| wanted[a].order.leg.as_str().cmp(wanted[b].order.leg.as_str()));
    let spend = |room: Budget, sizes: &[f64]| {
        compensated_sum(by_name.iter().map(|&i| room.cost(&wanted[i], sizes[i], book)))
    };
    let full: Vec<f64> = wanted.iter().map(|want| want.order.quantity).collect();
    let lots: Vec<f64> = wanted.iter().map(|want| want.leg.grid.lot_size.unwrap_or(0.0)).collect();
    // The most a budget with `left` admits: `left` and the float dust of its own sum (`vike_model::cap_on_step`,
    // decision 0346), a step what one lot of every leg draws on it. The leverage cap's judge
    // (`vike_risk::mount_leverage_refusal`) reads no lot, so its budget takes none here: the fit never sizes what
    // that judge then refuses.
    let cap = |room: Budget, left: f64| {
        let lot_cost = if room == Budget::Leverage { 0.0 } else { spend(room, &lots) };
        cap_on_step(left, room.scale(book), lot_cost)
    };
    // the tightest budget the full sizes overspend, and the share of them it pays for
    let mut tightest: Option<(f64, Budget)> = None;
    for room in Budget::ALL {
        let (Some(left), cost) = (room.left(book), spend(room, &full)) else { continue };
        if overspends(cost, cap(room, left)) {
            let share = (left / cost).max(0.0);
            if tightest.is_none_or(|(least, _)| share < least) {
                tightest = Some((share, room));
            }
        }
    }
    let mut scale = tightest.map_or(1.0, |(share, _)| share.min(1.0));
    let size = |scale: f64| -> Vec<f64> {
        if tightest.is_none() {
            return full.clone();
        }
        wanted
            .iter()
            .map(|want| {
                floor_to_step(scale * want.order.quantity, want.leg.grid.lot_size.unwrap_or(0.0))
            })
            .collect()
    };
    let overspent = |sizes: &[f64]| {
        Budget::ALL.into_iter().find(|room| {
            room.left(book).is_some_and(|left| overspends(spend(*room, sizes), cap(*room, left)))
        })
    };
    let mut binding = tightest.map(|(_, room)| room);
    let mut sizes = size(scale);
    // ONE re-size: a leg the floor's guard counted up to a whole lot (its size past `scale · q`) goes one lot down
    if overspent(&sizes).is_some() {
        for ((size, want), &lot) in sizes.iter_mut().zip(&wanted).zip(&lots) {
            if *size > scale * want.order.quantity {
                *size = floor_to_step(*size - 0.5 * lot, lot);
            }
        }
    }
    // shortcut: a sum still past its budget after the re-size sends nothing; only absurd sizes reach it
    if let Some(room) = overspent(&sizes) {
        scale = 0.0;
        sizes.fill(0.0);
        binding = Some(room);
    }
    let mut orders = Vec::with_capacity(wanted.len());
    for (want, &quantity) in wanted.iter().zip(&sizes) {
        let denial = if quantity > 0.0 {
            opening_denial(want.leg, want.value, quantity, book)
        } else {
            Some(binding.map_or(RefusalOrderDenial::NonPositiveSize, Budget::denial))
        };
        match denial {
            Some(denial) => denied.push(RebalanceDenied { leg: want.order.leg, denial }),
            None => orders.push(RebalanceOrder { quantity, ..want.order }),
        }
    }
    Ok(RebalanceFit { scale, binding: binding.map(Budget::denial), orders, denied })
}

/// An increase [`fit`] can price on the book: its leg row and its contract in the account's money.
struct Wanted<'a> {
    order: RebalanceOrder,
    leg: &'a RebalanceBookLeg,
    value: ContractValue,
}

/// The three budgets of the fit, in the order a tie is named in.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Budget {
    Cash,
    Leverage,
    Margin,
}

impl Budget {
    const ALL: [Budget; 3] = [Budget::Cash, Budget::Leverage, Budget::Margin];

    /// The gate's words for a child this budget cuts to nothing.
    fn denial(self) -> RefusalOrderDenial {
        match self {
            Budget::Cash => RefusalOrderDenial::CashOverbuy,
            Budget::Leverage => RefusalOrderDenial::OverMountLeverage,
            Budget::Margin => RefusalOrderDenial::InsufficientMargin,
        }
    }

    /// What the increases may spend of it, `None` where it is not armed (C1 always is; it binds only a `Cash` leg).
    fn left(self, book: &RebalanceBook) -> Option<f64> {
        let buffer = book.buffer * book.equity;
        match self {
            Budget::Cash => Some(book.free_cash - buffer),
            Budget::Leverage => book.max_leverage.map(|cap| cap * book.equity - book.mount_gross),
            Budget::Margin => book.buying_power.map(|power| power - buffer),
        }
    }

    /// The largest magnitude summed into what is left of it: the scale of its float dust (`vike_model::cap_on_step`).
    ///
    /// How often: a few times per rebalance fit, per armed budget; never per bar.
    fn scale(self, book: &RebalanceBook) -> f64 {
        match self {
            Budget::Cash => book.equity.max(book.free_cash.abs()),
            Budget::Leverage => {
                book.max_leverage.map_or(0.0, |cap| (cap * book.equity).max(book.mount_gross))
            }
            Budget::Margin => book.equity.max(book.buying_power.map_or(0.0, f64::abs)),
        }
    }

    /// What `quantity` of `want` draws on it.
    fn cost(self, want: &Wanted, quantity: f64, book: &RebalanceBook) -> f64 {
        let notional = want.value.gross_notional(quantity, want.leg.price);
        match self {
            Budget::Cash if want.leg.margin_mode == MarginMode::Cash => {
                notional + notional * book.commission_rate
            }
            Budget::Cash => 0.0,
            Budget::Leverage => notional,
            Budget::Margin => notional * want.leg.margin_rate,
        }
    }
}

/// `order` priced on `book`'s row of its leg, or why it cannot be sized there.
fn wanted_on<'a>(
    book: &'a RebalanceBook,
    order: &RebalanceOrder,
) -> Result<Wanted<'a>, RefusalOrderDenial> {
    if order.side != 1 && order.side != -1 {
        return Err(RefusalOrderDenial::InvalidSide);
    }
    if !(order.quantity.is_finite() && order.quantity > 0.0) {
        return Err(RefusalOrderDenial::NonPositiveSize);
    }
    let leg = book
        .legs
        .iter()
        .find(|leg| leg.leg == order.leg)
        .ok_or(RefusalOrderDenial::NoReferencePrice)?;
    let value = priced(leg)?;
    if !value.gross_notional(order.quantity, leg.price).is_finite() {
        return Err(RefusalOrderDenial::NoReferencePrice);
    }
    Ok(Wanted { order: *order, leg, value })
}

/// The leg's contract in the account's money and its target size, or why it holds.
fn target_of(
    leg: &RebalanceBookLeg,
    equity: f64,
) -> Result<(ContractValue, f64), RefusalOrderDenial> {
    let value = priced(leg)?;
    // the one sizing law; `priced` has refused every input it answers no size for
    match leg.value.units_worth(leg.weight * equity, leg.price, leg.rate) {
        Some(target) if target.is_finite() => Ok((value, target)),
        _ => Err(RefusalOrderDenial::NoReferencePrice),
    }
}

/// The leg's contract in the account's money, or why it cannot be priced: no usable price, rate or unit.
fn priced(leg: &RebalanceBookLeg) -> Result<ContractValue, RefusalOrderDenial> {
    if !(leg.price.is_finite() && leg.price > 0.0) {
        return Err(RefusalOrderDenial::NoReferencePrice);
    }
    let value = leg.value.in_account(leg.rate).ok_or(RefusalOrderDenial::QuoteRateStale)?;
    let unit = value.signed_notional(1.0, leg.price);
    if unit.is_finite() && unit > 0.0 {
        Ok(value)
    } else {
        Err(RefusalOrderDenial::NoReferencePrice)
    }
}

/// Why an OPENING child of `quantity` on `leg` is not sent: the venue's minimums (the gate's floors, which a
/// covered reduce is exempt from) and the call's own.
fn opening_denial(
    leg: &RebalanceBookLeg,
    value: ContractValue,
    quantity: f64,
    book: &RebalanceBook,
) -> Option<RefusalOrderDenial> {
    if leg.grid.min_qty.is_some_and(|min| quantity < min) {
        return Some(RefusalOrderDenial::BelowMinQty);
    }
    // the gate's notional against the venue's floor in the venue's money converted and the call's own floor; a notional
    // its own float product left dust under meets either, as at the gate (`vike_model::cap_on_step`'s floor form)
    let notional = value.order_notional(quantity, leg.price);
    let lot_worth = leg.grid.lot_size.map_or(0.0, |lot| value.order_notional(lot, leg.price));
    let met = cap_on_step(notional, notional, lot_worth);
    let below_venue = leg.grid.min_notional.is_some_and(|min| min * leg.rate > met);
    (below_venue || book.min_order * book.equity > met)
        .then_some(RefusalOrderDenial::BelowMinNotional)
}

/// Whether a `cost` spends past a budget's `cap` (what is left of it and its float dust): a budget nothing draws on
/// never does, and a cost that is not a number always does.
fn overspends(cost: f64, cap: f64) -> bool {
    cost != 0.0 && (cost.is_nan() || cost > cap)
}

/// A book number [`plan`] and [`fit`] cannot work with.
fn book_refusal(book: &RebalanceBook) -> Result<(), RebalanceBroken> {
    if !(book.equity.is_finite() && book.equity > 0.0) {
        return Err(RebalanceBroken::NoEquity);
    }
    let non_negative = |x: f64| x.is_finite() && x >= 0.0;
    let fields = [
        ("free_cash", book.free_cash.is_finite()),
        ("commission_rate", non_negative(book.commission_rate)),
        ("max_leverage", book.max_leverage.is_none_or(non_negative)),
        ("mount_gross", non_negative(book.mount_gross)),
        ("buying_power", book.buying_power.is_none_or(f64::is_finite)),
        ("buffer", non_negative(book.buffer) && book.buffer < 1.0),
        ("min_order", non_negative(book.min_order)),
        ("margin_rate", book.legs.iter().all(|leg| non_negative(leg.margin_rate))),
    ];
    match fields.into_iter().find(|(_, usable)| !usable) {
        Some((field, _)) => Err(RebalanceBroken::BrokenBook { field }),
        None => Ok(()),
    }
}

/// A request [`plan`] refuses whole.
fn request_refusal(legs: &[RebalanceBookLeg]) -> Result<(), RebalanceBroken> {
    let Some(first) = legs.first() else {
        return Err(RebalanceBroken::NoLegs);
    };
    let mut seen = HashSet::with_capacity(legs.len());
    for leg in legs {
        if !seen.insert(leg.leg) {
            return Err(RebalanceBroken::DuplicateLeg { leg: leg.leg });
        }
        if !leg.weight.is_finite() {
            return Err(RebalanceBroken::WeightNotFinite { leg: leg.leg });
        }
        if leg.weight < 0.0 && leg.margin_mode == MarginMode::Cash {
            return Err(RebalanceBroken::ShortCashLeg { leg: leg.leg });
        }
        if leg.account != first.account {
            return Err(RebalanceBroken::TwoAccounts { leg: leg.leg });
        }
        if !leg.position.is_finite() {
            return Err(RebalanceBroken::PositionNotFinite { leg: leg.leg });
        }
    }
    Ok(())
}

#[path = "rebalance_tests.rs"]
#[cfg(test)]
mod rebalance_tests;
