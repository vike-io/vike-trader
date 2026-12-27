//! `store compact`: merge the parts of each date of ONE bar series, keeping one row per bar time,
//! rehearsing by default.

use std::path::Path;
use std::process::ExitCode;

use vike_data::{HistoryStore, SeriesId, TimestampRange};
use vike_model::StoreKindId;
use vike_store::{CompactionConfig, HistoryStoreDataFusion};

use super::root::store_root_resolved;
use crate::datahub_cli::args::{SpecArgs, usage_text};

/// `store compact VENUE:SYMBOL:INTERVAL` — merge every `date=` of one bar series that holds two parts or
/// more into one, keeping the NEWEST write of each bar time: the row every read of the series already
/// answers, so no read changes. What goes is each older copy of a bar time, which every count taken off
/// the manifest (`vike-trader data history ls`, `health`, a run's price) still counts.
///
/// # Why it exists
///
/// A kline backfill keys its write by the request's own bounds, so before
/// `crates/vike-backfill/src/klines.rs`'s `drop_stored_bars` every window overlapping stored history
/// stored its overlap again (the CI box, 2026-12-15: binance `BTCUSDT.P` 1h at 118,156 rows for 51,577
/// hours, 18 binance perpetuals' 1h series alike). The datahub's own maintenance runs this same pass,
/// but only on a date of `min_parts` (4) parts or more, so a date holding two or three copies is never
/// reached. This runs it at two, on the one series named.
///
/// # REHEARSAL IS THE DEFAULT
///
/// `store repair`'s rule: the plan, then `NOTHING WAS WRITTEN`; `--yes` performs it and `--dry-run`
/// wins over `--yes`. `open_read_only`, for `store repair`'s reasons: it creates no store at a mistyped
/// root and runs no WAL recovery beside a live datahub. The series lock is the arbiter, held for the
/// plan and the publish only (`vike_store::HistoryStoreDataFusion::compact_series`), so the datahub can
/// keep appending while it runs.
pub(super) fn run_compact_series(
    vars: &std::collections::HashMap<String, String>,
    cwd: Option<&Path>,
    row: Option<String>,
    args: &SpecArgs,
) -> ExitCode {
    let flags = &args.flags;
    let resolved = store_root_resolved(flags.store_path(), row, vars, cwd);
    println!("store: {resolved}");
    let refuse = |why: String| {
        eprintln!("vike-datahub store compact: {why}");
        ExitCode::from(2)
    };
    let [venue, symbol, interval] = match args.spec.split(':').collect::<Vec<_>>()[..] {
        [venue, symbol, interval] => [venue, symbol, interval],
        _ => {
            let usage = usage_text(&["store", "compact"]);
            return refuse(format!("{:?} is no VENUE:SYMBOL:INTERVAL\n\n{usage}", args.spec));
        }
    };
    let origin = match vike_data::series_origin(StoreKindId::Bar, venue) {
        Ok(origin) => origin,
        Err(e) => return refuse(e.rendered()),
    };
    let bar = match vike_data::series_interval(interval) {
        Ok(bar) => bar,
        Err(e) => return refuse(e.rendered()),
    };
    let store = match HistoryStoreDataFusion::open_read_only(&resolved.root) {
        Ok(store) => store,
        Err(e) => return refuse(format!("cannot open the hist store: {e}")),
    };
    let id = SeriesId::per_symbol(StoreKindId::Bar, origin, symbol, Some(bar));
    let facts = |store: &HistoryStoreDataFusion| store.series_facts(&id).map(|(c, _)| c);
    let before = match facts(&store) {
        Ok(c) if c.parts > 0 => c,
        Ok(_) => return refuse(format!("no bar series {} is stored here", args.spec)),
        Err(e) => return refuse(e.to_string()),
    };
    let times = match store.load_bars(origin, symbol, bar, TimestampRange::all()) {
        Ok(bars) => bars.len() as u64,
        Err(e) => return refuse(e.to_string()),
    };
    println!("series: bar {}", args.spec);
    println!("stored: {} rows in {} parts over {} dates", before.rows, before.parts, before.dates);
    println!("read:   {times} bar times, one row each (the newest write's)");
    println!(
        "plan:   merge every date of 2 parts or more into one part; {} older copies of a bar time \
         go, and no read changes",
        before.rows.saturating_sub(times)
    );
    if !flags.yes || flags.dry_run {
        println!("NOTHING WAS WRITTEN — this was a rehearsal. Re-run with --yes to perform it.");
        return ExitCode::SUCCESS;
    }
    let config = CompactionConfig { min_parts: 2, ..CompactionConfig::default() };
    let word = bar.word();
    let report = match store.compact_series(
        StoreKindId::Bar,
        origin.word(),
        symbol,
        Some(word.as_str()),
        &config,
    ) {
        Ok(report) => report,
        Err(e) => return refuse(format!("{e} — re-run without --yes to see what is stored now")),
    };
    println!(
        "compacted: {} parts merged into {}, {} rows kept, {} older copies dropped",
        report.parts_merged, report.parts_written, report.rows, report.rows_superseded
    );
    match facts(&store) {
        Ok(after) => {
            println!(
                "stored now: {} rows in {} parts over {} dates",
                after.rows, after.parts, after.dates
            );
            ExitCode::SUCCESS
        }
        Err(e) => refuse(format!("compacted, then the manifest read failed: {e}")),
    }
}
