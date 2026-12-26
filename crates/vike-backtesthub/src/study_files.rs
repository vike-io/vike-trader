//! **What the backtest server answers about its STUDIES and its saved RUNS** (the owner's ruling of
//! 2026-11-19: studies run only on the server, and the Studio's Research pane lists, runs and reads them
//! here): the study a `RunStudy` names ([`listed_study`]), its recipe and window, the report it answers
//! ([`study_report`]), and the three reads `ListStudies` ([`study_listing`]), `ListRuns` ([`runs_page`])
//! and `ReadRunArtifact` ([`run_artifact`]).
//!
//! ⚠ **Nothing a client names reaches a path outside the server's two folders.** A study is accepted only
//! if this server's own listing lists it for that tier, a recipe only if the study's folder lists it, a
//! run id goes through `vike_runs::finished_run_dir`, and a run's file only if it is one of the run's own
//! documents (`vike_runs::RUN_DOCUMENTS`, made from its sections: `vike_runs::read_document`) or the run's
//! manifest declares it as a study artifact that passes `vike_user_research::valid_artifact_name`, a file the run keeps
//! in its runs database. A mark
//! name goes through `vike_runs::valid_mark_name` (`vike_runs::write_mark` refuses any other).
//!
//! **The saved runs as a READER needs them** (the cloud plan's row 4.5: `vike-trader backtest ls/show/diff/gate/tag/
//! prune` read through the server, as the Studio does): a page lists each run's numbers from its row (protocol 12), a
//! `whole` page carries each run's manifest and the documents it holds, and every mark ([`runs_page`]); [`run_artifact`]
//! reads a run's own documents, the strategy text it kept among them (`vike_runs::SOURCE_FILE`); [`tag_run`]
//! writes its tags and a mark; [`prunable_runs`] lists what the retention would remove. The runs folder is the
//! connection's user's own (`backtesthub_server::StudyDirs::for_user`: `local`'s the daemon's, a site user's its home).
//!
//! ⚠ **The numbers of a run that could not be SAVED are answered too, to a client that asked.** The
//! runner hands them back beside the reason (`vike_study_runner::study_run::StudyRunError::NotPersisted`); a client
//! that set `StudyRunRequestWire::report_unsaved_result` gets them with
//! `vike_backtesthub_client::study::WireStudyReport::not_saved`, and every other client gets the runner's
//! own sentence as an error, so an older `vike-trader` never reads an unsaved result as a saved run.

use std::path::{Path, PathBuf};

use vike_backtesthub_client::proto::StudyRunRequestWire;
use vike_backtesthub_client::refusals::{
    RefusalBacktesthub, RefusalBacktesthubLegacy, RefusalBacktesthubRun, RefusalBacktesthubStudy,
};
use vike_backtesthub_client::report::ReportWire;
use vike_backtesthub_client::study::{
    RUN_ARTIFACT_PAGE, RUN_DIAGNOSTICS_MAX, RunStateWire, StudyTierWire, WireListedRun,
    WireListedStudy, WirePrunableRun, WirePrunableRuns, WireRunArtifact, WireRunList, WireRunMark,
    WireRunTagged, WireStudyArtifact, WireStudyListing, WireStudyReport, held_page_size,
};
use vike_data::TimestampRange;
use vike_hub_protocol::refusal::HubRefusal;
use vike_paths::state_path::{MARKS_SUBDIR, RHAI_SUBDIR, RUST_SUBDIR};
use vike_runs::{
    MarkError, RESERVED_FILES, RUN_DOCUMENTS, RunConfig, RunFilter, RunKind, RunPersistError,
    RunRetention, RunSort,
};
use vike_studio_core::study_run::StudyDetail;
use vike_study_runner::listing::{ListedStudy, StudyTier, list_studies};
use vike_study_runner::study_dispatch::boundary_ms;
use vike_study_runner::study_dispatch::{read_recipe, recipes};
use vike_study_runner::study_run::{StudyPersistError, StudyRun, StudyRunError};
use vike_user_research::{StudyOutcome, valid_artifact_name};
use vike_utility::calendar::{MissingZone, parse_rfc3339_ms};

/// The tier as the wire names it.
fn tier_wire(tier: StudyTier) -> StudyTierWire {
    match tier {
        StudyTier::Rhai => StudyTierWire::Rhai,
        StudyTier::Rust => StudyTierWire::Rust,
    }
}

/// The study `name` of `tier` under `studies_root` (`None` is the Rust tier, what every request before
/// the field meant), as this server's own listing found it, or the refusal naming where a study belongs.
pub(crate) fn listed_study(
    studies_root: &Path,
    name: &str,
    tier: Option<StudyTierWire>,
) -> Result<ListedStudy, RefusalBacktesthubStudy> {
    let (tier, subdir) = match tier {
        Some(StudyTierWire::Rhai) => (StudyTier::Rhai, RHAI_SUBDIR),
        Some(StudyTierWire::Rust) | None => (StudyTier::Rust, RUST_SUBDIR),
    };
    let listing = list_studies(studies_root);
    listing.studies.into_iter().find(|s| s.tier == tier && s.name == name).ok_or_else(|| {
        let (name, folder) = (name.to_string(), studies_root.join(subdir).display().to_string());
        RefusalBacktesthubStudy::NoStudy { subdir, name, folder }
    })
}

/// The recipe TEXT a request carries, parsed (an empty text is the empty recipe).
pub(crate) fn recipe_text(text: &str) -> Result<toml::Value, RefusalBacktesthubStudy> {
    toml::from_str(text).map_err(|e| RefusalBacktesthubStudy::RecipeUnparsed { why: e.to_string() })
}

/// The recipe FILE `file` of `study`'s folder, read on this server, and the `config` its run records:
/// refused beside recipe text (one run, one recipe) and unless the folder lists it.
pub(crate) fn recipe_file(
    study: &ListedStudy,
    file: &str,
    text: &str,
) -> Result<(toml::Value, RunConfig), RefusalBacktesthubStudy> {
    if !text.trim().is_empty() {
        return Err(RefusalBacktesthubStudy::RecipeTwice { file: file.to_string() });
    }
    let listed = recipes(&study.dir);
    let Some(path) = listed.iter().find(|p| p.file_name().is_some_and(|n| n == file)) else {
        let refusal = RefusalBacktesthubStudy::NoRecipe {
            study: study.name.clone(),
            file: file.to_string(),
            dir: study.dir.display().to_string(),
            recipes: format!("{:?}", recipe_names(&study.dir)),
        };
        return Err(refusal);
    };
    let params = read_recipe(path).map_err(|why| RefusalBacktesthubStudy::Failed { why })?;
    let label = path.file_stem().map(|s| s.to_string_lossy().into_owned());
    Ok((params, RunConfig { path: Some(path.display().to_string()), name: label }))
}

/// The window a request asks about: each bound `YYYY-MM-DD`, `YYYY-MM-DDTHH` or bare unix SECONDS
/// (`vike_study_runner::study_dispatch::boundary_ms`, the grammar `vike-study` shares), or EMPTY for
/// unbounded on that side (the Studio's "whole store").
pub(crate) fn study_window(
    from: &str,
    to: &str,
) -> Result<TimestampRange, RefusalBacktesthubStudy> {
    let bound = |text: &str| match text.trim() {
        "" => Ok(None),
        text => boundary_ms(text).map(Some).ok_or(RefusalBacktesthubStudy::WindowUnparsed),
    };
    let window = TimestampRange { start: bound(from)?, end: bound(to)? };
    if matches!((window.start, window.end), (Some(start), Some(end)) if end <= start) {
        return Err(RefusalBacktesthubStudy::WindowBackwards);
    }
    Ok(window)
}

/// What `RunStudy` answers for one run of the study `request` named: the saved run, the unsaved
/// result (only when the request asked for it), or the runner's refusal in its own words.
pub(crate) fn study_report(
    request: &StudyRunRequestWire,
    ran: Result<StudyRun, StudyRunError>,
) -> Result<WireStudyReport, HubRefusal> {
    match ran {
        Ok(run) => {
            let manifest = serde_json::to_value(&run.manifest).map_err(|e| {
                let why = e.to_string();
                HubRefusal::from(RefusalBacktesthubRun::Unserialized {
                    report: "study report",
                    why,
                })
            })?;
            // The size kept, the bytes `ReadRunArtifact` pages (a network's `model.onnx` crosses the
            // contract as base64 and is kept as its bytes).
            let on_disk =
                |name: &str| vike_runs::read_run_file(&run.dir, name).map(|b| b.len() as u64).ok();
            // ⚠ A metric's NaN or ±inf crosses as which one it is (`ReportValueWire::number`), never as a raw f64
            // `serde_json` would write as `null`.
            Ok(WireStudyReport {
                run_id: Some(run.run_id.clone()),
                dir: Some(run.dir.display().to_string()),
                manifest: Some(manifest),
                not_saved: None,
                study: request.study.clone(),
                report: study_report_of(&run.outcome),
                artifacts: wire_artifacts(&run.outcome, on_disk),
            })
        }
        Err(StudyRunError::NotPersisted { outcome, why }) if request.report_unsaved_result => {
            Ok(WireStudyReport {
                not_saved: Some(RefusalBacktesthubLegacy::kept(&not_saved_note(&why))),
                study: request.study.clone(),
                report: study_report_of(&outcome),
                artifacts: wire_artifacts(&outcome, |_| None),
                ..WireStudyReport::default()
            })
        }
        Err(refused) => Err(RefusalBacktesthubStudy::Failed { why: refused.to_string() }.into()),
    }
}

/// **A study's typed report** (backtesthub protocol 10, the owner's "unified typized report" of 2026-12-14): its named
/// numbers the tree, each under its author's label (`ReportWire::study`), and the KNOWN PART it filled
/// (`vike_user_research::StudyOutcome`'s `best`, `top`, `catalog_metric` and `note`): its points by axis (the first
/// point's param names once, each point its values by position, its metrics a table keyed by catalog id, its score),
/// its own metrics a table keyed by catalog id, and its notes, each an author's note ([`NoteBacktesthubStudy`]: an id
/// and its words). A part the study did not fill is left empty.
pub(crate) fn study_report_of(outcome: &vike_user_research::StudyOutcome) -> ReportWire {
    use vike_analytics::metric_catalog::MetricId;
    use vike_analytics::{
        TRADING_RESULTS_TABLE_SCHEMA, TradingResultsTable, TradingResultsTableMetricValues,
    };
    use vike_backtesthub_client::summary::ParamscanRowSummaryWire;
    use vike_user_research::StudyPoint;
    let table = |metrics: &[(MetricId, f64)]| {
        (!metrics.is_empty()).then(|| TradingResultsTable {
            schema: TRADING_RESULTS_TABLE_SCHEMA,
            name: None,
            invalid: None,
            metrics: TradingResultsTableMetricValues::from_fn(|id| {
                metrics.iter().find(|(given, _)| *given == id).map(|(_, value)| *value)
            }),
        })
    };
    let point = |point: &StudyPoint| ParamscanRowSummaryWire {
        values: point.params().iter().map(|(_, value)| value.clone()).collect(),
        report: table(point.metrics()),
        error: None,
        score: point.scored(),
        trade_size: None,
    };
    // One name list for every point: the study's own rule (`StudyOutcome::best`, `StudyOutcome::top`).
    let first = outcome.best_point().or_else(|| outcome.top_points().first());
    let author = |text: &String| {
        RefusalBacktesthubLegacy::kept(&NoteBacktesthubStudy::Author { text: text.clone() })
    };
    ReportWire {
        axes: first
            .map(|p| p.params().iter().map(|(name, _)| name.clone()).collect())
            .unwrap_or_default(),
        best: outcome.best_point().map(point),
        top: outcome.top_points().iter().map(point).collect(),
        metrics: table(outcome.catalog_metrics()),
        notes: outcome.notes().iter().map(author).collect(),
        ..ReportWire::study(outcome.metrics())
    }
}

vike_errors::error_enum! {
    /// **A study's own note** (`vike_user_research::StudyOutcome::note`, its report's known part): its author's words,
    /// the one param, under an id that says whose they are.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum NoteBacktesthubStudy with ids NoteBacktesthubStudyId {
        /// A note in the study author's own words (`text`).
        Author { text: String } => "backtesthub.study.author_note":
            "{text}",
    }
}

vike_errors::error_enum! {
    /// **Why a study run's result was NOT saved** (`WireStudyReport::not_saved`, backtesthub protocol 10's typed study
    /// report): `vike_study_runner::study_run::StudyPersistError` with its catalog id, each template the words its
    /// `Display` writes (`study_files_tests.rs` holds every one to them). The OS's and serde's words are text params.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum NoteBacktesthubStudyNotSaved with ids NoteBacktesthubStudyNotSavedId {
        /// An artifact named as one of the run directory's own documents (`reserved`, `vike_runs::RESERVED_FILES`).
        ReservedArtifact { name: String, reserved: String } => "backtesthub.study.not_saved.reserved_artifact":
            "the study returned an artifact called {name:?}, which is one of the run directory's own documents \
             ({reserved}) — rename it in the study",
        /// An artifact name that is no file name (`why`, `vike_user_research::valid_artifact_name`'s rule).
        InvalidArtifact { name: String, why: &'static str } => "backtesthub.study.not_saved.invalid_artifact":
            "artifact name {name:?}: {why}",
        /// The run directory could not be created.
        RunDir { path: String, why: String } => "backtesthub.study.not_saved.run_dir":
            "cannot create {path}: {why}",
        /// One of the run's own documents could not be written.
        RunWrite { path: String, why: String } => "backtesthub.study.not_saved.run_write":
            "cannot write {path}: {why}",
        /// One of the run's own documents (`file`) did not write as JSON.
        RunSerialize { file: &'static str, why: String } => "backtesthub.study.not_saved.run_serialize":
            "cannot serialize {file}: {why}",
        /// No free run id under the runs folder after `attempts` tries.
        RunIdExhausted { root: String, attempts: u32 } => "backtesthub.study.not_saved.run_id_exhausted":
            "no free run id under {root} after {attempts} tries",
        /// One artifact file could not be written.
        ArtifactWrite { path: String, why: String } => "backtesthub.study.not_saved.artifact_write":
            "cannot write {path}: {why}",
    }
}

/// `why` with its catalog id. EXHAUSTIVE, both enums: a new way a result goes unsaved is a row of the catalog above
/// or does not compile.
fn not_saved_note(why: &StudyPersistError) -> NoteBacktesthubStudyNotSaved {
    let shown = |path: &Path| path.display().to_string();
    match why {
        StudyPersistError::ReservedArtifact { name } => {
            NoteBacktesthubStudyNotSaved::ReservedArtifact {
                name: name.clone(),
                reserved: RESERVED_FILES.join(", "),
            }
        }
        StudyPersistError::InvalidArtifact { name, why } => {
            NoteBacktesthubStudyNotSaved::InvalidArtifact { name: name.clone(), why }
        }
        StudyPersistError::Run(RunPersistError::Dir { path, why }) => {
            NoteBacktesthubStudyNotSaved::RunDir { path: shown(path), why: why.clone() }
        }
        StudyPersistError::Run(RunPersistError::Write { path, why }) => {
            NoteBacktesthubStudyNotSaved::RunWrite { path: shown(path), why: why.clone() }
        }
        StudyPersistError::Run(RunPersistError::Serialize { file, why }) => {
            NoteBacktesthubStudyNotSaved::RunSerialize { file, why: why.clone() }
        }
        StudyPersistError::Run(RunPersistError::IdExhausted { root, attempts }) => {
            NoteBacktesthubStudyNotSaved::RunIdExhausted { root: shown(root), attempts: *attempts }
        }
        StudyPersistError::Artifact { path, why } => {
            NoteBacktesthubStudyNotSaved::ArtifactWrite { path: shown(path), why: why.clone() }
        }
    }
}

/// Every artifact by name and size: `on_disk` when the run was saved, else the returned text's length.
fn wire_artifacts(
    outcome: &StudyOutcome,
    on_disk: impl Fn(&str) -> Option<u64>,
) -> Vec<WireStudyArtifact> {
    outcome
        .artifacts()
        .iter()
        .map(|(name, body)| WireStudyArtifact {
            name: name.clone(),
            bytes: on_disk(name).unwrap_or(body.len() as u64),
        })
        .collect()
}

/// The file names of a study folder's recipes, in [`recipes`]' order.
fn recipe_names(dir: &Path) -> Vec<String> {
    let listed = recipes(dir);
    listed.iter().filter_map(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).collect()
}

/// `ListStudies`: every study of `studies_root`, both tiers, with its recipe FILE NAMES (never a file's
/// text), and every scan failure in words.
pub(crate) fn study_listing(studies_root: &Path) -> WireStudyListing {
    let listing = list_studies(studies_root);
    WireStudyListing {
        root: listing.root.display().to_string(),
        studies: listing
            .studies
            .iter()
            .map(|s| WireListedStudy {
                name: s.name.clone(),
                tier: tier_wire(s.tier),
                recipes: recipe_names(&s.dir),
            })
            .collect(),
        diagnostics: listing.diagnostics.iter().map(ToString::to_string).collect(),
    }
}

/// The mark store beside the runs folder `runs_root` is in (`users/<id>/runs/runs.db` → `users/<id>/marks`, a SIBLING
/// of `runs/`: `vike_paths::state_path::MARKS_SUBDIR` argues why).
pub(crate) fn marks_root(runs_root: &Path) -> PathBuf {
    runs_root.parent().unwrap_or(runs_root).with_file_name(MARKS_SUBDIR)
}

/// The mark prefix that makes a run a BASELINE (`vike-trader backtest tag --as baseline/<name>`,
/// `crates/vike-trader/src/cmd/backtest/read/selector.rs`'s convention).
const BASELINE_MARK: &str = "baseline/";

/// **`ListRuns`** (backtest protocol 12, decision 0331): page `page` of the runs under `runs_root` that `filter` holds,
/// in `sort`'s order, each row read from its row of the runs database (`vike_runs::list_runs`: its numbers, window,
/// units, tags and kept text, no manifest parsed), and `total` the count after the filter. Unfinished runs are listed:
/// `live` says the state of the job of a run id (`Queued`, `Running`), and an unfinished run no job runs is
/// `Stopped` (a daemon stopped under it). A job's unfinished run carries the kind, strategy file, series, interval and
/// window its submit wrote (`crate::backtesthub_server::jobs`' `open_run`), and the filter holds it by them; its
/// numbers stay absent until it ends. A forward run with no end is `Trading`. A run is a BASELINE when a mark named
/// `baseline/…` points at it ([`marks_root`], read once per page; a store that cannot be read is one more diagnostic).
/// The page's diagnostics are the indexed scan's (`vike_runs::scan_runs_indexed`, which the retention reads too).
///
/// Asked `whole`, a reader's page (`vike-trader backtest`): each finished row also its whole manifest and the
/// `vike_runs::RUN_DOCUMENTS` it holds (a bitset), and the page every mark.
pub(crate) fn runs_page(
    runs_root: &Path,
    filter: &RunFilter,
    sort: RunSort,
    page: usize,
    page_size: usize,
    whole: bool,
    live: impl Fn(&str) -> Option<RunStateWire>,
) -> WireRunList {
    let page_size = held_page_size(page_size);
    let scan = vike_runs::scan_runs_indexed(runs_root);
    let mut diagnostics: Vec<String> = scan.diagnostics.iter().map(ToString::to_string).collect();
    let marks = match vike_runs::all_marks(&marks_root(runs_root)) {
        Ok(marks) => marks,
        Err(why) => {
            diagnostics.push(why);
            Vec::new()
        }
    };
    let list =
        vike_runs::list_runs(runs_root, filter, sort, page, page_size).unwrap_or_else(|why| {
            diagnostics.push(why);
            vike_runs::RunList::default()
        });
    let runs = list
        .runs
        .into_iter()
        .map(|run| {
            let dir = runs_root.join(&run.run_id);
            let state = match (run.finished, run.run_kind) {
                (false, _) => live(&run.run_id).unwrap_or(RunStateWire::Stopped),
                (true, Some(RunKind::Forward)) if !run.forward_ended => RunStateWire::Trading,
                (true, _) => RunStateWire::Finished,
            };
            let started_ms = run.started_ms();
            let baseline = marks
                .iter()
                .any(|(name, mark)| name.starts_with(BASELINE_MARK) && mark.run_id == run.run_id);
            let whole = whole && run.finished;
            WireListedRun {
                kind: run.run_kind.unwrap_or_default(),
                produced_by: run.produced_by,
                state,
                started_ms,
                duration_ms: run.finished_ms.zip(started_ms).map(|(end, start)| end - start),
                strategy_file: run.strategy_file,
                series: run.listing.series,
                interval_ms: run.listing.interval_ms,
                from_ms: run.listing.from_ms,
                to_ms: run.listing.to_ms,
                units: run.listing.units,
                figures: run.listing.figures,
                tags: run.tags,
                baseline,
                has_report: run.has_report,
                has_source: run.has_source,
                manifest: whole
                    .then(|| vike_runs::read_manifest(&dir).ok())
                    .flatten()
                    .and_then(|manifest| serde_json::to_value(manifest).ok()),
                documents: if whole { vike_runs::held_documents(&dir) } else { 0 },
                run_id: run.run_id,
            }
        })
        .collect();
    let marks = if whole {
        marks
            .into_iter()
            .filter_map(|(name, mark)| {
                Some(WireRunMark { name, document: serde_json::to_value(mark).ok()? })
            })
            .collect()
    } else {
        Vec::new()
    };
    WireRunList {
        root: runs_root.display().to_string(),
        total: usize::try_from(list.total).unwrap_or(usize::MAX),
        page,
        page_size,
        runs,
        diagnostic_total: diagnostics.len(),
        diagnostics: diagnostics.into_iter().take(RUN_DIAGNOSTICS_MAX).collect(),
        marks,
    }
}

/// A manifest's or a mark's RFC-3339 time (`vike_model::time::utc_rfc3339`'s spelling, or any other RFC-3339 one) as
/// epoch ms, what the saved runs' answers carry (protocol 10); `None` for a text that is no such time.
fn utc_ms(text: &str) -> Option<i64> {
    parse_rfc3339_ms(text, MissingZone::Refuse)
}

/// `TagRun`: `add` labels and a `note` into the finished run `run_id`'s sidecar (`vike_runs::add_tags`), then the mark
/// `mark` pointed at it (`vike_runs::write_mark`, the move recorded and the note carried), what was written answered.
/// `now` is unix SECONDS, the stamp both writers take.
pub(crate) fn tag_run(
    runs_root: &Path,
    run_id: &str,
    add: &[String],
    note: Option<&str>,
    mark: Option<&str>,
    now: i64,
) -> Result<WireRunTagged, RefusalBacktesthub> {
    let dir = vike_runs::finished_run_dir(runs_root, run_id).map_err(|e| {
        RefusalBacktesthub::RunNotFinished { run: run_id.to_string(), why: e.to_string() }
    })?;
    let unwritten =
        |why: String| RefusalBacktesthub::TagNotWritten { run: run_id.to_string(), why };
    let mut tagged = WireRunTagged::default();
    if !add.is_empty() || note.is_some() {
        tagged.tags =
            vike_runs::add_tags(&dir, add, note, now).map_err(|e| unwritten(e.to_string()))?.tags;
    }
    if let Some(name) = mark {
        let marks = marks_root(runs_root);
        // What it pointed at before, read before the write so the answer can show the move; a new mark is no error.
        tagged.previous = match vike_runs::read_mark(&marks, name) {
            Ok(previous) => Some(previous.run_id),
            Err(MarkError::Missing { .. }) => None,
            Err(e) => return Err(unwritten(e.to_string())),
        };
        let written = vike_runs::write_mark(&marks, name, run_id, note, now)
            .map_err(|e| unwritten(e.to_string()))?;
        tagged.marked_ms = utc_ms(&written.marked_at);
    }
    Ok(tagged)
}

/// `ListPrunableRuns`: the runs `retention` would remove from `runs_root` (`vike_runs::RunRetention::runs_to_prune`),
/// oldest first within each strategy file; with no retention, none.
pub(crate) fn prunable_runs(
    runs_root: &Path,
    retention: Option<&RunRetention>,
) -> Result<WirePrunableRuns, RefusalBacktesthub> {
    let Some(retention) = retention else { return Ok(WirePrunableRuns::default()) };
    let scan = vike_runs::scan_runs(runs_root);
    let runs = retention
        .runs_to_prune(&scan)
        .map_err(|why| RefusalBacktesthub::PruneUnknowable { why })?
        .into_iter()
        .map(|run| WirePrunableRun {
            run_id: run.run_id.clone(),
            strategy_file: run.manifest.strategy_file().unwrap_or_default().to_string(),
            finished_ms: utc_ms(&run.manifest.finished_at),
        })
        .collect();
    Ok(WirePrunableRuns { keep_per_strategy: Some(retention.keep_per_strategy), runs })
}

/// `ReadRunArtifact`: up to `length` bytes (0 and anything above it is
/// `vike_backtesthub_client::study::RUN_ARTIFACT_PAGE`) from `offset` of the document `file` of the
/// finished run `run_id` — one of its own `vike_runs::RUN_DOCUMENTS`, made from its sections for this read
/// (`vike_runs::read_document`, byte for byte the file it was), or an artifact the run's manifest declares under a
/// valid artifact name, a file the run keeps (`vike_runs::read_run_file`).
pub(crate) fn run_artifact(
    runs_root: &Path,
    run_id: &str,
    file: &str,
    offset: u64,
    length: u64,
) -> Result<WireRunArtifact, RefusalBacktesthubStudy> {
    let unread =
        |e: vike_runs::RunReadError| RefusalBacktesthubStudy::RunUnread { why: e.to_string() };
    let dir = vike_runs::finished_run_dir(runs_root, run_id).map_err(unread)?;
    let length = match length {
        0 => RUN_ARTIFACT_PAGE,
        n => n.min(RUN_ARTIFACT_PAGE),
    };
    if RUN_DOCUMENTS.contains(&file) {
        let document = vike_runs::read_document(&dir, file).map_err(|e| {
            let (path, why) = (dir.join(file).display().to_string(), e.to_string());
            RefusalBacktesthubStudy::ArtifactUnreadable { path, why }
        })?;
        let total = document.len() as u64;
        let from = offset.min(total) as usize;
        let to = offset.saturating_add(length).min(total) as usize;
        return Ok(WireRunArtifact::of(run_id, file, offset, total, &document[from..to]));
    }
    let manifest = vike_runs::read_manifest(&dir).map_err(unread)?;
    let declared =
        StudyDetail::of(&manifest).is_some_and(|d| d.artifacts.iter().any(|a| a == file));
    if !declared {
        let refusal = RefusalBacktesthubStudy::NoArtifact {
            run: run_id.to_string(),
            file: file.to_string(),
            documents: RUN_DOCUMENTS.join(", "),
        };
        return Err(refusal);
    }
    valid_artifact_name(file).map_err(|why| {
        let (file, why) = (file.to_string(), why.to_string());
        RefusalBacktesthubStudy::ArtifactName { file, why }
    })?;
    let artifact = vike_runs::read_run_file(&dir, file).map_err(|e| {
        let (path, why) = (dir.join(file).display().to_string(), e.to_string());
        RefusalBacktesthubStudy::ArtifactUnreadable { path, why }
    })?;
    let total = artifact.len() as u64;
    let from = offset.min(total) as usize;
    let to = offset.saturating_add(length).min(total) as usize;
    Ok(WireRunArtifact::of(run_id, file, offset, total, &artifact[from..to]))
}

#[path = "study_files_tests.rs"]
#[cfg(test)]
pub(crate) mod study_files_tests;
