use std::path::Path;

use vike_backtesthub_client::home_files::{HomeFileAnswer, HomeFileRequest, WireHomeEntry};
use vike_backtesthub_client::proto::Response;
use vike_backtesthub_client::refusals::RefusalBacktesthubId;
use vike_paths::state_path::{
    PROJECT_STRATEGIES_DIR, RESEARCH_SUBDIR, RUNS_DB_FILE, RUNS_SUBDIR, STUDIES_SUBDIR,
};
use vike_strategy::file::scan::StrategyRoots;

use super::*;
use crate::backtesthub_server::user_writes::HomeBudget;
use crate::backtesthub_server::user_writes::RefusalUserWriteId;
use crate::studio_run::StrategyFiles;

/// A daemon's directories over the home `home`, every folder where a served user's are (`StudyDirs::for_user`).
fn study_in(home: &Path) -> StudyDirs {
    StudyDirs {
        runs_root: home.join(RUNS_SUBDIR).join(RUNS_DB_FILE),
        studies_root: home.join(RESEARCH_SUBDIR).join(STUDIES_SUBDIR),
        strategies: StrategyFiles::hub(StrategyRoots::mine_only(home.join(PROJECT_STRATEGIES_DIR))),
        ..StudyDirs::working_directory()
    }
}

/// `operation` answered by the one service: its answer, or the refusal frame's id.
fn ask(study: &StudyDirs, operation: HomeFileRequest) -> Result<HomeFileAnswer, String> {
    match answer(study, operation) {
        Response::HomeFile(answer) => Ok(answer),
        Response::Refused(refusal) => Err(refusal.id),
        other => panic!("a home file is answered HomeFile or a refusal frame, not {other:?}"),
    }
}

fn save(path: &str, text: &str) -> HomeFileRequest {
    HomeFileRequest::Save { path: path.into(), text: text.into(), confirm_live: false }
}

fn read(path: &str) -> HomeFileRequest {
    HomeFileRequest::Read { path: path.into() }
}

fn delete(path: &str) -> HomeFileRequest {
    HomeFileRequest::Delete { path: path.into(), confirm_live: false }
}

fn list(folder: &str) -> HomeFileRequest {
    HomeFileRequest::List { folder: folder.into() }
}

/// **One service for the whole home**: an indicator, a study and its recipe, and a strategy file are saved, listed,
/// read and deleted through the same verb, each where the daemon reads it (the indicators beside the runs, the study
/// under the studies root, the strategy in the strategies folder), the folders a save needs created.
#[test]
fn every_folder_of_the_home_is_saved_listed_read_and_deleted_through_the_one_service() {
    let home = tempfile::tempdir().expect("a home");
    let study = study_in(home.path());
    let files = [
        ("indicators/band.rhai", "fn band(x) { x }\n"),
        ("research/studies/rhai/cohort/cohort.rhai", "fn run(ctx, params) { outcome() }\n"),
        ("research/studies/rhai/cohort/wide.toml", "lookback = 50\n"),
        ("strategies/trend/a.rhai", "let x = 1;\n"),
    ];
    for (path, text) in files {
        let saved = ask(&study, save(path, text)).expect(path);
        let sha256 = vike_hub_protocol::hash::sha256_hex(text.as_bytes());
        assert_eq!(saved, HomeFileAnswer::Saved { path: path.into(), sha256 });
        assert_eq!(std::fs::read_to_string(home.path().join(path)).expect(path), text);
        assert_eq!(
            ask(&study, read(path)),
            Ok(HomeFileAnswer::Text { path: path.into(), text: text.into() })
        );
    }
    let Ok(HomeFileAnswer::Listed { entries, truncated, .. }) =
        ask(&study, list("research/studies/rhai/cohort"))
    else {
        panic!("the study folder is listed")
    };
    let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!((names, truncated), (vec!["cohort.rhai", "wide.toml"], false));
    assert_eq!(
        ask(&study, list("research/studies/rhai")),
        Ok(HomeFileAnswer::Listed {
            folder: "research/studies/rhai".into(),
            entries: vec![WireHomeEntry { name: "cohort".into(), bytes: None }],
            truncated: false,
        }),
        "a folder is listed with no size"
    );
    for (path, _) in files {
        assert_eq!(ask(&study, delete(path)), Ok(HomeFileAnswer::Deleted { path: path.into() }));
        assert!(!home.path().join(path).exists(), "{path} is gone");
    }
    let empty = ask(&study, list("marks")).expect("a folder not created yet");
    assert_eq!(
        empty,
        HomeFileAnswer::Listed { folder: "marks".into(), entries: Vec::new(), truncated: false }
    );
}

/// **The user's own home only**: a path that leaves the home, names no folder of it, or names a folder itself is
/// refused by its id and writes nothing; a strategy file keeps its own kinds (`.rs` and `.rhai` only).
#[test]
fn a_path_out_of_the_home_or_of_no_home_folder_is_refused_and_writes_nothing() {
    let home = tempfile::tempdir().expect("a home");
    let study = study_in(home.path());
    let path_refusal = Err(RefusalBacktesthubId::HomePath.word().to_string());
    for bad in [
        "",
        "../escape.rhai",
        "indicators/../../escape.rhai",
        "indicators/./a.rhai",
        "indicators//a.rhai",
        "/etc/passwd",
        "settings/db/vike.db",
        "users/someone/indicators/a.rhai",
        "indicators",
    ] {
        assert_eq!(ask(&study, save(bad, "x\n")), path_refusal, "save {bad:?}");
        assert_eq!(ask(&study, read(bad)), path_refusal, "read {bad:?}");
        assert_eq!(ask(&study, delete(bad)), path_refusal, "delete {bad:?}");
    }
    assert!(!home.path().parent().expect("a parent").join("escape.rhai").exists());
    assert!(
        std::fs::read_dir(home.path()).expect("the home").next().is_none(),
        "nothing was written"
    );
    let kind = ask(&study, save("strategies/notes.txt", "x\n"));
    assert_eq!(
        kind,
        Err(RefusalBacktesthubId::HomeFileFailed.word().to_string()),
        "not a strategy file's kind"
    );
}

/// **Runs and marks are the server's to write**: a save there is refused; `runs` lists the runs of the home's runs
/// database and `runs/<id>` a run's documents and files, each read as a file is; a FINISHED run is deleted whole, one
/// still running (no manifest yet) is not, and a run's own document is never deleted alone.
#[test]
fn a_run_is_read_and_deleted_never_written() {
    let home = tempfile::tempdir().expect("a home");
    let study = study_in(home.path());
    let server_writes = Err(RefusalBacktesthubId::HomeWrittenByTheServer.word().to_string());
    assert_eq!(ask(&study, save("runs/forged/manifest.json", "{}")), server_writes);
    assert_eq!(ask(&study, save("marks/baseline.json", "{}")), server_writes);
    assert!(!home.path().join(RUNS_SUBDIR).join(RUNS_DB_FILE).exists(), "nothing was written");

    let scratch = tempfile::tempdir().expect("a scratch");
    let run =
        crate::study_files::study_files_tests::a_saved_study_run(&study.runs_root, scratch.path());
    let artifact = format!("runs/{run}/fold_scores.csv");
    assert_eq!(
        ask(&study, read(&artifact)),
        Ok(HomeFileAnswer::Text {
            path: artifact.clone(),
            text: "fold,score\n0,0.5\n".to_string()
        }),
        "a run's file is read"
    );
    let names = |folder: &str| match ask(&study, list(folder)) {
        Ok(HomeFileAnswer::Listed { entries, .. }) => {
            entries.into_iter().map(|entry| entry.name).collect::<Vec<_>>()
        }
        other => panic!("{folder} lists: {other:?}"),
    };
    assert_eq!(
        names("runs"),
        std::slice::from_ref(&run),
        "the runs folder lists the database's runs"
    );
    let held = names(&format!("runs/{run}"));
    for name in [vike_runs::MANIFEST_FILE, vike_runs::REPORT_FILE, "fold_scores.csv"] {
        assert!(held.iter().any(|held| held == name), "{name} in {held:?}");
    }
    let document = format!("runs/{run}/{}", vike_runs::REPORT_FILE);
    assert!(ask(&study, delete(&document)).is_err(), "a run's document goes with its run");

    let running =
        vike_runs::open_run(&study.runs_root, 1_763_424_000, b"{}", None).expect("a running run");
    let unfinished = ask(&study, delete(&format!("runs/{}", running.run_id)));
    assert_eq!(unfinished, Err(RefusalBacktesthubId::HomeFileFailed.word().to_string()));
    assert!(vike_runs::run_exists(&running.path), "a running run stays");

    let whole = format!("runs/{run}");
    assert_eq!(ask(&study, delete(&whole)), Ok(HomeFileAnswer::Deleted { path: whole.clone() }));
    assert!(!vike_runs::run_exists(&study.runs_root.join(&run)), "the finished run is gone, whole");
}

/// **A run's log is a file of the run a client reads here**: what its script wrote (`vike_runs::SCRIPT_OUTPUT_FILE`) is
/// listed under `runs/<id>` with its size and read as text, and an output CUT at `vike_rhai::SCRIPT_OUTPUT_CAP` is
/// read too: the file with its last line is within the one megabyte a read answers.
#[test]
fn a_runs_script_output_is_listed_and_read_even_when_it_was_cut() {
    let home = tempfile::tempdir().expect("a home");
    let study = study_in(home.path());
    let scratch = tempfile::tempdir().expect("a scratch");
    let run =
        crate::study_files::study_files_tests::a_saved_study_run(&study.runs_root, scratch.path());
    let output = vike_rhai::ScriptOutput::default();
    output.push("бар\n".repeat(vike_rhai::SCRIPT_OUTPUT_CAP).as_bytes());
    let bytes = output.file_bytes().expect("the script wrote");
    vike_runs::write_run_file(&study.runs_root.join(&run), vike_runs::SCRIPT_OUTPUT_FILE, &bytes)
        .expect("the run keeps its script output");

    let listed = match ask(&study, list(&format!("runs/{run}"))) {
        Ok(HomeFileAnswer::Listed { entries, .. }) => entries,
        other => panic!("the run lists: {other:?}"),
    };
    let entry = listed.iter().find(|entry| entry.name == vike_runs::SCRIPT_OUTPUT_FILE);
    assert_eq!(entry.and_then(|entry| entry.bytes), Some(bytes.len() as u64), "{listed:?}");
    let path = format!("runs/{run}/{}", vike_runs::SCRIPT_OUTPUT_FILE);
    let text = String::from_utf8(bytes).expect("a cut output is text");
    assert!(text.ends_with("were not kept]\n"), "the output was cut");
    assert_eq!(ask(&study, read(&path)), Ok(HomeFileAnswer::Text { path, text }));
}

/// **The free-space floor and the home's byte budget** (row 3.9) refuse a save through the one service by their own
/// ids, nothing written; a delete, which frees room, is never asked.
#[test]
fn a_save_past_the_home_budget_is_refused_by_the_one_guard() {
    let home = tempfile::tempdir().expect("a home");
    let budget = HomeBudget { home: home.path().to_path_buf(), max_bytes: 1024 };
    let study = StudyDirs { home_budget: Some(budget), ..study_in(home.path()) };
    let over = ask(&study, save("indicators/big.rhai", &"x".repeat(2048)));
    assert_eq!(over, Err(RefusalUserWriteId::HomeOverBudget.word().to_string()));
    assert!(!home.path().join("indicators/big.rhai").exists(), "nothing was written");
    assert!(ask(&study, save("indicators/small.rhai", "fn s(x) { x }\n")).is_ok(), "it fits");
    assert!(ask(&study, delete("indicators/small.rhai")).is_ok(), "a delete is never asked");
}

/// **One size limit for a read and a save**: a text of exactly `HOME_FILE_MAX_BYTES` is saved and read back whole; one
/// byte more is refused by its own id with nothing written, so no save leaves a file the service cannot read.
#[test]
fn a_save_the_service_could_not_read_back_is_refused_and_writes_nothing() {
    let home = tempfile::tempdir().expect("a home");
    let study = study_in(home.path());
    let limit = usize::try_from(HOME_FILE_MAX_BYTES).expect("the limit fits a usize");
    let at_limit = "x".repeat(limit);
    assert!(ask(&study, save("research/at_limit.txt", &at_limit)).is_ok());
    let back = ask(&study, read("research/at_limit.txt"));
    assert_eq!(
        back,
        Ok(HomeFileAnswer::Text { path: "research/at_limit.txt".into(), text: at_limit })
    );
    let over = ask(&study, save("research/over.txt", &"x".repeat(limit + 1)));
    assert_eq!(over, Err(RefusalBacktesthubId::HomeFileTooBig.word().to_string()));
    assert!(!home.path().join("research/over.txt").exists(), "nothing was written");
}

/// **No link**: a folder on the way that is a link is refused for a save, a read and a delete, and a file that is a
/// link is neither read, written through nor deleted; nothing outside the home is touched.
#[cfg(unix)]
#[test]
fn a_link_on_the_way_or_at_the_end_is_refused() {
    let home = tempfile::tempdir().expect("a home");
    let outside = tempfile::tempdir().expect("outside the home");
    let study = study_in(home.path());
    std::fs::create_dir_all(home.path().join("indicators")).expect("the indicators folder");
    std::os::unix::fs::symlink(outside.path(), home.path().join("indicators/out"))
        .expect("a linked folder");
    std::fs::write(outside.path().join("theirs.rhai"), "keep\n").expect("a file outside");
    std::os::unix::fs::symlink(
        outside.path().join("theirs.rhai"),
        home.path().join("indicators/theirs.rhai"),
    )
    .expect("a linked file");

    let failed = Err(RefusalBacktesthubId::HomeFileFailed.word().to_string());
    let path = Err(RefusalBacktesthubId::HomePath.word().to_string());
    assert_eq!(ask(&study, save("indicators/out/evil.rhai", "x\n")), failed, "a linked folder");
    assert_eq!(ask(&study, save("indicators/theirs.rhai", "x\n")), failed, "a linked file");
    assert_eq!(ask(&study, read("indicators/out/theirs.rhai")), path, "a linked folder leads out");
    assert_eq!(ask(&study, read("indicators/theirs.rhai")), path, "a linked file");
    assert_eq!(
        ask(&study, delete("indicators/out/theirs.rhai")),
        failed,
        "deleted through a linked folder"
    );
    assert_eq!(ask(&study, delete("indicators/theirs.rhai")), failed, "a link is no file");
    assert_eq!(
        std::fs::read_to_string(outside.path().join("theirs.rhai")).expect("kept"),
        "keep\n"
    );
    assert!(!outside.path().join("evil.rhai").exists(), "nothing was written outside");
}

/// The live-save verdict's input: a write or delete under `strategies/` names its file there and its confirmation;
/// a read, and every other folder, names none.
#[test]
fn only_a_write_or_delete_under_strategies_meets_the_live_save_verdict() {
    let confirmed =
        HomeFileRequest::Delete { path: "strategies/trend/a.rs".into(), confirm_live: true };
    assert_eq!(strategy_written(&confirmed), Some(("trend/a.rs", true)));
    assert_eq!(strategy_written(&save("strategies/a.rhai", "")), Some(("a.rhai", false)));
    assert_eq!(strategy_written(&save("indicators/a.rhai", "")), None);
    assert_eq!(strategy_written(&save("strategiesx/a.rhai", "")), None);
    assert_eq!(strategy_written(&read("strategies/a.rhai")), None);
}
