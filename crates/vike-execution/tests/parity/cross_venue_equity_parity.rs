//! R0 golden: cross-venue equity SUMMATION replayed against the FROZEN
//! `fixtures/r0/portfolio_scenario.json` bytes, re-anchored directly onto `Account::equity_all`.
//!
//! ⚠ The comparison stays EXACT, and the committed bytes ARE the oracle: no exporter survives
//! (`docs/decisions/0021-python-oracle-retired-vike-is-the-reference.md`).
//!
//! The invariant (the one an older, engine-side cross-venue aggregator gated before it was
//! retired): cross-venue total equity is `compensated_sum` of each venue's mode-aware `equity_all(seed)` in
//! venue registration order. Today's `vike_execution::Portfolio` is NOT that aggregator back: it is the
//! published read model, whose `equity_total` vike-core's `snapshot::build` folds by this same law.
//! The scenario (two venues, one fill + mark each, bybit flipped Authoritative by an AccountState
//! frame) mirrors the exporter exactly; the fixed hex bits pin it, so a wrong Account setup fails
//! loudly rather than passing silently.

use indexmap::IndexMap;
use serde::Deserialize;
use std::path::PathBuf;
use vike_execution::MarkSource;
use vike_execution::{Account, BalanceMode};
use vike_math::summation::compensated_sum;
use vike_model::Venue;
use vike_model::events::{AccountState, FillEvent};
use vike_model::f64_to_hex_bits;
use vike_order_sessions::test_support::key;

#[derive(Deserialize)]
struct Fixture {
    manifest: serde_json::Value,
    expect: Expect,
}

#[derive(Deserialize)]
struct Expect {
    equity: String,
    venue_equities: IndexMap<String, String>,
}

fn fill(venue: &str, side: i32, qty: f64, px: f64, commission: f64) -> FillEvent {
    FillEvent {
        trade_id: "t".into(),
        order_client_id: key("c"),
        venue: vike_model::Venue::from_word(venue).expect("a venue word"),
        symbol: "BTCUSDT".into(),
        side,
        last_qty: qty,
        last_price: px,
        commission,
        commission_asset: None,
        liquidity_side: String::new().into(),
        timestamp: 0,
        mark_price: None,
        position_side: vike_model::events::PositionSide::Both,
    }
}

fn mult(symbol: &str, m: f64) -> IndexMap<String, vike_model::ContractValue> {
    let mut map = IndexMap::new();
    map.insert(symbol.to_string(), vike_model::ContractValue::linear(m));
    map
}

#[test]
fn cross_venue_equity_summation_parity_vs_frozen_r0_bytes() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/r0/portfolio_scenario.json");
    // ⚠ Regeneration is NOT a supported operation (`fixtures/README.md`): the message names the
    // deleted exporter as provenance, not as an instruction.
    let text = std::fs::read_to_string(path).expect(
        "fixtures/r0/portfolio_scenario.json missing — it is committed and cannot be regenerated \
         (its exporter, scripts/export_r0_fixtures.py, is gone); restore it from git",
    );
    let fx: Fixture = serde_json::from_str(&text).unwrap();
    assert!(fx.manifest.get("source_sha").is_some());

    // binance: seed 10_000, one long fill @ 60_000 (commission 5), marked to 61_000. Delta mode.
    let mut binance =
        Account::new(1.0, Venue::Binance, Some(mult("BTCUSDT", 1.0)), BalanceMode::Delta);
    binance.apply_fill(&fill("binance", 1, 0.5, 60_000.0, 5.0));
    binance.set_mark_from(
        vike_model::Venue::Binance,
        "BTCUSDT",
        61_000.0,
        MarkSource::VenueMark,
        0,
    );

    // bybit: seed 0, one short fill @ 60_500 (commission 4), marked to 61_000, then an AccountState
    // frame flips it Authoritative with an absolute 25_000 USDT balance.
    let mut bybit = Account::new(1.0, Venue::Bybit, Some(mult("BTCUSDT", 1.0)), BalanceMode::Delta);
    bybit.apply_fill(&fill("bybit", -1, 0.5, 60_500.0, 4.0));
    bybit.set_mark_from(vike_model::Venue::Bybit, "BTCUSDT", 61_000.0, MarkSource::VenueMark, 0);
    bybit.apply_account_state(
        &AccountState {
            venue: Venue::Bybit,
            balances: vec![(vike_model::Asset::USDT, 25_000.0)],
            timestamp: 0,
            route_key: None,
        },
        vike_model::Asset::USDT,
    );

    // The aggregation law: compensated_sum of each venue's equity_all(seed), binance then bybit.
    let seeds = [("binance", 10_000.0), ("bybit", 0.0)];
    let per_venue = [binance.equity_all(seeds[0].1), bybit.equity_all(seeds[1].1)];
    let total = compensated_sum(per_venue.iter().copied());

    let b = f64_to_hex_bits;
    assert_eq!(b(total), fx.expect.equity, "cross-venue total equity");
    assert_eq!(fx.expect.venue_equities.len(), 2, "fixture must carry both venue equities");
    assert_eq!(b(per_venue[0]), fx.expect.venue_equities["binance"], "binance venue equity_all");
    assert_eq!(b(per_venue[1]), fx.expect.venue_equities["bybit"], "bybit venue equity_all");
}
