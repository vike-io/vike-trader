//! The Research pane, a thin client of the backtest server (studies run ONLY there, the owner's ruling
//! of 2026-11-19): the server's studies and runs over the real wire, and a server the pane cannot
//! use — unreachable — said in words with Run disarmed.
//! The study RESULT screen is `crates/vike-studio/src/studio/tests/research.rs`'s, which can pose the
//! central panel on it.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use vike_data::HistoryStore;
use vike_runs::{RunConfig, RunManifest};
use vike_studio::{StudioChatApiKeys, StudioRunBackend, StudioTab};
use vike_studio_core::{STUDY_METRICS_NOTE, STUDY_RUN_KIND};

use super::support::{harness_over, is_disabled, render_until, run_button};
use crate::common::{empty_store, state};

/// An address nothing binds: a dial to it is refused at once.
const DEAD: &str = "127.0.0.1:1";

/// Serve the backtest plane over `store` on an ephemeral loopback port, its saved runs under
/// `runs_root`, unauthenticated; return the address. (Its study folder is the working directory's
/// project's, `vike_backtesthub::study_sandbox::studies_root`, so what it holds is asserted nowhere.)
pub(super) fn serve_with_runs(
    store: Arc<dyn HistoryStore + Send + Sync>,
    runs_root: PathBuf,
) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
    let address = listener.local_addr().expect("resolve assigned port").to_string();
    std::thread::spawn(move || {
        let study = vike_backtesthub::backtesthub_server::StudyDirs {
            runs_root,
            ..vike_backtesthub::backtesthub_server::StudyDirs::working_directory()
        };
        let _ = vike_backtesthub::backtesthub_server::serve_authed(
            listener,
            store,
            study,
            None,
            vike_hub_protocol::limits::SERVER_IDLE_READ_TIMEOUT,
        );
    });
    address
}

/// One saved study run in the runs database `runs_root`, written by `crates/vike-runs/src/write.rs`'s `write_run`,
/// with a metric in its manifest that must never reach the runs list.
fn plant_study_run(runs_root: &Path, run_id: &str) {
    let manifest = RunManifest {
        schema: 1,
        run_id: run_id.to_string(),
        kind: STUDY_RUN_KIND.to_string(),
        produced_by: "vike-backend".to_string(),
        started_at: "2026-08-24T09:15:04Z".to_string(),
        finished_at: "2026-08-24T09:15:16Z".to_string(),
        git_sha: None,
        strategy_sdk: None,
        fingerprint: None,
        config: RunConfig { path: None, name: None },
        detail: serde_json::json!({
            "study": "vol",
            "metrics": [{ "name": "sharpe", "value": 1234.5, "nonfinite": null }],
            "metrics_note": STUDY_METRICS_NOTE,
        }),
        kept_rows: Vec::new(),
        cost: None,
    };
    vike_runs::write_run(&runs_root.join(run_id), &manifest, &serde_json::json!({}))
        .expect("the run's documents");
}

/// **The pane lists what the SERVER holds, over the real wire.** Opening the Research tool dials
/// the backtest server the Studio uses: the top line names it and its study folder, the runs list
/// is the server's (its runs root as the path line, a study run under its `study` badge), and the
/// study's Sharpe in that run's manifest reaches no row (R6).
#[test]
fn the_research_pane_lists_the_backtest_servers_studies_and_runs() {
    let (dir, store) = empty_store();
    let runs = tempfile::tempdir().expect("a folder");
    let runs_root = runs.path().join("runs").join("runs.db");
    plant_study_run(&runs_root, "1756000000-1-0");
    let address = serve_with_runs(store.clone(), runs_root.clone());
    let mut st = state(&store, &dir, StudioTab::Research, StudioChatApiKeys::default());
    st.backend = StudioRunBackend::Source { address: address.clone() };
    let mut h = harness_over(st);

    // Both lists have answered once the top line (the studies) and the runs root (the runs) show.
    let top = format!("Studies run on the backtest server {address}. Its study folder: ");
    let root = runs_root.display().to_string();
    let text = render_until(&mut h, |text| {
        text.iter().any(|t| t.starts_with(&top)) && text.contains(&root)
    });
    assert!(text.iter().any(|t| t == "1756000000-1-0"), "the server's run; rendered: {text:?}");
    assert!(text.iter().any(|t| t == STUDY_RUN_KIND), "...under its kind; rendered: {text:?}");
    assert!(
        !text.iter().any(|t| t.contains("1234")),
        "a study's numbers never reach the shared runs list; rendered: {text:?}"
    );
    let rows = h.state().research.runs();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].kind, STUDY_RUN_KIND);
}

/// **A server the pane cannot use is said in words, and Run study is disarmed.** Unreachable: the
/// dial's own error in both lists' place.
#[test]
fn a_server_the_pane_cannot_use_is_said_in_words_and_arms_no_study_run() {
    let (dir, store) = empty_store();
    let failed = format!("{DEAD} failed");

    let mut st = state(&store, &dir, StudioTab::Research, StudioChatApiKeys::default());
    st.backend = StudioRunBackend::Source { address: DEAD.to_string() };
    let mut h = harness_over(st);
    let text =
        render_until(&mut h, |text| text.iter().filter(|t| t.contains(&failed)).count() >= 2);
    assert!(
        is_disabled(&h, &run_button("Run study")),
        "no listed study, no run; rendered: {text:?}"
    );
}
