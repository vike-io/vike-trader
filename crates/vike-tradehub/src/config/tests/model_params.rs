//! A `type = "model"` key on a mount: the file is opened with the run's model TEXT where the profile wrote
//! the run id (`crate::config::sandboxed::params_with_models`).

use vike_model::params::{ParamValue, Params};
use vike_strategy::file::StrategyFileHeader;

use crate::config::sandboxed::params_with_models;

const HEADER: &str = "[strategy]\nruns_on = \"live\"\nwhy = \"a test\"\n\n[params.model]\ntype = \
                      \"model\"\n[params.qty]\ntype = \"number\"\n";

/// A finished study run `id` in the runs database `runs`, its model kept as the run's [`vike_runs::MODEL_ARTIFACT`].
fn finished_run(runs: &std::path::Path, id: &str, model: &str) {
    let manifest: vike_runs::RunManifest = serde_json::from_str(&format!(
        "{{\"run_id\":\"{id}\",\"kind\":\"study\",\"produced_by\":\"study\",\"started_at\":\
         \"2026-11-16T00:00:00Z\",\"finished_at\":\"2026-11-16T00:00:01Z\",\"git_sha\":null,\
         \"config\":{{}},\"detail\":{{}}}}"
    ))
    .expect("a manifest");
    let artifacts = [(vike_runs::MODEL_ARTIFACT, model.as_bytes())];
    let extras = vike_runs::RunExtras { artifacts: &artifacts, ..Default::default() };
    vike_runs::write_run_with(&runs.join(id), &manifest, &serde_json::json!({}), &extras)
        .expect("the run");
}

#[test]
fn the_file_is_opened_with_the_runs_model_text_and_the_mount_keeps_the_id() {
    let folder = tempfile::tempdir().expect("a folder");
    let runs = folder.path().join("runs").join("runs.db");
    finished_run(&runs, "1763251200-study-0", "tree\nversion=v4\nend of trees\n");
    let header = StrategyFileHeader::from_toml(HEADER).expect("header");
    let params: Params =
        toml::from_str("model = \"1763251200-study-0\"\nqty = 2.0\n").expect("params");
    let opened = params_with_models(&header, &params, &runs).expect("resolved");
    assert_eq!(
        opened.get("model").and_then(ParamValue::as_str),
        Some("tree\nversion=v4\nend of trees\n")
    );
    assert_eq!(opened.get("qty"), params.get("qty"));
    assert_eq!(params.get("model").and_then(ParamValue::as_str), Some("1763251200-study-0"));
}

#[test]
fn a_model_run_that_cannot_be_read_refuses_the_mount_naming_it() {
    let folder = tempfile::tempdir().expect("a folder");
    let runs = folder.path().join("runs").join("runs.db");
    let header = StrategyFileHeader::from_toml(HEADER).expect("header");
    let params: Params = toml::from_str("model = \"1763251200-gone-0\"\n").expect("params");
    let why = params_with_models(&header, &params, &runs).expect_err("refused");
    assert!(why.starts_with("`model` names model run \"1763251200-gone-0\": no "), "{why}");
}
