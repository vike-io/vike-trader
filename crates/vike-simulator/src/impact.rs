//! impact — the rule for how much of the opt-in **market-impact slippage model** each fill lane is
//! missing. The tick lane's market context, [`vike_fills::market_impact::ImpactModelTickWindow`], is
//! vike-fills' since 2026-12-13, so the paper book's quote fills read the same window.
//!
//! The model itself — [`vike_fills::market_impact::ImpactModel`], the Almgren et al. (2005)
//! [`vike_fills::market_impact::ImpactModelAlmgrenChriss`], its constants, its units and its
//! bar-window market context — lives ONE layer down in `vike_fills::market_impact` (moved
//! unchanged to vike-analytics on 2026-11-17, book FORWARD-IMPROVE, and on to vike-fills beside the
//! fill price on 2026-11-18), so the paper book (`vike_paper`) charges the very
//! model this engine charges and a calibration reads it exactly. What stays here is the engine's: the
//! LANES.
//!
//! The frozen cost model applies one FLAT adverse move per fill
//! ([`vike_fills::broker_sim::adverse_fill_price`]): a 5bp `slippage` costs the same whether the
//! order is 1 share or 10% of the day's volume. That is wrong in the direction that flatters a
//! backtest — size is exactly what a real book charges for.
//!
//! ## ONE model, three lanes, two answers
//!
//! This module shipped bar-mode-only, on the claim that "where L2 depth is RECORDED, vike already
//! does better than any model". That claim is HALF true, and the half it gets wrong is the reason
//! this module now reaches the replay lanes. What the L2 walk supplies is the TEMPORARY
//! concession — the ladder a taker eats for demanding liquidity NOW — measured off real displayed
//! depth, which no model can beat. What it supplies is NOTHING of the PERMANENT footprint,
//! because a replayed book is a RECORDING: it was written by a market that never saw our order,
//! so the next snapshot, every subsequent mark and our eventual exit are all priced as though we
//! had not traded. That error is one-directional (always in the strategy's favour) and it scales
//! with size — the same shape as the error [`vike_fills::fill_model::FillModelL2Book`] itself was
//! built to remove, one term further out.
//!
//! So the lane does not choose a MODEL, it chooses which TERMS it is still missing
//! ([`ImpactTerms`], by the lane the wire-in site [`crate::OrderBrokerSimulator::slippage_for`] names to
//! the one per-fill law, `vike_fills::market_impact::fill_slippage`, which the paper book's fills call too):
//!
//! | lane | what its price law already charges for size | terms charged here |
//! |---|---|---|
//! | bar (`FillModelKind::Bar`) | nothing — one OHLC price plus a flat haircut | [`ImpactTerms::Both`] |
//! | tick (`FillModelKind::Tick`) | nothing — buy@ask / sell@bid fills ANY size at the top of book | [`ImpactTerms::Both`] |
//! | L2 (`FillModelKind::L2Book`, book present) | the temporary term, from the real ladder | [`ImpactTerms::PermanentOnly`] |
//! | L2 with no book (the documented degrade to the tick tier) | nothing | [`ImpactTerms::Both`] |
//!
//! There is deliberately no second model and no second coefficient set: the paper identifies the
//! two terms SEPARATELY, so asking this one model for its permanent half is reading it, not
//! forking it. Two cost models that can disagree is the failure the root `CLAUDE.md` has a whole
//! convention against.
//!
//! ## The maker exemption is a property of the LANE, not of `OrderKind`
//!
//! Impact is the cost of DEMANDING liquidity, so a fill that supplied it is exempt. Reading that
//! off the engine's `is_maker` flag alone was correct on the one lane this module used to reach
//! and is FALSE on both of the lanes it now reaches, because that flag is not a statement about
//! aggressiveness at all — `crates/vike-simulator/src/engine.rs`'s `dispatch_fill` sets it from
//! the order KIND and says so in its own comment ("a MARKETABLE limit books as a maker fill"),
//! which it does because the FEE side needs it that way. What a `Limit` fill is actually priced
//! at differs per lane:
//!
//! | lane | what a `Limit` fill is priced at | supplied liquidity? |
//! |---|---|---|
//! | bar (`FillModelKind::Bar`) | `vike_model::order_fill_price`'s `Limit` arm: `price.min(bar.open)` for a buy — at-or-better than the limit, reached because the market came DOWN to a resting order | YES → exempt |
//! | tick (`FillModelKind::Tick`) | `vike_fills::fill_model::FillModelTick` fills a buy limit ONLY when `ask <= price`, AT THE ASK, for ANY size: it crossed the spread and took the touch | NO → charged |
//! | L2 (`FillModelKind::L2Book`, book present) | `vike_marketdata::book_taker_price` capped at the limit — a WALK down real resting levels for the order's own size | NO → charged |
//!
//! So the law exempts a maker on the BAR lane only (`vike_fills::market_impact::ImpactLane::Bar`),
//! and the two replay lanes charge every fill. That is not a widening for its own sake: leaving the
//! `OrderKind` exemption in place on those lanes made the whole charge AVOIDABLE — spell a taker as
//! a marketable limit one tick through the touch and it fills at the same price for the same size
//! and pays nothing, which is the free lunch this module exists to remove, wearing a different
//! order kind.
//!
//! ⚠ **A crossing limit's charge is HELD AT ITS LIMIT** (owner, 2026-12-21: impact never pushes a
//! limit's fill past its limit price). A buy limit at 103 that filled at the ask of 102 has `1/102`
//! of headroom, just under 1%, and an estimate larger than that used to report a fill above 103, a
//! price no venue would have given. Now it pays the estimate up to 103 and no further; a market
//! order of the same size, which no limit bounds, pays the whole estimate. The accepted cost: the
//! charge SATURATES at the limit for the largest crossing limits, the honest reading being that the
//! order would not have filled THAT SIZE at that price at all — a fill-SIZE consequence no price
//! law here can express. The flat fraction is never refunded: a fill it alone puts past the limit
//! pays it. The extreme tail of an unbounded fill is still counted
//! ([`crate::OrderBrokerSimulator::slippage_saturations`]).
//!
//! ⚠ **What is still missing on the maker side is not a price effect at all**, and it is
//! deliberately not built here. Our resting order is not in the replayed book, so the level it
//! joins is shallower on the tape than it would really have been, and a recorded sweep that
//! `crates/vike-fills/src/queue_model.rs`'s `queue_gate` treats as a strict cross (fill in
//! full) would in reality have stopped INSIDE our order. That is a fill-SIZE law and it belongs to
//! [`vike_fills::queue_model`], beside the rest of the queue arithmetic — putting it here would be the
//! second-model failure this module just argued against.
//!
//! OPT-IN: activated by `StrategyEngineConfig::impact = Some(model)`. `None` (the default) leaves the
//! fill path byte-identical — the wire-in site ([`crate::OrderBrokerSimulator::slippage_for`]) returns the
//! flat `slippage` field unchanged, with no arithmetic performed on it, so every parity and
//! golden fixture (r1/r3/r4/r7_gate/engine_kernel_parity/properties_fills) is untouched.
//!
//! ⚠ **On the tick lane the period is one TRADE PRINT, and that is a far smaller unit than a
//! bar** — [`vike_fills::market_impact::ImpactModelTickWindow`] measures `sigma` over consecutive
//! print-to-print returns and `average_volume` as the mean printed size. Both move with the measurement period in opposite
//! directions (`sigma` falls as the period shortens, `qty/avg_volume` rises), so a context
//! measured per PRINT rather than per DAY inflates the published estimate by a large multiple —
//! at the paper's own exponents, of order `N^(alpha - 1/2)` for `N` prints in a day, i.e. tens.
//! The estimate can then exceed 1.0 and SATURATE
//! ([`crate::OrderBrokerSimulator::slippage_saturations`] is the counter that says so).
//!
//! ⚠ **`exec_time` is NOT the knob that answers this, and a previous revision of this paragraph
//! said it was.** `exec_time` scales the TEMPORARY term ONLY: it cancels out of the permanent
//! term exactly (`nu * exec_time == qty / average_volume`), which is the paper's own
//! horizon-independence and is pinned three times
//! ([`vike_fills::market_impact::ImpactModelAlmgrenChriss::exec_time`]'s own doc,
//! `execution_time_scales_only_the_temporary_term`, `permanent_impact_does_not_move_with_the_horizon`).
//! So on the L2 lane — which charges [`ImpactTerms::PermanentOnly`] and nothing else — `exec_time`
//! is PROVABLY INERT, and on the tick lane it moves only the smaller of the two addends at a high
//! participation rate. **The knob that does move it, on every lane, is the coefficient pair**
//! `gamma` and `eta` (settable in a strategy's stated slippage table, the `market_impact` model of
//! `vike_model::ProfileEngineSlippage`).

#[cfg(doc)]
use vike_fills::market_impact::ImpactTerms;

// The bar window's measurement (`ImpactModelMarketStatistics`, `window_stats`, `window_stats_before`
// and the `measure_series` both windows fold through) moved, unchanged, to vike-analytics on
// 2026-11-16 (book W26) and on to `crates/vike-fills/src/market_impact.rs` on 2026-11-18; the tick
// window followed it there on 2026-12-13.
