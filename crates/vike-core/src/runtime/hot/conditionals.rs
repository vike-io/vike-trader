//! HOT: the closed bar's conditional gate (`fire_conditionals_on_bar`: one test of the rare word on every bar of a
//! usual run). The armed walk, the stops a quote judges, the tick, paper and mark triggers and the fired order's
//! submit: `crates/vike-core/src/runtime/cold/conditionals.rs`.

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// Check the ConditionalArms against a closed bar and submit each fired order (a MARKET, or the LIMIT its kind
    /// releases: `fired_request`) through the ONE live path (mint → RiskGate → client) — oracle semantics:
    /// only the FIRE crosses the gate; a veto surfaces as OrderDenied. With the bar's QUOTE SIDES a
    /// sell arm is judged on the bid's path and a buy arm on the ask's (owner, 2026-11-15/16), else on
    /// the bar itself ([`crate::emulator::ConditionalArms::check_bar`]). The gate is one read in both moment folds,
    /// which the compiler keeps in line unforced (F0 2026-12-08: no row moved without a mark); the armed walk is out of
    /// line.
    ///
    /// How often: every closed bar of a usual run (one test of the rare word); the armed walk behind it only while a
    /// conditional is armed.
    pub(crate) fn fire_conditionals_on_bar(
        &mut self,
        key: vike_model::InstrumentKey,
        bar: &Bar,
        sides: Option<&vike_marketdata::BarSides>,
    ) {
        if self.rare & RARE_EMULATED_ARMS != 0 {
            self.fire_armed_conditionals_on_bar(key, bar, sides);
        }
    }
}
