//! Decision 0243's amendment of 2026-12-21: a foreign fiat quote no row names is booked through the pair the run picks
//! on its symbol's own venue (QUOTE+LEDGER or LEDGER+QUOTE, judged over the whole window), the run's own interval
//! first, then the nearest, the finer of two as near; the report names it; a venue with none refuses by name; a row
//! always wins; a dollar-quoted run and the USDT rule are untouched.

use std::sync::Arc;

use vike_data::{HistoryStoreError, HistoryStoreMemory};
use vike_marketdata::Bar;
use vike_marketdata::interval::{BarInterval, TimeUnit};
use vike_model::{SeriesOrigin, Strategy, Venue};
use vike_simulator::OrderBrokerSimulator;

use super::*;
use crate::run::run_backtest;
use crate::run::strategy_builder::StrategyBuilder;

/// A UTC midnight.
const S: i64 = 19_675 * DAY;
const DAY: i64 = 86_400_000;
const HOUR: i64 = 3_600_000;
const H1: BarInterval = BarInterval::Time { count: 1, unit: TimeUnit::Hour };
const H3: BarInterval = BarInterval::Time { count: 3, unit: TimeUnit::Hour };
const H4: BarInterval = BarInterval::Time { count: 4, unit: TimeUnit::Hour };
const D1: BarInterval = BarInterval::Time { count: 1, unit: TimeUnit::Day };

fn bar(ts: i64, close: f64) -> Bar {
    Bar::ohlcv(ts, close, close, close, close, 1.0)
}

/// `symbol` on `venue` at `interval` from one day before `S` to three days after, rising from `px` by `step` a bar,
/// with no bar inside any of `holes`.
fn put(
    s: &HistoryStoreMemory,
    venue: Venue,
    symbol: &str,
    interval: BarInterval,
    (px, step): (f64, f64),
    holes: &[(i64, i64)],
) {
    let every = interval.step_ms().expect("a time bar");
    let bars: Vec<Bar> = (S - DAY..S + 3 * DAY)
        .step_by(every as usize)
        .filter(|t| !holes.iter().any(|&(a, b)| (a..b).contains(t)))
        .enumerate()
        .map(|(i, t)| bar(t, px + i as f64 * step))
        .collect();
    s.append_bars(SeriesOrigin::venue(venue), symbol, interval, &bars, None).unwrap();
}

/// A two-day `buy_hold` of 100,000 units of the first of `symbols` on `venue` at `interval`, on a dollar ledger of
/// 1,000,000; `account` goes inside `[account]`.
fn fx(venue: &str, symbols: &[&str], interval: &str, account: &str) -> ProfileBacktest {
    let listed = symbols.iter().map(|s| format!("\"{s}\"")).collect::<Vec<_>>().join(", ");
    let text = format!(
        "[data]\nkind = \"bar\"\nvenue = \"{venue}\"\nsymbols = [{listed}]\ninterval = \"{interval}\"\n\
         from = \"{S}\"\nto = \"{}\"\n[account]\ninitial_capital = 1000000.0\nmargin_mode = \"Cross\"\n\
         {account}\n[run]\nattach_funding = false\n[strategy]\nfile = \"trend/buy_hold.rs\"\n\
         [strategy.params]\nsize = {{ order_units = 100000.0 }}\nsymbol = \"{}\"\n",
        S + 2 * DAY - 1,
        symbols[0]
    );
    ProfileBacktest::from_toml_str(&text)
        .unwrap_or_else(|e| panic!("{e}\n{text}"))
        .with_stand_in(vike_strategy_lab::stand_in)
}

/// What `load_conversions` picked: each pair's quote, series and orientation.
fn picked(
    p: &ProfileBacktest,
    store: &HistoryStoreMemory,
) -> Vec<(String, String, AccountPerQuoteLeg)> {
    load_conversions(p, store)
        .unwrap_or_else(|e| panic!("{e}"))
        .into_iter()
        .map(|c| (c.quote_currency.to_string(), c.pair, c.leg))
        .collect()
}

fn pair(
    quote: &str,
    series: &str,
    leg: AccountPerQuoteLeg,
) -> (String, String, AccountPerQuoteLeg) {
    (quote.to_string(), series.to_string(), leg)
}

/// ⚠ **USDJPY on a dollar ledger, no row: the run picks oanda's own USDJPY and books exactly what the same run
/// stating it books**, its yen PnL in dollars (100,000 units up about 0.47 yen is about 47,000 yen, about 312 dollars;
/// read as dollars it would be 47,000). The report names the pair it picked; the stated run's does not.
#[test]
fn a_yen_run_on_the_dollar_ledger_picks_its_venues_pair_and_books_as_if_stated() {
    let store = || {
        let s = HistoryStoreMemory::new();
        put(&s, Venue::Oanda, "USDJPY", H1, (150.0, 0.01), &[]);
        Arc::new(s) as Arc<dyn HistoryStore + Send + Sync>
    };
    let auto =
        run_backtest(&fx("oanda", &["USDJPY"], "1h", ""), store()).expect("a pair is picked");
    let stated_profile =
        fx("oanda", &["USDJPY"], "1h", "conversion = { JPY = \"oanda:USDJPY:1h\" }");
    let stated = run_backtest(&stated_profile, store()).expect("the stated pair books");
    assert_eq!(auto.final_equity.to_bits(), stated.final_equity.to_bits(), "{}", auto.final_equity);
    assert_eq!(format!("{:?}", auto.trades), format!("{:?}", stated.trades));
    let pnl = auto.final_equity - 1_000_000.0;
    assert!(pnl > 100.0 && pnl < 1_000.0, "yen PnL booked in dollars at the pair's rate: {pnl}");

    let line = "JPY→USD rate \"oanda:USDJPY:1h\": picked from the symbol's own venue";
    let says =
        |r: &vike_analytics::TradingRecord| r.data_warnings.iter().any(|w| w.words.contains(line));
    assert!(says(&auto), "{:?}", auto.data_warnings);
    assert!(!says(&stated), "a stated pair is not picked: {:?}", stated.data_warnings);
}

/// **Either orientation**: EURGBP picks GBPUSD (a pound priced in dollars, QUOTE+LEDGER), EURJPY picks USDJPY (a
/// dollar priced in yen, LEDGER+QUOTE), in one run, and each pair books its own symbol.
#[test]
fn a_cross_picks_the_pair_of_its_quote_either_way_round() {
    let s = HistoryStoreMemory::new();
    put(&s, Venue::Oanda, "GBPUSD", H1, (1.25, 0.0), &[]);
    put(&s, Venue::Oanda, "USDJPY", H1, (150.0, 0.0), &[]);
    let p = fx("oanda", &["EURGBP", "EURJPY"], "1h", "");
    assert_eq!(
        picked(&p, &s),
        [
            pair("GBP", "oanda:GBPUSD:1h", AccountPerQuoteLeg::QuoteIsBase),
            pair("JPY", "oanda:USDJPY:1h", AccountPerQuoteLeg::AccountIsBase),
        ]
    );
    let mut pairs = load_conversions(&p, &s).unwrap();
    book_conversions(&p, &mut pairs, false).unwrap();
    let books: Vec<Vec<String>> = pairs.iter().map(|c| c.symbols.clone()).collect();
    assert_eq!(books, [vec!["EURGBP".to_string()], vec!["EURJPY".to_string()]]);
    assert_eq!(conversion_quotes(&p).unwrap(), ["GBP", "JPY"]);
}

/// **The interval rule**: the run's own bar length first; else the nearest stored one (a 4h run takes 1h over 1d);
/// of two as near, the finer (a 2h run takes 1h over 3h); a candidate the judging refuses (1h with a hole) gives way to
/// the next (1d).
#[test]
fn the_runs_interval_is_picked_first_then_the_nearest_and_the_finer_of_two_as_near() {
    let holding = |intervals: &[BarInterval], holed: Option<BarInterval>| {
        let s = HistoryStoreMemory::new();
        for &i in intervals {
            let holes: &[(i64, i64)] =
                if Some(i) == holed { &[(S + DAY, S + DAY + 6 * HOUR)] } else { &[] };
            put(&s, Venue::Oanda, "USDJPY", i, (150.0, 0.0), holes);
        }
        s
    };
    let series = |interval: &str, s: &HistoryStoreMemory| {
        picked(&fx("oanda", &["EURJPY"], interval, ""), s).remove(0).1
    };
    assert_eq!(series("4h", &holding(&[H1, H4, D1], None)), "oanda:USDJPY:4h");
    assert_eq!(series("4h", &holding(&[H1, D1], None)), "oanda:USDJPY:1h");
    assert_eq!(series("2h", &holding(&[H1, H3], None)), "oanda:USDJPY:1h");
    assert_eq!(series("1h", &holding(&[H1, D1], Some(H1))), "oanda:USDJPY:1d");
    // The key itself: distance first, then the finer.
    assert!(pick_order(HOUR, 2 * HOUR) < pick_order(3 * HOUR, 2 * HOUR));
    assert!(pick_order(4 * HOUR, 4 * HOUR) < pick_order(HOUR, 4 * HOUR));
    assert!(pick_order(HOUR, 0) < pick_order(DAY, 0), "the tick lane takes the finest");
}

/// **A venue with no usable pair refuses the run in the ledger guard's words, naming both pairs**, with what the one
/// it holds lacks; another venue's pair and a user's lane are not the symbol's venue's and are never picked.
#[test]
fn a_venue_with_no_usable_pair_refuses_naming_the_pair() {
    let s = HistoryStoreMemory::new();
    put(&s, Venue::Oanda, "EURJPY", H1, (160.0, 0.0), &[]);
    put(&s, Venue::Dukascopy, "USDJPY", H1, (150.0, 0.0), &[]);
    put(&s, Venue::Oanda, "USDJPY", D1, (150.0, 0.0), &[(S + DAY, S + 2 * DAY)]);
    let lane: Vec<Bar> = (-1..3).map(|d| bar(S + d * DAY, 150.0)).collect();
    s.append_bars_sourced("oanda", "user-mine", "USDJPY", "1h", &lane, None).unwrap();
    let err = run_backtest(&fx("oanda", &["EURJPY"], "1h", ""), Arc::new(s))
        .expect_err("no usable pair")
        .to_string();
    assert!(err.contains("EURJPY (JPY) cannot be booked in the USD ledger"), "{err}");
    assert!(err.contains("oanda holds neither USDJPY nor JPYUSD"), "{err}");
    assert!(err.contains("account.conversion.JPY = \"<series>\""), "{err}");
    assert!(
        err.contains("does not cover the window for oanda USDJPY 1d"),
        "the one it tried: {err}"
    );
    // oanda's daily pair is the one candidate tried and the one venue named.
    assert_eq!(err.matches("does not cover the window for ").count(), 1, "{err}");
    assert_eq!(err.matches(" holds neither ").count(), 1, "{err}");
}

/// **A row always wins**: oanda's own 1h pair is held and the row names dukascopy's daily one, which is read; no line
/// says a pair was picked.
#[test]
fn a_stated_conversion_wins_over_a_stored_candidate() {
    let s = HistoryStoreMemory::new();
    put(&s, Venue::Oanda, "USDJPY", H1, (150.0, 0.0), &[]);
    put(&s, Venue::Dukascopy, "USDJPY", D1, (151.0, 0.0), &[]);
    let p = fx("oanda", &["EURJPY"], "1h", "conversion = { JPY = \"dukascopy:USDJPY:1d\" }");
    let pairs = load_conversions(&p, &s).unwrap();
    assert_eq!(pairs.iter().map(|c| c.pair.as_str()).collect::<Vec<_>>(), ["dukascopy:USDJPY:1d"]);
    assert!(picked_lines(&p, &pairs).unwrap().is_empty());
    assert!(picked_conversions(&p, &s, &s.list_series().unwrap()).unwrap().is_empty());
}

/// A store whose inventory must not be asked.
struct Unlisted;

impl HistoryStore for Unlisted {
    fn list_series(&self) -> Result<Vec<SeriesId>, HistoryStoreError> {
        panic!("the store's inventory was asked")
    }
    vike_data::hist_store_stubs!(inert: all);
}

/// **A dollar-quoted run looks for nothing**: no pick, no inventory read, nothing named ahead.
#[test]
fn a_dollar_quoted_run_is_unchanged() {
    let p = fx("oanda", &["EURUSD"], "1h", "");
    assert!(picked_quotes(&p, &[]).unwrap().is_empty());
    assert!(conversion_reads(&p).is_empty());
    assert!(load_conversions(&p, &Unlisted).unwrap().is_empty());
    assert!(conversion_quotes(&p).unwrap().is_empty());
}

/// **The USDT rule is its own**: USDT is never picked for, and a run holding both a USDT and a yen quote on the dollar
/// ledger books its USDT as a dollar, reading no USDT-USD series though the store holds one (decision 0243, amended
/// 2026-12-27), and picks the venue's USDJPY for the yen.
#[test]
fn the_usdt_rule_is_unchanged_beside_a_picked_pair() {
    let s = HistoryStoreMemory::new();
    let lane: Vec<Bar> = (-1..3).map(|d| bar(S + d * DAY, 0.99)).collect();
    s.append_bars_sourced("binance", "user-mine", "USDT-USD", "1d", &lane, None).unwrap();
    put(&s, Venue::Binance, "USDJPY", D1, (150.0, 0.0), &[]);
    let usdt_only = fx("binance", &["BTCUSDT"], "30m", "");
    assert!(picked_quotes(&usdt_only, &[]).unwrap().is_empty());
    let both = fx("binance", &["BTCUSDT", "EURJPY"], "30m", "");
    let pairs = load_conversions(&both, &s).unwrap();
    let read: Vec<(&str, &str, bool)> = pairs
        .iter()
        .map(|c| (c.quote_currency.word(), c.pair.as_str(), c.par_where_missing))
        .collect();
    assert_eq!(read, [("JPY", "binance:USDJPY:1d", false)]);
    let lines: Vec<String> =
        picked_lines(&both, &pairs).unwrap().into_iter().map(|w| w.words).collect();
    assert_eq!(lines.len(), 1, "the yen's picked pair alone: {lines:?}");
}

struct Nothing;
impl Strategy<OrderBrokerSimulator> for Nothing {}

/// **A cash purchase of a foreign stock stays refused before anything is read** when its quote's pair would be
/// picked (decision 0243, item 4): in item 4's words, with no row to drop.
#[test]
fn a_cash_purchase_of_a_foreign_stock_is_refused_before_a_pick() {
    use vike_model::{Contract, ContractEquity, Instrument};
    let text = format!(
        "[data]\nkind = \"bar\"\nvenue = \"ibkr\"\nsymbols = [\"SAP\"]\ninterval = \"1d\"\nfrom = \"{S}\"\n\
         to = \"{}\"\n[account]\ninitial_capital = 10000.0\nmargin_mode = \"Cash\"\n[strategy]\n\
         file = \"other/nothing.rs\"\n",
        S + DAY
    );
    let mut p = ProfileBacktest::from_toml_str(&text).unwrap();
    p.strategy.as_mut().unwrap().builder = Some(StrategyBuilder::new(|_| Ok(Box::new(Nothing))));
    let sap = Contract::Equity(ContractEquity {
        exchange: None,
        currency: Some(vike_model::Asset::from_word("EUR").expect("an asset code")),
    });
    let row = Instrument::new(Venue::Ibkr, "SAP.IBIS.EUR.STK", "SAP", "EUR", sap);
    p.kept = crate::run::KeptRows::of(
        &vike_catalog::spelled(vec![row]),
        &[("ibkr".into(), "SAP".into())],
    );
    let err = run_backtest(&p, Arc::new(Unlisted)).expect_err("a cash purchase").to_string();
    assert!(err.contains("SAP on ibkr is bought for cash and quoted in EUR"), "{err}");
    assert!(err.ends_with("(account.account_currency = \"EUR\")"), "no row to drop: {err}");
}
