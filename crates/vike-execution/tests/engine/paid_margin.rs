//! **What a venue's figure paid whole is in the equity once, and backs no order a second time.** An `Authoritative`
//! equity adds back the cost of the holdings the figure paid for (`Account::paid_at_balance_sync`), so:
//!
//! - the gate and the published free buying power charge such a holding at its whole value
//!   (`Engine::cross_margin_in_use`): a binance spot account admits no buy above what its cash pays, as before the
//!   holding was valued whole;
//! - a deribit USDC option's premium is such a holding (`vike_venues::balance_pays_premium`, typed where the symbol
//!   enters the engine): its figure paid a long's premium and took a short's, so neither is counted twice and the
//!   margin clock does not sell a long bought with most of the balance;
//! - a securities account's long option is charged its whole premium too (alpaca, ibkr), so the premium in equity backs
//!   no new order;
//! - a figure stamped by this process's clock (a pass-only venue's) orders no fill by the venue's stamp;
//! - the venue table names a figure `Spot` only where the venue pays the coin from it (I3).

use vike_execution::testing::{EngineBuilder, RecordingClient};
use vike_execution::{
    Engine, EventBusFold, EventBusOutbox, EventHandler, MarkSource, PriceBoardConfig,
    check_margin_call_priced,
};
use vike_model::events::{AccountState, Event, FillEvent, LiquiditySide, PositionSide, TradeId};
use vike_model::{Asset, MarginCallConfig, MarginMode, OrderRequest, OrderType, RiskLimits, Venue};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;
use vike_risk::margin_call::MarginCall;

const NOW: i64 = 1_000;
/// A figure read after the fills before it reached the core (`NOW`, the engine's clock at each fold): on a venue our clock
/// stamps the figure of, one read before a fill reached the core may not hold it (`Account::anchor_venue_balance`).
const READ_AFTER: i64 = NOW + 30;

fn engine(
    venue: Venue,
    symbol: &str,
    limits: RiskLimits,
) -> Engine<RecordingClient<OrderSessions>> {
    let mut e =
        EngineBuilder { venue, symbol: symbol.into(), limits, ..Default::default() }.build();
    e.now_ms = NOW;
    e
}

fn frame(venue: Venue, asset: Asset, cash: f64, t: i64) -> Event {
    Event::AccountState(AccountState {
        venue,
        balances: vec![(asset, cash)],
        timestamp: t,
        route_key: None,
    })
}

/// A fill of OUR order `tid` (an order id, so the spot rule's hand-trade guard keeps it), stamped `t`.
fn fill(venue: Venue, symbol: &str, tid: &str, side: i32, qty: f64, px: f64, t: i64) -> Event {
    Event::Fill(FillEvent {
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
    })
}

fn fold(e: &mut Engine<RecordingClient<OrderSessions>>, event: Event) {
    let folded = e.on_event(&event, &mut EventBusOutbox::default());
    assert!(matches!(folded, EventBusFold::Applied), "PREMISE: {event:?} folds");
}

fn mark(e: &mut Engine<RecordingClient<OrderSessions>>, venue: Venue, symbol: &str, px: f64) {
    e.account.set_mark_from(venue, symbol, px, MarkSource::VenueMark, NOW);
    e.price_board.set_mark(vike_model::InstrumentKey::new(venue, symbol), px, NOW);
}

fn config() -> PriceBoardConfig {
    PriceBoardConfig::default()
}

fn denied(
    e: &mut Engine<RecordingClient<OrderSessions>>,
    venue: Venue,
    symbol: &str,
    qty: f64,
    px: f64,
    oci: &str,
) -> Option<String> {
    let order = OrderRequest {
        order_client_id: key(oci),
        venue,
        symbol: symbol.into(),
        side: 1,
        qty,
        order_type: OrderType::Limit,
        price: Some(px),
        ..Default::default()
    };
    let mut outbox = EventBusOutbox::default();
    e.submit_order(&order, NOW, &mut outbox);
    outbox.0.iter().find_map(|event| match event {
        Event::OrderDenied(d) => Some(vike_execution::testing::said(
            d.error.map(vike_errors::NestedError::written).as_ref(),
            "",
        )),
        _ => None,
    })
}

/// **I1.** Binance spot, the margin lane armed (1x): USDT 1 100, a buy of 1 BTC at 1 000, the frame after it USDT 100.
/// Equity is 1 100 (the coin at the mark), and the cash is 100: a buy of 0.5 BTC (500) is refused, as it was while
/// equity left the coin out, and one of 0.05 (50) is admitted. Counted free, the coin let the gate admit the 500.
#[test]
fn a_binance_spot_coin_valued_whole_backs_no_buy_a_second_time() {
    const SPOT: &str = "BTCUSDT";
    let limits = RiskLimits { initial_margin_requirement: Some(1.0), ..RiskLimits::new() };
    let mut e = engine(Venue::Binance, SPOT, limits);
    e.account.admit_margin_mode(SPOT, Some(MarginMode::Cash));
    fold(&mut e, frame(Venue::Binance, Asset::USDT, 1_100.0, 10));
    fold(&mut e, fill(Venue::Binance, SPOT, "buy", 1, 1.0, 1_000.0, 20));
    fold(&mut e, frame(Venue::Binance, Asset::USDT, 100.0, 30));
    mark(&mut e, Venue::Binance, SPOT, 1_000.0);
    assert_eq!(e.resolved_equity(0.0, &config()), 1_100.0, "PREMISE: USDT 100 + 1 BTC at 1 000");

    let used = e.cross_margin_in_use(&config(), 1.0);
    let over = denied(&mut e, Venue::Binance, SPOT, 0.5, 1_000.0, "over");
    let within = denied(&mut e, Venue::Binance, SPOT, 0.05, 1_000.0, "within");
    assert!(
        used == 1_000.0
            && over.as_deref().is_some_and(|r| r.contains("insufficient-margin"))
            && within.is_none(),
        "margin in use {used} (correct: the coin's 1 000), a buy of 500 against USDT 100: {over:?} (correct: \
         insufficient-margin), a buy of 50: {within:?} (correct: admitted)"
    );
}

const OPTION: &str = "BTC_USDC-27NOV26-80000-C";

/// **I4, a long.** A deribit USDC option mount: USDC 10 000, a long of 1 at a premium of 9 600, the figure after it USDC
/// 400. The venue holds 400 + the option at 9 600 = 10 000; valued at its PnL alone (400) the long sat in the cross
/// pool against a maintenance of 480 and the margin clock sold it. Its premium backs no new order: it is in use whole.
#[test]
fn a_deribit_usdc_option_bought_with_most_of_the_balance_is_not_sold_by_the_margin_clock() {
    let mut e = engine(Venue::Deribit, OPTION, RiskLimits::new());
    fold(&mut e, frame(Venue::Deribit, Asset::USDC, 10_000.0, 10));
    fold(&mut e, fill(Venue::Deribit, OPTION, "long", 1, 1.0, 9_600.0, 20));
    fold(&mut e, frame(Venue::Deribit, Asset::USDC, 400.0, READ_AFTER));
    mark(&mut e, Venue::Deribit, OPTION, 9_600.0);
    let equity = e.resolved_equity(0.0, &config());
    let sweep = check_margin_call_priced(
        &e.account,
        equity,
        &MarginCallConfig::default(),
        false,
        |(k, _), p| e.resolved_position_price(*k, p.size, &config()),
    );
    let used = e.cross_margin_in_use(&config(), 0.5);
    assert!(
        equity == 10_000.0 && sweep == MarginCall::Healthy && used == 9_600.0,
        "deribit USDC long option: equity {equity} (correct: 10 000), the margin clock {sweep:?} (correct: healthy), \
         margin in use {used} (correct: the premium's 9 600)"
    );
}

/// **I4, a short.** The same mount: USDC 10 000, a short of 1 at a premium of 500, the figure after it USDC 10 500. The
/// venue holds 10 500 less the option it owes at 500 = 10 000; the premium it received was counted twice (10 500).
#[test]
fn a_deribit_usdc_option_sold_counts_the_premium_it_received_once() {
    let mut e = engine(Venue::Deribit, OPTION, RiskLimits::new());
    fold(&mut e, frame(Venue::Deribit, Asset::USDC, 10_000.0, 10));
    fold(&mut e, fill(Venue::Deribit, OPTION, "short", -1, 1.0, 500.0, 20));
    fold(&mut e, frame(Venue::Deribit, Asset::USDC, 10_500.0, 30));
    mark(&mut e, Venue::Deribit, OPTION, 500.0);
    let equity = e.resolved_equity(0.0, &config());
    assert_eq!(equity, 10_000.0, "deribit USDC short option: USDC 10 500 less the 500 owed");
}

/// **A figure older than the fills the book keeps counts a short's proceeds in it** (the 64-row cap): 65 shorts of 1 at
/// a premium of 5 after USDC 10 000, then a figure read before they reached the core, USDC 10 325. The lower reading
/// holds the proceeds that raised the cash: 10 325 less the 325 owed = 10 000. Read as nothing paid it was 10 325.
#[test]
fn a_figure_older_than_the_fills_kept_reads_a_shorts_proceeds_in_it() {
    let mut e = engine(Venue::Deribit, OPTION, RiskLimits::new());
    fold(&mut e, frame(Venue::Deribit, Asset::USDC, 10_000.0, 10));
    for n in 0..65 {
        fold(&mut e, fill(Venue::Deribit, OPTION, &format!("short-{n}"), -1, 1.0, 5.0, 20 + n));
    }
    fold(&mut e, frame(Venue::Deribit, Asset::USDC, 10_325.0, 30));
    mark(&mut e, Venue::Deribit, OPTION, 5.0);
    let equity = e.resolved_equity(0.0, &config());
    assert_eq!(
        equity, 10_000.0,
        "deribit, 65 shorts and an older figure: USDC 10 325 less the 325 owed"
    );
}

/// **A securities account's long option backs no new order with its premium** (alpaca, ibkr: `Every`). USD 1 000, a
/// long of 1 at a premium of 600, the figure after it USD 400: equity holds the option whole (1 000), so the gate must
/// charge it whole too. At the account's 0.5 rate it charged 300, and the free 700 admitted a buy of 500 margin that
/// the 400 of cash cannot pay. No option is marginable: its premium is its whole requirement.
#[test]
fn a_long_option_on_a_securities_account_backs_no_new_order_with_its_premium() {
    let mut seen = Vec::new();
    for (venue, option) in
        [(Venue::Ibkr, "SPY.SMART.USD.OPT.20261218.500.C"), (Venue::Alpaca, "SPY261218C00500000")]
    {
        let limits = RiskLimits { initial_margin_requirement: Some(0.5), ..RiskLimits::new() };
        let mut e = engine(venue, option, limits);
        fold(&mut e, frame(venue, Asset::USD, 1_000.0, 10));
        fold(&mut e, fill(venue, option, "long", 1, 1.0, 600.0, 20));
        fold(&mut e, frame(venue, Asset::USD, 400.0, READ_AFTER));
        mark(&mut e, venue, option, 600.0);
        let equity = e.resolved_equity(0.0, &config());
        let used = e.cross_margin_in_use(&config(), 0.5);
        let over = denied(&mut e, venue, option, 1.0, 1_000.0, "over");
        let within = denied(&mut e, venue, option, 0.5, 1_000.0, "within");
        seen.push((venue, equity, used, over, within));
    }
    assert!(
        seen.iter().all(|(_, equity, used, over, within)| *equity == 1_000.0
            && *used == 600.0
            && over.as_deref().is_some_and(|r| r.contains("insufficient-margin"))
            && within.is_none()),
        "(venue, equity, margin in use, a buy of 500 margin, one of 250): {seen:?}; correct: equity 1 000, the premium's \
         600 in use, the 500 refused insufficient-margin and the 250 admitted"
    );
}

/// **A figure our own clock stamps never takes in a fill the venue stamped before it** (deribit, alpaca, ibkr: no
/// wallet frame; their figure is a reconcile pass's, stamped by its start on this process's clock). The figure reads
/// USD 1 000 at 30, before the venue paid the buy; the fill, stamped 20 on the venue's clock (behind ours), lands
/// after it. Read as one the figure holds, the 600 the cash has not paid yet was added back: equity 1 600, which hides
/// a reduce from the margin clock. In the order they land it is 1 000, what the venue holds.
#[test]
fn a_figure_stamped_by_our_clock_orders_no_fill_by_the_venues_stamp() {
    let mut seen = Vec::new();
    for (venue, symbol, asset) in [
        (Venue::Deribit, OPTION, Asset::USDC),
        (Venue::Alpaca, "AAPL", Asset::USD),
        (Venue::Ibkr, "AAPL.SMART.USD", Asset::USD),
    ] {
        let mut e = engine(venue, symbol, RiskLimits::new());
        fold(&mut e, frame(venue, asset, 1_000.0, 30));
        fold(&mut e, fill(venue, symbol, "buy", 1, 1.0, 600.0, 20));
        mark(&mut e, venue, symbol, 600.0);
        seen.push((venue, e.resolved_equity(0.0, &config())));
    }
    assert!(
        seen.iter().all(|(_, equity)| *equity == 1_000.0),
        "(venue, equity) {seen:?}; correct: 1 000 each, the cash and the holding it has not paid for yet"
    );
}

/// **I3 and M9, the table.** okx is `Spot` since 2026-12-28: its `cashBal` pays the coin's cost (measured at
/// `acctLv` 3) and its live start refuses `acctLv` 2 (`vike_venues::balance_paid_holdings`' doc has what stays open).
/// hyperliquid is `Spot` since 2026-12-28 too: a unified account's USDC pays the coin (measured on the testnet, #5069),
/// and a two-wallet account cannot buy a coin on a perpetual mount, whose figure paid none (the bridge refuses it,
/// #5085). What the venue does not take as collateral leaves the margin clock by the holding's own rate, not by this
/// row. polymarket's USDC pays its `Cash` shares whole.
#[test]
fn the_figures_that_pay_a_spot_coin_are_the_ones_the_venue_pays_it_from() {
    use vike_venues::{BalancePaidHoldings, balance_paid_holdings};
    assert_eq!(
        [Venue::Okx, Venue::Hyperliquid, Venue::Polymarket].map(balance_paid_holdings),
        [BalancePaidHoldings::Spot, BalancePaidHoldings::Spot, BalancePaidHoldings::Spot]
    );
}

/// **The table of figures that order fills by their stamp**: every paying venue whose wallet frames carry its own time,
/// and no other (the frame stamps traced per bridge on `vike_venues::balance_figure_stamped_by_venue`'s doc).
#[test]
fn only_a_paying_figure_the_venue_stamps_orders_fills_by_its_stamp() {
    use vike_venues::{
        BalancePaidHoldings, balance_figure_stamped_by_venue, balance_paid_holdings,
    };
    let stamped: Vec<Venue> =
        Venue::BRIDGES.iter().copied().filter(|v| balance_figure_stamped_by_venue(*v)).collect();
    let want = [Venue::Binance, Venue::Aster, Venue::Bybit];
    assert!(
        stamped.len() == want.len()
            && want.iter().all(|v| stamped.contains(v))
            && stamped.iter().all(|v| balance_paid_holdings(*v) != BalancePaidHoldings::None),
        "{stamped:?}"
    );
}
