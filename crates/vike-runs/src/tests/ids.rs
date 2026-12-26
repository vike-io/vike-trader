//! Schema back-compat and the content-addressed run id. The chrono-free timestamp `utc_rfc3339`
//! is `vike_model::time`'s, and its pins are in `crates/vike-model/src/time/time_tests.rs`.

use super::*;

/// ⚠ **THE BACK-COMPATIBILITY PROOF, and the reason both new fields carry
/// `#[serde(default)]`.** Every field but `detail` is required at deserialize time, so a
/// document written before these fields existed becomes `RunReadError::Parse` the moment one is
/// required — which `crates/vike-runs/src/scan.rs`'s `scan_runs` renders as
/// `RunUnreadable` and DROPS. Written as TEXT rather than through the writer, deliberately: the
/// bytes on somebody's disk are what this test is about, and a round trip through the current
/// struct could never see the loss.
#[test]
fn a_manifest_written_before_the_schema_field_existed_still_reads() {
    let root = tempfile::tempdir().unwrap();
    let run =
        create_run_dir(&root.path().join("runs").join("runs.db"), 1_756_000_000, None).unwrap();
    plant_raw(
        &root.path().join("runs").join("runs.db"),
        &run.run_id,
        r#"{
  "run_id": "1756000000-4242-0",
  "kind": "backtest",
  "produced_by": "backtest",
  "started_at": "2026-08-24T09:15:04Z",
  "finished_at": "2026-08-24T09:15:16Z",
  "git_sha": null,
  "config": { "path": "profiles/sma.toml", "name": "sma cross" },
  "detail": { "strategy": "sma_cross" }
}
"#,
        &[],
    );

    let back = read_manifest(&run.path).unwrap();

    assert_eq!(back.schema, 0, "absence means PRE-SCHEMA, which is a real and reportable answer");
    assert_eq!(back.fingerprint, None, "a manifest predating the address names none");
    assert_eq!(back.kind, "backtest", "and every field it DID carry is untouched");
}

/// A manifest this build writes states its own version, so a decoder never has to guess.
#[test]
fn a_freshly_written_manifest_states_the_schema_this_build_writes() {
    let v = serde_json::to_value(a_manifest("r-1")).unwrap();

    assert_eq!(v["schema"], json!(MANIFEST_SCHEMA));
}

/// `fingerprint` follows `git_sha`'s rule exactly: written even when the producer cannot name
/// one, because "does not know" and "wrote no such field" are different answers to a reader.
#[test]
fn a_producer_that_cannot_address_its_inputs_still_writes_the_fingerprint_key() {
    let v = serde_json::to_value(a_manifest("r-1")).unwrap();

    assert_eq!(v.as_object().unwrap().get("fingerprint"), Some(&serde_json::Value::Null));
}

/// The kind a backtest writes is EXPORTED now, so the two places that spell it cannot drift —
/// `crates/vike-studio/src/panes/research/mod.rs` carried its own copy and said in a comment that this
/// is what should replace it.
#[test]
fn the_backtest_kind_is_exported_and_is_what_this_producer_writes() {
    assert_eq!(BACKTEST_RUN_KIND, "backtest");
    assert_eq!(a_manifest("r-1").kind, BACKTEST_RUN_KIND);
}

/// The content-addressing property, stated as what it is FOR: two runs over the same inputs
/// carry the same address in their ids, so a human scanning a listing sees at a
/// glance which runs are comparable. The full digest lives in the manifest; this is the
/// legible prefix of it.
#[test]
fn two_runs_with_the_same_inputs_carry_the_same_address_in_their_ids() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");

    let first = create_run_dir(&runs, 1_756_000_000, Some(FP)).unwrap();
    let second = create_run_dir(&runs, 1_756_000_000, Some(FP)).unwrap();

    assert_ne!(first.run_id, second.run_id, "two runs are still two runs");
    assert!(first.run_id.starts_with("1756000000-9f86d081884c7d65-"), "{}", first.run_id);
    assert!(second.run_id.starts_with("1756000000-9f86d081884c7d65-"), "{}", second.run_id);
    assert!(second.run_id.ends_with("-1"), "the second takes the next seq: {}", second.run_id);
}

/// ⚠ **THE ORDERING CONTRACT.** `crates/vike-runs/src/scan.rs`'s `scan_runs` sorts by
/// DIRECTORY NAME and its module doc says that is chronological because the id opens with unix
/// seconds; `crates/vike-studio/src/panes/research/mod.rs` reverses that list to get "Newest first". A
/// bare content hash would make both arbitrary and silently wrong, which is why the address is
/// a SUFFIX.
#[test]
fn a_content_address_does_not_disturb_the_chronological_name_sort() {
    let mut ids = vec![
        run_id_at(1_756_000_200, Some("ffffffffffffffff"), 0),
        run_id_at(1_756_000_000, Some("0000000000000000"), 0),
        run_id_at(1_756_000_100, Some("aaaaaaaaaaaaaaaa"), 0),
    ];
    ids.sort();

    assert_eq!(
        ids,
        vec![
            "1756000000-0000000000000000-0".to_string(),
            "1756000100-aaaaaaaaaaaaaaaa-0".to_string(),
            "1756000200-ffffffffffffffff-0".to_string(),
        ],
        "a plain name sort must still be chronological whatever the addresses are"
    );
}

/// A producer that cannot address its inputs keeps the shape that was there before, pid and
/// all — so the study producer and every pre-address run sort and read exactly as they did.
#[test]
fn a_run_with_no_address_keeps_the_pid_form() {
    let pid = std::process::id();

    assert_eq!(run_id_at(1_756_000_000, None, 3), format!("1756000000-{pid}-3"));
}

/// The id is the last part of a run's ADDRESS, so an address is sanitized before it becomes one: a value carrying
/// separators would otherwise be a path traversal built out of something a producer computed.
#[test]
fn an_address_that_is_not_bare_hex_cannot_escape_the_runs_root() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");

    let minted = create_run_dir(&runs, 1_756_000_000, Some("../../etc/passwd")).unwrap();

    assert_eq!(minted.path.parent(), Some(runs.as_path()), "minted outside the runs root");
    assert!(!minted.run_id.contains('/') && !minted.run_id.contains('\\'));
    assert!(!minted.run_id.contains(".."), "run id {}", minted.run_id);
}

/// An address with nothing usable in it is the same answer as no address at all, rather than
/// an empty segment that would make two ids collide on a name a human cannot read.
#[test]
fn an_address_with_no_usable_characters_falls_back_to_the_pid_form() {
    let pid = std::process::id();

    assert_eq!(run_id_at(1_756_000_000, Some("///"), 0), format!("1756000000-{pid}-0"));
}

/// **A job's run is open from its submit** (decision 0078's amendment of 2026-12-10): the run is minted under the id a
/// run of that second takes, with its job record as its first file, and until a manifest finishes it every scan reads
/// it as an UNFINISHED run, never a broken one.
#[test]
fn a_job_opens_its_run_with_its_record_and_reads_unfinished_until_it_ends() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");
    let run = open_run(&runs, 1_756_000_000, br#"{"verb":"RunBacktest"}"#, None).unwrap();
    assert_eq!(run.run_id, run_id_at(1_756_000_000, None, 0));
    let record = read_run_file(&run.path, JOB_FILE).unwrap();
    assert_eq!(record, br#"{"verb":"RunBacktest"}"#);
    let scan = scan_runs(&runs);
    assert!(scan.runs.is_empty(), "no finished run yet");
    assert!(
        scan.diagnostics.iter().any(
            |d| matches!(d, ScanDiagnostic::RunUnfinished { run_id, .. } if *run_id == run.run_id)
        ),
        "{:?}",
        scan.diagnostics
    );
}

/// **A sha256 and an input key write the very text they read** (`crate::ids`): 64 lowercase hex digits held as their
/// 32 bytes, and any other text (upper case, one digit short, a word, nothing) kept as it was written, so a stored
/// value that is no lowercase sha256 still reads and writes back the same; two values are equal exactly when their
/// texts are.
#[test]
fn a_sha256_and_an_input_key_write_the_text_they_read() {
    let upper = FP.to_uppercase();
    for text in [FP, upper.as_str(), &FP[..63], "k1", ""] {
        let json = serde_json::to_string(text).unwrap();
        let key: InputKey = serde_json::from_str(&json).unwrap();
        assert_eq!(serde_json::to_string(&key).unwrap(), json, "{text:?}");
        assert_eq!(key.to_string(), text);
        assert_eq!(key, InputKey::parse(text));
        let sha: Sha256 = serde_json::from_value(json!(text)).unwrap();
        assert_eq!(serde_json::to_value(&sha).unwrap(), json!(text));
    }
    assert!(matches!(Sha256::parse(FP), Sha256::Digest(_)));
    assert!(matches!(Sha256::parse(&upper), Sha256::Unparsed(_)));
    assert_ne!(Sha256::parse(FP), Sha256::parse(&upper));
}
