//! An order a gate DROPPED, as a backtest records it: the symbol, the gate's reason, the size refused
//! and the sizer's weight. The simulator collects them (`vike_simulator::OrderBrokerSimulator::dropped`), the result
//! carries them (`vike_analytics::TradingRecordSimulator::dropped`) and a run record writes them
//! (`vike_runs::RunDiagnostics::dropped`), one type all the way, its JSON keys `symbol`, `reason`,
//! `size` and `weight`.
//!
//! **Why a backtest dropped an order is a catalog value** (`vike_errors::error_enum!`, decision 0319): beside the
//! live refusals a drop carries (the gate's, the order rules'), [`RefusalBacktestOrder`] holds the words only a
//! backtest refuses in, and [`RefusalBacktestFill`] what its fill rules refuse of one fill. They live here, below every
//! engine, so the simulator and the core's backtest drop with the same ids. Each literal is the words a drop's
//! `reason` has always held, byte for byte, but the bar lane's four gates, which say their gate after the kind
//! (the owner's yes of 2026-12-21).
//!
//! **The reason is the refusal's catalog id and its figures** (decision 0319's [`KeptError`], the owner's yes of
//! 2026-12-13 to `OrderDrop.reason` typed): `{"id": <u64>, "params": [..]}` on disk and on the wire, put into words
//! only by a screen (`vike-errors-table`), whichever engine wrote it. A drop an older build wrote holds its words
//! instead (`"reason": "volume_cap"`), and reads back as [`RefusalOrderDrop::Words`], which renders those very words:
//! a saved run opens and says what it said (so does one that holds the id the four bar-lane gates shared, or the one
//! an emulation law's words rode under, which no table words now: its kind's word, the law's words). No id is guessed
//! from words.

use serde::{Deserialize, Deserializer, Serialize};
use vike_errors::{ErrorCode, KeptError, KeptParam, MAX_ERROR_DEPTH};
use vike_marketdata::Symbol;

use super::order::{OrderKind, OrderType, TimeInForce};
use super::refusals::RefusalOrderDenial;
use crate::Venue;

/// One order the engine's gates DROPPED, named rather than a tuple because a run record is a
/// document a human opens.
///
/// `vike_analytics::zero_trade::aggregate_denials` turns a run's list into a ranked diagnosis. Both
/// halves are worth keeping: the aggregate is what a reader reads, the rows are what an
/// investigation needs.
///
/// ⚠ **A non-finite `size` or `weight` reads back.** JSON writes a NaN or an infinity as `null`, which no `f64`
/// reads, so one such drop made the whole answer that carried it undecodable (a whole `RunResult`, a run record):
/// `null` reads as NaN (`nan_when_null`). A finite value writes and reads the bytes it always did, and a format
/// that carries a float as it is (msgpack) never writes `null`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct OrderDrop {
    /// Which instrument the order was for (an interned [`Symbol`], serialized as its text: a `String`'s bytes).
    pub symbol: Symbol,
    /// The refusal, its id and figures (the module doc): a `RiskGate` lane, one of the bar lane's four gates
    /// ([`RefusalBacktestOrder::GateOpenCap`], `GateLongCap`, `GateShortCap`, `GateCash`: the order kind, then the
    /// gate), `order.backtest.volume_cap`, one of [`RefusalBacktestOrder`]'s. An older build's words read as
    /// [`RefusalOrderDrop::Words`] (`reason_of_any_build`).
    #[serde(
        deserialize_with = "reason_of_any_build",
        serialize_with = "vike_errors::code_serde::serialize"
    )]
    pub reason: KeptError,
    /// The order size that was refused.
    #[serde(deserialize_with = "nan_when_null")]
    #[cfg_attr(feature = "ws-schema", schemars(schema_with = "number_or_null"))]
    pub size: f64,
    /// The sizer's weight for it.
    #[serde(deserialize_with = "nan_when_null")]
    #[cfg_attr(feature = "ws-schema", schemars(schema_with = "number_or_null"))]
    pub weight: f64,
}

/// `size`'s and `weight`'s schema: a number, or the `null` JSON writes a non-finite one as (the type's doc), and
/// never left out.
#[cfg(feature = "ws-schema")]
fn number_or_null(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    generator.subschema_for::<Option<f64>>()
}

impl OrderDrop {
    /// The words of a drop an older build wrote ([`RefusalOrderDrop::Words`]), `None` for a typed one.
    #[must_use]
    pub fn words(&self) -> Option<&str> {
        let carrier = RefusalOrderDropId::Words.word();
        match self.reason.params() {
            [KeptParam::Text(words)]
                if self.reason.id().0 == vike_utility::fnv::fnv1a64(carrier.as_bytes()) =>
            {
                Some(words)
            }
            _ => None,
        }
    }
}

vike_errors::error_enum! {
    /// A drop's refusal that only an OLDER build's file can hold ([`OrderDrop`]'s module doc).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalOrderDrop with ids RefusalOrderDropId {
        /// A drop written before its reason was typed: the words that build wrote, carried whole.
        Words { words: String } => "order.backtest.words": "{words}",
    }
}

/// The id ONE refusal carried for all four of the bar lane's gates (the open-position cap, the long cap, the short cap
/// and the shared-cash pre-check) until 2026-12-21, with the order kind's word as its one text param. Published once, so
/// `xtask`'s `RETIRED` keeps its catalog row, and a run saved with it still carries it.
const RETIRED_GATE_BY_KIND: &str = "backtest.order.gate_by_kind";

/// The id a backtest dropped an emulated order with until 2026-12-26, the emulation law's words its one text param:
/// that law's refusals and stops are typed now (`vike_execution::emulated::OrderEmulationEnded`), and a drop carries
/// their own ids. Published once, so `xtask`'s `RETIRED` keeps its catalog row, and a run saved with it still carries it.
const RETIRED_EMULATION_LAW: &str = "backtest.order.emulation_law";

/// `reason` as any build wrote it: an error this build reads, an older build's words as [`RefusalOrderDrop::Words`],
/// and anything else (a kind a newer build added, a nesting past [`MAX_ERROR_DEPTH`]) as
/// [`RefusalOrderDenial::Unstated`], as `crate::events::OrderDenied::denial` reads an older journal: the drop still
/// counts, and the document that carries it reads.
fn reason_of_any_build<'de, D: Deserializer<'de>>(d: D) -> Result<KeptError, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OnTheWire {
        Words(String),
        Known(#[serde(with = "vike_errors::code_serde")] ErrorCode),
        Unknown(serde::de::IgnoredAny),
    }
    Ok(KeptError::from(match OnTheWire::deserialize(d)? {
        OnTheWire::Words(words) => RefusalOrderDrop::Words { words }.error_code(),
        OnTheWire::Known(code) if code.depth() <= MAX_ERROR_DEPTH => {
            retired_words(code).unwrap_or(code)
        }
        OnTheWire::Known(_) | OnTheWire::Unknown(_) => RefusalOrderDenial::Unstated.error_code(),
    }))
}

/// A drop that holds a retired id of one text param ([`RETIRED_GATE_BY_KIND`]: the kind's word;
/// [`RETIRED_EMULATION_LAW`]: the law's words) as an older build's words ([`RefusalOrderDrop::Words`]): no table words
/// those ids now, so a run saved with one keeps what it said. `None` for any other id, and for those ids with other
/// than ONE text param (it stays a plain id). The id is compared first: only a match is converted.
fn retired_words(code: ErrorCode) -> Option<ErrorCode> {
    let retired = [RETIRED_GATE_BY_KIND, RETIRED_EMULATION_LAW];
    if !retired.iter().any(|word| code.id.0 == vike_utility::fnv::fnv1a64(word.as_bytes())) {
        return None;
    }
    let kept = KeptError::from(code);
    let [KeptParam::Text(words)] = kept.params() else { return None };
    Some(RefusalOrderDrop::Words { words: words.to_string() }.error_code())
}

/// An `f64` that a JSON writer turned into `null` for not being finite, read back as NaN: which non-finite value it
/// was the `null` does not say, and NaN is the one that claims no sign or size.
fn nan_when_null<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    Ok(Option::<f64>::deserialize(d)?.unwrap_or(f64::NAN))
}

vike_errors::error_enum! {
    /// Why a BACKTEST refused an order in words no live refusal carries ([`OrderDrop::reason`]): the bar lane's gates,
    /// the terms a backtest has no law for, a combo's and an exercise's rules, an order list's, a latched mount's and a
    /// tick run's refusals. Each literal is the words a run's `dropped` list has always held for it; whichever engine
    /// runs the backtest drops with these ids.
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalBacktestOrder with ids RefusalBacktestOrderId {
        /// An auction order whose auction passed without its fill price.
        AuctionPassed => "backtest.order.auction_passed": "auction_passed",
        /// A closing-auction order on a tick run: a tape cannot name its session's last tick.
        AuctionCloseNeedsBars => "backtest.order.auction_close_needs_bars": "auction_close_needs_bars",
        /// The bar lane's open-position cap refused an opening order of `kind`. The four gates have an id and words
        /// each (the kind first, then the gate), so a run's refused-orders list tells which one fired.
        GateOpenCap { kind: OrderKind } => "backtest.order.gate_open_cap": "{kind}: open-position cap",
        /// The bar lane's long-position cap refused an opening buy of `kind`.
        GateLongCap { kind: OrderKind } => "backtest.order.gate_long_cap": "{kind}: long cap",
        /// The bar lane's short-position cap refused an opening sell of `kind`.
        GateShortCap { kind: OrderKind } => "backtest.order.gate_short_cap": "{kind}: short cap",
        /// The bar lane's shared-cash pre-check refused an order of `kind`: its fill would overdraw the cash.
        GateCash { kind: OrderKind } => "backtest.order.gate_cash": "{kind}: not enough cash",
        /// A post-only limit that would take liquidity against the symbol's last price.
        PostOnlyWouldCross => "backtest.order.post_only_would_cross": "post_only_would_cross",
        /// An all-or-none limit under the queue model.
        AllOrNoneNoQueueLaw => "backtest.order.all_or_none_no_queue_law":
            "an all-or-none limit has no queue law: no reading of one FIFO queue proves an \
             execution that fills it whole",
        /// A discretionary limit under the queue model.
        DiscretionaryNoQueueLaw => "backtest.order.discretionary_no_queue_law":
            "a discretionary limit has no queue law: its displayed queue is at its limit \
             while its executions take liquidity inside its discretion",
        /// A hidden order (a display of zero) under the queue model.
        HiddenNoQueueLaw => "backtest.order.hidden_no_queue_law":
            "a hidden order has no queue law: where it stands needs L3 (decision 0045)",
        /// An iceberg under the queue model.
        IcebergNoQueueLaw => "backtest.order.iceberg_no_queue_law":
            "an iceberg has no queue law: its hidden part needs L3 (decision 0045)",
        /// A trailing order with no activation on a symbol that has not printed.
        TrailNoLastPrice { order_type: OrderType, symbol: Symbol } => "backtest.order.trail_no_last_price":
            "a {order_type} order trails from {symbol}'s last price, and it has none yet",
        /// An auction order on a symbol with no session that closes.
        AuctionNoSession { tif: TimeInForce, symbol: Symbol } => "backtest.order.auction_no_session":
            "time in force `{tif}`: {symbol} has no auction (no session calendar, or one that never closes)",
        /// An auction order sent inside a release with a price condition.
        AuctionTakesTimeRelease { tif: TimeInForce } => "backtest.order.auction_takes_time_release":
            "time in force `{tif}` takes a time release, not a price condition",
        /// A release's price condition read on another venue.
        ConditionOtherVenue { venue: Venue } => "backtest.order.condition_other_venue":
            "a price condition read on another venue ({venue}) is not simulated: the simulator \
             names an instrument by its symbol alone",
        /// A release's price condition on a symbol the run does not carry.
        ConditionSymbolNotInRun { symbol: Symbol } => "backtest.order.condition_symbol_not_in_run":
            "the price condition's symbol {symbol} is not in this run",
        /// An order placed through the order seam inside a release.
        SeamTakesNoRelease => "backtest.order.seam_takes_no_release":
            "an order placed through the order seam takes no release",
        /// A pegged order, or an iceberg the venue does not show, in a portfolio run.
        PortfolioNoEmulation => "backtest.order.portfolio_no_emulation":
            "a pegged order or an iceberg the venue does not show is not simulated in a \
             portfolio run",
        /// A pegged order or an iceberg on a symbol other than the mounted one.
        EmulationMountedSymbolOnly => "backtest.order.emulation_mounted_symbol_only":
            "a pegged order or an iceberg trades the run's mounted symbol alone",
        /// A reduce-only pegged order or iceberg.
        ReduceOnlyEmulationNone => "backtest.order.reduce_only_emulation_none":
            "a reduce-only pegged order or iceberg has no emulation in the simulator",
        /// A pegged order on a venue whose row emulates none, `venue` the run's venue word.
        PeggedNotOnVenue { venue: Symbol } => "backtest.order.pegged_not_on_venue":
            "no emulated pegged order on {venue} (a chase there could not re-price its child in \
             place), and the simulator holds none of its own",
        /// A combo sent inside a release.
        ComboNoRelease => "backtest.order.combo_no_release": "a combo takes no release",
        /// A combo under the order-latency model.
        ComboNoLatencyLaw => "backtest.order.combo_no_latency_law":
            "a combo has no law under the order-latency model",
        /// A combo under the shortfall cover.
        ComboNoShortfallLaw => "backtest.order.combo_no_shortfall_law":
            "a combo has no law under the shortfall cover, which judges one symbol's fill",
        /// A combo leg on a symbol the run does not carry.
        ComboLegNotInRun { symbol: Symbol } => "backtest.order.combo_leg_not_in_run":
            "combo leg {symbol} is not a symbol of this run",
        /// A combo leg on a settled market, at the combo's intake.
        ComboLegSettled { symbol: Symbol } => "backtest.order.combo_leg_settled": "combo leg {symbol} has settled",
        /// The leverage clamp took only `size` of a leg's `qty`.
        ComboClampPartial { size: f64, qty: f64, symbol: Symbol } => "backtest.order.combo_clamp_partial":
            "a combo fills all its legs or none, and the leverage clamp takes only {size} \
             of {qty} {symbol}",
        /// A resting combo's leg settled before it filled.
        ComboLegSettledAtCross { symbol: Symbol } => "backtest.order.combo_leg_settled_at_cross":
            "combo leg {symbol} has settled: a combo fills all its legs or none",
        /// The grid would refuse or resize a resting combo's leg of `qty`, `floor` what it refuses.
        ComboGridRefuses { qty: f64, symbol: Symbol, floor: RefusalBacktestFill } => "backtest.order.combo_grid_refuses":
            "a combo fills all its legs or none, and the grid does not take {qty} {symbol} \
             ({floor})",
        /// An exercise of an option that settled.
        ExerciseExpired { symbol: Symbol } => "backtest.order.exercise_expired":
            "{symbol} has expired: nothing is left to exercise",
        /// An exercise of a symbol the run's option specs do not name.
        ExerciseNotAnOption { symbol: Symbol } => "backtest.order.exercise_not_an_option":
            "{symbol} is not an option this run's option specs name",
        /// An exercise of a European option.
        ExerciseEuropean { symbol: Symbol } => "backtest.order.exercise_european":
            "{symbol} is a European option: only its expiry exercises it",
        /// An exercise of an option whose style is unknown.
        ExerciseStyleUnknown { symbol: Symbol } => "backtest.order.exercise_style_unknown":
            "{symbol}'s exercise style is unknown: only an American option is exercised \
             before its expiry",
        /// An exercise of an option whose underlying the run does not carry.
        ExerciseUnderlyingNotInRun { symbol: Symbol } => "backtest.order.exercise_underlying_not_in_run":
            "{symbol}'s underlying is not a symbol of this run: there is no price to exercise \
             it against",
        /// An exercise of an option whose underlying has no price yet.
        ExerciseUnderlyingNoPrice { symbol: Symbol } => "backtest.order.exercise_underlying_no_price":
            "{symbol}'s underlying has no price yet",
        /// An exercise of an option not held long, `long` the position.
        ExerciseNotLong { symbol: Symbol, long: f64 } => "backtest.order.exercise_not_long":
            "only a long option is exercised, and {symbol}'s position is {long}",
        /// An order list sent inside a release.
        ListTakesNoRelease => "backtest.order.list_takes_no_release": "an order list takes no release",
        /// An order list's leg of a kind or lifetime a backtest rests no leg of.
        ListLegKind { tif: TimeInForce, order_type: OrderType } => "backtest.order.list_leg_kind":
            "an order list's leg rests here as a GTC market, limit, stop, stop-limit, take-profit \
             or trailing order, not a {tif} {order_type} one",
        /// An order list's limit leg with no price above zero.
        ListLimitLegNoPrice => "backtest.order.list_limit_leg_no_price": "a limit leg needs a price above zero",
        /// A held OTO child whose parent ended without a fill: it can never arm.
        ParentEnded => "backtest.order.parent_ended": "parent-ended: the order that arms it ended without a fill",
        /// A portfolio mount its loss budget latched.
        MountLatched => "backtest.order.mount_latched": "the mount's loss budget latched it",
        /// A rebalance on a tick run, which releases none.
        TickRunNoRebalance => "backtest.order.tick_run_no_rebalance":
            "a tick run releases no rebalance: run it on bars",
        /// A reduce-only order that meets no position on its side: the live core's words (`vike-core`'s
        /// `core_held_fire_quantity`).
        ReduceOnlyNoPosition => "backtest.order.reduce_only_no_position":
            "reduce-only: there is no position on its side to reduce",
        /// An order naming a symbol the run does not hold.
        NotInRun { symbol: Symbol } => "backtest.order.not_in_run": "{symbol} is not a symbol of this run",
        /// An order naming a symbol the portfolio mount does not hold.
        NotInMount { symbol: Symbol } => "backtest.order.not_in_mount": "{symbol} is not a symbol of this mount",
        /// An order a strategy placed in `on_stop`, after the run's last bar, that its book still held at the end.
        PlacedAfterLastMoment => "backtest.order.placed_after_last_moment":
            "placed after the run's last moment: no bar is left to fill it",
        /// A market order a book still held at the run's end, placed before it (on the run's last bar, waiting for a
        /// bar that never comes): the run ended before a bar could fill it.
        NoBarLeftToFill => "backtest.order.no_bar_left_to_fill": "the run ended before a bar could fill it",
    }
}

vike_errors::error_enum! {
    /// What a backtest's PIT grid or cash rule refuses of ONE fill: the floor it fails, or the denial it is refused in
    /// whole. Its own table, not [`RefusalBacktestOrder`]'s, because a combo's refusal holds it
    /// ([`RefusalBacktestOrder::ComboGridRefuses`]'s `floor`).
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub enum RefusalBacktestFill with ids RefusalBacktestFillId {
        /// An opening fill below the grid's minimum quantity.
        MinQty => "backtest.fill.min_qty": "min_qty",
        /// An opening fill below the grid's minimum notional.
        MinNotional => "backtest.fill.min_notional": "min_notional",
        /// A size the grid's step rounds to another one (a combo leg alone).
        StepSize => "backtest.fill.step_size": "step_size",
        /// A fill refused whole in a denial's words: the shortfall cover's `InsufficientMargin`, a spot buy's
        /// `CashOverbuy`.
        Denied { denial: RefusalOrderDenial } => carries denial, "backtest.fill.denied": "{denial}",
    }
}

#[path = "drop_tests.rs"]
#[cfg(test)]
mod drop_tests;
