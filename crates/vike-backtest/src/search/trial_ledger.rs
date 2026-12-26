//! What a parameter SEARCH leaves behind: the documents of a search parent run.
//!
//! A search mints ONE run in the home's runs database (`users/local/runs/runs.db`, the shape `vike_runs` owns) and writes
//! three documents of its own into it — [`SEARCH_FILE`] before the search runs, [`TRIALS_FILE`] one appended line per
//! evaluation (each a file of the run, `vike_runs::write_run_file` and `vike_runs::append_run_file`), and the resolved
//! [`TrialLedgerDocument`] into `vike_runs::REPORT_FILE` afterwards.
//!
//! # Why `<id>#<n>` is an ADDRESS and not a directory
//!
//! A search's trials are addressed `<run_id>#<n>` (the CLI surface design's selector grammar), and
//! there are three places `<n>` could live. Sibling DIRECTORIES named `<id>#<n>` under the runs
//! root are the tempting spelling and the wrong one: `crates/vike-study-runner/src/listing.rs`'s
//! `list_runs` enumerates every folder in that root and knows nothing about parenthood, so a
//! 512-point sweep puts 512 rows in the Studio Research tab. Nested directories under the parent
//! are invisible to that listing (its `read_entries` does one non-recursive `read_dir`), but cost
//! two files per trial and cannot be appended to cheaply. So `<n>` is a LINE INDEX in
//! [`TRIALS_FILE`] — O(1) to append, one row in every listing, and a crashed search leaves a
//! readable prefix rather than a corrupt document.
//!
//! # Why this module sits apart from the search machinery, and why it is in this crate rather than `vike-model`
//!
//! ⚠ Until the 2026-09-27 feature collapse, `crates/vike-backtest/src/lib.rs` declared
//! `pub mod harness;` behind `#[cfg(feature = "hist-replay")]`, and this module's whole point was
//! staying OUTSIDE that gate: these are DOCUMENTS, not search machinery, so a default build compiled
//! and tested them without paying for the harness tree. Both are unconditional now, but the module
//! boundary survives for the same reason it was drawn: the RECORDER, which needs
//! `search::optimize::{Candidate, Evaluated}`, is the half that depends on the search machinery —
//! `crate::search::trials` — and this module still does not.
//!
//! ⚠ **The obvious home is `vike_runs`, beside the manifest, and it is not used.** The
//! reason it was not used is GONE: [`TrialRecord::overrides`] used to be a
//! `Vec<(String, toml::Value)>`, and the run store declares no `toml` dependency (`vike-model`'s
//! `runs` then, the crate `vike-runs` now; `crates/vike-runs/Cargo.toml` still names none). It is a
//! `Vec<(String, vike_model::params::ParamValue)>` now — what `search::optimize::SearchCandidate` IS —
//! whose serde form is byte-identical (a ledger written before the change reads back unchanged, at
//! the same [`TRIAL_LEDGER_SCHEMA`]). The module stays HERE until a TYPED reader outside this crate
//! is wanted; every document here is plain JSON, so such a reader reads it with
//! `serde_json::Value` and no edge at all. If one is wanted, this module moves DOWN whole the way
//! `vike_runs` did — a move, never a copy, and never behind a `pub use` shim.
//!
//! # Persisting is additive, never a new way to fail
//!
//! Every function here returns its failure as a value, and reuses `vike_runs`'s two error
//! types rather than inventing a third. A caller prints its result and persists afterwards; a
//! search whose ledger cannot be written still searches, with the failure named on stderr.

use std::path::Path;

use serde::{Deserialize, Serialize};
use vike_model::params::ParamValue;
use vike_runs::{RunPersistError, RunReadError};

/// The trial LEDGER's file name inside a search parent's run directory — **JSON Lines**, one
/// [`TrialRecord`] per line, appended as each evaluation completes.
///
/// ⚠ **Lines are COMPACT JSON, never pretty-printed** — `serde_json::to_string`, not
/// `to_string_pretty`. A pretty record spans lines and there is no longer a format.
pub const TRIALS_FILE: &str = "trials.jsonl";

/// The search HEADER's file name inside a search parent's run directory.
///
/// Written FIRST, before the first evaluation, which is the whole reason it exists:
/// `vike_runs::MANIFEST_FILE` is written LAST as the completion marker (that module's doc
/// carries the argument), so an INTERRUPTED search has no manifest — and `--resume` must still be
/// able to prove it is resuming the same search. This file is what it proves it against.
pub const SEARCH_FILE: &str = "search.json";

/// `vike_runs::RunManifest::kind` for a parameter search. A plain string like every other
/// kind, so a reader that has never heard of a search still renders every common field.
pub const SEARCH_RUN_KIND: &str = "search";

/// The schema version carried BY every trial-ledger document, shipped with the first one rather
/// than retrofitted. A schema tag added to documents already in people's scripts is the one item
/// that gets strictly more expensive every week — `vike_runs::SERIES_SCHEMA` argues the same
/// point at length for the documents beside these.
pub const TRIAL_LEDGER_SCHEMA: u32 = 1;

/// The TEXT an older build wrote in [`SearchIdentity::profile_fnv1a64`] or [`SearchIdentity::store_data`] where
/// it could not re-read the profile or inventory the store: read back as `None` ([`unreadable_as_none`]), the
/// `null` this build writes there, and the word a refusal prints for that `None`.
const UNREADABLE: &str = "unreadable";

/// An identity field as it was written: `null`, or an older build's [`UNREADABLE`] text, is `None`; any other
/// text is itself. So a ledger written before the field took `null` still reads, and still resumes.
fn unreadable_as_none<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(Option::<String>::deserialize(d)?.filter(|text| text != UNREADABLE))
}

/// Everything a resumed search must match before it may reuse a single trial.
///
/// ⚠ Every field is a genuine INPUT to a trial's score. The profile decides the strategy, the data
/// slice and the engine costs; the store decides which bytes those names resolve to; the method,
/// seed and budget decide which candidates get proposed and in what order; the BINARY decides how a
/// fill, a commission and a size are computed. Change any one and a cached score is an answer to a
/// different question.
///
/// ⚠ **The store PATH is not a substitute for the store CONTENTS, and both are here.** An earlier
/// draft of this type recorded [`Self::store`] alone, and the hole it left is the worst failure this
/// whole feature can produce — not a crash, a silently WRONG ANSWER. Kill a 200-trial search at 60,
/// backfill a gap or re-fetch a corrected day inside the profile's own `[data] from/to`, resume:
/// [`Self::differences`] is empty, 60 cached scores computed on dataset A are ranked against 140
/// computed on dataset B, and the leaderboard, `report.json`, the trials table and the
/// `--export-params` winner are all incoherent with no error and no field a reader could detect it
/// from afterwards. A search exists to CHOOSE by comparison; a comparison across two datasets
/// chooses nothing. [`Self::store_data`] is the witness that closes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchIdentity {
    /// [`fnv1a64_hex`](vike_utility::fnv::fnv1a64_hex) of the profile FILE's bytes, or `None` (`null`) when
    /// the profile could not be re-read: the profile fingerprint `--resume` compares, and refuses on both sides
    /// when it is `None` ([`Self::differences`]).
    ///
    /// ⚠ It is deliberately NOT the run ADDRESS. `vike_backtesthub::run_fingerprint::input_fingerprint` is
    /// SHA-256 over the config text AND the data slice the store held, and it is what
    /// `vike_runs::RunManifest::fingerprint` carries. This one answers a narrower question —
    /// "are these the same profile BYTES" — which is the half a resume can check without reading
    /// the store at all.
    #[serde(deserialize_with = "unreadable_as_none")]
    pub profile_fnv1a64: Option<String>,
    /// The profile's own `name`, for a human reading the refusal. Not compared — it is derived from
    /// the same bytes, so it can only differ when the hash already does.
    pub profile_name: Option<String>,
    /// The hist-store root this search read, CANONICALIZED.
    ///
    /// ⚠ Canonical rather than as-spelled, unlike `vike_runs::RunConfig::path` (which keeps
    /// the operator's own spelling precisely because a paste-back must reproduce the run). The
    /// question here is the opposite one — "is this the same STORE" — and `--store store` resolves
    /// to two different directories from two different projects. With a shared runs root
    /// (`VIKE_USER_DATA_DIR`) the as-spelled form made those two identities compare EQUAL.
    pub store: String,
    /// The witness for what the store HELD, one line per series this profile resolves to, plus the
    /// funding, detail, properties and winners inputs when the profile set their keys, or `None` (`null`) when
    /// the store could not be inventoried, which never compares equal. See this type's doc;
    /// `crates/vike-backtesthub/src/backtest_cli/persist.rs`'s `search_witness` is what produces it,
    /// and its `data_witness` argues what it catches and what it misses.
    ///
    /// ⚠ It is a RENDERING of `vike_backtesthub::run_fingerprint::DataFingerprint` rather than a store walk of
    /// its own — the walk it used to perform was merged into the collector the search now also uses
    /// for its run ADDRESS. The rendered text is byte-identical to what the separate walk produced,
    /// deliberately: this field is compared as a STRING by [`SearchIdentity::differences`], so a
    /// search started by an older binary must still be resumable by a newer one.
    #[serde(deserialize_with = "unreadable_as_none")]
    pub store_data: Option<String>,
    /// The commit the searching BINARY was built from, or `None` when it cannot name one.
    ///
    /// ⚠ A resume after a pull that changed fill logic, sizing or commissions would otherwise reuse scores
    /// the current engine would not produce. ⚠ **Declared residual:** the standalone `backtesthub`
    /// binary passes no `vike_runs::BuildStamp` at all, so this is `None` on BOTH sides
    /// there and contributes no witness — the same absence `RunManifest::git_sha` records, for the
    /// same dependency reason. It is a real witness only under the `vike-backend` multicall. `None` and
    /// `Some` still differ, so resuming a multicall search with the standalone engine is refused.
    #[serde(default)]
    pub build: Option<String>,
    /// `grid` | `euler` | `tpe` | `genetic` — `search::optimize::Search::name`'s own spelling.
    pub method: String,
    /// The rank label: a `vike_analytics::paramscan::RankMetric`'s CLI short name, or `multi`.
    pub rank_by: String,
    /// The reproducibility seed, for the two stochastic methods. `None` for grid and euler.
    pub seed: Option<u64>,
    /// The method's budget scalar — euler's `max_depth`, tpe's `n_trials`, genetic's
    /// `max_evaluations`. `None` for the grid (whose budget is the expansion) and for a genetic run
    /// whose budget derives from the grid size.
    pub budget: Option<u64>,
    /// The inputs the strategy reads (decision 0271), one `"<name>" = "<series>"` per name
    /// (`vike_backtesthub::run_fingerprint::DataFingerprintInput::reading`): a strategy's code declares
    /// them, so the profile's bytes do not witness them, and a remap or another declared input makes
    /// every cached score an answer over other series. What the store held of each is in
    /// [`Self::store_data`]. ABSENT when the strategy reads none, so such a search writes and compares
    /// the bytes it always did.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<String>,
    /// The sha256 of the strategy file's text as the search read it: the profile's bytes name the
    /// file, never its code, so an edited file makes every cached score another strategy's. EMPTY
    /// (and absent from the document) where no file was read, so such a search writes and compares
    /// the bytes it always did.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub strategy_sha256: String,
}

impl SearchIdentity {
    /// Every field that differs, named with BOTH values — the refusal message's whole content.
    ///
    /// ⚠ An unreadable profile (`profile_fnv1a64: None`) on EITHER side is always a difference, including when
    /// both sides carry it, and an unreadable store (`store_data: None`) behaves identically. Two runs whose
    /// profile could not be re-read — or whose store could not be inventoried — would otherwise compare equal, and
    /// a resume would reuse trials from a search it cannot prove was the same one. The values compared are the
    /// PARSED ones, so an older build's `unreadable` text is that `None` too.
    ///
    /// ⚠ The DATA difference renders as a count rather than as the two witnesses: the witness is one
    /// line per series and printing both sides of it whole would bury the other fields in a refusal
    /// an operator has to read.
    pub fn differences(&self, other: &Self) -> Vec<String> {
        // ⚠ A FREE function taking `&mut Vec`, not a capturing closure. A `let mut cmp = |…|` that
        // closes over `out` holds a mutable borrow for its whole scope, so the unreadable-profile
        // arm below — which pushes directly — is a second mutable borrow and does not compile.
        fn cmp(out: &mut Vec<String>, field: &str, a: &str, b: &str) {
            if a != b {
                out.push(format!("{field}: {a} -> {b}"));
            }
        }
        let mut out = Vec::new();
        match (&self.profile_fnv1a64, &other.profile_fnv1a64) {
            (Some(a), Some(b)) => cmp(&mut out, "profile", a, b),
            (a, b) => out.push(format!(
                "profile: {} -> {} (a profile that could not be re-read can never be proved \
                 unchanged, so a resume against it is refused)",
                a.as_deref().unwrap_or(UNREADABLE),
                b.as_deref().unwrap_or(UNREADABLE)
            )),
        }
        cmp(&mut out, "store", &self.store, &other.store);
        // ⚠ THE DATA. Not a path — what the store HELD. See this type's doc for the wrong answer
        // this exists to refuse.
        let (data, other_data) = (self.store_data.as_deref(), other.store_data.as_deref());
        if data.is_none() || other_data.is_none() {
            out.push(format!(
                "data: {} -> {} (a store that could not be inventoried can never be proved \
                 unchanged, so a resume against it is refused)",
                short_witness(data),
                short_witness(other_data)
            ));
        } else if data != other_data {
            out.push(format!(
                "data: the store's contents MOVED since that search ran ({} -> {}) — a backfill, a \
                 re-fetch or a delete inside this profile's own window, a corrected \
                 `[exchange.resolution].path` file, another series read as an input, or a \
                 conversion pair's series. Cached \
                 scores were computed on the earlier data and cannot be ranked against fresh ones, \
                 so this resume is refused rather than resolved. Run the search again without \
                 --resume",
                short_witness(data),
                short_witness(other_data)
            ));
        }
        if self.inputs != other.inputs {
            let reads = |inputs: &[String]| match inputs {
                [] => "no input".to_string(),
                _ => inputs.join(", "),
            };
            out.push(format!(
                "inputs: that search's strategy read {} and this one reads {}. Cached scores were \
                 computed over other series than this search reads, so this resume is refused. Run \
                 the search again without --resume",
                reads(&self.inputs),
                reads(&other.inputs)
            ));
        }
        cmp(&mut out, "strategy file sha256", &self.strategy_sha256, &other.strategy_sha256);
        cmp(
            &mut out,
            "build",
            &fmt_opt_str(self.build.as_deref()),
            &fmt_opt_str(other.build.as_deref()),
        );
        cmp(&mut out, "optimizer", &self.method, &other.method);
        cmp(&mut out, "rank-by", &self.rank_by, &other.rank_by);
        cmp(&mut out, "seed", &fmt_opt(self.seed), &fmt_opt(other.seed));
        cmp(&mut out, "budget", &fmt_opt(self.budget), &fmt_opt(other.budget));
        out
    }
}

fn fmt_opt(v: Option<u64>) -> String {
    v.map(|n| n.to_string()).unwrap_or_else(|| "unset".to_string())
}

fn fmt_opt_str(v: Option<&str>) -> String {
    v.map(str::to_string).unwrap_or_else(|| "unset".to_string())
}

/// A data witness rendered for a REFUSAL MESSAGE: [`UNREADABLE`] for none, or its
/// [`fnv1a64_hex`](vike_utility::fnv::fnv1a64_hex) plus how many series lines it holds. The
/// witness itself is one line per series and is the document's business, not the message's.
fn short_witness(w: Option<&str>) -> String {
    let Some(w) = w else {
        return UNREADABLE.to_string();
    };
    format!(
        "{} over {} series",
        vike_utility::fnv::fnv1a64_hex(w.as_bytes()),
        w.lines().filter(|l| l.starts_with("series ")).count()
    )
}

/// [`SEARCH_FILE`]'s content: what this search IS, written before it runs anything.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchHeader {
    /// [`TRIAL_LEDGER_SCHEMA`] at write time.
    pub schema: u32,
    /// The parent run's id — duplicated into the file for the same reason
    /// `vike_runs::RunManifest::run_id` is.
    pub run_id: String,
    /// `none` | `scalars` | `returns`. `returns` is `scalars` PLUS an in-memory bucketed return
    /// vector per trial, which is what produces [`TrialLedgerDocument::overfit`]; the ledger it writes
    /// is byte-identical to `scalars`', so `--resume` treats the two the same. The design's fourth
    /// spelling, `series` (a whole equity CURVE per trial), is still refused at the flag —
    /// `crates/vike-backtesthub/src/backtest_cli/search_flags.rs`'s `parse_keep_trials` carries what
    /// `returns` keeps instead and why.
    pub keep_trials: String,
    /// [`TRIALS_FILE`], written into the document so a reader never has to know the constant.
    pub trials_file: String,
    /// What `--resume` proves it is resuming. See [`SearchIdentity`].
    pub identity: SearchIdentity,
    /// The run id this search was resumed FROM, when it was. `None` for a fresh search. A resume
    /// continues the SAME directory, so this is normally that directory's own id — it is recorded
    /// so a reader can tell a one-shot search from one that was picked up.
    #[serde(default)]
    pub resumed_from: Option<String>,
}

/// ONE trial: what was tried, what it scored, and what it measured.
///
/// ⚠ `metrics` is a [`serde_json::Value`] and NOT a `vike_analytics::results::TradingResults`, deliberately — and
/// the reason CHANGED while this was being written, so it is stated as it now stands rather than as
/// the plan that produced it assumed. `vike_analytics::results::TradingResults` gained `Deserialize`
/// with the run record, so a typed field would now COMPILE; it would still be the wrong shape.
/// `profit_factor` carries two different house sentinels (`f64::INFINITY` when there are no losing
/// trades but some profit, `0.0` when there is neither), and only `INFINITY` serializes to `null`
/// (`0.0` is finite, so it is written as `0.0`); `de_f64_null_as_infinity` resolves that `null`
/// back to `INFINITY`, so the typed field round-trips today only because `INFINITY` is the sole
/// non-finite sentinel (`crates/vike-trade-ledger/src/lib.rs`'s `de_f64_null_as_infinity` argues it). A ledger must return
/// what was written without depending on that. A `Value`
/// writes the report exactly and reads anything back, which is all a ledger needs, and it also
/// keeps this module free of the analytics RESULT types. `crates/vike-trader/src/cmd/backtest/execute.rs`'s `execute`
/// reaches the same conclusion from the other side.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TrialRecord {
    /// The 0-based EVALUATION index — the line index in [`TRIALS_FILE`], and the `<n>` of the
    /// `<run_id>#<n>` address. Evaluation order rather than RANK, because rank is not stable across
    /// a tie-break change and a resume cannot reproduce it, while evaluation order is what every
    /// seed-deterministic searcher replays exactly.
    pub n: usize,
    /// The candidate: `search::optimize::SearchCandidate`, which is the same value as
    /// `vike_analytics::paramscan::ParamscanRow`'s `overrides` field.
    pub overrides: Vec<(String, ParamValue)>,
    /// The searcher's steering score. Higher is better; **`null` means UNRANKABLE** and nothing
    /// else. A plain `f64` rather than an `Option<f64>` precisely so there is one meaning: every
    /// evaluation HAS a steering score (`search::optimize::SearchEvaluation::score` is a bare `f64`), and
    /// `ParamscanRow`'s `null` — which means either a non-finite score or a skipped `None` — is the
    /// ambiguity this document refuses to inherit.
    #[serde(serialize_with = "serialize_score", deserialize_with = "de_score")]
    pub score: f64,
    /// The trial's `vike_analytics::results::TradingResults`, serialized. `None` for a failed trial.
    pub metrics: Option<serde_json::Value>,
    /// The stringified `HarnessError` for a failed trial — never both this and `metrics`.
    pub error: Option<String>,
}

fn serialize_score<S: serde::Serializer>(v: &f64, s: S) -> Result<S::Ok, S::Error> {
    if v.is_finite() { s.serialize_f64(*v) } else { s.serialize_none() }
}

fn de_score<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    Ok(Option::<f64>::deserialize(d)?.unwrap_or(f64::NAN))
}

/// What [`read_trials`] answered: the records it could parse, and the lines it could not.
#[derive(Clone, Debug, Default)]
pub struct TrialLedgerRead {
    /// The records, in the file's own order.
    pub trials: Vec<TrialRecord>,
    /// `(0-based line index, serde_json's own words)` for every line that did not parse.
    pub unreadable: Vec<(usize, String)>,
}

/// `vike_runs::REPORT_FILE`'s content for a run of kind [`SEARCH_RUN_KIND`] — the ledger,
/// resolved.
///
/// ⚠ A search's `report.json` is THIS and not a `vike_analytics::paramscan::ParamscanReport`, on the fresh path as well
/// as the resumed one. A resumed run's rows include reused trials, and `ParamscanReport`'s `Display`
/// branches on `report: None` to print `FAILED: <error>` — so a reused row would render as a
/// failure. Persisting the `ParamscanReport` would also give searches two different `report.json`
/// shapes depending on how they finished, which is a schema a reader cannot rely on. This document
/// has one shape either way, and unlike a `ParamscanReport` it derives `Deserialize`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TrialLedgerDocument {
    /// [`TRIAL_LEDGER_SCHEMA`] at write time.
    pub schema: u32,
    /// The parent run's id.
    pub run_id: String,
    /// `none` | `scalars` | `returns`, as [`SearchHeader::keep_trials`].
    pub keep_trials: String,
    /// What this search was. See [`SearchIdentity`].
    pub identity: SearchIdentity,
    /// Evaluations this search performed, reused ones INCLUDED — the searcher's own budget spend.
    pub evaluated: usize,
    /// How many of those came from the warm cache rather than from a backtest.
    pub reused: usize,
    /// How many trials carry an `error`.
    pub failed: usize,
    /// Ledger lines that did not parse. Non-zero is a finding, never a reason to refuse the rest.
    pub unreadable: usize,
    /// Lines whose `n` a later line replaced — see [`latest_by_n`].
    pub superseded: usize,
    /// The trials. In `n` order as PERSISTED; the `trials` verb may reorder its own copy for
    /// display, and the array ORDER is then the rank.
    pub trials: Vec<TrialRecord>,
    /// The anti-overfitting statistics of the whole search — `vike_analytics::overfit::OverfitStats`,
    /// the block the search's own `vike_analytics::paramscan::ParamscanReport::overfit` carries — `None` unless the
    /// search opted into `--keep-trials returns` AND produced a measurable matrix.
    ///
    /// ⚠ **REPORT FIELDS, not printed output, and that was a ruling**: a search does not print them and
    /// `render_trials` does not render them. `vike-trader backtest gate <run> --against <mark> --fail-if EXPR`
    /// resolves a criterion as a DOTTED LEAF PATH into this document
    /// (`crates/vike-trader/src/cmd/backtest/read/jsondoc.rs`'s `number_at`), so `overfit.pbo`,
    /// `overfit.deflated_sharpe`, `overfit.effective_n` and `overfit.observed_sharpe` are gateable as written.
    ///
    /// ⚠ **The per-trial VECTORS are not persisted**: the block is the residue of a matrix that existed only
    /// in memory (4 KB a trial, dropped with the evaluator), so nothing can recompute a PBO at another split
    /// count or over a subset without re-running the search. A `returns` array on every [`TrialRecord`] would
    /// put ~5 MB of JSON into a 500-trial ledger and change the schema `--resume`'s warm cache reads.
    ///
    /// ⚠ **`skip_serializing_if` is load-bearing here for the same reason it is on
    /// `vike_analytics::paramscan::ParamscanReport::summary`**: every search run before this field existed, and every
    /// search that does not opt in, writes a document byte-identical to the one this module emitted
    /// without it — so the `report.json` shape the `trials` verb, `runs diff` and
    /// `crates/vike-backtesthub/tests/engine_cli/search_persist_cli.rs` all read is unchanged. `serde(default)`
    /// is the other half: a document written by an older binary still deserializes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overfit: Option<vike_analytics::overfit::OverfitStats>,
}

/// Append one trial to [`TRIALS_FILE`], creating it when absent.
///
/// ONE line, ONE append of the run's file in its runs database (`vike_runs::append_run_file`, kept uncompressed so an
/// append costs its own bytes), no read of what is already there — which is what makes a 512-trial search cost 512
/// appends rather than 512 rewrites of a growing document.
pub fn append_trial(dir: &Path, record: &TrialRecord) -> Result<(), RunPersistError> {
    let mut line = serde_json::to_string(record)
        .map_err(|e| RunPersistError::Serialize { file: TRIALS_FILE, why: e.to_string() })?;
    line.push('\n');
    vike_runs::append_run_file(dir, TRIALS_FILE, line.as_bytes())
}

/// Read every line of [`TRIALS_FILE`].
///
/// A line that does not parse is REPORTED and skipped, never fatal: the writer appends as the
/// search runs, so a process killed mid-write leaves a torn final line, and losing a 500-trial
/// ledger over the 501st is precisely the failure this format exists to avoid. An absent file is
/// [`RunReadError::Missing`] rather than an empty success, for the same reason
/// `vike_runs::read_manifest` distinguishes the two — "not written yet" and "kept none" have
/// different fixes.
pub fn read_trials(dir: &Path) -> Result<TrialLedgerRead, RunReadError> {
    let bytes = vike_runs::read_run_file(dir, TRIALS_FILE)?;
    let text = String::from_utf8_lossy(&bytes);
    let mut out = TrialLedgerRead::default();
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<TrialRecord>(line) {
            Ok(r) => out.trials.push(r),
            Err(e) => out.unreadable.push((i, e.to_string())),
        }
    }
    Ok(out)
}

/// Collapse repeated `n`s keeping the LAST line, and sort by `n`. Returns the kept records and how
/// many were superseded.
///
/// A repeat happens when a resume's warm cache MISSES a candidate the ledger already holds — the
/// trial is re-evaluated and appended again at the same evaluation index. Append order decides,
/// because the later line is the one this process actually computed.
pub fn latest_by_n(trials: Vec<TrialRecord>) -> (Vec<TrialRecord>, usize) {
    let mut by_n: std::collections::BTreeMap<usize, TrialRecord> =
        std::collections::BTreeMap::new();
    let mut superseded = 0usize;
    for t in trials {
        if by_n.insert(t.n, t).is_some() {
            superseded += 1;
        }
    }
    (by_n.into_values().collect(), superseded)
}

/// Write [`SEARCH_FILE`], pretty JSON and a newline, a file of the run (`vike_runs::write_run_file`). Called BEFORE the
/// first evaluation — see that constant.
pub fn write_search_header(dir: &Path, header: &SearchHeader) -> Result<(), RunPersistError> {
    let mut text = serde_json::to_vec_pretty(header)
        .map_err(|e| RunPersistError::Serialize { file: SEARCH_FILE, why: e.to_string() })?;
    text.push(b'\n');
    vike_runs::write_run_file(dir, SEARCH_FILE, &text)
}

/// Read [`SEARCH_FILE`] — what `--resume` proves its identity against.
pub fn read_search_header(dir: &Path) -> Result<SearchHeader, RunReadError> {
    let bytes = vike_runs::read_run_file(dir, SEARCH_FILE)?;
    serde_json::from_slice(&bytes)
        .map_err(|e| RunReadError::Parse { path: dir.join(SEARCH_FILE), why: e.to_string() })
}

#[path = "trial_ledger_tests.rs"]
#[cfg(test)]
mod trial_ledger_tests;
