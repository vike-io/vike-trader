//! **An `Authoritative` balance is the cash LEFT after the venue paid for the holdings, so equity adds their cost
//! back** (`Account::paid_at_balance_sync`, taken when the venue's figure lands). A binance spot book: USDT 2 000, a buy
//! of 0.02 BTC at 50 000 (`Cash`), the wallet frame after it reading USDT 1 000. Equity is 2 000 at 50 000 whichever
//! side of the frame it is read, through a commission in the quote or in the base coin, a partial sell after the frame, and a
//! restart. Every figure is the venue's own: the USDT it holds plus its BTC at the mark.

use vike_execution::{Account, BalanceMode, MarkSource};
use vike_model::events::{AccountState, FillEvent, LiquiditySide, PositionSide, TradeId};
use vike_model::{Asset, MarginMode, Venue};
use vike_order_sessions::test_support::key;

const VENUE: Venue = Venue::Binance;
const SPOT: &str = "BTCUSDT";

/// A fill of our order on the spot pair: `qty` at `px`, its commission `fee` stated in USDT.
fn fill(trade_id: &str, side: i32, qty: f64, px: f64, commission: f64) -> FillEvent {
    FillEvent {
        trade_id: TradeId::new(trade_id).expect("a non-empty trade id"),
        order_client_id: key(trade_id),
        venue: VENUE,
        symbol: SPOT.into(),
        side,
        last_qty: qty,
        last_price: px,
        commission,
        commission_asset: Some(Asset::USDT),
        liquidity_side: LiquiditySide::Taker,
        timestamp: 1,
        mark_price: None,
        position_side: PositionSide::Both,
    }
}

/// `outboundAccountPosition` as the spot mapper folds it: the USDT row.
fn frame(usdt: f64) -> AccountState {
    AccountState {
        venue: VENUE,
        balances: vec![(Asset::USDT, usdt)],
        timestamp: 1,
        route_key: None,
    }
}

/// A spot book synced to USDT 2 000, the pair admitted `Cash` (a spot pair's mode) and marked at `mark`.
fn spot_book(mark: f64) -> Account {
    let mut a = Account::new(1.0, VENUE, None, BalanceMode::Delta);
    a.admit_margin_mode(SPOT, Some(MarginMode::Cash));
    a.apply_account_state(&frame(2_000.0), Asset::USDT);
    a.set_mark_from(VENUE, SPOT, mark, MarkSource::VenueMark, 1);
    a
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

/// A commission in the QUOTE (1 USDT): before the frame the fill's commission came off the local cash, after it the venue's figure
/// holds it; either way it is counted once and the coin counts whole.
#[test]
fn a_spot_buy_counts_its_coin_whole_with_a_quote_commission_on_either_side_of_its_frame() {
    let mut a = spot_book(50_000.0);
    a.apply_fill(&fill("buy", 1, 0.02, 50_000.0, 1.0));
    let before_frame = a.equity_all(0.0);
    a.apply_account_state(&frame(999.0), Asset::USDT);
    let after_frame = a.equity_all(0.0);
    assert!(
        close(before_frame, 1_999.0) && close(after_frame, 1_999.0),
        "USDT 999 + 0.02 BTC at 50 000 = 1 999: before the frame {before_frame}, after it {after_frame}"
    );
}

/// A commission in the BASE coin, as the binance family books it (`crates/bridges/binance/src/family/execution/spot_commission.rs`):
/// the fill carries the quantity NET of the 0.00002 BTC commission and the commission in USDT (0.00002 × 50 000 = 1); the venue
/// took 1 000 USDT for 0.01998 BTC.
#[test]
fn a_spot_buy_counts_its_coin_whole_with_a_base_coin_commission_on_either_side_of_its_frame() {
    let mut a = spot_book(50_000.0);
    a.apply_fill(&fill("buy", 1, 0.02 - 0.000_02, 50_000.0, 1.0));
    let before_frame = a.equity_all(0.0);
    a.apply_account_state(&frame(1_000.0), Asset::USDT);
    let after_frame = a.equity_all(0.0);
    assert!(
        close(before_frame, 1_999.0) && close(after_frame, 1_999.0),
        "USDT 1 000 + 0.01998 BTC at 50 000 = 1 999: before the frame {before_frame}, after it {after_frame}"
    );
}

/// A PARTIAL SELL after the frame (0.008 at 55 000, the mark 55 000, stamped after the frame: one stamped WITH it
/// would be counted the lower way, `figure_order.rs`): its proceeds are in the realized PnL until the next frame, the
/// rest of the coin counts whole, and the next frame (USDT 1 440) moves nothing.
#[test]
fn a_partial_sell_after_the_frame_keeps_the_rest_of_the_coin_whole() {
    let mut a = spot_book(55_000.0);
    a.apply_fill(&fill("buy", 1, 0.02, 50_000.0, 0.0));
    a.apply_account_state(&frame(1_000.0), Asset::USDT);
    a.apply_fill(&FillEvent { timestamp: 2, ..fill("sell", -1, 0.008, 55_000.0, 0.0) });
    let before_frame = a.equity_all(0.0);
    a.apply_account_state(&AccountState { timestamp: 3, ..frame(1_440.0) }, Asset::USDT);
    let after_frame = a.equity_all(0.0);
    // USDT 1 000 + 0.008 × 55 000 = 1 440, and 0.012 BTC at 55 000 = 660
    assert!(
        close(before_frame, 2_100.0) && close(after_frame, 2_100.0),
        "USDT 1 440 + 0.012 BTC at 55 000 = 2 100: before the frame {before_frame}, after it {after_frame}"
    );
}

/// A RESTART: the journal's snapshot brings back what the balance paid for with the balance, so the restored book
/// values its coin whole before its first reconcile pass, through both restores (`Account::restore`, the engine's
/// own; `Account::restore_folded`, the boot's onto a mount-built account).
#[test]
fn a_restored_spot_book_values_its_coin_whole_before_its_first_pass() {
    let mut a = spot_book(50_000.0);
    a.apply_fill(&fill("buy", 1, 0.02, 50_000.0, 0.0));
    a.apply_account_state(&frame(1_000.0), Asset::USDT);
    assert!(close(a.equity_all(0.0), 2_000.0), "PREMISE: {}", a.equity_all(0.0));
    let snap = a.snapshot();

    let restored = Account::restore(&snap).expect("the snapshot restores");
    let mut folded = Account::new(1.0, VENUE, None, BalanceMode::Delta);
    folded.restore_folded(&snap);
    folded.set_mark_from(VENUE, SPOT, 50_000.0, MarkSource::VenueMark, 1);
    let (whole, onto_mount) = (restored.equity_all(0.0), folded.equity_all(0.0));
    assert!(
        close(whole, 2_000.0) && close(onto_mount, 2_000.0),
        "USDT 1 000 + 0.02 BTC at 50 000: restored {whole}, restored onto a mount {onto_mount}"
    );
}

/// The control: a PERPETUAL's wallet frame pays nothing for the position (its margin is not spent), so nothing is
/// added: USDT 2 000 and a long 0.02 at 50 000 marked 51 000 is 2 020.
#[test]
fn a_perpetual_frame_adds_nothing_for_its_position() {
    const PERP: &str = "BTCUSDT.P";
    let mut a = Account::new(1.0, VENUE, None, BalanceMode::Delta);
    a.apply_account_state(&frame(2_000.0), Asset::USDT);
    a.set_mark_from(VENUE, PERP, 51_000.0, MarkSource::VenueMark, 1);
    a.apply_fill(&FillEvent { symbol: PERP.into(), ..fill("perp", 1, 0.02, 50_000.0, 0.0) });
    a.apply_account_state(&frame(2_000.0), Asset::USDT);
    assert!(close(a.equity_all(0.0), 2_020.0), "{}", a.equity_all(0.0));
}
