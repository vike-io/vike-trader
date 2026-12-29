//! The lifecycle value types the seam delivers: feed status, order transitions (a modify's refusal
//! among them, decision 0305), marks, toxicity. The right to TRADE is a separate axis from the feed's
//! health: [`crate::TradingStatus`], heard through [`Strategy::on_trading_status`].

use super::Event;
#[cfg(doc)]
use super::{OrderBroker, Strategy};
use crate::RefusalOrderDenial;
use crate::events::{CancelCause, RejectCause};
use vike_errors::{ErrorCode, NestedError};

/// A feed-health STATE delivered to a mounted strategy (net-hardening §B): the timestamp-free
/// projection of a [`crate::StreamStatus`] transition, through the one map
/// [`crate::StreamStatus::feed_status`] (`GapStart` → `Disconnected`, `Stale` → `Stale`, `Live` →
/// `Live`). The precise trip timestamps `StreamStatus` carries are intentionally dropped here: they
/// are diagnostic (they stay in the sink's log), whereas a strategy reacts to the STATE ("my feed
/// died / recovered"), not the exact stamp. Net-new Rust surface — no Python twin.
///
/// Design note: data and the right to trade are TWO axes (decision 0305, as Nautilus keeps
/// `SocketStateChanged` apart from `TradingState`). This hook carries the data's health alone, and
/// its RECOVERY (`Live`) too, which a "pull my quotes on death, resume on recovery" strategy needs. Why
/// the account may not trade (a halt, a down trade link, an account that does not run: about twenty
/// producers) is [`crate::TradingStatus`], delivered through [`Strategy::on_trading_status`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum FeedStatus {
    /// The stream's transport is DOWN (disconnect / server close / idle-watchdog trip). Data is
    /// MISSING until a following `Live`. The canonical "pull my resting quotes" trigger for a
    /// market-making strategy. Maps from `StreamStatus::GapStart`.
    Disconnected,
    /// Transport is alive but no fresh DATA has arrived past the freshness threshold (a silently
    /// failed re-subscribe — the hazard a socket-liveness check can't see). Same "my prices may be
    /// stale, stop quoting" concern as `Disconnected`, kept distinct because transport itself is
    /// fine. Maps from `StreamStatus::Stale`.
    Stale,
    /// The stream RECOVERED — transport re-established / fresh data resumed. A strategy that pulled
    /// quotes on `Disconnected`/`Stale` may safely resume. Maps from `StreamStatus::Live`.
    Live,
}

/// A NON-FILL order-lifecycle transition for one of a mounted strategy's own orders, delivered
/// through [`Strategy::on_order_event`] (net-hardening / position-executor stage 3). It names the
/// order by the id its placing verb returned ([`OrderEvent::order_strategy_id`]) and carries WHICH transition
/// fired ([`OrderEventKind`]). It carries no order client id, a refusal's neither (plan D's B3, decision 0313's
/// amendment of 2026-12-05): that text is the venue's name for the order, and a strategy reaches its orders by id
/// alone. `Copy`: a refusal's error is a [`NestedError`] handle, so an event allocates nothing and has no drop glue.
///
/// Fills are deliberately NOT delivered here — they stay on the richer [`Strategy::on_fill`] path
/// (post-dedup, with the per-fill position/equity snapshot). This hook carries only the
/// accept / reject / deny / cancel / expire transitions an order or position manager needs to drive
/// **retry / refresh / early-abort** (a rejected or canceled entry it would otherwise only infer,
/// slowly, from a fill timeout, and a venue cancel it could not see at all). It is the seam the
/// `PositionExecutor` framework (`vike_strategy::position_executor`) feeds its
/// `PositionExecutor::on_order_rejected` reaction from.
///
/// Net-new Rust surface — no Python twin, and NOT part of the serde `Event`/wire union: it is an
/// INTERNAL, strategy-facing view the runtime derives from the venue events it already folds
/// ([`OrderEvent::from_event`]). Adding it changes no wire schema.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OrderEvent {
    /// The id of the strategy's order this transition is about (decision 0313): the one its placing verb returned,
    /// what [`OrderBroker::modify`] and [`OrderBroker::cancel`] take. ALWAYS `Some` in an event a strategy hears.
    ///
    /// The RUNTIME stamps it from the order's own record, because the runtime is what holds that record:
    /// [`OrderEvent::from_event`] maps a wire [`Event`] and has no record to consult, so it sets `None`. Nothing is
    /// looked up by text: the engine that captured the event already holds the order.
    pub order_strategy_id: Option<crate::OrderStrategyId>,
    /// The id of the REBALANCE this order is a child of ([`OrderBroker::rebalance`] returned it); `None` for every
    /// other order. A rebalance's own events carry its id in [`Self::order_strategy_id`] and `None` here.
    pub rebalance_strategy_id: Option<crate::OrderStrategyId>,
    /// Which lifecycle transition fired.
    pub kind: OrderEventKind,
}

/// The transition an [`OrderEvent`] carries. Exactly the NON-fill order-outcome signals a
/// retry/refresh/abort machine reacts to; fills stay on [`Strategy::on_fill`].
///
/// A refusal's `error` is a [`NestedError`]: an 8-byte handle into this process's bounded error table, whose serde
/// bytes are the [`ErrorCode`]'s. Read its code with [`NestedError::written`] where it is used; a strategy that keeps
/// one for long keeps the code (or a `vike_errors::KeptError`), since a handle the table dropped reads as
/// `vike_errors::EVICTED_ERROR` (`crates/vike-errors/src/interned.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
// a plain tag byte, read by one compare (F0 2026-12-20: the 12-byte kind's discriminant, niche-encoded in a field,
// cost the simulator's 100-symbol portfolio row 277 instr/bar)
#[repr(u8)]
pub enum OrderEventKind {
    /// The venue ACKNOWLEDGED the order — it is now live/resting (a non-terminal confirmation; the
    /// "my limit entry is working" signal a refresh timer starts from).
    Accepted,
    /// The venue REJECTED the order (terminal). `error` is which refusal it is, as it travels (decision 0319: its
    /// catalog id and typed params, put into words only on a screen; a strategy logs it as its `Debug`); `cause` the
    /// refusal as a TYPE where the producer knows one a strategy decides on (decision 0301: a post-only cross, a
    /// close of nothing). A record that carries no error reaches a strategy as [`ErrorCode::UNSTATED`].
    Rejected {
        #[serde(with = "vike_errors::code_serde::nested")]
        error: NestedError,
        cause: Option<RejectCause>,
    },
    /// The `RiskGate` VETOED the order pre-venue (terminal). Semantically a retryable reject — the
    /// order never reached the venue. `error` is the refusal as it travels, for a person; `denial` is WHICH
    /// refusal it is, the one a strategy decides on (decision 0301; a halt is `RefusalOrderDenial::Halted`, a
    /// status refusal its `order.risk.*` cause, decision 0305). A deny for broken order terms or lifetime
    /// (`RefusalOrderDenial::BrokenTerms`) repeats if the same order is resent unchanged, so a strategy must fix
    /// the order rather than retry it.
    Denied {
        #[serde(with = "vike_errors::code_serde::nested")]
        error: NestedError,
        denial: RefusalOrderDenial,
    },
    /// The order was CANCELED (terminal) — a venue cancel, a strategy/refresh cancel-replace, or an
    /// external pull. `cause` is WHY, as a type ([`CancelCause`]: a post-only cross is `PostOnly`, a cause the venue
    /// named that this build does not map `VenueUnknown`); `error` says which refusal it is for exactly
    /// [`CancelCause::Refused`] and [`CancelCause::Node`], `None` for every other cause.
    Canceled {
        cause: CancelCause,
        #[serde(default, with = "vike_errors::code_serde::nested::option")]
        error: Option<NestedError>,
    },
    /// The order EXPIRED at the venue (terminal — GTD / time-in-force elapsed).
    Expired,
    /// The order is COMPLETE — it filled its whole quantity and is terminal at the venue.
    ///
    /// ⚠ **This is not a fill, and it does not double-deliver one.** The money is on
    /// [`Strategy::on_fill`], which is unchanged and fires FIRST, with its per-fill position/equity
    /// snapshot; [`OrderEvent::from_event`] still returns `None` for every fill event. This
    /// variant carries the ORDER's death, which `on_fill` cannot express at all: [`Fill`] names its
    /// order ([`Fill::order_strategy_id`]) but carries no remaining quantity, so a
    /// strategy could only ever GUESS whether the order behind a fill is finished — and a maker that
    /// guesses from `fill.size` against its own intended size guesses wrong on any partial-fill
    /// sequence.
    ///
    /// Full fill is the THIRD and, for a market maker, the MOST COMMON of the three ways a resting
    /// order dies. Without it here, a strategy would have to learn about a cancel and a reject
    /// through one mechanism and a completion through another — the "one law spelled twice" shape
    /// this workspace keeps paying for. The runtime emits it from the ONE place that already knows:
    /// the status the fill's own step left the order in (`AppliedFill::status_after`), which it
    /// already reads to retire the order's attribution entry.
    ///
    /// [`Fill`]: crate::Fill
    /// [`Fill::order_strategy_id`]: crate::Fill::order_strategy_id
    Filled,
    /// **Our own pre-venue gate refused a MODIFY** of the order (NON-terminal, decision 0305): the order
    /// keeps its old terms and still works, at its OLD price, where it can still fill. `denial` is which
    /// refusal it is (a modify under `Halted` that is no covered reduce is `RefusalOrderDenial::Halted`), `error` the
    /// refusal as it travels.
    ModifyDenied {
        #[serde(with = "vike_errors::code_serde::nested")]
        error: NestedError,
        denial: RefusalOrderDenial,
    },
    /// **A MODIFY was refused below our gate** (NON-terminal): by the venue, its capability row, the HALT
    /// file, the node's own modify rules (the order no longer rests, another modify is in flight), or a
    /// path that did not send it. The order keeps its old terms. `error` is the refusal as it travels.
    ///
    /// Both modify refusals are heard for a modify the core sent on the mount's order too (an OUO leg's resize).
    /// Neither is heard about an order that is gone: a cancel-then-new replacement refused after its old order was
    /// cancelled is heard as the replacement's own terminal (`Denied`, `Rejected`) under the order's id.
    ModifyRejected {
        #[serde(with = "vike_errors::code_serde::nested")]
        error: NestedError,
    },
}

impl OrderEventKind {
    /// Whether this transition ENDS the order — after it, nothing more can happen to that order and
    /// its id names nothing a verb can reach. Every variant except [`OrderEventKind::Accepted`] (a non-terminal
    /// confirmation that the order is now working) and the two refusals of a modify, after which the
    /// order works on with its old terms.
    ///
    /// Spelled ONCE here rather than re-matched at each consumer: the runtime's retirement sweep and
    /// every strategy that frees a slot on death ask the same question, and an unclassified new
    /// variant defaulting to "not terminal" at one of them is precisely how a strategy goes deaf.
    pub fn is_terminal(&self) -> bool {
        match self {
            OrderEventKind::Accepted
            | OrderEventKind::ModifyDenied { .. }
            | OrderEventKind::ModifyRejected { .. } => false,
            OrderEventKind::Rejected { .. }
            | OrderEventKind::Denied { .. }
            | OrderEventKind::Canceled { .. }
            | OrderEventKind::Expired
            | OrderEventKind::Filled => true,
        }
    }

    /// Whether [`crate::StrategyHears::ORDER_ENDS`] carries this event: an end ([`Self::is_terminal`]) or a modify our
    /// gate refused ([`OrderEventKind::ModifyDenied`]), which can be the only word that an order already ended
    /// (`RefusalOrderDenial::NoSuchOrder`: an order a restart's book restored that ended after the last save, before
    /// the old process stopped).
    pub fn is_heard_with_ends(&self) -> bool {
        // `|`: one range test of the tag; `||` left two, which an `Accepted` took both of (F0 2026-12-21: xv-core +0.21)
        self.is_terminal() | matches!(self, OrderEventKind::ModifyDenied { .. })
    }
}

impl OrderEvent {
    /// Derive the strategy-facing lifecycle view from a venue [`Event`], or `None` when the event is
    /// not a NON-fill order transition a strategy observes here (fills — `OrderFilled`/
    /// `OrderPartiallyFilled`/`Event::Fill` — return `None`: they flow [`Strategy::on_fill`]; so do
    /// `OrderSubmitted` (the local submit echo), triggers, an applied modification, liquidations, and
    /// every non-order event). This is the ONE mapping authority the runtime routes from.
    ///
    /// A refused modify is heard (decision 0305): `OrderModifyRejected` with a typed `denial` (our gate's)
    /// is [`OrderEventKind::ModifyDenied`], one without is [`OrderEventKind::ModifyRejected`]. An
    /// `OrderDenied` without its typed denial (a record older than the field; no producer of this build
    /// writes one) is heard with `RefusalOrderDenial::Unstated`, never dropped.
    ///
    /// [`OrderEventKind::Filled`] is deliberately NOT produced here and has no `Event` arm: a wire
    /// fill event says a quantity executed, not that the ORDER is finished — only the post-fold
    /// registry status knows that, and only the runtime holds the registry. The two ids are likewise
    /// `None` (see [`OrderEvent::order_strategy_id`]); the runtime stamps them before delivery. The event's order
    /// client id does not ride it (B3): a runtime that routes by that text reads it off `event`.
    pub fn from_event(event: &Event) -> Option<Self> {
        // a record that carries no error (one written before the field) hands on id 0, a denial its own code
        let error =
            |e: Option<NestedError>| e.unwrap_or_else(|| NestedError::new(ErrorCode::UNSTATED));
        let denial_error = |e: Option<NestedError>, denial: RefusalOrderDenial| {
            e.unwrap_or_else(|| NestedError::new(denial.error_code()))
        };
        let kind = match event {
            Event::OrderAccepted(_) => OrderEventKind::Accepted,
            Event::OrderRejected(e) => {
                OrderEventKind::Rejected { error: error(e.error), cause: e.cause }
            }
            Event::OrderDenied(e) => {
                let denial = e.denial.unwrap_or(RefusalOrderDenial::Unstated);
                OrderEventKind::Denied { error: denial_error(e.error, denial), denial }
            }
            Event::OrderModifyRejected(e) => match e.denial {
                Some(denial) => {
                    OrderEventKind::ModifyDenied { error: denial_error(e.error, denial), denial }
                }
                None => OrderEventKind::ModifyRejected { error: error(e.error) },
            },
            Event::OrderCanceled(e) => OrderEventKind::Canceled { cause: e.cause, error: e.error },
            Event::OrderExpired(_) => OrderEventKind::Expired,
            // an account rule's cut is no transition of the order: the strategy hears it by its own hook
            // (`Strategy::on_order_resized`), which the core calls
            Event::OrderResized(_) => return None,
            _ => return None,
        };
        Some(OrderEvent { order_strategy_id: None, rebalance_strategy_id: None, kind })
    }
}

/// A REFERENCE/underlying mark tick delivered to a mounted strategy through [`Strategy::on_tick_mark`]
/// (cross-symbol routing, "Option B"): a valuation price for a series the strategy WATCHES but is
/// not mounted on — e.g. the `btcusdt` RTDS spot a Polymarket BTC up/down maker anchors its fair mid
/// on, a DIFFERENT symbol than the outcome token it quotes. `symbol` names the UNDERLYING's own
/// series (not the mount's), `price` is its latest mark, `ts` the event time in epoch-ms.
///
/// Net-new Rust surface — no Python twin, and NOT part of the serde `Event`/wire union: it is an
/// INTERNAL, strategy-facing view the runtime derives from the venue marks it already drains. Adding
/// it changes no wire schema. `f64` field ⇒ `PartialEq` only (deliberately NO `Eq`).
///
/// ⚠ **SDK boundary**: a strategy file is LENT this row in place (`vike_rust_strategy::abi`'s
/// `LentTickMarkAbi`, which mirrors it field for field), so its `#[repr(C)]` layout is fixed: never
/// reorder, add or retype a field without an ABI bump (`docs/ops/sdk-release.md`).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[repr(C)]
pub struct TickMark {
    /// The underlying/reference series' own symbol (e.g. `"btcusdt"`) — NOT the mounted symbol.
    pub symbol: vike_marketdata::Symbol,
    /// The latest mark (spot) of the underlying series.
    pub price: f64,
    /// Event time, epoch milliseconds.
    pub timestamp: i64,
}

/// A per-side FLOW-TOXICITY reading delivered to a mounted strategy through [`Strategy::on_flow_toxicity`]
/// (RTDS wallet-toxicity guard). Each field is the CURRENT normalized toxic-flow intensity in
/// `[0, 1]` on that side of the book, `ts` the event time in epoch-ms. The side mapping is the
/// taker's: a toxic BUY taker LIFTS our resting ASK, so buy toxicity feeds [`FlowToxicity::ask`],
/// and a toxic SELL taker HITS our resting BID, feeding [`FlowToxicity::bid`]. A maker widens (and
/// cuts size on) the side under toxic pressure.
///
/// Net-new Rust surface — no Python twin, and NOT part of the serde `Event`/wire union: it is an
/// INTERNAL, strategy-facing view the runtime derives from a toxicity aggregator it drains. Adding
/// it changes no wire schema. `f64` fields ⇒ `PartialEq` only (deliberately NO `Eq`). Delivered off
/// the OCCASIONAL control lane (a toxicity update, not a per-market-message call), like
/// [`FeedStatus`]/[`TickMark`], so it stays off the live core's per-tick hot path.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FlowToxicity {
    /// Normalized toxic-flow intensity in `[0, 1]` on the BID side (fed by toxic SELL takers).
    pub bid: f64,
    /// Normalized toxic-flow intensity in `[0, 1]` on the ASK side (fed by toxic BUY takers).
    pub ask: f64,
    /// Event time, epoch milliseconds.
    pub timestamp: i64,
}

/// **One STEP of the bars for a strategy over several series** (a basket: a backtest's run, a live mount's own
/// symbol and its declared legs), what [`Strategy::on_bar_step`] hears once every one of its series with a bar at
/// the step has heard [`Strategy::on_bar`] (the moments spec, P6; the owner's word for the basket step).
///
/// `bars[k]` is the bar at this step of the series the [`crate::SymbolId`] of index `k` names, `None` where that
/// symbol has no bar here: it does not exist at this step, and no bar is made up (the owner's "no bar" rule of
/// 2026-11-25). The slots are [`OrderBroker::symbols`]' order (a backtest's run; a portfolio mount's and a live
/// mount's own symbol first, then its declared legs in [`Strategy::symbols`]' order), so a strategy reads one by
/// its id ([`BarStep::bar`]). `joined` and `left` are the ids that joined or left the universe at this step:
/// empty while no universe changes by date (no engine changes one today). Borrowed for the call: copy what is kept.
#[derive(Debug, Clone, Copy)]
pub struct BarStep<'a> {
    /// The step's instant: its bars' open (the bars of one step open together).
    pub timestamp: i64,
    pub bars: &'a [Option<&'a vike_marketdata::Bar>],
    pub joined: &'a [crate::SymbolId],
    pub left: &'a [crate::SymbolId],
}

impl<'a> BarStep<'a> {
    /// `symbol`'s bar at this step; `None` for a symbol with no bar here, or past the universe.
    #[must_use]
    pub fn bar(&self, symbol: crate::SymbolId) -> Option<&'a vike_marketdata::Bar> {
        self.bars.get(symbol.index()).copied().flatten()
    }

    /// The ids with a bar at this step, in the universe's order: the step's PARTICIPANTS.
    pub fn participants(&self) -> impl Iterator<Item = crate::SymbolId> + 'a {
        self.bars
            .iter()
            .enumerate()
            .filter_map(|(k, bar)| bar.map(|_| crate::SymbolId::from_index(k)))
    }
}

/// **The leverage a strategy is held to**, as [`OrderBroker::leverage_ceiling`] answers it: READ ONLY, no verb
/// sets it (the owner's ruling of 2026-11-23: a cap a strategy could raise is no cap). `None` in a half is no
/// figure there. Crosses the sandbox pipe as a serde value.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LeverageCeiling {
    /// The MOUNT's own cap (`vike_model::MountBudget::max_leverage`): its gross notional over its account's
    /// sizing equity, past which `vike_risk::judge_mount_leverage` refuses an opening order. `None`:
    /// no cap armed (as the judge reads it, a figure that is not finite and at least 1 is none).
    pub mount: Option<f64>,
    /// The leverage the account's engine margins at: one over its engine-wide initial margin rate
    /// ([`crate::RiskLimits::initial_margin_requirement`], [`LeverageCeiling::margined_at`]). `None` where the
    /// broker margins none.
    pub account: Option<f64>,
}

impl LeverageCeiling {
    /// The leverage an engine-wide initial margin rate margins at: one over it; `None` for no rate, or one that
    /// is not a finite positive number.
    #[must_use]
    pub fn margined_at(initial_margin_requirement: Option<f64>) -> Option<f64> {
        initial_margin_requirement.filter(|r| r.is_finite() && *r > 0.0).map(|r| 1.0 / r)
    }
}

/// The ONE `[strategy.params]` key that carries a strategy's SOURCE rather than one of its knobs.
///
/// It is the key an inline script source used to ride as, which no client writes now (both programs
/// refuse one: `crates/vike-client/src/refusals.rs`'s `RefusalClientBacktestCall`), and the key
/// `crates/vike-backtest/src/run/strategy_builder.rs`'s
/// `rhai_overrides` keeps out of a Rhai strategy's knobs. Everything else in that table is a knob a
/// parameter search may vary.
///
/// ⚠ **It lives HERE because it had THREE spellings and they could not see each other.**
/// `crates/vike-trader/src/cmd/backtest.rs` declared `SRC_KEY`,
/// `crates/vike-studio-core/src/user_strategies/load.rs` declared `RESERVED_SOURCE_KEY`, and
/// the backtest harness registry's `rhai_overrides` (today
/// `crates/vike-backtest/src/run/strategy_builder.rs`'s) filtered a bare `"src"` literal —
/// three copies of one fact, in three crates none of which is below the other two.
/// `docs/decisions/0064-a-named-run-carries-no-source.md`'s decision 2 required a FOURTH reader
/// (the named-run belt) in a crate below all of them, which is what forced the unification rather
/// than merely recommending it. vike-model is the only home every reader can reach.
///
/// ⚠ **Naming it is a BELT, never the fence.** The fence against a wire-supplied script is
/// structural — the named-run request (deleted since, 0064's status) had no field a string could
/// occupy, and its resolution closure held no compiler — and 0064's decision 2 says so in its own
/// words: under that closure a `src` was *unread*, not refused. A check that is the only thing between a socket and a compiler means
/// the structural argument has already been broken somewhere else.
pub const RESERVED_SOURCE_KEY: &str = "src";
