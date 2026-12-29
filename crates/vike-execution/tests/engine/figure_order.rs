//! **A wallet frame and its fill give one equity whichever lands first** (`Account::anchor_venue_balance`'s stamp,
//! `Account::apply_fill`'s): a fill and a venue figure whose stamps differ are ordered by their stamps. A binance spot
//! book: USDT 2 000 synced at 10, a buy of 0.02 BTC at 50 000 (`Cash`). Every figure is the venue's own: the USDT it
//! holds plus its BTC at the mark.
//!
//! - FRAME FIRST: `outboundAccountPosition` (stamped `E`) can land ahead of the `executionReport` (`T`, before `E`) it
//!   follows. The frame already took the buy's cost and paid its commission, so the fill must not take them again: a buy was
//!   short by its whole cost and a sell over by its whole proceeds, until the next frame (the next trade).
//! - FILL FIRST: a fill lands, then a frame built BEFORE it (stamped earlier: the previous trade's frame, a
//!   funding frame) that holds none of it: its cost must still count once, not twice.

use vike_execution::{Account, BalanceMode, MarkSource};
use vike_model::events::{AccountState, FillEvent, LiquiditySide, PositionSide, TradeId};
use vike_model::{Asset, MarginMode, Venue};
use vike_order_sessions::test_support::key;

const VENUE: Venue = Venue::Binance;
const SPOT: &str = "BTCUSDT";

/// A fill of our order on the spot pair stamped `t`: `qty` at `px`, its commission `fee` stated in USDT.
fn fill(trade_id: &str, side: i32, qty: f64, px: f64, commission: f64, t: i64) -> FillEvent {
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
        timestamp: t,
        mark_price: None,
        position_side: PositionSide::Both,
    }
}

/// `outboundAccountPosition` as the spot mapper folds it, stamped `t` (its `E`): the USDT row.
fn frame(usdt: f64, t: i64) -> AccountState {
    AccountState {
        venue: VENUE,
        balances: vec![(Asset::USDT, usdt)],
        timestamp: t,
        route_key: None,
    }
}

/// A spot book synced to USDT 2 000 at 10, the pair admitted `Cash` and marked at `mark`.
fn spot_book(mark: f64) -> Account {
    let mut a = Account::new(1.0, VENUE, None, BalanceMode::Delta);
    a.admit_margin_mode(SPOT, Some(MarginMode::Cash));
    a.apply_account_state(&frame(2_000.0, 10), Asset::USDT);
    a.set_mark_from(VENUE, SPOT, mark, MarkSource::VenueMark, 1);
    a
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

/// FRAME FIRST, a BUY with a 1 USDT commission: the frame after it (USDT 999, stamped 30) lands before the fill (stamped 20).
/// The venue holds 999 + 0.02 × 50 000 = 1 999 from the frame on.
#[test]
fn a_buys_frame_landing_before_its_fill_counts_the_coin_whole_and_the_commission_once() {
    let mut a = spot_book(50_000.0);
    a.apply_account_state(&frame(999.0, 30), Asset::USDT);
    a.apply_fill(&fill("buy", 1, 0.02, 50_000.0, 1.0, 20));
    let eq = a.equity_all(0.0);
    assert!(
        close(eq, 1_999.0),
        "frame first, then its buy: equity {eq} (balance {}, paid {}); correct: USDT 999 + 0.02 BTC at 50 000 = 1 999",
        a.balance,
        a.paid_at_balance_sync
    );
}

/// FRAME FIRST, a SELL: 0.02 bought and its frame in order, then a sale of 0.008 at 55 000 whose frame (USDT 1 440,
/// stamped 50) lands before its fill (stamped 40). The venue holds 1 440 + 0.012 × 55 000 = 2 100; the fill used to
/// add the sale's whole proceeds a second time (2 540).
#[test]
fn a_sells_frame_landing_before_its_fill_counts_the_proceeds_once() {
    let mut a = spot_book(55_000.0);
    a.apply_fill(&fill("buy", 1, 0.02, 50_000.0, 0.0, 20));
    a.apply_account_state(&frame(1_000.0, 30), Asset::USDT);
    assert!(close(a.equity_all(0.0), 2_100.0), "PREMISE, the buy in order: {}", a.equity_all(0.0));
    a.apply_account_state(&frame(1_440.0, 50), Asset::USDT);
    a.apply_fill(&fill("sell", -1, 0.008, 55_000.0, 0.0, 40));
    let eq = a.equity_all(0.0);
    assert!(
        close(eq, 2_100.0),
        "frame first, then its sell: equity {eq}; correct: USDT 1 440 + 0.012 BTC at 55 000 = 2 100"
    );
}

/// FILL FIRST, then a frame built before it: the buy (stamped 30) lands, then a frame stamped 20 (USDT 2 000, the
/// wallet before the buy) that holds none of it. The venue held 2 000 before the buy and holds 1 000 + 0.02 × 55 000 =
/// 2 100 after it; the older frame used to add the buy's cost on top (3 100). The buy's own frame (USDT 1 000, stamped
/// 40) then moves nothing.
#[test]
fn a_frame_built_before_a_fill_that_lands_after_it_counts_the_coin_once() {
    let mut a = spot_book(55_000.0);
    a.apply_fill(&fill("buy", 1, 0.02, 50_000.0, 0.0, 30));
    let after_fill = a.equity_all(0.0);
    a.apply_account_state(&frame(2_000.0, 20), Asset::USDT);
    let after_older_frame = a.equity_all(0.0);
    a.apply_account_state(&frame(1_000.0, 40), Asset::USDT);
    let after_own_frame = a.equity_all(0.0);
    assert!(
        close(after_fill, 2_100.0)
            && close(after_older_frame, 2_100.0)
            && close(after_own_frame, 2_100.0),
        "fill first, then an older frame, then its own: equity {after_fill} -> {after_older_frame} -> \
         {after_own_frame}; correct: 2 100 each"
    );
}

/// `outboundAccountPosition` listing the coin a trade moved too: the USDT row and the BTC row.
fn coin_frame(usdt: f64, btc: f64, t: i64) -> AccountState {
    let btc_asset = Asset::from_word("BTC").expect("an asset");
    AccountState { balances: vec![(Asset::USDT, usdt), (btc_asset, btc)], ..frame(usdt, t) }
}

/// **A STAMP TIE, FRAME FIRST, a SALE: the frame holds it** (the lower way, as a sale whose frame our clock stamped).
/// 0.02 bought and its frame in order, BTC at 55 000; then a sale at 55 000 whose frame lands before its fill, both
/// stamped 50. Of the whole coin: the frame (USDT 2 100, BTC 0) shows it gone and the proceeds in the cash, so the
/// venue holds 2 100, and the fill's PnL (100) used to count a second time (2 200). Of 0.008: the frame (USDT 1 440,
/// BTC 0.012) holds 1 440 + 0.012 × 55 000 = 2 100.
#[test]
fn a_sale_tied_with_its_frame_landing_first_counts_its_proceeds_once() {
    let sold = |qty: f64, usdt: f64| {
        let mut a = spot_book(55_000.0);
        a.apply_fill(&fill("buy", 1, 0.02, 50_000.0, 0.0, 20));
        a.apply_account_state(&coin_frame(1_000.0, 0.02, 30), Asset::USDT);
        assert!(
            close(a.equity_all(0.0), 2_100.0),
            "PREMISE, the buy in order: {}",
            a.equity_all(0.0)
        );
        a.apply_account_state(&coin_frame(usdt, 0.02 - qty, 50), Asset::USDT);
        let at_frame = a.equity_all(0.0);
        a.apply_fill(&fill("sell", -1, qty, 55_000.0, 0.0, 50));
        (at_frame, a.equity_all(0.0))
    };
    let (whole, part) = (sold(0.02, 2_100.0), sold(0.008, 1_440.0));
    assert!(
        [whole.0, whole.1, part.0, part.1].iter().all(|eq| close(*eq, 2_100.0)),
        "a sale tied with its frame, the frame first: the whole coin (at the frame, after the fill) {whole:?}, 0.008 of \
         it {part:?}; correct: 2 100 each"
    );
}

/// A STAMP TIE keeps the order they landed in, as before: the frames and fills of a feed that stamps them alike (or
/// not at all) are folded in arrival order.
#[test]
fn a_fill_stamped_with_its_frame_keeps_the_order_they_landed_in() {
    let mut a = spot_book(50_000.0);
    a.apply_fill(&fill("buy", 1, 0.02, 50_000.0, 0.0, 10));
    a.apply_account_state(&frame(1_000.0, 10), Asset::USDT);
    assert!(close(a.equity_all(0.0), 2_000.0), "{}", a.equity_all(0.0));
}

/// **A bybit figure counts the coin it paid for once a pass has read it**: the pass's read is of the account mode that
/// pays the coin (a unified wallet), so the frames' figure is then what the venue holds. USDT 2 000 (10), a buy of 0.02
/// BTC at 50 000 (20), USDT 1 000 (30), BTC at 55 000: 1 100 before the pass (`figure_unproven.rs`), 2 100 after it.
#[test]
fn a_bybit_figure_counts_its_coin_paid_once_a_pass_read_it() {
    let bybit = |cash: f64, t: i64| AccountState { venue: Venue::Bybit, ..frame(cash, t) };
    let mut a = Account::new(1.0, Venue::Bybit, None, BalanceMode::Delta);
    a.admit_margin_mode(SPOT, Some(MarginMode::Cash));
    a.apply_account_state(&bybit(2_000.0, 10), Asset::USDT);
    a.apply_fill(&FillEvent { venue: Venue::Bybit, ..fill("buy", 1, 0.02, 50_000.0, 0.0, 20) });
    a.apply_account_state(&bybit(1_000.0, 30), Asset::USDT);
    a.set_mark_from(Venue::Bybit, SPOT, 55_000.0, MarkSource::VenueMark, 1);
    let before = a.equity_all(0.0);
    a.anchor_pass_balance(0, a.fills_noted());
    let after = a.equity_all(0.0);
    assert!(
        close(before, 1_100.0) && close(after, 2_100.0),
        "bybit, a pass after the frames: equity before it {before}, after it {after}; correct: 1 100 then 2 100"
    );
}
