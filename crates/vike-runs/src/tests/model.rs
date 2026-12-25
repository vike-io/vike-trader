//! `read_model_text`: a finished run's model text, by run id, and nothing but a run of the database.

use std::path::Path;

use crate::{
    MANIFEST_FILE, MODEL_ARTIFACT, MODEL_ONNX_ARTIFACT, RESERVED_FILES, RunExtras, RunReadError,
    read_model_text, write_run_with,
};

/// A finished study run holding `artifacts`, written with its manifest as a study's run is.
fn study_run(root: &Path, run_id: &str, artifacts: &[(&str, &[u8])]) {
    let extras = RunExtras { artifacts, ..RunExtras::default() };
    write_run_with(&root.join(run_id), &super::a_manifest(run_id), &serde_json::json!({}), &extras)
        .unwrap();
}

#[test]
fn a_finished_runs_model_is_read_byte_for_byte() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");
    let text = "tree\nversion=v4\r\nend of trees\n";
    study_run(&runs, "1756000000-abc-0", &[(MODEL_ARTIFACT, text.as_bytes())]);
    assert_eq!(read_model_text(&runs, "1756000000-abc-0").unwrap(), text);
}

#[test]
fn an_id_that_is_not_one_run_id_is_refused_before_any_read() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");
    study_run(&runs, "inner", &[(MODEL_ARTIFACT, b"secret".as_slice())]);
    for id in ["", "..", "../inner", "inner/../inner", "/etc", "a b", "inner\\x"] {
        match read_model_text(&runs, id) {
            Err(RunReadError::Read { why, .. }) => {
                assert!(why.contains("is not a run id"), "{why}")
            }
            other => panic!("{id:?} must be refused as no run id: {other:?}"),
        }
    }
}

#[test]
fn an_absent_run_an_unfinished_run_and_a_run_with_no_model_each_say_so() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");
    assert!(matches!(
        read_model_text(&runs, "1-none-0"),
        Err(RunReadError::Missing { path }) if path.ends_with("1-none-0")
    ));
    super::plant_unfinished(&runs, "2-unfinished-0", true);
    assert!(matches!(
        read_model_text(&runs, "2-unfinished-0"),
        Err(RunReadError::Missing { path }) if path.ends_with(MANIFEST_FILE)
    ));
    study_run(&runs, "3-backtest-0", &[]);
    assert!(matches!(
        read_model_text(&runs, "3-backtest-0"),
        Err(RunReadError::Missing { path }) if path.ends_with(MODEL_ARTIFACT)
    ));
}

#[test]
fn the_model_artifact_is_a_name_a_study_may_write() {
    assert!(!RESERVED_FILES.contains(&MODEL_ARTIFACT));
    assert!(!RESERVED_FILES.contains(&MODEL_ONNX_ARTIFACT));
}

/// A run whose model is a network: `model.onnx`'s BYTES (not UTF-8 here) cross as their STANDARD base64;
/// a run holding both model files is refused, never resolved by a preference.
#[test]
fn a_runs_onnx_model_crosses_as_the_base64_of_its_bytes_and_two_models_are_refused() {
    use base64::Engine as _;

    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");
    let bytes: &[u8] = &[0x08, 0x08, 0xff, 0x00, 0x12, 0x04, b'v', b'i', b'k', b'e'];
    study_run(&runs, "1-onnx-0", &[(MODEL_ONNX_ARTIFACT, bytes)]);
    let text = read_model_text(&runs, "1-onnx-0").unwrap();
    assert_eq!(text, "CAj/ABIEdmlrZQ==");
    assert_eq!(base64::engine::general_purpose::STANDARD.decode(&text).unwrap(), bytes);

    study_run(
        &runs,
        "2-both-0",
        &[(MODEL_ONNX_ARTIFACT, bytes), (MODEL_ARTIFACT, b"tree\n".as_slice())],
    );
    match read_model_text(&runs, "2-both-0") {
        Err(RunReadError::Read { why, .. }) => assert!(why.contains("one run, one model"), "{why}"),
        other => panic!("a run with two models must be refused: {other:?}"),
    }
}
