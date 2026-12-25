//! The `market=` path segment (`HistoryStoreDataFusion::in_market`): where a provider's series trades.

use vike_data::refusals::RefusalDataId;
use vike_data::{HistoryStore, SeriesId, TimestampRange};
use vike_model::{Exchange, Market, StoreKindId, Venue};
use vike_store::HistoryStoreDataFusion;

use crate::common::{DAY, tt};
use vike_model::DataProvider;
use vike_model::SeriesOrigin;

const BINANCE: Market = Market::Venue(Venue::Binance);
const COINBASE: Market = Market::Exchange(Exchange::Coinbase);

/// Two markets of one provider and the leaf that names none are three series: each read answers its
/// own rows and nothing else (no fallback either way), one commit key is spent per leaf, and the walk
/// lists all three while `inventory` keeps to the market-less one.
#[test]
fn a_market_is_its_own_leaf_and_no_read_borrows_another() {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
    let (binance, coinbase) = (store.in_market(BINANCE), store.in_market(COINBASE));
    let key = Some("tardis:x:trades:BTCUSDT:1970-01-01");
    assert_eq!(
        store
            .append_trades(
                SeriesOrigin::Data(DataProvider::Tardis),
                "BTCUSDT",
                &[tt(1, 1.0, 1.0)],
                key
            )
            .unwrap(),
        1
    );
    assert_eq!(
        binance
            .append_trades(
                SeriesOrigin::Data(DataProvider::Tardis),
                "BTCUSDT",
                &[tt(2, 2.0, 1.0)],
                key
            )
            .unwrap(),
        1
    );
    let both = [tt(3, 3.0, 1.0), tt(4, 4.0, 1.0)];
    assert_eq!(
        coinbase
            .append_trades(SeriesOrigin::Data(DataProvider::Tardis), "BTCUSDT", &both, key)
            .unwrap(),
        2
    );
    assert_eq!(
        coinbase
            .append_trades(SeriesOrigin::Data(DataProvider::Tardis), "BTCUSDT", &both, key)
            .unwrap(),
        0,
        "key spent"
    );

    let prices = |s: &HistoryStoreDataFusion| -> Vec<f64> {
        let rows = s
            .scan_trades(
                SeriesOrigin::Data(DataProvider::Tardis),
                "BTCUSDT",
                TimestampRange::of(0, DAY),
            )
            .unwrap();
        rows.iter().map(|t| t.price).collect()
    };
    assert_eq!(prices(&store), [1.0], "the market-less leaf, byte-identical to before markets");
    assert_eq!(prices(&binance), [2.0]);
    assert_eq!(prices(&coinbase), [3.0, 4.0]);
    assert!(prices(&store.in_market(Market::from_word("XNAS").unwrap())).is_empty(), "no fallback");

    let plain = SeriesId::per_symbol(
        StoreKindId::Trade,
        SeriesOrigin::Data(DataProvider::Tardis),
        "BTCUSDT",
        None,
    );
    let mut listed = store.list_series().unwrap();
    listed.sort();
    let mut want =
        vec![plain.clone(), plain.clone().in_market(BINANCE), plain.clone().in_market(COINBASE)];
    want.sort();
    assert_eq!(listed, want, "the walk finds every leaf, each with its market off disk");
    let served: Vec<SeriesId> = store.inventory().unwrap().into_iter().map(|(id, _)| id).collect();
    assert_eq!(served, [plain], "a read naming no market reads the market-less leaf alone");
    // Every id-taking verb answers for the id's own market, whichever handle it is asked through.
    for id in &want {
        let rows = if id.market == Some(COINBASE) { 2 } else { 1 };
        assert_eq!(binance.series_coverage(id).unwrap().rows, rows, "{id:?}");
    }
}

/// The write door: a market handle writes only under a provider that is no venue. A venue's own data
/// (`binance`, whose market is itself) is refused, typed, before anything is written; a word that is no
/// provider (`index`) is refused before that, at the text door (`vike_data::series_origin`), since no
/// origin spells it. A handle with no market writes either, as always.
#[test]
fn a_market_is_refused_under_a_venue_or_under_no_provider() {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
    let market = store.in_market(COINBASE);
    for venue in [Venue::Binance, Venue::User].map(SeriesOrigin::venue) {
        let refused = market.append_trades(venue, "BTCUSD", &[tt(1, 1.0, 1.0)], None).unwrap_err();
        let shown = refused.to_string();
        assert!(shown.contains(RefusalDataId::MarketOfNoProvider.word()), "{venue}: {shown}");
        assert!(shown.contains("market=coinbase"), "{shown}");
    }
    let no_provider = vike_data::series_origin(StoreKindId::Trade, "index").unwrap_err();
    assert_eq!(no_provider.id(), RefusalDataId::SeriesUnaddressable, "{}", no_provider.rendered());
    assert!(store.list_series().unwrap().is_empty(), "nothing was written");
    for provider in [DataProvider::Tardis, DataProvider::Databento, DataProvider::Yahoo] {
        let provider = SeriesOrigin::Data(provider);
        assert_eq!(market.append_trades(provider, "BTCUSD", &[tt(1, 1.0, 1.0)], None).unwrap(), 1);
    }
    assert_eq!(
        store
            .append_trades(SeriesOrigin::venue(Venue::Binance), "BTCUSDT", &[tt(1, 1.0, 1.0)], None)
            .unwrap(),
        1
    );
}
