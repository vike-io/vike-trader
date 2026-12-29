//! The margin call's GATHER over the vike `Account`: [`check_margin_call_priced`] prices every position into a
//! `vike_risk::margin_call::MarginPosition` row, folds the cross pool's maintenance with the account's own fold
//! (`Account::margin_in_use_priced`) and asks THE rule, `vike_risk::margin_call::check_margin_call` (LEAN
//! `DefaultMarginCallModel` semantics; its module doc is the twin and the verdict's contract). The verdict types,
//! `MarginCall` and `LiquidationIntent`, are `vike_risk::margin_call`'s (decision 0322).

use crate::account::Account;
use vike_model::MarginCallConfig;
use vike_risk::margin_call::{MarginCall, MarginPosition, check_margin_call};

/// One sweep of the scope-parameterized liquidation law over the account, priced by the
/// caller's `price_of` (`vike_risk::liquidation` — ONE law, the pool is the parameter).
///
/// The account's positions are partitioned by [`vike_model::MarginMode`]
/// (`vike_risk::liquidation::partition_pools`):
/// - **Cross** positions (the default) share ONE pool: the LEAN `DefaultMarginCallModel`
///   workflow — losers first, excess only, stop when healthy. A cross-only account is
///   BYTE-IDENTICAL to the unpartitioned sweep (`cross_only_verdicts_byte_identical_to_legacy`).
/// - **Isolated** positions each form their OWN pool (`isolated_margin` wallet + own uPnL);
///   a breach (zero buffer — no LEAN grace line on a walled-off wallet) closes THAT position
///   only, full size, and can never drag the cross pool: its wallet AND uPnL are subtracted
///   from the cross pool's equity. An isolated position with no reported wallet, or no mark,
///   is unpriceable → skipped (the LEAN skip). Isolated pools have no Warning arm.
/// - **Cash** positions never liquidate (fully funded — the pool that structurally cannot
///   breach); their value backs the cross pool only at the rate the venue pledges it
///   (`Account::collateral_excluded_priced` takes the rest out of `equity`; a holding no pass stated a rate for is
///   not pledged, except under `unstated_whole`, a restart window on a venue whose pass states rates, when it counts
///   whole: the owner's word of 2026-12-28; a `Delta` book keeps it whole).
///
/// MAINTENANCE RATE — one source: `config.maintenance_margin_requirement` (the operator config) prices every
/// pool. A per-symbol venue-reported rate would take precedence when present, but no venue
/// adapter parses one today — see the precedence note on `vike_risk::liquidation::pool_breached`.
///
/// PRICE BASIS — the valuation price is the parameter (`price_of(key, entry)`; `None` =
/// unpriceable → the LEAN skip everywhere a mark-less position was skipped before). EVERY price
/// read in the sweep goes through `price_of` — the cross margin-used fold, each pool's unrealized
/// PnL, the isolated maintenance line, and the cross candidates — so a single price basis judges
/// numerator and denominator alike. The LIVE watchdog passes the resolver closure, so margin-used
/// shares the price basis of the resolver-priced `equity` it is compared against; a caller with no
/// price board (tests, offline tools) passes the account's marks,
/// `|(instrument, _side), _p| account.mark_of(*instrument)`.
///
/// THE GATHER: one [`MarginPosition`] row per position in insertion order (a flat one unpriced), then
/// `vike_risk::margin_call::check_margin_call` judges the rows. `price_of` is pure, so pricing a position once here
/// instead of once per arm gives the values each arm priced before.
pub fn check_margin_call_priced(
    account: &Account,
    equity: f64,
    config: &MarginCallConfig,
    unstated_whole: bool,
    price_of: impl Fn(&crate::account::PositionKey, &crate::account::PositionEntry) -> Option<f64>,
) -> MarginCall {
    // Cross-pool maintenance = Σ over open CROSS positions |size|·px·mult·mm_request (unpriceable →
    // 0). The fold is shared with the gate/snapshot (`Account::margin_in_use_priced`), but the
    // RATE is MAINTENANCE margin (`config.maintenance_margin_requirement`) by design: the watchdog judges health on
    // maintenance, not the admitting gate's initial margin. Isolated/Cash return None → excluded.
    let margin_used = account.margin_in_use_priced(&price_of, |_k, p| {
        p.margin_mode.is_cross().then_some(config.maintenance_margin_requirement)
    });
    let rows: Vec<MarginPosition> = account
        .positions
        .iter()
        .map(|(key, p)| {
            let (instrument, side) = key;
            let s = instrument.symbol;
            // Priced through the ONE `price_of` basis; unpriceable → 0.0 uPnL, the exact
            // silent-zero `unrealized_of_key` gives an unmarked position.
            let price = if p.size == 0.0 { None } else { price_of(key, p) };
            let unrealized_pnl = price
                .map(|px| account.unrealized_at_key(s, p.size, p.average_price, px))
                .unwrap_or(0.0);
            let (maintenance, unit) = match (p.margin_mode, price) {
                (vike_model::MarginMode::Isolated, Some(px)) => (
                    account.contract_value_of_key(s).maintenance_margin(
                        px,
                        p.size,
                        1.0,
                        config.maintenance_margin_requirement,
                    ),
                    0.0,
                ),
                // The plan prices one unit as `unit · maint_rate`: one unit's gross notional at the mark,
                // `px · u` on a linear contract (the `mark · mult` it always multiplied, bit for bit) and
                // the face `u` on an INVERSE one, worth that whatever the price (decision 0170).
                (vike_model::MarginMode::Cross, Some(px)) => {
                    (0.0, account.contract_value_of_key(s).gross_notional(1.0, px))
                }
                _ => (0.0, 0.0),
            };
            MarginPosition {
                venue: instrument.venue,
                symbol: instrument.symbol,
                position_side: *side,
                margin_mode: p.margin_mode,
                size: p.size,
                isolated_margin: p.isolated_margin,
                price,
                unrealized_pnl,
                maintenance,
                unit,
            }
        })
        .collect();
    // The cross pool leaves out the part of each `Cash` holding the venue does not pledge (`0.0` on a `Delta` book).
    let pool = equity - account.collateral_excluded_priced(&price_of, unstated_whole);
    check_margin_call(&rows, pool, margin_used, config)
}

#[path = "margin_call_tests.rs"]
#[cfg(test)]
mod margin_call_tests;
