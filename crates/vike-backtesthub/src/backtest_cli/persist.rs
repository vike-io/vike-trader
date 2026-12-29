//! The run manifest's shared `detail` halves (data, realism), the strategy text a run keeps, and a search's data
//! WITNESS.

use crate::run_fingerprint;
use vike_backtest::run::profile::ProfileBacktest;
use vike_data::HistoryStore;

/// The text of `profile`'s one `[strategy]` file as the run read it (`ProfileStrategy::read_file`), for both local
/// producers' runs to keep (`vike_runs::SOURCE_FILE`); `None` for a portfolio (`[[mounts]]`: one run keeps one text).
pub(super) fn strategy_text_of(profile: &ProfileBacktest) -> Option<&str> {
    profile.strategy.as_ref()?.source.as_ref().map(|source| &*source.text)
}

/// The `data` half of a run manifest's `detail` — what slice was loaded and, when the producer
/// could ask, what the store held for it.
///
/// Factored out of [`persist_run`]'s literal rather than written twice: [`finish_search_run`]
/// answers the same question about the same profile, and two copies of these keys would drift the
/// first time either changed.
///
/// ⚠ **`store` is deliberately NOT folded in here**, even though both producers also record it. It
/// sits one level UP, beside `strategy` and `build`, in the document `persist_run` has been writing
/// since before this function existed — moving it inside `data` to make one tidier helper would
/// change the shape of a document already on people's disks for no reader's benefit. The search
/// producer spells the same one-line key at the same level, which is what keeps the two manifests
/// the same SHAPE rather than merely sharing a function.
///
/// `data` is `None` for a producer that could not inventory the store, and for nothing else.
///
/// ⚠ **A SEARCH used to be permanently that producer and is not any more.** The claim here was that
/// `collect_data_fingerprint` costs two manifest parses per series, so a search — which is about to
/// run hundreds of backtests — could not afford it and recorded `data.fingerprint: null` with a
/// pid-form run id. `HistoryStoreDataFusion::series_facts` removed the second parse, and a search was
/// already paying the first one for `vike_backtest::search::trial_ledger::SearchIdentity::store_data`, so both
/// producers fill this in now for the same one-parse-per-series price. The single-run call site is
/// still BELOW the sweep branch; nothing was hoisted.
///
/// What a resume compares is still `SearchIdentity` rather than this — it witnesses the ingest
/// COMMIT KEYS, which the ADDRESS deliberately excludes, so the two answer different questions and
/// neither replaces the other.
pub(super) fn run_detail_data(
    profile: &ProfileBacktest,
    data: Option<&run_fingerprint::DataFingerprint>,
) -> serde_json::Value {
    serde_json::json!({
        "kind": profile.data.kind.word(),
        "interval": profile.data.interval,
        "from": profile.data.from,
        "to": profile.data.to,
        // An older manifest's `"venue:symbol"` text reads as the same value (`vike_runs::RunDataSeries`).
        "series": run_series(profile),
        // The fingerprint NESTS under `data` beside the slice it describes, so a reader that
        // already knows where to look for the window finds the bytes there too. `null` when this
        // producer had no store to ask.
        "fingerprint": data,
    })
}

/// What `profile` loads, each series as its venue and its symbol: `resolved_series`, so BOTH profile spellings
/// (`venue` x `symbols` and the cross-venue `[[data.series]]` array) record the same thing. A manifest's
/// `detail.data.series` ([`run_detail_data`]) and a runs list's series ([`run_listing`]) alike.
fn run_series(profile: &ProfileBacktest) -> Vec<vike_runs::RunDataSeries> {
    let series = profile.data.resolved_series().into_iter();
    series.map(|s| vike_runs::RunDataSeries { venue: s.venue, symbol: s.symbol }).collect()
}

/// **What the runs list shows of a backtest of `profile`** (decision 0331, `vike_runs::RunListing`): the series it
/// loads, its bar interval and its window. A bound the profile leaves open (a Studio slice with no edge) or that does
/// not read is absent; the units and the numbers are the producer's to add ([`run_figures`]).
pub(crate) fn run_listing(profile: &ProfileBacktest) -> vike_runs::RunListing {
    let window = profile.range().unwrap_or_default();
    vike_runs::RunListing {
        series: run_series(profile),
        interval_ms: vike_marketdata::interval::interval_ms(&profile.data.interval),
        from_ms: window.start,
        to_ms: window.end,
        ..vike_runs::RunListing::default()
    }
}

/// **A backtest's numbers in the runs list** (decision 0331): `results`' own (`TradingResults` is the backtest family's
/// one set of numbers, decision 0031's R6). A curve, a walk's share of profitable steps and a permutation's p-value
/// are the producer's to add.
///
/// ⚠ The win rate is the one the report shows AFTER COSTS, its closed-trade block's `all.percent_profitable`, never
/// `TradingResults::win_rate` (gross price PnL, before commissions): a run whose commissions turn winners into losers must not list
/// 60% beside a report of 55%. A run without that block (`report.closed_trades_statistics = false`, a walk's stitched `overall`)
/// lists none.
pub(crate) fn run_figures(
    results: &vike_analytics::results::TradingResults,
) -> vike_runs::RunFigures {
    vike_runs::RunFigures {
        total_return: Some(results.total_return),
        max_drawdown: Some(results.max_drawdown),
        win_rate: results.closed_trades.as_ref().map(|closed| closed.all.percent_profitable),
        sharpe: Some(results.sharpe),
        n_trades: u64::try_from(results.n_trades).ok(),
        ..vike_runs::RunFigures::default()
    }
}

/// `equity` as a listed curve's points (`vike_runs::RunFigures::curve`, `f32`): the writer thins it to the list's
/// bound (`vike_runs::RunWriter::listing`).
pub(crate) fn listed_curve(equity: &[f64]) -> Vec<f32> {
    // A listed curve is drawn, never recomputed from: `f32` is its precision (240 bytes a row).
    equity.iter().map(|&point| point as f32).collect()
}

/// **The KEPT instrument rows the run read** (`vike_runs::RunManifest::kept_rows`): the row of each series the
/// profile loads and of each strategy input the store was asked for (`data`'s inputs), each once in that order.
/// Empty for a run no door handed the lists (`ProfileBacktest::kept`), and for one whose venues keep none.
pub(super) fn kept_rows_read(
    profile: &ProfileBacktest,
    data: Option<&run_fingerprint::DataFingerprint>,
) -> Vec<vike_model::Instrument> {
    let series = profile.data.resolved_series().into_iter().map(|s| (s.venue, s.symbol));
    let inputs = data.into_iter().flat_map(|d| &d.inputs).map(|i| &i.series.id);
    let mut read: Vec<vike_model::Instrument> = Vec::new();
    for (venue, symbol) in series.chain(inputs.map(|id| (id.venue.to_string(), id.symbol.clone())))
    {
        if let Some(row) = profile.kept.row(&venue, &symbol)
            && !read.contains(row)
        {
            read.push(row.clone());
        }
    }
    read
}

/// The `realism` half of a run manifest's `detail`: the COST MODEL, in the keys a LISTING needs.
///
/// ⚠ **The words and the digest, not the whole stamp, and that asymmetry is the point.** The full
/// resolved key set is in `report.json` (`vike_analytics::results::TradingResults::realism`), which
/// is where a reader goes to compare two runs key by key. The manifest's job is the one a listing
/// does without opening anything else — "is this run comparable to the other forty", and above all
/// "what was it charged" — so it carries the stamp's words and a one-line summary and nothing more.
/// Repeating forty keys in a second document per run would buy no reader anything and would make
/// the two documents a pair somebody has to keep in step.
///
/// Factored out for the same reason as [`run_detail_data`]: two producers write it (a run stamps
/// with `realism_stamp_of_run`, a search its base profile with `realism_stamp`), and two copies of
/// these keys would drift the first time either changed.
pub(super) fn run_detail_realism(stamp: &vike_analytics::RealismStamp) -> serde_json::Value {
    serde_json::json!({
        // The RELEASED key (released JSON only gains fields): the reason when every fill was free,
        // else `null`. A run that states no commission pays the venue's table by each symbol's kept row, so it is
        // free only where no row charges and it states no slippage.
        "frictionless": stamp.charged_nothing,
        "digest": stamp.digest(),
        // What the run was charged, in words (`vike_analytics::realism::RealismStampCosts`).
        "charged": stamp.charged,
    })
}

/// `detail` with a VECTOR run's label, `engine`: the key the daemon's saved run writes
/// (`crates/vike-backtesthub/src/backtesthub_server/saved_run.rs`'s `detail_of`), what a listing marks the run by
/// (`vike-trader backtest ls`). An event run's detail is returned as it came, so no manifest written before the label
/// differs from one written now. Both producers' details pass through here ([`run_detail_realism`]'s two).
pub(super) fn run_detail_engine_labelled(
    mut detail: serde_json::Value,
    stamp: &vike_analytics::RealismStamp,
) -> serde_json::Value {
    let engine = stamp.engine();
    if !engine.is_events() {
        detail[vike_analytics::ENGINE_LABEL] = serde_json::json!(engine.word());
    }
    detail
}

/// What the store HELD for every series this search's profile resolves to — the witness
/// `vike_backtest::search::trial_ledger::SearchIdentity::store_data` carries, and the input `--resume`'s gate needs
/// in order to be sound at all.
///
/// # Why this exists, in one sentence
///
/// The store PATH is not the store. Without this, a search killed at trial 60 of 200, a backfill or
/// a corrected re-fetch inside the profile's own `[data] from/to`, and a `--resume` would rank 60
/// cached scores computed on dataset A against 140 computed on dataset B — no error, no warning,
/// and no field in any persisted document from which a reader could detect it afterwards.
/// `SearchIdentity`'s own doc carries the argument in full.
///
/// # ⚠ It costs NOTHING, because it is a RENDERING rather than a read
///
/// **This used to walk the store itself** — one `list_series` plus one `series_commits` per series
/// — and the argument for a second walk was that [`collect_data_fingerprint`] cost TWO manifest
/// parses per series where this cost one. That is no longer true: `HistoryStoreDataFusion::series_facts`
/// answers coverage and commits from ONE parse, so the collector costs exactly what this walk cost,
/// and everything this function needs is already in the record the collector returns. The witness
/// is now a pure function of [`run_fingerprint::DataFingerprint`], which is why it takes one.
///
/// ⚠ **The rendered TEXT is byte-identical to what the walk produced**, and that is load-bearing
/// rather than tidy: `store_data` is compared as a STRING by
/// `vike_backtest::search::trial_ledger::SearchIdentity::differences`, so a search started by an older binary must
/// still be `--resume`-able by this one. `coverage: None` is exactly the `!held` case the walk
/// tested, and `commits`/`commits_len` are the same bounded prefix and true count it wrote.
///
/// The one behaviour that did NOT move with it is the DIAGNOSTIC: the collector's failure reaches
/// stderr as `run NOT addressed` on the single-run path, and the search's call site still prints
/// its own line naming the witness. A search has never printed the single-run wording and still
/// does not.
///
/// # What it CATCHES and what it MISSES — both stated
///
/// It is the INGEST COMMIT KEYS: the store's own record of who wrote each series, appended by every
/// write. A backfill that adds a day, a re-fetch that replaces a corrected day and a delete all
/// move it — including the re-fetch case, which a coverage-based witness (rows, dates, first/last
/// ts) would MISS whenever the corrected day has the same shape as the day it replaced. That is why
/// the commits are the witness here even though
/// `crate::run_fingerprint::DataFingerprintSeries::commits` is deliberately NOT part of the run
/// ADDRESS.
///
/// ⚠ **The accepted cost of that choice**, from the same place:
/// `crates/vike-store/src/datafusion_hist/manifest.rs`'s `rebuild_manifest` re-derives keys from part
/// footers and can come back with FEWER than the data was written with. So a manifest rebuild can
/// move this witness without the data moving, and a resume is then REFUSED that need not have been.
/// That is the safe direction — a needless re-run costs time, a wrong reuse costs the answer — and
/// it is why the refusal message names a rebuild-shaped cause rather than asserting a data change.
///
/// ⚠ The keys are bounded by `crate::run_fingerprint::bound_commits`, so a series with a long flush
/// log contributes a bounded prefix plus its true length: an actively-recorded group still moves the
/// witness on its very next write, and the witness itself cannot grow without limit.
///
/// An input's series (decision 0271) is witnessed the same way, one `input <series>` line keyed by
/// the series it reads (the lane included), so a re-import of a lane refuses a resume as a backfill of
/// a price lane does. WHICH series the strategy reads under which name is
/// `vike_backtest::search::trial_ledger::SearchIdentity::inputs`, with its own refusal sentence. No input: no
/// line, the bytes an older binary wrote.
///
/// A conversion pair (decision 0243, `account.conversion`) is witnessed the same way, one
/// `conversion "<QUOTE>" <series>` line, so a re-import or a backfill of the pair refuses a resume
/// instead of ranking scores booked at two rates. Which pair the profile names is in its bytes
/// (`SearchIdentity::profile_fnv1a64`). No pair: no line.
pub(super) fn data_witness(data: &run_fingerprint::DataFingerprint) -> String {
    let mut lines: Vec<String> = data.series.iter().map(witness_line).collect();
    lines.extend(
        data.inputs.iter().map(|i| format!("input {:?}{}", i.read, witness_facts(&i.series))),
    );
    lines.extend(data.conversions.iter().map(|c| {
        format!("conversion {:?} {:?}{}", c.quote_currency, c.read, witness_facts(&c.series))
    }));
    joined_witness_lines(lines)
}

/// One series' witness line.
fn witness_line(s: &run_fingerprint::DataFingerprintSeries) -> String {
    let mut line = format!(
        "series {} {} {} {} {}",
        s.id.kind,
        s.id.venue,
        if s.id.symbol.is_empty() { "-" } else { &s.id.symbol },
        s.id.group.as_deref().unwrap_or("-"),
        s.id.interval.map_or_else(|| "-".to_string(), |i| i.to_string()),
    );
    line.push_str(&witness_facts(s));
    line
}

/// What a witness line says the store held of a series: ` absent`, or ` commits N` and the keys.
fn witness_facts(s: &run_fingerprint::DataFingerprintSeries) -> String {
    use std::fmt::Write;
    let mut line = String::new();
    match &s.coverage {
        // The store holds no such series — a REAL state, and a DIFFERENT one from a series that
        // exists and is empty. It is also the state a later seed or backfill moves AWAY from,
        // which is exactly what this witness is for. `coverage: None` is the collector's own
        // spelling of it, decided against the store's INVENTORY rather than against an
        // all-zero manifest fold (see [`collect_data_fingerprint`]).
        None => line.push_str(" absent"),
        Some(_) => {
            // ⚠ `commits_len` rather than `commits.len()`: the TRUE count, before
            // `run_fingerprint::bound_commits` truncated the prefix. An actively-recorded group
            // moves the witness on its very next write even past the bound, and the witness
            // itself cannot grow without limit.
            let _ = write!(line, " commits {}", s.commits_len);
            for key in &s.commits {
                let _ = write!(line, " {key}");
            }
        }
    }
    line
}

/// SORTED, so the order the loader happened to list series in cannot move the witness — the same
/// rule `run_fingerprint::DataFingerprint::canonical` states for the address.
fn joined_witness_lines(mut lines: Vec<String>) -> String {
    lines.sort();
    let mut out = String::new();
    for line in lines {
        out.push_str(&line);
        out.push('\n');
    }
    out
}

/// What `vike_backtest::search::trial_ledger::SearchIdentity::store_data` records: [`data_witness`], then
/// everything else this search's scores are computed from that is neither the profile's bytes nor
/// a price lane.
///
/// A funding history (`run.attach_funding`) and a detail tape (`data.detail_interval`) are store series
/// [`data_witness`]'s input leaves out on purpose, because it also feeds the run ADDRESS; a winners
/// file (`[exchange.resolution].path`) is not in the store at all, and neither is the instrument grid
/// (`exchange.snap_to_properties`): each series' KEPT row's (`vike_backtest::run::KeptRows::grids`, decision
/// 0337), witnessed as it was read. Without these, a resume after a funding backfill, a corrected winners file
/// or a refreshed list that moved a grid ranks old scores against new with no error.
///
/// ⚠ **Each is added ONLY when its key is set, and with none set this reads nothing and answers
/// [`data_witness`]'s bytes**, because `store_data` is compared as a string: a search started by an
/// older binary over such a profile must stay resumable. A search that DID set one, started by an
/// older binary, is refused once: the safe direction, as [`data_witness`]'s doc argues.
///
/// The run ADDRESS does not move: [`collect_data_fingerprint`] and
/// `run_fingerprint::input_fingerprint` are not touched by any of this.
///
/// An `Err` is an input that could not be read, which the caller records as a `null`
/// `vike_backtest::search::trial_ledger::SearchIdentity::store_data` (a witness that never compares equal).
pub(super) fn search_witness(
    data: &run_fingerprint::DataFingerprint,
    profile: &ProfileBacktest,
    store: &dyn HistoryStore,
) -> Result<String, String> {
    let mut witness = data_witness(data);
    let extra = vike_backtest::run::data_plan::auxiliary_series(profile);
    if !extra.is_empty() {
        let held =
            store.list_series().map_err(|e| format!("the store could not list its series: {e}"))?;
        let mut lines = Vec::with_capacity(extra.len());
        for (id, _) in extra {
            let mut series = run_fingerprint::DataFingerprintSeries {
                id,
                coverage: None,
                commits: Vec::new(),
                commits_len: 0,
            };
            if held.contains(&series.id) {
                let (coverage, commits) = store
                    .series_facts(&series.id)
                    .map_err(|e| format!("the store could not read {:?}: {e}", series.id))?;
                series.coverage = Some(coverage);
                (series.commits, series.commits_len) = run_fingerprint::bound_commits(commits);
            }
            lines.push(witness_line(&series));
        }
        witness.push_str(&joined_witness_lines(lines));
    }
    // The grid a snapping run's fills round on, each slot's as its kept row states it (one line a slot, in
    // series order); a venue's symbol its list holds no row of is the run's refusal, so it cannot be witnessed either.
    if profile.exchange.snap_to_properties {
        for (slot, grid) in profile.kept.grids(&profile.data.resolved_series())? {
            witness.push_str(&format!("grid {slot} {grid:?}\n"));
        }
    }
    let winners = profile.exchange.resolution.as_ref();
    if let Some(file) = winners.and_then(|r| r.winners_file(profile.base_dir.as_deref())) {
        let bytes = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        witness.push_str(&format!("winners {}\n", vike_utility::fnv::fnv1a64_hex(&bytes)));
    }
    Ok(witness)
}
