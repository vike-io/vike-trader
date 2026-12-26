//! `backtest trials <id>`: the reading verb over a finished (or interrupted) search's ledger.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use super::args::TrialsArgs;
use super::render_trials;
use vike_backtest::search::trial_ledger;
use vike_model::run_request::rank_report::{
    RANK_METRIC_REPORTS, RankMetricReport, rank_metric_report,
};

/// Which field `--sort` ordered by: a field of the trial record itself (`score`, `n`), its trade count,
/// or a rank word's report metric (`vike_model::run_request::rank_report`, the one word-to-key table,
/// which the CLI's `--fail-if` reads too).
///
/// ⚠ A metric key is `vike_analytics::results::TradingResults`'s SERIALIZED field name, because that is
/// what `vike_backtest::search::trial_ledger::TrialRecord::metrics` holds — `serde_json::to_value` of a
/// real report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TrialSort {
    Score,
    N,
    /// `n_trades`, bigger first: a sort field, not a rank word, so the rank table has no row for it.
    Trades,
    /// A rank word's report key and direction.
    Ranked(&'static RankMetricReport),
}

/// The `--sort` words no rank word covers, in the order the usage line lists them first.
const OWN_FIELDS: [(&str, TrialSort); 3] =
    [("score", TrialSort::Score), ("n", TrialSort::N), ("trades", TrialSort::Trades)];

impl TrialSort {
    pub(super) fn names() -> String {
        let ranked = RANK_METRIC_REPORTS.iter().map(|r| r.metric);
        OWN_FIELDS.iter().map(|(n, _)| *n).chain(ranked).collect::<Vec<_>>().join("|")
    }

    fn from_name(s: &str) -> Option<Self> {
        let lower = s.to_ascii_lowercase();
        OWN_FIELDS
            .iter()
            .find(|(n, _)| *n == lower)
            .map(|(_, v)| *v)
            .or_else(|| rank_metric_report(&lower).map(TrialSort::Ranked))
    }

    /// The metric key and direction, or `None` for `score`/`n`.
    pub(super) fn metric(self) -> Option<(&'static str, bool)> {
        match self {
            TrialSort::Score | TrialSort::N => None,
            TrialSort::Trades => Some(("n_trades", true)),
            TrialSort::Ranked(r) => Some((r.report_key, r.higher_is_better)),
        }
    }
}

/// `--sort FIELD`, defaulting to `score`; `value` is what the flag carried (`None` when unwritten).
pub(super) fn parse_trial_sort(value: Option<&str>) -> Result<TrialSort, String> {
    match value {
        None => Ok(TrialSort::Score),
        Some(v) => TrialSort::from_name(v)
            .ok_or_else(|| format!("invalid --sort {v:?} (expected {})", TrialSort::names())),
    }
}

/// Order a document's trials for DISPLAY, and truncate.
///
/// ⚠ The persisted document is always in `n` order; this reorders a COPY. Unrankable rows (a `NaN`
/// score, or a missing metric) sort LAST under every field, which is the same rule
/// `vike_analytics::metrics::cmp_scores_desc` applies to a sweep report: a failed point must never lead a table.
/// `sort_by` is STABLE, so ties keep evaluation order — the property the whole search path already
/// relies on.
pub(super) fn sort_trials(
    doc: &trial_ledger::TrialLedgerDocument,
    sort: TrialSort,
    top: Option<usize>,
) -> Vec<trial_ledger::TrialRecord> {
    let mut rows = doc.trials.clone();
    match sort {
        TrialSort::N => rows.sort_by_key(|t| t.n),
        TrialSort::Score => {
            rows.sort_by(|a, b| vike_analytics::metrics::cmp_scores_desc(a.score, b.score))
        }
        other => {
            let (key, bigger_is_better) = other.metric().expect("every other variant has a metric");
            rows.sort_by(|a, b| {
                let get = |t: &trial_ledger::TrialRecord| {
                    t.metrics.as_ref().and_then(|m| m.get(key)).and_then(|v| v.as_f64())
                };
                match (get(a), get(b)) {
                    (Some(x), Some(y)) => {
                        let ord = vike_analytics::metrics::cmp_scores_desc(x, y);
                        if bigger_is_better { ord } else { ord.reverse() }
                    }
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => std::cmp::Ordering::Equal,
                }
            });
        }
    }
    if let Some(n) = top {
        rows.truncate(n);
    }
    rows
}

/// `<runs_root>/<id>`, the run's address, or a message saying which of the two things was missing. `runs_root` is
/// the home's runs database, `<project>/users/local/runs/runs.db`, derived from the boot's answer by [`super::run`] (this crate boots, so
/// `crates/vike-boot/tests/one_owner.rs`'s `a_crate_that_boots_may_not_walk_again` forbids a second walk here).
fn locate_run(runs_root: Option<&Path>, id: &str) -> Result<PathBuf, String> {
    let runs_root = runs_root.ok_or_else(|| {
        "no project directory above the working directory — a run lives in \
         <project>/users/local/runs/runs.db, and this working directory has no project marker above it"
            .to_string()
    })?;
    let dir = runs_root.join(id);
    if vike_runs::is_one_run_id(id) && vike_runs::run_exists(&dir) {
        Ok(dir)
    } else {
        Err(format!("no run {id:?} under {}", runs_root.display()))
    }
}

/// The run's `TrialLedgerDocument`, refusing a run that is not a search.
///
/// Prefers the persisted `vike_runs::REPORT_FILE` and falls back to rebuilding from the ledger, which is
/// what an INTERRUPTED search has: its manifest and report were never written, but `search.json`
/// and however many ledger lines completed are on disk. A verb that could only read a finished
/// search would be useless on exactly the run an operator most wants to look at.
fn load_trials_document(dir: &Path, id: &str) -> Result<trial_ledger::TrialLedgerDocument, String> {
    if let Ok(manifest) = vike_runs::read_manifest(dir) {
        if manifest.kind != trial_ledger::SEARCH_RUN_KIND {
            return Err(format!(
                "run {id:?} is a {:?} run, not a {:?} — `trials` lists the child trials of a \
                 parameter SEARCH, and a run of another kind has none",
                manifest.kind,
                trial_ledger::SEARCH_RUN_KIND
            ));
        }
        if let Ok(text) = vike_runs::read_document(dir, vike_runs::REPORT_FILE) {
            let path = dir.join(vike_runs::REPORT_FILE);
            return serde_json::from_slice(&text)
                .map_err(|e| format!("cannot parse {}: {e}", path.display()));
        }
    }
    // No manifest (or no report): an unfinished search. `search.json` is written FIRST precisely so
    // this case has an identity to report.
    let header = trial_ledger::read_search_header(dir).map_err(|e| {
        format!("run {id:?} carries no search header — {e}. It is not a parameter search")
    })?;
    let read = match trial_ledger::read_trials(dir) {
        Ok(read) => read,
        Err(vike_runs::RunReadError::Missing { .. }) => trial_ledger::TrialLedgerRead::default(),
        Err(e) => return Err(e.to_string()),
    };
    let unreadable = read.unreadable.len();
    let (trials, superseded) = trial_ledger::latest_by_n(read.trials);
    let failed = trials.iter().filter(|t| t.error.is_some()).count();
    Ok(trial_ledger::TrialLedgerDocument {
        schema: header.schema,
        run_id: header.run_id,
        keep_trials: header.keep_trials,
        identity: header.identity,
        // An unfinished search has no tally of its own; the ledger's length is what is known.
        evaluated: trials.len(),
        reused: 0,
        failed,
        unreadable,
        superseded,
        trials,
        // ⚠ **`None`, and it cannot be otherwise.** The statistics are computed from the in-memory
        // return matrix of the process that SEARCHED, and the vectors are deliberately not
        // persisted (`vike_backtest::search::trial_ledger::TrialLedgerDocument::overfit`'s doc
        // carries that decision and what it costs) — so a run whose `report.json` is missing has
        // no recoverable matrix. Synthesising
        // a block here from the ledger's scalars would be a different statistic wearing the same
        // key names.
        overfit: None,
    })
}

/// Write the top-sorted trial's overrides as a `[strategy.params]` TOML fragment.
///
/// ⚠ A sweep override's key is a BARE param name — `search::paramscan::profile_with_overrides` inserts
/// each one straight into `profile.strategy.params` — so the fragment is that table and nothing
/// else, but for a swept `engine.` key an older search recorded (a run-level slippage level, which a
/// profile no longer takes: its slippage is the `slippage` param now), written as a comment. `vike_model::params::ParamValue`'s `Display` renders TOML value syntax for every value a
/// sweep axis can declare, which is the same rendering the sweep report's own table prints. The KEY
/// is written bare, as it always was.
fn export_params(
    doc: &trial_ledger::TrialLedgerDocument,
    rows: &[trial_ledger::TrialRecord],
    path: &str,
) -> Result<(), String> {
    let best = rows.first().ok_or_else(|| {
        format!(
            "this search recorded no trials (keep-trials = {}), so there are no params to export",
            doc.keep_trials
        )
    })?;
    let score = if best.score.is_finite() {
        format!("{:.6}", best.score)
    } else {
        "unrankable".to_string()
    };
    let mut out = format!(
        "# exported by `vike-backend backtesthub trials {} --export-params`\n\
         # trial #{} of {}, score {}\n\
         [strategy.params]\n",
        doc.run_id,
        best.n,
        doc.trials.len(),
        score
    );
    // A swept `engine.` key (an older search's run-level slippage level) is no param: it is written as a
    // comment so the fragment stays `[strategy.params]` alone.
    for (k, v) in &best.overrides {
        let line = format!("{k} = {v}\n");
        if k.starts_with("engine.") {
            out.push_str(&format!("# {line}"));
        } else {
            out.push_str(&line);
        }
    }
    std::fs::write(path, out).map_err(|e| format!("cannot write {path}: {e}"))
}

/// Whether `id` parses as a FULL run id in one of the two grammars a saved run's directory is named by:
/// `vike_runs::run_id_at`'s `<seconds>-<address or pid>-<attempt>`, or a backtesthub job's `job-<seconds>-<n>`
/// (its saved run takes the job's id). Held to `vike_runs::is_one_run_id` first, so it names one directory under the
/// runs root and nothing outside it (`../x-1` is no id).
pub(super) fn is_full_run_id(id: &str) -> bool {
    let [head, middle, attempt] = id.splitn(3, '-').collect::<Vec<_>>()[..] else { return false };
    let address = !middle.is_empty() && middle.bytes().all(|b| b.is_ascii_alphanumeric());
    let minted = head.parse::<i64>().is_ok() && address;
    let job = head == "job" && middle.parse::<i64>().is_ok();
    vike_runs::is_one_run_id(id) && (minted || job) && attempt.parse::<u64>().is_ok()
}

/// Run `backtest trials <id>`.
///
/// ⚠ **ARTIFACT-ONLY**: no store, no profile, no socket — §6 of the CLI-surface design requires the
/// reading verbs to work "on a laptop with neither, on runs minted months ago".
pub(crate) fn run_trials(runs_root: Option<&Path>, args: &TrialsArgs) -> ExitCode {
    let id = &args.id;
    // ⚠ The design's SELECTOR GRAMMAR (`@last`, a unique prefix, `@baseline/NAME`, `<id>#<n>`) is
    // ONE implementation shared by every verb that takes a run, and it is not this binary's to
    // invent half of. An id is PARSED as a full run id ([`is_full_run_id`]), never judged by its
    // spelling; anything else is refused by NAME so an operator learns what this verb takes, rather
    // than meeting a "no such directory" about a path they never typed.
    if !is_full_run_id(id) {
        eprintln!(
            "backtesthub: {id:?} is not a full run id. This verb takes the FULL id — the one \
             `backtest: search saved to …` printed, and the run's name in \
             <project>/users/local/runs/runs.db. Prefixes, `@last` and marks are the CLI's shared selector \
             grammar and are not implemented here"
        );
        return ExitCode::from(2);
    }

    let sort = match parse_trial_sort(args.sort.as_deref()) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("backtesthub: {e}");
            return ExitCode::from(2);
        }
    };
    // `clap` typed `--top` as a count, so a malformed one is its refusal; zero parses and is not a
    // count of anything.
    let top = match args.top {
        None => None,
        Some(0) => {
            eprintln!("backtesthub: invalid --top \"0\" (expected a positive count)");
            return ExitCode::from(2);
        }
        Some(n) => Some(n),
    };
    let export = args.export_params.clone();

    let dir = match locate_run(runs_root, id) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("backtesthub: {e}");
            return ExitCode::from(2);
        }
    };
    let doc = match load_trials_document(&dir, id) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("backtesthub: {e}");
            return ExitCode::from(2);
        }
    };

    let rows = sort_trials(&doc, sort, top);

    if let Some(path) = export.as_deref() {
        if let Err(why) = export_params(&doc, &rows, path) {
            eprintln!("backtesthub: --export-params failed — {why}");
            return ExitCode::FAILURE;
        }
        eprintln!("backtesthub: params written to {path}");
    }

    if args.json {
        // The SAME type `report.json` holds, with `trials` in the requested order — the array order
        // IS the rank, which is why no `rank` key is invented. Every diagnostic goes to stderr, so
        // stdout stays a pure document.
        let shown = trial_ledger::TrialLedgerDocument { trials: rows, ..doc };
        match serde_json::to_string_pretty(&shown) {
            Ok(json) => println!("{json}"),
            Err(e) => {
                eprintln!("backtesthub: failed to serialize the trials document: {e}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        print!("{}", render_trials(&doc, &rows));
    }
    ExitCode::SUCCESS
}
