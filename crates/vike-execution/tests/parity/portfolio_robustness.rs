//! portfolio-robustness (Ext 1-3): the mark-price last-known FLOOR, the mark-health
//! (missing/stale) queries, and the net-exposure helpers — exercised at the engine level over a
//! multi-position book. Mirrors `resolve_equity.rs`'s tests/ convention (RecordingClient,
//! `Engine::new`).

use vike_execution::testing::RecordingClient;
use vike_execution::{Engine, PositionEntry, PriceBoardConfig, PriceSource};
use vike_model::Venue;
use vike_order_sessions::OrderSessions;
// Build the key's CLOSED-SET `PositionSide` with the VARIANT, never a word: the string door
// (`PositionSide::from_word_or_both`) matches only the uppercase labels and folds everything else
// to `Both` (pinned by `engine_snapshot`'s
// `an_unrecognized_side_label_folds_to_both_not_a_fourth_key`), so a lowercase word would silently
// seed a BOTH-keyed position while reading as a long one.
use vike_model::events::PositionSide;

use vike_execution::testing::EngineBuilder;

/// Fresh engine on venue "binance", primary symbol "BTCUSDT", multiplier 1 everywhere. Tests seed
/// whatever positions/prices they need.
fn engine() -> Engine<RecordingClient<OrderSessions>> {
    EngineBuilder { venue: Venue::Binance, ..Default::default() }.build()
}

fn long_at(sz: f64, avg: f64) -> PositionEntry {
    PositionEntry { size: sz, average_price: avg, ..Default::default() }
}

// --- Ext 1: last-known fallback floor (engine resolver path) ---

#[test]
fn resolved_price_stale_floor_is_opt_in_and_fresh_is_inert() {
    let mut e = engine();
    e.account.positions.insert(
        (vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTC"), PositionSide::Long),
        long_at(1.0, 100.0),
    );
    e.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTC"),
        105.0,
        1_000,
    );
    e.now_ms = 100_000;

    // fresh (no freshness window): priced at the mark, whatever stale_fallback is — the inert case.
    assert_eq!(
        e.resolved_position_price(
            vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTC"),
            1.0,
            &PriceBoardConfig::default()
        ),
        Some(105.0)
    );
    let fresh_on = PriceBoardConfig { stale_fallback: true, ..PriceBoardConfig::default() };
    assert_eq!(
        e.resolved_position_price(
            vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTC"),
            1.0,
            &fresh_on
        ),
        Some(105.0)
    );

    // window ages the mark out; fallback OFF → None (the default, byte-identical).
    let aged = PriceBoardConfig { mark_max_age_ms: Some(1), ..PriceBoardConfig::default() };
    assert_eq!(
        e.resolved_position_price(
            vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTC"),
            1.0,
            &aged
        ),
        None
    );
    // fallback ON → the last-known mark, valued instead of dropped to zero.
    let aged_on = PriceBoardConfig { stale_fallback: true, ..aged };
    assert_eq!(
        e.resolved_position_price(
            vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTC"),
            1.0,
            &aged_on
        ),
        Some(105.0)
    );
}

#[test]
fn resolved_equity_uses_the_stale_floor_when_enabled() {
    // Equity of a stale-only position: 0 (Missing) with the floor off, real uPnL with it on.
    let mut e = engine();
    e.account.positions.insert(
        (vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTC"), PositionSide::Long),
        long_at(2.0, 100.0),
    );
    e.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTC"),
        110.0,
        1_000,
    );
    e.now_ms = 100_000;
    let aged = PriceBoardConfig { mark_max_age_ms: Some(1), ..PriceBoardConfig::default() };
    // floor off: stale mark ignored → equity == equity_all's silent-zero (seed only).
    assert_eq!(e.resolved_equity(1_000.0, &aged).to_bits(), 1_000.0_f64.to_bits());
    // floor on: (110-100)*2 = 20 unrealized on top of the seed.
    let aged_on = PriceBoardConfig { stale_fallback: true, ..aged };
    assert_eq!(e.resolved_equity(1_000.0, &aged_on).to_bits(), 1_020.0_f64.to_bits());
}

// --- Ext 2: mark-health (missing / stale) queries ---

#[test]
fn missing_and_stale_marks_bucket_open_positions() {
    let mut e = engine();
    e.now_ms = 100_000;
    for (symbol, sz) in [("BTC", 1.0), ("ETH", 1.0), ("SOL", 1.0), ("FLAT", 0.0)] {
        e.account.positions.insert(
            (
                vike_model::InstrumentKey::new(vike_model::Venue::Binance, symbol),
                PositionSide::Long,
            ),
            long_at(sz, 100.0),
        );
    }
    e.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTC"),
        105.0,
        99_000,
    ); // fresh under a 5s window (age 1000)
    e.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Binance, "SOL"),
        20.0,
        1_000,
    ); //  stale under a 5s window (age 99000)
    // ETH: no price at all → missing. FLAT: no price but zero size → excluded from both.

    let config = PriceBoardConfig { mark_max_age_ms: Some(5_000), ..PriceBoardConfig::default() };
    let missing = e.missing_marks(&config);
    assert_eq!(missing, vec![("binance".to_string(), "ETH".to_string(), PositionSide::Long)]);

    let stale = e.stale_marks(&config);
    assert_eq!(stale.len(), 1);
    assert_eq!(stale[0].venue, Venue::Binance);
    assert_eq!(stale[0].symbol, "SOL");
    assert_eq!(stale[0].source, PriceSource::Mark);
    assert_eq!(stale[0].age_ms, 99_000);

    // FLAT never surfaces (flat-leg exclusion), and the two sets are disjoint.
    assert!(!missing.iter().any(|(_, s, _)| s == "FLAT"));
    assert!(!stale.iter().any(|m| m.symbol == "FLAT" || m.symbol == "ETH"));

    // default cfg (no freshness windows): nothing is stale; only the truly-priceless ETH is missing.
    let dflt = PriceBoardConfig::default();
    assert!(e.stale_marks(&dflt).is_empty());
    assert_eq!(
        e.missing_marks(&dflt),
        vec![("binance".to_string(), "ETH".to_string(), PositionSide::Long)]
    );
}

// --- Ext 3: per-symbol exposure ---

#[test]
fn per_symbol_exposure_is_resolver_priced() {
    let mut e = engine();
    e.now_ms = 10;
    e.account.positions.insert(
        (vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTC"), PositionSide::Both),
        long_at(2.0, 90.0),
    );
    e.account.positions.insert(
        (vike_model::InstrumentKey::new(vike_model::Venue::Binance, "ETH"), PositionSide::Both),
        long_at(-3.0, 55.0),
    );
    e.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTC"),
        100.0,
        1,
    );
    e.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Binance, "ETH"),
        50.0,
        1,
    );
    let config = PriceBoardConfig::default();

    // BTC 2·100 = +200 ; ETH -3·50 = -150.
    assert_eq!(
        e.exposure_by_symbol(&config),
        vec![("BTC".to_string(), 2.0, 200.0), ("ETH".to_string(), -3.0, -150.0)]
    );
}

#[test]
fn exposure_counts_quantity_but_zero_notional_for_unpriceable() {
    let mut e = engine();
    e.now_ms = 10;
    e.account.positions.insert(
        (vike_model::InstrumentKey::new(vike_model::Venue::Binance, "NOPX"), PositionSide::Both),
        long_at(4.0, 10.0),
    );
    let config = PriceBoardConfig::default();
    // no price anywhere → 0 notional, but the qty still reads.
    assert_eq!(e.exposure_by_symbol(&config), vec![("NOPX".to_string(), 4.0, 0.0)]);
}
