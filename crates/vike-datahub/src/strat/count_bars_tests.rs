//! The seed's cut with no socket: for EVERY cut of a stored tape (after each row, so every count of a millisecond's
//! trades on either side of it), the fold `seed` builds, continued with the rows after the cut, makes the law's bars
//! over the whole tape. The lane over a real socket is `crates/vike-datahub/tests/default_build/count_bars.rs`.

use vike_store::{RecorderConfig, RecorderSink};

use super::*;

const VENUE: &str = "bybit";
/// [`VENUE`] as a `HistoryStore` verb takes it.
const ORIGIN: SeriesOrigin = SeriesOrigin::venue(Venue::Bybit);
const SYMBOL: &str = "BTCUSDT.P";

/// Trade `i`: three to a millisecond, prices and sizes that vary.
fn trade(i: i64) -> TickTrade {
    TickTrade {
        timestamp: 1_790_000_000_000 + i / 3,
        local_timestamp: 0,
        price: 100.0 + (i % 17) as f64 * 0.5,
        size: 1.0 + (i % 5) as f64,
        is_buyer_maker: i % 2 == 0,
        symbol: Default::default(),
    }
}

#[test]
fn every_cut_of_a_stored_tape_seeds_a_fold_that_continues_into_the_law() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = Arc::new(HistoryStoreDataFusion::open(dir.path()).expect("store"));
    let config = RecorderConfig { max_rows: 16, ..RecorderConfig::default() };
    let (sink, handle) = RecorderSink::spawn(Arc::clone(&store), config).expect("recorder");
    let key = InstrumentKey::new(Venue::Bybit, SYMBOL);
    for i in 0..100 {
        sink.trade(key, trade(i));
    }
    handle.shutdown();
    let rows = store.scan_trades(ORIGIN, SYMBOL, TimestampRange::all()).expect("stored");
    assert_eq!(rows.len(), 100);
    let origin = store.trade_origin(VENUE, SYMBOL).expect("read").expect("a live origin");
    let (all_bars, all_closes) = TradeCountFold::from_trades(&rows, 5, 0);
    for cut_after in 1..=rows.len() {
        // The cut's newest millisecond is the last row's before it, and that millisecond's rows up to it are before it;
        // the rest of that millisecond is stored after them, as the writer stores what it takes after a cut.
        let newest = rows[cut_after - 1].timestamp;
        let at_newest = rows[..cut_after].iter().filter(|t| t.timestamp == newest).count();
        let (mut law, kept) =
            seed(&store, ORIGIN, SYMBOL, 5, origin, (newest, at_newest)).expect("seeded");
        let (mut bars, mut closes): (Vec<Bar>, Vec<i64>) = kept.into_iter().unzip();
        for t in &rows[cut_after..] {
            if let Some((bar, close)) = law.push(t) {
                bars.push(bar);
                closes.push(close);
            }
        }
        assert_eq!(bars, all_bars, "a cut after row {cut_after}");
        assert_eq!(closes, all_closes, "a cut after row {cut_after}");
    }
}
