//! `store bars-from-finer`: build a series' missing coarser bars from its stored finer bars (Dukascopy's `1m`, the
//! owner's «do» of 2026-12-16; OANDA's `5s`, his «do» of 2026-12-18), with no tick and no download, rehearsing by
//! default.

use std::path::Path;
use std::process::ExitCode;

use vike_backfill::bars_from_finer::{FinerSource, bars_from_finer, intervals_from_finer};
use vike_marketdata::interval::BarInterval;
use vike_store::HistoryStoreDataFusion;

use super::root::store_root_resolved;
use crate::datahub_cli::args::StoreFlags;

/// `store bars-from-finer --venue V --symbol S --from DAY --to DAY` — for each interval the store keeps of `V`'s
/// sourceless series `S` that its finer bars build (`--interval`, one or a comma list, names them instead, kept or
/// not yet), build the bars the UTC days `--from..--to` lack from the stored finer bars. The rules, the keys and the
/// check are `vike_backfill::bars_from_finer`'s `bars_from_finer`: the tick path's spans and fold, a span already
/// holding bars kept, a day the finer series' keys do not cover whole left, each span's other writer's key spent so
/// that writer never writes those bars again. The symbol's market (its KEPT row's class, as the import reads it)
/// cuts an FX pair's `4h` and `1d` by its day (decision 0329).
///
/// # REHEARSAL IS THE DEFAULT
///
/// `store market-days`' rule: the plan, then `NOTHING WAS WRITTEN`; `--yes` performs it and `--dry-run` wins over
/// `--yes`. `open_read_only`, for `store compact`'s reasons; each write takes its series' lock, so the datahub keeps
/// writing while it runs. A re-run writes nothing it already wrote.
pub(super) fn run_bars_from_finer(
    booted: &vike_boot::Booted,
    vars: &std::collections::HashMap<String, String>,
    cwd: Option<&Path>,
    row: Option<String>,
    flags: &StoreFlags,
) -> ExitCode {
    let resolved = store_root_resolved(flags.store_path(), row, vars, cwd);
    println!("store: {resolved}");
    let refuse = |why: String| {
        eprintln!("vike-datahub store bars-from-finer: {why}");
        ExitCode::from(2)
    };
    let Some((venue, source)) =
        flags.venue.as_deref().and_then(|venue| Some((venue, FinerSource::of_venue(venue)?)))
    else {
        return refuse(
            "--venue names the venue whose finer bars build the coarser ones: dukascopy (from 1m) or oanda \
             (from 5s)"
                .to_string(),
        );
    };
    let finer = source.interval();
    let Some(symbol) = flags.symbol.as_deref() else {
        return refuse("--symbol names the series, by its stored name (`EURUSD`)".to_string());
    };
    let day = |label: Option<&str>| label.map(vike_data::store::hist::parse_timestamp);
    let (from, to) = match (day(flags.from.as_deref()), day(flags.to.as_deref())) {
        (Some(Ok(from)), Some(Ok(to))) if from <= to => (from, to),
        (Some(Ok(_)), Some(Ok(_))) => return refuse("--from is after --to".to_string()),
        (Some(Err(why)), _) | (_, Some(Err(why))) => return refuse(why),
        _ => {
            return refuse(
                "--from and --to name the first and the last UTC day (YYYY-MM-DD)".to_string(),
            );
        }
    };
    let mut named = Vec::new();
    for word in flags.interval.as_deref().into_iter().flat_map(|list| list.split(',')) {
        match BarInterval::from_word(word.trim()).filter(|iv| source.builds(*iv)) {
            Some(interval) => named.push(interval),
            None => {
                return refuse(format!(
                    "--interval {word:?} is not built from {finer} bars: a whole number of {finer} steps, more than \
                     one, that divides a UTC day (1m, 5m, 15m, 1h, 4h, 1d)"
                ));
            }
        }
    }
    let Some(instruments) =
        vike_paths::state_path::instruments_dir_beside(booted.settings_dir.as_deref())
    else {
        return refuse(
            "this run names no project, and a series' market is read off the project's kept instrument lists: run \
             it inside the project"
                .to_string(),
        );
    };
    let list = vike_catalog::read_kept_list(&instruments, venue);
    let kept = list.as_ref().and_then(|list| {
        vike_catalog::kept_row_of_store_name(&list.instruments, venue, symbol).ok()
    });
    let Some(kept) = kept else {
        return refuse(format!(
            "{symbol} has no row in the kept {venue} instrument list, so its market (which cuts an FX pair's 4h \
             and 1d) is unknown; the archive import refuses it the same way"
        ));
    };
    let market = vike_catalog::trading_calendar(venue, Some(kept))
        .unwrap_or(vike_venues::SessionCalendar::ALWAYS_OPEN);
    let store = match HistoryStoreDataFusion::open_read_only(&resolved.root) {
        Ok(store) => store,
        Err(e) => return refuse(format!("cannot open the hist store: {e}")),
    };
    let intervals = if named.is_empty() {
        match intervals_from_finer(&store, source, symbol) {
            Ok(intervals) => intervals,
            Err(e) => return refuse(format!("cannot list the hist store's series: {e}")),
        }
    } else {
        named
    };
    if intervals.is_empty() {
        return refuse(format!(
            "the store keeps no {venue} {symbol} bar series that {finer} bars build: nothing to do (--interval \
             names one to start)"
        ));
    }
    let rehearsal = !flags.yes || flags.dry_run;
    let window = (from, to);
    let reports = match bars_from_finer(
        &store, source, symbol, &market, &intervals, window, rehearsal,
    ) {
        Ok(reports) => reports,
        Err(e) => {
            return refuse(format!(
                "{e} — the intervals before it are stored; a re-run builds the rest and writes nothing twice"
            ));
        }
    };
    for report in &reports {
        println!("{}", report.line());
    }
    let to_write: usize = reports.iter().map(|r| r.to_write).sum();
    let written: usize = reports.iter().map(|r| r.written).sum();
    println!(
        "intervals: {}, bars to write: {to_write}, written: {written}; no bar was replaced or deleted",
        reports.len()
    );
    if rehearsal {
        println!("NOTHING WAS WRITTEN — this was a rehearsal. Re-run with --yes to perform it.");
    }
    ExitCode::SUCCESS
}
