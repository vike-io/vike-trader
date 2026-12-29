//! The opt-in pre-trade buying-power check (LEAN BuyingPowerModel semantics, RUST-NATIVE —
//! `exec/risk.py` has no margin checks), and that the knob OFF leaves the gate unchanged (the r5
//! risk fixtures pin that separately).

use vike_execution::testing::market_order;
use vike_model::OrderRequest;
use vike_model::RiskLimits;
use vike_model::TradingState;
use vike_risk::{RiskContext, RiskGate};

fn ctx(pos: f64, mark: f64, equity: f64, margin_used: f64, closing_credit: f64) -> RiskContext {
    RiskContext {
        position_size: pos,
        mark_price: mark,
        trading_state: TradingState::Active,
        now_ms: 0,
        equity,
        margin_used,
        closing_credit,
        contract_value: vike_model::ContractValue::default(),
        quote_rate: 1.0,
        quote_stale: false,
        // The ACCOUNT-aggregate ceiling's term: inert here (no gate below arms
        // `max_account_exposure`), spelled out so every field a verdict reads is visible in one
        // place rather than hidden in `..RiskContext::default()`.
        account_exposure_excl_order: 0.0,
        // the open-position limits' counts: inert, likewise (no gate below states one)
        open_positions_excl_symbol: vike_risk::RiskOpenPositions::default(),
    }
}

fn gate(initial_margin: Option<f64>) -> RiskGate {
    RiskGate::new(RiskLimits { initial_margin_requirement: initial_margin, ..RiskLimits::new() })
}

#[test]
fn knob_off_ignores_margin_fields() {
    // zero equity, huge margin used — order still passes with the knob off
    let v = gate(None).check(
        &market_order(vike_order_sessions::test_support::key("t1"), 1, 100.0),
        &ctx(0.0, 50_000.0, 0.0, 1e12, 0.0),
    );
    assert!(v.ok);
}

#[test]
fn open_denied_when_margin_insufficient() {
    // order initial margin = 1 * 100 * 0.1 = 10; free = equity 5 - used 0 = 5 -> deny
    let v = gate(Some(0.1)).check(
        &market_order(vike_order_sessions::test_support::key("t1"), 1, 1.0),
        &ctx(0.0, 100.0, 5.0, 0.0, 0.0),
    );
    assert!(!v.ok);
    assert_eq!(v.to_string(), "insufficient-margin");
}

#[test]
fn open_allowed_when_margin_sufficient() {
    // order initial margin 10; free = 15 - 0 -> ok
    let v = gate(Some(0.1)).check(
        &market_order(vike_order_sessions::test_support::key("t1"), 1, 1.0),
        &ctx(0.0, 100.0, 15.0, 0.0, 0.0),
    );
    assert!(v.ok);
}

#[test]
fn existing_margin_use_counts() {
    // order initial margin 10; free = equity 15 - used 8 = 7 -> deny
    let v = gate(Some(0.1)).check(
        &market_order(vike_order_sessions::test_support::key("t1"), 1, 1.0),
        &ctx(0.0, 100.0, 15.0, 8.0, 0.0),
    );
    assert!(!v.ok);
    assert_eq!(v.to_string(), "insufficient-margin");
}

#[test]
fn pure_reduce_bypasses_even_with_zero_equity() {
    // long 5, sell 3 (LEAN: |holdings| >= |order| on the opposite side never blocks).
    // Opposite side + covered, flag OFF: `is_covered_reduce` admits it, reading no flag.
    let v = gate(Some(0.1)).check(
        &market_order(vike_order_sessions::test_support::key("t1"), -1, 3.0),
        &ctx(5.0, 100.0, 0.0, 1e9, 0.0),
    );
    assert!(v.ok);
}

#[test]
fn flip_uses_closing_credit() {
    // long 5, sell 8: not a pure reduce. order initial margin = 8*100*0.1 = 80.
    // Without credit: free = equity 30 - used 50 = 0 -> denied.
    let no_credit = gate(Some(0.1)).check(
        &market_order(vike_order_sessions::test_support::key("t1"), -1, 8.0),
        &ctx(5.0, 100.0, 30.0, 50.0, 0.0),
    );
    assert!(!no_credit.ok);
    // With the LEAN reversal credit (2 * 5*100*0.1 = 100): free = 30 - 50 + 100 = 80 -> ok
    let credited = gate(Some(0.1)).check(
        &market_order(vike_order_sessions::test_support::key("t1"), -1, 8.0),
        &ctx(5.0, 100.0, 30.0, 50.0, 100.0),
    );
    assert!(credited.ok);
}

#[test]
fn free_bp_haircut_applies() {
    let mut limit = RiskLimits::new();
    limit.initial_margin_requirement = Some(0.1);
    limit.required_free_buying_power_percent = 0.5; // half the equity must stay free
    let mut g = RiskGate::new(limit);
    // order initial margin 10; equity 15 -> free = 15 - 0 - 7.5 = 7.5 -> deny
    let v = g.check(
        &market_order(vike_order_sessions::test_support::key("t1"), 1, 1.0),
        &ctx(0.0, 100.0, 15.0, 0.0, 0.0),
    );
    assert!(!v.ok);
    assert_eq!(v.to_string(), "insufficient-margin");
}

#[test]
fn denied_margin_order_consumes_no_rate_slot() {
    let mut limit = RiskLimits::new();
    limit.initial_margin_requirement = Some(0.1);
    limit.max_orders_per_window = Some(1);
    let mut g = RiskGate::new(limit);
    // first order denied on margin — must NOT consume the single rate slot
    let denied = g.check(
        &market_order(vike_order_sessions::test_support::key("t1"), 1, 1.0),
        &ctx(0.0, 100.0, 5.0, 0.0, 0.0),
    );
    assert!(!denied.ok);
    // second order with margin ok — the slot must still be free
    let ok = g.check(
        &market_order(vike_order_sessions::test_support::key("t1"), 1, 1.0),
        &ctx(0.0, 100.0, 100.0, 0.0, 0.0),
    );
    assert!(ok.ok);
}

#[test]
fn per_symbol_leverage_admits_larger_order() {
    // default 1x (im 1.0) would deny (order initial margin 100 > equity 15); BTCUSDT overridden to 10x passes
    let mut limit = RiskLimits::new();
    limit.initial_margin_requirement = Some(1.0);
    limit.symbol_rows.set_initial_margin(vike_marketdata::Symbol::new("BTCUSDT"), 0.1);
    let v = RiskGate::new(limit).check(
        &market_order(vike_order_sessions::test_support::key("t1"), 1, 1.0),
        &ctx(0.0, 100.0, 15.0, 0.0, 0.0),
    );
    assert!(v.ok); // 10x -> initial margin 10 <= 15
}

// --- The margin bypass requires POSITION COVERAGE, not a bare `reduce_only` flag ---
//
// `is_covered_reduce` needs `side * position < 0`, so it is FALSE on a flat book: a bypass reading
// `reduce_only || is_covered_reduce` would let the caller's FLAG alone admit a mis-tagged entry
// order at any size, buying power never consulted (the min_qty/min_notional floors close the
// same class).

fn reduce_only(side: i32, qty: f64) -> OrderRequest {
    OrderRequest {
        reduce_only: true,
        ..market_order(vike_order_sessions::test_support::key("t1"), side, qty)
    }
}

#[test]
fn flat_book_reduce_only_flag_now_faces_margin() {
    // FLAT book + `reduce_only` = an OPENING order however it is tagged. There is no position
    // for the venue to reduce server-side either, so this gate is the only thing standing.
    // order initial margin = 1 * 100 * 0.1 = 10; free = equity 5 -> deny.
    let v = gate(Some(0.1)).check(&reduce_only(1, 1.0), &ctx(0.0, 100.0, 5.0, 0.0, 0.0));
    assert!(!v.ok, "flat-book reduce_only must not skip buying power");
    assert_eq!(v.to_string(), "insufficient-margin");
}

#[test]
fn flat_book_reduce_only_flag_passes_with_equity() {
    // Same order, sufficient equity: denied only for want of margin, never as a blanket refusal
    // of a flagged order. free = 15 >= initial margin 10 -> ok.
    let v = gate(Some(0.1)).check(&reduce_only(1, 1.0), &ctx(0.0, 100.0, 15.0, 0.0, 0.0));
    assert!(v.ok);
}

#[test]
fn covered_reduce_still_bypasses_margin() {
    // THE REGRESSION PIN. Anti-stranding: a covered close frees margin rather than consuming
    // it, so it must reach the venue even with zero equity and the account fully committed.
    // long 5, sell 3 WITH the flag, and the exact-flatten (sell 5) boundary of `>=` coverage.
    let partial = gate(Some(0.1)).check(&reduce_only(-1, 3.0), &ctx(5.0, 100.0, 0.0, 1e9, 0.0));
    assert!(partial.ok, "covered partial reduce must still bypass margin");
    let exact = gate(Some(0.1)).check(&reduce_only(-1, 5.0), &ctx(5.0, 100.0, 0.0, 1e9, 0.0));
    assert!(exact.ok, "exact flatten is covered (|pos| >= |qty|) and must bypass");
    // short side mirrors it
    let short = gate(Some(0.1)).check(&reduce_only(1, 5.0), &ctx(-5.0, 100.0, 0.0, 1e9, 0.0));
    assert!(short.ok, "covered reduce of a short must still bypass");
}

#[test]
fn uncovered_reversal_with_the_flag_faces_margin() {
    // long 5, sell 8 WITH the flag: |qty| > |position|, so it is NOT covered — it opens 3 on
    // the far side. The flag must not buy it a pass. order initial margin = 8*100*0.1 = 80;
    // free = 30 - 50 = 0 -> deny, as for the unflagged order: the flag changes nothing.
    let flagged = gate(Some(0.1)).check(&reduce_only(-1, 8.0), &ctx(5.0, 100.0, 30.0, 50.0, 0.0));
    assert!(!flagged.ok, "uncovered reversal must face margin even when tagged reduce_only");
    assert_eq!(flagged.to_string(), "insufficient-margin");
    // and with the LEAN reversal credit it passes, same as the unflagged twin
    let credited =
        gate(Some(0.1)).check(&reduce_only(-1, 8.0), &ctx(5.0, 100.0, 30.0, 50.0, 100.0));
    assert!(credited.ok);
}

#[test]
fn margin_knob_off_is_unaffected_by_the_flag() {
    // The whole lane is opt-in: with `initial_margin_requirement` None no buying-power check runs at all,
    // so a flat-book flagged order is admitted.
    let v = gate(None).check(&reduce_only(1, 100.0), &ctx(0.0, 50_000.0, 0.0, 1e12, 0.0));
    assert!(v.ok);
}
