//! A provider's MARKET over the real wire: a real `HistoryStoreDataFusion` holding tardis' `binance` and `coinbase`
//! leaves of one symbol beside the leaf that names no market, served on loopback and read through
//! `HistoryStoreDatahub::in_market` (`vike_data::HistoryStore::in_market`, `FEATURE_MARKET_READS`).
#![cfg(feature = "datafusion-serve")]

use std::sync::Arc;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::interval::TimeUnit;

use tempfile::TempDir;
use vike_data::{HistoryStore, SeriesId, TimestampRange};
use vike_datahub::test_support::spawn_server;
use vike_datahub_client::HistoryStoreDatahub;
use vike_datahub_client::proto::FEATURE_MARKET_READS;
use vike_marketdata::test_support::{flat_bar_unit_volume, trade};
use vike_model::{DataProvider, Exchange, Market, SeriesOrigin, StoreKindId, Venue};
use vike_store::HistoryStoreDataFusion;

const PROVIDER: SeriesOrigin = SeriesOrigin::Data(DataProvider::Tardis);
const SYMBOL: &str = "BTCUSDT";
const BINANCE: Market = Market::Venue(Venue::Binance);
const COINBASE: Market = Market::Exchange(Exchange::Coinbase);

/// The market-less leaf's bar at 100, binance's at 200 and coinbase's at 300, and one trade in each; served.
fn served() -> (TempDir, std::net::SocketAddr) {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
    for (handle, price) in [(store.in_market(BINANCE), 200.0), (store.in_market(COINBASE), 300.0)] {
        let bar = flat_bar_unit_volume(0, price);
        handle
            .append_bars(
                PROVIDER,
                SYMBOL,
                BarInterval::Time { count: 1, unit: TimeUnit::Minute },
                &[bar],
                None,
            )
            .unwrap();
        handle.append_trades(PROVIDER, SYMBOL, &[trade(1_000, price, 1.0, false)], None).unwrap();
    }
    store
        .append_bars(
            PROVIDER,
            SYMBOL,
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &[flat_bar_unit_volume(0, 100.0)],
            None,
        )
        .unwrap();
    store.append_trades(PROVIDER, SYMBOL, &[trade(1_000, 100.0, 1.0, false)], None).unwrap();
    (dir, spawn_server(Arc::new(store)))
}

/// **Each handle reads its own leaf and nothing else**: the plain handle the series that names no market, a market's
/// handle that market's bars and trades (as columns, the backtest's read), never another's and never the market-less
/// one's; a series id carries its market across the wire for the facts.
#[test]
fn a_market_handle_reads_its_own_leaf_over_the_wire() {
    let (_dir, addr) = served();
    let remote = HistoryStoreDatahub::new(addr.to_string());
    assert!(remote.dialled_features().unwrap().iter().any(|f| f == FEATURE_MARKET_READS));
    let all = TimestampRange::all();
    let closes = |store: &dyn HistoryStore| -> Vec<f64> {
        store
            .load_bars(
                PROVIDER,
                SYMBOL,
                BarInterval::Time { count: 1, unit: TimeUnit::Minute },
                all,
            )
            .unwrap()
            .iter()
            .map(|b| b.close)
            .collect()
    };
    let prints = |store: &dyn HistoryStore| -> Vec<f64> {
        store.scan_trades(PROVIDER, SYMBOL, all).unwrap().iter().map(|t| t.price).collect()
    };
    assert_eq!(closes(&remote), [100.0]);
    assert_eq!(prints(&remote), [100.0]);
    let binance = remote.in_market(BINANCE).unwrap();
    assert_eq!(closes(&*binance), [200.0]);
    assert_eq!(prints(&*binance), [200.0]);
    let coinbase = remote.in_market(COINBASE).unwrap();
    assert_eq!(closes(&*coinbase), [300.0]);
    let xnas = remote.in_market(Market::from_word("XNAS").unwrap()).unwrap();
    assert!(closes(&*xnas).is_empty(), "no fallback to another leaf");

    let id = SeriesId::of_words(StoreKindId::Bar, PROVIDER.word(), SYMBOL, Some("1m"))
        .expect("a series' words");
    assert_eq!(remote.series_facts(&id.clone().in_market(BINANCE)).unwrap().0.rows, 1);
    assert_eq!(remote.series_facts(&id).unwrap().0.rows, 1);
    // The plain handle reads on after the market's leases went back to the shared pool.
    assert_eq!(closes(&remote), [100.0]);
}

/// **A market's handle refuses every verb that names no market, before anything is sent**, rather than answering
/// from the series that names none.
#[test]
fn a_market_handle_refuses_a_verb_that_names_no_market() {
    let (_dir, addr) = served();
    let remote = HistoryStoreDatahub::new(addr.to_string());
    let binance = remote.in_market(BINANCE).unwrap();
    let refused = binance.list_series().unwrap_err().to_string();
    assert!(refused.contains("datahub.market_reads.other_verb"), "{refused}");
    assert!(binance.properties_as_of(PROVIDER, SYMBOL, 0).is_err());
}
