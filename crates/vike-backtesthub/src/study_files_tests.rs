use super::*;
use crate::scratch_runs::ScratchRuns;
use std::path::Path;
use std::sync::Arc;
use vike_model::time::utc_rfc3339;
use vike_runs::{MANIFEST_FILE, REPORT_FILE};
use vike_study_runner::study_run::{StudyPersistError, StudyRunRequest, run_study_with};
use vike_user_research::{StudyContext, StudyError};

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
    std::fs::write(path, text).expect("write");
}

/// A server's study folder: a Rhai study with two recipes, a Rust study with none.
fn studies() -> tempfile::TempDir {
    let root = tempfile::tempdir().expect("a temp dir");
    write(&root.path().join("rhai/fixture/fixture.rhai"), "fn run(ctx, params) { outcome() }\n");
    write(&root.path().join("rhai/fixture/wide.toml"), "lookback = 50\n");
    write(&root.path().join("rhai/fixture/baseline.toml"), "lookback = 20\n");
    write(&root.path().join("rust/cohort/cohort.rs"), "//! A study.\n");
    root
}

/// `ListStudies`: each study by name and tier, with its recipe FILE NAMES in name order.
#[test]
fn the_study_list_names_each_study_its_tier_and_its_recipe_files() {
    let root = studies();
    let listing = study_listing(root.path());
    assert_eq!(listing.root, root.path().display().to_string());
    let rows: Vec<(&str, StudyTierWire, Vec<&str>)> = listing
        .studies
        .iter()
        .map(|s| (s.name.as_str(), s.tier, s.recipes.iter().map(String::as_str).collect()))
        .collect();
    assert_eq!(
        rows,
        [
            ("fixture", StudyTierWire::Rhai, vec!["baseline.toml", "wide.toml"]),
            ("cohort", StudyTierWire::Rust, vec![]),
        ]
    );
    assert!(listing.diagnostics.is_empty(), "{:?}", listing.diagnostics);
}

/// ⚠ A study is found only by THIS server's listing, in its own tier (no tier is the Rust tier), so a
/// name that is a path, or a study of the other tier, runs nothing.
#[test]
fn a_study_is_found_only_by_the_listing_and_in_its_own_tier() {
    let root = studies();
    let rhai = listed_study(root.path(), "fixture", Some(StudyTierWire::Rhai)).expect("listed");
    assert_eq!((rhai.tier, rhai.dir), (StudyTier::Rhai, root.path().join("rhai/fixture")));
    assert_eq!(listed_study(root.path(), "cohort", None).expect("listed").tier, StudyTier::Rust);
    for (name, tier) in [
        ("fixture", None),
        ("cohort", Some(StudyTierWire::Rhai)),
        ("../rust/cohort", Some(StudyTierWire::Rust)),
        ("", None),
    ] {
        let refused = listed_study(root.path(), name, tier).expect_err(name).to_string();
        assert!(refused.contains("nothing was run"), "{refused}");
    }
}

/// A recipe FILE is read only when the study's folder lists it, and never beside recipe text.
#[test]
fn a_recipe_file_is_read_only_when_the_folder_lists_it() {
    let root = studies();
    let study = listed_study(root.path(), "fixture", Some(StudyTierWire::Rhai)).expect("listed");
    let (params, config) = recipe_file(&study, "baseline.toml", "").expect("listed");
    assert_eq!(params.get("lookback").and_then(toml::Value::as_integer), Some(20));
    assert_eq!(config.name.as_deref(), Some("baseline"));
    let missing = recipe_file(&study, "missing.toml", "").expect_err("not listed").to_string();
    assert!(missing.contains("baseline.toml"), "it names the recipes there are: {missing}");
    assert!(recipe_file(&study, "../../rust/cohort/cohort.rs", "").is_err());
    let both =
        recipe_file(&study, "baseline.toml", "x = 1\n").expect_err("two recipes").to_string();
    assert!(both.contains("one run, one recipe"), "{both}");
}

/// An EMPTY bound is unbounded on that side; a window that ends before it starts is refused.
#[test]
fn an_empty_bound_is_unbounded_and_a_backwards_window_is_refused() {
    assert_eq!(study_window("", ""), Ok(TimestampRange::all()));
    assert_eq!(
        study_window("", "1785906000"),
        Ok(TimestampRange { start: None, end: Some(1_785_906_000_000) })
    );
    let backwards = study_window("2026-01-02", "2026-01-01").expect_err("backwards");
    assert!(backwards.to_string().contains("after"));
    let unparsed = study_window("yesterday", "").expect_err("no grammar");
    assert!(unparsed.to_string().contains("YYYY-MM-DD"));
}

/// A finished study run under `runs`, left by the one persistence path, with the artifact
/// `fold_scores.csv`; its id. `crate::home_files`' tests delete one.
pub(crate) fn a_saved_study_run(runs: &Path, scratch: &Path) -> String {
    let params = toml::Value::Table(toml::Table::new());
    let entry = |_ctx: &StudyContext, _params: &toml::Value| -> Result<StudyOutcome, StudyError> {
        let mut outcome = StudyOutcome::new();
        outcome.metric("sharpe", 1.0)?;
        outcome.artifact("fold_scores.csv", "fold,score\n0,0.5\n")?;
        Ok(outcome)
    };
    let run = run_study_with(
        &entry,
        StudyRunRequest {
            study: "fixture",
            params: &params,
            store: Arc::new(vike_data::HistoryStoreMemory::new()),
            learner: None,
            sim: None,
            window: TimestampRange::all(),
            scratch: scratch.to_path_buf(),
            runs_root: runs,
            produced_by: "study_files_tests",
            git_sha: None,
            config: RunConfig { path: None, name: None },
            clock: &vike_model::ClockLive,
            cost: || None,
        },
    )
    .expect("the run is saved");
    run.run_id
}

/// `ListRuns` (protocol 12) over every run, newest first, no job asked: [`runs_page`]'s plain call.
fn page_of(runs: &Path, whole: bool) -> WireRunList {
    runs_page(runs, &RunFilter::default(), RunSort::Newest, 0, 0, whole, |_| None)
}

/// `ListRuns`: a saved study run is a row of its kind, its producer and its state, and no number (R6).
#[test]
fn the_runs_page_lists_a_saved_study_run() {
    let (runs, scratch) = (ScratchRuns::new(), tempfile::tempdir().expect("dir"));
    let id = a_saved_study_run(runs.path(), scratch.path());
    let page = page_of(runs.path(), false);
    assert_eq!((page.total, page.root), (1, runs.path().display().to_string()));
    let row = &page.runs[0];
    assert_eq!(
        (row.run_id.as_str(), row.kind, row.state, row.has_report),
        (id.as_str(), RunKind::Study, RunStateWire::Finished, true)
    );
    assert_eq!(row.produced_by.as_deref(), Some("study_files_tests"));
    assert_eq!(row.figures, vike_runs::RunFigures::default(), "a study fills no number");
}

/// **A running job lists `Running`, a waiting one `Queued`, and an unfinished run no job runs `Stopped`** (a daemon
/// stopped under it); a finished run is `Finished` and a forward run that has not ended `Trading`. The filter's total
/// counts the unfinished runs too.
#[test]
fn an_unfinished_run_is_its_jobs_state_or_stopped() {
    let runs = ScratchRuns::new();
    let unfinished = |second| vike_runs::create_run_dir(runs.path(), second, None).unwrap().run_id;
    let (running, queued, stopped) =
        (unfinished(1_756_000_001), unfinished(1_756_000_002), unfinished(1_756_000_003));
    let forward = vike_runs::ForwardRun {
        schema: vike_runs::FORWARD_RUN_SCHEMA,
        mount_id: "binance__BTCUSDT__1m".to_string(),
        venue: "binance".to_string(),
        symbol: "BTCUSDT".to_string(),
        interval: "1m".to_string(),
        account: "binance/PAPER-1".to_string(),
        strategy_file: "trend/ema.rhai".to_string(),
        strategy_sha256: String::new(),
        params: Default::default(),
        reference_run: None,
        started_ms: 1_756_000_004_000,
    };
    let trading =
        vike_runs::write_forward_run(runs.path(), &forward, Some(60_000), None, None).unwrap();
    let live = |id: &str| {
        (id == running)
            .then_some(RunStateWire::Running)
            .or_else(|| (id == queued).then_some(RunStateWire::Queued))
    };
    let page = runs_page(runs.path(), &RunFilter::default(), RunSort::Newest, 0, 0, false, live);
    let states: Vec<(&str, RunStateWire)> =
        page.runs.iter().map(|row| (row.run_id.as_str(), row.state)).collect();
    assert_eq!(
        states,
        [
            (trading.run_id.as_str(), RunStateWire::Trading),
            (stopped.as_str(), RunStateWire::Stopped),
            (queued.as_str(), RunStateWire::Queued),
            (running.as_str(), RunStateWire::Running),
        ],
        "newest first"
    );
    assert_eq!(page.total, 4);
    assert_eq!(
        page.runs[1].started_ms,
        Some(1_756_000_003_000),
        "an unfinished run's start is its id's"
    );
    vike_runs::end_forward_run(&trading.path, 1_756_000_064_000).unwrap();
    let ended = page_of(runs.path(), false);
    assert_eq!(
        (ended.runs[0].state, ended.runs[0].to_ms),
        (RunStateWire::Finished, Some(1_756_000_064_000))
    );
}

/// `ListRuns`' filter and sort reach the runs database's one query (`vike_runs::list_runs`): a kind filter holds its
/// runs alone and `total` counts them; a return sort ranks by the row's number, an absent one last.
#[test]
fn the_runs_page_filters_and_sorts_by_the_rows_columns() {
    let runs = ScratchRuns::new();
    let saved = |second: i64, protocol: &str, total_return: Option<f64>| {
        let dir = vike_runs::create_run_dir(runs.path(), second, None).unwrap();
        let mut results = vike_runs::RunWriter::create_in(&dir.path).unwrap();
        results.section(vike_runs::REPORT_SECTION, b"{}").unwrap();
        let figures = vike_runs::RunFigures { total_return, ..vike_runs::RunFigures::default() };
        results.listing(vike_runs::RunListing { figures, ..vike_runs::RunListing::default() });
        let (started, finished) = (utc_rfc3339(second), utc_rfc3339(second + 1));
        let manifest = format!(
            r#"{{"run_id":"{}","kind":"backtest","produced_by":"t","started_at":"{started}",
                 "finished_at":"{finished}","git_sha":null,"config":{{"path":null,"name":null}},
                 "detail":{{"protocol":"{protocol}"}}}}"#,
            dir.run_id
        );
        results.finish_run(&serde_json::from_str(&manifest).unwrap()).unwrap();
        dir.run_id
    };
    let low = saved(1_756_000_001, "single", Some(0.1));
    let walk = saved(1_756_000_002, "walkforward", Some(0.5));
    let none = saved(1_756_000_003, "single", None);
    let high = saved(1_756_000_004, "single", Some(0.9));
    let ids = |page: &WireRunList| page.runs.iter().map(|r| r.run_id.clone()).collect::<Vec<_>>();
    let singles = RunFilter { kind: Some(RunKind::Backtest), ..RunFilter::default() };
    let by_return = runs_page(runs.path(), &singles, RunSort::Return, 0, 0, false, |_| None);
    assert_eq!((by_return.total, ids(&by_return)), (3, vec![high, low, none]));
    assert_eq!(by_return.runs[0].figures.total_return, Some(0.9));
    assert_eq!(
        by_return.runs[0].duration_ms,
        Some(1_000),
        "finished one second after its id's start"
    );
    let walks = RunFilter { kind: Some(RunKind::Walkforward), ..RunFilter::default() };
    let page = runs_page(runs.path(), &walks, RunSort::Newest, 0, 0, false, |_| None);
    assert_eq!((page.total, ids(&page)), (1, vec![walk]));
}

/// `ReadRunArtifact`: a declared artifact reads in pages; an undeclared file (the run's job record is a file of it, no
/// artifact), a path out of the run and a run id that is a path are refused.
#[test]
fn a_study_runs_artifact_reads_in_pages_and_nothing_else_does() {
    let (runs, scratch) = (ScratchRuns::new(), tempfile::tempdir().expect("dir"));
    let id = a_saved_study_run(runs.path(), scratch.path());
    let whole = run_artifact(runs.path(), &id, "fold_scores.csv", 0, 0).expect("declared");
    assert_eq!((whole.total, whole.data), (17, b"fold,score\n0,0.5\n".to_vec()));
    let part = run_artifact(runs.path(), &id, "fold_scores.csv", 11, 3).expect("declared");
    assert_eq!((part.offset, part.data), (11, b"0,0".to_vec()));
    for (run, file) in [
        (id.as_str(), vike_runs::JOB_FILE),
        (id.as_str(), "../fold_scores.csv"),
        ("..", "fold_scores.csv"),
        ("no-such-run", "fold_scores.csv"),
    ] {
        assert!(run_artifact(runs.path(), run, file, 0, 0).is_err(), "{run} {file}");
    }
}

/// ⚠ A declared artifact is a file of the run in its runs database, never a file on disk: one planted beside the
/// database under the run's id is not read.
#[test]
fn an_artifact_is_read_from_the_run_never_from_a_file_beside_it() {
    let (runs, scratch) = (ScratchRuns::new(), tempfile::tempdir().expect("dir"));
    let id = a_saved_study_run(runs.path(), scratch.path());
    write(&runs.folder().join(&id).join("fold_scores.csv"), "secret");
    let read = run_artifact(runs.path(), &id, "fold_scores.csv", 0, 0).expect("declared");
    assert_eq!(read.data, b"fold,score\n0,0.5\n".to_vec(), "the run's own artifact");
}

/// A result the runner could not save: a NaN metric, an ordinary one and an artifact.
fn not_persisted() -> StudyRunError {
    let mut outcome = StudyOutcome::new();
    outcome.metric("sharpe", f64::NAN).expect("a metric");
    outcome.metric("hit_rate", 0.5).expect("a metric");
    outcome.artifact("fold_scores.csv", "fold,score\n0,0.5\n").expect("an artifact");
    StudyRunError::NotPersisted {
        outcome: Box::new(outcome),
        why: StudyPersistError::Artifact {
            path: "/srv/runs/1-1/fold_scores.csv".into(),
            why: "No space left on device".to_string(),
        },
    }
}

fn request(report_unsaved_result: bool) -> StudyRunRequestWire {
    StudyRunRequestWire {
        study: "cohort".to_string(),
        report_unsaved_result,
        ..StudyRunRequestWire::default()
    }
}

/// ⚠ A client that ASKED gets the numbers of a run that could not be saved, with the reason and no run.
#[test]
fn an_unsaved_result_answers_its_numbers_to_a_client_that_asked() {
    let report = study_report(&request(true), Err(not_persisted())).expect("a report");
    assert_eq!((&report.run_id, &report.dir, &report.manifest), (&None, &None, &None));
    let why = report.not_saved.clone().expect("the reason");
    let words = |note: &vike_errors::KeptError| {
        Some(vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &note.code()))
    };
    let said = vike_backtesthub_client::document::worded(&why, &words);
    assert_eq!(said, "cannot write /srv/runs/1-1/fold_scores.csv: No space left on device");
    assert!(RefusalBacktesthubLegacy::words_of(&why).is_none(), "an id, not carried words");
    assert_eq!(report.study, "cohort");
    assert_eq!(
        report.report,
        ReportWire::study(&[("sharpe".to_string(), f64::NAN), ("hit_rate".to_string(), 0.5)])
    );
    // What `vike-trader research study` prints of it: the very document a protocol-9 server sent.
    let document = serde_json::to_string(&report.to_document(&words)).expect("encodes");
    assert_eq!(
        document,
        r#"{"not_saved":"cannot write /srv/runs/1-1/fold_scores.csv: No space left on device","study":"cohort","metrics":[{"name":"sharpe","value":null,"nonfinite":"NaN","text":"NaN"},{"name":"hit_rate","value":0.5,"nonfinite":null,"text":"0.500000"}],"artifacts":[{"name":"fold_scores.csv","bytes":17}]}"#
    );
    assert_eq!(
        report.artifacts,
        [WireStudyArtifact { name: "fold_scores.csv".to_string(), bytes: 17 }]
    );
}

/// ⚠ …and every OTHER client (an older `vike-trader`) gets today's error, the runner's own sentence, so it
/// can never read an unsaved result as a saved run.
#[test]
fn an_unsaved_result_is_an_error_to_a_client_that_did_not_ask() {
    let sentence = not_persisted().to_string();
    let frame = study_report(&request(false), Err(not_persisted())).expect_err("an error");
    assert_eq!(frame.id, "backtest.study.failed");
    let refused = frame.text;
    assert_eq!(refused, sentence);
    assert!(refused.contains("NOT saved (2 metric(s) and 1 artifact(s) are still in hand)"));
}

/// A `whole` page (`vike-trader backtest`'s reads, the cloud plan's row 4.5): each row its manifest and the documents it
/// holds, the page every mark; a run's own document reads through `ReadRunArtifact`. A plain page carries none of it.
/// **A `baseline/…` mark makes its run a baseline** on both pages; a mark of another name does not.
#[test]
fn a_whole_page_carries_the_manifest_the_documents_and_the_marks() {
    let (root, scratch) = (tempfile::tempdir().expect("dir"), tempfile::tempdir().expect("dir"));
    let runs = root.path().join("runs").join("runs.db");
    let id = a_saved_study_run(&runs, scratch.path());
    let other = a_saved_study_run(&runs, scratch.path());
    vike_runs::write_mark(&marks_root(&runs), "baseline/study", &id, None, 1).expect("a mark");
    vike_runs::write_mark(&marks_root(&runs), "best/study", &other, None, 1).expect("a mark");
    let baselines = |page: &WireRunList| -> Vec<(String, bool)> {
        page.runs.iter().map(|row| (row.run_id.clone(), row.baseline)).collect()
    };
    let page = page_of(&runs, true);
    let mut expected = vec![(id.clone(), true), (other.clone(), false)];
    expected.sort_by(|a, b| b.0.cmp(&a.0));
    assert_eq!(baselines(&page), expected, "the baseline mark's run alone, newest first");
    let plain = page_of(&runs, false);
    assert_eq!(baselines(&plain), expected, "on a plain page too");
    let row = page.runs.iter().find(|row| row.run_id == id).expect("listed");
    assert_eq!(row.manifest.as_ref().and_then(|m| m["run_id"].as_str()), Some(id.as_str()));
    for document in [MANIFEST_FILE, REPORT_FILE] {
        let bit = vike_runs::run_document_bit(document);
        assert!(bit != 0 && row.documents & bit == bit, "{document}: {:b}", row.documents);
    }
    assert_eq!(row.documents & vike_runs::run_document_bit(vike_runs::TRADES_FILE), 0);
    let mut marks: Vec<(&str, Option<&str>)> =
        page.marks.iter().map(|m| (m.name.as_str(), m.document["run_id"].as_str())).collect();
    marks.sort_unstable();
    assert_eq!(
        marks,
        [("baseline/study", Some(id.as_str())), ("best/study", Some(other.as_str()))]
    );
    assert!(
        plain.runs.iter().all(|row| row.manifest.is_none() && row.documents == 0)
            && plain.marks.is_empty()
    );
    let report = run_artifact(&runs, &id, REPORT_FILE, 0, 0).expect("a run's own document");
    assert!(report.total > 0 && !report.data.is_empty());
}

/// **`ReadRunArtifact source.txt`** reads the strategy text a run of the user's kept (`vike_runs::SOURCE_FILE`, its row
/// `has_source`), and refuses it, as any document a run does not hold, for a run that kept none.
#[test]
fn the_kept_strategy_text_reads_as_a_document_and_a_run_with_none_refuses_it() {
    const TEXT: &str = "//! sma.\npub fn build() {}\n";
    let runs = ScratchRuns::new();
    let saved = |second: i64, text: Option<&str>| {
        let dir = vike_runs::create_run_dir(runs.path(), second, None).unwrap();
        let mut results = vike_runs::RunWriter::create_in(&dir.path).unwrap();
        results.section(vike_runs::REPORT_SECTION, b"{}").unwrap();
        if let Some(text) = text {
            results.strategy_text(text).unwrap();
        }
        let sha = vike_hub_protocol::hash::sha256_hex(TEXT.as_bytes());
        let manifest = format!(
            r#"{{"run_id":"{}","kind":"backtest","produced_by":"t","started_at":"{at}","finished_at":"{at}",
                 "git_sha":null,"config":{{"path":null,"name":null}},
                 "detail":{{"protocol":"single","strategy_file":"trend/sma.rs","strategy_sha256":"{sha}"}}}}"#,
            dir.run_id,
            at = utc_rfc3339(second),
        );
        results.finish_run(&serde_json::from_str(&manifest).unwrap()).unwrap();
        dir.run_id
    };
    let (kept, none) = (saved(1_756_000_001, Some(TEXT)), saved(1_756_000_002, None));
    let read = run_artifact(runs.path(), &kept, vike_runs::SOURCE_FILE, 0, 0).expect("its text");
    assert_eq!((read.total, read.data.as_slice()), (TEXT.len() as u64, TEXT.as_bytes()));
    let refused = run_artifact(runs.path(), &none, vike_runs::SOURCE_FILE, 0, 0)
        .expect_err("a run that kept no text");
    assert!(refused.to_string().contains(vike_runs::SOURCE_FILE), "{refused}");
    let has_source: Vec<(String, bool)> = page_of(runs.path(), false)
        .runs
        .into_iter()
        .map(|row| (row.run_id, row.has_source))
        .collect();
    assert_eq!(has_source, [(none, false), (kept, true)]);
}

/// A finished run at `dir` (`<runs database>/<run id>`) as `vike_runs`' writer lays one down: an empty report section
/// and `manifest` (its text, parsed), in one transaction.
fn finished(dir: &std::path::Path, manifest: &str) {
    let mut results = vike_runs::RunWriter::create_in(dir).expect("a run's parts");
    results.section(vike_runs::REPORT_SECTION, b"{}").expect("report");
    results.finish_run(&serde_json::from_str(manifest).expect("manifest")).expect("manifest");
}

/// A row's start is its id's second (the instant its manifest names) and is never parsed off the manifest, so a
/// manifest whose times are no time still lists its run with its start, and with no duration.
#[test]
fn a_rows_start_is_its_ids_second() {
    let root = tempfile::tempdir().expect("dir");
    let runs = root.path().join("runs").join("runs.db");
    for (id, at) in [("1756000000-1-0", "2025-08-24T01:46:41Z"), ("1756000002-1-0", "yesterday")] {
        finished(
            &runs.join(id),
            &format!(
                r#"{{"run_id":"{id}","kind":"backtest","produced_by":"t","started_at":"{at}",
                     "finished_at":"{at}","git_sha":null,"config":{{"path":null,"name":null}},
                     "detail":{{}}}}"#
            ),
        );
    }
    let page = page_of(&runs, false);
    let started: Vec<(Option<i64>, Option<i64>)> =
        page.runs.iter().map(|r| (r.started_ms, r.duration_ms)).collect();
    assert_eq!(started, [(Some(1_756_000_002_000), None), (Some(1_756_000_000_000), Some(1_000))]);
}

/// `TagRun`: the tags and the note go into the run's sidecar and the mark is pointed at it, the move answered; a run
/// that is no finished run and a mark name that is a path are refused.
#[test]
fn a_tag_writes_the_sidecar_and_the_mark_and_answers_the_move() {
    let (root, scratch) = (tempfile::tempdir().expect("dir"), tempfile::tempdir().expect("dir"));
    let runs = root.path().join("runs").join("runs.db");
    let first = a_saved_study_run(&runs, scratch.path());
    let second = a_saved_study_run(&runs, scratch.path());
    let tagged = tag_run(&runs, &first, &["ci".to_string()], Some("why"), Some("baseline/m"), 1)
        .expect("tagged");
    assert_eq!((tagged.tags, tagged.previous), (vec!["ci".to_string()], None));
    // The mark's own RFC-3339 text, written at second 1, parsed back.
    assert_eq!(tagged.marked_ms, Some(1_000));
    let moved = tag_run(&runs, &second, &[], None, Some("baseline/m"), 2).expect("moved");
    assert_eq!((moved.previous.as_deref(), moved.tags.len()), (Some(first.as_str()), 0));
    let mark = vike_runs::read_mark(&marks_root(&runs), "baseline/m").expect("set");
    assert_eq!(mark.run_id, second);
    assert_eq!(vike_runs::read_meta(&runs.join(&first)).expect("a sidecar").tags, ["ci"]);
    for (run, mark) in [("no-such-run", None), ("..", None), (first.as_str(), Some("../out"))] {
        assert!(tag_run(&runs, run, &[], None, mark, 3).is_err(), "{run} {mark:?}");
    }
}

/// `ListPrunableRuns`: off without a retention; with one, the backtests over the count, oldest first, removing none.
#[test]
fn prunable_runs_lists_what_the_retention_would_remove() {
    let root = tempfile::tempdir().expect("dir");
    let runs = root.path().join("runs").join("runs.db");
    assert_eq!(prunable_runs(&runs, None).expect("off"), WirePrunableRuns::default());
    let ids = ["1756000000-1-0", "1756000100-1-0", "1756000200-1-0"];
    for (id, at) in
        ids.iter().zip(["2025-08-24T01:00:00Z", "2025-08-24T01:10:00Z", "2025-08-24T01:20:00Z"])
    {
        finished(
            &runs.join(id),
            &format!(
                r#"{{"run_id":"{id}","kind":"backtest","produced_by":"t","started_at":"{at}",
                     "finished_at":"{at}","git_sha":null,"config":{{"path":null,"name":null}},
                     "detail":{{"protocol":"single","strategy_file":"trend/sma.rs"}}}}"#
            ),
        );
    }
    let retention = RunRetention { keep_per_strategy: 1, marks_root: marks_root(&runs) };
    let listed = prunable_runs(&runs, Some(&retention)).expect("known");
    let found: Vec<&str> = listed.runs.iter().map(|r| r.run_id.as_str()).collect();
    assert_eq!((listed.keep_per_strategy, found), (Some(1), vec![ids[0], ids[1]]));
    assert_eq!(listed.runs[0].strategy_file, "trend/sma.rs");
    // 2025-08-24T01:00:00Z, the manifest's text parsed once.
    assert_eq!(listed.runs[0].finished_ms, Some(1_755_997_200_000));
    assert!(vike_runs::read_manifest(&runs.join(ids[0])).is_ok(), "listing removes nothing");
}

/// **Every way a result goes unsaved says the runner's very words** (the typed study report's note): each
/// `StudyPersistError` variant's catalog note renders, through the enum and through the screens' table alike, the
/// sentence its `Display` writes, so the Studio and `vike-trader research study` show what they always did.
#[test]
fn every_unsaved_note_renders_the_runners_own_words() {
    let path = std::path::PathBuf::from("/srv/runs/1-1/manifest.json");
    let cases = [
        StudyPersistError::ReservedArtifact { name: MANIFEST_FILE.to_string() },
        StudyPersistError::InvalidArtifact { name: "../x".to_string(), why: "bad charset" },
        StudyPersistError::Run(RunPersistError::Dir { path: path.clone(), why: "denied".into() }),
        StudyPersistError::Run(RunPersistError::Write { path: path.clone(), why: "full".into() }),
        StudyPersistError::Run(RunPersistError::Serialize { file: MANIFEST_FILE, why: "x".into() }),
        StudyPersistError::Run(RunPersistError::IdExhausted {
            root: "/srv/runs".into(),
            attempts: 9,
        }),
        StudyPersistError::Artifact { path, why: "No space left on device".into() },
    ];
    for why in cases {
        let note = not_saved_note(&why);
        assert_eq!(note.to_string(), why.to_string());
        let kept = RefusalBacktesthubLegacy::kept(&note);
        assert!(RefusalBacktesthubLegacy::words_of(&kept).is_none(), "{why}: an id");
        assert_eq!(
            Some(vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &kept.code())),
            Some(why.to_string()),
            "{why}"
        );
    }
}

/// Any other refusal is the runner's sentence, asked or not.
#[test]
fn a_refusal_is_the_runners_sentence_whatever_was_asked() {
    let refused = StudyRunError::NoSandbox { name: "cohort".to_string() };
    let sentence = refused.to_string();
    assert_eq!(
        study_report(&request(true), Err(refused)).map_err(|frame| frame.text),
        Err(sentence)
    );
}

/// **A study's known part is its typed report's** (protocol 10's step V8): its points by axis (names once, values by
/// position, metrics a table by catalog id, the score), its own catalog metrics a table, and each note an author's
/// note whose words, through the screens' table, are the author's own; its named numbers stay the tree.
#[test]
fn a_studys_known_part_fills_its_typed_report() {
    use vike_analytics::metric_catalog::MetricId;
    use vike_user_research::{StudyOutcome, StudyPoint};
    let mut out = StudyOutcome::new();
    out.metric("folds", 4.0).unwrap();
    let point = |fast: i64| StudyPoint::new().param("fast", fast).metric(MetricId::Sharpe, 1.5);
    out.best(point(5).score(1.5)).unwrap();
    out.top(point(9)).unwrap();
    out.catalog_metric(MetricId::TotalReturn, 0.031);
    out.note("two folds never traded");
    let report = study_report_of(&out);
    assert_eq!(report.tree.len(), 1, "the named numbers stay the tree");
    assert_eq!(report.axes, ["fast"]);
    let best = report.best.as_ref().expect("the best point");
    assert_eq!(best.values, [vike_model::params::ParamValue::Int(5)]);
    assert_eq!(
        (best.score, best.report.as_ref().and_then(|t| t.metric(MetricId::Sharpe))),
        (Some(1.5), Some(1.5))
    );
    assert_eq!(report.top.len(), 1);
    assert_eq!(report.metrics.as_ref().and_then(|t| t.metric(MetricId::TotalReturn)), Some(0.031));
    let [note] = report.notes.as_slice() else { panic!("one note: {:?}", report.notes) };
    assert!(RefusalBacktesthubLegacy::words_of(note).is_none(), "an id, not carried words");
    assert_eq!(
        Some(vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &note.code())).as_deref(),
        Some("two folds never traded")
    );
    let plain = study_report_of(&StudyOutcome::new());
    assert_eq!(plain, ReportWire::study(&[]), "a study that fills none answers as before");
}

/// `TagRun` asks the guard every write a user causes asks (`crate::backtesthub_server::user_writes`): a note that would
/// pass the home's budget is refused by its id and writes no sidecar, and one that fits is written. Before, a loop of
/// notes appended to a run's sidecar past the free-space floor and the budget alike. MUTATION PROOF: answer the tag
/// without `StudyDirs::guarded` and the refusal fails.
#[test]
fn a_tag_past_the_homes_budget_is_refused_and_writes_nothing() {
    use crate::backtesthub_server::StudyDirs;
    use crate::backtesthub_server::dispatch::handle_request_here;
    use crate::backtesthub_server::user_writes::{HomeBudget, RefusalUserWriteId, home_bytes};
    use vike_backtesthub_client::proto::{Request, Response};

    let (root, scratch) = (tempfile::tempdir().expect("dir"), tempfile::tempdir().expect("dir"));
    let runs = root
        .path()
        .join(vike_paths::state_path::RUNS_SUBDIR)
        .join(vike_paths::state_path::RUNS_DB_FILE);
    let run = a_saved_study_run(&runs, scratch.path());
    let max_bytes = home_bytes(root.path()) + 8 * 1024;
    let study = StudyDirs {
        runs_root: runs.clone(),
        home_budget: Some(HomeBudget { home: root.path().to_path_buf(), max_bytes }),
        ..StudyDirs::working_directory()
    };
    let store: Arc<dyn vike_data::HistoryStore + Send + Sync> =
        Arc::new(vike_data::HistoryStoreMemory::new());
    let tag = |note: String| {
        let request =
            Request::TagRun { run_id: run.clone(), add: Vec::new(), note: Some(note), mark: None };
        handle_request_here(request, &store, &study, None)
    };
    let Response::Refused(frame) = tag("x".repeat(64 * 1024)) else { panic!("over the budget") };
    assert_eq!(frame.id, RefusalUserWriteId::HomeOverBudget.word(), "{}", frame.text);
    let meta = vike_runs::read_meta(&runs.join(&run)).expect("no sidecar reads as empty");
    assert!(meta.notes.is_empty(), "nothing was written: {:?}", meta.notes);
    assert!(matches!(tag("why".to_string()), Response::RunTagged(_)), "a note that fits");
    assert_eq!(vike_runs::read_meta(&runs.join(&run)).expect("a sidecar").notes.len(), 1);
}
