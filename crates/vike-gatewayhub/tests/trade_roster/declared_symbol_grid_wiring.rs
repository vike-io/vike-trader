//! `vike_model::RiskLimits::grid_by_symbol` had NO producer in production — every mount left it
//! empty, so the per-symbol PRICE/SIZE GRID the `RiskGate` consults on every `check` could only
//! ever be populated by a unit test. `vike_tradehub_core::make_engine_with_legs` is that producer; this
//! file pins its two ends through the REAL public entry points.
//!
//! Both scenarios run over an EMPTY credentials map (`HashMap::new()`) and a `paper` account row,
//! so the venue runs the paper simulator — no network, no creds, CI-safe (decision 0156: an account
//! with no usable key set does not run at all) — which is also the condition under which the
//! acceptance property is most interesting: the wiring must be inert.
//!
//! What is deliberately NOT here: a LIVE start, which is what POPULATES the map. The gatewayhub's rows from the datahub
//! are pinned over a planted venue in `crates/vike-gatewayhub/src/trade/adapters/contract_tests/leg_grids.rs`, which
//! also pins that the door's row replaces a leg row a lent venue's bridge read itself (hyperliquid's `meta`); cTrader's
//! (the `vike_model::GridSource::InHand` arm the door does not replace) needs live credentials and a live handshake, so
//! this file cannot drive its fill through the real mount.
//! cTrader's per-leg answer is pinned offline in its bridge instead
//! (`crates/bridges/ctrader/src/adapter_contract_tests.rs`'s
//! `a_live_handshake_is_the_demo_tiers_live_outcome`), and the composition the fold performs on
//! whatever a mount hands back is pinned against the pure
//! `symbol_grid::declared_symbol_grids` in
//! `crates/vike-tradehub-core/src/symbol_grid.rs`'s own `#[cfg(test)]` module — including
//! `a_two_symbol_mount_judges_each_leg_on_its_own_lot`, the end-to-end
//! grid → `RiskGate` → verdict proof — exactly the same network-free-CI split
//! `risk_profile_wiring.rs` documents for `merge_operator_budget`.
//!
//! Moved from `crates/vike-tradehub-core/tests/` when the venue-adapter contract finished
//! (docs/decisions/0096): it drives `vike-tradehub-core`'s public fold with real venue ids, which only a
//! crate holding the registry can — `vike-tradehub` since the 2026-09-29 amendment. `vike-tradehub-core`'s
//! registry carried ibkr, fxcm and polymarket `FeatureAbsent` in every build and these assertions were written against
//! that, so they take the table that says the same (`support/optional_venues_absent.rs`); each venue's feature-on half is its own
//! `crates/vike-gatewayhub/tests/trade_roster/ibkr_adapter.rs`, `crates/vike-gatewayhub/tests/trade_roster/fxcm_adapter.rs` or
//! `crates/vike-gatewayhub/tests/trade_roster/polymarket_adapter.rs`. It is a member of the `trade_roster`
//! binary (`main.rs`).

use std::collections::{HashMap, HashSet};

use crate::optional_venues_absent::REGISTRY;
use vike_model::AccountTier;
use vike_model::accounts::account_keys::AccountLabel;

const VENUE: &str = "binance";
const SYMBOL: &str = "BTCUSDT";

/// ONE active `paper` row for [`VENUE`]'s DEFAULT account: the account runs the paper simulator
/// offline. Since decision 0156 an account with no usable key set does not run at all, so a
/// `paper` row is the one network-free way to mount a real venue id.
fn paper_account() -> vike_tradehub_core::AdapterPolicy {
    vike_tradehub_core::AdapterPolicy::default().with_account(
        VENUE,
        &AccountLabel::Default,
        AccountTier::Paper,
    )
}

/// A DELEGATION-DRIFT guard, and nothing more — said plainly, because an earlier draft of this
/// comment claimed otherwise.
///
/// ⚠ **This test cannot fail today, and that is a property of the code rather than of the test.**
/// `vike_tradehub_core::make_engine` is a one-line delegation to `make_engine_with_legs(env, venue, symbol,
/// &[])`, so both halves of the equality below run the IDENTICAL body: there is no second
/// implementation for them to disagree about. The earlier doc claimed it would catch "a delegation
/// that reordered the fold against `merge_operator_budget`, or that armed a default only on one
/// path", which describes a two-implementation world this crate deliberately does not have.
///
/// It is kept because that world is one refactor away: the moment somebody re-implements
/// `make_engine` independently — to skip the leg machinery on the hot single-symbol path, say —
/// this becomes the assertion that the two entry points still agree, over the WHOLE `RiskLimits`
/// rather than just `grid_by_symbol`. The real single-symbol acceptance condition is proved by
/// `an_empty_declaration_never_touches_the_venue`, which panics on any venue lookup, and by
/// `the_engine_symbol_is_never_re_gridded`.
#[test]
fn the_single_symbol_entry_point_is_the_no_legs_case_of_the_multi_symbol_one() {
    let (tx, _rx) = vike_execution::event_channel(16);
    let vars: HashMap<String, String> = HashMap::new();

    // A `paper` account: both entry points reach the same assembly, which is the delegation this
    // guards.
    let policy = paper_account();

    let mut live_a = HashSet::new();
    let rig = crate::local::rig(REGISTRY, &vars, Some(&policy));
    let mut env = rig.env(&tx, &mut live_a);
    env.policy = Some(&policy);
    let (plain, _) = vike_tradehub_core::make_engine(&mut env, VENUE, SYMBOL)
        .expect("a paper mount must never refuse to start");

    let mut live_b = HashSet::new();
    let rig = crate::local::rig(REGISTRY, &vars, Some(&policy));
    let mut env = rig.env(&tx, &mut live_b);
    env.policy = Some(&policy);
    let (with_legs, _) = vike_tradehub_core::make_engine_with_legs(&mut env, VENUE, SYMBOL, &[])
        .expect("a paper mount must never refuse to start");

    assert!(!plain.gate.limits.symbol_rows.holds_grids(), "no legs ⇒ no per-symbol grid");
    assert_eq!(
        *plain.gate.limits, *with_legs.gate.limits,
        "make_engine must be exactly make_engine_with_legs over an empty leg list"
    );
    assert_eq!(live_a, live_b, "…and must reach the same live/paper verdict");
}

/// A PAPER mount that DECLARES a leg on a venue whose arm cannot grid one still starts, still mounts,
/// and carries an EMPTY map — the degrade is inert and never a fabricated grid. (A LIVE start of such
/// a venue gets the leg's row from the gatewayhub, and REFUSES in words when there is none:
/// `crates/vike-gatewayhub/src/trade/adapters/contract_tests/leg_grids.rs`.)
///
/// binance is a `vike_model::GridSource::PerSymbolFetch` venue (its arm grids no leg; a LIVE start's
/// leg rows are the gatewayhub's, from the datahub — see `vike_tradehub_core::symbol_grid`'s module
/// doc), and with no credentials it mounts paper, which no start of the gatewayhub reaches.
/// ⚠ The leg is therefore NOT warned about and there are no mount scalars to fall back to — an
/// earlier draft of this comment claimed both, and neither happens in THIS scenario. A paper mount
/// fetched nothing, so `limits` is `RiskLimits::new()`'s all-`None` grid, `carries_a_venue_grid`
/// returns false, and `warn_ungridded_legs` returns before emitting anything — exactly as its own
/// doc says it must ("a warning would be pure noise on the most common mount in the tree"). The
/// warning path is worth pinning where `carries_a_venue_grid` is TRUE, which is a unit test beside
/// that function, not here. What this test proves is narrower and still worth proving: a mount that
/// declares a leg its arm cannot grid STARTS, and files no row.
///
/// NON-VACUOUS in the direction that can actually regress: it asserts the map is EMPTY rather than
/// merely "not panicking", so an implementation that fabricated a row from
/// `SymbolProperties::default()` — an all-`None` `SymbolGrid`, invisible to `grid_for` but a lie to
/// the operator and to `warn_ungridded_legs` — fails. It also asserts the paper mount SUCCEEDS, so
/// refusing a paper leg it cannot grid would have to be a deliberate, reviewed change here.
#[test]
fn a_declared_leg_an_arm_cannot_grid_leaves_the_start_inert_and_started() {
    let (tx, _rx) = vike_execution::event_channel(16);
    let vars: HashMap<String, String> = HashMap::new();
    let mut live = HashSet::new();
    let legs = vec!["ETHUSDT".to_string()];

    let policy = paper_account();
    let rig = crate::local::rig(REGISTRY, &vars, Some(&policy));
    let mut env = rig.env(&tx, &mut live);
    env.policy = Some(&policy);
    let (engine, recon) = vike_tradehub_core::make_engine_with_legs(&mut env, VENUE, SYMBOL, &legs)
        .expect("a declared leg must never stop a mount from starting");

    assert!(recon.is_none(), "a paper account ⇒ no reconcile handle");
    assert!(live.is_empty(), "a paper account ⇒ venue not marked live");
    assert!(
        !engine.gate.limits.symbol_rows.holds_grids(),
        "an arm that cannot resolve a leg's grid must declare NOTHING for it, not a zeroed row"
    );
    assert_eq!(
        vike_gatewayhub::trade::adapters::symbol_grid::declared_grid_source(REGISTRY, VENUE),
        vike_model::GridSource::PerSymbolFetch,
        "…and binance's arm grids no leg of its own"
    );
}
