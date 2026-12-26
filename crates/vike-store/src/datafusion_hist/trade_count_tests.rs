//! `count_trades`, `trade_origin` and the ordinal they make, held to the rows `scan_trades` answers.

use vike_data::store::hist::{HistoryStore, TimestampRange};
use vike_data::store::series::SeriesId;
use vike_marketdata::TickTrade;
use vike_model::StoreKindId;

use super::*;
use vike_model::SeriesOrigin;
use vike_model::Venue;

const DAY: i64 = 86_400_000;

fn trade(ts: i64, symbol: &str) -> TickTrade {
    TickTrade {
        timestamp: ts,
        local_timestamp: 0,
        price: 1.0,
        size: 1.0,
        is_buyer_maker: false,
        symbol: symbol.into(),
    }
}

fn store() -> (tempfile::TempDir, HistoryStoreDataFusion) {
    let root = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(root.path()).unwrap();
    (root, store)
}

/// The recorder's key for a flush of BTCUSDT's trades (`crate::live_rec`'s writer spells it so).
fn live_key(first: i64, last: i64, seq: u64) -> String {
    format!("live-bybit-BTCUSDT-trade-{first}-{last}-{seq}")
}

/// Ten trades from `base + 100`, ten ms apart, the last two in one millisecond: one part.
fn day_rows(base: i64) -> Vec<TickTrade> {
    let mut rows: Vec<TickTrade> = (0..9).map(|i| trade(base + 100 + i * 10, "BTCUSDT")).collect();
    rows.push(trade(base + 180, "BTCUSDT"));
    rows
}

fn scanned(store: &HistoryStoreDataFusion, symbol: &str, t0: i64, t1: i64) -> u64 {
    let venue = if symbol == "BTCUSDT" { Venue::Bybit } else { Venue::Polymarket };
    let venue = SeriesOrigin::venue(venue);
    store.scan_trades(venue, symbol, TimestampRange::of(t0, t1 - 1)).unwrap().len() as u64
}

/// Three days, one live-keyed part each.
fn three_days() -> (tempfile::TempDir, HistoryStoreDataFusion) {
    let (root, store) = store();
    for (seq, base) in [0, DAY, 2 * DAY].into_iter().enumerate() {
        let rows = day_rows(base);
        let key = live_key(rows[0].timestamp, rows[9].timestamp, seq as u64);
        store
            .append_trades(SeriesOrigin::venue(Venue::Bybit), "BTCUSDT", &rows, Some(&key))
            .unwrap();
    }
    (root, store)
}

#[test]
fn a_count_is_the_rows_a_scan_answers_over_the_half_open_span() {
    let (_root, store) = three_days();
    let spans = [
        (0, 3 * DAY),               // every part whole
        (DAY, 2 * DAY),             // one part whole
        (100, 101),                 // the first trade alone (the end is exclusive)
        (110, DAY + 150),           // two parts cut
        (DAY + 180, DAY + 181),     // two trades in one millisecond
        (DAY + 181, 2 * DAY + 100), // nothing, then the first trade's ms excluded
        (2 * DAY + 100, 9 * DAY),   // past the last
    ];
    for (t0, t1) in spans {
        let counted = store.count_trades("bybit", "BTCUSDT", t0, t1).unwrap();
        assert_eq!(counted, scanned(&store, "BTCUSDT", t0, t1), "[{t0}, {t1})");
    }
    assert_eq!(store.count_trades("bybit", "BTCUSDT", 0, 3 * DAY).unwrap(), 30);
    assert_eq!(store.count_trades("bybit", "BTCUSDT", DAY, DAY).unwrap(), 0, "an empty span");
    assert_eq!(store.count_trades("bybit", "ETHUSDT", 0, DAY).unwrap(), 0, "no series");
}

/// A part the span holds whole is counted from its index entry and never read: with its file gone the count still
/// answers, while a span that cuts it fails.
#[test]
fn a_whole_part_is_counted_from_the_index_and_never_read() {
    let (_root, store) = three_days();
    let dir = store.ticks_dir(StoreKindId::Trade, "bybit", "BTCUSDT");
    let listed = store.listed(&dir).unwrap();
    let middle = listed.manifest.files().iter().find(|f| f.ts_min >= DAY && f.ts_max < 2 * DAY);
    let middle = middle.expect("the second day's part");
    std::fs::remove_file(part_dir(&dir, middle.date).join(&middle.name)).unwrap();
    assert_eq!(store.count_trades("bybit", "BTCUSDT", 50, 2 * DAY + 150).unwrap(), 10 + 10 + 5);
    assert!(
        store.count_trades("bybit", "BTCUSDT", DAY + 150, 2 * DAY).is_err(),
        "a cut part is read"
    );
}

/// A grouped part holds many symbols: only the asked symbol's rows count, inside the span.
#[test]
fn a_grouped_part_counts_the_asked_symbol_alone() {
    let (_root, store) = store();
    let rows: Vec<TickTrade> =
        (0..12).map(|i| trade(1_000 + i * 10, if i % 3 == 0 { "AAA" } else { "BBB" })).collect();
    store.append_trades_grouped("polymarket", "grp", &rows, Some("grouped")).unwrap();
    for (t0, t1) in [(0, DAY), (1_000, 1_031), (1_010, 1_120)] {
        for symbol in ["AAA", "BBB"] {
            let counted = store.count_trades("polymarket", symbol, t0, t1).unwrap();
            assert_eq!(counted, scanned(&store, symbol, t0, t1), "{symbol} [{t0}, {t1})");
        }
    }
    assert_eq!(store.count_trades("polymarket", "AAA", 0, DAY).unwrap(), 4);
    assert_eq!(
        store.trade_origin("polymarket", "AAA").unwrap(),
        None,
        "a group's keys name no symbol"
    );
}

/// The origin is the earliest live key that sits on a part: an archive key, a keyless append, another series' key
/// and an orphan key (spent with no rows) set nothing.
#[test]
fn the_origin_is_the_first_live_key_on_a_part() {
    let (_root, store) = store();
    assert_eq!(store.trade_origin("bybit", "BTCUSDT").unwrap(), None, "no series");
    store
        .append_trades(
            SeriesOrigin::venue(Venue::Bybit),
            "BTCUSDT",
            &day_rows(0),
            Some("bybit-archive:2026-01-01"),
        )
        .unwrap();
    store
        .append_trades(SeriesOrigin::venue(Venue::Bybit), "BTCUSDT", &day_rows(DAY), None)
        .unwrap();
    assert_eq!(store.trade_origin("bybit", "BTCUSDT").unwrap(), None, "no live key");
    // Two flushes, the later one first.
    let late = day_rows(3 * DAY);
    store
        .append_trades(
            SeriesOrigin::venue(Venue::Bybit),
            "BTCUSDT",
            &late,
            Some(&live_key(late[0].timestamp, late[9].timestamp, 2)),
        )
        .unwrap();
    let early = day_rows(2 * DAY);
    let early_key = live_key(early[0].timestamp, early[9].timestamp, 1);
    store
        .append_trades(SeriesOrigin::venue(Venue::Bybit), "BTCUSDT", &early, Some(&early_key))
        .unwrap();
    let id = SeriesId::per_symbol(
        StoreKindId::Trade,
        SeriesOrigin::venue(Venue::Bybit),
        "BTCUSDT",
        None,
    );
    assert_eq!(store.spend_keys_without_rows(&id, &[&live_key(5, 6, 0)]).unwrap(), 1);
    let other = trade(DAY + 500, "BTCUSDT.P");
    store
        .append_trades(
            SeriesOrigin::venue(Venue::Bybit),
            "BTCUSDT.P",
            &[other],
            Some("live-bybit-BTCUSDT.P-trade-7-7-0"),
        )
        .unwrap();
    assert_eq!(store.trade_origin("bybit", "BTCUSDT").unwrap(), Some(2 * DAY + 100));
}

/// The ordinal of the first trade at or after `at`: the count from the origin, negative before it, so the
/// archive's older rows number backward and the live tape forward.
#[test]
fn the_ordinal_counts_from_the_origin_both_ways() {
    let (_root, store) = store();
    store
        .append_trades(
            SeriesOrigin::venue(Venue::Bybit),
            "BTCUSDT",
            &day_rows(0),
            Some("bybit-archive:2026-01-01"),
        )
        .unwrap();
    let live = day_rows(DAY);
    store
        .append_trades(
            SeriesOrigin::venue(Venue::Bybit),
            "BTCUSDT",
            &live,
            Some(&live_key(live[0].timestamp, live[9].timestamp, 0)),
        )
        .unwrap();
    let ordinal = |at| {
        HistoryStore::trade_ordinal(&store, SeriesOrigin::venue(Venue::Bybit), "BTCUSDT", at)
            .unwrap()
    };
    assert_eq!(ordinal(DAY + 100), Some(0), "the origin's own trade");
    assert_eq!(ordinal(DAY + 125), Some(3));
    assert_eq!(ordinal(DAY + 180), Some(8), "the first of two trades in one ms");
    assert_eq!(ordinal(DAY + 181), Some(10), "past the last");
    assert_eq!(ordinal(0), Some(-10), "the archive's day numbers backward");
    assert_eq!(ordinal(150), Some(-5));
    assert_eq!(
        HistoryStore::trade_ordinal(&store, SeriesOrigin::venue(Venue::Bybit), "ETHUSDT", 0)
            .unwrap(),
        None
    );
}

/// Binance's books recorded aggregated trades before they took single fills (USDⓈ-M from 2026-08-02, spot and
/// COIN-M from 2026-12-01): the origin is that instant when the live tape starts earlier, the count numbers no row
/// before it, and a run starting before it is refused by name with the instant.
#[test]
fn a_binance_count_starts_where_single_fills_began() {
    assert_eq!(single_fills_since("binance", "BTCUSDT.P"), Some(BINANCE_USDM_SINGLE_FILLS_SINCE));
    assert_eq!(
        single_fills_since("binance", "BTCUSDT_261225.P"),
        Some(BINANCE_USDM_SINGLE_FILLS_SINCE)
    );
    assert_eq!(
        single_fills_since("binance", "BTCUSD_PERP.P"),
        Some(BINANCE_SPOT_COIN_M_SINGLE_FILLS_SINCE)
    );
    assert_eq!(
        single_fills_since("binance", "BTCUSDT"),
        Some(BINANCE_SPOT_COIN_M_SINGLE_FILLS_SINCE)
    );
    assert_eq!(single_fills_since("bybit", "BTCUSDT"), None);

    let (_root, store) = store();
    let since = BINANCE_USDM_SINGLE_FILLS_SINCE;
    // the old build's warm-up window (aggregated), then the `@trade` tape from the instant on
    let rows: Vec<TickTrade> = [since - 5_000, since - 10, since, since + 10, since + 20]
        .map(|t| trade(t, "BTCUSDT.P"))
        .to_vec();
    let key = format!("live-binance-BTCUSDT.P-trade-{}-{}-0", since - 5_000, since + 20);
    store
        .append_trades(SeriesOrigin::venue(Venue::Binance), "BTCUSDT.P", &rows, Some(&key))
        .unwrap();
    assert_eq!(store.trade_origin("binance", "BTCUSDT.P").unwrap(), Some(since));
    let ordinal = |at| {
        HistoryStore::trade_ordinal(&store, SeriesOrigin::venue(Venue::Binance), "BTCUSDT.P", at)
    };
    assert_eq!(ordinal(since).unwrap(), Some(0));
    assert_eq!(ordinal(since + 15).unwrap(), Some(2));
    let refused = ordinal(since - 10).unwrap_err().to_string();
    assert!(refused.contains("data.trade_ordinal.aggregated"), "{refused}");
    assert!(refused.contains("2026-08-02T22:16:00.572Z"), "{refused}");
}
