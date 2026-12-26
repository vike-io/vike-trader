//! The drift reference marks: the start marks every run a drift rule names (the upgrade too), the retention keeps
//! it without reading `settings/`, and a run whose rule is gone loses its mark and is pruned.

use std::path::Path;

use vike_alerting::{AlertRule, AlertRuleSet, RuleTrigger};
use vike_model::time::utc_rfc3339;

use super::super::reference_marks::{REFERENCE_MARKS, REFERENCE_NOTE, sync};

/// A finished backtest of one strategy file under `runs`, finished at `at` (seconds); its run id.
fn backtest(runs: &Path, at: i64) -> String {
    let run = vike_runs::create_run_dir(runs, at, None).unwrap();
    let manifest = vike_runs::RunManifest {
        schema: vike_runs::MANIFEST_SCHEMA,
        run_id: run.run_id.clone(),
        kind: vike_runs::BACKTEST_RUN_KIND.to_string(),
        produced_by: "test".to_string(),
        started_at: utc_rfc3339(at),
        finished_at: utc_rfc3339(at),
        git_sha: None,
        strategy_sdk: None,
        fingerprint: None,
        config: vike_runs::RunConfig { path: None, name: None },
        detail: serde_json::json!({ "strategy_file": "models/drift.rs" }),
        kept_rows: Vec::new(),
        cost: None,
    };
    vike_runs::write_run(&run.path, &manifest, &serde_json::json!({})).unwrap();
    run.run_id
}

/// The rules file holding one `ModelDrift` rule per `(reference run, enabled)`.
fn save_rules(rules: &Path, drift: &[(&str, bool)]) {
    let rules_of = drift.iter().enumerate().map(|(n, (run, enabled))| {
        let mut rule = AlertRule::new(
            format!("drift-{n}"),
            RuleTrigger::ModelDrift {
                venue: "binance".into(),
                symbol: "BTCUSDT".into(),
                mount_id: None,
                reference_run: (*run).to_string(),
                window_ms: 3_600_000,
                min_forecasts: 30,
                population_stability_index_above: 0.25,
                kolmogorov_smirnov_p_value_below: 0.01,
                error: None,
            },
        );
        rule.enabled = *enabled;
        rule
    });
    std::fs::create_dir_all(rules.parent().unwrap()).unwrap();
    let set = AlertRuleSet { rules: rules_of.collect(), ..Default::default() };
    vike_alerting::persist::save_path(&set, rules).unwrap();
}

/// The retention as the backtesthub builds it: the runs root and the marks beside it, nothing else.
fn keep_one(marks: &Path) -> vike_runs::RunRetention {
    vike_runs::RunRetention { keep_per_strategy: 1, marks_root: marks.to_path_buf() }
}

fn reference_mark(marks: &Path, run: &str) -> Result<vike_runs::Mark, vike_runs::MarkError> {
    vike_runs::read_mark(marks, &format!("{REFERENCE_MARKS}/{run}"))
}

/// A rules file an older build left (no mark at all) is marked by the start, a disabled rule's run too, and again
/// changes nothing; the prune then keeps that run with the rules file unreadable, and removes the run nothing holds.
#[test]
fn the_start_marks_a_drift_rules_reference_and_the_prune_keeps_it_without_reading_settings() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("user_data").join("runs");
    let marks = root.path().join("user_data").join("marks");
    let rules = root.path().join("settings").join("state").join("alerts.json");
    let reference = backtest(&runs, 1_800_000_000);
    let free = backtest(&runs, 1_800_000_100);
    backtest(&runs, 1_800_000_200);
    save_rules(&rules, &[(reference.as_str(), false)]);

    assert_eq!(sync(&rules, &marks, 1_800_000_300), Vec::<String>::new());
    let mark = reference_mark(&marks, &reference).unwrap();
    assert_eq!(mark.run_id, reference);
    assert_eq!(mark.note.as_deref(), Some(REFERENCE_NOTE));
    assert_eq!(sync(&rules, &marks, 1_800_000_400), Vec::<String>::new());
    let again = reference_mark(&marks, &reference).unwrap();
    assert_eq!(
        (again.marked_at, again.history.len()),
        (mark.marked_at, 0),
        "a second start moves nothing"
    );

    // The rules file turned into what no read takes: the retention before marks refused the whole prune over it.
    std::fs::remove_file(&rules).unwrap();
    std::fs::create_dir(&rules).unwrap();
    assert_eq!(keep_one(&marks).prune(&runs).unwrap(), [free]);
}

/// A rule removed from the file takes its mark at the next start, so its run is pruned; a mark a person set in the
/// same folder stays, and so does its run.
#[test]
fn a_removed_rules_mark_goes_and_its_run_is_pruned_but_a_persons_mark_stays() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs");
    let marks = root.path().join("marks");
    let rules = root.path().join("state").join("alerts.json");
    let reference = backtest(&runs, 1_800_000_000);
    let chosen = backtest(&runs, 1_800_000_100);
    backtest(&runs, 1_800_000_200);
    let persons = format!("{REFERENCE_MARKS}/{chosen}");
    vike_runs::write_mark(&marks, &persons, &chosen, Some("mine"), 1_800_000_250).unwrap();
    save_rules(&rules, &[(reference.as_str(), true)]);
    assert_eq!(sync(&rules, &marks, 1_800_000_300), Vec::<String>::new());

    save_rules(&rules, &[]);
    assert_eq!(sync(&rules, &marks, 1_800_000_400), Vec::<String>::new());
    assert!(matches!(
        reference_mark(&marks, &reference),
        Err(vike_runs::MarkError::Missing { .. })
    ));
    assert_eq!(vike_runs::read_mark(&marks, &persons).unwrap().note.as_deref(), Some("mine"));
    assert_eq!(keep_one(&marks).prune(&runs).unwrap(), [reference]);
}

/// A rules file that exists and does not read changes no mark: what it names cannot be known.
#[test]
fn an_unreadable_rules_file_changes_no_mark() {
    let root = tempfile::tempdir().unwrap();
    let marks = root.path().join("marks");
    let rules = root.path().join("alerts.json");
    save_rules(&rules, &[("1800000000-1-00", true)]);
    assert_eq!(sync(&rules, &marks, 1_800_000_000), Vec::<String>::new());

    std::fs::write(&rules, "{ not json").unwrap();
    let said = sync(&rules, &marks, 1_800_000_100);
    assert!(said.len() == 1 && said[0].contains("no mark is changed"), "{said:?}");
    assert_eq!(reference_mark(&marks, "1800000000-1-00").unwrap().run_id, "1800000000-1-00");
}
