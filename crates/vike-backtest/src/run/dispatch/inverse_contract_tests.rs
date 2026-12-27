//! A profile run books a deribit or bybit coin-margined (inverse) contract in its SETTLE COIN, the
//! live and paper law (decision 0258, `run_ledger_coin`), and a binance COIN-M or okx one at the face its
//! KEPT row states, and refuses what it cannot book there: an inverse contract whose face value only
//! its row states and the run holds no kept row of, a run mixing it with a linear symbol or a second coin, and a
//! knob still linear at its site. The worked numbers are the venues' own (the inverse research, Part 1).

use super::*;
use crate::run::KeptRows;
use crate::run::strategy_builder::StrategyBuilder;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::interval::TimeUnit;
use vike_marketdata::test_support::{flat_bar_zero_volume, quote, trade};
use vike_model::{ContractValue, OrderDrop};
use vike_model::{SeriesOrigin, StoreKindId, Venue};
use vike_simulator::test_support::fixtures::BracketPerSymbol;
use vike_store::HistoryStoreDataFusion;

/// A buy-and-hold profile over one symbol of `venue`, `extra` appended after the strategy table. It
/// names no commission, so a run holding no kept row is fee-free; a test that holds one and proves the
/// ledger states [`ZERO_COMMISSION`] (a kept row is charged its venue's table: the owner's law of 2026-12-25).
fn profile_on(
    venue: &str,
    symbol: &str,
    kind: &str,
    cash: f64,
    size: f64,
    extra: &str,
) -> ProfileBacktest {
    ProfileBacktest::from_toml_str(&format!(
        r#"
[data]
venue = "{venue}"
symbols = ["{symbol}"]
kind = "{kind}"
interval = "1d"
from = "0"
to = "100000"

[account]
initial_capital = {cash:?}

[strategy]
file = "trend/buy_hold.rs"
[strategy.params]
size = {{ order_units = {size:?} }}
symbol = "{symbol}"
{extra}
"#
    ))
    .unwrap()
    .with_stand_in(vike_strategy_lab::stand_in)
}

/// The `extra` of a ledger test that holds a kept row: a stated zero, so the worked numbers stay fee-free.
const ZERO_COMMISSION: &str = "commission = { percent = 0 }";

/// A store that holds the series, eleven rows at `px` and a last one at `last`, as bars and as quotes:
/// `buy_hold` buys at `px` and is marked at `last`.
fn store_with(
    venue: &str,
    symbol: &str,
    px: f64,
    last: f64,
) -> (tempfile::TempDir, Arc<HistoryStoreDataFusion>) {
    let venue = SeriesOrigin::of_kind(StoreKindId::Bar, venue).expect("a venue's word");
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(HistoryStoreDataFusion::open(dir.path()).unwrap());
    let at = |i: i64| if i == 11 { last } else { px };
    let bars: Vec<_> = (0..12).map(|i| flat_bar_zero_volume(i * 1000, at(i))).collect();
    store
        .append_bars(
            venue,
            symbol,
            BarInterval::Time { count: 1, unit: TimeUnit::Day },
            &bars,
            None,
        )
        .unwrap();
    let quotes: Vec<_> = (0..12).map(|i| quote(i * 1000, at(i), at(i))).collect();
    store.append_quotes(venue, symbol, &quotes, None).unwrap();
    (dir, store)
}

fn close(got: f64, want: f64, tolerance: f64) -> bool {
    (got - want).abs() <= tolerance
}

/// What the simulator booked before the coin ledger: an inverse position at the linear default value is
/// wrong by the price, which is why a door with no contract value still refuses one.
#[test]
fn the_linear_default_books_an_inverse_position_wrong_by_the_price() {
    let (qty, price) = (10.0, 65_700.0);
    let live = ContractValue::inverse(1.0);
    assert_eq!(live.order_notional(qty, price), 10.0);
    let linear_default = vike_model::signed_notional(qty, price, 1.0);
    assert_eq!(linear_default, 657_000.0);
    assert_eq!(linear_default / live.signed_notional(qty, price), price, "wrong by the price");
}

/// THE OWNER'S CASE. Deribit `BTC-PERPETUAL`, the research's worked example: 1 BTC of cash, 1,000 USD
/// long from 60,000, marked at 66,000. The venue's books: `1,000·(1/60,000 − 1/66,000)` =
/// 0.0015151515 BTC of PnL on the coin, and the dollars are that equity times the contract's price.
/// It ran on neither lane before (refused by name).
#[test]
fn a_deribit_inverse_contract_books_its_settle_coin_on_both_lanes() {
    let coin_pnl = 1_000.0 * (1.0 / 60_000.0 - 1.0 / 66_000.0);
    for kind in ["bar", "tick"] {
        let (_dir, store) = store_with("deribit", "BTCUSD.P", 60_000.0, 66_000.0);
        let profile = profile_on("deribit", "BTCUSD.P", kind, 1.0, 1_000.0, "");
        let result = run_backtest(&profile, store).unwrap_or_else(|e| panic!("{kind}: {e:?}"));
        assert!(
            close(result.final_equity, 1.0 + coin_pnl, 1e-12),
            "{kind}: {} BTC, want {}",
            result.final_equity,
            1.0 + coin_pnl
        );
        assert_eq!(result.settle_price, Some(66_000.0), "{kind}: valued at the contract's price");
        let report = vike_analytics::results::TradingResults::from_record(None, &result, 252.0)
            .with_realism(super::super::report::realism_stamp(&profile));
        let dollars = report.in_dollars.expect("a coin ledger says its dollars");
        assert!(close(dollars.final_equity, (1.0 + coin_pnl) * 66_000.0, 1e-6), "{kind}");
        let table = report.to_string();
        assert!(table.contains("account_currency:   BTC"), "{kind}: names its coin:\n{table}");
        assert!(table.contains("in_dollars:    66100.00 (at 66000.00 a coin)"), "{kind}:\n{table}");
        assert!(table.contains("final_equity:  1.00151515"), "{kind}: eight places:\n{table}");
    }
}

/// Bybit `BTCUSD`, the venue's own example: 1,000 contracts (dollars) long from 5,000 to 5,500 is
/// 0.01818 BTC, and its 0.055% taker commission is `(1,000 / 5,000) × 0.055%` = 0.00011 BTC.
#[test]
fn a_bybit_inverse_perpetual_books_the_venues_coin_pnl_and_commission() {
    let (_dir, store) = store_with("bybit", "BTCUSD.P", 5_000.0, 5_500.0);
    let profile =
        profile_on("bybit", "BTCUSD.P", "bar", 1.0, 1_000.0, "commission = { percent = 0.055 }");
    let result = run_backtest(&profile, store).expect("bybit inverse runs");
    let coin_pnl = 1_000.0 * (1.0 / 5_000.0 - 1.0 / 5_500.0);
    assert!(close(coin_pnl, 0.018_18, 1e-5), "the venue's 0.01819: {coin_pnl}");
    assert!(
        close(result.commissions_paid, 0.000_11, 1e-15),
        "commission in BTC: {}",
        result.commissions_paid
    );
    assert!(
        close(result.final_equity, 1.0 - 0.000_11 + coin_pnl, 1e-12),
        "{}",
        result.final_equity
    );
}

/// A caller holding its bars books them by the profile's ledger too: the door the walk-forward's search
/// goes through.
#[test]
fn bars_a_caller_already_holds_book_the_coin_too() {
    let (_dir, store) = store_with("deribit", "BTCUSD.P", 60_000.0, 66_000.0);
    let store: Arc<dyn HistoryStore + Send + Sync> = store;
    let bars = vec![(
        "BTCUSD.P".to_string(),
        (0..12)
            .map(|i| flat_bar_zero_volume(i * 1000, if i == 11 { 66_000.0 } else { 60_000.0 }))
            .collect::<Vec<_>>(),
    )];
    let profile = profile_on("deribit", "BTCUSD.P", "bar", 1.0, 1_000.0, "");
    let result = run_backtest_over_bars(&profile, &store, bars, &[], &[], &Arc::default()).unwrap();
    let coin_pnl = 1_000.0 * (1.0 / 60_000.0 - 1.0 / 66_000.0);
    assert!(close(result.final_equity, 1.0 + coin_pnl, 1e-12), "{}", result.final_equity);
}

/// ⚠ The kind is by venue: `BTC_USDC-PERPETUAL` is the linear book of the same coin and books
/// `size x price` in dollars, as `BTCUSD` does on a venue where it is a linear CFD.
#[test]
fn a_linear_book_runs_as_before_on_both_lanes() {
    for (venue, symbol) in [("deribit", "BTCUSDC.P"), ("ctrader", "BTCUSD")] {
        for kind in ["bar", "tick"] {
            let (_dir, store) = store_with(venue, symbol, 100.0, 101.0);
            let result =
                run_backtest(&profile_on(venue, symbol, kind, 1_000_000.0, 10.0, ""), store)
                    .unwrap_or_else(|e| panic!("{venue} {symbol} {kind}: {e:?}"));
            assert_eq!(result.final_equity, 1_000_010.0, "{venue} {symbol} {kind}: 10 x 1.0");
            assert_eq!(result.settle_price, None, "a dollar run has no coin to value");
        }
    }
}

/// **BYB-4: a bybit series whose KEPT row is spot is linear**, whatever its name reads: `USDTUSD` (bybit's spot pair,
/// 199 daily bars on the CI box) ends in `USD`, which the old name rule read as a one-dollar inverse contract settling in
/// USDT; its row says spot, so the run books it in dollars, `size x price`, as any spot pair. Without a row decision
/// 0290's user grammar agrees (a bare pair is spot), and an inverse perpetual's user name still decides its coin
/// ledger (`BTCUSD.P` in BTC).
#[test]
fn a_bybit_spot_row_named_like_an_inverse_contract_books_in_dollars() {
    let spot = vike_model::Contract::CryptoSpot;
    let row = vike_model::Instrument::new(Venue::Bybit, "USDTUSD", "USDT", "USD", spot);
    let kept = KeptRows::of(
        &vike_catalog::spelled(vec![row]),
        &[("bybit".to_string(), "USDTUSD".to_string())],
    );
    assert_eq!(run_ledger_coin([("bybit", "USDTUSD")], &kept).unwrap(), None, "its row: linear");
    let named = run_ledger_coin([("bybit", "USDTUSD")], &KeptRows::default()).unwrap();
    assert_eq!(named, None, "no row: the user grammar's spot pair, linear");
    let named = run_ledger_coin([("bybit", "BTCUSD.P")], &KeptRows::default()).unwrap();
    assert_eq!(named.map(|c| c.coin).as_deref(), Some("BTC"), "no row: the name's coin ledger");
    for kind in ["bar", "tick"] {
        let (_dir, store) = store_with("bybit", "USDTUSD", 100.0, 101.0);
        let mut profile = profile_on("bybit", "USDTUSD", kind, 1_000_000.0, 10.0, ZERO_COMMISSION);
        profile.kept = kept.clone();
        let result = run_backtest(&profile, store).unwrap_or_else(|e| panic!("{kind}: {e:?}"));
        assert_eq!(result.final_equity, 1_000_010.0, "{kind}: 10 x 1.0 in dollars");
        assert_eq!(result.settle_price, None, "a dollar run has no coin to value");
    }
}

/// The kept rows a run of `series` holds when the datahub keeps the RECORDED lists (`vike_catalog::recorded_kept_lists`:
/// binance's four COIN-M rows and okx's two inverse rows, as their bridges parse them).
fn recorded(series: &[(&str, &str)]) -> KeptRows {
    let rows: Vec<vike_model::Instrument> =
        vike_catalog::recorded_kept_lists().into_iter().flat_map(|list| list.instruments).collect();
    let series: Vec<(String, String)> =
        series.iter().map(|(v, s)| (v.to_string(), s.to_string())).collect();
    KeptRows::of(&rows, &series)
}

/// Binance COIN-M and okx state their face value only in the contract's row, which the run's KEPT rows carry
/// (here the recorded lists): `BTCUSD_PERP` and `BTC-USD-SWAP`, each stored under its user name `BTCUSD.P`
/// (decision 0290), are 100 dollars a contract, so 10 contracts long from 60,000 to 66,000 are the deribit case's
/// 1,000 dollars, `1,000·(1/60,000 − 1/66,000)` BTC on 1 BTC of cash, booked in BTC, the settle coin. Without the
/// kept row each is refused.
#[test]
fn a_face_a_kept_row_states_books_in_its_settle_coin_on_both_venues() {
    let coin_pnl = 10.0 * 100.0 * (1.0 / 60_000.0 - 1.0 / 66_000.0);
    for (venue, symbol) in [("binance", "BTCUSD.P"), ("okx", "BTCUSD.P")] {
        let kept = recorded(&[(venue, symbol)]);
        let ledger = run_ledger_coin([(venue, symbol)], &kept).unwrap().expect("a coin ledger");
        assert_eq!(ledger.coin, "BTC", "{symbol} settles in BTC");
        assert_eq!(ledger.values, vec![(symbol.to_string(), ContractValue::inverse(100.0))]);
        for kind in ["bar", "tick"] {
            let (_dir, store) = store_with(venue, symbol, 60_000.0, 66_000.0);
            let mut profile = profile_on(venue, symbol, kind, 1.0, 10.0, ZERO_COMMISSION);
            profile.kept = kept.clone();
            let result = run_backtest(&profile, store)
                .unwrap_or_else(|e| panic!("{venue} {symbol} {kind}: {e:?}"));
            assert!(
                close(result.final_equity, 1.0 + coin_pnl, 1e-12),
                "{venue} {symbol} {kind}: {} BTC, want {}",
                result.final_equity,
                1.0 + coin_pnl
            );
            assert_eq!(result.settle_price, Some(66_000.0), "{symbol} {kind}");
        }
    }
}

/// **Every listed binance COIN-M and okx inverse contract is a coin ledger at its kept row's face**, under its store
/// name (its user name, decision 0290; a profile's in any case is read as it at the door), the faces the deleted
/// face tables stated (pinned on them 2026-11-14); and refused with no kept row: the user name still reads as
/// coin-margined, and only the row states its face.
#[test]
fn every_listed_coin_m_and_okx_face_is_the_coin_ledgers() {
    for (venue, symbol, own, face) in [
        ("binance", "BTCUSD.P", "BTCUSD_PERP.P", 100.0),
        ("binance", "ETHUSD.P", "ETHUSD_PERP.P", 10.0),
        ("binance", "BTCUSD_261225", "BTCUSD_261225.P", 100.0),
        ("binance", "BTCUSD_270326", "BTCUSD_270326.P", 100.0),
        ("okx", "BTCUSD.P", "BTC-USD-SWAP", 100.0),
        ("okx", "BTCUSD_261030", "BTC-USD-261030", 100.0),
    ] {
        let kept = recorded(&[(venue, symbol)]);
        assert_eq!(kept.row(venue, symbol).map(|r| r.raw_symbol.as_str()), Some(own));
        let typed = symbol.to_ascii_lowercase();
        assert_eq!(kept.store_name(venue, &typed).as_deref(), Ok(symbol), "{typed} on {venue}");
        let ledger = run_ledger_coin([(venue, symbol)], &kept)
            .unwrap()
            .unwrap_or_else(|| panic!("{symbol}: a coin ledger"));
        assert_eq!(ledger.values, vec![(symbol.to_string(), ContractValue::inverse(face))]);
        let Err(HarnessError::Data(m)) = run_ledger_coin([(venue, symbol)], &KeptRows::default())
        else {
            panic!("{symbol} on {venue} was valued with no kept row");
        };
        assert!(m.contains(&format!("{symbol} on {venue}")) && m.contains("no kept row"), "{m}");
    }
}

/// A binance COIN-M or okx inverse contract NO kept row states is refused, on both lanes, never booked at a
/// guessed 100: the face differs by coin (100 on BTC, 10 on most others). A run whose store serves no list (this
/// test's) holds no row of any.
#[test]
fn a_face_value_only_a_row_states_is_still_refused() {
    for (venue, symbol) in
        [("binance", "SOLUSD.P"), ("okx", "ETHUSD.P"), ("binance", "BTCUSD.P"), ("okx", "BTCUSD.P")]
    {
        for kind in ["bar", "tick"] {
            let (_dir, store) = store_with(venue, symbol, 60_000.0, 66_000.0);
            let profile = profile_on(venue, symbol, kind, 1.0, 100.0, "");
            let Err(HarnessError::Data(m)) = run_backtest(&profile, store) else {
                panic!("{venue} {symbol} {kind} ran without its face value");
            };
            assert!(m.contains(&format!("{symbol} on {venue}")), "names it: {m}");
            assert!(m.contains("face value"), "says why: {m}");
        }
    }
}

/// A face only the row states is read off the contract's KEPT row when the run holds it (the datahub's list,
/// handed in by the door that resolves the profile: `ProfileBacktest::kept`): okx `ETH-USD-SWAP`, stored as
/// `ETHUSD.P` (decision 0290), at the 10 dollars its row states books 10 contracts from 60,000 to 66,000 in ETH, on
/// both lanes, where without the row it is refused.
#[test]
fn a_face_a_kept_row_states_books_in_its_settle_coin() {
    let coin_pnl = 10.0 * 10.0 * (1.0 / 60_000.0 - 1.0 / 66_000.0);
    let (venue, symbol) = ("okx", "ETHUSD.P");
    let swap = vike_model::Contract::Perp(vike_model::ContractPerp {
        margining: vike_model::Margining::Inverse,
        settle: vike_model::Asset::from_word("ETH").expect("an asset code"),
        value_currency: None,
        funding_interval_ms: None,
        settling_ms: None,
    });
    let row = vike_model::Instrument::new(Venue::Okx, "ETH-USD-SWAP", "ETH", "USD", swap)
        .with_properties(vike_model::SymbolProperties {
            contract_size: 10.0,
            ..Default::default()
        });
    let kept =
        KeptRows::of(&vike_catalog::spelled(vec![row]), &[(venue.to_string(), symbol.to_string())]);
    assert!(kept.warnings.is_empty(), "{:?}", kept.warnings);
    for kind in ["bar", "tick"] {
        let (_dir, store) = store_with(venue, symbol, 60_000.0, 66_000.0);
        let mut profile = profile_on(venue, symbol, kind, 1.0, 10.0, ZERO_COMMISSION);
        profile.kept = kept.clone();
        let result =
            run_backtest(&profile, store).unwrap_or_else(|e| panic!("{symbol} {kind}: {e:?}"));
        assert!(
            close(result.final_equity, 1.0 + coin_pnl, 1e-12),
            "{symbol} {kind}: {} ETH, want {}",
            result.final_equity,
            1.0 + coin_pnl
        );
    }
}

/// One ledger currency per run: an inverse contract beside a linear symbol, or beside another coin's.
#[test]
fn one_coin_per_run() {
    let mixed =
        run_ledger_coin([("deribit", "BTCUSD.P"), ("deribit", "BTCUSDC.P")], &KeptRows::default())
            .expect_err("a coin and dollars");
    assert!(mixed.message().contains("BTCUSDC.P on deribit in dollars"), "{}", mixed.message());
    let two =
        run_ledger_coin([("deribit", "BTCUSD.P"), ("bybit", "ETHUSD.P")], &KeptRows::default())
            .expect_err("two coins");
    assert!(two.message().contains("BTC and ETH"), "{}", two.message());

    let one = run_ledger_coin(
        // bybit's dated inverse future: one user name on two venues would be one key to the run
        [("deribit", "BTCUSD.P"), ("bybit", "BTCUSD_261225"), ("deribit", "BTCUSD.P")],
        &KeptRows::default(),
    )
    .unwrap()
    .expect("a coin ledger");
    assert_eq!(one.coin, "BTC");
    assert_eq!(
        one.values,
        vec![
            ("BTCUSD.P".to_string(), ContractValue::inverse(1.0)),
            ("BTCUSD_261225".to_string(), ContractValue::inverse(1.0)),
        ]
    );
    assert_eq!(
        run_ledger_coin([("deribit", "BTCUSDC.P"), ("ctrader", "BTCUSD")], &KeptRows::default())
            .unwrap(),
        None
    );
}

/// A key still linear at its site is refused on a coin ledger, by name, before anything is read; the
/// walk-forward's pre-flight refuses it too.
#[test]
fn a_knob_the_coin_ledger_does_not_book_is_refused() {
    let (_dir, store) = store_with("deribit", "BTCUSD.P", 60_000.0, 66_000.0);
    let mut profile = profile_on("deribit", "BTCUSD.P", "bar", 1.0, 1_000.0, "");
    profile.account.account_currency = Some("USD".into());
    profile.account.multipliers.insert("BTCUSD.P".into(), 10.0);
    let Err(HarnessError::Data(m)) = run_backtest(&profile, store.clone()) else {
        panic!("a fiat ledger label on a coin ledger ran");
    };
    assert!(m.contains("account.account_currency") && m.contains("account.multiplier(s)"), "{m}");
    assert!(m.contains("settle coin BTC"), "{m}");

    let mut walk =
        profile_on("deribit", "BTCUSD.P", "bar", 1.0, 1_000.0, "[walkforward]\nn_splits = 2\n");
    walk.account.multiplier = 10.0;
    let err = crate::walkforward::runner::run_walkforward(&walk, store).expect_err("refused");
    assert!(matches!(&err, HarnessError::Data(m) if m.contains("account.multiplier")), "{err:?}");
}

/// A store holding `bars` as the series' candles (the bar lane).
fn store_bars(
    venue: &str,
    symbol: &str,
    bars: &[Bar],
) -> (tempfile::TempDir, Arc<HistoryStoreDataFusion>) {
    let venue = SeriesOrigin::of_kind(StoreKindId::Bar, venue).expect("a venue's word");
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(HistoryStoreDataFusion::open(dir.path()).unwrap());
    store
        .append_bars(venue, symbol, BarInterval::Time { count: 1, unit: TimeUnit::Day }, bars, None)
        .unwrap();
    (dir, store)
}

/// The volume cap's refusal (`order.backtest.volume_cap`), as a drop carries it.
fn volume_cap() -> vike_errors::KeptError {
    vike_errors::KeptError::from(vike_model::RefusalOrderDenial::VolumeCap.error_code())
}

/// The `volume_cap` rows a run dropped.
fn volume_capabilities(r: &TradingRecord) -> Vec<OrderDrop> {
    r.simulator().unwrap().dropped.iter().filter(|d| d.reason == volume_cap()).cloned().collect()
}

/// The rule (`volume_unit`): deribit's, okx's and binance COIN-M's inverse CANDLES count the coin; okx's
/// linear derivative PRINTS count contracts of a `ctVal` a run does not hold; every other series counts the
/// order's unit. No inverse venue's coin ledger refuses the volume keys any more.
#[test]
fn the_volume_unit_of_each_series() {
    use VolumeUnit::{Coin, Order, Unstated};
    let (bar, tick) = (ReplayKind::Bar, ReplayKind::Tick);
    for (venue, symbol, on_bars, on_prints) in [
        ("deribit", "BTCUSD.P", Coin, Order),
        ("deribit", "BTCUSDC.P", Order, Order),
        ("bybit", "BTCUSD.P", Order, Order),
        ("bybit", "BTCUSDT.P", Order, Order),
        ("okx", "BTCUSD.P", Coin, Order),
        ("okx", "BTCUSDT.P", Order, Unstated),
        ("okx", "ETHUSDT_261225", Order, Unstated),
        ("okx", "BTCUSDT", Order, Order),
        ("hyperliquid", "BTCUSDC.P", Order, Order),
        ("binance", "BTCUSDT.P", Order, Order),
        ("binance", "BTCUSD.P", Coin, Order),
    ] {
        assert_eq!(volume_unit(venue, symbol, bar), on_bars, "{symbol} on {venue}, candles");
        assert_eq!(volume_unit(venue, symbol, tick), on_prints, "{symbol} on {venue}, prints");
    }
    for (venue, symbol) in [("bybit", "BTCUSD.P"), ("okx", "BTCUSD.P"), ("binance", "BTCUSD.P")] {
        let mut profile = profile_on(venue, symbol, "bar", 1.0, 10.0, "");
        profile.kept = recorded(&[(venue, symbol)]);
        profile.exchange.volume_limit = Some(0.1);
        assert!(profile_run_ledger_coin(&profile).is_ok(), "{symbol} on {venue}");
    }
}

/// An okx linear swap's trade prints count contracts of its `ctVal` (0.01 BTC on `BTC-USDT-SWAP`) where
/// an order counts the base, and a run holds no row: the tick lane refuses the volume keys by name, never
/// a cap 100 times too loose. The bar lane runs (its candles store the base), and a tick run without them.
#[test]
fn an_okx_linear_swap_refuses_the_volume_keys_on_its_prints() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(HistoryStoreDataFusion::open(dir.path()).unwrap());
    store
        .append_quotes(
            SeriesOrigin::venue(Venue::Okx),
            "BTCUSDT.P",
            &[quote(0, 60_000.0, 60_000.0)],
            None,
        )
        .unwrap();
    let prints: Vec<_> = (1..12).map(|i| trade(i * 1000, 60_000.0, 50.0, false)).collect();
    store.append_trades(SeriesOrigin::venue(Venue::Okx), "BTCUSDT.P", &prints, None).unwrap();
    let bars: Vec<Bar> =
        (0..12).map(|i| Bar { volume: 0.5, ..flat_bar_zero_volume(i * 1000, 60_000.0) }).collect();
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Okx),
            "BTCUSDT.P",
            BarInterval::Time { count: 1, unit: TimeUnit::Day },
            &bars,
            None,
        )
        .unwrap();
    let mut tick = profile_on("okx", "BTCUSDT.P", "tick", 1_000_000.0, 1.0, "");
    let store: Arc<dyn HistoryStore + Send + Sync> = store;
    assert!(run_backtest(&tick, store.clone()).is_ok(), "no volume key: runs as before");
    tick.exchange.volume_limit = Some(0.1);
    let Err(HarnessError::Data(m)) = run_backtest(&tick, store.clone()) else {
        panic!("the cap ran against contract-counted prints");
    };
    assert!(m.contains("BTCUSDT.P on okx") && m.contains("ctVal"), "{m}");
    let mut bar = profile_on("okx", "BTCUSDT.P", "bar", 1_000_000.0, 1.0, "");
    bar.exchange.volume_limit = Some(0.1);
    let r = run_backtest(&bar, store).expect("the bar lane's candles are in the base");
    let capped = OrderDrop {
        symbol: "BTCUSDT.P".to_string(),
        reason: volume_cap(),
        size: 0.95,
        weight: 0.0,
    };
    assert_eq!(
        volume_capabilities(&r),
        vec![capped],
        "10% of a 0.5 BTC candle fills 0.05 of 1 BTC"
    );
}

/// Bybit's inverse candles count CONTRACTS of one dollar, the order's own unit: a cap of 10% of a
/// 1,000-contract bar fills 100 of an order of 1,000 and drops 900, and the coin books those 100. It
/// was refused before; read as the coin, the order (0.2 BTC at 5,000) would have passed the cap whole.
#[test]
fn a_bybit_inverse_volume_limit_capabilities_in_contracts() {
    let px = |i: i64| if i == 11 { 5_500.0 } else { 5_000.0 };
    let bars: Vec<Bar> =
        (0..12).map(|i| Bar { volume: 1_000.0, ..flat_bar_zero_volume(i * 1000, px(i)) }).collect();
    let (_dir, store) = store_bars("bybit", "BTCUSD.P", &bars);
    let mut profile = profile_on("bybit", "BTCUSD.P", "bar", 1.0, 1_000.0, "");
    profile.exchange.volume_limit = Some(0.1);
    let r = run_backtest(&profile, store).expect("a bybit inverse run with a volume cap runs");
    assert_eq!(
        volume_capabilities(&r),
        vec![OrderDrop {
            symbol: "BTCUSD.P".to_string(),
            reason: volume_cap(),
            size: 900.0,
            weight: 0.0
        }]
    );
    let coin_pnl = 100.0 * (1.0 / 5_000.0 - 1.0 / 5_500.0);
    assert!(close(r.final_equity, 1.0 + coin_pnl, 1e-12), "{}", r.final_equity);
}

/// Deribit's trade PRINTS count dollars (`amount`), the order's own unit: the tick lane caps an order of
/// 1,000 at 10% of a 1,000-dollar print. Read as the coin (0.0167 BTC), it passed whole before.
#[test]
fn a_deribit_inverse_volume_limit_capabilities_the_tick_lane_in_dollars() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(HistoryStoreDataFusion::open(dir.path()).unwrap());
    store
        .append_quotes(
            SeriesOrigin::venue(Venue::Deribit),
            "BTCUSD.P",
            &[quote(0, 60_000.0, 60_000.0)],
            None,
        )
        .unwrap();
    let px = |i: i64| if i == 11 { 66_000.0 } else { 60_000.0 };
    let prints: Vec<_> = (1..12).map(|i| trade(i * 1000, px(i), 1_000.0, false)).collect();
    store.append_trades(SeriesOrigin::venue(Venue::Deribit), "BTCUSD.P", &prints, None).unwrap();
    let mut profile = profile_on("deribit", "BTCUSD.P", "tick", 1.0, 1_000.0, "");
    profile.exchange.volume_limit = Some(0.1);
    let r = run_backtest(&profile, store).expect("a deribit tick run with a volume cap runs");
    let capped = OrderDrop {
        symbol: "BTCUSD.P".to_string(),
        reason: volume_cap(),
        size: 900.0,
        weight: 0.0,
    };
    assert_eq!(volume_capabilities(&r), vec![capped]);
    let coin_pnl = 100.0 * (1.0 / 60_000.0 - 1.0 / 66_000.0);
    assert!(close(r.final_equity, 1.0 + coin_pnl, 1e-12), "{}", r.final_equity);
}

/// `buy_hold`'s one buy, stating the `market_impact` slippage over a window of 3: the model only a strategy
/// file's own `vike_model::Strategy::stated_slippage` reaches (the owner's ruling of 2026-11-18).
struct BuyOnceStatingImpact {
    symbol: String,
    size: f64,
    bought: bool,
}

impl Strategy<vike_simulator::OrderBrokerSimulator> for BuyOnceStatingImpact {
    fn stated_slippage(&self) -> Option<vike_model::ProfileEngineSlippage> {
        Some(vike_model::ProfileEngineSlippage {
            model: vike_model::SlippageModel::MarketImpact,
            value: None,
            ticks: None,
            tick: None,
            base: None,
            exec_time: None,
            window: Some(3),
            gamma: None,
            eta: None,
        })
    }
    fn on_bar(&mut self, broker: &mut vike_simulator::OrderBrokerSimulator, _: &Bar) {
        use vike_model::OrderBroker;
        if !self.bought {
            self.bought = true;
            let symbol = broker.symbol(&self.symbol).expect("a symbol of the run");
            broker.place(symbol, "", 1, self.size, vike_model::OrderPlacement::Market, false);
        }
    }
}

/// Deribit's inverse CANDLES count the coin: the `market_impact` slippage prices an order of 6,000 dollars at
/// 60,000 as 0.1 BTC against them, the charge the linear book of the same coin pays for 0.1 BTC over
/// the same candles. The entry each run paid is read back off its final equity (no trade closes).
/// It was refused before; compared as 6,000 against a 10-coin volume, the charge is over 100%.
#[test]
fn deribit_inverse_impact_charges_what_a_linear_order_of_the_same_dollars_pays() {
    let close_price = |i: i64| match i {
        11 => 66_000.0,
        i if i % 2 == 1 => 60_600.0,
        _ => 60_000.0,
    };
    // Every bar opens at 60,000 (the fill price) and closes on a path that gives the window a sigma.
    let bars: Vec<Bar> = (0..12)
        .map(|i| {
            let c: f64 = close_price(i);
            Bar {
                open: 60_000.0,
                high: c.max(60_000.0),
                low: c.min(60_000.0),
                volume: 10.0,
                ..flat_bar_zero_volume(i * 1000, c)
            }
        })
        .collect();
    let run = |symbol: &str, cash: f64, size: f64| {
        let (_dir, store) = store_bars("deribit", symbol, &bars);
        let mut profile = profile_on("deribit", symbol, "bar", cash, size, "");
        let symbol_bought = symbol.to_string();
        profile.strategy.as_mut().unwrap().builder = Some(StrategyBuilder::new(move |_| {
            Ok(Box::new(BuyOnceStatingImpact {
                symbol: symbol_bought.clone(),
                size,
                bought: false,
            }))
        }));
        profile.data.warmup = Some("4bars".into());
        let r = run_backtest(&profile, store).unwrap_or_else(|e| panic!("{symbol}: {e:?}"));
        assert_eq!(
            r.simulator().unwrap().impact_unpriced,
            0,
            "{symbol}: the window priced the fill"
        );
        r.final_equity
    };
    let linear = run("BTCUSDC.P", 1_000_000.0, 0.1);
    let entry_linear = 66_000.0 - (linear - 1_000_000.0) / 0.1;
    let inverse = run("BTCUSD.P", 1.0, 6_000.0);
    let entry_inverse = 1.0 / ((inverse - 1.0) / 6_000.0 + 1.0 / 66_000.0);
    assert!(entry_linear > 60_001.0, "the linear order paid an impact: {entry_linear}");
    assert!(
        close(entry_inverse, entry_linear, 1e-6),
        "inverse {entry_inverse} against linear {entry_linear}"
    );
}

/// The truncating leverage cap sizes a coin ledger in dollars by the one sizing law: 1 BTC at 60,000 on
/// 1x leaves room for 60,000 dollar contracts, so an order of 100,000 is cut to 60,000 (it was refused
/// on a coin ledger before `ContractValue::units_worth`).
#[test]
fn the_leverage_clamp_capabilities_a_coin_ledger_in_dollars() {
    let (_dir, store) = store_with("deribit", "BTCUSD.P", 60_000.0, 66_000.0);
    let mut profile = profile_on("deribit", "BTCUSD.P", "bar", 1.0, 100_000.0, "");
    profile.risk.leverage_max = Some(1.0);
    profile.run.clamp_to_leverage = true;
    let r = run_backtest(&profile, store).expect("a coin ledger with the clamp runs");
    let coin_pnl = 60_000.0 * (1.0 / 60_000.0 - 1.0 / 66_000.0);
    assert!(close(r.final_equity, 1.0 + coin_pnl, 1e-12), "{}", r.final_equity);
}

/// `[run.sizer]` is refused as a run starts (the trade-size spec of 2026-12-17: the size is the strategy's
/// `[strategy.params] size` now), in words naming where it went, though the profile still READS: a saved run that
/// carries one keeps its profile. It sized a coin ledger by the contract's coin PnL before; the law it read,
/// `vike_model::ContractValue::move_risk`, is the order language's `percent_risk` size's now.
#[test]
fn a_run_sizer_is_refused_as_the_run_starts() {
    let (_dir, store) = store_with("deribit", "BTCUSD_261127", 60_000.0, 66_000.0);
    let mut profile = ProfileBacktest::from_toml_str(
        r#"
[data]
venue = "deribit"
symbols = ["BTCUSD_261127"]
kind = "bar"
interval = "1d"
from = "0"
to = "100000"

[account]
initial_capital = 1.0

[run.sizer]
kind = "max_risk_percent"
percent = 0.01

[strategy]
file = "test_doubles/bracket_per_symbol.rs"
"#,
    )
    .expect("a profile carrying [run.sizer] still reads");
    profile.strategy.as_mut().unwrap().builder =
        Some(StrategyBuilder::new(|_| Ok(Box::new(BracketPerSymbol))));
    let refused = run_backtest(&profile, store).expect_err("refused as it starts");
    let words = refused.message();
    assert!(words.contains("[strategy.params] size"), "{words}");
    assert!(words.contains("remove [run.sizer]"), "{words}");
}

/// Every inverse symbol a picker door refuses is named once, each with its own venue, and the linear
/// ones are not.
#[test]
fn the_refusal_names_each_inverse_symbol_once_with_its_venue() {
    let err = refuse_inverse_contracts([
        ("deribit", "BTCUSD.P"),
        ("bybit", "BTCUSD.P"),
        ("deribit", "BTCUSD.P"),
        ("bybit", "BTCUSDT.P"),
        ("ctrader", "BTCUSD"),
    ])
    .expect_err("two inverse symbols");
    let m = err.message();
    assert!(m.contains("BTCUSD.P on deribit, BTCUSD.P on bybit is"), "{m}");
    assert_eq!(m.matches("BTCUSD.P on deribit").count(), 1, "{m}");
    assert!(!m.contains("BTCUSDT") && !m.contains("ctrader"), "{m}");
    assert!(m.contains("Run it from a profile"), "the way out: {m}");

    assert!(refuse_inverse_contracts([("binance", "BTCUSDT.P"), ("okx", "BTCUSDT.P")]).is_ok());
    assert!(refuse_inverse_contracts([]).is_ok());
}
