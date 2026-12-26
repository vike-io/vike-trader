//! `store market-days`: the one rebuild of the Dukascopy bar series WE cut by the UTC day into bars cut by their
//! market's trading day (decision 0329: an FX pair's `1d` and `4h` from 17:00 New York), rehearsing by default.

use std::path::Path;
use std::process::ExitCode;

use vike_backfill::venues::dukascopy::market_day::rebuild_market_days;
use vike_marketdata::interval::BarInterval;
use vike_model::{SeriesOrigin, StoreKindId, Venue};
use vike_store::HistoryStoreDataFusion;

use super::root::store_root_resolved;
use crate::datahub_cli::args::StoreFlags;

/// `store market-days` — for every sourceless Dukascopy bar series whose step its symbol's market's day cuts (the
/// market its KEPT row states, `crate::instrument_lists::series_calendar`: an FX pair's `1d` and `4h`), build the bars
/// of that cut from the series' stored finer bars and check each one against the fold of its stored hours. The rule,
/// the keys and the check are `vike_backfill::venues::dukascopy::market_day`'s `rebuild_market_days`. `--symbol` and
/// `--interval` narrow it to those series, and a series named by both is rebuilt even when it is not listed (removed
/// for its rebuild, as the HELD line says).
///
/// # What it never does
///
/// It NEVER deletes a bar, and writes nothing into a series that still holds a bar of the UTC day: the old series goes
/// on the owner's word (`vike-trader data history rm`), and the line of each such series names the command, but only
/// when the plan keeps every stored bar. A plan that would not (no stored finer series reaching over the old bars, or
/// a source with holes) is REFUSED with the loss named, exit 2. A re-run writes nothing it already wrote.
///
/// # REHEARSAL IS THE DEFAULT
///
/// `store compact`'s rule: the plan, then `NOTHING WAS WRITTEN`; `--yes` performs it and `--dry-run` wins over
/// `--yes`. `open_read_only`, for `store compact`'s reasons; each append takes its series' lock, so the datahub keeps
/// writing while it runs. A failed check exits 2, rehearsal or not, so a wrapper stops there.
pub(super) fn run_market_days(
    booted: &vike_boot::Booted,
    vars: &std::collections::HashMap<String, String>,
    cwd: Option<&Path>,
    row: Option<String>,
    flags: &StoreFlags,
) -> ExitCode {
    let resolved = store_root_resolved(flags.store_path(), row, vars, cwd);
    println!("store: {resolved}");
    let refuse = |why: String| {
        eprintln!("vike-datahub store market-days: {why}");
        ExitCode::from(2)
    };
    let Some(instruments) =
        vike_paths::state_path::instruments_dir_beside(booted.settings_dir.as_deref())
    else {
        return refuse(
            "this run names no project, and a series' market is read off the project's kept instrument \
             lists: run it inside the project"
                .to_string(),
        );
    };
    let store = match HistoryStoreDataFusion::open_read_only(&resolved.root) {
        Ok(store) => store,
        Err(e) => return refuse(format!("cannot open the hist store: {e}")),
    };
    let series = match store.list_series() {
        Ok(series) => series,
        Err(e) => return refuse(format!("cannot list the hist store's series: {e}")),
    };
    let rehearsal = !flags.yes || flags.dry_run;
    let named = match flags.interval.as_deref() {
        Some(word) => match BarInterval::from_word(word) {
            Some(interval) => Some(interval),
            None => return refuse(format!("--interval {word:?} is no bar interval")),
        },
        None => None,
    };
    let venue = Venue::Dukascopy.word();
    let mut targets: Vec<(String, BarInterval)> = series
        .iter()
        .filter(|id| {
            id.kind == StoreKindId::Bar
                && id.venue == SeriesOrigin::venue(Venue::Dukascopy)
                && id.source.is_none()
                && id.group.is_none()
                && id.market.is_none()
                && flags.symbol.as_deref().is_none_or(|symbol| symbol == id.symbol)
                && named.is_none_or(|interval| id.interval == Some(interval))
        })
        .filter_map(|id| Some((id.symbol.clone(), id.interval?)))
        .collect();
    // A series removed for its rebuild is no longer listed: named whole, it is rebuilt all the same.
    if targets.is_empty()
        && let (Some(symbol), Some(interval)) = (flags.symbol.as_ref(), named)
    {
        targets.push((symbol.clone(), interval));
    }
    let mut reports = Vec::new();
    for (symbol, interval) in targets {
        let Some(market) =
            crate::instrument_lists::series_calendar(venue, &symbol, Some(instruments.as_path()))
        else {
            continue;
        };
        match rebuild_market_days(&store, &symbol, interval, &market, rehearsal) {
            Ok(Some(report)) => {
                println!("{}", report.line());
                reports.push(report);
            }
            Ok(None) => {}
            Err(e) => {
                return refuse(format!(
                    "{symbol} {interval}: {e} — the series before it are rebuilt; a re-run rebuilds the rest \
                     and writes nothing twice"
                ));
            }
        }
    }
    let failed = reports.iter().filter(|r| !r.verified()).count();
    let refused = reports.iter().filter(|r| r.refusal.is_some()).count();
    let held = reports.iter().filter(|r| r.off_cut > 0 && r.refusal.is_none()).count();
    let to_write: usize = reports.iter().map(|r| r.to_write).sum();
    let written: usize = reports.iter().map(|r| r.written).sum();
    println!(
        "series: {}, bars to write: {to_write}, written: {written}, held by old bars: {held}, refused: \
         {refused}, checks failed: {failed}; no bar was deleted",
        reports.len()
    );
    if rehearsal {
        println!("NOTHING WAS WRITTEN — this was a rehearsal. Re-run with --yes to perform it.");
    }
    if failed > 0 {
        return refuse(format!(
            "the check failed for {failed} series (MISMATCH above): a bar is not the fold of its stored hours"
        ));
    }
    if refused > 0 {
        return refuse(format!(
            "{refused} series refused (above): a rebuild would lose stored bars, so nothing replaces them; keep \
             their old series"
        ));
    }
    ExitCode::SUCCESS
}
