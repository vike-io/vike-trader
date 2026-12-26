//! The runs list (`crate::listing`): an older database's step (the kinds and tags filled, no number), a read-only
//! reader of an older file, the filter, the sort, the page and the count, absent numbers, NaN, the curve's bound, the
//! tags column, and the retention's library tests.

use std::path::{Path, PathBuf};

use super::*;

/// The run `id` of `file`, a backtest of `protocol`, saved through the production writer with `listing`.
fn saved(
    runs: &Path,
    id: &str,
    file: &str,
    protocol: &str,
    listing: Option<&RunListing>,
) -> PathBuf {
    let dir = runs.join(id);
    let mut manifest = a_manifest(id);
    manifest.detail = json!({ "protocol": protocol, "strategy_file": file });
    let extras = RunExtras { listing, ..Default::default() };
    write_run_with(&dir, &manifest, &json!({}), &extras).unwrap();
    dir
}

/// A listing holding only a total return and a drawdown.
fn numbers(total_return: Option<f64>, max_drawdown: Option<f64>) -> RunListing {
    RunListing {
        figures: RunFigures { total_return, max_drawdown, ..Default::default() },
        ..Default::default()
    }
}

fn ids(list: &RunList) -> Vec<&str> {
    list.runs.iter().map(|run| run.run_id.as_str()).collect()
}

/// `filter` and `sort` over `runs`, every run on one page.
fn listed(runs: &Path, filter: &RunFilter, sort: RunSort) -> RunList {
    list_runs(runs, filter, sort, 0, 100).unwrap()
}

/// Every manifest word the kind is read from, as `(id, manifest text)`: each protocol, none, `null`, a value that is
/// no word, a word this build does not know, a study, a forward run, a kind of next year, and a `detail` that is no
/// object.
fn every_word() -> Vec<(String, Vec<u8>)> {
    let mut details: Vec<(&str, serde_json::Value)> = crate::listing::PROTOCOLS
        .iter()
        .map(|(word, _)| (BACKTEST_RUN_KIND, json!({ "protocol": word })))
        .collect();
    details.extend([
        (BACKTEST_RUN_KIND, json!({ "strategy_file": "a.rs" })),
        (BACKTEST_RUN_KIND, json!({ "protocol": null })),
        (BACKTEST_RUN_KIND, json!({ "protocol": 3 })),
        (BACKTEST_RUN_KIND, json!({ "protocol": "martingale" })),
        (BACKTEST_RUN_KIND, serde_json::Value::Null),
        ("study", json!({})),
        (FORWARD_RUN_KIND, json!({})),
        ("optimizer", json!({ "protocol": "single" })),
        ("search", json!({})),
    ]);
    details
        .into_iter()
        .enumerate()
        .map(|(n, (kind, detail))| {
            let id = format!("17560000{n:02}-1-0");
            let mut manifest = a_manifest(&id);
            manifest.kind = kind.to_string();
            manifest.detail = detail;
            (id, serde_json::to_vec(&manifest).unwrap())
        })
        .collect()
}

/// A database of the first schema (`user_version` 0, no listing) at `runs`, holding `finished` runs, an unfinished run,
/// a run whose manifest is no JSON, and the tag sidecars `sidecars` (run id, its bytes).
fn older_database(runs: &Path, finished: &[(String, Vec<u8>)], sidecars: &[(&str, &[u8])]) {
    std::fs::create_dir_all(runs.parent().unwrap()).unwrap();
    let conn = rusqlite::Connection::open(runs).unwrap();
    conn.execute_batch(crate::store::SCHEMA).unwrap();
    for (id, manifest) in finished {
        conn.execute(
            "INSERT INTO run (id, manifest, kind) VALUES (?1, ?2, ?3)",
            rusqlite::params![id, manifest, BACKTEST_RUN_KIND],
        )
        .unwrap();
    }
    conn.execute(
        "INSERT INTO run (id, manifest) VALUES ('1756009998-1-0', CAST('{not json' AS BLOB))",
        [],
    )
    .unwrap();
    conn.execute("INSERT INTO run (id) VALUES ('1756009999-1-0')", []).unwrap();
    for (id, bytes) in sidecars {
        conn.execute(
            "INSERT INTO part (run_id, file, name, raw, deflated, bytes) VALUES (?1, 1, ?2, ?3, 1, ?4)",
            rusqlite::params![
                id,
                META_FILE,
                bytes.len() as i64,
                crate::store::deflate(bytes).unwrap()
            ],
        )
        .unwrap();
    }
}

/// **The step's kind is [`RunKind::of`]'s, for every word**: an older database's finished runs read their kind from
/// the step's SQL, and it is what the Rust reading answers for the same manifest; a manifest that is no JSON and an
/// unfinished run have none.
#[test]
fn the_steps_kind_is_run_kind_of_for_every_word() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");
    let words = every_word();
    older_database(&runs, &words, &[]);

    let list = listed(&runs, &RunFilter::default(), RunSort::Newest);

    assert_eq!(list.total, words.len() as u64 + 2);
    for (id, manifest) in &words {
        let manifest: RunManifest = serde_json::from_slice(manifest).unwrap();
        let row = list.runs.iter().find(|run| &run.run_id == id).unwrap();
        assert_eq!(row.run_kind, Some(RunKind::of(&manifest)), "{id}: {:?}", manifest.detail);
    }
    let kind_of = |id: &str| list.runs.iter().find(|run| run.run_id == id).unwrap().run_kind;
    assert_eq!(kind_of(&words[1].0), Some(RunKind::Walkforward));
    assert_eq!(kind_of(&words[6].0), Some(RunKind::Backtest), "no protocol is a single run");
    assert_eq!(kind_of(&words[8].0), Some(RunKind::Other), "a protocol that is no word");
    assert_eq!(kind_of(&words[12].0), Some(RunKind::Forward));
    assert_eq!(kind_of(&words[14].0), Some(RunKind::Paramscan), "a local search is a search");
    assert_eq!(kind_of("1756009998-1-0"), None, "a manifest that is no JSON keeps no kind");
    assert_eq!(kind_of("1756009999-1-0"), None, "an unfinished run has none");
}

/// **An older database takes the listing step at its first writable open**: its finished runs' kinds and its sidecars'
/// tags are filled in (a sidecar that does not read lists none), and no number is: every figure, the curve, the
/// series, the window and the units read absent. A filter by kind or tag keeps the older runs, and a run saved after
/// lists its numbers in the same file.
#[test]
fn an_older_database_takes_the_step_with_kinds_and_tags_and_no_number() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");
    let words = every_word();
    let (tagged, broken) = (words[0].0.as_str(), words[1].0.as_str());
    let meta = br#"{"schema":1,"tags":["ci","fee-fix"],"notes":[]}"#;
    older_database(&runs, &words, &[(tagged, meta), (broken, b"not a sidecar")]);

    let list = listed(&runs, &RunFilter::default(), RunSort::Newest);

    for run in &list.runs {
        assert_eq!(run.listing, RunListing::default(), "{}: no number is backfilled", run.run_id);
        assert_eq!(run.finished_ms, None);
        let tags: &[&str] = if run.run_id == tagged { &["ci", "fee-fix"] } else { &[] };
        assert_eq!(run.tags, tags, "{}", run.run_id);
    }
    let by_tag = RunFilter { tag: Some("ci".into()), ..Default::default() };
    assert_eq!(ids(&listed(&runs, &by_tag, RunSort::Newest)), [tagged]);
    let walks = RunFilter { kind: Some(RunKind::Walkforward), ..Default::default() };
    assert_eq!(ids(&listed(&runs, &walks, RunSort::Newest)), [broken]);

    let new =
        saved(&runs, "1756100000-1-0", "a.rs", "single", Some(&numbers(Some(0.2), Some(0.1))));
    let first = listed(&runs, &RunFilter::default(), RunSort::Newest).runs.remove(0);
    assert_eq!(runs.join(&first.run_id), new);
    assert_eq!(first.listing.figures.total_return, Some(0.2));
    assert_eq!(first.finished_ms, Some(1_756_000_012_000), "its manifest's finished_at");
}

/// **A READ-ONLY reader of an older file takes no step and never fails**: every run lists, its numbers and kind
/// absent, a filter by kind or tag holds none, and a sort by a number lists newest first. Skipped where the process
/// may write a `0o444` file (root).
#[cfg(unix)]
#[test]
fn a_read_only_older_file_lists_every_run_with_its_columns_absent() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");
    let words = every_word();
    older_database(&runs, &words, &[(words[0].0.as_str(), br#"{"tags":["ci"]}"#)]);
    std::fs::set_permissions(&runs, std::fs::Permissions::from_mode(0o444)).unwrap();
    if std::fs::OpenOptions::new().write(true).open(&runs).is_ok() {
        eprintln!("skipped: this process can write a 0o444 file");
        return;
    }

    let list = listed(&runs, &RunFilter::default(), RunSort::Return);

    assert_eq!(list.total, words.len() as u64 + 2);
    let mut newest: Vec<String> = list.runs.iter().map(|run| run.run_id.clone()).collect();
    newest.sort_by(|a, b| b.cmp(a));
    assert_eq!(ids(&list), newest, "absent numbers sort as the newest first");
    assert!(list.runs.iter().all(|run| run.run_kind.is_none() && run.tags.is_empty()));
    assert!(list.runs.iter().all(|run| run.listing == RunListing::default()));
    let by_kind = RunFilter { kind: Some(RunKind::Backtest), ..Default::default() };
    assert_eq!(listed(&runs, &by_kind, RunSort::Newest).total, 0);
    let by_tag = RunFilter { tag: Some("ci".into()), ..Default::default() };
    assert_eq!(listed(&runs, &by_tag, RunSort::Newest).total, 0);
}

/// **Filter × sort × page, with the count after the filter**: a return sort puts the highest first and the absent
/// last, a drawdown sort the shallowest first and the absent last, ties newest first; a page holds its share of that
/// order and the total is the filter's, not the page's; unfinished runs list too.
#[test]
fn the_list_filters_sorts_pages_and_counts() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");
    saved(&runs, "1756000001-1-0", "a.rs", "single", Some(&numbers(Some(0.10), Some(0.30))));
    saved(&runs, "1756000002-1-0", "a.rs", "single", Some(&numbers(Some(0.50), Some(0.05))));
    saved(&runs, "1756000003-1-0", "a.rs", "walkforward", Some(&numbers(None, None)));
    saved(&runs, "1756000004-1-0", "a.rs", "single", Some(&numbers(Some(0.10), Some(0.30))));
    saved(&runs, "1756000005-1-0", "b.rs", "single", Some(&numbers(Some(0.90), Some(0.01))));
    saved(&runs, "1756000006-1-0", "a.rs", "single", None);
    create_run_dir(&runs, 1_756_000_007, None).unwrap();
    let a = RunFilter { strategy_file: Some("a.rs".into()), ..Default::default() };

    let all = listed(&runs, &RunFilter::default(), RunSort::Newest);
    assert_eq!(all.total, 7);
    assert!(!all.runs[0].finished, "an unfinished run lists, newest first");
    assert_eq!(all.runs[0].run_kind, None);
    assert!(all.runs[1..].iter().all(|run| run.finished && run.has_report));

    assert_eq!(
        ids(&listed(&runs, &a, RunSort::Return)),
        ["1756000002-1-0", "1756000004-1-0", "1756000001-1-0", "1756000006-1-0", "1756000003-1-0"],
        "highest first, a tie newest first, the absent last"
    );
    assert_eq!(
        ids(&listed(&runs, &a, RunSort::Drawdown)),
        ["1756000002-1-0", "1756000004-1-0", "1756000001-1-0", "1756000006-1-0", "1756000003-1-0"],
        "shallowest first, the absent last"
    );

    let page = |n| list_runs(&runs, &a, RunSort::Return, n, 2).unwrap();
    assert_eq!((page(0).total, ids(&page(0))), (5, vec!["1756000002-1-0", "1756000004-1-0"]));
    assert_eq!(ids(&page(1)), ["1756000001-1-0", "1756000006-1-0"]);
    assert_eq!(ids(&page(2)), ["1756000003-1-0"]);
    assert_eq!((page(3).total, page(3).runs.len()), (5, 0));

    let walks = RunFilter { kind: Some(RunKind::Walkforward), ..a.clone() };
    assert_eq!(ids(&listed(&runs, &walks, RunSort::Newest)), ["1756000003-1-0"]);
    let b_singles =
        RunFilter { strategy_file: Some("b.rs".into()), kind: Some(RunKind::Backtest), tag: None };
    assert_eq!(listed(&runs, &b_singles, RunSort::Newest).total, 1);
    assert_eq!(
        list_runs(&root.path().join("none.db"), &a, RunSort::Newest, 0, 10).unwrap(),
        RunList::default()
    );
}

/// **A job's run lists what its submit knew while it works** ([`RunOpening`]): its kind, file, series, interval and
/// window, no number; a filter by its kind and file holds it, another kind, another file or a tag does not, and no scan
/// reads it finished. Its finish rewrites every column with what the run saved.
#[test]
fn a_jobs_run_lists_its_opening_while_it_works_and_its_finish_rewrites_it() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");
    let series = vec![RunDataSeries { venue: "binance".into(), symbol: "BTCUSDT".into() }];
    let opening = RunOpening {
        kind: RunKind::Walkforward,
        strategy_file: Some("a.rs".into()),
        series: series.clone(),
        interval_ms: Some(60_000),
        from_ms: Some(1_000),
        to_ms: Some(2_000),
    };
    let run = open_run(&runs, 1_756_000_000, b"{}", Some(&opening)).unwrap();

    let all = listed(&runs, &RunFilter::default(), RunSort::Newest);
    let row = &all.runs[0];
    assert!(!row.finished, "still working");
    assert_eq!(
        (row.run_kind, row.strategy_file.as_deref()),
        (Some(RunKind::Walkforward), Some("a.rs"))
    );
    let slice = RunListing {
        series,
        interval_ms: Some(60_000),
        from_ms: Some(1_000),
        to_ms: Some(2_000),
        ..Default::default()
    };
    assert_eq!(row.listing, slice, "its slice, no number");
    let held = |filter: RunFilter| listed(&runs, &filter, RunSort::Newest).total;
    let mine = RunFilter {
        strategy_file: Some("a.rs".into()),
        kind: Some(RunKind::Walkforward),
        tag: None,
    };
    assert_eq!(held(mine), 1, "its kind and its file hold it");
    assert_eq!(held(RunFilter { kind: Some(RunKind::Backtest), ..Default::default() }), 0);
    assert_eq!(held(RunFilter { strategy_file: Some("b.rs".into()), ..Default::default() }), 0);
    assert_eq!(held(RunFilter { tag: Some("x".into()), ..Default::default() }), 0);
    assert!(scan_runs(&runs).runs.is_empty(), "no finished run yet");

    let mut manifest = a_manifest(&run.run_id);
    manifest.detail = json!({ "protocol": "single", "strategy_file": "b.rs" });
    write_run_with(&run.path, &manifest, &json!({}), &RunExtras::default()).unwrap();
    let row = listed(&runs, &RunFilter::default(), RunSort::Newest).runs.remove(0);
    assert!(row.finished);
    assert_eq!(
        (row.run_kind, row.strategy_file.as_deref()),
        (Some(RunKind::Backtest), Some("b.rs"))
    );
    assert_eq!(row.listing, RunListing::default(), "a finish with no listing lists none");
}

/// **What a producer hands is what lists**: every field round-trips; a NaN reads ABSENT (SQLite keeps it as `NULL`)
/// and an infinity stays itself; a curve longer than [`RunFigures::CURVE_POINTS`] is thinned to it, its last point
/// kept; a forward run's end is seen.
#[test]
fn a_listing_round_trips_a_nan_reads_absent_and_the_curve_is_bounded() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");
    let curve: Vec<f32> = (0..1000).map(|n| n as f32).collect();
    let listing = RunListing {
        series: vec![RunDataSeries { venue: "binance".into(), symbol: "BTCUSDT.P".into() }],
        interval_ms: Some(3_600_000),
        from_ms: Some(1_764_547_200_000),
        to_ms: Some(1_796_083_200_000),
        units: Some(42),
        figures: RunFigures {
            total_return: Some(0.25),
            max_drawdown: Some(0.125),
            win_rate: Some(0.5),
            sharpe: Some(f64::NAN),
            profitable_step_share: Some(f64::INFINITY),
            p_value: None,
            n_trades: Some(12),
            curve: curve.clone(),
        },
    };
    let dir = saved(&runs, "1756000001-1-0", "a.rs", "single", Some(&listing));
    end_forward_run(&dir, 1_756_000_100_000).unwrap();

    let row = listed(&runs, &RunFilter::default(), RunSort::Newest).runs.remove(0);

    let figures = &row.listing.figures;
    assert_eq!(figures.sharpe, None, "a NaN is absent");
    assert_eq!(figures.profitable_step_share, Some(f64::INFINITY));
    assert!(figures.curve.len() <= RunFigures::CURVE_POINTS, "{}", figures.curve.len());
    assert_eq!(figures.curve.last(), curve.last(), "the run's last point is kept");
    let expected = RunListing {
        figures: RunFigures {
            sharpe: None,
            curve: figures.curve.clone(),
            ..listing.figures.clone()
        },
        ..listing
    };
    assert_eq!(row.listing, expected);
    assert_eq!(row.run_kind, Some(RunKind::Backtest));
    assert!(row.forward_ended);
}

/// **A forward run lists its market, its interval and its start, and its end closes its window** (the tradehub's
/// producer, `write_forward_run`): kind `Forward`, no backtest number and no units; its end sets the window's end and
/// its finish in the transaction that writes the end, and a copy reads what the list reads (`read_listing`).
#[test]
fn a_forward_run_lists_its_market_and_start_and_its_end_closes_its_window() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");
    let run = ForwardRun {
        schema: FORWARD_RUN_SCHEMA,
        mount_id: "binance__BTCUSDT__1m".into(),
        venue: "binance".into(),
        symbol: "BTCUSDT".into(),
        interval: "1m".into(),
        account: "binance/DEFAULT".into(),
        strategy_file: "trend/ema.rhai".into(),
        strategy_sha256: "ab".repeat(32),
        params: Default::default(),
        reference_run: None,
        started_ms: 1_767_225_600_123,
    };
    let dir = write_forward_run(&runs, &run, Some(60_000), None, None).unwrap();
    let open = RunListing {
        series: vec![RunDataSeries { venue: "binance".into(), symbol: "BTCUSDT".into() }],
        interval_ms: Some(60_000),
        from_ms: Some(1_767_225_600_123),
        ..Default::default()
    };

    let row = listed(&runs, &RunFilter::default(), RunSort::Newest).runs.remove(0);
    assert_eq!(row.run_kind, Some(RunKind::Forward));
    assert_eq!(row.listing, open, "trading: no end, no number, no units");
    assert_eq!(
        row.finished_ms,
        Some(1_767_225_600_000),
        "the record finished at the mount's second"
    );
    assert!(!row.forward_ended);

    end_forward_run(&dir.path, 1_767_312_000_000).unwrap();
    let row = listed(&runs, &RunFilter::default(), RunSort::Newest).runs.remove(0);
    let ended = RunListing { to_ms: Some(1_767_312_000_000), ..open };
    assert_eq!(row.listing, ended);
    assert_eq!(row.finished_ms, Some(1_767_312_000_000));
    assert!(row.forward_ended);
    assert_eq!(read_listing(&dir.path).unwrap(), Some(ended));
    assert_eq!(read_listing(&runs.join("1767225600-no-0")).unwrap(), None, "no such run");
}

/// **`add_tags` writes the run's tags with its sidecar**: the list reads the sidecar's tags in its order, a filter by
/// tag holds the run, and a later tag is in the next list.
#[test]
fn the_tags_column_is_written_with_the_sidecar() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");
    let tagged = saved(&runs, "1756000001-1-0", "a.rs", "single", None);
    saved(&runs, "1756000002-1-0", "a.rs", "single", None);
    add_tags(&tagged, &["fee-fix".into(), "ci".into()], Some("a note"), 1_756_000_000).unwrap();
    let tag = |word: &str| RunFilter { tag: Some(word.into()), ..Default::default() };

    let list = listed(&runs, &tag("ci"), RunSort::Newest);
    assert_eq!(ids(&list), ["1756000001-1-0"]);
    assert_eq!(list.runs[0].tags, ["fee-fix", "ci"]);
    assert_eq!(listed(&runs, &tag("baseline"), RunSort::Newest).total, 0);

    add_tags(&tagged, &["baseline".into()], None, 1_756_000_001).unwrap();
    assert_eq!(
        listed(&runs, &tag("baseline"), RunSort::Newest).runs[0].tags,
        ["fee-fix", "ci", "baseline"]
    );
}

/// A library test of `file` on `symbol`, saved as the server would mark one.
fn library_test(runs: &Path, id: &str, file: &str, symbol: &str) {
    let dir = runs.join(id);
    let mut manifest = a_manifest(id);
    manifest.detail =
        json!({ "protocol": "single", "strategy_file": file, LIBRARY_TEST_KEY: true });
    let listing = RunListing {
        series: vec![RunDataSeries { venue: "binance".into(), symbol: symbol.into() }],
        ..Default::default()
    };
    let extras = RunExtras { listing: Some(&listing), ..Default::default() };
    write_run_with(&dir, &manifest, &json!({}), &extras).unwrap();
}

/// **The library's tests are counted apart**: of each file's tests on one market the newest is kept whatever the
/// count (another market's test of the same file is its own), and the users' answers shared under the same file are
/// counted by the rule's count, so they never prune a test; `prune` finds them although no file is over that count.
#[test]
fn the_newest_library_test_of_each_file_and_market_is_kept() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");
    library_test(&runs, "1756000001-1-0", "trend/a.rs", "BTCUSDT.P");
    library_test(&runs, "1756000002-1-0", "trend/a.rs", "BTCUSDT.P");
    library_test(&runs, "1756000003-1-0", "trend/a.rs", "ETHUSDT.P");
    saved(&runs, "1756000004-1-0", "trend/a.rs", "single", None);
    saved(&runs, "1756000005-1-0", "trend/a.rs", "single", None);
    library_test(&runs, "1756000006-1-0", "trend/a.rs", "BTCUSDT.P");
    library_test(&runs, "1756000007-1-0", "trend/b.rs", "BTCUSDT.P");
    // Ten, so no file is over the count: a prune that read only the count would remove nothing.
    let rule = RunRetention { keep_per_strategy: 10, marks_root: root.path().join("marks") };

    let scan = scan_runs_indexed(&runs);
    let pruned: Vec<&str> =
        rule.runs_to_prune(&scan).unwrap().into_iter().map(|run| run.run_id.as_str()).collect();
    assert_eq!(pruned, ["1756000001-1-0", "1756000002-1-0"]);

    let one = RunRetention { keep_per_strategy: 1, ..rule.clone() };
    let pruned: Vec<&str> =
        one.runs_to_prune(&scan).unwrap().into_iter().map(|run| run.run_id.as_str()).collect();
    assert_eq!(
        pruned,
        ["1756000001-1-0", "1756000002-1-0", "1756000004-1-0"],
        "a shared answer goes by the count"
    );

    assert_eq!(rule.prune(&runs).unwrap(), ["1756000001-1-0", "1756000002-1-0"]);
    let left = listed(&runs, &RunFilter::default(), RunSort::Newest);
    assert_eq!(
        ids(&left),
        ["1756000007-1-0", "1756000006-1-0", "1756000005-1-0", "1756000004-1-0", "1756000003-1-0"]
    );
}
