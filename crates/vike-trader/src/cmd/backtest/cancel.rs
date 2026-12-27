//! **Stopping a job of the backtesthub.** A run there is a JOB with an id, and a closed connection no longer stops it
//! (decision 0078's amendment of 2026-12-10), so a stop is sent BY ID:
//!
//! - `vike-trader backtest cancel <job-id>` ([`run_cancel`]) cancels any job of this user, from any machine;
//! - Ctrl-C during `backtest run` or `research study` ([`cancel_on_ctrl_c`]) cancels the job that command waits on,
//!   then ends the process, as Ctrl-C always ended it; the run stops at its next point, series load or window.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use vike_backtesthub_client::BacktesthubClient;
use vike_backtesthub_client::client::JobInFlight;
use vike_hub_protocol::auth::{HubKeys, Scope};
use vike_hub_protocol::frame::HubDial;

use crate::cmd::backtest::read::{Context, ReadArgs, source};
use crate::exit::{CliError, CommandResult};

/// `backtest cancel <job-id>`: the job's state after the cancel, one line (`--json`: the job's document). Cancelling
/// a job that already ended changes nothing and says where it ended.
pub(crate) fn run_cancel(ctx: &Context<'_>, a: &ReadArgs) -> CommandResult<()> {
    let job = a.selector.as_deref().unwrap_or_default();
    let (mut client, addr) = source::dial(ctx, a)?;
    let state = client.cancel_job(job).map_err(|e| CliError::hub_call(&e, e.to_string()))?;
    if a.json {
        let doc = serde_json::to_string_pretty(&state).map_err(|e| e.to_string())?;
        println!("{doc}");
    } else {
        let word = format!("{:?}", state.state).to_lowercase();
        println!("job {} on {addr}: {word} ({}, {} ms)", state.job, state.verb, state.elapsed_ms);
    }
    Ok(())
}

/// **Ctrl-C cancels the job this process waits on**, read from `job` (the client's `job_in_flight`) when it comes:
/// `CancelJob` on a connection of its own, the outcome on stderr, then the process ends with 130, the shell's code for
/// an interrupt. The handler only raises a flag (`vike_boot::stop`); a thread of this process does the rest. Armed only
/// when that thread starts, so a Ctrl-C always ends the process.
///
/// shortcut: a Ctrl-C between the submit and its answer finds no id yet and ends the process alone, so that one run
/// goes on (`backtest cancel` stops it); read the id the submit answers if a user meets it.
pub(crate) fn cancel_on_ctrl_c(addr: &HubDial, keys: Option<&HubKeys>, job: JobInFlight) {
    let flag = Arc::new(AtomicBool::new(false));
    let (raised, addr, keys) = (Arc::clone(&flag), addr.clone(), keys.cloned());
    let watcher = std::thread::Builder::new().name("ctrl-c-cancel".into()).spawn(move || {
        while !raised.load(Ordering::Relaxed) {
            std::thread::sleep(vike_boot::stop::STOP_POLL);
        }
        if let Some(id) = job.current() {
            let cancelled = BacktesthubClient::dial(&addr, keys.as_ref(), Scope::Write)
                .map_err(|refusal| refusal.shown())
                .and_then(|mut client| client.cancel_job(&id).map_err(|e| e.to_string()));
            match cancelled {
                Ok(_) => eprintln!("vike-trader: interrupted; job {id} cancelled on the backtesthub"),
                Err(why) => eprintln!(
                    "vike-trader: interrupted; job {id} was NOT cancelled ({why}): `vike-trader backtest cancel {id}` \
                     stops it"
                ),
            }
        }
        std::process::exit(130);
    });
    if watcher.is_ok() {
        // Not installed (a platform with neither signals nor a console): Ctrl-C ends the process as before.
        let _ = vike_boot::stop::install_handlers(&flag);
    }
}
