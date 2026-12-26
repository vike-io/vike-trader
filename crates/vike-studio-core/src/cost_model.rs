//! **What a Studio run's cost stamp declares beyond the profile it ran**: the terms a slice cannot
//! price ([`NOT_MODELLED`], each a [`NoteStudioCostModel`] with its catalog id) and the fills it realised
//! ([`FillMix`]).
//!
//! Ruling: `docs/decisions/0063-the-studio-optimizer-derives-its-cost-model-and-declares-what-it-cannot.md`.
//!
//! WHAT a run is costed under is not decided here: a Studio run is a profile run
//! (`crate::studio_profile::slice_profile_text` writes it), and its commission and slippage are the
//! strategy's params, else what the strategy states (the owner's ruling of 2026-11-18), else, for the
//! commission, the venue's table by each symbol's kept row, else none (the owner's law of 2026-12-25). The
//! backtesthub's `to_wire_cost_model` reads the stamp off that profile with the harness's own
//! `vike_backtest::run::costs::run_costs` and `vike_backtest::run::KeptRows::commissions`, so there is one cost
//! resolution in the workspace, the harness's.
//!
//! # What deriving buys on day one, stated rather than oversold
//!
//! The engine classifies a fill as maker or taker by the order KIND, not crossing aggressiveness,
//! and every strategy `crate::templates` ships is a market order, so the shipped population realises
//! a 100% taker mix: what a commission buys TODAY is its taker side, not maker/taker
//! discrimination. [`FillMix`] is what makes that visible to the person reading
//! a report rather than only to a reader of this module.

use vike_analytics::TradingRecord;

vike_errors::error_enum! {
    /// **One line of a cost stamp's `not_modelled`**, with its catalog id (decision 0319): a term `0063` ruled on
    /// that the run did not price ([`NOT_MODELLED`]), or what a walk-forward's stamp does not measure
    /// ([`Self::WalkforwardFillMix`]). Each template is the stamp's words, the one place they are written; the stamp
    /// carries them as text until the backtest plane carries ids (the typed-plane spec's P5).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum NoteStudioCostModel with ids NoteStudioCostModelId {
        /// `0063`'s declared residual: the market-impact coefficients are a calibration.
        Impact => "studio.cost.not_modelled.impact":
            "impact — the market_impact slippage model's coefficients are a CALIBRATION, not a venue \
             fact; nothing in a slice implies them, so a strategy that states the model without them runs \
             the published pair. (0047 measured this arm and it did NOT reorder its grid, even at 5,000x.)",
        /// `0063`'s declared residual: the `[risk]` budget is an operator's.
        Risk => "studio.cost.not_modelled.risk":
            "risk — the [risk] budget is an operator's, not a property of the data, and its gate REFUSES \
             orders outright: admissibility, which is strictly stronger than re-weighting",
        /// `0063`'s declared residual: the binary-outcome winners map never crosses the wire.
        Resolution => "studio.cost.not_modelled.resolution":
            "resolution — the binary-outcome winners map is a server-side path or a hand-written table, \
             and a path must not cross this wire",
        /// `0063`'s DTO omission: the instrument grid is server-side and no boolean reaches it.
        SnapToProperties => "studio.cost.not_modelled.snap_to_properties":
            "snap_to_properties (DTO omission, not a residual) — the PIT instrument grid is server-side \
             already and a boolean would reach it, but none is built: fills are NOT quantized to tick/step \
             and an opening fill below min_qty/min_notional is NOT dropped, so small-size candidates keep \
             trades a real grid would delete",
        /// The line a walk-forward stamp adds to [`NOT_MODELLED`]: its [`FillMix`] measures nothing.
        WalkforwardFillMix => "studio.cost.not_modelled.walkforward_fill_mix":
            "fill mix (walk-forward) — the profile walk-forward counts \
             no fills per out-of-sample window, so this stamp's maker_fills, taker_fills and commissions_paid are \
             0 and measure nothing; the commissions ARE charged and are in the equity curve",
    }
}

/// **Every term `0063` ruled on that this run did NOT price** — carried INTO the result rather than
/// left in the record, because a statement that says only what IS modelled invites a reader to
/// infer that nothing else exists.
///
/// ⚠ **Two CLASSES, and the entries say which, because the difference is what a reader would do
/// about it.** The first three are `0063`'s DECLARED RESIDUALS: they can flip a winner and nothing
/// in a slice implies them, so no amount of wire surface fixes them. The last is a DTO OMISSION —
/// `0063` ruled the information is server-side already and a boolean would reach it, and that
/// boolean is NOT BUILT HERE. When the boolean ships, its row LEAVES this list. `attach_funding`'s
/// row left on 2026-11-08: a slice is charged its stored funding when its request turns it on
/// (`attach_funding`, OFF when absent since 2026-11-21).
///
/// ⚠ This is deliberately not a list of everything the run sections can express: the authority
/// for that surface is the section structs' field sets (`ProfileExchange` and its siblings), gated by
/// `crates/vike-backtest/tests/engine_cfg_reaches_the_engine.rs`, and a Studio slice leaves every one
/// of them at the profile default. These are named because `0063` RULED on them one at a time.
pub const NOT_MODELLED: [NoteStudioCostModel; 4] = [
    NoteStudioCostModel::Impact,
    NoteStudioCostModel::Risk,
    NoteStudioCostModel::Resolution,
    NoteStudioCostModel::SnapToProperties,
];

/// The REALISED maker/taker mix and the commission a run actually paid, accumulated off the
/// `TradingRecord`s a run produced.
///
/// ⚠ **`0063` calls this the highest-value field in the stamp**: a schedule that never touched its
/// maker side and one that mattered look identical without it.
///
/// It sums the ENGINE's own counters (`TradingRecordSimulator::maker_fills` / `taker_fills` and
/// `TradingRecord::commissions_paid`), never a re-derivation — `0063`'s "computed, never restated" constraint applied one
/// type down.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FillMix {
    /// Fills the engine booked as MAKER.
    pub maker_fills: u64,
    /// Fills the engine booked as TAKER.
    pub taker_fills: u64,
    /// Total commission charged (signed — a rebate-bearing schedule contributes negative terms).
    pub commissions_paid: f64,
}

impl FillMix {
    /// Fold one run's counters in — once per sweep point, so the mix describes every run the
    /// answer reports.
    pub fn add(&mut self, result: &TradingRecord) {
        // Every run a sweep folds is the simulator's, so a record without its counters adds none.
        if let Some(simulator) = result.simulator() {
            self.maker_fills += simulator.maker_fills;
            self.taker_fills += simulator.taker_fills;
        }
        self.commissions_paid += result.commissions_paid;
    }

    /// This run's counters as a fresh mix — the single-run spelling of [`Self::add`].
    pub fn of(result: &TradingRecord) -> Self {
        let mut mix = FillMix::default();
        mix.add(result);
        mix
    }
}

#[path = "cost_model_tests.rs"]
#[cfg(test)]
mod cost_model_tests;
