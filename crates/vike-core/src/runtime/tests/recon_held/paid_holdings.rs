//! **A venue's cash figure is the cash LEFT after it paid for the holdings, and equity adds their cost back**
//! (`vike_execution::Account::paid_at_balance_sync`, `vike_venues::balance_paid_holdings`). Without it the equity of a
//! spot coin or a share is its unrealized PnL alone, short by its whole cost: the margin clock sold a paid-for long
//! (a share) or a unified account's perpetual beside a spot holding, and an `order_target_percent`
//! strategy undid its own spot buy. Each test reads the figures the venue itself holds: its cash plus its
//! holdings at the mark. A crypto venue whose row is `BalancePaidHoldings::None` values its figure as cash alone
//! (`vike_venues::balance_paid_holdings`): what it means turns on an account mode no client states.

use super::*;
use vike_model::events::{FillEvent, LiquiditySide, PositionSide};
use vike_model::{InstrumentKey, MarginCallConfig, MarginMode, PositionStatusReport};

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
pub(super) fn live_core(venue: Venue, symbol: &str) -> CoreThread<RecordingClient> {
    let mut engine = Engine::new(
        Account::new(1.0, venue, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::default(),
        venue,
        symbol,
    );
    engine.share_sessions(vike_model::test_support::table());
    let mut c = core_of(engine, Vec::new(), CoreConfig::default());
    c.hot.config.margin_call = Some(MarginCallConfig::default());
    c
}

pub(super) fn mark(
    c: &mut CoreThread<RecordingClient>,
    venue: Venue,
    symbol: &str,
    px: f64,
    ts: i64,
) {
    c.engine_mut(0).price_board.set_mark(InstrumentKey::new(venue, symbol), px, ts);
}

fn mode_of(c: &CoreThread<RecordingClient>, venue: Venue, symbol: &str) -> Option<MarginMode> {
    let key = (InstrumentKey::new(venue, symbol), PositionSide::Both);
    c.engine(0).account.positions.get(&key).map(|p| p.margin_mode)
}

/// Every position the book holds: `(symbol, size, average, mode)`.
type Book = Vec<(String, f64, f64, MarginMode)>;

/// What the margin clock sent: `(symbol, side, qty)` per order.
type Orders = Vec<(String, i32, f64)>;

/// One share case: `(shares, mode, balance, equity, margin-clock orders)`.
type ShareCase = (f64, Option<MarginMode>, f64, f64, Orders);

fn book(c: &CoreThread<RecordingClient>) -> Book {
    let positions = c.engine(0).account.positions.iter();
    positions
        .map(|((k, _), p)| (k.symbol.to_string(), p.size, p.average_price, p.margin_mode))
        .collect()
}

fn sold(c: &CoreThread<RecordingClient>) -> Orders {
    c.engine(0).client.submissions.iter().map(|r| (r.symbol.to_string(), r.side, r.qty)).collect()
}

pub(super) fn equity(c: &CoreThread<RecordingClient>) -> f64 {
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
/// at `px` (`Cross`), the next legacy pass reading the cash left; then a 5 % fall. The venue holds
/// `left + spot_qty·0.95px − perp_qty·0.05px` against a maintenance of `perp_qty·0.95px·0.05`.
fn perp_beside_spot_after_a_drop(
    venue: Venue,
    perp: &str,
    spot: &str,
    spot_qty: f64,
    perp_qty: f64,
    px: f64,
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
        row(venue, spot, spot_qty, px, MarginMode::Cash),
        row(venue, perp, perp_qty, px, MarginMode::Cross),
    ];
    tick(&mut c, t, cash_pass_on(venue, false, 10_000.0 - spot_qty * px, rows));
    let fallen = px * 0.95;
    mark(&mut c, venue, spot, fallen, t);
    mark(&mut c, venue, perp, fallen, t);
    c.sweep_risk_clock(t);
    (book(&c), c.engine(0).account.balance, equity(&c), sold(&c))
}

/// Bybit UTA (`walletBalance`): 0.15 BTC at 60 000 spot, 0.1 perpetual; at 57 000 the venue holds
/// 1 000 + 0.15·57 000 − 0.1·3 000 = 9 250 against a maintenance of 285.
#[test]
fn a_perpetual_beside_a_spot_holding_survives_a_five_percent_drop() {
    let (book, balance, eq, sold) =
        perp_beside_spot_after_a_drop(Venue::Bybit, "BTCUSDT.P", "BTCUSDT", 0.15, 0.1, 60_000.0);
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

/// Okx (`cashBal` of the quote), the same book: on `acctLv` 2 (single-currency margin, which the client allows and
/// states nowhere) the coin is no collateral for the swap, so its figure is valued as cash alone, as before the paid
/// cost was counted: 1 000 − 0.15·3 000 − 0.1·3 000 = 250 against 285, and the margin clock reduces. Read as paid,
/// the coin hid the reduce.
#[test]
fn an_okx_spot_coin_beside_a_perpetual_does_not_hide_a_reduce() {
    let (book, balance, eq, sold) =
        perp_beside_spot_after_a_drop(Venue::Okx, "BTCUSDT.P", "BTCUSDT", 0.15, 0.1, 60_000.0);
    assert!(
        close(eq, 250.0) && reduced(&sold, "BTCUSDT.P"),
        "okx, legacy pass, BTC -5%: book {book:?}, balance {balance}, equity {eq}, margin-clock orders {sold:?}; \
         correct: equity 250 and a reduce of the perpetual"
    );
}

/// Hyperliquid, 300 HYPE at 30 spot beside a perpetual of 200: in its default mode (`Collateral::Perp`) a perp
/// engine's figure is the perp wallet, which paid for no spot coin, and the client states the mode to no one. Valued as
/// cash alone: 1 000 − 300·1.5 − 200·1.5 = 250 against 285, and the margin clock reduces.
#[test]
fn a_hyperliquid_spot_coin_beside_a_perpetual_does_not_hide_a_reduce() {
    let (book, balance, eq, sold) = perp_beside_spot_after_a_drop(
        Venue::Hyperliquid,
        "HYPEUSDC.P",
        "HYPEUSDC",
        300.0,
        200.0,
        30.0,
    );
    assert!(
        close(eq, 250.0) && reduced(&sold, "HYPEUSDC.P"),
        "hyperliquid, legacy pass, HYPE -5%: book {book:?}, balance {balance}, equity {eq}, margin-clock orders \
         {sold:?}; correct: equity 250 and a reduce of the perpetual"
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
fn paid_coin_book() -> CoreThread<RecordingClient> {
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
    c: &mut CoreThread<RecordingClient>,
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
fn free_to_buy(c: &CoreThread<RecordingClient>) -> f64 {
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
    fn step(c: &mut CoreThread<RecordingClient>, px: f64, now: i64) -> (f64, Option<f64>) {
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
            RecordingClient::default(),
            Venue::Binance,
            SPOT,
        );
        engine.share_sessions(vike_model::test_support::table());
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
