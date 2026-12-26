//! **Every shipped strategy file runs in its jail** (`crates/vike-sandbox/src/lib.rs`'s module doc, "The allow-list"):
//! each `.rs` under the checkout's `strategies/`, built by the production builder, and each `.rhai` there, run as a
//! profile's backtest over the seeded walk in a real sandboxed child, must answer the bytes this process answers with
//! the same file run here. A system call the jail's allow-list misses fails the child's run, so its answer differs.
//!
//! Ignored: it builds every shipped `.rs`, and those compile only at the SDK cut. Run it alone in a lane, plain or under
//! `scripts/seccomp_measure.sh`, which counts the system calls of every jailed child it starts.

use std::path::Path;
use std::sync::Arc;

use vike_backtesthub::test_support::{answer_here_reading, answer_in_this_process, spawn_hub_over};
use vike_backtesthub_client::proto::{Request, Response};

use super::strategy_file::{
    ask_raw, build_text, build_the_artifact, enter_a_project_holding, profile_of, seeded_store,
    stage, use_the_multicall_as_the_sandbox,
};
use super::{first_difference, loaded_here};

/// Every `.rs` and `.rhai` under `library`, as its path relative to it with `/`, sorted.
fn shipped(library: &Path) -> Vec<String> {
    let (mut files, mut folders) = (Vec::new(), vec![library.to_path_buf()]);
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).expect("a readable strategies folder") {
            let path = entry.expect("a readable entry").path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|e| e == "rs" || e == "rhai") {
                let relative = path.strip_prefix(library).expect("under the library");
                files.push(relative.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    files.sort();
    files
}

/// What an answer says, in one line: a report's trades, or the error's first words.
fn outcome(answer: &[u8]) -> String {
    match serde_json::from_slice::<Response>(answer) {
        Ok(Response::Report(report)) => {
            let json = report.whole_text().unwrap_or_default();
            let report: serde_json::Value = serde_json::from_str(&json).unwrap_or_default();
            format!("report, {} trade(s)", report["n_trades"])
        }
        Ok(Response::Refused(vike_hub_protocol::refusal::HubRefusal { text: why, .. }))
        | Ok(Response::Error(why)) => {
            format!("error: {}", why.chars().take(160).collect::<String>())
        }
        Ok(other) => format!("{other:?}").chars().take(160).collect(),
        Err(e) => format!("undecodable: {e}"),
    }
}

#[test]
#[ignore = "builds every shipped .rs file: run it alone in a lane (scripts/seccomp_measure.sh)"]
fn every_shipped_strategy_runs_in_its_jail() {
    let _ = vike_boot::descriptors::mark_inherited_close_on_exec();
    use_the_multicall_as_the_sandbox();
    let (_project, strategies, restore) = enter_a_project_holding(&build_the_artifact());
    let builds = vike_backtesthub::studio_run::strategy_files_dir();
    let library = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../strategies");
    let store = seeded_store(400);
    // A real hub, so its child's answer reaches this process as a client reads it (the daemon's own strips).
    let address = spawn_hub_over(Arc::clone(&store), strategies.clone());
    let files = shipped(&library);
    assert!(files.len() > 100, "{} holds {} strategy files", library.display(), files.len());
    let mut differ = Vec::new();
    for file in &files {
        let text = std::fs::read_to_string(library.join(file)).expect("a shipped file");
        let placed = strategies.join(file);
        std::fs::create_dir_all(placed.parent().expect("its folder")).expect("its folder");
        std::fs::write(&placed, &text).expect("place the file");
        let built = if file.ends_with(".rs") {
            match build_text(file, &text) {
                Ok(artifact) => {
                    stage(&artifact, &builds);
                    Some(artifact)
                }
                Err(why) => {
                    differ.push(format!("{file}: does not build: {why}"));
                    continue;
                }
            }
        } else {
            None
        };
        let run = Request::RunBacktest(profile_of(file, "", ""));
        let there = ask_raw(address, &run);
        let here = match built {
            Some(artifact) => answer_in_this_process(run, &store, loaded_here(&artifact), text),
            None => answer_here_reading(run, &store, strategies.clone()),
        };
        let here = serde_json::to_vec(&here).expect("encode the answer here");
        println!("{file}: {}", outcome(&there));
        if there != here {
            differ.push(format!("{file}: {}", first_difference(&there, &here)));
        }
    }
    std::env::set_current_dir(restore).expect("restore the working directory");
    println!("{} shipped files run in their jail, {} differ", files.len(), differ.len());
    assert!(differ.is_empty(), "shipped files the jail ran differently:\n{}", differ.join("\n"));
}
