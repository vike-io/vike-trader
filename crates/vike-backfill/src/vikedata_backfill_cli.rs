//! **The `data.vike.io` collector's body** (the multicall convention: `crates/vike-config/src/consumed.rs`'s
//! `Consumer::binary` reads a `<name>_cli.rs` as that binary): the Hyperliquid cohort panel (`kind=cohort`), the bars
//! of the main series, the settled funding rates and the hourly open interest, into the DataFusion hist store. Two
//! roots call [`run`]: `crates/vike-backfill/src/bin/vikedata_backfill.rs` (the standalone program) and
//! `vike-backend vikedata` (the multicall row, `crates/vike-backend/src/main.rs`'s `vikedata_main`), which is what the
//! deploy ships and the timer runs, so the collector needs no binary of its own on a box. The data daemon runs the
//! SCHEDULED shape itself too, in-process, for its keep-fresh entry `vikedata:hyperliquid` ([`polled`] then
//! [`fetch_attempts`], into the store it serves: `crates/vike-datahub/src/backfill.rs`'s `vikedata_pass`), which makes
//! the timer unnecessary on that box.
//!
//! THREE run shapes, and the one a TIMER may use is the third:
//!
//!   # SCHEDULED — the only shape a timer may run. No boundary is passed, so no overlapping
//!   # boundary CAN be passed: the windows are whole COMPLETE UTC days off a fixed grid, and WHAT is
//!   # polled is the settings rows' (`config.vikedata_hl_cohorts`, `config.vikedata_hl_bars`,
//!   # `config.vikedata_hl_funding`, `config.vikedata_hl_open_interest`, each unset — nothing polled — until the
//!   # operator writes it).
//!   vike-backend vikedata --schedule --catch-up 3
//!   # …and a refill is the same grid from a day, narrowed to one kind or one coin if wanted:
//!   vike-backend vikedata --schedule --since 2026-04-07 --kind cohorts
//!   vike-backend vikedata --schedule --since 2026-09-08 --until 2026-09-25 --kind funding --asset MEME
//!
//!   # periodic — catch up to now. ⚠ MANUAL ONLY: a trailing window SLIDES with the clock, so two
//!   # firings are two commit keys over overlapping hours and the shared hours land TWICE.
//!   vike-backend vikedata --asset BTC --axis size --days 30
//!
//!   # AD-HOC — fill a measured gap with ONE command, exact bounds, nothing sliding
//!   vike-backend vikedata --asset BTC --axis pnl --grading unrealized --start 2026-04-01 --end 2026-04-08
//!
//! Credentials: `VIKE_API_KEY` from the credential store (the settings database), this collector's alone (its
//! registry row is `crates/vike-config/src/settings/rows/research.rs`'s `VIKE_API_KEY`/`vike-backfill`). ABSENT IS
//! A REFUSAL, not a fallback: an unauthenticated fetch 403s part-way through a window and would store a partial
//! batch under a commit key claiming the whole one, which is indistinguishable from a thin tape afterwards.
//!
//! ⚠ Nothing environmental is read HERE: the root's one `std::env::vars()` sweep, its working directory and its
//! clock are parameters of [`run`], threaded down; `crates/vike-backfill/src/vikedata/client.rs` and its siblings
//! read no environment and open no credential store.

use std::collections::HashMap;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;

use crate::cli::{
    log_config, scoped_credentials, store_root, try_parse_from, use_project_kept_lists,
};
use crate::refusals::RefusalBackfillBin;
use crate::vikedata::{
    Axis, CohortWindow, DEFAULT_CATCH_UP, Grading, Ladder, MAX_CATCH_UP, VIKEDATA_BASE,
    backfill_cohort, backfill_funding, backfill_ohlcv, fetch_panel, panel_commit_key,
    panel_rows_unheld, panel_windows, scheduled_windows, store_symbol, windows_since,
};
use vike_data::CohortRecorder;
// The window grammar's one home; a bare integer is unix SECONDS (never ms) because the
// seconds->milliseconds conversion belongs in ONE place, `crates/vike-backfill/src/vikedata/parse.rs`'s
// `hour_ms`, at the row boundary where it is guarded.
use vike_model::time::parse_window_boundary_secs;
use vike_secrets::CredentialKeyScope;
use vike_store::HistoryStoreDataFusion;

/// The cohort API credential, looked up in the CREDENTIAL STORE's map — never the process env.
/// A `const` rather than a bare literal because `crates/vike-model/src/scan.rs` resolves the
/// indirection, and the constant is the doc anchor the settings-registry row cites. Public because the data daemon's
/// keep-fresh pass reads the same key by this one name (`crates/vike-datahub/src/backfill.rs`'s `vikedata_pass`).
pub const API_KEY_ENV: &str = "VIKE_API_KEY";

/// **Every credential name this binary declares** — owner ruling 2026-09-16, a process
/// materialises only what it asked for.
///
/// One name, and it is [`API_KEY_ENV`] itself rather than a second spelling of it: the scope and
/// the lookup then cannot drift into disagreement by an edit to either one alone.
const SCOPE: [&str; 1] = [API_KEY_ENV];

/// The cohort API key from the SCOPED credential read — one name materialised, not the store. The
/// read itself is `vike_backfill::cli::scoped_credentials`, made by each caller out of the one
/// `std::env::vars()` sweep it already owns; this is the lookup, split out so the SCOPE can be
/// exercised against the real lookup without a store on disk.
///
/// # ⚠ `Ok(None)` and `Err` are different events and this bin acts differently on them
///
/// `Ok(None)` is the credential genuinely not being in the store — the live gate, and this bin's
/// documented refusal. `Err` is [`API_KEY_ENV`] having fallen out of [`SCOPE`], which is a defect
/// in this binary rather than a fact about the box; an `Option` return would have made the two
/// indistinguishable, which is the failure `vike_secrets::CredentialLookup` exists to prevent.
///
/// # Errors
/// [`vike_secrets::CredentialUndeclaredKey`] when the name asked for is outside [`SCOPE`].
fn api_key(
    store: &vike_secrets::CredentialScopedRead,
) -> Result<Option<String>, vike_secrets::CredentialUndeclaredKey> {
    Ok(store.get(API_KEY_ENV).declared()?.map(str::to_string))
}

/// The cohort API root: `--api-base URL`, else [`VIKEDATA_BASE`]. (A blank `--api-base` never gets
/// here: every blank value is refused when the command line is read.)
fn api_base(raw: Option<&str>) -> String {
    raw.map_or_else(|| VIKEDATA_BASE.to_string(), str::to_string)
}

/// The default exchange whose positions are graded — and therefore the store `venue`.
pub const DEFAULT_EXCHANGE: &str = "hyperliquid";

/// Resolve the two run shapes from argv. `--days` is the periodic one; `--start`/`--end` the ad-hoc
/// one. Mixing them is a usage error rather than a silent precedence: an operator who typed both
/// has a window in mind, and guessing which would fill the wrong one.
fn resolve_window(
    days: Option<&str>,
    start: Option<&str>,
    end: Option<&str>,
    now_secs: i64,
) -> Result<CohortWindow, RefusalBackfillBin> {
    match (days, start, end) {
        (Some(_), Some(_), _) | (Some(_), _, Some(_)) => {
            Err(RefusalBackfillBin::VikedataDaysWithRange)
        }
        (Some(d), None, None) => {
            let n: u32 = d
                .parse()
                .map_err(|_| RefusalBackfillBin::VikedataDaysNotANumber { days: d.to_string() })?;
            if n == 0 {
                return Err(RefusalBackfillBin::VikedataDaysZero);
            }
            Ok(CohortWindow::trailing(n, now_secs))
        }
        (None, Some(s), Some(e)) => {
            let s = parse_window_boundary_secs(s).ok_or_else(|| {
                RefusalBackfillBin::VikedataStartNotADate { start: s.to_string() }
            })?;
            let e = parse_window_boundary_secs(e)
                .ok_or_else(|| RefusalBackfillBin::VikedataEndNotADate { end: e.to_string() })?;
            CohortWindow::range(s, e)
                .map_err(|err| RefusalBackfillBin::VikedataWindowRefused { why: err.to_string() })
        }
        (None, Some(_), None) => Err(RefusalBackfillBin::VikedataStartNeedsEnd),
        (None, None, Some(_)) => Err(RefusalBackfillBin::VikedataEndNeedsStart),
        (None, None, None) => Err(RefusalBackfillBin::VikedataNoRunShape),
    }
}

/// The window/ladder flags, as they came off argv. A struct rather than seven positional arguments
/// because [`resolve_plan`]'s whole job is judging COMBINATIONS of them, and a caller that swapped
/// two `Option<&str>`s would still compile.
#[derive(Default)]
struct WindowArgs<'a> {
    schedule: bool,
    catch_up: Option<&'a str>,
    days: Option<&'a str>,
    start: Option<&'a str>,
    end: Option<&'a str>,
    axis: Option<&'a str>,
    grading: Option<&'a str>,
    since: Option<&'a str>,
    until: Option<&'a str>,
}

/// What one invocation will actually fetch.
#[derive(Debug, PartialEq, Eq)]
enum RunPlan {
    /// One operator-chosen ladder over one operator-chosen window — the two manual shapes.
    AdHoc { axis: Axis, grading: Grading, window: CohortWindow },
    /// The settings rows' polled set over the day grid. The operator chose no boundary.
    Scheduled { windows: Vec<CohortWindow> },
}

/// ⚠ **The refusal below is the schedule's safety, not a tidiness rule.**
///
/// This store's idempotency is BATCH-level on the commit key, so two OVERLAPPING windows are two
/// keys and every hour they share lands TWICE
/// (`crates/vike-backfill/src/vikedata/ingest_tests.rs`'s
/// `two_overlapping_windows_are_two_batches_and_the_shared_hours_land_twice`). `--schedule` derives
/// its windows from a fixed UTC-day grid and therefore cannot express an overlapping one — but only
/// while no boundary flag can reach it. `--schedule --days 30` would be exactly the sliding trailing
/// window the grid exists to replace, wearing the safe shape's name, so it is a usage error rather
/// than a precedence. Same for `--axis`/`--grading`: the polled set is the settings rows', and a unit
/// file that retyped a ladder would be a second copy of that choice, in the place least likely to be
/// revisited. `--since`/`--until` are NOT boundaries of that kind: they pick grid CELLS, so a refill
/// mints the timer's own keys (`vike_backfill::vikedata::windows_since`).
fn resolve_plan(a: &WindowArgs<'_>, now_secs: i64) -> Result<RunPlan, RefusalBackfillBin> {
    if !a.schedule {
        if a.catch_up.is_some() || a.since.is_some() {
            return Err(RefusalBackfillBin::VikedataCatchUpNeedsSchedule);
        }
        let axis_raw = a.axis.unwrap_or("size");
        let axis = Axis::parse(axis_raw).ok_or_else(|| {
            RefusalBackfillBin::VikedataAxisUnknown { axis: axis_raw.to_string() }
        })?;
        let grading_raw = a.grading.unwrap_or("realized");
        let grading = Grading::parse(grading_raw).ok_or_else(|| {
            RefusalBackfillBin::VikedataGradingUnknown { grading: grading_raw.to_string() }
        })?;
        let window = resolve_window(a.days, a.start, a.end, now_secs)?;
        return Ok(RunPlan::AdHoc { axis, grading, window });
    }

    for (flag, present) in
        [("--days", a.days.is_some()), ("--start", a.start.is_some()), ("--end", a.end.is_some())]
    {
        if present {
            return Err(RefusalBackfillBin::VikedataScheduleWithBoundary { flag });
        }
    }
    for (flag, present) in [("--axis", a.axis.is_some()), ("--grading", a.grading.is_some())] {
        if present {
            return Err(RefusalBackfillBin::VikedataScheduleWithLadder { flag });
        }
    }

    let refused =
        |e: crate::CollectError| RefusalBackfillBin::VikedataScheduleRefused { why: e.to_string() };
    if let Some(since) = a.since {
        let day = |flag: &str, word: &str| {
            parse_window_boundary_secs(word).ok_or_else(|| {
                RefusalBackfillBin::VikedataScheduleRefused {
                    why: format!("{flag} {word:?} is not a date"),
                }
            })
        };
        let until = a.until.map(|u| day("--until", u)).transpose()?;
        let windows = windows_since(now_secs, day("--since", since)?, until).map_err(refused)?;
        return Ok(RunPlan::Scheduled { windows });
    }
    let catch_up = match a.catch_up {
        None => DEFAULT_CATCH_UP,
        Some(v) => v.parse::<u32>().map_err(|_| RefusalBackfillBin::VikedataCatchUpNotANumber {
            catch_up: v.to_string(),
            max: MAX_CATCH_UP,
        })?,
    };
    let windows = scheduled_windows(now_secs, catch_up).map_err(refused)?;
    Ok(RunPlan::Scheduled { windows })
}

/// One fetch a run makes: a cohort ladder over one grid day, or one coin's bars, funding or open interest over the
/// run's span.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Attempt {
    Cohort { coin: String, ladder: Ladder, window: CohortWindow },
    Bars { coin: String, interval: String, start_ms: i64, end_ms: i64 },
    Funding { coin: String, start_ms: i64, end_ms: i64 },
    OpenInterest { coin: String, start_ms: i64, end_ms: i64 },
}

impl Attempt {
    fn coin(&self) -> &str {
        match self {
            Self::Cohort { coin, .. }
            | Self::Bars { coin, .. }
            | Self::Funding { coin, .. }
            | Self::OpenInterest { coin, .. } => coin,
        }
    }

    /// What the run's report line names the fetch by.
    pub fn label(&self) -> String {
        match self {
            Self::Cohort { coin, ladder, .. } => format!("{coin} cohort {}", ladder.label()),
            Self::Bars { coin, interval, .. } => format!("{coin} bars {interval}"),
            Self::Funding { coin, .. } => format!("{coin} funding"),
            Self::OpenInterest { coin, .. } => format!("{coin} open_interest"),
        }
    }
}

/// **What a scheduled run polls: the four settings rows**, read through the loader's own grammar
/// (`vike_config::config::parse_vikedata_items`), over the run's grid `windows`, narrowed to `kind` and `coin`
/// when given. A cohort ladder is fetched once per grid day (its commit key is the day); bars, funding and open
/// interest once over the whole span, `[first day 00:00, the day after the last)`, since each writes only what the
/// store lacks.
/// An item whose spec is no ladder or no bar step refuses the run: a row that cannot be honoured is the operator's
/// to fix, never a part of the set skipped in silence. The data daemon's keep-fresh scheduler polls through this
/// same function (its `vikedata:hyperliquid` entry, `crates/vike-datahub/src/backfill.rs`'s `vikedata_pass`), so
/// the timer and the daemon can never read one row two ways.
pub fn polled(
    config: &vike_config::Config,
    windows: &[CohortWindow],
    kind: Option<&str>,
    coin: Option<&str>,
) -> Result<Vec<Attempt>, RefusalBackfillBin> {
    let (Some(first), Some(last)) = (windows.first(), windows.last()) else {
        return Ok(Vec::new());
    };
    let start_ms = first.start_secs * 1_000;
    let end_ms = (last.anchor_secs + vike_model::SECONDS_PER_HOUR) * 1_000;
    let rows = |key: &'static str, row: Option<&str>, with_spec: bool| {
        row.map(|text| vike_config::config::parse_vikedata_items(text, with_spec))
            .transpose()
            .map(Option::unwrap_or_default)
            .map_err(|refusal| RefusalBackfillBin::VikedataRowRefused {
                key,
                why: refusal.to_string(),
            })
    };
    let wanted = |k: &str, c: &str| kind.is_none_or(|w| w == k) && coin.is_none_or(|w| w == c);
    let mut out = Vec::new();
    for (c, spec) in rows("vikedata_hl_cohorts", config.vikedata_hl_cohorts.as_deref(), true)? {
        let ladder = Ladder::parse(&spec).ok_or_else(|| RefusalBackfillBin::VikedataRowRefused {
            key: "vikedata_hl_cohorts",
            // A row written before the removal must be edited, never skipped: say why it no longer reads.
            why: if spec.ends_with("/realized-pit") {
                format!("{c}:{spec} names the realized-pit grading, which data.vike.io removed on 2026-12-18 (asked for it, it answers realized rows); delete {c}:{spec} from the row")
            } else {
                format!("{c}:{spec} names no ladder (size/realized, pnl/realized, pnl/unrealized, tier/realized)")
            },
        })?;
        if wanted("cohorts", &c) {
            out.extend(windows.iter().map(|w| Attempt::Cohort {
                coin: c.clone(),
                ladder,
                window: *w,
            }));
        }
    }
    for (c, interval) in rows("vikedata_hl_bars", config.vikedata_hl_bars.as_deref(), true)? {
        if vike_marketdata::interval::canonical_bar_step_ms(&interval).is_none()
            || !vike_marketdata::interval::measures_bar_step(&interval)
        {
            return Err(RefusalBackfillBin::VikedataRowRefused {
                key: "vikedata_hl_bars",
                why: format!("{c}:{interval} names no bar step (1m, 5m, 15m, 30m, 1h, 4h, 1d)"),
            });
        }
        if wanted("bars", &c) {
            out.push(Attempt::Bars { coin: c, interval, start_ms, end_ms });
        }
    }
    for (c, _) in rows("vikedata_hl_funding", config.vikedata_hl_funding.as_deref(), false)? {
        if wanted("funding", &c) {
            // The funding writer reads its window INCLUSIVE.
            out.push(Attempt::Funding { coin: c, start_ms, end_ms: end_ms - 1 });
        }
    }
    let open_interest = config.vikedata_hl_open_interest.as_deref();
    for (c, _) in rows("vikedata_hl_open_interest", open_interest, false)? {
        if wanted("open_interest", &c) {
            out.push(Attempt::OpenInterest { coin: c, start_ms, end_ms });
        }
    }
    Ok(out)
}

/// Fetch data.vike.io's Hyperliquid cohort metrics (`kind=cohort`), bars (the main series: data.vike.io is their
/// one source), settled funding rates and hourly open interest into the store.
///
/// A cohort ladder is idempotent per WINDOW by its
/// `cohort:{venue}:{asset}:{axis}:{grading}:{label_basis}:{start}-{end}` commit key: re-running the SAME
/// command writes nothing. Two OVERLAPPING windows are two keys, so their shared hours land TWICE.
/// --schedule is the shape that cannot express one. Bars, funding and open interest write only what the store
/// lacks.
///
/// Three run shapes. SCHEDULED (--schedule [--catch-up N | --since DAY [--until DAY]]) is the only shape
/// a timer may run: no boundary is typed, so no overlapping boundary can be, and what it polls is the
/// config.vikedata_hl_cohorts, config.vikedata_hl_bars, config.vikedata_hl_funding and
/// config.vikedata_hl_open_interest rows (each unset: nothing polled). MANUAL (--asset with --days N, or
/// --start/--end, and optional --axis/--grading) is an operator at a prompt, cohorts only; --days SLIDES with the clock, so never put it on a timer. PANEL
/// (--panel --asset --start D --end D) fetches the hourly asset panel.
#[derive(clap::Parser, Debug)]
#[command(
    after_help = "credential store:\n  VIKE_API_KEY     REQUIRED — absent is a refusal, never a \
                        fallback"
)]
struct Args {
    /// The coin, as Hyperliquid spells it (BTC, kBONK); the series it is written under is the perp's store
    /// name, BTCUSDC.P, read off the project's kept instrument list (<project>/instruments/<exchange>.json).
    /// REQUIRED but with --schedule, where it narrows the polled set to that coin
    #[arg(long, required_unless_present = "schedule")]
    asset: Option<String>,
    /// The venue whose positions were graded, and the series `venue`: data.vike.io's cohort, bar, funding
    /// and panel routes are Hyperliquid's alone
    #[arg(long, default_value = DEFAULT_EXCHANGE, value_parser = [DEFAULT_EXCHANGE])]
    exchange: String,
    /// Hist-store root (default: <repo>/market_data/hist, else the project's own)
    #[arg(long)]
    store: Option<String>,
    /// API root (default: https://data.vike.io/v1)
    #[arg(long)]
    api_base: Option<String>,

    /// SCHEDULED: fetch whole COMPLETE UTC days off a fixed grid, for what the config.vikedata_hl_*
    /// rows poll. Two firings inside one UTC day ask for the identical windows, so the cadence cannot
    /// double a row; two days are adjacent, so it cannot leave a gap either. The still-filling day is
    /// never fetched. Refuses --days/--start/--end/--axis/--grading.
    #[arg(long)]
    schedule: bool,
    /// SCHEDULED: also re-attempt the N-1 preceding days, so a firing missed to an outage heals
    /// itself (default 1, max 31). Every extra day is a real metered request on EVERY firing whether
    /// or not it writes a row.
    #[arg(long, conflicts_with = "since")]
    catch_up: Option<String>,
    /// SCHEDULED, typed by hand: every grid day from this one (YYYY-MM-DD) through yesterday — a refill
    /// that mints exactly the keys the timer mints, so neither doubles the other
    #[arg(long, requires = "schedule")]
    since: Option<String>,
    /// SCHEDULED with --since: the last grid day of the refill, inclusive (default yesterday)
    #[arg(long, requires = "since")]
    until: Option<String>,
    /// SCHEDULED: poll only this kind of the rows: cohorts | bars | funding | open_interest
    #[arg(long, requires = "schedule", value_parser = ["cohorts", "bars", "funding", "open_interest"])]
    kind: Option<String>,

    /// MANUAL: size | pnl | tier (default size)
    #[arg(long)]
    axis: Option<String>,
    /// MANUAL: realized | unrealized (default realized); pnl ONLY, size and tier rank
    /// no PnL, and passing one there is refused
    #[arg(long)]
    grading: Option<String>,
    /// PERIODIC: N days back from now
    #[arg(long)]
    days: Option<String>,
    /// AD-HOC: window start, YYYY-MM-DD | YYYY-MM-DDTHH | unix seconds (inclusive)
    #[arg(long)]
    start: Option<String>,
    /// AD-HOC: window end, same forms (inclusive). Both ends are floored to the hour
    #[arg(long)]
    end: Option<String>,

    /// PANEL: fetch (ts, open_interest) per hour from /v1/{exchange}/assets/hourly and ingest it as
    /// `kind=perp_metrics` under the `perp_panel:{venue}:{asset}:{start}-{end}` commit key. AD-HOC
    /// ONLY (--start/--end required). It writes open_interest alone, the field no other producer
    /// writes (the funding lane writes the rate, mark and premium); crates/vike-backfill/src/vikedata/panel.rs
    /// carries the argument.
    #[arg(long)]
    panel: bool,
}

/// The series `asset` is written under: the instrument's STORE symbol (`BTC` → `BTCUSDC.P`, decision 0290,
/// `vike_backfill::vikedata::store_symbol` over the project's kept lists), named before any metered fetch; `asset`
/// stays the data.vike.io coin the URL and the commit keys name. `None` once the refusal is printed.
fn series_or_refuse(env: &HashMap<String, String>, exchange: &str, asset: &str) -> Option<String> {
    use_project_kept_lists(env);
    let series = store_symbol(exchange, asset);
    if series.is_none() {
        let refusal = RefusalBackfillBin::VikedataAssetUnnamed {
            exchange: exchange.to_string(),
            asset: asset.to_string(),
        };
        eprintln!("{}", refusal.rendered());
    }
    series
}

/// One panel window of `asset` into `series`, the steps the manual `--panel` shape and a scheduled open-interest
/// attempt both run: the fetch, the hours the series does not hold yet (`panel_rows_unheld`, the module doc of
/// `vike_backfill::vikedata::panel`) and the append under `panel_commit_key`. Returns `(rows kept, hours held,
/// rows written)`.
fn panel_window(
    store: &HistoryStoreDataFusion,
    venue: vike_model::SeriesOrigin,
    api_key: &str,
    base: &str,
    exchange: &str,
    asset: &str,
    series: &str,
    start_secs: i64,
    end_secs: i64,
) -> Result<(usize, usize, usize), RefusalBackfillBin> {
    let got = fetch_panel(api_key, base, exchange, asset, start_secs, end_secs).map_err(|e| {
        RefusalBackfillBin::VikedataPanelFetchFailed {
            exchange: exchange.to_string(),
            asset: asset.to_string(),
            why: e.to_string(),
        }
    })?;
    if got.skipped_null_open_interest > 0 {
        tracing::warn!(
            asset,
            skipped = got.skipped_null_open_interest,
            "panel hours with a null open_interest were skipped"
        );
    }
    panel_rows_unheld(store, venue, series, got.rows)
        .and_then(|(rows, held)| {
            let key = panel_commit_key(exchange, asset, start_secs, end_secs);
            let written = vike_data::HistoryStore::append_perp_metrics(
                store,
                venue,
                series,
                &rows,
                Some(&key),
            )?;
            Ok((rows.len(), held, written))
        })
        .map_err(|e| RefusalBackfillBin::VikedataPanelAppendFailed {
            exchange: exchange.to_string(),
            asset: asset.to_string(),
            why: e.to_string(),
        })
}

/// Its own function so the environment sweep, the store open and the credential refusal are spelled
/// once here and once in the cohort path rather than interleaved — the two shapes share nothing
/// past the argument list.
fn run_panel(
    env: &HashMap<String, String>,
    store: Option<&str>,
    api_base_arg: Option<&str>,
    asset: &str,
    exchange: &str,
    start_secs: i64,
    end_secs: i64,
) -> ExitCode {
    // The exchange word typed once, before anything is read or fetched.
    let venue = match vike_data::series_origin(vike_model::StoreKindId::PerpMetrics, exchange) {
        Ok(venue) => venue,
        Err(e) => {
            eprintln!("vikedata_backfill: {}", e.rendered());
            return ExitCode::FAILURE;
        }
    };
    let root = store_root(store, env);
    let base = api_base(api_base_arg);
    let creds = match scoped_credentials(env, &CredentialKeyScope::of(SCOPE)) {
        Ok(creds) => creds,
        Err(e) => {
            eprintln!("vikedata_backfill: {}", e.rendered());
            return ExitCode::FAILURE;
        }
    };
    let api_key = match api_key(&creds) {
        Ok(Some(key)) => key,
        Ok(None) => {
            let refusal = RefusalBackfillBin::VikedataApiKeyMissing { key: API_KEY_ENV };
            eprintln!("{}", refusal.rendered());
            return ExitCode::FAILURE;
        }
        Err(key) => {
            eprintln!("{}", RefusalBackfillBin::CredentialUndeclared { key }.rendered());
            return ExitCode::FAILURE;
        }
    };
    let store = match HistoryStoreDataFusion::open(&root) {
        Ok(s) => s,
        Err(e) => {
            let refusal = RefusalBackfillBin::StoreOpenFailed {
                root: root.display().to_string(),
                why: e.to_string(),
            };
            eprintln!("{}", refusal.rendered());
            return ExitCode::FAILURE;
        }
    };
    let Some(series) = series_or_refuse(env, exchange, asset) else {
        return ExitCode::FAILURE;
    };
    match panel_window(
        &store, venue, &api_key, &base, exchange, asset, &series, start_secs, end_secs,
    ) {
        Ok((rows, held, written)) => {
            tracing::info!(
                exchange,
                asset,
                series = %series,
                rows,
                held,
                written,
                "vikedata panel backfill complete"
            );
            println!(
                "{written} open_interest rows -> kind=perp_metrics venue={exchange} symbol={series} \
                 window=[{start_secs}, {end_secs}]"
            );
            ExitCode::SUCCESS
        }
        Err(refusal) => {
            eprintln!("{}", refusal.rendered());
            ExitCode::FAILURE
        }
    }
}

/// **The collector, whole**: what `vikedata_backfill` (the standalone root) and `vike-backend vikedata` (the
/// multicall row the deployed timer runs) both call. `env` is the root's ONE `std::env::vars()` sweep, `cwd` its working
/// directory, `args` the command line WITHOUT the program name, and `now_secs` the root's clock (a library reads
/// none: `crates/vike-ops/tests/architecture/clock_pin.rs`). Returns the process's exit code.
pub fn run(
    env: &HashMap<String, String>,
    cwd: Option<&Path>,
    args: &[String],
    now_secs: i64,
) -> ExitCode {
    // ⚠ FIRST — `--help`, `--version` and a usage error answer before any log file, store or call.
    let parsed: Result<Args, _> = try_parse_from("vikedata_backfill", args);
    let Args {
        asset,
        exchange,
        store: store_arg,
        api_base: api_base_arg,
        schedule,
        catch_up,
        since,
        until,
        kind,
        axis: axis_arg,
        grading: grading_arg,
        days,
        start,
        end,
        panel,
    } = match parsed {
        Ok(args) => args,
        Err(exit) => return exit.finish(),
    };
    // The root's ONE process-environment sweep: the log level, the hist-store root, the API base and the
    // credential chain's settings-directory override all come out of it.
    let _guards = vike_log::init(log_config("vikedata-backfill", env));

    // The clock is the root's, handed in: the library resolves every window against ONE instant, so a
    // multi-asset sweep cannot end up with N slightly different windows.
    if now_secs < 0 {
        let refusal =
            RefusalBackfillBin::ClockBeforeEpoch { why: format!("{now_secs}s from the epoch") };
        eprintln!("{}", refusal.rendered());
        return ExitCode::FAILURE;
    }

    // The PANEL shape: ad-hoc only, no ladder — it fetches open-interest hours, not a
    // cohort ladder, so every ladder/schedule flag is a usage error with it.
    if panel {
        if schedule
            || days.is_some()
            || axis_arg.is_some()
            || grading_arg.is_some()
            || catch_up.is_some()
        {
            let refusal = RefusalBackfillBin::VikedataPanelWithLadder;
            eprintln!("vikedata_backfill: {} (see --help)", refusal.rendered());
            return ExitCode::from(2);
        }
        let (Some(s), Some(e)) = (start.as_deref(), end.as_deref()) else {
            let refusal = RefusalBackfillBin::VikedataPanelNeedsRange;
            eprintln!("vikedata_backfill: {} (see --help)", refusal.rendered());
            return ExitCode::from(2);
        };
        let (Some(start_secs), Some(end_secs)) =
            (parse_window_boundary_secs(s), parse_window_boundary_secs(e))
        else {
            let refusal = RefusalBackfillBin::VikedataPanelNotADate;
            eprintln!("vikedata_backfill: {} (see --help)", refusal.rendered());
            return ExitCode::from(2);
        };
        if end_secs <= start_secs {
            let refusal = RefusalBackfillBin::VikedataPanelEndNotAfterStart;
            eprintln!("vikedata_backfill: {}", refusal.rendered());
            return ExitCode::from(2);
        }
        // `--asset` is required but with `--schedule`, which the panel refused above.
        let Some(asset) = asset.as_deref() else { return ExitCode::from(2) };
        return run_panel(
            env,
            store_arg.as_deref(),
            api_base_arg.as_deref(),
            asset,
            &exchange,
            start_secs,
            end_secs,
        );
    }
    let plan = match resolve_plan(
        &WindowArgs {
            schedule,
            catch_up: catch_up.as_deref(),
            days: days.as_deref(),
            start: start.as_deref(),
            end: end.as_deref(),
            axis: axis_arg.as_deref(),
            grading: grading_arg.as_deref(),
            since: since.as_deref(),
            until: until.as_deref(),
        },
        now_secs,
    ) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("vikedata_backfill: {} (see --help)", e.rendered());
            return ExitCode::from(2);
        }
    };

    // WHAT this run fetches, decided before any credential, store or network is touched: the one
    // operator-chosen ladder, or the settings rows' polled set.
    let attempts: Vec<Attempt> = match &plan {
        RunPlan::AdHoc { axis, grading, window } => {
            let Some(coin) = asset.clone() else { return ExitCode::from(2) };
            vec![Attempt::Cohort {
                coin,
                ladder: Ladder { axis: *axis, grading: *grading },
                window: *window,
            }]
        }
        RunPlan::Scheduled { windows } => {
            let config = match vike_config::batch_config(env, cwd) {
                Ok(config) => config,
                Err(why) => {
                    eprintln!("{}", RefusalBackfillBin::VikedataSettingsUnread { why }.rendered());
                    return ExitCode::FAILURE;
                }
            };
            match polled(&config, windows, kind.as_deref(), asset.as_deref()) {
                Ok(attempts) => attempts,
                Err(e) => {
                    eprintln!("{}", e.rendered());
                    return ExitCode::FAILURE;
                }
            }
        }
    };
    if attempts.is_empty() {
        // An install whose rows are unset polls nothing, by design; say so on the timer's one line.
        println!(
            "vikedata schedule: venue={exchange} attempts=0 (no config.vikedata_hl_* row names anything to poll)"
        );
        return ExitCode::SUCCESS;
    }

    let root = store_root(store_arg.as_deref(), env);
    let base = api_base(api_base_arg.as_deref());

    let creds = match scoped_credentials(env, &CredentialKeyScope::of(SCOPE)) {
        Ok(creds) => creds,
        Err(e) => {
            eprintln!("vikedata_backfill: {}", e.rendered());
            return ExitCode::FAILURE;
        }
    };
    let api_key = match api_key(&creds) {
        Ok(Some(key)) => key,
        Ok(None) => {
            let refusal = RefusalBackfillBin::VikedataApiKeyMissing { key: API_KEY_ENV };
            eprintln!("{}", refusal.rendered());
            return ExitCode::FAILURE;
        }
        Err(key) => {
            eprintln!("{}", RefusalBackfillBin::CredentialUndeclared { key }.rendered());
            return ExitCode::FAILURE;
        }
    };

    let store = match HistoryStoreDataFusion::open(&root) {
        Ok(s) => s,
        Err(e) => {
            let refusal = RefusalBackfillBin::StoreOpenFailed {
                root: root.display().to_string(),
                why: e.to_string(),
            };
            eprintln!("{}", refusal.rendered());
            return ExitCode::FAILURE;
        }
    };
    let store = Arc::new(store);
    use_project_kept_lists(env);

    let mut failed = 0usize;
    let mut rows_total = 0usize;
    let mut report = |attempt: &Attempt, outcome: AttemptOutcome| match outcome {
        Ok((n, series)) => {
            rows_total += n;
            println!("{n} rows -> {} venue={exchange} symbol={series}", attempt.label());
        }
        Err(refusal) => {
            failed += 1;
            eprintln!("{}", refusal.rendered());
        }
    };
    fetch_attempts(&attempts, &store, (api_key.as_str(), base.as_str()), &exchange, &mut report);

    if matches!(plan, RunPlan::Scheduled { .. }) {
        // One greppable verdict line, because a timer's whole output is what `journalctl` shows.
        println!(
            "vikedata schedule: venue={exchange} attempts={} ok={} failed={failed} rows={rows_total}",
            attempts.len(),
            attempts.len() - failed
        );
    }
    if failed > 0 { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}

/// What one [`Attempt`] came to: the rows written and the series they went to, or the refusal.
pub type AttemptOutcome = Result<(usize, String), RefusalBackfillBin>;

/// **Fetch `attempts` into `store`, one after another**: the loop of [`run`], and of the data daemon's keep-fresh
/// scheduler for its `vikedata:hyperliquid` entry (`crates/vike-datahub/src/backfill.rs`'s `vikedata_pass`), so the
/// two write alike. Each coin is filed under its STORE symbol (`store_symbol` over this process's kept lists), and
/// `report` hears each attempt as it ends: the rows written and that series, or the refusal.
///
/// ⚠ EVERY attempt runs. One failing must not starve the others: each is its own commit key (a ladder) or writes only
/// what its series lacks (bars, funding, open interest), so a partial run leaves the store consistent, and the fetch
/// that failed is re-attempted by the next firing while its look-back still covers its day. Aborting here would let
/// one stalled grading (the staleness guard, `vike_backfill::vikedata::ingest`) silently stop collecting what is
/// healthy.
pub fn fetch_attempts(
    attempts: &[Attempt],
    store: &Arc<HistoryStoreDataFusion>,
    (api_key, base): (&str, &str),
    exchange: &str,
    report: &mut dyn FnMut(&Attempt, AttemptOutcome),
) {
    let rec = CohortRecorder::new(store.clone());
    for attempt in attempts {
        let coin = attempt.coin();
        let Some(series) = store_symbol(exchange, coin) else {
            let refusal = RefusalBackfillBin::VikedataAssetUnnamed {
                exchange: exchange.to_string(),
                asset: coin.to_string(),
            };
            report(attempt, Err(refusal));
            continue;
        };
        let written = match attempt {
            Attempt::Cohort { ladder, window, .. } => backfill_cohort(
                &rec,
                api_key,
                base,
                exchange,
                coin,
                &series,
                ladder.axis,
                ladder.grading,
                window,
            )
            .map_err(|e| RefusalBackfillBin::VikedataLadderFailed {
                ladder: ladder.label(),
                start: window.start_secs,
                end: window.anchor_secs,
                why: e.to_string(),
            }),
            Attempt::Bars { interval, start_ms, end_ms, .. } => {
                backfill_ohlcv(store, api_key, base, coin, &series, interval, *start_ms, *end_ms)
                    .map_err(|e| RefusalBackfillBin::VikedataSeriesFailed {
                        what: attempt.label(),
                        start: *start_ms,
                        end: *end_ms,
                        why: e.to_string(),
                    })
            }
            Attempt::Funding { start_ms, end_ms, .. } => backfill_funding(
                store, api_key, base, coin, &series, *start_ms, *end_ms,
            )
            .map_err(|e| RefusalBackfillBin::VikedataSeriesFailed {
                what: attempt.label(),
                start: *start_ms,
                end: *end_ms,
                why: e.to_string(),
            }),
            // The manual `--panel` shape's steps, over the span cut into windows the endpoint answers whole.
            Attempt::OpenInterest { start_ms, end_ms, .. } => {
                vike_data::series_origin(vike_model::StoreKindId::PerpMetrics, exchange)
                    .map_err(|e| RefusalBackfillBin::VikedataSeriesFailed {
                        what: attempt.label(),
                        start: *start_ms,
                        end: *end_ms,
                        why: e.rendered(),
                    })
                    .and_then(|venue| {
                        panel_windows(start_ms / 1_000, end_ms / 1_000).into_iter().try_fold(
                            0,
                            |total, (start_secs, end_secs)| {
                                panel_window(
                                    store, venue, api_key, base, exchange, coin, &series,
                                    start_secs, end_secs,
                                )
                                .map(|(_, _, written)| total + written)
                            },
                        )
                    })
            }
        };
        report(attempt, written.map(|n| (n, series)));
    }
}

#[path = "vikedata_backfill_cli_tests.rs"]
#[cfg(test)]
mod vikedata_backfill_cli_tests;
