//! The plan over its own kinds and venues (`planned_scope`, `HistoryStore::inventory_of`) IS the plan over the whole
//! inventory, for every profile shape, over one seeded store that also holds series of other kinds and venues.

use std::sync::Mutex;

use vike_marketdata::interval::{BarInterval, TimeUnit};
use vike_marketdata::test_support::{flat_bar_unit_volume, quote, trade};
use vike_marketdata::{Bar, PerpMetric, TickQuote};
use vike_model::{SymbolProperties, Venue};
use vike_store::HistoryStoreDataFusion;

use super::*;

const T0: i64 = 1_700_006_400_000;
const HOUR: i64 = 3_600_000;
const DAY: i64 = 86_400_000;

fn venue(v: Venue) -> SeriesOrigin {
    SeriesOrigin::venue(v)
}

/// `n` hourly bars from `from`.
fn hours(from: i64, n: i64) -> Vec<Bar> {
    (0..n).map(|i| flat_bar_unit_volume(from + i * HOUR, 100.0)).collect()
}

/// Every series a shape below reads, and series of kinds and venues none of them reads: polymarket's properties
/// tape (the CI box's 18.4k), binance's quotes, bybit's bars.
fn seeded() -> (tempfile::TempDir, HistoryStoreDataFusion) {
    let dir = tempfile::tempdir().expect("a scratch store");
    let store = HistoryStoreDataFusion::open(dir.path()).expect("open");
    let hour = BarInterval::Time { count: 1, unit: TimeUnit::Hour };
    let day = BarInterval::Time { count: 1, unit: TimeUnit::Day };
    let (binance, polymarket) = (venue(Venue::Binance), venue(Venue::Polymarket));
    for symbol in ["BTCUSDT", "ETHUSDT"] {
        store.append_bars(binance, symbol, hour, &hours(T0, 48), None).expect("bars");
    }
    store.append_bars(venue(Venue::Hyperliquid), "ETH", hour, &hours(T0, 48), None).expect("input");
    let days: Vec<Bar> = (-1..2).map(|d| flat_bar_unit_volume(T0 + d * DAY, 1.0)).collect();
    store.append_bars(venue(Venue::Okx), "USDT-USD", day, &days, None).expect("a rate");
    let rate = PerpMetric { ts: T0, funding_rate: Some(0.0001), ..PerpMetric::default() };
    store.append_perp_metrics(binance, "BTCUSDT", &[rate], None).expect("funding");
    let grid = [(T0, SymbolProperties::default())];
    store.append_symbol_properties(binance, "BTCUSDT", &grid, None).expect("a grid");
    store.append_symbol_properties(polymarket, "0xTOK", &grid, None).expect("a token's grid");
    let tok = |ts| TickQuote { symbol: "0xTOK".into(), ..quote(ts, 0.4, 0.6) };
    store
        .append_quotes_grouped("polymarket", "g1", &[tok(T0), tok(T0 + HOUR)], None)
        .expect("a group");
    store.append_trades(polymarket, "0xTOK", &[trade(T0, 0.5, 1.0, false)], None).expect("trades");
    // What no shape reads.
    for token in ["0xA", "0xB", "0xC"] {
        store.append_symbol_properties(polymarket, token, &grid, None).expect("noise");
    }
    store.append_quotes(binance, "BTCUSDT", &[quote(T0, 1.0, 2.0)], None).expect("noise");
    store.append_bars(venue(Venue::Bybit), "BTCUSDT", hour, &hours(T0, 4), None).expect("noise");
    (dir, store)
}

/// The seeded store with every scope the plan asks recorded: answered over that scope (`whole: false`), or with the
/// WHOLE inventory (`whole: true`), what the plan read before it asked a scope.
struct Asked<'s> {
    inner: &'s HistoryStoreDataFusion,
    whole: bool,
    asked: Mutex<Vec<(Vec<StoreKindId>, Vec<SeriesOrigin>)>>,
}

impl HistoryStore for Asked<'_> {
    fn inventory(&self) -> Result<Vec<(SeriesId, SeriesCoverage)>, vike_data::HistoryStoreError> {
        HistoryStore::inventory(self.inner)
    }
    fn inventory_of(
        &self,
        kinds: &[StoreKindId],
        venues: &[SeriesOrigin],
    ) -> Result<Vec<(SeriesId, SeriesCoverage)>, vike_data::HistoryStoreError> {
        self.asked.lock().expect("the asks").push((kinds.to_vec(), venues.to_vec()));
        if self.whole {
            HistoryStore::inventory(self.inner)
        } else {
            HistoryStore::inventory_of(self.inner, kinds, venues)
        }
    }
    fn series_gaps(&self, id: &SeriesId) -> Result<Vec<(i64, i64)>, vike_data::HistoryStoreError> {
        HistoryStore::series_gaps(self.inner, id)
    }
    fn series_facts(
        &self,
        id: &SeriesId,
    ) -> Result<(SeriesCoverage, Vec<String>), vike_data::HistoryStoreError> {
        HistoryStore::series_facts(self.inner, id)
    }
    vike_data::hist_store_stubs!(inert: all);
}

/// A profile: `data` is the `[data]` table's body, `rest` every table after it.
fn profile(data: &str, rest: &str) -> ProfileBacktest {
    let text = format!(
        "[data]\nfrom = \"{T0}\"\nto = \"{}\"\n{data}\n\n[account]\ninitial_capital = 1000.0\n{rest}\n",
        T0 + 47 * HOUR
    );
    ProfileBacktest::from_toml_str(&text).unwrap_or_else(|e| panic!("{e}\n{text}"))
}

const STRATEGY: &str = "[strategy]\nfile = \"trend/buy_hold.rs\"\n";
const BAR: &str = "venue = \"binance\"\nsymbols = [\"BTCUSDT\"]\nkind = \"bar\"\ninterval = \"1h\"";

/// The plan both ways and the scope each asked, sorted by word.
fn both_ways(
    store: &HistoryStoreDataFusion,
    profile: &ProfileBacktest,
    inputs: &[DataPlanInput],
) -> (DataPlan, DataPlan, Vec<String>, Vec<String>) {
    let ask = |whole| Asked { inner: store, whole, asked: Mutex::new(Vec::new()) };
    let (scoped, whole) = (ask(false), ask(true));
    let plan_over =
        |s: &Asked<'_>| plan_data(profile, inputs, s, "test store", None).expect("a plan");
    let (by_scope, by_whole) = (plan_over(&scoped), plan_over(&whole));
    let asked = scoped.asked.into_inner().expect("the asks");
    assert_eq!(asked, whole.asked.into_inner().expect("the asks"), "one scope both ways");
    assert_eq!(asked.len(), 1, "one inventory read a plan");
    let (kinds, venues) = &asked[0];
    let mut kinds: Vec<String> = kinds.iter().map(|k| k.word().to_string()).collect();
    let mut venues: Vec<String> = venues.iter().map(|v| v.word().to_string()).collect();
    kinds.sort();
    venues.sort();
    (by_scope, by_whole, kinds, venues)
}

/// One profile shape: its name, its profile and inputs, and the kinds and venues its plan asks.
type Shape<'a> = (&'a str, ProfileBacktest, Vec<DataPlanInput>, Vec<&'a str>, Vec<&'a str>);

/// ⚠ **The plan is IDENTICAL however much of the store the inventory reads**, shape by shape, and each shape asks
/// exactly its own kinds and venues (what `planned_scope`'s doc argues).
#[test]
fn the_plan_over_its_scope_is_the_plan_over_the_whole_inventory() {
    let (_dir, store) = seeded();
    let input = DataPlanInput {
        name: "eth".to_string(),
        id: SeriesId::of_words(StoreKindId::Bar, "hyperliquid", "ETH", Some("1h")).expect("an id"),
        interval_ms: HOUR,
        of_symbol: None,
    };
    let mounts = "[[mounts]]\nsymbols = [\"ETHUSDT\"]\n[mounts.strategy]\nfile = \"test/eth.rhai\"\n\n\
                  [[mounts]]\nsymbols = [\"BTCUSDT\"]\n[mounts.strategy]\nfile = \"test/btc.rhai\"\n";
    let shapes: Vec<Shape<'_>> = vec![
        (
            // A snapping run's grid is its kept rows', which the plan never asks the store for (decision 0337).
            "a bar run, its funding and its grid",
            profile(
                BAR,
                &format!(
                    "[run]\nattach_funding = true\n[exchange]\nsnap_to_properties = true\n{STRATEGY}"
                ),
            ),
            Vec::new(),
            vec!["bar", "perp_metrics"],
            vec!["binance"],
        ),
        (
            "a universe run with a member the store lacks",
            profile(
                "venue = \"binance\"\nsymbols = [\"BTCUSDT\", \"NEWCOIN\"]\nkind = \"bar\"\n\
                 interval = \"1h\"\nuniverse = \"covered\"",
                STRATEGY,
            ),
            Vec::new(),
            vec!["bar"],
            vec!["binance"],
        ),
        (
            "a run with an input",
            profile(BAR, STRATEGY),
            vec![input],
            vec!["bar"],
            vec!["binance", "hyperliquid"],
        ),
        (
            "a run with a conversion pair",
            profile(BAR, &format!("conversion = {{ USDT = \"okx:USDT-USD:1d\" }}\n{STRATEGY}")),
            Vec::new(),
            vec!["bar"],
            vec!["binance", "okx"],
        ),
        (
            "a tick run over a grouped tape",
            profile(
                "venue = \"polymarket\"\nsymbols = [\"0xTOK\"]\nkind = \"tick\"",
                &format!("[exchange]\nsnap_to_properties = true\n{STRATEGY}"),
            ),
            Vec::new(),
            vec!["book", "quote", "trade"],
            vec!["polymarket"],
        ),
        (
            "a [[mounts]] portfolio",
            profile(
                "venue = \"binance\"\nsymbols = [\"BTCUSDT\", \"ETHUSDT\"]\nkind = \"bar\"\ninterval = \"1h\"",
                mounts,
            ),
            Vec::new(),
            vec!["bar"],
            vec!["binance"],
        ),
    ];
    for (shape, profile, inputs, want_kinds, want_venues) in shapes {
        let (by_scope, by_whole, kinds, venues) = both_ways(&store, &profile, &inputs);
        assert_eq!(by_scope, by_whole, "{shape}");
        assert_eq!(kinds, want_kinds, "{shape}: the kinds asked");
        assert_eq!(venues, want_venues, "{shape}: the venues asked");
        assert!(
            by_scope.enumerable && by_scope.series.iter().any(|s| s.held()),
            "{shape}: {by_scope:?}"
        );
    }
}

/// The grouped half of a tick plan comes off the scope's own walk: the group under `kind=quote/venue=polymarket` is
/// planned, and nothing of the kinds and venues the scope leaves out is.
#[test]
fn a_tick_plan_over_its_scope_still_plans_its_venues_group() {
    let (_dir, store) = seeded();
    let p = profile("venue = \"polymarket\"\nsymbols = [\"0xTOK\"]\nkind = \"tick\"", STRATEGY);
    let (plan, _, _, _) = both_ways(&store, &p, &[]);
    let group = SeriesId::grouped(StoreKindId::Quote, venue(Venue::Polymarket), "g1");
    assert!(plan.series.iter().any(|s| s.id == group && s.held()), "{plan:?}");
    assert!(plan.series.iter().all(|s| s.id.venue == venue(Venue::Polymarket)), "{plan:?}");
}
