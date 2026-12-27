//! Per-symbol PRICE/SIZE GRID wiring — the mount-side producer for
//! the grid rows of `vike_model::RiskLimits::symbol_rows`.
//!
//! **The defect.** A live mount ([`crate::make_engine_with_legs`]) builds its `RiskGate` with
//! `vike_model::RiskLimits::from_properties(&f)` from ONE symbol's `SymbolProperties`, and
//! `vike_risk::RiskGate::check` rounds EVERY order onto those scalars. With a second symbol, a
//! coarse mount lot destroys a valid finer-grid order (`vike_model::round_to(0.5, Some(1.0))` is
//! `0.0`) and the gate denies it `"non-positive-size"`, naming nothing of the cause. The gate
//! consults the override via `vike_model::RiskLimits::grid_for` (the tick and lot fall back to the scalars field by
//! field; a floor is the row's own).
//!
//! **Reference semantics: the backtest twin.** `crates/vike-simulator/src/engine/sim_broker/lookups.rs`'s
//! `grid_for` resolves a grid PER SYMBOL through the same
//! `vike_model::RiskLimits::from_properties`; the live side reuses that mapping via
//! `vike_model::SymbolGrid::from_properties` (pinned equal by
//! `a_symbol_grid_matches_the_scalar_builder_field_for_field`). The ONE added semantic: a `None`
//! `SymbolGrid` tick or lot inherits the mount scalar (the residual is
//! `vike_model::SymbolGrid::from_properties`' ⚠); a `None` floor is no floor, never the mount's.
//!
//! ## ⚠ Where a declared leg's row comes from
//!
//! ONE source: the start's `leg_grids` (`VenueAdapterExecutionRunning::leg_grids`), the lookup CLOSURE the fold hands
//! `declared_symbol_grids`; this crate asks no venue and reads no list. The gatewayhub's start fills it:
//! * **A venue whose grids the gatewayhub lends** (`crates/vike-gatewayhub/src/trade/adapters/grid_cells.rs`'s
//!   `lent_venue`) gets each leg's row from the door's facts (the DATAHUB's kept row, the one store of a grid, on
//!   every network: a demo account reads live's rows, decision 0337), recorded in the datahub first when it holds
//!   none, as the mounted symbol's is, in place of any row the bridge read itself (hyperliquid's `meta`); a leg
//!   the venue does not answer refuses the start in words, so it is never rounded on the mounted symbol's grid
//!   (`crates/vike-gatewayhub/src/trade/adapters/bridge_trade/start.rs`'s `declared_leg_grids`). The node's grid
//!   follower moves the leg's row when the datahub records a new one, as it moves the mount's.
//! * **A venue the gatewayhub reads through the account's own facts** (oanda, ig, fxcm, dukascopy, alpaca, ibkr: the
//!   owner's rule of 2026-12-22) gets each leg's row from the DATAHUB's kept row too, and its mounted symbol's where
//!   the arm states none: a row that states no grid is read through the account's facts and recorded first, and a leg
//!   with no answer refuses the start in words (`crates/vike-gatewayhub/src/trade/adapters/grid_start.rs`'s
//!   `kept_grids`).
//! * **An arm that holds its venue's whole table** ([`GridSource::InHand`]: cTrader's session symbol map) hands its
//!   own rows, which stand where the gatewayhub lends no grid.
//! * **A [`GridSource::NoGrid`] arm** states no grid of the mounted symbol either, so a leg inherits nothing.
//! * ⚠ **The rest round a leg on the mounted symbol's scalars, and `warn_ungridded_legs` SAYS so**: an in-hand table
//!   that does not know the leg, and a lane with no facts (a smoke, a tool).
//!
//! The partition over the real registry is `crates/vike-gatewayhub/tests/trade_roster/mount_roster/symbol_grid.rs`'s
//! `every_roster_venue_declares_a_grid_source`; do not list it a second time here.

use vike_marketdata::Symbol;
use vike_model::{GridSource, SymbolGrid, SymbolRows};

/// The per-symbol grid map for the EXTRA symbols a mount declared beyond its own.
///
/// `properties_for` is the mount's OWN lookup, as a closure: this crate must not learn a second way
/// to ask a venue for a grid, and the laziness is observable offline
/// (`an_empty_declaration_never_touches_the_venue`). Rules, each load-bearing:
/// * **An empty `declared` never calls `properties_for` and returns an empty map**: byte-identical
///   for every existing mount (no grid row, `grid_for` returns the scalars, and the
///   field's `skip_serializing_if` keeps it out of `vike_execution::state_hash`).
/// * **A leg naming the MOUNTED symbol gets no row**: the scalars ARE its grid; a row would be a
///   copy that drifts, and a caller listing the primary equals one that does not.
/// * **A failed lookup gets no row, never a zeroed one**: `SymbolProperties::default()` folds to an
///   all-`None` row inheriting every scalar — the wrong answer dressed as resolved. No row leaves
///   the same answer, but `warn_ungridded_legs` then SAYS so.
pub(crate) fn declared_symbol_grids<F>(
    primary: &str,
    declared: &[String],
    properties_for: F,
) -> SymbolRows
where
    F: Fn(&str) -> Option<vike_model::SymbolProperties>,
{
    let mut grids = SymbolRows::default();
    for leg in declared {
        // ⚠ Key by the RAW leg, never a trimmed copy: `vike_core`'s `resolve_intent_key` stamps
        // the raw string onto the `OrderRequest` and `RiskLimits::grid_for` looks it up by that, so
        // a trimmed key is a row the gate never hits. `trim` only rejects an all-whitespace leg.
        if leg.trim().is_empty() || leg == primary {
            continue;
        }
        let key = Symbol::new(leg);
        if grids.grid(key).is_some() {
            continue;
        }
        if let Some(properties) = properties_for(leg) {
            grids.set_grid(key, SymbolGrid::from_properties(&properties));
        }
    }
    grids
}

/// Did a venue grid pre-fetch land in `limits`? With every scalar `None` (paper, a failed
/// pre-fetch, an arm that fetches none) an ungridded leg inherits nothing, so
/// `warn_ungridded_legs` stays silent.
fn carries_a_venue_grid(limits: &vike_model::RiskLimits) -> bool {
    limits.tick_size.is_some()
        || limits.lot_size.is_some()
        || limits.min_qty.is_some()
        || limits.min_notional.is_some()
}

/// The declared legs that got no grid row and are not the mounted symbol, in declaration order. The
/// lookup is by the RAW leg, matching `declared_symbol_grids`' key (a trimmed lookup would misreport
/// gridded legs), but an all-whitespace leg is skipped by the same `trim` test that function uses: it
/// was never going to get a row, so reporting it would be noise.
fn ungridded_legs<'a>(primary: &str, declared: &'a [String], grids: &SymbolRows) -> Vec<&'a str> {
    declared
        .iter()
        .map(|s| s.as_str())
        .filter(|s| !s.trim().is_empty() && *s != primary && grids.grid(Symbol::new(s)).is_none())
        .collect()
}

/// Say, ONCE per mount, that a declared leg is judged on the MOUNTED symbol's grid — the "degraded
/// mount that says so" half of this module's ⚠ rule. The leg still trades, on another instrument's
/// tick/lot/floors. Emitted only when `carries_a_venue_grid`.
pub(crate) fn warn_ungridded_legs(
    venue: &str,
    grid_source: GridSource,
    primary: &str,
    declared: &[String],
    grids: &SymbolRows,
    limits: &vike_model::RiskLimits,
) {
    if declared.is_empty() || !carries_a_venue_grid(limits) {
        return;
    }
    let ungridded = ungridded_legs(primary, declared, grids);
    if ungridded.is_empty() {
        return;
    }
    let why = match grid_source {
        GridSource::InHand => {
            "this venue's resolved instrument table does not know the symbol (misspelled, or not \
             listed)"
        }
        GridSource::PerSymbolFetch => {
            "this venue's arm reads only the mounted symbol's grid, and the gatewayhub gave the leg \
             no row of the datahub's (it lends no grid of this venue, or its lane has no facts: see \
             vike_tradehub_core::symbol_grid's module doc)"
        }
        GridSource::NoGrid => "this venue arm fetches no instrument grid at all",
    };
    tracing::warn!(
        venue,
        mounted = primary,
        legs = ?ungridded,
        "declared leg(s) have NO per-symbol risk grid → they are rounded onto `{primary}`'s tick \
         and lot and judged against its floors, which is the wrong instrument's grid: {why}"
    );
}

#[path = "symbol_grid_tests.rs"]
#[cfg(test)]
mod symbol_grid_tests;

#[path = "symbol_identity_tests.rs"]
#[cfg(test)]
mod symbol_identity_tests;
