//! What a single run's RECORD is built from: the data fingerprint, the bounded series, the trades.

use vike_data::HistoryStore;

use crate::run_fingerprint;
use vike_backtest::run::profile::ProfileBacktest;

/// Read what the store holds for every series this profile will load, for every input its
/// strategy reads (decision 0271, `run_fingerprint::DataFingerprintInput`) and for every conversion pair
/// it names or the run finds by itself (decision 0243, `run_fingerprint::DataFingerprintConversion`), through the
/// `HistoryStore` trait
/// (`list_series` and `series_facts` are on it since 0084's seventh verb), so a ROUTED store can be
/// fingerprinted.
///
/// # What it costs, and who pays it
///
/// ONE `list_series` walk plus **ONE manifest parse per series** (`series_facts`), plus a
/// `fs::metadata` per part for the byte count. It used to be TWO parses per series — the separate
/// `series_coverage` and `series_commits` calls each folded the same file — and that number was the
/// whole argument for keeping this call BELOW the sweep branch, where a search would have paid it
/// before running hundreds of backtests over a grouped store whose manifest is multi-megabyte.
///
/// ⚠ **BOTH paths call it now, and the placement is unchanged.** The single-run call still sits
/// below the sweep branch; the SEARCH calls it at the point inside that branch where it was already
/// paying one parse per series for [`data_witness`]'s input. So the search's cost is the same
/// parse count it always had, and the run ADDRESS falls out of it — which is why this function was
/// not HOISTED to serve both. Hoisting would also have changed what a search prints: this
/// collector's failure reaches stderr as `run NOT addressed` on the single-run path, and the
/// search's call site keeps its own message naming the witness.
///
/// # ⚠ ABSENT and EMPTY are different answers, and the store alone cannot tell them apart
///
/// `series_facts` folds the series' manifest, and
/// `crates/vike-store/src/datafusion_hist/manifest.rs`'s `read_manifest` maps `ErrorKind::NotFound`
/// to an EMPTY manifest — so a series the store has never heard of comes back as
/// `Ok(SeriesCoverage::default())`, all zeros, indistinguishable from a series that exists and
/// holds nothing. That is not a new observation: `HistoryStoreDataFusion::series_dir_of`'s own doc records
/// the five-bug class it caused, found by pointing the Data Manager at a real 148 MB tape whose
/// entire 37.5 M-row Polymarket group rendered as `0 rows · 0 B`.
///
/// So presence is decided by the store's INVENTORY instead — one `list_series` walk, membership
/// checked against it — and `coverage: None` means the store holds no such series, which is the
/// state `run_fingerprint::DataFingerprint::canonical` renders as `coverage missing` and the reason
/// that field is an `Option` at all. Before this, that arm was unreachable from the only producer
/// in the tree.
///
/// # ⚠ A store error makes the address ABSENT, never DIFFERENT
///
/// With `NotFound` handled above, the remaining ways `series_facts` can fail are a manifest that
/// will not PARSE and a `MANIFEST_FORMAT` mismatch. Swallowing either into `coverage: None` would
/// make the address BUILD-DEPENDENT — a format bump would flip every series to `coverage missing`
/// and move every stored address, orphaning every baseline — which is precisely the property
/// `canonical`'s module doc exists to guarantee. So an error propagates: the caller records NO
/// fingerprint and NO address, which says "this run's inputs could not be addressed" instead of
/// addressing them wrongly.
///
/// ⚠ **It still cannot FAIL A RUN.** A fingerprint is metadata about a run that has not happened
/// yet; [`run`] prints the reason on stderr and runs the backtest anyway, which is the same
/// discipline `vike_runs` states for persisting.
pub(crate) fn collect_data_fingerprint(
    store: &(dyn HistoryStore + Send + Sync),
    profile: &ProfileBacktest,
    // ⚠ **What to RECORD as the provenance of this data: the datahub's ADDRESS.** It was
    // `store_root: &Path` until
    // `docs/decisions/0084-only-the-datahub-touches-the-store.md` routed this path, and a `&Path`
    // here is no longer a fact the caller has: on the wire arm the resolved root is THIS box's
    // default, a directory the run never opened, and recording it would put a confident falsehood
    // in the one document a later reader uses to reproduce the run. `HistoryRoute::label` renders
    // it, so the record and the run's own disclosure cannot disagree.
    store_label: &str,
) -> Result<run_fingerprint::DataFingerprint, String> {
    let range = profile.range().unwrap_or_default();
    // The strategy's inputs (decision 0271), resolved as the run resolves them: it builds the
    // strategy once to ask, as `data.explain` does (a portfolio's every mount, their union). One that
    // cannot be built declares none here, since the run refuses it in its own words and no result this
    // record could describe exists.
    // shortcut: a search whose BASE params cannot build its strategy (a grid supplying a required
    // param) records no input for trials that may read some; resolve per trial if that ever happens.
    let declared = profile.declared_input_names().unwrap_or_default();
    let inputs = vike_backtest::run::data_plan::resolve_inputs(profile, &declared)
        .map_err(|e| format!("the strategy's inputs could not be resolved: {e}"))?;
    // The conversion pairs the profile names (decision 0243), read as the run reads them, and the pair the run picks
    // on a symbol's own venue for a foreign fiat quote no row names (amended 2026-12-21; it reads the candidates'
    // bars to judge them, as the run does). A USDT quote no row names reads none (amended 2026-12-27).
    let mut conversions = vike_backtest::run::profile::resolve_conversions(profile)
        .map_err(|e| format!("the conversion pairs could not be resolved: {e}"))?;
    let held =
        store.list_series().map_err(|e| format!("{store_label} could not list its series: {e}"))?;
    conversions.extend(
        vike_backtest::run::data_plan::picked_conversions(profile, store, &held)
            .map_err(|e| e.to_string())?,
    );

    // A price series and an input's series are recorded alike.
    let facts =
        |id: vike_data::SeriesId| -> Result<run_fingerprint::DataFingerprintSeries, String> {
            if !held.contains(&id) {
                // The store holds no such series. A REAL and reportable state — a tick profile naming a
                // lane that was never recorded — and a DIFFERENT answer from an empty one.
                return Ok(run_fingerprint::DataFingerprintSeries {
                    id,
                    coverage: None,
                    commits: Vec::new(),
                    commits_len: 0,
                });
            }
            // ⚠ **ONE manifest parse, not two.** This was `series_coverage` followed by
            // `series_commits`, and each of those folds the series' manifest INDEPENDENTLY — so the
            // collector parsed a multi-megabyte grouped manifest twice per series. `series_facts`
            // answers both from one parse; the two halves are the same values those accessors return,
            // because they share its fold. That halving is what lets the SEARCH path call this
            // collector at all: a search was already paying one parse per series for its data witness,
            // so it now gets the run ADDRESS for no additional read.
            //
            // The diagnostics merged with the calls. They were two messages naming the same series for
            // two failures of the same parse, and nothing asserted on either.
            let (coverage, commits) = store
                .series_facts(&id)
                .map_err(|e| format!("the store could not read {id:?}: {e}"))?;
            // ⚠ BOUNDED, and `run_fingerprint::MAX_COMMIT_KEYS` carries the arithmetic: a grouped
            // series' log is the whole venue's flush log, which is ~6 MB of JSON for a 30-day window
            // and went into EVERY run directory unbounded. A prefix plus the true count, exactly the
            // shape `vike_runs::MAX_TRADES` / `RunTrades::source_len` already uses for the ledger.
            let (commits, commits_len) = run_fingerprint::bound_commits(commits);
            Ok(run_fingerprint::DataFingerprintSeries {
                id,
                coverage: Some(coverage),
                commits,
                commits_len,
            })
        };

    let series = vike_backtest::run::data_plan::planned_series_ids(profile, &held)
        .into_iter()
        .map(&facts)
        .collect::<Result<Vec<_>, String>>()?;
    let inputs = inputs
        .into_iter()
        .map(|input| {
            let read = input.spec();
            Ok(run_fingerprint::DataFingerprintInput {
                name: input.name,
                read,
                series: facts(input.id)?,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let conversions = conversions
        .into_iter()
        .map(|pair| {
            let read = pair.spec();
            Ok(run_fingerprint::DataFingerprintConversion {
                quote_currency: pair.quote_currency,
                read,
                series: facts(pair.id)?,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;

    Ok(run_fingerprint::DataFingerprint {
        schema: run_fingerprint::DATA_FINGERPRINT_SCHEMA,
        store: store_label.to_string(),
        from_ms: range.start,
        to_ms: range.end,
        series,
        inputs,
        conversions,
    })
}

/// The run's equity SERIES and its diagnostic counters, bounded to `max_samples` points a curve —
/// [`vike_runs::MAX_EQUITY_SAMPLES`] carries the argument for the bound and the residual it accepts; a daemon's answer
/// asks fewer for a run of many slots (`crate::backtesthub_server::saved_run::MAX_ANSWER_SERIES_NUMBERS`).
///
/// ⚠ **ONE stride for every curve.** `equity_timestamp`, each per-symbol curve and the benchmark's are thinned with
/// the SAME stride as `equity_curve`, because their meaning is positional: a per-symbol curve thinned
/// independently would still have a plausible length and would no longer line up by index with the
/// equity it is supposed to explain.
///
/// ⚠ **Per-bar returns are deliberately NOT persisted.** `vike_analytics::metrics::returns` SKIPS
/// zero-denominator steps, so a returns vector is not index-alignable with either vector here —
/// persisting one beside them would be a misaligned artifact by construction. A reader derives
/// returns from `equity` with that same function, which is also the only way its numbers and the
/// report's Sharpe are guaranteed to agree. [`vike_runs::RunSeries`] states this at the type.
pub(crate) fn run_series_from(
    result: &vike_analytics::TradingRecord,
    max_samples: usize,
) -> vike_runs::RunSeries {
    let (equity, stride) = vike_runs::decimate(&result.equity_curve, max_samples);
    // A run directory is a backtest's, so its record carries the simulator's counters; a record that
    // did not would persist them as zero, as a vector kernel's are.
    let none = vike_analytics::TradingRecordSimulator::default();
    let simulator = result.simulator().unwrap_or(&none);

    vike_runs::RunSeries {
        schema: vike_runs::SERIES_SCHEMA,
        equity,
        // A real state, not a gap: `TradingRecord::equity_timestamp` is documented as empty when the
        // producer did not track timestamps (the vector kernels). `RunSeries`'s invariant admits
        // exactly this and nothing between it and "same length".
        equity_timestamp: keep_at_stride(&result.equity_timestamp, stride),
        per_symbol_equity: result
            .per_symbol_curves
            .iter()
            .map(|(symbol, curve)| (symbol.clone(), keep_at_stride(curve, stride)))
            .collect(),
        benchmark_equity: result
            .benchmark_curve
            .as_ref()
            .map(|(_, curve)| keep_at_stride(curve, stride))
            .unwrap_or_default(),
        stride,
        source_len: result.equity_curve.len(),
        diagnostics: vike_runs::RunDiagnostics {
            warmup: simulator.warmup,
            intrabar_both_hit: simulator.intrabar_both_hit,
            stale_deferrals: simulator.stale_deferrals,
            impact_unpriced: simulator.impact_unpriced,
            session_deferrals: simulator.session_deferrals,
            below_min_reversals: simulator.below_min_reversals,
            // The REALISED maker/taker mix and the commission total. Carried rather than declared
            // dropped (`crates/vike-backtest/tests/run_record_completeness.rs`'s first preference)
            // because neither is recoverable from any other document a run writes: `report.json`
            // carries no commission figure at all, and the per-trade `fees` are empty whenever a kernel
            // ran with `build_trades = false`. A run record that could not say what it was charged
            // is the same defect one layer down from the one
            // `docs/decisions/0063-the-studio-optimizer-derives-its-cost-model-and-declares-what-it-cannot.md`
            // ends on the wire.
            maker_fills: simulator.maker_fills,
            taker_fills: simulator.taker_fills,
            commissions_paid: result.commissions_paid,
            dropped: simulator.dropped.clone(),
            dropped_at: simulator.dropped_at.clone(),
        },
    }
}

/// Thin `v` at a stride somebody else DERIVED, keeping the last element the same way
/// [`vike_runs::decimate`] does.
///
/// ⚠ The stride is an ARGUMENT rather than recomputed, and that is the whole point: `equity_timestamp` and
/// every per-symbol curve are positional companions of `equity_curve`, so a second `decimate` call
/// deriving its own stride would produce vectors of plausible length that no longer line up by
/// index with the equity they are supposed to explain — and [`vike_runs::RunSeries::is_aligned`] would
/// then be checking an invariant this function had already broken.
///
/// ⚠ **Stride `0` means KEEP NOTHING and must be handled before the `stride == 1` fast path.**
/// [`vike_runs::decimate`]'s own doc makes `0` the "nothing was kept" answer — the shape a
/// `--keep-series none` flag spells — and this function once spelled its fast path `stride <= 1`,
/// which swallowed `0` and returned the WHOLE vector. That disagreement is silent and it is
/// exactly the failure [`vike_runs::RunSeries::is_aligned`] exists to make visible: `decimate` would
/// hand back an EMPTY `equity` while this kept every timestamp, so the document this build wrote
/// would fail its own invariant — and the flag meant to SUPPRESS the series would have written a
/// LARGER file than keeping it.
pub(super) fn keep_at_stride<T: Copy>(v: &[T], stride: usize) -> Vec<T> {
    if v.is_empty() || stride == 1 {
        return v.to_vec();
    }
    if stride == 0 {
        return Vec::new();
    }
    let mut out: Vec<T> = v.iter().step_by(stride).copied().collect();
    let last = v.len() - 1;
    if !last.is_multiple_of(stride) {
        out.push(v[last]);
    }
    out
}

/// The run's closed-trade LEDGER, bounded as a CHRONOLOGICAL PREFIX —
/// [`vike_runs::MAX_TRADES`] carries the argument for why a ledger may not be sampled.
pub(crate) fn run_trades_from(result: &vike_analytics::TradingRecord) -> vike_runs::RunTrades {
    vike_runs::RunTrades::bounded(&result.trades)
}

/// The forecasts the run's strategy published (book W35), bounded as a CHRONOLOGICAL PREFIX for
/// [`vike_runs::MAX_FORECASTS`]' reason; `None` when it published none, so that run writes no
/// forecasts file and its directory is what it always was.
pub(crate) fn run_forecasts_from(
    result: &vike_analytics::TradingRecord,
) -> Option<vike_runs::RunForecasts> {
    vike_runs::RunForecasts::bounded(&result.forecasts)
}
