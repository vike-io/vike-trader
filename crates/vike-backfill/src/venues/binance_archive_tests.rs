//! The zip reader, the header handling, the continuity check, and the one-owner rule over a real
//! store: a recorded day and a day the aggTrades import stored are never stored twice.

use std::io::Write;

use flate2::Compression;
use flate2::write::DeflateEncoder;
use vike_data::store::store_kind::STORE_KINDS;

use super::decode::{AggEdge, AggLimits, DecodedDay, TradeDataset, decode_daily_zip};
use super::*;
use crate::archive_import::{ArchiveDayClass, ArchiveDayResult, ArchiveImport};
use crate::testing::{zip_of, zip_parts};

const SYMBOL: &str = "SOLUSDT.P";
const DATASET: &str = "SOLUSDT";
/// 2024-01-15, a UTC midnight.
const DAY: i64 = 19_737 * MS_PER_DAY;
const LABEL: &str = "2024-01-15";
const LATER: i64 = DAY + 400 * MS_PER_DAY;
/// The header line of Binance's `data/futures/um/daily/trades/` files.
const HEADER: &str = "id,price,qty,quote_qty,time,is_buyer_maker\n";

fn member() -> String {
    daily_member_name(DATASET, DAY)
}

/// A single fill `n` of the fixture: consecutive ids, one second apart.
fn row(n: u64) -> String {
    format!("{},89.{n},3.5,312.0,{},{}\n", 100 + n, DAY + n as i64 * 1000, n.is_multiple_of(2))
}

fn rows(count: u64) -> String {
    (0..count).map(row).collect()
}

fn decode(blob: &[u8]) -> Result<DecodedDay, ArchiveDayRefusal> {
    decode_daily_zip(blob, &member(), DAY, &AggLimits::DEFAULT, TradeDataset::Trades)
}

/// An `aggTrades` file, the dataset the imports before 2026-12-02 stored: the decode still reads it.
fn decode_aggregated(body: &str) -> DecodedDay {
    let blob = zip_of(&member(), body.as_bytes());
    decode_daily_zip(&blob, &member(), DAY, &AggLimits::DEFAULT, TradeDataset::AggTrades).unwrap()
}

fn class_of(blob: &[u8]) -> String {
    decode(blob).expect_err("this file must be refused").class
}

// ---- the grammar ----------------------------------------------------------------------------

#[test]
fn only_a_daily_trades_name_is_a_day() {
    assert_eq!(daily_zip_day("SOLUSDT-trades-2024-01-15.zip"), Some(DAY));
    assert_eq!(member(), "SOLUSDT-trades-2024-01-15.csv");
    for other in [
        "SOLUSDT-trades-2024-01.zip",
        "SOLUSDT-trades-2024-01-15.zip.CHECKSUM",
        "SOLUSDT-trades-2024-02-30.zip",
        "SOLUSDT-aggTrades-2024-01-15.zip",
        "-trades-2024-01-15.zip",
    ] {
        assert_eq!(daily_zip_day(other), None, "{other}");
    }
}

// ---- the zip reader -------------------------------------------------------------------------

#[test]
fn a_file_with_a_header_and_one_without_decode_to_the_same_rows() {
    let plain = decode(&zip_of(&member(), rows(3).as_bytes())).unwrap();
    let headed = decode(&zip_of(&member(), format!("{HEADER}{}", rows(3)).as_bytes())).unwrap();
    assert_eq!(plain.trades, headed.trades);
    assert_eq!(plain.trades.len(), 3);
    let first = &plain.trades[0];
    assert_eq!((first.timestamp, first.local_timestamp), (DAY, 0));
    assert!(first.is_buyer_maker);
    assert_eq!(first.size, 3.5);
    assert!(!plain.trades[1].is_buyer_maker);
}

/// **One row is one single fill** (the owner's ruling of 2026-12-02): two fills of one order at one
/// price and millisecond, as the vendor's file lists them, stay two trades.
#[test]
fn each_single_fill_is_one_trade() {
    let t = DAY + 7;
    let body = format!("{HEADER}500,89.1,0.4,35.64,{t},false\n501,89.1,0.6,53.46,{t},false\n");
    let day = decode(&zip_of(&member(), body.as_bytes())).unwrap();
    let fills: Vec<(i64, f64, f64)> =
        day.trades.iter().map(|f| (f.timestamp, f.price, f.size)).collect();
    assert_eq!(fills, [(t, 89.1, 0.4), (t, 89.1, 0.6)]);
    assert_eq!((day.duplicates, day.report()), (0, None));
}

#[test]
fn a_header_is_only_the_first_line() {
    let late = format!("{}{HEADER}", rows(1));
    assert_eq!(class_of(&zip_of(&member(), late.as_bytes())), "BadRow");
    let other = "id,price\n";
    assert_eq!(class_of(&zip_of(&member(), other.as_bytes())), "BadRow");
    let aggregated =
        "agg_trade_id,price,quantity,first_trade_id,last_trade_id,transact_time,is_buyer_maker\n";
    assert_eq!(class_of(&zip_of(&member(), aggregated.as_bytes())), "BadRow", "another dataset");
}

#[test]
fn a_file_with_no_final_newline_keeps_its_last_row() {
    let body = rows(2);
    let blob = zip_of(&member(), body.trim_end().as_bytes());
    assert_eq!(decode(&blob).unwrap().trades.len(), 2);
}

#[test]
fn anything_but_one_deflated_member_is_refused() {
    let body = rows(2);
    let good = zip_of(&member(), body.as_bytes());
    assert_eq!(decode(&good).unwrap().trades.len(), 2);

    assert_eq!(
        class_of(b"not a zip at all, but long enough to hold a header"),
        "NotOneDeflatedMember"
    );

    let mut crc = flate2::Crc::new();
    crc.update(body.as_bytes());
    let stored = zip_parts(&member(), 0, body.as_bytes(), crc.sum(), 1);
    assert_eq!(class_of(&stored), "NotOneDeflatedMember", "a stored member");

    let mut deflate = DeflateEncoder::new(Vec::new(), Compression::default());
    deflate.write_all(body.as_bytes()).unwrap();
    let stream = deflate.finish().unwrap();
    let two = zip_parts(&member(), 8, &stream, crc.sum(), 2);
    assert_eq!(class_of(&two), "NotOneDeflatedMember", "two members in the directory");

    let mut second_local = zip_parts(&member(), 8, &stream, crc.sum(), 0);
    second_local.truncate(second_local.len() - 22);
    second_local.extend(good);
    assert_eq!(class_of(&second_local), "NotOneDeflatedMember", "a second member follows");
}

#[test]
fn another_instruments_file_is_refused_by_its_member_name() {
    let foreign = zip_of("BTCUSDT-trades-2024-01-15.csv", rows(1).as_bytes());
    assert_eq!(class_of(&foreign), "ForeignMember");
    let aggregated = zip_of("SOLUSDT-aggTrades-2024-01-15.csv", rows(1).as_bytes());
    assert_eq!(class_of(&aggregated), "ForeignMember", "the other dataset's file");
}

#[test]
fn a_stream_that_ends_early_is_truncated_at_any_cut() {
    let body = rows(400);
    let blob = zip_of(&member(), body.as_bytes());
    let name_end = 30 + member().len();
    let directory = blob.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    // Cut inside the stream, the decoder may give up first, and that refuses the day just the same.
    for cut in [name_end + 1, name_end + (directory - name_end) / 2] {
        let class = class_of(&blob[..cut]);
        assert!(matches!(class.as_str(), "Truncated" | "Corrupt"), "cut at {cut}: {class}");
    }
    assert_eq!(class_of(&blob[..directory]), "Truncated", "the whole stream and nothing after it");
}

#[test]
fn a_corrupt_stream_or_a_wrong_crc_is_refused() {
    let body = rows(400);
    let mut crc = flate2::Crc::new();
    crc.update(body.as_bytes());
    let mut deflate = DeflateEncoder::new(Vec::new(), Compression::default());
    deflate.write_all(body.as_bytes()).unwrap();
    let stream = deflate.finish().unwrap();
    let wrong = zip_parts(&member(), 8, &stream, crc.sum() ^ 1, 1);
    assert_eq!(class_of(&wrong), "Corrupt");
}

// ---- the rows -------------------------------------------------------------------------------

#[test]
fn a_row_that_does_not_parse_refuses_the_day_and_names_the_line_never_its_bytes() {
    for bad in [
        "SECRET,89.3,3.5,312.0,{ts},true",
        "1,SECRET,3.5,312.0,{ts},true",
        "1,0,3.5,312.0,{ts},true",
        "1,89.3,-3.5,312.0,{ts},true",
        "1,NaN,3.5,312.0,{ts},true",
        "1,89.3,3.5,SECRET,{ts},true",
        "1,89.3,3.5,312.0,{ts},maybe",
        "1,89.3,3.5,312.0,{ts}",
        "1,89.3,3.5,312.0,{ts},true,extra",
        "",
    ] {
        let line = bad.replace("{ts}", &DAY.to_string());
        let body = format!("{}{line}\n{}", rows(1), row(1));
        let refusal = decode(&zip_of(&member(), body.as_bytes())).expect_err(bad);
        assert_eq!(refusal.class, "BadRow", "{bad}");
        assert!(refusal.detail.contains("line 2"), "{}", refusal.detail);
        assert!(!refusal.detail.contains("SECRET"), "{}", refusal.detail);
    }
}

#[test]
fn a_time_in_another_unit_or_outside_the_day_is_refused() {
    for ts in [DAY * 1000, DAY / 1000, DAY - 1, DAY + MS_PER_DAY] {
        let body = format!("1,89.3,3.5,312.0,{ts},true\n");
        let refusal = decode(&zip_of(&member(), body.as_bytes())).expect_err("outside");
        assert_eq!(refusal.class, "OutsideDay", "{ts}");
        assert!(refusal.detail.contains("has a time outside"), "{}", refusal.detail);
    }
}

#[test]
fn a_day_past_the_row_cap_is_refused() {
    let limits = AggLimits { max_rows: 2, ..AggLimits::DEFAULT };
    let blob = zip_of(&member(), rows(3).as_bytes());
    let refusal =
        decode_daily_zip(&blob, &member(), DAY, &limits, TradeDataset::Trades).unwrap_err();
    assert_eq!(refusal.class, "DecodedTooLarge");
}

// ---- exact repeats --------------------------------------------------------------------------

/// **A clean day decodes every row as written**: in order, each field as the fixture wrote it, nothing
/// dropped and nothing to report.
#[test]
fn a_clean_day_decodes_exactly_as_written() {
    let day = decode(&zip_of(&member(), format!("{HEADER}{}", rows(50)).as_bytes())).unwrap();
    let expected: Vec<TickTrade> = (0..50u64)
        .map(|n| TickTrade {
            timestamp: DAY + n as i64 * 1000,
            local_timestamp: 0,
            price: format!("89.{n}").parse().unwrap(),
            size: 3.5,
            is_buyer_maker: n.is_multiple_of(2),
            symbol: Default::default(),
        })
        .collect();
    assert_eq!(day.trades, expected);
    assert_eq!(day.duplicates, 0);
    assert_eq!(day.continuity.report(), None);
    assert_eq!(day.report(), None);
}

/// **A file listing every row twice** (measured on `SOLUSDT-aggTrades-2022-09-11.zip`): each trade is
/// kept once, the count says how many were dropped, and the ids run on, because the continuity check
/// sees only the kept rows.
#[test]
fn an_exact_repeat_is_dropped_and_counted_wherever_it_sits() {
    let twice: String = (0..5).flat_map(|n| [row(n), row(n)]).collect();
    // One more, far from its first copy.
    let body = format!("{HEADER}{twice}{}", row(1));
    let day = decode(&zip_of(&member(), body.as_bytes())).unwrap();
    assert_eq!(day.trades, ticks(5), "each trade once, in file order");
    assert_eq!(day.duplicates, 6);
    assert_eq!(day.continuity.report(), None, "the kept ids run on");
    assert_eq!(
        day.report().unwrap(),
        "6 rows repeat an earlier row of the file exactly, and are dropped. An import stores each \
         of the 5 trades once, as published."
    );

    // An id out of order first, so the repeat is found by the index rather than the binary search.
    let body = [row(1), row(0), row(1), row(0)].concat();
    let day = decode(&zip_of(&member(), body.as_bytes())).unwrap();
    assert_eq!(day.trades.len(), 2);
    assert_eq!(day.duplicates, 2);
    assert_eq!(day.continuity.repeated_agg_ids, 1, "the out-of-order row is still counted");
    let report = day.report().unwrap();
    assert!(report.starts_with("0 id gaps [] · "), "{report}");
    assert!(report.contains(" · 2 rows repeat an earlier row of the file exactly"), "{report}");
}

/// **A repeated id whose row differs is a contradiction**: whichever field differs, the day is refused
/// by name, on the line that contradicts, out of order or not.
#[test]
fn a_repeated_id_with_a_different_row_refuses_the_day() {
    let t = DAY + 1000;
    for (field, line) in [
        ("price", format!("101,89.2,3.5,312.0,{t},false")),
        ("qty", format!("101,89.1,3.6,312.0,{t},false")),
        ("time", format!("101,89.1,3.5,312.0,{},false", t + 1)),
        ("is_buyer_maker", format!("101,89.1,3.5,312.0,{t},true")),
    ] {
        let in_order = format!("{}{line}\n", rows(3));
        let out_of_order = format!("{}{}{line}\n", row(1), row(0));
        for (body, at) in [(in_order, "line 4"), (out_of_order, "line 3")] {
            let refusal = decode(&zip_of(&member(), body.as_bytes())).expect_err(field);
            assert_eq!(refusal.class, "ContradictoryRepeat", "{field}");
            assert!(refusal.detail.contains(at), "{field}: {}", refusal.detail);
            assert!(refusal.detail.contains("repeats id 101"), "{}", refusal.detail);
            assert!(refusal.detail.contains("no commit key was spent"), "{}", refusal.detail);
        }
    }
}

// ---- the continuity check -------------------------------------------------------------------

#[test]
fn consecutive_ids_report_nothing_and_the_edges_are_the_files_own() {
    let day = decode(&zip_of(&member(), rows(5).as_bytes())).unwrap();
    assert_eq!(day.continuity.report(), None);
    assert_eq!(day.continuity.first.unwrap().trade_id, 100);
    assert_eq!(day.continuity.last.unwrap().trade_id, 104);
}

/// A single-fill file lists every fill, so its `id` is checked once, as `agg_trade_id` is: a skipped
/// one is a fill missing from the file and needs an operator, as does one out of order or a time going
/// backward. The day is still stored as published.
#[test]
fn a_skipped_fill_id_is_a_missing_fill() {
    let ts = |s: i64| DAY + s * 1000;
    let fill = |id: u64, s: i64| format!("{id},1.0,1.0,1.0,{},true\n", ts(s));
    let day = |body: String| decode(&zip_of(&member(), body.as_bytes())).unwrap();

    let skipped = day([fill(100, 1), fill(102, 2)].concat());
    assert_eq!(skipped.trades.len(), 2, "stored as published");
    let c = &skipped.continuity;
    assert_eq!((c.agg_gaps, c.trade_gaps, c.repeated_trade_ids), (1, 0, 0));
    assert!(c.is_broken());
    assert!(c.report().unwrap().starts_with("1 id gaps [100 -> 102 (1 missing"));

    assert!(!day([fill(100, 1), fill(101, 2)].concat()).continuity.is_broken());
    assert!(day([fill(101, 1), fill(100, 2)].concat()).continuity.is_broken(), "out of order");
    assert!(day([fill(100, 2), fill(101, 1)].concat()).continuity.is_broken(), "time backward");
}

/// The aggTrades grammar the imports before 2026-12-02 stored still decodes, with its own checks.
#[test]
fn an_aggregated_file_still_decodes_with_both_id_sequences_checked() {
    let ts = |s: i64| DAY + s * 1000;
    let body = [
        "agg_trade_id,price,quantity,first_trade_id,last_trade_id,transact_time,is_buyer_maker\n"
            .to_string(),
        format!("10,1.0,1.0,100,101,{},true\n", ts(5)),
        // agg ids jump by 3 (2 missing), trade ids by 5 (4 missing)
        format!("13,1.0,1.0,106,106,{},true\n", ts(6)),
        format!("14,1.0,1.0,107,107,{},true\n", ts(7)),
        // the agg id goes back, its trade id repeats, and the time goes backward
        format!("12,1.0,1.0,106,106,{},true\n", ts(4)),
    ]
    .concat();
    let day = decode_aggregated(&body);
    assert_eq!(day.trades.len(), 4, "a report filters nothing");
    let c = &day.continuity;
    assert_eq!((c.agg_gaps, c.trade_gaps), (1, 1));
    assert_eq!((c.repeated_agg_ids, c.repeated_trade_ids, c.backward_timestamp), (1, 1, 1));
    assert_eq!(c.agg_listed[0].missing(), 2);
    assert_eq!((c.agg_listed[0].after, c.agg_listed[0].next, c.agg_listed[0].ts), (10, 13, ts(6)));
    assert_eq!(c.trade_listed[0].missing(), 4);
    let report = c.report().unwrap();
    assert!(report.contains("1 agg_trade_id gaps [10 -> 13 (2 missing"), "{report}");
    assert!(report.contains("1 backward timestamps"), "{report}");
    assert!(c.is_broken());
}

#[test]
fn a_gap_between_two_files_is_counted_on_the_later_one() {
    let mut day = decode(&zip_of(&member(), rows(2).as_bytes())).unwrap().continuity;
    day.note_previous_file(AggEdge { agg_trade_id: 99, trade_id: 99, ts: DAY - 1 });
    assert_eq!(day.report(), None, "the file before it ends where this one starts");
    day.note_previous_file(AggEdge { agg_trade_id: 90, trade_id: 90, ts: DAY - 1 });
    assert_eq!((day.agg_gaps, day.trade_gaps), (1, 0));
    assert_eq!(day.agg_listed[0].missing(), 9);
}

// ---- the one-owner table --------------------------------------------------------------------

fn lane() -> BinanceArchiveLane {
    BinanceArchiveLane::new(SYMBOL)
}

fn live_key(first: i64, last: i64, seq: u64) -> String {
    format!("live-binance-{SYMBOL}-trade-{first}-{last}-{seq}")
}

/// **BIN-1/BIN-2: one dataset grammar for both formats**, the store's name: a bare symbol is the spot
/// pair, `.P` the USDⓈ-M perpetual, each with the vendor's market folder; anything else is no dataset.
#[test]
fn a_dataset_is_the_stores_name_and_names_its_vendor_symbol_and_market() {
    assert_eq!(archive_dataset(SYMBOL), Some((DATASET, true)));
    assert_eq!(archive_dataset(DATASET), Some((DATASET, false)));
    for other in ["", ".P", "solusdt.P", "BTCUSD_PERP.P", "BTCUSDT_261225.P", "SOLUSDT.P.P"] {
        assert_eq!(archive_dataset(other), None, "{other:?}");
    }
    assert_eq!((vendor_market(false), vendor_market(true)), ("spot", "futures/um"));
}

/// The recorder's template is the store's `trade` row's, and `store_kind_gate` holds that row to the
/// writer, so a change of the recorder's spelling reddens here rather than reading its keys as a
/// stranger's. A stranger's key would still refuse the day, but it would refuse every day.
#[test]
fn the_recorder_template_is_the_one_this_lane_reads() {
    let row = STORE_KINDS.iter().find(|k| k.kind == StoreKindId::Trade).unwrap();
    assert!(
        row.commit_keys
            .iter()
            .any(|ck| ck.template
                == "live-{venue}-{symbol}-{}-{first_timestamp}-{last_timestamp}-{seq}"),
        "the recorder's trade key changed: fix `recorder_key_head` and `recorder_range`"
    );
    assert_eq!(recorder_key_head(SYMBOL), format!("live-{VENUE}-{SYMBOL}-trade-"));
}

#[test]
fn the_one_owner_table_for_a_series_this_lane_and_the_recorder_share() {
    let own = day_commit_key(SYMBOL, LABEL);
    assert_eq!(own, "binance-trades:SOLUSDT.P:2024-01-15");
    let held = lane().owners(std::slice::from_ref(&own));
    assert_eq!(held.classify(DAY, LATER), ArchiveDayClass::HeldByArchive);
    assert_eq!(held.classify(DAY + MS_PER_DAY, LATER), ArchiveDayClass::Free);

    let recorded = live_key(DAY + 5, DAY + 9, 1);
    let table = lane().owners(std::slice::from_ref(&recorded));
    assert_eq!(table.classify(DAY, LATER), ArchiveDayClass::Overlapped { keys: vec![recorded] });
    assert_eq!(table.classify(DAY - MS_PER_DAY, LATER), ArchiveDayClass::Free);
    assert_eq!(table.classify(DAY + MS_PER_DAY, LATER), ArchiveDayClass::Free);

    let across = live_key(DAY + MS_PER_DAY - 5, DAY + MS_PER_DAY + 5, 2);
    let table = lane().owners(std::slice::from_ref(&across));
    assert!(matches!(table.classify(DAY, LATER), ArchiveDayClass::Overlapped { .. }));
    assert!(matches!(table.classify(DAY + MS_PER_DAY, LATER), ArchiveDayClass::Overlapped { .. }));

    let stranger = "tardis:trades:SOLUSDT.P:2020-01-01".to_string();
    let table = lane().owners(std::slice::from_ref(&stranger));
    assert!(matches!(table.classify(DAY, LATER), ArchiveDayClass::Overlapped { .. }));
    assert!(matches!(
        table.classify(LATER - 2 * MS_PER_DAY, LATER),
        ArchiveDayClass::Overlapped { .. }
    ));
}

/// **A day the aggTrades import stored is its own, for good**: it owns exactly its day, so the single-fill
/// import never stores that day again, and the days around it stay free.
#[test]
fn a_day_the_aggregated_import_stored_owns_its_day_and_no_other() {
    let aggregated = aggregate_day_commit_key(SYMBOL, LABEL);
    assert_eq!(aggregated, "binance-aggtrades:SOLUSDT.P:2024-01-15");
    let table = lane().owners(std::slice::from_ref(&aggregated));
    assert_eq!(table.classify(DAY, LATER), ArchiveDayClass::Overlapped { keys: vec![aggregated] });
    assert_eq!(table.classify(DAY - MS_PER_DAY, LATER), ArchiveDayClass::Free);
    assert_eq!(table.classify(DAY + MS_PER_DAY, LATER), ArchiveDayClass::Free);
}

/// A day's plan row carries one key of the thousands a recorded day spends: see the module doc.
#[test]
fn a_recorded_day_keeps_one_key_however_many_flushes_it_took() {
    let keys: Vec<String> =
        (0..5_000).map(|seq| live_key(DAY + seq, DAY + seq, seq as u64)).collect();
    let ArchiveDayClass::Overlapped { keys: shown } = lane().owners(&keys).classify(DAY, LATER)
    else {
        panic!("a recorded day is overlapped");
    };
    assert_eq!(shown, vec![keys[0].clone()]);
}

#[test]
fn a_day_inside_the_margin_is_too_recent() {
    let table = lane().owners(&[]);
    let end = DAY + MS_PER_DAY - 1;
    assert_eq!(table.classify(DAY, end + PUBLICATION_MARGIN_MS), ArchiveDayClass::TooRecent);
    assert_eq!(table.classify(DAY, end + PUBLICATION_MARGIN_MS + 1), ArchiveDayClass::Free);
}

// ---- over a real store ----------------------------------------------------------------------

fn store() -> (tempfile::TempDir, HistoryStoreDataFusion) {
    let dir = tempfile::tempdir().unwrap();
    let hist = HistoryStoreDataFusion::open(dir.path().join("hist")).unwrap();
    (dir, hist)
}

fn ticks(count: u64) -> Vec<TickTrade> {
    decode(&zip_of(&member(), rows(count).as_bytes())).unwrap().trades
}

fn session(hist: &HistoryStoreDataFusion) -> ArchiveImport<'_, BinanceArchiveLane> {
    ArchiveImport::open(hist, lane(), &[], LATER).unwrap()
}

fn stored(hist: &HistoryStoreDataFusion) -> usize {
    hist.scan_trades(ORIGIN, SYMBOL, TimestampRange::all()).unwrap().len()
}

/// A day lands once, every fill as the file holds it and no bar; a second run reads no file.
#[test]
fn a_day_lands_once_as_trades_alone_and_a_second_run_reads_no_file() {
    let (_dir, hist) = store();
    let mut first = session(&hist);
    assert_eq!(first.classify(DAY), ArchiveDayClass::Free);
    let result = first.import_day(DAY, || Ok(ticks(120))).unwrap();
    assert_eq!(result, ArchiveDayResult::Imported { ticks: 120, bars: vec![] });
    assert_eq!(
        first.classify(DAY),
        ArchiveDayClass::HeldByArchive,
        "the session saw its own write"
    );
    drop(first);
    let back = hist.scan_trades(ORIGIN, SYMBOL, TimestampRange::all()).unwrap();
    let written = ticks(120);
    assert_eq!(back.len(), written.len());
    for (read, row) in back.iter().zip(&written) {
        let row_as_read = TickTrade { symbol: SYMBOL.into(), ..row.clone() };
        assert_eq!(*read, row_as_read);
    }
    let keys = hist.series_commits(&trade_series(SYMBOL)).unwrap();
    assert_eq!(keys, vec![day_commit_key(SYMBOL, LABEL)]);
    assert!(hist.list_series().unwrap().iter().all(|s| s.kind == StoreKindId::Trade), "no bar");

    let mut second = session(&hist);
    assert_eq!(second.classify(DAY), ArchiveDayClass::HeldByArchive);
    let again = second.import_day(DAY, || panic!("a held day's file is never read")).unwrap();
    assert_eq!(again, ArchiveDayResult::ToppedUp { bars: vec![] });
    assert_eq!(stored(&hist), 120);
}

/// A day whose file holds every row twice stores each trade once, under its one day key.
#[test]
fn a_day_with_exact_repeats_imports_each_trade_once() {
    let (_dir, hist) = store();
    let twice: String = (0..120).flat_map(|n| [row(n), row(n)]).collect();
    let blob = zip_of(&member(), twice.as_bytes());
    let day = decode(&blob).unwrap();
    assert_eq!(day.duplicates, 120);
    let mut import = session(&hist);
    let result = import.import_day(DAY, || decode(&blob).map(|d| d.trades)).unwrap();
    assert_eq!(result, ArchiveDayResult::Imported { ticks: 120, bars: vec![] });
    drop(import);
    let back = hist.scan_trades(ORIGIN, SYMBOL, TimestampRange::all()).unwrap();
    let once: Vec<TickTrade> =
        ticks(120).into_iter().map(|t| TickTrade { symbol: SYMBOL.into(), ..t }).collect();
    assert_eq!(back, once);
    let keys = hist.series_commits(&trade_series(SYMBOL)).unwrap();
    assert_eq!(keys, vec![day_commit_key(SYMBOL, LABEL)]);
}

/// A day whose file contradicts itself stores nothing and spends no key, so it stays free.
#[test]
fn a_day_with_a_contradictory_repeat_is_refused_and_stores_nothing() {
    let (_dir, hist) = store();
    let body = format!("{}{}", rows(120), row(7).replace("3.5", "3.6"));
    let blob = zip_of(&member(), body.as_bytes());
    let mut import = session(&hist);
    let result = import.import_day(DAY, || decode(&blob).map(|d| d.trades)).unwrap();
    let ArchiveDayResult::Refused(refusal) = result else {
        panic!("{result:?}");
    };
    assert_eq!(refusal.class, "ContradictoryRepeat");
    assert_eq!(import.classify(DAY), ArchiveDayClass::Free, "the day stays free");
    drop(import);
    assert_eq!(stored(&hist), 0);
    assert!(hist.series_commits(&trade_series(SYMBOL)).unwrap().is_empty(), "no key spent");
}

/// **A day the aggTrades import stored is never rewritten**: the single-fill import refuses it with its
/// file unread, the stored aggregated rows stay exactly as they were, and the day beside it imports
/// single fills.
#[test]
fn a_day_the_aggregated_import_stored_stays_as_it_is() {
    let (_dir, hist) = store();
    let aggregated = &ticks(3)[..];
    let key = aggregate_day_commit_key(SYMBOL, LABEL);
    hist.append_trades(ORIGIN, SYMBOL, aggregated, Some(&key)).unwrap();

    let mut import = session(&hist);
    let result =
        import.import_day(DAY, || panic!("an aggregated day's file is never read")).unwrap();
    let ArchiveDayResult::Refused(refusal) = result else {
        panic!("{result:?}");
    };
    assert_eq!(refusal.class, "Overlapped");
    assert!(refusal.detail.contains(&key), "{}", refusal.detail);
    assert_eq!(stored(&hist), 3, "the aggregated rows and no more");

    let next = DAY + MS_PER_DAY;
    let fill = TickTrade { timestamp: next, ..ticks(1)[0].clone() };
    let result = import.import_day(next, || Ok(vec![fill])).unwrap();
    assert_eq!(result, ArchiveDayResult::Imported { ticks: 1, bars: vec![] });
    drop(import);
    let keys = hist.series_commits(&trade_series(SYMBOL)).unwrap();
    assert_eq!(keys, vec![key, day_commit_key(SYMBOL, "2024-01-16")]);
}

/// The lane derives no bar: bars built from single fills are Binance's own candles (module doc).
#[test]
fn the_lane_derives_no_bars() {
    let (_dir, hist) = store();
    let refused = lane().derive_bars(
        &hist,
        vike_marketdata::interval::BarInterval::Time {
            count: 1,
            unit: vike_marketdata::interval::TimeUnit::Minute,
        },
        TimestampRange::of(DAY, DAY + MS_PER_DAY - 1),
    );
    assert!(refused.unwrap_err().to_string().contains("binance-klines"));
}

/// **The one-owner rule against the live recorder.** A recorded day is refused, its file unread, and
/// the store holds exactly the recorded rows afterwards; the day beside it imports as usual.
#[test]
fn a_day_the_recorder_wrote_is_never_stored_twice() {
    let (_dir, hist) = store();
    let recorded = &ticks(3)[..];
    let key = live_key(recorded[0].timestamp, recorded[2].timestamp, 7);
    hist.append_trades(ORIGIN, SYMBOL, recorded, Some(&key)).unwrap();

    let mut import = session(&hist);
    assert_eq!(import.coverage().rows, 3, "the plan's size is the recorder's rows");
    assert_eq!(import.classify(DAY), ArchiveDayClass::Overlapped { keys: vec![key.clone()] });
    let result = import.import_day(DAY, || panic!("a recorded day's file is never read")).unwrap();
    let ArchiveDayResult::Refused(refusal) = result else {
        panic!("{result:?}");
    };
    assert_eq!(refusal.class, "Overlapped");
    assert!(refusal.detail.contains(&key), "{}", refusal.detail);
    assert_eq!(stored(&hist), 3, "the recorded rows and no more");
    assert_eq!(hist.series_commits(&trade_series(SYMBOL)).unwrap(), vec![key]);
    assert_eq!(import.classify(DAY + MS_PER_DAY), ArchiveDayClass::Free, "the next day is free");
}
