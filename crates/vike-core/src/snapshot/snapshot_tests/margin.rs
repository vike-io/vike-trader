//! The primary's mirroring scalars, positions priced through the resolver, the margin used and the liquidation badge.

use super::*;
use vike_order_sessions::OrderSessions;

/// ⚠ **The premise every cross-venue REPORT rests on, pinned against the real builder.**
/// `build` binds `let account = &engine.account` — the PRIMARY — into the scalar
/// `Portfolio::realized_pnl`/`commissions_paid` and into `CoreSnapshot::positions`. On the CI box the
/// primary is the untraded binance paper engine (`crates/vike-venues/src/venue_wiring.rs`'s `VENUE_WIRING` lists it first) and
/// the traded mount is a NON-primary engine, so those three scalars structurally cannot see the
/// venue that moves — while `equity_total`, `orders` and the `*_total` folds can. This test is
/// the machine-checked statement of that asymmetry, so `vike-tradehub`'s `summary_line` tests
/// may hand-build the same shape without hand-waving that `build` really produces it.
#[test]
fn the_primary_mirroring_scalars_cannot_see_a_non_primary_engines_fills() {
    let mut primary = Engine::new(
        Account::new(1.0, Venue::Binance, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        Venue::Binance,
        "BTC",
    );
    primary.share_sessions(vike_order_sessions::test_support::table());
    let mut secondary = Engine::new(
        Account::new(1.0, Venue::Bybit, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        Venue::Bybit,
        "BTC",
    );
    secondary.share_sessions(vike_order_sessions::test_support::table());
    secondary.account.realized_pnl = 12.5;
    secondary.account.commissions_paid = 0.75;
    secondary.account.positions.insert(
        (vike_model::InstrumentKey::new(vike_model::Venue::Bybit, "BTC"), PositionSide::Long),
        PositionEntry { size: -0.25, average_price: 100.0, ..Default::default() },
    );
    let snap = build(
        1,
        &primary,
        &[(1_000.0, secondary)],
        1_000.0,
        PriceBoardConfig::default(),
        vike_model::MarginCallConfig::default().maintenance_margin_requirement,
        &std::collections::VecDeque::new(),
        &indexmap::IndexMap::new(),
        std::sync::Arc::new([]),
        &None,
        ReconcileBlock::default(),
        Vec::new(),
        &mut OrderWindows::default(),
    );
    // The primary-mirroring half: blind to the venue that traded.
    assert_eq!(snap.portfolio.realized_pnl, 0.0, "the scalar mirrors the PRIMARY engine");
    assert_eq!(snap.portfolio.commissions_paid, 0.0, "ditto — binance paid no commissions");
    assert!(snap.positions.is_empty(), "`positions` mirrors the PRIMARY venue's rows");
    // The cross-venue half: sees it.
    assert_eq!(snap.portfolio.realized_pnl_total(), 12.5);
    assert_eq!(snap.portfolio.commissions_paid_total(), 0.75);
    assert_eq!(snap.portfolio.position_count(), 1);
    assert_eq!(snap.portfolio.net_position("BTC"), -0.25);
}

#[test]
fn snapshot_prices_positions_through_resolver() {
    // build an engine with a position + a board bid/ask but NO mark;
    // snapshot equity should reflect the resolver-valued position, and the
    // PositionView should carry unrealized + a Some(mark_source).
    let snap = build_snapshot_with_quote_only_position();
    let vb = &snap.portfolio.venues[0];
    assert_eq!(vb.missing_prices, 0);
    assert!(vb.unrealized != 0.0);
    assert!(snap.positions[0].mark_source.is_some());
    assert!(snap.positions[0].unrealized != 0.0);
}

/// `trade health`'s "N open position(s) have no priceable source" and the GUI's "unpriced" badge read
/// `VenueBlock::missing_prices`: a FLAT row (size 0, what a closed position leaves behind, with no price
/// on the board) is not an open position, so it adds nothing to the count; the open row beside it does.
#[test]
fn a_flat_unpriced_row_adds_nothing_to_missing_prices() {
    let mut e = engine_with_position();
    e.account.positions.insert(
        (vike_model::InstrumentKey::new(vike_model::Venue::Binance, "ETH"), PositionSide::Long),
        PositionEntry { size: 0.0, average_price: 0.0, ..Default::default() },
    );
    let snap = build_snap(&e, 1_000.0);
    assert_eq!(snap.positions.len(), 2, "the flat row is still published");
    assert_eq!(snap.portfolio.venues[0].missing_prices, 1, "only the open BTC row is unpriced");
    assert_eq!(snap.portfolio.missing_prices_total, 1);
}

#[test]
fn margin_fields_inert_when_gate_off() {
    // default RiskLimits (initial_margin_requirement None, empty initial_margin_by_symbol) → the margin machinery
    // contributes nothing: margin_used/ratio 0, free_buying_power == equity, no leverage/liq on legs.
    let snap = build_snapshot_with_quote_only_position();
    assert_eq!(snap.portfolio.margin_used_total, 0.0);
    let vb = &snap.portfolio.venues[0];
    assert_eq!(vb.margin_used, 0.0);
    assert_eq!(vb.margin_ratio, 0.0);
    assert_eq!(vb.free_buying_power.to_bits(), vb.equity.to_bits());
    assert!(snap.positions.iter().all(|p| p.leverage == 0.0 && p.liquidation_price == 0.0));
}

#[test]
fn snapshot_margin_used_counts_no_override_position_matching_the_gate() {
    // DIVERGENCE FIX (dedup A1): per-symbol margin armed for BTC ONLY (SetMargin writes
    // initial_margin_by_symbol, leaves the global initial_margin_requirement unset). A second position (ETH) has no
    // per-symbol override. The OLD snapshot fold used `initial_margin_for(s)` with no fallback and SKIPPED
    // ETH, understating margin_used vs what the pre-trade gate enforces. The published number
    // must now include ETH at the account's max armed rate.
    let mut im_by_symbol = vike_model::SymbolRows::default();
    im_by_symbol.set_initial_margin(vike_marketdata::Symbol::new("BTC"), 0.2);
    let limits = RiskLimits { symbol_rows: im_by_symbol, ..RiskLimits::new() }; // initial_margin_requirement stays None
    let mut e = Engine::new(
        Account::new(1.0, Venue::Binance, None, BalanceMode::Delta),
        RiskGate::new(limits),
        RecordingClient::<OrderSessions>::default(),
        Venue::Binance,
        "BTC",
    );
    e.share_sessions(vike_order_sessions::test_support::table());
    // BTC long 1 @ 100, board-marked 100 → 1·100·1·0.2 = 20 (has its own rate). The
    // margin fold is resolver-priced now, so the tests feed the BOARD's mark slot (the
    // live write-sites store both `account.marks` and the board together).
    e.account.positions.insert(
        (vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTC"), PositionSide::Long),
        PositionEntry { size: 1.0, average_price: 100.0, ..Default::default() },
    );
    e.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTC"),
        100.0,
        0,
    );
    // ETH long 2 @ 50, board-marked 50, NO per-symbol override → falls back to max armed
    // (0.2): 2·50·1·0.2 = 20. Old fold skipped it (would have published 20 total).
    e.account.positions.insert(
        (vike_model::InstrumentKey::new(vike_model::Venue::Binance, "ETH"), PositionSide::Long),
        PositionEntry { size: 2.0, average_price: 50.0, ..Default::default() },
    );
    e.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Binance, "ETH"),
        50.0,
        0,
    );

    let snap = build_snap(&e, 10_000.0);
    let vb = &snap.portfolio.venues[0];
    // 20 (BTC) + 20 (ETH now counted) = 40 — the gate's own basis, not the old skipped 20.
    assert_eq!(vb.margin_used.to_bits(), 40.0_f64.to_bits());
    // and the gate, checking a BTC order, computes the SAME 40 for the existing book
    // (the gate's own resolver-priced fold — the same authority the snapshot publishes):
    let gate_used = e.resolved_margin_in_use_by(&PriceBoardConfig::default(), |(k, _side), p| {
        p.margin_mode.is_cross().then(|| e.gate.limits.initial_margin_for(k.symbol).unwrap_or(0.2))
    });
    assert_eq!(vb.margin_used.to_bits(), gate_used.to_bits());
}

#[test]
fn snapshot_margin_used_with_global_initial_margin_requirement_never_consults_the_fallback() {
    // The byte-identity guard for the dedup A1 fix: with a GLOBAL `initial_margin_requirement` set,
    // `initial_margin_for(s)` is Some for EVERY symbol, so the new max-armed-rate fallback is never
    // consulted and the published number is exactly what the pre-fix fold produced —
    // no drift from the extraction. (The fallback only ever engages in the per-symbol-only
    // arm proven above; this pins the far more common global-margin path as unchanged.)
    let limits = RiskLimits { initial_margin_requirement: Some(0.1), ..RiskLimits::new() };
    let mut e = Engine::new(
        Account::new(1.0, Venue::Binance, None, BalanceMode::Delta),
        RiskGate::new(limits),
        RecordingClient::<OrderSessions>::default(),
        Venue::Binance,
        "BTC",
    );
    e.share_sessions(vike_order_sessions::test_support::table());
    // Two positions, neither with a per-symbol override → both price off initial_margin_requirement 0.1
    // (board-marked: the fold reads the resolver, not `account.marks`).
    e.account.positions.insert(
        (vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTC"), PositionSide::Long),
        PositionEntry { size: 1.0, average_price: 100.0, ..Default::default() },
    );
    e.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTC"),
        100.0,
        0,
    ); // 1·100·1·0.1 = 10
    e.account.positions.insert(
        (vike_model::InstrumentKey::new(vike_model::Venue::Binance, "ETH"), PositionSide::Long),
        PositionEntry { size: 2.0, average_price: 50.0, ..Default::default() },
    );
    e.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Binance, "ETH"),
        50.0,
        0,
    ); // 2·50·1·0.1 = 10
    let snap = build_snap(&e, 10_000.0);
    // 10 + 10 = 20, folded off the global rate with the fallback untouched.
    assert_eq!(snap.portfolio.venues[0].margin_used.to_bits(), 20.0_f64.to_bits());
}

/// MAJOR-3 (the liquidation law's partition in the PUBLISHED margin number): only Cross
/// positions price into `VenueBlock::margin_used` — an Isolated position is backed by its
/// own wallet and a Cash position is fully funded, so folding them in overstated a mixed
/// account's shared margin (and understated free_buying_power). All-cross accounts are unchanged
/// (the dedup-A1 pins above still pass byte-identically — filter no-op).
#[test]
fn snapshot_margin_used_excludes_isolated_and_cash_positions() {
    use vike_model::MarginMode;
    let limits = RiskLimits { initial_margin_requirement: Some(0.1), ..RiskLimits::new() };
    let mut e = Engine::new(
        Account::new(1.0, Venue::Binance, None, BalanceMode::Delta),
        RiskGate::new(limits),
        RecordingClient::<OrderSessions>::default(),
        Venue::Binance,
        "BTC",
    );
    e.share_sessions(vike_order_sessions::test_support::table());
    // cross BTC long 1 @ 100, board-marked → 1·100·1·0.1 = 10 (the only shared-pool row;
    // the fold is resolver-priced, so the board carries the prices)
    e.account.positions.insert(
        (vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTC"), PositionSide::Long),
        PositionEntry { size: 1.0, average_price: 100.0, ..Default::default() },
    );
    e.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTC"),
        100.0,
        0,
    );
    // isolated ETH long 2 @ 50, board-marked, wallet 10 → would add 2·50·1·0.1 = 10 if counted
    e.account.positions.insert(
        (vike_model::InstrumentKey::new(vike_model::Venue::Binance, "ETH"), PositionSide::Long),
        PositionEntry {
            size: 2.0,
            average_price: 50.0,
            margin_mode: MarginMode::Isolated,
            isolated_margin: Some(10.0),
            lot: None,
        },
    );
    e.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Binance, "ETH"),
        50.0,
        0,
    );
    // cash SOL long 3 @ 10, board-marked → would add 3·10·1·0.1 = 3 if counted
    e.account.positions.insert(
        (vike_model::InstrumentKey::new(vike_model::Venue::Binance, "SOL"), PositionSide::Long),
        PositionEntry {
            size: 3.0,
            average_price: 10.0,
            margin_mode: MarginMode::Cash,
            ..Default::default()
        },
    );
    e.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Binance, "SOL"),
        10.0,
        0,
    );

    let snap = build_snap(&e, 10_000.0);
    let vb = &snap.portfolio.venues[0];
    // ONLY the cross row: 10 — not the unfiltered 23 (10 + iso 10 + cash 3).
    assert_eq!(vb.margin_used.to_bits(), 10.0_f64.to_bits());
    // and it matches the admitting gate's own partitioned resolver-priced fold
    // (same authority, same law, same price basis):
    let gate_used = e.resolved_margin_in_use_by(&PriceBoardConfig::default(), |(k, _side), p| {
        p.margin_mode.is_cross().then(|| e.gate.limits.initial_margin_for(k.symbol).unwrap_or(0.1))
    });
    assert_eq!(vb.margin_used.to_bits(), gate_used.to_bits());
}

#[test]
fn liquidation_badge_routes_by_margin_mode_at_the_one_rate() {
    // The scope-parameterized law's badge: Isolated → closed-form at the REAL maintenance
    // rate (the `initial_margin * 0.5` hardcode is dead), Cross → the shared-pool estimate, Cash → none.
    // im 0.2 on purpose: im·0.5 = 0.1 ≠ the maint rate 0.05, so the isolated assertion
    // below can only pass through the REAL-rate call, never the retired `initial_margin * 0.5` shape.
    let limits = RiskLimits { initial_margin_requirement: Some(0.2), ..RiskLimits::new() };
    let mut e = Engine::new(
        Account::new(1.0, Venue::Binance, None, BalanceMode::Delta),
        RiskGate::new(limits),
        RecordingClient::<OrderSessions>::default(),
        Venue::Binance,
        "BTC",
    );
    e.share_sessions(vike_order_sessions::test_support::table());
    // cross BTC long 1 @ 100 (marked 100)
    e.account.positions.insert(
        (vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTC"), PositionSide::Long),
        PositionEntry { size: 1.0, average_price: 100.0, ..Default::default() },
    );
    e.account.set_mark_from(vike_model::Venue::Binance, "BTC", 100.0, MarkSource::VenueMark, 0);
    e.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTC"),
        100.0,
        0,
    );
    // isolated ETH long 2 @ 50 (marked 50), wallet 10
    e.account.positions.insert(
        (vike_model::InstrumentKey::new(vike_model::Venue::Binance, "ETH"), PositionSide::Long),
        PositionEntry {
            size: 2.0,
            average_price: 50.0,
            margin_mode: vike_model::MarginMode::Isolated,
            isolated_margin: Some(10.0),
            lot: None,
        },
    );
    e.account.set_mark_from(vike_model::Venue::Binance, "ETH", 50.0, MarkSource::VenueMark, 0);
    e.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Binance, "ETH"),
        50.0,
        0,
    );
    // cash SOL long 3 @ 10 (marked 10)
    e.account.positions.insert(
        (vike_model::InstrumentKey::new(vike_model::Venue::Binance, "SOL"), PositionSide::Long),
        PositionEntry {
            size: 3.0,
            average_price: 10.0,
            margin_mode: vike_model::MarginMode::Cash,
            ..Default::default()
        },
    );
    e.account.set_mark_from(vike_model::Venue::Binance, "SOL", 10.0, MarkSource::VenueMark, 0);
    e.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Binance, "SOL"),
        10.0,
        0,
    );

    // seed 60 → equity 60; the ONE rate in the test builder is the watchdog default 0.05
    let mm = vike_model::MarginCallConfig::default().maintenance_margin_requirement;
    let snap = build_snap(&e, 60.0);
    let by_symbol = |s: &str| snap.positions.iter().find(|p| p.symbol == s).unwrap();

    // Cross: pool equity = 60 − (wallet 10 + iso upnl 0) = 50; cross notional = BTC's 100
    // only (SOL is Cash — outside every pool); others = 0.
    let want_cross =
        vike_model::ContractValue::linear(1.0).cross_liquidation_price(50.0, 1.0, 100.0, 0.0, mm);
    assert!(want_cross > 0.0, "scenario sanity: the cross badge must be live");
    assert_eq!(by_symbol("BTC").liquidation_price.to_bits(), want_cross.to_bits());
    // Isolated: closed-form at im 0.2 and the REAL maint rate 0.05 (im·0.5 would be 0.1):
    let want_iso = vike_model::liquidation_price(50.0, 1, 0.2, mm);
    assert_eq!(by_symbol("ETH").liquidation_price.to_bits(), want_iso.to_bits());
    // Cash: never liquidates → no badge.
    assert_eq!(by_symbol("SOL").liquidation_price, 0.0);
}
