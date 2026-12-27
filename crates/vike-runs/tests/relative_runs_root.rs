//! **A RELATIVE runs root follows the working directory** (`crates/vike-runs/src/store.rs`'s `database`): the process
//! keeps one connection per database, and a relative root (a hub's `users/local/runs/runs.db` when no boot declared a
//! project) names another database once the working directory moves. Kept by the relative spelling, the second
//! project's read was served the first project's connection: two projects planting a run of one id answered each
//! other's model (`crates/vike-backend/tests/strategy_file_onnx.rs`'s two networks, an input-shape mismatch).
//!
//! ⚠ Its own test binary: it moves the working directory, which is process-global.

use std::path::Path;

/// Run `id` finished in the runs database `runs`, holding `model` as its model text.
fn plant(runs: &Path, id: &str, model: &str) {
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
fn a_relative_runs_root_reads_the_database_under_the_working_directory_of_each_call() {
    let relative = Path::new("runs").join("runs.db");
    let restore = std::env::current_dir().expect("current dir");
    let (one, two) = (tempfile::tempdir().expect("one"), tempfile::tempdir().expect("two"));
    for (project, model) in [(&one, "the first project's model"), (&two, "the second's")] {
        plant(&project.path().join(&relative), "1763251200-network-0", model);
        std::env::set_current_dir(project.path()).expect("enter the project");
        let read = vike_runs::read_model_text(&relative, "1763251200-network-0");
        std::env::set_current_dir(&restore).expect("restore the working directory");
        assert_eq!(read.expect("the run reads"), model, "read under {}", project.path().display());
    }
}
