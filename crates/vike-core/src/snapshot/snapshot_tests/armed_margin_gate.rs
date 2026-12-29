//! The branches of `build`'s margin helpers that only an ARMED gate (or a non-positive equity) reaches.

use super::*;
use vike_order_sessions::OrderSessions;

// ---- The branches of `build`'s margin helpers that only an ARMED gate (or a
// non-positive equity) reaches. Each test builds its precondition by hand, asserts it, and where a
// neighbouring branch could produce the same number it carries a control that rules it out. Every
// expected value is computed in the comment from the documented law, not read off the builder.

/// The ARMED values of the three block figures `margin_fields_inert_when_gate_off` can only show
/// as zeros, plus a leg's leverage. im 0.25, haircut 0.125, seed 1000, cross BTC long 10 @ 100
/// priced at 100 on the board (so it adds no uPnL): margin_used = 10·100·1·0.25 = 250, equity
/// 1000, margin_ratio = 250 / 1000 = 0.25, free_buying_power = `free_buying_power` = 1000 − 250 + 0 −
/// 1000·0.125 = 625 (the haircut is the engine's `required_free_buying_power_percent`), leverage = 1 / 0.25 = 4.
#[test]
fn an_armed_gate_publishes_free_bp_margin_ratio_and_leverage() {
    let mut e =
        engine_with_limits(RiskLimits { required_free_buying_power_percent: 0.125, ..armed(0.25) });
    hold(&mut e, "BTC", PositionEntry { size: 10.0, average_price: 100.0, ..Default::default() });
    e.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTC"),
        100.0,
        0,
    );
    let snap = build_snap(&e, 1_000.0);
    let vb = &snap.portfolio.venues[0];
    assert_eq!(vb.equity.to_bits(), 1_000.0_f64.to_bits(), "precondition: no uPnL");
    assert_eq!(vb.margin_used.to_bits(), 250.0_f64.to_bits());
    assert_eq!(snap.portfolio.margin_used_total.to_bits(), 250.0_f64.to_bits());
    assert_eq!(vb.margin_ratio.to_bits(), 0.25_f64.to_bits());
    assert_eq!(vb.free_buying_power.to_bits(), 625.0_f64.to_bits());
    assert_eq!(snap.positions[0].leverage.to_bits(), 4.0_f64.to_bits());
}

/// Rest a limit BUY at 100 on binance `symbol`, accepted by the venue.
fn rest(
    e: &mut Engine<RecordingClient<OrderSessions>>,
    order_client_id: &str,
    symbol: &str,
    qty: f64,
) {
    let mut mo = vike_model::OrderRecord::new(vike_model::OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Binance,
        symbol: symbol.into(),
        side: 1,
        qty,
        order_type: vike_model::OrderType::Limit,
        price: Some(100.0),
        ..Default::default()
    });
    mo.status = vike_model::OrderStatus::Accepted;
    e.registry.insert(key(order_client_id), mo);
}

/// **The published `free_buying_power` is what the gate judges against, with orders resting.** im 0.5, seed 1000, BTC
/// marked 100, a resting BUY 10 at 100: 10·100·0.5 = 500 committed, so the gate holds 500 free. It was
/// published as 1000, and an operator sizing to that number was refused `insufficient-margin`. An order
/// needing 600 is refused and one needing 400 goes out, either side of the number now on the block.
/// `margin_used` stays the POSITION margin.
#[test]
fn the_published_free_bp_counts_what_resting_orders_committed() {
    let mut e = engine_with_limits(armed(0.5));
    e.equity_seed = 1_000.0;
    e.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTC"),
        100.0,
        0,
    );
    rest(&mut e, "resting", "BTC", 10.0);

    let snap = build_snap(&e, 1_000.0);
    let vb = &snap.portfolio.venues[0];
    assert_eq!(vb.margin_used, 0.0, "no position: the published margin is the position margin");
    assert_eq!(
        vb.free_buying_power.to_bits(),
        500.0_f64.to_bits(),
        "free_buying_power {}",
        vb.free_buying_power
    );

    let order = |order_client_id: &str, qty: f64| vike_model::OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Binance,
        symbol: "BTC".into(),
        side: 1,
        qty,
        order_type: vike_model::OrderType::Limit,
        price: Some(100.0),
        ..Default::default()
    };
    e.submit_order(&order("over", 12.0), 1, &mut vike_execution::EventBusOutbox::default());
    e.submit_order(&order("under", 8.0), 1, &mut vike_execution::EventBusOutbox::default());
    let sent: Vec<String> = e
        .client
        .submissions
        .iter()
        .map(|s| vike_order_sessions::test_support::name(s.order_client_id).to_string())
        .collect();
    assert_eq!(sent, ["under"], "600 is over the 500 published, 400 is not");
}

/// **The published `free_buying_power` takes the gate's ceiling.** `max_sizing_equity` 800 over an equity of 1000, haircut
/// 0.1, long 2 at 100 on BTC at im 0.5 (100 of margin) and a resting BUY 4 at 100 (200 committed): the gate holds
/// 800 − 300 + 0 − 800·0.1 = 420 free. It was published as 1000 − 100 − 100 = 800. The EQUITY keeps the real
/// figure, a report of the account (`Engine::sizing_equity`'s doc), and so does `margin_ratio`.
#[test]
fn the_published_free_bp_takes_the_sizing_ceiling_and_the_equity_does_not() {
    let mut e = engine_with_limits(RiskLimits {
        max_sizing_equity: Some(800.0),
        required_free_buying_power_percent: 0.1,
        ..armed(0.5)
    });
    hold(&mut e, "BTC", PositionEntry { size: 2.0, average_price: 100.0, ..Default::default() });
    e.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTC"),
        100.0,
        0,
    );
    rest(&mut e, "resting", "BTC", 4.0);
    let snap = build_snap(&e, 1_000.0);
    let vb = &snap.portfolio.venues[0];
    assert_eq!(vb.equity.to_bits(), 1_000.0_f64.to_bits(), "equity is the uncapped report");
    assert_eq!(vb.margin_used.to_bits(), 100.0_f64.to_bits());
    assert_eq!(vb.margin_ratio.to_bits(), 0.1_f64.to_bits());
    assert_eq!(
        vb.free_buying_power.to_bits(),
        420.0_f64.to_bits(),
        "free_buying_power {}",
        vb.free_buying_power
    );
}

/// **An inverse isolated position publishes no liquidation badge**: `liquidation_price` is the LINEAR
/// closed form (`vike_model::liquidation_price`'s doc), so 60,000 long at im 0.25, maintenance 0.05 printed
/// 47,368.42 for a contract whose notional does not contain the price. It withholds as the cross arm does
/// (0.0), keeps the leverage, and a linear isolated position beside it keeps its number.
#[test]
fn an_inverse_isolated_position_publishes_no_liquidation_price() {
    use vike_model::ContractValue;
    let mut grid: indexmap::IndexMap<String, ContractValue> = indexmap::IndexMap::new();
    grid.insert("BTC-PERPETUAL".to_string(), ContractValue::inverse(10.0));
    let mut e = Engine::new(
        Account::new(1.0, Venue::Deribit, Some(grid), BalanceMode::Delta),
        RiskGate::new(armed(0.25)),
        RecordingClient::<OrderSessions>::default(),
        Venue::Deribit,
        "BTC-PERPETUAL",
    );
    e.share_sessions(vike_order_sessions::test_support::table());
    let isolated = |avg_px: f64| PositionEntry {
        size: 30.0,
        average_price: avg_px,
        margin_mode: vike_model::MarginMode::Isolated,
        isolated_margin: Some(10.0),
        lot: None,
    };
    for (symbol, avg_px) in [("BTC-PERPETUAL", 60_000.0), ("ETH_USDC-PERPETUAL", 2_000.0)] {
        e.account.positions.insert(
            (
                vike_model::InstrumentKey::new(vike_model::Venue::Deribit, symbol),
                PositionSide::Both,
            ),
            isolated(avg_px),
        );
    }
    let mm = 0.05;
    let snap = build_with(&e, &[], 1_000.0, mm);
    let by_symbol = |s: &str| snap.positions.iter().find(|p| p.symbol == s).unwrap();
    assert_eq!(
        by_symbol("BTC-PERPETUAL").liquidation_price,
        0.0,
        "no linear level for an inverse contract"
    );
    assert_eq!(by_symbol("BTC-PERPETUAL").leverage.to_bits(), 4.0_f64.to_bits(), "leverage stays");
    let linear = vike_model::liquidation_price(2_000.0, 1, 0.25, mm);
    assert!(linear > 0.0, "scenario sanity: the linear badge is live");
    assert_eq!(by_symbol("ETH_USDC-PERPETUAL").liquidation_price.to_bits(), linear.to_bits());
}

/// `margin_ratio`'s `equity > 0` guard, and the armed `free_buying_power`'s floor, at a NON-POSITIVE equity.
/// im 0.25, cross BTC long 1 @ 100 priced at 50 on the board: uPnL −50 and margin_used =
/// 1·50·1·0.25 = 12.5, a non-zero numerator, so an unguarded ratio would be +inf at equity 0 and
/// negative below it. seed 50 → equity exactly 0; seed 20 → equity −30. At both the ratio is 0 and
/// free_buying_power = max(equity − 12.5 + 0 − equity·0, 0) = 0.
#[test]
fn an_armed_gate_at_non_positive_equity_publishes_zero_ratio_and_zero_free_bp() {
    let mut e = engine_with_limits(armed(0.25));
    hold(&mut e, "BTC", PositionEntry { size: 1.0, average_price: 100.0, ..Default::default() });
    e.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTC"),
        50.0,
        0,
    );
    for (seed, equity) in [(50.0, 0.0), (20.0, -30.0)] {
        let snap = build_snap(&e, seed);
        let vb = &snap.portfolio.venues[0];
        assert_eq!(vb.equity, equity, "precondition: seed {seed}");
        assert_eq!(vb.margin_used.to_bits(), 12.5_f64.to_bits(), "precondition: seed {seed}");
        assert_eq!(vb.margin_ratio, 0.0, "seed {seed}: no ratio over a non-positive equity");
        assert_eq!(vb.free_buying_power, 0.0, "seed {seed}: free buying power floors at 0");
    }
}

/// The gate-OFF `free_buying_power` is `equity.max(0)`, so a NEGATIVE equity publishes 0, not the equity
/// (`margin_fields_inert_when_gate_off` pins the positive case, where the two agree). Default
/// limits, cross BTC long 1 @ 100 priced at 50, seed 20 → equity 20 − 50 = −30.
#[test]
fn a_gate_off_free_bp_floors_a_negative_equity_at_zero() {
    let mut e = engine_with_limits(RiskLimits::new());
    hold(&mut e, "BTC", PositionEntry { size: 1.0, average_price: 100.0, ..Default::default() });
    e.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTC"),
        50.0,
        0,
    );
    let snap = build_snap(&e, 20.0);
    let vb = &snap.portfolio.venues[0];
    assert_eq!(vb.equity, -30.0, "precondition: a negative equity");
    assert_eq!(vb.margin_used, 0.0, "precondition: the gate is off");
    assert_eq!(vb.free_buying_power, 0.0);
    assert_eq!(vb.margin_ratio, 0.0);
}

/// The position view's `_ => (0.0, 0.0)` arm under an ARMED gate: a leg whose rate is 0 (the
/// `initial_margin > 0` guard) and a FLAT leg (the `size != 0` guard) publish no leverage and no liq price,
/// while BTC beside them, at the global 0.25, publishes leverage 4 — the control that the badge
/// arm is reachable here. The flat leg is ISOLATED on purpose: `0.0_f64.signum()` is `+1`, so
/// without the flat guard the closed-form law would price it as a long and publish a badge.
#[test]
fn an_armed_gate_publishes_no_badge_for_a_zero_rate_leg_or_a_flat_leg() {
    let mut im_by_symbol = vike_model::SymbolRows::default();
    im_by_symbol.set_initial_margin(vike_marketdata::Symbol::new("SOL"), 0.0);
    let mut e = engine_with_limits(RiskLimits { symbol_rows: im_by_symbol, ..armed(0.25) });
    hold(&mut e, "BTC", PositionEntry { size: 1.0, average_price: 100.0, ..Default::default() });
    hold(&mut e, "SOL", PositionEntry { size: 1.0, average_price: 10.0, ..Default::default() });
    let flat_isolated = PositionEntry {
        size: 0.0,
        average_price: 50.0,
        margin_mode: vike_model::MarginMode::Isolated,
        isolated_margin: None,
        lot: None,
    };
    hold(&mut e, "ETH", flat_isolated);
    let snap = build_snap(&e, 1_000.0);
    let by_symbol = |s: &str| snap.positions.iter().find(|p| p.symbol == s).unwrap();
    assert_eq!(
        by_symbol("BTC").leverage.to_bits(),
        4.0_f64.to_bits(),
        "control: the gate is armed"
    );
    for s in ["SOL", "ETH"] {
        assert_eq!((by_symbol(s).leverage, by_symbol(s).liquidation_price), (0.0, 0.0), "{s}");
    }
}

/// **A CROSS leg is badged at the price it can be closed at, never at the account slot's MID** (owner,
/// 2026-11-15): the badge reads `Engine::resolved_position_price` (a long at the bid), the price its equity
/// and margin read, not `Account::mark_of`. With the slot holding the quote's mid 110 and the board nothing,
/// there is no badge (0.0, the unpriced branch); with the board's quote 100 / 120 the long is badged at the
/// bid. mm 0.5, im 0.25, seed 60, cross BTC long 1 @ 100 at the bid 100 → equity 60, margin_used 25:
/// P = (mm·others − pool + q·M·px) / (M·(q − mm·|q|)) = (0 − 60 + 100) / 0.5 = 80. At the slot's mid 110 it
/// read (0 − 60 + 110) / 0.5 = 100.
#[test]
fn a_cross_leg_is_badged_at_its_bid_never_at_the_account_slots_mid() {
    let mut e = engine_with_limits(armed(0.25));
    hold(&mut e, "BTC", PositionEntry { size: 1.0, average_price: 100.0, ..Default::default() });
    // The slot holds the quote's MID, as the core's tick lane (`drive_strategy_tick`) writes it.
    e.account.set_mark_from(vike_model::Venue::Binance, "BTC", 110.0, MarkSource::TradeTick, 0);
    let unpriced = build_at_mm(&e, 60.0, 0.5);
    assert_eq!(unpriced.positions[0].leverage.to_bits(), 4.0_f64.to_bits(), "precondition");
    assert_eq!(unpriced.positions[0].liquidation_price, 0.0, "no board price: no badge");
    e.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTC"),
        100.0,
        120.0,
        0,
    );
    let priced = build_at_mm(&e, 60.0, 0.5);
    let margin_used = priced.portfolio.venues[0].margin_used;
    assert_eq!(margin_used.to_bits(), 25.0_f64.to_bits(), "precondition: priced at the bid");
    assert_eq!(priced.positions[0].liquidation_price.to_bits(), 80.0_f64.to_bits(), "the bid");
}

/// The liq-badge pool loop SKIPS a flat leg under an armed gate: a flat ISOLATED leg that still
/// carries a wallet of 10 does not take it out of the cross pool. mm 0.5, im 0.25, seed 60; cross
/// BTC long 1 @ 100 priced at 100 on the board (the price the pool reads), so equity = seed. Pool 60 → BTC's badge (0 − 60 + 100) / 0.5 = 80. Folding the flat wallet in would make
/// the pool 50 and the badge (0 − 50 + 100) / 0.5 = 100.
#[test]
fn the_liquidation_pool_skips_a_flat_isolated_legs_wallet() {
    let mut e = engine_with_limits(armed(0.25));
    hold(&mut e, "BTC", PositionEntry { size: 1.0, average_price: 100.0, ..Default::default() });
    e.account.set_mark_from(vike_model::Venue::Binance, "BTC", 100.0, MarkSource::VenueMark, 0);
    e.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTC"),
        100.0,
        0,
    );
    let flat_with_wallet = PositionEntry {
        size: 0.0,
        average_price: 50.0,
        margin_mode: vike_model::MarginMode::Isolated,
        isolated_margin: Some(10.0),
        lot: None,
    };
    hold(&mut e, "ETH", flat_with_wallet);
    let snap = build_at_mm(&e, 60.0, 0.5);
    assert_eq!(snap.portfolio.venues[0].equity, 60.0, "precondition: equity is the seed");
    let btc = snap.positions.iter().find(|p| p.symbol == "BTC").unwrap();
    assert_eq!(btc.liquidation_price.to_bits(), 80.0_f64.to_bits());
}

/// An ISOLATED leg with NO wallet (`isolated_margin: None`) still walls its own uPnL off the cross
/// pool, with a wallet of 0. mm 0.5, im 0.25, seed 60; cross BTC long 1 @ 100 priced at 100 on the
/// board (uPnL 0); isolated ETH long 2 @ 50 priced at 60 on the board → uPnL
/// (60 − 50)·2 = 20, equity 80. Pool = 80 − (0 + 20) = 60 → BTC's badge (0 − 60 + 100) / 0.5 = 80
/// (a pool that kept the uPnL would give 40; a wallet other than 0 would move it too). ETH's own
/// badge is the closed form at its rate, long: 50·(1 − 0.25) / (1 − 0.5) = 75, leverage 4.
#[test]
fn the_liquidation_pool_walls_off_a_walletless_isolated_legs_unrealized_pnl() {
    let mut e = engine_with_limits(armed(0.25));
    hold(&mut e, "BTC", PositionEntry { size: 1.0, average_price: 100.0, ..Default::default() });
    e.account.set_mark_from(vike_model::Venue::Binance, "BTC", 100.0, MarkSource::VenueMark, 0);
    e.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTC"),
        100.0,
        0,
    );
    let walletless = PositionEntry {
        size: 2.0,
        average_price: 50.0,
        margin_mode: vike_model::MarginMode::Isolated,
        isolated_margin: None,
        lot: None,
    };
    hold(&mut e, "ETH", walletless);
    e.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Binance, "ETH"),
        60.0,
        0,
    );
    let snap = build_at_mm(&e, 60.0, 0.5);
    assert_eq!(snap.portfolio.venues[0].equity, 80.0, "precondition: ETH's uPnL is in equity");
    let by_symbol = |s: &str| snap.positions.iter().find(|p| p.symbol == s).unwrap();
    assert_eq!(by_symbol("ETH").unrealized, 20.0, "precondition");
    assert_eq!(by_symbol("BTC").liquidation_price.to_bits(), 80.0_f64.to_bits());
    assert_eq!(by_symbol("ETH").liquidation_price.to_bits(), 75.0_f64.to_bits());
    assert_eq!(by_symbol("ETH").leverage.to_bits(), 4.0_f64.to_bits());
}

/// Per-symbol margin ONLY (BTC 0.25, no global rate): the no-override ETH leg is priced into
/// margin_used at the fallback (the max armed rate, 0.25) and its notional sits in the cross pool,
/// but its own view publishes no leverage and no liq price, because `initial_margin_for("ETH")` is `None` under
/// an armed gate (`Some(None)`), which falls to the `_` arm. mm 0.5, seed 60; BTC long 1 @ 100 and
/// ETH long 2 @ 50, each priced and account-marked at its entry → equity 60, margin_used
/// 25 + 25 = 50, cross notional 100 + 100. BTC's badge has ETH's 100 as "others":
/// (0.5·100 − 60 + 100) / 0.5 = 180. Were ETH badged at 0.25 it would read (50 − 60 + 100) / 1 = 90.
#[test]
fn a_no_override_leg_under_per_symbol_margin_is_priced_but_gets_no_badge() {
    let mut im_by_symbol = vike_model::SymbolRows::default();
    im_by_symbol.set_initial_margin(vike_marketdata::Symbol::new("BTC"), 0.25);
    let mut e = engine_with_limits(RiskLimits { symbol_rows: im_by_symbol, ..RiskLimits::new() });
    for (s, size, px) in [("BTC", 1.0, 100.0), ("ETH", 2.0, 50.0)] {
        hold(&mut e, s, PositionEntry { size, average_price: px, ..Default::default() });
        e.price_board.set_mark(
            vike_model::InstrumentKey::new(vike_model::Venue::Binance, s),
            px,
            0,
        );
        e.account.set_mark_from(vike_model::Venue::Binance, s, px, MarkSource::VenueMark, 0);
    }
    let snap = build_at_mm(&e, 60.0, 0.5);
    let vb = &snap.portfolio.venues[0];
    assert_eq!(vb.equity, 60.0, "precondition");
    assert_eq!(vb.margin_used.to_bits(), 50.0_f64.to_bits(), "ETH is priced at the fallback");
    let by_symbol = |s: &str| snap.positions.iter().find(|p| p.symbol == s).unwrap();
    assert_eq!(by_symbol("BTC").leverage.to_bits(), 4.0_f64.to_bits(), "control: BTC is badged");
    assert_eq!(
        by_symbol("BTC").liquidation_price.to_bits(),
        180.0_f64.to_bits(),
        "ETH is in BTC's pool"
    );
    assert_eq!((by_symbol("ETH").leverage, by_symbol("ETH").liquidation_price), (0.0, 0.0));
}
