//! The fee-schedule, margin-mode and budget tests of `vike-tradehub-core`'s generic fold that drive it with
//! real venue ids. They lived in `crates/vike-tradehub-core/src/commission_schedule_tests.rs`, which keeps the
//! tests that name no venue row, until the venue-adapter contract finished (docs/decisions/0096).

use crate::optional_venues_absent::REGISTRY;

use crate::permissive_grid::assert_permissive_grid;
use vike_tradehub_core::test_support::rig::not_running;

/// ROSTER-PARAMETERIZED inert-default contract — the successor to the six hand-written
/// near-duplicate `*_absent_creds_stays_paper_and_inert` twins (binance/ctrader/alpaca/ig/oanda/
/// ibkr). For EVERY venue in the canonical `vike_model::VENUES` roster, starting with an EMPTY
/// `.env` map and no account holding a field — no API key, agent-wallet private key or OAuth grant
/// anywhere — must
/// yield the byte-identical PAPER engine: NO `ReconcileClient` handle (a paper venue never
/// reconciles); NOT marked live (`live_venues` stays empty); tagged with the venue's static
/// published commission schedule (a paper venue has no recon, so `resolve_commission_schedule` returns
/// `static_default` == `commission_schedule_for(venue)` — the invariant the retired
/// `make_engine_tags_paper_engine_with_resolved_schedule` pinned for binance, now generalized to
/// the whole roster); and a PERMISSIVE RiskGate grid (`from_properties` never ran → every
/// constraint field `None`).
///
/// It also touches NO network: with an empty map every bridge's `VenueAdapter::resolve` declines
/// before its `start` is asked for anything (the registry's own
/// `with_no_credentials_every_contract_row_resolves_and_starts_paper` pins that row by row), and a
/// `FeatureAbsent` row builds nothing.
///
/// `reconcile_enabled` is deliberately `true` here, NOT `false`: the assertions are about ABSENT
/// CREDENTIALS being the live gate, and passing `false` would satisfy the reconcile half through
/// the global reconcile gate instead. With the gate on and an empty `.env`, every bridge's
/// `resolve` still declines first, so no reconcile factory is reached and the test stays offline.
///
/// Iterating the roster is the whole point: a newly-added bridge crate (its id landing in
/// `VENUES`) is AUTOMATICALLY held to this contract with ZERO new test code — the copy-drift
/// surface the six hand-written twins were is gone (the `venues.rs`/`fees.rs` completeness-gate
/// idiom, applied to the start contract). aster is NOT special-cased despite being the one venue
/// whose live tier arms on credential PRESENCE alone: with empty vars it resolves no
/// agent-wallet creds, so the loop is uniform.
/// ibkr, fxcm and polymarket are `FeatureAbsent` in the table this module takes, so the
/// loop reaches each as the generic `FeatureAbsent` row; ibkr's bridge's own no-credential path is
/// `crates/bridges/vike-ibkr/src/adapter/tests.rs`'s, and polymarket's no-key path is
/// `crates/bridges/polymarket/src/adapter_contract_tests.rs`'s
/// `with_no_key_the_start_is_paper_whatever_the_gates_say`.
#[test]
fn all_roster_venues_absent_credentials_stay_paper_and_inert() {
    const SYMBOL: &str = "BTCUSDT";
    let (tx, _rx) = vike_execution::event_channel(16);
    let vars = std::collections::HashMap::new(); // empty .env ⇒ absent creds for every venue
    // ⚠ EVERY roster venue gets an active `live` account row here, deliberately: this test's
    // subject is the OTHER gate — absent credentials — and a default (no-row) policy would satisfy
    // every assertion below at the account table's early return, without any arm's own
    // cred/config check ever running.
    let armed = crate::support::all_armed_policy(vike_model::AccountTier::Live);
    for &venue in vike_model::VENUES {
        let mut live = std::collections::HashSet::new();
        let rig = crate::local::rig(REGISTRY, &vars, Some(&armed));
        let mut env = rig.env(&tx, &mut live);
        env.reconcile_enabled = true;
        env.policy = Some(&armed);
        let stopped = not_running(venue, vike_tradehub_core::make_engine(&mut env, venue, SYMBOL));
        assert!(!stopped.block.runs(), "{venue}: absent creds → {:?} does not run", stopped.block);
        assert_eq!(stopped.tier, Some(vike_model::AccountTier::Live), "{venue}: the row's tier");
        assert!(live.is_empty(), "{venue}: absent creds → venue not marked live");
    }
}

/// **The paper half of the inert contract, over the whole roster**: a `paper` account of EVERY
/// venue runs the paper simulator — NO `ReconcileClient` handle (a paper engine never reconciles), NOT
/// marked live, tagged with its venue's commission table by the symbol's KEPT row, else none (the owner's law of
/// 2026-12-25: no name is read; `resolve_commission_schedule` returns the static schedule with no recon), and a
/// PERMISSIVE RiskGate grid (`from_properties` never ran → every constraint field `None`). Offline: the account table
/// answers `paper` above every bridge.
#[test]
fn every_roster_venues_paper_account_runs_inert_with_its_commission_schedule() {
    const SYMBOL: &str = "BTCUSDT";
    crate::arming_fixtures::hold_start_symbol_kept_rows();
    // The two ends of the law, pinned: binance keeps the pair's row and is charged its table's row; bybit keeps
    // no pair `BTCUSDT` (its perpetual is `BTCUSDT.P`) and is charged none, whatever its table says.
    let tagged = crate::arming_fixtures::kept_row_commission;
    assert_eq!(tagged("binance", SYMBOL), vike_venues::commission_schedule_for("binance"));
    assert_eq!(tagged("bybit", SYMBOL), vike_model::CommissionSchedule::Free);
    assert!(vike_venues::commission_table_charges("bybit"), "premise: bybit's table charges");
    let (tx, _rx) = vike_execution::event_channel(16);
    let vars = std::collections::HashMap::new();
    let paper = crate::support::all_armed_policy(vike_model::AccountTier::Paper);
    for &venue in vike_model::VENUES {
        let mut live = std::collections::HashSet::new();
        let rig = crate::local::rig(REGISTRY, &vars, Some(&paper));
        let mut env = rig.env(&tx, &mut live);
        env.reconcile_enabled = true;
        env.policy = Some(&paper);
        let (engine, recon) = vike_tradehub_core::make_engine(&mut env, venue, SYMBOL)
            .unwrap_or_else(|e| panic!("{venue}: a paper account runs: {e}"));
        assert_eq!(engine.tier, vike_model::AccountTier::Paper, "{venue}");
        assert!(recon.is_none(), "{venue}: a paper engine has no reconcile handle");
        assert!(live.is_empty(), "{venue}: a paper engine is not marked live");
        // The symbol's KEPT row: `BTCUSDT` on ctrader is a crypto CFD's, priced on its free `ctrader-cfd` row.
        assert_eq!(
            engine.commission_schedule,
            Some(tagged(venue, SYMBOL)),
            "{venue}: paper engine tagged with its kept row's commission schedule, else none"
        );
        assert_permissive_grid(venue, &engine.gate.limits);
    }
}

/// THE WIRING GATE for the commission ROW: `make_engine` must key the commission table off the mount's KEPT row,
/// not off the bare venue string and not off the symbol's name.
///
/// The table's class rows are worth nothing unless this call site passes them, and this is the
/// site that fills every `paper_client` fallback arm *and* supplies
/// `resolve_commission_schedule`'s fallback — so starting `BTCUSDT.P` on binance used to charge the
/// SPOT 10/10 on a lane that costs 2/5 (5x the maker commission). Both classes are asserted, so a
/// revert to `commission_schedule_for(venue)` fails on the perpetual while a reading that priced every
/// row as the perpetual fails on the pair; and a symbol with NO kept row is charged none, so a revert to reading
/// the name fails too. The value pins live in `vike_venues::commissions`
/// (`lane_rows_are_pinned`); this only proves the row REACHES the engine.
#[test]
fn make_engine_keys_the_commission_schedule_off_the_symbols_kept_row() {
    crate::arming_fixtures::hold_start_symbol_kept_rows();
    let (tx, _rx) = vike_execution::event_channel(16);
    let vars = std::collections::HashMap::new(); // empty .env, no network
    // Every account a `paper` row: the simulator runs offline (decision 0156 — an account with no
    // usable key set would not run at all).
    let paper = crate::support::all_armed_policy(vike_model::AccountTier::Paper);
    let start_adapter = |venue: &str, symbol: &str| {
        let mut live = std::collections::HashSet::new();
        // The fields `AdapterEnv::new` leaves `None`: no recon client, no properties recorder and no
        // operator risk_profile. This test is about which commission ROW the lane key selects, so every
        // other input stays at its absent default.
        let rig = crate::local::rig(REGISTRY, &vars, Some(&paper));
        let mut env = rig.env(&tx, &mut live);
        env.reconcile_enabled = true;
        env.policy = Some(&paper);
        vike_tradehub_core::make_engine(&mut env, venue, symbol)
            .unwrap_or_else(|e| panic!("{venue}/{symbol}: paper mount must start: {e}"))
            .0
            .commission_schedule
            .expect("make_engine always tags a schedule")
    };
    for venue in ["binance", "aster"] {
        assert_eq!(
            start_adapter(venue, "BTCUSDT.P"),
            vike_venues::commission_schedule_for(&format!("{venue}-perp")),
            "{venue}: a perpetual's row must be tagged with the PERP row's schedule"
        );
        assert_eq!(
            start_adapter(venue, "BTCUSDT"),
            vike_venues::commission_schedule_for(venue),
            "{venue}: a pair's row is the bare (spot) row"
        );
    }
    // binance is the venue whose two rows are actually priced apart — assert the engine really
    // ends up with two DIFFERENT schedules, so a row resolution that silently collapsed
    // (the bare id for every class, a reverted call site) cannot pass this test.
    assert_ne!(
        start_adapter("binance", "BTCUSDT.P"),
        start_adapter("binance", "BTCUSDT"),
        "binance perp and spot mounts must not share a commission schedule"
    );
    // bybit's perpetual `DOGEUSDT.P` and its spot pair `DOGEUSDT` (decision 0290's user names) are priced apart
    // (`bybit-spot`), and each row reaches the engine.
    assert_eq!(start_adapter("bybit", "DOGEUSDT.P"), vike_venues::commission_schedule_for("bybit"));
    assert_eq!(
        start_adapter("bybit", "DOGEUSDT"),
        vike_venues::commission_schedule_for("bybit-spot")
    );
    assert_ne!(start_adapter("bybit", "DOGEUSDT.P"), start_adapter("bybit", "DOGEUSDT"));
    // NO kept row: no commission, whatever the name says (bybit keeps no pair `BTCUSDT`, binance no `ETHUSDT.P`:
    // read off their names these were the spot and the perpetual schedules).
    for (venue, unlisted) in [("bybit", "BTCUSDT"), ("binance", "ETHUSDT.P")] {
        assert_eq!(
            start_adapter(venue, unlisted),
            vike_model::CommissionSchedule::Free,
            "{venue} {unlisted}"
        );
    }
}

/// **THE WIRING GATE, START'S HALF: `margin_mode_grid` → `Account` → `apply_fill`.**
///
/// The DERIVATION half (venue `meta` → `vike_hyperliquid::adapter::margin_mode`) is gated in the
/// bridge now — `crates/bridges/hyperliquid/src/adapter_tests.rs`'s
/// `an_isolated_only_asset_resolves_isolated_and_an_ordinary_one_stays_cross` — because
/// `margin_mode_grid` is `vike-tradehub-core`-only and the layer rule runs the other way (a bridge may
/// not depend on `vike-tradehub-core`). This half drives the REAL bridge function across the crate
/// boundary into `vike-tradehub-core`'s fold — a real `meta` body → the real `Symbology` →
/// `vike_hyperliquid::adapter::margin_mode` → `vike_tradehub_core::margin_mode_grid` → `Account` →
/// `apply_fill` — so derivation and fold are joined by the real function rather than by a copy of
/// it. The link between them inside a real start — the value leaving the bridge as
/// `VenueAdapterExecutionRunning::margin_mode` (`vike_hyperliquid::adapter`'s `outcome_from_attempt`) and the fold
/// reading it (`engine`'s `parts_from_bind`) — is proven apart: by the bridge's
/// `adapter_contract_tests.rs`, and by `crates/vike-gatewayhub/src/trade/adapters/contract_tests/outcome_fold.rs`'s
/// `a_live_outcome_folds_its_grid_legs_multiplier_and_margin_mode_into_the_engine`.
///
/// It moved from `vike-tradehub-core`'s `hyperliquid` module into that crate's `commission_schedule_tests` with
/// the venue-adapter contract's hyperliquid port, which deleted the module, and on to here with the
/// contract's finish, beside the other tests that name a bridge (docs/decisions/0096).
#[test]
fn an_isolated_only_asset_folds_isolated_through_the_real_start_chain() {
    use vike_execution::{Account, BalanceMode};
    use vike_hyperliquid::instrument::symbology::Symbology;
    use vike_model::MarginMode;

    // Real 2026-08-05 row shapes: CASHCAT is the one isolated-only asset still live.
    let meta = serde_json::json!({"universe": [
        {"name": "BTC", "szDecimals": 5, "maxLeverage": 40},
        {"name": "CASHCAT", "szDecimals": 0, "maxLeverage": 3, "onlyIsolated": true},
    ]});
    // Named as a start names them (decision 0290, the owner's ruling «Б»): by the user names the kept rows store,
    // which the datahub's writer spells off the catalog's listing.
    let spot = serde_json::json!({});
    let listing = Symbology::from_meta_named_by(&meta, &spot, None);
    let kept =
        vike_catalog::spelled(vike_hyperliquid::catalog::instruments_from_symbology(&listing));
    let symbology = Symbology::from_meta_named_by(&meta, &spot, Some(kept.as_slice()));

    let fill = |symbol: &str| vike_model::events::FillEvent {
        trade_id: "t1".into(),
        order_client_id: vike_order_sessions::test_support::key("c1"),
        venue: vike_hyperliquid::transport::consts::VENUE,
        symbol: symbol.into(),
        side: 1,
        last_qty: 1.0,
        last_price: 1.0,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "taker".into(),
        timestamp: 1,
        mark_price: None,
        position_side: vike_model::events::PositionSide::Both,
    };
    // Exactly what `assemble_engine` does with the margin mode a live outcome carries.
    let booked = |symbol: &str| {
        let mode = vike_hyperliquid::adapter::margin_mode(&symbology, symbol);
        let mut account =
            Account::new(1.0, vike_hyperliquid::transport::consts::VENUE, None, BalanceMode::Delta)
                .with_default_margin_modes(vike_tradehub_core::margin_mode_grid(symbol, mode));
        account.apply_fill(&fill(symbol));
        let key: vike_execution::PositionKey = (
            vike_model::InstrumentKey::new(vike_hyperliquid::transport::consts::VENUE, symbol),
            vike_model::events::PositionSide::Both,
        );
        account.positions[&key].margin_mode
    };

    // Asked by USER name (decision 0290): `CASHCAT` is `CASHCATUSDC.P`, `BTC` is `BTCUSDC.P`.
    assert_eq!(
        booked("CASHCATUSDC.P"),
        MarginMode::Isolated,
        "isolated-only asset: the venue's per-ASSET truth must reach the fold"
    );
    assert_eq!(
        booked("BTCUSDC.P"),
        MarginMode::Cross,
        "ordinary asset in the SAME universe: unchanged, the per-venue default"
    );
    assert_eq!(
        booked("NOTLISTEDUSDC.P"),
        vike_venues::capabilities_for(vike_hyperliquid::transport::consts::VENUE)
            .default_margin_mode,
        "an unlisted symbol falls back to the per-venue declaration, not a literal"
    );
}

/// Required test 5 (the make_engine-level proof): a `paper` account succeeds with `Ok` even though
/// NEITHER account-dependent cap was ever supplied (no risk_profile at all) — `paper_engine` never
/// consults `require_live_risk_budget`. And the budget refusal is not what stops an account with no
/// usable key set either: a `demo` binance row over an empty store is NOT RUNNING with its own
/// credential block (decision 0156), never `MissingRiskBudget` — the refusal is for live intent.
#[test]
fn paper_start_starts_with_no_account_dependent_budget_at_all() {
    let (tx, _rx) = vike_execution::event_channel(16);
    let no_credentials = std::collections::HashMap::new();
    let mut live = std::collections::HashSet::new();
    // `new` leaves reconcile off — this test is about the risk budget, not recon — and no
    // operator risk_profile either.
    let paper = crate::support::armed_policy("binance", vike_model::AccountTier::Paper);
    let rig = crate::local::rig(REGISTRY, &no_credentials, Some(&paper));
    let mut env = rig.env(&tx, &mut live);
    env.policy = Some(&paper);
    let (engine, _reconcile) = vike_tradehub_core::make_engine(&mut env, "binance", "BTCUSDT")
        .unwrap_or_else(|e| panic!("a paper account never refuses over an unset cap: {e}"));
    assert_eq!(engine.gate.limits.max_notional_per_order, None);
    assert_eq!(engine.gate.limits.max_total_exposure, None);

    // ⚠ binance ARMED by an active `demo` row, over the same empty store: ABSENT CREDENTIALS stop
    // the account before the budget refusal's own gate is consulted.
    let demo = crate::support::armed_policy("binance", vike_model::AccountTier::Demo);
    let rig = crate::local::rig(REGISTRY, &no_credentials, Some(&demo));
    let mut env = rig.env(&tx, &mut live);
    env.policy = Some(&demo);
    let stopped =
        not_running("binance", vike_tradehub_core::make_engine(&mut env, "binance", "BTCUSDT"));
    assert_eq!(stopped.block, vike_model::ArmingBlock::NoCredentials);
    assert!(live.is_empty());
}
