//! **Where the figure's meaning cannot be told, equity reads the lower figure** (`Account::anchor_venue_balance`): a
//! venue figure counts what it paid for only once that is known, so a holding is never counted twice.
//!
//! - a bybit wallet frame before any pass: a classic account's `CONTRACT` wallet paid for no spot coin, and only a
//!   pass's read tells the account mode (`vike_venues::balance_paid_holdings_wait_for_pass`);
//! - more fills since a figure than the book keeps: the figure is read as holding none of what it paid for;
//! - a restored option's premium is typed by the restore, not only where a mount names the symbol, and a coin a pass
//!   found gone stays out of what the figure paid;
//! - a fill landing after a figure our clock stamped, its venue stamp before it: the figure may hold it, so it is
//!   counted the way that reads the lower equity.

use vike_execution::{Account, BalanceMode, MarkSource};
use vike_model::events::{AccountState, FillEvent, LiquiditySide, PositionSide, TradeId};
use vike_model::{Asset, MarginMode, Venue};
use vike_order_sessions::test_support::key;

const SPOT: &str = "BTCUSDT";

/// A fill of our order `tid` on `venue`'s `symbol`, stamped `t`, with no commission.
fn fill(venue: Venue, symbol: &str, tid: &str, side: i32, qty: f64, px: f64, t: i64) -> FillEvent {
    FillEvent {
        trade_id: TradeId::new(tid).expect("a non-empty trade id"),
        order_client_id: key(tid),
        venue,
        symbol: symbol.into(),
        side,
        last_qty: qty,
        last_price: px,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: LiquiditySide::Taker,
        timestamp: t,
        mark_price: None,
        position_side: PositionSide::Both,
    }
}

/// A wallet frame of `venue` stating `cash` of `asset`, stamped `t`.
fn frame(venue: Venue, asset: Asset, cash: f64, t: i64) -> AccountState {
    AccountState { venue, balances: vec![(asset, cash)], timestamp: t, route_key: None }
}

/// A book of `venue` whose `symbol` is held `Cash` (a spot pair).
fn spot_book(venue: Venue) -> Account {
    let mut a = Account::new(1.0, venue, None, BalanceMode::Delta);
    a.admit_margin_mode(SPOT, Some(MarginMode::Cash));
    a
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

/// **M1: bybit, before its first pass.** USDT 2 000 (frame at 10), a buy of 0.02 BTC at 50 000 (20), the frame after it
/// USDT 1 000 (30), BTC at 55 000. On a classic account the `CONTRACT` wallet's 1 000 paid for no coin (the coin sits in
/// the `SPOT` wallet): its equity is 1 000 + the coin's PnL, 1 100, as before the paid cost was counted. Read as paid
/// it was 2 100 on a figure that does not hold the coin.
#[test]
fn a_bybit_frame_before_any_pass_counts_no_coin_paid() {
    let mut a = spot_book(Venue::Bybit);
    a.apply_account_state(&frame(Venue::Bybit, Asset::USDT, 2_000.0, 10), Asset::USDT);
    a.apply_fill(&fill(Venue::Bybit, SPOT, "buy", 1, 0.02, 50_000.0, 20));
    a.apply_account_state(&frame(Venue::Bybit, Asset::USDT, 1_000.0, 30), Asset::USDT);
    a.set_mark_from(Venue::Bybit, SPOT, 55_000.0, MarkSource::VenueMark, 1);
    let eq = a.equity_all(0.0);
    assert!(
        close(eq, 1_100.0),
        "bybit before a pass: equity {eq} (balance {}, paid {}); correct: 1 000 + 0.02 x 5 000 = 1 100",
        a.balance,
        a.paid_at_balance_sync
    );
}

/// **M5: more fills since a figure than the book keeps** (65 buys of 0.0001 BTC at 50 000 after a binance frame of
/// USDT 2 000 at 10), then a frame stamped 20, built before every one of them (a funding frame): it holds none, so the
/// venue holds 2 000 − 65 × 5 + 0.0065 × 50 000 = 2 000. Counting the one fill the book no longer keeps as paid read
/// 2 005.
#[test]
fn a_figure_older_than_the_fills_the_book_keeps_counts_none_of_them_paid() {
    let mut a = spot_book(Venue::Binance);
    a.apply_account_state(&frame(Venue::Binance, Asset::USDT, 2_000.0, 10), Asset::USDT);
    a.set_mark_from(Venue::Binance, SPOT, 50_000.0, MarkSource::VenueMark, 1);
    for n in 0..65 {
        a.apply_fill(&fill(
            Venue::Binance,
            SPOT,
            &format!("buy-{n}"),
            1,
            0.0001,
            50_000.0,
            100 + n,
        ));
    }
    a.apply_account_state(&frame(Venue::Binance, Asset::USDT, 2_000.0, 20), Asset::USDT);
    let eq = a.equity_all(0.0);
    assert!(
        eq <= 2_000.0 + 1e-9,
        "binance, a frame older than 65 fills: equity {eq} (balance {}, paid {}); correct: at most 2 000",
        a.balance,
        a.paid_at_balance_sync
    );
}

/// **N1: a restarted bybit book whose figure a pass proved stays proven.** USDT 2 000 (10), a buy of 0.02 BTC at 50 000
/// (20), USDT 1 000 (30), a pass's read, BTC at 55 000: the figure paid the coin (equity 2 100) and the gate charges it
/// whole. Restored (`Account::restore`, `Account::restore_folded` onto a mount), the snapshot's paid cost came back
/// while the book waited for a pass again: equity counted the coin's cost and the gate charged none of it, so it backed
/// new orders a second time from boot to the first pass.
#[test]
fn a_restored_bybit_book_whose_figure_a_pass_proved_charges_its_coin_whole() {
    let mut a = spot_book(Venue::Bybit);
    a.apply_account_state(&frame(Venue::Bybit, Asset::USDT, 2_000.0, 10), Asset::USDT);
    a.apply_fill(&fill(Venue::Bybit, SPOT, "buy", 1, 0.02, 50_000.0, 20));
    a.apply_account_state(&frame(Venue::Bybit, Asset::USDT, 1_000.0, 30), Asset::USDT);
    a.anchor_pass_balance(0, a.fills_noted());
    a.set_mark_from(Venue::Bybit, SPOT, 55_000.0, MarkSource::VenueMark, 1);
    let whole = |a: &Account| {
        let entry = a.position_entry(Venue::Bybit, SPOT, PositionSide::Both).expect("the coin");
        a.margin_is_whole_value(SPOT.into(), entry)
    };
    assert!(close(a.equity_all(0.0), 2_100.0) && whole(&a), "PREMISE: {}", a.equity_all(0.0));
    let snap = a.snapshot();
    let restored = Account::restore(&snap).expect("the snapshot restores");
    let mut folded = Account::new(1.0, Venue::Bybit, None, BalanceMode::Delta);
    folded.restore_folded(&snap);
    let seen = [
        (restored.paid_at_balance_sync, whole(&restored)),
        (folded.paid_at_balance_sync, whole(&folded)),
    ];
    assert!(
        seen.iter().all(|&(paid, whole)| close(paid, 1_000.0) && whole),
        "bybit restored, then onto a mount: (paid, the gate charges the coin whole) {seen:?}; correct: 1000 and true"
    );
}

/// **A coin a pass found gone stays out of what the figure paid across a restart.** Binance: USDT 6 000 (10), a buy of
/// 0.1 BTC at 50 000 (20), USDT 1 000 (30), BTC at 50 000: equity 6 000. The user withdraws the coin and a pass reports
/// none of it (`Account::note_paid_shortfall`): equity 1 000, the venue's. Restored (`Account::restore`,
/// `Account::restore_folded` onto a mount), the next frame (USDT 1 000) counted the coin's cost as paid again: the
/// shortfall was not in the snapshot, so equity read 6 000 from that frame to the first pass.
#[test]
fn a_restored_book_keeps_out_the_coin_a_pass_found_gone() {
    let mut a = spot_book(Venue::Binance);
    a.apply_account_state(&frame(Venue::Binance, Asset::USDT, 6_000.0, 10), Asset::USDT);
    a.apply_fill(&fill(Venue::Binance, SPOT, "buy", 1, 0.1, 50_000.0, 20));
    a.apply_account_state(&frame(Venue::Binance, Asset::USDT, 1_000.0, 30), Asset::USDT);
    a.set_mark_from(Venue::Binance, SPOT, 50_000.0, MarkSource::VenueMark, 1);
    assert!(close(a.equity_all(0.0), 6_000.0), "PREMISE: {}", a.equity_all(0.0));
    a.note_paid_shortfall(0, &[], &[]);
    assert!(
        close(a.equity_all(0.0), 1_000.0),
        "PREMISE: the pass took the coin out: {}",
        a.equity_all(0.0)
    );
    let snap = a.snapshot();
    let mut restored = Account::restore(&snap).expect("the snapshot restores");
    let mut folded = spot_book(Venue::Binance);
    folded.restore_folded(&snap);
    folded.set_mark_from(Venue::Binance, SPOT, 50_000.0, MarkSource::VenueMark, 1);
    let seen = [&mut restored, &mut folded].map(|b| {
        b.apply_account_state(&frame(Venue::Binance, Asset::USDT, 1_000.0, 40), Asset::USDT);
        b.equity_all(0.0)
    });
    assert!(
        seen.iter().all(|eq| close(*eq, 1_000.0)),
        "binance restored, then onto a mount, a frame after: equity {seen:?}; correct: 1000 both"
    );
}

/// **Our own sale, found gone by the pass before its fill landed, counts its gain once** (alpaca): cash 1 000 (10), a
/// buy of 1 share at 600 (20), cash 400 (1 010), the share at 660: 1 060. The venue sells it at 660; the pass reads
/// cash 1 060 (1 030) and no share (`Account::note_paid_shortfall`), and the sale's fill (stamped 1 020) lands after.
/// The venue holds 1 060. The pass's shortfall had already taken the share's cost out, so the fill moved no paid cost
/// and was folded as a perpetual's (its gain, 60, counted a second time: 1 120).
#[test]
fn a_sale_the_pass_found_gone_landing_after_it_counts_its_gain_once() {
    const AAPL: &str = "AAPL";
    let mut a = Account::new(1.0, Venue::Alpaca, None, BalanceMode::Delta);
    a.apply_account_state(&frame(Venue::Alpaca, Asset::USD, 1_000.0, 10), Asset::USD);
    a.apply_fill(&fill(Venue::Alpaca, AAPL, "buy", 1, 1.0, 600.0, 20));
    a.apply_account_state(&frame(Venue::Alpaca, Asset::USD, 400.0, 1_010), Asset::USD);
    a.set_mark_from(Venue::Alpaca, AAPL, 660.0, MarkSource::VenueMark, 1);
    assert!(close(a.equity_all(0.0), 1_060.0), "PREMISE: {}", a.equity_all(0.0));
    a.apply_account_state(&frame(Venue::Alpaca, Asset::USD, 1_060.0, 1_030), Asset::USD);
    a.note_paid_shortfall(0, &[], &[]);
    let at_pass = a.equity_all(0.0);
    a.apply_fill(&fill(Venue::Alpaca, AAPL, "sell", -1, 1.0, 660.0, 1_020));
    let after = a.equity_all(0.0);
    assert!(
        close(at_pass, 1_060.0) && close(after, 1_060.0),
        "alpaca, our sale found gone by the pass, its fill after: equity at the pass {at_pass}, after the fill {after}; \
         correct: 1 060 both"
    );
}

const OPTION: &str = "BTC_USDC-27NOV26-80000-C";

/// **M6: a restored deribit option keeps its premium paid.** A long of 1 at 9 600 the USDC figure paid for; both
/// restores (`Account::restore`, `Account::restore_folded` onto a mount of another symbol) type its premium fact, so the
/// restored figure counts the 9 600 it paid. Untyped, the restored book counted none of it until a mount named it.
#[test]
fn a_restored_option_keeps_the_premium_its_figure_paid() {
    let mut a = Account::new(1.0, Venue::Deribit, None, BalanceMode::Delta);
    a.note_premium_paid(OPTION.into());
    a.apply_account_state(&frame(Venue::Deribit, Asset::USDC, 10_000.0, 0), Asset::USDC);
    a.apply_fill(&fill(Venue::Deribit, OPTION, "long", 1, 1.0, 9_600.0, 20));
    assert!(close(a.paid_holdings_cost(), 9_600.0), "PREMISE: {}", a.paid_holdings_cost());
    let snap = a.snapshot();
    let restored = Account::restore(&snap).expect("the snapshot restores");
    let mut folded = Account::new(1.0, Venue::Deribit, None, BalanceMode::Delta);
    folded.restore_folded(&snap);
    let (whole, onto_mount) = (restored.paid_holdings_cost(), folded.paid_holdings_cost());
    assert!(
        close(whole, 9_600.0) && close(onto_mount, 9_600.0),
        "deribit, a restored long option: paid restored {whole}, restored onto a mount {onto_mount}; correct: 9 600"
    );
}

/// **A sale landing after a figure our clock stamped** (alpaca): cash 1 000 (10), a buy of 1 share at 600 (20), cash 400
/// (1 010), then the venue sells the share at 600: its next figure, cash 1 000 (1 030), lands before the sale's fill
/// (stamped 1 020). The venue holds 1 000. Folded as if the figure did not hold it, the sale's proceeds counted twice:
/// 1 600.
#[test]
fn a_sale_landing_after_a_figure_our_clock_stamped_counts_its_proceeds_once() {
    const AAPL: &str = "AAPL";
    let mut a = Account::new(1.0, Venue::Alpaca, None, BalanceMode::Delta);
    a.apply_account_state(&frame(Venue::Alpaca, Asset::USD, 1_000.0, 10), Asset::USD);
    a.apply_fill(&fill(Venue::Alpaca, AAPL, "buy", 1, 1.0, 600.0, 20));
    a.apply_account_state(&frame(Venue::Alpaca, Asset::USD, 400.0, 1_010), Asset::USD);
    a.set_mark_from(Venue::Alpaca, AAPL, 600.0, MarkSource::VenueMark, 1);
    assert!(close(a.equity_all(0.0), 1_000.0), "PREMISE: {}", a.equity_all(0.0));
    a.apply_account_state(&frame(Venue::Alpaca, Asset::USD, 1_000.0, 1_030), Asset::USD);
    a.apply_fill(&fill(Venue::Alpaca, AAPL, "sell", -1, 1.0, 600.0, 1_020));
    let eq = a.equity_all(0.0);
    assert!(
        close(eq, 1_000.0),
        "alpaca, a sale landing after its figure: equity {eq} (balance {}, paid {}); correct: 1 000",
        a.balance,
        a.paid_at_balance_sync
    );
}
