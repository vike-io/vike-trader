//! **A venue's cash figure is the cash LEFT after it paid for the holdings, and equity adds their cost back**
//! (`vike_execution::Account::paid_at_balance_sync`, `vike_venues::balance_paid_holdings`). Without it the equity of a
//! spot coin or a share is its unrealized PnL alone, short by its whole cost: the margin clock sold a paid-for long
//! (a share) or a unified account's perpetual beside a spot holding, and an `order_target_percent`
//! strategy undid its own spot buy. Each test reads the figures the venue itself holds: its cash plus its
//! holdings at the mark. A venue whose row is `BalancePaidHoldings::None` (the FX and CFD margin balances; no crypto
//! venue since 2026-12-28) values its figure as cash alone (`vike_venues::balance_paid_holdings`). The margin clock
//! judges equity less the part of each coin the venue does not take as collateral (`Account::collateral_excluded_priced`).

use super::*;
use vike_model::events::{FillEvent, LiquiditySide, PositionSide};
use vike_model::{InstrumentKey, MarginCallConfig, MarginMode, PositionStatusReport};
use vike_order_sessions::OrderSessions;

const AT: i64 = 1_000;

/// A fill of OUR order `tid` (an order id, so the spot rule's hand-trade guard does not drop it on a `Cash` symbol).
fn fill(venue: Venue, symbol: &str, tid: &str, side: i32, qty: f64, px: f64) -> Event {
    fill_at(venue, symbol, tid, side, qty, px, 0.0, 1)
}

/// [`fill`] stamped `t` by the venue, its commission `fee` in the account's money.
pub(super) fn fill_at(
    venue: Venue,
    symbol: &str,
    tid: &str,
    side: i32,
    qty: f64,
    px: f64,
    commission: f64,
    t: i64,
) -> Event {
    Event::Fill(FillEvent {
        trade_id: vike_model::events::TradeId::new(tid).expect("a non-empty trade id"),
        order_client_id: key(tid),
        venue,
        symbol: symbol.into(),
        side,
        last_qty: qty,
        last_price: px,
        commission,
        commission_asset: None,
        liquidity_side: LiquiditySide::Taker,
        timestamp: t,
        mark_price: None,
        position_side: PositionSide::Both,
    })
}

/// A venue position row agreeing with the book.
pub(super) fn row(
    venue: Venue,
    symbol: &str,
    qty: f64,
    px: f64,
    mode: MarginMode,
) -> PositionStatusReport {
    PositionStatusReport {
        venue,
        average_price: px,
        margin_mode: mode,
        ..position(symbol, qty, AT)
    }
}

/// A pass reporting `cash`; `diffed` is `flags.reconcile_balance` (the code default is `false`, the legacy every-pass seed).
pub(super) fn cash_pass_on(
    venue: Venue,
    diffed: bool,
    cash: f64,
    positions: Vec<PositionStatusReport>,
) -> ReconcileReports {
    ReconcileReports {
        venue,
        positions,
        balance: Some(cash),
        reconcile_balance: diffed,
        ..pass(Vec::new())
    }
}

/// A live core on `venue`/`symbol` with the margin call the live daemon arms by default
/// (`crates/vike-tradehub/src/tradehub_cli/live_runtime.rs`: `MarginCallConfig::default()`).
pub(super) fn live_core(venue: Venue, symbol: &str) -> CoreThread<RecordingClient<OrderSessions>> {
    let mut engine = Engine::new(
        Account::new(1.0, venue, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        venue,
        symbol,
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    let mut c = core_of(engine, Vec::new(), CoreConfig::default());
    c.hot.config.margin_call = Some(MarginCallConfig::default());
    c
}

pub(super) fn mark(
    c: &mut CoreThread<RecordingClient<OrderSessions>>,
    venue: Venue,
    symbol: &str,
    px: f64,
    ts: i64,
) {
    c.engine_mut(0).price_board.set_mark(InstrumentKey::new(venue, symbol), px, ts);
}

fn mode_of(
    c: &CoreThread<RecordingClient<OrderSessions>>,
    venue: Venue,
    symbol: &str,
) -> Option<MarginMode> {
    let key = (InstrumentKey::new(venue, symbol), PositionSide::Both);
    c.engine(0).account.positions.get(&key).map(|p| p.margin_mode)
}

/// Every position the book holds: `(symbol, size, average, mode)`.
type Book = Vec<(String, f64, f64, MarginMode)>;

/// What the margin clock sent: `(symbol, side, qty)` per order.
type Orders = Vec<(String, i32, f64)>;

/// One share case: `(shares, mode, balance, equity, margin-clock orders)`.
type ShareCase = (f64, Option<MarginMode>, f64, f64, Orders);

fn book(c: &CoreThread<RecordingClient<OrderSessions>>) -> Book {
    let positions = c.engine(0).account.positions.iter();
    positions
        .map(|((k, _), p)| (k.symbol.to_string(), p.size, p.average_price, p.margin_mode))
        .collect()
}

fn sold(c: &CoreThread<RecordingClient<OrderSessions>>) -> Orders {
    c.engine(0).client.submissions.iter().map(|r| (r.symbol.to_string(), r.side, r.qty)).collect()
}

pub(super) fn equity(c: &CoreThread<RecordingClient<OrderSessions>>) -> f64 {
    c.engine(0).resolved_equity(0.0, &c.hot.config.price_config)
}

pub(super) fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

// --- a share: alpaca and ibkr state no margin mode (`Cross`), and their cash falls by the whole cost --------------

/// Cash 10 000; buy `shares` of AAPL at 200; the next legacy pass (`flags.reconcile_balance` off) reads the cash left
/// (alpaca's `cash`, ibkr's `CashBalance`). Returns one [`ShareCase`] per case.
fn paid_share_on(venue: Venue) -> Vec<ShareCase> {
    const AAPL: &str = "AAPL";
    let mut seen = Vec::new();
    for shares in [50.0, 48.0] {
        let mut c = live_core(venue, AAPL);
        tick(&mut c, AT, cash_pass_on(venue, false, 10_000.0, Vec::new()));
        c.publish_to(0, fill(venue, AAPL, "buy", 1, shares, 200.0));
        let t = AT + PASS_MS;
        let left = 10_000.0 - shares * 200.0;
        let rows = vec![row(venue, AAPL, shares, 200.0, MarginMode::Cross)];
        tick(&mut c, t, cash_pass_on(venue, false, left, rows));
        mark(&mut c, venue, AAPL, 200.0, t);
        c.sweep_risk_clock(t);
        seen.push((
            shares,
            mode_of(&c, venue, AAPL),
            c.engine(0).account.balance,
            equity(&c),
            sold(&c),
        ));
    }
    seen
}

/// Alpaca: 100 % and 96 % of the cash in one share; the margin clock judged a cross pool of `cash` alone and sold.
#[test]
fn a_share_the_cash_paid_for_is_not_sold_by_the_margin_clock() {
    let seen = paid_share_on(Venue::Alpaca);
    assert!(
        seen.iter().all(|(_, _, _, eq, sold)| close(*eq, 10_000.0) && sold.is_empty()),
        "alpaca, legacy pass: (shares, mode, balance, equity, margin-clock orders) = {seen:?}; \
         correct: equity 10000 and no order"
    );
}

/// Ibkr's socket `CashBalance` takes the same path (`Every`): a same-currency share, the only book its socket reports
/// a figure beside (`crates/bridges/vike-ibkr/src/reconcile/socket.rs`'s `holds_foreign_stock`).
#[test]
fn an_ibkr_share_the_cash_paid_for_is_not_sold_by_the_margin_clock() {
    let seen = paid_share_on(Venue::Ibkr);
    assert!(
        seen.iter().all(|(_, _, _, eq, sold)| close(*eq, 10_000.0) && sold.is_empty()),
        "ibkr, legacy pass: (shares, mode, balance, equity, margin-clock orders) = {seen:?}; \
         correct: equity 10000 and no order"
    );
}

/// The DIFFED path (`flags.reconcile_balance` on), in the shape a restart leaves: the holding is in the book before
/// the first pass, which adopts the venue's cash whole.
#[test]
fn a_share_held_at_the_first_diffed_sync_is_not_sold() {
    const AAPL: &str = "AAPL";
    let mut c = live_core(Venue::Alpaca, AAPL);
    c.publish_to(0, fill(Venue::Alpaca, AAPL, "buy", 1, 50.0, 200.0));
    let rows = vec![row(Venue::Alpaca, AAPL, 50.0, 200.0, MarginMode::Cross)];
    tick(&mut c, AT, cash_pass_on(Venue::Alpaca, true, 0.0, rows));
    mark(&mut c, Venue::Alpaca, AAPL, 200.0, AT);
    c.sweep_risk_clock(AT);
    let (balance, eq, sold) = (c.engine(0).account.balance, equity(&c), sold(&c));
    assert!(
        close(eq, 10_000.0) && sold.is_empty(),
        "alpaca, diffed, holding open at the first sync: balance {balance}, equity {eq}, margin-clock orders \
         {sold:?}; correct: equity 10000 and no order"
    );
}

/// The diffed path with the buy AFTER the first sync: the pass's figure is the local cash less the cost the sync did
/// not pay (no drift), and the roll moves what it paid for to the share, so equity keeps the cost.
#[test]
fn a_share_bought_after_the_diffed_sync_keeps_its_cost() {
    const AAPL: &str = "AAPL";
    let mut c = live_core(Venue::Alpaca, AAPL);
    tick(&mut c, AT, cash_pass_on(Venue::Alpaca, true, 10_000.0, Vec::new()));
    c.publish_to(0, fill(Venue::Alpaca, AAPL, "buy", 1, 50.0, 200.0));
    let t = AT + PASS_MS;
    let rows = vec![row(Venue::Alpaca, AAPL, 50.0, 200.0, MarginMode::Cross)];
    tick_held(&mut c, t, cash_pass_on(Venue::Alpaca, true, 0.0, rows));
    mark(&mut c, Venue::Alpaca, AAPL, 200.0, t);
    c.sweep_risk_clock(t);
    let (balance, eq, sold) = (c.engine(0).account.balance, equity(&c), sold(&c));
    assert!(
        close(eq, 10_000.0) && sold.is_empty(),
        "alpaca, diffed, bought after the sync: balance {balance}, equity {eq}, orders {sold:?}, held {:?}",
        held_kinds(&c)
    );
}

/// THE ROLL: the first diffed sync adopts cash 0 beside 50 shares at 200; a sale of 20 at 210 follows; the next pass
/// (cash 4 200: the sale's proceeds, a drift the roll does not adopt) rolls the local figure forward with the sale's
/// PnL. What the first sync paid for stands through it: equity is 10 500 (4 200 + 30 × 210) before and after the roll,
/// and the margin clock sells nothing.
#[test]
fn the_roll_keeps_what_the_first_sync_paid_for() {
    const AAPL: &str = "AAPL";
    let mut c = live_core(Venue::Alpaca, AAPL);
    c.publish_to(0, fill(Venue::Alpaca, AAPL, "buy", 1, 50.0, 200.0));
    let rows = vec![row(Venue::Alpaca, AAPL, 50.0, 200.0, MarginMode::Cross)];
    tick(&mut c, AT, cash_pass_on(Venue::Alpaca, true, 0.0, rows));
    c.publish_to(0, fill(Venue::Alpaca, AAPL, "sell", -1, 20.0, 210.0));
    let t = AT + PASS_MS;
    mark(&mut c, Venue::Alpaca, AAPL, 210.0, t);
    let before = equity(&c);
    let rows = vec![row(Venue::Alpaca, AAPL, 30.0, 200.0, MarginMode::Cross)];
    tick(&mut c, t, cash_pass_on(Venue::Alpaca, true, 4_200.0, rows));
    let rolled = c.engine(0).account.balance;
    let after = equity(&c);
    c.sweep_risk_clock(t);
    assert!(
        close(before, 10_500.0) && close(after, 10_500.0) && sold(&c).is_empty(),
        "alpaca, diffed roll: equity before the roll {before}, after it {after} (local figure {rolled}), orders \
         {:?}; correct: 10500 both and no order",
        sold(&c)
    );
}

/// A PARTIAL SELL after the legacy pass (`flags.reconcile_balance` off): 50 shares at 200 paid from cash 10 000, then
/// 20 sold at 210 (the mark 210). The sale's proceeds are in the realized PnL until the next pass reads them in the
/// cash (4 200); equity is 10 500 on both sides of that pass.
#[test]
fn a_partial_sell_after_the_pass_keeps_the_rest_of_the_share_whole() {
    const AAPL: &str = "AAPL";
    let mut c = live_core(Venue::Alpaca, AAPL);
    tick(&mut c, AT, cash_pass_on(Venue::Alpaca, false, 10_000.0, Vec::new()));
    c.publish_to(0, fill(Venue::Alpaca, AAPL, "buy", 1, 50.0, 200.0));
    let t = AT + PASS_MS;
    let rows = vec![row(Venue::Alpaca, AAPL, 50.0, 200.0, MarginMode::Cross)];
    tick(&mut c, t, cash_pass_on(Venue::Alpaca, false, 0.0, rows));
    c.publish_to(0, fill(Venue::Alpaca, AAPL, "sell", -1, 20.0, 210.0));
    mark(&mut c, Venue::Alpaca, AAPL, 210.0, t);
    let before = equity(&c);
    c.sweep_risk_clock(t);
    let t = t + PASS_MS;
    let rows = vec![row(Venue::Alpaca, AAPL, 30.0, 200.0, MarginMode::Cross)];
    tick(&mut c, t, cash_pass_on(Venue::Alpaca, false, 4_200.0, rows));
    mark(&mut c, Venue::Alpaca, AAPL, 210.0, t);
    let after = equity(&c);
    c.sweep_risk_clock(t);
    assert!(
        close(before, 10_500.0) && close(after, 10_500.0) && sold(&c).is_empty(),
        "alpaca, partial sell: equity before the next pass {before}, after it {after}, orders {:?}; correct: 10500 \
         both and no order",
        sold(&c)
    );
}

// --- the diff and the roll read the same law (`flags.reconcile_balance` on, as the CI box runs it) ---------------------

/// **A buy after the first diffed sync is no `BalanceDrift`**: cash 10 000 synced, 50 shares bought at 200, the venue's
/// cash 0 beside them. The diff's expected figure is the local cash less the cost the sync did not pay, so nothing is
/// held for an operator to confirm unread (a real withdrawal would hide behind such a row).
#[test]
fn a_buy_after_the_diffed_sync_raises_no_balance_drift() {
    const AAPL: &str = "AAPL";
    let mut c = live_core(Venue::Alpaca, AAPL);
    tick(&mut c, AT, cash_pass_on(Venue::Alpaca, true, 10_000.0, Vec::new()));
    c.publish_to(0, fill(Venue::Alpaca, AAPL, "buy", 1, 50.0, 200.0));
    let t = AT + PASS_MS;
    let rows = vec![row(Venue::Alpaca, AAPL, 50.0, 200.0, MarginMode::Cross)];
    tick_held(&mut c, t, cash_pass_on(Venue::Alpaca, true, 0.0, rows));
    mark(&mut c, Venue::Alpaca, AAPL, 200.0, t);
    let (balance, eq, held) = (c.engine(0).account.balance, equity(&c), held_kinds(&c));
    assert!(
        held.is_empty() && close(eq, 10_000.0),
        "alpaca, diffed, bought after the sync: held {held:?}, balance {balance}, equity {eq}; correct: nothing held, \
         equity 10000"
    );
}

/// **A sale emptying a book the first sync paid for is no deposit**: 50 shares held at the first sync (cash 0), all
/// sold at 210, the venue's cash 10 500 on the next two passes. The sale's proceeds are what the shares the sync paid
/// for came back as: nothing is absorbed as a deposit and nothing is held.
#[test]
fn a_sale_emptying_a_book_the_first_sync_paid_for_absorbs_no_deposit() {
    const AAPL: &str = "AAPL";
    let mut c = live_core(Venue::Alpaca, AAPL);
    c.publish_to(0, fill(Venue::Alpaca, AAPL, "buy", 1, 50.0, 200.0));
    let rows = vec![row(Venue::Alpaca, AAPL, 50.0, 200.0, MarginMode::Cross)];
    tick(&mut c, AT, cash_pass_on(Venue::Alpaca, true, 0.0, rows));
    c.publish_to(0, fill(Venue::Alpaca, AAPL, "sell", -1, 50.0, 210.0));
    let t = AT + PASS_MS;
    tick_held(&mut c, t, cash_pass_on(Venue::Alpaca, true, 10_500.0, Vec::new()));
    let (balance, eq, held, absorbed) =
        (c.engine(0).account.balance, equity(&c), held_kinds(&c), absorbed_notes(&c));
    assert!(
        absorbed.is_empty() && held.is_empty() && close(eq, 10_500.0) && close(balance, 10_500.0),
        "alpaca, diffed, the book sold flat: absorbed {absorbed:?}, held {held:?}, balance {balance}, equity {eq}; \
         correct: nothing absorbed or held, balance and equity 10500"
    );
}

/// **A position the first diffed sync paid for keeps its cost when an operator confirms it**: a restart leaves the
/// book flat while the venue holds 50 AAPL at 200 and cash 0 (no fill in the lookback). The first sync adopts the cash
/// 0 and holds the `PositionOnlyExternal`; its confirm books the shares the figure already paid for, so equity is the
/// venue's 10 000 and the margin clock sells nothing (it read the shares' PnL alone, 0).
#[test]
fn a_position_the_first_diffed_sync_paid_for_keeps_its_cost_when_confirmed() {
    const AAPL: &str = "AAPL";
    let mut c = live_core(Venue::Alpaca, AAPL);
    let rows = vec![row(Venue::Alpaca, AAPL, 50.0, 200.0, MarginMode::Cross)];
    tick_held(&mut c, AT, cash_pass_on(Venue::Alpaca, true, 0.0, rows));
    let id = held_id_of(&c, ReconcileDivergenceKind::PositionOnlyExternal)
        .unwrap_or_else(|| panic!("PREMISE: the venue's shares are held: {:?}", held_kinds(&c)));
    c.confirm_reconcile(id);
    mark(&mut c, Venue::Alpaca, AAPL, 200.0, AT);
    c.sweep_risk_clock(AT);
    let (book, eq, sold) = (book(&c), equity(&c), sold(&c));
    assert!(
        close(eq, 10_000.0)
            && sold.is_empty()
            && book.iter().any(|(s, q, ..)| s == AAPL && close(*q, 50.0)),
        "alpaca, diffed, a confirmed position the first sync paid for: book {book:?}, equity {eq}, margin-clock \
         orders {sold:?}; correct: 50 held, equity 10000 and no order"
    );
}

/// **The same through a pass that did not read the symbol** (an on-demand AAPL a later pass's client was not told):
/// that pass, carrying another symbol's row, found no AAPL row and read the venue as holding none of what the first
/// sync paid for, so it dropped the hold. The confirm then took the cost out of cash a second time: equity 0, and the
/// margin clock sold the 50.
#[test]
fn a_position_the_first_diffed_sync_paid_for_keeps_its_cost_through_a_pass_that_did_not_read_it() {
    const AAPL: &str = "AAPL";
    let mut c = live_core(Venue::Alpaca, "MSFT");
    admit(&mut c, Venue::Alpaca, AAPL);
    let told = |told: bool, reports: ReconcileReports| ReconcileReports {
        admitted_symbols: Some(if told { vec![AAPL.to_string()] } else { Vec::new() }),
        ..reports
    };
    let rows = vec![row(Venue::Alpaca, AAPL, 50.0, 200.0, MarginMode::Cross)];
    tick_held(&mut c, AT, told(true, cash_pass_on(Venue::Alpaca, true, 0.0, rows)));
    let id = held_id_of(&c, ReconcileDivergenceKind::PositionOnlyExternal)
        .unwrap_or_else(|| panic!("PREMISE: the venue's shares are held: {:?}", held_kinds(&c)));
    let t = AT + PASS_MS;
    let other = vec![row(Venue::Alpaca, "MSFT", 0.0, 0.0, MarginMode::Cross)];
    tick(&mut c, t, told(false, cash_pass_on(Venue::Alpaca, true, 0.0, other)));
    c.confirm_reconcile(id);
    mark(&mut c, Venue::Alpaca, AAPL, 200.0, t);
    c.sweep_risk_clock(t);
    let (book, eq, sold) = (book(&c), equity(&c), sold(&c));
    assert!(
        close(eq, 10_000.0)
            && sold.is_empty()
            && book.iter().any(|(s, q, ..)| s == AAPL && close(*q, 50.0)),
        "alpaca, diffed, the paid AAPL confirmed after a pass not told AAPL: book {book:?}, equity {eq}, margin-clock \
         orders {sold:?}; correct: 50 held, equity 10000 and no order"
    );
}

// --- a unified account: a perpetual beside a spot holding on one engine -------------------------------------------

/// USDT 10 000 (USDC on hyperliquid), a spot buy of `spot_qty` at `px` (`Cash`) and a perpetual long of `perp_qty`
/// at `px` (`Cross`), the next legacy pass reading the cash left and stating the coin's collateral `rate`
/// (`PositionStatusReport::collateral_rate`); then a 5 % fall. The venue holds
/// `left + spot_qty·0.95px − perp_qty·0.05px` against a maintenance of `perp_qty·0.95px·0.05`.
fn perp_beside_spot_after_a_drop(
    venue: Venue,
    perp: &str,
    spot: &str,
    spot_qty: f64,
    perp_qty: f64,
    px: f64,
    rate: Option<f64>,
) -> (Book, f64, f64, Orders) {
    perp_beside_spot_after_a_fall(venue, perp, spot, spot_qty, perp_qty, px, 0.05, rate)
}

/// [`perp_beside_spot_after_a_drop`] with the price falling by the fraction `fall`.
fn perp_beside_spot_after_a_fall(
    venue: Venue,
    perp: &str,
    spot: &str,
    spot_qty: f64,
    perp_qty: f64,
    px: f64,
    fall: f64,
    rate: Option<f64>,
) -> (Book, f64, f64, Orders) {
    let mut c = live_core(venue, perp);
    c.engine_mut(0).push_extra_symbol(spot.into());
    c.engine_mut(0).account.admit_margin_mode(spot, Some(MarginMode::Cash));
    tick(&mut c, AT, cash_pass_on(venue, false, 10_000.0, Vec::new()));
    c.publish_to(0, fill(venue, spot, "spot-in", 1, spot_qty, px));
    c.publish_to(0, fill(venue, perp, "perp-in", 1, perp_qty, px));
    assert_eq!(
        (mode_of(&c, venue, spot), mode_of(&c, venue, perp)),
        (Some(MarginMode::Cash), Some(MarginMode::Cross)),
        "PREMISE: the book holds the spot `Cash` and the perpetual `Cross`: {:?}",
        book(&c)
    );
    let t = AT + PASS_MS;
    let rows = vec![
        PositionStatusReport {
            collateral_rate: rate,
            ..row(venue, spot, spot_qty, px, MarginMode::Cash)
        },
        row(venue, perp, perp_qty, px, MarginMode::Cross),
    ];
    tick(&mut c, t, cash_pass_on(venue, false, 10_000.0 - spot_qty * px, rows));
    let fallen = px * (1.0 - fall);
    mark(&mut c, venue, spot, fallen, t);
    mark(&mut c, venue, perp, fallen, t);
    c.sweep_risk_clock(t);
    (book(&c), c.engine(0).account.balance, equity(&c), sold(&c))
}

/// Bybit UTA (`walletBalance`): 0.15 BTC at 60 000 spot, 0.1 perpetual, the coin's collateral switch on (the pass
/// states rate 1); at 57 000 the venue holds 1 000 + 0.15·57 000 − 0.1·3 000 = 9 250 against a maintenance of 285.
#[test]
fn a_perpetual_beside_a_spot_holding_survives_a_five_percent_drop() {
    let (book, balance, eq, sold) = perp_beside_spot_after_a_drop(
        Venue::Bybit,
        "BTCUSDT.P",
        "BTCUSDT",
        0.15,
        0.1,
        60_000.0,
        Some(1.0),
    );
    assert!(
        close(eq, 9_250.0) && sold.is_empty(),
        "bybit UTA, legacy pass, BTC -5%: book {book:?}, balance {balance}, equity {eq}, margin-clock orders \
         {sold:?}; correct: equity 9250 and no order"
    );
}

/// Whether the margin clock sent a reduce of the perpetual `perp`.
fn reduced(sold: &Orders, perp: &str) -> bool {
    sold.iter().any(|(s, side, qty)| s == perp && *side == -1 && *qty > 0.0)
}

/// Okx (`cashBal` of the quote), the same book on a multi-currency margin account (`acctLv` 3) whose coin is switched
/// on as collateral, as MEASURED on the demo account on 2026-12-27
/// (`crates/bridges/okx/tests/offline/classes.rs`'s
/// `a_spot_buy_beside_a_perpetual_pays_its_cost_from_the_figure_and_the_coin_is_collateral`): the buy took exactly its
/// cost out of `cashBal` and the coin is inside the equity the venue margins the perpetual on. So the venue holds what
/// bybit's does, 9 250 against a maintenance of 285; the pass states the venue's 2 % discount (rate 0.98, `disEq` over
/// `eqUsd`), so the margin clock judges 9 250 − 0.02·8 550 = 9 079 and sends nothing. Valued as cash alone it read 250
/// and reduced a healthy perpetual: until 2026-12-28 this test was
/// `an_okx_spot_coin_beside_a_perpetual_does_not_hide_a_reduce` and asserted that, the expected behaviour of
/// single-currency margin (`acctLv` 2), which a live start refuses.
#[test]
fn an_okx_perpetual_beside_a_spot_coin_survives_a_five_percent_drop() {
    let (book, balance, eq, sold) = perp_beside_spot_after_a_drop(
        Venue::Okx,
        "BTCUSDT.P",
        "BTCUSDT",
        0.15,
        0.1,
        60_000.0,
        Some(0.98),
    );
    assert!(
        close(eq, 9_250.0) && sold.is_empty(),
        "okx, legacy pass, BTC -5%: book {book:?}, balance {balance}, equity {eq}, margin-clock orders {sold:?}; \
         correct: equity 9250 and no order"
    );
}

/// **A coin the venue does not pledge backs no perpetual in the margin clock.** The same book on okx and on bybit,
/// the coin switched off as collateral at the venue (okx's `collateralEnabled`, bybit's `collateralSwitch`: the pass
/// states rate 0) or its rate stated by no pass (unknown is not collateral). The venue margins the perpetual on the
/// USDT alone: after a 17 % fall that is 1 000 − 0.1·10 200 = −20, so it liquidated the perpetual on the way (from
/// about −16 %). Equity still counts the coin whole, 1 000 + 0.15·49 800 − 1 020 = 7 450, and the clock judges it less
/// the coin, −20, against a maintenance of 249: it reduces. Until 2026-12-28 this test was
/// `known_limit_a_coin_that_is_not_collateral_still_hides_a_reduce_from_the_margin_clock` and pinned no order (the
/// clock counted the coin whole, and would have reduced near −66 %).
#[test]
fn a_coin_the_venue_does_not_pledge_backs_no_perpetual_in_the_margin_clock() {
    let cases = [Venue::Okx, Venue::Bybit].map(|venue| [(venue, Some(0.0)), (venue, None)]);
    let seen: Vec<_> = cases
        .as_flattened()
        .iter()
        .map(|&(venue, rate)| {
            let (_, balance, eq, sold) = perp_beside_spot_after_a_fall(
                venue,
                "BTCUSDT.P",
                "BTCUSDT",
                0.15,
                0.1,
                60_000.0,
                0.17,
                rate,
            );
            (venue, rate, balance - 0.1 * 60_000.0 * 0.17, eq, reduced(&sold, "BTCUSDT.P"))
        })
        .collect();
    assert!(
        seen.iter()
            .all(|(.., usdt_alone, eq, cut)| *usdt_alone < 0.0 && close(*eq, 7_450.0) && *cut),
        "BTC -17%, the coin not pledged: (venue, the rate a pass stated, the USDT the venue margins the perpetual on, \
         equity, a reduce of the perpetual) {seen:?}; correct: that USDT below zero, equity 7450 and a reduce"
    );
}

/// **A coin the venue pledges backs the perpetual at the rate its row states.** The book of
/// [`a_coin_the_venue_does_not_pledge_backs_no_perpetual_in_the_margin_clock`], the coin switched on: okx at its 2 %
/// discount (rate 0.98), bybit at 1 (its tiered ratio is not read). After the 17 % fall the venue margins the perpetual
/// on 7 450 less the discount, far from its maintenance of 249 (it liquidates near −66 %), and the clock sends nothing.
#[test]
fn a_coin_the_venue_pledges_backs_the_perpetual_at_its_rate() {
    let seen = [(Venue::Okx, 0.98), (Venue::Bybit, 1.0)].map(|(venue, rate)| {
        let (_, _, eq, sold) = perp_beside_spot_after_a_fall(
            venue,
            "BTCUSDT.P",
            "BTCUSDT",
            0.15,
            0.1,
            60_000.0,
            0.17,
            Some(rate),
        );
        (venue, rate, eq, sold)
    });
    assert!(
        seen.iter().all(|(.., eq, sold)| close(*eq, 7_450.0) && sold.is_empty()),
        "BTC -17%, the coin pledged: (venue, rate, equity, margin-clock orders) {seen:?}; correct: equity 7450 and no \
         order"
    );
}

/// **A coin no pass has stated a rate for is out of the cross pool** (the fail-closed answer for a coin bought since
/// the last pass; on okx and bybit a start that still owes its first pass counts it whole:
/// [`a_restored_coin_no_pass_has_stated_backs_the_perpetual_whole_until_the_first_pass`]). The book of
/// [`a_coin_the_venue_does_not_pledge_backs_no_perpetual_in_the_margin_clock`] with no rate: at −5 % the clock judges
/// the USDT and the perpetual's PnL alone, 1 000 − 300 = 700 against 285, and sends nothing; at −13 % it is
/// 1 000 − 780 = 220 against 261, and it reduces (the venue liquidates from about −16 %).
#[test]
fn a_coin_no_pass_has_stated_is_out_of_the_margin_clock() {
    let cases = [Venue::Okx, Venue::Bybit].map(|venue| [(venue, 0.05), (venue, 0.13)]);
    let seen: Vec<_> = cases
        .as_flattened()
        .iter()
        .map(|&(venue, fall)| {
            let (_, _, _, sold) = perp_beside_spot_after_a_fall(
                venue,
                "BTCUSDT.P",
                "BTCUSDT",
                0.15,
                0.1,
                60_000.0,
                fall,
                None,
            );
            (venue, fall, reduced(&sold, "BTCUSDT.P"))
        })
        .collect();
    assert!(
        seen.iter().all(|&(_, fall, cut)| cut == (fall > 0.1)),
        "no rate stated: (venue, fall, a reduce of the perpetual) {seen:?}; correct: none at 5 %, a reduce at 13 %"
    );
}

// --- the restart window: a coin no pass has stated counts whole until the start's first pass (2026-12-28) ---------

/// A unified account's book: `(perpetual, spot pair, coin held, perpetual held, the price both were bought at)`.
type UnifiedBook = (&'static str, &'static str, f64, f64, f64);

/// USDT 1 000 left beside 0.15 BTC and a 0.1 perpetual, both bought at 60 000: the book of
/// [`a_coin_no_pass_has_stated_is_out_of_the_margin_clock`].
const BTC_BOOK: UnifiedBook = ("BTCUSDT.P", "BTCUSDT", 0.15, 0.1, 60_000.0);

/// USDC 1 000 left beside 300 HYPE and a perpetual of 200, both bought at 30: the book of
/// [`a_hyperliquid_spot_coin_counts_whole_and_backs_no_perpetual_in_the_margin_clock`], the same figures as
/// [`BTC_BOOK`]'s at every fall.
const HYPE_BOOK: UnifiedBook = ("HYPEUSDC.P", "HYPEUSDC", 300.0, 200.0, 30.0);

/// The venue's rows for `book`: the coin's, stating `rate`, and the perpetual's.
fn collateral_rows(
    venue: Venue,
    book: UnifiedBook,
    rate: Option<f64>,
) -> Vec<PositionStatusReport> {
    let (perp, spot, spot_qty, perp_qty, px) = book;
    vec![
        PositionStatusReport {
            collateral_rate: rate,
            ..row(venue, spot, spot_qty, px, MarginMode::Cash)
        },
        row(venue, perp, perp_qty, px, MarginMode::Cross),
    ]
}

/// `book` (cash 10 000 less the coin's cost) as a restart finds it: its account written to a snapshot after a pass that
/// stated the coin's rate `rate` (`None`: the snapshot a build before 2026-12-28 wrote, which keeps no rate), restored
/// into a core whose start owes its first pass (`CoreConfig::first_pass_owed`), the price 13 % down. On [`BTC_BOOK`]
/// equity is 1 000 + 0.15·52 200 − 0.1·7 800 = 8 050 against a maintenance of 261; less the whole coin it is 220.
fn restored_perp_beside_spot(
    venue: Venue,
    book: UnifiedBook,
    rate: Option<f64>,
) -> CoreThread<RecordingClient<OrderSessions>> {
    let (perp, spot, spot_qty, perp_qty, px) = book;
    let mut before = live_core(venue, perp);
    before.engine_mut(0).push_extra_symbol(spot.into());
    before.engine_mut(0).account.admit_margin_mode(spot, Some(MarginMode::Cash));
    tick(&mut before, AT, cash_pass_on(venue, false, 10_000.0, Vec::new()));
    before.publish_to(0, fill(venue, spot, "spot-in", 1, spot_qty, px));
    before.publish_to(0, fill(venue, perp, "perp-in", 1, perp_qty, px));
    let left = 10_000.0 - spot_qty * px;
    tick(
        &mut before,
        AT + PASS_MS,
        cash_pass_on(venue, false, left, collateral_rows(venue, book, rate)),
    );
    let restored =
        Account::restore(&before.engine(0).account.snapshot()).expect("the snapshot restores");
    let mut engine = Engine::new(
        restored,
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        venue,
        perp,
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    engine.push_extra_symbol(spot.into());
    let config = CoreConfig { first_pass_owed: vec![engine.route_key], ..CoreConfig::default() };
    let mut c = core_of(engine, Vec::new(), config);
    c.hot.config.margin_call = Some(MarginCallConfig::default());
    let t = AT + 2 * PASS_MS;
    c.hot.engine.now_ms = t;
    for symbol in [spot, perp] {
        mark(&mut c, venue, symbol, px * 0.87, t);
    }
    c
}

/// One risk-clock sweep at the core's clock: whether the margin clock has reduced the perpetual `perp` by now.
fn clock_reduces(c: &mut CoreThread<RecordingClient<OrderSessions>>, perp: &str) -> bool {
    let now = c.hot.engine.now_ms;
    c.sweep_risk_clock(now);
    reduced(&sold(c), perp)
}

/// **While a start owes its first pass, a coin no pass has stated backs the perpetual whole** (the owner's word of
/// 2026-12-28, «as you offer»: the margin clock counts it as it did before that day's law, until the first pass). The
/// book of [`restored_perp_beside_spot`] from a snapshot that keeps no rate: in the window the clock judges 8 050
/// against 261 and sends nothing. A pass whose balance read failed ends no window (a fetch that failed outright, or a
/// client NOT READY, delivers no pass at all: the window's first sweep), and the clock still sends nothing. The first
/// pass that lands states the rate 0: the clock judges 220 and reduces. Without the window the clock judged 220 at its
/// first sweep and reduced a perpetual the venue was margining on the coin, before the venue had said anything.
#[test]
fn a_restored_coin_no_pass_has_stated_backs_the_perpetual_whole_until_the_first_pass() {
    let seen = [Venue::Okx, Venue::Bybit].map(|venue| {
        let mut c = restored_perp_beside_spot(venue, BTC_BOOK, None);
        let (owed, eq) = (c.first_pass_owed(0), equity(&c));
        let window_cut = clock_reduces(&mut c, BTC_BOOK.0);
        let t = c.hot.engine.now_ms;
        let failed = ReconcileReports {
            balance: None,
            balance_failed: true,
            ..cash_pass_on(venue, false, 1_000.0, collateral_rows(venue, BTC_BOOK, None))
        };
        tick(&mut c, t, failed);
        let (failed_owed, failed_cut) = (c.first_pass_owed(0), clock_reduces(&mut c, BTC_BOOK.0));
        let rows = collateral_rows(venue, BTC_BOOK, Some(0.0));
        tick(&mut c, t, cash_pass_on(venue, false, 1_000.0, rows));
        let (pass_owed, pass_cut) = (c.first_pass_owed(0), clock_reduces(&mut c, BTC_BOOK.0));
        (venue, eq, (owed, window_cut), (failed_owed, failed_cut), (pass_owed, pass_cut))
    });
    assert!(
        seen.iter().all(|&(_, eq, window, failed, pass)| close(eq, 8_050.0)
            && window == (true, false)
            && failed == (true, false)
            && pass == (false, true)),
        "a restored coin with no rate, BTC -13%: (venue, equity, (the first pass owed, a reduce) in the window, after \
         a pass whose balance read failed, after the first pass stating rate 0) {seen:?}; correct: 8050, (true, \
         false), (true, false), (false, true)"
    );
}

/// **The first pass judges a restored coin by the rate it states, and a rate a snapshot kept judges it in the
/// window.** The book of [`restored_perp_beside_spot`], okx at its 2 % discount (0.98), bybit at 1: restored from a
/// snapshot with no rate, the clock's pool is the whole 8 050 in the window and 8 050 − 0.15·52 200·(1 − rate) once
/// the first pass states the rate (7 893.4 on okx); restored from a snapshot that kept the rate, it is that already in
/// the window. Neither reduces.
#[test]
fn the_first_pass_judges_a_restored_coin_by_the_rate_it_states() {
    let seen = [(Venue::Okx, 0.98), (Venue::Bybit, 1.0)].map(|(venue, rate)| {
        let pledged = 8_050.0 - 0.15 * 52_200.0 * (1.0 - rate);
        let mut unstated = restored_perp_beside_spot(venue, BTC_BOOK, None);
        let window = clock_equity(&unstated);
        let t = unstated.hot.engine.now_ms;
        let rows = collateral_rows(venue, BTC_BOOK, Some(rate));
        tick(&mut unstated, t, cash_pass_on(venue, false, 1_000.0, rows));
        let stated = clock_equity(&unstated);
        let mut kept = restored_perp_beside_spot(venue, BTC_BOOK, Some(rate));
        let kept_window = clock_equity(&kept);
        let cut = [&mut unstated, &mut kept].map(|c| clock_reduces(c, BTC_BOOK.0));
        (venue, pledged, window, stated, kept_window, cut)
    });
    assert!(
        seen.iter().all(|&(_, pledged, window, stated, kept, cut)| close(window, 8_050.0)
            && close(stated, pledged)
            && close(kept, pledged)
            && cut == [false; 2]),
        "BTC -13%, a restored coin: (venue, the pool at the stated rate, the clock's pool in the window with no rate, \
         after the first pass stated the rate, in the window with the rate kept, a reduce of each) {seen:?}; correct: \
         8050 in the window, the stated rate's pool after it and with it kept, no reduce"
    );
}

/// **The window holds only a coin no pass has EVER stated, on a venue whose pass states one** (the coordinator's ruling
/// of 2026-12-28 on the owner's «counts the coin whole, as before the update»). Each book is restored into a start that
/// owes its first pass, 13 % down, and the clock reduces inside the window, as it did before the window:
/// - okx and bybit, the snapshot keeping the rate 0 a pass before the restart stated (a stated 0 is kept): 220;
/// - binance and hyperliquid ([`HYPE_BOOK`]), whose pass states no rate
///   (`vike_venues::collateral_rate_stated_by_venue`): the coin is out of the pool, window or not, 220. The window
///   waits for the venue to state the rate, and these never will.
#[test]
fn the_window_leaves_out_a_coin_stated_zero_and_a_coin_on_a_venue_that_states_no_rate() {
    let cases = [
        (Venue::Okx, BTC_BOOK, Some(0.0)),
        (Venue::Bybit, BTC_BOOK, Some(0.0)),
        (Venue::Binance, BTC_BOOK, None),
        (Venue::Hyperliquid, HYPE_BOOK, None),
    ];
    let seen = cases.map(|(venue, book, rate)| {
        let mut c = restored_perp_beside_spot(venue, book, rate);
        let modes = (mode_of(&c, venue, book.1), mode_of(&c, venue, book.0));
        let (owed, eq) = (c.first_pass_owed(0), equity(&c));
        (venue, rate, modes, owed, eq, clock_reduces(&mut c, book.0))
    });
    let book_modes = (Some(MarginMode::Cash), Some(MarginMode::Cross));
    assert!(
        seen.iter().all(|&(.., modes, owed, eq, cut)| modes == book_modes
            && owed
            && close(eq, 8_050.0)
            && cut),
        "-13% inside the window: (venue, the rate the snapshot kept, the coin's and the perpetual's modes, the first \
         pass owed, equity, a reduce) {seen:?}; correct: (Cash, Cross), owed, 8050 and a reduce each"
    );
}

/// **Okx: a spot buy is counted once at every moment, by the fills kept beside the figure alone** (okx is not in
/// `vike_venues::balance_paid_holdings_wait_for_pass`). USDT 1 000 read by a pass; a buy of 0.002 BTC at 50 000 (100);
/// the coin at 55 000 (110). Okx sends no wallet frame, so until the next pass the figure is still the 1 000 that has not
/// paid the coin: 1 000 + 10, never 1 110. The pass then reads 900, which has: 900 + 100 + 10. Both ways a pass takes a
/// figure (`flags.reconcile_balance` off and on; on, the buy is no `BalanceDrift`). Valued as cash alone the pass read
/// 910, and with the flag on it held the buy's own cost as a drift.
#[test]
fn an_okx_spot_buy_is_counted_once_before_and_after_the_pass_that_reads_its_cash() {
    const SPOT: &str = "BTCUSDT";
    let seen = [false, true].map(|diffed| {
        let mut c = live_core(Venue::Okx, "BTCUSDT.P");
        c.engine_mut(0).push_extra_symbol(SPOT.into());
        c.engine_mut(0).account.admit_margin_mode(SPOT, Some(MarginMode::Cash));
        tick(&mut c, AT, cash_pass_on(Venue::Okx, diffed, 1_000.0, Vec::new()));
        c.publish_to(0, fill(Venue::Okx, SPOT, "buy", 1, 0.002, 50_000.0));
        mark(&mut c, Venue::Okx, SPOT, 55_000.0, AT);
        let between = equity(&c);
        let t = AT + PASS_MS;
        let rows = vec![row(Venue::Okx, SPOT, 0.002, 0.0, MarginMode::Cash)];
        tick_held(&mut c, t, cash_pass_on(Venue::Okx, diffed, 900.0, rows));
        mark(&mut c, Venue::Okx, SPOT, 55_000.0, t);
        (diffed, between, equity(&c), held_kinds(&c))
    });
    assert!(
        seen.iter().all(|(_, between, read, held)| close(*between, 1_010.0)
            && close(*read, 1_010.0)
            && held.is_empty()),
        "okx, a spot buy: (flags.reconcile_balance, equity between the fill and the pass, after the pass read 900, \
         held) {seen:?}; correct: 1010, 1010 and nothing held"
    );
}

/// The equity the margin clock judges the cross pool on: equity less the part of each `Cash` holding the venue does
/// not pledge (`Account::collateral_excluded_priced`), priced as the clock prices it, in or out of the restart window
/// (a coin no pass has stated whole in it on a venue whose pass states rates, as `sweep_margin_call_engine` reads it).
fn clock_equity(c: &CoreThread<RecordingClient<OrderSessions>>) -> f64 {
    let (e, config) = (c.engine(0), &c.hot.config.price_config);
    let unstated_whole =
        c.first_pass_owed(0) && vike_venues::collateral_rate_stated_by_venue(e.venue);
    equity(c)
        - e.account.collateral_excluded_priced(
            &|(k, _), p| e.resolved_position_price(*k, p.size, config),
            unstated_whole,
        )
}

/// **Okx: a pass whose cash was read BEFORE the buy never counts the coin paid.** The book of
/// [`an_okx_spot_buy_is_counted_once_before_and_after_the_pass_that_reads_its_cash`]: the pass reads 1 000 at `READ`,
/// the buy reaches the core at `READ + 5`, and the pass's reports fold at `READ + 10`. That 1 000 has not paid the
/// coin: 1 010, where counting it paid read 1 110. The next pass reads 900: 1 010. The margin clock, the coin's rate
/// stated by no pass, leaves its whole 110 out of both: 900, the USDT the venue margins a perpetual on, never above it.
#[test]
fn an_okx_buy_that_reached_the_core_after_the_pass_read_its_cash_is_not_counted_paid() {
    const SPOT: &str = "BTCUSDT";
    let mut c = live_core(Venue::Okx, "BTCUSDT.P");
    c.engine_mut(0).push_extra_symbol(SPOT.into());
    c.engine_mut(0).account.admit_margin_mode(SPOT, Some(MarginMode::Cash));
    tick(&mut c, AT, cash_pass_on(Venue::Okx, false, 1_000.0, Vec::new()));
    c.hot.engine.now_ms = READ + 5;
    c.publish_to(0, fill_at(Venue::Okx, SPOT, "buy", 1, 0.002, 50_000.0, 0.0, READ + 3));
    mark(&mut c, Venue::Okx, SPOT, 55_000.0, READ);
    let rows = vec![row(Venue::Okx, SPOT, 0.002, 0.0, MarginMode::Cash)];
    tick(&mut c, READ + 10, read_pass(Venue::Okx, false, 1_000.0, rows.clone()));
    let (raced, raced_clock) = (equity(&c), clock_equity(&c));
    let t = READ + PASS_MS;
    tick(&mut c, t, cash_pass_on(Venue::Okx, false, 900.0, rows));
    mark(&mut c, Venue::Okx, SPOT, 55_000.0, t);
    let (read, read_clock) = (equity(&c), clock_equity(&c));
    assert!(
        close(raced, 1_010.0)
            && close(read, 1_010.0)
            && close(raced_clock, 900.0)
            && close(read_clock, 900.0),
        "okx, a buy between the pass's read and its fold: equity after that pass {raced} (the clock's {raced_clock}), \
         after the next one read 900 {read} (the clock's {read_clock}) (balance {}, paid {}); correct: 1010 both, \
         the clock's 900 both",
        c.engine(0).account.balance,
        c.engine(0).account.paid_at_balance_sync
    );
}

/// **Hyperliquid: a spot coin counts whole in equity and backs no perpetual in the margin clock** (decision 0276's
/// amendment of 2026-12-28). 300 HYPE at 30 spot beside a perpetual of 200, on a unified account, whose USDC paid the
/// coin and does not take it as collateral (the wallet's `tokenToAvailableAfterMaintenance` lists USDC alone, and no
/// pass states a rate). After a 5 % fall equity is 1 000 + 300·28.5 − 200·1.5 = 9 250, and the clock judges it less
/// the coin, 700 against 285: nothing. After 13 % it judges 1 000 − 780 = 220 against 261: a reduce. A two-wallet
/// account cannot hold the coin on a perpetual mount (the bridge refuses the buy, #5085). Until 2026-12-28 this test was
/// `a_hyperliquid_spot_coin_beside_a_perpetual_does_not_hide_a_reduce`: the figure was valued as cash alone, 250 at
/// 5 %, and the clock reduced a healthy perpetual.
#[test]
fn a_hyperliquid_spot_coin_counts_whole_and_backs_no_perpetual_in_the_margin_clock() {
    let seen = [(0.05, 9_250.0), (0.13, 8_050.0)].map(|(fall, whole)| {
        let (_, _, eq, sold) = perp_beside_spot_after_a_fall(
            Venue::Hyperliquid,
            "HYPEUSDC.P",
            "HYPEUSDC",
            300.0,
            200.0,
            30.0,
            fall,
            None,
        );
        (fall, eq, close(eq, whole), reduced(&sold, "HYPEUSDC.P"))
    });
    assert!(
        seen.iter().all(|&(fall, _, whole, cut)| whole && cut == (fall > 0.1)),
        "hyperliquid, HYPE falling: (fall, equity, equity counts the coin whole, a reduce of the perpetual) {seen:?}; \
         correct: 9250 and nothing at 5 %, 8050 and a reduce at 13 %"
    );
}

/// The read of a hyperliquid testnet account's two wallets in `unifiedAccount` mode (#5069): flat (`a`), a BTC long
/// open (`b`, and `b` again at a lower mark), PURR bought beside it (`c`). Its SHAPE and identities are the venue's;
/// every amount is a round stand-in that keeps them (the file's `_provenance`).
const HYPERLIQUID_SPOT_BESIDE_PERPETUAL: &str = include_str!(
    "../../../../../bridges/hyperliquid/tests/fixtures/balance/testnet_spot_beside_perpetual_2026-12-27.json"
);

/// **Hyperliquid: a unified account's coin counts whole in equity, and the margin clock judges the venue's own USDC
/// `total`** (decision 0276's amendment of 2026-12-28; the #5069 read through the account law). Each pass hands the
/// core what the bridge reads from that read (`ReconcileClientHyperliquid::fetch_balance`: the USDC `total` less the
/// perpetual's `unrealizedPnl`, which is cash) and the BTC and PURR rows. No pass states the coin's collateral rate,
/// because the wallet lists USDC alone as available after maintenance (`tokenToAvailableAfterMaintenance`). At every
/// read, equity is the `total` plus the coin at its mark, and the cross pool the clock judges is the `total` alone.
/// Valued as cash alone (the `None` row until 2026-12-28), equity after the buy read the `total` and lost the coin.
#[test]
fn a_hyperliquid_unified_accounts_coin_counts_whole_and_the_clock_judges_its_usdc_total() {
    const PERP: &str = "BTCUSDC.P";
    const SPOT: &str = "PURRUSDC";
    let f: serde_json::Value =
        serde_json::from_str(HYPERLIQUID_SPOT_BESIDE_PERPETUAL).expect("the fixture parses");
    let n =
        |v: &serde_json::Value| v.as_str().and_then(|w| w.parse::<f64>().ok()).expect("a number");
    let total = |at: &str| n(&f[format!("{at}_spot")]["balances"][0]["total"]);
    let long = |at: &str| {
        f[format!("{at}_perpetual")]["assetPositions"].get(0).map(|p| p["position"].clone())
    };
    // What the bridge hands the core: the USDC `total` less the open perpetual's unrealized PnL.
    let figure = |at: &str| total(at) - long(at).map_or(0.0, |p| n(&p["unrealizedPnl"]));
    // The coin's mark is a stand-in; the PURR row's `total` is what the wallet holds after the commission taken in it.
    let coin_mark = 5.0;
    let purr = &f["c_perpetual_and_coin_spot"]["balances"][1];
    assert_eq!(purr["coin"], "PURR", "PREMISE: the coin's row");
    let coin = n(&purr["total"]);

    let mut c = live_core(Venue::Hyperliquid, PERP);
    c.engine_mut(0).push_extra_symbol(SPOT.into());
    c.engine_mut(0).account.admit_margin_mode(SPOT, Some(MarginMode::Cash));
    let mut seen = Vec::new();
    let mut t = AT;
    for at in ["a_flat", "b_perpetual", "b_perpetual_later", "c_perpetual_and_coin"] {
        let mut rows = Vec::new();
        if let Some(p) = long(at) {
            let (size, entry) = (n(&p["szi"]), n(&p["entryPx"]));
            if at == "b_perpetual" {
                c.publish_to(0, fill(Venue::Hyperliquid, PERP, "perp-in", 1, size, entry));
            }
            rows.push(row(Venue::Hyperliquid, PERP, size, entry, MarginMode::Cross));
            mark(&mut c, Venue::Hyperliquid, PERP, n(&p["positionValue"]) / size, t);
        }
        let coin_value = if at == "c_perpetual_and_coin" {
            c.publish_to(0, fill(Venue::Hyperliquid, SPOT, "spot-in", 1, coin, coin_mark));
            mark(&mut c, Venue::Hyperliquid, SPOT, coin_mark, t);
            rows.push(row(Venue::Hyperliquid, SPOT, coin, 0.0, MarginMode::Cash));
            coin * coin_mark
        } else {
            0.0
        };
        tick(&mut c, t, cash_pass_on(Venue::Hyperliquid, false, figure(at), rows));
        c.sweep_risk_clock(t);
        let (eq, clock) = (equity(&c), clock_equity(&c));
        let right = close(eq, total(at) + coin_value) && close(clock, total(at));
        seen.push((at, total(at), coin_value, eq, clock, right));
        t += PASS_MS;
    }
    assert!(
        seen.iter().all(|s| s.5) && sold(&c).is_empty(),
        "hyperliquid, unified: (read, the USDC total, the coin at its mark, equity, the clock's equity, right) \
         {seen:?}, margin-clock orders {:?}; correct: equity the total plus the coin, the clock's the total, no order",
        sold(&c)
    );
}

// --- where the law cannot tell what the figure holds, it never overstates (the re-review's I1, I2, M2, M7) ---------

/// When the pass's balance read began; the core folds its reports at `READ + 10`, and a stream fill can fold between.
pub(super) const READ: i64 = AT + PASS_MS;

/// `outboundAccountPosition` as the spot mapper folds it, stamped `t` (its `E`): the USDT and BTC rows.
pub(super) fn wallet(usdt: f64, btc: f64, t: i64) -> Event {
    Event::AccountState(vike_model::events::AccountState {
        venue: Venue::Binance,
        balances: vec![
            (vike_model::Asset::USDT, usdt),
            (vike_model::Asset::from_word("BTC").expect("an asset"), btc),
        ],
        timestamp: t,
        route_key: None,
    })
}

/// A pass whose balance read began at [`READ`], a pass journaled before its read was stamped (its start then orders
/// its figure, `ReconcileReports::fetch_started_ms`).
fn read_pass(
    venue: Venue,
    diffed: bool,
    cash: f64,
    positions: Vec<PositionStatusReport>,
) -> ReconcileReports {
    ReconcileReports {
        fetch_started_ms: Some(READ),
        ..cash_pass_on(venue, diffed, cash, positions)
    }
}

/// **I1, binance (`flags.reconcile_balance` off).** USDT 10 000; the pass reads it at `READ`; a market buy of 0.19 BTC
/// at 50 000 (9 500, commission 9.5) executes after the read, and its fill and wallet frame reach the core before the pass's
/// reports. The venue holds 490.5 + 0.19 × 50 000 = 9 990.5. The pass's 10 000 does not hold the buy: counted as
/// paid, equity read 19 500 and the gate's free buying power admitted a 9 000 buy against 490.5 of cash.
#[test]
fn a_buy_that_reached_the_core_after_the_pass_read_its_cash_is_not_counted_paid() {
    const SPOT: &str = "BTCUSDT";
    let mut c = live_core(Venue::Binance, SPOT);
    c.engine_mut(0).account.admit_margin_mode(SPOT, Some(MarginMode::Cash));
    tick(&mut c, AT, cash_pass_on(Venue::Binance, false, 10_000.0, Vec::new()));
    c.hot.engine.now_ms = READ + 5;
    c.publish_to(0, fill_at(Venue::Binance, SPOT, "buy", 1, 0.19, 50_000.0, 9.5, READ + 3));
    c.publish_to(0, wallet(490.5, 0.19, READ + 3));
    mark(&mut c, Venue::Binance, SPOT, 50_000.0, READ);
    let before = equity(&c);
    let rows = vec![row(Venue::Binance, SPOT, 0.19, 0.0, MarginMode::Cash)];
    tick(&mut c, READ + 10, read_pass(Venue::Binance, false, 10_000.0, rows));
    let after = equity(&c);
    assert!(
        close(before, 9_990.5) && close(after, 9_990.5),
        "binance, a buy between the pass's read and its fold: equity before the pass {before}, after it {after} \
         (balance {}, paid {}); correct: 9990.5 both",
        c.engine(0).account.balance,
        c.engine(0).account.paid_at_balance_sync
    );
}

/// **I1 at a restart's first diffed sync** (`flags.reconcile_balance` on, the CI box): the book is the snapshot's
/// (`Authoritative` at USD 10 000, no anchor), a buy of `qty` at `px` (9 500, commission 9.5) executes after the first pass's
/// read and reaches the core before its reports. The venue holds 490.5 + 9 500 = 9 990.5: the first sync read 19 500,
/// and on these venues (no wallet frame) the next two passes held a `BalanceDrift` of the correct 490.5 while the roll
/// kept writing 10 000. Returns `(equity after the first sync, after the next two passes, held kinds)`.
fn first_sync_race_on(
    venue: Venue,
    symbol: &str,
    qty: f64,
    px: f64,
) -> (f64, f64, Vec<ReconcileDivergenceKind>) {
    let mut c = live_core(venue, symbol);
    let account = &mut c.engine_mut(0).account;
    account.balance = 10_000.0;
    account.balance_mode = BalanceMode::Authoritative;
    c.hot.engine.now_ms = READ + 5;
    c.publish_to(0, fill_at(venue, symbol, "buy", 1, qty, px, 9.5, READ + 3));
    mark(&mut c, venue, symbol, px, READ);
    let rows = vec![row(venue, symbol, qty, px, MarginMode::Cross)];
    tick(&mut c, READ + 10, read_pass(venue, true, 10_000.0, rows.clone()));
    let first = equity(&c);
    let t = READ + PASS_MS;
    tick_held(&mut c, t, cash_pass_on(venue, true, 490.5, rows));
    mark(&mut c, venue, symbol, px, t);
    (first, equity(&c), held_kinds(&c))
}

#[test]
fn a_buy_between_the_first_syncs_read_and_its_fold_is_not_counted_paid() {
    let seen = [
        (Venue::Alpaca, "AAPL", 47.5, 200.0),
        (Venue::Ibkr, "AAPL", 47.5, 200.0),
        (Venue::Deribit, "BTC_USDC-27NOV26-80000-C", 1.0, 9_500.0),
    ]
    .map(|(venue, symbol, qty, px)| (venue, first_sync_race_on(venue, symbol, qty, px)));
    assert!(
        seen.iter().all(|(_, (first, later, held))| close(*first, 9_990.5)
            && close(*later, 9_990.5)
            && held.is_empty()),
        "(venue, (equity after the first sync, after the next two passes, held)) {seen:?}; correct: 9990.5, 9990.5 \
         and nothing held"
    );
}

/// **M2: a `BalanceDrift`'s frame is stamped by the pass's read**, not by when the pass folds: a fill between the two
/// is not in its figure. Cash 10 000 synced; the venue reads 7 000 (a withdrawal) at `READ`, the pass folds at
/// `READ + 10`.
#[test]
fn a_balance_drifts_frame_is_stamped_by_the_passs_read() {
    const AAPL: &str = "AAPL";
    let mut c = live_core(Venue::Alpaca, AAPL);
    tick(&mut c, AT, cash_pass_on(Venue::Alpaca, true, 10_000.0, Vec::new()));
    tick_held(&mut c, READ + 10, read_pass(Venue::Alpaca, true, 7_000.0, Vec::new()));
    let stamps: Vec<i64> = c
        .cold
        .reconcile_alerts
        .values()
        .filter(|h| h.kind == ReconcileDivergenceKind::BalanceDrift)
        .flat_map(|h| &h.proposed_events)
        .filter_map(|e| match e {
            Event::AccountState(s) => Some(s.timestamp),
            _ => None,
        })
        .collect();
    assert_eq!(stamps, [READ], "the held BalanceDrift's frame stamps; correct: the read's {READ}");
}

/// **I2: a coin that left a paid spot book by no trade takes its cost out of equity at its confirm.** Binance
/// (`flags.reconcile_balance` on): USDT 1 000 and 0.1 BTC bought at 50 000 (the first sync pays it: equity 6 000).
/// The user withdraws the coin; the wallet row reads 0 and the confirm flattens the book at its own average. The
/// venue holds 1 000: the cost stayed in what the figure paid (6 000), and the next two passes held the venue's
/// correct 1 000 as a 5 000 withdrawal.
#[test]
fn a_coin_withdrawn_from_a_paid_spot_book_takes_its_cost_out_at_the_confirm() {
    const SPOT: &str = "BTCUSDT";
    let mut c = live_core(Venue::Binance, SPOT);
    c.engine_mut(0).account.admit_margin_mode(SPOT, Some(MarginMode::Cash));
    c.publish_to(0, fill(Venue::Binance, SPOT, "buy", 1, 0.1, 50_000.0));
    let held_coin = vec![row(Venue::Binance, SPOT, 0.1, 0.0, MarginMode::Cash)];
    tick(&mut c, AT, cash_pass_on(Venue::Binance, true, 1_000.0, held_coin));
    mark(&mut c, Venue::Binance, SPOT, 50_000.0, AT);
    assert!(close(equity(&c), 6_000.0), "PREMISE: USDT 1 000 + 0.1 BTC at 50 000: {}", equity(&c));
    let t = AT + PASS_MS;
    let gone = vec![row(Venue::Binance, SPOT, 0.0, 0.0, MarginMode::Cash)];
    tick_held(&mut c, t, cash_pass_on(Venue::Binance, true, 1_000.0, gone.clone()));
    let id = held_id_of(&c, ReconcileDivergenceKind::PositionDrift)
        .unwrap_or_else(|| panic!("PREMISE: the wallet's drop is held: {:?}", held_kinds(&c)));
    c.confirm_reconcile(id);
    let confirmed = equity(&c);
    let t = t + PASS_MS;
    tick_held(&mut c, t, cash_pass_on(Venue::Binance, true, 1_000.0, gone));
    let (later, held) = (equity(&c), held_kinds(&c));
    assert!(
        close(confirmed, 1_000.0) && close(later, 1_000.0) && held.is_empty(),
        "binance, a withdrawn coin confirmed: equity at the confirm {confirmed}, after two passes {later}, held \
         {held:?}; correct: 1000, 1000 and nothing held"
    );
}

/// **M7: a confirmed position counts paid no more than the first sync found off the book.** Alpaca
/// (`flags.reconcile_balance` on): the first sync reads cash 10 000 beside 50 AAPL at 200 the book does not hold; the
/// strategy then buys 10 and the user 20 more by hand, so the venue holds 80 and cash 4 000 (equity 20 000). The
/// confirm of the 70-share drift counted all 70 as paid by the first sync, which paid for 50: 24 000.
#[test]
fn a_confirmed_position_counts_paid_only_what_the_first_sync_found_off_the_book() {
    const AAPL: &str = "AAPL";
    let mut c = live_core(Venue::Alpaca, AAPL);
    let off_book = vec![row(Venue::Alpaca, AAPL, 50.0, 200.0, MarginMode::Cross)];
    tick(&mut c, AT, cash_pass_on(Venue::Alpaca, true, 10_000.0, off_book));
    c.publish_to(0, fill(Venue::Alpaca, AAPL, "buy", 1, 10.0, 200.0));
    let t = AT + PASS_MS;
    let rows = vec![row(Venue::Alpaca, AAPL, 80.0, 200.0, MarginMode::Cross)];
    tick_held(&mut c, t, cash_pass_on(Venue::Alpaca, true, 4_000.0, rows));
    let id = held_id_of(&c, ReconcileDivergenceKind::PositionDrift)
        .unwrap_or_else(|| panic!("PREMISE: the 70-share drift is held: {:?}", held_kinds(&c)));
    c.confirm_reconcile(id);
    mark(&mut c, Venue::Alpaca, AAPL, 200.0, t);
    let (book, eq) = (book(&c), equity(&c));
    assert!(
        close(eq, 20_000.0) && book.iter().any(|(s, q, ..)| s == AAPL && close(*q, 80.0)),
        "alpaca, a confirmed drift beyond what the first sync paid for: book {book:?}, equity {eq} (balance {}, paid \
         {}); correct: 80 held, equity 20000",
        c.engine(0).account.balance,
        c.engine(0).account.paid_at_balance_sync
    );
}

/// Binance (`flags.reconcile_balance` on): the first sync reads USDT 6 000, a buy of 0.1 BTC at 50 000, its wallet
/// frame (USDT 1 000, BTC 0.1) and the mark at 50 000: equity 6 000, the coin's cost paid by the figure.
fn paid_coin_book() -> CoreThread<RecordingClient<OrderSessions>> {
    const SPOT: &str = "BTCUSDT";
    let mut c = live_core(Venue::Binance, SPOT);
    c.engine_mut(0).account.admit_margin_mode(SPOT, Some(MarginMode::Cash));
    tick(&mut c, AT, cash_pass_on(Venue::Binance, true, 6_000.0, Vec::new()));
    c.publish_to(0, fill(Venue::Binance, SPOT, "buy", 1, 0.1, 50_000.0));
    c.publish_to(0, wallet(1_000.0, 0.1, 2));
    mark(&mut c, Venue::Binance, SPOT, 50_000.0, AT);
    assert!(close(equity(&c), 6_000.0), "PREMISE: USDT 1 000 + 0.1 BTC at 50 000: {}", equity(&c));
    c
}

/// Two passes reporting cash `cash` and the BTC wallet row empty; then the confirm of the held drift and two passes
/// more. Returns `(equity after the first two passes, held then, equity at the confirm, after the next two, held)`.
fn coin_gone_then_confirmed(
    c: &mut CoreThread<RecordingClient<OrderSessions>>,
    cash: f64,
) -> (f64, Vec<ReconcileDivergenceKind>, f64, f64, Vec<ReconcileDivergenceKind>) {
    let gone = vec![row(Venue::Binance, "BTCUSDT", 0.0, 0.0, MarginMode::Cash)];
    let t = AT + PASS_MS;
    tick_held(c, t, cash_pass_on(Venue::Binance, true, cash, gone.clone()));
    let (at_pass, held_then) = (equity(c), held_kinds(c));
    let id = held_id_of(c, ReconcileDivergenceKind::PositionDrift)
        .unwrap_or_else(|| panic!("PREMISE: the wallet's drop is held: {held_then:?}"));
    c.confirm_reconcile(id);
    let confirmed = equity(c);
    tick_held(c, t + PASS_MS, cash_pass_on(Venue::Binance, true, cash, gone));
    (at_pass, held_then, confirmed, equity(c), held_kinds(c))
}

/// What the gate leaves free to buy with: equity less the margin in use (a `Cash` coin charged at its whole value).
fn free_to_buy(c: &CoreThread<RecordingClient<OrderSessions>>) -> f64 {
    equity(c) - c.engine(0).cross_margin_in_use(&c.hot.config.price_config, 1.0)
}

/// **A withdrawn coin is out of equity from the frame that shows it gone, before its confirm.** The coin of
/// [`paid_coin_book`] is withdrawn: its frame is a lone BTC row of 0, which writes no cash, and the venue holds USDT
/// 1 000 alone. The frame's coin row was never read and every figure after it re-anchored the coin's cost as paid at
/// the book's size, so equity read 6 000 until a pass, feeding sizing, the drawdown base and the margin clock.
#[test]
fn a_withdrawn_coin_is_out_of_equity_from_the_frame_that_shows_it_gone() {
    let mut c = paid_coin_book();
    c.publish_to(
        0,
        Event::AccountState(vike_model::events::AccountState {
            venue: Venue::Binance,
            balances: vec![(vike_model::Asset::from_word("BTC").expect("an asset"), 0.0)],
            timestamp: 3,
            route_key: None,
        }),
    );
    let (at_frame, free) = (equity(&c), free_to_buy(&c));
    let seen = coin_gone_then_confirmed(&mut c, 1_000.0);
    let (at_pass, held_then, confirmed, later, held) = &seen;
    assert!(
        close(at_frame, 1_000.0)
            && close(free, 1_000.0)
            && close(*at_pass, 1_000.0)
            && held_then == &[ReconcileDivergenceKind::PositionDrift]
            && close(*confirmed, 1_000.0)
            && close(*later, 1_000.0)
            && held.is_empty(),
        "binance, a withdrawn coin: equity at its frame {at_frame} (free to buy {free}); (after the passes, held, at \
         the confirm, after it, held) {seen:?}; correct: 1000 (free 1000), then 1000 with only the drift held, 1000, \
         1000 and nothing held"
    );
}

/// **A coin sold by hand is out of equity from the frame that shows it gone, its gain with it.** The coin of
/// [`paid_coin_book`] is sold by hand at 52 000 (no order of ours: the spot guard folds no fill), its frame USDT 6 200
/// and BTC 0, the mark 52 000. The venue holds 6 200. The frame re-anchored the gone coin's cost as paid (11 400), and
/// from the pass to the confirm the book still counted the gone coin's gain (6 400): equity is never above the venue's.
#[test]
fn a_coin_sold_by_hand_is_out_of_equity_from_the_frame_that_shows_it_gone() {
    let mut c = paid_coin_book();
    c.publish_to(0, wallet(6_200.0, 0.0, 3));
    mark(&mut c, Venue::Binance, "BTCUSDT", 52_000.0, AT);
    let (at_frame, free) = (equity(&c), free_to_buy(&c));
    let seen = coin_gone_then_confirmed(&mut c, 6_200.0);
    let (at_pass, held_then, confirmed, later, held) = &seen;
    assert!(
        close(at_frame, 6_200.0)
            && close(free, 6_200.0)
            && close(*at_pass, 6_200.0)
            && held_then == &[ReconcileDivergenceKind::PositionDrift]
            && close(*confirmed, 6_200.0)
            && close(*later, 6_200.0)
            && held.is_empty(),
        "binance, a coin sold by hand: equity at its frame {at_frame} (free to buy {free}); (after the passes, held, \
         at the confirm, after it, held) {seen:?}; correct: 6200 (free 6200), then 6200 with only the drift held, \
         6200, 6200 and nothing held"
    );
}

/// **A partial confirm's shrink moves no paid cost a later frame could add back.** The coin of [`paid_coin_book`] is
/// half sold by hand at 52 000: its frame USDT 3 600 and BTC 0.05, the mark 52 000; the pass finds 0.05 of the book's
/// 0.1 and the confirm shrinks the book to it. The venue holds 3 600 + 0.05 × 52 000 = 6 200. The shrink's row recorded
/// the 2 500 the shortfall had taken out already as a cost it moved, so a frame stamped before it (the venue's 4, the
/// shrink the engine's clock) added it back: 8 700.
#[test]
fn a_partial_confirm_moves_no_paid_cost_a_later_frame_adds_back() {
    let mut c = paid_coin_book();
    c.publish_to(0, wallet(3_600.0, 0.05, 3));
    mark(&mut c, Venue::Binance, "BTCUSDT", 52_000.0, AT);
    let half = vec![row(Venue::Binance, "BTCUSDT", 0.05, 0.0, MarginMode::Cash)];
    tick_held(&mut c, AT + PASS_MS, cash_pass_on(Venue::Binance, true, 3_600.0, half));
    let id = held_id_of(&c, ReconcileDivergenceKind::PositionDrift)
        .unwrap_or_else(|| panic!("PREMISE: the half is held: {:?}", held_kinds(&c)));
    c.confirm_reconcile(id);
    let (confirmed, book) = (equity(&c), book(&c));
    c.publish_to(0, wallet(3_600.0, 0.05, 4));
    let later = equity(&c);
    assert!(
        close(confirmed, 6_200.0)
            && close(later, 6_200.0)
            && book.iter().any(|(s, q, ..)| s == "BTCUSDT" && close(*q, 0.05)),
        "binance, half a coin sold by hand: book {book:?} at the confirm, equity {confirmed}, after a frame stamped \
         before the shrink {later} (balance {}, paid {}); correct: 0.05 held, 6200 and 6200",
        c.engine(0).account.balance,
        c.engine(0).account.paid_at_balance_sync
    );
}

/// **A holding the pass's report leaves out counts as gone**, as `diff` raises it (`OrphanLocalPosition`). Alpaca
/// (`flags.reconcile_balance` on): 50 AAPL bought at 200 with the whole cash, 10 000; a pass reports 20 of them (equity
/// 4 000), the next leaves AAPL out of a report that lists another symbol. The venue holds nothing. The missing row was
/// skipped, and the shortfall the pass before found dropped with it, so the 10 000 counted as paid again.
#[test]
fn a_holding_the_pass_leaves_out_counts_as_gone() {
    const AAPL: &str = "AAPL";
    let mut c = live_core(Venue::Alpaca, AAPL);
    tick(&mut c, AT, cash_pass_on(Venue::Alpaca, true, 10_000.0, Vec::new()));
    c.publish_to(0, fill(Venue::Alpaca, AAPL, "buy", 1, 50.0, 200.0));
    mark(&mut c, Venue::Alpaca, AAPL, 200.0, AT);
    let t = AT + PASS_MS;
    let twenty = vec![row(Venue::Alpaca, AAPL, 20.0, 200.0, MarginMode::Cross)];
    tick_held(&mut c, t, cash_pass_on(Venue::Alpaca, true, 0.0, twenty));
    let part = equity(&c);
    let other = vec![row(Venue::Alpaca, "MSFT", 0.0, 0.0, MarginMode::Cross)];
    tick_held(&mut c, t + PASS_MS, cash_pass_on(Venue::Alpaca, true, 0.0, other));
    let held = held_kinds(&c);
    assert!(
        held.contains(&ReconcileDivergenceKind::OrphanLocalPosition),
        "PREMISE: the missing row is held as an orphan: {held:?}"
    );
    let missing = equity(&c);
    assert!(
        close(part, 4_000.0) && close(missing, 0.0),
        "alpaca, 50 AAPL the venue reports 20 of, then none: equity {part}, then {missing} (balance {}, paid {}); \
         correct: 4000, then 0",
        c.engine(0).account.balance,
        c.engine(0).account.paid_at_balance_sync
    );
}

/// The coin of [`paid_coin_book`] leaves by no trade of ours: its wallet frame `frame` (the venue's stamp `READ + 3`)
/// reaches the core at `READ + 5`, the mark `px`. A pass whose position read began at `started` (`None`: unknown) and
/// whose balance read (`READ + 8`) came after the frame reports the book's 0.1 BTC and the cash `cash` (the manager
/// reads positions before the balance). Returns `(equity after the frame, after the pass)`.
fn pass_after_frame(frame: Event, cash: f64, px: f64, started: Option<i64>) -> (f64, f64) {
    pass_after_frame_landed(frame, cash, px, started, READ + 5)
}

/// [`pass_after_frame`] with the frame reaching the core at `landed` on the engine's clock (`0`: no clock yet).
fn pass_after_frame_landed(
    frame: Event,
    cash: f64,
    px: f64,
    started: Option<i64>,
    landed: i64,
) -> (f64, f64) {
    let mut c = paid_coin_book();
    c.hot.engine.now_ms = landed;
    c.publish_to(0, frame);
    mark(&mut c, Venue::Binance, "BTCUSDT", px, READ);
    let at_frame = equity(&c);
    let rows = vec![row(Venue::Binance, "BTCUSDT", 0.1, 0.0, MarginMode::Cash)];
    let pass = ReconcileReports {
        balance_read_ms: Some(READ + 8),
        fetch_started_ms: started,
        ..read_pass(Venue::Binance, true, cash, rows)
    };
    tick(&mut c, READ + 10, pass);
    (at_frame, equity(&c))
}

/// **A pass whose position read began before a frame does not undo the gap that frame found.** The hand sale (frame
/// USDT 6 200 and BTC 0, the mark 52 000; the venue holds 6 200) and the withdrawal (a lone BTC 0 row, the mark 50 000;
/// the venue holds 1 000): the stale pass's 0.1 BTC replaced the frame's gap with none, and equity read 11 400 and
/// 6 000 until the next pass.
#[test]
fn a_pass_read_before_a_frame_does_not_undo_the_coin_it_found_gone() {
    let btc = vike_model::Asset::from_word("BTC").expect("an asset");
    let withdrawal = Event::AccountState(vike_model::events::AccountState {
        venue: Venue::Binance,
        balances: vec![(btc, 0.0)],
        timestamp: READ + 3,
        route_key: None,
    });
    let sale = pass_after_frame(wallet(6_200.0, 0.0, READ + 3), 6_200.0, 52_000.0, Some(READ));
    let withdrawn = pass_after_frame(withdrawal, 1_000.0, 50_000.0, Some(READ));
    assert!(
        close(sale.0, 6_200.0)
            && close(sale.1, 6_200.0)
            && close(withdrawn.0, 1_000.0)
            && close(withdrawn.1, 1_000.0),
        "binance, a pass read before the frame: (equity at the frame, after the pass) hand sale {sale:?}, withdrawal \
         {withdrawn:?}; correct: (6200, 6200) and (1000, 1000)"
    );
}

/// **A pass whose position read began after a frame landed is newer than it: its reading replaces the frame's gap.**
/// The withdrawal of [`a_pass_read_before_a_frame_does_not_undo_the_coin_it_found_gone`] (its frame lands at
/// `READ + 5`), then the coin comes back: a pass begun at `READ + 6` reports the book's 0.1 BTC, and the venue holds
/// 1 000 + 0.1 × 50 000 = 6 000. A pass begun as the frame landed (`READ + 5`), or whose start it does not carry, may
/// be older than the frame, which then stands: 1 000.
#[test]
fn a_pass_read_after_a_frame_landed_replaces_the_gap_it_found() {
    let withdrawal = Event::AccountState(vike_model::events::AccountState {
        venue: Venue::Binance,
        balances: vec![(vike_model::Asset::from_word("BTC").expect("an asset"), 0.0)],
        timestamp: READ + 3,
        route_key: None,
    });
    let seen = [Some(READ + 6), Some(READ + 5), None]
        .map(|started| (started, pass_after_frame(withdrawal.clone(), 1_000.0, 50_000.0, started)));
    let correct = [6_000.0, 1_000.0, 1_000.0];
    assert!(
        seen.iter()
            .zip(correct)
            .all(|((_, (at_frame, after)), eq)| close(*at_frame, 1_000.0) && close(*after, eq)),
        "binance, a withdrawal's frame landed at READ + 5 ({}), then a pass reporting the coin: (its position read's \
         start, (equity at the frame, after the pass)) {seen:?}; correct: 1000 at the frame, then {correct:?}",
        READ + 5
    );
}

/// **A frame that landed at no known moment keeps its gap against every pass** (`PaidShortfall::frame_landed_ms` of
/// `0`: the engine's clock had not started). The withdrawal of
/// [`a_pass_read_after_a_frame_landed_replaces_the_gap_it_found`] and a pass begun at `READ + 6` reporting the book's
/// 0.1 BTC: that pass may be older than the frame, which stands (1 000); read as having landed at `0`, the pass
/// replaced it (6 000).
#[test]
fn a_frame_that_landed_at_no_known_moment_keeps_its_gap() {
    let withdrawal = Event::AccountState(vike_model::events::AccountState {
        venue: Venue::Binance,
        balances: vec![(vike_model::Asset::from_word("BTC").expect("an asset"), 0.0)],
        timestamp: READ + 3,
        route_key: None,
    });
    let seen = pass_after_frame_landed(withdrawal, 1_000.0, 50_000.0, Some(READ + 6), 0);
    assert!(
        close(seen.0, 1_000.0) && close(seen.1, 1_000.0),
        "binance, a withdrawal's frame landing before the engine's clock started, then a pass begun at READ + 6 \
         reporting the coin: (equity at the frame, after the pass) {seen:?}; correct: (1000, 1000)"
    );
}

/// **A confirm of the first of two withdrawals keeps the second out.** The coin of [`paid_coin_book`]: 0.05 BTC is
/// withdrawn (a lone BTC 0.05 frame) and its drift held; the other 0.05 follows (a lone BTC 0 frame); the operator
/// confirms the held drift, which shrinks the book to 0.05; the mark 52 000. The venue holds 1 000. The confirm cleared
/// the whole gap, so the 0.05 the book still holds counted its gain: 1 100.
#[test]
fn a_confirm_of_the_first_of_two_withdrawals_keeps_the_second_out() {
    let btc = vike_model::Asset::from_word("BTC").expect("an asset");
    let lone = |qty: f64, t: i64| {
        Event::AccountState(vike_model::events::AccountState {
            venue: Venue::Binance,
            balances: vec![(btc, qty)],
            timestamp: t,
            route_key: None,
        })
    };
    let mut c = paid_coin_book();
    c.publish_to(0, lone(0.05, 3));
    let half = vec![row(Venue::Binance, "BTCUSDT", 0.05, 0.0, MarginMode::Cash)];
    tick_held(&mut c, AT + PASS_MS, cash_pass_on(Venue::Binance, true, 1_000.0, half));
    let id = held_id_of(&c, ReconcileDivergenceKind::PositionDrift)
        .unwrap_or_else(|| panic!("PREMISE: the first half is held: {:?}", held_kinds(&c)));
    c.publish_to(0, lone(0.0, 4));
    mark(&mut c, Venue::Binance, "BTCUSDT", 52_000.0, AT);
    c.confirm_reconcile(id);
    let (eq, book) = (equity(&c), book(&c));
    assert!(
        close(eq, 1_000.0) && book.iter().any(|(s, q, ..)| s == "BTCUSDT" && close(*q, 0.05)),
        "binance, two halves withdrawn, the first confirmed: book {book:?}, equity {eq} (balance {}, paid {}); \
         correct: 0.05 held, 1000",
        c.engine(0).account.balance,
        c.engine(0).account.paid_at_balance_sync
    );
}

/// A USDC option bought for 500 from USDC 10 000 (`diffed`: `flags.reconcile_balance`), held at the mark 500; then two
/// passes with an EMPTY position report and the cash `cash`, the mark `px`. Returns `(equity while held, after the
/// empty reports, the kinds held, the option the book still holds)`.
fn deribit_option_gone(
    diffed: bool,
    cash: f64,
    px: f64,
) -> (f64, f64, Vec<ReconcileDivergenceKind>, f64) {
    option_gone(Venue::Deribit, "BTC_USDC-27NOV26-80000-C", diffed, (cash, px), Vec::new())
}

/// [`deribit_option_gone`] on `venue`'s option `opt`, the two later passes reporting `gone` (no row, or a flat one).
fn option_gone(
    venue: Venue,
    opt: &str,
    diffed: bool,
    (cash, px): (f64, f64),
    gone: Vec<PositionStatusReport>,
) -> (f64, f64, Vec<ReconcileDivergenceKind>, f64) {
    let mut c = live_core(venue, opt);
    tick(&mut c, AT, cash_pass_on(venue, diffed, 10_000.0, Vec::new()));
    c.publish_to(0, fill(venue, opt, "buy", 1, 1.0, 500.0));
    let t = AT + PASS_MS;
    let rows = vec![row(venue, opt, 1.0, 500.0, MarginMode::Cross)];
    tick_held(&mut c, t, cash_pass_on(venue, diffed, 9_500.0, rows));
    mark(&mut c, venue, opt, 500.0, t);
    let held_it = equity(&c);
    tick_held(&mut c, t + PASS_MS, cash_pass_on(venue, diffed, cash, gone));
    mark(&mut c, venue, opt, px, t + PASS_MS);
    let size = book(&c).iter().find(|(s, ..)| s == opt).map_or(0.0, |(_, q, ..)| *q);
    (held_it, equity(&c), held_kinds(&c), size)
}

/// **A FLAT row says the venue holds none as no row does** (`vike_execution::recon::venue_holds_none`): alpaca's
/// position report makes up a size-0 row for a listed option it no longer holds. The OCC option bought for 500 from
/// 10 000 expires worthless (mark ≈ 0); the venue holds its cash, 9 500, and `diff` holds the flat row as a
/// `PositionDrift` (`quarantine`: the book keeps the option). The flat row read as a holding the lower way, its loss
/// counted on top of the premium taken out: 9 000.
#[test]
fn a_listed_option_a_flat_row_reports_counts_as_gone() {
    const OPT: &str = "SPY261218C00500000";
    let flat = vec![row(Venue::Alpaca, OPT, 0.0, 0.0, MarginMode::Cross)];
    let seen = option_gone(Venue::Alpaca, OPT, true, (9_500.0, 0.01), flat);
    let (held_it, gone, held, size) = &seen;
    assert!(
        close(*held_it, 10_000.0)
            && close(*gone, 9_500.0)
            && *held == vec![ReconcileDivergenceKind::PositionDrift]
            && close(*size, 1.0),
        "alpaca, an option then flat rows, expired worthless: (equity while held, after, held, the book's option) \
         {seen:?}; correct: (10000, 9500, [PositionDrift], 1)"
    );
}

/// **An empty position report is a flat account** (deribit's `parse_positions` keeps only the rows the venue sends,
/// and `private/get_positions` sends none for an option no longer held): the option is gone, its premium out of what
/// the figure paid and its PnL out of equity, gain and loss, and `diff` holds it as an orphan for an operator
/// (`quarantine`: nothing folds, the book keeps it). The venue holds the cash alone: 9 500 expired at the premium's
/// mark or worthless, 9 800 with a payout of 300 (`flags.reconcile_balance` on, the 300 is held as a `BalanceDrift`
/// beside the option and the local cash is 9 500). The premium stayed counted as paid (10 000); then its loss counted
/// on top of the premium taken out (9 000 worthless, 9 600 and 9 300 in the money), with no row to confirm.
#[test]
fn a_deribit_option_an_empty_report_leaves_out_counts_as_gone() {
    use vike_model::ReconcileDivergenceKind::{BalanceDrift, OrphanLocalPosition};
    let seen = [
        (true, 9_500.0, 500.0),
        (true, 9_500.0, 0.01),
        (false, 9_800.0, 300.0),
        (true, 9_800.0, 300.0),
    ]
    .map(|(diffed, cash, px)| ((diffed, cash, px), deribit_option_gone(diffed, cash, px)));
    let mut both = vec![OrphanLocalPosition, BalanceDrift];
    both.sort();
    let correct = [
        (9_500.0, vec![OrphanLocalPosition]),
        (9_500.0, vec![OrphanLocalPosition]),
        (9_800.0, vec![OrphanLocalPosition]),
        (9_500.0, both),
    ];
    let right = seen.iter().zip(&correct).all(|((_, (held_it, gone, held, size)), (eq, kinds))| {
        close(*held_it, 10_000.0) && close(*gone, *eq) && held == kinds && close(*size, 1.0)
    });
    assert!(
        right,
        "deribit, a USDC option then empty reports: ((diffed, cash, mark), (equity while held, after, held, the book's \
         option)) {seen:?}; correct: 10000 while held, then {correct:?}, the book keeping its 1"
    );
}

// --- a spot wallet frame and `order_target_percent` ---------------------------------------------------------------

mod target_percent {
    use super::*;
    use crate::testkit::mount_of;
    use std::sync::{Arc, Mutex};

    struct Idle;
    impl Strategy<LiveBroker<'_>> for Idle {}

    const SPOT: &str = "BTCUSDT";

    /// `outboundAccountPosition` as the spot mapper folds it: each changed asset's free + locked.
    fn frame(usdt: f64, btc: f64) -> Event {
        wallet(usdt, btc, 1)
    }

    /// One quote at `px`: the strategy calls `order_target_percent(1.0)`; returns the equity it read and the signed size
    /// of the one order it buffered (the buffer is then cleared, so nothing reaches the gate).
    fn step(
        c: &mut CoreThread<RecordingClient<OrderSessions>>,
        px: f64,
        now: i64,
    ) -> (f64, Option<f64>) {
        let seen = Arc::new(Mutex::new(Vec::<(f64, Option<f64>)>::new()));
        let s = Arc::clone(&seen);
        c.drive_strategy_tick_named("binance", SPOT, px, px, now, move |_, b| {
            b.order_target_percent(1.0);
            let sent = match b.submissions.as_slice() {
                [] => None,
                [o] => Some(f64::from(o.side) * o.qty),
                more => panic!("one order at most, got {}", more.len()),
            };
            s.lock().unwrap().push((vike_model::OrderBroker::equity(b), sent));
            b.clear_buffers();
        });
        let got = seen.lock().unwrap().clone();
        assert_eq!(got.len(), 1, "the mount heard the quote once");
        got[0]
    }

    /// Binance spot, USDT 1 000, BTC 50 000, a strategy at 100 %: it buys 0.02; the wallet frame after the buy says
    /// USDT 0, BTC 0.02. The target is met, so the strategy asks for nothing (it used to read equity 0 and sell it all
    /// back, then buy it again after the next frame: a round trip of commissions per frame).
    #[test]
    fn order_target_percent_does_not_undo_its_own_spot_buy() {
        let mut engine = Engine::new(
            Account::new(1.0, Venue::Binance, None, BalanceMode::Delta),
            RiskGate::new(RiskLimits::new()),
            RecordingClient::<OrderSessions>::default(),
            Venue::Binance,
            SPOT,
        );
        engine.share_sessions(vike_order_sessions::test_support::table());
        engine.account.admit_margin_mode(SPOT, Some(MarginMode::Cash));
        let config = CoreConfig {
            seed_cash: 1_000.0,
            strategy: Some(mount_of(Venue::Binance, SPOT, "1m", Box::new(Idle))),
            ..Default::default()
        };
        let mut c = core_of(engine, Vec::new(), config);
        c.publish_to(0, frame(1_000.0, 0.0));
        let flat = step(&mut c, 50_000.0, 8_000);
        c.publish_to(0, fill(Venue::Binance, SPOT, "buy", 1, 0.02, 50_000.0));
        // the buy is the strategy's own: its share (the fill's id is not one the core minted, so nothing credits it)
        let share = &mut c.hot.mount_attribution[0];
        (share.size, share.average_price) = (0.02, 50_000.0);
        c.publish_to(0, frame(0.0, 0.02));
        let after_buy = step(&mut c, 50_000.0, 9_000);
        let held = (c.engine(0).account.balance, book(&c));
        assert!(
            flat.1.is_some_and(|q| (q - 0.02).abs() < 1e-12),
            "PREMISE: flat at 1000 it buys 0.02, got {flat:?}"
        );
        assert!(
            close(after_buy.0, 1_000.0) && after_buy.1.is_none_or(|q| q.abs() < 1e-12),
            "binance spot, wallet frame ((balance, book) after the buy's frame {held:?}): (equity read, order asked) \
             flat {flat:?} -> after the buy and its frame {after_buy:?}; correct after the buy: equity 1000 and no order"
        );
    }
}
