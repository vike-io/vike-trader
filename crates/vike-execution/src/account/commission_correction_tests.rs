//! `Account::apply_commission_correction` DIRECTLY, with no engine in front: booked once by the difference,
//! converted like a fill's commission, refused for a fill it never folded or another venue's, and carried
//! through the snapshot. The engine-level suite (`tests/engine/commission_correction_fold.rs`) drives the
//! same ledger through `on_event`.

use super::*;
use vike_model::Venue;
use vike_model::events::{CommissionCorrectionEvent, FillEvent, TradeId};
use vike_order_sessions::test_support::key;

fn fill(trade_id: &str, symbol: &str, px: f64, comm: f64, asset: &str) -> FillEvent {
    FillEvent {
        trade_id: TradeId::new(trade_id).expect("test ids are non-empty"),
        order_client_id: key("c1"),
        venue: Venue::Ibkr,
        symbol: symbol.into(),
        side: 1,
        last_qty: 2.0,
        last_price: px,
        commission: comm,
        commission_asset: vike_model::Asset::from_word(asset),
        liquidity_side: "taker".into(),
        timestamp: 1,
        mark_price: None,
        position_side: PositionSide::Both,
    }
}

fn adj(
    trade_id: &str,
    symbol: &str,
    px: f64,
    extra: f64,
    asset: &str,
) -> CommissionCorrectionEvent {
    CommissionCorrectionEvent {
        trade_id: TradeId::new(trade_id).expect("test ids are non-empty"),
        order_client_id: key("c1"),
        venue: Venue::Ibkr,
        symbol: symbol.into(),
        last_price: px,
        extra_commission: extra,
        commission_asset: vike_model::Asset::from_word(asset),
        timestamp: 2,
    }
}

fn account() -> Account {
    Account::new(1.0, Venue::Ibkr, None, BalanceMode::Delta)
}

fn usd(a: &Account) -> Option<f64> {
    a.commissions_by_asset.get(&vike_model::Asset::from_word("USD").expect("an asset")).copied()
}

#[test]
fn a_correction_books_once_and_a_repeat_books_nothing() {
    let mut a = account();
    a.apply_fill(&fill("t1", "AAPL", 190.0, 0.0, ""));
    assert_eq!(
        a.apply_commission_correction(&adj("t1", "AAPL", 190.0, 1.25, "USD")),
        CommissionFold::Applied { charge: 1.25 }
    );
    assert_eq!((a.balance, a.commissions_paid, usd(&a)), (-1.25, 1.25, Some(1.25)));
    assert_eq!(
        a.apply_commission_correction(&adj("t1", "AAPL", 190.0, 1.25, "USD")),
        CommissionFold::Unchanged
    );
    assert_eq!(
        (a.balance, a.commissions_paid, usd(&a)),
        (-1.25, 1.25, Some(1.25)),
        "the repeat moved nothing"
    );
}

#[test]
fn a_changed_total_books_the_difference_and_a_rebate_is_negative() {
    let mut a = account();
    a.apply_fill(&fill("t1", "AAPL", 190.0, 0.0, ""));
    a.apply_commission_correction(&adj("t1", "AAPL", 190.0, 1.25, "USD"));
    match a.apply_commission_correction(&adj("t1", "AAPL", 190.0, 1.00, "USD")) {
        CommissionFold::Applied { charge } => assert!((charge + 0.25).abs() < 1e-12, "{charge}"),
        other => panic!("expected the difference, got {other:?}"),
    }
    assert!((a.commissions_paid - 1.00).abs() < 1e-12 && (a.balance + 1.00).abs() < 1e-12);
    assert!((usd(&a).unwrap() - 1.00).abs() < 1e-12);
}

#[test]
fn a_fill_never_folded_or_another_venue_books_nothing() {
    let mut a = account();
    assert_eq!(
        a.apply_commission_correction(&adj("ghost", "AAPL", 190.0, 1.0, "USD")),
        CommissionFold::UnknownFill
    );
    a.apply_fill(&fill("t1", "AAPL", 190.0, 0.0, ""));
    let mut foreign = adj("t1", "AAPL", 190.0, 1.0, "USD");
    foreign.venue = vike_model::Venue::Binance;
    assert_eq!(a.apply_commission_correction(&foreign), CommissionFold::ForeignVenue);
    assert_eq!((a.balance, a.commissions_paid, usd(&a)), (0.0, 0.0, None));
}

/// The correction converts like the commission of a fill: on an INVERSE contract a coin commission enters the
/// one-currency ledger at the fill's price (decision 0170), so 0.001 BTC at 50 000 is 50.
#[test]
fn an_inverse_contracts_coin_commission_enters_at_the_fills_price() {
    let values: IndexMap<String, vike_model::ContractValue> =
        [("BTC-PERPETUAL".to_string(), vike_model::ContractValue::inverse(1.0))]
            .into_iter()
            .collect();
    let mut a = Account::new(1.0, Venue::Ibkr, Some(values), BalanceMode::Delta);
    a.apply_fill(&fill("t1", "BTC-PERPETUAL", 50_000.0, 0.0, ""));
    match a.apply_commission_correction(&adj("t1", "BTC-PERPETUAL", 50_000.0, 0.001, "BTC")) {
        CommissionFold::Applied { charge } => assert!((charge - 50.0).abs() < 1e-9, "{charge}"),
        other => panic!("expected a booking, got {other:?}"),
    }
    assert!((a.commissions_paid - 50.0).abs() < 1e-9);
    assert_eq!(
        a.commissions_by_asset
            .get(&vike_model::Asset::from_word("BTC").expect("an asset"))
            .copied(),
        Some(0.001),
        "the coin amount, per asset"
    );
}

/// The first fill carried no currency and the correction names one: the per-asset tally is the
/// correction's alone, and a later correction that moves to ANOTHER currency takes the old amount
/// back from the old one.
#[test]
fn a_correction_that_changes_the_currency_takes_the_old_amount_back() {
    let mut a = account();
    a.apply_fill(&fill("t1", "AAPL", 190.0, 0.0, ""));
    a.apply_commission_correction(&adj("t1", "AAPL", 190.0, 1.0, "USD"));
    a.apply_commission_correction(&adj("t1", "AAPL", 190.0, 2.0, "EUR"));
    assert!((usd(&a).unwrap()).abs() < 1e-12, "the old currency is taken back to zero");
    assert_eq!(
        a.commissions_by_asset
            .get(&vike_model::Asset::from_word("EUR").expect("an asset"))
            .copied(),
        Some(2.0)
    );
}

#[test]
fn the_ledger_round_trips_through_the_snapshot_and_is_absent_while_empty() {
    let mut a = account();
    a.apply_fill(&fill("t1", "AAPL", 190.0, 0.0, ""));
    assert!(a.snapshot().commission_corrected.is_empty(), "sparse until a commission is corrected");
    a.apply_commission_correction(&adj("t1", "AAPL", 190.0, 1.25, "USD"));
    let snap = a.snapshot();
    assert_eq!(snap.commission_corrected, vec![("t1".to_string(), 1.25, "USD".to_string(), 1.25)]);

    let mut restored = Account::restore(&snap).expect("the snapshot restores");
    restored.seed_seen_fill_ids(["t1".into()]);
    assert_eq!(
        restored.apply_commission_correction(&adj("t1", "AAPL", 190.0, 1.25, "USD")),
        CommissionFold::Unchanged
    );
    assert_eq!(restored.snapshot(), snap);
}
