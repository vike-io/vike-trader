//! **The share of a held coin the venue takes as collateral** (`Account::collateral_rates`; the spec "a spot coin the
//! venue does not take as collateral", 2026-12-28): a reconcile pass's rows state it, a symbol the pass did not read
//! keeps it, a restart restores it, and the cross pool the margin clock judges leaves out the part the venue does not
//! pledge (`Account::collateral_excluded_priced`), on an `Authoritative` book only: a `Delta` book takes nothing out.

use vike_execution::testing::{EngineBuilder, RecordingClient};
use vike_execution::{
    Account, Engine, EventBusFold, EventBusOutbox, EventHandler, MarkSource, PriceBoardConfig,
    check_margin_call_priced,
};
use vike_marketdata::Symbol;
use vike_model::events::{AccountState, Event, FillEvent, LiquiditySide, PositionSide, TradeId};
use vike_model::{Asset, MarginCallConfig, MarginMode, PositionStatusReport, Venue};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

const NOW: i64 = 1_000;
const SPOT: &str = "BTCUSDT";

fn fold(e: &mut Engine<RecordingClient<OrderSessions>>, event: Event) {
    let folded = e.on_event(&event, &mut EventBusOutbox::default());
    assert!(matches!(folded, EventBusFold::Applied), "PREMISE: {event:?} folds");
}

fn frame(cash: f64, t: i64) -> Event {
    Event::AccountState(AccountState {
        venue: Venue::Binance,
        balances: vec![(Asset::USDT, cash)],
        timestamp: t,
        route_key: None,
    })
}

fn buy(qty: f64, px: f64, t: i64) -> Event {
    Event::Fill(FillEvent {
        trade_id: TradeId::new("buy").expect("a non-empty trade id"),
        order_client_id: key("buy"),
        venue: Venue::Binance,
        symbol: SPOT.into(),
        side: 1,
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

/// Binance spot: 0.1 BTC bought at 50 000, held at the mark 50 000; `paid` lands the venue's figures around the buy
/// (USDT 10 000, then 5 000: an `Authoritative` book valuing the coin whole), else the book stays `Delta`.
fn coin_book(paid: bool) -> Engine<RecordingClient<OrderSessions>> {
    let mut e =
        EngineBuilder { venue: Venue::Binance, symbol: SPOT.into(), ..Default::default() }.build();
    e.now_ms = NOW;
    e.account.admit_margin_mode(SPOT, Some(MarginMode::Cash));
    if paid {
        fold(&mut e, frame(10_000.0, 10));
    }
    fold(&mut e, buy(0.1, 50_000.0, 20));
    if paid {
        fold(&mut e, frame(5_000.0, 30));
    }
    e.account.set_mark_from(Venue::Binance, SPOT, 50_000.0, MarkSource::VenueMark, NOW);
    e.price_board.set_mark(vike_model::InstrumentKey::new(Venue::Binance, SPOT), 50_000.0, NOW);
    e
}

/// What the cross pool leaves out of `e`'s equity, priced as the margin clock prices it; `window`: a coin no pass has
/// stated counts whole (a restart window on a venue whose pass states rates).
fn excluded_in(e: &Engine<RecordingClient<OrderSessions>>, window: bool) -> f64 {
    let config = PriceBoardConfig::default();
    e.account.collateral_excluded_priced(
        &|(k, _), p| e.resolved_position_price(*k, p.size, &config),
        window,
    )
}

/// [`excluded_in`] outside a restart window.
fn excluded(e: &Engine<RecordingClient<OrderSessions>>) -> f64 {
    excluded_in(e, false)
}

/// A pass's row for `symbol` stating `rate`.
fn row(symbol: &str, rate: Option<f64>) -> PositionStatusReport {
    PositionStatusReport {
        collateral_rate: rate,
        ..PositionStatusReport::spot_holding(Venue::Binance, symbol, 0.1, 1e-5, NOW)
    }
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

/// **A pass's row replaces its symbol's rate; a symbol the pass has no row for keeps its own.** The coin (worth 5 000)
/// leaves the pool whole while no pass stated its rate; 0.98 leaves 2 % out; a pass reading only another symbol keeps
/// it; a rate that is not finite reads as unstated, one above 1 as 1, one below 0 as 0; a row that states nothing ends
/// it. In a restart window a coin no pass has stated counts whole (nothing out), and a STATED 0 is kept and judged 0
/// (the whole coin out): the window holds only a coin no pass has stated.
#[test]
fn a_pass_states_the_rate_of_the_rows_it_read_and_keeps_the_rest() {
    let mut e = coin_book(true);
    let spot = Symbol::new(SPOT);
    assert!(
        close(e.resolved_equity(0.0, &PriceBoardConfig::default()), 10_000.0),
        "PREMISE: USDT 5 000 + the coin"
    );
    let mut seen =
        vec![("unstated", e.account.collateral_rate_of(spot), excluded(&e), excluded_in(&e, true))];
    for (what, rows) in [
        ("0.98", vec![row(SPOT, Some(0.98))]),
        ("another symbol read", vec![row("ETHUSDT", None)]),
        ("not finite", vec![row(SPOT, Some(f64::NAN))]),
        ("above 1", vec![row(SPOT, Some(1.5))]),
        ("below 0", vec![row(SPOT, Some(-0.2))]),
        ("0.9", vec![row(SPOT, Some(0.9))]),
        ("stated nothing", vec![row(SPOT, None)]),
    ] {
        e.account.note_collateral_rates(&rows);
        seen.push((what, e.account.collateral_rate_of(spot), excluded(&e), excluded_in(&e, true)));
    }
    let correct = [
        (0.0, 5_000.0, 0.0),
        (0.98, 100.0, 100.0),
        (0.98, 100.0, 100.0),
        (0.0, 5_000.0, 0.0),
        (1.0, 0.0, 0.0),
        (0.0, 5_000.0, 5_000.0),
        (0.9, 500.0, 500.0),
        (0.0, 5_000.0, 0.0),
    ];
    assert!(
        seen.iter().zip(correct).all(|((_, rate, out, window), (r, o, w))| close(*rate, r)
            && close(*out, o)
            && close(*window, w)),
        "(the pass, the coin's rate, what the cross pool leaves out, in a restart window) {seen:?}; correct \
         {correct:?}"
    );
}

/// **A restart restores the rates** (`EngineSnapshotAccount::collateral_rates`): both restores, the whole account's
/// (`Account::restore`) and the folded half a mount's account takes (`Account::restore_folded`), hold the rate the last
/// pass stated, so a restored book's margin clock judges the pool as before the restart until the first pass. A stated
/// 0 is kept too, so a restart window never counts that coin whole.
#[test]
fn a_restart_restores_the_rates() {
    let mut e = coin_book(true);
    e.account.note_collateral_rates(&[row(SPOT, Some(0.98)), row("ETHUSDT", Some(0.0))]);
    let snap = e.account.snapshot();
    let whole = Account::restore(&snap).expect("restores");
    let mut folded = coin_book(false).account;
    folded.restore_folded(&snap);
    let spot = Symbol::new(SPOT);
    let seen = (
        snap.collateral_rates.clone(),
        whole.collateral_rate_of(spot),
        folded.collateral_rate_of(spot),
    );
    let kept = vec![(spot, 0.98), (Symbol::new("ETHUSDT"), 0.0)];
    assert_eq!(seen, (kept, 0.98, 0.98), "(the snapshot's rates, restored, folded)");
}

/// **A `Delta` book takes nothing out of the cross pool** (paper, a backtest: its equity is seed plus PnL and keeps the
/// coin in the pool): `0.0` to the bit whatever rate a row states, so its margin-clock verdict is the one it was.
#[test]
fn a_delta_book_takes_nothing_out_of_the_cross_pool() {
    let mut e = coin_book(false);
    let before = excluded(&e);
    e.account.note_collateral_rates(&[row(SPOT, Some(0.5))]);
    let after = excluded(&e);
    let config = PriceBoardConfig::default();
    let verdict = |a: &Account| {
        check_margin_call_priced(a, 100.0, &MarginCallConfig::default(), false, |(k, _), p| {
            e.resolved_position_price(*k, p.size, &config)
        })
    };
    let mut unrated = e.account.clone();
    unrated.note_collateral_rates(&[row(SPOT, None)]);
    assert!(
        before.to_bits() == 0.0_f64.to_bits()
            && after.to_bits() == 0.0_f64.to_bits()
            && verdict(&e.account) == verdict(&unrated),
        "a Delta book: left out {before} then {after} (correct: +0.0 both), verdicts {:?} / {:?}",
        verdict(&e.account),
        verdict(&unrated)
    );
}
