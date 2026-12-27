//! A connection's store behind its rule: a closed kind and a closed provider refused by name (never answered empty),
//! an open read answered, a provider's market still the provider's, a listing leaving out what is closed, and an open
//! rule wrapping nothing.

use std::sync::Arc;

use vike_data::{HistoryStore, HistoryStoreError, HistoryStoreMemory, TimestampRange};
use vike_marketdata::interval::{BarInterval, TimeUnit};
use vike_model::{
    DataProvider, DataRule, Market, RefusalDataRule, RefusalDataRuleId, SeriesOrigin, StoreKindId,
    Venue,
};

use super::under;

fn day() -> BarInterval {
    BarInterval::Time { count: 1, unit: TimeUnit::Day }
}

fn all_time() -> TimestampRange {
    TimestampRange::of(0, i64::MAX)
}

/// A store of three daily bars under binance and three under alpaca.
fn seeded() -> Arc<dyn HistoryStore + Send + Sync> {
    let store = HistoryStoreMemory::new();
    let bars = vike_studio_core::test_support::walk::random_walk_bars(3, 86_400_000, Some("X"));
    for venue in [Venue::Binance, Venue::Alpaca] {
        store.append_bars(SeriesOrigin::venue(venue), "X", day(), &bars, None).expect("seed");
    }
    Arc::new(store)
}

fn rule(row: &str) -> DataRule {
    DataRule::parse(row).expect("a rule")
}

/// The rule's refusal a read reached the reader with: typed, by its id (`HistoryStoreError::Rule`).
fn refused(answer: Result<impl std::fmt::Debug, HistoryStoreError>) -> RefusalDataRuleId {
    match answer {
        Err(HistoryStoreError::Rule(refusal)) => refusal.id(),
        other => panic!("expected the rule's refusal, got {other:?}"),
    }
}

/// The account's own rows are closed by kind, whatever venue keeps them (the plan's (п): a study's fills and orders).
#[test]
fn a_closed_kind_is_refused_by_name() {
    let store = under(seeded(), &rule("exec_fill,exec_order,equity"));
    let binance = SeriesOrigin::venue(Venue::Binance);
    let closed = RefusalDataRuleId::KindClosed;
    assert_eq!(refused(store.scan_execution_fills_head(binance, "X", all_time(), 10)), closed);
    assert_eq!(refused(store.scan_exec_orders(binance, "X")), closed);
    assert_eq!(refused(store.scan_equity(binance, "X", all_time())), closed);
    assert_eq!(refused(store.execution_series(None, None, all_time())), closed);
    assert_eq!(store.load_bars(binance, "X", day(), all_time()).expect("bars are open").len(), 3);
}

/// A closed provider's bars are refused, through every bar door (the decoded read, the encoded one and its day
/// stamps), while an open provider's are answered.
#[test]
fn a_closed_providers_reads_are_refused_and_an_open_ones_answered() {
    let store = under(seeded(), &rule("alpaca"));
    let alpaca = SeriesOrigin::venue(Venue::Alpaca);
    let Err(HistoryStoreError::Rule(refusal)) = store.load_bars(alpaca, "X", day(), all_time())
    else {
        panic!("alpaca's bars are closed");
    };
    let provider = DataProvider::Venue(Venue::Alpaca);
    assert_eq!(refusal, RefusalDataRule::ProviderClosed { provider, kind: StoreKindId::Bar });
    let columns = store.read_columns(StoreKindId::Bar, alpaca, None, "X", Some(day()), all_time());
    assert!(matches!(columns, Some(Err(HistoryStoreError::Rule(_)))), "{columns:?}");
    let days = store.series_days(StoreKindId::Bar, alpaca, None, "X", Some(day()), all_time());
    assert_eq!(refused(days), RefusalDataRuleId::ProviderClosed);
    let binance = SeriesOrigin::venue(Venue::Binance);
    assert_eq!(store.load_bars(binance, "X", day(), all_time()).expect("open").len(), 3);
}

/// A store that serves every market as itself, answering nothing.
struct Marketed;

impl HistoryStore for Marketed {
    fn in_market(
        &self,
        _: Market,
    ) -> Result<Box<dyn HistoryStore + Send + Sync + '_>, HistoryStoreError> {
        Ok(Box::new(Marketed))
    }
    vike_data::hist_store_stubs!(inert: all);
}

/// A provider's market is still the provider's data: the handle `in_market` answers reads under the same rule.
#[test]
fn a_market_of_a_closed_provider_is_still_closed() {
    let store = under(Arc::new(Marketed), &rule("tardis"));
    let market = store.in_market(Market::Venue(Venue::Binance)).expect("a market handle");
    let tardis = SeriesOrigin::Data(DataProvider::Tardis);
    assert_eq!(
        refused(market.scan_trades(tardis, "BTCUSDT", all_time())),
        RefusalDataRuleId::ProviderClosed
    );
    let binance = SeriesOrigin::venue(Venue::Binance);
    assert!(market.scan_trades(binance, "BTCUSDT", all_time()).expect("open").is_empty());
}

/// No row closes nothing: an open rule hands the store back as it is, with no wrapper in front.
#[test]
fn an_open_rule_wraps_nothing() {
    let store = seeded();
    assert!(Arc::ptr_eq(&under(Arc::clone(&store), &DataRule::default()), &store));
}

/// The providers of a listing's series, in order.
fn providers(ids: impl IntoIterator<Item = vike_data::SeriesId>) -> Vec<&'static str> {
    ids.into_iter().map(|id| id.venue.word()).collect()
}

/// **A listing names only what the rule admits** (the owner's question of 2026-12-14): the series list and the
/// inventory leave alpaca's bars out under a rule closing alpaca, while a read of them is still refused by name; an own
/// install's open rule lists both providers.
#[test]
fn a_listing_leaves_out_a_closed_providers_series() {
    let store = under(seeded(), &rule("alpaca"));
    assert_eq!(providers(store.list_series().expect("listed")), ["binance"]);
    let inventory = store.inventory().expect("listed").into_iter().map(|(id, _)| id);
    assert_eq!(providers(inventory), ["binance"]);
    let alpaca = SeriesOrigin::venue(Venue::Alpaca);
    assert_eq!(
        refused(store.load_bars(alpaca, "X", day(), all_time())),
        RefusalDataRuleId::ProviderClosed
    );

    let open = under(seeded(), &DataRule::default());
    let mut both = providers(open.list_series().expect("listed"));
    both.sort_unstable();
    assert_eq!(both, ["alpaca", "binance"]);
    assert_eq!(open.inventory().expect("listed").len(), 2);
}
