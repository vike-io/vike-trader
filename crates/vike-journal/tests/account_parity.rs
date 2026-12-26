//! PARITY ANCHOR: `vike_analytics::reconstruct_trades` routes through `compute_fill` identically to
//! `vike_execution::Account::fold`, so the sum of reconstructed trade PnLs equals the sum of the PnLs
//! `Account` accumulates into `closed_pnls` over the SAME fill sequence. This is the
//! live == backtest guarantee made explicit.
//!
//! It sits in this crate (it was `vike-report`'s, dissolved 2026-10-12) for its dependencies, not
//! its subject: it needs `vike_execution` and
//! `vike_analytics` together, and `vike-analytics` names nothing above `vike_model`
//! (`crates/vike-analytics/src/trades.rs`'s module doc points here).

use vike_analytics::reconstruct_trades;
use vike_execution::{Account, BalanceMode};
use vike_model::Venue;

use vike_model::test_support::reports::fill_event;

#[test]
fn realized_pnl_matches_account_fold() {
    // A mixed sequence: open, add, partial reduce, close, flip, close.
    let fills = vec![
        fill_event(1, 2.0, 100.0, 1, 0.0),
        fill_event(1, 1.0, 130.0, 2, 0.0),
        fill_event(-1, 1.0, 150.0, 3, 0.0),
        fill_event(-1, 2.0, 140.0, 4, 0.0), // closes remaining long 2
        fill_event(-1, 1.0, 120.0, 5, 0.0), // opens short 1
        fill_event(1, 1.0, 110.0, 6, 0.0),  // closes short 1
    ];

    let trades = reconstruct_trades(&fills);
    let trades_pnl: f64 = trades.iter().map(|t| t.pnl).sum();

    // Fold the SAME fills through Account (same venue, default multiplier 1.0, same keying).
    let mut account = Account::new(1.0, Venue::Binance, None, BalanceMode::Delta);
    for f in &fills {
        account.apply_fill(f);
    }
    let account_pnl: f64 = account.closed_pnls.iter().sum();

    assert_eq!(trades_pnl, account_pnl, "trade PnLs must equal Account::fold's closed_pnls");
}

/// **The anchor for a fill stamped with its booked rate** (decision 0243 item 6): a USD account that holds USDJPY,
/// quoted in JPY at a moving rate, folds an open, a partial close, a flip and a close (commissions in JPY, in USD and in
/// no named asset); the SAME fills, each stamped `(JPY, the rate in force when it folded)` as
/// `vike_core`'s report builder stamps it (`Account::quote_rate_of`), fold through
/// `vike_analytics::reconstruct_trades_booked` to the engine's realized PnL, and `vike_model::commission_in_account`
/// books the engine's commissions, both at the bit. Red on a sheet that values a close at the opening rate, at par,
/// or converts a USD commission.
#[test]
fn a_fill_stamped_with_its_booked_rate_folds_to_the_account_fold() {
    use vike_model::events::FillEvent;
    use vike_model::{Asset, commission_in_account};

    let (usd, jpy) = (Asset::USD, Asset::from_word("JPY").expect("a currency"));
    let usdjpy = |side, qty, px, ts, commission, commission_asset| FillEvent {
        symbol: "USDJPY".into(),
        commission_asset,
        ..fill_event(side, qty, px, ts, commission)
    };
    // (the rate in force, the fill): every step inside the book's jump bound, each stamped no earlier than the last
    let path = [
        (1.0 / 150.0, usdjpy(1, 2.0, 150.0, 1_000, 300.0, Some(jpy))),
        (1.0 / 148.0, usdjpy(-1, 1.0, 151.5, 2_000, 0.5, Some(usd))), // a partial close
        (1.0 / 152.0, usdjpy(-1, 2.0, 149.0, 3_000, 0.25, None)), // a flip: closes 1, opens short 1
        (1.0 / 149.0, usdjpy(1, 1.0, 148.0, 4_000, 120.0, Some(jpy))), // closes the short
    ];

    let mut account = Account::new(1.0, Venue::Binance, None, BalanceMode::Delta);
    let mut stamps = Vec::new();
    for (rate, f) in &path {
        let admitted =
            account.admit_quoted(f.symbol, jpy, None, Some((*rate, f.timestamp)), usd, f.timestamp);
        assert_eq!(admitted, Ok(()), "every rate of the path is taken");
        account.apply_fill(f);
        let stamp =
            account.quote_currency_of(f.symbol).map(|q| (q, account.quote_rate_of(f.symbol)));
        assert_eq!(stamp, Some((jpy, *rate)), "the fill is stamped with the rate it folded at");
        stamps.push(stamp);
    }
    let fills: Vec<FillEvent> = path.iter().map(|(_, f)| f.clone()).collect();
    let stamp_of = |f: &FillEvent| {
        let at = fills.iter().position(|g| g.timestamp == f.timestamp).expect("one of the fills");
        stamps[at]
    };

    let (_, trades) =
        vike_analytics::reconstruct_trades_booked(&fills, i64::MIN, stamp_of, |_| None);
    assert_eq!(trades.len(), 3, "a partial close, the flip's closed part and the close");
    let trades_pnl: f64 = trades.iter().map(|t| t.pnl).sum();
    let account_pnl: f64 = account.closed_pnls.iter().sum();
    assert_eq!(trades_pnl, account_pnl, "the sheet books the engine's realized PnL");

    let booked: f64 = fills
        .iter()
        .map(|f| {
            let (quote, rate) = stamp_of(f).expect("stamped");
            commission_in_account(f.commission, f.commission_asset, usd, quote, rate)
                .expect("no third currency here")
        })
        .sum();
    assert_eq!(booked, account.commissions_paid, "the sheet books the engine's commissions");
}
