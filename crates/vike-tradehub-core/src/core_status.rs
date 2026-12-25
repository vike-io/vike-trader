//! **What a root owes a new core's trading status, said from ONE place** (decision 0305, step 2):
//! [`start_core_status`], called by every builder that spawns a core with accounts, right after the spawn and
//! before anything can reach the core (a venue event, a feed, a strategy hook): the live assembly
//! (`crate::assemble_runtime` and every root over it: the live multi-mount node the CI box runs, the single-mount
//! builders and the xEMM one) and the two paper builders (`crate::build_paper_strategy_core_with` and
//! `crate::build_paper_multi_strategy_core_with`, which the xEMM rehearsal rides). Nothing is journaled, so a
//! restarted core knows none of these facts until its root says them again:
//!
//! 1. `OrdersHeld` for each running account armed with its orders held (`vike_model::ArmingBlock::OrdersHeld`);
//! 2. `FirstBalancePending` for each reconcile leg the root hands its driver (decision 0246): NOT said here but
//!    handed to the core BEFORE the spawn (`vike_core::CoreConfig::first_pass_owed`, folded at its assembly), so the
//!    wait stands before the core's first boundary, at which a release due while the node was down would otherwise go
//!    (decision 0246's amendment of 2026-12-20). The first delivered pass clears it in the core. A root that gives the
//!    driver no leg says none, so nothing waits on a pass that will not come;
//! 3. the MIRROR of the HALT sentinel, at the path the core's execution clients read: one thread reads it
//!    (`vike_execution::halt::sentinel_engaged`, the path handed in as data, decision 0099) once a [`POLL`] and
//!    tells each CHANGE as `vike_execution::TradingStatusFact::HaltFile`, its first reading included.
//!
//! The mirror:
//! - The clients stay the authority while the file exists: they read it per submit, so a core that lags the
//!   file by up to one poll (or a wedged core) still stops at the file. The mirror only lets the status say so.
//! - A WEAK sender: the mirror never keeps the core's lane open, and ends when the core is gone. It never
//!   blocks either (`try_send`): a full lane is asked again at the next poll, because the last reading said is
//!   moved only by a send that landed.
//! - `rm HALT` is the lift; no command clears the mirror's fact.
//!
//! A hot start says its account's facts itself (`crate::HotAccounts::start_account`), inside the engine's own
//! `AccountChange::AddEngine`, so they fold before the account's mounts follow it onto the engine.

use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::sync::mpsc::WeakSender;
use tokio::sync::mpsc::error::TrySendError;
use vike_execution::{Ingest, TradingStatusFact};

/// How often the file is read. shortcut: a constant, not a settings row; a row if an operator needs the status to
/// follow the file faster than a second (the clients refuse at the file at once either way).
const POLL: Duration = Duration::from_secs(1);

/// **Tell the core behind `core` what its root knows at the start** (the module doc's facts 1 and 3; fact 2 rode the
/// core's config): `orders_held` are route keys, `halt` the sentinel the core's clients read. A core that has gone takes
/// nothing; a mirror thread that cannot start is said at `error` (the clients still refuse at the file).
pub(crate) fn start_core_status(
    core: &vike_core::CoreHandle,
    halt: PathBuf,
    orders_held: &[vike_model::accounts::account_keys::AccountRef],
) {
    let events = core.event_sender();
    let facts = orders_held.iter().map(|&route_key| TradingStatusFact::OrdersHeld { route_key });
    for fact in facts {
        if events.trading_status_fact(fact).is_err() {
            return;
        }
    }
    let ingest = core.ingest.downgrade();
    let path = halt.clone();
    let started = std::thread::Builder::new()
        .name("halt-mirror".to_string())
        .spawn(move || mirror(&ingest, &path, POLL));
    if let Err(e) = started {
        tracing::error!(
            path = %halt.display(),
            "the HALT mirror could not start ({e}): the clients still refuse at the file, but the core's \
             trading status does not say HaltFile"
        );
    }
}

/// The mirror's loop: read, tell a change, sleep, until the core is gone.
fn mirror(ingest: &WeakSender<Ingest>, path: &Path, poll: Duration) {
    let mut said: Option<bool> = None;
    loop {
        let Some(core) = ingest.upgrade() else { return };
        let engaged = vike_execution::halt::sentinel_engaged(Some(path));
        if said != Some(engaged) {
            match core.try_send(Ingest::TradingStatusFact(TradingStatusFact::HaltFile { engaged }))
            {
                Ok(()) => {
                    tracing::info!(
                        path = %path.display(),
                        engaged,
                        "HALT sentinel {}: the core's trading status says so",
                        if engaged { "present" } else { "absent" }
                    );
                    said = Some(engaged);
                }
                Err(TrySendError::Closed(_)) => return,
                // Asked again at the next poll: `said` did not move.
                Err(TrySendError::Full(_)) => {}
            }
        }
        drop(core);
        std::thread::sleep(poll);
    }
}

#[cfg(test)]
#[path = "core_status_tests.rs"]
mod core_status_tests;
