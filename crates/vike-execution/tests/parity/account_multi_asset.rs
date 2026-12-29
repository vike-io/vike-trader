//! Phase A gate: the ADDITIVE per-asset ledger (accounting-upgrade design, parity law A1).
//! Asserts the new `balances_by_asset` map AND that the oracle's scalar
//! collapse (`balance`, `balance_mode`) is untouched on every `apply_account_state` path —
//! the byte-level scalar pins stay with `account_parity.rs`; this file guards the new
//! surface and the merge (upsert) semantics venue partial frames rely on.

use vike_execution::{Account, BalanceMode};
use vike_model::Venue;
use vike_model::events::{AccountState, FillEvent, PositionLiquidated, PositionSide};
use vike_order_sessions::test_support::key;

fn account() -> Account {
    Account::new(1.0, Venue::Binance, None, BalanceMode::Delta)
}

/// Per-test-process counter so every `fill(..)` (a binance BTCUSDT buy of 1@100, signed
/// `commission` in `asset`; empty `asset` = no commission currency surfaced) carries a DISTINCT
/// `trade_id`: `apply_fill` is idempotent per `trade_id`, so a shared id would refuse the second
/// fill of a sequence, as a real venue stream would.
static FILL_SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn fill(asset: &str, commission: f64) -> FillEvent {
    let n = FILL_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    FillEvent {
        trade_id: vike_model::events::TradeId::prefixed("t", n),
        order_client_id: key("c1"),
        venue: Venue::Binance,
        symbol: "BTCUSDT".into(),
        side: 1,
        last_qty: 1.0,
        last_price: 100.0,
        commission,
        commission_asset: vike_model::Asset::from_word(asset),
        liquidity_side: String::new().into(),
        timestamp: 0,
        mark_price: None,
        position_side: vike_model::events::PositionSide::Both,
    }
}

fn state(balances: &[(&str, f64)]) -> AccountState {
    AccountState {
        venue: Venue::Binance,
        balances: balances
            .iter()
            .map(|(a, q)| (vike_model::Asset::from_word(a).expect("an asset"), *q))
            .collect(),
        timestamp: 0,
        route_key: None,
    }
}

#[test]
fn quote_match_path_writes_ledger_and_keeps_scalar() {
    let mut a = account();
    a.apply_account_state(&state(&[("BTC", 2.0), ("USDT", 1_000.0)]), vike_model::Asset::USDT);
    // scalar collapse: quote match wins — unchanged oracle behavior
    assert_eq!(a.balance, 1_000.0);
    assert_eq!(a.balance_mode, BalanceMode::Authoritative);
    // every pair remembered, venue-given order
    let got: Vec<(&str, f64)> = a.balances_by_asset.iter().map(|(k, v)| (k.word(), *v)).collect();
    assert_eq!(got, vec![("BTC", 2.0), ("USDT", 1_000.0)]);
}

#[test]
fn single_balance_path_writes_ledger() {
    let mut a = account();
    a.apply_account_state(&state(&[("USDC", 500.0)]), vike_model::Asset::USDT);
    assert_eq!(a.balance, 500.0); // single-balance fallback — oracle behavior
    assert_eq!(a.balances_by_asset.get(&vike_model::Asset::USDC), Some(&500.0));
}

/// FEES-AUDIT 2026-10-26 §4.8 c. Binance's ACCOUNT_UPDATE / outboundAccountPosition lists only the
/// CHANGED assets, so a commission paid in BNB arrives as `[BNB]` alone. That lone row used to be written
/// into `balance` whatever it was called (half a BNB read as half a dollar). It is REPORTED in the
/// per-asset ledger and adopts nothing.
#[test]
fn a_lone_balance_in_another_asset_is_reported_and_adopts_nothing() {
    let mut a = account();
    a.apply_account_state(&state(&[("USDT", 1_000.0)]), vike_model::Asset::USDT);
    let sync = a.realized_pnl_at_balance_sync;
    a.apply_account_state(&state(&[("BNB", 0.5)]), vike_model::Asset::USDT);
    assert_eq!(a.balance, 1_000.0, "the dollar ledger did not become half a BNB");
    assert_eq!(a.balance_mode, BalanceMode::Authoritative);
    assert_eq!(a.realized_pnl_at_balance_sync, sync, "a skipped frame is not a reseed");
    assert_eq!(
        a.balances_by_asset.get(&vike_model::Asset::from_word("BNB").expect("an asset")),
        Some(&0.5),
        "...but it is reported"
    );

    // on a fresh Delta account it flips nothing at all
    let mut fresh = account();
    fresh.apply_account_state(&state(&[("BTC", 2.0)]), vike_model::Asset::USDT);
    assert_eq!((fresh.balance, fresh.balance_mode), (0.0, BalanceMode::Delta));
    assert_eq!(fresh.realized_pnl_at_balance_sync, None);
    assert_eq!(
        fresh.balances_by_asset.get(&vike_model::Asset::from_word("BTC").expect("an asset")),
        Some(&2.0)
    );
}

/// The lone-balance guard is "the ledger's MONEY", not "the string `USDT`": a dollar label against a
/// dollar label is adopted (dukascopy's one `USD` frame on an engine whose `quote_asset` is still the
/// constructor's `USDT` guess; a `USDC`-margined wallet), and a lone balance NAMED the quote is.
#[test]
fn a_lone_dollar_label_is_still_the_dollar_ledger() {
    for (asset, quote) in [("USD", "USDT"), ("USDC", "USDT"), ("USDT", "USD"), ("USDT", "USDT")] {
        let mut a = account();
        a.apply_account_state(
            &state(&[(asset, 250.0)]),
            vike_model::Asset::from_word(quote).expect("an asset"),
        );
        assert_eq!(a.balance, 250.0, "{asset} against {quote}");
        assert_eq!(a.balance_mode, BalanceMode::Authoritative, "{asset} against {quote}");
    }
    // a non-dollar quote adopts its own asset only
    let mut eur = account();
    eur.apply_account_state(
        &state(&[("EUR", 90.0)]),
        vike_model::Asset::from_word("EUR").expect("an asset"),
    );
    assert_eq!(eur.balance, 90.0);
    let mut other = account();
    other.apply_account_state(
        &state(&[("USD", 90.0)]),
        vike_model::Asset::from_word("EUR").expect("an asset"),
    );
    assert_eq!(other.balance, 0.0, "a dollar frame is not a euro ledger");
}

#[test]
fn sum_fallback_path_writes_ledger() {
    let mut a = account();
    a.apply_account_state(
        &state(&[("USDC", 100.0), ("DAI", 200.0), ("BUSD", 300.0)]),
        vike_model::Asset::USDT,
    );
    assert_eq!(a.balance, 600.0); // compensated_sum fallback — oracle behavior (mixed-asset footgun)
    assert_eq!(a.balances_by_asset.len(), 3);
    // the ledger carries the truth the scalar collapse loses
    assert_eq!(
        a.balances_by_asset.get(&vike_model::Asset::from_word("DAI").expect("an asset")),
        Some(&200.0)
    );
}

#[test]
fn partial_frames_merge_not_wipe() {
    let mut a = account();
    a.apply_account_state(&state(&[("BTC", 2.0), ("USDT", 1_000.0)]), vike_model::Asset::USDT);
    // Binance outboundAccountPosition style: only the changed asset arrives
    a.apply_account_state(&state(&[("USDT", 900.0)]), vike_model::Asset::USDT);
    assert_eq!(a.balance, 900.0);
    assert_eq!(
        a.balances_by_asset.get(&vike_model::Asset::from_word("BTC").expect("an asset")),
        Some(&2.0)
    ); // survived the partial frame
    assert_eq!(a.balances_by_asset.get(&vike_model::Asset::USDT), Some(&900.0));
}

#[test]
fn fill_commission_attributes_the_commission_asset() {
    let mut a = account();
    a.apply_fill(&fill("BNB", 0.5)); // paid 0.5 BNB in commissions
    // commissions_by_asset is the per-asset twin of the `commissions_paid` scalar: SAME sign convention
    // (>0 = paid), so 0.5 BNB paid reads as +0.5.
    assert_eq!(
        a.commissions_by_asset.get(&vike_model::Asset::from_word("BNB").expect("an asset")),
        Some(&0.5)
    );
}

#[test]
fn fills_do_not_touch_the_balances_ledger() {
    // INVARIANT: balances_by_asset is the authoritative HOLDINGS mirror, written ONLY by
    // apply_account_state (venue snapshots). Commission attribution lives in the separate
    // commissions_by_asset map, so a commission never masquerades as a (negative) holding.
    let mut a = account();
    a.apply_fill(&fill("BNB", 0.5));
    assert!(a.balances_by_asset.is_empty());
}

#[test]
fn fill_commission_leaves_the_scalar_fold_byte_identical() {
    // A1 parity law: per-asset commission attribution is purely additive — the scalar fold
    // (balance -= commission, commissions_paid += commission) is identical whether or not an asset is
    // present. A non-power-of-two commission makes the equality pin the fold, not luck.
    let mut with_asset = account();
    with_asset.apply_fill(&fill("BNB", 0.1));
    let mut without_asset = account();
    without_asset.apply_fill(&fill("", 0.1));
    assert_eq!(with_asset.balance, without_asset.balance);
    assert_eq!(with_asset.commissions_paid, without_asset.commissions_paid);
    assert_eq!(with_asset.balance, -0.1);
    assert_eq!(with_asset.commissions_paid, 0.1);
}

#[test]
fn fill_without_commission_asset_leaves_commission_ledger_empty() {
    // venues that don't surface a commission currency (or single-ccy venues) stay scalar-only:
    // commissions_paid still moves, but the per-asset commission ledger is untouched.
    let mut a = account();
    a.apply_fill(&fill("", 0.5));
    assert!(a.commissions_by_asset.is_empty());
    assert_eq!(a.commissions_paid, 0.5); // scalar still accrues
}

#[test]
fn maker_rebate_is_negative_in_the_commission_ledger() {
    // signed commission < 0 is a rebate (income): the per-asset commission tally goes negative,
    // mirroring commissions_paid.
    let mut a = account();
    a.apply_fill(&fill("USDT", -0.2));
    assert_eq!(
        a.commissions_by_asset.get(&vike_model::Asset::from_word("USDT").expect("an asset")),
        Some(&-0.2)
    );
}

/// A whole-position forced close of the `fill(..)` position (long 1 @ 100) at 90, paying `fee`.
fn liquidation(commission: f64, currency: Option<&str>) -> PositionLiquidated {
    PositionLiquidated {
        venue: Venue::Binance,
        symbol: "BTCUSDT".into(),
        position_side: PositionSide::Both,
        qty: 0.0,
        liquidation_price: 90.0,
        fee: commission,
        timestamp: 0,
        trade_id: None,
        route_key: None,
        fee_currency: currency.and_then(vike_model::Asset::from_word),
    }
}

/// FEES-AUDIT 2026-10-26 §4.8 a. The forced-close fee reached `balance` and NOTHING ELSE, so every
/// liquidation under-stated `commissions_paid` (the GUI column, the summary line) and the own-PnL the
/// drawdown latch reads. It is a commission like any other: the same signed figure in `commissions_paid` and in the
/// per-asset tally, and the `Delta` identity `equity = seed + own pnl` holds across the liquidation.
#[test]
fn a_forced_close_fee_is_a_fee_in_fees_paid_and_the_asset_tally() {
    let mut a = account();
    a.apply_fill(&fill("USDT", 0.0));
    a.apply_liquidation(&liquidation(12.0, Some("USDT")));
    assert_eq!(a.balance, -12.0);
    assert_eq!(a.commissions_paid, 12.0, "the forced-close fee is in commissions_paid");
    assert_eq!(
        a.commissions_by_asset.get(&vike_model::Asset::from_word("USDT").expect("an asset")),
        Some(&12.0)
    );
    assert_eq!(a.realized_pnl, -10.0, "the close itself realized (90 - 100) x 1");
    // The identity `resolved_own_pnl` documents: on a Delta account seed + own PnL == equity.
    assert_eq!(a.equity_all(0.0), a.realized_pnl - a.commissions_paid + a.funding_paid);
}

/// Same conventions as a fill's commission: signed (a negative figure is a rebate), and no stated
/// currency leaves the per-asset tally alone while `commissions_paid` still moves.
#[test]
fn a_forced_close_fee_keeps_the_fills_sign_and_leaves_an_unnamed_asset_untallied() {
    let mut a = account();
    a.apply_fill(&fill("", 0.0));
    a.apply_liquidation(&liquidation(-3.0, None));
    assert_eq!(a.commissions_paid, -3.0);
    assert_eq!(a.balance, 3.0);
    assert!(a.commissions_by_asset.is_empty(), "no currency stated, nothing to attribute");
}

#[test]
fn repeated_commission_fills_accumulate_per_asset() {
    let mut a = account();
    a.apply_fill(&fill("BNB", 0.5));
    a.apply_fill(&fill("BNB", 0.25));
    assert_eq!(
        a.commissions_by_asset.get(&vike_model::Asset::from_word("BNB").expect("an asset")),
        Some(&0.75)
    );
}
