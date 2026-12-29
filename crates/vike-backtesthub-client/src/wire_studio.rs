//! A run's WHOLE typed answer as the backtesthub holds it before it summarizes it: the rendered record of one
//! backtest ([`TradingRecordWire`]), a walk-forward's stitched results ([`WalkforwardResultsWire`]) and the cost
//! stamp both carry ([`CostModelStampWire`]). Serde mirrors kept in this LIGHT (DataFusion-free) crate so the
//! schema never reaches the engine crates — the #719 precedent.
//!
//! ⚠ **The Studio's REQUEST DTOs are gone** (the spec `StrategySpecWire`, the slice `DataSliceWire`, the engine knobs, the scan grid and the walk, with
//! their verbs `RunSlice`, `RunParamscan` and `RunWalkforward`: the research-cloud plan's row 5.4). A Studio writes
//! its slice as a profile now (`vike_studio_core::studio_profile`) and runs it through the profile verbs; what is
//! left here is what a summarized profile run is made from (`crate::summary`).
//!
//! # Why separate DTO types
//!
//! `vike_analytics::TradingRecord` does not derive serde, and growing serde on it would tie the wire to a crate's
//! internal surface. The backtesthub converts the run's record at the boundary (`crate::wire_record`).
//!
//! ⚠ **A domain type whose serde writes the wire's bytes crosses AS ITSELF, with no mirror:** a
//! closed trade is a `vike_model::Trade` ([`TradingRecordWire::trades`]), a walk-forward step a
//! `vike_analytics::walkforward::WalkforwardResultsStep` ([`WalkforwardResultsWire::steps`]) and a
//! walk's results a `vike_analytics::results::TradingResults` ([`WalkforwardResultsWire::overall`]).
//! All are frozen by `tests/backtest_plane_wire_pin.rs`, so a field any of them grows fails there
//! first. A failure crosses as its refusal's words (`crate::refusals::RefusalBacktesthubRun`).
//!
//! # What crosses
//!
//! ONLY what the Studio RENDERS: the rendered subset of the growing `TradingRecord` ([`TradingRecordWire`]) and
//! the walk-forward results. A step's chosen value crosses as a `vike_model::params::ParamValue`
//! ([`WalkforwardResultsStep`]), so an integer knob stays an `Int`; its `chosen_params` argues its own case.
//!
//! A field added after its verb shipped follows
//! `docs/decisions/0112-an-additive-verb-is-negotiated-by-a-feature-string-never-by-a-version-bump.md`
//! (verdict 3): a REPLY-side addition is `#[serde(default, skip_serializing_if)]` and needs no
//! [`crate::proto::PROTO_VERSION`] bump; a REQUEST-side field an old server would silently ignore
//! is capability-negotiated.

use serde::{Deserialize, Serialize};
use vike_analytics::results::TradingResults;
use vike_analytics::walkforward::WalkforwardResultsStep;
use vike_model::run_request::engine::RunEngine;
use vike_model::{OrderDrop, Trade, TradeSizeChosen};

/// The rendered answer of one backtest — the fields the Studio RENDERS from a `vike_analytics::TradingRecord`,
/// NOT the whole (growing) result: what a summarized `RunBacktest` is summarized from. Built at the boundary by
/// `crate::wire_record::to_wire_record`; the equity curve is the parity anchor.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct TradingRecordWire {
    /// Equity after each step — the curve the Equity/Performance/Validation tabs render. One column in a
    /// msgpack body ([`crate::msgpack_body`]).
    #[serde(with = "crate::msgpack_body::f64_column")]
    #[cfg_attr(feature = "ws-schema", schemars(with = "Vec<f64>"))]
    pub equity_curve: Vec<f64>,
    /// Step timestamps aligned to `equity_curve` (empty when not tracked). One column in a msgpack body.
    #[serde(with = "crate::msgpack_body::i64_column")]
    #[cfg_attr(feature = "ws-schema", schemars(with = "Vec<i64>"))]
    pub equity_timestamp: Vec<i64>,
    pub final_equity: f64,
    pub n_trades: usize,
    /// Multi-symbol event runs only; cumulative PnL per symbol (empty for single-symbol/vector).
    pub per_symbol_pnl: Vec<(String, f64)>,
    /// Closed trades (empty when the kernel ran with `build_trades = false`), each the model's own
    /// `Trade`: its serde writes the eleven keys the wire always carried, in their order.
    ///
    /// ⚠ The DECODE is `Trade`'s, which defaults seven of them, so a trade missing a key reads with
    /// that key at its default where the old mirror refused the frame. No peer writes such a trade.
    /// Columns in a msgpack body ([`crate::msgpack_body`]).
    #[serde(with = "crate::msgpack_body::table")]
    #[cfg_attr(feature = "ws-schema", schemars(with = "Vec<Trade>"))]
    pub trades: Vec<Trade>,
    /// How many times the stale-price wait discipline DEFERRED a market order (0 when off).
    pub stale_deferrals: u64,
    /// How many times the session gate refused a fill because the venue was CLOSED (0 when off).
    pub session_deferrals: u64,
    /// **What this run was COSTED under** — see [`CostModelStampWire`]. `None` on a frame from a server
    /// that predates the stamp.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_model: Option<CostModelStampWire>,
    /// What the run found wrong with its data and ran anyway (`TradingRecord::data_warnings`). Absent
    /// from a clean run's frame, so that frame is byte-identical to one written before this field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub data_warnings: Vec<String>,
    /// NET perp funding over the run, received-positive (`TradingRecord::funding_paid`). Absent from
    /// a frame that charged none, so that frame is byte-identical to one written before this field,
    /// and an old frame reads as `0.0`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub funding_paid: f64,
    /// `Some(price)` when the run is a COIN LEDGER (`TradingRecord::settle_price`, decision 0258):
    /// every money field above is then an amount of the contract's settle coin, and this is the
    /// dollars ONE coin is worth. Absent for every other run, so that frame is byte-identical to one
    /// written before this field, and an old frame reads as `None`, the quote-currency run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settle_price: Option<f64>,
    /// The orders the run REFUSED (`TradingRecordSimulator::dropped`, each refusal its catalog id and figures),
    /// each distinct drop once with how many times it was refused, in first-seen order. Grouped because a refusal
    /// repeats on every bar a strategy re-sends it (a reversing cross on a spot pair re-sends its
    /// short each bar), so the list stays short where the raw one grows with the slice; expanded back
    /// by `crate::wire_record::from_wire_record`. Absent from a run that refused nothing, so that
    /// frame is byte-identical to one written before this field, and an old frame reads as none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refused_orders: Vec<(OrderDrop, u64)>,
    /// The strategy file the run ran (the profile's `[strategy] file`) and the sha256 of its text
    /// as read: `vike_analytics::results::TradingResults`'s two fields, attached by the caller to
    /// the top-level answer like the cost stamp. Absent where none was recorded, so such a frame is
    /// byte-identical to one written before the fields, and an old frame reads as none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub strategy_file: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub strategy_sha256: String,
    /// The size an entry stating none took in this run and where it came from (`TradingResults::trade_size`),
    /// attached by the caller like the strategy file. Absent where none was resolved (a portfolio's mounts), so such
    /// a frame is byte-identical to one written before the field, and an old frame reads as none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trade_size: Option<TradeSizeChosen>,
}

/// `skip_serializing_if` for a `funding_paid`: serde hands the predicate a `&f64`. A `-0.0` is zero too.
fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

/// **The COST-MODEL STAMP: which cost model chose this answer, and what it could not model.**
/// Ruling: `docs/decisions/0063-the-studio-optimizer-derives-its-cost-model-and-declares-what-it-cannot.md`.
///
/// A report owes it because `StrategyEngineConfig`' `Default` is a ZERO commission rate and the GUI sends no engine
/// params, and a SEARCHING walk is where a cost model starts CHOOSING the winner.
///
/// ⚠ **Computed, never restated:** every field comes from the value the run actually used, on the
/// run's own path (`vike_backtesthub::studio_run::to_wire_cost_model`), never written beside it (0063's constraint).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct CostModelStampWire {
    /// `"override"` — a `commission` param the run set; `"strategy"` — none set, and the strategy states
    /// one, which it charged (decision 0269); `"derived"` — neither, and the venue's commission table
    /// charged at least one symbol by its kept row (the owner's law of 2026-12-25); `"none"` — nothing
    /// charged, and every fill paid no commission. These must stay distinguishable (`0047`'s warning about a
    /// searching report).
    pub source: String,
    /// The commission LANE that answered, which an older daemon stamped for `source == "derived"` (e.g.
    /// `binance` vs `binance-perp`). Never written now: a symbol's table row is picked by its kept row, and a
    /// saved run's field still reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lane: Option<String>,
    /// The schedule's VARIANT name (`PercentMakerTaker`, `PerShareWithFloor`,
    /// `PercentOfUnderlying`, `ProbabilityScaled`, `Free`), or `"none"`; `"varies by point"` for a sweep over the
    /// commission and `"varies by symbol"` for a `"derived"` run whose symbols paid different schedules.
    ///
    /// ⚠ Load-bearing: several lanes resolve to shapes with NO flat equivalent and report a zero
    /// maker/taker pair, so without the variant `maker 0, taker 0` reads as free trading.
    pub variant: String,
    /// The maker fraction (NOT bps) the engine charged.
    pub maker_rate: f64,
    /// The taker fraction (NOT bps) the engine charged.
    pub taker_rate: f64,
    /// Why nothing was charged, for `source == "none"`, so a zero-cost run says so in words instead of
    /// leaving a reader to conclude that trading is free; for `"derived"`, what the table charged each symbol
    /// in words and each symbol that had no kept row; for a sweep, the axis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Fills the engine booked as MAKER across the runs this answer reports, and its taker twin —
    /// the REALISED mix.
    ///
    /// ⚠ **`0063`'s highest-value field:** without it a split that never touched its maker side
    /// looks like one that mattered. The engine's OWN classification (order KIND), the one the commission
    /// was charged under.
    pub maker_fills: u64,
    /// Fills the engine booked as TAKER — the other half of [`Self::maker_fills`].
    pub taker_fills: u64,
    /// Total commission charged across those runs, signed (a rebate-bearing schedule contributes
    /// negative terms). Summed from what the engine debited, never recomputed from the rates above.
    pub commissions_paid: f64,
    /// Which metric picked the winner, when this answer RANKED anything (`"sharpe"` / `"return"` /
    /// `"max_dd"` / `"equity"`); `None` for an answer that chose nothing.
    ///
    /// ⚠ **The metric alone is not provenance** (`0063`): inside a walk-forward window every
    /// candidate starts at the same cash, so `return` and `equity` are the SAME ordering. Read it
    /// beside the realised cost above.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rank_metric: Option<String>,
    /// **Every term `0063` ruled on that this answer did NOT price**, each entry naming itself and
    /// why: a statement of only what IS modelled invites the inference that nothing else exists.
    /// ⚠ TWO CLASSES, and the entries say which — DECLARED RESIDUALS (no wire surface fixes them)
    /// and `DTO omission` rows (reachable, plumbing not built). Each crosses as its note's id
    /// (protocol 10), `vike_studio_core::cost_model`'s `NoteStudioCostModel`, the one place they are written; a
    /// saved run's words from before the ids carried (`crate::refusals::RefusalBacktesthubLegacy`). A document holds
    /// the words (`crate::document::CostModelStampDocument`).
    #[serde(default, skip_serializing_if = "Vec::is_empty", with = "vike_errors::code_serde::vec")]
    #[cfg_attr(feature = "ws-schema", schemars(with = "Vec<vike_errors::KeptError>"))]
    pub not_modelled: Vec<vike_errors::KeptError>,
}

/// The whole typed answer of a summarized `RunWalkforwardProfile` — a FULL mirror of
/// `vike_analytics::walkforward::WalkforwardResults`, plus the cost stamp: every step's own
/// [`TradingResults`], the walk's `overall` ones (its data warnings, funding and strategy file
/// among them), the stitched curve and the profitable step share. A type of its own because the
/// results also cross as JSON TEXT without the stamp (the plain `RunWalkforwardProfile`).
///
/// ⚠ **Its shape is backtesthub protocol 9's** ([`crate::proto::PROTO_VERSION`]): the four numbers
/// of protocol 8 (`out_of_sample_return`, `out_of_sample_sharpe`, `out_of_sample_equity_curve`,
/// `walkforward_consistency`) and the top-level `data_warnings`, `funding_paid`, `strategy_file` and
/// `strategy_sha256` are gone, which an old peer cannot decode, so the two refuse each other at the
/// handshake. A [`TradingResults`] holding an infinite extended metric decodes: those fields carry
/// the null-as-infinity pair.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct WalkforwardResultsWire {
    /// Every out-of-sample step, in split order: the results' own steps, whose serde is this wire's.
    pub steps: Vec<WalkforwardResultsStep>,
    /// The whole walk's results over the stitched curve.
    pub overall: TradingResults,
    /// The stitched out-of-sample equity curve across all steps. One column in a msgpack body
    /// ([`crate::msgpack_body`]).
    #[serde(with = "crate::msgpack_body::f64_column")]
    #[cfg_attr(feature = "ws-schema", schemars(with = "Vec<f64>"))]
    pub equity_curve: Vec<f64>,
    /// Each stitched sample's timestamp (epoch ms), aligned to [`Self::equity_curve`]
    /// (`WalkforwardResults::equity_timestamp`). ⚠ IN MEMORY ONLY, never on the wire, as there: the whole answer is
    /// one frame, and the process that ran the walk thins these into its summary
    /// ([`crate::summary::WalkforwardSummaryWire::of`]).
    #[serde(skip)]
    pub equity_timestamp: Vec<i64>,
    /// The share of steps profitable out of sample (the `overfit_verdict` input).
    pub profitable_step_share: f64,
    /// The currency the walk's money is in WHEN IT IS NOT THE DOLLAR
    /// (`WalkforwardResults::account_currency`): the equity curve is then an amount of it. Absent for
    /// the dollar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_currency: Option<String>,
    /// Which engine made every step WHEN IT IS NOT AN EVENT RUN (`WalkforwardResults::engine`): a walk of the
    /// vectorized kernel is labelled on every view of it. Its number in a binary body; absent for an event walk and
    /// from an older server's frame, which reads as one.
    #[serde(default, skip_serializing_if = "RunEngine::is_events")]
    pub engine: RunEngine,
    /// **What this walk's windows were costed under, and — when they SEARCHED — what chose each
    /// winner.** See [`CostModelStampWire`]. The profile walk counts no fills per window, so its realised
    /// mix reads 0 and its `not_modelled` says so (`vike_studio_core::cost_model`'s
    /// `NoteStudioCostModel::WalkforwardFillMix`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_model: Option<CostModelStampWire>,
}

#[path = "wire_studio_tests.rs"]
#[cfg(test)]
mod wire_studio_tests;
