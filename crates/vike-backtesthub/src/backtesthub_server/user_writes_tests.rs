use std::sync::Arc;

use vike_backtesthub_client::proto::{Request, Response};
use vike_data::HistoryStore;
use vike_strategy::file::scan::StrategyRoots;

use super::*;
use crate::backtesthub_server::dispatch::handle_request_here;
use crate::studio_run::StrategyFiles;

/// A filesystem reader that measures `available` free bytes of 100 GiB.
fn disk(available: u64) -> impl Fn(&Path) -> Result<FilesystemSpace, String> {
    move |_: &Path| Ok(FilesystemSpace { available_bytes: available, total_bytes: 100 << 30 })
}

/// A daemon over `home`: its strategy files under `home/strategies`, its runs in `home/runs.db`.
fn study_in(home: &Path) -> StudyDirs {
    StudyDirs {
        runs_root: home
            .join(vike_paths::state_path::RUNS_SUBDIR)
            .join(vike_paths::state_path::RUNS_DB_FILE),
        strategies: StrategyFiles::hub(StrategyRoots::mine_only(
            home.join(vike_paths::state_path::PROJECT_STRATEGIES_DIR),
        )),
        ..StudyDirs::working_directory()
    }
}

/// `SaveStrategyFile` of `text` as `a.rhai`, answered in this process.
fn save(study: &StudyDirs, text: &str) -> Response {
    let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(vike_data::HistoryStoreMemory::new());
    let request =
        Request::SaveStrategyFile { file: "a.rhai".into(), text: text.into(), confirm_live: false };
    handle_request_here(request, &store, study, None)
}

/// Below the free-space floor (10 GiB here, a fake disk with 1 GiB free) a write is refused by its id; with room
/// (50 GiB free) it is not; and a daemon with no floor asks none.
#[test]
fn a_write_under_the_free_space_floor_is_refused_and_one_above_it_is_not() {
    let floor = Some(DiskFloor::of_mib(10_240));
    let dir = tempfile::tempdir().expect("a folder");
    let here = dir.path();
    let full = refusal_with(floor, None, here, 0, disk(1 << 30));
    assert_eq!(full, Some(RefusalUserWrite::BelowDiskFloor));
    assert_eq!(full.map(|r| r.id()), Some(RefusalUserWriteId::BelowDiskFloor));
    assert_eq!(refusal_with(floor, None, here, 0, disk(50 << 30)), None, "room");
    assert_eq!(refusal_with(None, None, here, 0, disk(0)), None, "no floor, no question");
}

/// The floor refuses a user's save (here a floor no disk reaches, on the real disk) and writes nothing, while the
/// settings database, which is no user's write, takes its rows on the same disk: the guard stands in front of the
/// user's writes only, never `vike.db` (nor the journal, which never asks it). The rows go in through the fixture plant
/// (`crates/vike-ops/tests/settings_secrets/settings_row_writer_gate.rs` pins who may call the row planner).
#[test]
fn a_save_under_the_floor_is_refused_while_a_settings_row_is_still_written() {
    let home = tempfile::tempdir().expect("a home");
    // A platform that cannot measure free space writes, by the floor's design (`vike_boot::disk_floor`'s module doc).
    if vike_boot::disk_floor::filesystem_space(home.path()).is_err() {
        return;
    }
    let study =
        StudyDirs { disk_floor: Some(DiskFloor::of_mib(u32::MAX)), ..study_in(home.path()) };
    let Response::Refused(frame) = save(&study, "let x = 1;\n") else {
        panic!("the save is refused")
    };
    assert_eq!(frame.id, RefusalUserWriteId::BelowDiskFloor.word(), "{}", frame.text);
    assert!(!study.strategies.roots.mine.join("a.rhai").exists(), "nothing was written");

    let settings = home.path().join("settings");
    std::fs::create_dir_all(&settings).expect("a settings directory");
    let budget = vike_secrets::SettingRow {
        section: "config".to_string(),
        key: "user_home_budget_mib".to_string(),
        value: "1".to_string(),
    };
    let stored = vike_secrets::StoredSettings { settings: vec![budget], ..Default::default() };
    let planted = vike_secrets::plant_settings_rows(&settings, &stored);
    assert!(planted.is_ok(), "the settings database is written under the same floor: {planted:?}");
    assert!(vike_secrets::db_path_in(&settings).is_file(), "vike.db is on the disk");
}

/// A home with no budget (the default) takes any save; with one, a save that would pass it is refused and writes
/// nothing, one that fits is saved, and the bytes already in the home (a saved run here, the runs database's used
/// pages) count.
#[test]
fn a_home_over_its_budget_is_refused_under_it_allowed_and_no_budget_is_the_default() {
    let home = tempfile::tempdir().expect("a home");
    let open = study_in(home.path());
    assert_eq!(open.home_budget, None, "no budget by default");
    let big = "x".repeat(4096);
    assert!(matches!(save(&open, &big), Response::StrategyFileSaved { .. }), "no budget, no limit");
    std::fs::remove_file(open.strategies.roots.mine.join("a.rhai")).expect("removed");

    let before = home_bytes(home.path());
    a_run_holding(&open.runs_root, 64 * 1024);
    assert!(home_bytes(home.path()) >= before + 64 * 1024, "the run's bytes count");
    // What the home holds now (its folders, the runs database's used pages, its `-wal`) and 1 KiB more.
    let budget =
        HomeBudget { home: home.path().to_path_buf(), max_bytes: home_bytes(home.path()) + 1024 };
    let capped = StudyDirs { home_budget: Some(budget.clone()), ..study_in(home.path()) };
    let Response::Refused(frame) = save(&capped, &"x".repeat(2048)) else {
        panic!("over the budget")
    };
    assert_eq!(frame.id, RefusalUserWriteId::HomeOverBudget.word(), "{}", frame.text);
    assert!(!capped.strategies.roots.mine.join("a.rhai").exists(), "nothing was written");
    assert!(matches!(save(&capped, "let x = 1;\n"), Response::StrategyFileSaved { .. }), "it fits");

    // A write outside the home (a Build's artifact) is the floor's alone.
    let outside = Path::new("/elsewhere/strategy-builds");
    let unmeasured = |_: &Path| Err::<FilesystemSpace, String>("unmeasured".into());
    assert_eq!(refusal_with(None, Some(&budget), outside, u64::MAX, unmeasured), None);
}

/// A finished run of the runs database `runs` holding `bytes` that do not compress (a report section).
fn a_run_holding(runs: &Path, bytes: usize) {
    let run = vike_runs::create_run_dir(runs, 1_800_000_000, None).expect("a run");
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let noise: Vec<u8> = (0..bytes)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as u8
        })
        .collect();
    let manifest = vike_runs::RunManifest {
        schema: vike_runs::MANIFEST_SCHEMA,
        run_id: run.run_id.clone(),
        kind: vike_runs::BACKTEST_RUN_KIND.to_string(),
        produced_by: "test".to_string(),
        started_at: vike_model::time::utc_rfc3339(1_800_000_000),
        finished_at: vike_model::time::utc_rfc3339(1_800_000_000),
        git_sha: None,
        strategy_sdk: None,
        fingerprint: None,
        config: vike_runs::RunConfig { path: None, name: None },
        detail: serde_json::Value::Null,
        kept_rows: Vec::new(),
        cost: None,
    };
    let mut parts = vike_runs::RunWriter::create_in(&run.path).expect("its parts");
    parts.section(vike_runs::REPORT_SECTION, &noise).expect("a report");
    parts.finish_run(&manifest).expect("saved");
}

/// An empty file and a folder count a block each, so a budget bounds how MANY entries a home holds, not only their
/// bytes: before, a thousand empty files measured nothing and a home could hold them without end. MUTATION PROOF:
/// count a file by its length alone and the first assertion fails.
#[test]
fn a_homes_empty_files_and_folders_count_against_its_budget() {
    let home = tempfile::tempdir().expect("a home");
    let folder = home.path().join("research");
    std::fs::create_dir_all(&folder).expect("a folder");
    for n in 0..100 {
        std::fs::write(folder.join(format!("empty-{n}")), b"").expect("an empty file");
    }
    std::fs::write(folder.join("one-byte"), b"x").expect("a byte");
    assert_eq!(
        home_bytes(home.path()),
        102 * ENTRY_BYTES,
        "100 empty files, a byte and their folder"
    );
    let budget = HomeBudget { home: home.path().to_path_buf(), max_bytes: 102 * ENTRY_BYTES };
    let refused = refusal_with(None, Some(&budget), &folder, 0, disk(50 << 30));
    assert!(matches!(refused, Some(RefusalUserWrite::HomeOverBudget { .. })), "{refused:?}");
}

/// A NAMED user's directories carry that user's home as their budget's (`StudyDirs::for_user`), never the daemon's
/// own: before, every named user's budget was `local`'s home, which none of their writes lands in, so the research
/// cloud's users had no budget at all. MUTATION PROOF: let `for_user` copy the daemon's budget and the refusal fails.
#[test]
fn a_named_users_write_is_judged_by_its_own_homes_budget() {
    let project = tempfile::tempdir().expect("a project");
    let root = project.path();
    let local = root.join("users").join("local");
    let daemon = StudyDirs {
        project_root: Some(root.to_path_buf()),
        home_budget: Some(HomeBudget { home: local.clone(), max_bytes: 4 * ENTRY_BYTES }),
        ..study_in(&local)
    };
    let alice = daemon.for_user("alice").expect("a home");
    let home = vike_paths::state_path::user_home(root, "alice").expect("a plain id");
    assert_eq!(alice.home_budget.as_ref().map(|b| &b.home), Some(&home), "alice's own home");
    assert_eq!(alice.home_budget.as_ref().map(|b| b.max_bytes), Some(4 * ENTRY_BYTES));
    assert_eq!(daemon.for_user("local").expect("local").home_budget, None, "local: no budget");

    let Response::Refused(frame) = save(&alice, &"x".repeat(5 * ENTRY_BYTES as usize)) else {
        panic!("over alice's budget")
    };
    assert_eq!(frame.id, RefusalUserWriteId::HomeOverBudget.word(), "{}", frame.text);
    assert!(!alice.strategies.roots.mine.join("a.rhai").exists(), "nothing was written");
    assert!(matches!(save(&alice, "let x = 1;\n"), Response::StrategyFileSaved { .. }), "it fits");
}
