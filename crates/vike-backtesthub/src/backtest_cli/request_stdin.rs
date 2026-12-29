//! `backtesthub --request-stdin`: what `vike-trader backtest run --local` spawns (the cloud plan's (щ)). ONE hub request,
//! read from stdin as JSON, is answered in THIS process as the daemon answers it over a socket: submitted as a JOB of
//! the local user (`crate::backtesthub_server::jobs`, the job a connection submits a plain run as), run by the daemon's
//! own request handler (`crate::backtesthub_server::dispatch`'s `handle_request`) and saved by its run writer
//! (`crate::backtesthub_server::saved_run`) under this project's runs root, over the study directories the daemon
//! builds for itself (`super::serve::serving_study`). The answer goes back as one line of JSON on stdout; where the run
//! was saved, on stderr. So a local run and a served run of one request are one answer and one saved run
//! (`crates/vike-backtesthub/tests/engine_cli/local_request_cli.rs`); only the pipe differs.
//!
//! No socket and no keys: the request is the spawning process's, its operator's own, on their own machine. So its
//! profile may open the files it names (`data.file`, `[exchange.resolution] path`), a relative one under `--profile-dir`
//! (the profile file's directory) or the working directory: the ONE difference from a served run, set here alone
//! (`crate::studio_run::StrategyFiles::local_profile_dir`; a served daemon refuses such a profile). History is read
//! from the datahub as on every route (decision 0084, `super::open_store`). With no project to save under, the run is
//! answered and saved nowhere: the daemon's fallback, a `user_data/runs` under the working directory, is not one a
//! one-shot fills.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use vike_backtesthub_client::proto::{Request, Response};
use vike_hub_protocol::access::LOCAL_USER_ID;

use super::args::RunArgs;
use super::open_store::{OpenedStore, open_store};
use crate::backtesthub_server::StudyDirs;
use crate::backtesthub_server::jobs::Jobs;
use crate::studio_run::StrategyFiles;

/// How long one wait for the job's answer lasts before the next: the run itself is unbounded here, as on the daemon.
const ANSWER_WAIT: Duration = Duration::from_secs(60);

/// Answer the request on stdin (this module's doc). `cwd` is the working directory the binary read, `build` its
/// commit (`vike_runs::BuildStamp::git_sha`), as the daemon arm records it. Exit 0 once an answer is written, a refusal
/// or a failed run included (the answer says which); 2 for no request on stdin.
pub(super) fn answer(
    vars: &std::collections::HashMap<String, String>,
    cwd: Option<&Path>,
    booted: &vike_boot::Booted,
    flags: &RunArgs,
    build: Option<&str>,
) -> ExitCode {
    let mut text = String::new();
    if let Err(e) = std::io::stdin().read_to_string(&mut text) {
        eprintln!("backtesthub: --request-stdin could not read its request: {e}");
        return ExitCode::from(2);
    }
    let request: Request = match serde_json::from_str(&text) {
        Ok(request) => request,
        Err(e) => {
            eprintln!("backtesthub: --request-stdin read no backtesthub request: {e}");
            return ExitCode::from(2);
        }
    };
    let OpenedStore { store, .. } = match open_store(booted, flags) {
        Ok(opened) => opened,
        Err(code) => return code,
    };
    let settings_dir = booted.settings_dir.as_deref();
    let project = super::user_home_dir(vars, settings_dir).is_some();
    if !project {
        eprintln!("backtesthub: run NOT saved — no project directory above the working directory");
    }
    let study = super::serve::serving_study(vars, settings_dir, &booted.settings, build, None);
    let profile_dir = match &flags.profile_dir {
        Some(dir) => PathBuf::from(dir),
        None => cwd.map(Path::to_path_buf).unwrap_or_default(),
    };
    let strategies = StrategyFiles { local_profile_dir: Some(profile_dir), ..study.strategies };
    let study = StudyDirs { save_backtest_runs: project, strategies, ..study };
    let runs_root = study.runs_root.clone();
    // ONE run, then gone: this process says so before anything reads or writes its runs database, so its open skips
    // the whole-file check a hub pays once per start and this arm would pay at every run (`vike_runs`'
    // `RunsDatabaseCheck`). Damage a read or a write meets is still refused. A database that does not open is not
    // said here: the run's save meets the same refusal and says why once.
    let _ = vike_runs::open_runs_database(&runs_root, vike_runs::RunsDatabaseCheck::NoScan);
    let study = Arc::new(study);
    let jobs = Jobs::new(store, Arc::clone(&study));
    // The operator's own run on this box: no tariff, and it reads everything, as an own install does.
    let open = vike_model::DataRule::default();
    let answer = match jobs.submit(request, LOCAL_USER_ID, &study, None, &open) {
        Ok((job, _)) => {
            let answer = loop {
                if let Some(answer) = job.answer_within(ANSWER_WAIT) {
                    break answer;
                }
            };
            // The retention its save left ran (the job thread prunes after the answer), as before a connection's next
            // request.
            job.wait_settled();
            // A job that saved is its run: its id is the run's.
            let saved = runs_root.join(job.id());
            if vike_runs::read_manifest(&saved).is_ok() {
                eprintln!("backtesthub: run saved to {}", saved.display());
            }
            answer
        }
        Err(refusal) => Arc::new(Response::Refused(refusal.into())),
    };
    match serde_json::to_string(&*answer) {
        Ok(json) => {
            println!("{json}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("backtesthub: the answer could not be written: {e}");
            ExitCode::FAILURE
        }
    }
}
