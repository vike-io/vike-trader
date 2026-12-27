//! The pair a run picks on its symbol's own venue for a foreign fiat quote no row names (decision 0243, amended
//! 2026-12-21) is in the run's ADDRESS and a search's witness exactly as a row's pair is, so an import under it is
//! not hidden by a stored result.

use super::super::persist::data_witness;
use super::*;
use vike_data::HistoryStore;
use vike_marketdata::Bar;
use vike_marketdata::interval::{BarInterval, TimeUnit};
use vike_model::{SeriesOrigin, Venue};

const HOUR: i64 = 3_600_000;
/// A UTC midnight.
const S: i64 = 19_675 * 86_400_000;

/// A dollar-ledger EURJPY 1h run on oanda over one day; `account` goes inside `[account]`.
fn eurjpy(account: &str) -> ProfileBacktest {
    ProfileBacktest::from_toml_str(&format!(
        "[data]\nvenue = \"oanda\"\nsymbols = [\"EURJPY\"]\nkind = \"bar\"\ninterval = \"1h\"\n\
         from = \"{S}\"\nto = \"{}\"\n\n[account]\ninitial_capital = 100000.0\nmargin_mode = \"Cross\"\n\
         {account}\n\n[strategy]\nfile = \"trend/sma_cross.rs\"\n",
        S + 24 * HOUR - 1
    ))
    .unwrap()
}

#[test]
fn a_picked_pair_is_recorded_in_the_address_as_a_named_one_is() {
    let tmp = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(tmp.path()).unwrap();
    let hourly = |px: f64| -> Vec<Bar> {
        (-1..24).map(|h| Bar::ohlcv(S + h * HOUR, px, px, px, px, 1.0)).collect()
    };
    let hour = BarInterval::Time { count: 1, unit: TimeUnit::Hour };
    let oanda = SeriesOrigin::venue(Venue::Oanda);
    store.append_bars(oanda, "EURJPY", hour, &hourly(160.0), None).unwrap();
    store.append_bars(oanda, "USDJPY", hour, &hourly(150.0), None).unwrap();

    let picked = collect_data_fingerprint(&store, &eurjpy(""), "test store").unwrap();
    let recorded: Vec<(&str, &str, bool)> = picked
        .conversions
        .iter()
        .map(|c| (c.quote_currency.as_str(), c.read.as_str(), c.series.coverage.is_some()))
        .collect();
    assert_eq!(recorded, vec![("JPY", "oanda:USDJPY:1h", true)]);
    let witness = data_witness(&picked);
    assert!(witness.contains("conversion \"JPY\" \"oanda:USDJPY:1h\" commits "), "{witness}");

    // A row naming the same series is recorded with the same bytes.
    let named = eurjpy("conversion = { JPY = \"oanda:USDJPY:1h\" }");
    let stated = collect_data_fingerprint(&store, &named, "test store").unwrap();
    assert_eq!(stated.conversions, picked.conversions);
}
