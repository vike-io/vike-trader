//! `backtest`'s parameter SEARCH: evaluator, parent run, ledger, report, and the persisted artifact.

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use vike_data::HistoryStore;

use super::persist::search_witness;
use super::run_record::collect_data_fingerprint;
use super::search_flags::return_buckets;
use super::search_run::{
    build_trials_document, open_search_run, search_identity_parts, write_search_run,
};
use super::trials_command::{TrialSort, sort_trials};
use super::{SearchFlags, render_trials};
use crate::run_fingerprint;
use vike_backtest::run::profile::ProfileBacktest;
use vike_backtest::search::driver::{SweepPlan, sweep};
use vike_backtest::search::select;
use vike_backtest::search::trial_ledger;
use vike_model::run_request::keep_trials::KeepTrials;

#[expect(clippy::too_many_arguments)]
pub(super) fn run_search(
    json: bool,
    now_unix_secs: &dyn Fn() -> i64,
    build: Option<vike_runs::BuildStamp<'_>>,
    search: SearchFlags,
    profile: ProfileBacktest,
    profile_toml: String,
    profile_path: String,
    provenance: String,
    store: Arc<dyn HistoryStore + Send + Sync>,
    started_at: i64,
    runs_root: Option<PathBuf>,
) -> ExitCode {
    // The rank LABEL the search's artifact records: `select::objective_for`'s, the one the driver ranks the
    // search by, so the label the search is RANKED by and the label its artifact RECORDS are the same value by
    // construction rather than by two matches agreeing.
    let (_, rank_label) = select::objective_for(search.rank);

    // ⚠ What `super::run` installed from the `VIKE_PARAMSCAN_SEQUENTIAL` pin on its binary's
    // environment map, read once here rather than inside the library adapters.
    //
    // ⚠ TPE is handed whatever this resolves. The output is byte-identical BY THE POOL RULE, not by
    // the exec value: `SearchEvaluatorStore::evaluate` enters rayon only when
    // `exec == Parallel && batch.len() > 1`, and `SearchTpe::search` submits width-1 batches because
    // each proposal reads the whole observation history.
    let exec = vike_backtest::search::paramscan::paramscan_execution();

    let (method_name, seed, budget) = search_identity_parts(&search.method);
    // THE ONE STORE READ A SEARCH PERFORMS, and it now answers TWO questions.
    //
    // ⚠ **This used to be a witness-only walk, and the second answer is FREE.** A search has
    // always paid one `list_series` plus one manifest parse per series for its resume witness;
    // [`collect_data_fingerprint`] costs exactly that since `series_facts`
    // merged the coverage and commits reads into one parse. So the RECORD is collected here and
    // BOTH the witness ([`data_witness`], a pure rendering of it) and the run's INPUT ADDRESS
    // fall out of the same walk. Nothing was hoisted: the single-run call site is still below
    // this branch, for the reason its own doc gives.
    //
    // ⚠ A failure is a `null` witness and an ABSENT address, and the two postures are different on
    // purpose. A store that cannot be inventoried must never compare EQUAL to anything, including to
    // itself, so a resume against it is refused rather than silently reusing scores over data nobody
    // can witness — that is what `SearchIdentity::differences` does with a `null` witness. An
    // ADDRESS is the opposite: an un-inventoried slice must be ABSENT rather than DIFFERENT
    // (`crate::run_fingerprint`'s module doc and `crates/vike-trader/src/cmd/backtest/read/gate.rs`'s both
    // rest on it), so the manifest records `fingerprint: null` and the id keeps its pid form.
    // A store fault therefore costs a search its baseline comparison and never fabricates one.
    //
    // The line names it once; it does not fail the search, which persisting never does.
    let (store_data, search_data, input_address) =
        match collect_data_fingerprint(&*store, &profile, &provenance) {
            Ok(fp) => {
                let addr = run_fingerprint::input_fingerprint(&profile_toml, &fp);
                // One more walk, only for a profile that set a key [`search_witness`] names. It
                // costs a resume, never the address, which is over the price lanes and the inputs.
                let witness = search_witness(&fp, &profile, &*store)
                    .inspect_err(|why| {
                        eprintln!(
                            "backtesthub: the search's data could not be witnessed — {why}. It is \
                             recorded as `null`, so this search can be resumed by nothing"
                        );
                    })
                    .ok();
                (witness, Some(fp), Some(addr))
            }
            Err(why) => {
                eprintln!(
                    "backtesthub: the search's data could not be witnessed — {why}. It is \
                     recorded as `null`, so this search can be resumed by nothing, and the run \
                     is NOT addressed"
                );
                (None, None, None)
            }
        };
    let identity = trial_ledger::SearchIdentity {
        // Re-read rather than retained: `ProfileBacktest::from_path_with_text` keeps the TEXT
        // for the single-run record, but a search must address the FILE as it is now, and a
        // file that will not re-read cannot be proved unchanged — which is what its `null` means
        // and why `SearchIdentity::differences` refuses it on both sides.
        profile_fnv1a64: std::fs::read(&profile_path)
            .ok()
            .map(|b| vike_utility::fnv::fnv1a64_hex(&b)),
        profile_name: profile.name.clone(),
        // The run's ONE provenance (see `provenance` above): the datahub's address.
        store: provenance.clone(),
        store_data,
        build: build.and_then(|b| b.git_sha).map(str::to_string),
        method: method_name.to_string(),
        // `rank_label` is `select::objective_for`'s, the label the driver ranks by (see above).
        rank_by: rank_label,
        seed,
        budget,
        // What the strategy reads by name (decision 0271), when the data could be collected; a
        // search whose data could not be is refused by its `null` `store_data` anyway.
        inputs: search_data
            .iter()
            .flat_map(|fp| &fp.inputs)
            .map(run_fingerprint::DataFingerprintInput::reading)
            .collect(),
        // The code the points ran: the profile names the file, never its text.
        strategy_sha256: profile.strategy_identity().1,
    };

    // The parent run, opened BEFORE the search — the ledger is written as trials complete, so
    // it needs a directory to be written into.
    let parent = match runs_root
        .as_deref()
        .ok_or_else(|| "no project directory above the working directory".to_string())
        .and_then(|root| {
            open_search_run(
                identity.clone(),
                search.keep,
                search.resume.as_deref(),
                root,
                started_at,
                input_address.as_deref(),
            )
        }) {
        Ok(run) => Some(run),
        // ⚠ TWO postures, and the difference is what was ASKED FOR. A MINT that fails is a run
        // that cannot be saved — persisting is additive, so it is named and the search proceeds.
        // A RESUME that fails is a request that cannot be honoured: continuing as a fresh
        // search would silently redo the work the operator was trying to avoid, and would look
        // like success.
        Err(why) if search.resume.is_some() => {
            eprintln!("backtesthub: {why}");
            return ExitCode::from(2);
        }
        Err(why) => {
            eprintln!("backtesthub: search NOT saved — {why}");
            None
        }
    };

    // ⚠ `None` under `--keep-trials none` OR when the parent could not be opened — in both
    // cases the recorder evaluates exactly as the bare evaluator would and writes nothing.
    //
    // ⚠ **Keyed on [`KeepTrials::keeps_ledger`], never on `== Scalars`.** This matched the
    // `Scalars` variant by NAME until `returns` existed, and the `_ => None` arm would then
    // have silently made a `--keep-trials returns` search write no ledger at all — the one
    // failure that mode must not have, since it is `scalars` PLUS a matrix rather than instead
    // of one. That is also what `reopen_search_run`'s twin check is keyed on, so the writer and
    // the resumer agree by construction.
    let ledger = match parent.as_ref() {
        Some(p) if search.keep.keeps_ledger() => Some(p.path.clone()),
        _ => None,
    };

    // The warm cache. Read from the parent's own ledger — the SAME directory the recorder is
    // about to append to — because a resume continues the run rather than minting a second.
    //
    // ⚠ `latest_by_n` first: a previous resume may have re-evaluated a line its cache missed,
    // and the LATER record is the one that process actually computed.
    let warm = match (search.resume.as_deref(), parent.as_ref()) {
        (Some(_), Some(p)) => match trial_ledger::read_trials(&p.path) {
            Ok(read) => {
                if !read.unreadable.is_empty() {
                    // Named, never fatal: a torn line costs its own trial a re-evaluation and
                    // nothing else, which is exactly what JSON Lines buys.
                    eprintln!(
                        "backtesthub: {} ledger line(s) in {} did not parse and will be \
                         re-evaluated",
                        read.unreadable.len(),
                        p.run_id
                    );
                }
                let (trials, _superseded) = trial_ledger::latest_by_n(read.trials);
                vike_backtest::search::trials::warm_from(&trials)
            }
            Err(e) => {
                eprintln!("backtesthub: the ledger could not be read — {e}; nothing is reused");
                std::collections::HashMap::new()
            }
        },
        _ => std::collections::HashMap::new(),
    };
    let resuming = search.resume.is_some();

    // THE sweep driver (`vike_backtest::search::driver`), the one the backtesthub's search runs too: the
    // evaluator `(method, rank)` implies, the floor and the progress stream this binary resolved, the trial
    // matrix `--keep-trials returns` arms (`search_flags::return_buckets`, the one mapping from the flag), and
    // the trial recorder over the ledger and the warm cache.
    //
    // ⚠ The recorder DECORATES the evaluator rather than replacing it: with an empty warm cache it hands
    // the inner evaluator the original batch verbatim and returns its answer untouched, which is what
    // keeps a recorded search byte-identical to an unrecorded one. The floor and the progress stream are
    // NO-OPS at their defaults (`select::arm_observers`), so a search that wrote neither flag is
    // byte-identical to one from before they had doors.
    let plan = SweepPlan {
        method: search.method,
        rank: search.rank,
        exec,
        floor: search.floor,
        progress: search.progress,
        buckets: return_buckets(search.keep),
        cancel: None,
        ledger,
        warm,
        keep_results: false,
    };
    let swept = match sweep(&profile, Arc::clone(&store), plan) {
        Ok(swept) => swept,
        Err(e) => {
            eprintln!("backtesthub: paramscan run failed: {e}");
            return ExitCode::FAILURE;
        }
    };
    // Read after the work and before the terminal, so it measures the SEARCH.
    let finished_at = now_unix_secs();
    let tally = swept.tally;
    if let Some(why) = swept.ledger_error.as_deref() {
        // ONE line however many appends failed: a directory that stopped accepting writes fails
        // every one of them, and an operator needs the reason, not the count of repetitions.
        eprintln!(
            "backtesthub: {} trial(s) were NOT written to the ledger — {why}",
            tally.write_failures
        );
    }

    // **The anti-overfitting statistics, stamped by the driver over the RANKED rows**
    // (`ParamscanReport::overfit`): row 0 is the winner whose Sharpe is deflated.
    //
    // ⚠ `None` under every mode but `--keep-trials returns`, and also whenever the matrix was
    // not measurable (every trial failed, the range was too short to give `T >= splits`, or the
    // search passed `OVERFIT_TRIALS_MAX` trials). An absent block is the honest answer: a zeroed one
    // would read as "assessed, and clean".
    let overfit = swept.report.overfit.clone();
    if search.keep == KeepTrials::Returns && overfit.is_none() {
        // Named rather than silent: an operator who typed `--keep-trials returns` is owed the
        // reason their report.json carries no `overfit` block, and every cause is a property of
        // the search rather than a fault.
        eprintln!(
            "backtesthub: no overfit statistics — no trial retained a usable return vector, the \
             range gives fewer than {} buckets to split, or the search ran more than {} trials. A \
             resumed search's REUSED trials carry a score rather than a curve and contribute none",
            vike_backtest::search::optimize::DEFAULT_CSCV_SPLITS,
            vike_backtest::search::optimize::OVERFIT_TRIALS_MAX
        );
    }
    let (sweep_report, summary) = (swept.report, swept.summary);

    // ⚠ The ANSWER is resolved before the WRITE and independently of it. On a resume this
    // document IS the output, and while the two were one call a full disk handed the operator
    // empty stdout with exit 0 — see [`build_trials_document`]. The write itself goes back
    // BELOW the print, which is [`persist_run`]'s posture and now this path's too.
    let document = match parent.as_ref() {
        Some(run) => match build_trials_document(run, &identity, search.keep, tally, overfit) {
            Ok(doc) => Some(doc),
            Err(why) => {
                eprintln!("backtesthub: the trial ledger could not be resolved — {why}");
                None
            }
        },
        None => None,
    };

    // The METHOD's own cost line, on stderr so a `--json` stdout stays a clean document, and
    // BEFORE the report — where both hand-written copies printed theirs. euler's is
    // `SearchEulerBudget`'s `Display` and tpe's is the line `SearchTpe::search` now assembles from its
    // own config and its own ranked rows; the grid says nothing, exactly as before.
    if let Some(line) = summary {
        eprintln!("{line}");
    }

    // ONE serialize-or-print tail. The tpe arm copied this block WHOLESALE before its early
    // `return`; that copy and that `return` are gone.
    //
    // ⚠ WHAT A RESUME PRINTS IS DIFFERENT, and the reason is what a reused row HOLDS. A cache
    // hit answers with `report: None` (`search::trials::TrialWarm` carries a SCORE, not a
    // report — see that type for why rebuilding one from the ledger would print a number the
    // original run did not compute), and `vike_analytics::paramscan::ParamscanReport`'s `Display` renders any
    // row with `report: None` as `FAILED: {error}`. So a resumed run's sweep report would print
    // every reused trial as a failure. The ledger is the complete answer and this is the same
    // renderer `backtest trials` uses — one implementation, two entry points.
    //
    // A FRESH search's stdout is UNTOUCHED: `crates/vike-trader/src/cmd/backtest.rs`'s `--local`
    // arm prints it verbatim and `scripts/cli_mcp_smoke.sh` asserts on `.rows`.
    if resuming {
        // ⚠ A resume whose ANSWER could not be produced is a FAILURE, never a silent success.
        // Reachable only when the ledger this process just appended to became unreadable — a
        // genuine fault, already named above. Exiting 0 with empty stdout here is what the
        // `--local` arm would forward to a `--json` consumer as a zero-byte document.
        let Some(document) = document.as_ref() else {
            eprintln!(
                "backtesthub: --resume produced no answer — the resumed run's ledger could not be \
                 resolved, so there is nothing to print. The search itself ran; \
                 `vike-backend backtesthub trials {}` reads whatever reached disk",
                parent.as_ref().map(|p| p.run_id.as_str()).unwrap_or("<id>")
            );
            return ExitCode::FAILURE;
        };
        if json {
            match serde_json::to_string_pretty(document) {
                Ok(json) => println!("{json}"),
                Err(e) => {
                    eprintln!("backtesthub: failed to serialize the trials document: {e}");
                    return ExitCode::FAILURE;
                }
            }
        } else {
            let rows = sort_trials(document, TrialSort::Score, None);
            print!("{}", render_trials(document, &rows));
        }
    } else if json {
        match serde_json::to_string_pretty(&sweep_report) {
            Ok(json) => println!("{json}"),
            Err(e) => {
                eprintln!("backtesthub: failed to serialize paramscan report: {e}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        print!("{sweep_report}");
    }

    // ⚠ **AFTER printing, and never fatal** — [`persist_run`]'s posture, which this path now
    // shares: the search has already handed the operator its numbers by the time this runs.
    let saved = match (parent.as_ref(), document.as_ref()) {
        (Some(run), Some(doc)) => match write_search_run(
            run,
            &profile,
            &profile_path,
            &provenance,
            &identity,
            search.keep,
            build,
            started_at,
            finished_at,
            doc,
            search_data.as_ref(),
            input_address.as_deref(),
            sweep_report.rows.first().and_then(|row| row.report.as_ref()),
        ) {
            Ok(dir) => Some(dir),
            Err(why) => {
                eprintln!("backtesthub: search NOT saved — {why}");
                None
            }
        },
        _ => None,
    };

    if let Some(dir) = saved.as_ref() {
        // ⚠ The reuse half of this line is what makes `--resume` FALSIFIABLE from the outside:
        // without it every assertion about a resumed ledger would also pass on a binary that
        // ignored the flag. `tally.evaluated` counts every candidate the searcher asked about,
        // reused ones INCLUDED, so the freshly-computed count is the difference.
        let resumed = if resuming {
            format!(
                ", resumed {} reused / {} evaluated",
                tally.reused,
                tally.evaluated - tally.reused
            )
        } else {
            String::new()
        };
        eprintln!("backtesthub: search saved to {}{resumed}", dir.display());
    }

    ExitCode::SUCCESS
}
