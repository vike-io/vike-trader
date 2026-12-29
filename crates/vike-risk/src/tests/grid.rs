//! The per-symbol price/size grid through the gate: `SymbolGrid` overrides as `check` applies them.
//! The pure lookups and builders (`grid_for`, the two `from_properties`) are tested beside them, in
//! `crates/vike-model/src/risk/limits_tests.rs`.

use super::*;
use vike_marketdata::Symbol;
use vike_model::SymbolGrid;

// ---- per-symbol price/size grid ----

/// **The gate reads an order's per-symbol limits by NUMBER** (`RiskGate::symbol_limits_of`): a slot's first order
/// finds its row and the gate keeps the row's number under the slot; the next order born there reads that row; a
/// release and a re-admission leave the number standing; a number gone STALE (the limits replaced whole, their rows
/// in another order) is found again and kept anew; a slot whose order names another symbol finds that symbol's row;
/// and every answer is the find-by-handle one (`RiskLimits::symbol_limits`).
#[test]
fn the_gate_reads_an_orders_row_by_its_kept_number() {
    let (eth, sol) = (Symbol::new("ETHUSDT"), Symbol::new("SOLUSDT"));
    let mut lim = RiskLimits {
        lot_size: Some(1.0),
        initial_margin_requirement: Some(0.5),
        ..RiskLimits::new()
    };
    lim.symbol_rows.set_initial_margin(sol, 0.25);
    lim.symbol_rows.set_grid(eth, admitted_grid(0.01, 0.001));
    let mut g = RiskGate::new(lim);
    let slot = Some(3);
    let read = |g: &mut RiskGate, key: Symbol| {
        let by_number = g.symbol_limits_of(key, slot);
        assert_eq!(by_number, g.limits.symbol_limits(key), "{key}");
        by_number
    };

    assert_eq!(read(&mut g, eth).grid.lot_size, Some(0.001));
    assert_eq!(
        g.row_hints,
        [u32::MAX, u32::MAX, u32::MAX, 1],
        "ETH's row number, kept under the slot"
    );
    assert!(read(&mut g, eth).on_demand, "read by the kept number");
    // the release and the re-admission: the number stands, the row answers its new facts
    g.limits.symbol_rows.remove_grid(eth);
    assert_eq!(read(&mut g, eth).grid.lot_size, Some(1.0), "released: the scalars");
    g.limits.symbol_rows.set_grid(eth, admitted_grid(0.5, 0.5));
    assert_eq!(read(&mut g, eth).grid.lot_size, Some(0.5));
    assert_eq!(g.row_hints[3], 1, "the same number");

    // the limits replaced whole, ETH's row now first: the kept 1 names SOL's row, is refused by the handle, and
    // ETH's row is found again and kept
    let mut replaced = RiskLimits { lot_size: Some(1.0), ..RiskLimits::new() };
    replaced.symbol_rows.set_grid(eth, admitted_grid(0.1, 0.1));
    replaced.symbol_rows.set_initial_margin(sol, 0.2);
    *g.limits = replaced;
    assert_eq!(read(&mut g, eth).grid.lot_size, Some(0.1), "the stale number falls back");
    assert_eq!(g.row_hints[3], 0, "and the found number is kept");
    // the same slot's order on another symbol: SOL's row, by the handle
    assert_eq!(read(&mut g, sol).initial_margin, Some(0.2));
    // a symbol with no row at all: the defaults, nothing kept for it
    let btc = Symbol::new("BTCUSDT");
    assert_eq!(read(&mut g, btc).grid.lot_size, Some(1.0));
    assert_eq!(g.row_hints[3], 1, "SOL's number stays the slot's last find");
}

fn market_in(symbol: &str, side: i32, qty: f64) -> OrderRequest {
    OrderRequest { symbol: symbol.into(), ..market_order(side, qty) }
}

/// THE BUG THE GRID FIXES. An engine's scalars come from ONE symbol's `SymbolProperties`, so a
/// coarse mount lot is applied to a DIFFERENT symbol's order too: `round_to(0.5, Some(1.0))`
/// is `0.0`, and the gate then denies a perfectly valid order as `"non-positive-size"` — a
/// reason that names nothing about the real cause.
#[test]
fn a_coarse_mount_lot_destroys_a_finer_grid_order_without_an_override() {
    let lim = RiskLimits { lot_size: Some(1.0), ..RiskLimits::new() };
    let v = RiskGate::new(lim).check(&market_in("ETHUSDT", 1, 0.5), &RiskContext::default());
    assert!(!v.ok, "0.5 rounds to 0.0 on a lot of 1.0");
    assert_eq!(v.to_string(), "non-positive-size");
}

/// With ITS OWN grid declared, the same order survives: rounded onto 0.001 rather than 1.0.
#[test]
fn a_declared_symbol_is_rounded_onto_its_own_lot() {
    let mut lim = RiskLimits { lot_size: Some(1.0), ..RiskLimits::new() };
    lim.symbol_rows.set_grid(
        Symbol::new("ETHUSDT"),
        SymbolGrid { lot_size: Some(0.001), ..SymbolGrid::default() },
    );
    let v = RiskGate::new(lim).check(&market_in("ETHUSDT", 1, 0.5), &RiskContext::default());
    assert!(v.ok, "the finer lot must admit it: {v:?}");
    let admitted = v.request.expect("an admitted verdict carries the request");
    assert!((admitted.qty - 0.5).abs() < 1e-12, "qty {} != 0.5", admitted.qty);
}

/// An override is per SYMBOL, not global: the engine's own symbol keeps the scalars.
#[test]
fn an_override_does_not_leak_to_other_symbols() {
    let mut lim = RiskLimits { lot_size: Some(1.0), ..RiskLimits::new() };
    lim.symbol_rows.set_grid(
        Symbol::new("ETHUSDT"),
        SymbolGrid { lot_size: Some(0.001), ..SymbolGrid::default() },
    );
    let v = RiskGate::new(lim).check(&market_order(1, 0.5), &RiskContext::default());
    assert!(!v.ok, "BTCUSDT still rounds on the 1.0 scalar");
}

/// A declared row's FLOORS are its own: a row that states no `min_qty` has none, never the mounted
/// symbol's (an ibkr EUR.USD mount's floor in euros is no floor of an AAPL leg's shares), while the
/// mounted symbol keeps its own floor.
#[test]
fn a_declared_row_with_no_floor_takes_none_of_the_mounts() {
    let mut lim = RiskLimits { lot_size: Some(1.0), min_qty: Some(10.0), ..RiskLimits::new() };
    lim.symbol_rows.set_grid(
        Symbol::new("ETHUSDT"),
        SymbolGrid { lot_size: Some(0.001), ..SymbolGrid::default() },
    );
    let v =
        RiskGate::new(lim.clone()).check(&market_in("ETHUSDT", 1, 0.5), &RiskContext::default());
    assert!(v.ok, "0.5 clears the finer lot and no floor of the mount's: {v:?}");
    let v = RiskGate::new(lim).check(&market_order(1, 5.0), &RiskContext::default());
    assert_eq!(v.to_string(), "below-min-qty", "the mounted symbol keeps its floor of 10");
}

/// **An ibkr EUR.USD mount with an AAPL leg** (the review's case): the leg's row (a cent, one share, no floor)
/// admits a 10-share order the pair's floor would refuse.
#[test]
fn a_ten_share_stock_leg_is_not_refused_at_the_pairs_floor() {
    let pair = vike_model::SymbolProperties {
        tick_size: 0.000_05,
        step_size: 1.0,
        min_qty: 20_000.0,
        ..Default::default()
    };
    let mut lim = RiskLimits::from_properties(&pair);
    let aapl =
        vike_model::SymbolProperties { tick_size: 0.01, step_size: 1.0, ..Default::default() };
    lim.symbol_rows.set_grid(Symbol::new("AAPL"), SymbolGrid::from_properties(&aapl));
    let v = RiskGate::new(lim).check(&market_in("AAPL", 1, 10.0), &RiskContext::default());
    assert!(v.ok, "10 shares are never held to the pair's 20 000: {v:?}");
    let qty = v.request.expect("an admitted verdict carries the request").qty;
    assert!((qty - 10.0).abs() < 1e-12, "qty {qty} != 10");
}

/// A symbol's own floors apply when it declares them.
#[test]
fn a_declared_symbol_uses_its_own_min_quantity() {
    let mut lim = RiskLimits { lot_size: Some(1.0), min_qty: Some(10.0), ..RiskLimits::new() };
    lim.symbol_rows.set_grid(
        Symbol::new("ETHUSDT"),
        SymbolGrid { lot_size: Some(0.001), min_qty: Some(0.1), ..SymbolGrid::default() },
    );
    let v = RiskGate::new(lim).check(&market_in("ETHUSDT", 1, 0.5), &RiskContext::default());
    assert!(v.ok, "its own 0.1 floor admits 0.5: {v:?}");
}

// ---- an order judged on its OWN symbol (decision 0173) ----

/// An `AdmitSymbol` row: the grid plus the `on_demand` marker the engine sets.
fn admitted_grid(tick: f64, lot: f64) -> SymbolGrid {
    SymbolGrid {
        tick_size: Some(tick),
        lot_size: Some(lot),
        on_demand: true,
        ..SymbolGrid::default()
    }
}

/// A stop carries `trigger_price` and no `price`: the collar judges the trigger, and it must round
/// it on the ORDER symbol's tick. On the engine-wide tick of 1.0 a 100.4 trigger rounded to 100.0
/// and slipped inside a 0.3 band that its own 0.01 tick puts it outside of.
#[test]
fn the_collar_rounds_a_trigger_on_the_order_symbols_tick() {
    let mut lim = RiskLimits {
        tick_size: Some(1.0),
        price_collar: Some(vike_model::PriceCollar { percent: 0.003, abs_floor: 0.0 }),
        ..RiskLimits::new()
    };
    lim.symbol_rows.set_grid(Symbol::new("ETHUSDT"), admitted_grid(0.01, 0.001));
    let ctx = RiskContext { mark_price: 100.0, ..RiskContext::default() };
    let stop = |symbol: &str| OrderRequest {
        order_type: vike_model::OrderType::Stop,
        trigger_price: Some(100.4),
        ..market_in(symbol, 1, 1.0)
    };
    let mut g = RiskGate::new(lim);
    let v = g.check(&stop("ETHUSDT"), &ctx);
    assert!(!v.ok && v.to_string() == "price-collar", "0.4 off the mark on a 0.01 tick: {v:?}");
    // The mounted symbol keeps the scalar tick: a SELL stop at 100.4 goes down to 100.0, inside the band.
    let sell = OrderRequest { side: -1, ..stop("BTCUSDT") };
    assert!(g.check(&sell, &ctx).ok, "the mounted symbol is judged on its own tick");
    // A BUY stop at 100.4 goes UP to 101.0 (`trigger_on_grid`), and the collar judges the trigger it sends.
    let v = g.check(&stop("BTCUSDT"), &ctx);
    assert!(!v.ok && v.to_string() == "price-collar", "a buy stop is judged at 101: {v:?}");
}

// ---- a TRIGGER goes on the grid by the order's side (decision 0269 row 27, the owner's G1) ----

/// The trigger the gate lets out for a `kind` order of `side` at `trigger`, on a 0.01 tick.
fn sent_trigger(kind: vike_model::OrderType, side: i32, trigger: f64) -> Option<f64> {
    let lim = RiskLimits { tick_size: Some(0.01), ..RiskLimits::new() };
    let req =
        OrderRequest { order_type: kind, trigger_price: Some(trigger), ..market_order(side, 1.0) };
    let ctx = RiskContext { mark_price: 100.0, ..RiskContext::default() };
    let v = RiskGate::new(lim).check(&req, &ctx);
    v.request.unwrap_or_else(|| panic!("admitted: {:?}", v.refusal)).trigger_price
}

/// A stop's trigger between two ticks goes AWAY from the market, a buy up and a sell down, so it never
/// fires before the level its author stated; a stop-limit's and a take-profit's go as a limit's price, a
/// buy down and a sell up. The same stop then rests at the same price on every venue (the venues' own
/// rules disagreed: truncation, nearest, the limit rule, refusal).
#[test]
fn a_trigger_between_two_ticks_goes_on_the_grid_by_the_side_of_the_order() {
    use vike_model::OrderType::{Stop, StopLimit, TakeProfit};
    assert_eq!(sent_trigger(Stop, 1, 100.005), Some(100.01), "a buy stop goes up");
    assert_eq!(sent_trigger(Stop, -1, 99.995), Some(99.99), "a sell stop goes down");
    assert_eq!(
        sent_trigger(StopLimit, 1, 100.005),
        Some(100.0),
        "a stop-limit's trigger as a limit"
    );
    assert_eq!(sent_trigger(StopLimit, -1, 99.995), Some(100.0));
    assert_eq!(sent_trigger(TakeProfit, 1, 99.995), Some(99.99), "a buy take-profit goes down");
    assert_eq!(sent_trigger(TakeProfit, -1, 100.005), Some(100.01), "a sell take-profit goes up");
    assert_eq!(sent_trigger(Stop, 1, 100.01), Some(100.01), "on the grid: as it is");
    assert_eq!(sent_trigger(Stop, -1, 100.01), Some(100.01));
}

/// A LIMIT's price between two ticks goes on the grid in the trader's favour (F1, the owner's «yes» of
/// 2026-12-21): 99.27 on a 0.5 tick is a buy at 99.0 and a sell at 99.5, where the nearest tick put the buy
/// at 99.5, above the price its author stated. A price on the grid stays; a non-finite one is refused before
/// any snap ([`a_price_trigger_or_size_that_is_no_finite_number_is_refused_first_cap_or_no_cap`]).
#[test]
fn a_limit_between_two_ticks_goes_on_the_grid_in_the_traders_favour() {
    let lim = RiskLimits { tick_size: Some(0.5), ..RiskLimits::new() };
    let ctx = RiskContext { mark_price: 100.0, ..RiskContext::default() };
    let mut g = RiskGate::new(lim);
    let mut sent = |side, px| g.check(&limit(side, 1.0, px), &ctx).request.and_then(|r| r.price);
    assert_eq!(sent(1, 99.27), Some(99.0), "a buy limit goes down");
    assert_eq!(sent(-1, 99.27), Some(99.5), "a sell limit goes up");
    assert_eq!(sent(1, 99.5), Some(99.5), "on the grid: as it is");
    assert_eq!(sent(-1, 99.5), Some(99.5));
    assert_eq!(sent(1, f64::INFINITY), None, "refused: a snapped infinity would be a NaN");
}

/// **A price, trigger price or quantity that is no finite number is refused first, cap or no cap** (the owner's «fix»
/// of 2026-12-21): `NaN > cap` is false, so a NaN slipped every comparison, and an unarmed gate sent it. One refusal,
/// `vike_model::non_finite_refusal`'s, naming the field; a modify's new terms meet it too, and a finite order is
/// as before.
#[test]
fn a_price_trigger_or_size_that_is_no_finite_number_is_refused_first_cap_or_no_cap() {
    use vike_model::RefusalOrderTerms::PriceNotFinite;
    let ctx = RiskContext { mark_price: 100.0, ..RiskContext::default() };
    let refusal = |req: &OrderRequest| RiskGate::new(RiskLimits::new()).check(req, &ctx).refusal;
    let nan_trigger = OrderRequest {
        order_type: vike_model::OrderType::Stop,
        trigger_price: Some(f64::NAN),
        ..market_order(1, 1.0)
    };
    for (req, id) in [
        (limit(1, 1.0, f64::NAN), "order.terms.price_not_finite"),
        (limit(-1, 1.0, f64::INFINITY), "order.terms.price_not_finite"),
        (nan_trigger, "order.terms.trigger_price_not_finite"),
        (limit(1, f64::NAN, 100.0), "order.terms.quantity_not_finite"),
    ] {
        let why = refusal(&req).unwrap_or_else(|| panic!("{req:?} is refused"));
        assert!(matches!(why, RefusalExecutionRisk::Terms { .. }), "{why:?}");
        assert_eq!(why.shown_id(), id, "{why}");
    }
    let nan_qty = refusal(&limit(1, f64::NAN, 100.0)).expect("a NaN size");
    assert_eq!(nan_qty.to_string(), "the quantity NaN is not a finite number");
    // a modify's new price: the same refusal
    let mut g = RiskGate::new(RiskLimits::new());
    let modified = g.check_modify(&limit(1, 1.0, f64::INFINITY), &ctx, 0.0);
    let terms = PriceNotFinite { price: f64::INFINITY };
    assert_eq!(modified.refusal, Some(RefusalExecutionRisk::Terms { terms: Box::new(terms) }));
    // a finite order is as it was
    let fine = RiskGate::new(RiskLimits::new()).check(&limit(1, 1.0, 100.0), &ctx);
    assert_eq!(fine.request.map(|r| (r.qty, r.price)), Some((1.0, Some(100.0))));
}

/// The gate's entry asks the non-finite law (`vike_model::non_finite_refusal`) of the order's own numbers: over four
/// kinds and a price, trigger price and size at each edge figure, the gate refuses an order in the law's terms exactly
/// when the law refuses it.
#[test]
fn the_gates_entry_test_refuses_what_the_non_finite_law_refuses() {
    use vike_model::OrderType;
    let ctx = RiskContext { mark_price: 100.0, ..RiskContext::default() };
    let prices = [None, Some(100.0), Some(f64::NAN), Some(f64::INFINITY), Some(f64::NEG_INFINITY)];
    // the gate's refusal in words when it is the terms one, else `None`
    let terms_refusal = |order_type: OrderType, price, trigger_price, qty| {
        let req = OrderRequest { order_type, price, trigger_price, ..market_order(1, qty) };
        let why = RiskGate::new(RiskLimits::new()).check(&req, &ctx).refusal?;
        matches!(why, RefusalExecutionRisk::Terms { .. }).then(|| why.to_string())
    };
    for kind in [OrderType::Market, OrderType::Limit, OrderType::Stop, OrderType::StopLimit] {
        for price in prices {
            for trigger in prices {
                for qty in [1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
                    let law = vike_model::non_finite_refusal(price, trigger, Some(qty));
                    let got = terms_refusal(kind.clone(), price, trigger, qty);
                    let what = format!("{kind} {price:?} {trigger:?} {qty}");
                    assert_eq!(got, law.map(|terms| terms.to_string()), "{what}");
                }
            }
        }
    }
}

/// A float edge never jumps a whole tick: on a 0.01 tick a limit one ulp off a tick (`1.1 * 100.0` is one ulp over
/// 110) goes on that tick, on both sides, and an on-grid price comes back bit for bit.
#[test]
fn a_limit_one_ulp_off_the_grid_goes_on_that_tick_on_both_sides() {
    let lim = RiskLimits { tick_size: Some(0.01), ..RiskLimits::new() };
    let ctx = RiskContext { mark_price: 100.0, ..RiskContext::default() };
    let mut g = RiskGate::new(lim);
    let mut sent = |side, px| g.check(&limit(side, 1.0, px), &ctx).request.and_then(|r| r.price);
    let (over, under) = (1.1 * 100.0, f64::from_bits(110.0f64.to_bits() - 1));
    assert!(over > 110.0 && under < 110.0, "each is one ulp off 110");
    for side in [1, -1] {
        assert_eq!(sent(side, over).map(f64::to_bits), Some(110.0f64.to_bits()), "{side}: over");
        assert_eq!(sent(side, under).map(f64::to_bits), Some(110.0f64.to_bits()), "{side}: under");
        assert_eq!(sent(side, 100.01).map(f64::to_bits), Some(100.01f64.to_bits()), "{side}");
    }
}

/// What the rule leaves alone: a trailing order's trigger is its ACTIVATION (which side it fires on is the
/// venue's), and a trigger the gate has no tick for. (A non-finite trigger is refused before any snap.)
#[test]
fn a_trailing_activation_and_an_unticked_symbol_keep_their_trigger() {
    use vike_model::OrderType::{Stop, Trailing};
    assert_eq!(sent_trigger(Trailing, 1, 100.005), Some(100.005));
    let req =
        OrderRequest { order_type: Stop, trigger_price: Some(100.005), ..market_order(1, 1.0) };
    let v = RiskGate::new(RiskLimits::new()).check(&req, &RiskContext::default());
    assert_eq!(v.request.and_then(|r| r.trigger_price), Some(100.005), "no tick, no grid");
}

/// A RESTING order's trigger (its `price`: the core's held arm, the backtest's book) goes on the grid by
/// the gate's own rule, so a stop the core or the simulator fires waits where a venue would rest it.
#[test]
fn a_resting_orders_trigger_goes_on_the_grid_by_the_gates_rule() {
    use vike_model::{OrderKind, OrderResting};
    let rested = |kind, side, px: f64| {
        let mut o = OrderResting::new(kind, side, 1.0);
        o.price = Some(px);
        working_trigger_on_grid(&mut o, Some(0.01));
        o.price
    };
    assert_eq!(rested(OrderKind::Stop, 1, 100.005), Some(100.01), "a buy stop goes up");
    assert_eq!(rested(OrderKind::Stop, -1, 99.995), Some(99.99), "a sell stop goes down");
    assert_eq!(rested(OrderKind::StopLimit, 1, 100.005), Some(100.0), "a stop-limit as a limit");
    assert_eq!(rested(OrderKind::TakeProfit, -1, 100.005), Some(100.01), "a sell take-profit up");
    assert_eq!(
        rested(OrderKind::Limit, 1, 100.005),
        Some(100.005),
        "a limit's price is no trigger"
    );
    let mut stop = OrderResting::new(OrderKind::Stop, 1, 1.0);
    stop.price = Some(100.005);
    working_trigger_on_grid(&mut stop, None);
    assert_eq!(stop.price, Some(100.005), "no tick, no grid");
}

/// A STOP's modify names its new trigger in `price` (`vike_model::modified_price_is_trigger`), and the gate
/// puts it on the grid the way a submitted stop's trigger goes: a buy up, a sell down, never to nearest.
#[test]
fn a_stops_modified_price_is_its_trigger_and_goes_on_the_grid_as_a_stop() {
    let lim = RiskLimits { tick_size: Some(0.01), ..RiskLimits::new() };
    let modify = |side, px| OrderRequest {
        order_type: vike_model::OrderType::Stop,
        price: Some(px),
        trigger_price: Some(90.0),
        ..market_order(side, 1.0)
    };
    let ctx = RiskContext { mark_price: 100.0, ..RiskContext::default() };
    let mut g = RiskGate::new(lim);
    let sent =
        |g: &mut RiskGate, req| g.check_modify(&req, &ctx, 0.0).request.and_then(|r| r.price);
    assert_eq!(sent(&mut g, modify(1, 100.004)), Some(100.01), "a buy stop goes up, not to 100.00");
    assert_eq!(
        sent(&mut g, modify(-1, 99.996)),
        Some(99.99),
        "a sell stop goes down, not to 100.00"
    );
}

/// A market order carries no price, so on a symbol with no mark its notional is ZERO and every
/// price-based cap passes it. On an admitted symbol that is refused with a reason the operator can
/// act on; the cap it would have escaped is the point.
#[test]
fn a_priceless_order_on_an_admitted_symbol_needs_a_reference_price() {
    let mut lim = RiskLimits { max_notional_per_order: Some(1_000.0), ..RiskLimits::new() };
    lim.symbol_rows.set_grid(Symbol::new("ETHUSDT"), admitted_grid(0.01, 0.001));
    let mut g = RiskGate::new(lim);
    let v = g.check(&market_in("ETHUSDT", 1, 5.0), &RiskContext::default());
    assert!(!v.ok && v.to_string() == "no-reference-price", "no mark, no price: {v:?}");
    // With a mark the notional is real and the cap applies as it always did.
    let ctx = RiskContext { mark_price: 3_000.0, ..RiskContext::default() };
    let v = g.check(&market_in("ETHUSDT", 1, 5.0), &ctx);
    assert!(!v.ok && v.to_string() == "over-max-notional", "5 x 3000 is over the cap: {v:?}");
    assert!(g.check(&market_in("ETHUSDT", 1, 0.1), &ctx).ok, "0.1 x 3000 fits");
    // A limit order carries its own price, but on an admitted symbol that is not a reference: with no
    // mark the collar and the exposure caps would judge it against itself, so it is denied too
    // (decision 0174); with a mark it goes.
    let v = g.check(&limit_in("ETHUSDT", 1, 0.1), &RiskContext::default());
    assert!(
        !v.ok && v.to_string() == "no-reference-price",
        "a limit order is not its own mark: {v:?}"
    );
    assert!(g.check(&limit_in("ETHUSDT", 1, 0.1), &ctx).ok);
}

/// A covered reduce is never stranded by a missing price, as for every other floor.
#[test]
fn a_covered_reduce_on_an_admitted_symbol_needs_no_reference_price() {
    let mut lim = RiskLimits::new();
    lim.symbol_rows.set_grid(Symbol::new("ETHUSDT"), admitted_grid(0.01, 0.001));
    let ctx = RiskContext { position_size: 1.0, ..RiskContext::default() };
    let reduce = OrderRequest { reduce_only: true, ..market_in("ETHUSDT", -1, 1.0) };
    assert!(RiskGate::new(lim).check(&reduce, &ctx).ok, "the close must reach the venue");
}

/// BYTE-IDENTICAL for everything that is not an admitted symbol: the mounted symbol, and a leg a
/// strategy declared at assembly (a grid row WITHOUT the marker) keep passing a priceless order.
#[test]
fn a_priceless_order_elsewhere_is_judged_as_before() {
    let mut lim = RiskLimits::new();
    lim.symbol_rows.set_grid(
        Symbol::new("LEGUSDT"),
        SymbolGrid { lot_size: Some(0.001), ..SymbolGrid::default() },
    );
    let mut g = RiskGate::new(lim);
    assert!(g.check(&market_in("BTCUSDT", 1, 1.0), &RiskContext::default()).ok, "mounted");
    assert!(g.check(&market_in("LEGUSDT", 1, 1.0), &RiskContext::default()).ok, "declared leg");
}

fn limit_in(symbol: &str, side: i32, qty: f64) -> OrderRequest {
    OrderRequest { symbol: symbol.into(), ..limit(side, qty, 3_000.0) }
}

/// **`check_terms` is `check` without the copy**: over every kind, side and grid a submit meets, on and off the
/// grid, admitted and refused (a size that rounds to nothing, the size and notional floors, a reduce-only overshoot,
/// the rate limit), the terms written into the order are `check`'s admitted request field for field, a refusal is
/// `check`'s refusal (lane and words), and both read the same market data.
#[test]
fn check_terms_is_check_without_the_copy() {
    use vike_model::OrderType::{Limit, Market, Stop, StopLimit};
    let limits = [
        RiskLimits::new(),
        RiskLimits {
            tick_size: Some(0.5),
            lot_size: Some(0.01),
            min_qty: Some(0.05),
            min_notional: Some(10.0),
            block_reduce_only_overshoot: true,
            max_orders_per_window: Some(3),
            ..RiskLimits::new()
        },
        RiskLimits { tick_size: Some(0.25), lot_size: Some(1.0), ..RiskLimits::new() },
    ];
    let contexts = [
        RiskContext::default(),
        RiskContext { mark_price: 3_000.0, position_size: 0.3, ..RiskContext::default() },
    ];
    let mut cases = 0;
    for lim in &limits {
        for ctx in &contexts {
            let (mut by_copy, mut in_place) =
                (RiskGate::new(lim.clone()), RiskGate::new(lim.clone()));
            for kind in [Market, Limit, Stop, StopLimit] {
                for side in [1, -1] {
                    for qty in [0.004, 0.03, 0.3, 0.999, 2.5] {
                        for reduce_only in [false, true] {
                            let order = OrderRequest {
                                order_type: kind.clone(),
                                price: (kind != Stop).then_some(2_999.37),
                                trigger_price: matches!(kind, Stop | StopLimit).then_some(3_001.13),
                                reduce_only,
                                ..market_order(side, qty)
                            };
                            let copied = by_copy.check(&order, ctx);
                            let rows = in_place.symbol_limits_of(order.symbol, Some(0));
                            let judged = in_place.check_terms(&order, &rows, ctx);
                            assert_eq!(
                                by_copy.last_verdict_read_market_data(),
                                in_place.last_verdict_read_market_data()
                            );
                            match judged {
                                Ok(terms) => {
                                    assert!(copied.ok, "{order:?}: {copied:?}");
                                    let mut admitted = order.clone();
                                    terms.apply_to(&mut admitted);
                                    assert_eq!(Some(admitted), copied.request, "{order:?}");
                                }
                                Err(refusal) => {
                                    assert!(!copied.ok, "{order:?}");
                                    assert_eq!(
                                        (Some(refusal.denial()), refusal.to_string()),
                                        (copied.denial(), copied.to_string())
                                    );
                                }
                            }
                            cases += 1;
                        }
                    }
                }
            }
        }
    }
    assert_eq!(cases, 480);
}

/// **`check_terms_plain` is `check_terms` of a plain order**: over a market and a limit, both sides, on and off the
/// grid, flat and long, `Active`, `Reducing` and `Halted`, reduce-only or not, admitted and refused (a size that is no
/// number or rounds to nothing, the size and notional floors, the collar, the notional cap, the rate limit, the
/// trading state, a reduce-only overshoot and its lot's round-down), the plain door answers what the full one does,
/// terms or refusal, and both read the same market data. Two gates built alike, one per door, so each takes the same
/// throttle slots. Each order is held plain by the one writer (`vike_model::OrderRequestPlain::write`). What the
/// answers ARE is written out in `the_plain_gate_answers_what_is_written_here` and
/// `the_plain_gate_judges_a_reduce_only_order_as_written_here`.
#[test]
fn check_terms_plain_is_check_terms_of_a_plain_order() {
    let limits = [
        RiskLimits::new(),
        RiskLimits {
            tick_size: Some(0.5),
            lot_size: Some(0.01),
            min_qty: Some(0.05),
            min_notional: Some(10.0),
            block_reduce_only_overshoot: true,
            max_orders_per_window: Some(3),
            ..RiskLimits::new()
        },
        RiskLimits { tick_size: Some(0.25), lot_size: Some(1.0), ..RiskLimits::new() },
        RiskLimits {
            price_collar: Some(vike_model::PriceCollar { percent: 0.10, abs_floor: 0.0 }),
            max_notional_per_order: Some(5_000.0),
            ..RiskLimits::new()
        },
    ];
    let long = |trading_state| RiskContext {
        mark_price: 3_000.0,
        position_size: 0.3,
        trading_state,
        ..RiskContext::default()
    };
    let contexts = [
        RiskContext::default(),
        long(TradingState::Active),
        long(TradingState::Reducing),
        long(TradingState::Halted),
    ];
    let mut cases = 0;
    for lim in &limits {
        for ctx in &contexts {
            for reduce_only in [false, true] {
                let mut full = RiskGate::new(lim.clone());
                let mut plain = RiskGate::new(lim.clone());
                for price in [None, Some(2_999.37), Some(9_000.0)] {
                    for side in [1, -1] {
                        for qty in [0.004, 0.03, 0.3, 0.999, 2.5, f64::NAN] {
                            let mut order = OrderRequest { reduce_only, ..market_order(side, qty) };
                            let order = vike_model::OrderRequestPlain::write(&mut order, price)
                                .expect("a market or a limit at a finite price");
                            let rows = full.symbol_limits_of(order.symbol, Some(0));
                            let by_full = full.check_terms(&order, &rows, ctx);
                            let by_plain = if reduce_only {
                                plain.check_terms_plain_reduce_only(order.lent(), &rows, ctx)
                            } else {
                                plain.check_terms_plain(order.lent(), &rows, ctx)
                            };
                            // by their words: a refusal carrying a size that is no number is not equal to itself
                            assert_eq!(
                                format!("{by_full:?}"),
                                format!("{by_plain:?}"),
                                "{order:?}"
                            );
                            assert_eq!(
                                full.last_verdict_read_market_data(),
                                plain.last_verdict_read_market_data(),
                                "{order:?}"
                            );
                            cases += 1;
                        }
                    }
                }
            }
        }
    }
    assert_eq!(cases, 1152);
}

/// **The plain gate's answers to a REDUCE-ONLY order, WRITTEN OUT** (each checked against the full gate too): the
/// lanes its flag moves. Long 1 on a 0.5 tick and a 0.25 lot that blocks a reduce-only overshoot: a reduce-only sell
/// past the position is refused `reduce-only-overshoot` where the same sell not reduce-only goes; under `Reducing`,
/// which trusts the flag, a reduce-only buy goes where the same buy not reduce-only is refused `reduce-only`; under
/// `Halted`, which trusts no flag, a reduce-only buy is refused `halted` and a covered reduce-only sell goes.
///
/// ⚠ Mutation proof: read the flag as `false` in `RiskGate::judge`'s plain copy whatever `REDUCE_ONLY` says, and the
/// overshoot and `Reducing` rows go red.
#[test]
fn the_plain_gate_judges_a_reduce_only_order_as_written_here() {
    use RefusalOrderDenial as D;
    use TradingState::{Active, Halted, Reducing};
    let lim = RiskLimits {
        tick_size: Some(0.5),
        lot_size: Some(0.25),
        block_reduce_only_overshoot: true,
        ..RiskLimits::new()
    };
    let sent = |price, qty| Ok::<_, D>(crate::GridTerms { price, qty, trigger_price: None });
    // state, reduce-only, side, size, limit price, the answer
    let rows = [
        (Active, true, -1, 2.5, None, Err(D::ReduceOnlyOvershoot)),
        (Active, false, -1, 2.5, None, sent(None, 2.5)),
        (Active, true, -1, 1.0, Some(2_999.37), sent(Some(2_999.5), 1.0)),
        (Reducing, true, 1, 1.0, None, sent(None, 1.0)),
        (Reducing, false, 1, 1.0, None, Err(D::ReduceOnly)),
        (Halted, true, 1, 1.0, None, Err(D::Halted)),
        (Halted, true, -1, 1.0, None, sent(None, 1.0)),
    ];
    for (trading_state, reduce_only, side, qty, price, want) in rows {
        let ctx = RiskContext { position_size: 1.0, trading_state, ..RiskContext::default() };
        let (mut full, mut plain) = (RiskGate::new(lim.clone()), RiskGate::new(lim.clone()));
        let mut order = OrderRequest { reduce_only, ..market_order(side, qty) };
        let order = vike_model::OrderRequestPlain::write(&mut order, price)
            .expect("a market or a limit at a finite price");
        let limits = plain.symbol_limits_of(order.symbol, Some(0));
        let by_plain = if reduce_only {
            plain.check_terms_plain_reduce_only(order.lent(), &limits, &ctx)
        } else {
            plain.check_terms_plain(order.lent(), &limits, &ctx)
        };
        let why = format!(
            "{trading_state:?}, reduce-only {reduce_only}, side {side}, {qty} at {price:?}"
        );
        let got = match &by_plain {
            Ok(terms) => Ok(*terms),
            Err(refusal) => Err(refusal.denial()),
        };
        assert_eq!(got, want, "{why}");
        let by_full = full.check_terms(&order, &limits, &ctx);
        assert_eq!(
            format!("{by_full:?}"),
            format!("{by_plain:?}"),
            "{why}: the full door's answer"
        );
    }
}

/// **The plain gate's answers, WRITTEN OUT** (not read off the full gate; each is checked against it too). Long 1 on
/// a 0.5 tick and a 0.25 lot: a buy limit goes DOWN to its tick and a sell UP, the size to its lot; a size its lot
/// rounds to nothing and a size that is no number are refused. Under `Reducing` a plain order leaves only against the
/// position (a sell, past it too) and a buy is refused `reduce-only`; under `Halted` it leaves only while the
/// position covers it, and a buy or a sell past the position is refused `halted`.
#[test]
fn the_plain_gate_answers_what_is_written_here() {
    use RefusalOrderDenial as D;
    use TradingState::{Active, Halted, Reducing};
    let lim = RiskLimits { tick_size: Some(0.5), lot_size: Some(0.25), ..RiskLimits::new() };
    let sent = |price, qty| Ok::<_, D>(crate::GridTerms { price, qty, trigger_price: None });
    // state, side, size, limit price, the answer
    let rows = [
        (Active, 1, 1.1, Some(2_999.37), sent(Some(2_999.0), 1.0)),
        (Active, -1, 1.1, Some(2_999.37), sent(Some(2_999.5), 1.0)),
        (Active, 1, 2.5, None, sent(None, 2.5)),
        (Active, 1, 0.1, None, Err(D::NonPositiveSize)),
        (Active, -1, f64::NAN, None, Err(D::BrokenTerms)),
        (Reducing, 1, 1.0, None, Err(D::ReduceOnly)),
        (Reducing, -1, 2.5, None, sent(None, 2.5)),
        (Reducing, -1, 0.75, Some(2_999.37), sent(Some(2_999.5), 0.75)),
        (Halted, 1, 1.0, Some(2_999.37), Err(D::Halted)),
        (Halted, -1, 2.5, None, Err(D::Halted)),
        (Halted, -1, 1.0, None, sent(None, 1.0)),
        (Halted, -1, 0.75, Some(2_999.37), sent(Some(2_999.5), 0.75)),
    ];
    for (trading_state, side, qty, price, want) in rows {
        let ctx = RiskContext { position_size: 1.0, trading_state, ..RiskContext::default() };
        let (mut full, mut plain) = (RiskGate::new(lim.clone()), RiskGate::new(lim.clone()));
        let mut order = market_order(side, qty);
        let order = vike_model::OrderRequestPlain::write(&mut order, price)
            .expect("a market or a limit at a finite price");
        let limits = plain.symbol_limits_of(order.symbol, Some(0));
        let by_plain = plain.check_terms_plain(order.lent(), &limits, &ctx);
        let why = format!("{trading_state:?}, side {side}, {qty} at {price:?}");
        let got = match &by_plain {
            Ok(terms) => Ok(*terms),
            Err(refusal) => Err(refusal.denial()),
        };
        assert_eq!(got, want, "{why}");
        let by_full = full.check_terms(&order, &limits, &ctx);
        // by their words: a refusal carrying a size that is no number is not equal to itself
        assert_eq!(
            format!("{by_full:?}"),
            format!("{by_plain:?}"),
            "{why}: the full door's answer"
        );
    }
}

/// **Each lane a plain order can still meet refuses it by the plain gate, WRITTEN OUT** (the rows above arm none of
/// these six): a stale conversion rate, no mark on a gate that requires one, an admitted symbol with no reference
/// price, a price off its band, the symbol's exposure cap, and buying power. One row a lane, on a gate armed with
/// that lane alone, and the full gate answers the same.
///
/// ⚠ Mutation proof: put any one of the six lanes behind `!PLAIN` in `RiskGate::judge` and its row goes red (in a
/// debug build at `check_terms_plain`'s own assert, which judges the order by the full lanes too).
#[test]
fn the_plain_gate_refuses_by_each_lane_a_plain_order_can_meet() {
    use RefusalOrderDenial as D;
    let marked = RiskContext { mark_price: 3_000.0, ..RiskContext::default() };
    let no_mark = RiskContext { mark_price: f64::NAN, ..RiskContext::default() };
    let mut admitted = RiskLimits::new();
    admitted.symbol_rows.set_grid(Symbol::new("ETHUSDT"), admitted_grid(0.01, 0.001));
    let banded = RiskLimits::from_properties(&banded_stock());
    let capped = RiskLimits { max_total_exposure: Some(1_000.0), ..RiskLimits::new() };
    let margined = RiskLimits { initial_margin_requirement: Some(0.1), ..RiskLimits::new() };
    // the lane, the gate's limits and whether it requires a mark, the context, the order (symbol, side, size, limit
    // price), the refusal
    let rows = [
        (
            "a stale rate",
            (RiskLimits::new(), false),
            RiskContext { quote_stale: true, ..marked },
            ("BTCUSDT", 1, 1.0, None),
            D::QuoteRateStale,
        ),
        (
            "no mark where one is required",
            (RiskLimits::new(), true),
            no_mark,
            ("BTCUSDT", 1, 1.0, Some(3_000.0)),
            D::NoMarkForMountedSymbol,
        ),
        (
            "an admitted symbol with no reference price",
            (admitted, false),
            RiskContext::default(),
            ("ETHUSDT", 1, 0.1, Some(3_000.0)),
            D::NoReferencePrice,
        ),
        (
            "a price off its band",
            (banded, false),
            RiskContext::default(),
            ("BTCUSDT", 1, 1.0, Some(200.05)),
            D::BrokenTerms,
        ),
        (
            "the exposure cap",
            (capped, false),
            marked,
            ("BTCUSDT", 1, 2.0, None),
            D::OverMaxExposure,
        ),
        (
            "buying power",
            (margined, false),
            RiskContext { equity: 10.0, ..marked },
            ("BTCUSDT", -1, 2.0, Some(3_000.0)),
            D::InsufficientMargin,
        ),
    ];
    for (lane, (limits, require_mark), ctx, (symbol, side, qty, price), want) in rows {
        let gate = || {
            let mut gate = RiskGate::new(limits.clone());
            gate.require_mark = require_mark;
            gate
        };
        let (mut full, mut plain) = (gate(), gate());
        let mut order = market_in(symbol, side, qty);
        let order = vike_model::OrderRequestPlain::write(&mut order, price)
            .expect("a market or a limit at a finite price");
        let symbol_limits = plain.symbol_limits_of(order.symbol, Some(0));
        let by_plain = plain.check_terms_plain(order.lent(), &symbol_limits, &ctx);
        let got = by_plain.as_ref().map_err(|refusal| refusal.denial());
        assert_eq!(got.err(), Some(want), "{lane}: {by_plain:?}");
        let by_full = full.check_terms(&order, &symbol_limits, &ctx);
        assert_eq!(
            format!("{by_full:?}"),
            format!("{by_plain:?}"),
            "{lane}: the full door's answer"
        );
    }
}

/// **A full close of a position carrying float dust goes out whole on its lot**: long 0.3 less 0.1 sold is
/// `0.19999999999999998` in f64, and long 0.1 plus 0.2 bought is `0.30000000000000004`, which a 0.1 lot sends as 0.2
/// and 0.3, the venue's whole position. Dust under or over the lots is no overshoot, and under a halt no trap: a
/// reduce-only of the book's size, or of the lots the venue holds, passes in every trading state with the overshoot
/// block on or off, a submit and a modify alike, and goes out whole. A modify whose venue takes the TOTAL size, 0.1 of
/// it filled, asks the book's size plus the 0.1, and what is still to execute carries the dust too: it goes out as the
/// whole total. The book's size and the order's are read by the one lot reading (`vike_model::position_on_lot`).
/// **A gate that arms nothing answers by its short copy what every lane answers** (`RiskGate::judge`'s
/// `ARMS_NOTHING`): against a twin armed by a throttle no order reaches (`usize::MAX` orders a window, which arms the
/// gate and refuses nothing), over every kind, side and size a submit or a modify meets (a size that is no number,
/// zero or negative too), flat, long and short, `Active`, `Reducing` and `Halted`, a stale rate or none, reduce-only
/// or not, every door answers the same terms or refusal by the same words, and neither reads market data. Then the
/// lanes the short copy keeps, written out: the trading status and the stale rate, each reading the position.
#[test]
fn an_unarmed_gate_answers_what_every_lane_answers() {
    use RefusalOrderDenial as D;
    use TradingState::{Active, Halted, Reducing};
    use vike_model::OrderType::{Limit, Market, Stop, StopLimit};
    let inert = RiskLimits { max_orders_per_window: Some(usize::MAX), ..RiskLimits::new() };
    let words = |v: &RiskVerdict| format!("{v:?}");
    let mut cases = 0;
    for trading_state in [Active, Reducing, Halted] {
        for position_size in [0.0, 0.3, -0.3] {
            for quote_stale in [false, true] {
                let ctx = RiskContext {
                    position_size,
                    trading_state,
                    quote_stale,
                    ..RiskContext::default()
                };
                let (mut unarmed, mut armed) =
                    (RiskGate::new(RiskLimits::new()), RiskGate::new(inert.clone()));
                assert!(unarmed.arms_nothing() && !armed.arms_nothing());
                for kind in [Market, Limit, Stop, StopLimit] {
                    for side in [1, -1] {
                        for qty in [0.3, 0.2, 0.5, 0.0, -1.0, f64::NAN] {
                            for reduce_only in [false, true] {
                                let order = OrderRequest {
                                    order_type: kind.clone(),
                                    price: (kind != Stop).then_some(2_999.37),
                                    trigger_price: matches!(kind, Stop | StopLimit)
                                        .then_some(3_001.13),
                                    reduce_only,
                                    ..market_order(side, qty)
                                };
                                let why = format!("{ctx:?} {order:?}");
                                let (a, b) =
                                    (unarmed.check(&order, &ctx), armed.check(&order, &ctx));
                                assert_eq!(words(&a), words(&b), "check: {why}");
                                let (a, b) = (
                                    unarmed.check_modify(&order, &ctx, 0.1),
                                    armed.check_modify(&order, &ctx, 0.1),
                                );
                                assert_eq!(words(&a), words(&b), "check_modify: {why}");
                                let rows = unarmed.symbol_limits_of(order.symbol, Some(0));
                                let (a, b) = (
                                    unarmed.check_terms(&order, &rows, &ctx),
                                    armed.check_terms(&order, &rows, &ctx),
                                );
                                assert_eq!(
                                    format!("{a:?}"),
                                    format!("{b:?}"),
                                    "check_terms: {why}"
                                );
                                if matches!(kind, Market | Limit) {
                                    let price = (kind == Limit).then_some(2_999.37);
                                    let mut plain = order.clone();
                                    let plain =
                                        vike_model::OrderRequestPlain::write(&mut plain, price)
                                            .expect("a market or a limit at a finite price");
                                    // a reduce-only plain order has its own door
                                    let door = |gate: &mut RiskGate| {
                                        if reduce_only {
                                            gate.check_terms_plain_reduce_only(
                                                plain.lent(),
                                                &rows,
                                                &ctx,
                                            )
                                        } else {
                                            gate.check_terms_plain(plain.lent(), &rows, &ctx)
                                        }
                                    };
                                    let (a, b) = (door(&mut unarmed), door(&mut armed));
                                    assert_eq!(format!("{a:?}"), format!("{b:?}"), "plain: {why}");
                                }
                                assert!(!unarmed.last_verdict_read_market_data(), "{why}");
                                assert!(!armed.last_verdict_read_market_data(), "{why}");
                                cases += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    assert_eq!(cases, 1_728);
    // the lanes kept, each reading the position: state, position, stale rate, side, size, reduce-only, the answer
    let rows = [
        (Active, 0.0, true, 1, 0.3, false, Err(D::QuoteRateStale)),
        (Active, 0.3, true, -1, 0.3, false, Ok(0.3)),
        (Active, 0.3, true, -1, 0.5, false, Err(D::QuoteRateStale)),
        (Reducing, 0.0, false, -1, 0.3, true, Ok(0.3)),
        (Reducing, 0.0, false, -1, 0.3, false, Err(D::ReduceOnly)),
        (Reducing, 0.3, false, -1, 0.5, false, Ok(0.5)),
        (Halted, 0.0, false, -1, 0.3, true, Err(D::Halted)),
        (Halted, 0.3, false, -1, 0.3, false, Ok(0.3)),
        (Halted, 0.3, false, -1, 0.5, true, Err(D::Halted)),
        (Active, 0.0, false, 1, 0.0, false, Err(D::NonPositiveSize)),
        (Active, 0.0, false, 0, 0.3, false, Err(D::InvalidSide)),
    ];
    for (trading_state, position_size, quote_stale, side, qty, reduce_only, want) in rows {
        let ctx =
            RiskContext { position_size, trading_state, quote_stale, ..RiskContext::default() };
        let order = OrderRequest { reduce_only, ..market_order(side, qty) };
        let mut gate = RiskGate::new(RiskLimits::new());
        let rows = gate.symbol_limits_of(order.symbol, Some(0));
        let got = gate.check_terms(&order, &rows, &ctx);
        let got = got.map(|terms| terms.qty).map_err(|refusal| refusal.denial());
        assert_eq!(got, want, "{ctx:?} {order:?}");
    }
}

#[test]
fn a_full_close_of_a_position_carrying_float_dust_goes_out_whole_on_its_lot() {
    let (down, up) = (0.3 - 0.1, 0.1 + 0.2);
    assert_eq!((down, up), (0.19999999999999998, 0.30000000000000004), "the dust under test");
    assert_eq!(0.4 - 0.1, up, "a total of 0.4 with 0.1 filled leaves the up-dust to execute");
    // a 0.1 lot, and a 1e-8 one (OKX spot's `lotSz`, alpaca crypto) where the dust is past `lot * 1e-9`
    for (lot, block_reduce_only_overshoot) in
        [(0.1, true), (0.1, false), (1e-8, true), (1e-8, false)]
    {
        let lim =
            RiskLimits { lot_size: Some(lot), block_reduce_only_overshoot, ..RiskLimits::new() };
        let mut gate = RiskGate::new(lim);
        for (book, whole, total) in [(down, 0.2, 0.3), (up, 0.3, 0.4)] {
            for trading_state in
                [TradingState::Active, TradingState::Reducing, TradingState::Halted]
            {
                let ctx =
                    RiskContext { position_size: book, trading_state, ..RiskContext::default() };
                for qty in [book, whole] {
                    let close = OrderRequest { reduce_only: true, ..market_order(-1, qty) };
                    let why = format!(
                        "lot {lot}, {book}, {trading_state:?}, block {block_reduce_only_overshoot}, {qty}"
                    );
                    for verdict in [gate.check(&close, &ctx), gate.check_modify(&close, &ctx, 0.0)]
                    {
                        assert!(verdict.ok, "{why}: {verdict:?}");
                        assert_eq!(verdict.request.map(|r| r.qty), Some(whole), "{why}");
                    }
                    let reprice = OrderRequest { qty: qty + 0.1, ..close };
                    let verdict = gate.check_modify(&reprice, &ctx, 0.1);
                    assert!(verdict.ok, "{why}, 0.1 filled: {verdict:?}");
                    assert_eq!(verdict.request.map(|r| r.qty), Some(total), "{why}, 0.1 filled");
                }
            }
        }
    }
}

/// **A full close of a dusty book projects flat** (the symbol exposure cap reads the position on its lot, as every reduce
/// test does): a cap of 0, which admits no exposure at all, passes the close of `0.3 - 0.1` as 0.2 and of `0.1 + 0.2` as
/// 0.3 at a mark of 100, where the raw sum would project `2.8e-15` and `5.6e-15` and refuse it. An opening still meets
/// the cap.
#[test]
fn a_full_close_of_a_dusty_book_projects_flat_under_the_exposure_cap() {
    let lim =
        RiskLimits { lot_size: Some(0.1), max_total_exposure: Some(0.0), ..RiskLimits::new() };
    let mut gate = RiskGate::new(lim);
    for (book, whole) in [(0.3 - 0.1, 0.2), (0.1 + 0.2, 0.3)] {
        let ctx = RiskContext { mark_price: 100.0, position_size: book, ..RiskContext::default() };
        let verdict = gate.check(&market_order(-1, whole), &ctx);
        assert!(verdict.ok, "{book}: {verdict:?}");
    }
    let flat = RiskContext { mark_price: 100.0, ..RiskContext::default() };
    let verdict = gate.check(&market_order(1, 0.1), &flat);
    assert_eq!(verdict.denial(), Some(RefusalOrderDenial::OverMaxExposure), "{verdict:?}");
}

/// **The lots a position holds are counted whole**: a reduce-only modify whose rounded size passes a position ON its lot
/// goes down to that position, never a lot under it. Lot 0.01, long 0.29, a total of 0.395 with 0.105 executed (an
/// executed part off the lot): 0.29 is still to execute as asked, and the total rounds to 0.4, which leaves 0.295. The
/// round-down counts the 0.29 held as 29 lots (`0.29 * 100` is `28.999999999999996` in f64, which a bare floor takes to
/// 28), so 0.29 more goes out beside the executed 0.105.
#[test]
fn a_reduce_only_rounded_past_a_position_on_its_lot_goes_down_to_the_whole_position() {
    let lim =
        RiskLimits { lot_size: Some(0.01), block_reduce_only_overshoot: true, ..RiskLimits::new() };
    let mut gate = RiskGate::new(lim);
    for (side, position_size) in [(-1, 0.29), (1, -0.29)] {
        for trading_state in [TradingState::Active, TradingState::Reducing, TradingState::Halted] {
            let ctx = RiskContext { position_size, trading_state, ..RiskContext::default() };
            let modify = OrderRequest { reduce_only: true, ..market_order(side, 0.395) };
            let verdict = gate.check_modify(&modify, &ctx, 0.105);
            let why = format!("{position_size}, {trading_state:?}: {verdict:?}");
            let more = verdict.request.map(|r| r.qty - 0.105).expect(&why);
            assert!((more - 0.29).abs() < 1e-12, "{why}");
        }
    }
}

/// **A reprice of a partly filled full exit keeps its whole total** (a venue whose modify takes the TOTAL size: binance,
/// okx, bybit). Lot 0.01, long 0.39 with a reduce-only sell of 0.39 resting, 0.1 of it filled: the book is
/// `0.29000000000000004`, and the reprice asks 0.39 with 0.1 done. What is still to execute is that same dust, so it is
/// read on the lot as the book is: the total 0.39 goes out (never 0.38, a lot short), in every trading state, the
/// overshoot block on or off, long or short. On a 0.1 lot and a 1e-8 one, `0.4 - 0.1` and a total of 0.4 likewise.
#[test]
fn a_reprice_of_a_partly_filled_full_exit_keeps_its_whole_total() {
    for (lot, long, total) in [(0.01, 0.39, 0.39), (0.1, 0.4, 0.4), (1e-8, 0.4, 0.4)] {
        let book = long - 0.1;
        for block_reduce_only_overshoot in [true, false] {
            let lim = RiskLimits {
                lot_size: Some(lot),
                block_reduce_only_overshoot,
                ..RiskLimits::new()
            };
            let mut gate = RiskGate::new(lim);
            for (side, position_size) in [(-1, book), (1, -book)] {
                for trading_state in
                    [TradingState::Active, TradingState::Reducing, TradingState::Halted]
                {
                    let ctx =
                        RiskContext { position_size, trading_state, ..RiskContext::default() };
                    let reprice = OrderRequest { reduce_only: true, ..market_order(side, total) };
                    let why = format!(
                        "lot {lot}, {position_size}, {trading_state:?}, block {block_reduce_only_overshoot}"
                    );
                    let verdict = gate.check_modify(&reprice, &ctx, 0.1);
                    assert!(verdict.ok, "{why}: {verdict:?}");
                    assert_eq!(verdict.request.map(|r| r.qty), Some(total), "{why}");
                }
            }
        }
    }
}

/// **A real overshoot is still one**: past a lot multiple by more than the lot's dust (0.3 and a millionth of the lot,
/// a 0.1 one or a 1e-8 one, against a position of 0.3 or its up-dust `0.30000000000000004`) the order is no full close.
/// Under a halt it is refused `halted` whatever the overshoot block says; with the block on it is refused
/// `reduce-only-overshoot` in the other two states.
#[test]
fn a_reduce_only_past_its_lots_dust_is_still_an_overshoot() {
    for (lot, block_reduce_only_overshoot) in
        [(0.1, true), (0.1, false), (1e-8, true), (1e-8, false)]
    {
        let over = 0.3 + lot * 1e-6;
        let lim =
            RiskLimits { lot_size: Some(lot), block_reduce_only_overshoot, ..RiskLimits::new() };
        let mut gate = RiskGate::new(lim);
        for book in [0.3, 0.1 + 0.2] {
            for trading_state in
                [TradingState::Active, TradingState::Reducing, TradingState::Halted]
            {
                let expected = match trading_state {
                    TradingState::Halted => Some(RefusalOrderDenial::Halted),
                    _ if block_reduce_only_overshoot => {
                        Some(RefusalOrderDenial::ReduceOnlyOvershoot)
                    }
                    _ => continue,
                };
                let ctx =
                    RiskContext { position_size: book, trading_state, ..RiskContext::default() };
                let close = OrderRequest { reduce_only: true, ..market_order(-1, over) };
                let why = format!(
                    "lot {lot}, {book}, {trading_state:?}, block {block_reduce_only_overshoot}"
                );
                for verdict in [gate.check(&close, &ctx), gate.check_modify(&close, &ctx, 0.0)] {
                    assert!(!verdict.ok, "{why}: {verdict:?}");
                    assert_eq!(verdict.denial(), expected, "{why}");
                }
            }
        }
    }
}

/// **A reduce-only size its lot rounds past the position goes DOWN to the lots the position holds**: with a 5.0 lot, a
/// reduce-only 18 against a position of 18 would go out as 20, which opens 2 on a venue with no native reduce-only. A
/// submit and a modify (both through `RiskGate::judge`) send 15 instead, long or short, in every trading state, and the
/// 3 under one lot stays. A modify keeps its executed part: 5 of a 23 filled, the 18 left would go out as 20 more, and
/// goes as 15 (20 in all). A position of 3 holds no whole lot: refused, naming the 3 that stays and the lot. An order on
/// the lot and covered goes as it is, and with the flag off the rounded 20 goes out as before.
#[test]
fn a_reduce_only_size_its_lot_rounds_past_the_position_goes_down_to_the_lots_it_holds() {
    let lim = |block_reduce_only_overshoot| RiskLimits {
        lot_size: Some(5.0),
        block_reduce_only_overshoot,
        ..RiskLimits::new()
    };
    let reduce = |side, qty| OrderRequest { reduce_only: true, ..market_order(side, qty) };
    let sent = |v: RiskVerdict| v.request.map(|r| r.qty);
    let mut gate = RiskGate::new(lim(true));
    for (side, position_size) in [(-1, 18.0), (1, -18.0)] {
        for trading_state in [TradingState::Active, TradingState::Reducing, TradingState::Halted] {
            let ctx = RiskContext { position_size, trading_state, ..RiskContext::default() };
            let order = reduce(side, 18.0);
            let why = format!("{position_size}, {trading_state:?}");
            assert_eq!(sent(gate.check(&order, &ctx)), Some(15.0), "{why}");
            assert_eq!(sent(gate.check_modify(&order, &ctx, 0.0)), Some(15.0), "{why}");
        }
    }
    let ctx = RiskContext { position_size: 18.0, ..RiskContext::default() };
    assert_eq!(
        sent(gate.check_modify(&reduce(-1, 23.0), &ctx, 5.0)),
        Some(20.0),
        "5 done, 15 more"
    );
    let small = RiskContext { position_size: 3.0, ..RiskContext::default() };
    for verdict in
        [gate.check(&reduce(-1, 3.0), &small), gate.check_modify(&reduce(-1, 3.0), &small, 0.0)]
    {
        let stays = RefusalExecutionRisk::ReduceOnlyOvershoot { position: 3.0, lot: 5.0 };
        assert_eq!(verdict.refusal, Some(stays), "{verdict:?}");
        assert_eq!(verdict.denial(), Some(RefusalOrderDenial::ReduceOnlyOvershoot));
    }
    assert_eq!(sent(gate.check(&reduce(-1, 15.0), &ctx)), Some(15.0), "on the lot and covered");
    let unblocked = RiskGate::new(lim(false)).check(&reduce(-1, 18.0), &ctx);
    assert_eq!(sent(unblocked), Some(20.0), "the flag off: as before");
}

/// A stock whose market rule's bands the datahub's row carries (an IBKR rule, `vike_model::GridTickBands`): a cent below
/// 10, 0.05 to 100, 0.1 above. Its facts were read at 50, so its row's tick is 0.05.
fn banded_stock() -> vike_model::SymbolProperties {
    let tier = |above_price, tick_size| vike_model::GridTickTier { above_price, tick_size };
    let bands =
        vike_model::GridTickBands::new(&[tier(0.0, 0.01), tier(10.0, 0.05), tier(100.0, 0.1)])
            .expect("a valid table");
    vike_model::SymbolProperties { tick_size: 0.05, step_size: 1.0, ..Default::default() }
        .with_tick_scheme(vike_model::GridTickScheme::banded(0.05, bands).expect("a base tick"))
}

/// **The gate judges an order's price on the band it falls in** (one law: no bridge keeps a copy): the stock's facts
/// were read at 50 (a tick of 0.05), it trades at 200 now, where the venue moves in steps of 0.1. A limit at 200.05 is on
/// the row's tick and off the band, refused `BrokenTerms` (`execution.risk.price_off_band`) with the band's tick, a submit, a modify, a stop's trigger
/// and an adjustment's level alike, on the mounted symbol and on a leg; 200.1 and 50.05 pass, a market order has no
/// price to judge, and the same symbol with no bands is judged as it always was, until bands are written into its limits.
#[test]
fn an_off_band_price_is_refused_by_the_gate_with_the_bands_tick() {
    let stock = banded_stock();
    let ctx = RiskContext::default();
    let refused_on_the_band = |v: &RiskVerdict| {
        assert!(!v.ok, "{v:?}");
        assert!(
            matches!(v.refusal, Some(RefusalExecutionRisk::BrokenTerms { tick, .. }) if tick == 0.1),
            "{v:?}"
        );
        assert_eq!(v.denial(), Some(RefusalOrderDenial::BrokenTerms));
        assert!(v.to_string().starts_with("price-off-band: "), "{v}");
    };
    let mut mounted = RiskGate::new(RiskLimits::from_properties(&stock));
    refused_on_the_band(&mounted.check(&limit(1, 1.0, 200.05), &ctx));
    refused_on_the_band(&mounted.check_modify(&limit(1, 1.0, 200.05), &ctx, 0.0));
    let stop = OrderRequest {
        order_type: vike_model::OrderType::Stop,
        trigger_price: Some(250.05),
        ..market_order(1, 1.0)
    };
    refused_on_the_band(&mounted.check(&stop, &ctx));
    let adjust = vike_model::OrderStopAdjust {
        at: 300.05,
        to: vike_model::OrderStopAdjustTo::Stop { stop: 210.0 },
    };
    let adjusted =
        OrderRequest { trigger_price: Some(250.0), adjust: Some(adjust), ..stop.clone() };
    refused_on_the_band(&mounted.check(&adjusted, &ctx));
    for on in [limit(1, 1.0, 200.1), limit(-1, 1.0, 50.05), market_order(1, 1.0)] {
        assert!(mounted.check(&on, &ctx).ok, "{on:?}");
    }

    let mut leg = RiskLimits { tick_size: Some(0.5), lot_size: Some(1.0), ..RiskLimits::new() };
    leg.symbol_rows.set_grid(Symbol::new("SAP"), SymbolGrid::from_properties(&stock));
    let mut on_a_leg = RiskGate::new(leg);
    let sap = |px| OrderRequest { symbol: "SAP".into(), ..limit(1, 1.0, px) };
    refused_on_the_band(&on_a_leg.check(&sap(200.05), &ctx));
    assert!(on_a_leg.check(&sap(200.1), &ctx).ok);

    let flat = vike_model::SymbolProperties { tick_scheme: None, ..stock };
    let mut unbanded = RiskGate::new(RiskLimits::from_properties(&flat));
    assert!(unbanded.check(&limit(1, 1.0, 200.05), &ctx).ok, "no bands: the row's tick alone");
    // the gate kept that its limits hold no bands; a write of them forgets it, so bands written in judge at once
    unbanded.limits.tick_bands = RiskLimits::from_properties(&stock).tick_bands;
    refused_on_the_band(&unbanded.check(&limit(1, 1.0, 200.05), &ctx));
}

/// **A modify on a gate that arms the grid alone takes the full lanes' terms** (`RiskGate::modify_terms_on_grid`, a
/// history core's plain modify): over no grid and a tick and a lot (the engine's, and a leg row's of its own), limits and
/// stops of both sides, sizes and prices on and off the grid, its terms are bit for bit the ones `check_modify` admits
/// the order at as modified, and it reads no market data. Every case where the full lanes may refuse or read more is
/// `None`: an armed knob, the mark floor, a status that is not `Active`, a stale rate, a number that is no number, a
/// side that is not ±1 and a size the lot leaves at zero.
#[test]
fn a_modify_on_a_grid_alone_gate_takes_the_full_lanes_terms() {
    use vike_model::{OrderType, TradingState};
    let active = (TradingState::Active, false);
    let leg = Symbol::new("GRIDLEG");
    let mut gridded = RiskLimits { tick_size: Some(0.5), lot_size: Some(0.1), ..RiskLimits::new() };
    let row = SymbolGrid { tick_size: Some(0.01), lot_size: Some(1.0), ..SymbolGrid::default() };
    gridded.symbol_rows.set_grid(leg, row);
    let stop = |side, qty, trigger| OrderRequest {
        order_type: OrderType::Stop,
        trigger_price: Some(trigger),
        ..market_order(side, qty)
    };
    let bits = |t: (Option<f64>, f64, Option<f64>)| {
        (t.0.map(f64::to_bits), t.1.to_bits(), t.2.map(f64::to_bits))
    };
    for limits in [RiskLimits::new(), gridded.clone()] {
        let mut gate = RiskGate::new(limits);
        for (side, symbol) in [(1, None), (-1, None), (1, Some(leg)), (-1, Some(leg))] {
            // a stop's new price rides as its trigger, the resting trigger beside it (the engine's projection)
            let cases = [
                (limit(side, 1.0, 100.0), (1.3, Some(101.26), None)),
                (limit(side, 1.0, 100.0), (2.0, Some(99.0), None)),
                (stop(side, 1.0, 90.0), (1.0, Some(91.37), Some(90.0))),
                (stop(side, 1.0, 90.0), (0.75, None, Some(88.88))),
            ];
            for (resting, projected) in cases {
                let resting = match symbol {
                    Some(symbol) => OrderRequest { symbol, ..resting },
                    None => resting,
                };
                let terms = gate.modify_terms_on_grid(&resting, projected, active);
                let terms = terms.unwrap_or_else(|| panic!("{resting:?} at {projected:?}"));
                assert!(!gate.last_verdict_read_market_data());
                let mut modified = resting.clone();
                (modified.qty, modified.price, modified.trigger_price) = projected;
                let full = gate.check_modify(&modified, &RiskContext::default(), 0.0);
                let full = full.request.expect("the full lanes admit it");
                assert_eq!(
                    bits((terms.price, terms.qty, terms.trigger_price)),
                    bits((full.price, full.qty, full.trigger_price)),
                    "{resting:?} at {projected:?}"
                );
            }
        }
    }
    let resting = limit(1, 1.0, 100.0);
    let projected = (1.0, Some(101.0), None);
    let armed = RiskLimits { min_qty: Some(0.5), ..gridded.clone() };
    assert_eq!(RiskGate::new(armed).modify_terms_on_grid(&resting, projected, active), None);
    let mut marked = RiskGate::new(gridded.clone());
    marked.require_mark = true;
    assert_eq!(marked.modify_terms_on_grid(&resting, projected, active), None, "the mark floor");
    let mut gate = RiskGate::new(gridded);
    for state in [
        (TradingState::Halted, false),
        (TradingState::Reducing, false),
        (TradingState::Active, true),
    ] {
        assert_eq!(gate.modify_terms_on_grid(&resting, projected, state), None, "{state:?}");
    }
    for asked in
        [(f64::NAN, Some(101.0), None), (1.0, Some(f64::INFINITY), None), (0.04, Some(101.0), None)]
    {
        assert_eq!(gate.modify_terms_on_grid(&resting, asked, active), None, "{asked:?}");
    }
    assert_eq!(
        gate.modify_terms_on_grid(&limit(0, 1.0, 100.0), projected, active),
        None,
        "no side"
    );
    assert!(
        gate.modify_terms_on_grid(&resting, projected, active).is_some(),
        "the gate still admits"
    );
}
