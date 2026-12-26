//! The run id's collision rule, the manifest's common fields, and reading a manifest back.

use super::*;
use std::assert_matches;

/// The collision rule, stated as the property that matters: the SAME clock second, minted
/// twice, must not name one run. The research producer's bare-seconds id failed exactly
/// this, which is why the rule is decided here rather than inherited.
#[test]
fn two_runs_starting_in_the_same_second_cannot_share_a_run_id() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");

    let first = create_run_dir(&runs, 1_756_000_000, None).unwrap();
    let second = create_run_dir(&runs, 1_756_000_000, None).unwrap();

    assert_ne!(first.run_id, second.run_id, "one clock second must not mint one id twice");
    assert_ne!(first.path, second.path);
    assert!(run_exists(&first.path), "minting a run id ADDS its row — that is the check");
    assert!(run_exists(&second.path));
    assert!(!first.path.exists(), "a run's address is no folder");
}

/// Creation is the check, so an id a run already holds must be refused rather than reused: handing one out twice lets
/// the second run overwrite the first one's report. The taken id is built with the SAME function the minter uses, so
/// this test cannot drift away from the id format.
#[test]
fn an_id_a_run_already_holds_is_never_handed_out() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");
    let taken = run_id_at(1_756_000_000, Some(FP), 0);
    write_run(&runs.join(&taken), &a_manifest(&taken), &json!("the first run's result")).unwrap();

    let minted = create_run_dir(&runs, 1_756_000_000, Some(FP)).unwrap();

    assert_ne!(minted.run_id, taken);
    assert!(
        minted.run_id.ends_with("-1"),
        "a taken id must advance to the NEXT seq, not to some unrelated name: {}",
        minted.run_id
    );
    assert_eq!(
        read_document(&runs.join(&taken), REPORT_FILE).unwrap(),
        b"\"the first run's result\"\n",
        "the run already holding that id keeps its report"
    );
}

/// The id opens with the second the run started, so a plain sort of the ids sorts by when —
/// the one ordering a human scanning a listing actually wants. True in BOTH forms;
/// that is what makes a content address safe to put in the name at all.
#[test]
fn a_run_id_opens_with_the_second_its_run_started() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");

    for fp in [None, Some(FP)] {
        let minted = create_run_dir(&runs, 1_756_000_000, fp).unwrap();
        assert!(
            minted.run_id.starts_with("1756000000-"),
            "run id {} must open with its start second",
            minted.run_id
        );
    }
}

/// The whole reason this manifest is common: a listing renders a row off the TOP level, without
/// knowing what kind of run produced the file.
#[test]
fn every_common_field_sits_at_the_top_level_so_a_listing_needs_no_per_kind_parser() {
    let v = serde_json::to_value(a_manifest("r-1")).unwrap();
    let obj = v.as_object().expect("a manifest is a JSON object");

    for key in [
        "schema",
        "run_id",
        "kind",
        "produced_by",
        "started_at",
        "finished_at",
        "git_sha",
        "fingerprint",
        "config",
    ] {
        assert!(obj.contains_key(key), "a listing row needs `{key}` at the top level");
    }
}

/// Kind-specific detail nests BELOW the common fields. Beside them is the defect the nesting
/// exists to refuse — it forces every reader to know the kind before it can read the first key.
#[test]
fn kind_specific_detail_nests_below_the_common_fields_rather_than_beside_them() {
    let v = serde_json::to_value(a_manifest("r-1")).unwrap();
    let obj = v.as_object().unwrap();

    assert_eq!(obj["detail"]["strategy"], json!("sma_cross"));
    assert!(
        !obj.contains_key("strategy"),
        "`strategy` is a backtest's business and must not sit beside the common fields"
    );
}

/// The kept instrument rows a run read are written only when it read some: a run with none writes the bytes a
/// manifest always had (no `kept_rows` key), and one with rows reads them back as written.
#[test]
fn kept_rows_are_written_only_when_the_run_read_some() {
    let none = serde_json::to_value(a_manifest("r-1")).unwrap();
    assert!(!none.as_object().unwrap().contains_key("kept_rows"), "{none}");
    let pair = vike_model::Contract::Fx(vike_model::ContractFx::default());
    let mut with = a_manifest("r-2");
    with.kept_rows =
        vec![vike_model::Instrument::new(vike_model::Venue::Fxcm, "EUR/USD", "EUR", "USD", pair)];
    let text = serde_json::to_string(&with).unwrap();
    let back: RunManifest = serde_json::from_str(&text).unwrap();
    assert_eq!(back.kept_rows, with.kept_rows);
}

/// The SDK a run's Rust file was built against (decision 0296) sits beside `git_sha` and reads back;
/// a run with none writes no key, so its manifest keeps the bytes it had before the field.
#[test]
fn the_strategy_sdk_is_written_only_when_the_run_had_one() {
    let none = serde_json::to_value(a_manifest("r-1")).unwrap();
    assert!(!none.as_object().unwrap().contains_key("strategy_sdk"), "{none}");
    let mut with = a_manifest("r-2");
    with.strategy_sdk = Some(7);
    let text = serde_json::to_string(&with).unwrap();
    assert!(text.contains(r#""strategy_sdk":7"#), "{text}");
    let back: RunManifest = serde_json::from_str(&text).unwrap();
    assert_eq!(back.strategy_sdk, Some(7));
}

/// `git_sha` is written even when the producer cannot name a build. A missing key would be
/// indistinguishable from a manifest predating the field; `null` says "this producer does not
/// know", which is a different and reportable answer.
#[test]
fn a_producer_that_cannot_name_a_build_still_writes_the_git_sha_key() {
    let v = serde_json::to_value(a_manifest("r-1")).unwrap();

    assert_eq!(v.as_object().unwrap().get("git_sha"), Some(&serde_json::Value::Null));
}

/// A written run is a row of its runs database and nothing else on disk (the database and SQLite's own files beside
/// it), and the report reads back verbatim — a report's JSON is a machine contract, and persisting it must not reshape
/// it.
#[test]
fn a_written_run_holds_the_report_verbatim_beside_its_manifest() {
    let root = tempfile::tempdir().unwrap();
    let run =
        create_run_dir(&root.path().join("runs").join("runs.db"), 1_756_000_000, None).unwrap();
    let report = json!({ "name": "sma cross", "sharpe": 1.25, "trades": 42 });

    write_run(&run.path, &a_manifest(&run.run_id), &report).unwrap();

    // The runs folder holds the database and SQLite's own files beside it, and nothing of the run's own.
    let files: Vec<String> = std::fs::read_dir(root.path().join("runs"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        files.iter().all(|file| file.starts_with("runs.db")),
        "no file of the run's own: {files:?}"
    );
    let text = read_document(&run.path, REPORT_FILE).unwrap();
    let mut pretty = serde_json::to_string_pretty(&report).unwrap();
    pretty.push('\n');
    assert_eq!(text, pretty.as_bytes(), "the report reads back as the file it was");
    let back: serde_json::Value = serde_json::from_slice(&text).unwrap();
    assert_eq!(back, report);
    let m: RunManifest =
        serde_json::from_slice(&read_document(&run.path, MANIFEST_FILE).unwrap()).unwrap();
    assert_eq!(m.run_id, run.run_id);
    assert_eq!(m.kind, "backtest");
}

/// Persisting is additive, never a new way to fail: a runs database that cannot be opened or made (a file that is no
/// database where it belongs) comes back as a VALUE naming the path, so the caller can print the result it already
/// computed and report the failure beside it.
#[test]
fn a_runs_database_that_cannot_be_made_is_reported_rather_than_panicking() {
    let root = tempfile::tempdir().unwrap();
    let blocked = root.path().join("blocked");
    std::fs::write(
        &blocked,
        "a file that is no database where the runs database would go ".repeat(40),
    )
    .unwrap();

    let err = create_run_dir(&blocked, 1_756_000_000, None).unwrap_err();

    assert_matches!(err, RunPersistError::Dir { .. }, "expected a directory failure, got {err:?}");
    assert!(err.to_string().contains("blocked"), "the message must name the path: {err}");
}

/// The round trip that makes a listing possible at all: what [`write_run`] wrote comes back as
/// the same COMMON fields, through the reader that lives beside the writer rather than through
/// a second spelling of the schema somewhere up the dependency graph.
#[test]
fn a_written_manifest_reads_back_with_every_common_field_intact() {
    let root = tempfile::tempdir().unwrap();
    let run =
        create_run_dir(&root.path().join("runs").join("runs.db"), 1_756_000_000, None).unwrap();
    let written = a_manifest(&run.run_id);
    write_run(&run.path, &written, &json!({ "sharpe": 1.25 })).unwrap();

    let back = read_manifest(&run.path).unwrap();

    assert_eq!(back.run_id, written.run_id);
    assert_eq!(back.kind, "backtest");
    assert_eq!(back.produced_by, "backtest");
    assert_eq!(back.started_at, written.started_at);
    assert_eq!(back.finished_at, written.finished_at);
    assert_eq!(back.git_sha, None);
    assert_eq!(back.config.path.as_deref(), Some("profiles/sma.toml"));
    assert_eq!(back.detail["strategy"], json!("sma_cross"));
}

/// A run's manifest lands when it finishes, so its ABSENCE is a distinct answer rather than a corrupt
/// document: the run is being written right now, or its writer stopped before finishing. A reader
/// that collapsed this into "unreadable" would make a listing call a running backtest broken.
#[test]
fn a_run_whose_manifest_is_absent_reads_as_missing_not_as_unreadable() {
    let root = tempfile::tempdir().unwrap();
    let run =
        create_run_dir(&root.path().join("runs").join("runs.db"), 1_756_000_000, None).unwrap();

    let err = read_manifest(&run.path).unwrap_err();

    assert_matches!(err, RunReadError::Missing { .. }, "expected Missing, got {err:?}");
    assert!(
        err.to_string().contains(MANIFEST_FILE),
        "the message must name the file it looked for: {err}"
    );
}

/// A corrupt manifest is REPORTED, never treated as absent — a run that vanishes from a listing
/// is worse than one that shows as broken, and the two have different fixes.
#[test]
fn a_manifest_that_is_not_json_is_reported_with_the_parser_error_and_the_path() {
    let root = tempfile::tempdir().unwrap();
    let run =
        create_run_dir(&root.path().join("runs").join("runs.db"), 1_756_000_000, None).unwrap();
    plant_raw(&root.path().join("runs").join("runs.db"), &run.run_id, "{ not json", &[]);

    let err = read_manifest(&run.path).unwrap_err();

    match &err {
        RunReadError::Parse { path, why } => {
            assert!(path.ends_with(MANIFEST_FILE), "the path must be the manifest: {path:?}");
            assert!(!why.is_empty(), "serde_json's own words must be carried through");
        }
        other => panic!("expected Parse, got {other:?}"),
    }
}

/// A manifest that parses as JSON but is missing a COMMON field is a parse failure too: the
/// common fields are what a listing renders a row from, so a document without them is not a
/// manifest, whatever it is.
#[test]
fn a_json_document_missing_a_common_field_is_a_parse_failure() {
    let root = tempfile::tempdir().unwrap();
    let run =
        create_run_dir(&root.path().join("runs").join("runs.db"), 1_756_000_000, None).unwrap();
    plant_raw(
        &root.path().join("runs").join("runs.db"),
        &run.run_id,
        r#"{ "run_id": "r-1" }"#,
        &[],
    );

    let err = read_manifest(&run.path).unwrap_err();

    assert_matches!(err, RunReadError::Parse { .. }, "expected Parse, got {err:?}");
}

/// A manifest that cannot be READ is its own answer — a permissions bug or a damaged database must not
/// wear the "not written yet" reply, for the same reason the credential store refuses to.
#[test]
fn a_manifest_that_cannot_be_read_is_distinct_from_one_that_is_absent() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");
    // A file that is no database where the database belongs: unreadable on every platform this ships to, and reached
    // without asking a test to change file permissions.
    std::fs::create_dir_all(runs.parent().unwrap()).unwrap();
    std::fs::write(&runs, "no database ".repeat(400)).unwrap();

    let err = read_manifest(&runs.join("1756000000-1-0")).unwrap_err();

    assert_matches!(err, RunReadError::Read { .. }, "expected Read, got {err:?}");
    assert!(err.to_string().contains(MANIFEST_FILE), "the message must name the path: {err}");
}

/// **A series reads the same in both forms** (P11a of the backtest-plane spec): an older manifest's
/// `"binance:BTCUSDT"` text and this build's `{"venue", "symbol"}` object are one [`RunDataSeries`], split at the
/// FIRST `:` (a symbol may hold one), and the value writes the object. A text that names no venue is refused.
#[test]
fn a_series_reads_the_same_from_the_old_text_and_the_new_object() {
    let older: Vec<RunDataSeries> =
        serde_json::from_value(json!(["binance:BTCUSDT", "polymarket:will-it:rain"])).unwrap();
    let newer: Vec<RunDataSeries> = serde_json::from_value(json!([
        { "venue": "binance", "symbol": "BTCUSDT" },
        { "venue": "polymarket", "symbol": "will-it:rain" },
    ]))
    .unwrap();
    assert_eq!(older, newer);
    assert_eq!(
        serde_json::to_value(&older[0]).unwrap(),
        json!({ "venue": "binance", "symbol": "BTCUSDT" })
    );
    assert!(serde_json::from_value::<RunDataSeries>(json!("BTCUSDT")).is_err(), "no venue");
}

/// **The job's record is folded into a section when its run finishes** (decision 0078's amendments of 2026-12-15):
/// a running job's record reads as written; once the run is written the record's file is gone and the record reads
/// from its section, every key but its `request` (the run's config again).
#[test]
fn a_jobs_record_is_folded_into_a_section_without_its_request() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");
    let record =
        br#"{"user":"u1","verb":"run_backtest","submitted_ms":5,"request":{"RunBacktest":"x"}}"#;
    let run = open_run(&runs, 1_756_000_000, record, None).unwrap();
    assert_eq!(read_job(&run.path).unwrap(), record, "a running job's record");

    write_run(&run.path, &a_manifest(&run.run_id), &json!({})).unwrap();

    let files = run_files(&run.path).unwrap().unwrap();
    assert!(!files.iter().any(|file| file == JOB_FILE), "the record's file went: {files:?}");
    let folded: serde_json::Value = serde_json::from_slice(&read_job(&run.path).unwrap()).unwrap();
    assert_eq!(folded, json!({ "user": "u1", "verb": "run_backtest", "submitted_ms": 5 }));
    let bare = create_run_dir(&runs, 1_756_000_001, None).unwrap();
    write_run(&bare.path, &a_manifest(&bare.run_id), &json!({})).unwrap();
    assert_matches!(read_job(&bare.path).unwrap_err(), RunReadError::Missing { .. });
}
