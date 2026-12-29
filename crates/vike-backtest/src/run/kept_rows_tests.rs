//! Decision 0290 in a backtest: a profile's symbols and a strategy's inputs are USER names, typed in any ASCII
//! case, each read under its STORE name (`KeptRows::store_name`, against the kept lists the door asked for), and a
//! name its venue's list names no instrument by is refused before the run, in words. And PM-2: a recorded polymarket
//! token's facts are its row.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use vike_marketdata::interval::TimeUnit;

use vike_data::{HistoryStore, HistoryStoreMemory, SeriesId};
use vike_marketdata::test_support::flat_bar_zero_volume;
use vike_marketdata::{OptionKind, TickQuote};
use vike_model::StoreKindId;
use vike_model::test_support::instruments::perp;
use vike_model::{
    AssetClass, Contract, ContractCfd, ContractCfdExpiry, ContractCfdProduct,
    ContractCfdUnderlying, ContractEquity, ContractFx, ContractOption, ContractOptionExerciseStyle,
    Instrument, InstrumentVenueIds, Margining, Strategy, SymbolProperties,
};
use vike_simulator::{OrderBrokerSimulator, StrategyEngine, StrategyEngineConfig, TickEvent};

use super::*;
use crate::run::data_plan::{planned_series_ids, resolve_inputs};
use crate::run::{profile::ProfileBacktest, run_backtest};
use vike_marketdata::interval::BarInterval;
use vike_model::SeriesOrigin;
use vike_model::Venue;

const RECORDED: &str =
    "71321045679252212594626385532706912750332728571942532289631379312455583992563";
const EARLIER: &str =
    "10000000000000000000000000000000000000000000000000000000000000000000000000001";
const T: i64 = 1_794_124_800_000;

/// A store holding the facts the datahub's recorder writes beside a recorded token's rows (PM-2): tick 0.01, five
/// shares at least, a share step, classed a prediction market. `EARLIER` was recorded before facts were.
fn store_with_facts() -> Arc<HistoryStoreMemory> {
    let store = Arc::new(HistoryStoreMemory::new());
    let facts = SymbolProperties {
        tick_size: 0.01,
        step_size: 0.01,
        min_qty: 5.0,
        asset_class: Some(AssetClass::PredictionMarket),
        ..Default::default()
    };
    store
        .append_symbol_properties(
            SeriesOrigin::venue(Venue::Polymarket),
            RECORDED,
            &[(T, facts)],
            None,
        )
        .expect("stored");
    store
}

/// **PM-2: a recorded token's facts are its row**: no kept list names either token, and only the one recorded
/// before facts were written is named missing, loudly as before.
#[test]
fn a_recorded_tokens_facts_are_its_row_and_an_earlier_one_keeps_the_warning() {
    let store = store_with_facts();
    let series: Vec<(String, String)> =
        [RECORDED, EARLIER].iter().map(|t| ("polymarket".to_string(), (*t).to_string())).collect();
    let none: &[Instrument] = &[];
    let named = KeptRows::needing_rows(store.as_ref(), Ok(Some(none)), &series);
    assert_eq!(named, [("polymarket".to_string(), EARLIER.to_string())]);
    let kept = KeptRows::answered(Ok(Some(Vec::new())), &named);
    assert_eq!(kept.warnings.len(), 1, "{:?}", kept.warnings);
    let line = &kept.warnings[0].words;
    assert!(line.contains(EARLIER) && !line.contains(RECORDED));
    // A store that serves no kept list keeps every series, as before.
    assert_eq!(KeptRows::needing_rows(store.as_ref(), Ok(None), &series), series);
}

/// Buys on the first quote with a limit at `price` for `qty` shares and counts its fills.
struct BuyOnce {
    qty: f64,
    price: f64,
    sent: bool,
    fills: Rc<RefCell<usize>>,
}

impl Strategy<OrderBrokerSimulator> for BuyOnce {
    fn on_tick_quote(&mut self, ctx: &mut OrderBrokerSimulator, _t: &TickQuote) {
        if !self.sent {
            self.sent = true;
            ctx.submit_limit(RECORDED, 1, self.qty, self.price, 0.0, true, None);
        }
    }

    fn on_fill(&mut self, _ctx: &mut OrderBrokerSimulator, _f: &vike_model::Fill) {
        *self.fills.borrow_mut() += 1;
    }
}

/// How many fills a run over a quote tape of the recorded token books for one limit buy, reading the recorded
/// facts as a door's run with `exchange.snap_to_properties` does (`KeptRows::with_recorded_facts`, then
/// `KeptRows::grid_source`).
fn fills_of(qty: f64, price: f64) -> usize {
    let store = store_with_facts();
    let series = [("polymarket".to_string(), RECORDED.to_string())];
    let kept = KeptRows::default().with_recorded_facts(store.as_ref(), &series).expect("read");
    let slots = [ProfileDataSeries::new("polymarket", RECORDED)];
    let fills = Rc::new(RefCell::new(0));
    let config = StrategyEngineConfig {
        cash: 1_000.0,
        default_venue: Some("polymarket".to_string()),
        properties: Some(kept.grid_source(&slots).expect("the token's facts are its row")),
        ..Default::default()
    };
    let strategy = BuyOnce { qty, price, sent: false, fills: Rc::clone(&fills) };
    let tape: Vec<TickEvent> = (0..20)
        .map(|i| {
            TickEvent::Quote(TickQuote {
                timestamp: T + 1_000 + i * 100,
                local_timestamp: 0,
                bid: 0.49,
                ask: 0.51,
                bid_size: 1_000.0,
                ask_size: 1_000.0,
                symbol: RECORDED.into(),
            })
        })
        .collect();
    let mut engine =
        StrategyEngine::new(vec![(RECORDED.to_string(), Vec::new())], strategy, config);
    engine.run_ticks(&[(RECORDED.to_string(), tape)]);
    fills.take()
}

/// **PM-2: a run over recorded rows refuses what the venue refuses**: the 3-share buy at 0.523 is under the recorded
/// five-share minimum and books nothing, while five shares fill.
#[test]
fn a_run_over_recorded_rows_refuses_an_order_under_the_recorded_minimum() {
    assert_eq!(fills_of(3.0, 0.523), 0, "three shares are under the venue's minimum of five");
    assert!(fills_of(5.0, 0.523) > 0, "five shares are the venue's minimum and fill");
}

/// The kept lists the tests' datahub serves, each row as its bridge keeps it: bybit's spot pair and perpetual of one
/// coin, oanda's pair, dukascopy's share CFD (a row stating no base), a hyperliquid builder-dex coin and deribit's
/// coin-settled option.
fn lists() -> Vec<Instrument> {
    let share = Contract::Cfd(ContractCfd {
        underlying_kind: ContractCfdUnderlying::Share,
        underlying: None,
        product: ContractCfdProduct::Cfd,
        expiry: ContractCfdExpiry::Unknown,
        margin_rate: None,
        swap_long: None,
        swap_short: None,
    });
    let coin_option = Contract::Option(ContractOption {
        right: OptionKind::Call,
        strike: 90_000.0,
        expiry_ms: 0,
        style: ContractOptionExerciseStyle::Unknown,
        margining: Margining::Inverse,
        settle: vike_model::Asset::from_word("BTC").expect("an asset code"),
        value_currency: None,
        underlying: None,
    });
    let dex = InstrumentVenueIds { coin: Some("xyz:TSLA".into()), ..InstrumentVenueIds::default() };
    // named as the datahub's write stores them (`vike_catalog::spelled`)
    vike_catalog::spelled(vec![
        Instrument::new(Venue::Bybit, "BTCUSDT", "BTC", "USDT", Contract::CryptoSpot),
        Instrument::new(Venue::Bybit, "BTCUSDT.P", "BTC", "USDT", perp(Margining::Linear, "USDT")),
        Instrument::new(Venue::Oanda, "EUR_USD", "EUR", "USD", Contract::Fx(ContractFx::default())),
        Instrument::new(Venue::Dukascopy, "AAPL.US/USD", "", "USD", share),
        Instrument::new(
            Venue::Hyperliquid,
            "xyz:TSLA",
            "TSLA",
            "USDC",
            perp(Margining::Linear, "USDC"),
        )
        .with_wire(dex),
        Instrument::new(Venue::Deribit, "BTC-27MAR26-90000-C", "BTC", "USD", coin_option),
    ])
}

/// A bar profile buying and holding `symbol` of `venue`, as the profile names it.
fn profile(venue: &str, symbol: &str) -> ProfileBacktest {
    ProfileBacktest::from_toml_str(&format!(
        r#"
[data]
venue = "{venue}"
symbols = ["{symbol}"]
kind = "bar"
interval = "1d"
from = "0"
to = "100000"

[account]
initial_capital = 1000000.0

[strategy]
file = "trend/buy_hold.rs"
[strategy.params]
size = {{ order_units = 1000.0 }}
"#
    ))
    .unwrap()
    .with_stand_in(vike_strategy_lab::stand_in)
}

/// [`profile`] as a door resolves it, against [`lists`] (`ProfileBacktest::read_kept_rows`).
fn read(venue: &str, symbol: &str) -> Result<ProfileBacktest, HarnessError> {
    let rows = lists();
    let mut p = profile(venue, symbol);
    p.hold_kept_rows(Ok(Some(rows)), Ok(None)).map(|()| p)
}

/// The refusal [`read`] answers.
fn refused(venue: &str, symbol: &str) -> String {
    match read(venue, symbol) {
        Err(HarnessError::Data(m)) => m,
        other => panic!("{symbol} on {venue}: expected a refusal before the run, got {other:?}"),
    }
}

/// The `kind=bar` series a run of `p` reads.
fn reads(p: &ProfileBacktest) -> Vec<SeriesId> {
    planned_series_ids(p, &[])
}

/// **bybit's perpetual and its spot pair are two names and two series** (audit BYB-1, BIN-7): `BTCUSDT.P` in any case
/// reads the perpetual's store series, `BTCUSDT` the spot pair's, each with its own kept row.
#[test]
fn a_bybit_perpetual_and_its_spot_pair_read_their_own_series() {
    for (typed, store, raw) in [
        ("BTCUSDT.P", "BTCUSDT.P", "BTCUSDT.P"),
        ("btcusdt.p", "BTCUSDT.P", "BTCUSDT.P"),
        ("BTCUSDT", "BTCUSDT", "BTCUSDT"),
        ("btcUSDT", "BTCUSDT", "BTCUSDT"),
    ] {
        let p = read("bybit", typed).unwrap_or_else(|e| panic!("{typed}: {e:?}"));
        assert_eq!(p.data.symbols, [store], "{typed}");
        let bar = SeriesId::per_symbol(
            StoreKindId::Bar,
            SeriesOrigin::venue(Venue::Bybit),
            store,
            BarInterval::from_word("1d"),
        );
        assert_eq!(reads(&p), [bar], "{typed}");
        assert_eq!(p.kept.row("bybit", store).map(|r| r.raw_symbol.as_str()), Some(raw), "{typed}");
        assert!(p.kept.warnings.is_empty(), "{typed}: {:?}", p.kept.warnings);
    }
}

/// **oanda's pair is `EURUSD`** (audit OAN-1): the run reads the store's `EURUSD` series, and the venue's own
/// spelling is refused in words that name the user name.
#[test]
fn an_oanda_pair_reads_its_user_name_and_the_venues_spelling_is_refused() {
    let p = read("oanda", "eurusd").unwrap();
    assert_eq!(p.data.symbols, ["EURUSD"]);
    let store = HistoryStoreMemory::new();
    let bars: Vec<_> = (0..3).map(|i| flat_bar_zero_volume(i * 1000, 1.08)).collect();
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Oanda),
            "EURUSD",
            BarInterval::Time { count: 1, unit: TimeUnit::Day },
            &bars,
            None,
        )
        .unwrap();
    let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(store);
    run_backtest(&p, store).expect("the run reads oanda's EURUSD series");

    let m = refused("oanda", "EUR_USD");
    assert!(m.contains("data symbol \"EUR_USD\" on oanda is refused before the run"), "{m}");
    assert!(m.contains("`EUR_USD` is named `EURUSD`") && m.contains("decision 0290"), "{m}");
}

/// **dukascopy's share CFD is `AAPL.CFD`** (audit DUK-2, X-1), in any case: its row states no base and its venue
/// spells it `AAPL.US/USD`.
#[test]
fn a_dukascopy_share_cfd_reads_its_user_name() {
    let p = read("dukascopy", "aapl.cfd").unwrap();
    assert_eq!(p.data.symbols, ["AAPL.CFD"]);
    assert_eq!(
        p.kept.row("dukascopy", "AAPL.CFD").map(|r| r.raw_symbol.as_str()),
        Some("AAPL.US/USD")
    );
    assert!(refused("dukascopy", "AAPLUSUSD").contains("`AAPLUSUSD`"));
}

/// **A builder-dex coin's `:` is the symbol's, not a lane's** (audit HL-4): `hyperliquid:XYZ:TSLAUSDC.P:1h` parses
/// as its venue, its symbol and its interval, and reads the store's `XYZ-TSLAUSDC.P`, a `:` being no path's.
#[test]
fn a_builder_dex_input_parses_and_reads_its_store_name() {
    let p = read("bybit", "BTCUSDT.P").unwrap();
    for name in ["hyperliquid:XYZ:TSLAUSDC.P:1h", "hyperliquid:xyz:tslausdc.p:1h"] {
        let inputs = resolve_inputs(&p, &[name.to_string()]).unwrap_or_else(|e| panic!("{e:?}"));
        let id = &inputs[0].id;
        assert_eq!(
            (
                id.venue.word(),
                id.symbol.as_str(),
                id.interval.map(|i| i.to_string()).as_deref(),
                id.source.as_deref()
            ),
            ("hyperliquid", "XYZ-TSLAUSDC.P", Some("1h"), None),
            "{name}"
        );
    }
    // The venue's spelling of an input is refused before the run like a profile's symbol; a lane's series is the
    // operator's own import, read as it was filed.
    let Err(HarnessError::Validation(m)) = resolve_inputs(&p, &["oanda:EUR_USD:1h".to_string()])
    else {
        panic!("oanda's EUR_USD is no user name")
    };
    assert!(m.to_string().contains("`EUR_USD` is named `EURUSD`"), "{m}");
    let lane = resolve_inputs(&p, &["user-mine:bybit:USDT-USD:1d".to_string()]).unwrap();
    assert_eq!(lane[0].id.symbol, "USDT-USD");
}

/// **No list, no instrument** (decision 0290): a venue whose list the datahub keeps no row of is refused naming the
/// list to keep; DER-1, a symbol the order door refuses (deribit's coin-settled option) is refused in the door's
/// words; PM-1, a polymarket name is an outcome's token id or nothing. A store that serves no list at all (a test's,
/// a datahub too old to keep them) reads every name as typed, as before.
#[test]
fn a_name_no_kept_row_names_is_refused_before_the_run() {
    let m = refused("ig", "EURUSD");
    assert!(m.contains(&vike_catalog::no_kept_list_refusal("ig")), "the fix is named: {m}");
    assert!(m.contains("<project>/instruments/ig.json"), "the fix: {m}");
    assert!(refused("bybit", "ETHUSDT.P").contains("carries no row it names"));
    assert!(refused("deribit", "BTC-27MAR26-90000-C").contains("coin-settled option"));
    let m = refused("polymarket", "will-btc-hit-100k");
    assert!(m.contains("no polymarket outcome token id"), "{m}");
    let token = "67102598924726349989742049657609063097299442010642912942032681022413402597017";
    assert_eq!(read("polymarket", token).unwrap().data.symbols, [token]);

    let mut p = profile("bybit", "btcusdt.p");
    p.hold_kept_rows(Ok(None), Ok(None)).unwrap();
    assert_eq!(p.data.symbols, ["btcusdt.p"], "no list served: as typed");
    let kept = KeptRows::of(&lists(), &[]);
    assert_eq!(kept.store_name("user", "Sentiment").as_deref(), Ok("Sentiment"), "the user venue");
}

/// **A series the store lists reads under its store name too** (the Studio's slice picker names the store's series): a
/// builder-dex `XYZ-TSLAUSDC.P` is the row whose user name is `XYZ:TSLAUSDC.P`, as that user name reads it.
#[test]
fn a_store_name_reads_its_kept_row() {
    for typed in ["XYZ-TSLAUSDC.P", "XYZ:TSLAUSDC.P"] {
        let p = read("hyperliquid", typed).unwrap_or_else(|e| panic!("{typed}: {e:?}"));
        assert_eq!(p.data.symbols, ["XYZ-TSLAUSDC.P"], "{typed}");
        let row = p.kept.row("hyperliquid", "XYZ-TSLAUSDC.P").map(|r| r.raw_symbol.as_str());
        assert_eq!(row, Some("xyz:TSLA"), "{typed}");
    }
}

/// **An `account.multipliers` key follows its data symbol to the store name** (decision 0290): the engine matches a row
/// by the exact series name, so the key the profile typed beside `btcusdt.p` would size nothing once the run reads
/// `BTCUSDT.P`. And the profile is judged again with the rows in hand: an ibkr stock's unit is its KEPT row's, so a
/// multiplier no parse could judge (no row then) is refused once the row is read.
#[test]
fn a_multiplier_key_follows_its_symbol_and_a_held_row_judges_its_unit() {
    let rows = lists();
    let mut p = profile("bybit", "btcusdt.p");
    p.account.multipliers.insert("btcusdt.p".to_string(), 1.0);
    p.hold_kept_rows(Ok(Some(rows)), Ok(None)).unwrap();
    assert_eq!(p.data.symbols, ["BTCUSDT.P"]);
    let keys: Vec<(&str, f64)> =
        p.account.multipliers.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    assert_eq!(keys, [("BTCUSDT.P", 1.0)]);

    let equity = ContractEquity { exchange: None, currency: Some(vike_model::Asset::USD) };
    let mut rows = lists();
    rows.extend(vike_catalog::spelled(vec![Instrument::new(
        Venue::Ibkr,
        "AAPL.SMART.USD",
        "AAPL",
        "USD",
        Contract::Equity(equity),
    )]));
    let mut p = profile("ibkr", "AAPL");
    p.account.multiplier = 100.0;
    let Err(HarnessError::Validation(m)) = p.hold_kept_rows(Ok(Some(rows)), Ok(None)) else {
        panic!("a multiplier against the kept row's unit must be refused");
    };
    assert!(m.to_string().contains("account.multiplier sizes AAPL on ibkr at 100"), "{m}");
}

/// **A `[[mounts]]` slot follows its data symbol to the store name too**, as the profile typed it: the mount the
/// profile wrote beside `btcusdt.p` trades `BTCUSDT.P` once the run reads it, and the profile still loads (every slot
/// still a mount's).
#[test]
fn a_mount_slot_follows_its_symbol_to_the_store_name() {
    let text = r#"
[data]
venue = "bybit"
symbols = ["btcusdt.p"]
kind = "bar"
interval = "1d"
from = "0"
to = "100000"

[account]
initial_capital = 1000000.0

[[mounts]]
symbols = ["btcusdt.p"]
[mounts.strategy]
file = "trend/buy_hold.rs"
"#;
    let mut p = ProfileBacktest::from_toml_str(text).expect("a portfolio loads");
    p.hold_kept_rows(Ok(Some(lists())), Ok(None)).expect("its slot follows the store name");
    assert_eq!(p.data.symbols, ["BTCUSDT.P"]);
    assert_eq!(p.mounts[0].symbols, ["BTCUSDT.P"]);
}

/// A strategy that reads `names` beside its own bars and trades nothing.
struct ReadsInputs(Vec<String>);

impl Strategy<OrderBrokerSimulator> for ReadsInputs {
    fn inputs(&self) -> Vec<String> {
        self.0.clone()
    }
    fn on_bar(&mut self, _: &mut OrderBrokerSimulator, _: &vike_marketdata::Bar) {}
}

/// [`profile`] whose strategy reads `inputs`.
fn reading(venue: &str, symbol: &str, inputs: &[&str]) -> ProfileBacktest {
    let mut p = profile(venue, symbol);
    let names: Vec<String> = inputs.iter().map(|n| (*n).to_string()).collect();
    p.strategy.as_mut().unwrap().builder =
        Some(crate::run::strategy_builder::StrategyBuilder::new(move |_| {
            Ok(Box::new(ReadsInputs(names.clone())))
        }));
    p
}

/// **A door asks the venues its run reads, and reads them as the whole lists** (the sandboxed child's kept rows on
/// demand): a run of bybit's perpetual reading a hyperliquid input asks bybit and hyperliquid alone, and its store
/// names, rows, warnings and inputs are the ones the whole lists give; a symbol no list names is refused in the same
/// words; a param table, which may change what the strategy reads, asks every venue.
#[test]
fn a_door_asks_the_venues_its_run_reads_and_reads_them_as_the_whole_lists() {
    let store = HistoryStoreMemory::new();
    store.serve_kept_instruments(lists());
    let input = "hyperliquid:XYZ:TSLAUSDC.P:1d";
    let p = reading("bybit", "btcusdt.p", &[input]);
    assert_eq!(
        crate::run::data_plan::kept_venues(&p),
        Some(vec![SeriesOrigin::venue(Venue::Bybit), SeriesOrigin::venue(Venue::Hyperliquid)])
    );
    let mut asked = p.clone();
    asked.read_kept_rows(&store).expect("the venues' rows");
    let mut whole = p.clone();
    whole.hold_kept_rows(Ok(Some(lists())), Ok(None)).expect("the whole lists");
    assert!(
        asked.kept.rows.iter().all(|r| r.venue == Venue::Bybit || r.venue == Venue::Hyperliquid)
    );
    assert_eq!(asked.data.symbols, whole.data.symbols);
    assert_eq!(asked.kept.warnings, whole.kept.warnings);
    for (venue, name) in [("bybit", "BTCUSDT.P"), ("hyperliquid", "XYZ:TSLAUSDC.P")] {
        assert_eq!(asked.kept.store_name(venue, name), whole.kept.store_name(venue, name));
        let store_name = whole.kept.store_name(venue, name).expect("a store name");
        assert_eq!(asked.kept.row(venue, &store_name), whole.kept.row(venue, &store_name));
        assert_eq!(
            asked.kept.fiat_quote(venue, &store_name),
            whole.kept.fiat_quote(venue, &store_name)
        );
    }
    let ids = |p: &ProfileBacktest| {
        resolve_inputs(p, &[input.to_string()]).expect("resolved").into_iter().map(|i| i.id)
    };
    assert_eq!(ids(&asked).collect::<Vec<_>>(), ids(&whole).collect::<Vec<_>>());

    let refusal = |mut p: ProfileBacktest, whole_lists: bool| {
        let read = if whole_lists {
            p.hold_kept_rows(Ok(Some(lists())), Ok(None))
        } else {
            p.read_kept_rows(&store)
        };
        match read {
            Err(HarnessError::Data(m)) => m,
            other => panic!("expected a refusal, got {other:?}"),
        }
    };
    let missing = reading("bybit", "nosuchcoin", &[input]);
    assert_eq!(refusal(missing.clone(), false), refusal(missing, true));

    let mut scan = reading("bybit", "btcusdt.p", &[input]);
    scan.paramscan = Some(Default::default());
    assert_eq!(crate::run::data_plan::kept_venues(&scan), None, "a param table asks every venue");
}

/// A store that serves [`lists`] and keeps how its kept rows were asked: each `kept_instruments_and_splits_of`'s
/// venues, and how many times every venue's rows were read whole.
#[derive(Default)]
struct AskedStore {
    of: std::sync::Mutex<Vec<Vec<&'static str>>>,
    whole: std::sync::atomic::AtomicUsize,
}

impl HistoryStore for AskedStore {
    fn kept_instruments(&self) -> Result<Option<Vec<Instrument>>, vike_data::HistoryStoreError> {
        self.whole.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(Some(lists()))
    }
    fn kept_instruments_and_splits_of(
        &self,
        venues: &[SeriesOrigin],
    ) -> (
        Result<Option<Vec<Instrument>>, vike_data::HistoryStoreError>,
        Result<Option<Vec<vike_model::StockSplit>>, vike_data::HistoryStoreError>,
    ) {
        let words: Vec<&'static str> = venues.iter().map(|v| v.word()).collect();
        let rows = lists().into_iter().filter(|r| words.contains(&r.venue.word())).collect();
        self.of.lock().expect("asked").push(words);
        (Ok(Some(rows)), Ok(Some(Vec::new())))
    }
    vike_data::hist_store_stubs!(inert: all);
}

/// [`profile`] at a HUB's door: its `.rs` file read by no stand-in and handed no builder, so nothing of it builds in
/// this process (the file runs in the hub's sandboxed child).
fn at_a_hub(venue: &str, symbol: &str) -> ProfileBacktest {
    let mut p = profile(venue, symbol);
    p.strategy.as_mut().expect("a strategy table").builder = None;
    p
}

/// **A hub's door asks its run's own venues, never every venue's rows** (the 2026-12-27 measurement: a hub resolved
/// every `.rs` run's profile over all ~24k kept rows, ~115 ms a run, because it builds no `.rs` file and so could not
/// name the strategy's inputs): its series' and its conversion pairs' venues alone, a param table changing nothing
/// (no point builds there either), and its rows are the whole lists' for everything it looks up. The estimate's door
/// and each verb's are this one (`vike-backtesthub`'s `wire_profile`).
#[test]
fn a_door_that_builds_no_rust_file_asks_its_own_venues_alone() {
    let bybit = SeriesOrigin::venue(Venue::Bybit);
    let mut p = at_a_hub("bybit", "btcusdt.p");
    assert!(p.declared_input_names().is_err(), "a `.rs` file with no builder builds nowhere here");
    assert_eq!(crate::run::data_plan::kept_venues(&p), Some(vec![bybit]));

    let store = AskedStore::default();
    p.read_kept_rows(&store).expect("its venue's rows");
    assert_eq!(*store.of.lock().expect("asked"), [vec!["bybit"]], "one ask, of its venue");
    assert_eq!(store.whole.load(std::sync::atomic::Ordering::Relaxed), 0, "never every venue's");
    assert_eq!(p.kept.asked, Some(vec![bybit]));
    let mut whole = at_a_hub("bybit", "btcusdt.p");
    whole.hold_kept_rows(Ok(Some(lists())), Ok(None)).expect("the whole lists");
    assert_eq!(p.data.symbols, whole.data.symbols);
    assert_eq!(p.kept.warnings, whole.kept.warnings);
    assert_eq!(p.kept.row("bybit", "BTCUSDT.P"), whole.kept.row("bybit", "BTCUSDT.P"));
    assert!(p.kept.row("bybit", "BTCUSDT.P").is_some(), "its own row");

    let mut scan = at_a_hub("bybit", "btcusdt.p");
    scan.paramscan = Some(Default::default());
    assert_eq!(
        crate::run::data_plan::kept_venues(&scan),
        Some(vec![bybit]),
        "no point of a search builds here either"
    );
    let mut paired = at_a_hub("bybit", "btcusdt.p");
    paired.account.conversion.insert("EUR".to_string(), "oanda:EURUSD:1d".to_string());
    assert_eq!(
        crate::run::data_plan::kept_venues(&paired),
        Some(vec![bybit, SeriesOrigin::venue(Venue::Oanda)]),
        "a conversion pair is the profile's own name"
    );
}

/// **A venue the door did not ask is refused, never read as "no row"** (`KeptRows::asked`; the owner's law: a
/// missing row changes the commission, the grid and the ledger): an input, a conversion pair, a lane's series and
/// a series' splits of such a venue are refused in words naming it, where the whole lists read the name; a symbol
/// its ASKED venue keeps no row of is still "no row", and a word no venue holds is looked up as before. The test
/// that fails when a lookup is added without its venue in `crate::run::data_plan::kept_venues`.
#[test]
fn a_venue_the_door_did_not_ask_is_refused_never_read_as_no_row() {
    let mut p = at_a_hub("bybit", "btcusdt.p");
    p.read_kept_rows(&AskedStore::default()).expect("bybit's rows");
    let unasked = "the kept instrument rows of hyperliquid were not read for this run";

    let why = p.kept.store_name("hyperliquid", "XYZ:TSLAUSDC.P").expect_err("not asked");
    assert!(why.contains(unasked) && why.contains("asked bybit alone"), "{why}");
    for name in ["hyperliquid:XYZ:TSLAUSDC.P:1d", "user-mine:hyperliquid:TSLA:1d"] {
        let Err(HarnessError::Validation(m)) = resolve_inputs(&p, &[name.to_string()]) else {
            panic!("{name}: an input of a venue nobody asked resolved")
        };
        assert!(m.to_string().contains(unasked), "{name}: {m}");
    }
    let Err(HarnessError::Data(m)) = p.kept.splits_of("hyperliquid", "XYZ-TSLAUSDC.P") else {
        panic!("the splits of a venue nobody asked were read")
    };
    assert!(m.contains(unasked), "{m}");

    assert_eq!(p.kept.row("bybit", "NOSUCHCOIN"), None, "its asked venue keeps no such row");
    assert_eq!(p.kept.row("tardis", "BTCUSDT"), None, "no kept row is filed under a provider");
    assert_eq!(p.kept.store_name("bybit", "btcusdt").as_deref(), Ok("BTCUSDT"));

    // The same rows handed whole look everything up: nothing was left out.
    let mut whole = at_a_hub("bybit", "btcusdt.p");
    whole.hold_kept_rows(Ok(Some(lists())), Ok(None)).expect("the whole lists");
    assert_eq!(whole.kept.asked, None);
    assert!(whole.kept.store_name("hyperliquid", "XYZ:TSLAUSDC.P").is_ok());
    // A store that serves no list answers every venue alike, so its rows remember no asked venue.
    let mut listless = at_a_hub("bybit", "btcusdt.p");
    listless.read_kept_rows(&HistoryStoreMemory::new()).expect("no list served");
    assert_eq!(listless.kept.asked, None);
    assert_eq!(listless.kept.row("hyperliquid", "XYZ-TSLAUSDC.P"), None);
}

/// [`KeptRows::row`] has no error to answer, so a venue the door did not ask is a PANIC in the refusal's words
/// (a job's panic is answered in words by the daemon): "no row" there would be a guess.
#[test]
#[should_panic(expected = "the kept instrument rows of hyperliquid were not read for this run")]
fn a_row_of_a_venue_the_door_did_not_ask_is_a_panic() {
    let mut p = at_a_hub("bybit", "btcusdt.p");
    p.read_kept_rows(&AskedStore::default()).expect("bybit's rows");
    let _ = p.kept.row("hyperliquid", "XYZ-TSLAUSDC.P");
}

/// **A run's own series read the row resolved where the rows were kept** ([`KeptRows::resolved`]): the row the
/// walk finds, none where it finds none; rows set by hand afterwards are walked, never read through the old answer.
#[test]
fn a_series_reads_the_row_the_walk_finds_and_rows_set_by_hand_are_walked() {
    let row = |symbol: &str, base: &str| {
        Instrument::new(Venue::Binance, symbol, base, "USDT", Contract::CryptoSpot)
    };
    let rows = vike_catalog::spelled(vec![row("BTCUSDT", "BTC"), row("ETHUSDT", "ETH")]);
    let pairs: Vec<(String, String)> =
        ["BTCUSDT", "SOLUSDT"].iter().map(|s| ("binance".to_string(), (*s).to_string())).collect();
    let mut kept = KeptRows::of(&rows, &pairs);
    for (venue, symbol) in &pairs {
        let walked = vike_catalog::kept_row_of_store_name(&kept.rows, venue, symbol).ok();
        assert_eq!(kept.row(venue, symbol), walked, "{symbol}");
    }
    assert_eq!(kept.row("binance", "BTCUSDT").map(|r| r.raw_symbol.as_str()), Some("BTCUSDT"));
    assert_eq!(kept.row("binance", "SOLUSDT"), None);

    kept.rows = Arc::new(vike_catalog::spelled(vec![row("SOLUSDT", "SOL")]));
    let sol = kept.row("binance", "SOLUSDT").map(|r| r.raw_symbol.as_str());
    assert_eq!(sol, Some("SOLUSDT"), "rows set by hand are walked");
    assert_eq!(kept.row("binance", "BTCUSDT"), None);
}

/// **The tick a strategy reads off its kept row** ([`KeptRows::ticks`], the owner's ruling of 2026-11-19): each
/// series' row's tick under its slot, an account's leg as `SYMBOL@account`; a row that states no tick, and a series
/// no row covers, lend nothing. The row's other fields are not part of the answer.
#[test]
fn each_series_lends_its_kept_rows_tick_under_its_slot() {
    let row = |symbol: &str, base: &str, tick: f64| {
        let grid = SymbolProperties { tick_size: tick, step_size: 10.0, ..Default::default() };
        Instrument::new(Venue::Binance, symbol, base, "USDT", Contract::CryptoSpot)
            .with_properties(grid)
    };
    let rows = vike_catalog::spelled(vec![row("BTCUSDT", "BTC", 0.01), row("ETHUSDT", "ETH", 0.0)]);
    let pairs: Vec<(String, String)> = ["BTCUSDT", "ETHUSDT", "SOLUSDT"]
        .iter()
        .map(|s| ("binance".to_string(), (*s).to_string()))
        .collect();
    let kept = KeptRows::of(&rows, &pairs);
    let mut leg = ProfileDataSeries::new("binance", "BTCUSDT");
    leg.account = Some("binance/main".to_string());
    let series = [
        ProfileDataSeries::new("binance", "BTCUSDT"),
        leg,
        ProfileDataSeries::new("binance", "ETHUSDT"),
        ProfileDataSeries::new("binance", "SOLUSDT"),
    ];
    assert_eq!(
        kept.ticks(&series),
        [("BTCUSDT".to_string(), 0.01), ("BTCUSDT@binance/main".to_string(), 0.01)]
    );
    assert!(KeptRows::default().ticks(&series).is_empty(), "no list served: no tick lent");
}

/// **The market day a strategy's frames are cut by** ([`KeptRows::market_days`], decision 0329): oanda's pair keeps
/// the FX week's day, a share CFD of no known exchange whole weekdays, each under its slot; a coin, and a series no
/// row covers, keep the UTC day and are left out, as with no list served at all.
#[test]
fn each_series_lends_its_kept_rows_market_day_under_its_slot() {
    let rows = lists();
    let pairs: Vec<(String, String)> =
        [("oanda", "EURUSD"), ("dukascopy", "AAPL.CFD"), ("bybit", "BTCUSDT"), ("oanda", "GBPUSD")]
            .iter()
            .map(|(v, s)| ((*v).to_string(), (*s).to_string()))
            .collect();
    let kept = KeptRows::of(&rows, &pairs);
    let series = pairs.iter().map(|(v, s)| ProfileDataSeries::new(v, s)).collect::<Vec<_>>();
    assert_eq!(
        kept.market_days(&series),
        [
            ("EURUSD".to_string(), vike_model::MarketDayKind::FxWeek),
            ("AAPL.CFD".to_string(), vike_model::MarketDayKind::ShareWeekdays),
        ]
    );
    assert!(KeptRows::default().market_days(&series).is_empty(), "no list served: the UTC day");
}

/// **T8: what the venue's table could not charge is said, once a line** ([`KeptRows::commission_warnings`], the
/// owner's law of 2026-12-25): of a run stating no commission, bybit's perpetual with a kept row is charged its row,
/// a bybit series with none pays none and is named in one `commission_no_kept_row` line, oanda's with none says
/// nothing (its table is free), and a deribit option's row, charged on its underlying, is left out of
/// [`KeptRows::commissions`] and named in a line of its own. A run stating its commission (a zero too) and a store
/// serving no list say nothing.
#[test]
fn what_the_venue_table_could_not_charge_is_said_once_a_line() {
    let name = "BTC_USDC-27MAR26-90000-C";
    let option = Contract::Option(ContractOption {
        right: OptionKind::Call,
        strike: 90_000.0,
        expiry_ms: 0,
        style: ContractOptionExerciseStyle::Unknown,
        margining: Margining::Linear,
        settle: vike_model::Asset::from_word("USDC").expect("an asset code"),
        value_currency: None,
        underlying: None,
    });
    let mut rows = lists();
    rows.push(Instrument {
        naming: Some(vike_model::InstrumentNaming::User(name.to_string())),
        ..Instrument::new(Venue::Deribit, name, "BTC", "USDC", option)
    });
    let pairs: Vec<(String, String)> =
        [("bybit", "BTCUSDT.P"), ("bybit", "ETHUSDT.P"), ("oanda", "GBPUSD"), ("deribit", name)]
            .iter()
            .map(|(v, s)| ((*v).to_string(), (*s).to_string()))
            .collect();
    let kept = KeptRows::of(&rows, &pairs);
    assert!(kept.row("deribit", name).is_some(), "the option's row is held");
    let series = pairs.iter().map(|(v, s)| ProfileDataSeries::new(v, s)).collect::<Vec<_>>();
    let none = vike_model::Costs {
        commission: vike_model::Commission::None,
        commission_set: false,
        slippage: None,
        slippage_set: false,
    };

    let perp = kept.row("bybit", "BTCUSDT.P").expect("the perpetual's row");
    let perp = vike_venues::commission_schedule_for_row(perp);
    assert_eq!(kept.commissions(&none, &series), [("BTCUSDT.P".to_string(), perp)]);
    let words: Vec<String> =
        kept.commission_warnings(&none, &series, None).into_iter().map(|w| w.words).collect();
    assert_eq!(words.len(), 2, "{words:?}");
    assert!(words[0].starts_with("no kept instrument row for ETHUSDT.P on bybit, so"), "{words:?}");
    assert!(!words[0].contains("GBPUSD"), "oanda's table is free: {words:?}");
    assert!(words[1].starts_with(&format!("{name} on deribit: an option")), "{words:?}");

    let zero = vike_model::Costs {
        commission: vike_model::Commission::Counted {
            amount: 0.0,
            unit: vike_model::CommissionUnit::Percent,
        },
        commission_set: true,
        ..none.clone()
    };
    assert!(kept.commissions(&zero, &series).is_empty(), "a stated zero reads no row");
    assert!(
        kept.commission_warnings(&zero, &series, None).is_empty(),
        "a stated commission says nothing"
    );
    let unlisted = KeptRows::default();
    assert!(unlisted.commissions(&none, &series).is_empty(), "no list served: no row");
    assert!(
        unlisted.commission_warnings(&none, &series, None).is_empty(),
        "no list served: nothing said"
    );
}

/// **The currency a table row names for its money amount, read once against the ledger and the quote**
/// ([`KeptRows::commissions_in_account_currency`], the owner's word of 2026-12-27, «usd»): ibkr's FX row names the
/// dollar (its minimum of 2.00), no other row of these names one.
///
/// - (а) the LEDGER's currency: the slot is listed, a yen pair's (which every engine then writes in quote money at
///   each rate) and a dollar pair's alike, whether the key is absent or states `USD`;
/// - (б) the QUOTE's currency on another ledger (`EURUSD` on a euro ledger): left out, quote money as before;
/// - (в) neither (`USDJPY` on a euro ledger): the run is refused, the words naming the pair it lacks and the way out.
///
/// A run that states its own commission, an explicit zero too, reads no row's currency and is never refused here.
#[test]
fn a_table_rows_money_amount_is_read_against_the_ledger_and_the_quote_once() {
    let fx = || Contract::Fx(ContractFx::default());
    let mut rows = lists();
    rows.extend(vike_catalog::spelled(vec![
        Instrument::new(Venue::Ibkr, "USD.JPY.IDEALPRO", "USD", "JPY", fx()),
        Instrument::new(Venue::Ibkr, "EUR.IDEALPRO.USD", "EUR", "USD", fx()),
    ]));
    let pairs: Vec<(String, String)> =
        [("ibkr", "USDJPY"), ("bybit", "BTCUSDT.P"), ("ibkr", "EURUSD"), ("oanda", "EURUSD")]
            .iter()
            .map(|(v, s)| ((*v).to_string(), (*s).to_string()))
            .collect();
    let kept = KeptRows::of(&rows, &pairs);
    let series = pairs.iter().map(|(v, s)| ProfileDataSeries::new(v, s)).collect::<Vec<_>>();
    let costs = |commission, commission_set| vike_model::Costs {
        commission,
        commission_set,
        slippage: None,
        slippage_set: false,
    };
    let none = costs(vike_model::Commission::None, false);
    assert_eq!(kept.commissions(&none, &series).len(), 3, "oanda's table is free");

    // (а) the ledger's currency
    for ledger in [None, Some("USD"), Some("usd")] {
        assert_eq!(
            kept.commissions_in_account_currency(&none, &series, ledger),
            Ok(vec!["USDJPY".to_string(), "EURUSD".to_string()]),
            "{ledger:?}"
        );
    }
    // (б) the quote's currency, on another ledger
    let dollar_pair = [ProfileDataSeries::new("ibkr", "EURUSD")];
    assert_eq!(kept.commissions_in_account_currency(&none, &dollar_pair, Some("EUR")), Ok(vec![]));
    // (в) neither
    let refused = kept
        .commissions_in_account_currency(&none, &series, Some("EUR"))
        .expect_err("no rate of the run books a dollar amount on a euro ledger of a yen pair");
    assert_eq!(
        refused,
        HarnessError::from(RefusalBacktestProfile::CommissionCurrencyNeedsRate {
            symbol: "USDJPY".into(),
            venue: "ibkr".into(),
            currency: "USD".into(),
            ledger: "EUR".into(),
            quote: "JPY".into(),
        })
    );
    let words = refused.to_string();
    for part in ["USDJPY on ibkr", "account.conversion.USD", "commission = { percent = <amount> }"]
    {
        assert!(words.contains(part), "{part}: {words}");
    }

    // a run that states its own commission reads no row's currency
    let percent = costs(vike_model::Commission::percent(0.1), true);
    let zero = costs(vike_model::Commission::percent(0.0), true);
    for stated in [&percent, &zero] {
        for ledger in [None, Some("EUR")] {
            assert_eq!(
                kept.commissions_in_account_currency(stated, &series, ledger),
                Ok(vec![]),
                "{stated:?} on {ledger:?}"
            );
        }
    }
    assert_eq!(
        KeptRows::default().commissions_in_account_currency(&none, &series, Some("EUR")),
        Ok(vec![]),
        "no list served: no row"
    );
}
